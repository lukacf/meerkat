use super::*;
use meerkat_core::AgentExecutionSnapshot;
use meerkat_core::CommsCapabilityError;
use meerkat_core::ExternalToolSurfaceSnapshot;
use meerkat_core::PeerIngressRuntimeSnapshot;
use meerkat_core::Session;
use meerkat_core::ToolScopeSnapshot;
use meerkat_core::lifecycle::core_executor::CoreApplyOutput;
use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
use meerkat_core::service::StartTurnRequest;
use meerkat_core::service::{
    SessionError, SessionServiceCommsExt, SessionServiceControlExt, SessionServiceHistoryExt,
};
use meerkat_core::{InputId, RunId};

#[cfg(feature = "openai-live")]
fn start_live_bridge_on_session_actor(
    accepted: Result<meerkat_session::LiveBridgeSessionOperationTerminalReceiver, SessionError>,
    max_output_bytes: usize,
) -> Result<super::LiveBridgeOperationTerminalFuture, super::LiveBridgeOperationStartError> {
    let terminal = accepted.map_err(|error| match error {
        SessionError::NotFound { .. } => super::LiveBridgeOperationStartError::Unavailable,
        SessionError::Busy { .. } => super::LiveBridgeOperationStartError::TemporarilyUnavailable,
        SessionError::Agent(meerkat_core::AgentError::ConfigError(_)) => {
            super::LiveBridgeOperationStartError::Rejected
        }
        _ => super::LiveBridgeOperationStartError::Failed,
    })?;
    Ok(Box::pin(async move {
        match terminal.await {
            Ok(Ok(result)) => {
                super::LiveBridgeOperationTerminal::completed(result.text, max_output_bytes)
                    .unwrap_or_else(|_| super::LiveBridgeOperationTerminal::failed())
            }
            Ok(Err(meerkat_core::AgentError::Cancelled)) => {
                super::LiveBridgeOperationTerminal::cancelled()
            }
            Ok(Err(_)) | Err(_) => super::LiveBridgeOperationTerminal::failed(),
        }
    }))
}

/// Outcome of the explicit resume-seam durable read.
///
/// Exists because `Option<Session>` conflated three materially different
/// answers — present, archived-and-refused, and genuinely absent — and every
/// caller reported the union as "missing durable session snapshot". That
/// message sent operators hunting for data that was intact on disk.
#[derive(Debug)]
#[non_exhaustive]
pub enum ResumeSessionLoad {
    /// An ordinary, non-archived durable session.
    Active(Box<Session>),
    /// An archived document the lifecycle machine is able to revive.
    Revivable(Box<Session>),
    /// An archived document that is NOT revivable from its current runtime
    /// state. The transcript is intact; only the lifecycle pairing refuses.
    ArchivedNotRevivable {
        runtime_state: Option<meerkat_runtime::RuntimeState>,
    },
    /// No durable session exists for this id.
    Absent,
}

/// Owner-issued lifecycle fact carried by the operational resume pipeline.
///
/// `NoCurrentDurableAuthority` is intentionally weaker than `NeverPersisted`: the current
/// session-store API proves only that no authoritative body is present at this
/// read. Claiming historical non-existence requires a separate durable
/// provenance fact that this boundary does not expose.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionResumeLifecycle {
    NoCurrentDurableAuthority,
    ContradictoryDurableAuthority {
        runtime_state: Option<meerkat_runtime::RuntimeState>,
        occurrence_generation: Option<u64>,
        head_revision: Option<u64>,
    },
    Archived {
        revivable: bool,
        runtime_state: Option<meerkat_runtime::RuntimeState>,
        head_revision: Option<u64>,
    },
    Active {
        /// `None` means the exact runtime lifecycle observation contains no
        /// bound generation; it is never normalized to generation 0.
        occurrence_generation: Option<u64>,
        head_revision: Option<u64>,
    },
}

/// Actor materialization selected by the owner-issued resume verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionResumeMaterialization {
    Active,
    Revivable,
}

/// Typed reason an operational resume could not produce a session body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ResumeRejectionKind {
    Absent,
    ArchivedNotRevivable,
    CommittedBoundaryUnprovable,
    AuthorityChangedDuringMaterialization,
    ContradictoryDurableAuthority,
}

/// Whether repeating the same durable observation can change the verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ResumeVerdictTerminality {
    StableParkable,
    TransientRetryable,
}

/// Typed rejection issued by the session owner rather than reconstructed by
/// downstream callers from store probes or display text.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionResumeRejection {
    pub session_id: SessionId,
    pub lifecycle: SessionResumeLifecycle,
    pub authority: Box<SessionResumeAuthority>,
    pub kind: ResumeRejectionKind,
    pub detail: String,
    pub runtime_state: Option<meerkat_runtime::RuntimeState>,
    pub terminality: ResumeVerdictTerminality,
}

impl SessionResumeRejection {
    /// meerkat's typed durable resume hold this rejection reports: an
    /// unprovable committed boundary withholds the durable tail from resume
    /// (held for, or refused by, its recovery) and keeps it intact, as
    /// [`MobError::durable_resume_hold`] reports it for the error this
    /// rejection becomes.
    #[must_use]
    pub fn durable_resume_hold(&self) -> Option<meerkat_core::service::DurableResumeHold> {
        (self.kind == ResumeRejectionKind::CommittedBoundaryUnprovable)
            .then_some(meerkat_core::service::DurableResumeHold::TailHeldForRecovery)
    }

    #[must_use]
    pub fn into_mob_error(self) -> MobError {
        let reason = match self.kind {
            ResumeRejectionKind::Absent => crate::error::SessionResumeUnavailableReason::Absent,
            ResumeRejectionKind::ArchivedNotRevivable => {
                crate::error::SessionResumeUnavailableReason::ArchivedNotRevivable
            }
            ResumeRejectionKind::CommittedBoundaryUnprovable => {
                crate::error::SessionResumeUnavailableReason::CommittedBoundaryUnprovable
            }
            ResumeRejectionKind::AuthorityChangedDuringMaterialization => {
                crate::error::SessionResumeUnavailableReason::AuthorityChangedDuringMaterialization
            }
            ResumeRejectionKind::ContradictoryDurableAuthority => {
                crate::error::SessionResumeUnavailableReason::ContradictoryDurableAuthority
            }
        };
        MobError::SessionUnavailableForResume {
            session_id: self.session_id.clone(),
            reason,
            runtime_state: self.runtime_state.map(|state| state.to_string()),
            verdict: Some(Box::new(self)),
        }
    }
}

/// One backend-atomic store-issued observation captured for a resume verdict.
/// Session authority, catalog lifecycle, and the raw machine-lifecycle row
/// come from the same backend snapshot. Session body materialization remains
/// separate and is accepted only when equal observations bracket the load.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionResumeAuthority {
    pub observation: Option<meerkat_runtime::store::RuntimeSessionResumeObservation>,
}

impl SessionResumeAuthority {
    #[must_use]
    pub fn session_store_authority(
        &self,
    ) -> Option<crate::identity::IdentitySessionStoreAuthority> {
        self.observation
            .as_ref()?
            .session_authority()
            .cloned()
            .map(crate::identity::IdentitySessionStoreAuthority::from_runtime_authority)
    }

    #[must_use]
    pub fn runtime_state(&self) -> Option<meerkat_runtime::RuntimeState> {
        match self.observation.as_ref()?.lifecycle() {
            meerkat_runtime::store::MachineLifecycleObservation::Decoded { record, .. } => {
                record.runtime_state()
            }
            _ => None,
        }
    }

    #[must_use]
    pub fn occurrence_generation(&self) -> Option<u64> {
        self.observation.as_ref()?.runtime_generation()
    }

    #[must_use]
    pub fn head_revision(&self) -> Option<u64> {
        self.observation.as_ref()?.session_store_revision()
    }

    /// Read-only lifecycle classification from the one backend-atomic resume
    /// observation. This does not materialize a Session body or run recovery.
    #[must_use]
    pub fn lifecycle(&self) -> SessionResumeLifecycle {
        SessionResumeVerdict::lifecycle_from_authority(self)
    }
}

/// What settling a session's durable tail before a cold start left
/// ([`MobSessionService::settle_durable_tail_before_cold_start_reporting`]).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ColdStartTailSettlement {
    /// No open run's tail is reported: there was none, the store-owned
    /// recovery committed it, or it kept it unproven. The caller's next
    /// committed read decides (a tail that stands still refuses it).
    Settled,
    /// The store-owned recovery continues the session's open run from its
    /// last round commit (a run a requeueing stop suspended): the run's
    /// provisional tail stays for it, and the run resumes when the session's
    /// actor is next materialized. `committed` is the session's committed
    /// snapshot under that tail, for readers only: whether the run continues
    /// is the recovery's own disposition, never derived from the snapshot.
    ContinuesOpenRun {
        /// The open run the recovery continues.
        run_id: RunId,
        /// The session's last committed snapshot.
        committed: Box<Session>,
    },
}

/// Operational resume decision after durable-tail convergence.
///
/// This carrier deliberately contains only facts the current owner can prove:
/// lifecycle classification, the store-issued revision for an active body,
/// materialization eligibility, and a typed rejection. Store and
/// runtime lifecycle authority remain owner-issued exact observations; this
/// layer does not synthesize a sequence from independent scalar fields. The
/// body is separately loaded and accepted only between equal atomic authority
/// observations.
#[derive(Debug)]
#[non_exhaustive]
pub enum SessionResumeVerdict {
    ResumeAuthorized {
        lifecycle: SessionResumeLifecycle,
        authority: SessionResumeAuthority,
        materialization: SessionResumeMaterialization,
        session: Box<Session>,
        preparation: SessionResumePreparationReceipt,
    },
    Rejected(SessionResumeRejection),
}

#[derive(Debug)]
pub struct AuthorizedSessionResume {
    pub lifecycle: SessionResumeLifecycle,
    pub authority: SessionResumeAuthority,
    pub materialization: SessionResumeMaterialization,
    pub session: Box<Session>,
    pub(crate) preparation: SessionResumePreparationReceipt,
}

/// Owner-issued proof that the durable committed-boundary preparation used by
/// one bracketed resume materialization has completed.
///
/// The fields are private so callers cannot manufacture a receipt or pair it
/// with a different authority observation. Persistent actor creation consumes
/// the receipt instead of repeating recovery after the mob already holds
/// Prepared+B and has revalidated the exact authority carried here.
#[derive(Debug)]
pub struct SessionResumePreparationReceipt {
    session_id: SessionId,
    authority: SessionResumeAuthority,
    kind: SessionResumePreparationKind,
}

#[derive(Debug)]
enum SessionResumePreparationKind {
    NonPersistent,
    #[cfg(not(target_arch = "wasm32"))]
    PersistentCommittedBoundary(meerkat_session::CommittedBoundaryResumePreparationReceipt),
}

impl SessionResumePreparationReceipt {
    fn issue(
        session_id: &SessionId,
        authority: &SessionResumeAuthority,
        kind: SessionResumePreparationKind,
    ) -> Self {
        Self {
            session_id: session_id.clone(),
            authority: authority.clone(),
            kind,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn from_persistent(
        session_id: &SessionId,
        authority: &SessionResumeAuthority,
        preparation: meerkat_session::CommittedBoundaryResumePreparationReceipt,
    ) -> Self {
        Self {
            session_id: session_id.clone(),
            authority: authority.clone(),
            kind: SessionResumePreparationKind::PersistentCommittedBoundary(preparation),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn into_persistent_for(
        self,
        session_id: &SessionId,
    ) -> Result<meerkat_session::CommittedBoundaryResumePreparationReceipt, SessionError> {
        if &self.session_id != session_id {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(format!(
                    "resume preparation receipt for '{}' cannot materialize session '{session_id}'",
                    self.session_id
                )),
            ));
        }
        match self.kind {
            SessionResumePreparationKind::PersistentCommittedBoundary(preparation) => {
                Ok(preparation)
            }
            SessionResumePreparationKind::NonPersistent => Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(format!(
                    "persistent resume for session '{session_id}' did not carry owner-issued committed-boundary preparation"
                )),
            )),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn advance_after_machine_prepare(
        self,
        prepared: &meerkat_runtime::PreparedSessionMaterialization,
    ) -> Result<Self, SessionError> {
        let Self {
            session_id,
            authority,
            kind,
        } = self;
        let kind = match kind {
            SessionResumePreparationKind::NonPersistent => {
                SessionResumePreparationKind::NonPersistent
            }
            SessionResumePreparationKind::PersistentCommittedBoundary(preparation) => {
                SessionResumePreparationKind::PersistentCommittedBoundary(
                    preparation.advance_after_machine_prepare(prepared).await?,
                )
            }
        };
        Ok(Self {
            session_id,
            authority,
            kind,
        })
    }

    #[cfg(target_arch = "wasm32")]
    async fn advance_after_machine_prepare(
        self,
        _prepared: &meerkat_runtime::PreparedSessionMaterialization,
    ) -> Result<Self, SessionError> {
        Ok(self)
    }

    pub(crate) fn matches_authority(&self, authority: &SessionResumeAuthority) -> bool {
        &self.authority == authority
    }
}

impl SessionResumeVerdict {
    pub fn into_authorized(self) -> Result<AuthorizedSessionResume, SessionResumeRejection> {
        match self {
            Self::ResumeAuthorized {
                lifecycle,
                authority,
                materialization,
                session,
                preparation,
            } => Ok(AuthorizedSessionResume {
                lifecycle,
                authority,
                materialization,
                session,
                preparation,
            }),
            Self::Rejected(rejection) => Err(rejection),
        }
    }

    fn from_authoritative_load_with_authority(
        session_id: &SessionId,
        load: ResumeSessionLoad,
        authority: SessionResumeAuthority,
        preparation: Option<SessionResumePreparationReceipt>,
    ) -> Result<Self, SessionError> {
        let runtime_state = authority.runtime_state();
        let occurrence_generation = authority.occurrence_generation();
        let head_revision = authority.head_revision();
        let authority_lifecycle = Self::lifecycle_from_authority(&authority);
        if matches!(
            &load,
            ResumeSessionLoad::Active(_) | ResumeSessionLoad::Revivable(_)
        ) && authority
            .observation
            .as_ref()
            .is_some_and(|observation| observation.session_authority().is_none())
        {
            return Ok(Self::Rejected(SessionResumeRejection {
                session_id: session_id.clone(),
                lifecycle: Self::lifecycle_from_authority(&authority),
                runtime_state,
                authority: Box::new(authority),
                kind: ResumeRejectionKind::ContradictoryDurableAuthority,
                detail: format!(
                    "session '{session_id}' materialized a body without store-issued session authority"
                ),
                terminality: ResumeVerdictTerminality::StableParkable,
            }));
        }
        match load {
            ResumeSessionLoad::Active(session) => {
                let preparation = preparation.ok_or_else(|| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                        "active resume for session '{session_id}' omitted owner-issued preparation"
                    )))
                })?;
                let lifecycle = match authority_lifecycle {
                    lifecycle @ SessionResumeLifecycle::Active { .. } => lifecycle,
                    SessionResumeLifecycle::NoCurrentDurableAuthority
                        if authority.observation.is_none() =>
                    {
                        // Ephemeral services have no durable backend
                        // observation. Their body is the only available
                        // operational input, but it does not claim durable
                        // store authority.
                        SessionResumeLifecycle::Active {
                            occurrence_generation,
                            head_revision,
                        }
                    }
                    lifecycle => {
                        return Ok(Self::contradictory_durable_authority(
                            session_id,
                            authority,
                            lifecycle,
                            "active resume load disagrees with atomic durable lifecycle",
                        ));
                    }
                };
                Ok(Self::ResumeAuthorized {
                    lifecycle,
                    authority,
                    materialization: SessionResumeMaterialization::Active,
                    session,
                    preparation,
                })
            }
            ResumeSessionLoad::Revivable(session) => {
                let preparation = preparation.ok_or_else(|| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                        "revivable resume for session '{session_id}' omitted owner-issued preparation"
                    )))
                })?;
                // The atomic owner observation decides whether this is an
                // archived document or a non-archived document paired with a
                // Retired runtime. The portable Session projection is not
                // lifecycle authority.
                let lifecycle = match authority_lifecycle {
                    lifecycle @ SessionResumeLifecycle::Archived { .. } => lifecycle,
                    lifecycle @ SessionResumeLifecycle::Active { .. }
                        if runtime_state == Some(meerkat_runtime::RuntimeState::Retired) =>
                    {
                        lifecycle
                    }
                    lifecycle => {
                        return Ok(Self::contradictory_durable_authority(
                            session_id,
                            authority,
                            lifecycle,
                            "revivable resume load lacks matching atomic durable lifecycle",
                        ));
                    }
                };
                Ok(Self::ResumeAuthorized {
                    lifecycle,
                    authority,
                    materialization: SessionResumeMaterialization::Revivable,
                    session,
                    preparation,
                })
            }
            ResumeSessionLoad::ArchivedNotRevivable {
                runtime_state: load_runtime_state,
            } => {
                let lifecycle = match authority_lifecycle {
                    lifecycle @ SessionResumeLifecycle::Archived {
                        revivable: false, ..
                    } => lifecycle,
                    lifecycle => {
                        return Ok(Self::contradictory_durable_authority(
                            session_id,
                            authority,
                            lifecycle,
                            "archived refusal disagrees with atomic durable lifecycle",
                        ));
                    }
                };
                if load_runtime_state != runtime_state {
                    return Ok(Self::contradictory_durable_authority(
                        session_id,
                        authority,
                        lifecycle,
                        "archived refusal runtime state disagrees with atomic durable authority",
                    ));
                }
                Ok(Self::Rejected(SessionResumeRejection {
                    session_id: session_id.clone(),
                    lifecycle,
                    authority: Box::new(authority),
                    kind: ResumeRejectionKind::ArchivedNotRevivable,
                    detail: archived_not_revivable_detail(session_id, runtime_state),
                    runtime_state,
                    terminality: if runtime_state == Some(meerkat_runtime::RuntimeState::Destroyed)
                    {
                        ResumeVerdictTerminality::StableParkable
                    } else {
                        ResumeVerdictTerminality::TransientRetryable
                    },
                }))
            }
            ResumeSessionLoad::Absent => {
                let positive_authority =
                    authority.observation.as_ref().is_some_and(|observation| {
                        observation.session_authority().is_some()
                            || observation.catalog_entry().is_some()
                            || !matches!(
                                observation.lifecycle(),
                                meerkat_runtime::store::MachineLifecycleObservation::Missing
                            )
                    });
                if positive_authority {
                    Ok(Self::Rejected(SessionResumeRejection {
                        session_id: session_id.clone(),
                        lifecycle: Self::lifecycle_from_authority(&authority),
                        runtime_state: authority.runtime_state(),
                        authority: Box::new(authority),
                        kind: ResumeRejectionKind::ContradictoryDurableAuthority,
                        detail: bodiless_durable_authority_detail(session_id),
                        terminality: ResumeVerdictTerminality::StableParkable,
                    }))
                } else {
                    Ok(Self::Rejected(SessionResumeRejection {
                        session_id: session_id.clone(),
                        lifecycle: SessionResumeLifecycle::NoCurrentDurableAuthority,
                        authority: Box::new(authority),
                        kind: ResumeRejectionKind::Absent,
                        detail: format!("missing durable session snapshot for '{session_id}'"),
                        runtime_state: None,
                        terminality: ResumeVerdictTerminality::StableParkable,
                    }))
                }
            }
        }
    }

    fn contradictory_durable_authority(
        session_id: &SessionId,
        authority: SessionResumeAuthority,
        lifecycle: SessionResumeLifecycle,
        detail: &str,
    ) -> Self {
        let runtime_state = authority.runtime_state();
        Self::Rejected(SessionResumeRejection {
            session_id: session_id.clone(),
            lifecycle,
            authority: Box::new(authority),
            kind: ResumeRejectionKind::ContradictoryDurableAuthority,
            detail: format!("session '{session_id}' {detail}"),
            runtime_state,
            terminality: ResumeVerdictTerminality::StableParkable,
        })
    }

    fn lifecycle_from_authority(authority: &SessionResumeAuthority) -> SessionResumeLifecycle {
        let runtime_state = authority.runtime_state();
        let head_revision = authority.head_revision();
        match authority.observation.as_ref() {
            None => SessionResumeLifecycle::NoCurrentDurableAuthority,
            // Archived on either RuntimeStore projection of the absorbing
            // terminal, as the session owner reads it: the catalog terminal,
            // or a retired or destroyed runtime lifecycle. A runtime-backed
            // archive commits only the lifecycle row; it never rewrites the
            // session body the catalog terminal is derived from.
            Some(observation)
                if observation
                    .catalog_entry()
                    .and_then(|entry| entry.lifecycle_terminal())
                    .is_some_and(meerkat_core::SessionLifecycleTerminal::is_archived)
                    || matches!(
                        runtime_state,
                        Some(
                            meerkat_runtime::RuntimeState::Retired
                                | meerkat_runtime::RuntimeState::Destroyed
                        )
                    ) =>
            {
                SessionResumeLifecycle::Archived {
                    revivable: matches!(
                        runtime_state,
                        None | Some(
                            meerkat_runtime::RuntimeState::Idle
                                | meerkat_runtime::RuntimeState::Retired
                        )
                    ),
                    runtime_state,
                    head_revision,
                }
            }
            Some(observation) if observation.session_authority().is_some() => {
                SessionResumeLifecycle::Active {
                    occurrence_generation: authority.occurrence_generation(),
                    head_revision,
                }
            }
            Some(observation)
                if observation.catalog_entry().is_some()
                    || !matches!(
                        observation.lifecycle(),
                        meerkat_runtime::store::MachineLifecycleObservation::Missing
                    ) =>
            {
                SessionResumeLifecycle::ContradictoryDurableAuthority {
                    runtime_state,
                    occurrence_generation: authority.occurrence_generation(),
                    head_revision,
                }
            }
            Some(_) => SessionResumeLifecycle::NoCurrentDurableAuthority,
        }
    }

    fn committed_boundary_unprovable(
        session_id: &SessionId,
        _load: ResumeSessionLoad,
        authority: SessionResumeAuthority,
        detail: String,
    ) -> Result<Self, SessionError> {
        let lifecycle = Self::lifecycle_from_authority(&authority);
        let runtime_state = authority.runtime_state();
        Ok(Self::Rejected(SessionResumeRejection {
            session_id: session_id.clone(),
            lifecycle,
            authority: Box::new(authority),
            kind: ResumeRejectionKind::CommittedBoundaryUnprovable,
            detail,
            runtime_state,
            terminality: ResumeVerdictTerminality::StableParkable,
        }))
    }

    pub(crate) fn authority_changed_during_materialization(
        session_id: &SessionId,
        authority: SessionResumeAuthority,
    ) -> Self {
        let runtime_state = authority.runtime_state();
        let lifecycle = Self::lifecycle_from_authority(&authority);
        Self::Rejected(SessionResumeRejection {
            session_id: session_id.clone(),
            lifecycle,
            authority: Box::new(authority),
            kind: ResumeRejectionKind::AuthorityChangedDuringMaterialization,
            detail: format!(
                "durable authority for session '{session_id}' changed while its resume body was materialized"
            ),
            runtime_state,
            terminality: ResumeVerdictTerminality::TransientRetryable,
        })
    }
}

/// The refusal detail of an archived session that cannot be revived from
/// `runtime_state`: shared by the materializing verdict and the read-only one.
fn archived_not_revivable_detail(
    session_id: &SessionId,
    runtime_state: Option<meerkat_runtime::RuntimeState>,
) -> String {
    let state = runtime_state.map_or_else(
        || "<no runtime record>".to_string(),
        |state| state.to_string(),
    );
    format!(
        "durable session '{session_id}' is archived and not revivable from runtime state {state}; the transcript is intact and preserved"
    )
}

/// The refusal detail of a session whose durable authority or lifecycle rows
/// exist with no materializable body: shared by the materializing verdict
/// and the read-only one.
fn bodiless_durable_authority_detail(session_id: &SessionId) -> String {
    format!(
        "session '{session_id}' has durable authority or lifecycle rows but no materializable body"
    )
}

/// What a read-only observation of a session's durable resume authority says
/// a cold resume of the session would meet. It decodes no session, settles
/// no durable tail and takes no hosting claim, so what only a
/// materialization can find (an unprovable committed boundary, a session
/// another runtime owner hosts) is not visible here. On a host store the
/// runtime store answers the observation by loading the session's stored
/// rows (the authority is one of its row entries); a SQLite store reads the
/// authority, catalog and lifecycle rows only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ObservedResumeVerdict {
    /// Active, or archived and revivable: a resume materializes it.
    Resumable,
    /// No durable session: a resume searches for a persisted successor.
    Absent,
    /// The typed refusal a resume records, with its detail.
    Refused(String),
}

/// Classify one read-only resume observation (see [`ObservedResumeVerdict`])
/// exactly as the materializing verdict classifies the same lifecycle.
pub(crate) fn observed_resume_verdict(
    session_id: &SessionId,
    authority: &SessionResumeAuthority,
) -> ObservedResumeVerdict {
    match authority.lifecycle() {
        SessionResumeLifecycle::Active { .. }
        | SessionResumeLifecycle::Archived {
            revivable: true, ..
        } => ObservedResumeVerdict::Resumable,
        SessionResumeLifecycle::Archived {
            revivable: false,
            runtime_state,
            ..
        } => {
            ObservedResumeVerdict::Refused(archived_not_revivable_detail(session_id, runtime_state))
        }
        SessionResumeLifecycle::ContradictoryDurableAuthority { .. } => {
            ObservedResumeVerdict::Refused(bodiless_durable_authority_detail(session_id))
        }
        SessionResumeLifecycle::NoCurrentDurableAuthority => ObservedResumeVerdict::Absent,
    }
}

/// Explicit opt-in for services whose session body has no durable committed
/// boundary to prepare before actor materialization.
///
/// Persistent implementations and decorators must forward or implement the
/// combined owner-issued verdict instead. Refusing services that claim
/// persistence keeps this helper from becoming a silent fallback when a
/// public wrapper forgets to forward that authority seam.
pub async fn materialize_nonpersistent_session_resume_verdict<S>(
    session_service: &S,
    session_id: &SessionId,
) -> Result<SessionResumeVerdict, SessionError>
where
    S: MobSessionService + ?Sized,
{
    if session_service.supports_persistent_sessions() {
        return Err(SessionError::Unsupported(format!(
            "persistent session service must issue an owner-prepared resume verdict for session '{session_id}'"
        )));
    }
    materialize_nonpersistent_session_resume_verdict_inner(session_service, session_id).await
}

/// Crate-private composition seam for persistence-model test doubles that
/// deliberately model only the body/authority bracket and never consume a
/// persistent committed-boundary receipt. Public implementations must use the
/// checked helper above or forward their persistent owner's combined verdict.
#[cfg(test)]
pub(crate) async fn materialize_nonpersistent_session_resume_verdict_unchecked<S>(
    session_service: &S,
    session_id: &SessionId,
) -> Result<SessionResumeVerdict, SessionError>
where
    S: MobSessionService + ?Sized,
{
    materialize_nonpersistent_session_resume_verdict_inner(session_service, session_id).await
}

/// How many times one resume verdict of a service without a durable
/// committed boundary observes the session's authority, loads its body and
/// observes again, while the two observations differ. A write of the session
/// that commits during one load is read by the next; a session written
/// during every load is answered as changed authority
/// ([`ResumeRejectionKind::AuthorityChangedDuringMaterialization`]), which a
/// later verdict reads again.
const NONPERSISTENT_RESUME_BRACKETS: usize = 4;

async fn materialize_nonpersistent_session_resume_verdict_inner<S>(
    session_service: &S,
    session_id: &SessionId,
) -> Result<SessionResumeVerdict, SessionError>
where
    S: MobSessionService + ?Sized,
{
    let mut brackets = 0;
    let (load, authority) = loop {
        brackets += 1;
        let before = session_service
            .observe_session_resume_authority(session_id)
            .await?;
        let load = session_service.load_session_for_resume(session_id).await?;
        let authority = session_service
            .observe_session_resume_authority(session_id)
            .await?;
        if before == authority {
            break (load, authority);
        }
        // The body was loaded between two different authorities: it is
        // never served. Observe and load again.
        if brackets >= NONPERSISTENT_RESUME_BRACKETS {
            return Ok(
                SessionResumeVerdict::authority_changed_during_materialization(
                    session_id, authority,
                ),
            );
        }
    };
    let preparation = SessionResumePreparationReceipt::issue(
        session_id,
        &authority,
        SessionResumePreparationKind::NonPersistent,
    );
    SessionResumeVerdict::from_authoritative_load_with_authority(
        session_id,
        load,
        authority,
        Some(preparation),
    )
}

/// Typed actor-materialization route selected by the mob provisioner after
/// the durable resume decision and the runtime machine preparation agree.
///
/// This is deliberately not an `Option<Archived...Authorization>`: absence
/// previously meant both "fresh or ordinary resume" and "revivable resume
/// whose authorization was accidentally dropped". Keeping the route typed
/// makes every cold-boot actor creation pass through one execution seam while
/// preserving the exact authority required by each path.
#[cfg(feature = "runtime-adapter")]
pub(crate) enum SessionActorMaterializationRoute {
    /// Create a newly admitted session actor.
    Fresh,
    /// Recreate an actor from an active durable session body.
    Resume {
        preparation: SessionResumePreparationReceipt,
    },
    /// Recreate an actor from a machine-authorized revivable session body.
    Revivable {
        authorization: meerkat_runtime::ArchivedSessionActorMaterializationAuthorization,
        preparation: SessionResumePreparationReceipt,
    },
    /// Recreate only the actor for an already-serving exact attachment.
    AttachedActorRecovery {
        preparation: SessionResumePreparationReceipt,
    },
}

#[cfg(feature = "runtime-adapter")]
impl SessionActorMaterializationRoute {
    #[must_use]
    pub(crate) fn is_revivable(&self) -> bool {
        matches!(self, Self::Revivable { .. })
    }

    pub(crate) async fn advance_resume_preparation_after_machine_prepare(
        self,
        prepared: &meerkat_runtime::PreparedSessionMaterialization,
    ) -> Result<Self, SessionError> {
        // Each arm's advance is built in a frame of its own. Awaited in
        // place, the three futures were held by value in this function's
        // frame, which lies beneath the store read the advance makes: a
        // deep point of a member's provision at opt-level 0.
        match self {
            Self::Fresh => Ok(Self::Fresh),
            Self::Resume { preparation } => Ok(Self::Resume {
                preparation: meerkat_runtime::stack_relief::box_in_own_frame(|| {
                    preparation.advance_after_machine_prepare(prepared)
                })
                .await?,
            }),
            Self::Revivable {
                authorization,
                preparation,
            } => Ok(Self::Revivable {
                authorization,
                preparation: meerkat_runtime::stack_relief::box_in_own_frame(|| {
                    preparation.advance_after_machine_prepare(prepared)
                })
                .await?,
            }),
            Self::AttachedActorRecovery { preparation } => Ok(Self::AttachedActorRecovery {
                preparation: meerkat_runtime::stack_relief::box_in_own_frame(|| {
                    preparation.advance_after_machine_prepare(prepared)
                })
                .await?,
            }),
        }
    }
}

/// Where a [`MemberStatusSessionView`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemberStatusViewSource {
    /// The live session's own published state (for a persistent service,
    /// the actor's summary and state watches), read without a command to the
    /// session task.
    LiveWatch,
    /// The committed durable head: no live actor holds the session.
    DurableHead,
    /// The session has no readable view: it is not live and the durable
    /// store holds no current document for it, or it is archived.
    Absent,
}

/// The preview and token count a member status read reports for one session.
///
/// Produced by [`MobSessionService::observe_member_status_view`], a
/// read-only observation that never waits on the member's session task.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberStatusSessionView {
    /// The last committed assistant text, when the session has one.
    pub last_assistant_text: Option<String>,
    /// Cumulative token usage of the session.
    pub total_tokens: u64,
    /// Where this view came from.
    pub source: MemberStatusViewSource,
}

impl MemberStatusSessionView {
    /// A view served from the live session's published state.
    #[must_use]
    pub fn live_watch(last_assistant_text: Option<String>, total_tokens: u64) -> Self {
        Self {
            last_assistant_text,
            total_tokens,
            source: MemberStatusViewSource::LiveWatch,
        }
    }

    /// A view served from the committed durable head.
    #[must_use]
    pub fn durable_head(last_assistant_text: Option<String>, total_tokens: u64) -> Self {
        Self {
            last_assistant_text,
            total_tokens,
            source: MemberStatusViewSource::DurableHead,
        }
    }

    /// The session has no readable view.
    #[must_use]
    pub fn absent() -> Self {
        Self {
            last_assistant_text: None,
            total_tokens: 0,
            source: MemberStatusViewSource::Absent,
        }
    }
}

pub use meerkat_session::LiveDurableSourceObservation;

/// [`MobSessionService::observe_live_durable_source`] for a service whose
/// sessions live only in process memory, where archive removes the session
/// and no store issues a revision: an export-visible session is
/// `Committed { revision: None }`, anything else is `Absent`.
///
/// A service over a persistent store must not use this; it forwards to the
/// store's body-free observation instead.
pub async fn observe_live_durable_source_via_projection_visibility<S>(
    session_service: &S,
    session_id: &SessionId,
) -> Result<LiveDurableSourceObservation, SessionError>
where
    S: MobSessionService + ?Sized,
{
    Ok(
        if session_service
            .session_projection_visible(session_id)
            .await?
        {
            LiveDurableSourceObservation::Committed { revision: None }
        } else {
            LiveDurableSourceObservation::Absent
        },
    )
}

/// [`MobSessionService::observe_member_status_view`] served from
/// [`SessionService::read`], for services whose sessions live in process
/// memory.
///
/// Explicit opt-in for implementors whose `read` returns the session's
/// published in-memory state without waiting on the member's session task
/// (the ephemeral session service and in-memory test doubles). A live
/// session's view is reported as [`MemberStatusViewSource::LiveWatch`], and a
/// session `read` does not find as [`MemberStatusViewSource::Absent`]; any
/// other read error is returned.
///
/// **Do not use this in a wrapper over a persistent service**: forward
/// `observe_member_status_view` to the inner service instead. A persistent
/// service's `read` arbitrates durable authority through the session task, so
/// it waits on the member's running turn, and every status read of a busy
/// member would end at the observation deadline and hold a unit of the mob's
/// member-status capacity meanwhile.
pub async fn observe_member_status_view_via_read<S>(
    session_service: &S,
    session_id: &SessionId,
) -> Result<MemberStatusSessionView, SessionError>
where
    S: SessionService + ?Sized,
{
    match session_service.read(session_id).await {
        Ok(view) => Ok(MemberStatusSessionView::live_watch(
            view.state.last_assistant_text,
            view.billing.total_tokens,
        )),
        Err(SessionError::NotFound { .. }) => Ok(MemberStatusSessionView::absent()),
        Err(error) => Err(error),
    }
}

/// Worst-case read shape of [`MobSessionService::observe_persisted_session_authority`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistedSessionAuthorityReadCost {
    /// The service does not expose exact persisted-boundary authority.
    Unsupported,
    /// One bounded authority-row read, independent of transcript size.
    Bounded,
}

fn build_runtime_receipt(
    run_id: RunId,
    boundary: RunApplyBoundary,
    contributing_input_ids: Vec<InputId>,
    session: &Session,
) -> Result<RunBoundaryReceiptDraft, SessionError> {
    // MUST mint the digest the committed-boundary witness validation
    // recomputes (`Session::transcript_content_digest`, the accumulator's
    // canonical `sha256:<hex>` format, O(delta) on appends). The persistent
    // producers were switched with the format change; this ephemeral
    // runtime-adapter producer was missed, and a bare serde-JSON hash here
    // fails every completed-run commit with a digest mismatch.
    let conversation_digest = session.transcript_content_digest().map_err(|err| {
        SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
            "failed to digest session for runtime receipt: {err}"
        )))
    })?;
    Ok(RunBoundaryReceiptDraft {
        run_id,
        boundary,
        contributing_input_ids,
        conversation_digest: Some(conversation_digest),
        message_count: session.messages().len(),
    })
}

/// Preserve acquisition readiness while retaining the existing internal-error
/// classification for unrelated runtime failures at this session boundary.
#[cfg(feature = "runtime-adapter")]
pub(crate) fn runtime_acquisition_session_error(
    error: meerkat_runtime::RuntimeDriverError,
) -> SessionError {
    match error {
        meerkat_runtime::RuntimeDriverError::ControllerReadinessUnavailable { reason } => {
            SessionError::RuntimeUnavailable { reason }
        }
        // The legacy session boundary carries unrelated runtime failures as
        // internal diagnostic text. Do not apply that loss to readiness.
        other => SessionError::Agent(meerkat_core::AgentError::InternalError(other.to_string())),
    }
}

#[cfg(feature = "runtime-adapter")]
pub(crate) async fn retire_runtime_session_for_archive(
    runtime_adapter: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
) -> Result<(), SessionError> {
    // No shell phase probes: the machine owns every retire verdict.
    // `Retire` admits Idle/Attached/Running/Stopped (Stopped retires
    // durably instead of the former silent early-return that stranded
    // stopped sessions un-retired), and `RetireAlreadyRetired` no-ops a
    // Retired machine. An unregistered session registers first — recovery
    // seeds the durable phase and the retire then lands as a machine
    // transition on it.
    let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(session_id);
    match meerkat_runtime::RuntimeControlPlane::retire(runtime_adapter, &runtime_id).await {
        Ok(_) => Ok(()),
        Err(meerkat_runtime::RuntimeControlPlaneError::NotFound(_)) => {
            runtime_adapter
                .register_session(session_id.clone())
                .await
                .map_err(|error| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                        "machine archive register before retire failed: {error}"
                    )))
                })?;
            meerkat_runtime::RuntimeControlPlane::retire(runtime_adapter, &runtime_id)
                .await
                .map(|_| ())
                .map_err(|error| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                        "machine archive retire failed after registration: {error}"
                    )))
                })
        }
        Err(error) => Err(SessionError::Agent(
            meerkat_core::error::AgentError::InternalError(format!(
                "machine archive retire failed: {error}"
            )),
        )),
    }
}

// ---------------------------------------------------------------------------
// MobSessionService trait extension
// ---------------------------------------------------------------------------

/// The refusal of a session service without durable transcript fork
/// authority: the default [`MobSessionService::fork_persisted_session`]
/// answer, and what a mob answers for such a service before it reads anything
/// of the fork source.
pub(crate) fn durable_fork_unsupported() -> SessionError {
    SessionError::Unsupported(
        "session service does not expose durable transcript fork authority".into(),
    )
}

/// Proof that a session is an earlier session of one member's rewind
/// lineage: in the member's rewind chain, and not the session the member is
/// seated on.
///
/// The lineage is MobMachine state, so only the mob runtime can prove it,
/// and only the mob runtime builds a witness: its fields are private and
/// its constructor is crate-private, so code outside this crate can name
/// the type (a [`MobSessionService`] implementation receives one) and can
/// never make one. A witness is an argument of one read, never a stored
/// fact: it is not `Clone`, and each entry that takes one consumes it
/// ([`MemberRewindFork`]'s lineage constructor and
/// [`MobSessionService::read_member_rewind_lineage_session`]), so every
/// read needs a witness built in the step that read the machine. What it
/// proves is who built it, not that the chain still holds the session a
/// step later.
///
/// A session service sees only what it owns: it checks that the session is
/// bound to the member the witness names
/// ([`meerkat_core::service::MemberRewindSource::ArchivedLineage`]).
#[derive(Debug)]
pub struct MemberRewindLineageWitness {
    member_binding: meerkat_core::MobMemberBinding,
    session_id: SessionId,
}

impl MemberRewindLineageWitness {
    /// The witness for `session_id`, a session MobMachine holds in the
    /// rewind chain of the member `member_binding` names and that is not
    /// the member's current session. The caller has read both facts from
    /// the machine in the step that builds the witness.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn proven_by_machine(
        member_binding: meerkat_core::MobMemberBinding,
        session_id: SessionId,
    ) -> Self {
        Self {
            member_binding,
            session_id,
        }
    }

    /// The member whose lineage holds the session.
    #[must_use]
    pub fn member_binding(&self) -> &meerkat_core::MobMemberBinding {
        &self.member_binding
    }

    /// The lineage session.
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }
}

/// One member rewind fork, as a mob asks its session service for it
/// ([`MobSessionService::preflight_member_rewind_fork`],
/// [`MobSessionService::fork_member_rewind_child`]).
///
/// Only the mob runtime builds one: the constructors are crate-private, so
/// a caller outside this crate cannot ask a [`MobSessionService`] for a
/// member rewind fork, and an archived source is asked for through this
/// trait only with a lineage witness, for the member the witness names. A
/// session service implementation reads what is asked from
/// [`Self::request`]; a wrapper forwards the value as it is.
///
/// This seals the trait's entry, not the store: code that holds the
/// concrete persistent service can still call its own entries.
#[derive(Debug)]
pub struct MemberRewindFork {
    request: meerkat_core::service::MemberRewindForkRequest,
}

impl MemberRewindFork {
    /// A fork of `source_session_id`, the session the member
    /// `member_binding` names is seated on, at `message_count`, into the
    /// child session id the mob reserved.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn of_current_session(
        member_binding: meerkat_core::MobMemberBinding,
        source_session_id: SessionId,
        message_count: usize,
        planned_child_session_id: SessionId,
    ) -> Self {
        Self {
            request: meerkat_core::service::MemberRewindForkRequest {
                source_session_id,
                message_count,
                planned_child_session_id,
                member_binding,
                source: meerkat_core::service::MemberRewindSource::Current,
            },
        }
    }

    /// A fork of an earlier session of a member's rewind lineage, which may
    /// be archived, at `message_count`, into the child session id the mob
    /// reserved. The member and the session are the witness's, which is
    /// consumed: the fork can name no other member's session.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn of_lineage_session(
        witness: MemberRewindLineageWitness,
        message_count: usize,
        planned_child_session_id: SessionId,
    ) -> Self {
        let MemberRewindLineageWitness {
            member_binding,
            session_id,
        } = witness;
        Self {
            request: meerkat_core::service::MemberRewindForkRequest {
                source_session_id: session_id,
                message_count,
                planned_child_session_id,
                member_binding,
                source: meerkat_core::service::MemberRewindSource::ArchivedLineage,
            },
        }
    }

    /// What the fork asks: the source, the boundary, the planned child,
    /// the member, and how the source is read.
    #[must_use]
    pub fn request(&self) -> &meerkat_core::service::MemberRewindForkRequest {
        &self.request
    }
}

/// A member's agent event subscription, with the exact live actor
/// incarnation its stream belongs to when the session service knows it.
///
/// A known actor's stream ends when that actor ends, and its witness is
/// revoked before the actor is removed or replaced, so a host can hold a
/// successor's stream back until a revoked predecessor's stream drained.
///
/// A subscription opened while its member was not materialized in this
/// process (dormant, or waking) attaches at the member's wake: `actor` and
/// `epoch` are `None`, and `attached_epoch` is set once the stream attached,
/// to the sequence space the woken actor's stream names.
#[non_exhaustive]
pub struct AgentEventSubscription {
    /// The member's events.
    pub stream: EventStream,
    /// The actor incarnation `stream` belongs to. `None` when the service
    /// cannot name it (for example a placed member's pump-tap stream), and
    /// for a subscription that attaches at its member's wake.
    pub actor: Option<meerkat_session::LiveSessionActorWitness>,
    /// Sequence space of the stream's envelope sequences, to be carried in
    /// a later [`meerkat_core::comms::SessionEventCursor::After`]. `None`
    /// when the service cannot name one (a live-only service), and for a
    /// subscription that attaches at its member's wake (see
    /// `attached_epoch`).
    pub epoch: Option<meerkat_core::comms::SessionEventEpoch>,
    /// For a subscription that attaches at its member's wake: set once the
    /// stream attached and before its first event, to the sequence space of
    /// the woken actor's stream (`None` inside when the service cannot name
    /// one); unset while the stream waits. `None` for a subscription that
    /// attached when it was opened.
    pub attached_epoch:
        Option<Arc<std::sync::OnceLock<Option<meerkat_core::comms::SessionEventEpoch>>>>,
}

impl AgentEventSubscription {
    /// A subscription whose actor incarnation is unknown.
    pub fn without_actor(
        epoch: Option<meerkat_core::comms::SessionEventEpoch>,
        stream: EventStream,
    ) -> Self {
        Self {
            stream,
            actor: None,
            epoch,
            attached_epoch: None,
        }
    }

    /// A subscription of a member that is not materialized yet, whose
    /// `stream` attaches at the member's wake and sets `attached_epoch`.
    pub(crate) fn attaching_at_wake(
        stream: EventStream,
        attached_epoch: Arc<std::sync::OnceLock<Option<meerkat_core::comms::SessionEventEpoch>>>,
    ) -> Self {
        Self {
            stream,
            actor: None,
            epoch: None,
            attached_epoch: Some(attached_epoch),
        }
    }
}

impl From<meerkat_session::LiveActorEventSubscription> for AgentEventSubscription {
    fn from(subscription: meerkat_session::LiveActorEventSubscription) -> Self {
        Self {
            stream: subscription.stream,
            actor: Some(subscription.actor),
            epoch: Some(subscription.epoch),
            attached_epoch: None,
        }
    }
}

impl From<meerkat_core::comms::SessionEventSubscription> for AgentEventSubscription {
    fn from(subscription: meerkat_core::comms::SessionEventSubscription) -> Self {
        Self::without_actor(subscription.epoch, subscription.stream)
    }
}

/// A session's turn activity as a typed signal, taken before a stop
/// interrupts the session and awaited to learn the moment its turn ends.
///
/// Either the session has no live actor (no turn can be active), or it is a
/// watch pinned to the exact live actor the subscription found.
#[derive(Debug, Clone)]
pub struct MemberSessionActivity {
    source: MemberSessionActivitySource,
}

#[derive(Debug, Clone)]
enum MemberSessionActivitySource {
    Inactive,
    Session(meerkat_session::SessionActivityWatch),
    ActiveFlag(tokio::sync::watch::Receiver<bool>),
}

impl MemberSessionActivity {
    /// A session with no live actor, so no active turn. Also the right
    /// answer for services whose sessions never report an active turn.
    pub fn inactive() -> Self {
        Self {
            source: MemberSessionActivitySource::Inactive,
        }
    }

    /// The turn activity of one exact live session actor.
    pub fn live(watch: meerkat_session::SessionActivityWatch) -> Self {
        Self {
            source: MemberSessionActivitySource::Session(watch),
        }
    }

    /// Turn activity published by a service that keeps its own per-session
    /// flag (`true` while a turn is active). A closed channel reads as no
    /// active turn.
    pub fn from_active_flag(active: tokio::sync::watch::Receiver<bool>) -> Self {
        Self {
            source: MemberSessionActivitySource::ActiveFlag(active),
        }
    }

    /// Whether the session's turn is active as last published.
    pub fn is_active(&self) -> bool {
        match &self.source {
            MemberSessionActivitySource::Inactive => false,
            MemberSessionActivitySource::Session(watch) => watch.is_active(),
            MemberSessionActivitySource::ActiveFlag(active) => *active.borrow(),
        }
    }

    /// Resolve once the session has no active turn: at once when it already
    /// has none, otherwise when the pinned actor's turn ends or the actor
    /// exits.
    pub async fn wait_inactive(self) {
        match self.source {
            MemberSessionActivitySource::Inactive => {}
            MemberSessionActivitySource::Session(mut watch) => watch.wait_inactive().await,
            MemberSessionActivitySource::ActiveFlag(mut active) => {
                let _closed = active.wait_for(|active| !*active).await;
            }
        }
    }
}

/// What a member's session service observed about the controller route of
/// one exact live actor, from the client that actor actually pinned.
///
/// Only the bounded report leaves the service: never the client, and no other
/// client is constructed, probed or called to make it. The report is an
/// observation, not permission or proof of future credential currentness:
/// ordinary admission and use checks stay authoritative. `Unavailable` and
/// `Unsupported` are typed answers, never a substituted key or a permissive
/// default; a host that requires the route refuses them itself.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControllerRouteObservation {
    /// The route report of the client the actor pinned: observed bounded
    /// facts, not permission or credential currentness.
    Reported(meerkat::controller_route::ControllerRouteReport),
    /// The actor pinned no controller client with coherent route facts for
    /// its selection (for example a custom builder or client without them).
    Unavailable,
    /// The member's session service cannot pin its actors' controllers.
    Unsupported,
}

#[cfg(not(target_arch = "wasm32"))]
impl ControllerRouteObservation {
    /// The report, when one was observed.
    pub fn report(&self) -> Option<&meerkat::controller_route::ControllerRouteReport> {
        match self {
            Self::Reported(report) => Some(report),
            Self::Unavailable | Self::Unsupported => None,
        }
    }

    /// The observation of one exact actor's pin: its client's report, or
    /// `Unavailable` when the client has no coherent route facts or the
    /// still-live actor answered that its agent pins no controller client.
    /// Any other failure (a lost, replaced or retiring actor) stays an error.
    fn from_pinned(
        pinned: Result<meerkat_core::ControllerModelClient, SessionError>,
        actor: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<Self, SessionError> {
        match pinned {
            Ok(client) => Ok(meerkat::controller_route::controller_route_report(&client)
                .map_or(Self::Unavailable, Self::Reported)),
            Err(SessionError::Agent(meerkat_core::error::AgentError::OperationRefused {
                refusal,
            })) if refusal.kind()
                == meerkat_core::authorization::OperationRefusalKind::MalformedFacts
                && actor.is_live() =>
            {
                Ok(Self::Unavailable)
            }
            Err(error) => Err(error),
        }
    }
}

/// What [`MobSessionService::provisional_tail_stands`] answers by default: a
/// service that keeps no durable sessions holds no tail, and one that reports
/// persistent sessions without forwarding the check refuses it.
pub(crate) fn provisional_tail_stands_unforwarded(
    supports_persistent_sessions: bool,
    session_id: &SessionId,
) -> Result<bool, SessionError> {
    if !supports_persistent_sessions {
        return Ok(false);
    }
    Err(SessionError::Unsupported(format!(
        "session {session_id}: this session service keeps durable sessions but does not \
         forward the durable tail presence check (MobSessionService::provisional_tail_stands), \
         so a resume spawn cannot tell whether a provisional tail stands"
    )))
}

/// Extension trait for session services used by the mob runtime.
///
/// Builds on `SessionServiceCommsExt` from core so mob orchestration can use
/// comms/injector access without per-crate bridge traits.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait MobSessionService:
    SessionServiceCommsExt + SessionServiceControlExt + SessionServiceHistoryExt
{
    /// Test seam: the root of the members' session-scoped comms identities
    /// the mob seats with ([`super::MobBuilder::with_member_comms_identity_root`]).
    /// A test double that builds members' comms runtimes keys each one from
    /// its session's key pair there, as the agent factory does, so a seat's
    /// recorded endpoint and its member's first build agree. Every other
    /// service ignores it.
    #[cfg(test)]
    fn bind_member_comms_identity_root_for_test(&self, _identity_root: &std::path::Path) {}

    /// Where this service's agent builds keep the durable comms identity
    /// (the key pair) of each member session they build with session-scoped
    /// comms ([`meerkat_core::SessionCommsIdentityRoot`]). A dormant seat
    /// ([`crate::MobHandle::seat_dormant_members`],
    /// [`crate::MobHandle::rotate_member`]) records a member's endpoint from
    /// the key there, before the member's first build, unless the host
    /// declared the members' comms source itself
    /// ([`super::MobBuilder::with_member_comms_identity_root`],
    /// [`super::MobBuilder::with_network_member_comms`]). A service that
    /// reports no durable root seats no inproc member unless the host
    /// declares one: the seat is refused typed, never taken from another
    /// root.
    ///
    /// REQUIRED, deliberately without a default: a wrapper forwards the
    /// service it wraps, so the report is the root the builds actually use.
    /// A default would let a wrapper drop it, and a seat would then record an
    /// endpoint from a key the member's first build never loads, which that
    /// build's wake refuses.
    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot;

    /// Wait until every actor removed for `session_id` has exited. An
    /// ordinary removed-actor exit joins the release of what its agent owned
    /// (its MCP router's own surface lineages); an aborted or panicked one
    /// only drops it. Call it with no runtime boundary held.
    /// Services without actors have nothing to wait for.
    async fn await_removed_actor_exit(&self, _session_id: &SessionId) {}

    /// One read of the removed session actors this service still retains:
    /// the session of each whose task has not finished, and how many were
    /// ever retained (a count that only grows). It waits for nothing and
    /// changes nothing.
    ///
    /// `None` is the default and means THIS SERVICE CANNOT ANSWER; it is
    /// never "nothing pending". A mob over a service that answers `None`
    /// cannot be observed idle. A wrapper forwards the read to the service
    /// it wraps, as it forwards [`Self::await_removed_actor_exit`]; a
    /// service that keeps no session actor task answers an empty read.
    ///
    /// Provisional: an observation-only read for a host's idle observation.
    /// Not a stable contract; it may change or be removed in any release.
    #[doc(hidden)]
    fn removed_actor_exits_read(&self) -> Option<meerkat_session::RemovedActorExitsRead> {
        None
    }

    /// The turn owner must deliver the current run's process evidence
    /// when restarting from inputs. A wrapper forwards this to that owner.
    async fn require_input_resume(
        &self,
        _session_id: &meerkat_core::SessionId,
        _run_id: &meerkat_core::RunId,
    ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
        Err(meerkat_core::lifecycle::CoreExecutorError::Stopped)
    }

    /// Record a typed system notice in the live session's durable transcript
    /// without a turn (no model call). The caller holds the runtime
    /// turn-finalization boundary and the actor is idle. Services without
    /// durable sessions keep the default, and the runtime keeps the notice
    /// owed for a later materialization.
    async fn append_system_notice_under_runtime_turn_boundary(
        &self,
        _session_id: &SessionId,
        _record: meerkat_core::types::SystemNoticeRecord,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "typed system-notice append is not supported by this session service".to_string(),
        ))
    }

    /// Append one typed instruction activation to the live session's durable
    /// transcript while the caller holds the runtime turn-finalization
    /// boundary (see [`crate::MobHandle::activate_member_instruction`]).
    /// Keyed by the request's activation identity: re-applying the effective
    /// activation is `InstructionActivationMutation::Duplicate`, never a
    /// second System row.
    ///
    /// The default is a typed refusal, never a silent success: a decorator
    /// that does not forward this method must not drop activations quietly.
    /// Every production wrapper over a durable owner forwards it explicitly.
    async fn activate_instruction_under_runtime_turn_boundary(
        &self,
        _session_id: &SessionId,
        _request: meerkat_core::InstructionActivationRequest,
        _write_fence: Option<Arc<dyn meerkat_runtime::RuntimeStoreWriteFence>>,
    ) -> Result<meerkat_core::InstructionActivationMutation, SessionError> {
        Err(SessionError::Unsupported(
            "instruction activation is not supported by this session service".to_string(),
        ))
    }

    /// Record a mob member's operator-instruction snapshot in the member's
    /// session, as MobMachine authorized it
    /// ([`crate::MemberInstructionDelivery`], which only the mob runtime
    /// mints): through the session's actor while it is live, store-only
    /// under its hosting claim while it is dormant, never waking,
    /// registering or materializing it. A generation the session already
    /// recorded answers "already recorded" and writes nothing. A target the
    /// session's own host wrote before the mob seated it (an attach) becomes
    /// the mob's with this snapshot; another mob's target is refused.
    ///
    /// The default is a typed refusal, never a silent success: a decorator
    /// that does not forward it blocks its members' deliveries visibly
    /// (`durability_unavailable`). Every production wrapper over a durable
    /// owner forwards it.
    async fn record_member_instruction_target(
        self: Arc<Self>,
        delivery: crate::operator_instruction::MemberInstructionDelivery,
    ) -> Result<
        meerkat_core::InstructionRecordReceipt,
        meerkat_core::service::SessionInstructionError,
    > {
        let _ = delivery;
        Err(meerkat_core::service::SessionInstructionError::DurabilityUnavailable)
    }

    /// Release a retiring member's session target on behalf of its mob, as
    /// MobMachine authorized it ([`crate::MemberInstructionRelease`]): the
    /// target empties and is unowned, so a mob's later record can own it.
    /// The session's host cannot: the member binding a mob stamps is never
    /// cleared, so the host's writes and adoption stay refused
    /// (`owned_by_mob`). Never wakes the session. A target no owner holds
    /// answers "already unowned"; another owner's target is refused.
    async fn release_member_instruction_target(
        self: Arc<Self>,
        release: crate::operator_instruction::MemberInstructionRelease,
    ) -> Result<
        meerkat_core::InstructionReleaseDisposition,
        meerkat_core::service::SessionInstructionError,
    > {
        let _ = release;
        Err(meerkat_core::service::SessionInstructionError::DurabilityUnavailable)
    }

    /// Read member sessions' committed operator-instruction state (each
    /// one's recorded target and the slots its own entry rows put in effect)
    /// without materializing them, one answer per id in order. A mob's
    /// status read asks for one page of its members at once, so a service
    /// resolves each model's lowering once per page.
    async fn read_member_instructions(
        &self,
        session_ids: &[SessionId],
    ) -> Vec<
        Result<
            meerkat_core::service::SessionInstructionRead,
            meerkat_core::service::SessionInstructionError,
        >,
    > {
        session_ids
            .iter()
            .map(|_| Err(meerkat_core::service::SessionInstructionError::DurabilityUnavailable))
            .collect()
    }

    /// Read a member session's committed product-guidance state (where the
    /// session stands with each guidance the product gives it) without
    /// materializing it.
    async fn read_member_guidance(
        &self,
        session_id: &SessionId,
    ) -> Result<
        meerkat_core::service::SessionGuidanceRead,
        meerkat_core::service::SessionGuidanceReadError,
    > {
        let _ = session_id;
        Err(meerkat_core::service::SessionGuidanceReadError::DurabilityUnavailable)
    }

    /// Stamp the member binding a dormant resume seat implies on the seat's
    /// stored session, store-only, before the seat commits
    /// (`PersistentSessionService::bind_seated_member_session`):
    /// a session that names no member binding (its host's own) becomes the
    /// member's at the seat, without a wake, so its host's
    /// operator-instruction writes are refused from then on and the mob's
    /// first snapshot takes over the target its host wrote before. A dormant
    /// seat asks it only for a resume seat whose session names no binding.
    ///
    /// The default is a typed refusal, never a silent success: a wrapper over
    /// a durable session owner must forward it, or its dormant resume seats
    /// over such a session are refused.
    async fn bind_seated_member_session(
        &self,
        session_id: &SessionId,
        mob_id: &str,
        member: &str,
    ) -> Result<(), SessionError> {
        let _ = (session_id, mob_id, member);
        Err(SessionError::Unsupported(
            "this session service binds no dormant seat's member session; a wrapper must \
             forward bind_seated_member_session"
                .to_string(),
        ))
    }

    /// Commit one provider-final client-delegation transcript through the
    /// canonical session actor, SessionDocument authority, and runtime-backed
    /// persistent projection.
    ///
    /// The provider observation is not executor authority. Only the sealed
    /// evidence returned by this method may be reconciled by the live runtime
    /// before any delegated model or tool work starts.
    async fn commit_live_delegation_final_transcript(
        &self,
        machine: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: meerkat_core::RealtimeTranscriptEvent,
    ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError>;

    /// [`Self::commit_live_delegation_final_transcript`] that waits at most
    /// `bound` for the canonical session's turn-finalization boundary and
    /// reports `SourceBusy` instead of blocking behind a running member turn.
    ///
    /// REQUIRED, deliberately without a default, for the same reason as
    /// [`Self::fork_persisted_session_at_turn_boundary`]: the persistent owner
    /// hands the boundary it waited for straight into its commit, and every
    /// wrapper must forward this method as one contract. A default that
    /// acquired the boundary here and then called the unbounded commit would
    /// self-deadlock on the owner's non-reentrant gate. The bound covers only
    /// the boundary wait; a commit that won the boundary always completes.
    async fn commit_live_delegation_final_transcript_at_turn_boundary(
        &self,
        machine: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: meerkat_core::RealtimeTranscriptEvent,
        bound: std::time::Duration,
    ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError>;

    /// [`Self::commit_live_delegation_final_transcript_at_turn_boundary`] for
    /// a delegation that re-presents user rows the live transcript already
    /// committed: the rows are verified and none is appended.
    async fn commit_live_delegation_represented_transcript_at_turn_boundary(
        &self,
        _machine: &meerkat_runtime::MeerkatMachine,
        _session_id: &SessionId,
        _provisional: meerkat_core::ProvisionalLiveHandoff,
        _final_event: meerkat_core::RealtimeTranscriptEvent,
        _represented: Vec<meerkat_core::RepresentedLiveUserRow>,
        _bound: std::time::Duration,
    ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError> {
        Err(SessionError::Unsupported(
            "live delegation re-presentation requires a runtime-backed persistent session service"
                .into(),
        ))
    }

    /// Validate the exact current durable member's bridge policy and isolated
    /// client capability before any live channel/provider open.
    #[cfg(feature = "openai-live")]
    async fn validate_live_bridge_member_eligibility(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "session service cannot preflight live bridge member eligibility".into(),
        ))
    }

    /// Capture one exact live actor Session clone before bridge admission.
    ///
    /// The returned opaque snapshot owns the revision later sealed by the
    /// machine. Callers must retain and execute this identical clone; a
    /// post-admission re-read is forbidden because full-duplex input may have
    /// advanced the actor in between.
    #[cfg(feature = "openai-live")]
    async fn capture_live_bridge_execution_snapshot(
        &self,
        session_id: &SessionId,
        agent_identity: &str,
    ) -> Result<super::LiveBridgeExecutionSnapshot, SessionError> {
        let _ = (session_id, agent_identity);
        Err(SessionError::Unsupported(
            "session service cannot capture an exact live bridge execution snapshot".into(),
        ))
    }

    /// Start one accepted noncommitting operation on the already-materialized
    /// durable member's session actor.
    #[cfg(feature = "openai-live")]
    async fn start_live_bridge_member_operation(
        &self,
        _request: super::LiveBridgeOperationRequest,
        _cancellation: super::LiveBridgeOperationCancellationSignal,
    ) -> Result<super::LiveBridgeOperationTerminalFuture, super::LiveBridgeOperationStartError>
    {
        Err(super::LiveBridgeOperationStartError::Unavailable)
    }

    /// Expose this service as the source runtime for source-owned
    /// forked-participant capabilities, when it can be one.
    ///
    /// The seam is deliberately an accessor rather than a supertrait: a
    /// session service that cannot prove sanitized execution evidence and take
    /// a planned complete-boundary fork must not be able to claim capability
    /// source authority just by being a session service. Absence is the honest
    /// realization, not a degraded fallback.
    fn forked_participant_source_runtime(
        self: Arc<Self>,
    ) -> Option<Arc<dyn crate::forked_participant::ForkedParticipantSourceRuntime>> {
        None
    }

    /// Create while the caller already owns this session's stable runtime-turn
    /// finalization boundary. Persistent implementations override this to use
    /// their non-reentrant boundary-aware admission seam; simple/mock services
    /// may use ordinary creation because they have no nested boundary owner.
    async fn create_session_under_runtime_turn_boundary(
        &self,
        req: meerkat_core::service::CreateSessionRequest,
    ) -> Result<meerkat_core::RunResult, SessionError>;

    /// Create while B is held and publish the exact live actor incarnation as
    /// soon as registry insertion succeeds. Every service that exposes a
    /// runtime adapter must implement this with its actor-owning registry;
    /// registry-less services cannot participate in runtime-backed attachment.
    async fn create_session_with_actor_witness_under_runtime_turn_boundary(
        &self,
        _req: meerkat_core::service::CreateSessionRequest,
        _resume_preparation: Option<SessionResumePreparationReceipt>,
        _actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        Err(SessionError::Unsupported(
            "session service cannot publish exact actor identity during boundary-owned create"
                .into(),
        ))
    }

    #[cfg(feature = "runtime-adapter")]
    async fn create_session_with_machine_archived_resume_authority(
        &self,
        _req: meerkat_core::service::CreateSessionRequest,
        _authorization: meerkat_runtime::ArchivedSessionActorMaterializationAuthorization,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        Err(SessionError::Unsupported(
            "session service does not support machine-authorized archived resume".into(),
        ))
    }

    #[cfg(feature = "runtime-adapter")]
    async fn create_session_with_machine_archived_resume_authority_under_runtime_turn_boundary(
        &self,
        _req: meerkat_core::service::CreateSessionRequest,
        _authorization: meerkat_runtime::ArchivedSessionActorMaterializationAuthorization,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        Err(SessionError::Unsupported(
            "session service does not support boundary-owned machine-authorized archived resume"
                .into(),
        ))
    }

    #[cfg(feature = "runtime-adapter")]
    async fn create_session_with_machine_archived_resume_authority_and_actor_witness_under_runtime_turn_boundary(
        &self,
        _req: meerkat_core::service::CreateSessionRequest,
        _authorization: meerkat_runtime::ArchivedSessionActorMaterializationAuthorization,
        _resume_preparation: SessionResumePreparationReceipt,
        _actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        Err(SessionError::Unsupported(
            "session service does not support exact-actor boundary-owned machine-authorized archived resume"
                .into(),
        ))
    }

    #[cfg(feature = "runtime-adapter")]
    async fn authorize_revivable_retired_session(
        &self,
        _session_id: &SessionId,
        _authority: meerkat_runtime::PreparedArchivedResumeCommitLease,
    ) -> Result<meerkat_runtime::AuthorizedArchivedResumeCommitLease, SessionError> {
        Err(SessionError::Unsupported(
            "session service does not support exact retired-session authorization".into(),
        ))
    }
    /// Subscribe to session-wide events regardless of triggering interaction.
    async fn subscribe_session_events(
        &self,
        session_id: &SessionId,
    ) -> Result<EventStream, StreamError> {
        <Self as SessionService>::subscribe_session_events(self, session_id).await
    }

    /// Subscribe to a member session's events starting at a typed cursor,
    /// together with the exact live actor incarnation the stream belongs to
    /// when the service knows it.
    ///
    /// Decorators must forward this. The default names no actor witness: a
    /// live cursor keeps [`Self::subscribe_session_events`], and a replaying
    /// cursor delegates to `SessionService::subscribe_session_events_from`,
    /// whose own default refuses it as `ReplayUnsupported`.
    async fn subscribe_agent_session_events_from(
        &self,
        session_id: &SessionId,
        cursor: meerkat_core::comms::SessionEventCursor,
    ) -> Result<AgentEventSubscription, StreamError> {
        if cursor == meerkat_core::comms::SessionEventCursor::Live {
            return Ok(AgentEventSubscription::without_actor(
                None,
                MobSessionService::subscribe_session_events(self, session_id).await?,
            ));
        }
        <Self as SessionService>::subscribe_session_events_from(self, session_id, cursor)
            .await
            .map(AgentEventSubscription::from)
    }

    /// The exact live actor this host can still attest as a standalone mint.
    /// A service with no such evidence answers `None`, never a conclusion from
    /// an empty roster. Decorators forward the inner service's read. Neither
    /// the service nor a decorator may queue a command on the calling actor.
    async fn standalone_tool_caller_actor(
        &self,
        _session_id: &SessionId,
    ) -> Option<meerkat_session::LiveSessionActorWitness> {
        None
    }

    /// Whether this service satisfies the persistent-session contract required
    /// by REQ-MOB-030.
    fn supports_persistent_sessions(&self) -> bool {
        false
    }

    /// Whether a durable worker profile (`durable = true`) can spawn its
    /// members on this service: their sessions must outlive the process, so
    /// a host can re-attach the worker and resume its run after a restart. A
    /// mob whose service answers `false` refuses such a spawn with
    /// [`crate::MobError::NonDurableService`] before anything exists. Only the
    /// durable-profile spawn checks read this.
    ///
    /// The default is [`Self::supports_persistent_sessions`]. A host that runs
    /// a persistent session service over stores that do not outlive the
    /// process (in-memory stores) keeps that contract for everything else and
    /// answers `false` here. A wrapper around another service should forward
    /// this method, or the wrapped service's answer is lost.
    fn keeps_durable_member_sessions(&self) -> bool {
        self.supports_persistent_sessions()
    }

    /// Cost contract for exact persisted-session authority observation.
    fn persisted_session_authority_read_cost(&self) -> PersistedSessionAuthorityReadCost {
        PersistedSessionAuthorityReadCost::Unsupported
    }

    /// Observe the runtime store's exact committed session boundary.
    ///
    /// The default is an explicit refusal: implementations must never silently
    /// derive this authority from a Session body or projection-store row.
    async fn observe_persisted_session_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<crate::identity::IdentitySessionStoreAuthority>, SessionError> {
        Err(SessionError::Unsupported(format!(
            "session service cannot observe exact persisted authority for {session_id}"
        )))
    }

    /// Subscribe to the session's turn activity: the typed signal a mob stop
    /// awaits, after interrupting the session, to learn that its turn has
    /// ended. A session with no live actor is [`MemberSessionActivity::inactive`].
    ///
    /// Required, so a service cannot silently lack it: a stop has no other
    /// way to observe the end of a turn without polling.
    async fn subscribe_session_activity(
        &self,
        session_id: &SessionId,
    ) -> Result<MemberSessionActivity, SessionError>;

    /// Mechanical presence of the live session actor, without exporting its
    /// document or reconciling durable authority. Health/revival uses this
    /// process-carrier witness so an actor busy inside a provider turn cannot
    /// block observation or be mistaken for dead state, and the lift of a
    /// stopped mob reads it to bind a member whose registration already
    /// serves its binding without the lanes the member's run holds.
    ///
    /// The default answers from [`SessionService::has_live_session`], which
    /// classifies durable authority instead. Both stock services override it
    /// with the mechanical witness; a host's own `MobSessionService` wrapper
    /// should forward it to the service it wraps, or those callers fall back
    /// to that classification.
    async fn live_session_actor_registered(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        <Self as SessionService>::has_live_session(self, session_id).await
    }

    /// Whether `session_id`'s session task ended with the runtime it ran on:
    /// the host's runtime, stopped in the middle of a turn or while the
    /// session was idle. A service that keeps durable runtime state then
    /// degrades the session's registration to require a cold reload from
    /// durable state and answers `true`, so the runtime loop serving the
    /// session writes nothing more for it, and the caller fails the work it
    /// was about to do without recording it as failed. A member's runtime
    /// executor asks it before the steps it runs ahead of the turn that need
    /// the live actor (a per-turn LLM reconfigure, the realization of a
    /// committed model-routing handoff).
    ///
    /// The default answers `false`. The stock persistent service overrides
    /// it; a host's own `MobSessionService` wrapper should forward it to the
    /// service it wraps, or a member of a stopped host runtime can have such
    /// a step fail and record the input it was serving as a failed run.
    async fn runtime_turn_lost_its_host_runtime(
        &self,
        _session_id: &SessionId,
        _run_id: Option<&meerkat_core::lifecycle::RunId>,
    ) -> bool {
        false
    }

    /// Standalone turn execution with an owner-issued admission notification,
    /// separate from the returned terminal result. Send only after generated
    /// admission and command handoff, never merely after spawning a task.
    async fn start_turn_with_admission_notification(
        &self,
        _session_id: &SessionId,
        _req: meerkat_core::service::StartTurnRequest,
        _admitted: tokio::sync::oneshot::Sender<()>,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        Err(SessionError::Unsupported(
            "session service cannot acknowledge standalone turn admission".to_string(),
        ))
    }

    #[cfg(feature = "runtime-adapter")]
    fn acquire_runtime_adapter(
        &self,
        explicit: Option<Arc<meerkat_runtime::MeerkatMachine>>,
    ) -> Result<Option<Arc<meerkat_runtime::MeerkatMachine>>, meerkat_runtime::RuntimeDriverError>
    {
        Ok(explicit)
    }

    /// Whether this service implements the runtime-owned turn application
    /// boundary used by [`MeerkatMachine`](meerkat_runtime::MeerkatMachine). Merely exposing a runtime adapter
    /// is not sufficient: some hosts use that adapter only for lifecycle or
    /// comms authority and still execute turns through the direct
    /// [`SessionService::start_turn`] path.
    ///
    /// Per-turn LLM identity overrides are legal only when this capability is
    /// true, because the executor must apply the identity immediately before
    /// the exact admitted turn runs.
    #[cfg(feature = "runtime-adapter")]
    fn supports_runtime_turn_apply(&self) -> bool {
        false
    }

    /// Apply a live hard cancel after `MeerkatMachine` accepts the cancel command.
    ///
    /// The machine has ALREADY admitted the interrupt when this runs — the
    /// implementation applies it to the LIVE agent (e.g. the ephemeral
    /// session task's interrupt slot) and returns. It must NOT call back
    /// into `MeerkatMachine::hard_cancel_current_run`: this method executes
    /// inside the machine's interrupt dispatch, so re-entering the machine
    /// forms a dispatch ring (deadlock or unbounded recursion).
    #[cfg(feature = "runtime-adapter")]
    async fn interrupt_with_machine_authority(
        &self,
        session_id: &SessionId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(format!(
            "interrupt for runtime-backed mob session {session_id} must be implemented by the machine-owned session service"
        )))
    }

    /// Apply a live hard cancel to one exact run after machine admission.
    /// Implementations must return `false` for a stale run and must never
    /// widen the request to the ambient successor.
    #[cfg(feature = "runtime-adapter")]
    async fn interrupt_run_with_machine_authority(
        &self,
        session_id: &SessionId,
        _expected_run_id: &RunId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<bool, SessionError> {
        Err(SessionError::Unsupported(format!(
            "exact-run interrupt for runtime-backed mob session {session_id} must be implemented by the machine-owned session service"
        )))
    }

    /// Suspend one exact run for a graceful requeue stop after machine
    /// admission: the turn is dropped as a hard cancel drops it, and the run
    /// ends with no terminal and no closing write, so the next start resumes
    /// it. `false` for a stale run, and by default: a service that cannot
    /// suspend leaves the stop to hard-cancel the run.
    #[cfg(feature = "runtime-adapter")]
    async fn suspend_run_with_machine_authority(
        &self,
        _session_id: &SessionId,
        _expected_run_id: &RunId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<bool, SessionError> {
        Ok(false)
    }

    /// Apply a live cooperative boundary cancel after `MeerkatMachine` accepts the command.
    ///
    /// The machine has ALREADY admitted the cancel when this runs — the
    /// implementation applies it to the LIVE agent (e.g. the ephemeral
    /// session task's cancel-after-boundary channel) and returns. It must
    /// NOT call back into `MeerkatMachine::cancel_after_boundary`: this
    /// method executes inside the machine's boundary-cancel dispatch, so
    /// re-entering the machine forms a dispatch ring (the machine's
    /// `boundary_cancel_dispatch_pending` fact bounds it to one extra lap,
    /// but the re-entrant lap is still a contract violation).
    #[cfg(feature = "runtime-adapter")]
    async fn cancel_after_boundary_with_machine_authority(
        &self,
        session_id: &SessionId,
        _expected_run_id: &RunId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(format!(
            "cancel_after_boundary for runtime-backed mob session {session_id} must be implemented by the machine-owned session service"
        )))
    }

    /// Apply a queued attachment-local cooperative cancel using explicit
    /// current-run semantics. Cloneable boundary handles must use the exact-run
    /// method above.
    #[cfg(feature = "runtime-adapter")]
    async fn cancel_current_after_boundary_with_machine_authority(
        &self,
        session_id: &SessionId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(format!(
            "current-run cancel_after_boundary for runtime-backed mob session {session_id} must be implemented by the machine-owned session service"
        )))
    }

    async fn execution_snapshot(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<AgentExecutionSnapshot>, SessionError> {
        Ok(None)
    }

    /// Read-only preview and token count for a member status read.
    ///
    /// Member status reads run concurrently with the member's own turns, so
    /// this observation must never queue behind the member's session task,
    /// never write, and never run durable reconciliation (rewrite-audit
    /// replay, finalization). Implementations serve the live session's
    /// published state when it is live and the committed durable head
    /// otherwise.
    ///
    /// There is no default: every implementor chooses where the view comes
    /// from.
    ///
    /// - **A wrapper over a persistent service MUST forward this method to
    ///   the inner service.** Serving it from `SessionService::read` instead
    ///   would wait on the member's running turn (a persistent service's
    ///   `read` arbitrates durable authority through the session task): every
    ///   status read of a busy member would end at the observation deadline
    ///   with `preview_unavailable = observation_deadline`, and each such read
    ///   would keep one unit of the mob's member-status capacity until the
    ///   turn ends or the read is orphaned at the 30 s drain ceiling, so while
    ///   as many members as that capacity (16) run turns, every status read in
    ///   the mob, live members included, would be refused with
    ///   `observation_lane_saturated` for up to that ceiling.
    /// - A service whose sessions live in process memory, whose `read` is
    ///   exactly its published live state, calls
    ///   [`observe_member_status_view_via_read`].
    async fn observe_member_status_view(
        &self,
        session_id: &SessionId,
    ) -> Result<MemberStatusSessionView, SessionError>;

    /// Body-free observation of this session's durable transcript source,
    /// for live readiness and the live open's source check.
    ///
    /// Answered from the session authority row, the catalog entry, and the
    /// lifecycle row only: no body read or decode, no recovery gate, no
    /// turn-finalization guard, and no queueing behind the member's session
    /// task. A readiness poll therefore stays fast while the member runs a
    /// turn, while recovery holds the session, or when its body is large.
    ///
    /// REQUIRED, deliberately without a default: a default composed from
    /// [`Self::load_persisted_session`] would reintroduce the full body load
    /// this seam exists to avoid, and a wrapper that fell back to it would
    /// silently make every readiness poll a whole-transcript read. **A wrapper
    /// over another service MUST forward this method to the inner service.**
    /// Services whose sessions live only in process memory call
    /// [`observe_live_durable_source_via_projection_visibility`].
    async fn observe_live_durable_source(
        &self,
        session_id: &SessionId,
    ) -> Result<LiveDurableSourceObservation, SessionError>;

    async fn tool_scope_snapshot(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<ToolScopeSnapshot>, SessionError> {
        Ok(None)
    }

    /// The visible tool names of the live session `session_id` at a fork
    /// boundary, for the fork child's notice, read without waiting on a
    /// running turn ([`meerkat_core::fork_notice::ForkSeedSourceTools`]). A
    /// service that cannot report them answers that the source was not live;
    /// a decorator forwards it to the service it wraps.
    async fn fork_source_tools(
        &self,
        _session_id: &SessionId,
    ) -> meerkat_core::fork_notice::ForkSeedSourceTools {
        meerkat_core::fork_notice::ForkSeedSourceTools::NotRead {
            reason: meerkat_core::fork_notice::ForkToolsNotComparedReason::SourceNotLive,
        }
    }

    /// How the live session's next model request projects its tool catalog
    /// ([`meerkat_core::ToolCatalogView`]). `None` when this service cannot
    /// report it.
    async fn tool_catalog_view(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<meerkat_core::ToolCatalogView>, SessionError> {
        Ok(None)
    }

    /// The live session's actual visible tool definitions, as its built
    /// agent owns them. `None` when this service cannot report them.
    async fn live_visible_tool_defs(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<Vec<meerkat_core::ToolDef>>, SessionError> {
        Ok(None)
    }

    async fn external_tool_surface_snapshot(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<ExternalToolSurfaceSnapshot>, SessionError> {
        Ok(None)
    }

    async fn peer_ingress_runtime_snapshot(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<PeerIngressRuntimeSnapshot>, SessionError> {
        Ok(None)
    }

    /// Whether the mob archive authority owns this session's durable record.
    ///
    /// Disposal routes on this fact: owned sessions archive through the mob
    /// authority (where a mid-archive record loss stays a fail-closed
    /// split-state error), while sessions adopted from a host-owned store
    /// (`MemberLaunchMode::Resume` over a service the mob does not own, e.g.
    /// an embedder's console sessions) retire their runtime and release the
    /// binding without touching the authority — archiving a session the mob
    /// never owned is not this mob's to perform.
    ///
    /// Default `true`: a service without a durable read seam claims every
    /// session it is asked about, preserving the fail-closed archive path.
    /// Persistent services override this with a real store read.
    async fn session_known_to_archive_authority(
        &self,
        _session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        Ok(true)
    }

    /// Whether a listed session belongs to the given mob for reconciliation.
    ///
    /// Default: `false`. The wave-a demolition removed the comms-name matching
    /// probe; wave-c was intended to land a runtime-aware replacement but did
    /// not, so this remains a no-op default. Persistent services may override
    /// to implement real reconciliation; the ephemeral default treats no
    /// listed session as "belongs to mob".
    async fn session_belongs_to_mob(
        &self,
        _session_id: &SessionId,
        _mob_id: &crate::ids::MobId,
    ) -> bool {
        false
    }

    /// Load the persisted session snapshot when available.
    ///
    /// Default: `Ok(None)`. Matches the pre-demolition behavior where services
    /// without durable persistence returned no snapshot, letting callers treat
    /// the session as missing and fall through to recreate-from-roster paths.
    async fn load_persisted_session(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<Session>, SessionError> {
        Ok(None)
    }

    /// [`Self::load_persisted_session`] for a reader that serves the
    /// session's committed snapshot while the session's own durable run
    /// holds a provisional tail ahead of it, where the strict read refuses
    /// the boundary (a running member, a fork source mid-turn).
    ///
    /// For readers only: the snapshot proves nothing about the tail, so a
    /// caller that decides about a tail (presence, a settle, a resume) keeps
    /// [`Self::load_persisted_session`], which stays strict.
    ///
    /// Default: the strict read. Durable services override it with their
    /// tolerant committed read and the same archived-as-absent rule.
    async fn load_persisted_session_tolerating_tail(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Session>, SessionError> {
        self.load_persisted_session(session_id).await
    }

    /// Whether a provisional durable tail stands for `session_id`: round
    /// commits of a run whose runtime boundary has not committed, ahead of
    /// the committed snapshot. Read without writing or settling anything and
    /// without waiting on a running turn
    /// (`PersistentSessionService::provisional_tail_stands`).
    ///
    /// A resume spawn asks it before anything that could complete such a
    /// tail on a session no live actor hosts: the resume's verdict would. A
    /// WholeBlob tail never makes the strict [`Self::load_persisted_session`]
    /// refuse, so this is how the spawn sees one.
    ///
    /// Default: a service that keeps no durable sessions holds no tail
    /// (`Ok(false)`). A service that reports persistent sessions
    /// ([`Self::supports_persistent_sessions`]) without overriding this
    /// refuses with [`SessionError::Unsupported`], so a wrapper around a
    /// persistent service that does not forward it refuses the resume spawn
    /// visibly instead of skipping the check. Such a wrapper must forward it.
    async fn provisional_tail_stands(&self, session_id: &SessionId) -> Result<bool, SessionError> {
        provisional_tail_stands_unforwarded(self.supports_persistent_sessions(), session_id)
    }

    /// Persist a transcript fork for a concrete new mob identity.
    ///
    /// Durable services override this with their store-owned fork authority.
    /// The target binding is applied before child commit so the ordinary
    /// resume pipeline can validate, rather than invent, the child identity.
    async fn fork_persisted_session(
        &self,
        _source_session_id: &SessionId,
        _message_count: Option<usize>,
        _tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
        _target: meerkat_core::DurableSessionForkTarget,
    ) -> Result<meerkat_core::SessionForkResult, SessionError> {
        Err(durable_fork_unsupported())
    }

    /// Wait, bounded, for the source's turn-finalization boundary and cut a
    /// durable fork while still holding it.
    ///
    /// REQUIRED, deliberately without a default: the persistent owner
    /// (`PersistentSessionService::fork_durable_session_at_turn_boundary`)
    /// hands the boundary it waited for straight into its fork, which is what
    /// closes the race with a runtime lap queued behind the wait. Every
    /// wrapper (the RPC gateway, the CLI, test doubles) must forward this
    /// method to its inner service as one contract. A default body that
    /// acquires the boundary through
    /// [`Self::acquire_runtime_turn_finalization_guard`] and then calls
    /// [`Self::fork_persisted_session`] self-deadlocks on every wrapper over
    /// the persistent owner, because the owner's fork re-acquires that same
    /// non-reentrant boundary, and it does so outside any bound (S97,
    /// 2026-09-22). `bound` covers the boundary wait and the recovery-gate
    /// admission that follows it, not the fork's store IO.
    async fn fork_persisted_session_at_turn_boundary(
        &self,
        source_session_id: &SessionId,
        message_count: Option<usize>,
        tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
        target: meerkat_core::DurableSessionForkTarget,
        bound: std::time::Duration,
    ) -> Result<meerkat_core::DurableForkAtTurnBoundary, SessionError>;

    /// Decide, before anything is recorded, every refusal a member rewind
    /// fork can answer, and return the evidence the planned child must
    /// show.
    ///
    /// Only the mob runtime can build the argument ([`MemberRewindFork`]),
    /// so only the mob runtime asks; an implementation reads what is asked
    /// from [`MemberRewindFork::request`].
    ///
    /// The durable owner runs the fork's own checks on a clone of the
    /// planned prefix and writes no session row: first that the source is
    /// the member's session (a session of another member, of no member, or
    /// without session metadata is answered as a session that does not
    /// exist, before the busy answer and before anything of it is read or
    /// repaired), then the busy guard once, a pending input boundary,
    /// the complete boundary, the inherited instruction policy, the
    /// source's comms name, and the blob preflight. The evidence's digest
    /// is over the prefix as the child will commit it.
    ///
    /// The default refuses as a durable fork does: a service without
    /// durable transcript fork authority forks nothing. A wrapper around a
    /// durable owner must forward this method and the three below.
    async fn preflight_member_rewind_fork(
        &self,
        _fork: &MemberRewindFork,
    ) -> Result<meerkat_core::service::MemberRewindForkEvidence, SessionError> {
        Err(durable_fork_unsupported())
    }

    /// Fork a member's own session into the child session id its mob
    /// reserved, born bound to the same member, and return what the
    /// committed child shows.
    ///
    /// A planned child that already exists is returned as it is, without
    /// reading the source, so a retried fork reaches the same child. The
    /// durable owner looks for the child under the source's busy guard,
    /// the guard its fork runs under: of two calls for one planned child
    /// the second waits for the first for at most one second, then
    /// observes the child the first committed and never forks over it;
    /// when the wait runs out it answers busy and forks nothing. Only a
    /// child bound to the fork's member is returned: any other session
    /// under the planned child id is answered as a session that does not
    /// exist and is left as it is. The caller verifies what is returned
    /// against its record
    /// ([`meerkat_core::service::MemberRewindForkEvidence::verify_child`]).
    /// The fork inherits: the child keeps the source's effective tool
    /// access policy and re-activates the instruction keys effective at the
    /// boundary. It holds no fork seed: its first run delivers no fork
    /// notice.
    async fn fork_member_rewind_child(
        &self,
        _fork: &MemberRewindFork,
    ) -> Result<meerkat_core::service::MemberRewindChildObservation, SessionError> {
        Err(durable_fork_unsupported())
    }

    /// What a planned member rewind fork child shows, or `None` when no
    /// such session exists. Reads the child only, and writes nothing.
    async fn observe_member_rewind_child(
        &self,
        _planned_child_session_id: &SessionId,
    ) -> Result<Option<meerkat_core::service::MemberRewindChildObservation>, SessionError> {
        Err(durable_fork_unsupported())
    }

    /// Read what source resolution needs of an earlier session of a
    /// member's rewind lineage: its length and the digest of its first
    /// `prefix_message_count` messages. The session is read whether or not
    /// it is archived, and no session row is written to it. A session that
    /// is not bound to the member the witness names is answered not found.
    ///
    /// Only the mob runtime can build the witness
    /// ([`MemberRewindLineageWitness`]): the lineage is machine state the
    /// session service cannot see. The read consumes it.
    async fn read_member_rewind_lineage_session(
        &self,
        _witness: MemberRewindLineageWitness,
        _prefix_message_count: usize,
    ) -> Result<meerkat_core::service::MemberRewindLineageRead, SessionError> {
        Err(durable_fork_unsupported())
    }

    /// Load an archived session only for an explicit resume/revival operation.
    /// Ordinary reads remain archive-filtered.
    ///
    /// Eligibility is the canonical durable document terminal FIRST — the
    /// `SessionDocumentMachine` lifecycle terminal owns terminality and the
    /// runtime record is only its realization. The runtime state is then
    /// consulted solely to confirm quiescence, and the admitted set matches
    /// exactly what the downstream revival transaction already accepts
    /// (`revive_archived_session_document_inner`): `Retired`, or a
    /// cold-normalized `Idle`.
    ///
    /// This method previously required `RuntimeState::Retired` and nothing
    /// else. That gate was contract drift: retiring an identity stamps the
    /// archived terminal on the durable document without leaving a `Retired`
    /// runtime record, so an intact `Archived + Idle` document was hidden by
    /// the ordinary loader AND rejected here, then reported as a missing
    /// snapshot. Prefer [`Self::load_session_for_resume`], which distinguishes
    /// "archived but not revivable" from "absent" instead of collapsing both
    /// into `None`.
    async fn load_revivable_retired_session(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<Session>, SessionError> {
        Ok(None)
    }

    /// Typed resume-seam read: never collapses "archived", "absent", and
    /// "archived but not revivable" into one `None`.
    ///
    /// REQUIRED, deliberately without a default: a composed fallback over the
    /// two legacy optional reads can never produce
    /// [`ResumeSessionLoad::ArchivedNotRevivable`], so a persistent
    /// implementation compiling against such a default would silently
    /// misreport archived-but-intact documents as absent. Implementations
    /// whose storage genuinely cannot hold an archived-but-intact document
    /// (in-memory services, test doubles) implement the two-read composition
    /// explicitly, as a statement of that fact.
    async fn load_session_for_resume(
        &self,
        session_id: &SessionId,
    ) -> Result<ResumeSessionLoad, SessionError>;

    /// Capture the exact session authority, catalog entry, and runtime
    /// lifecycle row used by an operational resume verdict in one backend
    /// snapshot. The Session body is deliberately not part of that store
    /// snapshot, so operational materialization brackets its body load with
    /// equal observations. Ephemeral services truthfully return an empty
    /// bundle.
    async fn observe_session_resume_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionResumeAuthority, SessionError>;

    /// Re-observe the store-owned resume authority immediately before an
    /// already-authorized body is handed to actor creation. The caller must
    /// retain its Prepared runtime claim while performing this check, so a
    /// body authorized before preparation cannot be consumed under a later
    /// lifecycle or store revision.
    async fn revalidate_session_resume_authority(
        &self,
        session_id: &SessionId,
        expected: &SessionResumeAuthority,
    ) -> Result<Result<(), SessionResumeRejection>, SessionError> {
        let current = self.observe_session_resume_authority(session_id).await?;
        if &current == expected {
            Ok(Ok(()))
        } else {
            let SessionResumeVerdict::Rejected(rejection) =
                SessionResumeVerdict::authority_changed_during_materialization(session_id, current)
            else {
                unreachable!("authority-change constructor always rejects")
            };
            Ok(Err(rejection))
        }
    }

    /// Operational resume composition: first converge durable-tail authority,
    /// then issue one typed decision over the resulting committed body and
    /// retain the exact observations available from each authority owner.
    /// Downstream heal/resume consumers must use this owner-issued verdict
    /// rather than probing session and runtime stores independently.
    ///
    /// The persistent service's verdict is claim-scoped (#1813): its
    /// preparation (`PersistentSessionService::prepare_committed_boundary_resume`)
    /// takes this runtime owner's hosting claim for the session before it
    /// converges the durable tail, and refuses with
    /// [`SessionError::ServedElsewhere`] or [`SessionError::HostingUnavailable`]
    /// before any recovery. A wrapper that forwards this method inherits that.
    ///
    /// Its convergence commits only between runtime loop laps: once a durable
    /// tail stands, the persistent preparation waits, at most one second, for
    /// the session's runtime turn-finalization boundary, and refuses with
    /// [`SessionError::Busy`] while a lap still holds it. A caller that holds
    /// the boundary itself uses
    /// [`Self::materialize_session_resume_verdict_under_runtime_turn_boundary`].
    async fn materialize_session_resume_verdict(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionResumeVerdict, SessionError>;

    /// [`Self::materialize_session_resume_verdict`] for a caller that holds
    /// the session's runtime turn-finalization boundary
    /// ([`Self::acquire_runtime_turn_finalization_guard`]), as a member
    /// host's materialization does: the persistent service's preparation
    /// does not wait for the boundary again
    /// (`PersistentSessionService::prepare_committed_boundary_resume_under_runtime_turn_boundary`).
    ///
    /// The default answers [`Self::materialize_session_resume_verdict`]. A
    /// wrapper around a persistent service should forward this method: that
    /// service's plain verdict would wait for the boundary its caller holds
    /// and, once a durable tail stands, refuse with [`SessionError::Busy`].
    async fn materialize_session_resume_verdict_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionResumeVerdict, SessionError> {
        self.materialize_session_resume_verdict(session_id).await
    }

    /// Settle a durable tail ahead of the committed runtime boundary before a
    /// start path reads a session that no live actor of this service hosts:
    /// the cleanup delivery of a retiring member, which a mob start restores
    /// before it admits any command.
    ///
    /// The persistent service takes this runtime owner's hosting claim for
    /// the session and hands it to its cold-attach preparation
    /// (`PersistentSessionService::prepare_cold_attach`). A session another
    /// runtime owner hosts is refused with [`SessionError::ServedElsewhere`],
    /// and one whose claim cannot be taken with
    /// [`SessionError::HostingUnavailable`], before any recovery, so this
    /// owner never settles another owner's in-flight tail (#1813). The claim
    /// ends with the preparation: the caller's next read takes none.
    ///
    /// The default runs the durable-tail convergence of
    /// [`Self::materialize_session_resume_verdict`] and drops the verdict. A
    /// persistent service's convergence takes the hosting claim as well
    /// (`PersistentSessionService::prepare_committed_boundary_resume`), but
    /// materializes the whole resume and answers [`SessionError::Busy`] for
    /// a session a live actor of the service hosts, so a wrapper around a
    /// persistent service should forward this method.
    async fn settle_durable_tail_before_cold_start(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        tracing::debug!(
            %session_id,
            "settling a durable tail through the resume verdict (service default)"
        );
        self.materialize_session_resume_verdict(session_id)
            .await
            .map(|_| ())
    }

    /// [`Self::settle_durable_tail_before_cold_start`], reporting what the
    /// settle left: a session whose store-owned durable-tail recovery
    /// continues its open run (a run a requeueing stop suspended at its last
    /// round commit) keeps that run's provisional tail, so a committed read of
    /// it refuses until the run resumes. The report then carries the committed
    /// snapshot under the tail
    /// ([`ColdStartTailSettlement::ContinuesOpenRun`]), so a start path that
    /// only reads the member's session can restore the member over its open
    /// run instead of failing the start.
    ///
    /// The default settles through [`Self::settle_durable_tail_before_cold_start`]
    /// and reports [`ColdStartTailSettlement::Settled`]: a service that cannot
    /// say its tail continues leaves the caller's committed read to decide, as
    /// before. The persistent service reports the continuation; a wrapper
    /// around a persistent service should forward this method too.
    async fn settle_durable_tail_before_cold_start_reporting(
        &self,
        session_id: &SessionId,
    ) -> Result<ColdStartTailSettlement, SessionError> {
        self.settle_durable_tail_before_cold_start(session_id)
            .await
            .map(|()| ColdStartTailSettlement::Settled)
    }

    /// Settle `session_id`'s owed compaction projections cold
    /// (`PersistentSessionService::settle_owed_compaction_projections`):
    /// finalize each memory batch the runtime's compaction outbox still owes
    /// for a session no live agent of this service hosts, acknowledge its
    /// row, and answer the finalized batches. A session this service hosts
    /// answers [`meerkat_session::OwedCompactionSettlement::Live`]. It
    /// registers nothing and wakes nothing.
    ///
    /// The default: a service that keeps no durable sessions has no outbox
    /// and owes nothing. One that keeps durable sessions without forwarding
    /// this refuses it typed, so a wrapper never drops a settle quietly: a
    /// wrapper around a persistent service forwards it.
    async fn settle_owed_compaction_projections(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_session::OwedCompactionSettlement, SessionError> {
        if !self.supports_persistent_sessions() {
            return Ok(meerkat_session::OwedCompactionSettlement::NothingOwed);
        }
        Err(SessionError::Unsupported(format!(
            "session {session_id}: this session service keeps durable sessions but does not \
             forward the owed compaction settle \
             (MobSessionService::settle_owed_compaction_projections)"
        )))
    }

    /// Load the persisted session METADATA view when available.
    ///
    /// Metadata-only sibling of [`Self::load_persisted_session`] (meta
    /// ask-24 clause 3): ownership routing, policy resolution, and presence
    /// probes that only need session-authority metadata facts must not force
    /// a full transcript materialization. Visibility parity with
    /// `load_persisted_session` is part of the contract: whenever that method
    /// returns `Ok(None)` (absent or archived), this one does too.
    ///
    /// Default: derives from `load_persisted_session`, so every backend
    /// exposes the seam with identical visibility. Persistent services
    /// override this with the metadata-only authoritative read. Corrupt
    /// durable metadata is a read FAULT (`Err`), never `Ok(None)`.
    async fn load_persisted_session_metadata(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::PersistedSessionMetadataView>, SessionError> {
        let Some(session) = self.load_persisted_session(session_id).await? else {
            return Ok(None);
        };
        meerkat_core::PersistedSessionMetadataView::try_from_session(&session)
            .map(Some)
            .map_err(|err| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "session {session_id} durable metadata failed typed restore: {err}"
                )))
            })
    }

    /// The auth binding a build of this service that names `auth_binding`
    /// records in its session's metadata: the same binding stamped with the
    /// realm that declares it. `Ok(None)` when this service does not resolve
    /// bindings, so a caller compares the named form alone (the default). A
    /// wrapper over a builder-backed service forwards it.
    async fn recorded_auth_binding(
        &self,
        auth_binding: &meerkat_core::AuthBindingRef,
    ) -> Result<Option<meerkat_core::AuthBindingRef>, SessionError> {
        let _ = auth_binding;
        Ok(None)
    }

    /// Read the latest committed retained metadata for this exact session id.
    ///
    /// Archived sessions remain observable through this metadata-only seam.
    /// No successor is substituted, an absent authoritative document is `None`,
    /// and corrupt metadata remains an error. This is an observation, not a
    /// revision-pinned snapshot, lease, or guarantee of continued currentness.
    /// It does not grant ordinary visibility, resume permission, or write
    /// authority, and it never materializes a transcript.
    ///
    /// Services without a retained metadata authority report `Unsupported`;
    /// they must not substitute a live-session or compatibility-projection read.
    async fn load_retained_session_metadata(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::PersistedSessionMetadataView>, SessionError> {
        Err(SessionError::Unsupported(format!(
            "retained metadata authority is unavailable for session {session_id}"
        )))
    }

    /// The instruction sections a session was built with: what the committed
    /// build state of `session_id` records
    /// (`SessionBuildState::additional_instructions`): the sections named
    /// by the newest build that named any, or an empty list when a newer
    /// build wrote a prompt and named none. This is the read a host uses to
    /// compare the sections a member's session holds with the sections it
    /// would build the member with now; a member's session id is
    /// [`super::MobHandle::resolve_bridge_session_id`]. It is the one read
    /// of the record for a host: the persistent service's
    /// `load_authoritative_session_build_state` and the build state
    /// decoders behind it are its plumbing.
    ///
    /// - `Ok(Some(sections))`: the recorded sections, in order.
    ///   `Some(vec![])` is a session built with none.
    /// - `Ok(None)`: the sections are not known. The service holds no
    ///   committed session under this id (a seat no build has created yet
    ///   has none: its sections are still its seat's spec), or the build
    ///   state does not say (a session built by 0.9.14 or an earlier
    ///   release, or one whose record such a release's resume erased).
    /// - `Err`: the store could not be read, or the record is corrupt. A
    ///   corrupt record is never `Ok(None)`.
    ///
    /// A resume that names no sections and writes no prompt keeps the
    /// record, so the answer is stable across restarts, wakes and rebuilds,
    /// and a fork child answers its source's sections. A build that names
    /// sections always records them: a resume that names sections and is
    /// given no system prompt records them without writing a prompt, so
    /// the record can name sections that no prompt row holds (no mob
    /// rebuild names sections, and session recovery names the record
    /// itself; a direct factory embedder can name any). A first build may
    /// append the sections the host's spawn customizer adds, so a session
    /// records its spec's sections followed by those. The record is durable
    /// configuration of the session's build, not a lifecycle fact.
    ///
    /// The read never materializes the session, wakes no member and sends
    /// the mob actor no command. It answers for this service's own
    /// sessions: a session another host keeps is not committed here and
    /// answers `Ok(None)`. It takes no caller principal: it returns
    /// host-authored section text to a Rust host, and a surface that serves
    /// it admits its caller first.
    ///
    /// Default: derives from [`Self::load_persisted_session_tolerating_tail`],
    /// so every service answers it, at the cost of loading the persisted
    /// session with its transcript; that read answers an archived session as
    /// absent. Persistent services override it with the metadata-only
    /// authoritative read, which decodes no transcript row (the committed
    /// head on a HeadCanonical store; on a WholeBlob store the committed
    /// body is fetched and verified, and its rows are skipped) and still
    /// answers an archived session's record. A wrapper over such a service
    /// forwards it to keep the read from loading the transcript; a wrapper
    /// that forwards neither this method nor the persisted load answers
    /// `Ok(None)` for a session whose record exists. The facade's
    /// `host_launch_sites` source test fails a `MobSessionService` impl of
    /// Core or Connect that neither answers this read nor is listed there
    /// as keeping no committed store.
    async fn recorded_build_instructions(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<String>>, SessionError> {
        let Some(session) = self
            .load_persisted_session_tolerating_tail(session_id)
            .await?
        else {
            return Ok(None);
        };
        session
            .try_build_state()
            .map(|state| state.and_then(|state| state.additional_instructions))
            .map_err(|err| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "session {session_id} durable build state failed typed restore: {err}"
                )))
            })
    }

    /// The tool restrictions a session inherited from its spawner (launch
    /// tool access policy and visibility ceiling), as the session's owner
    /// knows them, so a successor that replaces it can keep them.
    ///
    /// Services that cannot state them report an error; they must never
    /// answer "unrestricted" for a session whose evidence they lack.
    async fn predecessor_tool_restrictions(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::PredecessorToolRestrictions, SessionError> {
        Err(SessionError::Unsupported(format!(
            "inherited tool restriction evidence is unavailable for session {session_id}"
        )))
    }

    /// The inherited tool visibility of this same session, for rebuilding it.
    /// A known unrestricted filter is a positive answer, not the absence of
    /// metadata. Unlike a respawn this read does not need the launch policy.
    ///
    /// A service that already supplies the full predecessor handoff uses it.
    /// Otherwise a durable service can answer from its committed document.
    /// The bundled persistent service reads only the committed metadata.
    async fn inherited_visibility_for_rebuild(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::InheritedVisibilityEvidence, SessionError> {
        use meerkat_core::InheritedVisibilityEvidence;
        match self.predecessor_tool_restrictions(id).await {
            Ok(restrictions) => Ok(restrictions.inherited_visibility().cloned().map_or(
                InheritedVisibilityEvidence::Unrestricted,
                InheritedVisibilityEvidence::Ceiling,
            )),
            Err(unavailable @ SessionError::Unsupported(_))
                if self.supports_persistent_sessions() =>
            {
                let Some(session) = self.load_persisted_session_tolerating_tail(id).await? else {
                    return Err(unavailable);
                };
                if session.id() != id {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(format!(
                            "tool visibility read for {id} returned a different session"
                        )),
                    ));
                }
                InheritedVisibilityEvidence::from_committed_session(&session).map_err(|error| {
                    SessionError::Unsupported(format!(
                        "inherited visibility for session {id}: {error}"
                    ))
                })
            }
            Err(error) => Err(error),
        }
    }

    /// Observe session-document visibility without requiring its contents.
    ///
    /// This is a raw backend observation for MobMachine's shutdown input, not
    /// an archive verdict or permission to interrupt. The default preserves
    /// the authoritative metadata seam, including archived filtering and
    /// read faults. In-memory backends can answer from the registry owning
    /// export visibility, without queuing a read behind the turn Stop must
    /// cancel. Wrappers must forward a backend's nonblocking implementation.
    async fn session_projection_visible(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        Ok(self
            .load_persisted_session_metadata(session_id)
            .await?
            .is_some())
    }

    /// Archive a mob-owned session through the strongest lifecycle authority
    /// this service exposes. Runtime-backed persistent services override this
    /// to require a concrete `MeerkatMachine` archive protocol before writing
    /// archive projection state.
    async fn archive_with_mob_lifecycle_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        #[cfg(feature = "runtime-adapter")]
        if self
            .acquire_runtime_adapter(None)
            .map_err(runtime_acquisition_session_error)?
            .is_some()
        {
            return Err(SessionError::Unsupported(format!(
                "archive for runtime-backed mob session {session_id} must be implemented by the machine-owned session service"
            )));
        }

        <Self as SessionService>::archive(self, session_id).await
    }

    /// Archive while the caller owns the exact session turn-finalization
    /// boundary. Persistent implementations must use a non-reentrant service
    /// seam; the default is suitable only for services whose boundary is a
    /// no-op.
    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError>;

    /// Deadline-aware sibling used by retirement. Services with a
    /// process-owned archive implementation override this to preserve the
    /// caller's one absolute teardown budget; simpler services may retain the
    /// required archive contract above.
    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before(
        &self,
        session_id: &SessionId,
        _deadline: meerkat_core::time_compat::Instant,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(format!(
            "session service must implement deadline-aware mob archive for session {session_id}"
        )))
    }

    #[cfg(feature = "runtime-adapter")]
    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_and_hook_before(
        &self,
        session_id: &SessionId,
        deadline: meerkat_core::time_compat::Instant,
        post_commit_hook: Option<Arc<dyn meerkat_runtime::MachineSessionArchivePostCommitHook>>,
    ) -> Result<(), SessionError> {
        if post_commit_hook.is_some() {
            return Err(SessionError::Unsupported(format!(
                "session service cannot run a pre-retire archive hook for session {session_id}"
            )));
        }
        self.archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before(
            session_id, deadline,
        )
        .await
    }

    /// Settle, before the session's next registration, the runtime work an
    /// earlier incarnation of `session_id` left, under `claim`, without a
    /// serving registration; leave the session unregistered and registrable.
    /// `claim` is this service's own cross-process hosting claim of the
    /// session, which the caller keeps until its fresh registration
    /// published. The default refuses typed (`Unsupported`), touching
    /// nothing: only a runtime-backed persistent service settles, and a
    /// wrapper forwards this method exactly.
    #[cfg(feature = "runtime-adapter")]
    async fn settle_cold_predecessor_with_mob_lifecycle_authority_before(
        &self,
        session_id: &SessionId,
        claim: &meerkat_core::session_hosting::HostingClaim,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<
        meerkat_runtime::ColdPredecessorSettlement,
        meerkat_session::ColdPredecessorSettleError,
    > {
        let _ = (claim, deadline);
        Err(meerkat_session::ColdPredecessorSettleError::untouched(
            session_id.clone(),
            meerkat_session::ColdPredecessorSettleRefusal::Session(SessionError::Unsupported(
                format!(
                    "session service cannot settle the cold predecessor of session {session_id}"
                ),
            )),
        ))
    }

    async fn apply_runtime_turn(
        &self,
        _session_id: &SessionId,
        _run_id: RunId,
        _req: StartTurnRequest,
        _boundary: RunApplyBoundary,
        _contributing_input_ids: Vec<InputId>,
    ) -> Result<CoreApplyOutput, SessionError> {
        Err(SessionError::Agent(
            meerkat_core::error::AgentError::InternalError(
                "runtime-backed apply is unavailable for this session service".into(),
            ),
        ))
    }

    /// Prepare one exact already-active LLM boundary. Success means the actor
    /// is parked and owned by the returned non-clone commit/abort authority.
    async fn prepare_turn_boundary_delivery_for_active_turn(
        &self,
        session_id: &SessionId,
        expected_run_id: &RunId,
        delivery: meerkat_core::TurnBoundaryDelivery,
    ) -> Result<meerkat_core::CoreBoundaryStageOutput, meerkat_core::CoreBoundaryStageError> {
        let _ = (session_id, expected_run_id, delivery);
        Err(meerkat_core::CoreBoundaryStageError::unavailable(
            "session service does not support exact active-turn boundary preparation",
        ))
    }

    async fn checkpoint_committed_runtime_session_snapshot(
        &self,
        _session_id: &SessionId,
        _session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), SessionError> {
        Ok(())
    }

    /// Acquire the stable session mutation boundary shared by runtime turns,
    /// direct turns, and non-turn durable writers. The latter includes archive
    /// projection and abnormal/exit teardown recovery, not only ordinary turn
    /// finalization.
    ///
    /// This guard serializes one admitted mutation interval. It does not close
    /// admission, drain future work, or permanently revoke writers; callers
    /// that need terminal quiescence must await the owning lifecycle operation.
    /// Ephemeral/custom services without such a boundary retain the no-op
    /// default.
    async fn acquire_runtime_turn_finalization_guard(
        &self,
        _session_id: &SessionId,
    ) -> Result<Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>, SessionError>
    {
        Ok(Box::new(()))
    }

    /// Checkpoint when the caller already owns the stable outer boundary.
    async fn checkpoint_committed_runtime_session_snapshot_under_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), SessionError> {
        self.checkpoint_committed_runtime_session_snapshot(session_id, session_snapshot)
            .await
    }

    /// Confirm one exact store-issued session boundary while the outer
    /// turn-finalization boundary is held.
    ///
    /// REQUIRED, deliberately without a default: wrappers must forward the
    /// exhaustive authority carrier as one contract. They cannot compile while
    /// accidentally inheriting an `Unsupported` or no-op implementation for
    /// one persistence profile.
    async fn acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), SessionError>;

    /// Project the exact durable parent-session boundary after this caller's
    /// runtime input reaches successful machine completion. Implementations
    /// must derive both the sealed document and store-issued authority from
    /// canonical session ownership; the Mob shell supplies neither.
    async fn enqueue_committed_parent_session_boundary_after_runtime_turn(
        &self,
        session_id: &SessionId,
        runtime_adapter: &meerkat_runtime::MeerkatMachine,
    ) -> Result<usize, SessionError>;

    /// Remove the service-side live actor while the owning runtime entry is in
    /// its generated post-stop unregister window.
    async fn discard_live_session_after_runtime_stop_terminalized(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.discard_live_session(session_id).await
    }

    /// Cleanup when the caller already owns the stable outer boundary.
    async fn discard_live_session_after_runtime_stop_terminalized_under_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.discard_live_session_after_runtime_stop_terminalized(session_id)
            .await
    }

    /// Project a persisted durable-join discard only through its exact actor.
    async fn publish_boundary_appends_discarded_for_actor(
        &self,
        _actor_witness: &meerkat_session::LiveSessionActorWitness,
        _discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "exact boundary discard publication requires actor-incarnation authority".to_string(),
        ))
    }

    /// Publish the run terminal of a run the runtime settled without
    /// resuming it, only through its exact actor.
    async fn publish_settled_run_terminal_for_actor(
        &self,
        _actor_witness: &meerkat_session::LiveSessionActorWitness,
        _settled: &meerkat_core::lifecycle::SettledRunTerminal,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "settled run terminal publication requires actor-incarnation authority".to_string(),
        ))
    }

    /// Publish predecessor terminals only through one service-minted actor
    /// incarnation. Runtime retirement drops its mutation gate before calling
    /// arbitrary publication code, so resolving only by SessionId here would
    /// allow a delayed predecessor callback to target a successor actor.
    async fn publish_interaction_terminals_for_actor(
        &self,
        _actor_witness: &meerkat_session::LiveSessionActorWitness,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        SessionError,
    > {
        if events.is_empty() {
            return Ok(Vec::new());
        }
        Err(SessionError::Unsupported(
            "exact interaction terminal publication requires actor-incarnation authority"
                .to_string(),
        ))
    }

    async fn discard_live_session(&self, _session_id: &SessionId) -> Result<(), SessionError> {
        Ok(())
    }

    /// Remove a live actor while the caller already owns its stable outer
    /// turn-finalization boundary.
    async fn discard_live_session_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError>;

    /// Compare-and-remove one exact actor while the caller already owns B.
    async fn discard_live_session_actor_under_runtime_turn_boundary(
        &self,
        witness: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<bool, SessionError> {
        Err(SessionError::Unsupported(format!(
            "session service cannot discard exact live actor for {}",
            witness.session_id()
        )))
    }

    /// The controller route of the exact live actor `actor`, observed from
    /// the client that actor actually pinned, while the caller already owns
    /// that session's runtime turn-finalization boundary (B is never
    /// reacquired here). Only the report leaves (see
    /// [`ControllerRouteObservation`]). A service that cannot pin its actors'
    /// controllers keeps this default and reports `Unsupported`; a lost or
    /// replaced actor is an error.
    #[cfg(not(target_arch = "wasm32"))]
    async fn controller_route_under_runtime_turn_boundary(
        &self,
        actor: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<ControllerRouteObservation, SessionError> {
        let _ = actor;
        Ok(ControllerRouteObservation::Unsupported)
    }

    /// The controller client the exact live actor `actor` actually
    /// selected, pinned while the caller already owns that session's runtime
    /// turn-finalization boundary (B is never reacquired here): a command to
    /// that actor. A member executor attachment's publication owner calls it
    /// for [`meerkat_runtime::MeerkatMachine::with_admitted_original`] after
    /// acquiring this service's own boundary through
    /// [`Self::acquire_runtime_turn_finalization_guard`], so a service
    /// implements both or neither. A service without a turn boundary of its
    /// own keeps this default and refuses with `SessionError::Unsupported`: a
    /// no-op boundary is never custody. A lost or replaced actor is an error.
    #[cfg(not(target_arch = "wasm32"))]
    async fn pin_controller_client_under_runtime_turn_boundary(
        &self,
        actor: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<meerkat_core::ControllerModelClient, SessionError> {
        Err(SessionError::Unsupported(format!(
            "session service cannot pin the controller of a live actor of session {} under its turn boundary",
            actor.session_id()
        )))
    }

    /// Discard only process-local material for one exact actor after the
    /// runtime store lost durable write authority. The caller owns either the
    /// exact degraded-registration coordinator or, after terminal settlement,
    /// B plus the exact ownerless-successor T/M lease (also L when enabled).
    /// Implementations may acquire their recovery gate R, but must not acquire
    /// B or persist terminal session or runtime state.
    async fn discard_live_session_actor_after_durability_reload_required(
        &self,
        witness: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<bool, SessionError> {
        Err(SessionError::Unsupported(format!(
            "session service cannot run durability-reload actor discard for {}",
            witness.session_id()
        )))
    }

    /// Await terminal drain of the current live incarnation's durable event
    /// projection after its producer has been quiesced and discarded.
    async fn await_event_projection_drain(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        let _ = session_id;
        Ok(false)
    }

    /// Cancel all active checkpointer gates.
    ///
    /// After this call in-flight saves complete, and every later checkpoint
    /// on any session fails its run. The mob never calls this: a Stop, or a
    /// failed Reset, pauses the mob, and a run it leaves running must still
    /// commit. A host that deletes a mob's storage destroys the mob, and each
    /// member's archive closes its own session's gate.
    async fn cancel_all_checkpointers(&self) {}

    /// Re-enable checkpointer gates cancelled by [`Self::cancel_all_checkpointers`].
    ///
    /// The mob's Resume and Reset call this to restore persistence.
    async fn rearm_all_checkpointers(&self) {}

    /// The background work of the archived session `session_id` that has
    /// not ended, each named by the id its own read takes (a background
    /// shell job's job id).
    ///
    /// A member's retirement reads it once its session's archive is done,
    /// to record in its journal row which of the member's background shell
    /// jobs were still not ended. `None` says this service cannot say (the
    /// default: a service without archived sessions or without such work, a
    /// session it does not hold or that is not archived); `Some` of an empty
    /// list says none is left. It reads and ends nothing.
    async fn archived_session_background_work_not_ended(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<String>>, SessionError> {
        let _ = session_id;
        Ok(None)
    }
}

/// Execute the one typed actor-materialization pipeline while the caller owns
/// the stable runtime-turn boundary.
///
/// The provisioner decides the route only after durable resume preparation
/// and machine preparation. This function is the sole lowering owner from
/// that decision into the service's exact create primitive, so a revivable
/// session cannot silently fall through to ordinary create and actor-only
/// recovery cannot accidentally consume archived-resume authority.
#[cfg(feature = "runtime-adapter")]
pub(crate) async fn execute_session_actor_materialization_under_runtime_turn_boundary(
    session_service: &dyn MobSessionService,
    req: meerkat_core::service::CreateSessionRequest,
    route: SessionActorMaterializationRoute,
    actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
) -> Result<meerkat_core::RunResult, SessionError> {
    match route {
        SessionActorMaterializationRoute::Fresh => {
            session_service
                .create_session_with_actor_witness_under_runtime_turn_boundary(
                    req,
                    None,
                    actor_witness_slot,
                )
                .await
        }
        SessionActorMaterializationRoute::Resume { preparation }
        | SessionActorMaterializationRoute::AttachedActorRecovery { preparation } => {
            session_service
                .create_session_with_actor_witness_under_runtime_turn_boundary(
                    req,
                    Some(preparation),
                    actor_witness_slot,
                )
                .await
        }
        SessionActorMaterializationRoute::Revivable {
            authorization,
            preparation,
        } => {
            session_service
                .create_session_with_machine_archived_resume_authority_and_actor_witness_under_runtime_turn_boundary(
                    req,
                    authorization,
                    preparation,
                    actor_witness_slot,
                )
                .await
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl<B> MobSessionService for meerkat_session::EphemeralSessionService<B>
where
    B: meerkat_session::SessionAgentBuilder + 'static,
{
    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        meerkat_session::EphemeralSessionService::<B>::session_comms_identity_root(self)
    }

    async fn await_removed_actor_exit(&self, session_id: &SessionId) {
        #[cfg(not(target_arch = "wasm32"))]
        meerkat_session::EphemeralSessionService::<B>::await_removed_actor_exit(self, session_id)
            .await;
        #[cfg(target_arch = "wasm32")]
        let _ = session_id;
    }

    // This service owns the retained exits. On wasm32 it retains none and
    // cannot say whether a removed actor has finished: `None`.
    fn removed_actor_exits_read(&self) -> Option<meerkat_session::RemovedActorExitsRead> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Some(meerkat_session::EphemeralSessionService::<B>::removed_actor_exits_read(self))
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    async fn recorded_auth_binding(
        &self,
        auth_binding: &meerkat_core::AuthBindingRef,
    ) -> Result<Option<meerkat_core::AuthBindingRef>, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::recorded_auth_binding(self, auth_binding)
            .await
    }

    async fn predecessor_tool_restrictions(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::PredecessorToolRestrictions, SessionError> {
        // The owner's record of the build handoff it installed; never waits
        // on the session's running turn.
        meerkat_session::EphemeralSessionService::<B>::predecessor_tool_restrictions(
            self, session_id,
        )
        .await
    }

    async fn inherited_visibility_for_rebuild(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::InheritedVisibilityEvidence, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::inherited_visibility_for_rebuild(self, id)
            .await
    }

    async fn observe_member_status_view(
        &self,
        session_id: &SessionId,
    ) -> Result<MemberStatusSessionView, SessionError> {
        // In-memory sessions: `read` is the published live state.
        observe_member_status_view_via_read(self, session_id).await
    }

    /// The live registry owns ephemeral export visibility and archive removes
    /// the entry; the check holds the registry lock only and never queues a
    /// command behind the session task.
    async fn observe_live_durable_source(
        &self,
        session_id: &SessionId,
    ) -> Result<LiveDurableSourceObservation, SessionError> {
        observe_live_durable_source_via_projection_visibility(self, session_id).await
    }

    async fn publish_boundary_appends_discarded_for_actor(
        &self,
        actor_witness: &meerkat_session::LiveSessionActorWitness,
        discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), SessionError> {
        meerkat_session::EphemeralSessionService::<B>::publish_boundary_appends_discarded_for_actor(
            self,
            actor_witness,
            discarded,
        )
        .await
    }

    async fn publish_settled_run_terminal_for_actor(
        &self,
        actor_witness: &meerkat_session::LiveSessionActorWitness,
        settled: &meerkat_core::lifecycle::SettledRunTerminal,
    ) -> Result<(), SessionError> {
        meerkat_session::EphemeralSessionService::<B>::publish_settled_run_terminal_for_actor(
            self,
            actor_witness,
            settled,
        )
        .await
    }

    async fn fork_persisted_session_at_turn_boundary(
        &self,
        _source_session_id: &meerkat_core::SessionId,
        _message_count: Option<usize>,
        _tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
        _target: meerkat_core::DurableSessionForkTarget,
        _bound: std::time::Duration,
    ) -> Result<meerkat_core::DurableForkAtTurnBoundary, meerkat_core::service::SessionError> {
        Err(meerkat_core::service::SessionError::Unsupported(
            "ephemeral session service does not expose durable transcript fork authority"
                .to_string(),
        ))
    }

    async fn start_turn_with_admission_notification(
        &self,
        session_id: &SessionId,
        req: meerkat_core::service::StartTurnRequest,
        admitted: tokio::sync::oneshot::Sender<()>,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::start_turn_with_admission_notification(
            self,
            session_id,
            req,
            Some(admitted),
        )
        .await
    }

    async fn commit_live_delegation_final_transcript(
        &self,
        _machine: &meerkat_runtime::MeerkatMachine,
        _session_id: &SessionId,
        _provisional: meerkat_core::ProvisionalLiveHandoff,
        _final_event: meerkat_core::RealtimeTranscriptEvent,
    ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError> {
        Err(SessionError::Unsupported(
            "live delegation canonical projection requires a runtime-backed persistent session service"
                .into(),
        ))
    }

    async fn commit_live_delegation_final_transcript_at_turn_boundary(
        &self,
        _machine: &meerkat_runtime::MeerkatMachine,
        _session_id: &SessionId,
        _provisional: meerkat_core::ProvisionalLiveHandoff,
        _final_event: meerkat_core::RealtimeTranscriptEvent,
        _bound: std::time::Duration,
    ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError> {
        Err(SessionError::Unsupported(
            "live delegation canonical projection requires a runtime-backed persistent session service"
                .into(),
        ))
    }

    #[cfg(feature = "openai-live")]
    async fn validate_live_bridge_member_eligibility(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.validate_live_bridge_member_eligibility(session_id)
            .await
    }

    #[cfg(feature = "openai-live")]
    async fn start_live_bridge_member_operation(
        &self,
        request: super::LiveBridgeOperationRequest,
        cancellation: super::LiveBridgeOperationCancellationSignal,
    ) -> Result<super::LiveBridgeOperationTerminalFuture, super::LiveBridgeOperationStartError>
    {
        start_live_bridge_on_session_actor(
            self.start_live_bridge_operation(
                request.admission().session_id(),
                request.session_operation_request()?,
                cancellation.receiver(),
            )
            .await,
            request.max_output_bytes(),
        )
    }

    #[cfg(feature = "openai-live")]
    async fn capture_live_bridge_execution_snapshot(
        &self,
        session_id: &SessionId,
        agent_identity: &str,
    ) -> Result<super::LiveBridgeExecutionSnapshot, SessionError> {
        loop {
            let authority = self
                .observe_session_transcript_authority(session_id)
                .await?;
            if let Some(session) = self
                .export_session_if_transcript_authority(session_id, authority)
                .await?
            {
                return super::LiveBridgeExecutionSnapshot::from_generation_bound_session(
                    session,
                    agent_identity,
                )
                .map_err(|error| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                        error.to_string(),
                    ))
                });
            }
        }
    }

    async fn materialize_session_resume_verdict(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionResumeVerdict, SessionError> {
        materialize_nonpersistent_session_resume_verdict(self, session_id).await
    }

    async fn create_session_under_runtime_turn_boundary(
        &self,
        req: meerkat_core::service::CreateSessionRequest,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        <Self as meerkat_core::service::SessionService>::create_session(self, req).await
    }

    async fn observe_session_resume_authority(
        &self,
        _session_id: &SessionId,
    ) -> Result<SessionResumeAuthority, SessionError> {
        Ok(SessionResumeAuthority::default())
    }

    /// In-memory service: nothing durable survives archive, so the two-read
    /// composition is the exact truth — `ArchivedNotRevivable` cannot exist.
    async fn load_session_for_resume(
        &self,
        session_id: &SessionId,
    ) -> Result<ResumeSessionLoad, SessionError> {
        if let Some(session) = self.load_persisted_session(session_id).await? {
            return Ok(ResumeSessionLoad::Active(Box::new(session)));
        }
        if let Some(session) = self.load_revivable_retired_session(session_id).await? {
            return Ok(ResumeSessionLoad::Revivable(Box::new(session)));
        }
        Ok(ResumeSessionLoad::Absent)
    }

    async fn create_session_with_actor_witness_under_runtime_turn_boundary(
        &self,
        req: meerkat_core::service::CreateSessionRequest,
        _resume_preparation: Option<SessionResumePreparationReceipt>,
        actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        #[cfg(feature = "runtime-adapter")]
        let mut actor_materialization_permit = if let Some(bindings) =
            req.build
                .as_ref()
                .and_then(|build| match &build.runtime_build_mode {
                    meerkat_core::RuntimeBuildMode::SessionOwned(bindings) => Some(bindings),
                    meerkat_core::RuntimeBuildMode::StandaloneEphemeral => None,
                }) {
            match meerkat_runtime::begin_session_runtime_actor_materialization(bindings) {
                Ok(permit) => Some(permit),
                Err(meerkat_runtime::RuntimeActorMaterializationError::RegistrationClosed) => {
                    return Err(SessionError::NotFound {
                        id: bindings.session_id().clone(),
                    });
                }
                Err(meerkat_runtime::RuntimeActorMaterializationError::InvalidAuthority(
                    reason,
                )) => {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(reason),
                    ));
                }
            }
        } else {
            None
        };

        let (result, actor_witness) =
            meerkat_session::EphemeralSessionService::<B>::create_session_with_admission_and_witness(
                self,
                req,
                None,
                Some(actor_witness_slot),
            )
            .await?;

        #[cfg(feature = "runtime-adapter")]
        if let Some(permit) = actor_materialization_permit.take()
            && let Err(error) = permit.commit()
        {
            let cleanup =
                meerkat_session::EphemeralSessionService::<B>::discard_live_session_actor(
                    self,
                    &actor_witness,
                )
                .await;
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(match cleanup {
                    Ok(_) => format!(
                        "runtime actor materialization commit failed for session {}: {error}",
                        result.session_id
                    ),
                    Err(cleanup_error) => format!(
                        "runtime actor materialization commit failed for session {}: {error}; exact actor cleanup also failed: {cleanup_error}",
                        result.session_id
                    ),
                }),
            ));
        }

        #[cfg(not(feature = "runtime-adapter"))]
        let _ = actor_witness;
        Ok(result)
    }

    fn supports_persistent_sessions(&self) -> bool {
        false
    }

    async fn live_session_actor_registered(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        Ok(
            meerkat_session::EphemeralSessionService::<B>::live_session_actor_registered(
                self, session_id,
            )
            .await,
        )
    }

    async fn subscribe_session_activity(
        &self,
        session_id: &SessionId,
    ) -> Result<MemberSessionActivity, SessionError> {
        Ok(
            meerkat_session::EphemeralSessionService::<B>::session_activity_watch(self, session_id)
                .await
                .map_or_else(MemberSessionActivity::inactive, MemberSessionActivity::live),
        )
    }

    async fn session_projection_visible(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::export_session_visible(self, session_id)
            .await
    }

    /// The machine this service instance owns.
    #[cfg(feature = "runtime-adapter")]
    fn acquire_runtime_adapter(
        &self,
        explicit: Option<Arc<meerkat_runtime::MeerkatMachine>>,
    ) -> Result<Option<Arc<meerkat_runtime::MeerkatMachine>>, meerkat_runtime::RuntimeDriverError>
    {
        meerkat_session::EphemeralSessionService::<B>::acquire_canonical_runtime_adapter(
            self, explicit,
        )
        .map(Some)
    }

    #[cfg(feature = "runtime-adapter")]
    fn supports_runtime_turn_apply(&self) -> bool {
        true
    }

    async fn acquire_runtime_turn_finalization_guard(
        &self,
        session_id: &SessionId,
    ) -> Result<Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>, SessionError>
    {
        Ok(Box::new(
            meerkat_session::EphemeralSessionService::<B>::acquire_runtime_turn_finalization_guard(
                self, session_id,
            )
            .await,
        ))
    }

    #[cfg(feature = "runtime-adapter")]
    async fn interrupt_with_machine_authority(
        &self,
        session_id: &SessionId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        meerkat_core::service::SessionService::interrupt(self, session_id).await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn interrupt_run_with_machine_authority(
        &self,
        session_id: &SessionId,
        expected_run_id: &RunId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<bool, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::interrupt_run_if_current(
            self,
            session_id,
            expected_run_id,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn cancel_after_boundary_with_machine_authority(
        &self,
        session_id: &SessionId,
        expected_run_id: &RunId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        meerkat_core::service::SessionService::cancel_after_boundary_for_run(
            self,
            session_id,
            expected_run_id,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn cancel_current_after_boundary_with_machine_authority(
        &self,
        session_id: &SessionId,
        _authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        meerkat_core::service::SessionService::cancel_after_boundary(self, session_id).await
    }

    async fn archive_with_mob_lifecycle_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        <Self as SessionService>::read(self, session_id).await?;
        #[cfg(feature = "runtime-adapter")]
        if let Some(runtime_adapter) = self
            .acquire_runtime_adapter(None)
            .map_err(runtime_acquisition_session_error)?
        {
            retire_runtime_session_for_archive(runtime_adapter.as_ref(), session_id).await?;
        }

        <Self as SessionService>::archive(self, session_id).await
    }

    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.archive_with_mob_lifecycle_authority(session_id).await
    }

    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before(
        &self,
        session_id: &SessionId,
        _deadline: meerkat_core::time_compat::Instant,
    ) -> Result<(), SessionError> {
        // MemberSessionDisposalArc transfers the held B lease and this entire
        // first-party ephemeral archive into a process-owned task before it
        // waits on the owner deadline. This explicit implementation records
        // that contract instead of inheriting a deadline-ignoring default.
        self.archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(session_id)
            .await
    }

    async fn execution_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<AgentExecutionSnapshot>, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::execution_snapshot(self, session_id).await
    }

    /// Export the LIVE session: for the ephemeral backend the live session is
    /// the canonical session, and callers that read session-owned facts
    /// through this seam (e.g. parent tool-access-policy resolution for
    /// spawn/fork `Inherit`) must see it. The trait default's `Ok(None)`
    /// would silently coalesce "session invisible to this read seam" into
    /// "session has no such fact" — on the policy path that is a fail-open
    /// containment escape (a restricted parent minting unrestricted
    /// children).
    async fn load_persisted_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Session>, SessionError> {
        match meerkat_session::EphemeralSessionService::<B>::export_session(self, session_id).await
        {
            Ok(session) => Ok(Some(session)),
            // A genuinely absent session is the documented `None` shape;
            // every other fault propagates so policy resolution fails closed.
            Err(SessionError::NotFound { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn tool_scope_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<ToolScopeSnapshot>, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::tool_scope_snapshot(self, session_id).await
    }

    async fn fork_source_tools(
        &self,
        session_id: &SessionId,
    ) -> meerkat_core::fork_notice::ForkSeedSourceTools {
        meerkat_session::EphemeralSessionService::<B>::fork_source_tools(self, session_id).await
    }

    async fn standalone_tool_caller_actor(
        &self,
        id: &SessionId,
    ) -> Option<meerkat_session::LiveSessionActorWitness> {
        self.standalone_mint_actor_witness(id).await
    }

    async fn tool_catalog_view(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::ToolCatalogView>, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::tool_catalog_view(self, session_id).await
    }

    async fn live_visible_tool_defs(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<meerkat_core::ToolDef>>, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::live_visible_tool_defs(self, session_id)
            .await
            .map(Some)
    }

    async fn external_tool_surface_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<ExternalToolSurfaceSnapshot>, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::external_tool_surface_snapshot(
            self, session_id,
        )
        .await
    }

    async fn peer_ingress_runtime_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<PeerIngressRuntimeSnapshot>, SessionError> {
        let Some(runtime) = self.comms_runtime(session_id).await else {
            return Ok(None);
        };

        match runtime.peer_ingress_runtime_snapshot().await {
            Ok(snapshot) => Ok(Some(snapshot)),
            Err(CommsCapabilityError::Unsupported(_)) => Ok(None),
            Err(error) => Err(SessionError::Unsupported(error.to_string())),
        }
    }

    async fn subscribe_session_events(
        &self,
        session_id: &SessionId,
    ) -> Result<EventStream, StreamError> {
        meerkat_session::EphemeralSessionService::<B>::subscribe_session_events(self, session_id)
            .await
    }

    async fn subscribe_agent_session_events_from(
        &self,
        session_id: &SessionId,
        cursor: meerkat_core::comms::SessionEventCursor,
    ) -> Result<AgentEventSubscription, StreamError> {
        meerkat_session::EphemeralSessionService::<B>::subscribe_live_actor_session_events_from(
            self, session_id, cursor,
        )
        .await
        .map(AgentEventSubscription::from)
    }

    async fn discard_live_session(&self, session_id: &SessionId) -> Result<(), SessionError> {
        meerkat_session::EphemeralSessionService::<B>::discard_live_session(self, session_id).await
    }

    async fn discard_live_session_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        meerkat_session::EphemeralSessionService::<B>::discard_live_session(self, session_id).await
    }

    async fn discard_live_session_actor_under_runtime_turn_boundary(
        &self,
        witness: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<bool, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::discard_live_session_actor(self, witness)
            .await
    }

    /// The exact actor's own pin, a command it answers between turns; the
    /// ephemeral service holds no outer boundary of its own to reacquire.
    #[cfg(not(target_arch = "wasm32"))]
    async fn controller_route_under_runtime_turn_boundary(
        &self,
        actor: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<ControllerRouteObservation, SessionError> {
        ControllerRouteObservation::from_pinned(
            meerkat_session::EphemeralSessionService::<B>::pin_controller_client_for_actor(
                self, actor,
            )
            .await,
            actor,
        )
    }

    /// The exact actor's own pin under the caller's hold of this service's
    /// per-session boundary, which the pin never takes.
    #[cfg(not(target_arch = "wasm32"))]
    async fn pin_controller_client_under_runtime_turn_boundary(
        &self,
        actor: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<meerkat_core::ControllerModelClient, SessionError> {
        meerkat_session::EphemeralSessionService::<B>::pin_controller_client_for_actor(self, actor)
            .await
    }

    async fn publish_interaction_terminals_for_actor(
        &self,
        actor_witness: &meerkat_session::LiveSessionActorWitness,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        SessionError,
    > {
        meerkat_session::EphemeralSessionService::<B>::publish_runtime_interaction_terminals_for_actor(
            self,
            actor_witness,
            events,
        )
        .await
    }

    async fn discard_live_session_actor_after_durability_reload_required(
        &self,
        witness: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<bool, SessionError> {
        // Ephemeral actors are process-local by construction and have no
        // checkpointer sidecars; the exact compare-and-remove is the whole
        // degraded cleanup and persists nothing.
        meerkat_session::EphemeralSessionService::<B>::discard_live_session_actor(self, witness)
            .await
    }

    async fn apply_runtime_turn(
        &self,
        session_id: &SessionId,
        run_id: RunId,
        req: StartTurnRequest,
        boundary: RunApplyBoundary,
        contributing_input_ids: Vec<InputId>,
    ) -> Result<CoreApplyOutput, SessionError> {
        let run_result = meerkat_session::EphemeralSessionService::<B>::start_turn_under_runtime_turn_finalization_boundary(
            self,
            session_id,
            req,
        )
        .await?;
        let session =
            meerkat_session::EphemeralSessionService::<B>::export_session(self, session_id).await?;
        let receipt = build_runtime_receipt(run_id, boundary, contributing_input_ids, &session)?;
        CoreApplyOutput::with_run_result(receipt, None, run_result)
            .with_session(std::sync::Arc::new(session))
            .map_err(|err| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "failed to seal typed session snapshot for runtime commit: {err}"
                )))
            })
    }

    async fn prepare_turn_boundary_delivery_for_active_turn(
        &self,
        session_id: &SessionId,
        expected_run_id: &RunId,
        delivery: meerkat_core::TurnBoundaryDelivery,
    ) -> Result<meerkat_core::CoreBoundaryStageOutput, meerkat_core::CoreBoundaryStageError> {
        let prepared =
            meerkat_session::EphemeralSessionService::<B>::prepare_transient_turn_context_for_active_turn(
                self,
                session_id,
                expected_run_id,
                delivery,
            )
            .await?;
        Ok(prepared.into_stage_output(None))
    }

    async fn acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
        &self,
        _session_id: &SessionId,
        _authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "ephemeral session service cannot acknowledge store-owned runtime boundaries"
                .to_string(),
        ))
    }

    async fn enqueue_committed_parent_session_boundary_after_runtime_turn(
        &self,
        _session_id: &SessionId,
        _runtime_adapter: &meerkat_runtime::MeerkatMachine,
    ) -> Result<usize, SessionError> {
        Ok(0)
    }
}

/// The persistent loaders' archived-as-absent rule: an archived session reads
/// as `None` (the typed resume seam, `load_session_for_resume`, is where
/// archived stops reading as absent).
#[cfg(not(target_arch = "wasm32"))]
async fn hide_archived_persisted_session<B>(
    service: &meerkat_session::PersistentSessionService<B>,
    session_id: &SessionId,
    session: Option<Session>,
) -> Result<Option<Session>, SessionError>
where
    B: meerkat_session::SessionAgentBuilder + 'static,
{
    let Some(session) = session else {
        return Ok(None);
    };
    if service
        .session_archived_by_authority(session_id, &session)
        .await?
    {
        // Logged at debug because callers that treat this None as "missing"
        // are the misdiagnosis this line exists to catch.
        tracing::debug!(
            session_id = %session_id,
            "load_persisted_session hid an archived session (use the resume seam for revival)"
        );
        return Ok(None);
    }
    Ok(Some(session))
}

/// The resume verdict of a persistent service's committed-boundary resume
/// preparation.
#[cfg(not(target_arch = "wasm32"))]
fn persistent_session_resume_verdict(
    session_id: &SessionId,
    prepared: meerkat_session::PreparedCommittedBoundaryResume,
) -> Result<SessionResumeVerdict, SessionError> {
    match prepared {
        meerkat_session::PreparedCommittedBoundaryResume::Materializable {
            session,
            materialization,
            observation,
            preparation,
        } => {
            let authority = SessionResumeAuthority {
                observation: Some(observation),
            };
            let load = match materialization {
                meerkat_session::PreparedCommittedBoundaryResumeMaterialization::Active => {
                    ResumeSessionLoad::Active(session)
                }
                meerkat_session::PreparedCommittedBoundaryResumeMaterialization::Revivable => {
                    ResumeSessionLoad::Revivable(session)
                }
            };
            let preparation =
                SessionResumePreparationReceipt::from_persistent(session_id, &authority, preparation);
            SessionResumeVerdict::from_authoritative_load_with_authority(
                session_id,
                load,
                authority,
                Some(preparation),
            )
        }
        meerkat_session::PreparedCommittedBoundaryResume::Unavailable {
            unavailable,
            observation,
        } => {
            let authority = SessionResumeAuthority {
                observation: Some(observation),
            };
            let load = match unavailable {
                meerkat_session::PreparedCommittedBoundaryResumeUnavailable::Absent => {
                    ResumeSessionLoad::Absent
                }
                meerkat_session::PreparedCommittedBoundaryResumeUnavailable::ArchivedNotRevivable {
                    runtime_state,
                } => ResumeSessionLoad::ArchivedNotRevivable { runtime_state },
            };
            SessionResumeVerdict::from_authoritative_load_with_authority(
                session_id, load, authority, None,
            )
        }
        meerkat_session::PreparedCommittedBoundaryResume::CommittedBoundaryUnprovable {
            observation,
            reason,
        } => SessionResumeVerdict::committed_boundary_unprovable(
            session_id,
            ResumeSessionLoad::Absent,
            SessionResumeAuthority {
                observation: Some(observation),
            },
            reason,
        ),
        meerkat_session::PreparedCommittedBoundaryResume::AuthorityChangedDuringMaterialization {
            observation,
        } => Ok(SessionResumeVerdict::authority_changed_during_materialization(
            session_id,
            SessionResumeAuthority {
                observation: Some(observation),
            },
        )),
    }
}

/// The error a failed read of a session's resume observation answers. A
/// refusal of the store
/// ([`meerkat_runtime::store::RuntimeStoreError::is_refused_until_reopen`]:
/// a poisoned scope, a quarantined scope, a lost realm, and a call through
/// a handle of an earlier writer generation) keeps its typed store error
/// (`SessionError::Store`), as the session service's committed reads keep
/// it: the mob asks the store's own predicates which refusal it is, retries
/// a restore for a poisoned scope and fails the member for the others. The
/// read goes through the store the session service was built with, not
/// through a registration's handle of a writer generation. Every other
/// failure is the internal agent error it was.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn resume_observation_read_error(
    session_id: &SessionId,
    error: meerkat_runtime::store::RuntimeStoreError,
) -> SessionError {
    if error.is_refused_until_reopen() {
        SessionError::Store(Box::new(error))
    } else {
        SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
            "failed to atomically observe resume authority for session '{session_id}': {error}"
        )))
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl<B> MobSessionService for meerkat_session::PersistentSessionService<B>
where
    B: meerkat_session::SessionAgentBuilder + 'static,
{
    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        meerkat_session::PersistentSessionService::<B>::session_comms_identity_root(self)
    }

    async fn await_removed_actor_exit(&self, session_id: &SessionId) {
        #[cfg(not(target_arch = "wasm32"))]
        meerkat_session::PersistentSessionService::<B>::await_removed_actor_exit(self, session_id)
            .await;
        #[cfg(target_arch = "wasm32")]
        let _ = session_id;
    }

    // Forwarded to the service that owns the retained exits.
    fn removed_actor_exits_read(&self) -> Option<meerkat_session::RemovedActorExitsRead> {
        Some(meerkat_session::PersistentSessionService::<B>::removed_actor_exits_read(self))
    }

    async fn recorded_auth_binding(
        &self,
        auth_binding: &meerkat_core::AuthBindingRef,
    ) -> Result<Option<meerkat_core::AuthBindingRef>, SessionError> {
        meerkat_session::PersistentSessionService::<B>::recorded_auth_binding(self, auth_binding)
            .await
    }

    async fn require_input_resume(
        &self,
        session_id: &meerkat_core::SessionId,
        run_id: &meerkat_core::RunId,
    ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
        meerkat_session::PersistentSessionService::<B>::require_input_resume(
            self, session_id, run_id,
        )
        .await
    }

    async fn append_system_notice_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
        record: meerkat_core::types::SystemNoticeRecord,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::append_system_notice_under_runtime_turn_boundary(
            self, session_id, record,
        )
        .await
        .map(|_| ())
    }

    async fn activate_instruction_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
        request: meerkat_core::InstructionActivationRequest,
        write_fence: Option<Arc<dyn meerkat_runtime::RuntimeStoreWriteFence>>,
    ) -> Result<meerkat_core::InstructionActivationMutation, SessionError> {
        meerkat_session::PersistentSessionService::<B>::activate_instruction_under_runtime_turn_boundary(
            self, session_id, request, write_fence,
        )
        .await
    }

    async fn record_member_instruction_target(
        self: Arc<Self>,
        delivery: crate::operator_instruction::MemberInstructionDelivery,
    ) -> Result<
        meerkat_core::InstructionRecordReceipt,
        meerkat_core::service::SessionInstructionError,
    > {
        let (session_id, record) = delivery.into_parts();
        self.record_mob_instruction_target(&session_id, record)
            .await
    }

    async fn release_member_instruction_target(
        self: Arc<Self>,
        release: crate::operator_instruction::MemberInstructionRelease,
    ) -> Result<
        meerkat_core::InstructionReleaseDisposition,
        meerkat_core::service::SessionInstructionError,
    > {
        self.release_mob_instruction_target(release.session_id(), release.mob_id().as_str())
            .await
    }

    async fn read_member_instructions(
        &self,
        session_ids: &[SessionId],
    ) -> Vec<
        Result<
            meerkat_core::service::SessionInstructionRead,
            meerkat_core::service::SessionInstructionError,
        >,
    > {
        self.read_sessions_instructions(session_ids).await
    }

    async fn read_member_guidance(
        &self,
        session_id: &SessionId,
    ) -> Result<
        meerkat_core::service::SessionGuidanceRead,
        meerkat_core::service::SessionGuidanceReadError,
    > {
        <Self as meerkat_core::service::SessionServiceGuidanceExt>::read_session_guidance(
            self, session_id,
        )
        .await
    }

    async fn bind_seated_member_session(
        &self,
        session_id: &SessionId,
        mob_id: &str,
        member: &str,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::bind_seated_member_session(
            self, session_id, mob_id, member,
        )
        .await
    }

    async fn publish_boundary_appends_discarded_for_actor(
        &self,
        actor_witness: &meerkat_session::LiveSessionActorWitness,
        discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::publish_boundary_appends_discarded_for_actor(
            self, actor_witness, discarded,
        ).await
    }

    async fn publish_settled_run_terminal_for_actor(
        &self,
        actor_witness: &meerkat_session::LiveSessionActorWitness,
        settled: &meerkat_core::lifecycle::SettledRunTerminal,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::publish_settled_run_terminal_for_actor(
            self,
            actor_witness,
            settled,
        )
        .await
    }

    /// The persistent service owns durable session bodies, so it IS the
    /// capability source runtime (the impl lives at the bottom of this file).
    fn forked_participant_source_runtime(
        self: Arc<Self>,
    ) -> Option<Arc<dyn crate::forked_participant::ForkedParticipantSourceRuntime>> {
        Some(self)
    }

    #[cfg(feature = "openai-live")]
    async fn commit_live_delegation_final_transcript(
        &self,
        machine: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: meerkat_core::RealtimeTranscriptEvent,
    ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError> {
        self.commit_live_user_transcript_final_with_machine(
            machine,
            session_id,
            provisional,
            Some(final_event),
        )
        .await
    }

    #[cfg(not(feature = "openai-live"))]
    async fn commit_live_delegation_final_transcript(
        &self,
        _machine: &meerkat_runtime::MeerkatMachine,
        _session_id: &SessionId,
        _provisional: meerkat_core::ProvisionalLiveHandoff,
        _final_event: meerkat_core::RealtimeTranscriptEvent,
    ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError> {
        Err(SessionError::Unsupported(
            "live delegation canonical projection requires the openai-live feature".into(),
        ))
    }

    #[cfg(feature = "openai-live")]
    async fn commit_live_delegation_final_transcript_at_turn_boundary(
        &self,
        machine: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: meerkat_core::RealtimeTranscriptEvent,
        bound: std::time::Duration,
    ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError> {
        self.commit_live_user_transcript_final_with_machine_at_turn_boundary(
            machine,
            session_id,
            provisional,
            Some(final_event),
            bound,
        )
        .await
    }

    #[cfg(feature = "openai-live")]
    async fn commit_live_delegation_represented_transcript_at_turn_boundary(
        &self,
        machine: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: meerkat_core::RealtimeTranscriptEvent,
        represented: Vec<meerkat_core::RepresentedLiveUserRow>,
        bound: std::time::Duration,
    ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError> {
        self.commit_live_user_transcript_represented_with_machine_at_turn_boundary(
            machine,
            session_id,
            provisional,
            final_event,
            represented,
            bound,
        )
        .await
    }

    #[cfg(not(feature = "openai-live"))]
    async fn commit_live_delegation_final_transcript_at_turn_boundary(
        &self,
        _machine: &meerkat_runtime::MeerkatMachine,
        _session_id: &SessionId,
        _provisional: meerkat_core::ProvisionalLiveHandoff,
        _final_event: meerkat_core::RealtimeTranscriptEvent,
        _bound: std::time::Duration,
    ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError> {
        Err(SessionError::Unsupported(
            "live delegation canonical projection requires the openai-live feature".into(),
        ))
    }

    #[cfg(feature = "openai-live")]
    async fn validate_live_bridge_member_eligibility(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.validate_live_bridge_member_eligibility(session_id)
            .await
    }

    #[cfg(feature = "openai-live")]
    async fn start_live_bridge_member_operation(
        &self,
        request: super::LiveBridgeOperationRequest,
        cancellation: super::LiveBridgeOperationCancellationSignal,
    ) -> Result<super::LiveBridgeOperationTerminalFuture, super::LiveBridgeOperationStartError>
    {
        start_live_bridge_on_session_actor(
            self.start_live_bridge_operation(
                request.admission().session_id(),
                request.session_operation_request()?,
                cancellation.receiver(),
            )
            .await,
            request.max_output_bytes(),
        )
    }

    #[cfg(feature = "openai-live")]
    async fn capture_live_bridge_execution_snapshot(
        &self,
        session_id: &SessionId,
        agent_identity: &str,
    ) -> Result<super::LiveBridgeExecutionSnapshot, SessionError> {
        let session = self.export_live_session(session_id).await?;
        super::LiveBridgeExecutionSnapshot::from_generation_bound_session(session, agent_identity)
            .map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    error.to_string(),
                ))
            })
    }

    async fn create_session_under_runtime_turn_boundary(
        &self,
        req: meerkat_core::service::CreateSessionRequest,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        let admission = self.reserve_create_session_admission().await?;
        self.create_session_with_reserved_admission_under_runtime_turn_boundary(req, admission)
            .await
    }

    async fn settle_durable_tail_before_cold_start(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        // #1813: the hosting claim is taken first and handed over by move; a
        // session another runtime owner hosts is refused here, typed, before
        // any recovery.
        let claim = self.grant_session_hosting(session_id)?;
        // The mob settles its own member's session: it is that session's
        // owner, so the settle never asks the owner to wake it.
        self.prepare_cold_attach_as_owner(session_id, claim).await
    }

    async fn settle_durable_tail_before_cold_start_reporting(
        &self,
        session_id: &SessionId,
    ) -> Result<ColdStartTailSettlement, SessionError> {
        // #1813, as for the plain settle: the hosting claim first, by move.
        let claim = self.grant_session_hosting(session_id)?;
        Ok(
            match self
                .prepare_cold_attach_reporting_as_owner(session_id, claim)
                .await?
            {
                meerkat_session::ColdAttachSettlement::ContinuesOpenRun { run_id, committed } => {
                    ColdStartTailSettlement::ContinuesOpenRun { run_id, committed }
                }
                _ => ColdStartTailSettlement::Settled,
            },
        )
    }

    async fn settle_owed_compaction_projections(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_session::OwedCompactionSettlement, SessionError> {
        // Fully qualified: the inherent method and this trait method share a
        // name, and the inherent one owns the settle.
        meerkat_session::PersistentSessionService::<B>::settle_owed_compaction_projections(
            self, session_id,
        )
        .await
    }

    async fn materialize_session_resume_verdict(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionResumeVerdict, SessionError> {
        persistent_session_resume_verdict(
            session_id,
            self.prepare_committed_boundary_resume(session_id).await?,
        )
    }

    async fn materialize_session_resume_verdict_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionResumeVerdict, SessionError> {
        persistent_session_resume_verdict(
            session_id,
            self.prepare_committed_boundary_resume_under_runtime_turn_boundary(session_id)
                .await?,
        )
    }

    async fn create_session_with_actor_witness_under_runtime_turn_boundary(
        &self,
        req: meerkat_core::service::CreateSessionRequest,
        resume_preparation: Option<SessionResumePreparationReceipt>,
        actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        let resume_preparation = match resume_preparation {
            Some(preparation) => {
                let session_id = req
                    .build
                    .as_ref()
                    .and_then(|build| build.resume_session.as_ref())
                    .map(|session| session.id())
                    .ok_or_else(|| {
                        SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                            "persistent actor materialization carried a resume preparation receipt without its session body"
                                .to_string(),
                        ))
                    })?;
                Some(preparation.into_persistent_for(session_id)?)
            }
            None => None,
        };
        let admission = self.reserve_create_session_admission().await?;
        self.create_session_with_reserved_admission_and_actor_witness_under_runtime_turn_boundary(
            req,
            admission,
            resume_preparation,
            actor_witness_slot,
        )
        .await
    }

    async fn enqueue_committed_parent_session_boundary_after_runtime_turn(
        &self,
        session_id: &SessionId,
        runtime_adapter: &meerkat_runtime::MeerkatMachine,
    ) -> Result<usize, SessionError> {
        #[cfg(not(feature = "openai-live"))]
        {
            let _ = (session_id, runtime_adapter);
            return Ok(0);
        }
        #[cfg(feature = "openai-live")]
        {
            // Ordinary Mob turns do not own a live-context projection. Check the
            // machine's active binding before exporting the committed session
            // boundary, because that export may otherwise re-read and digest the
            // whole durable transcript merely to discover the no-op downstream.
            if !runtime_adapter
                .has_live_context_projection_target(session_id)
                .await
            {
                return Ok(0);
            }
            let (committed, store_commit_authority) =
            meerkat_session::PersistentSessionService::<B>::export_live_context_committed_boundary(
                self, session_id,
            )
            .await?;
            runtime_adapter
            .enqueue_committed_parent_session_boundary(
                session_id,
                &committed,
                &store_commit_authority,
            )
            .await
            .map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "failed to enqueue committed Mob parent-session boundary for {session_id}: {error}"
                )))
            })
        }
    }

    #[cfg(feature = "runtime-adapter")]
    async fn create_session_with_machine_archived_resume_authority(
        &self,
        req: meerkat_core::service::CreateSessionRequest,
        authorization: meerkat_runtime::ArchivedSessionActorMaterializationAuthorization,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        let admission = self.reserve_create_session_admission().await?;
        self.create_session_with_reserved_machine_archived_resume_admission(
            req,
            admission,
            authorization,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn create_session_with_machine_archived_resume_authority_under_runtime_turn_boundary(
        &self,
        req: meerkat_core::service::CreateSessionRequest,
        authorization: meerkat_runtime::ArchivedSessionActorMaterializationAuthorization,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        let admission = self.reserve_create_session_admission().await?;
        self.create_session_with_reserved_machine_archived_resume_admission_under_runtime_turn_boundary(
            req,
            admission,
            authorization,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn create_session_with_machine_archived_resume_authority_and_actor_witness_under_runtime_turn_boundary(
        &self,
        req: meerkat_core::service::CreateSessionRequest,
        authorization: meerkat_runtime::ArchivedSessionActorMaterializationAuthorization,
        resume_preparation: SessionResumePreparationReceipt,
        actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
    ) -> Result<meerkat_core::RunResult, SessionError> {
        let session_id = req
            .build
            .as_ref()
            .and_then(|build| build.resume_session.as_ref())
            .map(|session| session.id())
            .ok_or_else(|| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "machine-authorized archived resume omitted its session body".to_string(),
                ))
            })?;
        let resume_preparation = resume_preparation.into_persistent_for(session_id)?;
        let admission = self.reserve_create_session_admission().await?;
        self.create_session_with_reserved_machine_archived_resume_admission_and_actor_witness_under_runtime_turn_boundary(
            req,
            admission,
            authorization,
            resume_preparation,
            actor_witness_slot,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn authorize_revivable_retired_session(
        &self,
        session_id: &SessionId,
        authority: meerkat_runtime::PreparedArchivedResumeCommitLease,
    ) -> Result<meerkat_runtime::AuthorizedArchivedResumeCommitLease, SessionError> {
        self.revive_archived_session_with_prepared_materialization(session_id, authority)
            .await
    }
    fn supports_persistent_sessions(&self) -> bool {
        true
    }

    fn persisted_session_authority_read_cost(&self) -> PersistedSessionAuthorityReadCost {
        match self.runtime_store().session_boundary_authority_read_cost() {
            meerkat_runtime::store::RuntimeSessionAuthorityReadCost::Bounded => {
                PersistedSessionAuthorityReadCost::Bounded
            }
            meerkat_runtime::store::RuntimeSessionAuthorityReadCost::Unsupported => {
                PersistedSessionAuthorityReadCost::Unsupported
            }
        }
    }

    async fn observe_persisted_session_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<crate::identity::IdentitySessionStoreAuthority>, SessionError> {
        let authority =
            meerkat_session::PersistentSessionService::<B>::observe_persisted_session_authority(
                self, session_id,
            )
            .await?;
        Ok(authority.map(crate::identity::IdentitySessionStoreAuthority::from_runtime_authority))
    }

    async fn observe_session_resume_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionResumeAuthority, SessionError> {
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(session_id);
        let observation = self
            .runtime_store()
            .load_session_resume_observation(&runtime_id)
            .await
            .map_err(|error| resume_observation_read_error(session_id, error))?;
        Ok(SessionResumeAuthority {
            observation: Some(observation),
        })
    }

    async fn live_session_actor_registered(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        Ok(
            meerkat_session::PersistentSessionService::<B>::live_session_actor_registered(
                self, session_id,
            )
            .await,
        )
    }

    async fn runtime_turn_lost_its_host_runtime(
        &self,
        session_id: &SessionId,
        run_id: Option<&meerkat_core::lifecycle::RunId>,
    ) -> bool {
        meerkat_session::PersistentSessionService::<B>::runtime_turn_lost_its_host_runtime(
            self, session_id, run_id,
        )
        .await
    }

    async fn subscribe_session_activity(
        &self,
        session_id: &SessionId,
    ) -> Result<MemberSessionActivity, SessionError> {
        Ok(
            meerkat_session::PersistentSessionService::<B>::session_activity_watch(
                self, session_id,
            )
            .await
            .map_or_else(MemberSessionActivity::inactive, MemberSessionActivity::live),
        )
    }

    #[cfg(feature = "runtime-adapter")]
    fn acquire_runtime_adapter(
        &self,
        explicit: Option<Arc<meerkat_runtime::MeerkatMachine>>,
    ) -> Result<Option<Arc<meerkat_runtime::MeerkatMachine>>, meerkat_runtime::RuntimeDriverError>
    {
        meerkat_session::PersistentSessionService::<B>::acquire_canonical_runtime_adapter(
            self, explicit,
        )
        .map(Some)
    }

    #[cfg(feature = "runtime-adapter")]
    fn supports_runtime_turn_apply(&self) -> bool {
        true
    }

    async fn load_persisted_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Session>, SessionError> {
        let session = self.load_authoritative_session(session_id).await?;
        hide_archived_persisted_session(self, session_id, session).await
    }

    async fn load_persisted_session_tolerating_tail(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Session>, SessionError> {
        let session = self
            .load_committed_session_tolerating_tail(session_id)
            .await?;
        hide_archived_persisted_session(self, session_id, session).await
    }

    async fn provisional_tail_stands(&self, session_id: &SessionId) -> Result<bool, SessionError> {
        meerkat_session::PersistentSessionService::<B>::provisional_tail_stands(self, session_id)
            .await
    }

    async fn observe_live_durable_source(
        &self,
        session_id: &SessionId,
    ) -> Result<LiveDurableSourceObservation, SessionError> {
        meerkat_session::PersistentSessionService::<B>::observe_live_durable_source(
            self, session_id,
        )
        .await
    }

    /// Live members answer from the actor's published watches, never from
    /// the session task (which serves no command while a turn runs); other
    /// members answer from the committed durable head through the read-only
    /// body observation, which never writes and never replays the rewrite
    /// audit, and which serves the committed snapshot while a run's
    /// provisional tail stands ahead of it. An archived session has no
    /// readable view.
    async fn observe_member_status_view(
        &self,
        session_id: &SessionId,
    ) -> Result<MemberStatusSessionView, SessionError> {
        if let Some(view) =
            meerkat_session::PersistentSessionService::<B>::observe_live_session_view(
                self, session_id,
            )
            .await?
        {
            return Ok(MemberStatusSessionView::live_watch(
                view.state.last_assistant_text,
                view.billing.total_tokens,
            ));
        }
        let Some(session) = self
            .observe_authoritative_session_body_tolerating_tail(session_id)
            .await?
        else {
            return Ok(MemberStatusSessionView::absent());
        };
        if self
            .session_archived_by_authority(session_id, &session)
            .await?
        {
            return Ok(MemberStatusSessionView::absent());
        }
        Ok(MemberStatusSessionView::durable_head(
            session.last_assistant_text(),
            session.total_tokens(),
        ))
    }

    async fn fork_persisted_session(
        &self,
        source_session_id: &SessionId,
        message_count: Option<usize>,
        tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
        target: meerkat_core::DurableSessionForkTarget,
    ) -> Result<meerkat_core::SessionForkResult, SessionError> {
        meerkat_session::PersistentSessionService::<B>::fork_durable_session(
            self,
            source_session_id,
            message_count,
            tool_access_policy,
            Some(target),
        )
        .await
    }

    async fn fork_persisted_session_at_turn_boundary(
        &self,
        source_session_id: &SessionId,
        message_count: Option<usize>,
        tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
        target: meerkat_core::DurableSessionForkTarget,
        bound: std::time::Duration,
    ) -> Result<meerkat_core::DurableForkAtTurnBoundary, SessionError> {
        meerkat_session::PersistentSessionService::<B>::fork_durable_session_at_turn_boundary(
            self,
            source_session_id,
            message_count,
            tool_access_policy,
            target,
            bound,
        )
        .await
    }

    async fn preflight_member_rewind_fork(
        &self,
        fork: &MemberRewindFork,
    ) -> Result<meerkat_core::service::MemberRewindForkEvidence, SessionError> {
        meerkat_session::PersistentSessionService::<B>::preflight_member_rewind_fork(
            self,
            fork.request(),
        )
        .await
    }

    async fn fork_member_rewind_child(
        &self,
        fork: &MemberRewindFork,
    ) -> Result<meerkat_core::service::MemberRewindChildObservation, SessionError> {
        meerkat_session::PersistentSessionService::<B>::fork_member_rewind_child(
            self,
            fork.request(),
        )
        .await
    }

    async fn observe_member_rewind_child(
        &self,
        planned_child_session_id: &SessionId,
    ) -> Result<Option<meerkat_core::service::MemberRewindChildObservation>, SessionError> {
        meerkat_session::PersistentSessionService::<B>::observe_member_rewind_child(
            self,
            planned_child_session_id,
        )
        .await
    }

    async fn read_member_rewind_lineage_session(
        &self,
        witness: MemberRewindLineageWitness,
        prefix_message_count: usize,
    ) -> Result<meerkat_core::service::MemberRewindLineageRead, SessionError> {
        meerkat_session::PersistentSessionService::<B>::read_member_rewind_lineage_session(
            self,
            witness.session_id(),
            witness.member_binding(),
            prefix_message_count,
        )
        .await
    }

    async fn load_revivable_retired_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Session>, SessionError> {
        match self.load_session_for_resume(session_id).await? {
            ResumeSessionLoad::Revivable(session) => Ok(Some(*session)),
            // An ordinary active document is not this seam's business, and an
            // archived-but-refused one must not read as a plain absence here.
            ResumeSessionLoad::Active(_)
            | ResumeSessionLoad::ArchivedNotRevivable { .. }
            | ResumeSessionLoad::Absent => Ok(None),
        }
    }

    /// Canonical durable terminal first; the runtime record only proves
    /// quiescence. The admitted set is exactly what the downstream revival
    /// transaction accepts, so this seam cannot hand back a document the
    /// promotion step would then refuse.
    async fn load_session_for_resume(
        &self,
        session_id: &SessionId,
    ) -> Result<ResumeSessionLoad, SessionError> {
        let Some(session) = self.observe_authoritative_session_body(session_id).await? else {
            return Ok(ResumeSessionLoad::Absent);
        };
        let runtime_state = self.persisted_runtime_state(session_id).await?;
        let store_archived = self
            .session_archived_by_authority(session_id, &session)
            .await?;
        // Current runtimes own lifecycle in RuntimeStore. An imported
        // pre-runtime document has no such row, so its machine-authored
        // terminal remains the only lifecycle authority until revival mints
        // the current runtime representation.
        let imported_document_archived = runtime_state.is_none()
            && session
                .lifecycle_terminal()
                .is_some_and(meerkat_core::SessionLifecycleTerminal::is_archived);
        let archived = store_archived || imported_document_archived;
        if !archived {
            // A Retired runtime over a non-archived document stays revivable,
            // preserving the pre-fix behaviour for that shape.
            if runtime_state == Some(meerkat_runtime::RuntimeState::Retired) {
                return Ok(ResumeSessionLoad::Revivable(Box::new(session)));
            }
            return Ok(ResumeSessionLoad::Active(Box::new(session)));
        }
        match runtime_state {
            // Quiescent: no executor is attached and no run is in progress, so
            // the exact archived-resume lease cannot race a live writer.
            Some(meerkat_runtime::RuntimeState::Retired | meerkat_runtime::RuntimeState::Idle) => {
                Ok(ResumeSessionLoad::Revivable(Box::new(session)))
            }
            // Pre-runtime-store imports can carry a machine-authored archived
            // document without any runtime row. Absence of runtime authority
            // proves there is no attached executor to race; the retained
            // document is therefore the sole authority and may drive the
            // existing ReviveArchivedSessionDocument transition.
            None => Ok(ResumeSessionLoad::Revivable(Box::new(session))),
            // Live, attached, or running state is not quiescent. Refuse, but
            // say so truthfully.
            other => Ok(ResumeSessionLoad::ArchivedNotRevivable {
                runtime_state: other,
            }),
        }
    }

    /// Metadata-only authoritative read. Same visibility contract as
    /// [`Self::load_persisted_session`] — the archived filter runs through
    /// `session_archived_by_authority_with_terminal`, the terminal-fact
    /// sibling of the full-session overload, so archived sessions read as
    /// `None` on both seams.
    async fn load_persisted_session_metadata(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::PersistedSessionMetadataView>, SessionError> {
        let Some(view) = self.load_authoritative_session_metadata(session_id).await? else {
            return Ok(None);
        };
        if self
            .session_archived_by_authority_with_terminal(
                session_id,
                view.lifecycle_terminal.as_ref(),
            )
            .await?
        {
            return Ok(None);
        }
        Ok(Some(view))
    }

    async fn load_retained_session_metadata(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::PersistedSessionMetadataView>, SessionError> {
        self.load_authoritative_session_metadata(session_id).await
    }

    /// Metadata-only authoritative read of the committed build state: no
    /// transcript row is materialized.
    async fn recorded_build_instructions(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<String>>, SessionError> {
        Ok(self
            .load_authoritative_session_build_state(session_id)
            .await?
            .and_then(|state| state.additional_instructions))
    }

    async fn predecessor_tool_restrictions(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::PredecessorToolRestrictions, SessionError> {
        // The committed record's restrictions, read without materializing the
        // transcript or reconciling or reviving anything.
        meerkat_session::PersistentSessionService::<B>::predecessor_tool_restrictions(
            self, session_id,
        )
        .await
    }

    async fn inherited_visibility_for_rebuild(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::InheritedVisibilityEvidence, SessionError> {
        meerkat_session::PersistentSessionService::<B>::inherited_visibility_for_rebuild(self, id)
            .await
    }

    async fn session_known_to_archive_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        // Direct durable-carrier ownership read, deliberately NOT the
        // visibility-arbitrated / archived-filtered `load_persisted_session`:
        // an already-archived row and a deferred pre-first-turn store row are
        // both still OWNED by this authority. Only a session with neither a
        // store projection nor a runtime snapshot is host-owned.
        meerkat_session::PersistentSessionService::<B>::session_known_to_archive_authority(
            self, session_id,
        )
        .await
    }

    async fn archive_with_mob_lifecycle_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        #[cfg(feature = "runtime-adapter")]
        if let Some(runtime_adapter) = self
            .acquire_runtime_adapter(None)
            .map_err(runtime_acquisition_session_error)?
        {
            return meerkat_session::PersistentSessionService::<B>::archive_with_machine_protocol(
                self,
                session_id,
                meerkat_session::MachineSessionArchiveProtocol::from_machine(
                    runtime_adapter.as_ref(),
                ),
            )
            .await;
        }

        <Self as SessionService>::archive(self, session_id).await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn settle_cold_predecessor_with_mob_lifecycle_authority_before(
        &self,
        session_id: &SessionId,
        claim: &meerkat_core::session_hosting::HostingClaim,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<
        meerkat_runtime::ColdPredecessorSettlement,
        meerkat_session::ColdPredecessorSettleError,
    > {
        meerkat_session::PersistentSessionService::<B>::settle_cold_predecessor_before(
            self, session_id, claim, deadline,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_and_hook_before(
        &self,
        session_id: &SessionId,
        deadline: meerkat_core::time_compat::Instant,
        post_commit_hook: Option<Arc<dyn meerkat_runtime::MachineSessionArchivePostCommitHook>>,
    ) -> Result<(), SessionError> {
        if let Some(runtime_adapter) = self
            .acquire_runtime_adapter(None)
            .map_err(runtime_acquisition_session_error)?
        {
            return meerkat_session::PersistentSessionService::<B>::archive_with_machine_protocol_under_runtime_turn_boundary_and_hook_before(
                self,
                session_id,
                meerkat_session::MachineSessionArchiveProtocol::from_machine(
                    runtime_adapter.as_ref(),
                ),
                deadline,
                post_commit_hook,
            )
            .await;
        }
        if post_commit_hook.is_some() {
            return Err(SessionError::Unsupported(format!(
                "non-runtime persistent session {session_id} cannot run a pre-retire archive hook"
            )));
        }
        <Self as SessionService>::archive(self, session_id).await
    }

    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        #[cfg(feature = "runtime-adapter")]
        if let Some(runtime_adapter) = self
            .acquire_runtime_adapter(None)
            .map_err(runtime_acquisition_session_error)?
        {
            return meerkat_session::PersistentSessionService::<B>::archive_with_machine_protocol_under_runtime_turn_boundary(
                self,
                session_id,
                meerkat_session::MachineSessionArchiveProtocol::from_machine(
                    runtime_adapter.as_ref(),
                ),
            )
            .await;
        }

        <Self as SessionService>::archive(self, session_id).await
    }

    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before(
        &self,
        session_id: &SessionId,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<(), SessionError> {
        #[cfg(feature = "runtime-adapter")]
        if let Some(runtime_adapter) = self
            .acquire_runtime_adapter(None)
            .map_err(runtime_acquisition_session_error)?
        {
            return meerkat_session::PersistentSessionService::<B>::archive_with_machine_protocol_under_runtime_turn_boundary_before(
                self,
                session_id,
                meerkat_session::MachineSessionArchiveProtocol::from_machine(
                    runtime_adapter.as_ref(),
                ),
                deadline,
            )
            .await;
        }

        <Self as SessionService>::archive(self, session_id).await
    }

    async fn archived_session_background_work_not_ended(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<String>>, SessionError> {
        meerkat_session::PersistentSessionService::<B>::archived_session_background_work_not_ended(
            self, session_id,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn interrupt_with_machine_authority(
        &self,
        session_id: &SessionId,
        authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::interrupt_with_machine_authority(
            self, session_id, authority,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn interrupt_run_with_machine_authority(
        &self,
        session_id: &SessionId,
        expected_run_id: &RunId,
        authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<bool, SessionError> {
        meerkat_session::PersistentSessionService::<B>::interrupt_run_with_machine_authority(
            self,
            session_id,
            expected_run_id,
            authority,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn suspend_run_with_machine_authority(
        &self,
        session_id: &SessionId,
        expected_run_id: &RunId,
        authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<bool, SessionError> {
        meerkat_session::PersistentSessionService::<B>::suspend_run_with_machine_authority(
            self,
            session_id,
            expected_run_id,
            authority,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn cancel_after_boundary_with_machine_authority(
        &self,
        session_id: &SessionId,
        expected_run_id: &RunId,
        authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::cancel_after_boundary_with_machine_authority(
            self, session_id, expected_run_id, authority,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn cancel_current_after_boundary_with_machine_authority(
        &self,
        session_id: &SessionId,
        authority: meerkat_runtime::MachineSessionControlAuthority,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::cancel_current_after_boundary_with_machine_authority(
            self, session_id, authority,
        )
        .await
    }

    async fn execution_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<AgentExecutionSnapshot>, SessionError> {
        meerkat_session::PersistentSessionService::<B>::execution_snapshot(self, session_id).await
    }

    async fn tool_scope_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<ToolScopeSnapshot>, SessionError> {
        meerkat_session::PersistentSessionService::<B>::tool_scope_snapshot(self, session_id).await
    }

    async fn fork_source_tools(
        &self,
        session_id: &SessionId,
    ) -> meerkat_core::fork_notice::ForkSeedSourceTools {
        meerkat_session::PersistentSessionService::<B>::fork_source_tools(self, session_id).await
    }

    async fn standalone_tool_caller_actor(
        &self,
        id: &SessionId,
    ) -> Option<meerkat_session::LiveSessionActorWitness> {
        self.standalone_mint_actor_witness(id).await
    }

    async fn tool_catalog_view(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::ToolCatalogView>, SessionError> {
        meerkat_session::PersistentSessionService::<B>::tool_catalog_view(self, session_id).await
    }

    async fn live_visible_tool_defs(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<meerkat_core::ToolDef>>, SessionError> {
        meerkat_session::PersistentSessionService::<B>::live_visible_tool_defs(self, session_id)
            .await
            .map(Some)
    }

    async fn external_tool_surface_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<ExternalToolSurfaceSnapshot>, SessionError> {
        meerkat_session::PersistentSessionService::<B>::external_tool_surface_snapshot(
            self, session_id,
        )
        .await
    }

    async fn peer_ingress_runtime_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<PeerIngressRuntimeSnapshot>, SessionError> {
        let Some(runtime) = self.comms_runtime(session_id).await else {
            return Ok(None);
        };

        match runtime.peer_ingress_runtime_snapshot().await {
            Ok(snapshot) => Ok(Some(snapshot)),
            Err(CommsCapabilityError::Unsupported(_)) => Ok(None),
            Err(error) => Err(SessionError::Unsupported(error.to_string())),
        }
    }

    async fn subscribe_session_events(
        &self,
        session_id: &SessionId,
    ) -> Result<EventStream, StreamError> {
        meerkat_session::PersistentSessionService::<B>::subscribe_session_events(self, session_id)
            .await
    }

    async fn subscribe_agent_session_events_from(
        &self,
        session_id: &SessionId,
        cursor: meerkat_core::comms::SessionEventCursor,
    ) -> Result<AgentEventSubscription, StreamError> {
        meerkat_session::PersistentSessionService::<B>::subscribe_live_actor_session_events_from(
            self, session_id, cursor,
        )
        .await
        .map(AgentEventSubscription::from)
    }

    async fn discard_live_session(&self, session_id: &SessionId) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::discard_live_session(self, session_id).await
    }

    async fn await_event_projection_drain(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        meerkat_session::PersistentSessionService::<B>::event_log_await_projection_drain(
            self, session_id,
        )
        .await
    }

    async fn apply_runtime_turn(
        &self,
        session_id: &SessionId,
        run_id: RunId,
        req: StartTurnRequest,
        boundary: RunApplyBoundary,
        contributing_input_ids: Vec<InputId>,
    ) -> Result<CoreApplyOutput, SessionError> {
        meerkat_session::PersistentSessionService::<B>::apply_runtime_turn(
            self,
            session_id,
            run_id,
            req,
            boundary,
            contributing_input_ids,
        )
        .await
    }

    async fn prepare_turn_boundary_delivery_for_active_turn(
        &self,
        session_id: &SessionId,
        expected_run_id: &RunId,
        delivery: meerkat_core::TurnBoundaryDelivery,
    ) -> Result<meerkat_core::CoreBoundaryStageOutput, meerkat_core::CoreBoundaryStageError> {
        meerkat_session::PersistentSessionService::<B>::prepare_live_transient_turn_context_boundary(
            self,
            session_id,
            expected_run_id,
            delivery,
        )
        .await
    }

    async fn checkpoint_committed_runtime_session_snapshot(
        &self,
        session_id: &SessionId,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::checkpoint_committed_runtime_session_snapshot(
            self,
            session_id,
            session_snapshot,
        )
        .await
    }

    async fn acquire_runtime_turn_finalization_guard(
        &self,
        session_id: &SessionId,
    ) -> Result<Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>, SessionError>
    {
        Ok(Box::new(
            meerkat_session::PersistentSessionService::<B>::acquire_runtime_turn_finalization_guard(
                self,
                session_id,
            )
            .await,
        ))
    }

    async fn checkpoint_committed_runtime_session_snapshot_under_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::checkpoint_committed_runtime_session_snapshot_under_runtime_turn_boundary(
            self,
            session_id,
            session_snapshot,
        )
        .await
    }

    async fn acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::acknowledge_committed_runtime_session_boundary_under_runtime_turn_boundary(
            self,
            session_id,
            authority,
        )
        .await
    }

    async fn discard_live_session_after_runtime_stop_terminalized(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::discard_live_session_after_runtime_stop_terminalized(
            self,
            session_id,
        )
        .await
    }

    async fn discard_live_session_after_runtime_stop_terminalized_under_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::discard_live_session_after_runtime_stop_terminalized_under_runtime_turn_boundary(
            self,
            session_id,
        )
            .await
    }

    async fn discard_live_session_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::discard_live_session_under_runtime_turn_boundary(
            self,
            session_id,
        )
        .await
    }

    async fn discard_live_session_actor_under_runtime_turn_boundary(
        &self,
        witness: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<bool, SessionError> {
        meerkat_session::PersistentSessionService::<B>::discard_live_session_actor_under_runtime_turn_boundary(
            self, witness,
        )
        .await
    }

    /// The pin for an owner already holding B, which it never reacquires.
    async fn controller_route_under_runtime_turn_boundary(
        &self,
        actor: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<ControllerRouteObservation, SessionError> {
        ControllerRouteObservation::from_pinned(
            meerkat_session::PersistentSessionService::<B>::pin_controller_client_for_actor_under_runtime_turn_boundary(
                self, actor,
            )
            .await,
            actor,
        )
    }

    /// The pin for an owner already holding B, which it never reacquires.
    async fn pin_controller_client_under_runtime_turn_boundary(
        &self,
        actor: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<meerkat_core::ControllerModelClient, SessionError> {
        meerkat_session::PersistentSessionService::<B>::pin_controller_client_for_actor_under_runtime_turn_boundary(
            self, actor,
        )
        .await
    }

    async fn discard_live_session_actor_after_durability_reload_required(
        &self,
        witness: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<bool, SessionError> {
        meerkat_session::PersistentSessionService::<B>::discard_live_session_actor_after_durability_reload_required(
            self, witness,
        )
        .await
    }

    async fn publish_interaction_terminals_for_actor(
        &self,
        actor_witness: &meerkat_session::LiveSessionActorWitness,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        SessionError,
    > {
        meerkat_session::PersistentSessionService::<B>::publish_interaction_terminals_exact_batch_for_actor(
            self,
            actor_witness,
            events,
        )
        .await
    }

    async fn cancel_all_checkpointers(&self) {
        meerkat_session::PersistentSessionService::<B>::cancel_all_checkpointers(self).await;
    }

    async fn rearm_all_checkpointers(&self) {
        meerkat_session::PersistentSessionService::<B>::rearm_all_checkpointers(self).await;
    }
}

/// Source-runtime seam for forked-participant capabilities.
///
/// The capability service never talks to a session store directly: it asks the
/// runtime that owns the source member to prove a session's execution
/// evidence, to take the planned fork, to prove a planned child's sanitized
/// durable evidence, and to archive a fork session during cleanup.
///
/// Inheritance is enforced here, not requested: the fork carries no tool-policy
/// replacement, so the branch keeps the source's effective tool/auth/realm
/// configuration, and the fork is refused unless the source session really
/// belongs to the named member and realm.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl<B> crate::forked_participant::ForkedParticipantSourceRuntime
    for meerkat_session::PersistentSessionService<B>
where
    B: meerkat_session::SessionAgentBuilder + 'static,
{
    async fn session_execution_evidence(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<crate::forked_participant::SessionExecutionEvidence>, SessionError> {
        let Some(session) =
            meerkat_session::PersistentSessionService::<B>::load_durable_session_body(
                self, session_id,
            )
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(session_execution_evidence_of(&session, session_id)?))
    }

    async fn fork_planned_child(
        &self,
        request: crate::forked_participant::PlannedForkRequest,
    ) -> Result<crate::forked_participant::PlannedForkOutcome, SessionError> {
        // Ownership is proven before the fork, never after: a fork is a durable
        // grant of the source's execution context.
        let source = meerkat_session::PersistentSessionService::<B>::load_durable_session_body(
            self,
            &request.source_session_id,
        )
        .await?
        .ok_or_else(|| SessionError::NotFound {
            id: request.source_session_id.clone(),
        })?;
        let evidence = session_execution_evidence_of(&source, &request.source_session_id)?;
        if evidence.agent_identity.as_ref() != Some(&request.source_identity) {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::ConfigError(format!(
                    "session {} does not belong to member {}",
                    request.source_session_id, request.source_identity
                )),
            ));
        }
        if evidence.realm_id.as_ref() != Some(&request.owner_realm) {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::ConfigError(format!(
                    "session {} does not belong to realm {}",
                    request.source_session_id,
                    request.owner_realm.as_str()
                )),
            ));
        }

        // No tool-access-policy argument: `None` retains the source's effective
        // policy, which is exactly the inheritance issue #159 requires.
        let provenance = meerkat_session::PersistentSessionService::<B>::
            fork_durable_session_with_planned_identity(
                self,
                &request.source_session_id,
                request.prefix_message_count,
                request.planned_child_session_id,
                None,
                None,
                meerkat_session::ForkInstructionPolicies {
                    inherited: request.inherited_instructions,
                    declared: request.declared_instructions,
                },
            )
            .await?;
        Ok(crate::forked_participant::PlannedForkOutcome {
            child_session_id: provenance.fork.session_id.clone(),
            prefix_message_count: provenance.prefix_message_count,
            prefix_digest: provenance.prefix_digest,
        })
    }

    async fn planned_child_evidence(
        &self,
        child_session_id: &SessionId,
    ) -> Result<Option<crate::forked_participant::PlannedChildEvidence>, SessionError> {
        let Some(child) =
            meerkat_session::PersistentSessionService::<B>::load_durable_session_body(
                self,
                child_session_id,
            )
            .await?
        else {
            return Ok(None);
        };
        // The fork appended its instruction re-activation rows after the
        // copied prefix. The evidence measures the prefix, and the suffix must
        // be exactly the rows the fork derives from that prefix.
        let reactivated = child.fork_reactivation_suffix_len().map_err(|error| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                "planned fork child {child_session_id} does not end with its fork re-activation: {error}"
            )))
        })?;
        let prefix_message_count = child.messages().len().saturating_sub(reactivated);
        let prefix_digest = child
            .transcript_prefix_digest(prefix_message_count)
            .map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "failed to digest planned fork child {child_session_id}: {error}"
                )))
            })?;
        Ok(Some(crate::forked_participant::PlannedChildEvidence {
            prefix_digest,
            prefix_message_count,
            execution: session_execution_evidence_of(&child, child_session_id)?,
        }))
    }

    async fn archive_fork_session(&self, child_session_id: &SessionId) -> Result<(), SessionError> {
        match <Self as MobSessionService>::load_session_for_resume(self, child_session_id).await? {
            ResumeSessionLoad::ArchivedNotRevivable { .. } | ResumeSessionLoad::Absent => {
                return Ok(());
            }
            ResumeSessionLoad::Active(_) | ResumeSessionLoad::Revivable(_) => {}
        }
        <Self as MobSessionService>::archive_with_mob_lifecycle_authority(self, child_session_id)
            .await
    }

    async fn bind_fork_session_to_member(
        &self,
        child_session_id: &SessionId,
        mob_id: &str,
        role: &str,
        member: &str,
    ) -> Result<(), SessionError> {
        meerkat_session::PersistentSessionService::<B>::bind_detached_fork_session_to_mob_member(
            self,
            child_session_id,
            meerkat_core::MobMemberBinding {
                mob_id: mob_id.to_string(),
                role: role.to_string(),
                member: member.to_string(),
            },
        )
        .await
    }
}

/// Project one session's sanitized execution evidence.
///
/// References only: the member identity, the realm, the effective tool access
/// policy, and the auth BINDING reference. No credential material and no
/// transcript body leave this function.
#[cfg(not(target_arch = "wasm32"))]
fn session_execution_evidence_of(
    session: &Session,
    session_id: &SessionId,
) -> Result<crate::forked_participant::SessionExecutionEvidence, SessionError> {
    let metadata = session.try_session_metadata().map_err(|error| {
        SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
            "failed to decode session metadata for {session_id}: {error}"
        )))
    })?;
    let Some(metadata) = metadata else {
        return Ok(crate::forked_participant::SessionExecutionEvidence {
            agent_identity: None,
            realm_id: None,
            tool_access_policy: None,
            auth_binding: None,
        });
    };
    Ok(crate::forked_participant::SessionExecutionEvidence {
        agent_identity: metadata
            .mob_member_binding
            .as_ref()
            .map(|binding| crate::ids::AgentIdentity::from(binding.member.clone())),
        realm_id: metadata.realm_id.clone(),
        tool_access_policy: metadata.tooling.tool_access_policy.clone(),
        auth_binding: metadata.auth_binding.clone(),
    })
}
