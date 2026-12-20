//! §23 Runtime traits — RuntimeDriver and RuntimeControlPlane.
//!
//! These define the interface between surfaces and the runtime control-plane.

use meerkat_core::lifecycle::{InputId, RunId};
use serde::{Deserialize, Serialize};

use crate::accept::AcceptOutcome;
use crate::identifiers::LogicalRuntimeId;
use crate::input::Input;
use crate::input_state::{InputLifecycleState, InputState, StoredInputState};
use crate::runtime_event::RuntimeEventEnvelope;
use crate::runtime_state::RuntimeState;

pub use meerkat_core::authorization::ControllerReadinessFailure;

/// Errors from RuntimeDriver operations.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeDriverError {
    /// The native owner declined this input before acceptance.
    /// This is not a terminal failure for existing admitted work.
    #[error("input refused")]
    InputRefused {
        refusal: meerkat_core::OperationRefused,
    },

    #[error("controller input is not ready: {reason}")]
    ControllerReadinessUnavailable { reason: ControllerReadinessFailure },

    /// Administrative replacement cannot remove an unfinished controller.
    #[error("controller credential authority is still in use")]
    ControllerInUse,

    /// The runtime is not in a state that can accept this operation.
    #[error("Runtime not ready: {state}")]
    NotReady { state: RuntimeState },

    /// The owner committed an edit to this session's build. The input was
    /// not admitted. Retry on the successor registration.
    #[error("session build update pending: the current registration must finish first")]
    BuildReleasePending { state: RuntimeState },

    /// The runtime was never registered / does not exist.
    ///
    /// Distinct from [`RuntimeDriverError::Destroyed`] and
    /// [`RuntimeDriverError::NotReady`] with a `Destroyed` state: absence means
    /// the runtime id was never admitted, not that it once existed and was torn
    /// down.
    #[error("Runtime not found: {runtime_id}")]
    NotFound { runtime_id: LogicalRuntimeId },

    /// Input validation failed.
    #[error("Input validation failed: {reason}")]
    ValidationFailed { reason: String },

    /// The key is already bound to different or unprovable prompt semantics.
    #[error("input idempotency conflicts with existing input {existing_id}")]
    InputIdempotencyConflict { existing_id: InputId },

    /// A governed resume of retained work met a terminal policy outcome: the
    /// original work binding is immutably missing or invalid, or the native
    /// owner actually denied it. Unavailable owners, observation and store
    /// failures are never this error.
    #[error("retained work resume refused: {reason:?}")]
    RetainedResumeRefused {
        reason: crate::retained_work::RetainedResumeRefusal,
    },

    /// The runtime has been destroyed.
    #[error("Runtime destroyed")]
    Destroyed,

    /// Another runtime owner hosts this session (another process on the same
    /// realm, or another machine of this process): it holds the session's
    /// hosting claim (#1813). No registration was created and no durable
    /// state was read for registration or written.
    #[error("session {session_id} is served by another runtime owner on this realm")]
    ServedElsewhere {
        session_id: meerkat_core::types::SessionId,
    },

    /// The store selected cross-process hosting claims, but this session's
    /// claim cannot be taken for a reason other than another holder (#1813).
    /// No registration was created and nothing was written without the
    /// claim; the refusal clears once the claim can be taken.
    #[error("hosting claim for session {session_id} is unavailable")]
    HostingUnavailable {
        session_id: meerkat_core::types::SessionId,
    },

    /// The session is withheld from resume by the durable hold `hold` (its
    /// tail held for recovery or refused by recovery, its evidence
    /// quarantined, or its document awaiting the audited-endpoint repair), so
    /// a start or attach of it is refused. Its content is intact and
    /// retained; nothing was written. The refusal clears once the hold is
    /// reconciled.
    #[error("session {session_id} is withheld from resume: {hold}")]
    DurableResumeHeld {
        session_id: meerkat_core::types::SessionId,
        hold: meerkat_core::service::DurableResumeHold,
    },

    /// This registration's claim lineage excluded every earlier holder of
    /// the session's hosting claim, and the issuing consent owner could not
    /// settle yet what a lost owner left in the session's scope (consent
    /// owner loss). No registration was created and nothing was admitted.
    /// The refusal clears once the settlement succeeds.
    #[error("consent owner-loss settlement for session {session_id} is not settled yet")]
    ConsentOwnerLossUnsettled {
        session_id: meerkat_core::types::SessionId,
    },

    /// An admission's durable commit met another writer's mapping in the
    /// input idempotency index (#1813). Admission requires the session's
    /// owner-scoped hosting claim, so the other writer bypassed it: a hosting
    /// invariant was broken. Nothing of this admission was written, and the
    /// shared durability health is reload-required (fail closed, exactly as
    /// any failed admission commit): the registration must cold-reload.
    #[error(
        "hosting claim invariant violated: admission of input {input_id} on runtime \
         {runtime_id} conflicts with another writer on the input idempotency index \
         ({constraint}); the registration requires a cold reload"
    )]
    HostingClaimInvariantViolated {
        runtime_id: String,
        input_id: String,
        /// The qualified key the index stores, when the input carries one.
        idempotency_key: Option<String>,
        constraint: crate::store::InputIdempotencyIndexConstraint,
    },

    /// A live channel's bootstrap delivery barrier was revoked (the channel
    /// closed or its execution was revoked) while a delegation result waited
    /// behind it. The result was not released on that channel; its close-time
    /// disposition belongs to the caller.
    #[error("live context delivery barrier revoked on channel {channel_id}")]
    LiveContextBarrierRevoked {
        session_id: String,
        channel_id: String,
    },

    /// Durable recovery state could not be replayed through canonical runtime authority.
    #[error("Recovery corruption: {reason}")]
    RecoveryCorruption { reason: String },

    /// The input is terminal through a machine transition that stages no
    /// terminal-completion receipt: superseded or coalesced by a later
    /// admission, consumed on accept, cancelled by member-host boot revival,
    /// or abandoned at the stage-attempt cap after a failed batch start. No
    /// public completion exists for it; this is neither corruption nor
    /// retryable absence. `terminal` is the input's machine-owned terminal.
    /// [`crate::MeerkatMachine::input_terminal_receipt`] reports the same rows
    /// as `InputTerminalReceiptRead::TerminalWithoutReceipt`.
    #[error("input {input_id} is terminal ({terminal:?}) without a terminal-completion receipt")]
    InputTerminalWithoutReceipt {
        input_id: InputId,
        terminal: crate::input_state::InputTerminalOutcome,
    },

    /// Fresh lifecycle observation or actuation is temporarily unavailable.
    #[error("Runtime recovery should back off: {reason}")]
    RecoveryBackoff { reason: String },

    /// The exact durable row cannot be safely normalized automatically.
    #[error("Runtime recovery is repair-blocked: {reason}")]
    RecoveryRepairBlocked {
        evidence_digest: Option<String>,
        reason: String,
    },

    /// A reload that was asked to keep one operation cannot keep it
    /// ([`crate::MeerkatMachine::recover_or_discard_reload_required_registration_with_operation_if_current`]
    /// and the reload entries that take the same request). `refusal` says
    /// why. No successor registration was published, nothing of the
    /// registration the reload would have replaced was written once the
    /// store refused its handle, and the registration still waits for a
    /// reload. Not retryable as asked: the same request answers the same.
    /// What changes the answer is the operation's owner asking for the
    /// reload without that operation, or disposing of the registration.
    #[error("the reload of session {session_id} cannot keep operation {operation_id}: {refusal}")]
    ReloadOperationNotKept {
        session_id: meerkat_core::SessionId,
        operation_id: meerkat_core::ops_lifecycle::OperationId,
        refusal: crate::ops_lifecycle::ReloadOperationRefusal,
    },

    /// An input's terminal is not readable yet: its session's durability
    /// degraded while a commit past its deadline still holds the session's
    /// runtime driver. Retryable: the reload settles that commit, and a
    /// later read resolves the terminal.
    #[error("{reason}")]
    InputTerminalNotYetReadable {
        input_id: meerkat_core::lifecycle::InputId,
        reason: String,
    },

    /// An existing-only admission
    /// ([`crate::SessionServiceRuntimeExt::accept_existing_input_with_completion`])
    /// found no input admitted earlier under the input's idempotency key,
    /// and admitted nothing. `key` is that idempotency key, empty when the
    /// input carried none.
    #[error("no input was admitted earlier under idempotency key '{key}'; nothing was admitted")]
    NoExistingAdmission { key: String },

    /// Atomic unregister persistence may already be durable. The live retry
    /// anchor is retained, but no compensating durable rollback may run.
    #[error("Unregister finalization outcome is unknown: {reason}")]
    UnregisterFinalizationOutcomeUnknown { reason: String },

    /// The machine-owned unregister saga still owns this runtime epoch and is
    /// continuing asynchronously. The caller may retry to join the same saga;
    /// this is not permission to replace or abandon the owned executor.
    #[error("Unregister teardown is still in progress for runtime {runtime_id}")]
    UnregisterInProgress { runtime_id: LogicalRuntimeId },

    /// The machine-owned ordinary-stop cleanup coordinator still owns this
    /// runtime epoch. The caller may retry to join the same coordinator; this
    /// is not permission to unregister, replace, or abandon the exact executor.
    #[error("Runtime stop cleanup is still in progress for runtime {runtime_id}")]
    RuntimeStopInProgress { runtime_id: LogicalRuntimeId },

    /// An exact-run interrupt or boundary cancel was accepted for the run, but
    /// its outcome is not settled. For a hard interrupt, the callback exceeded
    /// the caller acknowledgement bound and the process-owned callback still
    /// owns reconciliation; callers may retry the same run to join its result
    /// and must retain their durable lifecycle retry anchor. For an exact-run
    /// boundary cancel, the run's cancel is recorded in its turn state but its
    /// live delivery failed; the attachment may be gone, so no callback need
    /// still be running.
    #[error("Interrupt outcome is not settled for run {run_id}: {reason}")]
    InterruptDispatchOutcomeUnknown { run_id: RunId, reason: String },

    /// A custom exact hard-interrupt callback panicked. The process-owned
    /// dispatch caught the unwind and released its retry slot, so durable
    /// lifecycle authority may retry the same exact run.
    #[error("Hard interrupt callback panicked for run {run_id}: {reason}")]
    InterruptDispatchPanicked { run_id: RunId, reason: String },

    /// The exact runless-terminal publication callback outlived the caller's
    /// acknowledgement budget. Its process-owned dispatch and durable outbox
    /// remain the only retry authority.
    #[error("Runtime terminal publication remains in progress for {runtime_id}")]
    RuntimeTerminalPublicationInProgress { runtime_id: LogicalRuntimeId },

    /// The caller's exact durable ownership witness was superseded by another
    /// runtime owner. Retrying from the same in-memory state is forbidden.
    #[error("Stale runtime authority: {reason}")]
    StaleAuthority { reason: String },

    /// The input's result exists and is preserved, but its scoped
    /// destination is not the session document's current binding, so this
    /// reader may not receive it. Lifecycle facts stay readable.
    #[error("the result of scoped input {input_id} is withheld: its destination is not current")]
    ScopedResultWithheld { input_id: InputId },

    #[error("materialization registration for session {session_id} is no longer current")]
    MaterializationRegistrationNotCurrent { session_id: meerkat_core::SessionId },

    #[error("materialization registration for session {session_id} has another owner")]
    MaterializationRegistrationOwned { session_id: meerkat_core::SessionId },

    /// Internal error.
    #[error("Internal error: {0}")]
    Internal(String),

    /// A scoped destination bind whose `context_generation` does not advance
    /// past the generation the session document is already bound at. A
    /// rebind of the same registration selects a later generation.
    #[error(
        "scoped context generation {requested} does not advance past the bound generation {bound}"
    )]
    ScopedContextGenerationNotAdvanced { bound: u64, requested: u64 },

    /// An unregister's queued-input disposition was refused before anything
    /// started: its requeue max age is under one millisecond or over the cap.
    #[error("unregister queued-input disposition refused: {0}")]
    QueuedInputsRefused(crate::meerkat_machine::UnregisterQueuedInputsError),

    /// A live session's LLM reconfiguration was refused for the
    /// `reasoning_effort` level its target identity carries: the route of
    /// the client built for the target does not accept the level. Nothing
    /// was applied: the session keeps its identity, its client and its
    /// stored params. The message is the refusal's own text; read the
    /// refusal's fields. Boxed to keep the error small.
    #[error("{0}")]
    ReasoningEffortRefused(Box<meerkat_core::ReasoningEffortRefusal>),

    /// Provider authentication prevented the build of the client a
    /// session's LLM reconfiguration, or the judgment of its target, asked
    /// for: for example a sign-in that requires a new sign-in. Nothing was
    /// applied: the session keeps its identity, its client and its stored
    /// params. The message is the failure's public text, which holds typed
    /// routing facts only (and what to do, when the provider runtime stated
    /// a detail); read the failure's fields. Boxed to keep the error small.
    #[error("{}", .0.public_message())]
    ProviderAuthFailed(Box<meerkat_core::service::DetailedProviderAuthFailure>),
}

impl RuntimeDriverError {
    /// The typed session error for a reconfiguration refused for its
    /// `reasoning_effort` level ([`Self::ReasoningEffortRefused`]), or
    /// `None` for any other error. Surfaces use it so the refusal keeps the
    /// wire form a refused build and a refused turn have, instead of
    /// becoming an internal error.
    pub fn reasoning_effort_refused_session_error(&self) -> Option<meerkat_core::SessionError> {
        match self {
            Self::ReasoningEffortRefused(refusal) => Some(meerkat_core::SessionError::Agent(
                meerkat_core::AgentError::ReasoningEffortRefused(refusal.clone()),
            )),
            _ => None,
        }
    }

    /// The typed session error for a reconfiguration whose client build
    /// provider authentication prevented ([`Self::ProviderAuthFailed`]), or
    /// `None` for any other error. Surfaces use it so the failure keeps the
    /// wire form a session build's provider-auth failure has, instead of
    /// becoming an internal error.
    pub fn provider_auth_session_error(&self) -> Option<meerkat_core::SessionError> {
        match self {
            Self::ProviderAuthFailed(detailed) => Some(
                meerkat_core::SessionError::provider_auth_failure_with_detail(
                    detailed.failure.clone(),
                    detailed.detail,
                ),
            ),
            _ => None,
        }
    }

    /// The typed session refusal for a session this runtime owner may not
    /// host (#1813): another runtime owner hosts it, or its hosting claim is
    /// unavailable. `None` for any other error. Surfaces use it so the
    /// refusal keeps its typed wire form instead of becoming an internal
    /// error.
    pub fn hosting_session_error(&self) -> Option<meerkat_core::SessionError> {
        match self {
            Self::ServedElsewhere { session_id } => {
                Some(meerkat_core::SessionError::ServedElsewhere {
                    id: session_id.clone(),
                })
            }
            Self::HostingUnavailable { session_id } => {
                Some(meerkat_core::SessionError::HostingUnavailable {
                    id: session_id.clone(),
                })
            }
            _ => None,
        }
    }

    /// The typed session error for a session whose durable tail is withheld
    /// from resume ([`Self::DurableResumeHeld`]), or `None` for any other
    /// error. Surfaces use it so the hold keeps its typed wire form instead
    /// of becoming an internal error.
    pub fn durable_hold_session_error(&self) -> Option<meerkat_core::SessionError> {
        match self {
            Self::DurableResumeHeld { session_id, hold } => {
                Some(hold.session_error(session_id.clone()))
            }
            _ => None,
        }
    }

    /// The typed retryable session error for a teardown that outlived the
    /// caller's bounded wait (`UnregisterInProgress`, `RuntimeStopInProgress`),
    /// or `None` for any other error. Surfaces use it instead of reporting
    /// a saga that is still completing as an internal error.
    pub fn teardown_in_progress_session_error(&self) -> Option<meerkat_core::SessionError> {
        let (runtime_id, teardown) = match self {
            Self::UnregisterInProgress { runtime_id } => (runtime_id, "unregister"),
            Self::RuntimeStopInProgress { runtime_id } => (runtime_id, "stop"),
            _ => return None,
        };
        Some(meerkat_core::SessionError::runtime_teardown_in_progress(
            self.to_string(),
            runtime_id.to_string(),
            teardown,
        ))
    }
}

/// Errors from RuntimeControlPlane operations.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeControlPlaneError {
    /// The native owner declined this input before acceptance.
    /// This is not a terminal failure for existing admitted work.
    #[error("input refused")]
    InputRefused {
        refusal: meerkat_core::OperationRefused,
    },

    #[error("controller input is not ready: {reason}")]
    ControllerReadinessUnavailable { reason: ControllerReadinessFailure },

    /// Runtime not found.
    #[error("Runtime not found: {0}")]
    NotFound(LogicalRuntimeId),

    /// Invalid state for this operation.
    #[error("Invalid state for operation: {state}")]
    InvalidState { state: RuntimeState },

    /// Store error.
    #[error("Store error: {0}")]
    StoreError(String),

    /// The exact retirement transaction remains process-owned beyond this
    /// caller's absolute deadline. Retrying joins the same transaction.
    #[error("Runtime retirement remains in progress for {runtime_id} at {stage}")]
    RetirementInProgress {
        runtime_id: LogicalRuntimeId,
        stage: String,
    },

    /// This session's claim lineage owes a consent owner-loss settlement
    /// that the issuing consent owner could not complete yet: nothing was
    /// registered or admitted. Retryable: the refusal clears once the
    /// settlement completes.
    #[error("consent owner-loss settlement for session {session_id} is not settled yet")]
    ConsentOwnerLossUnsettled {
        session_id: meerkat_core::types::SessionId,
    },

    /// Internal error.
    #[error("Internal error: {0}")]
    Internal(String),
}

/// Report from a recovery operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryReport {
    /// How many inputs were recovered.
    pub inputs_recovered: usize,
    /// How many inputs were abandoned during recovery.
    pub inputs_abandoned: usize,
    /// How many inputs were re-queued.
    pub inputs_requeued: usize,
    /// Details of recovery actions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
}

/// Report from a retire operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetireReport {
    /// How many non-terminal inputs were abandoned.
    pub inputs_abandoned: usize,
    /// How many inputs are pending drain (will be processed before stopping).
    #[serde(default)]
    pub inputs_pending_drain: usize,
}

/// Report from a reset operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetReport {
    /// How many non-terminal inputs were abandoned.
    pub inputs_abandoned: usize,
}

/// Report from a recycle operation (reset driver and recover state).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecycleReport {
    /// How many inputs were transferred to the new instance.
    pub inputs_transferred: usize,
}

/// Report from a destroy operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DestroyReport {
    /// How many non-terminal inputs were abandoned.
    pub inputs_abandoned: usize,
}

/// The runtime driver — per-session interface for input acceptance and lifecycle.
///
/// Each session gets its own RuntimeDriver instance. The driver manages the
/// InputState ledger, policy resolution, and input queue for that session.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait RuntimeDriver: Send + Sync {
    /// Accept an input into the runtime.
    async fn accept_input(&mut self, input: Input) -> Result<AcceptOutcome, RuntimeDriverError>;

    /// Handle a runtime event (from the event bus).
    async fn on_runtime_event(
        &mut self,
        event: RuntimeEventEnvelope,
    ) -> Result<(), RuntimeDriverError>;

    /// Recover from a crash/restart.
    async fn recover(&mut self) -> Result<RecoveryReport, RuntimeDriverError>;

    /// Get the current runtime state.
    fn runtime_state(&self) -> RuntimeState;

    /// Get the state of a specific input.
    fn input_state(&self, input_id: &InputId) -> Option<&InputState>;

    /// Get the current DSL-owned lifecycle phase of a specific input.
    fn input_phase(&self, input_id: &InputId) -> Option<InputLifecycleState>;

    /// Get the current DSL-owned last run association for a specific input.
    fn input_last_run_id(&self, input_id: &InputId) -> Option<RunId>;

    /// Get the current DSL-owned last boundary sequence for a specific input.
    fn input_last_boundary_sequence(&self, input_id: &InputId) -> Option<u64>;

    /// Get the persisted shell+seed bundle for a specific input.
    fn stored_input_state(&self, input_id: &InputId) -> Option<StoredInputState>;

    /// Snapshot of every ledger entry paired with its DSL-owned seed.
    ///
    /// The live-runtime witness set for terminal-status evaluation: the same
    /// facts a persistent store commits at every lifecycle boundary, read
    /// from the DSL authority instead of disk.
    fn stored_input_states_snapshot(&self) -> Result<Vec<StoredInputState>, RuntimeDriverError>;

    /// Resolve the machine-owned idempotency-key binding to its input id.
    ///
    /// Read-only reconciliation mirror of the generated admission map — it
    /// decides nothing and never registers a binding (the accept-path
    /// admission resolution stays the only mutator).
    fn input_id_for_idempotency_key(&self, idempotency_key: &str) -> Option<InputId>;

    /// List all non-terminal input IDs.
    fn active_input_ids(&self) -> Vec<InputId>;
}

/// The runtime control plane — manages multiple runtime instances.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait RuntimeControlPlane: Send + Sync {
    /// Ingest an input into a specific runtime.
    async fn ingest(
        &self,
        runtime_id: &LogicalRuntimeId,
        input: Input,
    ) -> Result<AcceptOutcome, RuntimeControlPlaneError>;

    /// Publish an event to the logical runtime's current incarnation.
    ///
    /// This command is session-scoped rather than attachment-originated: the
    /// current session mutation gate is its linearization point, and the DSL
    /// transition plus driver callback target that same guarded entry. An
    /// attachment-originated producer that requires stale-incarnation fencing
    /// needs an exact-identity API rather than inferring it from this envelope.
    async fn publish_event(
        &self,
        event: RuntimeEventEnvelope,
    ) -> Result<(), RuntimeControlPlaneError>;

    /// Retire a runtime (no new input, drain existing).
    async fn retire(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RetireReport, RuntimeControlPlaneError>;

    /// Recycle a runtime (reset driver and recover state).
    ///
    /// Refused while the runtime holds a run marked resumable: resume that
    /// run, release it (`MeerkatMachine::release_resumable_run`, which a run
    /// whose tail holds committed work refuses) or settle it
    /// (`MeerkatMachine::settle_retained_run`) first. A stop of the session
    /// is not that: it leaves the runtime stopped, where no recycle is
    /// taken. The refusal is [`RuntimeControlPlaneError::Internal`] with a
    /// text that names the run. A host that needs to know which run is
    /// marked reads it from the runtime (`MeerkatMachine::resumable_run_id`),
    /// not from that text.
    async fn recycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RecycleReport, RuntimeControlPlaneError>;

    /// Reset a runtime (abandon all pending input).
    async fn reset(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<ResetReport, RuntimeControlPlaneError>;

    /// Recover a runtime from crash.
    async fn recover(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RecoveryReport, RuntimeControlPlaneError>;

    /// Get the state of a runtime.
    async fn runtime_state(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RuntimeState, RuntimeControlPlaneError>;

    /// Destroy a runtime (terminal state, no recovery possible).
    async fn destroy(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<DestroyReport, RuntimeControlPlaneError>;

    /// Load a boundary receipt for verification.
    async fn load_boundary_receipt(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
        sequence: u64,
    ) -> Result<Option<meerkat_core::lifecycle::RunBoundaryReceipt>, RuntimeControlPlaneError>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    // Verify traits are object-safe
    fn _assert_driver_object_safe(_: &dyn RuntimeDriver) {}
    fn _assert_control_plane_object_safe(_: &dyn RuntimeControlPlane) {}

    /// A reconfiguration refused for its `reasoning_effort` level projects
    /// the session error a refused build has: the same typed agent error,
    /// so the same structured data. Its text is the refusal's own. No other
    /// error projects it.
    #[test]
    fn a_refused_reconfiguration_projects_the_build_refusals_session_error() {
        let document = serde_json::json!({
            "requested": "max", "provider": "anthropic", "model": "claude-opus-4-5",
            "route": {"backend": "anthropic_api", "api": "messages"},
            "reason": "unsupported_level", "supported": ["low", "medium", "high"],
            "facts": "catalog",
        });
        let refusal: meerkat_core::ReasoningEffortRefusal =
            serde_json::from_value(document.clone()).unwrap();
        let error = RuntimeDriverError::ReasoningEffortRefused(Box::new(refusal.clone()));
        assert_eq!(error.to_string(), refusal.to_string());

        let session_error = error
            .reasoning_effort_refused_session_error()
            .expect("a refused reconfiguration has a typed session error");
        assert!(matches!(
            &session_error,
            meerkat_core::SessionError::Agent(meerkat_core::AgentError::ReasoningEffortRefused(carried))
                if **carried == refusal
        ));
        assert_eq!(
            session_error.structured_data(),
            Some(serde_json::json!({
                "kind": "reasoning_effort_refused",
                "retryable": false,
                "reasoning_effort_refusal": document,
            }))
        );
        assert!(
            RuntimeDriverError::ValidationFailed {
                reason: "another refusal".to_string(),
            }
            .reasoning_effort_refused_session_error()
            .is_none()
        );
        assert!(error.hosting_session_error().is_none());
        assert!(error.teardown_in_progress_session_error().is_none());
    }

    /// A reconfiguration whose client build provider authentication
    /// prevented projects the session error a session build has: the same
    /// typed data, and the failure's public text. No other error projects
    /// it, and it projects no other typed session error.
    #[test]
    fn a_reconfiguration_without_provider_auth_projects_the_builds_session_error() {
        let failure = meerkat_core::service::SessionProviderAuthFailure {
            kind: meerkat_core::AuthErrorKind::UserReauthRequired,
            provider: meerkat_core::Provider::OpenAI,
            realm_id: Some(meerkat_core::RealmId::parse("global").unwrap()),
            binding_id: Some(meerkat_core::BindingId::parse("copilot_openai").unwrap()),
        };
        // A detail the provider runtime stated rides beside the failure and
        // reaches the session error's data and text.
        let refused = Some(meerkat_core::AuthFailureDetail::TokenExchangeRefused);
        let detailed = RuntimeDriverError::ProviderAuthFailed(Box::new(
            meerkat_core::service::DetailedProviderAuthFailure::new(failure.clone(), refused),
        ));
        let detailed_session_error = detailed
            .provider_auth_session_error()
            .expect("a provider-auth failure has a typed session error");
        assert_eq!(
            detailed_session_error.provider_auth_failure_detail(),
            refused
        );
        assert_eq!(
            detailed_session_error.provider_auth_failure_data(),
            Some(failure.clone())
        );
        assert_eq!(detailed.to_string(), detailed_session_error.to_string());

        let error = RuntimeDriverError::ProviderAuthFailed(Box::new(
            meerkat_core::service::DetailedProviderAuthFailure::new(failure.clone(), None),
        ));
        assert_eq!(error.to_string(), failure.public_message());

        let session_error = error
            .provider_auth_session_error()
            .expect("a provider-auth failure has a typed session error");
        assert_eq!(
            session_error.provider_auth_failure_data(),
            Some(failure.clone())
        );
        assert_eq!(
            session_error.structured_data(),
            meerkat_core::SessionError::provider_auth_failure(failure).structured_data()
        );
        assert!(
            RuntimeDriverError::Internal("another failure".to_string())
                .provider_auth_session_error()
                .is_none()
        );
        assert!(error.reasoning_effort_refused_session_error().is_none());
        assert!(error.hosting_session_error().is_none());
        assert!(error.teardown_in_progress_session_error().is_none());
    }

    #[test]
    fn teardown_in_progress_maps_to_typed_retryable_session_error() {
        let runtime_id = LogicalRuntimeId::new("runtime-teardown");
        for (error, teardown) in [
            (
                RuntimeDriverError::UnregisterInProgress {
                    runtime_id: runtime_id.clone(),
                },
                "unregister",
            ),
            (
                RuntimeDriverError::RuntimeStopInProgress {
                    runtime_id: runtime_id.clone(),
                },
                "stop",
            ),
        ] {
            let session_error = error
                .teardown_in_progress_session_error()
                .expect("a teardown in progress has a typed session error");
            assert!(session_error.is_runtime_teardown_in_progress());
            let data = session_error.structured_data().expect("typed data");
            assert_eq!(data["teardown"], teardown);
            assert_eq!(data["runtime_id"], "runtime-teardown");
            assert_eq!(data["code"], "SESSION_BUSY");
            assert_eq!(data["retryable"], true);
        }
        assert!(
            RuntimeDriverError::Internal("boom".to_string())
                .teardown_in_progress_session_error()
                .is_none()
        );
    }

    #[test]
    fn runtime_driver_error_display() {
        let err = RuntimeDriverError::NotReady {
            state: RuntimeState::Initializing,
        };
        assert!(err.to_string().contains("initializing"));

        let err = RuntimeDriverError::ValidationFailed {
            reason: "bad input".into(),
        };
        assert!(err.to_string().contains("bad input"));
    }

    #[test]
    fn runtime_control_plane_error_display() {
        let err = RuntimeControlPlaneError::NotFound(LogicalRuntimeId::new("missing"));
        assert!(err.to_string().contains("missing"));
    }

    #[test]
    fn recovery_report_serde() {
        let report = RecoveryReport {
            inputs_recovered: 5,
            inputs_abandoned: 1,
            inputs_requeued: 3,
            details: vec!["requeued 3 staged inputs".into()],
        };
        let json = serde_json::to_value(&report).unwrap();
        let parsed: RecoveryReport = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.inputs_recovered, 5);
    }
}
