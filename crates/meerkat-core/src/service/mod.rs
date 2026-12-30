//! SessionService trait — canonical lifecycle abstraction.
//!
//! All surfaces (CLI, REST, MCP Server, JSON-RPC) route through `SessionService`.
//! Implementations may be ephemeral (in-memory only) or persistent (backed by a store).

pub mod context_append;
pub mod guidance;
pub mod operator_instructions;
pub mod transport;
pub use context_append::{
    ContextControlFacts, PreparedSystemContextAppend, SystemContextAppendControl,
    SystemContextControlRequest,
};
pub use guidance::{SessionGuidanceRead, SessionGuidanceReadError, SessionServiceGuidanceExt};
pub use operator_instructions::{
    SessionInstructionError, SessionInstructionRead, SessionServiceInstructionExt,
};

use crate::event::AgentEvent;
use crate::event::EventEnvelope;
use crate::lifecycle::RunId;
use crate::lifecycle::run_primitive::{ConversationAppend, CoreRenderable, RuntimeTurnMetadata};
use crate::session::SystemMessageAppendError;
use crate::time_compat::SystemTime;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::types::{ContentInput, HandlingMode, Message, RunResult, SessionId, ToolDef, Usage};
use crate::{
    AgentToolDispatcher, BudgetLimits, HookRunOverrides, OutputSchema, PeerMeta, Provider, Session,
    SessionLlmIdentity, ToolCategoryOverride,
};
use crate::{EventStream, StreamError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock, RwLock};
use tokio::sync::mpsc;

pub use crate::session::{
    TranscriptEditError, TranscriptReplacement, TranscriptRewriteCommit, TranscriptRewriteReason,
    TranscriptRewriteSelection, TranscriptRewriteSemantic,
};

/// Controls whether `create_session()` should execute an initial turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitialTurnPolicy {
    /// Run the initial turn immediately as part of session creation.
    RunImmediately,
    /// Register the session and return without running an initial turn.
    ///
    /// `CreateSessionRequest::deferred_prompt_policy` determines whether the
    /// create-time prompt is discarded or staged for the first later turn.
    Defer,
}

/// How a deferred create request treats its create-time prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DeferredPromptPolicy {
    /// Register the session only; the caller will supply the first runtime input separately.
    #[default]
    Discard,
    /// Persist the create-time prompt and merge it into the first later turn.
    ///
    /// A runtime-authored turn commits it inside its typed appends: folded
    /// ahead of the turn's first user row, or as a user row ahead of its other
    /// appends when the turn has none. The run-start hooks and `RunStarted`
    /// see it exactly as committed. A turn that commits no user row (a pending
    /// continuation, a vetoed or refused run) leaves it pending, so it lands
    /// once. A turn whose input carries directed interaction custody is
    /// refused with `AgentError::StagedPromptDirectedTurnRefused` while the
    /// prompt is staged.
    Stage,
}

/// Errors returned by `SessionService` methods.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// Diagnostics from entered tool work accompany the original session
    /// failure without changing its classification or recovery behavior.
    #[error("{error}")]
    WithSettlementFailures {
        #[source]
        error: Box<SessionError>,
        failures: Vec<crate::ops::ToolDispatchSettlementFailure>,
    },

    /// Runtime authority could not be acquired before the operation started.
    /// Existing admitted work remains intact; this is not a permission verdict.
    #[error("runtime authority unavailable: {reason}")]
    RuntimeUnavailable {
        reason: crate::authorization::ControllerReadinessFailure,
    },

    /// The requested session does not exist.
    #[error("session not found: {id}")]
    NotFound { id: SessionId },

    /// A turn is already in progress on this session.
    #[error("session is busy: {id}")]
    Busy { id: SessionId },

    /// Another runtime owner hosts this session: another process on the same
    /// realm, or another runtime of this process (it holds the session's
    /// hosting claim, #1813). This owner therefore neither attaches the
    /// session nor writes its durable state. Typed so callers route the work
    /// to the hosting owner instead of treating it as a fault. Never retried
    /// here: the claim frees only when the hosting owner stops serving the
    /// session.
    #[error("session {id} is served by another runtime owner on this realm")]
    ServedElsewhere { id: SessionId },

    /// The realm's store selected cross-process hosting claims, but this
    /// session's claim cannot be taken for a reason other than another
    /// holder (the lock file cannot be created or locked, #1813). Nothing was
    /// attached or written without the claim; the refusal clears once the
    /// claim can be taken. The local cause is logged, never carried here.
    #[error("session {id} cannot be hosted: its hosting claim is unavailable on this realm")]
    HostingUnavailable { id: SessionId },

    /// The operation requires persistence but the `session-store` feature is disabled.
    #[error("session persistence is disabled")]
    PersistenceDisabled,

    /// The operation requires compaction but the `session-compaction` feature is disabled.
    #[error("session compaction is disabled")]
    CompactionDisabled,

    /// No turn is currently running on this session.
    #[error("no turn running on session: {id}")]
    NotRunning { id: SessionId },

    /// The durable transcript tail was never committed as a runtime boundary
    /// and machine-authorized recovery has not promoted it yet. The content
    /// is intact and retained; only resume is withheld. Typed so surfaces can
    /// tell "your session is held pending reconciliation" from "the service
    /// has a bug" without reading `Display` text.
    #[error(
        "session {id} has a durable transcript tail that was never committed as a runtime \
         boundary; it is preserved (held for recovery) and cannot be resumed yet"
    )]
    DurableTailHeldForRecovery { id: SessionId },

    /// Machine-authorized recovery REFUSED to commit the durable tail:
    /// persisted runtime facts conflict with the candidate (a non-quiescent
    /// or undecodable lifecycle row, a persisted current-run fact — typically
    /// another live process owning the runtime — or durable boundary receipts
    /// that already cover or contradict the candidate). The content is intact
    /// and retained. Distinct from [`Self::DurableTailHeldForRecovery`]: a
    /// hold awaits reconciliation of ambiguous tail evidence, a refusal
    /// clears by retrying after the conflicting runtime quiesces — or, for
    /// contradictory receipts, needs operator investigation.
    #[error(
        "session {id} has a durable transcript tail whose machine-authorized recovery was \
         refused by conflicting persisted runtime facts (another live runtime, or boundary \
         receipts that already cover or contradict the tail); it is preserved intact — retry \
         after the conflicting runtime quiesces"
    )]
    DurableTailRecoveryRefused { id: SessionId },

    /// The durable evidence for this session is forked or unverifiable, so no
    /// head can be served as authority. The bytes are retained intact; resume
    /// is refused rather than guessed.
    #[error(
        "session {id} durable evidence is forked or unverifiable; retained intact and \
         quarantined from resume"
    )]
    DurableEvidenceQuarantined { id: SessionId },

    /// The committed WholeBlob document's live transcript no longer preserves
    /// its graph-proved audited endpoint, so every read of the session refuses
    /// it. The rows are intact and retained; the session needs the sanctioned
    /// repair (`rkat sessions repair-wholeblob`, or
    /// `PersistentSessionService::repair_whole_blob_audited_endpoint`) before
    /// it can be resumed. Typed so hosts can tell "session needs repair" from
    /// an I/O failure without reading `Display` text.
    #[error(
        "session {id} has a committed WholeBlob document whose live transcript does not \
         preserve its graph-proved audited endpoint; it is preserved intact and needs the \
         sanctioned audited-endpoint repair before it can be resumed"
    )]
    WholeBlobAuditedEndpointDivergence { id: SessionId },

    /// A session store operation failed.
    #[error("store error: {0}")]
    Store(#[source] Box<dyn std::error::Error + Send + Sync>),

    /// An agent-level error occurred during execution.
    #[error("agent error: {0}")]
    Agent(#[from] crate::error::AgentError),

    /// The operation failed with structured error data for protocol surfaces.
    #[error("{message}")]
    FailedWithData {
        message: String,
        data: serde_json::Value,
    },

    /// The selected runtime composition excludes a requested capability.
    #[error(transparent)]
    CapabilityUnavailable(#[from] crate::runtime_profile::RuntimeProfileRefusal),

    /// The requested operation is not supported by this session service.
    #[error("unsupported: {0}")]
    Unsupported(String),

    /// An external durable write authority was superseded before the physical
    /// session boundary committed. No target write was invoked.
    #[error("external session write fence conflict: {reason}")]
    ExternalWriteFenceConflict { reason: String },

    /// An external durable write authority could not be checked without
    /// waiting at the physical session boundary. No target write was invoked.
    #[error("external session write fence backoff: {reason}")]
    ExternalWriteFenceBackoff { reason: String },

    /// A durable fork was refused before commit because of the activation
    /// rows its child would inherit. No child session exists.
    #[error(transparent)]
    ForkInstructionRefused(crate::ForkInstructionRefusal),
}

/// The durable record whose generated restore authority rejected the snapshot.
/// This closed set is safe to return without revealing any stored value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("Stored session settings could not be restored.")]
#[serde(rename_all = "snake_case")]
pub enum SessionRestoreRecord {
    Metadata,
    DeferredTurn,
    LifecycleTerminal,
    BuildState,
}

/// Why a durable session refuses to serve a resume while its content stays
/// intact on disk. Typed companion of
/// [`SessionError::DurableTailHeldForRecovery`],
/// [`SessionError::DurableTailRecoveryRefused`], and
/// [`SessionError::DurableEvidenceQuarantined`] so surfaces route "held,
/// nothing lost" separately from "the service faulted" without parsing prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    any(feature = "schema", feature = "jsonschema"),
    derive(schemars::JsonSchema)
)]
#[serde(rename_all = "snake_case")]
pub enum DurableResumeHold {
    /// A verified durable tail sits past the last committed runtime boundary.
    /// Only the recovery commit may promote or repair it; serving past it
    /// would assert runtime facts that never committed.
    TailHeldForRecovery,
    /// Machine-authorized recovery refused to commit the verified durable
    /// tail because persisted runtime facts conflict with it (a live or
    /// undecodable runtime lifecycle, or receipts that already cover or
    /// contradict the candidate). Retry after the conflicting runtime
    /// quiesces.
    RecoveryRefused,
    /// Durable evidence is forked or unverifiable, so no head is trustworthy
    /// enough to serve as authority.
    EvidenceQuarantined,
    /// The committed WholeBlob document fails its own audited-endpoint guard.
    /// Rows are intact; the sanctioned repair re-anchors the document.
    AuditedEndpointDivergence,
}

impl DurableResumeHold {
    /// Stable wire token; part of the `durable_resume_hold` structured data.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TailHeldForRecovery => "tail_held_for_recovery",
            Self::RecoveryRefused => "recovery_refused",
            Self::EvidenceQuarantined => "evidence_quarantined",
            Self::AuditedEndpointDivergence => "audited_endpoint_divergence",
        }
    }

    /// Inverse of [`Self::as_str`] over the one token table. An unknown token
    /// fails closed as `None` rather than guessing a hold class.
    pub fn from_wire_str(value: &str) -> Option<Self> {
        [
            Self::TailHeldForRecovery,
            Self::RecoveryRefused,
            Self::EvidenceQuarantined,
            Self::AuditedEndpointDivergence,
        ]
        .into_iter()
        .find(|hold| hold.as_str() == value)
    }

    /// The typed session error that carries this hold for session `id`: the
    /// inverse of [`SessionError::durable_resume_hold`].
    pub fn session_error(self, id: SessionId) -> SessionError {
        match self {
            Self::TailHeldForRecovery => SessionError::DurableTailHeldForRecovery { id },
            Self::RecoveryRefused => SessionError::DurableTailRecoveryRefused { id },
            Self::EvidenceQuarantined => SessionError::DurableEvidenceQuarantined { id },
            Self::AuditedEndpointDivergence => {
                SessionError::WholeBlobAuditedEndpointDivergence { id }
            }
        }
    }
}

impl std::fmt::Display for DurableResumeHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Stable structured cause carried when provider authentication prevents
/// session materialization.
///
/// This projection intentionally excludes credential material and provider
/// diagnostics. Hosts can route to the correct login UI from the typed auth
/// class and owner-stamped binding identity without parsing `Display` text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "jsonschema", derive(schemars::JsonSchema))]
pub struct SessionProviderAuthFailure {
    pub kind: crate::AuthErrorKind,
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<crate::RealmId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_id: Option<crate::BindingId>,
}

impl SessionProviderAuthFailure {
    /// Stable secret-free payload for session, Meta, RPC, and MCP surfaces.
    pub fn structured_data(&self) -> serde_json::Value {
        let mut data = serde_json::to_value(self).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(data) = data.as_object_mut() {
            data.insert(
                SessionError::AGENT_BUILD_FAILURE_CAUSE_KEY.to_string(),
                serde_json::Value::String(
                    SessionError::LLM_IDENTITY_UNRESOLVABLE_CAUSE.to_string(),
                ),
            );
            data.insert(
                SessionError::PROVIDER_AUTH_CAUSE_KEY.to_string(),
                serde_json::Value::String(SessionError::PROVIDER_AUTH_CAUSE.to_string()),
            );
        }
        data
    }

    /// Stable public message containing typed routing facts only.
    pub fn public_message(&self) -> String {
        let binding = match (&self.realm_id, &self.binding_id) {
            (Some(realm), Some(binding)) => format!(" binding={realm}/{binding}"),
            _ => String::new(),
        };
        format!(
            "provider authentication failed: provider={} kind={}{}",
            self.provider.as_str(),
            self.kind.as_str(),
            binding
        )
    }
}

/// A provider-auth failure with what its provider runtime added to the
/// kind ([`crate::AuthFailureDetail`]): `token_exchange_refused` on a
/// `source_unavailable` failure says the provider refused the account's
/// token exchange without naming a reason. No detail means nothing is
/// added.
///
/// The released [`SessionProviderAuthFailure`] keeps its members; the detail
/// rides beside it here in process, and on the wire as the member `detail`
/// of the same provider-auth data, by its name. It is never the provider's
/// own words, and a name this build does not know reads as no detail.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DetailedProviderAuthFailure {
    pub failure: SessionProviderAuthFailure,
    pub detail: Option<crate::AuthFailureDetail>,
}

impl DetailedProviderAuthFailure {
    /// Structured-data key of the detail's name beside the failure's members.
    pub const DETAIL_KEY: &'static str = "detail";

    pub fn new(
        failure: SessionProviderAuthFailure,
        detail: Option<crate::AuthFailureDetail>,
    ) -> Self {
        Self { failure, detail }
    }

    /// The failure's payload ([`SessionProviderAuthFailure::structured_data`])
    /// with the detail's name as the member `detail`, when there is one.
    pub fn structured_data(&self) -> serde_json::Value {
        let mut data = self.failure.structured_data();
        if let (Some(detail), Some(data)) = (self.detail, data.as_object_mut()) {
            data.insert(
                Self::DETAIL_KEY.to_string(),
                serde_json::Value::String(detail.as_str().to_string()),
            );
        }
        data
    }

    /// The failure's public message. A detail follows it by its name and by
    /// the sentence that says what to do; the provider's own words never do.
    pub fn public_message(&self) -> String {
        let mut message = self.failure.public_message();
        if let Some(detail) = self.detail {
            message.push_str(" detail=");
            message.push_str(detail.as_str());
            message.push_str(". ");
            message.push_str(detail.what_to_do());
        }
        message
    }
}

/// Stable structured cause carried when a resumed or hot-swapped session
/// switches provider and no route for the new provider shares the session's
/// credential account.
///
/// The switch keeps the account or refuses: it never moves the session onto
/// another account's credential. Hosts can tell the operator which account
/// needs a route for `provider` without parsing `Display` text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "jsonschema", derive(schemars::JsonSchema))]
pub struct SessionCredentialAccountRouteFailure {
    pub provider: Provider,
    pub realm_id: crate::RealmId,
    pub account: crate::CredentialAccountId,
}

impl SessionCredentialAccountRouteFailure {
    /// Stable secret-free payload for session, Meta, RPC, and MCP surfaces.
    pub fn structured_data(&self) -> serde_json::Value {
        let mut data = serde_json::to_value(self).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(data) = data.as_object_mut() {
            data.insert(
                SessionError::AGENT_BUILD_FAILURE_CAUSE_KEY.to_string(),
                serde_json::Value::String(
                    SessionError::LLM_IDENTITY_UNRESOLVABLE_CAUSE.to_string(),
                ),
            );
            data.insert(
                SessionError::PROVIDER_AUTH_CAUSE_KEY.to_string(),
                serde_json::Value::String(SessionError::CREDENTIAL_ACCOUNT_ROUTE_CAUSE.to_string()),
            );
        }
        data
    }

    /// Stable public message containing typed routing facts only.
    pub fn public_message(&self) -> String {
        format!(
            "provider switch to '{}' has no route sharing credential account '{}:{}'; set auth_binding explicitly to change accounts",
            self.provider.as_str(),
            self.realm_id,
            self.account
        )
    }
}

/// What the account behind a session's route states about a model it does
/// not serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "jsonschema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionAccountModelRefusalReason {
    /// The account's model list does not name the model.
    NotOffered,
    /// The account lists the model with a policy state that is not
    /// `enabled`.
    PolicyNotEnabled,
    /// The account lists the model with an empty endpoint list.
    NoEndpoints,
    /// The account offers the model only on endpoints Meerkat does not
    /// speak.
    UnsupportedEndpoints,
}

impl SessionAccountModelRefusalReason {
    /// The reason's wire word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotOffered => "not_offered",
            Self::PolicyNotEnabled => "policy_not_enabled",
            Self::NoEndpoints => "no_endpoints",
            Self::UnsupportedEndpoints => "unsupported_endpoints",
        }
    }
}

/// Stable structured cause carried when a session cannot be built because
/// the account behind its route does not serve the model the caller named.
///
/// The caller chose the model, so surfaces answer the invalid-params class
/// and the refusal is not retryable as sent: another model, or a change on
/// the account, is needed. `available` holds the ids the account offers
/// when it does not name the model, and `policy_state` the state the
/// account states when its policy for the model is not `enabled`. No
/// credential material and none of the provider's own words are carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "jsonschema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionAccountModelRefusal {
    pub reason: SessionAccountModelRefusalReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Provider>,
    pub model: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<crate::RealmId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_id: Option<crate::BindingId>,
}

impl SessionAccountModelRefusal {
    /// A refusal of `model` for `reason`, naming nothing else.
    pub fn new(reason: SessionAccountModelRefusalReason, model: impl Into<String>) -> Self {
        Self {
            reason,
            provider: None,
            model: model.into(),
            available: Vec::new(),
            policy_state: None,
            realm_id: None,
            binding_id: None,
        }
    }

    /// The provider family of the route that was asked.
    #[must_use]
    pub fn with_provider(mut self, provider: Provider) -> Self {
        self.provider = Some(provider);
        self
    }

    /// The model ids the account offers.
    #[must_use]
    pub fn with_available(mut self, available: Vec<String>) -> Self {
        self.available = available;
        self
    }

    /// The policy state the account states for the model.
    #[must_use]
    pub fn with_policy_state(mut self, state: impl Into<String>) -> Self {
        self.policy_state = Some(state.into());
        self
    }

    /// The binding of the route that was asked.
    #[must_use]
    pub fn with_binding(mut self, realm_id: crate::RealmId, binding_id: crate::BindingId) -> Self {
        self.realm_id = Some(realm_id);
        self.binding_id = Some(binding_id);
        self
    }

    /// Stable secret-free payload for session, RPC, REST, MCP and CLI
    /// surfaces: the kind, `retryable` false, and the refusal itself. It
    /// stays a build failure of the model identity
    /// ([`SessionError::is_build_llm_identity_unresolvable`]).
    pub fn structured_data(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": SessionError::ACCOUNT_MODEL_REFUSED_KIND,
            "retryable": false,
            (SessionError::ACCOUNT_MODEL_REFUSAL_KEY): self,
            (SessionError::AGENT_BUILD_FAILURE_CAUSE_KEY): SessionError::LLM_IDENTITY_UNRESOLVABLE_CAUSE,
        })
    }
}

impl SessionError {
    /// The original failure, independent of tool settlement diagnostics.
    #[must_use]
    pub fn primary_error(&self) -> &Self {
        let mut current = self;
        while let Self::WithSettlementFailures { error, .. } = current {
            current = error;
        }
        current
    }

    pub fn settlement_failures(
        &self,
    ) -> impl Iterator<Item = &crate::ops::ToolDispatchSettlementFailure> {
        std::iter::successors(Some(self), |error| match error {
            Self::WithSettlementFailures { error, .. } => Some(error.as_ref()),
            _ => None,
        })
        .flat_map(|error| {
            let failures = match error {
                Self::WithSettlementFailures { failures, .. } => failures.as_slice(),
                _ => &[],
            };
            let agent = match error {
                Self::Agent(error) => Some(error),
                _ => None,
            };
            failures.iter().chain(
                agent
                    .into_iter()
                    .flat_map(crate::AgentError::settlement_failures),
            )
        })
    }

    /// Retain the typed primary error, including store and lifecycle errors.
    #[must_use]
    pub fn with_settlement_failures(
        self,
        failures: Vec<crate::ops::ToolDispatchSettlementFailure>,
    ) -> Self {
        if failures.is_empty() {
            return self;
        }
        let mut primary = self;
        let mut retained = Vec::new();
        while let Self::WithSettlementFailures { error, failures } = primary {
            retained.extend(failures);
            primary = *error;
        }
        retained.extend(failures);
        match primary {
            Self::Agent(error) => Self::Agent(error.with_settlement_failures(retained)),
            error => Self::WithSettlementFailures {
                error: Box::new(error),
                failures: retained,
            },
        }
    }

    const AGENT_BUILD_FAILURE_CAUSE_KEY: &'static str = "agent_build_failure_cause";
    const LLM_IDENTITY_UNRESOLVABLE_CAUSE: &'static str = "LlmIdentityUnresolvable";
    const PROVIDER_AUTH_CAUSE_KEY: &'static str = "cause";
    const PROVIDER_AUTH_CAUSE: &'static str = "provider_auth";
    const CREDENTIAL_ACCOUNT_ROUTE_CAUSE: &'static str = "credential_account_route";
    /// Structured-data key carrying [`DurableResumeHold`] across every surface.
    pub const DURABLE_RESUME_HOLD_KEY: &'static str = "durable_resume_hold";

    /// A rejected record cannot be treated as absent or retried unchanged.
    /// Decoder diagnostics can include stored values and stay off the wire.
    pub fn restore_rejected(record: SessionRestoreRecord) -> Self {
        Self::FailedWithData {
            message: record.to_string(),
            data: serde_json::json!({
                "kind": Self::RESTORE_REJECTED,
                "record": record,
                "retryable": false,
            }),
        }
    }

    const RESTORE_REJECTED: &'static str = "session_restore_rejected";

    /// Recover the closed category across a transport boundary. Never
    /// reconstruct an error from display text or copy arbitrary fields.
    pub fn restore_rejection_record_from_data(
        data: &serde_json::Value,
    ) -> Option<SessionRestoreRecord> {
        if data.get("kind")?.as_str()? != Self::RESTORE_REJECTED
            || data.get("retryable")?.as_bool()?
        {
            return None;
        }
        SessionRestoreRecord::deserialize(data.get("record")?).ok()
    }

    /// True when a generated restore check rejected a durable session record.
    pub fn is_restore_rejected(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if Self::restore_rejection_record_from_data(data).is_some()
        )
    }

    /// Preserve the typed class of an LLM identity/client construction
    /// failure across the generic session-builder boundary. Remote member
    /// materialization uses this to map a post-preflight credential TOCTOU
    /// failure onto its stable wire rejection without parsing display text.
    pub fn build_llm_identity_unresolvable(message: impl Into<String>) -> Self {
        Self::FailedWithData {
            message: message.into(),
            data: serde_json::json!({
                "agent_build_failure_cause": Self::LLM_IDENTITY_UNRESOLVABLE_CAUSE,
            }),
        }
    }

    pub fn is_build_llm_identity_unresolvable(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if data
                    .get(Self::AGENT_BUILD_FAILURE_CAUSE_KEY)
                    .and_then(serde_json::Value::as_str)
                    == Some(Self::LLM_IDENTITY_UNRESOLVABLE_CAUSE)
        )
    }

    /// Preserve a typed provider-auth failure across the generic
    /// session-builder and Meta/RPC boundaries.
    pub fn provider_auth_failure(failure: SessionProviderAuthFailure) -> Self {
        Self::FailedWithData {
            message: failure.public_message(),
            data: failure.structured_data(),
        }
    }

    /// [`Self::provider_auth_failure`] with what the provider runtime added
    /// to the failure's kind: the detail's name is the member `detail` of
    /// the same data, and the message ends with what to do. Without a
    /// detail this is exactly [`Self::provider_auth_failure`].
    pub fn provider_auth_failure_with_detail(
        failure: SessionProviderAuthFailure,
        detail: Option<crate::AuthFailureDetail>,
    ) -> Self {
        let detailed = DetailedProviderAuthFailure::new(failure, detail);
        Self::FailedWithData {
            message: detailed.public_message(),
            data: detailed.structured_data(),
        }
    }

    /// What the provider runtime added to the kind of the provider-auth
    /// failure this session error carries, if it carries one with a detail
    /// this build knows.
    pub fn provider_auth_failure_detail(&self) -> Option<crate::AuthFailureDetail> {
        self.detailed_provider_auth_failure_data()
            .and_then(|detailed| detailed.detail)
    }

    /// Read the typed provider-auth projection with its detail, if this
    /// session error carries one. Unknown or malformed structured data fails
    /// closed as `None`.
    pub fn detailed_provider_auth_failure_data(&self) -> Option<DetailedProviderAuthFailure> {
        let Self::FailedWithData { data, .. } = self.primary_error() else {
            return None;
        };
        Self::detailed_provider_auth_failure_from_data(data)
    }

    /// Read a provider-auth failure and its detail back off the wire: the
    /// typed projection [`DetailedProviderAuthFailure::structured_data`]
    /// gives. A missing member `detail`, a value that is not a string, and a
    /// name this build does not know all read as no detail; the failure
    /// itself reads as [`Self::provider_auth_failure_from_data`] reads it.
    pub fn detailed_provider_auth_failure_from_data(
        data: &serde_json::Value,
    ) -> Option<DetailedProviderAuthFailure> {
        let failure = Self::provider_auth_failure_from_data(data)?;
        let detail = data
            .get(DetailedProviderAuthFailure::DETAIL_KEY)
            .and_then(serde_json::Value::as_str)
            .and_then(crate::AuthFailureDetail::from_name);
        Some(DetailedProviderAuthFailure::new(failure, detail))
    }

    /// Preserve a typed credential-account route refusal across the generic
    /// session-builder and Meta/RPC boundaries. It stays an
    /// [`Self::is_build_llm_identity_unresolvable`] build failure.
    pub fn credential_account_route_failure(failure: SessionCredentialAccountRouteFailure) -> Self {
        Self::FailedWithData {
            message: failure.public_message(),
            data: failure.structured_data(),
        }
    }

    /// Read the typed credential-account route refusal, if this session error
    /// carries one. Unknown or malformed structured data fails closed as
    /// `None`.
    pub fn credential_account_route_failure_data(
        &self,
    ) -> Option<SessionCredentialAccountRouteFailure> {
        let Self::FailedWithData { data, .. } = self.primary_error() else {
            return None;
        };
        if data
            .get(Self::PROVIDER_AUTH_CAUSE_KEY)
            .and_then(serde_json::Value::as_str)
            != Some(Self::CREDENTIAL_ACCOUNT_ROUTE_CAUSE)
        {
            return None;
        }
        serde_json::from_value(data.clone()).ok()
    }

    /// Read the typed provider-auth projection, if this session error carries
    /// one. Unknown or malformed structured data fails closed as `None`.
    pub fn provider_auth_failure_data(&self) -> Option<SessionProviderAuthFailure> {
        let Self::FailedWithData { data, .. } = self.primary_error() else {
            return None;
        };
        Self::provider_auth_failure_from_data(data)
    }

    /// Read a provider-auth failure back off the wire: the typed projection
    /// [`SessionProviderAuthFailure::structured_data`] gives. Other or
    /// malformed structured data fails closed as `None`.
    pub fn provider_auth_failure_from_data(
        data: &serde_json::Value,
    ) -> Option<SessionProviderAuthFailure> {
        if data
            .get(Self::PROVIDER_AUTH_CAUSE_KEY)
            .and_then(serde_json::Value::as_str)
            != Some(Self::PROVIDER_AUTH_CAUSE)
        {
            return None;
        }
        serde_json::from_value(data.clone()).ok()
    }

    /// Fail-closed signal for a runtime executor whose live session mutated
    /// but whose terminal witness could not be trusted. The structured cause
    /// survives RPC transport and tells CoreExecutor adapters to stop the
    /// executor without classifying the input as an applied/retryable turn.
    pub fn runtime_executor_stopped(message: impl Into<String>) -> Self {
        Self::FailedWithData {
            message: message.into(),
            data: serde_json::json!({
                "core_apply_failure_cause": "ExecutorStopped",
            }),
        }
    }

    pub fn requests_runtime_executor_stop(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if data
                    .get("core_apply_failure_cause")
                    .and_then(serde_json::Value::as_str)
                    == Some("ExecutorStopped")
        )
    }

    /// Structured-data `kind` of [`Self::runtime_teardown_in_progress`].
    pub const RUNTIME_TEARDOWN_IN_PROGRESS_KIND: &'static str = "runtime_teardown_in_progress";

    /// A runtime teardown (`teardown` names it: `"unregister"` or `"stop"`)
    /// outlived the caller's bounded wait while its coordinator-owned saga
    /// keeps running. Retryable: retrying joins the same saga, and the exact
    /// teardown authority is retained. The structured data carries
    /// `"code": "SESSION_BUSY"`, so surfaces answer the retryable busy class
    /// instead of an internal error.
    pub fn runtime_teardown_in_progress(
        message: impl Into<String>,
        runtime_id: impl Into<String>,
        teardown: &'static str,
    ) -> Self {
        Self::FailedWithData {
            message: message.into(),
            data: serde_json::json!({
                "kind": Self::RUNTIME_TEARDOWN_IN_PROGRESS_KIND,
                "code": "SESSION_BUSY",
                "teardown": teardown,
                "runtime_id": runtime_id.into(),
                "retryable": true,
                "authority_retained": true,
            }),
        }
    }

    /// Structured-data `kind` of [`Self::system_row_prune_refused`].
    pub const SYSTEM_ROW_PRUNE_REFUSED_KIND: &'static str = "system_row_prune_refused";

    /// A system-row prune refused the row it names at `index`, for `cause`;
    /// nothing was written. The structured data carries the index and the
    /// typed cause, so a host never reads the message.
    pub fn system_row_prune_refused(index: usize, cause: crate::SystemRowPruneRefusal) -> Self {
        Self::FailedWithData {
            message: TranscriptEditError::SystemRowPruneRefused { index, cause }.to_string(),
            data: serde_json::json!({
                "kind": Self::SYSTEM_ROW_PRUNE_REFUSED_KIND,
                "index": index,
                "cause": cause,
            }),
        }
    }

    /// The row index and typed cause of a [`Self::system_row_prune_refused`].
    /// Unknown or malformed structured data fails closed as `None`.
    pub fn system_row_prune_refusal(&self) -> Option<(usize, crate::SystemRowPruneRefusal)> {
        let Self::FailedWithData { data, .. } = self.primary_error() else {
            return None;
        };
        if data.get("kind").and_then(serde_json::Value::as_str)
            != Some(Self::SYSTEM_ROW_PRUNE_REFUSED_KIND)
        {
            return None;
        }
        let index = data
            .get("index")
            .and_then(serde_json::Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())?;
        let cause = serde_json::from_value(data.get("cause")?.clone()).ok()?;
        Some((index, cause))
    }

    /// Structured-data `kind` of [`Self::transcript_revision_conflict`].
    pub const TRANSCRIPT_REVISION_CONFLICT_KIND: &'static str = "transcript_revision_conflict";

    /// A transcript edit's `expected_parent_revision` is not the session's
    /// current revision `actual`: the transcript changed since the caller
    /// read it (a turn ran, or another edit committed). Nothing was written;
    /// the caller reads again and retries. The structured data carries both
    /// revisions, so a host never reads the message.
    pub fn transcript_revision_conflict(expected: String, actual: String) -> Self {
        Self::FailedWithData {
            message: TranscriptEditError::RevisionConflict {
                expected: expected.clone(),
                actual: actual.clone(),
            }
            .to_string(),
            data: serde_json::json!({
                "kind": Self::TRANSCRIPT_REVISION_CONFLICT_KIND,
                "expected": expected,
                "actual": actual,
            }),
        }
    }

    /// The expected and the actual revision of a
    /// [`Self::transcript_revision_conflict`]. Unknown or malformed
    /// structured data fails closed as `None`.
    pub fn transcript_revision_conflict_revisions(&self) -> Option<(String, String)> {
        let Self::FailedWithData { data, .. } = self.primary_error() else {
            return None;
        };
        if data.get("kind").and_then(serde_json::Value::as_str)
            != Some(Self::TRANSCRIPT_REVISION_CONFLICT_KIND)
        {
            return None;
        }
        let expected = data.get("expected")?.as_str()?.to_string();
        let actual = data.get("actual")?.as_str()?.to_string();
        Some((expected, actual))
    }

    /// Whether this error is a [`Self::runtime_teardown_in_progress`].
    pub fn is_runtime_teardown_in_progress(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if data.get("kind").and_then(serde_json::Value::as_str)
                    == Some(Self::RUNTIME_TEARDOWN_IN_PROGRESS_KIND)
        )
    }

    /// Structured-data `kind` of [`Self::session_limit_reached`].
    pub const SESSION_LIMIT_REACHED_KIND: &'static str = "session_limit_reached";

    /// A session service refused work for its limit on sessions with live
    /// work: `active` of its `max_sessions` places were taken (by a session
    /// being created, a first turn that waits to start, a turn that runs or
    /// has been admitted). Nothing was created and nothing ran. A place is
    /// free again when such work ends, so the same request can succeed
    /// later; whether a caller asks again is the caller's decision. The
    /// structured data carries the kind and both counts, so a host never
    /// reads the message. The refusal keeps the codes it had as an agent
    /// error ([`Self::code`], and the wire codes a surface answers it with).
    pub fn session_limit_reached(active: usize, max_sessions: usize) -> Self {
        Self::FailedWithData {
            message: format!("Max sessions reached ({active}/{max_sessions})"),
            data: serde_json::json!({
                "kind": Self::SESSION_LIMIT_REACHED_KIND,
                "active": active,
                "max_sessions": max_sessions,
            }),
        }
    }

    /// Whether this error is a [`Self::session_limit_reached`].
    pub fn is_session_limit_reached(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if data.get("kind").and_then(serde_json::Value::as_str)
                    == Some(Self::SESSION_LIMIT_REACHED_KIND)
        )
    }

    /// Structured-data `kind` of [`Self::fork_source_build_state_missing`].
    pub const FORK_SOURCE_BUILD_STATE_MISSING_KIND: &'static str =
        "fork_source_build_state_missing";

    /// A durable fork refused before anything was committed: its source has
    /// canonical session metadata but no build state, so a child forked from
    /// it could not run a turn. A session forked by an earlier release that
    /// never ran a turn of its own is such a source; fork the session it was
    /// forked from instead. Surfaces answer the invalid-params class.
    pub fn fork_source_build_state_missing(source_session_id: &SessionId) -> Self {
        Self::FailedWithData {
            message: format!(
                "session {source_session_id} has no build state, so a fork of it could not run a turn"
            ),
            data: serde_json::json!({
                "kind": Self::FORK_SOURCE_BUILD_STATE_MISSING_KIND,
                "source_session_id": source_session_id.to_string(),
            }),
        }
    }

    /// Whether this error is a [`Self::fork_source_build_state_missing`].
    pub fn is_fork_source_build_state_missing(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if data.get("kind").and_then(serde_json::Value::as_str)
                    == Some(Self::FORK_SOURCE_BUILD_STATE_MISSING_KIND)
        )
    }

    /// Structured-data `kind` of [`Self::member_rewind_source_audit_incomplete`].
    pub const MEMBER_REWIND_SOURCE_AUDIT_INCOMPLETE_KIND: &'static str =
        "member_rewind_source_audit_incomplete";

    /// A member rewind fork refused before anything was committed: its
    /// source is an archived session of the member's rewind lineage whose
    /// committed transcript rewrites are not all audited
    /// (`missing_audit_receipts` of them have no audit receipt). A member
    /// rewind reads an archived session without writing to it, so the
    /// missing receipts are not appended, and nothing else repairs an
    /// archived session's audit: this source is refused for good. The data
    /// names the session the caller asked for and the count, nothing else.
    pub fn member_rewind_source_audit_incomplete(
        source_session_id: &SessionId,
        missing_audit_receipts: usize,
    ) -> Self {
        Self::FailedWithData {
            message: format!(
                "archived session {source_session_id} has {missing_audit_receipts} transcript \
                 rewrite commit(s) without an audit receipt; a member rewind fork reads an \
                 archived session without repairing its audit log"
            ),
            data: serde_json::json!({
                "kind": Self::MEMBER_REWIND_SOURCE_AUDIT_INCOMPLETE_KIND,
                "source_session_id": source_session_id.to_string(),
                "missing_audit_receipts": missing_audit_receipts,
            }),
        }
    }

    /// Whether this error is a [`Self::member_rewind_source_audit_incomplete`].
    pub fn is_member_rewind_source_audit_incomplete(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if data.get("kind").and_then(serde_json::Value::as_str)
                    == Some(Self::MEMBER_REWIND_SOURCE_AUDIT_INCOMPLETE_KIND)
        )
    }

    /// Structured-data `kind` of [`Self::mob_member_session_addressed_by_id`].
    pub const MOB_MEMBER_SESSION_ADDRESSED_BY_ID_KIND: &'static str =
        "mob_member_session_addressed_by_id";

    /// A session-scoped surface (a live channel opened by session id, and
    /// the reads that recover a session for it) refused to restore a mob
    /// member's session from storage. The member's mob restores that
    /// session, and its live channel opens through the mob's member live
    /// surface, which first checks the member. Nothing was restored.
    /// Surfaces answer the invalid-params class.
    pub fn mob_member_session_addressed_by_id(
        session_id: &SessionId,
        mob_id: &str,
        member: &str,
    ) -> Self {
        Self::FailedWithData {
            message: format!(
                "session {session_id} belongs to member '{member}' of mob '{mob_id}' and is not \
                 live; open its live channel through the mob's member live surface"
            ),
            data: serde_json::json!({
                "kind": Self::MOB_MEMBER_SESSION_ADDRESSED_BY_ID_KIND,
                "session_id": session_id.to_string(),
                "mob_id": mob_id,
                "member": member,
            }),
        }
    }

    /// Whether this error is a [`Self::mob_member_session_addressed_by_id`].
    pub fn is_mob_member_session_addressed_by_id(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if data.get("kind").and_then(serde_json::Value::as_str)
                    == Some(Self::MOB_MEMBER_SESSION_ADDRESSED_BY_ID_KIND)
        )
    }

    /// Structured-data `kind` of [`Self::account_model_refused`].
    pub const ACCOUNT_MODEL_REFUSED_KIND: &'static str = "account_model_refused";

    /// Structured-data key of the typed refusal
    /// ([`SessionAccountModelRefusal`]) beside
    /// [`Self::ACCOUNT_MODEL_REFUSED_KIND`].
    pub const ACCOUNT_MODEL_REFUSAL_KEY: &'static str = "account_model_refusal";

    /// A session build refused because the account behind its route does
    /// not serve the model the caller named. Nothing was built and nothing
    /// was sent. `message` is the account's statement as text; the data is
    /// the typed refusal ([`SessionAccountModelRefusal::structured_data`]).
    /// Surfaces answer the invalid-params class, and it stays an
    /// [`Self::is_build_llm_identity_unresolvable`] build failure.
    pub fn account_model_refused(
        refusal: SessionAccountModelRefusal,
        message: impl Into<String>,
    ) -> Self {
        Self::FailedWithData {
            message: message.into(),
            data: refusal.structured_data(),
        }
    }

    /// Whether this error is a [`Self::account_model_refused`].
    pub fn is_account_model_refused(&self) -> bool {
        matches!(
            self.primary_error(),
            Self::FailedWithData { data, .. }
                if data.get("kind").and_then(serde_json::Value::as_str)
                    == Some(Self::ACCOUNT_MODEL_REFUSED_KIND)
        )
    }

    /// Read the typed refusal of a [`Self::account_model_refused`], if this
    /// session error carries one. Other data, malformed data and a reason
    /// this build does not know fail closed as `None`.
    pub fn account_model_refusal_data(&self) -> Option<SessionAccountModelRefusal> {
        if !self.is_account_model_refused() {
            return None;
        }
        let Self::FailedWithData { data, .. } = self.primary_error() else {
            return None;
        };
        serde_json::from_value(data.get(Self::ACCOUNT_MODEL_REFUSAL_KEY)?.clone()).ok()
    }

    /// Structured-data `kind` of a [`Self::ServedElsewhere`] refusal on the
    /// wire, where it travels under the session-busy code.
    pub const SERVED_ELSEWHERE_KIND: &'static str = "session_served_elsewhere";

    /// Structured-data `kind` of a [`Self::HostingUnavailable`] refusal on the
    /// wire, where it travels under the runtime-unavailable code.
    pub const HOSTING_UNAVAILABLE_KIND: &'static str = "session_hosting_unavailable";

    /// Structured-data `kind` of a [`Self::ForkInstructionRefused`] refusal on
    /// the wire. The `fork_instruction_refusal` member carries the typed cause
    /// and keys.
    pub const FORK_INSTRUCTION_REFUSED_KIND: &'static str = "fork_instruction_refused";

    /// Structured-data `kind` of a refused scoped tool grant gate
    /// ([`crate::error::AgentError::ToolGrantGateRefused`]) on the wire. The
    /// `tool_grant_gate_refusal` member carries the typed refusal.
    pub const TOOL_GRANT_GATE_REFUSED_KIND: &'static str = "tool_grant_gate_refused";

    /// Structured-data `kind` of a refused `reasoning_effort` level
    /// ([`crate::error::AgentError::ReasoningEffortRefused`]) on the wire.
    /// The `reasoning_effort_refusal` member carries the typed refusal; the
    /// advisory `retryable` member beside it follows the instance classifier
    /// ([`crate::ReasoningEffortRefusal::is_retryable`]), including a known
    /// cause that requires a new sign-in.
    pub const REASONING_EFFORT_REFUSED_KIND: &'static str = "reasoning_effort_refused";

    /// Return a stable error code string for wire formats.
    pub fn code(&self) -> &'static str {
        match self {
            Self::WithSettlementFailures { error, .. } => error.code(),
            Self::RuntimeUnavailable { .. } => "SESSION_RUNTIME_UNAVAILABLE",
            Self::NotFound { .. } => "SESSION_NOT_FOUND",
            Self::Busy { .. } => "SESSION_BUSY",
            Self::ServedElsewhere { .. } => "SESSION_SERVED_ELSEWHERE",
            Self::HostingUnavailable { .. } => "SESSION_HOSTING_UNAVAILABLE",
            Self::PersistenceDisabled => "SESSION_PERSISTENCE_DISABLED",
            Self::CompactionDisabled => "SESSION_COMPACTION_DISABLED",
            Self::NotRunning { .. } => "SESSION_NOT_RUNNING",
            Self::DurableTailHeldForRecovery { .. } => "SESSION_DURABLE_TAIL_HELD_FOR_RECOVERY",
            Self::DurableTailRecoveryRefused { .. } => "SESSION_DURABLE_TAIL_RECOVERY_REFUSED",
            Self::DurableEvidenceQuarantined { .. } => "SESSION_DURABLE_EVIDENCE_QUARANTINED",
            Self::WholeBlobAuditedEndpointDivergence { .. } => {
                "SESSION_WHOLEBLOB_AUDITED_ENDPOINT_DIVERGENCE"
            }
            Self::Store(_) => "SESSION_STORE_ERROR",
            Self::Unsupported(_) => "SESSION_UNSUPPORTED",
            Self::ExternalWriteFenceConflict { .. } => "SESSION_EXTERNAL_WRITE_FENCE_CONFLICT",
            Self::ExternalWriteFenceBackoff { .. } => "SESSION_EXTERNAL_WRITE_FENCE_BACKOFF",
            Self::ForkInstructionRefused(_) => "FORK_INSTRUCTION_REFUSED",
            Self::Agent(_) => "AGENT_ERROR",
            // A refusal for the session limit was an agent error before it
            // was typed, and keeps that code.
            Self::FailedWithData { .. } if self.is_session_limit_reached() => "AGENT_ERROR",
            Self::FailedWithData { .. } => "SESSION_ERROR",
            Self::CapabilityUnavailable(_) => "CAPABILITY_UNAVAILABLE",
        }
    }

    pub fn structured_data(&self) -> Option<serde_json::Value> {
        match self {
            Self::WithSettlementFailures { error, .. } => {
                let mut data = match error.structured_data() {
                    Some(serde_json::Value::Object(data)) => data,
                    Some(value) => serde_json::Map::from_iter([("primary_data".into(), value)]),
                    None => serde_json::Map::new(),
                };
                data.insert(
                    "settlement_failures".into(),
                    serde_json::json!(self.settlement_failures().collect::<Vec<_>>()),
                );
                Some(serde_json::Value::Object(data))
            }
            Self::FailedWithData { data, .. } => Some(data.clone()),
            Self::CapabilityUnavailable(refusal) => serde_json::to_value(refusal.data).ok(),
            Self::ServedElsewhere { id } => Some(serde_json::json!({
                "kind": Self::SERVED_ELSEWHERE_KIND,
                "session_id": id.to_string(),
            })),
            Self::HostingUnavailable { id } => Some(serde_json::json!({
                "kind": Self::HOSTING_UNAVAILABLE_KIND,
                "session_id": id.to_string(),
            })),
            Self::DurableTailHeldForRecovery { id } => {
                Some(self.durable_resume_hold_data(DurableResumeHold::TailHeldForRecovery, id))
            }
            Self::DurableTailRecoveryRefused { id } => {
                Some(self.durable_resume_hold_data(DurableResumeHold::RecoveryRefused, id))
            }
            Self::DurableEvidenceQuarantined { id } => {
                Some(self.durable_resume_hold_data(DurableResumeHold::EvidenceQuarantined, id))
            }
            Self::WholeBlobAuditedEndpointDivergence { id } => Some(
                self.durable_resume_hold_data(DurableResumeHold::AuditedEndpointDivergence, id),
            ),
            Self::ForkInstructionRefused(refusal) => Some(serde_json::json!({
                "kind": Self::FORK_INSTRUCTION_REFUSED_KIND,
                "fork_instruction_refusal": refusal,
            })),
            Self::Agent(crate::error::AgentError::ToolGrantGateRefused(refusal)) => {
                Some(serde_json::json!({
                    "kind": Self::TOOL_GRANT_GATE_REFUSED_KIND,
                    "tool_grant_gate_refusal": refusal,
                }))
            }
            Self::Agent(crate::error::AgentError::ReasoningEffortRefused(refusal)) => {
                Some(serde_json::json!({
                    "kind": Self::REASONING_EFFORT_REFUSED_KIND,
                    "retryable": refusal.is_retryable(),
                    "reasoning_effort_refusal": refusal,
                }))
            }
            _ => None,
        }
    }

    /// Typed resume-hold class carried by this error, if any. A hold means
    /// the durable session is intact and withheld — not that the service
    /// faulted — so surfaces classify on this instead of `Display` text.
    pub fn durable_resume_hold(&self) -> Option<DurableResumeHold> {
        match self.primary_error() {
            Self::DurableTailHeldForRecovery { .. } => Some(DurableResumeHold::TailHeldForRecovery),
            Self::DurableTailRecoveryRefused { .. } => Some(DurableResumeHold::RecoveryRefused),
            Self::DurableEvidenceQuarantined { .. } => Some(DurableResumeHold::EvidenceQuarantined),
            Self::WholeBlobAuditedEndpointDivergence { .. } => {
                Some(DurableResumeHold::AuditedEndpointDivergence)
            }
            _ => None,
        }
    }

    /// Read a resume-hold projection back off the wire. Unknown or malformed
    /// structured data fails closed as `None`.
    pub fn durable_resume_hold_from_data(data: &serde_json::Value) -> Option<DurableResumeHold> {
        data.get(Self::DURABLE_RESUME_HOLD_KEY)
            .and_then(serde_json::Value::as_str)
            .and_then(DurableResumeHold::from_wire_str)
    }

    /// Read a refused scoped tool grant gate back off the wire: the typed
    /// refusal of the [`Self::TOOL_GRANT_GATE_REFUSED_KIND`] projection
    /// [`Self::structured_data`] gives. Other or malformed structured data
    /// fails closed as `None`.
    pub fn tool_grant_gate_refusal_from_data(
        data: &serde_json::Value,
    ) -> Option<crate::tool_grant::GrantGateRefusal> {
        if data.get("kind").and_then(serde_json::Value::as_str)
            != Some(Self::TOOL_GRANT_GATE_REFUSED_KIND)
        {
            return None;
        }
        serde_json::from_value(data.get("tool_grant_gate_refusal")?.clone()).ok()
    }

    /// Read a refused `reasoning_effort` level back off the wire: the typed
    /// refusal of the [`Self::REASONING_EFFORT_REFUSED_KIND`] projection
    /// [`Self::structured_data`] gives. The advisory `retryable` member is
    /// not read: the refusal read back states it
    /// ([`crate::ReasoningEffortRefusal::is_retryable`]). Other or malformed
    /// structured data fails closed as `None`.
    pub fn reasoning_effort_refusal_from_data(
        data: &serde_json::Value,
    ) -> Option<crate::ReasoningEffortRefusal> {
        if data.get("kind").and_then(serde_json::Value::as_str)
            != Some(Self::REASONING_EFFORT_REFUSED_KIND)
        {
            return None;
        }
        serde_json::from_value(data.get("reasoning_effort_refusal")?.clone()).ok()
    }

    /// Secret-free projection of a resume hold: the hold class, the session it
    /// applies to, and the invariant every hold path upholds — durable content
    /// is retained intact, never discarded, so a later reconciliation can
    /// promote or repair it.
    fn durable_resume_hold_data(
        &self,
        hold: DurableResumeHold,
        id: &SessionId,
    ) -> serde_json::Value {
        let hold_key = Self::DURABLE_RESUME_HOLD_KEY;
        serde_json::json!({
            hold_key: hold.as_str(),
            "session_error_code": self.code(),
            "session_id": id.to_string(),
            "content_retained": true,
        })
    }
}

/// Errors returned by session control-plane mutation methods.
#[derive(Debug, thiserror::Error)]
pub enum SessionControlError {
    /// Current native context admission or its protected observation failed.
    #[error(transparent)]
    Authorization(#[from] crate::OperationAuthorizationError),

    /// A lifecycle/session-store error occurred while handling the control request.
    #[error(transparent)]
    Session(#[from] SessionError),

    /// The control request was malformed.
    #[error("invalid system-context request: {message}")]
    InvalidRequest { message: String },

    /// The current, permitted control required review it cannot carry; it
    /// settled locally with no message appended.
    #[error(transparent)]
    Review(crate::approval::review::OperationReviewRefusal),

    /// The idempotency key was replayed with different request content.
    #[error(
        "system-context idempotency conflict on session {id}: key '{key}' already maps to different content"
    )]
    Conflict { id: SessionId, key: String },
}

impl SessionControlError {
    /// Return a stable error code string for wire formats.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Session(err) => err.code(),
            Self::Authorization(crate::OperationAuthorizationError::Refused(_)) => {
                "OPERATION_REFUSED"
            }
            Self::Authorization(crate::OperationAuthorizationError::Unavailable) => {
                "OPERATION_AUTHORIZATION_UNAVAILABLE"
            }
            Self::Authorization(crate::OperationAuthorizationError::ObservationUnavailable(_)) => {
                "OPERATION_OBSERVATION_UNAVAILABLE"
            }
            Self::Review(refusal) => refusal.code(),
            Self::InvalidRequest { .. } => "INVALID_PARAMS",
            Self::Conflict { .. } => "SESSION_SYSTEM_CONTEXT_CONFLICT",
        }
    }
}

impl SystemMessageAppendError {
    /// Convert an ordinary System-message identity conflict into a
    /// surface-level control error.
    pub fn into_control_error(self, id: &SessionId) -> SessionControlError {
        match self {
            Self::Conflict { key, .. } => SessionControlError::Conflict {
                id: id.clone(),
                key,
            },
            // Retryable once the callback batch resolves.
            Self::CallbackBatchPending => {
                SessionControlError::Session(SessionError::Busy { id: id.clone() })
            }
            error @ Self::CallbackBatchUnreadable(_) => SessionControlError::Session(
                SessionError::Agent(crate::error::AgentError::InternalError(error.to_string())),
            ),
        }
    }
}

/// Request to create a new session and run the first turn.
///
/// Initial-turn runtime semantics (render metadata, skill references,
/// handling mode, tool overlays, …) have exactly ONE carrier:
/// `SessionBuildOptions::initial_turn_metadata` (a
/// [`crate::lifecycle::run_primitive::RuntimeTurnMetadata`]). The former
/// request-level `render_metadata` / `skill_references` duplicates are gone
/// (dogma K10) — callers populate the typed carrier in `build`.
#[derive(Debug)]
pub struct CreateSessionRequest {
    /// Model name (a catalog or custom model id).
    pub model: String,
    /// Initial user prompt (text or multimodal).
    pub prompt: ContentInput,
    /// Host-attached injected context for the first turn (default empty).
    ///
    /// Each entry materializes as a separate typed injected-context
    /// user-channel message ([`crate::types::TranscriptUserRole::InjectedContext`])
    /// immediately BEFORE the first turn's user message, in order. Injected
    /// context is excluded from semantic-memory indexing and never satisfies
    /// the transcript-continuity save-guard.
    pub injected_context: Vec<ContentInput>,
    /// Typed per-request system-prompt policy (Inherit/Set/Disable).
    pub system_prompt: crate::config::SystemPromptOverride,
    /// Max tokens per LLM turn.
    pub max_tokens: Option<u32>,
    /// Channel for streaming events during the turn.
    pub event_tx: Option<mpsc::Sender<EventEnvelope<AgentEvent>>>,
    /// Initial turn behavior for this session creation call.
    pub initial_turn: InitialTurnPolicy,
    /// How to treat `prompt` when `initial_turn == Defer`.
    pub deferred_prompt_policy: DeferredPromptPolicy,
    /// Optional extended build options for factory-backed builders.
    pub build: Option<SessionBuildOptions>,
    /// Optional key-value labels attached at session creation.
    pub labels: Option<BTreeMap<String, String>>,
}

impl CreateSessionRequest {
    /// Compose the existing service-level labels and build app-context into the
    /// shared surface metadata contract.
    #[must_use]
    pub fn surface_metadata(&self) -> crate::SurfaceMetadata {
        crate::SurfaceMetadata::from_optional_parts(
            self.labels.clone(),
            self.build
                .as_ref()
                .and_then(|build| build.app_context.clone()),
        )
    }
}

/// Prompt-section policy for factory prompt assembly (multi-host mobs A1).
///
/// `SpecPinned` is set ONLY by the mob member-host spec decompiler (and by
/// revival, which re-runs it): a session built from a `PortableMemberSpec`
/// must assemble byte-identical prompts on every host, so host-varying
/// prompt sections (the skill-engine inventory section) are suppressed.
/// Local mobs and ordinary sessions stay `Full` — surfaces other than the
/// spec decompiler must not set `SpecPinned`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostPromptSections {
    /// All prompt sections, including host-derived ones (default).
    #[default]
    Full,
    /// Only spec-derived sections; host-varying sections are suppressed so
    /// the assembled prompt is a pure function of the portable member spec.
    SpecPinned,
}

/// Host-issued authority for exactly one immutable WorkGraph namespace.
/// WorkGraph enablement without this grant is a build error. Namespace is
/// durable identity, so rename is unsupported; hosts archive one namespace and
/// mint another instead of rewriting ownership.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WorkGraphNamespaceGrant {
    pub realm_id: String,
    pub namespace: String,
}

impl WorkGraphNamespaceGrant {
    pub fn new(realm_id: impl Into<String>, namespace: impl Into<String>) -> Result<Self, String> {
        let realm_id = realm_id.into();
        let namespace = namespace.into();
        if realm_id.trim().is_empty() || namespace.trim().is_empty() {
            return Err("WorkGraph namespace grant realm and namespace must be non-empty".into());
        }
        Ok(Self {
            realm_id,
            namespace,
        })
    }
}

/// Typed lineage of a fork-derived member build.
///
/// The mob runtime sets this when it seats a member whose transcript is a
/// durable fork of another member's session together with that member's build
/// inheritance: a `fork_off` child; a child of `MobHandle::fork_member`,
/// `MobHandle::fork_member_then_run_bounded` or
/// `MobHandle::fork_member_then_run_detached`; or a local temporary-council
/// participant forked from its convener's member. It is not set for
/// live-delegation workers (`MobHandle::fork_member_at_turn_boundary`),
/// host-owned council participants, respawn successors of a fork child, fresh
/// spawns, delegate helpers, or resumes of ordinary members.
///
/// A host build callback uses it to resolve the child exactly as its source
/// (the same grants, tools, instructions and skills), which is also what makes
/// the source's cached request prefix reusable by the child. The child keeps its
/// own roster, comms and runtime identity; this names where it came from.
///
/// The mob runtime persists it with the child's roster entry, so every later
/// build of the child (warm revival, explicit resume, process-restart restore)
/// carries the same value as the child's first build.
///
/// # Serialized shape
///
/// A host that receives the build over JSON (Meta's `callback/build_agent`,
/// once the host forwards it) sees this object:
///
/// ```json
/// {
///   "source_member": {
///     "mob_id": "home",
///     "role": "domain",
///     "member": "domain-calendar"
///   },
///   "source_session_id": "0192f5c4-7a3e-7d21-9b0e-4c1d2e3f4a5b"
/// }
/// ```
///
/// - `source_member` is the source's [`crate::MobMemberBinding`]: the source
///   member's mob id, role (profile name) and member id, exactly as the mob
///   roster names it. In a Meta mob the member id is Meta's encoded roster
///   id; Meta's own durable identity (`domain:calendar`) is not part of it.
/// - `source_session_id` is the source session (a UUID string) the child's
///   transcript was forked from.
///
/// The type is `#[non_exhaustive]`: later versions may add fields, and a
/// reader must ignore fields it does not know (this type's own
/// deserialization does).
///
/// ```
/// # use meerkat_core::{ForkBuildSource, MobMemberBinding};
/// # use meerkat_core::types::SessionId;
/// let session_id = SessionId::parse("0192f5c4-7a3e-7d21-9b0e-4c1d2e3f4a5b").unwrap();
/// let source = ForkBuildSource::new(
///     MobMemberBinding {
///         mob_id: "home".to_string(),
///         role: "domain".to_string(),
///         member: "domain-calendar".to_string(),
///     },
///     session_id,
/// );
/// assert_eq!(
///     serde_json::to_value(&source).unwrap(),
///     serde_json::json!({
///         "source_member": {"mob_id": "home", "role": "domain", "member": "domain-calendar"},
///         "source_session_id": "0192f5c4-7a3e-7d21-9b0e-4c1d2e3f4a5b"
///     })
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub struct ForkBuildSource {
    /// Durable mob-member identity of the member the child was forked from.
    pub source_member: crate::MobMemberBinding,
    /// The source member's session the child's transcript was forked from.
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub source_session_id: SessionId,
}

impl ForkBuildSource {
    pub fn new(source_member: crate::MobMemberBinding, source_session_id: SessionId) -> Self {
        Self {
            source_member,
            source_session_id,
        }
    }
}

/// The source of a prompt-context fork child: the mob member whose history
/// was rendered into the child's first prompt (`MemberLaunchMode::Fork` in
/// the mob runtime).
///
/// Set only by the mob runtime, on that child's create build. No standard
/// build behaviour reads it; a host's build hook may, for example to carry
/// the source's content taint to the child. It is not
/// [`ForkBuildSource`], which is durable-fork provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub struct PromptContextForkSource {
    /// Durable mob-member identity of the source member.
    pub source_member: crate::MobMemberBinding,
    /// The source member's session the history was read from, when the
    /// controller knows it (a placed source's session lives on its host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    pub source_session_id: Option<SessionId>,
}

impl PromptContextForkSource {
    pub fn new(
        source_member: crate::MobMemberBinding,
        source_session_id: Option<SessionId>,
    ) -> Self {
        Self {
            source_member,
            source_session_id,
        }
    }
}

/// What a build does with its session.
///
/// [`SessionBuildOptions::resume_session`] carries two different things: the
/// durable session a build continues, and an empty carrier of the id a new
/// session is minted under (a mob member's spawn assigns its session id before
/// the build). Builders read which one it is here, typed, through
/// [`SessionBuildOptions::session_build_intent`], never from the carried
/// session's message count or from store presence: an empty resumed session
/// and a pre-assigned mint look alike on both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionBuildIntent {
    /// The build continues an existing session: `resume_session` is its
    /// durable transcript and metadata.
    #[default]
    Resume,
    /// The build mints a new session. With `resume_session` set, that session
    /// is an empty carrier of the pre-assigned id and nothing else.
    Mint,
}

impl SessionBuildIntent {
    /// A build with no session carrier mints a fresh session. With a carrier,
    /// its declared intent distinguishes a pre-assigned mint from a resume.
    pub fn for_carrier(self, carrier: Option<&Session>) -> Self {
        if carrier.is_some() { self } else { Self::Mint }
    }
}

/// Optional build-time options used by factory-backed session builders.
#[derive(Clone)]
pub struct SessionBuildOptions {
    pub model_fallback: Option<crate::config::ModelFallbackConfig>,
    pub provider: Option<Provider>,
    pub self_hosted_server_id: Option<String>,
    /// Caller-scoped custom model registry entries (e.g. mob-definition
    /// `[models.<id>]` tables), merged into the effective `ModelRegistry`
    /// for this build via `ModelRegistry::from_config_with_models`.
    pub custom_models: BTreeMap<String, crate::config::CustomModelConfig>,
    /// Configured default provider for `Auto` image-generation targets.
    ///
    /// When set, the image-generation planner resolves
    /// `ImageGenerationTargetPreference::Auto` against this provider instead
    /// of inferring a provider from the session's effective text model.
    pub image_generation_provider: Option<Provider>,
    /// Per-build auto-compaction threshold override (tokens).
    ///
    /// `NonZeroU64` is the typed fail-closed carrier: a zero threshold is
    /// rejected at ingress instead of disabling compaction by accident. When
    /// set, this wins over both the global config knob and model-aware
    /// context-window scaling.
    pub auto_compact_threshold_override: Option<std::num::NonZeroU64>,
    /// Host-supplied compaction summary curator for this build.
    ///
    /// This is an in-process Rust carrier. It is deliberately absent from all
    /// serialized request contracts: executable host behavior cannot be
    /// persisted or transported across a gateway boundary.
    pub compaction_curator_override: Option<Arc<dyn crate::CompactionCurator>>,
    pub output_schema: Option<OutputSchema>,
    /// Structured-output retry budget *intent*. `None` inherits the canonical
    /// default ([`crate::config::default_structured_output_retries`]); the
    /// `AgentFactory` seam resolves it. Surfaces must not fabricate a default.
    pub structured_output_retries: Option<u32>,
    pub hooks_override: HookRunOverrides,
    pub comms_name: Option<String>,
    pub peer_meta: Option<PeerMeta>,
    /// The session this build is seated on: a session it continues, or the
    /// empty carrier of a pre-assigned id it mints (see
    /// [`Self::resume_session_intent`]). `None` builds mint a fresh session.
    pub resume_session: Option<Session>,
    /// Which of the two `resume_session` carries. Set together with it by
    /// [`Self::mint_session_with_id`] or [`Self::resume_existing_session`];
    /// meaningless while `resume_session` is `None`. Read it through
    /// [`Self::session_build_intent`].
    pub resume_session_intent: SessionBuildIntent,
    pub budget_limits: Option<BudgetLimits>,
    /// Typed explicit provider parameter overrides for this build (K2:
    /// the JSON bag is retired; surfaces parse fail-closed at their ingress).
    pub provider_params: Option<crate::lifecycle::run_primitive::ProviderParamsOverride>,
    pub external_tools: Option<Arc<dyn AgentToolDispatcher>>,
    /// How the created session gets its cross-process hosting claim (#1813).
    /// The claim moves into the session's task. Defaults to a process-local
    /// grant, correct for a service without a shared runtime store.
    pub hosting: crate::session_hosting::SessionHostingIntent,
    /// Declarative MCP server configs for this build. The factory
    /// materializes them into a session-owned MCP router composed with
    /// `external_tools` and builtins, constructed against the build mode's
    /// canonical external-tool surface authority (no test-code ephemeral
    /// handle incantation required from embedders).
    pub mcp_servers: Vec<crate::mcp_config::McpServerConfig>,
    /// Configured MCP servers the host refused for this build, each with its
    /// typed reason. The factory reports each to the model as that server's
    /// failed setup, and nothing in it is expanded, connected or spawned.
    pub refused_mcp_servers: Vec<crate::mcp_config::McpServerRefusal>,
    /// Serializable tool definitions used to reconstruct recoverable
    /// surface-owned dispatchers during session resume/rebuild.
    pub recoverable_tool_defs: Option<Vec<crate::ToolDef>>,
    /// Blob store used to externalize durable image content and hydrate refs
    /// back to bytes at execution seams.
    pub blob_store_override: Option<Arc<dyn crate::BlobStore>>,
    /// Opaque transport for an optional per-request LLM override.
    ///
    /// Factory builders may downcast this to their concrete client trait.
    pub llm_client_override: Option<Arc<dyn std::any::Any + Send + Sync>>,
    /// Opaque transport for this build's own MCP credential source, in place
    /// of the one its factory holds (the `llm_client_override` type-erasure
    /// precedent: the facade's `encode_mcp_auth_resolver_override_for_service`
    /// erases an `Arc<dyn McpAuthResolver>`). Every MCP connection the build
    /// opens reads its OAuth bearer and its stdio service secrets through it.
    ///
    /// Process-local: never serialized and never recovered, so a host that
    /// needs it supplies it on every build of the session (a create, a
    /// resume, a wake, a rebuild). Factory builders decode it fail-closed: a
    /// payload that is not a credential source refuses every credential,
    /// never falls back to the factory's.
    pub mcp_auth_resolver_override: Option<Arc<dyn std::any::Any + Send + Sync>>,
    /// Opaque transport for an optional per-session comms-runtime override
    /// (multi-host mobs, DEC-P3H-3 — the `llm_client_override` type-erasure
    /// precedent).
    ///
    /// Factory builders downcast this to the concrete comms runtime type. A
    /// failed downcast or a `comms_name` mismatch against the build config is
    /// a typed build rejection — never a silent fallback to config-mode
    /// runtime construction. Set by the mob member-host materializer, which
    /// must mint the member runtime itself (durable per-session keypair,
    /// acceptor registration, session claim).
    pub session_comms_runtime_override: Option<Arc<dyn std::any::Any + Send + Sync>>,
    /// Opaque transport for a controller prepared under the realm's staged
    /// native owner before this session was opened (the facade's
    /// `encode_prepared_controller_for_service`).
    ///
    /// Factory builders downcast this to the concrete one-shot ticket. An
    /// unrecognized payload is a typed build rejection, never a silent fall
    /// back to ordinary provider resolution.
    pub prepared_controller: Option<Arc<dyn std::any::Any + Send + Sync>>,
    /// Prompt-section policy for factory prompt assembly (multi-host mobs
    /// A1). `SpecPinned` is set ONLY by the mob member-host spec decompiler
    /// (and revival's re-run); everything else inherits `Full`.
    pub host_prompt_sections: HostPromptSections,
    /// Optional wrapper applied to the final agent-facing LLM client.
    ///
    /// This is intentionally provider-agnostic and runs after raw clients are
    /// adapted into [`crate::AgentLlmClient`].
    pub agent_llm_client_decorator: Option<crate::AgentLlmClientDecorator>,
    // NOTE: ops_lifecycle_override was removed in Phase 3.
    // Use runtime_build_mode instead.
    pub override_builtins: ToolCategoryOverride,
    pub override_shell: ToolCategoryOverride,
    /// Per-build override for the factory-level comms tooling capability.
    pub override_comms: ToolCategoryOverride,
    pub override_memory: ToolCategoryOverride,
    /// Per-build override for the factory-level scheduler capability.
    pub override_schedule: ToolCategoryOverride,
    /// Per-build override for the factory-level WorkGraph capability.
    pub override_workgraph: ToolCategoryOverride,
    pub override_mob: ToolCategoryOverride,
    /// Per-build override for assistant image generation visibility.
    ///
    /// `Inherit` means "visible when the session-owned image-generation
    /// substrate is available"; `Disable` hides the tool even when wired.
    pub override_image_generation: ToolCategoryOverride,
    /// Per-build override for Meerkat-owned fallback web search visibility.
    ///
    /// `Inherit` keeps the fallback hidden. `Enable` explicitly exposes the
    /// fallback when the active model lacks native provider web search.
    pub override_web_search: ToolCategoryOverride,
    /// Agent-facing scheduler tools supplied by the embedding surface.
    ///
    /// Scheduler remains surface-owned. This dispatcher only controls
    /// tool visibility/composition for the built agent.
    pub schedule_tools: Option<Arc<dyn AgentToolDispatcher>>,
    /// Agent-facing WorkGraph tools supplied by the embedding surface.
    pub workgraph_tools: Option<Arc<dyn AgentToolDispatcher>>,
    /// Host-issued namespace authority required whenever WorkGraph resolves on.
    pub workgraph_namespace_grant: Option<WorkGraphNamespaceGrant>,
    /// Tools of the embedding host's own, composed beside the build's tools.
    ///
    /// The agent factory composes this dispatcher as one more part of the
    /// build's tool surface, beside whatever the build's base is (its
    /// builtin composite, its `external_tools`, its own MCP adapter, or the
    /// empty dispatcher) and after the comms, scheduler and WorkGraph
    /// surfaces, before the mob surface. A host uses it for tools every
    /// agent it builds gets, without wrapping the build's `external_tools`
    /// and without knowing which base the factory builds.
    ///
    /// - Its tools join the build's tool list. A name it lists that another
    ///   part of the build lists too is offered by neither, and a call of
    ///   it is refused: the host keeps its names apart from the build's.
    ///   The build logs one warning for such a name, when both parts first
    ///   list it (`SHARED_TOOL_NAME_LOG_TARGET`), with the build's session.
    /// - Its catalog joins the composed surface's as any composed part's
    ///   does. The surface is exact only when every part is, so a
    ///   dispatcher that declares an exact catalog of inline entries leaves
    ///   the build's catalog mode and the catalog's control tools as they
    ///   are without it, and one that does not declare an exact catalog
    ///   makes the whole surface not exact. Its deferred entries and its
    ///   pending catalog sources are the surface's too.
    /// - The ops lifecycle binding, which the factory makes on the final
    ///   composed surface, reaches it when it declares that capability; it
    ///   must then be held by this build alone, or the build fails. The
    ///   session's mob operator authority, the external tool surface handle
    ///   and the MCP server lifecycle handle are bound to the build's
    ///   `external_tools` and base only, never to this dispatcher.
    /// - Whether the build's `external_tools` only observe bindings
    ///   ([`AgentToolDispatcher::observes_bindings_only`]) is asked of
    ///   `external_tools` alone, as without this option.
    /// - A declared deny list may name its tools: they are tools the build
    ///   composes, not external tools.
    ///
    /// It is a dispatcher of the host's process: no session record carries
    /// it, and a resumed or recovered build has none until its host sets it
    /// again. `None`, the default, composes nothing.
    pub host_tools: Option<Arc<dyn AgentToolDispatcher>>,
    pub preload_skills: Option<Vec<crate::skills::SkillKey>>,
    pub realm_id: Option<crate::RealmId>,
    pub instance_id: Option<String>,
    /// Typed realm-pinned session-store backend for this build.
    ///
    /// Carries the single typed owner ([`crate::session_recovery::RecoveryBackendKind`]) rather than a
    /// bare backend string, so a recovery-environment hint cannot
    /// silently become durable identity: any raw backend string is parsed
    /// fail-closed at its ingress boundary before it reaches this field.
    pub backend: Option<crate::session_recovery::RecoveryBackendKind>,
    pub config_generation: Option<u64>,
    /// Realm-scoped auth binding (Phase 3 provider-auth redesign).
    /// Flows into `AgentBuildConfig.auth_binding` via `FactoryAgentBuilder`.
    pub auth_binding: Option<crate::AuthBindingRef>,
    /// Typed durable mob-member identity. Set by the mob runtime when building a
    /// member's session; flows into `AgentBuildConfig.mob_member_binding` and is
    /// persisted onto `SessionMetadata.mob_member_binding`.
    pub mob_member_binding: Option<crate::MobMemberBinding>,
    /// The witness of the mob runtime performing this member build (a fresh
    /// spawn, a restore or a wake): the incarnation of the mob the member is
    /// built in, as that runtime runs it. Set only by the mob runtime, from
    /// its own handle; `None` for every other build, and for a placed member
    /// compiled on a host that does not run its mob. Never persisted. The
    /// build forms the member's tool grant subject from it (its identity in
    /// this incarnation, read before its session), and a host's member build
    /// hook passes it to the mob operator grants
    /// (`meerkat_runtime::mob_operator_authority`) to mint the member's scope
    /// for the mob as it runs, without holding the mob's handle.
    pub mob_incarnation: Option<LiveMobIncarnation>,
    /// Whether this session runs as a keep-alive (long-running, interrupt-to-stop)
    /// agent. Surfaces use this to decide blocking vs fire-and-return semantics.
    pub keep_alive: bool,
    /// Optional session checkpointer for keep-alive persistence.
    pub checkpointer: Option<std::sync::Arc<dyn crate::SessionCheckpointer>>,
    /// Comms intents that should be silently injected into the session
    /// without triggering an LLM turn.
    pub silent_comms_intents: Vec<String>,
    /// Maximum peer-count threshold for inline peer lifecycle context injection.
    ///
    /// - `None`: use runtime default
    /// - `0`: never inline peer lifecycle notifications
    /// - `-1`: always inline peer lifecycle notifications
    /// - `>0`: inline only when post-drain peer count is <= threshold
    /// - `<-1`: invalid
    pub max_inline_peer_notifications: Option<i32>,
    /// Opaque application context passed through to custom `SessionAgentBuilder`
    /// implementations. Not consumed by the standard build pipeline.
    ///
    /// Uses `Value` rather than `Box<RawValue>` because `SessionBuildOptions`
    /// must be `Clone` and `Box<RawValue>` does not implement `Clone`.
    pub app_context: Option<serde_json::Value>,
    /// Typed source of a fork-derived member build (see [`ForkBuildSource`]).
    ///
    /// Set only by the mob runtime, on the build that seats a durable fork
    /// with its source's build inheritance and on every later rebuild of that
    /// member (see [`ForkBuildSource`] for exactly which seatings); `None` for
    /// every other build. Not consumed by the standard build pipeline: it is for
    /// custom `SessionAgentBuilder` implementations (host build callbacks)
    /// that resolve a member's tools and instructions by identity.
    ///
    /// Serialized (for a host that forwards the build as JSON) it is the
    /// [`ForkBuildSource`] object, or absent:
    ///
    /// ```json
    /// "fork_source": {
    ///   "source_member": {"mob_id": "home", "role": "domain", "member": "domain-calendar"},
    ///   "source_session_id": "0192f5c4-7a3e-7d21-9b0e-4c1d2e3f4a5b"
    /// }
    /// ```
    pub fork_source: Option<ForkBuildSource>,
    /// Typed source of a prompt-context fork child (see
    /// [`PromptContextForkSource`]); `None` for every other build. Not read by
    /// the standard build pipeline.
    pub prompt_context_fork_source: Option<PromptContextForkSource>,
    /// Additional instruction sections appended to the system prompt after skill
    /// assembly, before tool instructions. Order preserved.
    pub additional_instructions: Option<Vec<String>>,
    /// Initial canonical session metadata entries applied before agent build.
    ///
    /// Used for surface-supplied runtime state such as session-local tool
    /// visibility. The factory validates special keys before applying them.
    pub initial_metadata_entries: BTreeMap<String, serde_json::Value>,
    /// Session-local initial tool-visibility filter applied at agent build.
    ///
    /// A typed carrier (not a metadata-string side channel) that rides the
    /// build options so it survives deferred-session materialization, where the
    /// `AgentBuildConfig` is reconstructed from these options.
    pub initial_tool_filter: Option<crate::tool_scope::ToolFilter>,
    /// Inherited tool-visibility ceiling a spawner hands its child (the
    /// parent's visible tools, with provenance witnesses), installed as the
    /// child session's inherited base filter at agent build.
    ///
    /// Rides the build options for the same reason as `initial_tool_filter`:
    /// a mob member's `AgentBuildConfig` is reconstructed from these options,
    /// and an authority dropped there would leave the child uncapped.
    pub initial_tool_visibility_state: Option<crate::InheritedToolVisibilityAuthority>,
    /// Per-launch call-level tool access policy (existing
    /// [`crate::ops::ToolAccessPolicy`] vocabulary). Flows into
    /// `AgentBuildConfig.tool_access_policy`, where the factory resolves it
    /// into the sealed execution form and gates the final composed dispatcher.
    /// `Inherit` must be resolved by the spawn chain before build; an
    /// unresolved `Inherit` fails the build closed.
    pub tool_access_policy: Option<crate::ops::ToolAccessPolicy>,
    /// Tool restriction declared by the agent's configuration (a mob
    /// profile), conjoined with `tool_access_policy` at the execution gate
    /// and recomputed on every build rather than persisted into the launch
    /// policy. Process-local like the build request itself.
    pub declared_tool_restriction: Option<crate::ops::DeclaredToolRestriction>,
    /// What the host of this build says about tool discovery: whether the
    /// build's tools may wait behind the deferred tool catalog, and which of
    /// them are sent with every request all the same. Set by host code only
    /// (a mob's member build sets it from the member's profile): it has no
    /// wire form, no tool sets it, and nothing a model writes reaches it.
    /// The default states nothing, and a build then does what it did before
    /// the field existed. Recomputed on every build rather than persisted.
    pub tool_discovery: crate::ToolDiscovery,
    /// Process-local authority awaited at the outermost actual tool-dispatch
    /// boundary. This carrier is intentionally absent from serialized
    /// contracts and durable metadata; its owner must reconstruct it from
    /// generated authority after restart.
    pub tool_dispatch_admission: Option<Arc<dyn crate::ToolDispatchAdmission>>,
    /// Tool families and tool names this build marks grant-gated: mounted,
    /// but hidden and refused until a live scoped tool grant opens them.
    /// Recorded in the session's tooling, so a resume that leaves this unset
    /// restores the recorded gate. A gate needs the runtime's grant service.
    pub grant_gated_tools: Option<crate::tool_grant::GrantGatedTools>,
    /// The entries of a mob member's gate that come from its role's current
    /// gate and that its own gate (`grant_gated_tools`) lacks. None ever
    /// refuses the build: each is installed where the build can show it (a
    /// tool name always, since it is gated from the moment it appears; a
    /// family when the build mounts it), and a family the build does not
    /// mount, or a name its tool policy refuses, is ignored. Set by the mob
    /// runtime's member builds. A host may move here, from the own gate of a
    /// member's build request, the name of a tool it mounts on the member's
    /// session only after the build: a build that comes before the tool is
    /// then not refused for the name, and the tool is gated from the moment
    /// it appears.
    pub grant_gated_tools_where_mounted: Option<crate::tool_grant::GrantGatedTools>,
    /// Stable application consequence-policy identity for this session.
    pub application_tool_policy: crate::ApplicationToolPolicyBinding,
    /// Host-scoped in-process registry. Executable policy is never serialized.
    pub tool_consequence_policy_registry: Option<Arc<crate::ToolConsequencePolicyRegistry>>,
    /// Environment variables injected into shell tool subprocesses for this agent.
    /// Set by the application's `SessionAgentBuilder` — never by the LLM.
    /// Values are not included in the agent's context window.
    pub shell_env: Option<std::collections::HashMap<String, String>>,
    /// Default command timeout, in seconds, of this build's shell tool: the
    /// session's own `[shell] timeout_secs`. A shell call's own
    /// `timeout_secs` still wins. `None` keeps the realm's configured value
    /// (30 s unless configured). The build records it in the session's
    /// build state, so a recovered session keeps it.
    pub shell_timeout_secs: Option<std::num::NonZeroU64>,
    /// Explicit call-timeout override at the build seam.
    ///
    /// - `Inherit` (default): defer to config override, then profile default
    /// - `Disabled`: explicitly disable call timeout regardless of profile
    /// - `Value(d)`: explicitly set call timeout to `d`
    pub call_timeout_override: crate::CallTimeoutOverride,
    /// Typed explicit-override intent for resumed-session merges.
    ///
    /// Surfaces set bits only for fields they can prove were explicitly
    /// supplied by the caller. Resumed metadata then fills only the
    /// non-explicit fields.
    pub resume_override_mask: ResumeOverrideMask,
    /// Late-binding mob tool factory, called inside `build_agent()` with
    /// session-scoped args to produce the mob tool dispatcher.
    ///
    /// Surfaces that enable mob tools pass an `Arc<dyn MobToolsFactory>` here.
    /// The factory calls [`MobToolsFactory::build_mob_tools`] during agent
    /// construction only after generated mob authority is present, then
    /// composes the result into the tool gateway.
    pub mob_tools: Option<Arc<dyn MobToolsFactory>>,
    /// Runtime build mode — determines how the factory resolves the ops lifecycle
    /// registry and completion feed.
    ///
    /// - `SessionOwned(bindings)`: runtime-backed build, including Web/WASM,
    ///   with epoch-owned bindings. Factory validates
    ///   `bindings.session_id == session.id()`.
    /// - `StandaloneEphemeral`: factory creates local-only ephemeral bindings
    ///   for tests and explicit standalone Rust embeddings.
    pub runtime_build_mode: crate::runtime_epoch::RuntimeBuildMode,
    /// Runtime-stamped metadata for an eager first turn.
    ///
    /// Session services only forward this carrier. They must not infer an
    /// execution kind from runtime build mode.
    pub initial_turn_metadata: Option<RuntimeTurnMetadata>,
    /// One-shot process-local context for an eager first turn. The session
    /// service consumes this before building the agent; it is not a reusable
    /// builder default, a deferred-turn slot, or persisted recovery authority.
    pub initial_work_authorization: Option<crate::WorkAuthorizationContext>,
    /// Runtime-injected mob operator authority context.
    ///
    /// This is the only source of mob operator tool authority. Tool visibility
    /// may depend on this context being present, but dispatch-time
    /// authorization must still re-check the typed create/scope fields on
    /// every operator call.
    pub mob_tool_authority_context: Option<MobToolAuthorityContext>,
}

/// Opaque principal token carried through mob tool authority and provenance.
///
/// `meerkat-mob` may store or compare this token as an opaque blob, but it
/// must not decode token structure, branch on token contents, or expand scope
/// from it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OpaquePrincipalToken(String);

impl OpaquePrincipalToken {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    pub fn generated() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for OpaquePrincipalToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One incarnation of a mob: the mob one create started, from that create
/// until its destroy. The create mints it with [`Self::mint`] (UUID v4, 122
/// random bits) and records it with the mob's creation, and every resume,
/// in this process or a later one, reads it back, so a restart keeps it. A
/// mob destroyed and created again under the same id is a new incarnation.
///
/// Mob operator grants name the incarnation they were minted for, so a grant
/// never reaches a later mob under the same id. The mob runtime hands its
/// incarnation out through its handles, and as a witness to every member
/// build it performs ([`SessionBuildOptions::mob_incarnation`]).
///
/// The value is an identity, not a credential: it renders and serializes as
/// its canonical form, a lowercase hyphenated UUID, and [`FromStr`] and
/// `Deserialize` accept only that form. Holding one grants nothing. The
/// grant functions take a [`LiveMobIncarnation`], which only the mob runtime
/// hands out (from its handle, and to each member build it performs), so no
/// grant binds a value decoded from input; the authority is the sealed
/// [`MobToolAuthorityContext`] that names it, whose bindings are never
/// serialized.
///
/// [`FromStr`]: std::str::FromStr
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MobIncarnationId(uuid::Uuid);

impl MobIncarnationId {
    /// A fresh incarnation, never handed out before. The mob runtime calls
    /// this when it creates a mob, and once for a mob created before
    /// incarnations were recorded, at its first resume; any other caller
    /// gets a value no mob runs at.
    pub fn mint() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}

/// A string that is not the canonical form of a [`MobIncarnationId`]: a
/// lowercase hyphenated UUID, as its `Display` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a mob incarnation id is a lowercase hyphenated UUID")]
#[non_exhaustive]
pub struct MobIncarnationIdParseError;

impl std::fmt::Display for MobIncarnationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.as_hyphenated().fmt(f)
    }
}

impl std::fmt::Debug for MobIncarnationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MobIncarnationId({})", self.0.as_hyphenated())
    }
}

/// Parses the canonical form only: braced, `urn:uuid:`, simple and
/// upper-case UUIDs are refused, so a stored id has one spelling.
impl std::str::FromStr for MobIncarnationId {
    type Err = MobIncarnationIdParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let uuid = uuid::Uuid::try_parse(text).map_err(|_| MobIncarnationIdParseError)?;
        let mut buffer = uuid::Uuid::encode_buffer();
        if *uuid.as_hyphenated().encode_lower(&mut buffer) != *text {
            return Err(MobIncarnationIdParseError);
        }
        Ok(Self(uuid))
    }
}

impl Serialize for MobIncarnationId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for MobIncarnationId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// A [`MobIncarnationId`] read from the mob runtime that runs at it. The
/// runtime hands it out from its handle
/// (`meerkat_mob::MobHandle::live_incarnation`), and to every member build it
/// performs, fresh, restore or wake ([`SessionBuildOptions::mob_incarnation`],
/// where a host's member build hook reads it without holding the mob's
/// handle). The mob operator grant functions
/// (`meerkat_runtime::mob_operator_authority::grant_manage_mob` and the
/// spawn-profile grants) take this witness instead of a bare id, so a grant
/// binds only an incarnation a mob runtime of this process runs or ran at,
/// never a value decoded from input. It has no serde.
///
/// Rust cannot keep another crate from calling a public constructor, so
/// `LiveMobIncarnation::witnessed` is public but hidden from the docs, and
/// fenced twice in this workspace: `clippy.toml` disallows it
/// (`disallowed-methods`), and `crates/meerkat/tests/host_launch_sites.rs`
/// lists every call. A downstream workspace fences it with the same
/// `clippy.toml` entry; a Rust embedder without one is held only by the
/// hidden doc and the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LiveMobIncarnation(MobIncarnationId);

impl LiveMobIncarnation {
    /// The witness that a mob runtime runs at `incarnation`. Its one shipped
    /// caller is `meerkat_mob::MobHandle::live_incarnation`; `clippy.toml`
    /// disallows every other call (`disallowed-methods`), and
    /// `crates/meerkat/tests/host_launch_sites.rs` lists that caller and the
    /// test helpers that call it.
    #[doc(hidden)]
    pub fn witnessed(incarnation: MobIncarnationId) -> Self {
        Self(incarnation)
    }

    /// The incarnation this witness names.
    pub fn incarnation(self) -> MobIncarnationId {
        self.0
    }
}

/// Runtime-supplied caller provenance carried alongside mob tool authority.
///
/// This is informational/projection-only data. It is not a second authority
/// source and must never be used for policy expansion inside `meerkat-mob`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MobToolCallerProvenance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    caller_session_id: Option<crate::SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    caller_mob_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    caller_member_id: Option<String>,
}

impl MobToolCallerProvenance {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_session_id(mut self, session_id: crate::SessionId) -> Self {
        self.caller_session_id = Some(session_id);
        self
    }

    pub fn with_mob_id(mut self, mob_id: impl Into<String>) -> Self {
        self.caller_mob_id = Some(mob_id.into());
        self
    }

    pub fn with_member_id(mut self, member_id: impl Into<String>) -> Self {
        self.caller_member_id = Some(member_id.into());
        self
    }

    pub fn caller_session_id(&self) -> Option<&crate::SessionId> {
        self.caller_session_id.as_ref()
    }

    pub fn caller_mob_id(&self) -> Option<&str> {
        self.caller_mob_id.as_deref()
    }

    pub fn caller_member_id(&self) -> Option<&str> {
        self.caller_member_id.as_deref()
    }
}

/// Typed mob operator authority injected by the host/runtime.
///
/// This is capability-oriented only. It is not an identity or ownership
/// model, and it must never be inferred from mob membership, session shape,
/// `owner_session_id`, or profile flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MobToolAuthorityContext {
    #[serde(skip)]
    generated_authority_seal: MobToolAuthorityContextSeal,
    principal_token: OpaquePrincipalToken,
    can_create_mobs: bool,
    #[serde(default)]
    can_mutate_profiles: bool,
    #[serde(default)]
    can_run_adaptive_packs: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    managed_mob_scope: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    spawn_profile_scope: BTreeMap<String, BTreeSet<String>>,
    /// The mob incarnation each scoped mob id is bound to: a scope entry
    /// reaches only the mob instance it was granted for. Part of the
    /// generated seal, so a persisted projection binds no mob.
    #[serde(skip)]
    mob_incarnations: BTreeMap<String, MobIncarnationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    caller_provenance: Option<MobToolCallerProvenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    audit_invocation_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MobToolAuthorityContextSeal {
    generated: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MobToolAuthorityCapabilities {
    can_create_mobs: bool,
    can_mutate_profiles: bool,
    can_run_adaptive_packs: bool,
}

impl MobToolAuthorityContextSeal {
    const fn generated() -> Self {
        Self { generated: true }
    }
}

static EMPTY_MOB_AUTHORITY_MANAGED_SCOPE: LazyLock<BTreeSet<String>> = LazyLock::new(BTreeSet::new);
static EMPTY_MOB_AUTHORITY_SPAWN_SCOPE: LazyLock<BTreeMap<String, BTreeSet<String>>> =
    LazyLock::new(BTreeMap::new);
static EMPTY_MOB_AUTHORITY_INCARNATIONS: LazyLock<BTreeMap<String, MobIncarnationId>> =
    LazyLock::new(BTreeMap::new);
static UNTRUSTED_MOB_AUTHORITY_PRINCIPAL: LazyLock<OpaquePrincipalToken> =
    LazyLock::new(|| OpaquePrincipalToken::new("untrusted-mob-authority-context"));

impl MobToolAuthorityContext {
    #[cfg_attr(
        not(any(test, meerkat_internal_generated_authority_bridge)),
        allow(dead_code)
    )]
    fn from_generated_parts(
        principal_token: OpaquePrincipalToken,
        capabilities: MobToolAuthorityCapabilities,
        managed_mob_scope: BTreeSet<String>,
        spawn_profile_scope: BTreeMap<String, BTreeSet<String>>,
        mob_incarnations: BTreeMap<String, MobIncarnationId>,
        caller_provenance: Option<MobToolCallerProvenance>,
        audit_invocation_id: Option<String>,
    ) -> Result<Self, String> {
        if principal_token.as_str().trim().is_empty() {
            return Err("generated mob tool authority requires a non-empty principal token".into());
        }
        if let Some(unbound) = managed_mob_scope
            .iter()
            .chain(spawn_profile_scope.keys())
            .find(|mob_id| !mob_incarnations.contains_key(mob_id.as_str()))
        {
            return Err(format!(
                "generated mob tool authority scopes mob '{unbound}' without binding its incarnation"
            ));
        }
        Ok(Self {
            generated_authority_seal: MobToolAuthorityContextSeal::generated(),
            principal_token,
            can_create_mobs: capabilities.can_create_mobs,
            can_mutate_profiles: capabilities.can_mutate_profiles,
            can_run_adaptive_packs: capabilities.can_run_adaptive_packs,
            managed_mob_scope,
            spawn_profile_scope,
            mob_incarnations,
            caller_provenance,
            audit_invocation_id,
        })
    }

    /// A generated-shape context for core's own tests. Every scoped mob is
    /// bound to a fresh incarnation, read back through
    /// [`Self::mob_incarnations`].
    #[cfg(test)]
    #[allow(clippy::expect_used, clippy::too_many_arguments)]
    pub(crate) fn generated_for_test(
        principal_token: OpaquePrincipalToken,
        can_create_mobs: bool,
        can_mutate_profiles: bool,
        can_run_adaptive_packs: bool,
        managed_mob_scope: BTreeSet<String>,
        spawn_profile_scope: BTreeMap<String, BTreeSet<String>>,
        caller_provenance: Option<MobToolCallerProvenance>,
        audit_invocation_id: Option<String>,
    ) -> Self {
        let mob_incarnations = managed_mob_scope
            .iter()
            .chain(spawn_profile_scope.keys())
            .map(|mob_id| (mob_id.clone(), MobIncarnationId::mint()))
            .collect();
        Self::from_generated_parts(
            principal_token,
            MobToolAuthorityCapabilities {
                can_create_mobs,
                can_mutate_profiles,
                can_run_adaptive_packs,
            },
            managed_mob_scope,
            spawn_profile_scope,
            mob_incarnations,
            caller_provenance,
            audit_invocation_id,
        )
        .expect("test mob authority context must be generated-shape valid")
    }

    /// True only for contexts minted by the generated authority bridge.
    ///
    /// Serde intentionally cannot preserve this marker. Any stored or
    /// deserialized context is a compatibility projection until a generated
    /// authority seam restores it.
    pub fn is_generated_authority_context(&self) -> bool {
        self.generated_authority_seal.generated
    }

    pub fn principal_token(&self) -> &OpaquePrincipalToken {
        if self.is_generated_authority_context() {
            &self.principal_token
        } else {
            &UNTRUSTED_MOB_AUTHORITY_PRINCIPAL
        }
    }

    pub fn can_create_mobs(&self) -> bool {
        self.is_generated_authority_context() && self.can_create_mobs
    }

    pub fn can_mutate_profiles(&self) -> bool {
        self.is_generated_authority_context() && self.can_mutate_profiles
    }

    pub fn can_run_adaptive_packs(&self) -> bool {
        self.is_generated_authority_context() && self.can_run_adaptive_packs
    }

    pub fn managed_mob_scope(&self) -> &BTreeSet<String> {
        if self.is_generated_authority_context() {
            &self.managed_mob_scope
        } else {
            &EMPTY_MOB_AUTHORITY_MANAGED_SCOPE
        }
    }

    pub fn spawn_profile_scope(&self) -> &BTreeMap<String, BTreeSet<String>> {
        if self.is_generated_authority_context() {
            &self.spawn_profile_scope
        } else {
            &EMPTY_MOB_AUTHORITY_SPAWN_SCOPE
        }
    }

    /// The mob incarnation each scoped mob id is bound to. A projection
    /// binds none.
    pub fn mob_incarnations(&self) -> &BTreeMap<String, MobIncarnationId> {
        if self.is_generated_authority_context() {
            &self.mob_incarnations
        } else {
            &EMPTY_MOB_AUTHORITY_INCARNATIONS
        }
    }

    /// Whether this context's scope for `mob_id` is bound to `incarnation`,
    /// the incarnation of the mob a caller is about to act on. A grant for an
    /// earlier mob under the same id names an earlier incarnation.
    fn scope_bound_to(&self, mob_id: &str, incarnation: MobIncarnationId) -> bool {
        self.mob_incarnations().get(mob_id) == Some(&incarnation)
    }

    pub fn caller_provenance(&self) -> Option<&MobToolCallerProvenance> {
        self.is_generated_authority_context()
            .then_some(self.caller_provenance.as_ref())
            .flatten()
    }

    pub fn audit_invocation_id(&self) -> Option<&str> {
        self.is_generated_authority_context()
            .then_some(self.audit_invocation_id.as_deref())
            .flatten()
    }

    /// Raw, atomic observation: whether the operator holds manage scope over
    /// the mob `mob_id` at `incarnation`, the incarnation of the live mob the
    /// caller resolved, never a value decoded from input. A grant for a
    /// destroyed mob never matches a later mob under the same id, but a
    /// decoded stale id would match a grant bound to that destroyed mob.
    pub fn can_manage_mob(&self, mob_id: &str, incarnation: MobIncarnationId) -> bool {
        self.managed_mob_scope().contains(mob_id) && self.scope_bound_to(mob_id, incarnation)
    }

    /// Raw, atomic observation: whether the operator holds a non-empty
    /// spawn-profile scope for the mob `mob_id` at `incarnation`, the
    /// incarnation of the live mob the caller resolved, never a value decoded
    /// from input. This is one of the two pure facts the spawn-tool shell
    /// feeds to MobMachine's `ResolveSpawnToolAdmission` (alongside
    /// [`Self::can_manage_mob`]); the machine - not the shell - composes the
    /// disjunction into the Allow/Deny verdict. This is NOT a pre-reduced
    /// admission conclusion.
    pub fn spawn_profile_scope_present(&self, mob_id: &str, incarnation: MobIncarnationId) -> bool {
        self.scope_bound_to(mob_id, incarnation)
            && self
                .spawn_profile_scope()
                .get(mob_id)
                .is_some_and(|profiles| !profiles.is_empty())
    }

    /// Raw, atomic observation: whether the operator's spawn-profile scope SET
    /// for `mob_id` CONTAINS `profile`. This is a pure per-profile
    /// set-membership fact — it does NOT OR in [`Self::can_manage_mob`]. The
    /// spawn-member shell feeds this raw fact (alongside the separate
    /// `manage_scope_present` observation) to MobMachine's
    /// `ResolveSpawnMemberAdmission`; the machine — not the shell — composes the
    /// `manage_scope_present || profile_scope_contains` disjunction into the
    /// Allow/Deny verdict. This is a RAW per-profile set-membership fact, NOT a
    /// pre-reduced admission conclusion (it does not OR in manage scope). Like
    /// the other scope observations it holds only at the bound `incarnation`:
    /// the incarnation of the live mob the caller resolved, never a value
    /// decoded from input.
    pub fn spawn_profile_scope_contains(
        &self,
        mob_id: &str,
        incarnation: MobIncarnationId,
        profile: &str,
    ) -> bool {
        self.scope_bound_to(mob_id, incarnation)
            && self
                .spawn_profile_scope()
                .get(mob_id)
                .is_some_and(|profiles| profiles.contains(profile))
    }
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
#[allow(improper_ctypes_definitions, unsafe_code)]
unsafe extern "Rust" {
    #[link_name = concat!(
        "__meerkat_runtime_generated_authority_bridge_token_is_valid_v1_mob_operator_authority_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn runtime_mob_operator_authority_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
#[doc(hidden)]
#[allow(improper_ctypes_definitions, unsafe_code)]
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = concat!(
    "__meerkat_core_runtime_generated_mob_tool_authority_context_build_v2_",
    env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
))]
pub(crate) extern "Rust" fn runtime_generated_mob_tool_authority_context_build(
    token: &'static (dyn std::any::Any + Send + Sync),
    principal_token: OpaquePrincipalToken,
    can_create_mobs: bool,
    can_mutate_profiles: bool,
    can_run_adaptive_packs: bool,
    managed_mob_scope: BTreeSet<String>,
    spawn_profile_scope: BTreeMap<String, BTreeSet<String>>,
    mob_incarnations: BTreeMap<String, MobIncarnationId>,
    caller_provenance: Option<MobToolCallerProvenance>,
    audit_invocation_id: Option<String>,
) -> Result<MobToolAuthorityContext, String> {
    #[allow(unsafe_code)]
    let valid =
        unsafe { runtime_mob_operator_authority_generated_authority_bridge_token_is_valid(token) };
    if !valid {
        return Err(
            "mob tool authority context requires the generated runtime bridge token".into(),
        );
    }
    MobToolAuthorityContext::from_generated_parts(
        principal_token,
        MobToolAuthorityCapabilities {
            can_create_mobs,
            can_mutate_profiles,
            can_run_adaptive_packs,
        },
        managed_mob_scope,
        spawn_profile_scope,
        mob_incarnations,
        caller_provenance,
        audit_invocation_id,
    )
}

/// Opaque parent/composition authority for snapshots of currently visible tools.
///
/// This type is intentionally constructed only by the AgentFactory bridge. Mob
/// tools may read the parent snapshot and request inherited visibility handoffs
/// from this object, but downstream crates cannot implement a fake provider to
/// mint `InheritedToolVisibilityAuthority`.
#[derive(Clone)]
pub struct ParentToolCompositionAuthority {
    inner: Arc<ParentToolCompositionAuthorityInner>,
}

struct ParentToolCompositionAuthorityInner {
    tool_scope: RwLock<Option<crate::ToolScope>>,
    resolved_tool_access_policy: Option<crate::ops::ToolAccessPolicy>,
    session_id: crate::SessionId,
    build_intent: SessionBuildIntent,
    member_binding: Option<crate::MobMemberBinding>,
}

impl ParentToolCompositionAuthority {
    #[cfg_attr(not(meerkat_internal_agent_factory_build), allow(dead_code))]
    fn new_from_agent_factory_composition(
        resolved_tool_access_policy: Option<crate::ops::ToolAccessPolicy>,
        session_id: crate::SessionId,
        build_intent: SessionBuildIntent,
        member_binding: Option<crate::MobMemberBinding>,
    ) -> Self {
        Self {
            inner: Arc::new(ParentToolCompositionAuthorityInner {
                tool_scope: RwLock::new(None),
                resolved_tool_access_policy,
                session_id,
                build_intent,
                member_binding,
            }),
        }
    }

    /// The session the factory built, whether it minted or resumed that
    /// session, and the member binding it resolved. A resume with no binding
    /// is unclassified: an older member session need not record one. These
    /// are facts about the build, not a current role or a grant.
    pub fn session_member_binding(
        &self,
    ) -> (
        &crate::SessionId,
        SessionBuildIntent,
        Option<&crate::MobMemberBinding>,
    ) {
        (
            &self.inner.session_id,
            self.inner.build_intent,
            self.inner.member_binding.as_ref(),
        )
    }

    #[cfg_attr(not(meerkat_internal_agent_factory_build), allow(dead_code))]
    fn set_tool_scope_from_agent_factory_composition(&self, tool_scope: &crate::ToolScope) {
        let mut guard = self
            .inner
            .tool_scope
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(tool_scope.clone());
    }

    fn current_tool_scope(&self) -> Option<crate::ToolScope> {
        self.inner
            .tool_scope
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn map_visible_tools_error(
        err: crate::tool_scope::ToolScopeApplyError,
    ) -> crate::tool_scope::ToolScopeStageError {
        match err {
            crate::tool_scope::ToolScopeApplyError::LockPoisoned => {
                crate::tool_scope::ToolScopeStageError::LockPoisoned
            }
            crate::tool_scope::ToolScopeApplyError::Owner { message } => {
                crate::tool_scope::ToolScopeStageError::Owner { message }
            }
            crate::tool_scope::ToolScopeApplyError::InjectedFailure => {
                crate::tool_scope::ToolScopeStageError::Owner {
                    message: err.to_string(),
                }
            }
        }
    }

    /// The parent's visible tools, without the names a scoped tool grant
    /// opened: a grant opens its subject's gate only, so no child inherits
    /// a grant-opened tool through its ceiling. One read of the visibility
    /// state answers both.
    fn visible_tool_snapshot_result(
        &self,
    ) -> Result<Vec<Arc<ToolDef>>, crate::tool_scope::ToolScopeStageError> {
        let tool_scope = self.current_tool_scope().ok_or_else(|| {
            crate::tool_scope::ToolScopeStageError::Owner {
                message: "parent tool scope is unavailable".to_string(),
            }
        })?;
        tool_scope
            .visible_tools_with_grant_gate_closed_result()
            .map(|tools| tools.iter().cloned().collect())
            .map_err(Self::map_visible_tools_error)
    }

    /// Returns the tool definitions currently visible to the parent agent.
    pub fn snapshot_visible_tools(&self) -> Vec<Arc<ToolDef>> {
        self.visible_tool_snapshot_result().unwrap_or_default()
    }

    /// Returns the parent's factory-resolved call-level tool access policy.
    ///
    /// `None` is authoritative unrestricted access. AgentFactory rejects an
    /// unresolved `Inherit` before the built agent can execute a turn.
    pub fn resolved_tool_access_policy(&self) -> Option<crate::ops::ToolAccessPolicy> {
        self.inner.resolved_tool_access_policy.clone()
    }

    /// Authorize an inherited child visibility filter from this parent-owned
    /// composition snapshot.
    pub fn authorize_inherited_tool_visibility(
        &self,
        filter: crate::tool_scope::ToolFilter,
    ) -> Result<crate::InheritedToolVisibilityAuthority, crate::tool_scope::ToolScopeStageError>
    {
        let tools = self.visible_tool_snapshot_result()?;
        let tool_defs = tools
            .iter()
            .map(|tool| tool.as_ref().clone())
            .collect::<Vec<_>>();
        let witnesses = crate::tool_scope::filter_witnesses_for_tool_defs(&tool_defs, &filter);
        crate::tool_scope::validate_witnessed_filter_authority(&filter, &witnesses)?;
        Ok(
            crate::InheritedToolVisibilityAuthority::from_generated_composition_authority(
                filter, witnesses,
            ),
        )
    }

    /// Authorize a child allow-filter derived from the current visible parent
    /// tool set plus optional allow/deny overlays.
    pub fn authorize_inherited_tool_visibility_with_overlays(
        &self,
        allow_overlay: Option<&std::collections::HashSet<String>>,
        deny_overlay: Option<&std::collections::HashSet<String>>,
    ) -> Result<crate::InheritedToolVisibilityAuthority, crate::tool_scope::ToolScopeStageError>
    {
        let tools = self.visible_tool_snapshot_result()?;
        let mut names = tools
            .iter()
            .map(|tool| tool.name.as_str().to_string())
            .collect::<std::collections::HashSet<_>>();
        if let Some(allow) = allow_overlay {
            names = names.intersection(allow).cloned().collect();
        }
        if let Some(deny) = deny_overlay {
            for name in deny {
                names.remove(name);
            }
        }
        let filter = crate::tool_scope::ToolFilter::Allow(names.into_iter().collect());
        let tool_defs = tools
            .iter()
            .map(|tool| tool.as_ref().clone())
            .collect::<Vec<_>>();
        let witnesses = crate::tool_scope::filter_witnesses_for_tool_defs(&tool_defs, &filter);
        crate::tool_scope::validate_witnessed_filter_authority(&filter, &witnesses)?;
        Ok(
            crate::InheritedToolVisibilityAuthority::from_generated_composition_authority(
                filter, witnesses,
            ),
        )
    }
}

#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
#[allow(improper_ctypes_definitions, unsafe_code)]
unsafe extern "Rust" {
    #[link_name = concat!(
        "__meerkat_agent_factory_policy_bridge_token_is_valid_v1_",
        env!("MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn agent_factory_parent_tool_composition_bridge_token_is_valid(
        factory_bridge_token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;
}

#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
fn validate_agent_factory_parent_tool_composition_bridge_token(
    token: &(dyn std::any::Any + Send + Sync),
) -> Result<(), String> {
    #[allow(unsafe_code)]
    let is_valid = unsafe { agent_factory_parent_tool_composition_bridge_token_is_valid(token) };
    if is_valid {
        Ok(())
    } else {
        Err("parent tool composition authority requires the AgentFactory bridge token".into())
    }
}

#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
#[doc(hidden)]
#[allow(improper_ctypes_definitions, unsafe_code)]
#[unsafe(export_name = concat!(
    "__meerkat_agent_factory_parent_tool_composition_authority_new_v4_",
    env!("MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX")
))]
pub(crate) extern "Rust" fn agent_factory_parent_tool_composition_authority_new(
    token: &'static (dyn std::any::Any + Send + Sync),
    resolved_tool_access_policy: Option<crate::ops::ToolAccessPolicy>,
    session_id: crate::SessionId,
    build_intent: SessionBuildIntent,
    member_binding: Option<crate::MobMemberBinding>,
) -> Result<ParentToolCompositionAuthority, String> {
    validate_agent_factory_parent_tool_composition_bridge_token(token)?;
    Ok(
        ParentToolCompositionAuthority::new_from_agent_factory_composition(
            resolved_tool_access_policy,
            session_id,
            build_intent,
            member_binding,
        ),
    )
}

#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
#[doc(hidden)]
#[allow(improper_ctypes_definitions, unsafe_code)]
#[unsafe(export_name = concat!(
    "__meerkat_agent_factory_parent_tool_composition_authority_set_tool_scope_v1_",
    env!("MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX")
))]
pub(crate) extern "Rust" fn agent_factory_parent_tool_composition_authority_set_tool_scope(
    token: &'static (dyn std::any::Any + Send + Sync),
    authority: &ParentToolCompositionAuthority,
    tool_scope: &crate::ToolScope,
) -> Result<(), String> {
    validate_agent_factory_parent_tool_composition_bridge_token(token)?;
    authority.set_tool_scope_from_agent_factory_composition(tool_scope);
    Ok(())
}

/// Context for capturing a parent agent's tool scope snapshot.
///
/// `ParentOwned` carries an authority that can snapshot the parent's visible
/// tools at child spawn time. `Standalone` means no parent scope is available
/// (e.g. top-level agents, tests).
#[derive(Clone)]
pub enum MobToolSnapshotContext {
    /// Parent agent owns a tool scope; snapshot available on demand.
    ParentOwned(ParentToolCompositionAuthority),
    /// No parent scope available.
    Standalone,
}

/// Session-scoped arguments passed to [`MobToolsFactory::build_mob_tools`].
pub struct MobToolsBuildArgs {
    /// Session ID of the agent being built.
    pub session_id: crate::SessionId,
    /// Model name of the owning agent — inherited by implicit mob helpers.
    pub model: String,
    /// The provider the owning agent's build resolved for `model`. Implicit
    /// mob helpers inherit it with the model, so they run on the agent's own
    /// route and a model outside the catalog (a realm `[models.<id>]` entry,
    /// a self-hosted model) names its provider.
    pub provider: crate::Provider,
    /// The self-hosted server the owning agent's build resolved for `model`
    /// (`Some` only when `provider` is [`crate::Provider::SelfHosted`]),
    /// inherited with the provider.
    pub self_hosted_server_id: Option<String>,
    /// Runtime-injected mob operator authority context.
    ///
    /// The session factory only calls [`MobToolsFactory::build_mob_tools`]
    /// after generated authority has supplied this context. Operator dispatch
    /// must still re-check the typed create/scope fields on every call.
    pub authority_context: Option<MobToolAuthorityContext>,
    /// Shared effective mob authority handle owned by the agent.
    ///
    /// Mob tools read from this handle for authorization checks. The agent
    /// (turn owner) is the sole writer — it updates this handle via
    /// `apply_session_effects` after merging tool-produced `SessionEffect`s.
    /// Mob tools fall back to `authority_context` as a static snapshot if this
    /// shared read handle is absent.
    pub effective_authority: Option<Arc<std::sync::RwLock<MobToolAuthorityContext>>>,
    /// Comms name of the owning agent (for building `TrustedPeerDescriptor`).
    pub comms_name: Option<String>,
    /// Optional comms runtime for auto-wiring spawned members.
    pub comms_runtime: Option<Arc<dyn crate::agent::CommsRuntime>>,
    /// Context for capturing a snapshot of the parent agent's visible tools.
    pub snapshot_context: MobToolSnapshotContext,
    /// What the owning agent's build says about tool discovery
    /// ([`SessionBuildOptions::tool_discovery`]), so that a mob tool surface
    /// built for the agent reads the same choice as the rest of its build.
    /// Host-set, like the build's own value.
    pub tool_discovery: crate::ToolDiscovery,
}

/// Factory trait for late-binding mob tool construction.
///
/// Implementations capture surface-specific state (e.g. `MobMcpState`) and
/// receive session-scoped arguments from `build_agent()` at construction time.
/// This avoids a cyclic dependency between the facade crate and `meerkat-mob-mcp`.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait MobToolsFactory: Send + Sync {
    /// Build a mob tool dispatcher for the given session.
    async fn build_mob_tools(
        &self,
        args: MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>>;
}

/// Typed explicit-override intent for resumed-session metadata merges.
///
/// This avoids trying to recover caller intent from flattened build config.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResumeOverrideMask {
    pub model: bool,
    pub provider: bool,
    /// Exact self-hosted server routing was supplied explicitly by the
    /// recovery caller and must not be replaced by durable metadata.
    pub self_hosted_server_id: bool,
    pub max_tokens: bool,
    pub structured_output_retries: bool,
    pub provider_params: bool,
    /// The build decides the session's provider-neutral reasoning effort
    /// level: the level its params name, or none when they name none. Without
    /// it the stored level stays, across a `provider_params` claim too,
    /// unless the build's params name a level.
    pub reasoning_effort: bool,
    pub auth_binding: bool,
    pub override_builtins: bool,
    pub override_shell: bool,
    pub override_comms: bool,
    pub override_memory: bool,
    pub override_schedule: bool,
    pub override_workgraph: bool,
    pub override_mob: bool,
    pub override_image_generation: bool,
    pub override_web_search: bool,
    pub preload_skills: bool,
    pub keep_alive: bool,
    pub comms_name: bool,
    pub peer_meta: bool,
    /// Explicit per-launch tool access policy supplied by the caller.
    pub tool_access_policy: bool,
    /// Explicit application policy binding supplied by the caller.
    pub application_tool_policy: bool,
}

impl SessionBuildOptions {
    /// Allocate the ID for a new build and keep its original in-process seed.
    /// Unlike `mint_session_with_id`, this cannot claim a caller-selected ID.
    pub fn mint_fresh_session(&mut self) -> SessionId {
        let session = Session::new();
        let id = session.id().clone();
        self.resume_session = Some(session);
        self.resume_session_intent = SessionBuildIntent::Mint;
        id
    }

    /// Seat this build on a new session minted under the pre-assigned
    /// `session_id`.
    pub fn mint_session_with_id(&mut self, session_id: SessionId) {
        self.resume_session = Some(Session::with_id(session_id));
        self.resume_session_intent = SessionBuildIntent::Mint;
    }

    /// Seat this build on the existing `session`, which it continues.
    pub fn resume_existing_session(&mut self, session: Session) {
        self.resume_session = Some(session);
        self.resume_session_intent = SessionBuildIntent::Resume;
    }

    /// What this build does with its session: [`SessionBuildIntent::Mint`]
    /// when it carries no session (it mints a fresh one) or carries the
    /// pre-assigned id of a mint, [`SessionBuildIntent::Resume`] when it
    /// continues the session it carries.
    pub fn session_build_intent(&self) -> SessionBuildIntent {
        self.resume_session_intent
            .for_carrier(self.resume_session.as_ref())
    }

    /// Apply the shared rehydration rule for mob operator access.
    ///
    /// Serialized authority contexts are compatibility projections. They do
    /// not carry behavior authority and are dropped at build seams unless a
    /// generated authority seal is still present in memory. Recovered
    /// metadata-only `Enable` is display intent, not behavior authority; it
    /// must not force the runtime seam to mint fresh operator access.
    pub fn apply_persisted_mob_operator_access(
        &mut self,
        enable_mob: ToolCategoryOverride,
        persisted_authority_context: Option<MobToolAuthorityContext>,
    ) {
        if matches!(enable_mob, ToolCategoryOverride::Disable) {
            self.override_mob = ToolCategoryOverride::Disable;
            self.mob_tool_authority_context = None;
            return;
        }

        let generated_authority_context = persisted_authority_context
            .filter(MobToolAuthorityContext::is_generated_authority_context);
        let has_generated_authority = generated_authority_context.is_some();
        self.override_mob = if has_generated_authority {
            ToolCategoryOverride::Enable
        } else {
            ToolCategoryOverride::Inherit
        };
        self.mob_tool_authority_context = generated_authority_context;
    }

    /// Apply the compatibility mirror for explicit mob operator enablement.
    ///
    /// Core does not synthesize behavior authority. Runtime/facade build seams
    /// must rehydrate or mint `MobToolAuthorityContext` through generated
    /// MeerkatMachine authority before mob operator tools can mount.
    pub fn apply_generated_create_only_mob_operator_access(
        &mut self,
        enable_mob: ToolCategoryOverride,
    ) {
        self.override_mob = enable_mob;
        self.mob_tool_authority_context = None;
    }
}

impl Default for SessionBuildOptions {
    fn default() -> Self {
        Self {
            provider: None,
            self_hosted_server_id: None,
            custom_models: BTreeMap::new(),
            model_fallback: None,
            image_generation_provider: None,
            auto_compact_threshold_override: None,
            compaction_curator_override: None,
            output_schema: None,
            structured_output_retries: None,
            hooks_override: HookRunOverrides::default(),
            comms_name: None,
            peer_meta: None,
            resume_session: None,
            resume_session_intent: SessionBuildIntent::default(),
            // Phase 3 field — default None keeps the legacy flat path.
            // Populated by surfaces that accept realm/binding inputs.
            budget_limits: None,
            provider_params: None,
            external_tools: None,
            hosting: crate::session_hosting::SessionHostingIntent::default(),
            mcp_servers: Vec::new(),
            refused_mcp_servers: Vec::new(),
            recoverable_tool_defs: None,
            blob_store_override: None,
            llm_client_override: None,
            mcp_auth_resolver_override: None,
            session_comms_runtime_override: None,
            prepared_controller: None,
            host_prompt_sections: HostPromptSections::Full,
            agent_llm_client_decorator: None,
            override_builtins: ToolCategoryOverride::Inherit,
            override_shell: ToolCategoryOverride::Inherit,
            override_comms: ToolCategoryOverride::Inherit,
            override_memory: ToolCategoryOverride::Inherit,
            override_schedule: ToolCategoryOverride::Inherit,
            override_workgraph: ToolCategoryOverride::Inherit,
            override_mob: ToolCategoryOverride::Inherit,
            override_image_generation: ToolCategoryOverride::Inherit,
            override_web_search: ToolCategoryOverride::Inherit,
            schedule_tools: None,
            workgraph_tools: None,
            workgraph_namespace_grant: None,
            host_tools: None,
            preload_skills: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
            mob_incarnation: None,
            keep_alive: false,
            checkpointer: None,
            silent_comms_intents: Vec::new(),
            max_inline_peer_notifications: None,
            app_context: None,
            fork_source: None,
            prompt_context_fork_source: None,
            additional_instructions: None,
            initial_metadata_entries: BTreeMap::new(),
            initial_tool_filter: None,
            initial_tool_visibility_state: None,
            tool_access_policy: None,
            declared_tool_restriction: None,
            tool_discovery: crate::ToolDiscovery::default(),
            tool_dispatch_admission: None,
            grant_gated_tools: None,
            grant_gated_tools_where_mounted: None,
            application_tool_policy: crate::ApplicationToolPolicyBinding::Unmanaged,
            tool_consequence_policy_registry: None,
            shell_env: None,
            shell_timeout_secs: None,
            call_timeout_override: crate::CallTimeoutOverride::Inherit,
            resume_override_mask: ResumeOverrideMask::default(),
            mob_tools: None,
            runtime_build_mode: crate::runtime_epoch::RuntimeBuildMode::StandaloneEphemeral,
            initial_turn_metadata: None,
            initial_work_authorization: None,
            mob_tool_authority_context: None,
        }
    }
}

impl std::fmt::Debug for SessionBuildOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionBuildOptions")
            .field("provider", &self.provider)
            .field("custom_models", &self.custom_models.keys())
            .field("image_generation_provider", &self.image_generation_provider)
            .field(
                "auto_compact_threshold_override",
                &self.auto_compact_threshold_override,
            )
            .field(
                "compaction_curator_override",
                &self.compaction_curator_override.is_some(),
            )
            .field("output_schema", &self.output_schema.is_some())
            .field("structured_output_retries", &self.structured_output_retries)
            .field("hooks_override", &self.hooks_override)
            .field("comms_name", &self.comms_name)
            .field("peer_meta", &self.peer_meta)
            .field("resume_session", &self.resume_session.is_some())
            .field("resume_session_intent", &self.resume_session_intent)
            .field("budget_limits", &self.budget_limits)
            .field("provider_params", &self.provider_params.is_some())
            .field("external_tools", &self.external_tools.is_some())
            .field("hosting", &self.hosting)
            .field("recoverable_tool_defs", &self.recoverable_tool_defs)
            .field("blob_store_override", &self.blob_store_override.is_some())
            .field("llm_client_override", &self.llm_client_override.is_some())
            .field(
                "mcp_auth_resolver_override",
                &self.mcp_auth_resolver_override.is_some(),
            )
            .field(
                "session_comms_runtime_override",
                &self.session_comms_runtime_override.is_some(),
            )
            .field("prepared_controller", &self.prepared_controller.is_some())
            .field("host_prompt_sections", &self.host_prompt_sections)
            .field(
                "agent_llm_client_decorator",
                &self.agent_llm_client_decorator.is_some(),
            )
            .field("override_builtins", &self.override_builtins)
            .field("override_shell", &self.override_shell)
            .field("override_comms", &self.override_comms)
            .field("override_memory", &self.override_memory)
            .field("override_schedule", &self.override_schedule)
            .field("override_workgraph", &self.override_workgraph)
            .field("override_mob", &self.override_mob)
            .field("schedule_tools", &self.schedule_tools.is_some())
            .field("workgraph_tools", &self.workgraph_tools.is_some())
            .field("workgraph_namespace_grant", &self.workgraph_namespace_grant)
            .field("host_tools", &self.host_tools.is_some())
            .field("preload_skills", &self.preload_skills)
            .field("realm_id", &self.realm_id)
            .field("instance_id", &self.instance_id)
            .field("backend", &self.backend)
            .field("config_generation", &self.config_generation)
            .field("keep_alive", &self.keep_alive)
            .field("checkpointer", &self.checkpointer.is_some())
            .field("silent_comms_intents", &self.silent_comms_intents)
            .field(
                "max_inline_peer_notifications",
                &self.max_inline_peer_notifications,
            )
            .field("app_context", &self.app_context.is_some())
            .field("fork_source", &self.fork_source)
            .field(
                "prompt_context_fork_source",
                &self.prompt_context_fork_source,
            )
            .field("additional_instructions", &self.additional_instructions)
            .field("initial_metadata_entries", &self.initial_metadata_entries)
            .field("initial_tool_filter", &self.initial_tool_filter.is_some())
            .field(
                "initial_tool_visibility_state",
                &self.initial_tool_visibility_state.is_some(),
            )
            .field("tool_access_policy", &self.tool_access_policy)
            .field(
                "tool_dispatch_admission",
                &self.tool_dispatch_admission.is_some(),
            )
            .field("grant_gated_tools", &self.grant_gated_tools)
            .field(
                "grant_gated_tools_where_mounted",
                &self.grant_gated_tools_where_mounted,
            )
            .field("shell_timeout_secs", &self.shell_timeout_secs)
            .field("call_timeout_override", &self.call_timeout_override)
            .field("resume_override_mask", &self.resume_override_mask)
            .field("mob_tools", &self.mob_tools.is_some())
            .field("runtime_build_mode", &self.runtime_build_mode)
            .field(
                "initial_turn_metadata",
                &self.initial_turn_metadata.is_some(),
            )
            .field(
                "initial_work_authorization",
                &self.initial_work_authorization,
            )
            .field(
                "mob_tool_authority_context",
                &self.mob_tool_authority_context.is_some(),
            )
            .field("mob_incarnation", &self.mob_incarnation)
            .field("runtime_build_mode", &self.runtime_build_mode)
            .finish()
    }
}

/// Runtime/session semantic carrier for starting a turn.
///
/// The session service forwards this as one machine/composition-owned bundle.
/// It must not split handling mode, tool overlays, or runtime metadata back
/// into service-level request fields.
#[derive(Debug)]
pub struct StartTurnRuntimeSemantics {
    /// Exact process-local context selected for this admitted work. Absence
    /// is explicit and never inherits a prior turn's caller or execution scope.
    pub work_authorization: Option<crate::WorkAuthorizationContext>,
    /// Caller-stable identity for durable runtime input admission.
    ///
    /// This is intentionally distinct from transcript identity. Runtime
    /// adapters stamp these values onto `InputHeader`; direct session
    /// backends that cannot provide durable input dedup must reject it.
    pub input_identity: Option<StartTurnInputIdentity>,
    /// The original requester of this turn's input: an opaque, qualified
    /// principal the host supplies from the caller it authenticated (never
    /// from a request body, a tool argument or model output). Runtime
    /// adapters stamp it onto `InputHeader`; direct session backends, which
    /// keep no admitted input to carry it, reject it.
    pub requester: Option<crate::PrincipalRef>,
    /// Handling mode for this turn's ordinary content-bearing work.
    ///
    /// This is a **runtime-owned semantic**: the runtime routes Queue/Steer
    /// before calling the executor. The session service passes this through
    /// to the `SessionAgent` but does not act on it. Non-Queue handling
    /// only works correctly on runtime-backed surfaces.
    pub handling_mode: HandlingMode,
    /// Optional per-turn tool overlay (ephemeral, non-persistent).
    pub turn_tool_overlay: Option<TurnToolOverlay>,
    /// Canonical runtime-authored typed appends for this turn.
    ///
    /// Provider prompt text is an internal projection derived from these
    /// appends at the runtime/service boundary. These appends are the
    /// authorship source used for transcript persistence.
    pub typed_turn_appends: Vec<ConversationAppend>,
    /// Canonical runtime-authored metadata for this turn.
    ///
    /// Runtime-backed callers populate this once at the machine boundary and
    /// the session layer derives per-turn policy from this typed carrier
    /// instead of re-inferring or dropping fields. Render metadata and skill
    /// references for the turn live ONLY here — there are no flat duplicates
    /// on this request shape.
    pub turn_metadata: Option<RuntimeTurnMetadata>,
}

impl Default for StartTurnRuntimeSemantics {
    fn default() -> Self {
        Self {
            work_authorization: None,
            input_identity: None,
            requester: None,
            handling_mode: HandlingMode::Queue,
            turn_tool_overlay: None,
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        }
    }
}

impl StartTurnRuntimeSemantics {
    #[must_use]
    pub fn new(
        handling_mode: HandlingMode,
        turn_tool_overlay: Option<TurnToolOverlay>,
        turn_metadata: Option<RuntimeTurnMetadata>,
    ) -> Self {
        Self {
            work_authorization: None,
            input_identity: None,
            requester: None,
            handling_mode,
            turn_tool_overlay,
            typed_turn_appends: Vec::new(),
            turn_metadata,
        }
    }

    #[must_use]
    pub fn runtime_metadata(turn_metadata: RuntimeTurnMetadata) -> Self {
        Self {
            turn_metadata: Some(turn_metadata),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_typed_turn_appends(mut self, typed_turn_appends: Vec<ConversationAppend>) -> Self {
        self.typed_turn_appends = typed_turn_appends;
        self
    }

    #[must_use]
    pub fn with_input_identity(mut self, input_identity: StartTurnInputIdentity) -> Self {
        self.input_identity = Some(input_identity);
        self
    }

    /// Carry the original requester the host authenticated for this turn's
    /// input (see [`Self::requester`]).
    #[must_use]
    pub fn with_requester(mut self, requester: crate::PrincipalRef) -> Self {
        self.requester = Some(requester);
        self
    }

    #[must_use]
    pub fn with_work_authorization(
        mut self,
        context: Option<crate::WorkAuthorizationContext>,
    ) -> Self {
        self.work_authorization = context;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartTurnInputIdentity {
    pub idempotency_key: String,
    pub correlation_id: String,
}

/// Request to start a new turn on an existing session.
#[derive(Debug)]
pub struct StartTurnRequest {
    /// User prompt for this turn (text or multimodal).
    pub prompt: ContentInput,
    /// Host-attached injected context for this turn (default empty).
    ///
    /// Each entry materializes as a separate typed injected-context
    /// user-channel message ([`crate::types::TranscriptUserRole::InjectedContext`])
    /// immediately BEFORE the turn's user message, in order. When the runtime
    /// authors the turn (`runtime.typed_turn_appends` non-empty), injected
    /// context must arrive as `InjectedContext`-role appends instead — the
    /// agent run ingress fails closed if both carriers are populated.
    pub injected_context: Vec<ContentInput>,
    /// Optional explicit System message appended immediately before this turn.
    pub system_prompt: Option<String>,
    /// Channel for streaming events during the turn.
    pub event_tx: Option<mpsc::Sender<EventEnvelope<AgentEvent>>>,
    /// Single runtime/session semantic carrier for this turn.
    pub runtime: StartTurnRuntimeSemantics,
}

/// Request to append one ordinary durable System message to an existing
/// session at the admitted transcript boundary.
///
/// System messages are repeatable, legal anywhere in the ordered transcript,
/// and preserve the exact string returned by [`CoreRenderable::render_text`],
/// including empty and whitespace-only strings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppendSystemContextRequest {
    /// Typed renderable content to append.
    ///
    /// This is the single owner of the append body. Surfaces parse their
    /// inbound payload into a [`CoreRenderable`] at the ingress boundary; the
    /// stringly `text` field that previously flattened the body here is gone.
    /// Consumers append the exact plain-text projection returned by
    /// [`CoreRenderable::render_text`] without wrapping or trimming it.
    pub content: CoreRenderable,
    /// Optional message-identity metadata. This value does not change message
    /// role, placement, rendering, or precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Optional caller-stable identity for exact replay detection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

impl AppendSystemContextRequest {
    /// Build a plain-text System-message append.
    ///
    /// Text-only convenience for the common surface case (CLI/REST/RPC inject
    /// a bare string). Richer producers construct the request directly with a
    /// multimodal / system-notice [`CoreRenderable`].
    #[must_use]
    pub fn from_text(text: impl Into<String>) -> Self {
        Self {
            content: CoreRenderable::text(text),
            source: None,
            idempotency_key: None,
        }
    }

    /// Plain-text projection of the typed append content.
    #[must_use]
    pub fn text(&self) -> String {
        self.content.render_text()
    }
}

/// Result of appending an ordinary durable System message to a session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppendSystemContextResult {
    pub status: AppendSystemContextStatus,
}

/// Request to stage callback tool results for the next turn.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageToolResultsRequest {
    pub results: Vec<crate::ToolResult>,
}

/// Result of staging callback tool results for the next turn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StageToolResultsResult {
    pub accepted_result_count: usize,
    /// Durable ingress disposition. `AlreadyStaged` remains runnable: it means
    /// a prior attempt committed the callback payload but may have crashed
    /// before starting the pending continuation. Only `AlreadyApplied` proves
    /// that continuation effects were committed.
    pub disposition: StageToolResultsDisposition,
}

/// Durable outcome of callback-result ingress.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum StageToolResultsDisposition {
    Staged,
    AlreadyStaged,
    AlreadyApplied,
}

/// Outcome of an append-system-context request.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AppendSystemContextStatus {
    Applied,
    Duplicate,
}

/// Ephemeral per-turn tool overlay for flow-dispatched turns.
pub const TURN_DEFERRED_TOOL_AUTHORITIES_CONTEXT_KEY: &str =
    "meerkat.turn_deferred_tool_authorities";

/// Per-turn dispatch-context entry (`true`) by which the host that starts a
/// turn says the turn owes an answer in a required form, as a run with an
/// output schema does: a flow step whose output is JSON. A turn that carries
/// it cannot end by declaring no action; the declaring call is answered with
/// [`crate::no_action::NoActionRefusal::OutputFormRequired`]. The entry is
/// the host's, never the agent's, and like all dispatch context it does not
/// cross the wire: a member placed on another host does not receive it.
pub const TURN_OUTPUT_FORM_REQUIRED_CONTEXT_KEY: &str = "meerkat.turn_output_form_required";

/// Per-turn dispatch-context entry (`true`) by which the runtime that starts
/// a turn says the turn answers a prompt a person or a caller sent: one of
/// the inputs the turn starts with is an operator prompt. Whoever sent that
/// prompt waits for an answer, so the turn cannot end by declaring no
/// action; the declaring call is answered with
/// [`crate::no_action::NoActionRefusal::AnswersOperatorPrompt`] and the turn
/// goes on. The tools the turn is offered are not changed by it. A turn
/// started by a schedule, a job's end, a peer's message, a flow step, an
/// event or a continuation carries no such entry, and neither does a turn
/// whose operator prompts all say they are host work
/// ([`OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY`]). The entry is the
/// runtime's, never the agent's, and like all dispatch context it does not
/// cross the wire.
pub const TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY: &str = "meerkat.turn_answers_operator_prompt";

/// Dispatch-context entry (`true`) on an operator prompt's OWN turn
/// metadata by which the trusted host that built the prompt says it is work
/// the host gives the agent and nobody waits on it for an answer in prose:
/// a schedule's fire, a message of another agent, delegated work, admitted
/// as a prompt of the operator origin. The runtime reads it where it decides
/// whether a turn answers an operator prompt
/// ([`TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY`]): a prompt that carries it
/// does not make the turn a caller's turn, so the turn may end by declaring
/// no action. It says nothing else about the prompt: its origin, its
/// requester and its authority are what they were.
///
/// The entry is the host's, set in process, never the agent's and never a
/// caller's: like all dispatch context it does not cross the wire. The
/// runtime takes it off the prompt's metadata before it reads that metadata
/// for anything else, so it is no tool overlay of the turn, it never reaches
/// a dispatcher, and a prompt with it has the replay identity of the same
/// prompt without it.
pub const OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY: &str = "meerkat.operator_prompt_is_host_work";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TurnToolOverlay {
    /// Optional allow-list for this turn.
    #[serde(default)]
    pub allowed_tools: Option<Vec<crate::types::ToolName>>,
    /// Optional deny-list for this turn.
    #[serde(default)]
    pub blocked_tools: Option<Vec<crate::types::ToolName>>,
    /// Tool choice for this turn's model requests, in order: entry `k`
    /// applies to the run's `k`-th provider call, and every call after the
    /// plan is exhausted is `Auto`. Run-local: it lives only as long as the
    /// overlay and never reaches session defaults, later turns or fallback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_choice_plan: Vec<crate::lifecycle::run_primitive::ToolChoice>,
    /// Host/runtime-supplied tool-dispatch metadata visible only to
    /// dispatchers for this turn.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub dispatch_context: std::collections::BTreeMap<String, serde_json::Value>,
}

impl TurnToolOverlay {
    /// Whether this overlay holds nothing but statements the runtime or a
    /// host makes about a turn or its prompt
    /// ([`TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY`],
    /// [`OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY`]): it allows, blocks and
    /// chooses no tool, and its dispatch context holds no other entry. Such
    /// an overlay is nobody's tool selection for the turn.
    #[must_use]
    pub fn holds_only_turn_statements(&self) -> bool {
        self.allowed_tools.is_none()
            && self.blocked_tools.is_none()
            && self.tool_choice_plan.is_empty()
            && !self.dispatch_context.is_empty()
            && self.dispatch_context.keys().all(|key| {
                key == TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY
                    || key == OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY
            })
    }

    /// The overlay a turn takes from the overlay its turn metadata carries
    /// and the flat overlay of its request.
    ///
    /// The metadata's overlay stands where the metadata has one, and the
    /// flat overlay fills in where it has none: the rule every reader of
    /// the two has always applied. One case is decided apart. An overlay
    /// that holds only turn statements
    /// ([`Self::holds_only_turn_statements`]) is nobody's tool selection,
    /// so it does not stand in for a flat overlay: the flat overlay is
    /// taken, and the statements are carried on it. Metadata a runtime
    /// stamped for a prompt always holds such a statement, and a caller's
    /// flat overlay beside it still decides the turn's tools.
    #[must_use]
    pub fn of_turn_metadata_or_request(metadata: Option<Self>, flat: Option<Self>) -> Option<Self> {
        match (metadata, flat) {
            (Some(statements), Some(mut flat)) if statements.holds_only_turn_statements() => {
                // The statements are the metadata's to make: they stand over
                // an entry of the same name on the flat overlay.
                flat.dispatch_context.extend(statements.dispatch_context);
                Some(flat)
            }
            (Some(metadata), _) => Some(metadata),
            (None, flat) => flat,
        }
    }

    /// Return a wire-projectable overlay by explicitly dropping host/runtime
    /// dispatch metadata.
    ///
    /// Trusted in-process host APIs that accept [`TurnToolOverlay`] directly
    /// must preserve this context instead of calling this lossy helper.
    pub fn without_dispatch_context(mut self) -> Self {
        self.dispatch_context.clear();
        self
    }

    /// Fail-closed projection to the public caller-safe overlay shape
    /// (multi-host mobs phase 6, FLAG-P6F-8 / ADJ-P6-12).
    ///
    /// Flow-lowered overlays always carry an EMPTY `dispatch_context`, so
    /// the projection is lossless for flow steps; a non-empty
    /// `dispatch_context` is a typed error — trusted host/runtime dispatch
    /// metadata must never be silently dropped on its way to a wire directive.
    pub fn into_public(
        self,
    ) -> Result<PublicTurnToolOverlay, TurnToolOverlayPublicProjectionError> {
        if !self.dispatch_context.is_empty() {
            return Err(
                TurnToolOverlayPublicProjectionError::DispatchContextPresent {
                    keys: self.dispatch_context.len(),
                },
            );
        }
        Ok(PublicTurnToolOverlay {
            allowed_tools: self.allowed_tools,
            blocked_tools: self.blocked_tools,
            tool_choice_plan: self.tool_choice_plan,
        })
    }

    /// Compose an additional overlay into an optional existing overlay.
    ///
    /// This is the canonical composition path for every producer that layers
    /// per-turn overlays (WorkGraph attention, runtime peer-reply
    /// capabilities): allow-lists intersect, deny-lists union, and
    /// dispatch-context entries merge key-wise. The same key carrying two
    /// distinct values is a typed conflict — never a silent overwrite.
    pub fn compose(
        existing: Option<Self>,
        overlay: Self,
    ) -> Result<Self, TurnToolOverlayComposeError> {
        let Some(existing) = existing else {
            return Ok(overlay);
        };
        let allowed_tools = intersect_allowed_tools(existing.allowed_tools, overlay.allowed_tools);
        let blocked_tools = union_blocked_tools(existing.blocked_tools, overlay.blocked_tools);
        let dispatch_context =
            merge_turn_dispatch_context(existing.dispatch_context, overlay.dispatch_context)?;
        let tool_choice_plan = match (existing.tool_choice_plan, overlay.tool_choice_plan) {
            (existing, overlay) if overlay.is_empty() => existing,
            (existing, overlay) if existing.is_empty() || existing == overlay => overlay,
            _ => return Err(TurnToolOverlayComposeError::ConflictingToolChoicePlan),
        };
        Ok(Self {
            allowed_tools,
            blocked_tools,
            tool_choice_plan,
            dispatch_context,
        })
    }
}

/// Typed error composing two per-turn tool overlays.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TurnToolOverlayComposeError {
    /// Both overlays carry the same dispatch-context key with distinct values.
    #[error("conflicting turn tool overlay dispatch context for {key}")]
    ConflictingDispatchContext { key: String },
    /// Both overlays carry a different non-empty tool-choice plan.
    #[error("conflicting turn tool-choice plans")]
    ConflictingToolChoicePlan,
}

/// Typed error projecting a runtime overlay to [`PublicTurnToolOverlay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TurnToolOverlayPublicProjectionError {
    /// The overlay carries trusted host/runtime dispatch metadata the public
    /// shape cannot represent; projecting would silently drop it.
    #[error(
        "turn tool overlay carries {keys} host/runtime dispatch-context entrie(s); \
         the public projection would drop them"
    )]
    DispatchContextPresent { keys: usize },
}

fn intersect_allowed_tools(
    left: Option<Vec<crate::types::ToolName>>,
    right: Option<Vec<crate::types::ToolName>>,
) -> Option<Vec<crate::types::ToolName>> {
    match (left, right) {
        (Some(left), Some(right)) => {
            let right = right.into_iter().collect::<BTreeSet<_>>();
            Some(
                left.into_iter()
                    .filter(|name| right.contains(name))
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            )
        }
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

fn union_blocked_tools(
    left: Option<Vec<crate::types::ToolName>>,
    right: Option<Vec<crate::types::ToolName>>,
) -> Option<Vec<crate::types::ToolName>> {
    let blocked = left
        .into_iter()
        .flatten()
        .chain(right.into_iter().flatten())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    (!blocked.is_empty()).then_some(blocked)
}

fn merge_turn_dispatch_context(
    mut existing: BTreeMap<String, serde_json::Value>,
    overlay: BTreeMap<String, serde_json::Value>,
) -> Result<BTreeMap<String, serde_json::Value>, TurnToolOverlayComposeError> {
    for (key, value) in overlay {
        match existing.get(&key) {
            Some(current) if current != &value => {
                return Err(TurnToolOverlayComposeError::ConflictingDispatchContext { key });
            }
            Some(_) => {}
            None => {
                existing.insert(key, value);
            }
        }
    }
    Ok(existing)
}

/// Public caller-safe per-turn tool overlay.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PublicTurnToolOverlay {
    /// Optional allow-list for this turn.
    #[serde(default)]
    pub allowed_tools: Option<Vec<crate::types::ToolName>>,
    /// Optional deny-list for this turn.
    #[serde(default)]
    pub blocked_tools: Option<Vec<crate::types::ToolName>>,
    /// Tool choice for this turn's model requests, in order: entry `k`
    /// applies to the run's `k`-th provider call, and every call after the
    /// plan is exhausted is `Auto`. Run-local: it lives only as long as the
    /// overlay and never reaches session defaults, later turns or fallback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_choice_plan: Vec<crate::lifecycle::run_primitive::ToolChoice>,
}

impl From<PublicTurnToolOverlay> for TurnToolOverlay {
    fn from(value: PublicTurnToolOverlay) -> Self {
        Self {
            allowed_tools: value.allowed_tools,
            blocked_tools: value.blocked_tools,
            tool_choice_plan: value.tool_choice_plan,
            dispatch_context: BTreeMap::new(),
        }
    }
}

/// Query parameters for listing sessions.
#[derive(Debug, Default)]
pub struct SessionQuery {
    /// Maximum number of results.
    pub limit: Option<usize>,
    /// Offset for pagination.
    pub offset: Option<usize>,
    /// Filters sessions where all specified k/v pairs match.
    pub labels: Option<BTreeMap<String, String>>,
}

/// Summary of a session (for list results).
///
/// Kept lightweight — no billing data. Use `read()` for full details.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: SessionId,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    pub message_count: usize,
    pub total_tokens: u64,
    pub is_active: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

/// Detailed view of a session's state and history metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session_id: SessionId,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    pub message_count: usize,
    pub is_active: bool,
    pub model: String,
    pub provider: Provider,
    pub last_assistant_text: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

/// Billing/usage data for a session, returned separately from state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionUsage {
    pub total_tokens: u64,
    pub usage: Usage,
}

/// Combined session view (state + usage). Convenience wrapper used by
/// `SessionService::read()` to avoid requiring two calls.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionView {
    pub state: SessionInfo,
    pub billing: SessionUsage,
}

impl SessionView {
    /// Convenience: session ID from the state.
    pub fn session_id(&self) -> &SessionId {
        &self.state.session_id
    }
}

/// Query parameters for reading session history.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionHistoryQuery {
    /// Number of messages to skip from the start of the transcript.
    pub offset: usize,
    /// Maximum number of messages to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Paginated transcript page for a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionHistoryPage {
    pub session_id: SessionId,
    pub message_count: usize,
    pub offset: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    pub has_more: bool,
    pub messages: Vec<Message>,
}

impl SessionHistoryPage {
    /// Build a transcript page from the full ordered message list.
    pub fn from_messages(
        session_id: SessionId,
        messages: &[Message],
        query: SessionHistoryQuery,
    ) -> Self {
        let message_count = messages.len();
        let start = query.offset.min(message_count);
        let end = match query.limit {
            Some(limit) => start.saturating_add(limit).min(message_count),
            None => message_count,
        };
        Self {
            session_id,
            message_count,
            offset: start,
            limit: query.limit,
            has_more: end < message_count,
            messages: messages[start..end].to_vec(),
        }
    }
}

/// Query parameters for reading a retained transcript revision body.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionTranscriptRevisionQuery {
    pub revision: String,
    /// Number of messages to skip from the start of the revision transcript.
    pub offset: usize,
    /// Maximum number of messages to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Paginated transcript page for a retained immutable revision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTranscriptRevisionPage {
    pub session_id: SessionId,
    pub revision: String,
    pub head_revision: String,
    pub message_count: usize,
    pub offset: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    pub has_more: bool,
    pub messages: Vec<Message>,
}

impl SessionTranscriptRevisionPage {
    /// Build a transcript page from a retained revision body.
    pub fn from_messages(
        session_id: SessionId,
        revision: String,
        head_revision: String,
        messages: &[Message],
        offset: usize,
        limit: Option<usize>,
    ) -> Self {
        let message_count = messages.len();
        let start = offset.min(message_count);
        let end = match limit {
            Some(limit) => start.saturating_add(limit).min(message_count),
            None => message_count,
        };
        Self {
            session_id,
            revision,
            head_revision,
            message_count,
            offset: start,
            limit,
            has_more: end < message_count,
            messages: messages[start..end].to_vec(),
        }
    }
}

/// Query parameters for listing retained transcript revision commits.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionTranscriptRevisionListQuery {
    /// Maximum number of commit entries to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Number of commit entries to skip from the start of the commit log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
}

/// One transcript rewrite commit projected for revision-list reads.
///
/// Mirrors the typed [`TranscriptRewriteCommit`] owner: `reason` is the
/// [`Display`](std::fmt::Display) projection of the typed
/// [`TranscriptRewriteReason`], never a separately-owned string.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTranscriptRevisionListEntry {
    /// Revision the commit produced.
    pub revision: String,
    /// Revision the commit was applied against.
    pub parent_revision: String,
    /// Actor recorded on the commit, when supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Display projection of the typed rewrite reason.
    pub reason: String,
    /// Commit timestamp.
    pub committed_at: SystemTime,
}

/// Ordered (oldest-first) transcript revision commit list for a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTranscriptRevisionList {
    /// Revision commits in append order, sliced per the list query.
    pub entries: Vec<SessionTranscriptRevisionListEntry>,
    /// Current transcript head revision.
    pub head_revision: String,
}

/// Explicit behavior for transcript fork/edit requests when the source
/// session has active work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TranscriptEditRunningBehavior {
    /// Reject the request while the source session is active.
    #[default]
    Reject,
}

/// Request to fork a session at a transcript message index.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionForkAtRequest {
    pub message_index: usize,
    #[serde(default)]
    pub running_behavior: TranscriptEditRunningBehavior,
    /// Effective call-level tool policy for executions resumed from the fork.
    ///
    /// `None` and `Inherit` preserve the source session's effective policy;
    /// concrete allow/deny policies replace it on the fork only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_access_policy: Option<crate::ops::ToolAccessPolicy>,
    /// Host policy for the activation rows the child inherits. `None` is
    /// [`crate::ForkInstructionPolicy::RequireExplicitActivation`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited_instructions: Option<crate::ForkInstructionPolicy>,
}

/// Request to fork a session and apply a typed transcript replacement.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionForkReplaceRequest {
    pub message_index: usize,
    #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))]
    pub replacement: TranscriptReplacement,
    #[serde(default)]
    pub running_behavior: TranscriptEditRunningBehavior,
    /// Effective call-level tool policy for executions resumed from the fork.
    ///
    /// `None` and `Inherit` preserve the source session's effective policy;
    /// concrete allow/deny policies replace it on the fork only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_access_policy: Option<crate::ops::ToolAccessPolicy>,
    /// Host policy for the activation rows the child inherits. `None` is
    /// [`crate::ForkInstructionPolicy::RequireExplicitActivation`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited_instructions: Option<crate::ForkInstructionPolicy>,
}

/// A provider-cache-compatible durable transcript fork point.
///
/// Construction routes through [`ForkPoint::prove`]. A value exists only after
/// that core-owned verifier proves both a complete transcript boundary and an
/// source provider-authored cache-breakpoint witness and an independently
/// authored target lowering over byte-identical provider-rendered bytes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ForkPoint {
    message_count: usize,
    authored_cache_breakpoint: crate::AuthoredCacheBreakpoint,
}

impl ForkPoint {
    /// Prove that a selected transcript prefix ends at this provider-authored
    /// breakpoint and preserves complete tool-use/result groups.
    pub fn prove(
        messages: &[Message],
        source_capability: crate::ValidatedSourceCacheBreakpoint,
        target_capability: crate::TargetCacheLoweringCapability,
    ) -> Result<ForkCacheInheritanceInstall, ForkPointError> {
        if !crate::types::superseded_system_prompt_offsets(messages).is_empty() {
            return Err(ForkPointError::RenderedPrefixProjectionUnavailable);
        }
        let source_breakpoint = source_capability.into_authored_evidence();
        source_breakpoint.validate_rendered_identity()?;
        let target_breakpoint = target_capability.into_authored_evidence();
        target_breakpoint.validate_rendered_identity()?;
        let message_count = usize::try_from(target_breakpoint.boundary().message_count())
            .map_err(|_| ForkPointError::BoundaryOutOfRange)?;
        if message_count != messages.len() {
            return Err(ForkPointError::BoundaryDoesNotEndPrefix {
                boundary: message_count,
                prefix_len: messages.len(),
            });
        }
        crate::session::validate_fork_transcript_boundary(messages).map_err(|error| {
            ForkPointError::IncompleteTranscriptGroup {
                detail: error.to_string(),
            }
        })?;
        let (digest, bytes) = crate::canonical_cache_prefix_identity(
            messages,
            target_breakpoint.boundary().message_count(),
        )?;
        if source_breakpoint.canonical_prefix_sha256() != digest
            || source_breakpoint.canonical_prefix_bytes() != bytes
            || target_breakpoint.canonical_prefix_sha256() != digest
            || target_breakpoint.canonical_prefix_bytes() != bytes
        {
            return Err(ForkPointError::AuthoredEvidenceMismatch);
        }
        if source_breakpoint.provider() != target_breakpoint.provider()
            || source_breakpoint.model() != target_breakpoint.model()
            || source_breakpoint.boundary() != target_breakpoint.boundary()
            || source_breakpoint.lowered_request_provenance().encoding
                != target_breakpoint.lowered_request_provenance().encoding
            || source_breakpoint.rendered_prefix_sha256()
                != target_breakpoint.rendered_prefix_sha256()
            || source_breakpoint.rendered_prefix_bytes()
                != target_breakpoint.rendered_prefix_bytes()
        {
            return Err(ForkPointError::TargetLoweringMismatch);
        }
        Ok(ForkCacheInheritanceInstall {
            fork_point: Self {
                message_count,
                authored_cache_breakpoint: target_breakpoint,
            },
        })
    }

    pub const fn message_count(&self) -> usize {
        self.message_count
    }

    pub fn authored_cache_breakpoint(&self) -> &crate::AuthoredCacheBreakpoint {
        &self.authored_cache_breakpoint
    }
}

/// One-shot authority to install verified provider cache inheritance on a
/// fork child.
///
/// This capability is deliberately neither cloneable nor serializable. A
/// persisted or caller-constructed [`ForkPoint`] is observational only and
/// cannot authorize cross-session evidence installation.
#[derive(Debug)]
pub struct ForkCacheInheritanceInstall {
    fork_point: ForkPoint,
}

impl ForkCacheInheritanceInstall {
    pub fn fork_point(&self) -> &ForkPoint {
        &self.fork_point
    }

    pub(crate) fn into_fork_point(self) -> ForkPoint {
        self.fork_point
    }
}

/// Failure to prove a cache-compatible durable fork point.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ForkPointError {
    #[error("provider cache-breakpoint boundary exceeds the host index range")]
    BoundaryOutOfRange,
    #[error("cache breakpoint boundary {boundary} does not end prefix of length {prefix_len}")]
    BoundaryDoesNotEndPrefix { boundary: usize, prefix_len: usize },
    #[error("fork prefix does not preserve a complete transcript group: {detail}")]
    IncompleteTranscriptGroup { detail: String },
    #[error("provider-authored cache evidence does not match canonical prefix bytes")]
    AuthoredEvidenceMismatch,
    #[error("fresh target lowering does not match source rendered-prefix evidence")]
    TargetLoweringMismatch,
    #[error("durable prompt history cannot be mapped to the projected provider prefix")]
    RenderedPrefixProjectionUnavailable,
    #[error(transparent)]
    CacheEvidence(#[from] crate::CacheBreakpointEvidenceError),
}

/// Why a durable transcript fork could not inherit provider-authored cache
/// evidence.
///
/// The fork itself may still be valid and durable. This typed result prevents
/// callers from interpreting a byte-identical transcript prefix as proof that
/// a provider actually authored a cache breakpoint there. It says nothing
/// about whether the child's first request will hit the provider cache: see
/// [`ForkCacheInheritance`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ForkCacheInheritanceUnavailableReason {
    /// No provider-authored breakpoint exists at the selected boundary.
    NoAuthoredBreakpointAtBoundary,
    /// A breakpoint exists at the boundary, but it was authored for a
    /// provider/model other than the session identity the child will resume.
    ProviderModelMismatch,
    /// The caller could not prove the exact provider/model the child will
    /// materialize before the durable fork commit.
    TargetIdentityUnresolved,
    /// No sealed provider-authored lowering witness exists for the child
    /// request that will actually be materialized.
    TargetLoweringUnavailable,
    /// Durable history contains superseded keyed prompt rows and current
    /// provider evidence carries no raw-to-projected boundary map.
    RenderedPrefixProjectionUnavailable,
    /// Stored provider evidence did not match the canonical prefix and was
    /// rejected rather than copied to the child.
    AuthoredEvidenceInvalid,
}

/// Provider cache inheritance disposition for a durable fork.
///
/// This is evidence continuity for accounting, not a request-time lever.
/// `Available` means the child carries the source's revalidated
/// provider-authored breakpoint at the fork boundary, so cache-discard
/// observability on the child's later turns can attribute against it.
/// `Unavailable` means no such proof was copied. Neither value changes the
/// bytes the child sends: request lowering never reads this evidence, and
/// providers key their caches on the request itself. A child whose first
/// request repeats the source prefix (the ordinary mob fork) can read only an
/// entry the source wrote inside that prefix, regardless of this disposition.
/// For a fork cut at the source's previous turn end, provider lowerings keep
/// an explicit breakpoint at the end of the previous run's output on every
/// request of the source's running turn (see
/// [`crate::prior_run_cache_anchor`]), so the running turn's first request
/// writes that entry even when it started on a cold cache and every later
/// request refreshes it. A fork re-bills the full prefix when that entry's
/// TTL lapsed, the child resolves a different provider or model, the
/// provider route authors no explicit breakpoints (for example an OpenAI
/// model whose catalog row admits only implicit caching), or the prefix is
/// below the provider's minimum cacheable size.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ForkCacheInheritance {
    Available {
        fork_point: ForkPoint,
    },
    Unavailable {
        message_count: usize,
        reason: ForkCacheInheritanceUnavailableReason,
    },
}

/// Durable ownership target for a fork that will be resumed as a mob member.
///
/// The persistent session owner applies this identity before committing the
/// child. `cache_identity` is deliberately optional: callers that cannot prove
/// the exact provider/model the ordinary resume pipeline will materialize must
/// pass `None`, which makes cache inheritance explicitly unavailable instead
/// of persisting evidence that a later profile override could invalidate.
#[derive(Debug, Clone, PartialEq)]
pub struct DurableSessionForkTarget {
    pub member_binding: crate::MobMemberBinding,
    pub cache_identity: Option<crate::SessionLlmIdentity>,
    /// How the durable fork owner treats a source session whose runtime is
    /// currently running a turn.
    pub source_admission: DurableForkSourceAdmission,
    /// The fork instruction policy this fork applies, already resolved for
    /// the path's activation window ([`crate::ForkInstructionPolicy::effective`]).
    pub inherited_instructions: crate::ForkInstructionPolicy,
    /// The host's fork instruction policy as declared, before that
    /// resolution. The skills the copied rows loaded follow it: a child
    /// runs without activating them, so a fork without an activation
    /// window strips them under the default instead of refusing.
    pub declared_instructions: crate::ForkInstructionPolicy,
}

/// How a member rewind fork reads its source session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberRewindSource {
    /// The member's current session. An archived session is refused, as
    /// every durable fork refuses one.
    Current,
    /// An earlier session of the member's rewind lineage, which its mob
    /// archived when the member moved on. The mob proves the lineage before
    /// it asks; the session owner checks that the session is bound to the
    /// member the request names, reads it without writing to it, and takes
    /// an archived session.
    ArchivedLineage,
}

/// One member rewind fork: a durable fork of a mob member's own session at
/// `message_count`, into a child session id its owner reserved first, born
/// bound to the same member.
///
/// The fork inherits: its instruction policy is
/// [`crate::ForkInstructionPolicy::ReactivateInherited`], the child keeps
/// the source's effective tool access policy, and the source must be
/// quiescent. None of the three is the caller's to choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberRewindForkRequest {
    /// The session to fork.
    pub source_session_id: SessionId,
    /// The complete message boundary the child's prefix ends at.
    pub message_count: usize,
    /// The child session id, reserved by the caller before the fork.
    pub planned_child_session_id: SessionId,
    /// The member the source is bound to and the child is born bound to.
    pub member_binding: crate::MobMemberBinding,
    /// How the source is read.
    pub source: MemberRewindSource,
}

/// What a member rewind fork child must show: the prefix it was cut at and
/// the execution references it inherits. References only: no transcript
/// text, no blob content and no credential material.
///
/// `prefix_digest` is taken over the prefix as the child commits it, after
/// the fork's blob preflight has normalized its images, so it equals the
/// committed child's [`crate::Session::transcript_prefix_digest`] at
/// `prefix_message_count`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberRewindForkEvidence {
    /// Number of source messages the child's prefix holds.
    pub prefix_message_count: usize,
    /// Content digest of that prefix, normalized as the child commits it.
    pub prefix_digest: String,
    /// The effective tool access policy the child inherits.
    pub tool_access_policy: Option<crate::ops::ToolAccessPolicy>,
    /// The auth binding reference the child inherits.
    pub auth_binding: Option<crate::AuthBindingRef>,
    /// The realm the child inherits.
    pub realm_id: Option<crate::RealmId>,
}

/// What a planned member rewind fork child shows, read from its committed
/// session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberRewindChildObservation {
    /// The session that was observed. A verification of the observation
    /// proves something about this session and about no other.
    pub session_id: SessionId,
    /// The child's own evidence.
    pub evidence: MemberRewindForkEvidence,
    /// The member the child is bound to, if any.
    pub member_binding: Option<crate::MobMemberBinding>,
    /// Whether the child is archived.
    pub archived: bool,
}

/// One field of a member rewind fork child's evidence, in the order a
/// verification compares them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MemberRewindEvidenceField {
    PrefixMessageCount,
    PrefixDigest,
    ToolAccessPolicy,
    AuthBinding,
    RealmId,
    MemberBinding,
}

impl MemberRewindEvidenceField {
    /// Stable name of the field, for logs and typed causes.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrefixMessageCount => "prefix_message_count",
            Self::PrefixDigest => "prefix_digest",
            Self::ToolAccessPolicy => "tool_access_policy",
            Self::AuthBinding => "auth_binding",
            Self::RealmId => "realm_id",
            Self::MemberBinding => "member_binding",
        }
    }
}

impl std::fmt::Display for MemberRewindEvidenceField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A planned member rewind fork child that is not the child its record
/// describes: the first evidence field that differs. It names the field
/// only, never either value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the planned member rewind child differs from its record in {field}")]
pub struct MemberRewindChildConflict {
    /// The first field that differs.
    pub field: MemberRewindEvidenceField,
}

impl MemberRewindForkEvidence {
    /// Prove that an observed child is the child this evidence describes,
    /// bound to `member`.
    ///
    /// Every field is compared, the prefix digest and the member binding
    /// included, in the order of [`MemberRewindEvidenceField`]; the first
    /// that differs is named. Whether the child is archived is not part of
    /// the evidence: the caller decides what an archived child means.
    pub fn verify_child(
        &self,
        member: &crate::MobMemberBinding,
        observed: &MemberRewindChildObservation,
    ) -> Result<(), MemberRewindChildConflict> {
        let conflict = |field| Err(MemberRewindChildConflict { field });
        let child = &observed.evidence;
        if child.prefix_message_count != self.prefix_message_count {
            return conflict(MemberRewindEvidenceField::PrefixMessageCount);
        }
        if child.prefix_digest != self.prefix_digest {
            return conflict(MemberRewindEvidenceField::PrefixDigest);
        }
        if child.tool_access_policy != self.tool_access_policy {
            return conflict(MemberRewindEvidenceField::ToolAccessPolicy);
        }
        if child.auth_binding != self.auth_binding {
            return conflict(MemberRewindEvidenceField::AuthBinding);
        }
        if child.realm_id != self.realm_id {
            return conflict(MemberRewindEvidenceField::RealmId);
        }
        if observed.member_binding.as_ref() != Some(member) {
            return conflict(MemberRewindEvidenceField::MemberBinding);
        }
        Ok(())
    }
}

/// What source resolution reads of one session of a member's rewind
/// lineage: its length, and the digest of its first messages when it holds
/// that many.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberRewindLineageRead {
    /// Number of messages the session holds.
    pub message_count: usize,
    /// Content digest of the session's first `prefix_message_count`
    /// messages as the read asked for them; `None` when the session holds
    /// fewer.
    pub prefix_digest: Option<String>,
}

/// Outcome of a durable fork that first waited, bounded, for the source
/// session's turn-finalization boundary.
///
/// `Forked` means the boundary was won and the branch was cut while it was
/// still held, so no queued runtime lap could slip in between the wait and
/// the fork. `SourceBusy` means the source was still mid-turn when the bound
/// elapsed; nothing was forked.
#[derive(Debug, Clone)]
pub enum DurableForkAtTurnBoundary {
    Forked(SessionForkResult),
    SourceBusy { waited: std::time::Duration },
}

/// Outcome of a live delegation's canonical final-transcript commit that
/// first waited, bounded, for the source session's turn-finalization
/// boundary.
///
/// `Committed` carries the sealed commit evidence: the boundary was won and
/// the transcript was persisted under it. `SourceBusy` means the source was
/// still mid-turn when the bound elapsed; nothing was committed and the
/// caller may retry the exact same commit later.
#[derive(Debug, Clone)]
pub enum LiveFinalTranscriptCommitAtTurnBoundary {
    Committed(crate::FinalLiveUserTranscriptCommitEvidence),
    SourceBusy { waited: std::time::Duration },
}

/// Runtime-state admission the durable fork owner applies to the source
/// session before it observes the transcript to branch.
///
/// A durable fork never mutates the source. What the owner protects is the
/// meaning of "the source's current committed end" while the child is being
/// observed and committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DurableForkSourceAdmission {
    /// Refuse a source that is running a turn with `SessionError::Busy`.
    ///
    /// This is the external-caller contract: an RPC or console fork of a
    /// member whose turn is in flight is refused rather than observing a
    /// transcript that the running turn is about to extend.
    ///
    /// The refusal answers; it never queues behind the source's work. The
    /// owner waits only a short bound for the source's turn-finalization
    /// boundary and recovery gate (non-turn holders such as the tail of a
    /// finished lap) and refuses when they stay held. A committed end that is
    /// still a pending input boundary (a user input or tool results the
    /// source has not answered) is refused too when the fork would take that
    /// end, because the child would inherit an unanswered input as its last
    /// message.
    #[default]
    Quiescent,
    /// The request originates from the source session's own active turn, for
    /// example the `fork_off` tool call the source's agent is executing.
    ///
    /// The owner takes no lock and does not refuse the active admission: the
    /// caller's turn already holds the turn-finalization and recovery
    /// boundaries and cannot finalize while one of its tool calls is
    /// executing, so the committed transcript is stable for the duration of
    /// the fork. The owner also never writes to the source from this path
    /// (no replayed-projection persist, no audit receipt repair; a missing
    /// receipt fails the fork closed). The branch is cut at the source's last
    /// committed snapshot: ordinarily the previous turn end, so the running
    /// turn's own input and in-flight output are not part of the child and
    /// the caller carries the task in the child's first message instead. A
    /// compaction checkpoint inside the running turn can advance that
    /// snapshot to a later complete round boundary, in which case the child
    /// carries those committed rows too. An explicit `message_count` keeps
    /// its ordinary meaning and is still refused when it splits a tool-use
    /// group.
    CallerTurn,
    /// The fork takes no message of the source: only `message_count =
    /// Some(0)` is admitted, and any other count is refused with
    /// `SessionError::Unsupported` before anything is read. The child starts
    /// with an empty transcript and the build of the source's last committed
    /// snapshot.
    ///
    /// The owner takes no lock and refuses no running source: an empty
    /// prefix observes none of the transcript a running turn is about to
    /// extend, so it neither waits for that turn nor queues behind it. The
    /// committed snapshot is read whole, through a running turn's provisional
    /// tail when one stands, and the owner never writes the source from this
    /// path (no replayed-projection persist, no audit receipt repair; a
    /// missing receipt fails the fork closed), as for
    /// [`Self::CallerTurn`].
    EmptyPrefix,
}

/// Result of creating an edited transcript branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionForkResult {
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub source_session_id: SessionId,
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub session_id: SessionId,
    pub message_count: usize,
    /// Exact cache-breakpoint evidence disposition for the selected prefix.
    /// Accounting continuity only; it does not predict or change whether the
    /// child's first request hits the provider cache (see
    /// [`ForkCacheInheritance`]).
    pub cache_inheritance: ForkCacheInheritance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ref: Option<String>,
    /// Instruction re-activation rows the fork appended to the child after
    /// the copied prefix ([`crate::ForkInstructionPolicy::ReactivateInherited`]).
    /// `message_count` counts them; [`Self::prefix_message_count`] does not.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reactivated_instruction_count: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

impl SessionForkResult {
    /// Messages the child copied from its source: the fork prefix, without
    /// the instruction re-activation rows the fork appended after it.
    #[must_use]
    pub fn prefix_message_count(&self) -> usize {
        self.message_count
            .saturating_sub(self.reactivated_instruction_count)
    }
}

/// Request to rewrite the current transcript head without changing SessionId.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionTranscriptRewriteRequest {
    pub selection: TranscriptRewriteSelection,
    #[cfg_attr(feature = "schema", schemars(with = "Vec<serde_json::Value>"))]
    pub replacement: Vec<Message>,
    pub reason: TranscriptRewriteReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_parent_revision: Option<String>,
    #[serde(default)]
    pub running_behavior: TranscriptEditRunningBehavior,
}

/// Request to restore the current transcript head to a retained revision body.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionTranscriptRestoreRevisionRequest {
    pub revision: String,
    pub reason: TranscriptRewriteReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_parent_revision: Option<String>,
    #[serde(default)]
    pub running_behavior: TranscriptEditRunningBehavior,
}

/// Result of committing a same-session transcript rewrite.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionTranscriptRewriteResult {
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub session_id: SessionId,
    pub parent_revision: String,
    pub revision: String,
    pub message_count: usize,
    pub commit: TranscriptRewriteCommit,
}

/// Request to remove named ordinary System rows from a session in one
/// audited rewrite ([`SessionServiceTranscriptEditExt::prune_system_rows`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SystemRowPruneRequest {
    /// The ordinary System rows to remove, each named by its index and the
    /// digest of its content as a history read showed it.
    #[serde(default)]
    pub remove: Vec<crate::session::SystemRowRef>,
    /// Also retire, in the same commit, the body of every instruction
    /// activation row that a later activation row of its key superseded, as
    /// a compaction does.
    #[serde(default)]
    pub retire_superseded_activation_bodies: bool,
    /// Refuse the prune unless the transcript head is still this revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_parent_revision: Option<String>,
    /// Audit note recorded on the commit's reason (kind
    /// [`crate::session::SYSTEM_ROW_PRUNE_REASON_KIND`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Audit actor recorded on the commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
}

/// Result of a system-row prune.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SystemRowPruneResult {
    /// One rewrite commit removed the named rows and retired the bodies.
    Pruned {
        #[cfg_attr(feature = "schema", schemars(with = "String"))]
        session_id: SessionId,
        parent_revision: String,
        revision: String,
        message_count: usize,
        removed_rows: usize,
        retired_bodies: usize,
        commit: TranscriptRewriteCommit,
    },
    /// The request named no row and there was no body to retire: nothing
    /// was written.
    NothingToPrune {
        #[cfg_attr(feature = "schema", schemars(with = "String"))]
        session_id: SessionId,
        revision: String,
        message_count: usize,
    },
}

impl TranscriptEditError {
    /// Convert a typed edit validation failure into a surface-friendly session
    /// error without widening the `SessionService` error enum. A system-row
    /// prune's refusal keeps its row index and typed cause in the error's
    /// structured data ([`SessionError::system_row_prune_refusal`]).
    pub fn into_session_error(self) -> SessionError {
        match self {
            Self::SystemRowPruneRefused { index, cause } => {
                SessionError::system_row_prune_refused(index, cause)
            }
            other => SessionError::Agent(crate::error::AgentError::ConfigError(other.to_string())),
        }
    }
}

/// Canonical session lifecycle abstraction.
///
/// All surfaces delegate to this trait. Implementations control persistence,
/// compaction, and event logging behavior.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionService: Send + Sync {
    /// Execute a host UI request through this session's native owner. The
    /// process-only ingress receipt is authenticated independently of old runs.
    async fn tool_application(
        self: Arc<Self>,
        _control: Arc<crate::ToolApplicationControlRequest>,
    ) -> Result<serde_json::Value, SessionError> {
        Err(SessionError::Unsupported(
            "tool applications are unavailable".into(),
        ))
    }

    /// Observe host-only tool result data from the current native actor, or
    /// committed replay when no run is active. This process-only display
    /// projection is not a transcript commit or authority to execute tools.
    async fn read_tool_application_observations(
        &self,
        _id: &SessionId,
    ) -> Result<Vec<crate::ToolApplicationObservation>, SessionError> {
        Err(SessionError::Unsupported(
            "tool application observations are unavailable".into(),
        ))
    }

    /// The session's no-action record: the id and the declared reason of a
    /// run that ended by declaring no action
    /// ([`crate::Session::no_action_record`]), read from the session this
    /// service holds. The record always names its run: a caller compares
    /// [`crate::no_action::NoActionRecord::run_id`] with the run it asks
    /// about ([`crate::no_action::NoActionRecord::for_run`]). `Ok(None)`
    /// when nothing is on record: no run declared, something was saved
    /// after the declared run, a later run is known to the service, or the
    /// stored member is not consistent with the session.
    ///
    /// What a service knows of a later run: a service that reads a stored
    /// document knows a later run once that run has stored anything, a
    /// round's commit included, or once the service itself hosts it. A later
    /// run that stored nothing and that the answering service does not host
    /// (its process ended, it failed in a way that discards its session, or
    /// another process hosts it and it has not committed yet) is not known
    /// to the read, which then still answers the EARLIER run's record,
    /// under the earlier run's id. A service that answers from the live
    /// session's own task waits for a running turn to end.
    ///
    /// A run's result and its terminal events carry nothing of a
    /// declaration; this read is the way to ask. The default answers that
    /// the read is unavailable.
    async fn read_no_action_record(
        &self,
        _id: &SessionId,
    ) -> Result<Option<crate::no_action::NoActionRecord>, SessionError> {
        Err(SessionError::Unsupported(
            "the no-action record read is unavailable".into(),
        ))
    }

    /// Create a new session and run the first turn.
    async fn create_session(&self, req: CreateSessionRequest) -> Result<RunResult, SessionError>;

    /// Start a new turn on an existing session.
    async fn start_turn(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
    ) -> Result<RunResult, SessionError>;

    /// Reconcile invisible compaction-memory stages from the exact
    /// RuntimeStore atomic outbox. Runtime-backed durable services override
    /// this; unknown services accept only an empty no-work set.
    async fn reconcile_runtime_compaction_projections(
        &self,
        _id: &SessionId,
        intents: Vec<crate::CompactionProjectionIntent>,
    ) -> Result<(), SessionError> {
        if intents.is_empty() {
            Ok(())
        } else {
            Err(SessionError::Unsupported(
                "reconcile_runtime_compaction_projections".to_string(),
            ))
        }
    }

    /// Adopt the runtime's HeadCanonical compaction-outbox finalization (a
    /// store-owned, metadata-only head commit named by `authority`) as the
    /// live actor's metadata baseline. Runtime-backed durable services
    /// override this; others refuse it, typed.
    async fn acknowledge_runtime_compaction_finalization(
        &self,
        _id: &SessionId,
        _authority: &crate::lifecycle::core_executor::CommittedSessionBoundaryAuthority,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "acknowledge_runtime_compaction_finalization".to_string(),
        ))
    }

    /// Abort a live compaction transaction after the runtime boundary was
    /// rejected and its authoritative outbox was observed empty.
    async fn abort_uncommitted_compaction_projections(
        &self,
        _id: &SessionId,
    ) -> Result<(), SessionError> {
        Ok(())
    }

    /// Abort every service projection staged by a run whose atomic runtime
    /// boundary was rejected.
    ///
    /// The compatibility default preserves the former compaction-only
    /// contract. Durable runtime-backed services override this to clear all
    /// pre-commit projections at the same turn-finalization boundary.
    /// Implementations must be cancellation-safe and retry-idempotent: a retry
    /// after partial cleanup must converge without reconstructing or depending
    /// on a live actor that an earlier attempt already discarded.
    async fn abort_rejected_runtime_run_projections(
        &self,
        id: &SessionId,
    ) -> Result<(), SessionError> {
        self.abort_uncommitted_compaction_projections(id).await
    }

    /// Cancel an in-flight turn.
    ///
    /// Returns `NotRunning` if no turn is active.
    async fn interrupt(&self, id: &SessionId) -> Result<(), SessionError>;

    /// Hard-cancel one exact in-flight run.
    ///
    /// `false` is the level-triggered stale-run terminal. Services without an
    /// actor-local exact-run comparison fail closed rather than widening to
    /// [`Self::interrupt`].
    async fn interrupt_run_if_current(
        &self,
        _id: &SessionId,
        _expected_run_id: &RunId,
    ) -> Result<bool, SessionError> {
        Err(SessionError::Unsupported(
            "interrupt_run_if_current".to_string(),
        ))
    }

    /// Cancel an in-flight turn once it reaches the next boundary.
    ///
    /// Returns `NotRunning` if no turn is active. Unsupported by default.
    async fn cancel_after_boundary(&self, _id: &SessionId) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "cancel_after_boundary".to_string(),
        ))
    }

    /// Cancel one exact in-flight run at its next cooperative boundary.
    ///
    /// Runtime-owned boundary handles use this witness-bearing seam so a
    /// delayed callback cannot resolve the SessionId again and cancel a
    /// successor run. Services without an exact-run capability fail closed.
    async fn cancel_after_boundary_for_run(
        &self,
        _id: &SessionId,
        _expected_run_id: &crate::RunId,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "cancel_after_boundary_for_run".to_string(),
        ))
    }

    /// Replace the LLM client on a live session with another client for the
    /// session's current model, without rebuilding the agent. The new client
    /// takes effect on the next turn. A client for another provider or model
    /// is refused with `AgentError::ClientModelChangeRequiresHotSwap`; change
    /// the model with `hot_swap_session_llm_identity`. Returns `Unsupported`
    /// by default; session services that support live agents override this.
    async fn set_session_client(
        &self,
        _id: &SessionId,
        _client: std::sync::Arc<dyn crate::AgentLlmClient>,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported("set_session_client".to_string()))
    }

    /// Atomically replace the live session client and the session's durable
    /// LLM identity.
    ///
    /// This is the canonical seam for materialized-session hot-swap semantics.
    /// Implementations should apply both updates together so future turns and
    /// resume/recovery see the same model/provider/provider_params identity.
    async fn hot_swap_session_llm_identity(
        &self,
        _id: &SessionId,
        _client: std::sync::Arc<dyn crate::AgentLlmClient>,
        _identity: SessionLlmIdentity,
        _request_policy: crate::SessionLlmRequestPolicy,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "hot_swap_session_llm_identity".to_string(),
        ))
    }

    /// Replace the canonical tool visibility state carried by the live session.
    ///
    /// This seam is live-only and must not perform its own durable write. The
    /// caller owns any surrounding transactional persistence and rollback.
    async fn set_session_tool_visibility_state(
        &self,
        _id: &SessionId,
        _state: Option<crate::SessionToolVisibilityState>,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "set_session_tool_visibility_state".to_string(),
        ))
    }

    /// Update the session's canonical mob operator authority context.
    ///
    /// This is the only supported seam for widening or narrowing exact mob
    /// management scope after session creation so recovery and live runtime
    /// state stay aligned.
    async fn update_session_mob_authority_context(
        &self,
        _id: &SessionId,
        _authority_context: Option<MobToolAuthorityContext>,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "update_session_mob_authority_context".to_string(),
        ))
    }

    /// Apply one change to the session's durable per-session MCP attachment
    /// intents (an accepted request, a withdrawal, a sign-out suppression or
    /// a revision-fenced reinstatement), committed through the session's
    /// ordinary durable owner.
    async fn update_session_mcp_attachment_intent(
        &self,
        _id: &SessionId,
        _mutation: crate::mcp_session_intent::McpAttachmentIntentMutation,
    ) -> Result<crate::mcp_session_intent::McpAttachmentIntentRecorded, SessionError> {
        Err(SessionError::Unsupported(
            "update_session_mcp_attachment_intent".to_string(),
        ))
    }

    /// Whether a live in-memory session bridge currently exists for `id`.
    ///
    /// This is intentionally distinct from `list()` / `SessionSummary`:
    /// persisted-only summaries must not count as live, and idle live sessions
    /// must still count as live even when no turn is running.
    async fn has_live_session(&self, _id: &SessionId) -> Result<bool, SessionError> {
        Err(SessionError::Unsupported("has_live_session".to_string()))
    }

    /// Stage an external tool visibility filter on a live session.
    ///
    /// Used to dynamically hide/show tools (e.g., `view_image`) after a
    /// model hot-swap changes capability support. Returns `Unsupported`
    /// by default.
    async fn set_session_tool_filter(
        &self,
        _id: &SessionId,
        _filter: crate::ToolFilter,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "set_session_tool_filter".to_string(),
        ))
    }

    /// Read the current state of a session.
    async fn read(&self, id: &SessionId) -> Result<SessionView, SessionError>;

    /// The mob member a session was built as: the typed
    /// [`crate::MobMemberBinding`] its build stated
    /// ([`SessionBuildOptions::mob_member_binding`]), which a mob runtime
    /// sets for a member's session and which no label, comms name or other
    /// text of a caller sets. `Ok(None)` for a session built as no member.
    ///
    /// This is the read for a caller that must know whose session a session
    /// is. A session's labels do not answer that: the standard mob member
    /// labels are stamped from this binding on a member's build, and on any
    /// other session they are only what its creator wrote.
    ///
    /// Answered for a session this service holds, live or stored, and
    /// `NotFound` for any other. A stored session answers the binding its
    /// metadata records. A live one answers that binding too, and where its
    /// builder recorded none on the session, the binding its build stated:
    /// a session service of a host's own answers the same way, so that a
    /// member's session is not answered as built as no member because its
    /// builder records nothing. The default answers that the read is
    /// unavailable, so a wrapper that does not forward it fails where the
    /// answer is needed and never answers that a member's session was built
    /// as no member.
    async fn read_mob_member_binding(
        &self,
        _id: &SessionId,
    ) -> Result<Option<crate::MobMemberBinding>, SessionError> {
        Err(SessionError::Unsupported(
            "read_mob_member_binding".to_string(),
        ))
    }

    /// List sessions matching the query.
    async fn list(&self, query: SessionQuery) -> Result<Vec<SessionSummary>, SessionError>;

    /// Archive (remove) a session.
    async fn archive(&self, id: &SessionId) -> Result<(), SessionError>;

    /// Subscribe to session-wide events regardless of triggering interaction.
    ///
    /// Services that do not support this capability return `StreamError::NotFound`.
    async fn subscribe_session_events(&self, id: &SessionId) -> Result<EventStream, StreamError> {
        Err(StreamError::NotFound(format!("session {id}")))
    }

    /// Subscribe to session-wide events starting at a typed cursor.
    ///
    /// [`crate::comms::SessionEventCursor::Live`] is identical to
    /// [`Self::subscribe_session_events`]. Replaying cursors need a service
    /// that retains the session's events; the default refuses them with
    /// [`StreamError::CursorRejected`] carrying
    /// [`crate::comms::SessionEventCursorRejection::ReplayUnsupported`], so a
    /// wrapper that forgets to forward this method fails loudly instead of
    /// silently degrading to live-only delivery.
    async fn subscribe_session_events_from(
        &self,
        id: &SessionId,
        cursor: crate::comms::SessionEventCursor,
    ) -> Result<crate::comms::SessionEventSubscription, StreamError> {
        match cursor {
            crate::comms::SessionEventCursor::Live => {
                Ok(crate::comms::SessionEventSubscription::new(
                    None,
                    self.subscribe_session_events(id).await?,
                ))
            }
            cursor => Err(StreamError::CursorRejected {
                cursor,
                reason: crate::comms::SessionEventCursorRejection::ReplayUnsupported,
            }),
        }
    }

    /// Record a typed live-adapter terminal error against a session.
    ///
    /// A live (realtime) channel can terminalize for reasons that are not
    /// themselves Meerkat run outcomes (connection lost, provider error, auth
    /// failure, local config rejection). The live projection surface must route
    /// the typed [`crate::live_adapter::LiveAdapterErrorCode`] cause here instead of laundering it
    /// into a warning log and an `Ok(())` — the fault is then observable on the
    /// session's owned event stream rather than only in tracing.
    ///
    /// Returns `Unsupported` by default; runtime-backed services that own a
    /// live session event stream override this. Non-runtime impls inherit the
    /// graceful default.
    async fn record_live_terminal_error(
        &self,
        _id: &SessionId,
        _cause: crate::live_adapter::LiveAdapterErrorCode,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "record_live_terminal_error".to_string(),
        ))
    }

    /// Record a live transport output-audio delivery degradation against a
    /// session.
    ///
    /// K16: when a live transport drops queued output-audio packets (e.g.
    /// WebRTC RTP pacing-queue backpressure), the dropped-delivery fact must
    /// be observable on the session's owned event stream — not a
    /// transport-local counter with no live reader. `dropped` carries the
    /// cumulative drop count for the channel.
    ///
    /// Returns `Unsupported` by default; runtime-backed services that own a
    /// live session event stream override this.
    async fn record_live_output_audio_degraded(
        &self,
        _id: &SessionId,
        _dropped: u64,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(
            "record_live_output_audio_degraded".to_string(),
        ))
    }
}

/// Optional comms/control-plane extension for `SessionService`.
///
/// Base lifecycle operations stay on `SessionService`; advanced surfaces
/// (RPC/REST/mob orchestration) can use this trait when they need direct
/// access to comms runtime and injector handles.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionServiceCommsExt: SessionService {
    /// Get the comms runtime for a session, if available.
    async fn comms_runtime(
        &self,
        _session_id: &SessionId,
    ) -> Option<Arc<dyn crate::agent::CommsRuntime>> {
        None
    }

    async fn send_comms(
        &self,
        session_id: &SessionId,
        command: crate::CommsCommand,
    ) -> Option<Result<crate::SendReceipt, crate::SendError>> {
        let runtime = self.comms_runtime(session_id).await?;
        Some(runtime.send(command).await)
    }

    /// Get the event injector for a session, if available.
    async fn event_injector(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn crate::EventInjector>> {
        self.comms_runtime(session_id)
            .await
            .and_then(|runtime| runtime.event_injector())
    }

    /// Internal runtime seam for interaction-scoped injection.
    #[doc(hidden)]
    async fn interaction_event_injector(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn crate::event_injector::SubscribableInjector>> {
        self.comms_runtime(session_id)
            .await
            .and_then(|runtime| runtime.interaction_event_injector())
    }
}

/// Optional control-plane extension for `SessionService`.
///
/// Keeps the base lifecycle contract minimal while exposing first-class
/// session mutation operations shared across external surfaces.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionServiceControlExt: SessionService {
    /// Append one ordinary durable ordered System message to a session.
    ///
    /// The request is idempotent per `(session_id, idempotency_key)`. The
    /// rendered content is never trimmed, wrapped, coalesced, or interpreted
    /// as singleton thread configuration.
    async fn append_system_context(
        &self,
        id: &SessionId,
        req: AppendSystemContextRequest,
    ) -> Result<AppendSystemContextResult, SessionControlError>;

    /// Full native-owner control admission, including persisted observations
    /// for preparation refusal. A process receipt never bypasses the installed
    /// mandate, source or destination policy owner.
    async fn append_authenticated_system_context(
        &self,
        control: Arc<SystemContextControlRequest>,
    ) -> Result<AppendSystemContextResult, SessionControlError> {
        let _ = control;
        Err(crate::OperationAuthorizationError::Unavailable.into())
    }

    /// Append the exact process-only request prepared by this service's
    /// canonical native owner. Unsupported compositions cannot downgrade it
    /// to an unauthenticated append.
    async fn append_authorized_system_context(
        &self,
        prepared: PreparedSystemContextAppend,
    ) -> Result<AppendSystemContextResult, SessionControlError> {
        let _ = prepared;
        Err(crate::OperationAuthorizationError::Unavailable.into())
    }

    /// Stage callback tool results for application on the next turn seam.
    ///
    /// Implementations must persist the staged results durably before a live
    /// session can observe them so a failed call never leaves hidden pending
    /// transcript mutations behind.
    async fn stage_tool_results(
        &self,
        id: &SessionId,
        req: StageToolResultsRequest,
    ) -> Result<StageToolResultsResult, SessionError> {
        let _ = (id, req);
        Err(SessionError::Unsupported("stage_tool_results".to_string()))
    }
}

/// Optional history-read extension for `SessionService`.
///
/// Keeps the base lifecycle contract lightweight while allowing surfaces to
/// fetch full transcript contents when they explicitly opt in.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionServiceHistoryExt: SessionService {
    /// Read durable instruction activation records from authoritative session history.
    ///
    /// This persistence-only seam does not infer current runtime publication,
    /// recovery, or provider compatibility.
    async fn read_instruction_activation_records(
        &self,
        id: &SessionId,
        query: crate::InstructionActivationReadQuery,
    ) -> Result<crate::InstructionActivationReadPage, SessionError> {
        let _ = (id, query);
        Err(SessionError::Unsupported(
            "read_instruction_activation_records".to_string(),
        ))
    }

    /// Read the committed transcript for a session.
    ///
    /// Implementations may return `PersistenceDisabled` if they cannot provide
    /// authoritative history for the requested lifecycle state.
    async fn read_history(
        &self,
        id: &SessionId,
        query: SessionHistoryQuery,
    ) -> Result<SessionHistoryPage, SessionError>;

    /// Read a retained immutable transcript revision body.
    async fn read_transcript_revision(
        &self,
        id: &SessionId,
        query: SessionTranscriptRevisionQuery,
    ) -> Result<SessionTranscriptRevisionPage, SessionError> {
        let _ = (id, query);
        Err(SessionError::Unsupported(
            "read_transcript_revision".to_string(),
        ))
    }

    /// List retained transcript revision commits (oldest first) together with
    /// the current head revision.
    async fn list_transcript_revisions(
        &self,
        id: &SessionId,
        query: SessionTranscriptRevisionListQuery,
    ) -> Result<SessionTranscriptRevisionList, SessionError> {
        let _ = (id, query);
        Err(SessionError::Unsupported(
            "list_transcript_revisions".to_string(),
        ))
    }
}

/// Optional typed transcript fork/edit extension for `SessionService`.
///
/// Implementations must route transcript surgery through typed semantic edit
/// paths. Fork operations create new `SessionId`s; rewrite operations keep the
/// `SessionId` stable while advancing the session transcript head.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionServiceTranscriptEditExt: SessionService {
    /// Fork a session at a message index.
    async fn fork_session_at(
        &self,
        id: &SessionId,
        req: SessionForkAtRequest,
    ) -> Result<SessionForkResult, SessionError> {
        let _ = (id, req);
        Err(SessionError::Unsupported("fork_session_at".to_string()))
    }

    /// Fork a session and apply a typed transcript replacement.
    async fn fork_session_replace(
        &self,
        id: &SessionId,
        req: SessionForkReplaceRequest,
    ) -> Result<SessionForkResult, SessionError> {
        let _ = (id, req);
        Err(SessionError::Unsupported(
            "fork_session_replace".to_string(),
        ))
    }

    /// Commit a typed same-session transcript rewrite.
    async fn rewrite_session_transcript(
        &self,
        id: &SessionId,
        req: SessionTranscriptRewriteRequest,
    ) -> Result<SessionTranscriptRewriteResult, SessionError> {
        let _ = (id, req);
        Err(SessionError::Unsupported(
            "rewrite_session_transcript".to_string(),
        ))
    }

    /// Explicitly replace one durable keyed system-prompt slot.
    ///
    /// Only this host-invoked operation may mint a prompt version. Session
    /// boot, resume, materialization, and compaction are consumers of the
    /// resulting version history and never call this seam.
    async fn update_system_prompt(
        &self,
        id: &SessionId,
        req: crate::SystemPromptUpdateRequest,
    ) -> Result<crate::SystemPromptUpdateResult, SessionError> {
        let _ = (id, req);
        Err(SessionError::Unsupported(
            "update_system_prompt".to_string(),
        ))
    }

    /// Restore the current transcript head to a retained immutable revision.
    async fn restore_session_transcript_revision(
        &self,
        id: &SessionId,
        req: SessionTranscriptRestoreRevisionRequest,
    ) -> Result<SessionTranscriptRewriteResult, SessionError> {
        let _ = (id, req);
        Err(SessionError::Unsupported(
            "restore_session_transcript_revision".to_string(),
        ))
    }

    /// Remove named ordinary System rows from an idle session in one audited
    /// rewrite, without waking it or calling a model, and, with
    /// `retire_superseded_activation_bodies`, retire every superseded
    /// instruction activation body in the same commit.
    ///
    /// The host names each row as a history read showed it (index and
    /// content digest); Core never picks rows. A session with a running turn
    /// is [`SessionError::Busy`]. A named row the prune refuses (not an
    /// ordinary System row, a stale digest, an index out of range, a row an
    /// operator-instruction entry follows in its group of System rows)
    /// refuses the whole prune with its typed cause
    /// ([`SessionError::system_row_prune_refusal`]), and nothing is written.
    /// A stale `expected_parent_revision` writes nothing either; the
    /// persistent service answers it with both revisions
    /// ([`SessionError::transcript_revision_conflict_revisions`]).
    async fn prune_system_rows(
        &self,
        id: &SessionId,
        req: SystemRowPruneRequest,
    ) -> Result<SystemRowPruneResult, SessionError> {
        let _ = (id, req);
        Err(SessionError::Unsupported("prune_system_rows".to_string()))
    }
}

/// Extension trait for `Arc<dyn SessionService>` to allow calling methods directly.
impl dyn SessionService {
    /// Wrap self in an Arc.
    pub fn into_arc(self: Box<Self>) -> Arc<dyn SessionService> {
        Arc::from(self)
    }
}

#[cfg(test)]
#[allow(
    clippy::unimplemented,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]
mod tests {
    use super::*;

    fn refused_account_model() -> SessionAccountModelRefusal {
        SessionAccountModelRefusal::new(SessionAccountModelRefusalReason::NotOffered, "asked-model")
            .with_provider(Provider::OpenAI)
            .with_available(vec![
                "offered-model-one".to_string(),
                "offered-model-two".to_string(),
            ])
            .with_binding(
                crate::RealmId::parse("global").unwrap(),
                crate::BindingId::parse("copilot_openai").unwrap(),
            )
    }

    /// The session error of a model the account does not serve carries the
    /// typed kind, `retryable` false and the refusal; it stays a build
    /// failure of the model identity, and its text is the one it was given.
    #[test]
    fn an_account_model_refusal_carries_its_kind_and_its_typed_statement() {
        let refusal = refused_account_model();
        let error = SessionError::account_model_refused(
            refusal.clone(),
            "account model refused: it offers: offered-model-one, offered-model-two",
        );
        assert_eq!(
            error.structured_data(),
            Some(serde_json::json!({
                "kind": "account_model_refused",
                "retryable": false,
                "account_model_refusal": {
                    "reason": "not_offered",
                    "provider": "openai",
                    "model": "asked-model",
                    "available": ["offered-model-one", "offered-model-two"],
                    "realm_id": "global",
                    "binding_id": "copilot_openai",
                },
                "agent_build_failure_cause": "LlmIdentityUnresolvable",
            }))
        );
        assert!(error.is_account_model_refused());
        assert!(error.is_build_llm_identity_unresolvable());
        assert_eq!(error.account_model_refusal_data(), Some(refusal));
        assert_eq!(
            error.to_string(),
            "account model refused: it offers: offered-model-one, offered-model-two"
        );
        assert_eq!(error.provider_auth_failure_data(), None);
    }

    /// Each reason has one wire word, the word its serialized form holds,
    /// and a refusal that names nothing optional serializes none of it.
    #[test]
    fn an_account_model_refusal_reason_has_one_wire_word() {
        use SessionAccountModelRefusalReason as Reason;
        for (reason, word) in [
            (Reason::NotOffered, "not_offered"),
            (Reason::PolicyNotEnabled, "policy_not_enabled"),
            (Reason::NoEndpoints, "no_endpoints"),
            (Reason::UnsupportedEndpoints, "unsupported_endpoints"),
        ] {
            assert_eq!(reason.as_str(), word);
            assert_eq!(
                serde_json::to_value(SessionAccountModelRefusal::new(reason, "m")).unwrap(),
                serde_json::json!({"reason": word, "model": "m"})
            );
        }
        assert_eq!(
            serde_json::to_value(
                SessionAccountModelRefusal::new(Reason::PolicyNotEnabled, "m")
                    .with_policy_state("disabled")
            )
            .unwrap(),
            serde_json::json!({
                "reason": "policy_not_enabled",
                "model": "m",
                "policy_state": "disabled",
            })
        );
    }

    /// Only the typed kind makes a session error an account model refusal:
    /// another build failure is none, and data with the kind but a reason
    /// this build does not know is read as no typed refusal.
    #[test]
    fn only_the_typed_kind_is_read_as_an_account_model_refusal() {
        let other = SessionError::build_llm_identity_unresolvable("provider client build failed");
        assert!(!other.is_account_model_refused());
        assert_eq!(other.account_model_refusal_data(), None);

        let newer = SessionError::FailedWithData {
            message: "account model refused".to_string(),
            data: serde_json::json!({
                "kind": "account_model_refused",
                "retryable": false,
                "account_model_refusal": {"reason": "a_later_reason", "model": "m"},
            }),
        };
        assert!(newer.is_account_model_refused());
        assert_eq!(newer.account_model_refusal_data(), None);
    }

    /// A visibility owner holding one fixed projection.
    struct FixedVisibilityOwner(crate::SessionToolVisibilityState);

    impl crate::tool_scope::ToolVisibilityOwner for FixedVisibilityOwner {
        fn visibility_state(
            &self,
        ) -> Result<crate::SessionToolVisibilityState, crate::tool_scope::ToolScopeApplyError>
        {
            Ok(self.0.clone())
        }

        fn replace_visibility_state(
            &self,
            _visibility_state: crate::SessionToolVisibilityState,
        ) -> Result<(), crate::tool_scope::ToolScopeApplyError> {
            Ok(())
        }

        fn stage_persistent_filter(
            &self,
            _filter: crate::tool_scope::ToolFilter,
            _witnesses: BTreeMap<crate::types::ToolName, crate::ToolVisibilityWitness>,
        ) -> Result<crate::tool_scope::ToolScopeRevision, crate::tool_scope::ToolScopeStageError>
        {
            Ok(crate::tool_scope::ToolScopeRevision(0))
        }

        fn stage_requested_deferred_names(
            &self,
            _names: BTreeSet<crate::types::ToolName>,
        ) -> Result<crate::tool_scope::ToolScopeRevision, crate::tool_scope::ToolScopeStageError>
        {
            Ok(crate::tool_scope::ToolScopeRevision(0))
        }

        fn request_deferred_tools(
            &self,
            _authorities: Vec<crate::DeferredToolLoadAuthority>,
        ) -> Result<crate::tool_scope::ToolScopeRevision, crate::tool_scope::ToolScopeStageError>
        {
            Ok(crate::tool_scope::ToolScopeRevision(0))
        }

        fn boundary_applied(
            &self,
        ) -> Result<crate::SessionToolVisibilityState, crate::tool_scope::ToolScopeApplyError>
        {
            Ok(self.0.clone())
        }
    }

    /// A grant opens its subject's gate only: the parent sees the
    /// grant-opened name, but neither its snapshot nor the ceiling it hands
    /// an inheriting child carries it.
    #[test]
    fn inherit_parent_snapshot_excludes_grant_opened_names() {
        let tools: Arc<[Arc<ToolDef>]> = ["read_file", "shell", "shell_jobs"]
            .into_iter()
            .map(|name| {
                Arc::new(ToolDef {
                    audience: Default::default(),
                    name: name.into(),
                    description: format!("test tool {name}"),
                    input_schema: serde_json::json!({ "type": "object" }),
                    provenance: Some(crate::types::ToolProvenance {
                        kind: crate::types::ToolSourceKind::Callback,
                        source_id: "owner-a".into(),
                        artifact: None,
                    }),
                })
            })
            .collect();
        let projection = crate::SessionToolVisibilityState {
            tool_grant_gated_names: ["shell", "shell_jobs"]
                .into_iter()
                .map(crate::types::ToolName::from)
                .collect(),
            tool_grant_open_names: ["shell"]
                .into_iter()
                .map(crate::types::ToolName::from)
                .collect(),
            ..Default::default()
        };
        let owner = crate::tool_scope::generated_test_tool_visibility_owner_from(Arc::new(
            FixedVisibilityOwner(projection),
        ));
        let scope = crate::ToolScope::new_with_visibility_owner(
            tools,
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            owner,
        )
        .expect("tool scope");
        let visible = scope.visible_tool_names().expect("visible names");
        assert!(
            visible.contains("shell"),
            "the grant opened shell for the parent"
        );
        assert!(
            !visible.contains("shell_jobs"),
            "a gated name no grant opened stays hidden"
        );

        let authority = ParentToolCompositionAuthority::new_from_agent_factory_composition(
            None,
            crate::SessionId::new(),
            SessionBuildIntent::Mint,
            None,
        );
        authority.set_tool_scope_from_agent_factory_composition(&scope);
        let snapshot = authority
            .snapshot_visible_tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect::<Vec<_>>();
        assert_eq!(snapshot, ["read_file"]);

        let ceiling = authority
            .authorize_inherited_tool_visibility_with_overlays(None, None)
            .expect("inherited ceiling");
        match ceiling.filter() {
            crate::tool_scope::ToolFilter::Allow(names) => {
                assert!(names.contains("read_file"));
                assert!(
                    !names.contains("shell"),
                    "a child never inherits a grant-opened tool"
                );
            }
            other => panic!("expected an allow ceiling, got {other:?}"),
        }
    }

    /// A visibility owner whose grant opens or closes the gated `deploy`
    /// between two reads of its state.
    struct GrantFlippingOwner {
        reads: std::sync::atomic::AtomicUsize,
        open_on_next_read: std::sync::atomic::AtomicBool,
    }

    impl crate::tool_scope::ToolVisibilityOwner for GrantFlippingOwner {
        fn visibility_state(
            &self,
        ) -> Result<crate::SessionToolVisibilityState, crate::tool_scope::ToolScopeApplyError>
        {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let open = self
                .open_on_next_read
                .fetch_xor(true, std::sync::atomic::Ordering::SeqCst);
            let deploy = BTreeSet::from([crate::types::ToolName::from("deploy")]);
            Ok(crate::SessionToolVisibilityState {
                tool_grant_open_names: if open {
                    deploy.clone()
                } else {
                    BTreeSet::new()
                },
                tool_grant_gated_names: deploy,
                ..Default::default()
            })
        }

        fn replace_visibility_state(
            &self,
            _visibility_state: crate::SessionToolVisibilityState,
        ) -> Result<(), crate::tool_scope::ToolScopeApplyError> {
            Ok(())
        }

        fn stage_persistent_filter(
            &self,
            _filter: crate::tool_scope::ToolFilter,
            _witnesses: BTreeMap<crate::types::ToolName, crate::ToolVisibilityWitness>,
        ) -> Result<crate::tool_scope::ToolScopeRevision, crate::tool_scope::ToolScopeStageError>
        {
            Ok(crate::tool_scope::ToolScopeRevision(0))
        }

        fn stage_requested_deferred_names(
            &self,
            _names: BTreeSet<crate::types::ToolName>,
        ) -> Result<crate::tool_scope::ToolScopeRevision, crate::tool_scope::ToolScopeStageError>
        {
            Ok(crate::tool_scope::ToolScopeRevision(0))
        }

        fn request_deferred_tools(
            &self,
            _authorities: Vec<crate::DeferredToolLoadAuthority>,
        ) -> Result<crate::tool_scope::ToolScopeRevision, crate::tool_scope::ToolScopeStageError>
        {
            Ok(crate::tool_scope::ToolScopeRevision(0))
        }

        fn boundary_applied(
            &self,
        ) -> Result<crate::SessionToolVisibilityState, crate::tool_scope::ToolScopeApplyError>
        {
            self.visibility_state()
        }
    }

    /// The parent snapshot an inheriting child's ceiling is taken from reads
    /// the visibility state once, so a grant that opens or closes a gated
    /// name between two reads can never leak the name into the snapshot.
    #[test]
    fn parent_snapshot_reads_the_visibility_state_once() {
        let owner = Arc::new(GrantFlippingOwner {
            reads: std::sync::atomic::AtomicUsize::new(0),
            open_on_next_read: std::sync::atomic::AtomicBool::new(true),
        });
        let tools: Arc<[Arc<ToolDef>]> = ["read_file", "deploy"]
            .into_iter()
            .map(|name| {
                Arc::new(ToolDef::new(
                    name,
                    format!("test tool {name}"),
                    serde_json::json!({ "type": "object" }),
                ))
            })
            .collect();
        let visibility_owner: Arc<dyn crate::tool_scope::ToolVisibilityOwner> = owner.clone();
        let scope = crate::ToolScope::new_with_visibility_owner(
            tools,
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            crate::tool_scope::generated_test_tool_visibility_owner_from(visibility_owner),
        )
        .expect("tool scope");
        let authority = ParentToolCompositionAuthority::new_from_agent_factory_composition(
            None,
            crate::SessionId::new(),
            SessionBuildIntent::Mint,
            None,
        );
        authority.set_tool_scope_from_agent_factory_composition(&scope);

        for open_first in [true, false] {
            owner.reads.store(0, std::sync::atomic::Ordering::SeqCst);
            owner
                .open_on_next_read
                .store(open_first, std::sync::atomic::Ordering::SeqCst);
            let snapshot = authority
                .snapshot_visible_tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>();
            assert_eq!(
                snapshot,
                ["read_file"],
                "the gated name stays out of the snapshot (open on the first read: {open_first})"
            );
            assert_eq!(
                owner.reads.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "one read of the visibility state (open on the first read: {open_first})"
            );
        }
    }

    fn settlement_marker() -> crate::ToolDispatchSettlementFailure {
        crate::ToolDispatchSettlementFailure {
            admission_source: crate::ToolDispatchAdmissionSource::ConfiguredGate,
            effect_kind: crate::LiveBridgeEffectKind::ToolDispatch,
            physical_outcome: crate::LiveBridgeEffectOutcome::Unknown,
            failure_kind: crate::ToolDispatchTerminalErrorKind::ExecutionFailed,
        }
    }

    #[test]
    fn session_settlement_companions_preserve_primary_classification_and_source() {
        let id = SessionId::new();
        for error in [
            SessionError::NotFound { id: id.clone() },
            SessionError::Busy { id: id.clone() },
            SessionError::Store(Box::new(std::io::Error::other("store failed"))),
            SessionError::PersistenceDisabled,
            SessionError::RuntimeUnavailable {
                reason: crate::authorization::ControllerReadinessFailure::AuthorityChanged,
            },
            SessionError::DurableEvidenceQuarantined { id },
        ] {
            let expected = (
                error.code(),
                transport::jsonrpc_code(&error),
                transport::http_status(&error),
                transport::cli_exit_code(&error),
                error.to_string(),
                error.durable_resume_hold(),
            );
            let error = error
                .with_settlement_failures(vec![settlement_marker()])
                .with_settlement_failures(vec![settlement_marker()]);
            assert_eq!(
                expected,
                (
                    error.code(),
                    transport::jsonrpc_code(&error),
                    transport::http_status(&error),
                    transport::cli_exit_code(&error),
                    error.to_string(),
                    error.durable_resume_hold()
                )
            );
            assert_eq!(error.settlement_failures().count(), 2);
            assert_eq!(
                error.structured_data().unwrap()["settlement_failures"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            if let SessionError::Store(source) = error.primary_error() {
                assert!(source.downcast_ref::<std::io::Error>().is_some());
            }
        }
    }

    #[test]
    fn session_settlement_companions_retain_typed_control_and_nonobject_data() {
        let error = SessionError::runtime_teardown_in_progress("waiting", "runtime", "stop")
            .with_settlement_failures(vec![settlement_marker()]);
        assert!(error.is_runtime_teardown_in_progress());
        assert_eq!(error.structured_data().unwrap()["code"], "SESSION_BUSY");
        let error = SessionError::runtime_executor_stopped("stopped")
            .with_settlement_failures(vec![settlement_marker()]);
        assert!(error.requests_runtime_executor_stop());
        let error = SessionError::FailedWithData {
            message: "primary".into(),
            data: serde_json::json!([1, 2]),
        }
        .with_settlement_failures(vec![settlement_marker()]);
        assert_eq!(
            error.structured_data().unwrap()["primary_data"],
            serde_json::json!([1, 2])
        );
        let error = SessionError::Agent(crate::AgentError::Cancelled)
            .with_settlement_failures(vec![settlement_marker()]);
        assert!(matches!(error, SessionError::Agent(_)));
        assert_eq!(error.settlement_failures().count(), 1);
        assert!(matches!(
            crate::lifecycle::core_executor::CoreExecutorError::apply_failed_from_session_error(
                error
            ),
            crate::lifecycle::core_executor::CoreExecutorError::Cancelled
        ));
    }

    #[test]
    fn runtime_teardown_in_progress_is_typed_and_retryable() {
        let error = SessionError::runtime_teardown_in_progress(
            "unregister teardown is still in progress",
            "runtime-1",
            "unregister",
        );
        assert!(error.is_runtime_teardown_in_progress());
        let data = error.structured_data().expect("typed data");
        assert_eq!(
            data["kind"],
            SessionError::RUNTIME_TEARDOWN_IN_PROGRESS_KIND
        );
        assert_eq!(data["code"], "SESSION_BUSY");
        assert_eq!(data["retryable"], true);
        assert_eq!(data["authority_retained"], true);
        assert!(
            !SessionError::FailedWithData {
                message: "other".to_string(),
                data: serde_json::json!({"kind": "something_else"}),
            }
            .is_runtime_teardown_in_progress()
        );
    }

    /// A refusal for the session limit is typed: its data names the kind
    /// and both counts, its message is the limit's sentence, and its code is
    /// the one it had as an agent error. The settlement diagnostics it may
    /// carry change neither. Another structured failure is not this
    /// refusal and keeps the structured failures' code.
    #[test]
    fn a_session_limit_refusal_is_typed_and_keeps_its_agent_error_code() {
        let error = SessionError::session_limit_reached(16, 16);
        assert!(error.is_session_limit_reached());
        assert_eq!(
            error.structured_data(),
            Some(serde_json::json!({
                "kind": SessionError::SESSION_LIMIT_REACHED_KIND,
                "active": 16,
                "max_sessions": 16,
            }))
        );
        assert_eq!(error.to_string(), "Max sessions reached (16/16)");
        assert_eq!(error.code(), "AGENT_ERROR");

        let settled = error.with_settlement_failures(vec![settlement_marker()]);
        assert!(settled.is_session_limit_reached());
        assert_eq!(settled.code(), "AGENT_ERROR");

        let other = SessionError::FailedWithData {
            message: "other".to_string(),
            data: serde_json::json!({"kind": "something_else"}),
        };
        assert!(!other.is_session_limit_reached());
        assert_eq!(other.code(), "SESSION_ERROR");
        assert!(
            !SessionError::Agent(crate::error::AgentError::InternalError(
                "Max sessions reached (16/16)".to_string()
            ))
            .is_session_limit_reached(),
            "the refusal is read from its data, never from a message"
        );
    }

    /// Every hold class builds the typed session error that carries it, for
    /// the same session.
    #[test]
    fn a_durable_resume_hold_builds_the_session_error_that_carries_it() {
        let id = SessionId::new();
        for hold in [
            DurableResumeHold::TailHeldForRecovery,
            DurableResumeHold::RecoveryRefused,
            DurableResumeHold::EvidenceQuarantined,
            DurableResumeHold::AuditedEndpointDivergence,
        ] {
            let error = hold.session_error(id.clone());
            assert_eq!(error.durable_resume_hold(), Some(hold));
            assert!(
                error.to_string().contains(&id.to_string()),
                "{hold}: the error names its session"
            );
        }
    }

    /// Held-for-recovery and quarantine are distinct, stable, and never
    /// classify as a service fault. A caller must reach both facts through
    /// the typed surface — `code()`, `durable_resume_hold()`, structured
    /// data — with `Display` text carrying explanation only.
    #[test]
    fn durable_resume_holds_are_typed_distinct_and_content_preserving() {
        let id = SessionId::new();
        let cases = [
            (
                SessionError::DurableTailHeldForRecovery { id: id.clone() },
                DurableResumeHold::TailHeldForRecovery,
                "SESSION_DURABLE_TAIL_HELD_FOR_RECOVERY",
            ),
            (
                SessionError::DurableTailRecoveryRefused { id: id.clone() },
                DurableResumeHold::RecoveryRefused,
                "SESSION_DURABLE_TAIL_RECOVERY_REFUSED",
            ),
            (
                SessionError::DurableEvidenceQuarantined { id: id.clone() },
                DurableResumeHold::EvidenceQuarantined,
                "SESSION_DURABLE_EVIDENCE_QUARANTINED",
            ),
        ];
        for (error, hold, code) in cases {
            assert_eq!(error.code(), code);
            assert_eq!(error.durable_resume_hold(), Some(hold));
            let data = error.structured_data().unwrap();
            assert_eq!(
                SessionError::durable_resume_hold_from_data(&data),
                Some(hold)
            );
            assert_eq!(data["session_error_code"], code);
            assert_eq!(data["session_id"], id.to_string());
            assert_eq!(data["content_retained"], true);
            assert!(
                error.to_string().contains(&id.to_string()),
                "the hold message must name the session it holds"
            );
        }
        let tokens = [
            DurableResumeHold::TailHeldForRecovery.as_str(),
            DurableResumeHold::RecoveryRefused.as_str(),
            DurableResumeHold::EvidenceQuarantined.as_str(),
        ];
        for (i, a) in tokens.iter().enumerate() {
            for b in &tokens[i + 1..] {
                assert_ne!(a, b, "hold wire tokens must stay pairwise distinct");
            }
        }
        assert_eq!(
            SessionError::durable_resume_hold_from_data(&serde_json::json!({})),
            None
        );
    }

    /// A refused scoped tool grant gate reads back off its own wire
    /// projection as the same typed refusal; data of another kind, or a
    /// refusal this binary cannot read, fails closed.
    #[test]
    fn a_refused_grant_gate_reads_back_off_its_structured_data() {
        let refusal = crate::tool_grant::GrantGateRefusal::ToolNotMounted {
            tool: "deploy".to_string(),
        };
        let error = SessionError::Agent(crate::error::AgentError::ToolGrantGateRefused(Box::new(
            refusal.clone(),
        )));
        let data = error.structured_data().unwrap();
        assert_eq!(
            SessionError::tool_grant_gate_refusal_from_data(&data),
            Some(refusal)
        );
        for other in [
            serde_json::json!({}),
            serde_json::json!({
                "kind": SessionError::FORK_INSTRUCTION_REFUSED_KIND,
                "tool_grant_gate_refusal": {"kind": "no_grant_service"},
            }),
            serde_json::json!({"kind": SessionError::TOOL_GRANT_GATE_REFUSED_KIND}),
            serde_json::json!({
                "kind": SessionError::TOOL_GRANT_GATE_REFUSED_KIND,
                "tool_grant_gate_refusal": {"kind": "a_later_refusal"},
            }),
        ] {
            assert_eq!(
                SessionError::tool_grant_gate_refusal_from_data(&other),
                None,
                "{other}"
            );
        }
    }

    /// The `kind` of the wire data an agent error carries in its session
    /// error's projection ([`SessionError::structured_data`]), or `None`.
    ///
    /// The match names every variant, so a new one does not compile until it
    /// is placed here. A variant that carries wire data of its own needs its
    /// arm in `structured_data`, and a decision on every surface that
    /// reports an agent error without its session error: `rkat run` reads
    /// the details of its failure document by variant (`owner_details` in
    /// the CLI's exit status module, with its row
    /// `agent_errors_with_wire_data_have_a_failure_document_decision`).
    fn agent_error_wire_data_kind(error: &crate::error::AgentError) -> Option<&'static str> {
        use crate::error::AgentError;
        match error {
            AgentError::ToolGrantGateRefused(_) => Some(SessionError::TOOL_GRANT_GATE_REFUSED_KIND),
            AgentError::ReasoningEffortRefused(_) => {
                Some(SessionError::REASONING_EFFORT_REFUSED_KIND)
            }
            AgentError::Llm { .. }
            | AgentError::StoreError(..)
            | AgentError::Tool { .. }
            | AgentError::WithSettlementFailures { .. }
            | AgentError::OperationRefused { .. }
            | AgentError::PolicyIndeterminate { .. }
            | AgentError::McpError(..)
            | AgentError::SessionNotFound(..)
            | AgentError::TokenBudgetExceeded { .. }
            | AgentError::TimeBudgetExceeded { .. }
            | AgentError::ToolCallBudgetExceeded { .. }
            | AgentError::MaxTokensReached { .. }
            | AgentError::ContentFiltered { .. }
            | AgentError::MaxTurnsReached { .. }
            | AgentError::Cancelled
            | AgentError::InvalidStateTransition { .. }
            | AgentError::OperationNotFound(..)
            | AgentError::DepthLimitExceeded { .. }
            | AgentError::ConcurrencyLimitExceeded
            | AgentError::ConfigError(..)
            | AgentError::InvalidToolAccess { .. }
            | AgentError::SkillResolutionFailed { .. }
            | AgentError::InternalError(..)
            | AgentError::StickyModelFallbackAuthorityUnknown { .. }
            | AgentError::ModelFallbackResumeHeld { .. }
            | AgentError::SessionDurableProjectionAuthorityUnknown { .. }
            | AgentError::BuildError(..)
            | AgentError::SessionIdentityInUse(..)
            | AgentError::DeclaredToolUnknown(..)
            | AgentError::ToolArtifactRefused(..)
            | AgentError::AuthReauthRequired { .. }
            | AgentError::CallbackPending { .. }
            | AgentError::CallbackBatchPending { .. }
            | AgentError::StructuredOutputValidationFailed { .. }
            | AgentError::InvalidOutputSchema(..)
            | AgentError::HookDenied { .. }
            | AgentError::HookTimeout { .. }
            | AgentError::HookExecutionFailed { .. }
            | AgentError::HookConfigInvalid { .. }
            | AgentError::TerminalFailure { .. }
            | AgentError::EmptyProviderResponse { .. }
            | AgentError::NoPendingBoundary
            | AgentError::ControlAppendBlockedByCallbackBatch
            | AgentError::DurableSnapshotSyncUnsupported
            | AgentError::HookLaunchRefused { .. }
            | AgentError::ClientModelChangeRequiresHotSwap { .. }
            | AgentError::InstructionActivation(..)
            | AgentError::StagedPromptDirectedTurnRefused
            | AgentError::RunSuspended { .. } => None,
        }
    }

    /// The agent errors that carry wire data of their own are the two the
    /// list above names, and the session projection agrees with the list.
    #[test]
    fn the_agent_errors_with_wire_data_are_the_listed_ones() {
        use crate::error::AgentError;
        let refusal: crate::ReasoningEffortRefusal = serde_json::from_value(serde_json::json!({
            "requested": "max", "provider": "anthropic", "model": "test-anthropic-default",
            "route": {"backend": "anthropic_api", "api": "messages"},
            "reason": "unsupported_level",
            "supported": ["low", "medium", "high"], "facts": "catalog",
        }))
        .unwrap();
        let samples = [
            AgentError::ToolGrantGateRefused(Box::new(
                crate::tool_grant::GrantGateRefusal::NoGrantService,
            )),
            AgentError::ReasoningEffortRefused(Box::new(refusal)),
            AgentError::ConfigError("a configuration error".to_string()),
            AgentError::InternalError("an internal error".to_string()),
            AgentError::Cancelled,
        ];
        let mut with_data = 0;
        for sample in samples {
            let listed = agent_error_wire_data_kind(&sample);
            let label = sample.to_string();
            let projected = SessionError::Agent(sample).structured_data();
            let kind = projected
                .as_ref()
                .and_then(|data| data.get("kind"))
                .and_then(serde_json::Value::as_str);
            assert_eq!(kind, listed, "{label}");
            assert_eq!(projected.is_some(), listed.is_some(), "{label}");
            with_data += usize::from(listed.is_some());
        }
        assert_eq!(with_data, 2);
    }

    /// A detail rides beside the released failure: in the typed data by its
    /// name, read back by the detailed readers, and in the message with what
    /// to do. The released failure and its released reader are unchanged by
    /// it. Data that carries a name this build does not know reads as the
    /// same failure without a detail, and so does data written without the
    /// member.
    #[test]
    fn provider_auth_failure_projects_its_detail_by_name() {
        let plain = SessionProviderAuthFailure {
            kind: crate::AuthErrorKind::SourceUnavailable,
            provider: Provider::OpenAI,
            realm_id: Some(crate::RealmId::parse("global").unwrap()),
            binding_id: Some(crate::BindingId::parse("copilot_openai").unwrap()),
        };
        let refused = Some(crate::AuthFailureDetail::TokenExchangeRefused);

        let error = SessionError::provider_auth_failure_with_detail(plain.clone(), refused);
        assert_eq!(
            error.to_string(),
            DetailedProviderAuthFailure::new(plain.clone(), refused).public_message()
        );
        assert!(
            error.to_string().ends_with(
                "provider authentication failed: provider=openai kind=source_unavailable \
                 binding=global/copilot_openai detail=token_exchange_refused. The provider \
                 refused the account's token exchange and named neither a rate limit nor an \
                 action on the account: try again, and if it is refused again, sign in again \
                 or check the account's access."
            ),
            "{error}"
        );
        let data = error.structured_data().unwrap();
        assert_eq!(data["kind"], "source_unavailable");
        assert_eq!(data["detail"], "token_exchange_refused");
        assert_eq!(error.provider_auth_failure_detail(), refused);
        assert_eq!(
            SessionError::detailed_provider_auth_failure_from_data(&data),
            Some(DetailedProviderAuthFailure::new(plain.clone(), refused))
        );
        // The released reader reads the released failure from the same data.
        assert_eq!(
            SessionError::provider_auth_failure_from_data(&data),
            Some(plain.clone())
        );
        assert_eq!(error.provider_auth_failure_data(), Some(plain.clone()));

        // No detail: exactly the released error.
        assert_eq!(
            plain.public_message(),
            "provider authentication failed: provider=openai kind=source_unavailable \
             binding=global/copilot_openai"
        );
        let without = SessionError::provider_auth_failure_with_detail(plain.clone(), None);
        let released = SessionError::provider_auth_failure(plain.clone());
        assert_eq!(without.to_string(), released.to_string());
        assert_eq!(without.structured_data(), released.structured_data());
        let data = released.structured_data().unwrap();
        assert!(data.get("detail").is_none(), "{data}");
        assert_eq!(released.provider_auth_failure_detail(), None);
        assert_eq!(
            SessionError::detailed_provider_auth_failure_from_data(&data),
            Some(DetailedProviderAuthFailure::new(plain.clone(), None))
        );

        // A later build's detail: the typed failure still reads, with its
        // cause, kind, provider and binding as sent and with no detail.
        let mut later = data;
        later["detail"] = serde_json::json!("a_later_detail");
        assert_eq!(later["cause"], "provider_auth");
        let read = SessionError::detailed_provider_auth_failure_from_data(&later)
            .expect("data with a detail this build does not know still reads typed");
        assert_eq!(read, DetailedProviderAuthFailure::new(plain, None));
        assert_eq!(read.failure.kind, crate::AuthErrorKind::SourceUnavailable);
        assert!(
            read.failure.kind.clears_on_its_own(),
            "the kind reads as sent"
        );
        // The name this build could not classify is not carried on: what
        // this build writes for the failure it read has no detail, and the
        // name appears under no other member and not in the message.
        let rewritten =
            SessionError::provider_auth_failure_with_detail(read.failure.clone(), read.detail);
        let rewritten_data = rewritten.structured_data().unwrap();
        assert!(rewritten_data.get("detail").is_none(), "{rewritten_data}");
        assert!(
            !rewritten_data.to_string().contains("a_later_detail"),
            "{rewritten_data}"
        );
        assert!(!read.public_message().contains("a_later_detail"));
        assert_eq!(rewritten_data["cause"], later["cause"]);
        assert_eq!(rewritten_data["kind"], later["kind"]);
        assert_eq!(rewritten_data["provider"], later["provider"]);
        assert_eq!(rewritten_data["realm_id"], later["realm_id"]);
        assert_eq!(rewritten_data["binding_id"], later["binding_id"]);
    }

    #[test]
    fn provider_auth_failure_projects_every_kind_without_secret_fields() {
        let kinds = [
            crate::AuthErrorKind::MissingSecret,
            crate::AuthErrorKind::UnsupportedCombination,
            crate::AuthErrorKind::MissingRequiredMetadata,
            crate::AuthErrorKind::WorkspaceMismatch,
            crate::AuthErrorKind::StaleCredential,
            crate::AuthErrorKind::RefreshRequired,
            crate::AuthErrorKind::LeaseAbsent,
            crate::AuthErrorKind::UserReauthRequired,
            crate::AuthErrorKind::Expired,
            crate::AuthErrorKind::RefreshFailed,
            crate::AuthErrorKind::ResolveRequired,
            crate::AuthErrorKind::InteractiveLoginRequired,
            crate::AuthErrorKind::HostOwnedUnavailable,
            crate::AuthErrorKind::Io,
            crate::AuthErrorKind::Other,
            crate::AuthErrorKind::CredentialAccessDenied,
            crate::AuthErrorKind::CredentialInteractionRequired,
            crate::AuthErrorKind::CredentialAccessPending,
            crate::AuthErrorKind::CredentialStoreUnavailable,
            crate::AuthErrorKind::SourceUnavailable,
        ];
        for kind in kinds {
            let failure = SessionProviderAuthFailure {
                kind,
                provider: Provider::OpenAI,
                realm_id: Some(crate::RealmId::parse("global").unwrap()),
                binding_id: Some(crate::BindingId::parse("openai").unwrap()),
            };
            let error = SessionError::provider_auth_failure(failure.clone());
            assert_eq!(error.provider_auth_failure_data(), Some(failure.clone()));
            let data = error.structured_data().unwrap();
            // The same projection reads back off the plain data a surface
            // carries; data of another cause fails closed.
            assert_eq!(
                SessionError::provider_auth_failure_from_data(&data),
                Some(failure)
            );
            let mut another_cause = data.clone();
            another_cause["cause"] = serde_json::json!("credential_account_route");
            assert_eq!(
                SessionError::provider_auth_failure_from_data(&another_cause),
                None
            );
            assert_eq!(data["kind"], kind.as_str());
            assert!(data.get("primary_secret").is_none());
            assert!(data.get("refresh_token").is_none());
            assert!(data.get("id_token").is_none());
        }
    }

    /// Canonical overlay composition: allow-lists intersect, deny-lists
    /// union, and dispatch-context entries from distinct producers (e.g. the
    /// WorkGraph attention key and the comms peer-reply key) coexist.
    #[test]
    fn turn_tool_overlay_compose_preserves_distinct_dispatch_context_keys() {
        let existing = TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: Some(vec![
                crate::types::ToolName::from("workgraph_get"),
                crate::types::ToolName::from("send_message"),
            ]),
            blocked_tools: Some(vec![crate::types::ToolName::from("blocked_by_flow")]),
            dispatch_context: BTreeMap::from([(
                "workgraph.attention_projection".to_string(),
                serde_json::json!({"binding_id": "b"}),
            )]),
        };
        let overlay = TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: None,
            blocked_tools: None,
            dispatch_context: BTreeMap::from([(
                crate::comms::COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY.to_string(),
                serde_json::json!({"deliveries": []}),
            )]),
        };

        let composed = TurnToolOverlay::compose(Some(existing), overlay)
            .unwrap_or_else(|err| unreachable!("distinct keys must compose: {err}"));

        assert_eq!(
            composed.allowed_tools,
            Some(vec![
                crate::types::ToolName::from("workgraph_get"),
                crate::types::ToolName::from("send_message"),
            ]),
            "an overlay without an allow-list must pass the existing allow-list through unchanged"
        );
        assert_eq!(
            composed.blocked_tools,
            Some(vec![crate::types::ToolName::from("blocked_by_flow")])
        );
        assert_eq!(
            composed.dispatch_context["workgraph.attention_projection"],
            serde_json::json!({"binding_id": "b"})
        );
        assert_eq!(
            composed.dispatch_context[crate::comms::COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY],
            serde_json::json!({"deliveries": []})
        );
    }

    #[test]
    fn turn_tool_overlay_compose_without_existing_returns_overlay() {
        let overlay = TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: None,
            blocked_tools: None,
            dispatch_context: BTreeMap::from([(
                crate::comms::COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY.to_string(),
                serde_json::json!({"deliveries": []}),
            )]),
        };

        let composed = TurnToolOverlay::compose(None, overlay.clone())
            .unwrap_or_else(|err| unreachable!("no existing overlay must compose: {err}"));
        assert_eq!(composed, overlay);
    }

    #[test]
    fn turn_tool_overlay_compose_refuses_conflicting_dispatch_context_key() {
        let make = |value: serde_json::Value| TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: None,
            blocked_tools: None,
            dispatch_context: BTreeMap::from([(
                crate::comms::COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY.to_string(),
                value,
            )]),
        };

        let err = TurnToolOverlay::compose(
            Some(make(serde_json::json!({"deliveries": [1]}))),
            make(serde_json::json!({"deliveries": [2]})),
        )
        .expect_err("distinct values under the same key must be a typed conflict");
        assert_eq!(
            err,
            TurnToolOverlayComposeError::ConflictingDispatchContext {
                key: crate::comms::COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY.to_string(),
            }
        );
    }

    fn overlay_of_turn_statements() -> TurnToolOverlay {
        TurnToolOverlay {
            dispatch_context: BTreeMap::from([(
                TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY.to_string(),
                serde_json::json!(true),
            )]),
            ..Default::default()
        }
    }

    fn overlay_blocking(tool: &str) -> TurnToolOverlay {
        TurnToolOverlay {
            blocked_tools: Some(vec![crate::types::ToolName::from(tool)]),
            ..Default::default()
        }
    }

    #[test]
    fn an_overlay_of_turn_statements_alone_is_nobodys_tool_selection() {
        assert!(overlay_of_turn_statements().holds_only_turn_statements());
        assert!(
            TurnToolOverlay {
                dispatch_context: BTreeMap::from([
                    (
                        TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY.to_string(),
                        serde_json::json!(true),
                    ),
                    (
                        OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY.to_string(),
                        serde_json::json!(true),
                    ),
                ]),
                ..Default::default()
            }
            .holds_only_turn_statements(),
            "both statements together are still statements only"
        );

        assert!(
            !TurnToolOverlay::default().holds_only_turn_statements(),
            "an overlay that holds nothing holds no statement"
        );
        assert!(
            !overlay_blocking("shell").holds_only_turn_statements(),
            "a block list is a tool selection"
        );
        let mut with_block = overlay_of_turn_statements();
        with_block.blocked_tools = Some(vec![crate::types::ToolName::from("shell")]);
        assert!(!with_block.holds_only_turn_statements());
        let mut with_allow = overlay_of_turn_statements();
        with_allow.allowed_tools = Some(Vec::new());
        assert!(
            !with_allow.holds_only_turn_statements(),
            "an empty allow list allows nothing: a tool selection"
        );
        let mut with_choice = overlay_of_turn_statements();
        with_choice.tool_choice_plan = vec![crate::lifecycle::run_primitive::ToolChoice::Required];
        assert!(!with_choice.holds_only_turn_statements());
        let mut with_other_entry = overlay_of_turn_statements();
        with_other_entry.dispatch_context.insert(
            crate::comms::COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY.to_string(),
            serde_json::json!({"deliveries": []}),
        );
        assert!(
            !with_other_entry.holds_only_turn_statements(),
            "another producer's dispatch entry is not a turn statement"
        );
    }

    /// Metadata a runtime stamped for a prompt holds an overlay of
    /// statements only. A request's flat overlay beside it still decides
    /// the turn's tools, and the statements are carried on it.
    #[test]
    fn turn_statements_in_metadata_do_not_stand_in_for_a_requests_flat_overlay() {
        let resolved = TurnToolOverlay::of_turn_metadata_or_request(
            Some(overlay_of_turn_statements()),
            Some(overlay_blocking("shell")),
        )
        .expect("an overlay");

        assert_eq!(
            resolved.blocked_tools,
            Some(vec![crate::types::ToolName::from("shell")]),
            "the flat overlay's block list is the turn's"
        );
        assert_eq!(
            resolved
                .dispatch_context
                .get(TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY),
            Some(&serde_json::json!(true)),
            "the statement is carried on the flat overlay"
        );
    }

    #[test]
    fn a_turn_statement_in_metadata_stands_over_the_same_entry_on_a_flat_overlay() {
        let mut flat = overlay_blocking("shell");
        flat.dispatch_context.insert(
            TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY.to_string(),
            serde_json::json!(false),
        );

        let resolved = TurnToolOverlay::of_turn_metadata_or_request(
            Some(overlay_of_turn_statements()),
            Some(flat),
        )
        .expect("an overlay");

        assert_eq!(
            resolved
                .dispatch_context
                .get(TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY),
            Some(&serde_json::json!(true)),
            "the statement is the metadata's to make"
        );
    }

    /// Everything else is read as it always was: the metadata's overlay
    /// where the metadata has one, the flat overlay where it has none.
    #[test]
    fn a_tool_selection_in_metadata_still_stands_over_a_requests_flat_overlay() {
        let mut selection = overlay_of_turn_statements();
        selection.blocked_tools = Some(vec![crate::types::ToolName::from("from_metadata")]);

        assert_eq!(
            TurnToolOverlay::of_turn_metadata_or_request(
                Some(selection.clone()),
                Some(overlay_blocking("from_request")),
            ),
            Some(selection)
        );
        assert_eq!(
            TurnToolOverlay::of_turn_metadata_or_request(Some(overlay_of_turn_statements()), None),
            Some(overlay_of_turn_statements()),
            "with no flat overlay the statements are the turn's overlay"
        );
        assert_eq!(
            TurnToolOverlay::of_turn_metadata_or_request(
                None,
                Some(overlay_blocking("from_request"))
            ),
            Some(overlay_blocking("from_request"))
        );
        assert_eq!(
            TurnToolOverlay::of_turn_metadata_or_request(None, None),
            None
        );
    }

    #[test]
    fn tool_choice_plan_composes_without_silent_overwrite() {
        use crate::lifecycle::run_primitive::ToolChoice;
        let plan = |choices: Vec<ToolChoice>| TurnToolOverlay {
            tool_choice_plan: choices,
            ..Default::default()
        };
        let forced = vec![
            ToolChoice::Tool {
                name: "deny_probe".into(),
            },
            ToolChoice::Required,
        ];
        // Either side's plan survives a plan-less overlay.
        let composed = TurnToolOverlay::compose(Some(plan(forced.clone())), plan(vec![])).unwrap();
        assert_eq!(composed.tool_choice_plan, forced);
        let composed = TurnToolOverlay::compose(Some(plan(vec![])), plan(forced.clone())).unwrap();
        assert_eq!(composed.tool_choice_plan, forced);
        let composed =
            TurnToolOverlay::compose(Some(plan(forced.clone())), plan(forced.clone())).unwrap();
        assert_eq!(composed.tool_choice_plan, forced);
        assert_eq!(
            TurnToolOverlay::compose(Some(plan(forced)), plan(vec![ToolChoice::None])),
            Err(TurnToolOverlayComposeError::ConflictingToolChoicePlan)
        );
    }

    #[test]
    fn tool_choice_plan_round_trips_through_the_public_wire_overlay() {
        use crate::lifecycle::run_primitive::ToolChoice;
        let wire = serde_json::json!({
            "tool_choice_plan": [
                {"mode": "tool", "name": "delete_file"},
                {"mode": "required"},
                {"mode": "auto"}
            ]
        });
        let public: PublicTurnToolOverlay = serde_json::from_value(wire.clone()).unwrap();
        let overlay = TurnToolOverlay::from(public.clone());
        assert_eq!(
            overlay.tool_choice_plan,
            vec![
                ToolChoice::Tool {
                    name: "delete_file".into()
                },
                ToolChoice::Required,
                ToolChoice::Auto,
            ]
        );
        assert_eq!(overlay.into_public().unwrap(), public);
        let mut encoded = serde_json::to_value(&public).unwrap();
        encoded
            .as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
        assert_eq!(encoded, wire);
        // An empty plan is omitted, so existing overlays serialize unchanged.
        let plain = serde_json::to_value(TurnToolOverlay::default()).unwrap();
        assert!(plain.get("tool_choice_plan").is_none(), "{plain}");
    }

    struct UnsupportedSessionService;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionService for UnsupportedSessionService {
        async fn create_session(
            &self,
            _req: CreateSessionRequest,
        ) -> Result<RunResult, SessionError> {
            unimplemented!()
        }

        async fn start_turn(
            &self,
            _id: &SessionId,
            _req: StartTurnRequest,
        ) -> Result<RunResult, SessionError> {
            unimplemented!()
        }

        async fn interrupt(&self, _id: &SessionId) -> Result<(), SessionError> {
            unimplemented!()
        }

        async fn read(&self, _id: &SessionId) -> Result<SessionView, SessionError> {
            unimplemented!()
        }

        async fn list(&self, _query: SessionQuery) -> Result<Vec<SessionSummary>, SessionError> {
            unimplemented!()
        }

        async fn archive(&self, _id: &SessionId) -> Result<(), SessionError> {
            unimplemented!()
        }
    }

    #[tokio::test]
    async fn has_live_session_defaults_to_unsupported() {
        let service = UnsupportedSessionService;
        let err = service
            .has_live_session(&SessionId::new())
            .await
            .expect_err("default implementation should fail loudly");
        assert!(matches!(err, SessionError::Unsupported(name) if name == "has_live_session"));
    }

    /// A service that does not answer which member a session was built as
    /// says so: the default never answers that a session was built as no
    /// member.
    #[tokio::test]
    async fn read_mob_member_binding_defaults_to_unsupported() {
        let service = UnsupportedSessionService;
        let err = service
            .read_mob_member_binding(&SessionId::new())
            .await
            .expect_err("default implementation should fail loudly");
        assert!(
            matches!(err, SessionError::Unsupported(name) if name == "read_mob_member_binding")
        );
    }

    #[tokio::test]
    async fn exact_run_controls_default_to_typed_unsupported() {
        let service = UnsupportedSessionService;
        let session_id = SessionId::new();
        let run_id = RunId::new();

        let interrupt = service
            .interrupt_run_if_current(&session_id, &run_id)
            .await
            .expect_err("an implementation without exact-run authority must fail closed");
        assert!(
            matches!(interrupt, SessionError::Unsupported(ref name) if name == "interrupt_run_if_current"),
            "default exact interrupt must name its unsupported capability: {interrupt:?}"
        );

        let boundary_cancel = service
            .cancel_after_boundary_for_run(&session_id, &run_id)
            .await
            .expect_err("an implementation without exact-run authority must fail closed");
        assert!(
            matches!(boundary_cancel, SessionError::Unsupported(ref name) if name == "cancel_after_boundary_for_run"),
            "default exact boundary cancel must name its unsupported capability: {boundary_cancel:?}"
        );
    }

    #[test]
    fn spawn_profile_scope_allows_only_granted_profile_without_manage_scope() {
        let ctx = MobToolAuthorityContext::generated_for_test(
            OpaquePrincipalToken::new("generated-test"),
            false,
            false,
            false,
            BTreeSet::new(),
            BTreeMap::from([(
                "mob-1".to_string(),
                BTreeSet::from(["investigator".to_string()]),
            )]),
            None,
            None,
        );

        let incarnation = ctx.mob_incarnations()["mob-1"];
        assert!(ctx.spawn_profile_scope_present("mob-1", incarnation));
        assert!(ctx.spawn_profile_scope_contains("mob-1", incarnation, "investigator"));
        assert!(!ctx.spawn_profile_scope_contains("mob-1", incarnation, "writer"));
        assert!(!ctx.can_manage_mob("mob-1", incarnation));
    }

    /// Scope observations hold only at the incarnation the scope is bound
    /// to: a later mob under the same id is another incarnation.
    #[test]
    fn scope_observations_hold_only_at_the_bound_incarnation() {
        let ctx = MobToolAuthorityContext::generated_for_test(
            OpaquePrincipalToken::new("generated-test"),
            false,
            false,
            false,
            BTreeSet::from(["mob-1".to_string()]),
            BTreeMap::from([(
                "mob-1".to_string(),
                BTreeSet::from(["investigator".to_string()]),
            )]),
            None,
            None,
        );
        let bound = ctx.mob_incarnations()["mob-1"];
        let later = MobIncarnationId::mint();
        assert_ne!(bound, later);

        assert!(ctx.can_manage_mob("mob-1", bound));
        assert!(!ctx.can_manage_mob("mob-1", later));
        assert!(!ctx.spawn_profile_scope_present("mob-1", later));
        assert!(!ctx.spawn_profile_scope_contains("mob-1", later, "investigator"));
        assert!(!ctx.can_manage_mob("mob-2", bound));
    }

    /// The generated constructor refuses a scope entry without a bound
    /// incarnation: no generated context can name a mob by id alone.
    #[test]
    fn generated_context_refuses_an_unbound_scope() {
        let error = MobToolAuthorityContext::from_generated_parts(
            OpaquePrincipalToken::new("generated-test"),
            MobToolAuthorityCapabilities::default(),
            BTreeSet::from(["mob-1".to_string()]),
            BTreeMap::new(),
            BTreeMap::new(),
            None,
            None,
        )
        .expect_err("an unbound manage scope must be refused");
        assert!(error.contains("mob-1"), "{error}");
        let error = MobToolAuthorityContext::from_generated_parts(
            OpaquePrincipalToken::new("generated-test"),
            MobToolAuthorityCapabilities::default(),
            BTreeSet::new(),
            BTreeMap::from([("mob-2".to_string(), BTreeSet::from(["worker".to_string()]))]),
            BTreeMap::from([("mob-1".to_string(), MobIncarnationId::mint())]),
            None,
            None,
        )
        .expect_err("an unbound spawn-profile scope must be refused");
        assert!(error.contains("mob-2"), "{error}");
    }

    /// A mob incarnation is an identity with one spelling: it renders and
    /// serializes as a lowercase hyphenated UUID, and decodes from exactly
    /// that form.
    #[test]
    fn mob_incarnation_round_trips_its_canonical_form_only() {
        let incarnation = MobIncarnationId::mint();
        assert_ne!(incarnation, MobIncarnationId::mint());
        let rendered = incarnation.to_string();
        assert_eq!(rendered.parse::<MobIncarnationId>(), Ok(incarnation));
        assert_eq!(
            format!("{incarnation:?}"),
            format!("MobIncarnationId({rendered})")
        );
        let serialized = serde_json::to_value(incarnation).expect("serialize incarnation");
        assert_eq!(serialized, serde_json::json!(rendered));
        assert_eq!(
            serde_json::from_value::<MobIncarnationId>(serialized).expect("decode incarnation"),
            incarnation
        );

        let canonical = "6f7f0d5c-3c2d-4c4e-9a54-0e8b0f1d2c3b";
        let parsed: MobIncarnationId = canonical.parse().expect("the canonical form parses");
        assert_eq!(parsed.to_string(), canonical);
        for input in [
            canonical.to_uppercase(),
            format!("{{{canonical}}}"),
            format!("urn:uuid:{canonical}"),
            canonical.replace('-', ""),
            format!(" {canonical}"),
            format!("{canonical}\n"),
            String::new(),
            "[redacted mob incarnation]".to_string(),
        ] {
            assert_eq!(
                input.parse::<MobIncarnationId>(),
                Err(MobIncarnationIdParseError),
                "{input:?}"
            );
            serde_json::from_value::<MobIncarnationId>(serde_json::json!(input))
                .expect_err("only the canonical form decodes");
        }
        for input in [
            serde_json::json!({}),
            serde_json::json!(7),
            serde_json::Value::Null,
        ] {
            serde_json::from_value::<MobIncarnationId>(input)
                .expect_err("a mob incarnation decodes only from a string");
        }
    }

    #[test]
    fn deserialized_mob_tool_authority_context_is_projection_only() {
        let ctx = MobToolAuthorityContext::generated_for_test(
            OpaquePrincipalToken::new("generated-test"),
            true,
            true,
            false,
            BTreeSet::from(["mob-1".to_string()]),
            BTreeMap::from([(
                "mob-1".to_string(),
                BTreeSet::from(["investigator".to_string()]),
            )]),
            Some(MobToolCallerProvenance::default().with_mob_id("mob-1")),
            Some("audit-1".to_string()),
        );

        let incarnation = ctx.mob_incarnations()["mob-1"];
        let value = serde_json::to_value(&ctx).unwrap();
        assert!(
            value.get("mob_incarnations").is_none(),
            "a projection carries no incarnation binding: {value}"
        );
        let restored: MobToolAuthorityContext = serde_json::from_value(value).unwrap();

        assert!(!restored.is_generated_authority_context());
        assert!(!restored.can_create_mobs());
        assert!(!restored.can_mutate_profiles());
        assert!(!restored.can_manage_mob("mob-1", incarnation));
        assert!(!restored.spawn_profile_scope_present("mob-1", incarnation));
        assert!(restored.mob_incarnations().is_empty());
        assert!(restored.caller_provenance().is_none());
        assert!(restored.audit_invocation_id().is_none());
    }

    #[test]
    fn persisted_mob_enable_without_generated_seal_does_not_become_override() {
        let ctx = MobToolAuthorityContext::generated_for_test(
            OpaquePrincipalToken::new("generated-test"),
            true,
            true,
            false,
            BTreeSet::from(["mob-1".to_string()]),
            BTreeMap::new(),
            None,
            None,
        );
        let projected: MobToolAuthorityContext =
            serde_json::from_value(serde_json::to_value(ctx).unwrap()).unwrap();

        let mut build = SessionBuildOptions::default();
        build.apply_persisted_mob_operator_access(ToolCategoryOverride::Enable, Some(projected));

        assert_eq!(build.override_mob, ToolCategoryOverride::Inherit);
        assert!(build.mob_tool_authority_context.is_none());
    }

    #[test]
    fn explicit_mob_enable_records_create_only_runtime_handoff_intent() {
        let mut build = SessionBuildOptions::default();

        build.apply_generated_create_only_mob_operator_access(ToolCategoryOverride::Enable);

        assert_eq!(build.override_mob, ToolCategoryOverride::Enable);
        assert!(build.mob_tool_authority_context.is_none());
    }

    #[test]
    fn mob_tool_snapshot_context_standalone() {
        let ctx = MobToolSnapshotContext::Standalone;
        assert!(matches!(ctx, MobToolSnapshotContext::Standalone));
    }

    #[test]
    fn mob_tool_snapshot_context_parent_owned_returns_tools() {
        let tools = Arc::<[Arc<ToolDef>]>::from(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "test_tool".into(),
            description: "a test".to_string(),
            input_schema: serde_json::json!({"type": "object"}),
            provenance: None,
        })]);
        let tool_scope = crate::ToolScope::new(tools);
        let policy = crate::ops::ToolAccessPolicy::DenyList(
            ["restricted".to_string()].into_iter().collect(),
        );
        let session = crate::SessionId::new();
        let member = crate::MobMemberBinding {
            mob_id: "team".into(),
            role: "reviewer".into(),
            member: "one".into(),
        };
        let authority = ParentToolCompositionAuthority::new_from_agent_factory_composition(
            Some(policy.clone()),
            session.clone(),
            SessionBuildIntent::Resume,
            Some(member.clone()),
        );
        assert_eq!(
            authority.session_member_binding(),
            (&session, SessionBuildIntent::Resume, Some(&member))
        );
        authority.set_tool_scope_from_agent_factory_composition(&tool_scope);
        let ctx = MobToolSnapshotContext::ParentOwned(authority);
        match ctx {
            MobToolSnapshotContext::ParentOwned(p) => {
                let snapshot = p.snapshot_visible_tools();
                assert_eq!(snapshot.len(), 1);
                assert_eq!(snapshot[0].name, "test_tool");
                assert_eq!(p.resolved_tool_access_policy(), Some(policy));
            }
            MobToolSnapshotContext::Standalone => panic!("expected ParentOwned"),
        }
    }
}
