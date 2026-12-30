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
    /// The registry no longer takes the change, because the registration
    /// that owned it is no longer the session's. That is the answer of a
    /// registry whose owner was unregistered, and equally of one that was
    /// sealed when its registration was discarded or removed without an
    /// unregister; [`OpsLifecycleRegistry::owner_admission`] says which of
    /// the two it is ([`OpsOwnerAdmission::Retired`] or
    /// [`OpsOwnerAdmission::Sealed`]). Either way nothing was changed and
    /// nothing was stored.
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

/// Where a model boundary of one run lists job ends from, as the registry's
/// generated machine answers it
/// ([`OpsLifecycleRegistry::classify_completion_told_through`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompletionToldThrough {
    /// The asking run lists the completion-feed entries above this sequence:
    /// its own carry when it carries, and otherwise what completed runs have
    /// taken.
    pub cursor: crate::completion_feed::CompletionSeq,
    /// An entry above this sequence has been placed in no request before; an
    /// entry at or below it is told again.
    pub first_told_after: crate::completion_feed::CompletionSeq,
}

impl CompletionToldThrough {
    /// The answer of a registry's machine: `cursor` is where the asking run
    /// lists from, `first_told_after` the sequence above which no request has
    /// held an entry. The type is non-exhaustive, so a registry outside this
    /// crate builds its answer here.
    pub fn new(
        cursor: crate::completion_feed::CompletionSeq,
        first_told_after: crate::completion_feed::CompletionSeq,
    ) -> Self {
        Self {
            cursor,
            first_told_after,
        }
    }
}

/// What claiming the host event of one ended operation answered
/// ([`JobEndDeliveryLedger::claim_end_host_events`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EndHostEventClaim {
    /// No durable record stands behind the operation. The registration's own
    /// rule (an end is emitted when it is first told) decides, as it did
    /// before the ledger existed.
    NoRecord,
    /// The durable record held the event as not emitted and now holds it as
    /// emitted: the caller emits it.
    RecordedNow,
    /// The durable record already held the event as emitted, by this or by
    /// an earlier registration of the session: it is not emitted again.
    RecordedBefore,
    /// The record was written before this fact existed, or could not be
    /// read or written. Nothing is known of the event, and none is emitted
    /// on a guess.
    Unknown,
}

impl EndHostEventClaim {
    /// Whether the caller emits the end's host event.
    #[must_use]
    pub const fn emits(self) -> bool {
        matches!(self, Self::NoRecord | Self::RecordedNow)
    }
}

/// The durable job record behind one ended operation, as the ledger of job
/// end delivery answers it ([`JobEndDeliveryLedger::durable_jobs_behind`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DurableJobBehind {
    /// No durable job record stands behind the operation.
    NoRecord,
    /// The id of the durable job record behind the operation: the job's
    /// durable identity, the id its start receipt gave and its durable
    /// completion record names it by. No unload or restart changes it.
    Job(String),
    /// As [`Self::Job`], for a record whose own machine holds the job as
    /// ended because its worker was lost: the host that ran it stopped, and
    /// no worker reported for the job again. The answer is that typed state
    /// of the record; no word of the end is read for it.
    LostJob(String),
    /// The ledger could not read its records: whether a record stands behind
    /// the operation is not known.
    Unreadable,
}

/// The durable side of a job end's delivery to the session that owns it.
///
/// A session's operation registry lives as long as its registration: an
/// unload deletes it, and with it what the registration knew of the ends it
/// told. Two facts of an end must outlive that, and they are typed state of
/// the durable job record's own machine: whether the end's host event was
/// emitted, and whether a run of the agent that completed took the end. The
/// owner of the durable records implements this trait and installs it on
/// the registry ([`OpsLifecycleRegistry::install_job_end_delivery_ledger`]);
/// the agent's boundary and the completed-run commit reach it there.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait JobEndDeliveryLedger: Send + Sync {
    /// The durable job record behind each of `operations`, in order: one
    /// answer per operation. A read; nothing is recorded.
    ///
    /// The agent's boundary asks it for the ends it is about to tell when
    /// its transcript keeps a completion record or a notice an end could
    /// belong to, and matches by the job's id. The ids a registration holds
    /// for an operation do not outlive it; the record's id does, so an end
    /// whose record the transcript kept is not told a second time by a
    /// notice after an unload or a restart. An operation the ledger cannot
    /// answer for is `Unreadable`: the boundary then cannot match it to what
    /// the transcript keeps, and tells the end by its notice.
    ///
    /// A lost-worker end is answered as [`DurableJobBehind::LostJob`]. Where
    /// the transcript holds the recovery notice that names the job's process
    /// as still running and killed by recovery, that notice told the loss,
    /// and the boundary adds no job notice for the end beside it.
    async fn durable_jobs_behind(&self, operations: &[OperationId]) -> Vec<DurableJobBehind>;
    /// Claims the host event of each of `operations`, in order: one answer
    /// per operation. The record is written before the caller emits, so an
    /// end's event is emitted at most once, also across an unload or a
    /// restart of its session.
    async fn claim_end_host_events(&self, operations: &[OperationId]) -> Vec<EndHostEventClaim>;

    /// Records that a completed run took the ends of `operations`. A
    /// registration built later tells them to no run. A record that cannot
    /// be written leaves the end as not taken: it is told again, never lost.
    async fn record_ends_taken(&self, operations: &[OperationId]);

    /// Names the set of durable records this ledger answers for. The shell
    /// job manager's ledger names the realm its records are stored under.
    ///
    /// A registry keeps one ledger per name
    /// ([`OpsLifecycleRegistry::install_job_end_delivery_ledger`]): two
    /// owners of durable records can serve one session under different
    /// names (a host's own job route under the host's realm, the session's
    /// tools under the realm of the session's build), and each holds only
    /// the records of its own. The default is the empty name.
    fn record_scope(&self) -> String {
        String::new()
    }
}

/// The run `run_id` committed as completed: the registry takes the job ends
/// it carried ([`OpsLifecycleRegistry::commit_carried_completions`]), and
/// the ends that took are recorded at the registry's ledger of job end
/// delivery, when one is installed. Called by whoever commits the run, once,
/// after the commit.
///
/// The ledger is written after the registry's commit. A host that stops in
/// between reads those ends as not taken: they are told again, never lost.
///
/// The ends are named from the completion feed between the cursor before the
/// commit and the cursor after it. The feed's read window is bounded: an end
/// that the window dropped between the two cursors
/// ([`CompletionBatch::gap_after`](crate::completion_feed::CompletionBatch::gap_after))
/// can no longer be named, so it is not recorded as taken. A registration of
/// the session built later tells such an end again; its host event is still
/// claimed at its record and is not emitted a second time.
pub async fn take_carried_completions(
    registry: &dyn OpsLifecycleRegistry,
    run_id: &RunId,
    projection: Option<&EpochCursorState>,
) -> Result<Option<crate::completion_feed::CompletionSeq>, OpsLifecycleError> {
    let ledger = registry.job_end_delivery_ledger();
    let taken_before = match ledger {
        Some(_) => registry
            .completion_cursor(CompletionCursorConsumer::AgentApplied)?
            .unwrap_or(0),
        None => 0,
    };
    let advanced = registry.commit_carried_completions(run_id, projection)?;
    if let (Some(through), Some(ledger), Some(feed)) =
        (advanced, ledger, registry.completion_feed())
    {
        let batch = feed.list_since(taken_before);
        if let Some(gap) = batch.gap_after(taken_before) {
            // Not taken at the ledger, by the rule above: told again by a
            // later registration, never lost.
            tracing::debug!(
                taken_before = gap.requested_after_seq,
                dropped_through = gap.dropped_through,
                taken_through = through,
                "job ends dropped from the completion feed's window are not recorded as taken"
            );
        }
        let operations: Vec<OperationId> = batch
            .entries
            .iter()
            .filter(|entry| entry.seq <= through)
            .map(|entry| entry.operation_id.clone())
            .collect();
        if !operations.is_empty() {
            ledger.record_ends_taken(&operations).await;
        }
    }
    Ok(advanced)
}

/// Whether an operation registry is still the live lifecycle authority of
/// the owner session that holds it.
///
/// A registry stops being live authority in two typed ways. Canonical owner
/// teardown (unregister) terminalizes every operation and closes admission.
/// A seal closes it without terminal transitions, when the registration
/// leaves the session with no unregister: a ReloadRequired discard, a
/// predecessor settlement that removes the registration it published, an
/// archive that removes the one it recovered. A sealed registry's
/// non-terminal operations remain readable as that registration left them,
/// but the stored row is the authority and whichever registration the
/// session has next owns them, so callers must neither continue them nor
/// mutate them through the sealed registry: it refuses every change of an
/// operation with [`OpsLifecycleError::OwnerRetired`], as a retired one
/// does, and writes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpsOwnerAdmission {
    /// The owner registration is live: operations may be continued and
    /// transitioned through this registry.
    Open,
    /// The owner registration left its session without an unregister, and
    /// the registry was sealed: after the owner lost durable authority
    /// (ReloadRequired discard), or when a predecessor settlement or an
    /// archive removed the registration it had published. The registry
    /// keeps what it held, readable, and takes no change. The registration
    /// the session has next owns canonical terminalization of the
    /// operations left in it.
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
    /// A change of an operation that is refused with
    /// [`OpsLifecycleError::OwnerRetired`] was refused for one of the two
    /// answers other than [`OpsOwnerAdmission::Open`], and this says which.
    ///
    /// The default refuses explicitly: a registry that cannot observe its
    /// owner's admission state must not be reported as live.
    fn owner_admission(&self) -> Result<OpsOwnerAdmission, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported("owner_admission".into()))
    }
    /// Whether the reload of this registry's owner registration left the
    /// operation behind.
    ///
    /// A reload replaces a session's registration with one recovered from
    /// the stored row. An operation that had not ended in the replaced
    /// registration's registry, and that the registry of the registration
    /// in its place does not hold, was left: the replaced registry is
    /// sealed ([`OpsOwnerAdmission::Sealed`]) and takes no change of it, and
    /// its successor never had it, so nothing continues it and nothing ends
    /// it. The replaced registry answers `true` for such an operation from
    /// the moment the registration in its place can be read. A holder that
    /// kept the registry reads here that the operation went with the
    /// registration, and lets it go.
    ///
    /// `false` for an operation the successor holds, running or ended: it
    /// stands there, and its holder follows the successor. `false` too for
    /// an operation that had ended here, and for one this registry never
    /// held.
    ///
    /// The default answers `false`: a registry that records no reload has
    /// left nothing.
    fn operation_left_at_owner_reload(&self, _id: &OperationId) -> Result<bool, OpsLifecycleError> {
        Ok(false)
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

    /// Drain the completed operations from the registry, returning their
    /// outcomes.
    ///
    /// A registry may keep an ended operation in place and leave it out of
    /// the answer: the runtime's registry does so for a background job the
    /// session's own agent started whose end still owes the resume of the
    /// starting run's retained work (the same operations it keeps past its
    /// retention bound). Such an operation is drained by a later call, once
    /// its end has been taken or its delivery was refused.
    ///
    /// A drained operation's record is gone, and with it what the registry
    /// knew of the job the agent started on it. So an end that nothing holds
    /// (the starting run's work is not retained, or its delivery was
    /// refused) and that the runtime's wake has not yet taken is, after a
    /// drain, told as a notice only: it no longer continues the agent that
    /// started the job. The completion feed keeps the drained operation's
    /// entry.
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

    /// Where a model boundary of `run_id` lists job ends from.
    ///
    /// A job end is carried by a run when a boundary of that run places it
    /// in a request ([`Self::carry_completion_cursor`]) and taken only when
    /// that run commits as completed
    /// ([`Self::commit_carried_completions`]). The run that carries lists
    /// from its carry, so it is told each end once; every other run lists
    /// from the agent-applied cursor, so it is told each end no completed run
    /// has taken. The registry's generated machine answers.
    ///
    /// `Ok(None)`: this registry carries nothing. The boundary then lists
    /// from its own cursor and advances it directly
    /// ([`Self::advance_completion_cursor`]), which takes an end when it is
    /// placed in a request.
    fn classify_completion_told_through(
        &self,
        _run_id: &RunId,
    ) -> Result<Option<CompletionToldThrough>, OpsLifecycleError> {
        Ok(None)
    }

    /// Record that a model boundary of `run_id` placed the job ends through
    /// `cursor` in a request. Nothing is taken: the agent-applied cursor
    /// stays where it is until that run commits as completed. Answers the
    /// carried cursor after the carry.
    fn carry_completion_cursor(
        &self,
        _run_id: &RunId,
        _cursor: crate::completion_feed::CompletionSeq,
    ) -> Result<crate::completion_feed::CompletionSeq, OpsLifecycleError> {
        Err(OpsLifecycleError::Unsupported(
            "carry_completion_cursor".into(),
        ))
    }

    /// The run `run_id` committed as completed: the job ends it carried are
    /// taken. Called by whoever commits the run, once, after the commit. A
    /// run that failed, was cancelled or was rolled back calls nothing, so
    /// its ends are told to the next run.
    ///
    /// `Ok(Some(cursor))`: this run carried, and the agent-applied cursor is
    /// now `cursor` (`projection` is updated as
    /// [`Self::advance_completion_cursor`] updates it). `Ok(None)`: this run
    /// carried nothing, or another run has taken the carry over, or this
    /// registry carries nothing; no cursor moved.
    fn commit_carried_completions(
        &self,
        _run_id: &RunId,
        _projection: Option<&EpochCursorState>,
    ) -> Result<Option<crate::completion_feed::CompletionSeq>, OpsLifecycleError> {
        Ok(None)
    }

    /// Install a ledger of job end delivery for this registry's session.
    /// A handle, not a fact: the facts are typed state of the durable job
    /// records the ledger writes.
    ///
    /// A registry keeps one ledger per record scope
    /// ([`JobEndDeliveryLedger::record_scope`]): a ledger replaces the one
    /// installed before it under the same scope and leaves the ledgers of
    /// other scopes installed. The default keeps none.
    fn install_job_end_delivery_ledger(&self, _ledger: std::sync::Arc<dyn JobEndDeliveryLedger>) {}

    /// The ledger of job end delivery installed on this registry, if any.
    ///
    /// Where ledgers of several record scopes are installed, the answer
    /// puts each question to every one of them, and the one that holds a
    /// record of the operation answers for it.
    fn job_end_delivery_ledger(&self) -> Option<std::sync::Arc<dyn JobEndDeliveryLedger>> {
        None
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
