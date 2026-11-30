//! Canonical async-operation lifecycle seam for shared child/background work.

use serde::{Deserialize, Serialize};

use std::future::Future;
use std::pin::Pin;

use crate::comms::{PeerAddress, PeerId, TrustedPeerDescriptor};
use crate::lifecycle::{RunId, WaitRequestId};
pub use crate::ops::{OperationId, OperationResult};
use crate::runtime_epoch::EpochCursorState;
use crate::types::SessionId;

/// Default maximum number of completed operations to retain before eviction.
pub const DEFAULT_MAX_COMPLETED: usize = 256;

/// The kind of async operation tracked by the shared lifecycle registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    MobMemberChild,
    BackgroundToolOp,
    BackgroundToolCapacitySlot,
    DetachedJobWait,
}

impl OperationKind {
    /// Closed variant set mirrored from the generated MeerkatMachine named type.
    pub const ALL: [Self; 4] = [
        Self::MobMemberChild,
        Self::BackgroundToolOp,
        Self::BackgroundToolCapacitySlot,
        Self::DetachedJobWait,
    ];

    /// Generated named-type variant spelling used by drift ratchets.
    pub const fn generated_variant(self) -> &'static str {
        match self {
            Self::MobMemberChild => "MobMemberChild",
            Self::BackgroundToolOp => "BackgroundToolOp",
            Self::BackgroundToolCapacitySlot => "BackgroundToolCapacitySlot",
            Self::DetachedJobWait => "DetachedJobWait",
        }
    }

    /// Whether this kind can expose a peer-ready handoff.
    pub fn expects_peer_channel(self) -> bool {
        matches!(self, Self::MobMemberChild)
    }
}

/// Generated-authority-owned source identity for an async operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OperationSource {
    SessionChild {
        session_id: SessionId,
    },
    BackendPeer {
        peer_id: PeerId,
        address: PeerAddress,
    },
    DetachedJob {
        realm_id: String,
        job_id: String,
    },
}

/// Exact durable operation authority retained across a supported cold runtime
/// recovery.
///
/// Ordinary cold recovery discards most non-terminal operations. A caller
/// that owns an independently retryable operation may request retention only
/// by presenting its exact identity, kind, and generated source. Recovery
/// validates all three against durable authority and fails closed on absence
/// or drift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationRetentionRequest {
    operation_id: OperationId,
    expected_kind: OperationKind,
    expected_source: OperationSource,
}

impl OperationRetentionRequest {
    pub fn new(
        operation_id: OperationId,
        expected_kind: OperationKind,
        expected_source: OperationSource,
    ) -> Self {
        Self {
            operation_id,
            expected_kind,
            expected_source,
        }
    }

    pub fn operation_id(&self) -> &OperationId {
        &self.operation_id
    }

    pub fn expected_kind(&self) -> OperationKind {
        self.expected_kind
    }

    pub fn expected_source(&self) -> &OperationSource {
        &self.expected_source
    }
}

impl OperationSource {
    pub fn session_child(session_id: SessionId) -> Self {
        Self::SessionChild { session_id }
    }

    pub fn backend_peer(peer_id: PeerId, address: PeerAddress) -> Self {
        Self::BackendPeer { peer_id, address }
    }

    pub fn detached_job(realm_id: impl Into<String>, job_id: impl Into<String>) -> Self {
        Self::DetachedJob {
            realm_id: realm_id.into(),
            job_id: job_id.into(),
        }
    }
}

/// Lifecycle-relevant registration payload for an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationSpec {
    pub id: OperationId,
    pub kind: OperationKind,
    /// Canonical owner bridge session binding for this operation.
    ///
    /// The serde field name `owner_session_id` is durable in
    /// `PersistedOpsSnapshot`; renaming it is a persisted-shape change.
    pub owner_session_id: SessionId,
    pub display_name: String,
    pub source_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_source: Option<OperationSource>,
    pub child_session_id: Option<SessionId>,
    pub expect_peer_channel: bool,
}

/// Peer-facing connection handoff surfaced once an operation is ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationPeerHandle {
    pub peer_name: crate::comms::PeerName,
    pub trusted_peer: TrustedPeerDescriptor,
}

/// Progress update for a long-running async operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperationProgressUpdate {
    pub message: String,
    pub percent: Option<f32>,
}

/// Terminal lifecycle outcome recorded for an operation.
///
/// `Default` exists solely for generated machine-authority plumbing
/// (`OptionValueExt::get` on `Option<OpTerminalPayload>` guard projections);
/// the defaulted `Retired` value can never be admitted as truth because the
/// generated guards reject any transition whose payload presence witness is
/// `None` before the variant-match guard is consulted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome_type", rename_all = "snake_case")]
pub enum OperationTerminalOutcome {
    Completed(OperationResult),
    Failed {
        error: String,
    },
    Aborted {
        reason: Option<String>,
    },
    Cancelled {
        reason: Option<String>,
    },
    #[default]
    Retired,
    Terminated {
        reason: String,
    },
}

impl OperationTerminalOutcome {
    /// The owner-facing detail this outcome carries: a completed operation's
    /// result content, a failure's error, or the reason of an aborted,
    /// cancelled or terminated one.
    #[must_use]
    pub fn owner_detail(&self) -> String {
        match self {
            Self::Completed(result) => result.content.clone(),
            Self::Failed { error } => error.clone(),
            Self::Aborted { reason } | Self::Cancelled { reason } => {
                reason.clone().unwrap_or_default()
            }
            Self::Terminated { reason } => reason.clone(),
            Self::Retired => String::new(),
        }
    }
}

/// Current lifecycle status for an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Absent,
    Provisioning,
    Running,
    Retiring,
    Completed,
    Failed,
    Aborted,
    Cancelled,
    Retired,
    Terminated,
}

impl OperationStatus {
    /// Stable string representation for app-facing surfaces.
    ///
    /// Unlike `Debug` format, this is an explicit mapping that won't
    /// produce uncontrolled strings when new variants are added.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Provisioning => "provisioning",
            Self::Running => "running",
            Self::Retiring => "retiring",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Aborted => "aborted",
            Self::Cancelled => "cancelled",
            Self::Retired => "retired",
            Self::Terminated => "terminated",
        }
    }
}

/// Public result class for an operation lifecycle snapshot.
///
/// This is the typed domain value emitted by generated operation lifecycle
/// authority before shell/tool surfaces project it into their presentation
/// structs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationPublicResultClass {
    MissingAuthority,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl OperationPublicResultClass {
    /// Closed variant set mirrored from the generated MeerkatMachine named type.
    pub const ALL: [Self; 5] = [
        Self::MissingAuthority,
        Self::Running,
        Self::Completed,
        Self::Failed,
        Self::Cancelled,
    ];

    /// Generated named-type variant spelling used by drift ratchets.
    pub const fn generated_variant(self) -> &'static str {
        match self {
            Self::MissingAuthority => "MissingAuthority",
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// The kind of end a background job's producer is about to apply to the
/// job's operation, as the job's own record states it
/// ([`OpsLifecycleRegistry::settle_operation_starter_job`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StarterJobEndKind {
    Completed,
    Failed,
    Cancelled,
    /// The job's worker was lost; nobody watched the job end.
    WorkerLost,
    /// The job needs attention; nobody watched it end.
    NeedsAttention,
}

/// Who applies a background job's end to the job's operation
/// ([`OpsLifecycleRegistry::settle_operation_starter_job`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StarterJobEndApplier {
    /// The attempt that ran the job, at its own settlement.
    LiveAttempt,
    /// A recovery pass that found the job ended in the job store.
    RecoveryPass,
    /// A cancel entry that ended a job no attempt was running.
    CancelEntry,
    /// The start call whose process could not be started; that call itself
    /// returns the failure.
    StartCall,
}

/// The job an ended operation was started for by the session's own agent, as
/// the registry's generated classifier answers it
/// ([`OpsLifecycleRegistry::classify_operation_starter_continuation`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationStarterJob {
    pub job_id: String,
}

/// Generated classification for completion-feed entries that should wake the
/// owning agent as detached background job completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationCompletionWakeClass {
    Wake,
    Ignore,
}

impl OperationCompletionWakeClass {
    /// Closed variant set mirrored from the generated MeerkatMachine named type.
    pub const ALL: [Self; 2] = [Self::Wake, Self::Ignore];

    /// Generated named-type variant spelling used by drift ratchets.
    pub const fn generated_variant(self) -> &'static str {
        match self {
            Self::Wake => "Wake",
            Self::Ignore => "Ignore",
        }
    }
}

/// Operation lifecycle action observed by generated transition feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationLifecycleAction {
    Start,
    Fail,
    PeerReady,
    ProgressReported,
    Complete,
    Abort,
    Cancel,
    RetireRequested,
    RetireCompleted,
    Terminate,
}

impl OperationLifecycleAction {
    /// Closed variant set mirrored from the generated MeerkatMachine named type.
    pub const ALL: [Self; 10] = [
        Self::Start,
        Self::Fail,
        Self::PeerReady,
        Self::ProgressReported,
        Self::Complete,
        Self::Abort,
        Self::Cancel,
        Self::RetireRequested,
        Self::RetireCompleted,
        Self::Terminate,
    ];

    /// Generated named-type variant spelling used by drift ratchets.
    pub const fn generated_variant(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Fail => "Fail",
            Self::PeerReady => "PeerReady",
            Self::ProgressReported => "ProgressReported",
            Self::Complete => "Complete",
            Self::Abort => "Abort",
            Self::Cancel => "Cancel",
            Self::RetireRequested => "RetireRequested",
            Self::RetireCompleted => "RetireCompleted",
            Self::Terminate => "Terminate",
        }
    }
}

/// Public snapshot of one operation's lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OperationLifecycleSnapshot {
    pub id: OperationId,
    pub kind: OperationKind,
    /// Immutable owner tuple from the registered operation spec.
    pub owner_session_id: SessionId,
    pub display_name: String,
    pub source_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_source: Option<OperationSource>,
    pub status: OperationStatus,
    /// Generated terminality classification for `status`.
    pub terminal: bool,
    /// Generated public result classification for `status`.
    pub public_result_class: OperationPublicResultClass,
    pub peer_ready: bool,
    pub progress_count: u32,
    pub watcher_count: u32,
    pub terminal_outcome: Option<OperationTerminalOutcome>,
    pub child_session_id: Option<SessionId>,
    pub expect_peer_channel: bool,
    /// Peer handle info (exposed when peer_ready is true).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub peer_handle: Option<OperationPeerHandle>,
    /// Wall-clock epoch millis when the operation was registered.
    #[serde(default)]
    pub created_at_ms: u64,
    /// Wall-clock epoch millis when provisioning succeeded (entered Running).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub started_at_ms: Option<u64>,
    /// Wall-clock epoch millis when the operation reached terminal state.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub completed_at_ms: Option<u64>,
    /// Monotonic elapsed millis from creation to terminal (computed from Instant).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub elapsed_ms: Option<u64>,
}

/// One registry-owned watcher for a terminal lifecycle outcome.
///
/// This is a read-only waiter returned by [`OpsLifecycleRegistry`]. It does not
/// expose terminal-outcome send authority to callers; registry implementations
/// must resolve it only after generated operation lifecycle authority has
/// accepted the terminal transition.
pub type OperationCompletionWatch = Pin<
    Box<
        dyn Future<Output = Result<OperationTerminalOutcome, OperationCompletionWatchError>>
            + Send
            + 'static,
    >,
>;

/// Mechanical failure while waiting for operation completion plumbing.
///
/// This is intentionally not an [`OperationTerminalOutcome`]: a dropped waiter
/// channel is not async-operation terminal truth.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OperationCompletionWatchError {
    #[error("operation completion channel closed without an authorized terminal outcome")]
    ChannelClosed,
}

/// Errors returned by the shared lifecycle registry.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum OpsLifecycleError {
    #[error("operation already registered: {0}")]
    AlreadyRegistered(OperationId),
    #[error("operation not found: {0}")]
    NotFound(OperationId),
    #[error("invalid lifecycle transition for {id}: {status:?} -> {action}")]
    InvalidTransition {
        id: OperationId,
        status: OperationStatus,
        action: &'static str,
    },
    #[error("operation does not expect a peer handoff: {0}")]
    PeerNotExpected(OperationId),
    #[error("operation is already peer-ready: {0}")]
    AlreadyPeerReady(OperationId),
    #[error("max concurrent operations exceeded (limit: {limit}, active: {active})")]
    MaxConcurrentExceeded { limit: usize, active: usize },
    #[error("operation not supported: {0}")]
    Unsupported(String),
    #[error("wait_all already active")]
    WaitAlreadyActive,
    #[error("wait_all not active for request: {0}")]
    WaitNotActive(WaitRequestId),
    #[error("wait_all contains duplicate operation id: {0}")]
    DuplicateWaitOperation(OperationId),
    #[error("operation owner is retired")]
    OwnerRetired,
    #[error("internal lifecycle registry error: {0}")]
    Internal(String),
}

/// Authority-owned result of `wait_all()`.
///
/// Carries the per-operation outcomes alongside an authority-derived
/// obligation token (`satisfied`). The obligation proves the authority owned
/// the wait request lifecycle and emitted `WaitAllSatisfied` when the tracked
/// barrier set became terminal.
#[derive(Debug)]
pub struct WaitAllResult {
    /// Per-operation terminal outcomes.
    pub outcomes: Vec<(OperationId, OperationTerminalOutcome)>,
    /// Authority-validated obligation token for the ops_barrier_satisfaction protocol.
    pub satisfied: WaitAllSatisfied,
}

/// Authority-owned obligation token emitted by the `WaitAllSatisfied` effect.
///
/// Created only by the `OpsLifecycleRegistry::wait_all()` implementation after
/// the authority resolves an outstanding wait request. Core-owned so it can be
/// consumed by the `protocol_ops_barrier_satisfaction` helper without crossing
/// crate boundaries.
#[derive(Debug)]
pub struct WaitAllSatisfied {
    /// The authority-owned wait request that reached satisfaction.
    pub wait_request_id: WaitRequestId,
    /// The run whose turn-state barrier was satisfied.
    pub run_id: RunId,
    /// The operation IDs validated as terminal by the authority.
    pub operation_ids: Vec<OperationId>,
}

/// Completion-feed consumer cursor owned by generated machine authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompletionCursorConsumer {
    /// Cursor advanced after the agent boundary has applied background notices.
    AgentApplied,
    /// Cursor advanced after the runtime loop has observed feed entries.
    RuntimeObserved,
    /// Cursor advanced after the runtime loop has injected detached continuation.
    RuntimeInjected,
}

/// Whether an operation registry is still the live lifecycle authority of
/// the owner session that holds it.
///
/// A registry stops being live authority in two typed ways. Canonical owner
/// teardown (unregister) terminalizes every operation and closes admission.
/// A ReloadRequired discard seals persistence without terminal transitions:
/// its non-terminal operations remain readable, but a recovered successor
/// registry owns their canonical terminalization, so callers must neither
/// continue them nor mutate them through the sealed registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpsOwnerAdmission {
    /// The owner registration is live: operations may be continued and
    /// transitioned through this registry.
    Open,
    /// Persistence was sealed after the owner lost durable authority
    /// (ReloadRequired discard). A recovered successor owns canonical
    /// terminalization of the operations left in this registry.
    Sealed,
    /// The owner registration was retired and every operation terminalized.
    Retired,
}

/// Shared async-operation lifecycle registry.
pub trait OpsLifecycleRegistry: Send + Sync {
    fn register_operation(&self, spec: OperationSpec) -> Result<(), OpsLifecycleError>;
    fn provisioning_succeeded(&self, id: &OperationId) -> Result<(), OpsLifecycleError>;
    fn provisioning_failed(&self, id: &OperationId, error: String)
    -> Result<(), OpsLifecycleError>;
    fn peer_ready(
        &self,
        id: &OperationId,
        peer: OperationPeerHandle,
    ) -> Result<(), OpsLifecycleError>;
    fn register_watcher(
        &self,
        id: &OperationId,
    ) -> Result<OperationCompletionWatch, OpsLifecycleError>;
    fn report_progress(
        &self,
        id: &OperationId,
        update: OperationProgressUpdate,
    ) -> Result<(), OpsLifecycleError>;
    fn complete_operation(
        &self,
        id: &OperationId,
        result: OperationResult,
    ) -> Result<(), OpsLifecycleError>;
    fn fail_operation(&self, id: &OperationId, error: String) -> Result<(), OpsLifecycleError>;
    fn abort_provisioning(
        &self,
        id: &OperationId,
        reason: Option<String>,
    ) -> Result<(), OpsLifecycleError>;
    /// Reconcile an operation whose submission future ended before returning
    /// its public handle.
    ///
    /// This is not a public cancellation or completion. Implementations must
    /// remove the never-returned operation without minting a terminal outcome,
    /// completion sequence, watcher notification, or completion-feed entry.
    /// Callers may invoke it only after external execution containment is
    /// proven.
    fn rollback_unreturned_operation(&self, _id: &OperationId) -> Result<(), OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "rollback_unreturned_operation".into(),
        ))
    }
    fn cancel_operation(
        &self,
        id: &OperationId,
        reason: Option<String>,
    ) -> Result<(), OpsLifecycleError>;
    /// Report whether this registry is still the live lifecycle authority of
    /// its owner session.
    ///
    /// The default refuses explicitly: a registry that cannot observe its
    /// owner's admission state must not be reported as live.
    fn owner_admission(&self) -> Result<OpsOwnerAdmission, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported("owner_admission".into()))
    }
    fn request_retire(&self, id: &OperationId) -> Result<(), OpsLifecycleError>;
    fn mark_retired(&self, id: &OperationId) -> Result<(), OpsLifecycleError>;
    fn snapshot(
        &self,
        id: &OperationId,
    ) -> Result<Option<OperationLifecycleSnapshot>, OpsLifecycleError>;
    fn list_operations(&self) -> Result<Vec<OperationLifecycleSnapshot>, OpsLifecycleError>;
    fn terminate_owner(&self, reason: String) -> Result<(), OpsLifecycleError>;

    /// Classify operation terminality through the registry's generated
    /// lifecycle authority.
    fn classify_operation_terminality(
        &self,
        _id: &OperationId,
        _status: OperationStatus,
    ) -> Result<bool, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "classify_operation_terminality".into(),
        ))
    }

    /// Classify operation public result projection through generated lifecycle
    /// authority.
    fn classify_operation_public_result(
        &self,
        _id: &OperationId,
    ) -> Result<OperationPublicResultClass, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "classify_operation_public_result".into(),
        ))
    }

    /// Classify whether a completion-feed entry should wake the owning agent
    /// as a detached background job completion.
    fn classify_operation_completion_wake(
        &self,
        _id: &OperationId,
        _kind: OperationKind,
    ) -> Result<OperationCompletionWakeClass, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "classify_operation_completion_wake".into(),
        ))
    }

    /// Declare that the session's own agent started this operation for
    /// `job_id`: the producer calls it right after it registered the
    /// operation for the agent's own fresh start of a background job, and for
    /// no other registration. The fact is held by this registry instance
    /// only (recovery never restores it) and is what
    /// [`Self::classify_operation_starter_continuation`] answers from. This
    /// call is the only way an operation comes to give its owner a turn at
    /// its end: nothing in an operation's registration spec does.
    ///
    /// The provided answer is `Unsupported`: a registry that cannot hold the
    /// fact continues no starter.
    fn declare_operation_starter_job(
        &self,
        _id: &OperationId,
        _job_id: &str,
    ) -> Result<(), OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "declare_operation_starter_job".into(),
        ))
    }

    /// [`Self::declare_operation_starter_job`] for a start whose run holds
    /// retained work (`ToolDispatchContext::retained_work`, a governed run):
    /// the registry keeps the identity beside the fact, in this registration
    /// only. The identity is passive data: it names the staged run and
    /// grants nothing. A job-end turn for such a starter is never admitted
    /// on its own; it is asked as a resume of exactly that work, which the
    /// runtime's native owner checks against the current original
    /// invocation, grant and ceilings ([`Self::classify_operation_starter_resume`]).
    ///
    /// The provided answer is `Unsupported`.
    fn declare_operation_starter_job_with_retained_work(
        &self,
        _id: &OperationId,
        _job_id: &str,
        _retained_work: crate::retained_work::RetainedWorkIdentity,
    ) -> Result<(), OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "declare_operation_starter_job_with_retained_work".into(),
        ))
    }

    /// The retained work an ended starter job's turn may be asked to resume,
    /// if any.
    ///
    /// `Some` only when the registry's generated classifier says so from
    /// what this registry instance holds: the starter fact with retained
    /// work, a stored end the job's own attempt observed, and no turn of the
    /// agent that has taken that end yet. An unbound starter, a withdrawn
    /// fact, a record read back after a restart and an end already told
    /// answer `None`.
    ///
    /// The provided answer is `None`.
    fn classify_operation_starter_resume(
        &self,
        _id: &OperationId,
    ) -> Result<Option<crate::retained_work::RetainedWorkIdentity>, OpsLifecycleError> {
        Ok(None)
    }

    /// Name the ended starter job whose end is about to be offered to the
    /// retained-work carrier. The caller states only that it is about to
    /// ask the carrier; the registry's generated machine takes the offer
    /// only for an end its resume classifier answers yes for, and from then
    /// the bounded retention of ended operations keeps the operation while
    /// that answer stands. An error means no offer was taken, and the caller
    /// does not ask the carrier.
    ///
    /// The provided answer takes nothing and is `Ok`.
    fn offer_operation_starter_delivery(&self, _id: &OperationId) -> Result<(), OpsLifecycleError> {
        Ok(())
    }

    /// Settle the offer of [`Self::offer_operation_starter_delivery`] with
    /// the one fact the caller read from the carrier: a delivery of this
    /// end is committed (`true`: now, or by an earlier attempt), or none is.
    ///
    /// The provided answer does nothing and is `Ok`.
    fn settle_operation_starter_delivery_offer(
        &self,
        _id: &OperationId,
        _committed: bool,
    ) -> Result<(), OpsLifecycleError> {
        Ok(())
    }

    /// Tell the registry which end is about to be applied to an operation
    /// and who applies it. The producer calls it before every end it applies
    /// and states only what it read: the kind of end and the applier. The
    /// registry's generated machine decides: an end the job's own attempt
    /// observed keeps the starter fact; any other end withdraws it while the
    /// operation has not ended. An operation that has already ended keeps
    /// what it holds, so a late settlement cannot change the answer for that
    /// end.
    ///
    /// The provided answer is `Ok`: a registry that holds no starter fact has
    /// nothing to settle.
    fn settle_operation_starter_job(
        &self,
        _id: &OperationId,
        _end_kind: StarterJobEndKind,
        _applied_by: StarterJobEndApplier,
    ) -> Result<(), OpsLifecycleError> {
        Ok(())
    }

    /// Whether an ended operation continues the agent that started it with a
    /// turn of its own, and for which job.
    ///
    /// `Some` only when the registry's generated classifier says so from what
    /// this registry instance holds for the operation: the starter fact
    /// ([`Self::declare_operation_starter_job`], not withdrawn) and a stored
    /// end that is completed, failed or cancelled. Every other operation, a
    /// record read back after a restart, an end applied after a withdrawal
    /// and an end the registry made itself answer `None`.
    fn classify_operation_starter_continuation(
        &self,
        _id: &OperationId,
    ) -> Result<Option<OperationStarterJob>, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "classify_operation_starter_continuation".into(),
        ))
    }

    /// Classify whether a generated invalid-transition rejection is an
    /// idempotent success for the requested lifecycle action.
    fn classify_operation_transition_idempotence(
        &self,
        _id: &OperationId,
        _action: OperationLifecycleAction,
    ) -> Result<bool, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "classify_operation_transition_idempotence".into(),
        ))
    }

    /// Register an operation while applying a caller-supplied generated
    /// admission limit for this registration.
    fn register_operation_with_admission_limit(
        &self,
        _spec: OperationSpec,
        _max_concurrent: Option<usize>,
    ) -> Result<(), OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "register_operation_with_admission_limit".into(),
        ))
    }

    /// Drain all completed operations from the registry, returning their outcomes.
    fn collect_completed(
        &self,
    ) -> Result<Vec<(OperationId, OperationTerminalOutcome)>, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported("collect_completed".into()))
    }

    /// Return the canonical completion feed, if this registry supports it.
    ///
    /// Runtime-backed registries return a feed handle that consumers (agent
    /// boundary, idle wake) use for cursor-based completion delivery.
    /// Returns `None` for registries that don't support the feed protocol.
    fn completion_feed(
        &self,
    ) -> Option<std::sync::Arc<dyn crate::completion_feed::CompletionFeed>> {
        None
    }

    /// Read the generated completion-consumer cursor for this registry.
    ///
    /// `Ok(None)` means this registry has no generated cursor authority.
    /// `Err(OpsLifecycleError::Internal(_))` means the cursor authority is
    /// corrupt (e.g. a poisoned registry lock) and must not be laundered into
    /// the `None`/no-authority meaning by callers.
    fn completion_cursor(
        &self,
        _consumer: CompletionCursorConsumer,
    ) -> Result<Option<crate::completion_feed::CompletionSeq>, OpsLifecycleError> {
        Ok(None)
    }

    /// Advance a completion-consumer cursor through generated authority.
    ///
    /// Runtime-backed registries update `projection` only after the generated
    /// transition emits the matching cursor-advanced effect. The projection is
    /// an epoch-local cache, never the source of cursor truth.
    fn advance_completion_cursor(
        &self,
        _consumer: CompletionCursorConsumer,
        _cursor: crate::completion_feed::CompletionSeq,
        _projection: Option<&EpochCursorState>,
    ) -> Result<crate::completion_feed::CompletionSeq, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "advance_completion_cursor".into(),
        ))
    }

    /// Register an authority-owned barrier wait and await its completion.
    ///
    /// Returns a [`WaitAllResult`] containing per-operation outcomes and an
    /// authority-owned obligation token. The runtime may host the async future,
    /// but wait completion truth comes from the registry authority emitting
    /// `WaitAllSatisfied`, not from shell watcher timing alone.
    fn wait_all(
        &self,
        _run_id: &RunId,
        _ids: &[OperationId],
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<WaitAllResult, OpsLifecycleError>> + Send + '_>,
    > {
        Box::pin(std::future::ready(Err(OpsLifecycleError::Unsupported(
            "wait_all".into(),
        ))))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn operation_kind_peer_expectation_matches_contract() {
        assert!(OperationKind::MobMemberChild.expects_peer_channel());
        assert!(!OperationKind::BackgroundToolOp.expects_peer_channel());
        assert!(!OperationKind::BackgroundToolCapacitySlot.expects_peer_channel());
        assert!(!OperationKind::DetachedJobWait.expects_peer_channel());
    }
}
