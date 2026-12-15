//! The session-level error of a cold predecessor settlement
//! (`PersistentSessionService::settle_cold_predecessor_before`), shared by
//! every target that composes the runtime machine, so a mob service on any
//! target can carry it.

use meerkat_core::error::AgentError;
use meerkat_core::service::SessionError;
use meerkat_core::types::SessionId;
use meerkat_runtime::{
    ColdPredecessorSettlement, PredecessorSettlementRefusal, RuntimeDriverError,
};

/// A refused or stopped cold predecessor settlement, with the final evidence
/// it made durable before it stopped.
#[derive(Debug, thiserror::Error)]
#[error("cold predecessor settlement of session {session_id}: {refusal}")]
#[non_exhaustive]
pub struct ColdPredecessorSettleError {
    pub session_id: SessionId,
    pub refusal: ColdPredecessorSettleRefusal,
    /// Final evidence of what the settlement made durable before it stopped:
    /// the tail commit, the owner-loss outcome, the inputs that fully
    /// converged, and the ids of the inputs still owing a receipt or an
    /// append. Inputs the settlement did not reach, and a commit whose
    /// outcome is unknown, are not reported. Untouched when it refused before
    /// touching anything. Never a complete census: no closed-row count and
    /// no migrated rows are reported.
    pub progress: ColdPredecessorSettlement,
}

impl ColdPredecessorSettleError {
    /// A refusal that touched nothing.
    #[must_use]
    pub fn untouched(session_id: SessionId, refusal: ColdPredecessorSettleRefusal) -> Self {
        Self {
            progress: ColdPredecessorSettlement::untouched(session_id.clone()),
            session_id,
            refusal,
        }
    }

    /// A refusal with the final evidence the settlement made durable.
    #[must_use]
    pub fn with_progress(
        refusal: ColdPredecessorSettleRefusal,
        progress: ColdPredecessorSettlement,
    ) -> Self {
        Self {
            session_id: progress.session_id.clone(),
            refusal,
            progress,
        }
    }
}

/// Why a cold predecessor settlement refused, or stopped.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ColdPredecessorSettleRefusal {
    /// The runtime settlement's own refusal.
    #[error(transparent)]
    Settlement(PredecessorSettlementRefusal),
    /// A session refusal: `Busy` (application work owns the actor, or a live
    /// actor is hosted here), `NotFound` (unknown or archived),
    /// `Unsupported` (no settlement on this service), or an event-store
    /// failure.
    #[error(transparent)]
    Session(SessionError),
}

impl From<ColdPredecessorSettleError> for SessionError {
    fn from(error: ColdPredecessorSettleError) -> Self {
        let id = error.session_id;
        match error.refusal {
            ColdPredecessorSettleRefusal::Session(error) => error,
            ColdPredecessorSettleRefusal::Settlement(refusal) => match refusal {
                PredecessorSettlementRefusal::Registered => SessionError::Busy { id },
                refusal @ (PredecessorSettlementRefusal::ClaimNotOwned
                | PredecessorSettlementRefusal::ExclusivityUnproven
                | PredecessorSettlementRefusal::ProfileUnsupported { .. }) => {
                    SessionError::Unsupported(format!(
                        "cold predecessor settlement of session {id}: {refusal}"
                    ))
                }
                PredecessorSettlementRefusal::TailHeld => {
                    SessionError::DurableTailHeldForRecovery { id }
                }
                PredecessorSettlementRefusal::TailRefused => {
                    SessionError::DurableTailRecoveryRefused { id }
                }
                PredecessorSettlementRefusal::Tail(error) => match error {
                    meerkat_runtime::recovery::DurableTailRecoveryError::Store(
                        meerkat_runtime::store::RuntimeStoreError::AuditedEndpointDivergence {
                            ..
                        },
                    ) => SessionError::WholeBlobAuditedEndpointDivergence { id },
                    // A store refusal that lasts until the scope is recovered
                    // or the realm is reopened keeps its typed store error,
                    // as the session service's own recoveries keep it.
                    meerkat_runtime::recovery::DurableTailRecoveryError::Store(error)
                        if error.is_refused_until_reopen() =>
                    {
                        SessionError::Store(Box::new(error))
                    }
                    error => SessionError::Agent(AgentError::InternalError(format!(
                        "durable-tail recovery for session {id}: {error}"
                    ))),
                },
                PredecessorSettlementRefusal::Runtime(error) => {
                    if let Some(hosting) = error.hosting_session_error() {
                        return hosting;
                    }
                    if let Some(hold) = error.durable_hold_session_error() {
                        return hold;
                    }
                    if let Some(teardown) = error.teardown_in_progress_session_error() {
                        return teardown;
                    }
                    SessionError::Agent(AgentError::InternalError(error.to_string()))
                }
                // Rows the settlement cannot account for read as the exact
                // receipt reader reports such rows: corruption, kept internal
                // at this surface with their ids in the typed refusal.
                refusal @ PredecessorSettlementRefusal::UnsettleableRows { .. } => {
                    internal(RuntimeDriverError::RecoveryCorruption {
                        reason: format!("cold predecessor settlement of session {id}: {refusal}"),
                    })
                }
                // A missing placement witness and an incomplete closing
                // census are a blocked repair, kept internal at this surface
                // with their ids in the typed refusal.
                refusal => internal(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!("cold predecessor settlement of session {id}: {refusal}"),
                }),
            },
        }
    }
}

/// The session layer's internal mapping of a runtime error.
fn internal(error: RuntimeDriverError) -> SessionError {
    SessionError::Agent(AgentError::InternalError(error.to_string()))
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    fn mapped(id: &SessionId, refusal: PredecessorSettlementRefusal) -> SessionError {
        SessionError::from(ColdPredecessorSettleError::untouched(
            id.clone(),
            ColdPredecessorSettleRefusal::Settlement(refusal),
        ))
    }

    /// Each refusal reaches a host that reads only `SessionError` as the
    /// session error it already handles: a registration is busy, a claim or
    /// profile the call cannot use is unsupported, a held or refused tail is
    /// the durable-tail hold, and the refusals no session variant names stay
    /// internal. A session refusal passes through unchanged.
    #[test]
    fn a_settlement_refusal_maps_to_the_session_error_hosts_read() {
        let id = SessionId::new();
        assert!(matches!(
            mapped(&id, PredecessorSettlementRefusal::Registered),
            SessionError::Busy { .. }
        ));
        for refusal in [
            PredecessorSettlementRefusal::ClaimNotOwned,
            PredecessorSettlementRefusal::ExclusivityUnproven,
        ] {
            assert!(matches!(mapped(&id, refusal), SessionError::Unsupported(_)));
        }
        assert!(matches!(
            mapped(&id, PredecessorSettlementRefusal::TailHeld),
            SessionError::DurableTailHeldForRecovery { .. }
        ));
        assert!(matches!(
            mapped(&id, PredecessorSettlementRefusal::TailRefused),
            SessionError::DurableTailRecoveryRefused { .. }
        ));
        for refusal in [
            PredecessorSettlementRefusal::UnsettleableRows {
                undecodable: vec!["an undecodable row".to_string()],
                unproven: Vec::new(),
            },
            PredecessorSettlementRefusal::PlacementWitnessMissing {
                directed: vec![meerkat_core::lifecycle::InputId::new()],
            },
            PredecessorSettlementRefusal::CensusIncomplete {
                open: vec![meerkat_core::lifecycle::InputId::new()],
                unreceipted: Vec::new(),
            },
        ] {
            assert!(matches!(
                mapped(&id, refusal),
                SessionError::Agent(AgentError::InternalError(_))
            ));
        }
        let passed = SessionError::from(ColdPredecessorSettleError::untouched(
            id.clone(),
            ColdPredecessorSettleRefusal::Session(SessionError::NotFound { id: id.clone() }),
        ));
        assert!(matches!(passed, SessionError::NotFound { id: found } if found == id));
    }

    /// A settlement whose durable-tail recovery met a store refusal that
    /// lasts until the scope is recovered or the realm is reopened answers
    /// the store's typed error, of which a host can ask the store's own
    /// predicate. Any other failure of that recovery stays internal.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_tail_recovery_that_met_the_stores_refusal_keeps_it_typed() {
        use meerkat_runtime::recovery::DurableTailRecoveryError;
        use meerkat_runtime::store::RuntimeStoreError;
        use meerkat_runtime::store::spi::SpiError;

        let id = SessionId::new();
        let refused = mapped(
            &id,
            PredecessorSettlementRefusal::Tail(DurableTailRecoveryError::Store(
                SpiError::ScopePoisoned {
                    scope: "rt:poisoned".to_string(),
                    cause: "the store refused the batch".to_string(),
                }
                .into_read(),
            )),
        );
        assert!(
            matches!(
                &refused,
                SessionError::Store(source)
                    if source
                        .downcast_ref::<RuntimeStoreError>()
                        .is_some_and(RuntimeStoreError::is_poisoned_scope_refusal)
            ),
            "a recovery's refusal was answered as something else: {refused:?}"
        );
        let failed = mapped(
            &id,
            PredecessorSettlementRefusal::Tail(DurableTailRecoveryError::Store(
                RuntimeStoreError::ReadFailed("other".to_string()),
            )),
        );
        assert!(
            matches!(failed, SessionError::Agent(AgentError::InternalError(_))),
            "a recovery failure that is not a refusal changed its class: {failed:?}"
        );
    }
}
