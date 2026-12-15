//! Shared provider-neutral coordinator for experimental GPT Live execution.
//!
//! Client-context delegation and Responses function bridging retain distinct
//! provider contracts, but both execute tool-bearing work on ordinary Mob
//! members. A Responses call waits for exact final-user transcript authority,
//! then persists a real durable fork of the channel-bound member and runs one
//! bounded child turn. The live endpoint itself never owns callback or effect
//! execution. ClientContext callers may explicitly borrow the existing member
//! instead; operation-scoped custody never confers member retirement authority.

use std::sync::Arc;

use meerkat::experimental_gpt_live::{
    ExperimentalGptLiveBridgeError, ExperimentalGptLiveControlObservation,
    ExperimentalGptLiveControlPlane, ExperimentalGptLiveNarrationDispatch,
    ExperimentalGptLiveResultDeliveryDispatch, ExperimentalLiveLifecycleObservationError,
    LiveDelegationResultAnnouncement,
};
use meerkat_core::exact_operation::ExactOperationIdentity;
use meerkat_core::ops::OperationId;
use meerkat_core::{
    FinalLiveUserTranscriptCommitEvidence, LiveHandoffInputProvenance, LiveHandoffReconciliation,
    LiveUserTurnCorrelation, OpaqueProviderCorrelation, ProvisionalLiveHandoff, SessionId,
};
use meerkat_live::{
    LiveSidebandDelegationRef, LiveSidebandObservation, LiveSidebandObservationKind,
    LiveSidebandTurnRef, ProviderWebrtcBinding,
};
use meerkat_mob::{
    AgentIdentity, BoundedResultSpec, DelegationCancellationHandle, DelegationExecutionError,
    DelegationExecutionHandle, DelegationExecutionRequest, DelegationExecutionService,
    DelegationMemberOptions, DelegationTerminalizedExecution, DelegationTurnTerminal,
    DurableBoundedMemberState, DurableBoundedWorkState, LiveBridgeExecutionSnapshot,
    LiveBridgeOperationTerminal, MobDeliveryIdentity, MobHandle, WorkOrigin, WorkSpec,
    render_bounded_delegation_task,
};
use meerkat_runtime::live_execution::{
    LiveBridgeExecutionTerminalReceipt, LiveBridgeOperationAdmission,
    LiveBridgeRecoveredSubmissionReceipt, LiveBridgeRecoveredTerminalReceipt,
    LiveBridgeSubmissionAttemptAuthority, LiveBridgeSubmissionAuthority,
    LiveBridgeSubmissionReceipt, LiveDelegationCancellationDirective,
    LiveDelegationCancellationOutcome, LiveDelegationExecutionAdmission,
    LiveDelegationNarrationKind, LiveDelegationRecoverySnapshot,
    LiveDelegationResultDeliveryAuthority, LiveDelegationResultDeliveryObservation,
    LiveDelegationResultDeliveryResolution, LiveDelegationResultReleaseAuthority,
    LiveDelegationRuntimeBinding, LiveDelegationWorkerOwnership, LiveDelegationWorkerTerminalKind,
    LiveHandoffReconciliationReceipt,
};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Provider window behind one client delegation: the executor request and
/// what the assistant said natively in the same window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LiveDelegationExecutorInput {
    /// Every user transcript delta since the previous
    /// `session.delegation.created` on the channel (or since open).
    pub(crate) request_transcript: String,
    /// Assistant transcript received in that window; empty when none.
    pub(crate) assistant_context: String,
}

/// Heading of the labelled context section in the executor task text.
pub(crate) const LIVE_DELEGATION_ASSISTANT_CONTEXT_HEADING: &str = "Assistant already generated on the call meanwhile (context only, not part of the request; \
     the user may not have heard all of it; do not repeat it, and treat anything it already \
     answered as answered):";

/// Preface of every voice request in the executor task text. The request is
/// a speech transcript, and transcription spells punctuation out, so a file
/// the user called "notes dot md" reached the worker as those words and was
/// written as `notes-dot-md` (S106).
///
/// Public so live end-to-end checks can strip it exactly instead of copying
/// its wording.
pub const LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE: &str = "The request below is a speech transcript of the user's voice: spoken punctuation in names \
     means the character (\"dot\" is \".\", \"slash\" is \"/\", \"underscore\" is \"_\"), so \
     \"notes dot md\" names the file notes.md.";

/// The one seam that turns a delegation's provider window into the worker's
/// task text. The request is the user transcript of the whole window; the
/// assistant's native output in that window is appended as a separately
/// labelled section so the worker can see what was already answered, and is
/// never merged into the request itself. The label says "generated", not
/// "said": after a barge-in the transcript can describe audio the user never
/// heard. The request is prefaced by [`LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE`].
pub(crate) fn delegation_request_text(input: &LiveDelegationExecutorInput) -> String {
    let request = input.request_transcript.trim();
    let context = input.assistant_context.trim();
    if context.is_empty() {
        return format!("{LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE}\n\n{request}");
    }
    format!(
        "{LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE}\n\n{request}\n\n{LIVE_DELEGATION_ASSISTANT_CONTEXT_HEADING}\n{context}"
    )
}
mod outcome_evidence;
mod peer_replies;
mod schedule;

use outcome_evidence::{LiveResponsesOriginalRequest, LiveResponsesOutcomeEvidence};
pub use outcome_evidence::{
    LiveResponsesOutcomeOwners, LiveResponsesOutcomeReceipt, LiveResponsesOutcomeSourceOwner,
    LiveResponsesOutcomeVerifier, SessionContextDestinationOwner,
};

/// Rows per page when reading a worker session's history for pending peer
/// requests at result release.
const AWAITING_PEER_HISTORY_PAGE: usize = 200;

use schedule::{
    LIVE_DELEGATION_CHANNEL_WORKER_CAP, VoiceWorkGraph, VoiceWorkItem, WorkItemCloseOutcome,
    WorkItemClosePhase, WorkItemDisposition, delegation_title_transcript,
    ended_without_answer_narration_text, fork_work_instructions, host_sentence_for_missing_answer,
    narration_text, narration_title, post_close_merge_text, post_close_request,
    task_after_failed_blockers, task_with_waited_results,
};

const LIVE_DELEGATION_RESULT_BYTES: usize = 16 * 1024;
/// Bounded attempts for post-close reconciliation steps that have no live
/// channel left to fence them; giving up is logged, never silent.
const POST_CLOSE_RECONCILE_ATTEMPTS: usize = 24;
/// Delay before a channel whose source member was mid-turn is offered the
/// queued delegation again.
const SOURCE_BUSY_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(3);
/// Delay before a delegation whose WorkGraph item refused the scheduler's
/// claim (a sibling fork linked it between read and claim, or the store was
/// briefly unavailable) is offered again.
const WORKGRAPH_START_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(250);
/// Bounded WorkGraph start attempts before an item that keeps refusing the
/// claim is retired and the failure is spoken.
const WORKGRAPH_START_ATTEMPTS: u32 = 8;

const LIVE_DELEGATION_CLEANUP_RETRY_DELAY: std::time::Duration =
    std::time::Duration::from_millis(25);
const LIVE_DELEGATION_CLEANUP_RETRY_MAX_DELAY: std::time::Duration =
    std::time::Duration::from_secs(1);
const LIVE_BRIDGE_EXECUTION_RESULT_DIGEST_DOMAIN: &[u8] =
    b"meerkat.live-bridge-execution-result.v1\0";
const LIVE_BRIDGE_SUBMISSION_OUTPUT_DIGEST_DOMAIN: &[u8] =
    b"meerkat.live-bridge-submission-output.v1\0";
const RESPONSES_RESTART_OBSERVE_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(50);
const CLIENT_CONTEXT_RESTART_OBSERVE_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(50);
const CLIENT_CONTEXT_RESTART_PASS_BOUND: std::time::Duration =
    std::time::Duration::from_millis(250);
const CLIENT_CONTEXT_RESTART_RETRY_DELAY: std::time::Duration =
    std::time::Duration::from_millis(25);
const CLIENT_CONTEXT_RESTART_RETRY_MAX_DELAY: std::time::Duration =
    std::time::Duration::from_secs(1);
/// How long a live channel's preparation waits for the startup ClientContext
/// restart inventory before it is refused. A dormant member never holds that
/// inventory back: only a Mob restore or an inventory read that keeps failing
/// reaches this bound.
const CLIENT_CONTEXT_RESTART_PREPARE_BOUND: std::time::Duration =
    std::time::Duration::from_secs(30);

type ActiveChannelKey = (SessionId, meerkat_core::LiveChannelId);

fn live_worker_failure_terminal(
    failure: &meerkat_mob::BoundedTurnFailure,
) -> LiveDelegationWorkerTerminalKind {
    match failure {
        meerkat_mob::BoundedTurnFailure::Cancelled { .. } => {
            LiveDelegationWorkerTerminalKind::Cancelled
        }
        // A graceful stop (or a store fence gap) ended the worker's turn in
        // this process: its input stays queued for the next start (or the
        // fence's re-acquire), or aged out before it ran. The turn did not
        // fail.
        meerkat_mob::BoundedTurnFailure::RequeuedAcrossStop { .. }
        | meerkat_mob::BoundedTurnFailure::RequeueExpired { .. } => {
            LiveDelegationWorkerTerminalKind::Cancelled
        }
        _ => LiveDelegationWorkerTerminalKind::Failed,
    }
}

/// Why a live delegation's executor did not start, as the voice channel
/// needs to know it.
///
/// `SourceBusy` is the one start failure a caller can act on truthfully (the
/// backing member was still mid-turn after the bounded wait; nothing was
/// forked); everything else is a failure. Narration keys off this type, not
/// off the rendered string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveDelegationStartFailure {
    /// The source member stayed mid-turn past the fork bound.
    SourceBusy {
        source_identity: AgentIdentity,
        waited_ms: u64,
    },
    /// Any other executor start failure, rendered.
    Failed(String),
}

impl LiveDelegationStartFailure {
    /// Stable kind label for logs and metrics.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::SourceBusy { .. } => "source_busy",
            Self::Failed(_) => "failed",
        }
    }
}

impl From<&DelegationExecutionError> for LiveDelegationStartFailure {
    fn from(error: &DelegationExecutionError) -> Self {
        match error {
            DelegationExecutionError::SourceBusy {
                source_identity,
                waited_ms,
            } => Self::SourceBusy {
                source_identity: source_identity.clone(),
                waited_ms: *waited_ms,
            },
            other => Self::Failed(other.to_string()),
        }
    }
}

impl std::fmt::Display for LiveDelegationStartFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SourceBusy {
                source_identity,
                waited_ms,
            } => write!(
                f,
                "source member {source_identity} was still mid-turn after {waited_ms} ms; the request was not started"
            ),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

/// Feature-owned execution placement for confirmed ClientContext delegations.
/// This never changes the chosen member's text model or build configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LiveDelegationExecutionPolicy {
    #[default]
    DurableFork,
    ExistingMember,
}

impl LiveDelegationExecutionPolicy {
    fn worker_identity(self, source: &AgentIdentity, operation: &OperationId) -> AgentIdentity {
        match self {
            Self::DurableFork => AgentIdentity::from(format!("live-delegation-{operation}")),
            Self::ExistingMember => source.clone(),
        }
    }

    fn worker_ownership(self) -> meerkat_runtime::live_execution::LiveDelegationWorkerOwnership {
        match self {
            Self::DurableFork => {
                meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::OwnedMember
            }
            Self::ExistingMember => {
                meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::ExistingMember
            }
        }
    }
}

fn live_bridge_execution_result_digest(terminal: &LiveBridgeOperationTerminal) -> Option<String> {
    terminal.output().map(|output| {
        let mut hasher = Sha256::new();
        hasher.update(LIVE_BRIDGE_EXECUTION_RESULT_DIGEST_DOMAIN);
        hasher.update((output.len() as u64).to_be_bytes());
        hasher.update(output.as_bytes());
        format!("sha256:{:x}", hasher.finalize())
    })
}

fn live_bridge_submission_output_digest(output: &str) -> Result<String, String> {
    if output.is_empty() {
        return Err("live bridge submission output must not be empty".to_string());
    }
    let mut hasher = Sha256::new();
    hasher.update(LIVE_BRIDGE_SUBMISSION_OUTPUT_DIGEST_DOMAIN);
    hasher.update((output.len() as u64).to_be_bytes());
    hasher.update(output.as_bytes());
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

fn live_bridge_admission_matches_current_owner(
    admission: &LiveBridgeOperationAdmission,
    current_binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    durable_identity: &AgentIdentity,
) -> bool {
    admission.binding() == current_binding
        && durable_identity.as_str() == admission.agent_identity()
        && admission.session_id() == current_binding.session_id()
}

/// One continuation of a user's utterance (speech after the provider created
/// the delegation at a pause mid-sentence) on its way to that delegation's
/// worker.
#[derive(Clone)]
struct PendingContinuation {
    provider_binding: ProviderWebrtcBinding,
    delegation: LiveSidebandDelegationRef,
    /// The item id the continuation's canonical user row commits under.
    continuation_id: String,
    transcript: String,
}

/// The steer text a delegation's worker receives for one continuation.
fn continuation_steer_text(transcript: &str) -> String {
    format!(
        "The user kept speaking after this request was sent. The rest of the same spoken \
         request (a speech transcript) follows; treat it as part of the request:\n{}",
        transcript.trim()
    )
}

fn continuation_digest(transcript: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(transcript.as_bytes()))
}

struct ActiveDelegation {
    retained: Arc<RetainedDelegation>,
    #[allow(
        dead_code,
        reason = "cancellation custody stays bound to the running worker"
    )]
    cancellation: DelegationCancellationHandle,
    #[allow(dead_code, reason = "the task owns its terminal realization")]
    task: JoinHandle<()>,
}

/// One admitted delegation between provider join and a worker slot: queued
/// (`Created`), or blocked behind WorkGraph dependencies awaiting requeue.
#[derive(Clone)]
struct PendingDelegation {
    provider_binding: ProviderWebrtcBinding,
    control: Arc<dyn ExperimentalGptLiveControlPlane>,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    provisional: ProvisionalLiveHandoff,
    runtime_binding: LiveDelegationRuntimeBinding,
    mob_handle: MobHandle,
    source_identity: AgentIdentity,
    delegation: LiveSidebandDelegationRef,
    /// The provider user turn that carried the request; its adapter key
    /// identifies the final transcript item at commit time.
    turn: LiveSidebandTurnRef,
    /// Provider-final transcript text, committed canonically at dispatch.
    /// This is the canonical user row and the provisional handoff; it never
    /// carries the composed executor text.
    final_transcript: String,
    /// Committed user rows the delegation re-presents (no user turn was open
    /// when it arrived); the commit verifies them instead of appending.
    represented_user_rows: Vec<meerkat_core::RepresentedLiveUserRow>,
    /// The provider window behind the delegation: `request_transcript` (the
    /// user-only window text) names the WorkGraph item and every narration;
    /// the composed `delegation_request_text` output is the fork's task.
    executor_input: LiveDelegationExecutorInput,
    /// Canonical commit evidence and its reconciliation once committed; a
    /// deferred item keeps them so a retry never commits twice.
    transcript: Option<ConfirmedTranscript>,
    workgraph: Option<VoiceWorkGraph>,
    work: Option<VoiceWorkItem>,
    title: String,
    /// The user's words for the request at the post-close bound
    /// ([`post_close_request`]): a result merged after the call closed is
    /// replayed under them, read-back request included.
    request: String,
    /// The machine holds the item as Blocked; dispatch requeues it first.
    blocked: bool,
    /// Returned to the queue after a busy source or a WorkGraph refusal;
    /// skipped by the pump until the retry clears the flag.
    deferred: bool,
    /// The Queued narration has been released for this item.
    queued_narrated: bool,
    /// Dispatch attempts that ended in a deferral.
    start_attempts: u32,
    waited_on: Vec<meerkat::WorkItemId>,
    /// Blockers that ended without completing, found by the pump; dispatch
    /// replaces the item and prefaces the task with them.
    failed_blockers: Vec<(meerkat::WorkItemId, String)>,
    /// Continuations a start of this request folded into its task under
    /// generated steer authority when that start then met a busy source:
    /// nothing ran with them, so their delivery is not recorded yet. The
    /// retry folds them again (each is one steer, authorized once) and
    /// records them delivered once a worker starts with them; a retired
    /// request records them not delivered.
    folded_steers: Vec<FoldedSteer>,
}

/// Canonical transcript commit evidence and its `Confirmed` reconciliation.
#[derive(Clone)]
struct ConfirmedTranscript {
    final_evidence: FinalLiveUserTranscriptCommitEvidence,
    reconciliation: LiveHandoffReconciliationReceipt,
}

/// Why a scheduled delegation did not start on this pass.
#[derive(Debug)]
enum ScheduledStartFailure {
    /// The source member stayed mid-turn past the bound, at the canonical
    /// transcript commit or at the fork. Nothing physical exists; the item
    /// is deferred and retried.
    SourceBusy {
        source_identity: AgentIdentity,
        waited_ms: u64,
    },
    /// The WorkGraph refused the scheduler's claim or replacement (a revision
    /// conflict with a sibling fork's link, or a transient store error). The
    /// item is deferred and retried a bounded number of times.
    WorkGraph(String),
    /// Any other start failure: the request is retired and spoken as failed.
    Failed(String),
}

impl From<LiveDelegationStartFailure> for ScheduledStartFailure {
    fn from(failure: LiveDelegationStartFailure) -> Self {
        match failure {
            LiveDelegationStartFailure::SourceBusy {
                source_identity,
                waited_ms,
            } => Self::SourceBusy {
                source_identity,
                waited_ms,
            },
            LiveDelegationStartFailure::Failed(message) => Self::Failed(message),
        }
    }
}

/// Per-channel schedule. Arrival order is kept; readiness comes from the
/// WorkGraph; the running set is bounded by the generated worker cap.
struct ChannelSchedule {
    queue: std::collections::VecDeque<OperationId>,
    running: std::collections::BTreeSet<OperationId>,
    pending: std::collections::HashMap<OperationId, PendingDelegation>,
    /// Serializes delegation-lane provider appends (narration and results):
    /// the provider accepts one delegation append in flight per session.
    append_lane: Arc<Mutex<()>>,
    /// Results of completed items on this channel, by item, so a worker
    /// restarted after waiting on them receives them verbatim.
    completed_results: std::collections::HashMap<meerkat::WorkItemId, (String, String)>,
    /// The channel closed. Its admitted delegations still start, run and
    /// settle on the operation's own retired channel, and it is dropped once
    /// nothing is queued or running on it. A worker's blocked hand-back
    /// follows the machine's settlement; one the machine still held Blocked
    /// when the close swept this schedule is cancelled, as the close cancels
    /// the blocked work it finds.
    closed: bool,
}

impl ChannelSchedule {
    fn new() -> Self {
        Self {
            queue: std::collections::VecDeque::new(),
            running: std::collections::BTreeSet::new(),
            pending: std::collections::HashMap::new(),
            append_lane: Arc::new(Mutex::new(())),
            completed_results: std::collections::HashMap::new(),
            closed: false,
        }
    }

    /// Whether `pending` waited on the work item of a delegation that is
    /// still running on this channel. The result it waited for is recorded
    /// when that delegation's terminal is realized, which can be after its
    /// item was closed as completed.
    fn waits_on_a_running_delegation(&self, pending: &PendingDelegation) -> bool {
        !pending.waited_on.is_empty()
            && self.running.iter().any(|running| {
                self.pending
                    .get(running)
                    .and_then(|entry| entry.work.as_ref())
                    .is_some_and(|work| pending.waited_on.contains(&work.id))
            })
    }
}

/// Drop a closed channel's schedule once nothing is queued or running on it.
fn drop_drained_closed_schedule(
    schedules: &mut std::collections::HashMap<ActiveChannelKey, ChannelSchedule>,
    channel_key: &ActiveChannelKey,
) {
    if schedules.get(channel_key).is_some_and(|schedule| {
        schedule.closed && schedule.queue.is_empty() && schedule.running.is_empty()
    }) {
        schedules.remove(channel_key);
    }
}

/// One continuation folded into a worker's task, with the generated steer
/// authority that admitted it.
type FoldedSteer = (
    meerkat_runtime::live_execution::LiveDelegationSteerAuthority,
    PendingContinuation,
);

/// A worker's task with the continuations folded into it, and the steer
/// authority of each, to reconcile once the continuation's row commits.
type FoldedContinuations = (String, Vec<FoldedSteer>);

/// Exact identity and transport needed to narrate one delegation's state.
struct NarrationSubject {
    runtime_binding: LiveDelegationRuntimeBinding,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    control: Arc<dyn ExperimentalGptLiveControlPlane>,
    delegation: LiveSidebandDelegationRef,
    title: String,
    lane: Arc<Mutex<()>>,
}

impl NarrationSubject {
    fn from_pending(pending: &PendingDelegation, lane: Arc<Mutex<()>>) -> Self {
        Self {
            runtime_binding: pending.runtime_binding.clone(),
            operation: pending.operation.clone(),
            control: Arc::clone(&pending.control),
            delegation: pending.delegation.clone(),
            title: pending.title.clone(),
            lane,
        }
    }

    fn from_retained(retained: &RetainedDelegation) -> Self {
        Self {
            runtime_binding: retained.runtime_binding.clone(),
            operation: retained.operation.clone(),
            control: Arc::clone(&retained.control),
            delegation: retained.delegation.clone(),
            title: retained.title.clone(),
            lane: Arc::clone(&retained.append_lane),
        }
    }
}

struct OwnedDelegationCleanup {
    binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    task: JoinHandle<()>,
}

struct OwnedResultRecovery {
    session_id: SessionId,
    channel_id: meerkat_core::LiveChannelId,
    cancellation: CancellationToken,
    task: JoinHandle<()>,
}

struct ActiveResponsesExecution {
    admission: Arc<LiveBridgeOperationAdmission>,
    delivery_fenced: Arc<std::sync::atomic::AtomicBool>,
    terminal_custody: Arc<Mutex<Option<PendingResponsesTerminalCustody>>>,
    _task: JoinHandle<()>,
}

struct PendingResponsesTerminalCustody {
    executor_terminal: DurableExecutorTerminalKind,
    bridge_terminal: LiveBridgeOperationTerminal,
    result_digest: Option<String>,
    retirement_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DurableExecutorTerminalKind {
    Completed,
    Failed,
}

fn accepted_terminal_blocks_operation_cancellation(
    custody: Option<&PendingResponsesTerminalCustody>,
) -> bool {
    custody.is_some()
}

fn fence_provider_delivery_for_accepted_terminal(
    custody: Option<&PendingResponsesTerminalCustody>,
    delivery_fenced: &std::sync::atomic::AtomicBool,
) -> bool {
    if !accepted_terminal_blocks_operation_cancellation(custody) {
        return false;
    }
    delivery_fenced.store(true, std::sync::atomic::Ordering::Release);
    true
}

fn provider_output_after_delivery_fence(
    terminal: LiveBridgeOperationTerminal,
    delivery_fenced: bool,
) -> Option<String> {
    if delivery_fenced {
        None
    } else {
        terminal.into_output()
    }
}

fn live_bridge_terminal_recording_retryable(error: &meerkat_runtime::RuntimeDriverError) -> bool {
    matches!(
        error,
        meerkat_runtime::RuntimeDriverError::NotReady { state }
            if *state != meerkat_runtime::RuntimeState::Destroyed
    ) || matches!(
        error,
        meerkat_runtime::RuntimeDriverError::RecoveryBackoff { .. }
    )
}

async fn record_live_bridge_terminal_with_typed_recovery<F, Fut>(
    mut record: F,
) -> Result<LiveBridgeExecutionTerminalReceipt, meerkat_runtime::RuntimeDriverError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<
            Output = Result<
                LiveBridgeExecutionTerminalReceipt,
                meerkat_runtime::RuntimeDriverError,
            >,
        >,
{
    let mut backoff = std::time::Duration::from_millis(5);
    loop {
        match record().await {
            Ok(receipt) => return Ok(receipt),
            Err(error) if live_bridge_terminal_recording_retryable(&error) => {
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_millis(250));
            }
            Err(error) => return Err(error),
        }
    }
}

async fn retry_responses_outcome_custody_step<T, E, F, Fut>(
    operation_id: &OperationId,
    shutdown: &CancellationToken,
    retry_step: &'static str,
    mut append: F,
) -> Option<T>
where
    E: std::fmt::Display,
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
{
    let mut retry_delay = LIVE_DELEGATION_CLEANUP_RETRY_DELAY;
    loop {
        let attempt = tokio::select! {
            () = shutdown.cancelled() => return None,
            result = append() => result,
        };
        match attempt {
            Ok(result) => return Some(result),
            Err(error) => {
                tracing::warn!(
                    %error,
                    %operation_id,
                    retry_step,
                    "durable executor terminal is preserved while append-only source-context projection remains pending"
                );
                tokio::select! {
                    () = shutdown.cancelled() => return None,
                    () = tokio::time::sleep(retry_delay) => {}
                }
                retry_delay = retry_delay
                    .saturating_mul(2)
                    .min(LIVE_DELEGATION_CLEANUP_RETRY_MAX_DELAY);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveBridgeRetirementDisposition {
    Retired,
    AlreadyAbsent,
    Unsettled,
    Shutdown,
}

async fn retire_live_bridge_operation_after_persisted_fact(
    runtime: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
    operation: &ExactOperationIdentity<meerkat_core::LiveBridgeOperationCorrelation>,
    shutdown: &CancellationToken,
) -> LiveBridgeRetirementDisposition {
    let mut retry_delay = LIVE_DELEGATION_CLEANUP_RETRY_DELAY;
    loop {
        let retirement = tokio::select! {
            () = shutdown.cancelled() => return LiveBridgeRetirementDisposition::Shutdown,
            result = runtime.retire_settled_live_bridge_operation(session_id, operation) => result,
        };
        match retirement {
            Ok(true) => return LiveBridgeRetirementDisposition::Retired,
            Ok(false) => return LiveBridgeRetirementDisposition::AlreadyAbsent,
            Err(meerkat_runtime::RuntimeDriverError::ValidationFailed { reason }) => {
                tracing::debug!(
                    %reason,
                    operation_id = %operation.operation_id(),
                    "live bridge operation retirement remains machine-ineligible"
                );
                return LiveBridgeRetirementDisposition::Unsettled;
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    operation_id = %operation.operation_id(),
                    "live bridge operation retirement reconciliation remains pending"
                );
                tokio::select! {
                    () = shutdown.cancelled() => return LiveBridgeRetirementDisposition::Shutdown,
                    () = tokio::time::sleep(retry_delay) => {}
                }
                retry_delay = retry_delay
                    .saturating_mul(2)
                    .min(LIVE_DELEGATION_CLEANUP_RETRY_MAX_DELAY);
            }
        }
    }
}

async fn reconcile_responses_retirement_custody(
    pending: &Mutex<PendingResponsesRetirementMap>,
    session_id: &SessionId,
    operation: &ExactOperationIdentity<meerkat_core::LiveBridgeOperationCorrelation>,
    disposition: LiveBridgeRetirementDisposition,
) {
    let operation_id = operation.operation_id().clone();
    let mut pending = pending.lock().await;
    match disposition {
        LiveBridgeRetirementDisposition::Unsettled => {
            pending.insert(operation_id, (session_id.clone(), operation.clone()));
        }
        LiveBridgeRetirementDisposition::Retired
        | LiveBridgeRetirementDisposition::AlreadyAbsent => {
            pending.remove(&operation_id);
        }
        LiveBridgeRetirementDisposition::Shutdown => {}
    }
}

async fn drive_responses_retirement_after_persisted_fact(
    runtime: &meerkat_runtime::MeerkatMachine,
    pending: &Mutex<PendingResponsesRetirementMap>,
    session_id: &SessionId,
    operation: &ExactOperationIdentity<meerkat_core::LiveBridgeOperationCorrelation>,
    shutdown: &CancellationToken,
) -> LiveBridgeRetirementDisposition {
    // Reserve retirement-only custody before asking generated authority. This
    // closes the race where channel-close settlement could happen between an
    // ineligible observation and insertion of the process-local retry anchor.
    reconcile_responses_retirement_custody(
        pending,
        session_id,
        operation,
        LiveBridgeRetirementDisposition::Unsettled,
    )
    .await;
    let disposition =
        retire_live_bridge_operation_after_persisted_fact(runtime, session_id, operation, shutdown)
            .await;
    reconcile_responses_retirement_custody(pending, session_id, operation, disposition).await;
    disposition
}

enum LiveBridgeTerminalCommit {
    Active(LiveBridgeExecutionTerminalReceipt),
    Revoked(LiveBridgeRecoveredTerminalReceipt),
}

async fn record_live_bridge_terminal_across_revocation(
    runtime: &meerkat_runtime::MeerkatMachine,
    admission: &LiveBridgeOperationAdmission,
    terminal: meerkat_core::MeerkatExecutionTerminal,
    result_digest: Option<&str>,
) -> Result<LiveBridgeTerminalCommit, meerkat_runtime::RuntimeDriverError> {
    let channel_id = admission.operation().domain_correlation().channel_id();
    if runtime
        .live_channel_is_active_for_session(admission.session_id(), channel_id)
        .await
    {
        match record_live_bridge_terminal_with_typed_recovery(|| {
            runtime.record_live_bridge_execution_terminal(admission, terminal, result_digest)
        })
        .await
        {
            Ok(receipt) => return Ok(LiveBridgeTerminalCommit::Active(receipt)),
            Err(error) => {
                if runtime
                    .live_channel_is_active_for_session(admission.session_id(), channel_id)
                    .await
                {
                    return Err(error);
                }
            }
        }
    }

    let snapshots = runtime
        .live_bridge_recovery_snapshots(admission.session_id())
        .await?;
    let snapshot = snapshots
        .iter()
        .find(|snapshot| snapshot.operation() == admission.operation())
        .ok_or_else(|| meerkat_runtime::RuntimeDriverError::ValidationFailed {
            reason: "revoked live bridge lost its durable operation snapshot".to_string(),
        })?;
    runtime
        .reconcile_revoked_live_bridge_execution_terminal(snapshot, terminal, result_digest)
        .await
        .map(LiveBridgeTerminalCommit::Revoked)
}

/// Re-read an already committed bridge snapshot through its owner just before
/// its outcome is appended. The terminal and result digest must still be the
/// ones the recovered executor produced; a snapshot read earlier is never
/// evidence on its own.
async fn revalidate_committed_responses_snapshot(
    runtime: &meerkat_runtime::MeerkatMachine,
    snapshot: &meerkat_runtime::live_execution::LiveBridgeRecoverySnapshot,
    terminal: meerkat_core::MeerkatExecutionTerminal,
    result_digest: Option<&str>,
) -> Result<LiveResponsesOutcomeEvidence, String> {
    let current = runtime
        .live_bridge_recovery_snapshots(snapshot.session_id())
        .await
        .map_err(|error| format!("committed bridge snapshot could not be re-read: {error}"))?
        .into_iter()
        .find(|current| current.operation() == snapshot.operation())
        .ok_or_else(|| "committed bridge snapshot is no longer present".to_string())?;
    if current.terminal() != Some(terminal) || current.result_digest() != result_digest {
        return Err(
            "committed bridge snapshot changed before its outcome was appended".to_string(),
        );
    }
    LiveResponsesOutcomeEvidence::validated_snapshot(current)
        .map_err(|error| format!("committed bridge snapshot is not outcome evidence: {error}"))
}

struct PreparedResponsesExecution {
    admission: Arc<LiveBridgeOperationAdmission>,
    mob_handle: meerkat_mob::MobHandle,
    source_identity: AgentIdentity,
    semantic_request: String,
    completion: oneshot::Sender<Result<ExperimentalLiveBridgeExecutionCompletion, String>>,
}

type PreparedResponsesMap = std::collections::HashMap<OperationId, PreparedResponsesExecution>;
type ActiveResponsesMap = std::collections::HashMap<OperationId, ActiveResponsesExecution>;
type PendingResponsesRetirementMap = std::collections::HashMap<
    OperationId,
    (
        SessionId,
        ExactOperationIdentity<meerkat_core::LiveBridgeOperationCorrelation>,
    ),
>;

struct ResponsesProjectionShutdown {
    cancellation: CancellationToken,
}

impl Drop for ResponsesProjectionShutdown {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

fn responses_executor_task(semantic_request: &str) -> String {
    render_bounded_delegation_task(semantic_request)
}

fn responses_executor_outcome_receipt(
    operation_id: &OperationId,
    terminal: DurableExecutorTerminalKind,
    output: Option<&str>,
) -> String {
    match (terminal, output) {
        (DurableExecutorTerminalKind::Completed, Some(output)) => format!(
            "MEERKAT_LIVE_EXECUTOR_OUTCOME_V1\nThe delegated executor completed for operation {operation_id}. Its loose best-effort completion report follows:\n\n{output}"
        ),
        (DurableExecutorTerminalKind::Completed, None) => format!(
            "MEERKAT_LIVE_EXECUTOR_OUTCOME_V1\nThe delegated executor completed for operation {operation_id} without a text report."
        ),
        (DurableExecutorTerminalKind::Failed, _) => format!(
            "MEERKAT_LIVE_EXECUTOR_OUTCOME_V1\nThe delegated executor failed for operation {operation_id}."
        ),
    }
}

/// Why a LiveResponses outcome append did not run. Every variant keeps the
/// committed executor terminal; the outcome stays pending and is never
/// claimed as projected. Only `Transient` is retried: a native refusal, an
/// unavailable authorization and a rejected request each settle once.
#[derive(Debug, thiserror::Error)]
enum LiveResponsesOutcomeAppendError {
    /// The original work's control facts are not bound on a governed runtime.
    #[error("governed outcome append is unavailable: {0}")]
    Unavailable(&'static str),
    /// Native admission refused, was unavailable, or could not record its
    /// observation, whether raised here or returned by the session service.
    #[error(transparent)]
    Authorization(meerkat_core::OperationAuthorizationError),
    /// The service rejected the append for a reason a retry cannot change.
    #[error(transparent)]
    Rejected(meerkat_core::service::SessionControlError),
    /// A transient service condition; the same append may be retried.
    #[error(transparent)]
    Transient(meerkat_core::service::SessionControlError),
    /// The operation's original work binding could not be read for an
    /// infrastructure reason that may clear (the runtime not ready, recovering
    /// or busy, store I/O); the same append may be retried. An absent,
    /// malformed or refused binding is `Unavailable` instead.
    #[error(transparent)]
    BindingTransient(meerkat_runtime::live_execution::LiveBridgeOutcomeBindingError),
}

impl LiveResponsesOutcomeAppendError {
    /// Only transient conditions are retried; everything else settles once.
    fn is_retryable(&self) -> bool {
        matches!(self, Self::Transient(_) | Self::BindingTransient(_))
    }

    /// Keep the runtime's classification of a binding failure.
    fn from_binding(
        error: meerkat_runtime::live_execution::LiveBridgeOutcomeBindingError,
        unavailable: &'static str,
    ) -> Self {
        use meerkat_runtime::live_execution::LiveBridgeOutcomeBindingError as B;
        match error {
            B::Unavailable(_) => Self::Unavailable(unavailable),
            B::Transient(_) => Self::BindingTransient(error),
        }
    }
}

impl From<meerkat_core::OperationAuthorizationError> for LiveResponsesOutcomeAppendError {
    fn from(error: meerkat_core::OperationAuthorizationError) -> Self {
        Self::Authorization(error)
    }
}

impl From<meerkat_core::service::SessionControlError> for LiveResponsesOutcomeAppendError {
    /// Classify at the service-result boundary without losing the native
    /// authorization error.
    fn from(error: meerkat_core::service::SessionControlError) -> Self {
        use meerkat_core::service::SessionControlError;
        match error {
            SessionControlError::Authorization(error) => Self::Authorization(error),
            SessionControlError::Session(ref session) if session_error_is_transient(session) => {
                Self::Transient(error)
            }
            // A review refusal has no pending state and is never resent.
            SessionControlError::Review(_)
            | SessionControlError::Session(_)
            | SessionControlError::InvalidRequest { .. }
            | SessionControlError::Conflict { .. } => Self::Rejected(error),
        }
    }
}

/// Whether a session error may clear without any change to the append: the
/// runtime or session is momentarily busy, unavailable or held for recovery.
/// Every other error (a deleted destination, a refused recovery, an
/// unsupported or disabled capability, a fence conflict, a store that refuses
/// the session) settles once.
fn session_error_is_transient(error: &meerkat_core::service::SessionError) -> bool {
    use meerkat_core::service::SessionError;
    match error {
        SessionError::WithSettlementFailures { error, .. } => session_error_is_transient(error),
        // A host store that refuses the session's scope answers an attempt
        // made again in place the same: resending cannot clear it. The store
        // serves a poisoned scope again only once its writer holds the fence
        // again, and a quarantined scope or a lost realm only after a reopen.
        SessionError::Store(source)
            if source
                .downcast_ref::<meerkat_runtime::store::RuntimeStoreError>()
                .is_some_and(meerkat_runtime::store::RuntimeStoreError::is_refused_until_reopen) =>
        {
            false
        }
        SessionError::RuntimeUnavailable { .. }
        | SessionError::Busy { .. }
        | SessionError::Store(_)
        | SessionError::ExternalWriteFenceBackoff { .. }
        | SessionError::DurableTailHeldForRecovery { .. }
        // The session's hosting claim clears once it can be taken.
        | SessionError::HostingUnavailable { .. } => true,
        SessionError::NotFound { .. }
        | SessionError::PersistenceDisabled
        | SessionError::CompactionDisabled
        | SessionError::NotRunning { .. }
        | SessionError::DurableTailRecoveryRefused { .. }
        | SessionError::DurableEvidenceQuarantined { .. }
        | SessionError::WholeBlobAuditedEndpointDivergence { .. }
        | SessionError::Agent(_)
        | SessionError::FailedWithData { .. }
        | SessionError::CapabilityUnavailable(_)
        | SessionError::Unsupported(_)
        // A fork the host's instruction policy refused stays refused until
        // a new request changes the policy or the source.
        | SessionError::ForkInstructionRefused(_)
        | SessionError::ExternalWriteFenceConflict { .. }
        // Another owner hosts the destination; restart reconcile re-drives
        // the append from the recovery snapshot, never a hosting poll.
        | SessionError::ServedElsewhere { .. } => false,
    }
}

/// How one live-path outcome projection ended.
#[derive(Debug)]
enum LiveResponsesOutcomeProjection {
    /// The outcome was appended and its machine outcome receipt recorded.
    Projected,
    /// The append settled without projection (a native refusal, an
    /// unavailable authorization or a rejected request). Nothing was retried
    /// and no outcome receipt was recorded; the committed terminal stays.
    Settled(LiveResponsesOutcomeAppendError),
    /// Projection shutdown cancelled the attempt.
    Shutdown,
}

/// Append one outcome and then record its machine outcome receipt. Only a
/// transient append failure is retried; any other failure settles once,
/// before the receipt step, so the outcome is never marked projected.
async fn project_live_responses_outcome<A, AFut, R, RFut>(
    operation_id: &OperationId,
    shutdown: &CancellationToken,
    mut append: A,
    record_outcome_receipt: R,
) -> LiveResponsesOutcomeProjection
where
    A: FnMut() -> AFut,
    AFut: std::future::Future<
            Output = Result<
                meerkat_core::AppendSystemContextResult,
                LiveResponsesOutcomeAppendError,
            >,
        >,
    R: FnMut() -> RFut,
    RFut: std::future::Future<Output = Result<(), meerkat_runtime::RuntimeDriverError>>,
{
    let appended = retry_responses_outcome_custody_step(
        operation_id,
        shutdown,
        "source-context-append",
        || {
            let attempt = append();
            async move {
                match attempt.await {
                    Ok(status) => Ok(Ok(status)),
                    Err(retryable) if retryable.is_retryable() => Err(retryable),
                    Err(settled) => Ok(Err(settled)),
                }
            }
        },
    )
    .await;
    let Some(appended) = appended else {
        return LiveResponsesOutcomeProjection::Shutdown;
    };
    if let Err(settled) = appended {
        return LiveResponsesOutcomeProjection::Settled(settled);
    }
    match retry_responses_outcome_custody_step(
        operation_id,
        shutdown,
        "machine-outcome-receipt",
        record_outcome_receipt,
    )
    .await
    {
        Some(()) => LiveResponsesOutcomeProjection::Projected,
        None => LiveResponsesOutcomeProjection::Shutdown,
    }
}

/// How one LiveResponses outcome append runs on this runtime.
enum LiveResponsesOutcomeRoute {
    /// No native work authorization host is installed on this runtime.
    Plain(meerkat_core::service::AppendSystemContextRequest),
    /// A host is installed: the append is authenticated, with the evidence as
    /// its process receipt.
    Authenticated(Arc<meerkat_core::service::SystemContextControlRequest>),
}

/// Build the append for the chosen profile: `None` (an ungoverned operation on
/// a runtime without a host) is the legacy plain append; governed facts give
/// an authenticated control carrying the receipt. The profile is decided by
/// [`live_responses_outcome_profile`], never here, and a refused
/// authenticated append never falls back to a plain one.
fn route_live_responses_outcome(
    runtime: &Arc<meerkat_runtime::MeerkatMachine>,
    session_id: &meerkat_core::SessionId,
    request: meerkat_core::service::AppendSystemContextRequest,
    evidence: LiveResponsesOutcomeEvidence,
    governed: Option<outcome_evidence::LiveResponsesGovernedFacts>,
) -> Result<LiveResponsesOutcomeRoute, LiveResponsesOutcomeAppendError> {
    let Some(governed) = governed else {
        return Ok(LiveResponsesOutcomeRoute::Plain(request));
    };
    let receipt = Arc::new(outcome_evidence::LiveResponsesOutcomeReceipt::new(
        Arc::clone(runtime),
        &request,
        evidence,
        &governed,
    )?);
    Ok(LiveResponsesOutcomeRoute::Authenticated(
        meerkat_core::service::SystemContextControlRequest::from_trusted_ingress(
            session_id.clone(),
            request,
            governed.facts,
            receipt,
        )?,
    ))
}

/// Whether an outcome append is governed, from the operation's recorded
/// original work binding and this runtime's installed host:
/// - no binding, no host: the legacy plain append (`Ok(false)`);
/// - a binding and a host: governed (`Ok(true)`);
/// - a binding but no host: a local refusal (`Unavailable`), settled once by
///   the caller like any other unavailable outcome; a governed operation is
///   never downgraded to a plain append;
/// - no binding but a host: a local refusal (`Unavailable`); a legacy or
///   ungoverned operation is no authority for a governed append.
fn live_responses_outcome_profile(
    recorded: bool,
    host_installed: bool,
) -> Result<bool, LiveResponsesOutcomeAppendError> {
    match (recorded, host_installed) {
        (false, false) => Ok(false),
        (true, true) => Ok(true),
        (true, false) => Err(LiveResponsesOutcomeAppendError::Unavailable(
            "a governed operation's owner is not installed",
        )),
        (false, true) => Err(LiveResponsesOutcomeAppendError::Unavailable(
            "the operation has no original work binding on a governed runtime",
        )),
    }
}

/// Append one LiveResponses outcome with its owner-issued evidence, on the
/// route [`route_live_responses_outcome`] chooses.
async fn append_live_responses_outcome(
    runtime: &Arc<meerkat_runtime::MeerkatMachine>,
    session_service: &dyn meerkat_mob::MobSessionService,
    session_id: &meerkat_core::SessionId,
    request: meerkat_core::service::AppendSystemContextRequest,
    evidence: LiveResponsesOutcomeEvidence,
    owners: Option<&LiveResponsesOutcomeOwners>,
) -> Result<meerkat_core::AppendSystemContextResult, LiveResponsesOutcomeAppendError> {
    let recorded = runtime
        .live_bridge_operation_has_original_work(session_id, evidence.operation())
        .await
        .map_err(|error| {
            LiveResponsesOutcomeAppendError::from_binding(
                error,
                "the bridge operation is absent or does not match",
            )
        })?;
    let governed = if live_responses_outcome_profile(
        recorded,
        runtime.has_native_work_authorization_host(),
    )? {
        Some(
            outcome_evidence::resolve_live_responses_governed_facts(
                runtime,
                owners,
                session_id,
                evidence.operation(),
            )
            .await?,
        )
    } else {
        None
    };
    match route_live_responses_outcome(runtime, session_id, request, evidence, governed)? {
        LiveResponsesOutcomeRoute::Plain(request) => Ok(session_service
            .append_system_context(session_id, request)
            .await?),
        LiveResponsesOutcomeRoute::Authenticated(control) => Ok(session_service
            .append_authenticated_system_context(control)
            .await?),
    }
}

/// The outcome append for one delegated operation. Its idempotency key makes a
/// replay after restart a duplicate of the same append.
fn responses_outcome_append_request(
    operation_id: &OperationId,
    terminal: DurableExecutorTerminalKind,
    output: Option<&str>,
) -> meerkat_core::service::AppendSystemContextRequest {
    meerkat_core::service::AppendSystemContextRequest {
        content: meerkat_core::lifecycle::run_primitive::CoreRenderable::text(
            responses_executor_outcome_receipt(operation_id, terminal, output),
        ),
        source: Some(responses_outcome_source(operation_id)),
        idempotency_key: Some(responses_outcome_idempotency_key(operation_id)),
    }
}

fn responses_outcome_source(operation_id: &OperationId) -> String {
    format!("gpt-live-responses:{operation_id}")
}

fn responses_outcome_idempotency_key(operation_id: &OperationId) -> String {
    format!("gpt-live-responses-outcome:{operation_id}")
}

/// Independent Meerkat execution completion. This carries no provider send
/// authority. The coordinator separately attempts an idempotent append-only
/// outcome receipt on the canonical source session.
pub struct ExperimentalLiveBridgeExecutionCompletion {
    terminal: LiveBridgeExecutionTerminalReceipt,
    output: Option<String>,
}

/// A retire answered with a typed in-progress (the budget elapsed while the
/// process-owned saga keeps running) or not-yet-admitted state: the
/// retirement is still settling, not broken.
fn retirement_still_settling(error: &meerkat_mob::MobError) -> bool {
    error.is_retirement_in_progress()
        || matches!(
            error,
            meerkat_mob::MobError::MemberRetirementAdmissionPending { .. }
        )
}

/// Read-only restart reconciliation outcome for one durable Responses bridge
/// operation. This carries no provider send or work admission authority.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExperimentalResponsesRestartDisposition {
    NoExecutorBeforeFinalInput,
    InFlight,
    OutcomeProjected { completed: bool },
    Broken { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentalResponsesRestartReport {
    operation_id: OperationId,
    disposition: ExperimentalResponsesRestartDisposition,
}

/// Restart reconciliation outcome for one durable ClientContext executor.
///
/// This report carries no provider output or work-admission authority.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExperimentalClientContextRestartDisposition {
    InFlight,
    Reconciled {
        completed: bool,
    },
    AlreadyReconciled,
    Broken {
        reason: String,
    },
    /// The source member's session has no runtime registration in this
    /// process: the member is dormant again (its materialization was
    /// released). The operation stays in the session's durable machine state
    /// and is observed again once the member is materialized; observing it
    /// never wakes the member.
    SourceUnmaterialized,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentalClientContextRestartReport {
    operation_id: OperationId,
    disposition: ExperimentalClientContextRestartDisposition,
}

impl ExperimentalClientContextRestartReport {
    #[must_use]
    pub fn operation_id(&self) -> &OperationId {
        &self.operation_id
    }

    #[must_use]
    pub fn disposition(&self) -> &ExperimentalClientContextRestartDisposition {
        &self.disposition
    }
}

impl ExperimentalResponsesRestartReport {
    #[must_use]
    pub fn operation_id(&self) -> &OperationId {
        &self.operation_id
    }

    #[must_use]
    pub fn disposition(&self) -> &ExperimentalResponsesRestartDisposition {
        &self.disposition
    }
}

impl ExperimentalLiveBridgeExecutionCompletion {
    #[must_use]
    pub fn terminal(&self) -> &LiveBridgeExecutionTerminalReceipt {
        &self.terminal
    }

    #[must_use]
    pub fn output(&self) -> Option<&str> {
        self.output.as_deref()
    }

    #[must_use]
    pub fn into_output(self) -> Option<String> {
        self.output
    }
}

/// One coordinator-owned accepted Responses execution. Dropping this waiter
/// does not drop operation custody; channel cancellation still reaches the
/// exact background task.
pub struct ExperimentalLiveBridgeExecutionWaiter {
    operation_id: OperationId,
    completion: oneshot::Receiver<Result<ExperimentalLiveBridgeExecutionCompletion, String>>,
}

impl ExperimentalLiveBridgeExecutionWaiter {
    #[must_use]
    pub fn operation_id(&self) -> &OperationId {
        &self.operation_id
    }

    pub async fn await_completion(
        self,
    ) -> Result<ExperimentalLiveBridgeExecutionCompletion, String> {
        self.completion
            .await
            .map_err(|_| "live bridge execution completion owner stopped".to_string())?
    }
}

async fn cancel_and_settle_result_recovery(recovery: OwnedResultRecovery) {
    recovery.cancellation.cancel();
    let _ = recovery.task.await;
}

async fn await_result_recovery_attempt_or_shutdown<T>(
    cancellation: CancellationToken,
    attempt: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        () = cancellation.cancelled() => None,
        result = attempt => Some(result),
    }
}

/// A std mutex guard that survives poisoning: the guarded maps hold plain
/// bookkeeping that stays consistent across a panicked holder.
fn lock_unpoisoned<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct RetainedDelegation {
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    provisional: ProvisionalLiveHandoff,
    runtime_binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    admission: LiveDelegationExecutionAdmission,
    delegation: LiveSidebandDelegationRef,
    control: Arc<dyn ExperimentalGptLiveControlPlane>,
    result: Mutex<RetainedDelegationResult>,
    /// WorkGraph item this worker holds, absent in degraded serial mode.
    work: Option<VoiceWorkItem>,
    workgraph: Option<VoiceWorkGraph>,
    title: String,
    /// The user's words for the request at the post-close bound: the title
    /// a post-close merge records for the reopened channel's replay.
    request: String,
    append_lane: Arc<Mutex<()>>,
    /// Source mob handle for post-close merging and owned-child retirement.
    mob_handle: Option<MobHandle>,
    source_identity: AgentIdentity,
    /// The last authorized steer still waiting for this worker's next model
    /// boundary. Each new steer's delivery awaits it, so one delegation's
    /// continuations reach its worker in observation order without the
    /// channel's observation loop waiting for any boundary. The worker's
    /// terminal joins the chain ([`RetainedDelegation::join_steer_deliveries`]).
    steer_delivery_chain: std::sync::Mutex<SteerDeliveryChain>,
    /// Cancelled when the result's channel closes. A release attempt that has
    /// not dispatched yet (it may be waiting on the bootstrap barrier or the
    /// delegation lane) observes it and returns
    /// [`ResultReleaseOutcome::ClosedBeforeDispatch`], so the close never
    /// waits on a result that can no longer be delivered.
    close_signal: CancellationToken,
    /// When this worker's terminal was observed: the origin of the INFO
    /// timing lines on the way from the terminal to the provider's result
    /// acknowledgement. Diagnostics only; nothing decides on it.
    terminal_observed_at: std::sync::OnceLock<tokio::time::Instant>,
}

/// What one release attempt of a retained result came to. Every outcome is
/// handled by the caller: none is a silent no-op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResultReleaseOutcome {
    /// The result reached its delivery resolution (delivered, ambiguous, or
    /// interrupted by close) and its retained entry was settled.
    Settled,
    /// The channel closed before the result was dispatched: it never crossed
    /// the provider boundary, and the closer merges it into the source.
    ClosedBeforeDispatch,
    /// Another attempt holds this result's delivery reservation and owns its
    /// outcome.
    ReservationHeld,
    /// The result is not releasable yet, for the named reason.
    NotReady(&'static str),
}

/// The pending steer deliveries of one delegation, closed once the worker's
/// terminal has joined them.
#[derive(Default)]
struct SteerDeliveryChain {
    last: Option<JoinHandle<SteerDeliveryOutcome>>,
    closed: bool,
}

impl SteerDeliveryChain {
    /// Whether the worker's terminal has joined (and closed) the chain.
    fn is_closed(&self) -> bool {
        self.closed
    }

    /// Run `delivery` after the previously chained one (FIFO), holding the
    /// mob state's stand-down until it ends. The caller checks
    /// [`Self::is_closed`] under the same lock first.
    fn push<F>(&mut self, hold: crate::state_tasks::StateHold, delivery: F)
    where
        F: std::future::Future<Output = SteerDeliveryOutcome> + Send + 'static,
    {
        let previous = self.last.take();
        self.last = Some(tokio::spawn(async move {
            let _hold = hold;
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            delivery.await
        }));
    }

    /// Close the chain and hand back its last delivery to join: every
    /// earlier one finishes before it.
    fn close(&mut self) -> Option<JoinHandle<SteerDeliveryOutcome>> {
        self.closed = true;
        self.last.take()
    }
}

/// What became of one authorized steer. A delivery waits for the worker's
/// next model boundary and the runtime reports `NotDelivered` once the
/// worker's run ends, so every outcome is reached by the worker's terminal at
/// the latest. A steer still pending when the channel closes keeps going: the
/// worker outlives the channel (its result merges into the source member
/// after close), so the continuation the user spoke still reaches it or
/// misses its run, and is never torn mid-receipt by a cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SteerDeliveryOutcome {
    /// The continuation reached the worker's model request at this boundary.
    Delivered { boundary_sequence: u64 },
    /// The worker's run ended (or its attachment was replaced) first; the
    /// continuation stays an ordinary turn.
    MissedRun,
    /// The continuation had no deliverable context or the runtime faulted.
    Failed,
}

impl RetainedDelegation {
    /// Mark the worker's terminal as observed now (first call wins).
    fn mark_terminal_observed(&self) {
        let _ = self.terminal_observed_at.set(tokio::time::Instant::now());
    }

    /// Milliseconds since the worker's terminal was observed, for the timing
    /// lines; absent for a result this process did not see terminate.
    fn elapsed_since_terminal_ms(&self) -> Option<u64> {
        self.terminal_observed_at
            .get()
            .map(|at| u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX))
    }

    /// Wait for every steer this delegation authorized. Called once the
    /// worker's run is terminal, when each pending delivery resolves as
    /// `MissedRun` at the latest. Returns the last delivery's outcome.
    async fn join_steer_deliveries(&self) -> Option<SteerDeliveryOutcome> {
        let last = {
            let mut chain = self
                .steer_delivery_chain
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // No steer is chained after the terminal: a continuation arriving
            // now is an ordinary turn (see `deliver_continuation`).
            chain.close()
        }?;
        match last.await {
            Ok(outcome) => Some(outcome),
            Err(error) => {
                tracing::warn!(%error, operation_id = %self.operation.operation_id(), "steer delivery task ended without an outcome");
                Some(SteerDeliveryOutcome::Failed)
            }
        }
    }
}

/// One ownership-preserving handoff of an exact bounded result to the exact
/// provider delegation that requested it. The result is the executor's own
/// bounded answer. In one case it is not the executor's text: a worker that
/// closed its work item as completed and ended its turn without an answer
/// gave none, and the host sentence that stands in for it is the result
/// ([`WorkerTurnWithoutAnswer::HostSentenceStandsIn`]). The carrier
/// deliberately performs no normalization or interpretation of either:
/// machine authorization binds the result before this mechanical dispatch
/// seam.
struct ExactDelegationResultProjection<Authority> {
    authority: Authority,
    delegation: LiveSidebandDelegationRef,
    result_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExactDelegationResultProjectionEvidence {
    delegation_ref_digest: String,
    result_digest: String,
}

impl<Authority> ExactDelegationResultProjection<Authority> {
    fn new(
        authority: Authority,
        delegation: LiveSidebandDelegationRef,
        result_text: String,
    ) -> Self {
        Self {
            authority,
            delegation,
            result_text,
        }
    }

    async fn dispatch<Output, Release, ReleaseFuture>(
        self,
        release: Release,
    ) -> (Output, ExactDelegationResultProjectionEvidence)
    where
        Release: FnOnce(Authority, LiveSidebandDelegationRef, String) -> ReleaseFuture,
        ReleaseFuture: std::future::Future<Output = Output>,
    {
        let evidence = ExactDelegationResultProjectionEvidence {
            delegation_ref_digest: format!(
                "sha256:{:x}",
                Sha256::digest(self.delegation.adapter_key().as_bytes())
            ),
            result_digest: format!("sha256:{:x}", Sha256::digest(self.result_text.as_bytes())),
        };
        let output = release(self.authority, self.delegation, self.result_text).await;
        (output, evidence)
    }
}

#[derive(Default)]
struct RetainedDelegationResult {
    /// The machine authorized this delegation's finished notice (#1820): it
    /// is not asked again, whatever the notice's delivery.
    finished_noted: bool,
    /// Steered continuations whose canonical commit did not confirm the
    /// steered text (a material conflict, or never committed); surfaced when
    /// the result is released.
    unconfirmed_continuations: usize,
    reconciliation: Option<LiveHandoffReconciliationReceipt>,
    /// The result to release: the worker's bounded answer, or the host
    /// sentence that stands in for an answer the worker did not give
    /// ([`WorkerTurnWithoutAnswer::HostSentenceStandsIn`]).
    result_text: Option<String>,
    /// The session the worker's completed turn ran in (see
    /// [`RealizedDelegationTerminal::worker_session`]).
    worker_session: Option<SessionId>,
    release_authority: Option<LiveDelegationResultReleaseAuthority>,
    delivery_authority: Option<LiveDelegationResultDeliveryAuthority>,
    terminal_ineligible: bool,
    delivery_reservation: Option<ResultDeliveryReservation>,
    /// A result dispatch reached the provider boundary (delivered or
    /// ambiguous). A closed channel merges only results that never crossed.
    dispatch_crossed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResultDeliveryReservation(uuid::Uuid);

impl RetainedDelegationResult {
    fn reserve_delivery(&mut self) -> Option<ResultDeliveryReservation> {
        if self.terminal_ineligible || self.delivery_reservation.is_some() {
            return None;
        }
        let reservation = ResultDeliveryReservation(uuid::Uuid::new_v4());
        self.delivery_reservation = Some(reservation);
        Some(reservation)
    }

    fn release_delivery(&mut self, reservation: ResultDeliveryReservation) {
        if self.delivery_reservation == Some(reservation) {
            self.delivery_reservation = None;
        }
    }
}

enum StartedDelegationTaskCommand {
    Run,
    CleanupAfterStartPublicationFailure,
}

async fn await_started_delegation_task_command(
    receiver: oneshot::Receiver<StartedDelegationTaskCommand>,
) -> StartedDelegationTaskCommand {
    receiver
        .await
        .unwrap_or(StartedDelegationTaskCommand::CleanupAfterStartPublicationFailure)
}

struct ActiveProviderTurn {
    authority: meerkat_runtime::meerkat_machine::LiveProviderTurnStartedAuthority,
}

type CompletedDelegationTurnKey = (SessionId, meerkat_core::LiveChannelId, String);

#[derive(Clone)]
struct CompletedDelegationTurn {
    authority: meerkat_runtime::meerkat_machine::LiveProviderTurnFinishedAuthority,
    operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
    provisional: ProvisionalLiveHandoff,
    runtime_binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    delegation_ref: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundChannelPhase {
    Prepared,
    Running,
    StopRequested,
    Stopped,
}

struct BoundChannelCustody {
    binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    cancellation: CancellationToken,
    completion: Arc<tokio::sync::Notify>,
    phase: BoundChannelPhase,
}

type BoundChannelMap = Arc<Mutex<std::collections::HashMap<ActiveChannelKey, BoundChannelCustody>>>;

fn provider_binding_from_runtime(
    binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
) -> ProviderWebrtcBinding {
    ProviderWebrtcBinding::new(
        binding.channel_id().clone(),
        binding.session_id().clone(),
        meerkat_live::LiveRuntimeBindingGeneration::new(binding.generation()),
        meerkat_live::LiveRuntimeBindingFence::new(binding.fence_token()),
    )
}

async fn reserve_bound_channel(
    bound_channels: &BoundChannelMap,
    binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
) -> Result<(), String> {
    let key = (binding.session_id().clone(), binding.channel_id().clone());
    let mut channels = bound_channels.lock().await;
    if let Some(existing) = channels.get(&key) {
        if existing.binding != binding {
            return Err(
                "experimental live channel retains a different runtime incarnation".to_string(),
            );
        }
        if existing.phase != BoundChannelPhase::Stopped {
            return Err("experimental live control binding is already prepared".to_string());
        }
    }
    channels.insert(
        key,
        BoundChannelCustody {
            binding,
            cancellation: CancellationToken::new(),
            completion: Arc::new(tokio::sync::Notify::new()),
            phase: BoundChannelPhase::Prepared,
        },
    );
    Ok(())
}

async fn begin_bound_channel_run(
    bound_channels: &BoundChannelMap,
    binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
) -> Option<CancellationToken> {
    let key = (binding.session_id().clone(), binding.channel_id().clone());
    let mut channels = bound_channels.lock().await;
    let custody = channels.get_mut(&key)?;
    if custody.binding != *binding || custody.phase != BoundChannelPhase::Prepared {
        return None;
    }
    custody.phase = BoundChannelPhase::Running;
    Some(custody.cancellation.clone())
}

async fn finish_bound_channel_run(
    bound_channels: &BoundChannelMap,
    binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
) {
    let key = (binding.session_id().clone(), binding.channel_id().clone());
    let completion = {
        let mut channels = bound_channels.lock().await;
        let Some(custody) = channels.get_mut(&key) else {
            return;
        };
        if custody.binding != *binding {
            return;
        }
        custody.phase = BoundChannelPhase::Stopped;
        Arc::clone(&custody.completion)
    };
    completion.notify_waiters();
}

async fn release_bound_channel(
    bound_channels: &BoundChannelMap,
    binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
) -> Result<(), String> {
    let key = (binding.session_id().clone(), binding.channel_id().clone());
    let (cancellation, completion) = {
        let mut channels = bound_channels.lock().await;
        let Some(custody) = channels.get_mut(&key) else {
            return Ok(());
        };
        if custody.binding != *binding {
            return Err(
                "experimental live deactivation does not match the bound runtime incarnation"
                    .to_string(),
            );
        }
        match custody.phase {
            BoundChannelPhase::Prepared => {
                channels.remove(&key);
                return Ok(());
            }
            BoundChannelPhase::Running => custody.phase = BoundChannelPhase::StopRequested,
            BoundChannelPhase::StopRequested => {}
            BoundChannelPhase::Stopped => {
                channels.remove(&key);
                return Ok(());
            }
        }
        (
            custody.cancellation.clone(),
            Arc::clone(&custody.completion),
        )
    };
    cancellation.cancel();
    loop {
        let completed = completion.notified();
        tokio::pin!(completed);
        completed.as_mut().enable();
        let stopped = bound_channels.lock().await.get(&key).is_none_or(|custody| {
            custody.binding == *binding && custody.phase == BoundChannelPhase::Stopped
        });
        if stopped {
            break;
        }
        completed.await;
    }
    let mut channels = bound_channels.lock().await;
    if channels.get(&key).is_some_and(|custody| {
        custody.binding == *binding && custody.phase == BoundChannelPhase::Stopped
    }) {
        channels.remove(&key);
    }
    Ok(())
}

/// One coordinator per RPC host. Channel actors are fenced by the exact
/// provider binding. Every client delegation becomes an item in the mob's
/// shared WorkGraph; up to the generated per-channel worker cap run at once,
/// the rest wait in arrival order until the WorkGraph reports them ready.
#[derive(Clone)]
pub struct ExperimentalLiveDelegationCoordinator {
    runtime: Arc<meerkat_runtime::MeerkatMachine>,
    mobs: Arc<crate::MobMcpState>,
    execution_policy: LiveDelegationExecutionPolicy,
    /// Owner seams for governed LiveResponses outcome appends, installed by
    /// the composing host. `None`: a governed append is typed Unavailable.
    responses_outcome_owners: Option<LiveResponsesOutcomeOwners>,
    responses_projection_shutdown: Arc<ResponsesProjectionShutdown>,
    responses_prepared: Arc<Mutex<PreparedResponsesMap>>,
    responses_active: Arc<Mutex<ActiveResponsesMap>>,
    responses_pending_retirements: Arc<Mutex<PendingResponsesRetirementMap>>,
    active: Arc<Mutex<std::collections::HashMap<OperationId, ActiveDelegation>>>,
    schedules: Arc<Mutex<std::collections::HashMap<ActiveChannelKey, ChannelSchedule>>>,
    retained: Arc<Mutex<std::collections::HashMap<OperationId, Arc<RetainedDelegation>>>>,
    /// Owned workers still running when their voice channel closed, with the
    /// canonical session the channel served, until their retained entry is
    /// removed (terminal realized; a completed result is merged first).
    running_after_close:
        Arc<std::sync::Mutex<std::collections::HashMap<OperationId, meerkat_core::SessionId>>>,
    /// Post-close results being merged into their source member, with the
    /// session, until the merge turn reaches its terminal.
    merges_awaiting_commit:
        Arc<std::sync::Mutex<std::collections::HashMap<OperationId, meerkat_core::SessionId>>>,
    /// Utterance continuations for delegations still queued for a worker,
    /// delivered once the worker starts.
    pending_continuations: Arc<Mutex<Vec<PendingContinuation>>>,
    failed_start_cleanups:
        Arc<Mutex<std::collections::HashMap<OperationId, OwnedDelegationCleanup>>>,
    result_delivery_tasks: Arc<Mutex<std::collections::HashMap<OperationId, JoinHandle<()>>>>,
    pending_result_recoveries: Arc<
        Mutex<
            std::collections::HashMap<
                OperationId,
                meerkat_runtime::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
            >,
        >,
    >,
    result_recovery_tasks: Arc<Mutex<std::collections::HashMap<OperationId, OwnedResultRecovery>>>,
    // User-input custody is channel-serial. Assistant output custody is
    // independently frozen by provider turn ref in `MeerkatMachine`, so a
    // later user turn may barge in without replacing the interrupted
    // assistant turn's interaction.
    active_user_turns: Arc<Mutex<std::collections::HashMap<ActiveChannelKey, ActiveProviderTurn>>>,
    completed_delegation_turns:
        Arc<Mutex<std::collections::HashMap<CompletedDelegationTurnKey, CompletedDelegationTurn>>>,
    bound_channels: BoundChannelMap,
    client_context_restart_reconciler_armed: Arc<std::sync::atomic::AtomicBool>,
    client_context_restart_inventory_ready: Arc<ClientContextRestartInventoryReady>,
    /// Test observation of every report a ClientContext restart pass
    /// returned, in order.
    #[cfg(test)]
    client_context_restart_observations:
        Arc<std::sync::Mutex<Vec<ExperimentalClientContextRestartReport>>>,
    /// Test observation of every result routed to the post-close merge, as
    /// (operation id, result text).
    #[cfg(test)]
    post_close_merges: Arc<std::sync::Mutex<Vec<(String, String)>>>,
    /// Test stand-in for the worker session's pending peer requests read at
    /// release (`peer_replies::awaiting_peer_replies`, unit-tested on its
    /// own rows): `Some` answers every release with these members.
    #[cfg(test)]
    awaiting_peer_replies_for_test: Arc<std::sync::Mutex<Option<Vec<String>>>>,
    /// Test gate on the next deferred WorkGraph close: `(entered, resume)`.
    #[cfg(test)]
    deferred_close_gate_for_test:
        Arc<std::sync::Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>>,
    /// Test gate on the schedule pump's next WorkGraph readiness read:
    /// `(entered, resume)`.
    #[cfg(test)]
    pump_readiness_gate_for_test:
        Arc<std::sync::Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>>,
    /// Test gate on the next scheduled start, entered once the pump has taken
    /// the item off its queue (it is running, not yet retained):
    /// `(entered, resume)`.
    #[cfg(test)]
    start_gate_for_test:
        Arc<std::sync::Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>>,
    /// Test stand-in for a busy source member at the fork cut: this many
    /// next worker starts end as the executor's `SourceBusy` once their
    /// worker-start authority was granted, before anything physical starts.
    #[cfg(test)]
    source_busy_starts_for_test: Arc<std::sync::atomic::AtomicUsize>,
    /// Test stand-in for an executor start failure other than a busy source:
    /// this many next worker starts end as a failed spawn once their
    /// worker-start authority was granted, before anything physical starts.
    #[cfg(test)]
    failed_starts_for_test: Arc<std::sync::atomic::AtomicUsize>,
    /// Test gate on the next worker terminal's realization, entered once it
    /// read the machine's settlement and before it takes the schedule lock:
    /// `(entered, resume)`.
    #[cfg(test)]
    realization_lock_gate_for_test:
        Arc<std::sync::Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>>,
    /// Test stand-in for the machine's answer to the reports that an
    /// authorized worker start did not start.
    #[cfg(test)]
    start_report_faults_for_test: Arc<StartReportFaultsForTest>,
    /// Test gate on the lifecycle seam's next delegation admission, entered
    /// once the seam read its started turn and before the machine admits the
    /// delegation: `(entered, resume)`.
    #[cfg(test)]
    delegation_admission_gate_for_test:
        Arc<std::sync::Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>>,
    /// Test gate on the lifecycle seam's next completed-turn custody, entered
    /// once the machine admitted the delegation and before the seam records
    /// its custody: `(entered with the admitted operation, resume)`.
    #[cfg(test)]
    delegation_custody_gate_for_test:
        Arc<std::sync::Mutex<Option<(oneshot::Sender<OperationId>, oneshot::Receiver<()>)>>>,
}

/// Test stand-in for the machine's answer to a report that an authorized
/// worker start did not start: `transient` next reports fail with a
/// mechanical error first, then every report is refused while `refused`
/// holds. `reports` counts every report.
#[cfg(test)]
#[derive(Default)]
struct StartReportFaultsForTest {
    transient: std::sync::atomic::AtomicUsize,
    refused: std::sync::atomic::AtomicBool,
    reports: std::sync::atomic::AtomicUsize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClientContextRestartInventoryEntry {
    session_id: SessionId,
    operation_id: OperationId,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ClientContextRestartInventory {
    entries: Vec<ClientContextRestartInventoryEntry>,
    /// Member sessions the capture did not read: MeerkatMachine holds no
    /// registration for them in this process. Their members are seated but
    /// not materialized (dormant under lazy restore, an identity whose first
    /// wake is deferred, a released materialization), and reading them is
    /// never a reason to wake them. Their ClientContext operations stay in
    /// the sessions' durable machine state and are captured, exactly once,
    /// when MeerkatMachine holds the session registered again: by the
    /// reconciler once the member is materialized, or by the preparation of
    /// the first live channel on the session, whichever comes first.
    deferred: Vec<SessionId>,
}

impl ClientContextRestartInventory {
    #[cfg(test)]
    fn contains(&self, session_id: &SessionId, operation_id: &OperationId) -> bool {
        self.entries
            .iter()
            .any(|entry| &entry.session_id == session_id && &entry.operation_id == operation_id)
    }

    #[cfg(test)]
    fn defers(&self, session_id: &SessionId) -> bool {
        self.deferred.contains(session_id)
    }
}

/// The ClientContext restart inventory of one coordinator.
///
/// A session's inventory is fixed before this coordinator can prepare its
/// first live channel on it, so an operation admitted on a new channel is
/// never taken for one a previous process left. The startup capture fixes it
/// for every member session MeerkatMachine holds registered, then releases
/// channel preparation ([`Self::publish_startup_inventory`]). Each session
/// it deferred is fixed under the ledger lock, once, by whichever captures it
/// first: the reconciler once the member is materialized, or the preparation
/// of a channel on the session ([`Self::capture_deferred`]).
#[derive(Default)]
struct ClientContextRestartInventoryReady {
    ready: std::sync::atomic::AtomicBool,
    changed: tokio::sync::Notify,
    deferred: tokio::sync::Mutex<ClientContextRestartDeferredLedger>,
    /// A channel's preparation captured a deferred session; its operations
    /// wait in the ledger. The permit it stores wakes a reconciler that was
    /// not waiting yet.
    deferred_captured: tokio::sync::Notify,
}

#[derive(Default)]
struct ClientContextRestartDeferredLedger {
    /// Deferred sessions nothing captured yet. Every member a lazy restore
    /// leaves dormant is here, and each attachment checks them all, so one
    /// lookup must not scan the rest.
    pending: std::collections::BTreeSet<SessionId>,
    /// Operations of captured deferred sessions the reconciler has not
    /// taken yet.
    captured: Vec<ClientContextRestartInventoryEntry>,
}

/// What [`ClientContextRestartInventoryReady::capture_deferred`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientContextRestartDeferredCapture {
    /// The session is not deferred: the startup capture read it, a capture
    /// took it since, or it was no member session at the startup capture.
    NotDeferred,
    /// The session is deferred and MeerkatMachine still holds no
    /// registration for it: nothing was read.
    Unregistered,
    /// The session was captured now, with this many operations.
    Captured { operations: usize },
}

/// Why restart reconciliation refused a live channel's preparation. The
/// activation seam carries it as text; its kind is decided here.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ClientContextRestartPrepareRefusal {
    /// The startup inventory was not captured within the bound: a Mob restore
    /// or an inventory read keeps failing, and the reconciler warns with its
    /// cause. Nothing was prepared; a later open can succeed.
    InventoryPending { waited: std::time::Duration },
    /// The startup capture deferred the session and it cannot be captured
    /// now. Nothing was prepared.
    DeferredSessionUnavailable {
        session_id: SessionId,
        reason: String,
    },
}

impl std::fmt::Display for ClientContextRestartPrepareRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InventoryPending { waited } => write!(
                f,
                "live channel preparation refused: the ClientContext restart inventory was not captured within {} ms (a Mob restore or an inventory read keeps failing)",
                waited.as_millis()
            ),
            Self::DeferredSessionUnavailable { session_id, reason } => write!(
                f,
                "live channel preparation refused: the ClientContext restart inventory of session {session_id} cannot be captured: {reason}"
            ),
        }
    }
}

impl ClientContextRestartInventoryReady {
    fn mark_ready(&self) {
        self.ready.store(true, std::sync::atomic::Ordering::Release);
        self.changed.notify_waiters();
    }

    fn is_ready(&self) -> bool {
        self.ready.load(std::sync::atomic::Ordering::Acquire)
    }

    async fn wait(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.is_ready() {
                return;
            }
            changed.await;
        }
    }

    /// [`Self::wait`] for at most `bound`, refused typed past it.
    async fn wait_bounded(
        &self,
        bound: std::time::Duration,
    ) -> Result<(), ClientContextRestartPrepareRefusal> {
        tokio::time::timeout(bound, self.wait())
            .await
            .map_err(|_| ClientContextRestartPrepareRefusal::InventoryPending { waited: bound })
    }

    /// Record the sessions the startup capture deferred, then release channel
    /// preparation.
    async fn publish_startup_inventory(&self, deferred: Vec<SessionId>) {
        self.deferred.lock().await.pending = deferred.into_iter().collect();
        self.mark_ready();
    }

    async fn deferred_sessions(&self) -> Vec<SessionId> {
        self.deferred.lock().await.pending.iter().cloned().collect()
    }

    #[cfg(test)]
    async fn has_deferred_sessions(&self) -> bool {
        !self.deferred.lock().await.pending.is_empty()
    }

    #[cfg(test)]
    async fn take_captured(&self) -> Vec<ClientContextRestartInventoryEntry> {
        self.take_captured_and_pending().await.0
    }

    /// Take the operations captured since the last take, and whether a
    /// deferred session is still pending, under one lock. Read apart, a
    /// capture between the two reads would be left behind by a reconciler
    /// that took nothing and then found nothing pending.
    async fn take_captured_and_pending(&self) -> (Vec<ClientContextRestartInventoryEntry>, bool) {
        let mut ledger = self.deferred.lock().await;
        (
            std::mem::take(&mut ledger.captured),
            !ledger.pending.is_empty(),
        )
    }

    /// Capture `session_id` if the startup capture deferred it and nothing
    /// captured it since: at most once per coordinator. The session is read
    /// only while MeerkatMachine holds it registered, and under the ledger
    /// lock, so the reconciler and a channel's preparation never both capture
    /// it, and no channel is prepared on it before it is captured.
    async fn capture_deferred<R>(
        &self,
        owner: &R,
        session_id: &SessionId,
    ) -> Result<ClientContextRestartDeferredCapture, String>
    where
        R: ClientContextRestartRecoveryOwner + ?Sized,
    {
        let mut ledger = self.deferred.lock().await;
        if !ledger.pending.contains(session_id) {
            return Ok(ClientContextRestartDeferredCapture::NotDeferred);
        }
        let Some(entries) = owner
            .capture_registered_client_context_session(session_id)
            .await?
        else {
            return Ok(ClientContextRestartDeferredCapture::Unregistered);
        };
        ledger.pending.remove(session_id);
        let operations = entries.len();
        ledger.captured.extend(entries);
        Ok(ClientContextRestartDeferredCapture::Captured { operations })
    }

    /// [`Self::capture_deferred`] by the preparation of a live channel on
    /// `session_id`. The operations it captures wait in the ledger for the
    /// reconciler, so a capture wakes the reconciler's wait, or its next one.
    async fn capture_deferred_before_channel<R>(
        &self,
        owner: &R,
        session_id: &SessionId,
    ) -> Result<ClientContextRestartDeferredCapture, String>
    where
        R: ClientContextRestartRecoveryOwner + ?Sized,
    {
        let capture = self.capture_deferred(owner, session_id).await;
        if matches!(
            capture,
            Ok(ClientContextRestartDeferredCapture::Captured { .. })
        ) {
            self.deferred_captured.notify_one();
        }
        capture
    }
}

/// The log level of one failure of a retried restart-reconciliation step.
/// The first failure of a streak and each failure whose count is a power of
/// two warn; the others are debug records. A step that keeps failing warns
/// ever more rarely, at a cadence its failure count sets, not the clock.
#[derive(Debug, Default)]
struct RetryWarning {
    failures: u64,
}

impl RetryWarning {
    /// Count one failure; `true` when it warns.
    fn failed(&mut self) -> bool {
        self.failures = self.failures.saturating_add(1);
        self.failures.is_power_of_two()
    }

    fn reset(&mut self) {
        self.failures = 0;
    }

    /// Log one failure of `step` at the level [`Self::failed`] decides.
    fn log(&mut self, step: &'static str, error: &str) {
        if self.failed() {
            tracing::warn!(error, attempts = self.failures, "{step}");
        } else {
            tracing::debug!(error, attempts = self.failures, "{step}");
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ClientContextRestartReconcileTiming {
    observation_bound: std::time::Duration,
    in_flight_delay: std::time::Duration,
    retry_delay: std::time::Duration,
    retry_max_delay: std::time::Duration,
}

impl ClientContextRestartReconcileTiming {
    const SHIPPING: Self = Self {
        observation_bound: CLIENT_CONTEXT_RESTART_PASS_BOUND,
        in_flight_delay: CLIENT_CONTEXT_RESTART_OBSERVE_INTERVAL,
        retry_delay: CLIENT_CONTEXT_RESTART_RETRY_DELAY,
        retry_max_delay: CLIENT_CONTEXT_RESTART_RETRY_MAX_DELAY,
    };
}

#[async_trait::async_trait]
trait ClientContextRestartRecoveryOwner: Send + Sync {
    async fn force_mob_restore(&self) -> Result<(), String>;

    /// The startup capture: the operations of every member session
    /// MeerkatMachine holds registered, and, deferred, every member session
    /// it holds no registration for. It never reads a deferred session and
    /// never wakes a member.
    async fn capture_client_context_restart_inventory(
        &self,
    ) -> Result<ClientContextRestartInventory, String>;

    /// The operations of one member session, read only while MeerkatMachine
    /// holds it registered: `None` when it holds no registration for it,
    /// before the read or after it (a release raced the read).
    async fn capture_registered_client_context_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<ClientContextRestartInventoryEntry>>, String>;

    async fn observe_client_context_restart_pass(
        &self,
        inventory: &ClientContextRestartInventory,
        observation_bound: std::time::Duration,
    ) -> Result<Vec<ExperimentalClientContextRestartReport>, String>;

    /// MeerkatMachine's notice of each session whose executor attachment
    /// becomes serving: the materialization (wake) of a member. The
    /// reconciler keeps it while it waits; it holds no reference to the
    /// coordinator, and it closes when MeerkatMachine is gone.
    fn session_attachments(&self) -> tokio::sync::watch::Receiver<u64>;
}

async fn run_client_context_restart_reconciler<R>(
    owner: std::sync::Weak<R>,
    inventory_ready: Arc<ClientContextRestartInventoryReady>,
    timing: ClientContextRestartReconcileTiming,
) where
    R: ClientContextRestartRecoveryOwner + ?Sized + 'static,
{
    let mut retry_delay = timing.retry_delay;
    let mut restore_warning = RetryWarning::default();
    loop {
        let Some(current_owner) = owner.upgrade() else {
            return;
        };
        let restore = current_owner.force_mob_restore().await;
        drop(current_owner);
        match restore {
            Ok(()) => break,
            Err(error) => {
                restore_warning.log(
                    "ClientContext restart reconciliation could not restore Mob state",
                    &error,
                );
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay.saturating_mul(2).min(timing.retry_max_delay);
            }
        }
    }

    // A member session without a runtime registration (a dormant member) is
    // deferred, never read: the capture does not fail on it and wakes
    // nothing.
    retry_delay = timing.retry_delay;
    let mut capture_warning = RetryWarning::default();
    let ClientContextRestartInventory {
        mut entries,
        deferred,
    } = loop {
        let Some(current_owner) = owner.upgrade() else {
            return;
        };
        let capture = current_owner
            .capture_client_context_restart_inventory()
            .await;
        drop(current_owner);
        match capture {
            Ok(inventory) => break inventory,
            Err(error) => {
                capture_warning.log(
                    "ClientContext restart inventory capture remains pending",
                    &error,
                );
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay.saturating_mul(2).min(timing.retry_max_delay);
            }
        }
    };
    if !deferred.is_empty() {
        tracing::debug!(
            deferred_sessions = deferred.len(),
            "ClientContext restart inventory deferred the member sessions without a runtime registration until their members are materialized"
        );
    }
    inventory_ready.publish_startup_inventory(deferred).await;

    // Subscribed before the deferred sessions are first checked below, so a
    // member materialized after that check still wakes the wait.
    let Some(current_owner) = owner.upgrade() else {
        return;
    };
    let mut attachments = current_owner.session_attachments();
    drop(current_owner);
    let mut deferred_warning = RetryWarning::default();
    let mut scan_warning = RetryWarning::default();
    let mut capture_retry_delay = timing.retry_delay;
    retry_delay = timing.retry_delay;
    // The deferred sessions are checked now, and then again only after a
    // serving attachment (a member may have been materialized) or a failed
    // capture: never on the in-flight interval of the operations observed.
    let mut check_deferred = true;
    loop {
        // A deferred session MeerkatMachine holds registered again (its
        // member was materialized) is captured here, once; the preparation
        // of a channel on it may have captured it first. The check sees every
        // attachment committed before it: an attachment is committed after
        // its session's registration.
        let mut capture_failed = false;
        if check_deferred {
            check_deferred = false;
            attachments.mark_unchanged();
            let deferred = inventory_ready.deferred_sessions().await;
            if !deferred.is_empty() {
                let Some(current_owner) = owner.upgrade() else {
                    return;
                };
                let mut failure = None;
                for session_id in &deferred {
                    match inventory_ready
                        .capture_deferred(&*current_owner, session_id)
                        .await
                    {
                        Ok(ClientContextRestartDeferredCapture::Captured { operations }) => {
                            tracing::debug!(
                                %session_id,
                                operations,
                                "ClientContext restart inventory captured a deferred member session once its member was materialized"
                            );
                        }
                        Ok(_) => {}
                        Err(error) => failure = Some(error),
                    }
                }
                drop(current_owner);
                match failure {
                    Some(error) => {
                        capture_failed = true;
                        deferred_warning.log(
                            "ClientContext restart capture of a materialized member session remains pending",
                            &error,
                        );
                    }
                    None => {
                        deferred_warning.reset();
                        capture_retry_delay = timing.retry_delay;
                    }
                }
            }
        }
        // Taken in one step with the pending check, so an operation a
        // channel's preparation captured is never left behind.
        let (taken, deferred_left) = inventory_ready.take_captured_and_pending().await;
        entries.extend(taken);

        let mut in_flight = false;
        let mut scan_failed = false;
        if !entries.is_empty() {
            let Some(current_owner) = owner.upgrade() else {
                return;
            };
            let pass = current_owner
                .observe_client_context_restart_pass(
                    &ClientContextRestartInventory {
                        entries: entries.clone(),
                        deferred: Vec::new(),
                    },
                    timing.observation_bound,
                )
                .await;
            drop(current_owner);
            match pass {
                Ok(reports) => {
                    scan_warning.reset();
                    retry_delay = timing.retry_delay;
                    for report in &reports {
                        if matches!(
                            report.disposition(),
                            ExperimentalClientContextRestartDisposition::Broken { .. }
                        ) {
                            tracing::warn!(
                                operation_id = %report.operation_id(),
                                disposition_reason = "durable_client_context_recovery_broken",
                                "ClientContext restart reconciliation stopped with durable recovery debt"
                            );
                        }
                    }
                    in_flight = reports.iter().any(|report| {
                        matches!(
                            report.disposition(),
                            ExperimentalClientContextRestartDisposition::InFlight
                        )
                    });
                    // An operation still in flight is observed again after
                    // the in-flight delay, one whose source member is dormant
                    // again once a member is materialized; every other one is
                    // settled.
                    entries.retain(|entry| {
                        reports.iter().any(|report| {
                            report.operation_id() == &entry.operation_id
                                && matches!(
                                    report.disposition(),
                                    ExperimentalClientContextRestartDisposition::InFlight
                                        | ExperimentalClientContextRestartDisposition::SourceUnmaterialized
                                )
                        })
                    });
                }
                Err(error) => {
                    scan_failed = true;
                    scan_warning.log(
                        "ClientContext restart reconciliation scan remains pending",
                        &error,
                    );
                }
            }
        }

        if entries.is_empty() && !deferred_left {
            return;
        }

        // A failed scan, an operation in flight and a failed capture each
        // come back after their own delay.
        let delay = if scan_failed {
            let delay = retry_delay;
            retry_delay = retry_delay.saturating_mul(2).min(timing.retry_max_delay);
            Some(delay)
        } else if in_flight {
            Some(timing.in_flight_delay)
        } else if capture_failed {
            let delay = capture_retry_delay;
            capture_retry_delay = capture_retry_delay
                .saturating_mul(2)
                .min(timing.retry_max_delay);
            Some(delay)
        } else {
            None
        };
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
            // A failed capture is read again; an attachment committed in the
            // meantime has the deferred sessions checked again.
            check_deferred = capture_failed || attachments.has_changed().unwrap_or(true);
            continue;
        }

        // Everything left waits for a member to be materialized again: wait
        // for MeerkatMachine's next serving attachment, or for a capture by a
        // channel's preparation. Nothing polls, and nothing wakes a member.
        let captured = inventory_ready.deferred_captured.notified();
        tokio::select! {
            attached = attachments.changed() => {
                if attached.is_err() {
                    // MeerkatMachine is gone: no member is materialized
                    // again in this process, and the operations left stay
                    // durable for the next start.
                    return;
                }
                check_deferred = true;
            }
            () = captured => {}
        }
    }
}

#[cfg(test)]
fn try_arm_client_context_restart_reconciler<R>(
    armed: &std::sync::atomic::AtomicBool,
    owner: Arc<R>,
    inventory_ready: Arc<ClientContextRestartInventoryReady>,
    timing: ClientContextRestartReconcileTiming,
) -> Option<JoinHandle<()>>
where
    R: ClientContextRestartRecoveryOwner + ?Sized + 'static,
{
    let runtime = tokio::runtime::Handle::try_current().ok()?;
    if armed
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return None;
    }
    Some(runtime.spawn(run_client_context_restart_reconciler(
        Arc::downgrade(&owner),
        inventory_ready,
        timing,
    )))
}

/// Compose the one shared live-delegation lifecycle owner used by RPC and
/// Meta hosts. The returned typed handle is also the provider binder's
/// erased `ExperimentalLiveBoundChannelActivator`.
#[must_use]
pub fn compose_experimental_live_delegation_coordinator(
    runtime: Arc<meerkat_runtime::MeerkatMachine>,
    mobs: Arc<crate::MobMcpState>,
) -> Arc<ExperimentalLiveDelegationCoordinator> {
    compose_experimental_live_delegation_coordinator_with_policy(
        runtime,
        mobs,
        LiveDelegationExecutionPolicy::default(),
    )
}

/// Compose an opt-in execution strategy at the feature owner, not in a host
/// callback. Recovery uses each operation's persisted custody, not this policy.
#[must_use]
pub fn compose_experimental_live_delegation_coordinator_with_policy(
    runtime: Arc<meerkat_runtime::MeerkatMachine>,
    mobs: Arc<crate::MobMcpState>,
    policy: LiveDelegationExecutionPolicy,
) -> Arc<ExperimentalLiveDelegationCoordinator> {
    let coordinator = Arc::new(
        ExperimentalLiveDelegationCoordinator::new(runtime, mobs).with_execution_policy(policy),
    );
    coordinator.arm_client_context_restart_reconciler();
    coordinator
}

impl ExperimentalLiveDelegationCoordinator {
    fn classify_absent_responses_executor(
        member: DurableBoundedMemberState,
        phase: meerkat_core::LiveBridgeOperationPhase,
    ) -> ExperimentalResponsesRestartDisposition {
        match member {
            DurableBoundedMemberState::Absent
                if phase == meerkat_core::LiveBridgeOperationPhase::PreFinalInference =>
            {
                ExperimentalResponsesRestartDisposition::NoExecutorBeforeFinalInput
            }
            DurableBoundedMemberState::Absent => ExperimentalResponsesRestartDisposition::Broken {
                reason: "final-input bridge operation has no durable executor child".to_string(),
            },
            _ => ExperimentalResponsesRestartDisposition::Broken {
                reason: "durable executor child exists without stable work admission".to_string(),
            },
        }
    }

    pub fn new(
        runtime: Arc<meerkat_runtime::MeerkatMachine>,
        mobs: Arc<crate::MobMcpState>,
    ) -> Self {
        Self {
            runtime,
            mobs,
            execution_policy: LiveDelegationExecutionPolicy::default(),
            responses_outcome_owners: None,
            responses_projection_shutdown: Arc::new(ResponsesProjectionShutdown {
                cancellation: CancellationToken::new(),
            }),
            responses_prepared: Arc::new(Mutex::new(std::collections::HashMap::new())),
            responses_active: Arc::new(Mutex::new(std::collections::HashMap::new())),
            responses_pending_retirements: Arc::new(Mutex::new(std::collections::HashMap::new())),
            active: Arc::new(Mutex::new(std::collections::HashMap::new())),
            schedules: Arc::new(Mutex::new(std::collections::HashMap::new())),
            retained: Arc::new(Mutex::new(std::collections::HashMap::new())),
            running_after_close: Arc::default(),
            merges_awaiting_commit: Arc::default(),
            pending_continuations: Arc::new(Mutex::new(Vec::new())),
            failed_start_cleanups: Arc::new(Mutex::new(std::collections::HashMap::new())),
            result_delivery_tasks: Arc::new(Mutex::new(std::collections::HashMap::new())),
            pending_result_recoveries: Arc::new(Mutex::new(std::collections::HashMap::new())),
            result_recovery_tasks: Arc::new(Mutex::new(std::collections::HashMap::new())),
            active_user_turns: Arc::new(Mutex::new(std::collections::HashMap::new())),
            completed_delegation_turns: Arc::new(Mutex::new(std::collections::HashMap::new())),
            bound_channels: Arc::new(Mutex::new(std::collections::HashMap::new())),
            client_context_restart_reconciler_armed: Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            )),
            client_context_restart_inventory_ready: Arc::new(
                ClientContextRestartInventoryReady::default(),
            ),
            #[cfg(test)]
            client_context_restart_observations: Arc::default(),
            #[cfg(test)]
            post_close_merges: Arc::default(),
            #[cfg(test)]
            awaiting_peer_replies_for_test: Arc::default(),
            #[cfg(test)]
            deferred_close_gate_for_test: Arc::default(),
            #[cfg(test)]
            pump_readiness_gate_for_test: Arc::default(),
            #[cfg(test)]
            start_gate_for_test: Arc::default(),
            #[cfg(test)]
            source_busy_starts_for_test: Arc::default(),
            #[cfg(test)]
            failed_starts_for_test: Arc::default(),
            #[cfg(test)]
            realization_lock_gate_for_test: Arc::default(),
            #[cfg(test)]
            start_report_faults_for_test: Arc::default(),
            #[cfg(test)]
            delegation_admission_gate_for_test: Arc::default(),
            #[cfg(test)]
            delegation_custody_gate_for_test: Arc::default(),
        }
    }

    #[must_use]
    pub fn with_execution_policy(mut self, policy: LiveDelegationExecutionPolicy) -> Self {
        self.execution_policy = policy;
        self
    }

    /// Install the owner seams a governed LiveResponses outcome append needs:
    /// the bridge outcome's source owner and the receiving session's
    /// destination owner.
    #[must_use]
    pub fn with_responses_outcome_owners(mut self, owners: LiveResponsesOutcomeOwners) -> Self {
        self.responses_outcome_owners = Some(owners);
        self
    }

    fn arm_client_context_restart_reconciler(self: &Arc<Self>) -> bool {
        use std::sync::atomic::Ordering;
        if tokio::runtime::Handle::try_current().is_err()
            || self
                .client_context_restart_reconciler_armed
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return false;
        }
        // The mob state owns the pass: a stand-down aborts it, and the next
        // state over the same storage redoes it.
        let armed = self
            .mobs
            .state_tasks
            .spawn(
                crate::state_tasks::StateTaskKind::Convergent,
                "client-context restart reconciler",
                run_client_context_restart_reconciler(
                    Arc::downgrade(self),
                    Arc::clone(&self.client_context_restart_inventory_ready),
                    ClientContextRestartReconcileTiming::SHIPPING,
                ),
            )
            .is_some();
        if !armed {
            self.client_context_restart_reconciler_armed
                .store(false, Ordering::Release);
        }
        armed
    }

    /// Hold the mob state's stand-down for one piece of detached work this
    /// coordinator starts, named `work` in a stand-down report. `None`, and
    /// logged, once the state is sealed: the work is not started then.
    fn hold_state(&self, work: &'static str) -> Option<crate::state_tasks::StateHold> {
        let hold = self.mobs.state_tasks.hold(work);
        if hold.is_none() {
            tracing::warn!(
                work,
                "live delegation work not started: its mob state has stood down"
            );
        }
        hold
    }

    /// Spawn detached work that holds the mob state's stand-down until it
    /// ends; nothing is started once the state is sealed.
    fn spawn_held<F>(&self, work: &'static str, future: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let Some(hold) = self.hold_state(work) else {
            return;
        };
        tokio::spawn(async move {
            let _hold = hold;
            future.await;
        });
    }

    /// Whether Meerkat has supplied the durable-fork execution half of
    /// Responses bridging. Provider ingress and settlement Gate 0 remain
    /// independent.
    #[must_use]
    pub const fn responses_executor_available(&self) -> bool {
        true
    }

    async fn reconcile_one_responses_snapshot(
        &self,
        mob_handle: &meerkat_mob::MobHandle,
        snapshot: &meerkat_runtime::live_execution::LiveBridgeRecoverySnapshot,
        observe_until: tokio::time::Instant,
    ) -> ExperimentalResponsesRestartDisposition {
        let operation_id = snapshot.operation().operation_id();
        let child_identity = AgentIdentity::from(format!("live-executor:{operation_id}"));
        let interaction_id = snapshot.operation().domain_correlation().interaction_id();
        let delivery_identity =
            match MobDeliveryIdentity::new(operation_id.to_string(), interaction_id.to_string()) {
                Ok(identity) => identity,
                Err(error) => {
                    return ExperimentalResponsesRestartDisposition::Broken {
                        reason: format!("recovered durable delivery identity is invalid: {error}"),
                    };
                }
            };
        let result_spec =
            match BoundedResultSpec::new("gpt_live_responses", LIVE_DELEGATION_RESULT_BYTES) {
                Ok(spec) => spec,
                Err(error) => {
                    return ExperimentalResponsesRestartDisposition::Broken {
                        reason: format!(
                            "recovered bounded result specification is invalid: {error}"
                        ),
                    };
                }
            };

        loop {
            let recovery = match mob_handle
                .recover_bounded_work_for_identity_with_delivery_identity(
                    &child_identity,
                    &delivery_identity,
                    &result_spec,
                )
                .await
            {
                Ok(recovery) => recovery,
                Err(error) => {
                    return ExperimentalResponsesRestartDisposition::Broken {
                        reason: format!("durable executor recovery observation failed: {error}"),
                    };
                }
            };
            let (member, work) = recovery.into_parts();
            match work {
                DurableBoundedWorkState::Absent => {
                    return Self::classify_absent_responses_executor(member, snapshot.phase());
                }
                DurableBoundedWorkState::Broken { reason, .. } => {
                    return ExperimentalResponsesRestartDisposition::Broken { reason };
                }
                DurableBoundedWorkState::InFlight { .. } => {
                    if tokio::time::Instant::now() >= observe_until {
                        return ExperimentalResponsesRestartDisposition::InFlight;
                    }
                    tokio::time::sleep(RESPONSES_RESTART_OBSERVE_INTERVAL).await;
                }
                DurableBoundedWorkState::Terminal { result, .. } => {
                    let (executor_terminal, executor_output, bridge_terminal) = match result {
                        Ok(turn) => {
                            let output = turn.result().text().to_string();
                            match LiveBridgeOperationTerminal::completed(
                                &output,
                                LIVE_DELEGATION_RESULT_BYTES,
                            ) {
                                Ok(terminal) => (
                                    DurableExecutorTerminalKind::Completed,
                                    Some(output),
                                    terminal,
                                ),
                                Err(error) => {
                                    tracing::warn!(
                                        %error,
                                        %operation_id,
                                        "recovered completed executor has no bridge-eligible output"
                                    );
                                    (
                                        DurableExecutorTerminalKind::Completed,
                                        None,
                                        LiveBridgeOperationTerminal::failed(),
                                    )
                                }
                            }
                        }
                        Err(_error) => (
                            DurableExecutorTerminalKind::Failed,
                            None,
                            LiveBridgeOperationTerminal::failed(),
                        ),
                    };
                    let recovered_digest = live_bridge_execution_result_digest(&bridge_terminal);
                    if let Some(committed_terminal) = snapshot.terminal()
                        && committed_terminal != bridge_terminal.terminal()
                    {
                        return ExperimentalResponsesRestartDisposition::Broken {
                            reason: "recovered executor terminal conflicts with committed bridge terminal"
                                .to_string(),
                        };
                    }
                    if let Some(committed_digest) = snapshot.result_digest()
                        && recovered_digest.as_deref() != Some(committed_digest)
                    {
                        return ExperimentalResponsesRestartDisposition::Broken {
                            reason:
                                "recovered executor output conflicts with committed bridge digest"
                                    .to_string(),
                        };
                    }
                    // The outcome append carries owner-issued evidence: the
                    // receipt reconciliation returns, or the committed snapshot
                    // re-read through its owner. Neither is current permission.
                    let evidence = if snapshot.terminal().is_none() {
                        let receipt = match self
                            .runtime
                            .reconcile_revoked_live_bridge_execution_terminal(
                                snapshot,
                                bridge_terminal.terminal(),
                                recovered_digest.as_deref(),
                            )
                            .await
                        {
                            Ok(receipt) => receipt,
                            Err(error) => {
                                return ExperimentalResponsesRestartDisposition::Broken {
                                    reason: format!(
                                        "recovered executor terminal remains uncommitted: {error}"
                                    ),
                                };
                            }
                        };
                        match LiveResponsesOutcomeEvidence::recovered_terminal(
                            receipt,
                            LiveResponsesOriginalRequest::Snapshot(snapshot.clone()),
                        ) {
                            Ok(evidence) => evidence,
                            Err(error) => {
                                return ExperimentalResponsesRestartDisposition::Broken {
                                    reason: format!(
                                        "recovered executor terminal receipt does not match its snapshot: {error}"
                                    ),
                                };
                            }
                        }
                    } else {
                        match revalidate_committed_responses_snapshot(
                            self.runtime.as_ref(),
                            snapshot,
                            bridge_terminal.terminal(),
                            recovered_digest.as_deref(),
                        )
                        .await
                        {
                            Ok(evidence) => evidence,
                            Err(reason) => {
                                return ExperimentalResponsesRestartDisposition::Broken { reason };
                            }
                        }
                    };
                    if evidence.operation() != snapshot.operation() {
                        return ExperimentalResponsesRestartDisposition::Broken {
                            reason: "outcome evidence names a different operation".to_string(),
                        };
                    }
                    let projection = responses_outcome_append_request(
                        operation_id,
                        executor_terminal,
                        executor_output.as_deref(),
                    );
                    // On a governed runtime the control facts come from the
                    // operation's original work binding and the installed
                    // owners; without them the append is typed Unavailable.
                    if let Err(error) = append_live_responses_outcome(
                        &self.runtime,
                        self.mobs.session_service().as_ref(),
                        snapshot.session_id(),
                        projection,
                        evidence,
                        self.responses_outcome_owners.as_ref(),
                    )
                    .await
                    {
                        return ExperimentalResponsesRestartDisposition::Broken {
                            reason: format!(
                                "durable executor outcome projection remains pending: {error}"
                            ),
                        };
                    }
                    if let Err(error) = self
                        .runtime
                        .record_live_bridge_outcome_receipt(
                            snapshot.session_id(),
                            snapshot.operation(),
                        )
                        .await
                    {
                        return ExperimentalResponsesRestartDisposition::Broken {
                            reason: format!(
                                "durable executor outcome was projected but its machine receipt remains pending: {error}"
                            ),
                        };
                    }
                    if matches!(
                        member,
                        DurableBoundedMemberState::Active { .. }
                            | DurableBoundedMemberState::Retiring { .. }
                    ) && let Err(error) = mob_handle.retire(child_identity.clone()).await
                    {
                        // A retirement still running past its budget (or not
                        // yet admitted) is not broken: re-observe next pass.
                        if retirement_still_settling(&error) {
                            return ExperimentalResponsesRestartDisposition::InFlight;
                        }
                        return ExperimentalResponsesRestartDisposition::Broken {
                            reason: format!(
                                "durable executor outcome projected with retirement debt: {error}"
                            ),
                        };
                    }
                    if let Err(error) = self
                        .runtime
                        .retire_settled_live_bridge_operation(
                            snapshot.session_id(),
                            snapshot.operation(),
                        )
                        .await
                    {
                        return ExperimentalResponsesRestartDisposition::Broken {
                            reason: format!(
                                "durable executor outcome projected but bridge retirement remains pending: {error}"
                            ),
                        };
                    }
                    return ExperimentalResponsesRestartDisposition::OutcomeProjected {
                        completed: executor_terminal == DurableExecutorTerminalKind::Completed,
                    };
                }
                _ => {
                    return ExperimentalResponsesRestartDisposition::Broken {
                        reason: "durable executor recovery returned an unsupported work state"
                            .to_string(),
                    };
                }
            }
        }
    }

    async fn reconcile_one_client_context_snapshot(
        &self,
        mob_handle: &meerkat_mob::MobHandle,
        snapshot: &LiveDelegationRecoverySnapshot,
        observe_until: tokio::time::Instant,
    ) -> ExperimentalClientContextRestartDisposition {
        if snapshot.phase() == meerkat_runtime::live_execution::LiveDelegationRecoveryPhase::Retired
            && !snapshot.result_eligible()
            && (snapshot.late() || snapshot.terminal().is_none())
        {
            // A retired worker without a turn terminal is generated
            // failed-start cleanup, not a missing durable work obligation.
            return ExperimentalClientContextRestartDisposition::AlreadyReconciled;
        }
        if snapshot.phase() == meerkat_runtime::live_execution::LiveDelegationRecoveryPhase::Failed
        {
            return ExperimentalClientContextRestartDisposition::Broken {
                reason: "generated ClientContext worker start failed before restart recovery"
                    .to_string(),
            };
        }

        let child_identity = AgentIdentity::from(snapshot.worker_identity());
        let delivery_identity = match MobDeliveryIdentity::new(
            snapshot.operation_id().to_string(),
            snapshot.interaction_id().to_string(),
        ) {
            Ok(identity) => identity,
            Err(error) => {
                return ExperimentalClientContextRestartDisposition::Broken {
                    reason: format!(
                        "recovered ClientContext delivery identity is invalid: {error}"
                    ),
                };
            }
        };
        let result_spec =
            match BoundedResultSpec::new("gpt_live_delegation", LIVE_DELEGATION_RESULT_BYTES) {
                Ok(spec) => spec,
                Err(error) => {
                    return ExperimentalClientContextRestartDisposition::Broken {
                        reason: format!(
                            "recovered ClientContext result specification is invalid: {error}"
                        ),
                    };
                }
            };

        loop {
            let recovery = match mob_handle
                .recover_bounded_work_for_identity_with_delivery_identity(
                    &child_identity,
                    &delivery_identity,
                    &result_spec,
                )
                .await
            {
                Ok(recovery) => recovery,
                Err(error) => {
                    return ExperimentalClientContextRestartDisposition::Broken {
                        reason: format!(
                            "durable ClientContext executor observation failed: {error}"
                        ),
                    };
                }
            };
            let (member, work) = recovery.into_parts();
            let terminal = match work {
                DurableBoundedWorkState::Absent => {
                    return ExperimentalClientContextRestartDisposition::Broken {
                        reason: "generated ClientContext worker has no durable work admission; restart recovery never resubmits"
                            .to_string(),
                    };
                }
                DurableBoundedWorkState::Broken { reason, .. } => {
                    return ExperimentalClientContextRestartDisposition::Broken { reason };
                }
                DurableBoundedWorkState::InFlight { .. } => {
                    if tokio::time::Instant::now() >= observe_until {
                        return ExperimentalClientContextRestartDisposition::InFlight;
                    }
                    tokio::time::sleep(CLIENT_CONTEXT_RESTART_OBSERVE_INTERVAL).await;
                    continue;
                }
                DurableBoundedWorkState::Terminal { result, .. } => match result {
                    Ok(_) => LiveDelegationWorkerTerminalKind::Completed,
                    Err(failure) => live_worker_failure_terminal(&failure),
                },
                _ => {
                    return ExperimentalClientContextRestartDisposition::Broken {
                        reason: "durable ClientContext recovery returned an unsupported work state"
                            .to_string(),
                    };
                }
            };

            match member {
                DurableBoundedMemberState::Active { .. }
                | DurableBoundedMemberState::Retiring { .. } => {
                    if snapshot.worker_ownership()
                        == meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::OwnedMember
                        && let Err(error) = mob_handle.retire(child_identity.clone()).await {
                        // A retirement still running past its budget (or not
                        // yet admitted) is not broken: re-observe next pass.
                        if retirement_still_settling(&error) {
                            return ExperimentalClientContextRestartDisposition::InFlight;
                        }
                        return ExperimentalClientContextRestartDisposition::Broken {
                            reason: format!(
                                "durable ClientContext executor retirement remains pending: {error}"
                            ),
                        };
                    }
                }
                DurableBoundedMemberState::Retired { .. } => {}
                DurableBoundedMemberState::Absent => {
                    return ExperimentalClientContextRestartDisposition::Broken {
                        reason: "durable ClientContext executor terminal lost member custody"
                            .to_string(),
                    };
                }
                DurableBoundedMemberState::Broken { reason, .. } => {
                    return ExperimentalClientContextRestartDisposition::Broken { reason };
                }
                _ => {
                    return ExperimentalClientContextRestartDisposition::Broken {
                        reason:
                            "durable ClientContext recovery returned an unsupported member state"
                                .to_string(),
                    };
                }
            }

            // The shell passes what it observed: the Mob's durable terminal.
            // The machine settles the operation from its recorded terminal,
            // which a completed turn agrees with when it is the coordinator's
            // classification of that turn (a blocked hand-back, or an item
            // that failed or was cancelled).
            let reconciled = match self
                .runtime
                .reconcile_revoked_live_delegation_worker_after_restart(snapshot, terminal)
                .await
            {
                Ok(reconciled) => reconciled,
                Err(error) => {
                    return ExperimentalClientContextRestartDisposition::Broken {
                        reason: format!(
                            "durable ClientContext terminal remains unreconciled: {error}"
                        ),
                    };
                }
            };
            // A blocked hand-back the machine settled Cancelled leaves its
            // voice work item as the in-process close leaves it: cancelled.
            if reconciled.terminal() == Some(LiveDelegationWorkerTerminalKind::Blocked)
                && self
                    .runtime
                    .live_delegation_schedule_state(snapshot.session_id(), snapshot.operation_id())
                    .await
                    .ok()
                    .flatten()
                    == Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Cancelled)
            {
                self.cancel_voice_item_after_restart(mob_handle, snapshot)
                    .await;
            }
            return ExperimentalClientContextRestartDisposition::Reconciled {
                completed: reconciled.terminal()
                    == Some(LiveDelegationWorkerTerminalKind::Completed),
            };
        }
    }

    /// Cancel the open voice work item of a restart-recovered delegation
    /// whose blocked hand-back the machine settled Cancelled, as the
    /// in-process close cancels it. The item names its operation.
    async fn cancel_voice_item_after_restart(
        &self,
        mob_handle: &meerkat_mob::MobHandle,
        snapshot: &LiveDelegationRecoverySnapshot,
    ) {
        let Some(workgraph) = self.voice_workgraph(mob_handle) else {
            return;
        };
        match workgraph
            .open_item_of_operation(snapshot.channel_id(), snapshot.operation_id())
            .await
        {
            Ok(Some(item)) => {
                if let Err(failure) = workgraph
                    .close(&item, meerkat::WorkStatus::Cancelled, None)
                    .await
                {
                    tracing::warn!(
                        %failure,
                        operation_id = %snapshot.operation_id(),
                        "voice work item of a restart-recovered blocked hand-back could not be cancelled"
                    );
                }
            }
            Ok(None) => tracing::debug!(
                operation_id = %snapshot.operation_id(),
                "no open voice work item names the restart-recovered blocked hand-back"
            ),
            Err(error) => tracing::warn!(
                %error,
                operation_id = %snapshot.operation_id(),
                "voice work items unavailable for a restart-recovered blocked hand-back"
            ),
        }
    }

    /// Reconcile Responses executor work whose process-local waiter was lost.
    ///
    /// Stale provider channels are abandoned before child observation, which
    /// fences every output send and classifies an escaped write as ambiguous.
    /// Work is never submitted, spawned, or retried here. An in-flight input
    /// is observed only until `observation_bound` expires.
    pub async fn reconcile_responses_after_restart(
        &self,
        observation_bound: std::time::Duration,
    ) -> Result<Vec<ExperimentalResponsesRestartReport>, String> {
        let handles = self
            .mobs
            .mob_handles_snapshot()
            .await
            .map_err(|error| error.to_string())?;
        let mut recovered = Vec::new();
        let mut seen_sessions = std::collections::HashSet::new();
        let observe_until = tokio::time::Instant::now() + observation_bound;
        for (_, mob_handle) in handles {
            for member in mob_handle.list_members_including_retiring().await {
                let source_identity = member.agent_identity;
                let Some(session_id) = mob_handle.resolve_bridge_session_id(&source_identity).await
                else {
                    continue;
                };
                if !seen_sessions.insert(session_id.clone()) {
                    continue;
                }
                let snapshots = self
                    .runtime
                    .live_bridge_recovery_snapshots(&session_id)
                    .await
                    .map_err(|error| error.to_string())?;
                for mut snapshot in snapshots {
                    if snapshot.source_agent_identity() != source_identity.as_str() {
                        continue;
                    }
                    let channel_id = snapshot
                        .operation()
                        .domain_correlation()
                        .channel_id()
                        .clone();
                    if self
                        .runtime
                        .live_channel_is_active_for_session(&session_id, &channel_id)
                        .await
                    {
                        self.runtime
                            .abandon_live_open_admission(&session_id, &channel_id)
                            .await
                            .map_err(|error| {
                                format!(
                                    "failed to fence stale live channel '{channel_id}' before recovery: {error}"
                                )
                            })?;
                    } else if snapshot.terminal().is_none()
                        && snapshot.cancellation_reason().is_none()
                    {
                        snapshot = self
                            .runtime
                            .fence_restored_live_bridge_operation_for_restart(&snapshot)
                            .await
                            .map_err(|error| {
                                format!(
                                    "failed to fence restored live bridge operation '{}' before executor observation: {error}",
                                    snapshot.operation().operation_id()
                                )
                            })?;
                    }
                    let disposition = self
                        .reconcile_one_responses_snapshot(&mob_handle, &snapshot, observe_until)
                        .await;
                    recovered.push(ExperimentalResponsesRestartReport {
                        operation_id: snapshot.operation().operation_id().clone(),
                        disposition,
                    });
                }
            }
        }
        Ok(recovered)
    }

    /// A member session's ClientContext recovery snapshots, read only while
    /// MeerkatMachine holds the session registered: `None` when it holds no
    /// registration for it, before the read or after it (a release raced the
    /// read). Reading never registers the session or wakes its member.
    async fn registered_live_delegation_snapshots(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<LiveDelegationRecoverySnapshot>>, String> {
        if !self.runtime.contains_session(session_id).await {
            return Ok(None);
        }
        match self
            .runtime
            .live_delegation_recovery_snapshots(session_id)
            .await
        {
            Ok(snapshots) => Ok(Some(snapshots)),
            Err(error) => {
                if self.runtime.contains_session(session_id).await {
                    Err(error.to_string())
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// The ClientContext operations of one member session, read only while
    /// MeerkatMachine holds it registered
    /// ([`Self::registered_live_delegation_snapshots`]).
    async fn registered_client_context_operations(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<ClientContextRestartInventoryEntry>>, String> {
        Ok(self
            .registered_live_delegation_snapshots(session_id)
            .await?
            .map(|snapshots| {
                snapshots
                    .iter()
                    .map(|snapshot| ClientContextRestartInventoryEntry {
                        session_id: session_id.clone(),
                        operation_id: snapshot.operation_id().clone(),
                    })
                    .collect()
            }))
    }

    /// Capture the restart inventory: the ClientContext operations of every
    /// member session MeerkatMachine holds registered. A member session it
    /// holds no registration for (its member is seated but not materialized:
    /// dormant under lazy restore, an identity whose first wake is deferred,
    /// a released materialization) is deferred, never read, so the capture
    /// neither fails on it nor wakes it. Its operations stay durable and are
    /// captured once MeerkatMachine holds the session registered again.
    async fn collect_client_context_restart_inventory(
        &self,
    ) -> Result<ClientContextRestartInventory, String> {
        let handles = self
            .mobs
            .mob_handles_snapshot()
            .await
            .map_err(|error| error.to_string())?;
        let mut inventory = ClientContextRestartInventory::default();
        let mut seen_sessions = std::collections::HashSet::new();
        for (_, mob_handle) in handles {
            for member in mob_handle.list_members_including_retiring().await {
                let Some(session_id) = mob_handle
                    .resolve_bridge_session_id(&member.agent_identity)
                    .await
                else {
                    continue;
                };
                if !seen_sessions.insert(session_id.clone()) {
                    continue;
                }
                let operations = self
                    .registered_client_context_operations(&session_id)
                    .await?;
                match operations {
                    Some(entries) => inventory.entries.extend(entries),
                    None => inventory.deferred.push(session_id),
                }
            }
        }
        inventory.entries.sort_by(|left, right| {
            (left.session_id.to_string(), left.operation_id.to_string())
                .cmp(&(right.session_id.to_string(), right.operation_id.to_string()))
        });
        inventory.entries.dedup();
        Ok(inventory)
    }

    /// Reconcile only the ClientContext executor operations captured before
    /// live channel preparation was released for their session in this
    /// process epoch.
    ///
    /// A channel is revoked only after its exact session/operation identity
    /// matches the fixed inventory. Operations admitted after a session's
    /// capture are invisible to every repeated recovery pass. Only the
    /// sessions the inventory names are read; one MeerkatMachine holds no
    /// registration for (its member is dormant again) is not read and its
    /// operations are reported
    /// [`ExperimentalClientContextRestartDisposition::SourceUnmaterialized`].
    async fn reconcile_client_context_inventory_after_restart(
        &self,
        inventory: &ClientContextRestartInventory,
        observation_bound: std::time::Duration,
    ) -> Result<Vec<ExperimentalClientContextRestartReport>, String> {
        if inventory.entries.is_empty() {
            return Ok(Vec::new());
        }
        let handles = self
            .mobs
            .mob_handles_snapshot()
            .await
            .map_err(|error| error.to_string())?;
        let mut recovered = Vec::new();
        let mut pending = inventory.entries.clone();
        let mut seen_sessions = std::collections::HashSet::new();
        let observe_until = tokio::time::Instant::now() + observation_bound;
        for (_, mob_handle) in handles {
            for member in mob_handle.list_members_including_retiring().await {
                let Some(session_id) = mob_handle
                    .resolve_bridge_session_id(&member.agent_identity)
                    .await
                else {
                    continue;
                };
                if !pending.iter().any(|entry| entry.session_id == session_id)
                    || !seen_sessions.insert(session_id.clone())
                {
                    continue;
                }
                let Some(snapshots) = self
                    .registered_live_delegation_snapshots(&session_id)
                    .await?
                else {
                    pending.retain(|entry| {
                        if entry.session_id != session_id {
                            return true;
                        }
                        recovered.push(ExperimentalClientContextRestartReport {
                            operation_id: entry.operation_id.clone(),
                            disposition:
                                ExperimentalClientContextRestartDisposition::SourceUnmaterialized,
                        });
                        false
                    });
                    continue;
                };
                for snapshot in snapshots {
                    let Some(pending_index) = pending.iter().position(|entry| {
                        entry.session_id == session_id
                            && &entry.operation_id == snapshot.operation_id()
                    }) else {
                        continue;
                    };
                    pending.swap_remove(pending_index);
                    if self
                        .runtime
                        .live_channel_is_active_for_session(&session_id, snapshot.channel_id())
                        .await
                    {
                        self.runtime
                            .abandon_live_open_admission(&session_id, snapshot.channel_id())
                            .await
                            .map_err(|error| {
                                format!(
                                    "failed to fence stale ClientContext channel '{}' before recovery: {error}",
                                    snapshot.channel_id()
                                )
                            })?;
                    }
                    let disposition = self
                        .reconcile_one_client_context_snapshot(
                            &mob_handle,
                            &snapshot,
                            observe_until,
                        )
                        .await;
                    recovered.push(ExperimentalClientContextRestartReport {
                        operation_id: snapshot.operation_id().clone(),
                        disposition,
                    });
                }
            }
        }
        if !pending.is_empty() {
            return Err(format!(
                "{} startup ClientContext operation(s) remain unavailable for exact recovery observation",
                pending.len()
            ));
        }
        #[cfg(test)]
        lock_unpoisoned(&self.client_context_restart_observations)
            .extend(recovered.iter().cloned());
        Ok(recovered)
    }

    /// Capture the exact durable-member Session clone before machine
    /// admission. The caller derives `canonical_context_revision` from this
    /// opaque value, admits the operation, then supplies the same value to
    /// [`Self::start_admitted_responses_execution`].
    #[doc(hidden)]
    pub async fn prepare_responses_execution_snapshot(
        &self,
        binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<LiveBridgeExecutionSnapshot, String> {
        let current_binding = self
            .runtime
            .live_delegation_runtime_binding(binding.session_id(), binding.channel_id())
            .await
            .map_err(|error| error.to_string())?;
        if &current_binding != binding {
            return Err("live bridge snapshot binding is not current".to_string());
        }
        let (_, _, durable_identity) = self
            .mobs
            .live_member_owner(binding.session_id())
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "live bridge durable Mob member owner is unavailable".to_string())?;
        self.mobs
            .session_service()
            .capture_live_bridge_execution_snapshot(binding.session_id(), durable_identity.as_str())
            .await
            .map_err(|error| error.to_string())
    }

    /// Retain one already-admitted Responses bridge operation until exact
    /// final-user transcript authority permits durable-fork execution.
    ///
    /// Raw provider ingress is intentionally outside this method. Gate 0 must
    /// first construct the exact correlation and obtain the sealed machine
    /// admission. This method rechecks the current runtime incarnation and
    /// authoritative durable Mob member, but intentionally starts no executor
    /// work. [`Self::confirm_responses_final_input`] owns the exact-boundary
    /// durable fork.
    #[doc(hidden)]
    pub async fn start_admitted_responses_execution(
        &self,
        admission: LiveBridgeOperationAdmission,
        snapshot: LiveBridgeExecutionSnapshot,
        semantic_request: String,
    ) -> Result<ExperimentalLiveBridgeExecutionWaiter, String> {
        let derived_digest = meerkat_core::LiveBridgeRequestDigest::derive(&semantic_request)
            .map_err(|error| error.to_string())?;
        if admission.request_digest() != &derived_digest {
            return Err("live bridge request does not match the sealed admission".to_string());
        }
        let current_binding = self
            .runtime
            .live_delegation_runtime_binding(
                admission.session_id(),
                admission.binding().channel_id(),
            )
            .await
            .map_err(|error| error.to_string())?;
        let (_, mob_handle, durable_identity) = self
            .mobs
            .live_member_owner(admission.session_id())
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "live bridge durable Mob member owner is unavailable".to_string())?;
        if !live_bridge_admission_matches_current_owner(
            &admission,
            &current_binding,
            &durable_identity,
        ) {
            return Err(
                "live bridge admission does not match the current durable member owner".to_string(),
            );
        }

        let admission = Arc::new(admission);
        let operation_id = admission.operation().operation_id().clone();
        if snapshot.session().id() != admission.session_id()
            || snapshot.agent_identity() != admission.agent_identity()
            || snapshot.canonical_context_revision() != admission.canonical_context_revision()
        {
            return Err(
                "live bridge admission does not match its retained execution snapshot".to_string(),
            );
        }
        let (completion_tx, completion_rx) = oneshot::channel();
        let mut prepared = self.responses_prepared.lock().await;
        if prepared.contains_key(&operation_id)
            || self
                .responses_active
                .lock()
                .await
                .contains_key(&operation_id)
        {
            return Err("live bridge operation already has local execution custody".to_string());
        }
        prepared.insert(
            operation_id.clone(),
            PreparedResponsesExecution {
                admission,
                mob_handle,
                source_identity: durable_identity,
                semantic_request,
                completion: completion_tx,
            },
        );
        Ok(ExperimentalLiveBridgeExecutionWaiter {
            operation_id,
            completion: completion_rx,
        })
    }

    /// Start a real durable executor fork only after exact canonical transcript
    /// evidence for the active operation. Provider prose, request digests, and
    /// inferred turn boundaries cannot cross this seam.
    pub async fn confirm_responses_final_input(
        &self,
        evidence: &FinalLiveUserTranscriptCommitEvidence,
    ) -> Result<(), String> {
        // Held from before the executor starts until its terminal task ends.
        let hold = self.hold_state("live responses execution").ok_or_else(|| {
            "live bridge execution refused: its mob state has stood down".to_string()
        })?;
        let mut prepared = self.responses_prepared.lock().await;
        let matching_ids = prepared
            .iter()
            .filter_map(|(operation_id, execution)| {
                let correlation = execution.admission.operation().domain_correlation();
                (execution.admission.session_id() == evidence.session_id()
                    && correlation.channel_id() == evidence.channel_id()
                    && correlation.interaction_id() == evidence.interaction_id())
                .then_some(operation_id.clone())
            })
            .collect::<Vec<_>>();
        let operation_id = matching_ids
            .first()
            .cloned()
            .ok_or_else(|| "final input has no active live bridge operation".to_string())?;
        if matching_ids.len() != 1 {
            return Err("final input matches multiple active live bridge operations".to_string());
        }
        let admission = Arc::clone(
            &prepared
                .get(&operation_id)
                .ok_or_else(|| "prepared live bridge custody disappeared".to_string())?
                .admission,
        );
        self.runtime
            .confirm_live_bridge_final_input(admission.as_ref(), evidence)
            .await
            .map_err(|error| error.to_string())?;
        let committed_message_count = evidence.committed_message_count().ok_or_else(|| {
            "committed final input is missing its exact transcript boundary".to_string()
        })?;
        let _start_authority = self
            .runtime
            .authorize_live_bridge_execution_start(admission.as_ref())
            .await
            .map_err(|error| error.to_string())?;

        let execution = prepared
            .remove(&operation_id)
            .ok_or_else(|| "prepared live bridge custody disappeared".to_string())?;
        let child_identity = AgentIdentity::from(format!("live-executor:{operation_id}"));
        let interaction_id = admission.operation().domain_correlation().interaction_id();
        let delivery_identity =
            MobDeliveryIdentity::new(operation_id.to_string(), interaction_id.to_string())
                .map_err(|error| format!("live executor delivery identity rejected: {error}"))?;
        let result_spec =
            BoundedResultSpec::new("gpt_live_responses", LIVE_DELEGATION_RESULT_BYTES)
                .map_err(|error| error.to_string())?;
        let service = DelegationExecutionService::new(execution.mob_handle);
        let request = DelegationExecutionRequest::new(
            child_identity,
            responses_executor_task(&execution.semantic_request),
            result_spec,
        )
        .with_durable_fork(execution.source_identity, Some(committed_message_count))
        .with_delivery_identity(delivery_identity, interaction_id);
        let delegated = match service.start(request).await {
            Ok(delegated) => delegated,
            Err(error) => {
                drop(prepared);
                let terminal = LiveBridgeOperationTerminal::failed();
                let committed = record_live_bridge_terminal_across_revocation(
                    self.runtime.as_ref(),
                    admission.as_ref(),
                    terminal.terminal(),
                    None,
                )
                .await
                .map_err(|record_error| record_error.to_string())?;
                let waiter_outcome = match committed {
                    LiveBridgeTerminalCommit::Active(receipt) => {
                        Ok(ExperimentalLiveBridgeExecutionCompletion {
                            terminal: receipt,
                            output: None,
                        })
                    }
                    LiveBridgeTerminalCommit::Revoked(receipt) => Err(format!(
                        "provider channel was revoked; executor start failure was durably reconciled for operation {} without submission authority",
                        receipt.operation().operation_id()
                    )),
                };
                let _ = execution.completion.send(waiter_outcome);
                let failure = LiveDelegationStartFailure::from(&error);
                tracing::warn!(
                    kind = failure.kind(),
                    %failure,
                    "durable live executor fork did not start"
                );
                return Err(format!("durable live executor fork failed: {failure}"));
            }
        };

        let terminal_custody = Arc::new(Mutex::new(None));
        let task_terminal_custody = Arc::clone(&terminal_custody);
        let delivery_fenced = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let task_delivery_fenced = Arc::clone(&delivery_fenced);
        let runtime = Arc::clone(&self.runtime);
        let session_service = self.mobs.session_service();
        let source_session_id = admission.session_id().clone();
        let active = Arc::clone(&self.responses_active);
        let pending_retirements = Arc::clone(&self.responses_pending_retirements);
        let task_admission = Arc::clone(&admission);
        let task_operation_id = operation_id.clone();
        let projection_shutdown = self.responses_projection_shutdown.cancellation.clone();
        let outcome_owners = self.responses_outcome_owners.clone();
        let (start_tx, start_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _hold = hold;
            let _ = start_rx.await;
            let terminalized = delegated.await_terminal().await;
            let (executor_terminal, executor_output, ordinary_terminal) =
                match terminalized.terminal() {
                    DelegationTurnTerminal::Completed(turn) => {
                        let output = turn.result().result().text().to_string();
                        match LiveBridgeOperationTerminal::completed(
                            &output,
                            LIVE_DELEGATION_RESULT_BYTES,
                        ) {
                            Ok(terminal) => (
                                DurableExecutorTerminalKind::Completed,
                                Some(output),
                                terminal,
                            ),
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    %task_operation_id,
                                    "completed durable executor returned no bridge-eligible output"
                                );
                                (
                                    DurableExecutorTerminalKind::Completed,
                                    None,
                                    LiveBridgeOperationTerminal::failed(),
                                )
                            }
                        }
                    }
                    DelegationTurnTerminal::Failed(_) => (
                        DurableExecutorTerminalKind::Failed,
                        None,
                        LiveBridgeOperationTerminal::failed(),
                    ),
                    _ => (
                        DurableExecutorTerminalKind::Failed,
                        None,
                        LiveBridgeOperationTerminal::failed(),
                    ),
                };
            let retirement_error = service
                .retire_terminalized(&terminalized)
                .await
                .err()
                .map(|error| error.to_string());
            // Retain the ordinary executor's actual physical outcome before
            // attempting the idempotent source projection. A transient or
            // ambiguous append cannot reopen cancellation or let local
            // operation custody disappear.
            let bridge_terminal = ordinary_terminal;
            let result_digest = live_bridge_execution_result_digest(&bridge_terminal);
            *task_terminal_custody.lock().await = Some(PendingResponsesTerminalCustody {
                executor_terminal,
                bridge_terminal: bridge_terminal.clone(),
                result_digest: result_digest.clone(),
                retirement_error: retirement_error.clone(),
            });
            // The durable LiveBridge execution terminal records the ordinary
            // executor's actual physical outcome. Cancellation/supersession
            // fences provider delivery but never rewrites or delays this fact.
            let delivery_fenced = task_delivery_fenced.load(std::sync::atomic::Ordering::Acquire);
            let committed = record_live_bridge_terminal_across_revocation(
                runtime.as_ref(),
                task_admission.as_ref(),
                bridge_terminal.terminal(),
                result_digest.as_deref(),
            )
            .await;
            // The committed receipt is kept as the outcome append's
            // owner-issued evidence, cloned before the completion consumes it.
            let (outcome, evidence) = match committed {
                Ok(LiveBridgeTerminalCommit::Active(receipt)) => {
                    let evidence = LiveResponsesOutcomeEvidence::live_terminal(receipt.clone());
                    (
                        Ok(ExperimentalLiveBridgeExecutionCompletion {
                            terminal: receipt,
                            output: provider_output_after_delivery_fence(
                                bridge_terminal,
                                delivery_fenced,
                            ),
                        }),
                        Some(evidence),
                    )
                }
                Ok(LiveBridgeTerminalCommit::Revoked(receipt)) => {
                    let message = format!(
                        "provider channel was revoked; executor terminal was durably reconciled for operation {} without submission authority",
                        receipt.operation().operation_id()
                    );
                    let evidence = LiveResponsesOutcomeEvidence::recovered_terminal(
                        receipt,
                        LiveResponsesOriginalRequest::Admission(Arc::clone(&task_admission)),
                    )
                    .inspect_err(|error| {
                        tracing::error!(
                            %error,
                            %task_operation_id,
                            "revoked executor terminal has no matching original request; its outcome is not appended"
                        );
                    })
                    .ok();
                    (Err(message), evidence)
                }
                Err(error) => (Err(error.to_string()), None),
            };
            let _ = execution.completion.send(outcome);
            let Some(evidence) = evidence else {
                return;
            };

            if evidence.operation() != task_admission.operation() {
                tracing::error!(
                    %task_operation_id,
                    "outcome evidence names a different operation; its outcome is not appended"
                );
                return;
            }
            let projection = responses_outcome_append_request(
                &task_operation_id,
                executor_terminal,
                executor_output.as_deref(),
            );
            match project_live_responses_outcome(
                &task_operation_id,
                &projection_shutdown,
                || {
                    let runtime = Arc::clone(&runtime);
                    let session_service = Arc::clone(&session_service);
                    let source_session_id = source_session_id.clone();
                    let projection = projection.clone();
                    let evidence = evidence.clone();
                    let outcome_owners = outcome_owners.clone();
                    async move {
                        append_live_responses_outcome(
                            &runtime,
                            session_service.as_ref(),
                            &source_session_id,
                            projection,
                            evidence,
                            outcome_owners.as_ref(),
                        )
                        .await
                    }
                },
                || {
                    runtime.record_live_bridge_outcome_receipt(
                        task_admission.session_id(),
                        task_admission.operation(),
                    )
                },
            )
            .await
            {
                LiveResponsesOutcomeProjection::Projected => {}
                LiveResponsesOutcomeProjection::Settled(error) => {
                    tracing::warn!(
                        %error,
                        %task_operation_id,
                        "outcome append settled without projection; the committed executor terminal is kept and the outcome stays pending"
                    );
                    return;
                }
                LiveResponsesOutcomeProjection::Shutdown => return,
            }
            let retirement_disposition = drive_responses_retirement_after_persisted_fact(
                runtime.as_ref(),
                pending_retirements.as_ref(),
                task_admission.session_id(),
                task_admission.operation(),
                &projection_shutdown,
            )
            .await;
            if retirement_disposition == LiveBridgeRetirementDisposition::Shutdown {
                return;
            }

            if retirement_error.is_none() {
                task_terminal_custody.lock().await.take();
                active.lock().await.remove(&task_operation_id);
            } else if let Some(error) = retirement_error.as_deref() {
                tracing::warn!(
                    %error,
                    operation_id = %task_operation_id,
                    "durable executor terminal was preserved with unresolved ordinary retirement debt"
                );
            }
        });
        self.responses_active.lock().await.insert(
            operation_id,
            ActiveResponsesExecution {
                admission,
                delivery_fenced,
                terminal_custody,
                _task: task,
            },
        );
        drop(prepared);
        let _ = start_tx.send(());
        Ok(())
    }

    async fn cancel_responses_executions_for_binding(&self, binding: &ProviderWebrtcBinding) {
        let prepared_ids = {
            let prepared = self.responses_prepared.lock().await;
            prepared
                .iter()
                .filter_map(|(operation_id, execution)| {
                    let admission = execution.admission.as_ref();
                    (admission.session_id() == binding.session_id()
                        && admission.binding().channel_id() == binding.channel_id()
                        && admission.binding().generation() == binding.runtime_generation().get()
                        && admission.binding().fence_token() == binding.runtime_fence().get())
                    .then_some(operation_id.clone())
                })
                .collect::<Vec<_>>()
        };
        for operation_id in prepared_ids {
            let mut prepared = self.responses_prepared.lock().await;
            let Some(execution) = prepared.get(&operation_id) else {
                continue;
            };
            let admission = Arc::clone(&execution.admission);
            if let Err(error) = self
                .runtime
                .cancel_live_bridge_operation(
                    admission.as_ref(),
                    meerkat_core::LiveBridgeCancellationReason::ChannelClose,
                )
                .await
            {
                tracing::warn!(%error, %operation_id, "live bridge cancellation failed closed before executor fork");
                continue;
            }
            let Some(execution) = prepared.remove(&operation_id) else {
                tracing::warn!(
                    %operation_id,
                    "prepared live bridge custody disappeared during cancellation"
                );
                continue;
            };
            drop(prepared);
            let terminal = LiveBridgeOperationTerminal::cancelled();
            let outcome = record_live_bridge_terminal_with_typed_recovery(|| {
                self.runtime.record_live_bridge_execution_terminal(
                    admission.as_ref(),
                    terminal.terminal(),
                    None,
                )
            })
            .await
            .map(|receipt| ExperimentalLiveBridgeExecutionCompletion {
                terminal: receipt,
                output: None,
            })
            .map_err(|error| error.to_string());
            let _ = execution.completion.send(outcome);
        }
        let operation_ids = {
            let active = self.responses_active.lock().await;
            active
                .iter()
                .filter_map(|(operation_id, execution)| {
                    (execution.admission.session_id() == binding.session_id()
                        && execution.admission.binding().channel_id() == binding.channel_id()
                        && execution.admission.binding().generation()
                            == binding.runtime_generation().get()
                        && execution.admission.binding().fence_token()
                            == binding.runtime_fence().get())
                    .then_some(operation_id.clone())
                })
                .collect::<Vec<_>>()
        };
        for operation_id in operation_ids {
            let Some((admission, delivery_fenced, terminal_custody)) = self
                .responses_active
                .lock()
                .await
                .get(&operation_id)
                .map(|execution| {
                    (
                        Arc::clone(&execution.admission),
                        Arc::clone(&execution.delivery_fenced),
                        Arc::clone(&execution.terminal_custody),
                    )
                })
            else {
                continue;
            };
            let terminal_custody = terminal_custody.lock().await;
            if fence_provider_delivery_for_accepted_terminal(
                terminal_custody.as_ref(),
                delivery_fenced.as_ref(),
            ) {
                let terminal = terminal_custody
                    .as_ref()
                    .map(|pending| pending.bridge_terminal.terminal());
                let executor_terminal = terminal_custody
                    .as_ref()
                    .map(|pending| pending.executor_terminal);
                let has_result_digest = terminal_custody
                    .as_ref()
                    .is_some_and(|pending| pending.result_digest.is_some());
                let retirement_pending = terminal_custody
                    .as_ref()
                    .is_some_and(|pending| pending.retirement_error.is_some());
                tracing::debug!(
                    %operation_id,
                    ?terminal,
                    ?executor_terminal,
                    has_result_digest,
                    retirement_pending,
                    "accepted live bridge terminal retains recovery custody across channel shutdown"
                );
                continue;
            }
            delivery_fenced.store(true, std::sync::atomic::Ordering::Release);
            let cancellation = self
                .runtime
                .cancel_live_bridge_operation(
                    admission.as_ref(),
                    meerkat_core::LiveBridgeCancellationReason::ChannelClose,
                )
                .await;
            if let Err(error) = cancellation {
                tracing::warn!(
                    %error,
                    %operation_id,
                    "live bridge cancellation authority failed closed; provider delivery remains fenced while the exact executor drains"
                );
            } else {
                tracing::debug!(%operation_id, "live bridge result delivery fenced; ordinary executor drains to terminal");
            }
            drop(terminal_custody);
        }
    }

    /// Authorize exact function output only after independent Meerkat
    /// execution terminality has been recorded. This does not claim or send.
    pub async fn authorize_responses_submission(
        &self,
        completion: &ExperimentalLiveBridgeExecutionCompletion,
        output_kind: meerkat_core::LiveBridgeOutputKind,
        exact_output: &str,
    ) -> Result<LiveBridgeSubmissionAuthority, String> {
        let digest = live_bridge_submission_output_digest(exact_output)?;
        self.runtime
            .authorize_live_bridge_submission(completion.terminal(), output_kind, &digest)
            .await
            .map_err(|error| error.to_string())
    }

    /// Consume the one durable pre-IO claim. A failure before this method
    /// returns is pre-accept. After it returns, callers must not retry by
    /// claiming another attempt.
    pub async fn claim_responses_submission_attempt(
        &self,
        submission: &LiveBridgeSubmissionAuthority,
    ) -> Result<LiveBridgeSubmissionAttemptAuthority, String> {
        self.runtime
            .claim_live_bridge_submission_attempt(submission)
            .await
            .map_err(|error| error.to_string())
    }

    /// Record only that the exact output reached the local transport write
    /// boundary. Provider processing remains unresolved.
    pub async fn record_responses_submission_local_write(
        &self,
        attempt: LiveBridgeSubmissionAttemptAuthority,
    ) -> Result<LiveBridgeSubmissionReceipt, String> {
        self.runtime
            .record_live_bridge_submission_local_write(attempt)
            .await
            .map_err(|error| error.to_string())
    }

    /// Settle the server-owned Responses call from an exact provider
    /// observation. Local write alone must never call this as processed.
    pub async fn resolve_responses_submission(
        &self,
        submission: &LiveBridgeSubmissionAuthority,
        observation: meerkat_core::LiveBridgeSubmissionObservation,
    ) -> Result<LiveBridgeSubmissionReceipt, String> {
        let receipt = self
            .runtime
            .resolve_live_bridge_submission(submission, observation)
            .await
            .map_err(|error| error.to_string())?;
        let admission = submission.terminal().admission();
        drive_responses_retirement_after_persisted_fact(
            self.runtime.as_ref(),
            self.responses_pending_retirements.as_ref(),
            admission.session_id(),
            admission.operation(),
            &self.responses_projection_shutdown.cancellation,
        )
        .await;
        Ok(receipt)
    }

    /// Reconcile a claimed submission whose process lost exact settlement.
    /// The receipt has no transport authority and cannot resend.
    pub async fn recover_responses_submission(
        &self,
        completion: &ExperimentalLiveBridgeExecutionCompletion,
    ) -> Result<LiveBridgeRecoveredSubmissionReceipt, String> {
        let admission = completion.terminal().admission();
        let receipt = self
            .runtime
            .recover_live_bridge_submission(admission.session_id(), admission.operation())
            .await
            .map_err(|error| error.to_string())?;
        drive_responses_retirement_after_persisted_fact(
            self.runtime.as_ref(),
            self.responses_pending_retirements.as_ref(),
            admission.session_id(),
            admission.operation(),
            &self.responses_projection_shutdown.cancellation,
        )
        .await;
        Ok(receipt)
    }

    async fn settle_responses_retirement_debt_for_binding(&self, binding: &ProviderWebrtcBinding) {
        let pending = self
            .responses_pending_retirements
            .lock()
            .await
            .values()
            .filter(|(session_id, operation)| {
                session_id == binding.session_id()
                    && operation.domain_correlation().channel_id() == binding.channel_id()
            })
            .cloned()
            .collect::<Vec<_>>();
        for (session_id, operation) in pending {
            drive_responses_retirement_after_persisted_fact(
                self.runtime.as_ref(),
                self.responses_pending_retirements.as_ref(),
                &session_id,
                &operation,
                &self.responses_projection_shutdown.cancellation,
            )
            .await;
        }
    }

    /// Capture `session_id`'s ClientContext restart inventory if the startup
    /// capture deferred it (its member was not materialized then) and nothing
    /// captured it since. A channel is being prepared on it, so MeerkatMachine
    /// holds it registered; refused typed when it does not, or when the
    /// capture fails, and nothing is prepared then.
    async fn capture_deferred_session_before_channel(
        &self,
        session_id: &SessionId,
    ) -> Result<(), ClientContextRestartPrepareRefusal> {
        let reason = match self
            .client_context_restart_inventory_ready
            .capture_deferred_before_channel(self, session_id)
            .await
        {
            Ok(
                ClientContextRestartDeferredCapture::NotDeferred
                | ClientContextRestartDeferredCapture::Captured { .. },
            ) => return Ok(()),
            Ok(ClientContextRestartDeferredCapture::Unregistered) => {
                "MeerkatMachine holds no registration for the session".to_string()
            }
            Err(reason) => reason,
        };
        Err(
            ClientContextRestartPrepareRefusal::DeferredSessionUnavailable {
                session_id: session_id.clone(),
                reason,
            },
        )
    }

    async fn prepare_bound_channel(
        &self,
        runtime_binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
    ) -> Result<(), String> {
        if !self
            .client_context_restart_reconciler_armed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(
                "experimental live startup recovery was not armed on a Tokio runtime".to_string(),
            );
        }
        // The startup capture never waits on a dormant member, so this wait
        // is short; one that cannot complete (a Mob restore that keeps
        // failing) refuses the channel after the bound instead of holding it.
        self.client_context_restart_inventory_ready
            .wait_bounded(CLIENT_CONTEXT_RESTART_PREPARE_BOUND)
            .await
            .map_err(|refusal| refusal.to_string())?;
        // A session whose member was dormant at the startup capture is
        // captured now, before this channel can admit its first operation.
        self.capture_deferred_session_before_channel(runtime_binding.session_id())
            .await
            .map_err(|refusal| refusal.to_string())?;
        control
            .active_binding(runtime_binding.session_id())
            .await
            .filter(|binding| {
                binding.channel_id() == runtime_binding.channel_id()
                    && binding.runtime_generation().get() == runtime_binding.generation()
                    && binding.runtime_fence().get() == runtime_binding.fence_token()
            })
            .ok_or_else(|| "experimental live control binding is unavailable".to_string())?;
        reserve_bound_channel(&self.bound_channels, runtime_binding).await
    }

    async fn run_bound_channel(
        &self,
        runtime_binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
    ) {
        let Some(cancellation) =
            begin_bound_channel_run(&self.bound_channels, &runtime_binding).await
        else {
            return;
        };
        let binding = control
            .active_binding(runtime_binding.session_id())
            .await
            .filter(|binding| {
                binding.channel_id() == runtime_binding.channel_id()
                    && binding.runtime_generation().get() == runtime_binding.generation()
                    && binding.runtime_fence().get() == runtime_binding.fence_token()
            });
        if let Some(binding) = binding {
            self.run_channel(binding, control, cancellation).await;
        } else {
            self.cancel_channel_binding(&provider_binding_from_runtime(&runtime_binding))
                .await;
        }
        finish_bound_channel_run(&self.bound_channels, &runtime_binding).await;
    }

    async fn deactivate_bound_channel(
        &self,
        runtime_binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), String> {
        release_bound_channel(&self.bound_channels, runtime_binding).await?;
        self.cancel_channel_binding(&provider_binding_from_runtime(runtime_binding))
            .await;
        Ok(())
    }

    /// Candidate-only projection used by the direct Gate0 harness to ask the
    /// SessionDocument owner to seal the provider-final transcript for the
    /// exact provisional handoff already admitted by this coordinator.
    ///
    /// This returns no worker, tool, release, or provider authority. The
    /// caller must still obtain sealed final evidence from the session owner
    /// and return it through `reconcile_exact_final`.
    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[doc(hidden)]
    pub async fn __gate0_candidate_provisional(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        turn_adapter_key: &str,
    ) -> Result<ProvisionalLiveHandoff, String> {
        if turn_adapter_key.trim().is_empty() {
            return Err("Gate0 final turn key is empty".to_string());
        }
        self.retained
            .lock()
            .await
            .values()
            .find(|retained| {
                retained.runtime_binding.session_id() == session_id
                    && retained.runtime_binding.channel_id() == channel_id
                    && retained.provisional.correlation().provider().user_turn_id()
                        == turn_adapter_key
            })
            .map(|retained| retained.provisional.clone())
            .ok_or_else(|| "Gate0 final turn has no exact admitted provisional handoff".to_string())
    }

    #[allow(
        clippy::while_let_loop,
        reason = "the select loop has explicit cancellation, stream-end, binding-mismatch, and error exits"
    )]
    async fn run_channel(
        &self,
        binding: ProviderWebrtcBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
        cancellation: CancellationToken,
    ) {
        loop {
            // Every exit ends the channel's delegation custody and closes its
            // retained results, so each one is logged with its reason.
            let observation = match tokio::select! {
                biased;
                () = cancellation.cancelled() => {
                    tracing::info!(channel_id = %binding.channel_id(), "live delegation channel loop ended: bound run cancelled");
                    break;
                }
                observation = control.next_observation(&binding) => observation,
            } {
                Ok(Some(observation)) => observation,
                Ok(None) => {
                    tracing::info!(channel_id = %binding.channel_id(), "live delegation channel loop ended: the observation stream ended");
                    break;
                }
                Err(error) => {
                    tracing::warn!(channel_id = %binding.channel_id(), %error, "live delegation channel loop ended: the observation stream failed");
                    break;
                }
            };
            match observation {
                ExperimentalGptLiveControlObservation::Provider(observation) => {
                    if observation.binding() != &binding {
                        tracing::warn!(channel_id = %binding.channel_id(), "live delegation channel loop ended: an observation carried another binding");
                        break;
                    }
                    if let LiveSidebandObservationKind::UserTurnContinuesDelegation {
                        turn,
                        delegation,
                        transcript,
                    } = observation.kind()
                    {
                        self.steer_continuation(PendingContinuation {
                            provider_binding: binding.clone(),
                            delegation: delegation.clone(),
                            continuation_id:
                                meerkat::experimental_gpt_live::live_user_transcript_item_id(turn),
                            transcript: transcript.clone(),
                        })
                        .await;
                        continue;
                    }
                    if let LiveSidebandObservationKind::DelegationRequested {
                        turn,
                        delegation,
                        final_transcript,
                        request_transcript,
                        assistant_context,
                        represented_user_rows,
                    } = observation.kind()
                        && let Err(error) = self
                            .start_client_context_delegation(
                                &binding,
                                Arc::clone(&control),
                                turn.clone(),
                                delegation.clone(),
                                final_transcript.clone(),
                                represented_user_rows.clone(),
                                LiveDelegationExecutorInput {
                                    request_transcript: request_transcript.clone(),
                                    assistant_context: assistant_context.clone(),
                                },
                            )
                            .await
                    {
                        tracing::warn!(error, "experimental live delegation start failed closed");
                    }
                }
                ExperimentalGptLiveControlObservation::AppendResolved(resolution) => {
                    let (authority, outcome) = resolution.into_parts();
                    let runtime_binding = match self
                        .runtime
                        .live_delegation_runtime_binding(
                            authority.session_id(),
                            authority.channel_id(),
                        )
                        .await
                    {
                        Ok(binding) => binding,
                        Err(error) => {
                            tracing::warn!(%error, "live append resolution lost runtime binding");
                            continue;
                        }
                    };
                    if let Err(error) = self
                        .runtime
                        .resolve_live_context_append(
                            runtime_binding.runtime_id(),
                            runtime_binding.fence_token(),
                            runtime_binding.generation(),
                            &authority,
                            outcome,
                        )
                        .await
                    {
                        tracing::warn!(%error, "generated live append resolution failed");
                    }
                }
                ExperimentalGptLiveControlObservation::ResultDeliveryResolved(resolution) => {
                    let (authority, observation) = resolution.into_parts();
                    let operation_id = authority.operation().operation_id().clone();
                    let resolution = retry_reconciled_cleanup_step(
                        "fallback-result-delivery-resolution",
                        || {
                            self.runtime
                                .resolve_live_delegation_result_delivery(&authority, observation)
                        },
                    )
                    .await;
                    match resolution {
                        LiveDelegationResultDeliveryResolution::Resolved(receipt)
                            if !receipt.retry_allowed() =>
                        {
                            let retained = self.retained.lock().await.get(&operation_id).cloned();
                            if let Some(retained) = retained {
                                if observation
                                    == LiveDelegationResultDeliveryObservation::InterruptedByClose
                                {
                                    // Never crossed the boundary: post-close
                                    // merge, as in `try_release_retained_result`.
                                    retained.result.lock().await.dispatch_crossed = false;
                                    self.merge_result_after_channel_close(&retained).await;
                                } else {
                                    self.remove_retained_delegation(&retained).await;
                                }
                            }
                        }
                        LiveDelegationResultDeliveryResolution::AmbiguityRecovery(recovery) => {
                            self.retain_and_realize_result_recovery(recovery).await;
                            let retained = self.retained.lock().await.get(&operation_id).cloned();
                            if let Some(retained) = retained {
                                self.remove_retained_delegation(&retained).await;
                            }
                        }
                        LiveDelegationResultDeliveryResolution::Resolved(_) => {
                            tracing::warn!(
                                %operation_id,
                                "generated fallback result delivery unexpectedly allowed retry"
                            );
                        }
                    }
                }
            }
        }
        self.cancel_channel_binding(&binding).await;
    }

    async fn observe_provider_lifecycle(
        &self,
        observation: &LiveSidebandObservation,
    ) -> Result<(), ExperimentalLiveLifecycleObservationError> {
        let key = (
            observation.binding().session_id().clone(),
            observation.binding().channel_id().clone(),
        );
        let bound = self
            .bound_channels
            .lock()
            .await
            .get(&key)
            .is_some_and(|custody| {
                custody.binding.session_id() == observation.binding().session_id()
                    && custody.binding.channel_id() == observation.binding().channel_id()
                    && custody.binding.generation()
                        == observation.binding().runtime_generation().get()
                    && custody.binding.fence_token() == observation.binding().runtime_fence().get()
                    && matches!(
                        custody.phase,
                        BoundChannelPhase::Prepared | BoundChannelPhase::Running
                    )
            });
        if !bound {
            return Err(ExperimentalLiveLifecycleObservationError::CustodyLost(
                "provider lifecycle observation has no exact running channel custody".to_string(),
            ));
        }
        let applied = self.apply_provider_lifecycle(observation).await;
        match applied {
            Ok(()) => Ok(()),
            Err(reason) => Err(self.classify_lifecycle_failure(observation, reason).await),
        }
    }

    /// A lifecycle fact the runtime did not apply is a refusal while the
    /// observation's channel is still bound in the machine with the same
    /// fence and generation; once that binding is gone (the channel closed or
    /// was rebound under the observation), nothing further can be applied and
    /// the failure is lost custody. Both are typed state reads, never a
    /// reading of the error text.
    async fn classify_lifecycle_failure(
        &self,
        observation: &LiveSidebandObservation,
        reason: String,
    ) -> ExperimentalLiveLifecycleObservationError {
        let binding = observation.binding();
        let bound = self
            .runtime
            .live_delegation_runtime_binding(binding.session_id(), binding.channel_id())
            .await
            .is_ok_and(|runtime_binding| {
                runtime_binding.generation() == binding.runtime_generation().get()
                    && runtime_binding.fence_token() == binding.runtime_fence().get()
            });
        if bound {
            ExperimentalLiveLifecycleObservationError::Refused(reason)
        } else {
            ExperimentalLiveLifecycleObservationError::CustodyLost(reason)
        }
    }

    async fn apply_provider_lifecycle(
        &self,
        observation: &LiveSidebandObservation,
    ) -> Result<(), String> {
        match observation.kind() {
            LiveSidebandObservationKind::TurnStarted {
                role: meerkat_live::LiveSidebandTurnRole::User,
                ..
            } => self.observe_turn_started(observation).await,
            LiveSidebandObservationKind::TurnFinished {
                role: meerkat_live::LiveSidebandTurnRole::User,
                ..
            } => self.observe_turn_finished(observation).await,
            LiveSidebandObservationKind::DelegationRequested {
                delegation,
                turn,
                final_transcript,
                ..
            } => {
                // In client mode the joined delegation is the provider's sole
                // terminal observation for this user turn. Project that exact
                // terminal fact into conversational lifecycle authority before
                // the provider can begin its assistant acknowledgement. The
                // ordinary transcript adapter must not see a duplicate user
                // final - canonical delegation commitment remains below.
                let terminal = LiveSidebandObservation::new(
                    observation.binding().clone(),
                    LiveSidebandObservationKind::TurnFinished {
                        turn: turn.clone(),
                        role: meerkat_live::LiveSidebandTurnRole::User,
                        transcript: final_transcript.clone(),
                    },
                );
                self.observe_delegation_turn_finished(&terminal, delegation, final_transcript)
                    .await
            }
            // The outer context-mirror host owns the one-shot assistant-turn
            // correlation used by canonical playback projection. Repeating
            // that transition here would consume the same authority twice.
            LiveSidebandObservationKind::TurnStarted { .. }
            | LiveSidebandObservationKind::TurnFinished { .. }
            | LiveSidebandObservationKind::TurnSnapshotDelta { .. } => Ok(()),
            _ => Err("provider lifecycle seam received a non-lifecycle observation".to_string()),
        }
    }

    async fn observe_turn_started(
        &self,
        observation: &LiveSidebandObservation,
    ) -> Result<(), String> {
        let authority = self
            .runtime
            .observe_live_provider_turn_started(observation)
            .await
            .map_err(|error| error.to_string())?;
        let key = (
            authority.binding().session_id().clone(),
            authority.binding().channel_id().clone(),
        );
        let mut turns = self.active_user_turns.lock().await;
        if authority.superseded_held_turn() {
            // The machine took this start in place of a turn it still held
            // open (the held turn's end never reached it) and abandoned that
            // turn. The record kept here for the held turn goes with it: left
            // in place it would refuse this start after the machine recorded
            // it, and then refuse the delegation joined to this turn.
            tracing::warn!(
                channel_id = %authority.binding().channel_id(),
                superseding_interaction_id = %authority.interaction_id(),
                "a user turn started on a voice channel whose earlier turn never ended; the earlier turn is abandoned"
            );
            turns.remove(&key);
        }
        if turns.contains_key(&key) {
            return Err(
                "provider turn start duplicated an active local turn projection".to_string(),
            );
        }
        turns.insert(key, ActiveProviderTurn { authority });
        Ok(())
    }

    async fn observe_turn_finished(
        &self,
        observation: &LiveSidebandObservation,
    ) -> Result<(), String> {
        let finished = self
            .runtime
            .observe_live_provider_turn_finished(observation)
            .await
            .map_err(|error| error.to_string())?;
        let key = (
            finished.binding().session_id().clone(),
            finished.binding().channel_id().clone(),
        );
        let started = self
            .active_user_turns
            .lock()
            .await
            .remove(&key)
            .ok_or_else(|| {
                "provider turn finish has no local started-turn projection".to_string()
            })?;
        if started.authority.binding() != finished.binding()
            || started.authority.interaction_id() != finished.interaction_id()
            || started.authority.provider_turn_ref() != finished.provider_turn_ref()
        {
            return Err("provider turn finish does not match the exact started turn".to_string());
        }
        // Wake the owned delivery task even if the final transcript is empty
        // or already committed; ingress must not await its own provider ACK.
        self.runtime.wake_live_context_outbox(finished.binding());
        Ok(())
    }

    async fn observe_delegation_turn_finished(
        &self,
        observation: &LiveSidebandObservation,
        delegation: &LiveSidebandDelegationRef,
        final_transcript: &str,
    ) -> Result<(), String> {
        let provider_binding = observation.binding();
        let channel_key = (
            provider_binding.session_id().clone(),
            provider_binding.channel_id().clone(),
        );
        let started = self
            .active_user_turns
            .lock()
            .await
            .get(&channel_key)
            .map(|active| active.authority.clone())
            .ok_or_else(|| {
                "client delegation final has no local started-turn projection".to_string()
            })?;
        let LiveSidebandObservationKind::TurnFinished { turn, .. } = observation.kind() else {
            return Err("client delegation final requires a typed terminal user turn".to_string());
        };
        if started.binding().session_id() != provider_binding.session_id()
            || started.binding().channel_id() != provider_binding.channel_id()
            || started.binding().fence_token() != provider_binding.runtime_fence().get()
            || started.binding().generation() != provider_binding.runtime_generation().get()
            || started.provider_turn_ref() != turn.adapter_key()
        {
            return Err(
                "client delegation final does not match the exact started turn".to_string(),
            );
        }
        // The joined delegation is the provider's terminal observation for
        // the channel's open user turn whether or not the delegation itself
        // can be admitted. A delegation that is refused (it carries no
        // request, or the machine refuses its admission) fails closed on its
        // own; the turn it ended is still over, so the channel admits the
        // turns that follow it.
        let (operation, provisional, runtime_binding) = match self
            .admit_joined_delegation(&started, turn, delegation, final_transcript)
            .await
        {
            Ok(admitted) => admitted,
            Err(refusal) => {
                self.end_user_turn_of_refused_delegation(observation, &channel_key)
                    .await;
                return Err(refusal);
            }
        };
        let finished = self
            .runtime
            .observe_live_provider_turn_finished(observation)
            .await
            .map_err(|error| error.to_string())?;
        self.active_user_turns.lock().await.remove(&channel_key);
        if started.binding() != finished.binding()
            || started.interaction_id() != finished.interaction_id()
            || started.provider_turn_ref() != finished.provider_turn_ref()
        {
            return Err(
                "client delegation final does not match the exact finished turn".to_string(),
            );
        }
        let completed_key = (
            finished.binding().session_id().clone(),
            finished.binding().channel_id().clone(),
            finished.provider_turn_ref().to_string(),
        );
        #[cfg(test)]
        {
            let gate = self
                .delegation_custody_gate_for_test
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((entered, resume)) = gate {
                let _ = entered.send(operation.operation_id().clone());
                let _ = resume.await;
            }
        }
        if self
            .completed_delegation_turns
            .lock()
            .await
            .insert(
                completed_key.clone(),
                CompletedDelegationTurn {
                    authority: finished.clone(),
                    operation,
                    provisional,
                    runtime_binding,
                    delegation_ref: delegation.adapter_key().to_string(),
                },
            )
            .is_some()
        {
            return Err("client delegation final duplicated completed-turn custody".to_string());
        }
        // A close whose sweep ran after this admission closed the channel's
        // delegation intake and drained nothing of it: no channel loop will
        // claim this delegation and no sweep will settle it. The machine
        // cancels it, as the close cancels an admitted delegation no loop
        // claimed.
        if self
            .runtime
            .live_delegation_intake_closed(
                provider_binding.session_id(),
                provider_binding.channel_id(),
            )
            .await
            .unwrap_or(false)
        {
            let unclaimed = self
                .completed_delegation_turns
                .lock()
                .await
                .remove(&completed_key);
            if let Some(unclaimed) = unclaimed
                && let Err(error) = self
                    .runtime
                    .cancel_queued_live_delegation(&unclaimed.runtime_binding, &unclaimed.operation)
                    .await
            {
                tracing::warn!(
                    %error,
                    operation_id = %unclaimed.operation.operation_id(),
                    "an admitted delegation whose custody landed after its channel's close could not be cancelled"
                );
            }
        }
        self.runtime.wake_live_context_outbox(finished.binding());
        Ok(())
    }

    /// Admit the client delegation the provider joined to the channel's open
    /// user turn `started`: build its exact provisional handoff from the
    /// turn's final transcript and admit it while the turn's interaction is
    /// still active. A refusal (a transcript without words is no request; the
    /// machine refuses the admission) admits nothing.
    async fn admit_joined_delegation(
        &self,
        started: &meerkat_runtime::meerkat_machine::LiveProviderTurnStartedAuthority,
        turn: &LiveSidebandTurnRef,
        delegation: &LiveSidebandDelegationRef,
        final_transcript: &str,
    ) -> Result<
        (
            ExactOperationIdentity<LiveUserTurnCorrelation>,
            ProvisionalLiveHandoff,
            meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        ),
        String,
    > {
        let provider_correlation =
            OpaqueProviderCorrelation::new(delegation.adapter_key(), turn.adapter_key())
                .map_err(|error| error.to_string())?;
        let correlation = LiveUserTurnCorrelation::new(
            started.binding().channel_id().clone(),
            started.interaction_id(),
            provider_correlation,
        )
        .map_err(|error| error.to_string())?;
        let runtime_binding = self
            .runtime
            .live_delegation_runtime_binding(
                started.binding().session_id(),
                correlation.channel_id(),
            )
            .await
            .map_err(|error| error.to_string())?;
        if runtime_binding.fence_token() != started.binding().fence_token()
            || runtime_binding.generation() != started.binding().generation()
        {
            return Err("delegation observation has a stale runtime binding".to_string());
        }
        let operation = ExactOperationIdentity::for_domain(OperationId::new(), correlation);
        let provisional = ProvisionalLiveHandoff::new(
            operation.domain_correlation().clone(),
            final_transcript,
            LiveHandoffInputProvenance::ProvisionalTranscriptSnapshot,
        )
        .map_err(|error| error.to_string())?;
        // The provider can start its assistant acknowledgement immediately
        // after the joined delegation turn. Admit the exact provisional join
        // while the generated interaction is still active; the caller then
        // closes the conversational turn. Earlier delegations on this channel
        // keep running: arrival never cancels or supersedes them. Canonical
        // transcript reconciliation and all executor authority remain
        // control-owned.
        #[cfg(test)]
        {
            let gate = self
                .delegation_admission_gate_for_test
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((entered, resume)) = gate {
                let _ = entered.send(());
                let _ = resume.await;
            }
        }
        self.runtime
            .admit_live_delegation(&runtime_binding, &operation, &provisional)
            .await
            .map_err(|error| error.to_string())?;
        Ok((operation, provisional, runtime_binding))
    }

    /// End the provider user turn a refused client delegation was joined to.
    /// The machine completes the exact turn, as it does for a turn a speaker
    /// change finished, and the local started-turn projection goes with it.
    /// A turn the machine does not complete (its channel unbound under the
    /// observation) keeps its projection: the channel's close settles both.
    async fn end_user_turn_of_refused_delegation(
        &self,
        observation: &LiveSidebandObservation,
        channel_key: &ActiveChannelKey,
    ) {
        match self
            .runtime
            .observe_live_provider_turn_finished(observation)
            .await
        {
            Ok(finished) => {
                self.active_user_turns.lock().await.remove(channel_key);
                self.runtime.wake_live_context_outbox(finished.binding());
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the user turn a refused live delegation was joined to could not be ended"
                );
            }
        }
    }

    /// Client-context capability only. The provider-final transcript remains
    /// provisional until the canonical session owner commits it and runtime
    /// reconciliation confirms the exact digest. No executor model or tool
    /// work starts before that boundary.
    #[expect(
        clippy::too_many_arguments,
        reason = "the delegation join carries provider identity, the final transcript and its represented rows, and the executor window"
    )]
    async fn start_client_context_delegation(
        &self,
        provider_binding: &ProviderWebrtcBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
        turn: LiveSidebandTurnRef,
        delegation: LiveSidebandDelegationRef,
        final_transcript: String,
        represented_user_rows: Vec<meerkat_core::RepresentedLiveUserRow>,
        executor_input: LiveDelegationExecutorInput,
    ) -> Result<(), String> {
        tracing::debug!("client-context control received an exact delegation join");
        let session_id = provider_binding.session_id();
        let channel_key = (session_id.clone(), provider_binding.channel_id().clone());
        let completed_key = (
            session_id.clone(),
            provider_binding.channel_id().clone(),
            turn.adapter_key().to_string(),
        );
        let completed_turn = self
            .completed_delegation_turns
            .lock()
            .await
            .get(&completed_key)
            .cloned()
            .ok_or_else(|| "delegation has no exact completed provider turn".to_string())?;
        if completed_turn.authority.binding().channel_id() != provider_binding.channel_id()
            || completed_turn.authority.binding().session_id() != session_id
            || completed_turn.authority.provider_turn_ref() != turn.adapter_key()
            || completed_turn.delegation_ref != delegation.adapter_key()
            || completed_turn.provisional.executor_input() != final_transcript
        {
            return Err(
                "delegation turn ref does not match the completed generated turn".to_string(),
            );
        }
        let operation = completed_turn.operation;
        let provisional = completed_turn.provisional;
        let runtime_binding = completed_turn.runtime_binding;
        tracing::debug!(
            operation_id = %operation.operation_id(),
            "client-context control claimed pre-admitted delegation custody"
        );
        if runtime_binding.fence_token() != provider_binding.runtime_fence().get()
            || runtime_binding.generation() != provider_binding.runtime_generation().get()
        {
            return Err("delegation observation has a stale runtime binding".to_string());
        }
        let (_, mob_handle, source_identity) = self
            .mobs
            .live_member_owner(session_id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| {
                "live delegation requires a durable Meerkat-Mob member owner".to_string()
            })?;
        self.admit_scheduled_delegation(
            provider_binding,
            control,
            channel_key,
            operation,
            provisional,
            runtime_binding,
            mob_handle,
            source_identity,
            delegation,
            turn,
            final_transcript,
            represented_user_rows,
            executor_input,
        )
        .await;
        self.completed_delegation_turns
            .lock()
            .await
            .remove(&completed_key);
        Ok(())
    }

    /// The mob's shared WorkGraph as this mob's members see it. Members build
    /// in `mob.<id>`, and the host state rescopes its service to that realm;
    /// a host without a WorkGraph store leaves the channel on a strict serial
    /// queue instead of starting forks that can never build.
    fn voice_workgraph(&self, mob_handle: &MobHandle) -> Option<VoiceWorkGraph> {
        match self
            .mobs
            .workgraph_service_for_mob(&mob_handle.definition().id)
        {
            Ok(Some(service)) => Some(VoiceWorkGraph::new(service)),
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(
                    %error,
                    mob_id = %mob_handle.definition().id,
                    "mob WorkGraph service unavailable; voice delegation runs serially"
                );
                None
            }
        }
    }

    /// Concurrent worker bound for one channel. The generated machine caps
    /// forks; an existing member executes one admitted turn at a time, so
    /// that policy is strictly serial regardless of the machine cap.
    fn channel_worker_cap(&self) -> usize {
        match self.execution_policy {
            LiveDelegationExecutionPolicy::DurableFork => LIVE_DELEGATION_CHANNEL_WORKER_CAP,
            LiveDelegationExecutionPolicy::ExistingMember => 1,
        }
    }

    /// Place an admitted delegation into its channel schedule and wake the
    /// schedule. The canonical transcript commit and reconciliation happen
    /// when the item is dispatched (see [`Self::start_scheduled_delegation`]):
    /// they wait, bounded, for the source member's turn boundary, and that
    /// wait must never hold up the channel's observation loop.
    #[allow(
        clippy::too_many_arguments,
        reason = "this exact delegation boundary carries independent provider, runtime, mob, and operation authorities"
    )]
    async fn admit_scheduled_delegation(
        &self,
        provider_binding: &ProviderWebrtcBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
        channel_key: ActiveChannelKey,
        operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
        provisional: ProvisionalLiveHandoff,
        runtime_binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        mob_handle: MobHandle,
        source_identity: AgentIdentity,
        delegation: LiveSidebandDelegationRef,
        turn: LiveSidebandTurnRef,
        final_transcript: String,
        represented_user_rows: Vec<meerkat_core::RepresentedLiveUserRow>,
        executor_input: LiveDelegationExecutorInput,
    ) {
        let request_words = delegation_title_transcript(
            &final_transcript,
            &represented_user_rows,
            &executor_input.request_transcript,
        );
        let title = narration_title(request_words);
        let request = post_close_request(request_words);
        let workgraph = self.voice_workgraph(&mob_handle);
        let work = match workgraph.as_ref() {
            Some(workgraph) => match workgraph
                .create_item(
                    provider_binding.channel_id(),
                    provider_binding.session_id(),
                    delegation.adapter_key(),
                    operation.operation_id(),
                    &executor_input.request_transcript,
                )
                .await
            {
                Ok(work) => Some(work),
                Err(error) => {
                    tracing::warn!(
                        %error,
                        operation_id = %operation.operation_id(),
                        "voice delegation continues without a WorkGraph item (serial fallback)"
                    );
                    None
                }
            },
            None => None,
        };
        let operation_id = operation.operation_id().clone();
        let pending = PendingDelegation {
            provider_binding: provider_binding.clone(),
            control,
            operation,
            provisional,
            runtime_binding,
            mob_handle,
            source_identity,
            delegation,
            turn,
            final_transcript,
            represented_user_rows,
            executor_input,
            transcript: None,
            workgraph,
            work,
            title,
            request,
            blocked: false,
            deferred: false,
            queued_narrated: false,
            start_attempts: 0,
            waited_on: Vec::new(),
            failed_blockers: Vec::new(),
            folded_steers: Vec::new(),
        };
        {
            let mut schedules = self.schedules.lock().await;
            let schedule = schedules
                .entry(channel_key.clone())
                .or_insert_with(ChannelSchedule::new);
            schedule.pending.insert(operation_id.clone(), pending);
            schedule.queue.push_back(operation_id);
        }
        self.spawn_pump(channel_key);
    }

    /// Wake one channel's schedule off the caller's task. Starting a worker
    /// may wait for the source member's turn boundary (bounded), so the
    /// observation loop that admits delegations never runs the pump inline.
    fn spawn_pump(&self, channel_key: ActiveChannelKey) {
        let coordinator = self.clone();
        self.spawn_held("live delegation schedule pump", async move {
            coordinator.pump_channel_schedule(&channel_key).await;
        });
    }

    /// Start queued delegations while a worker slot is free. An item with a
    /// WorkGraph binding starts when the WorkGraph reports it ready, or when
    /// every item it waited on ended without completing; an item without one
    /// (degraded mode) starts only when nothing else runs. An item that
    /// waited on the item of a delegation still running on the channel is
    /// held until that delegation has ended, so it starts with that
    /// delegation's result. Items deferred after a busy source or a transient
    /// WorkGraph refusal are skipped until their retry wakes the schedule
    /// again. When nothing can start, the items still waiting are narrated as
    /// queued, once each.
    ///
    /// Boxed because a worker's terminal realization pumps the schedule that
    /// starts the next worker: the future type would otherwise be recursive.
    fn pump_channel_schedule<'a>(
        &'a self,
        channel_key: &'a ActiveChannelKey,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(self.pump_channel_schedule_inner(channel_key))
    }

    async fn pump_channel_schedule_inner(&self, channel_key: &ActiveChannelKey) {
        loop {
            let workgraph = {
                let schedules = self.schedules.lock().await;
                let Some(schedule) = schedules.get(channel_key) else {
                    return;
                };
                schedule.queue.iter().find_map(|operation_id| {
                    schedule
                        .pending
                        .get(operation_id)
                        .and_then(|pending| pending.workgraph.clone())
                })
            };
            #[cfg(test)]
            {
                let gate = self
                    .pump_readiness_gate_for_test
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                if let Some((entered, resume)) = gate {
                    let _ = entered.send(());
                    let _ = resume.await;
                }
            }
            let readiness = match workgraph {
                Some(workgraph) => match workgraph.channel_readiness(&channel_key.1).await {
                    Ok(readiness) => Some(readiness),
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            "voice work readiness unavailable; scheduling this pass serially"
                        );
                        None
                    }
                },
                None => None,
            };
            let cap = self.channel_worker_cap();
            let next = {
                let mut schedules = self.schedules.lock().await;
                let Some(schedule) = schedules.get_mut(channel_key) else {
                    return;
                };
                let position = if schedule.running.len() >= cap {
                    None
                } else {
                    schedule.queue.iter().position(|operation_id| {
                        let Some(pending) = schedule.pending.get(operation_id) else {
                            return false;
                        };
                        if pending.deferred {
                            return false;
                        }
                        // A request that waited on another restarts with that
                        // request's result, which is recorded when its
                        // worker's terminal is realized. A worker closes its
                        // own item before its last answer, so the item this
                        // one waited on can be completed, and this one ready,
                        // while that worker still runs. It is held until the
                        // worker has ended: that realization runs the
                        // schedule again.
                        if schedule.waits_on_a_running_delegation(pending) {
                            return false;
                        }
                        match (&pending.work, &readiness) {
                            (Some(work), Some(readiness)) => {
                                readiness.ready.contains(&work.id)
                                    || readiness.blockers_failed.contains_key(&work.id)
                            }
                            _ => schedule.running.is_empty(),
                        }
                    })
                };
                match position
                    .and_then(|index| schedule.queue.remove(index))
                    .and_then(|operation_id| {
                        let pending = schedule.pending.get_mut(&operation_id)?;
                        pending.failed_blockers = pending
                            .work
                            .as_ref()
                            .zip(readiness.as_ref())
                            .and_then(|(work, readiness)| {
                                readiness.blockers_failed.get(&work.id).cloned()
                            })
                            .unwrap_or_default();
                        let pending = pending.clone();
                        let waited = pending
                            .waited_on
                            .iter()
                            .filter_map(|item| schedule.completed_results.get(item).cloned())
                            .collect::<Vec<_>>();
                        schedule.running.insert(operation_id.clone());
                        Some((
                            operation_id,
                            pending,
                            waited,
                            Arc::clone(&schedule.append_lane),
                        ))
                    }) {
                    Some(next) => Some(next),
                    None => {
                        // Nothing can start on this pass: tell the user once
                        // about each item still waiting for a slot or a
                        // dependency. Deferred items carry their own narration.
                        let running_ahead = schedule.running.len();
                        let lane = Arc::clone(&schedule.append_lane);
                        let queued = schedule.queue.iter().cloned().collect::<Vec<_>>();
                        let mut waiting = Vec::new();
                        for operation_id in queued {
                            if let Some(pending) = schedule.pending.get_mut(&operation_id)
                                && !pending.deferred
                                && !pending.queued_narrated
                            {
                                pending.queued_narrated = true;
                                waiting.push(NarrationSubject::from_pending(
                                    pending,
                                    Arc::clone(&lane),
                                ));
                            }
                        }
                        for subject in waiting {
                            self.spawn_narration(
                                subject,
                                LiveDelegationNarrationKind::Queued,
                                running_ahead,
                                Vec::new(),
                                false,
                            );
                        }
                        None
                    }
                }
            };
            let Some((operation_id, pending, waited, lane)) = next else {
                return;
            };
            match self
                .start_scheduled_delegation(channel_key, &pending, waited, Arc::clone(&lane))
                .await
            {
                Ok(()) => {
                    self.spawn_narration(
                        NarrationSubject::from_pending(&pending, lane),
                        LiveDelegationNarrationKind::Claimed,
                        0,
                        Vec::new(),
                        false,
                    );
                }
                Err(ScheduledStartFailure::SourceBusy {
                    source_identity,
                    waited_ms,
                }) => {
                    tracing::info!(
                        operation_id = %operation_id,
                        %source_identity,
                        waited_ms,
                        "source member is mid-turn; voice delegation deferred for a later start"
                    );
                    self.defer_delegation(
                        channel_key,
                        &operation_id,
                        &pending,
                        lane,
                        Some(LiveDelegationNarrationKind::SourceBusy),
                        SOURCE_BUSY_RETRY_DELAY,
                    )
                    .await;
                }
                Err(ScheduledStartFailure::WorkGraph(error)) => {
                    let attempts = pending.start_attempts.saturating_add(1);
                    if attempts <= WORKGRAPH_START_ATTEMPTS {
                        tracing::info!(
                            %error,
                            operation_id = %operation_id,
                            attempts,
                            "voice work item refused the scheduler's claim; retrying shortly"
                        );
                        self.defer_delegation(
                            channel_key,
                            &operation_id,
                            &pending,
                            lane,
                            None,
                            WORKGRAPH_START_RETRY_DELAY,
                        )
                        .await;
                    } else {
                        tracing::warn!(
                            %error,
                            operation_id = %operation_id,
                            attempts,
                            "voice work item kept refusing the scheduler's claim; the request is retired"
                        );
                        self.retire_unstartable_delegation(
                            channel_key,
                            &operation_id,
                            &pending,
                            lane,
                        )
                        .await;
                    }
                }
                Err(ScheduledStartFailure::Failed(error)) => {
                    tracing::warn!(
                        %error,
                        operation_id = %operation_id,
                        "scheduled live delegation failed to start"
                    );
                    self.retire_unstartable_delegation(channel_key, &operation_id, &pending, lane)
                        .await;
                }
            }
        }
    }

    /// Return a delegation that could not start yet to its channel queue,
    /// marked deferred so the current pass moves on to other ready items, and
    /// wake the schedule again after `delay`. A start the machine recorded as
    /// failed (the executor refused with a busy source) is requeued in the
    /// machine first; a deferral before any worker authority was requested
    /// leaves the machine untouched. `narration`, when given, tells the user
    /// why the request has not started.
    async fn defer_delegation(
        &self,
        channel_key: &ActiveChannelKey,
        operation_id: &OperationId,
        pending: &PendingDelegation,
        lane: Arc<Mutex<()>>,
        narration: Option<LiveDelegationNarrationKind>,
        delay: std::time::Duration,
    ) {
        let state = self
            .runtime
            .live_delegation_schedule_state(pending.runtime_binding.session_id(), operation_id)
            .await
            .ok()
            .flatten();
        if state == Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Failed)
            && let Err(error) = self
                .runtime
                .requeue_live_delegation(&pending.runtime_binding, &pending.operation)
                .await
        {
            tracing::warn!(%error, %operation_id, "deferred delegation could not be requeued in the machine");
            self.retire_unstartable_delegation(channel_key, operation_id, pending, lane)
                .await;
            return;
        }
        {
            let mut schedules = self.schedules.lock().await;
            let Some(schedule) = schedules.get_mut(channel_key) else {
                return;
            };
            schedule.running.remove(operation_id);
            // The entry keeps what the start recorded on it (the transcript
            // it committed, the work item it claimed or replaced): a retry
            // never commits the spoken request twice.
            if let Some(entry) = schedule.pending.get_mut(operation_id) {
                entry.blocked = false;
                entry.deferred = true;
                entry.start_attempts = entry.start_attempts.saturating_add(1);
            }
            if !schedule.queue.contains(operation_id) {
                schedule.queue.push_back(operation_id.clone());
            }
        }
        if let Some(kind) = narration {
            self.spawn_narration(
                NarrationSubject::from_pending(pending, lane),
                kind,
                0,
                Vec::new(),
                false,
            );
        }
        let coordinator = self.clone();
        let key = channel_key.clone();
        let operation_id = operation_id.clone();
        self.spawn_held("live delegation deferred start", async move {
            tokio::time::sleep(delay).await;
            if let Some(schedule) = coordinator.schedules.lock().await.get_mut(&key)
                && let Some(entry) = schedule.pending.get_mut(&operation_id)
            {
                entry.deferred = false;
            }
            coordinator.pump_channel_schedule(&key).await;
        });
    }

    /// Commit the delegation's canonical transcript if that has not happened
    /// yet, bind its WorkGraph item to the worker, and start the worker.
    ///
    /// The transcript commit waits at most the source turn bound for the
    /// member's turn-finalization boundary and reports a busy source instead
    /// of blocking behind a running turn. The committed evidence is kept on
    /// the pending item so a later retry never commits twice.
    async fn start_scheduled_delegation(
        &self,
        channel_key: &ActiveChannelKey,
        pending: &PendingDelegation,
        waited: Vec<(String, String)>,
        append_lane: Arc<Mutex<()>>,
    ) -> Result<(), ScheduledStartFailure> {
        #[cfg(test)]
        {
            let gate = self
                .start_gate_for_test
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((entered, resume)) = gate {
                let _ = entered.send(());
                let _ = resume.await;
            }
        }
        let operation_id = pending.operation.operation_id().clone();
        if pending.blocked {
            self.runtime
                .requeue_live_delegation(&pending.runtime_binding, &pending.operation)
                .await
                .map_err(|error| ScheduledStartFailure::Failed(error.to_string()))?;
            if let Some(schedule) = self.schedules.lock().await.get_mut(channel_key)
                && let Some(entry) = schedule.pending.get_mut(&operation_id)
            {
                entry.blocked = false;
            }
        }
        let transcript = match pending.transcript.clone() {
            Some(transcript) => transcript,
            None => {
                let transcript = self.commit_delegation_transcript(pending).await?;
                if let Some(schedule) = self.schedules.lock().await.get_mut(channel_key)
                    && let Some(entry) = schedule.pending.get_mut(&operation_id)
                {
                    entry.transcript = Some(transcript.clone());
                }
                transcript
            }
        };
        let worker_identity = self
            .execution_policy
            .worker_identity(&pending.source_identity, &operation_id);
        let mut member = DelegationMemberOptions::default();
        let mut work = pending.work.clone();
        if self.execution_policy == LiveDelegationExecutionPolicy::DurableFork
            && let Some(current) = work.as_ref()
        {
            let workgraph = pending.workgraph.as_ref().ok_or_else(|| {
                ScheduledStartFailure::Failed(
                    "voice work item exists without a WorkGraph service".to_string(),
                )
            })?;
            if !pending.failed_blockers.is_empty() {
                let replacement = workgraph
                    .replace_after_failed_blockers(
                        current,
                        &pending.failed_blockers,
                        pending.provider_binding.channel_id(),
                        pending.provider_binding.session_id(),
                        pending.delegation.adapter_key(),
                        &operation_id,
                        &pending.executor_input.request_transcript,
                    )
                    .await
                    .map_err(ScheduledStartFailure::WorkGraph)?;
                if let Some(schedule) = self.schedules.lock().await.get_mut(channel_key)
                    && let Some(entry) = schedule.pending.get_mut(&operation_id)
                {
                    entry.work = Some(replacement.clone());
                }
                work = Some(replacement);
            }
            let item = work.as_ref().ok_or_else(|| {
                ScheduledStartFailure::Failed("voice work item vanished before claim".to_string())
            })?;
            workgraph
                .claim(&item.id, worker_identity.as_str())
                .await
                .map_err(ScheduledStartFailure::WorkGraph)?;
            member.additional_instructions = Some(vec![fork_work_instructions(item)]);
            member.grant_workgraph_tools = true;
        }
        let task = task_after_failed_blockers(
            &task_with_waited_results(&delegation_request_text(&pending.executor_input), &waited),
            &pending.failed_blockers,
        );
        self.start_admitted_delegation(
            &pending.provider_binding,
            Arc::clone(&pending.control),
            channel_key.clone(),
            pending.operation.clone(),
            pending.provisional.clone(),
            pending.runtime_binding.clone(),
            pending.mob_handle.clone(),
            pending.source_identity.clone(),
            pending.delegation.clone(),
            transcript.final_evidence,
            transcript.reconciliation,
            pending.workgraph.clone(),
            work,
            pending.title.clone(),
            pending.request.clone(),
            task,
            member,
            append_lane,
        )
        .await
        .map_err(ScheduledStartFailure::from)
    }

    /// Commit the provider-final transcript to the canonical session through
    /// the session owner, bounded by the source turn wait, and reconcile it
    /// with the generated machine. Only `Confirmed` reconciliation lets the
    /// delegation proceed to a worker.
    async fn commit_delegation_transcript(
        &self,
        pending: &PendingDelegation,
    ) -> Result<ConfirmedTranscript, ScheduledStartFailure> {
        let session_id = pending.provider_binding.session_id();
        let final_event = meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
            item_id: pending.turn.adapter_key().to_string(),
            previous_item_id: None,
            content_index: 0,
            text: pending.final_transcript.clone(),
        };
        // A delegation that re-presents committed rows (no user turn was open
        // when it arrived) is confirmed against them; none is appended.
        let committed = if pending.represented_user_rows.is_empty() {
            self.mobs
                .session_service()
                .commit_live_delegation_final_transcript_at_turn_boundary(
                    &self.runtime,
                    session_id,
                    pending.provisional.clone(),
                    final_event,
                    DelegationExecutionService::SOURCE_TURN_BOUNDARY_WAIT,
                )
                .await
        } else {
            self.mobs
                .session_service()
                .commit_live_delegation_represented_transcript_at_turn_boundary(
                    &self.runtime,
                    session_id,
                    pending.provisional.clone(),
                    final_event,
                    pending.represented_user_rows.clone(),
                    DelegationExecutionService::SOURCE_TURN_BOUNDARY_WAIT,
                )
                .await
        }
        .map_err(|error| ScheduledStartFailure::Failed(error.to_string()))?;
        let final_evidence = match committed {
            meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary::Committed(evidence) => evidence,
            meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary::SourceBusy { waited } => {
                return Err(ScheduledStartFailure::SourceBusy {
                    source_identity: pending.source_identity.clone(),
                    waited_ms: u64::try_from(waited.as_millis()).unwrap_or(u64::MAX),
                });
            }
        };
        tracing::debug!(
            operation_id = %pending.operation.operation_id(),
            "client-context control committed canonical final transcript"
        );
        let reconciliation = self
            .runtime
            .reconcile_live_delegation_transcript(
                session_id,
                pending.runtime_binding.runtime_id(),
                pending.runtime_binding.fence_token(),
                pending.runtime_binding.generation(),
                &pending.operation,
                &pending.provisional,
                &final_evidence,
            )
            .await
            .map_err(|error| ScheduledStartFailure::Failed(error.to_string()))?;
        tracing::debug!(
            operation_id = %pending.operation.operation_id(),
            disposition = ?reconciliation.disposition(),
            "client-context control reconciled canonical transcript"
        );
        if reconciliation.disposition() != LiveHandoffReconciliation::Confirmed {
            return Err(ScheduledStartFailure::Failed(
                "canonical final transcript did not confirm the client delegation".to_string(),
            ));
        }
        Ok(ConfirmedTranscript {
            final_evidence,
            reconciliation,
        })
    }

    /// Drop a delegation that cannot start: cancel it in the machine when it
    /// is still queued, fail its WorkGraph item, and tell the user. The
    /// narration is authorized only once the machine holds the item as
    /// Failed or Cancelled, so an unstartable request is never silent. Steers
    /// an earlier start folded for the retry reached no worker: they are
    /// recorded as not delivered.
    async fn retire_unstartable_delegation(
        &self,
        channel_key: &ActiveChannelKey,
        operation_id: &OperationId,
        pending: &PendingDelegation,
        lane: Arc<Mutex<()>>,
    ) {
        let carried = {
            let mut schedules = self.schedules.lock().await;
            let carried = schedules
                .get_mut(channel_key)
                .and_then(|schedule| {
                    schedule.running.remove(operation_id);
                    schedule.pending.remove(operation_id)
                })
                .map(|entry| entry.folded_steers)
                .unwrap_or_default();
            drop_drained_closed_schedule(&mut schedules, channel_key);
            carried
        };
        self.resolve_folded_steers(&pending.runtime_binding, &carried, false)
            .await;
        // An owned delegation that waited out its channel's close is no
        // longer on its way to the source member.
        lock_unpoisoned(&self.running_after_close).remove(operation_id);
        let state = self
            .runtime
            .live_delegation_schedule_state(pending.runtime_binding.session_id(), operation_id)
            .await
            .ok()
            .flatten();
        if matches!(
            state,
            Some(
                meerkat_runtime::live_execution::LiveDelegationScheduleState::Created
                    | meerkat_runtime::live_execution::LiveDelegationScheduleState::Blocked
            )
        ) && let Err(error) = self
            .runtime
            .cancel_queued_live_delegation(&pending.runtime_binding, &pending.operation)
            .await
        {
            tracing::warn!(%error, %operation_id, "unstartable live delegation could not be cancelled");
        }
        if let (Some(workgraph), Some(work)) = (pending.workgraph.as_ref(), pending.work.as_ref())
            && let Err(error) = workgraph
                .close(&work.id, meerkat::WorkStatus::Failed, None)
                .await
        {
            tracing::warn!(%error, %operation_id, "unstartable voice work item could not be closed");
        }
        // Spawned, not awaited: this runs from the channel's schedule pump,
        // which can sit on the observation loop, and the broker may hold the
        // narration behind an unanswered user utterance until the loop reads
        // the output or delegation that releases it. The lane still orders
        // it against the channel's other commentary.
        self.spawn_narration(
            NarrationSubject::from_pending(pending, lane),
            LiveDelegationNarrationKind::Failed,
            0,
            Vec::new(),
            false,
        );
    }

    fn spawn_narration(
        &self,
        subject: NarrationSubject,
        kind: LiveDelegationNarrationKind,
        running_ahead: usize,
        blockers: Vec<String>,
        explicit_block: bool,
    ) {
        let coordinator = self.clone();
        self.spawn_held("live delegation narration", async move {
            coordinator
                .narrate(subject, kind, running_ahead, blockers, explicit_block)
                .await;
        });
    }

    /// Release one templated narration under generated authority, taking the
    /// channel's delegation append lane for the dispatch.
    async fn narrate(
        &self,
        subject: NarrationSubject,
        kind: LiveDelegationNarrationKind,
        running_ahead: usize,
        blockers: Vec<String>,
        explicit_block: bool,
    ) {
        let lane = Arc::clone(&subject.lane);
        let _lane = lane.lock().await;
        self.narrate_on_held_lane(&subject, kind, running_ahead, blockers, explicit_block)
            .await;
    }

    /// Route one utterance continuation to its delegation's worker: steer a
    /// started worker now, hold it for a delegation still queued for a
    /// worker, and leave it an ordinary turn when the delegation has no live
    /// worker any more.
    async fn steer_continuation(&self, continuation: PendingContinuation) {
        if let Some(retained) = self.retained_for_continuation(&continuation).await {
            self.deliver_continuation(retained, continuation).await;
            return;
        }
        let key = (
            continuation.provider_binding.session_id().clone(),
            continuation.provider_binding.channel_id().clone(),
        );
        let queued = self
            .schedules
            .lock()
            .await
            .get(&key)
            .is_some_and(|schedule| {
                schedule
                    .pending
                    .values()
                    .any(|pending| pending.delegation == continuation.delegation)
            });
        if !queued {
            tracing::debug!(
                "utterance continuation has no live delegation worker; it stays an ordinary turn"
            );
            return;
        }
        let delegation = continuation.delegation.clone();
        self.pending_continuations.lock().await.push(continuation);
        // The worker may have started between the two reads above.
        if let Some(retained) = self
            .retained
            .lock()
            .await
            .values()
            .find(|retained| retained.delegation == delegation)
            .cloned()
        {
            self.deliver_pending_continuations(&retained).await;
        }
    }

    async fn retained_for_continuation(
        &self,
        continuation: &PendingContinuation,
    ) -> Option<Arc<RetainedDelegation>> {
        self.retained
            .lock()
            .await
            .values()
            .find(|retained| {
                retained.delegation == continuation.delegation
                    && retained.runtime_binding.channel_id()
                        == continuation.provider_binding.channel_id()
            })
            .cloned()
    }

    /// Take the continuations held for `delegation` while it waited for a
    /// worker, authorize each as a steer (the worker's start is authorized),
    /// and append it to the worker's task, after the steers an earlier start
    /// of the same request already authorized (`carried`, kept over a busy
    /// source). Returns the task and the authority of each folded steer; the
    /// caller records their delivery once a worker started with the task, or
    /// as not delivered when the start is retired, and reconciles each once
    /// its row commits. A held continuation the machine refuses fails the
    /// fold: the caller retires the start instead of running the request
    /// without words the user spoke for it, and every steer folded so far is
    /// recorded as not delivered.
    async fn fold_pending_continuations(
        &self,
        runtime_binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        operation: &ExactOperationIdentity<LiveUserTurnCorrelation>,
        delegation: &LiveSidebandDelegationRef,
        mut task: String,
        carried: Vec<FoldedSteer>,
    ) -> Result<FoldedContinuations, String> {
        let held: Vec<PendingContinuation> = {
            let mut pending = self.pending_continuations.lock().await;
            let (held, waiting): (Vec<_>, Vec<_>) = pending
                .drain(..)
                .partition(|continuation| &continuation.delegation == delegation);
            *pending = waiting;
            held
        };
        let mut folded = carried;
        for continuation in held {
            // A continuation observed twice is one steer.
            if folded
                .iter()
                .any(|(_, earlier)| earlier.continuation_id == continuation.continuation_id)
            {
                continue;
            }
            let digest = continuation_digest(&continuation.transcript);
            match self
                .runtime
                .authorize_live_delegation_steer(
                    runtime_binding,
                    operation,
                    &continuation.continuation_id,
                    &digest,
                )
                .await
            {
                Ok(authority) => folded.push((authority, continuation)),
                Err(error) => {
                    for (authority, _) in &folded {
                        if let Err(error) = self
                            .runtime
                            .resolve_live_delegation_steer_delivery(
                                authority,
                                runtime_binding,
                                false,
                            )
                            .await
                        {
                            tracing::warn!(
                                %error,
                                "a steer of a retired start was not recorded as undelivered"
                            );
                        }
                    }
                    return Err(format!(
                        "held continuation {} was refused as a steer: {error}",
                        continuation.continuation_id
                    ));
                }
            }
        }
        for (_, continuation) in &folded {
            task.push_str("\n\n");
            task.push_str(&continuation_steer_text(&continuation.transcript));
        }
        Ok((task, folded))
    }

    /// Record the delivery of the steers folded into a start's task:
    /// delivered once a worker started with the task, not delivered when the
    /// start is retired. Exactly one outcome per steer.
    async fn resolve_folded_steers(
        &self,
        runtime_binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        folded: &[FoldedSteer],
        delivered: bool,
    ) {
        for (authority, _) in folded {
            if let Err(error) = self
                .runtime
                .resolve_live_delegation_steer_delivery(authority, runtime_binding, delivered)
                .await
            {
                tracing::warn!(%error, delivered, "folded steer delivery outcome was not recorded");
            }
        }
    }

    /// Take the steers an earlier start of this request folded and carried
    /// over a busy source off its schedule entry.
    async fn take_folded_steers(
        &self,
        channel_key: &ActiveChannelKey,
        operation_id: &OperationId,
    ) -> Vec<FoldedSteer> {
        self.schedules
            .lock()
            .await
            .get_mut(channel_key)
            .and_then(|schedule| schedule.pending.get_mut(operation_id))
            .map(|entry| std::mem::take(&mut entry.folded_steers))
            .unwrap_or_default()
    }

    /// Keep the steers a start folded on its request's schedule entry for
    /// the retry of a start that met a busy source. Hands them back when the
    /// entry is gone.
    async fn keep_folded_steers(
        &self,
        channel_key: &ActiveChannelKey,
        operation_id: &OperationId,
        folded: Vec<FoldedSteer>,
    ) -> Result<(), Vec<FoldedSteer>> {
        match self
            .schedules
            .lock()
            .await
            .get_mut(channel_key)
            .and_then(|schedule| schedule.pending.get_mut(operation_id))
        {
            Some(entry) => {
                entry.folded_steers = folded;
                Ok(())
            }
            None => Err(folded),
        }
    }

    /// A queued delegation's worker started: deliver the continuations that
    /// arrived while it waited, each exactly once.
    async fn deliver_pending_continuations(&self, retained: &Arc<RetainedDelegation>) {
        let ready: Vec<PendingContinuation> = {
            let mut pending = self.pending_continuations.lock().await;
            let (ready, waiting): (Vec<_>, Vec<_>) = pending
                .drain(..)
                .partition(|continuation| continuation.delegation == retained.delegation);
            *pending = waiting;
            ready
        };
        for continuation in ready {
            self.deliver_continuation(Arc::clone(retained), continuation)
                .await;
        }
    }

    /// Steer one continuation into the worker under generated steer
    /// authority, then reconcile it against its canonical commit when that
    /// lands (after an existing member's turn ends).
    ///
    /// The authorization runs here, in observation order. The delivery waits
    /// for the worker's next model boundary, which a running tool call (a
    /// shell `sleep`) holds for as long as the tool runs, so it runs in its
    /// own task: awaiting it here stalled the channel's observation loop, and
    /// every later delegation request queued behind one busy worker. The
    /// task chains on the delegation's previous steer, so one delegation's
    /// continuations still land in order. That order holds because the
    /// channel's single observation loop calls this serially: authorization
    /// happens before the chain lock, so concurrent callers could chain out
    /// of authorization order.
    async fn deliver_continuation(
        &self,
        retained: Arc<RetainedDelegation>,
        continuation: PendingContinuation,
    ) {
        let digest = continuation_digest(&continuation.transcript);
        let authority = match self
            .runtime
            .authorize_live_delegation_steer(
                &retained.runtime_binding,
                &retained.operation,
                &continuation.continuation_id,
                &digest,
            )
            .await
        {
            Ok(authority) => authority,
            Err(error) => {
                tracing::debug!(
                    %error,
                    operation_id = %retained.operation.operation_id(),
                    "utterance continuation was not authorized as a steer; it stays an ordinary turn"
                );
                return;
            }
        };
        // Bind the steer to the run it was authorized for: the delegation's
        // run, active on the worker now. A delivery that runs later must not
        // reach another run of a worker that outlives the delegation (an
        // existing member's next queued turn), and the terminal's join must
        // wait only on this run's boundaries.
        let worker = self
            .execution_policy
            .worker_identity(&retained.source_identity, retained.operation.operation_id());
        let worker_session = match retained.mob_handle.as_ref() {
            Some(mob_handle) => mob_handle.resolve_bridge_session_id(&worker).await,
            None => None,
        }
        .unwrap_or_else(|| retained.runtime_binding.session_id().clone());
        let run_id = self
            .runtime
            .live_owner_current_run_id(&worker_session)
            .await;
        let coordinator = self.clone();
        let task_retained = Arc::clone(&retained);
        let hold = self.hold_state("live delegation steer delivery");
        // Chain under the lock; the guard is released before any await.
        let chained = {
            let mut chain = retained
                .steer_delivery_chain
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match (run_id, hold) {
                (Some(run_id), Some(hold)) if !chain.is_closed() => {
                    let delivery = async move {
                        coordinator
                            .deliver_authorized_continuation(
                                task_retained,
                                authority,
                                continuation,
                                worker_session,
                                run_id,
                            )
                            .await
                    };
                    chain.push(hold, delivery);
                    None
                }
                // No run to steer (the worker is not running), the worker's
                // terminal already joined its steers, or the mob state has
                // stood down: the continuation stays an ordinary turn,
                // recorded as not delivered.
                _ => Some((authority, continuation)),
            }
        };
        if let Some((authority, continuation)) = chained {
            self.settle_authorized_continuation(
                retained,
                authority,
                continuation,
                SteerDeliveryOutcome::MissedRun,
            )
            .await;
        }
    }

    /// Deliver one authorized steer at the worker's next model boundary,
    /// record the outcome, and reconcile it at its canonical commit.
    async fn deliver_authorized_continuation(
        &self,
        retained: Arc<RetainedDelegation>,
        authority: meerkat_runtime::live_execution::LiveDelegationSteerAuthority,
        continuation: PendingContinuation,
        worker_session: SessionId,
        run_id: meerkat_core::lifecycle::RunId,
    ) -> SteerDeliveryOutcome {
        // Request-only context straight into the worker's running turn at its
        // next model boundary: no runtime input, no queue, so a continuation
        // that misses the run is NotDelivered and never becomes a turn. The
        // runtime records the contribution on that boundary's receipt.
        let outcome = match meerkat_core::lifecycle::TurnRequestContext::new(
            continuation_steer_text(&continuation.transcript),
        ) {
            Ok(context) => match self
                .runtime
                .deliver_live_owner_request_context_into_run(
                    &worker_session,
                    &run_id,
                    &format!("live-delegation-steer:{}", continuation.continuation_id),
                    vec![context],
                )
                .await
            {
                Ok(meerkat_runtime::live_execution::LiveOwnerContextDelivery::Delivered {
                    boundary_sequence,
                    ..
                }) => {
                    tracing::info!(
                        operation_id = %retained.operation.operation_id(),
                        boundary_sequence,
                        "utterance continuation delivered into its delegation's running turn"
                    );
                    SteerDeliveryOutcome::Delivered { boundary_sequence }
                }
                Ok(meerkat_runtime::live_execution::LiveOwnerContextDelivery::NotDelivered) => {
                    tracing::info!(
                        operation_id = %retained.operation.operation_id(),
                        "utterance continuation missed its worker's run; it stays an ordinary turn"
                    );
                    SteerDeliveryOutcome::MissedRun
                }
                Err(error) => {
                    tracing::warn!(%error, "utterance continuation delivery failed");
                    SteerDeliveryOutcome::Failed
                }
            },
            Err(error) => {
                tracing::warn!(%error, "utterance continuation has no deliverable context");
                SteerDeliveryOutcome::Failed
            }
        };
        self.settle_authorized_continuation(retained, authority, continuation, outcome)
            .await
    }

    /// Record an authorized steer's delivery outcome on the machine and
    /// reconcile it against its canonical commit.
    async fn settle_authorized_continuation(
        &self,
        retained: Arc<RetainedDelegation>,
        authority: meerkat_runtime::live_execution::LiveDelegationSteerAuthority,
        continuation: PendingContinuation,
        outcome: SteerDeliveryOutcome,
    ) -> SteerDeliveryOutcome {
        let delivered = matches!(outcome, SteerDeliveryOutcome::Delivered { .. });
        if let Err(error) = self
            .runtime
            .resolve_live_delegation_steer_delivery(
                &authority,
                &retained.runtime_binding,
                delivered,
            )
            .await
        {
            tracing::warn!(%error, "steer delivery outcome was not recorded");
        }
        self.reconcile_steer_at_commit(retained, authority, continuation);
        outcome
    }

    /// Reconcile one steer when its continuation's canonical row commits:
    /// the facade resolves the commit event, the machine settles the steer.
    fn reconcile_steer_at_commit(
        &self,
        retained: Arc<RetainedDelegation>,
        authority: meerkat_runtime::live_execution::LiveDelegationSteerAuthority,
        continuation: PendingContinuation,
    ) {
        let digest = continuation_digest(&continuation.transcript);
        let runtime = Arc::clone(&self.runtime);
        self.spawn_held("live delegation steer reconciliation", async move {
            let outcome = retained
                .control
                .continuation_commit(
                    &continuation.provider_binding,
                    &continuation.continuation_id,
                )
                .await;
            let (committed, matches) = match &outcome {
                meerkat::experimental_gpt_live::ExperimentalGptLiveContinuationCommit::Committed {
                    text,
                } => (true, continuation_digest(text) == digest),
                meerkat::experimental_gpt_live::ExperimentalGptLiveContinuationCommit::NotCommitted => {
                    (false, false)
                }
            };
            match runtime
                .reconcile_live_delegation_steer(
                    &authority,
                    &retained.runtime_binding,
                    committed,
                    matches,
                )
                .await
            {
                Ok(LiveHandoffReconciliation::Confirmed) => tracing::debug!(
                    operation_id = %retained.operation.operation_id(),
                    "steered continuation confirmed by its canonical commit"
                ),
                Ok(reconciliation) => {
                    tracing::warn!(
                        ?reconciliation,
                        operation_id = %retained.operation.operation_id(),
                        "steered continuation was not confirmed by its canonical commit"
                    );
                    retained.result.lock().await.unconfirmed_continuations += 1;
                }
                Err(error) => {
                    tracing::warn!(%error, "steered continuation reconciliation failed");
                    retained.result.lock().await.unconfirmed_continuations += 1;
                }
            }
        });
    }

    /// Authorize `kind`'s narration exactly as [`Self::narrate_on_held_lane`]
    /// would, but hand it back as an announcement for the result release to
    /// carry in the result's own provider event instead of dispatching it.
    async fn result_announcement(
        &self,
        subject: &NarrationSubject,
        kind: LiveDelegationNarrationKind,
    ) -> Option<LiveDelegationResultAnnouncement> {
        if let Err(skip) = self
            .runtime
            .live_delegation_narration_eligibility(&subject.runtime_binding)
            .await
        {
            tracing::debug!(%skip, ?kind, "live delegation result announcement skipped");
            return None;
        }
        let authority = match self
            .runtime
            .authorize_live_delegation_narration(&subject.runtime_binding, &subject.operation, kind)
            .await
        {
            Ok(authority) => authority,
            Err(error) => {
                tracing::debug!(%error, ?kind, "live delegation result announcement was not authorized");
                return None;
            }
        };
        let text = narration_text(kind, &subject.title, 0, &[], false);
        Some(LiveDelegationResultAnnouncement::new(authority, text))
    }

    /// Tell the provider session that `retained`'s work finished while its
    /// result has not reached it (#1820): its release is refused, or its
    /// delivery waits on the bootstrap barrier. Asked under the machine's
    /// `FinishedPending` narration authority, granted only while the work is
    /// completed with an eligible result not yet handed to delivery, and at
    /// most once in a row. Best effort: the result's own release is
    /// unaffected either way. Once the machine authorizes it, it is not asked
    /// again, whatever its delivery.
    async fn note_finished_pending(&self, retained: &RetainedDelegation) {
        if retained.result.lock().await.finished_noted {
            return;
        }
        let subject = NarrationSubject::from_retained(retained);
        if let Err(skip) = self
            .runtime
            .live_delegation_narration_eligibility(&subject.runtime_binding)
            .await
        {
            tracing::debug!(%skip, "live delegation finished notice skipped");
            return;
        }
        let authority = match self
            .runtime
            .authorize_live_delegation_narration(
                &subject.runtime_binding,
                &subject.operation,
                LiveDelegationNarrationKind::FinishedPending,
            )
            .await
        {
            Ok(authority) => authority,
            Err(error) => {
                tracing::debug!(%error, "live delegation finished notice was not authorized");
                return;
            }
        };
        retained.result.lock().await.finished_noted = true;
        match subject
            .control
            .note_delegation_finished(authority, subject.delegation.clone())
            .await
        {
            Ok(_dispatch) => {
                tracing::info!(
                    operation_id = %retained.operation.operation_id(),
                    "live delegation finished while its result waits to be delivered; the session was told"
                );
            }
            Err(error) => {
                tracing::debug!(%error, "live delegation finished notice was not delivered");
            }
        }
    }

    /// [`Self::narrate`] for a caller that already holds the channel's
    /// delegation append lane. The machine refuses kinds that do not match
    /// the item's schedule state and repeats of the last released kind; a
    /// refusal is not an error here.
    async fn narrate_on_held_lane(
        &self,
        subject: &NarrationSubject,
        kind: LiveDelegationNarrationKind,
        running_ahead: usize,
        blockers: Vec<String>,
        explicit_block: bool,
    ) {
        let text = narration_text(
            kind,
            &subject.title,
            running_ahead,
            &blockers,
            explicit_block,
        );
        self.release_narration_on_held_lane(subject, kind, text)
            .await;
    }

    /// The Failed narration of a worker whose turn completed without an
    /// answer while its work item was not closed as completed. It is released
    /// under the same Failed authority as any failed request, with the
    /// sentence that holds whether or not the worker acted before it ended.
    async fn narrate_ended_without_answer(&self, subject: NarrationSubject) {
        let lane = Arc::clone(&subject.lane);
        let _lane = lane.lock().await;
        let text = ended_without_answer_narration_text(&subject.title);
        self.release_narration_on_held_lane(&subject, LiveDelegationNarrationKind::Failed, text)
            .await;
    }

    /// Release `text` as the narration of `kind` under generated authority,
    /// for a caller that holds the channel's delegation append lane. The
    /// machine authorizes the kind against the item's schedule state; the
    /// sentence is the host's.
    async fn release_narration_on_held_lane(
        &self,
        subject: &NarrationSubject,
        kind: LiveDelegationNarrationKind,
        text: String,
    ) {
        // Lifecycle facts first: a stopped session or a channel that is no
        // longer this worker's active binding cannot grant narration
        // authority, and asking the machine anyway would only surface a
        // guard rejection for a condition already known here.
        if let Err(skip) = self
            .runtime
            .live_delegation_narration_eligibility(&subject.runtime_binding)
            .await
        {
            tracing::debug!(%skip, ?kind, "live delegation narration skipped");
            return;
        }
        let authority = match self
            .runtime
            .authorize_live_delegation_narration(&subject.runtime_binding, &subject.operation, kind)
            .await
        {
            Ok(authority) => authority,
            Err(error) => {
                tracing::debug!(%error, ?kind, "live delegation narration was not authorized");
                return;
            }
        };
        match subject
            .control
            .narrate_delegation(authority, subject.delegation.clone(), text)
            .await
        {
            Ok(ExperimentalGptLiveNarrationDispatch::AwaitingAcknowledgement(waiter)) => {
                if let Err(error) = waiter.resolve().await {
                    tracing::debug!(%error, ?kind, "live delegation narration lost its acknowledgement");
                }
            }
            Ok(ExperimentalGptLiveNarrationDispatch::Resolved(_)) => {}
            Err(error) => {
                tracing::debug!(%error, ?kind, "live delegation narration was not delivered");
            }
        }
    }

    /// The channel closed under a retained result. Stop further provider
    /// delivery attempts and, for an owned fork whose result never crossed
    /// the provider boundary, merge it into the source member exactly once.
    /// The result text is taken under the lock, so whichever of the close
    /// sweep and the delivery task reaches this first merges and the other
    /// finds nothing, whatever order the machine close and the transport
    /// retirement arrive in.
    async fn merge_result_after_channel_close(&self, retained: &Arc<RetainedDelegation>) {
        let undelivered = {
            let mut result = retained.result.lock().await;
            result.terminal_ineligible = true;
            if result.dispatch_crossed {
                None
            } else {
                result.result_text.take()
            }
        };
        if retained.admission.worker_ownership() == LiveDelegationWorkerOwnership::OwnedMember
            && let Some(text) = undelivered
        {
            #[cfg(test)]
            self.post_close_merges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((retained.operation.operation_id().to_string(), text.clone()));
            self.merge_result_into_source(retained, &text).await;
        }
        self.remove_retained_delegation(retained).await;
    }

    /// A worker that finished after its voice channel closed still merges:
    /// its result is queued on the source member as runtime-authored
    /// injected execution context, never as a conversational user row. The
    /// member's reply is an ordinary assistant row; a live channel reopened
    /// on the session treats it as history (it does not start the
    /// conversation there), so the reopened voice stays silent until the
    /// user speaks instead of reading the result aloud unprompted.
    async fn merge_result_into_source(&self, retained: &RetainedDelegation, result_text: &str) {
        let result_spec =
            match BoundedResultSpec::new("gpt_live_delegation_merge", LIVE_DELEGATION_RESULT_BYTES)
            {
                Ok(spec) => spec,
                Err(error) => {
                    tracing::warn!(%error, "post-close voice result merge has no result spec");
                    return;
                }
            };
        let work = WorkSpec::new(
            post_close_merge_text(&retained.title, result_text),
            WorkOrigin::Internal,
        );
        let operation_id = retained.operation.operation_id().clone();
        lock_unpoisoned(&self.merges_awaiting_commit).insert(
            operation_id.clone(),
            retained.runtime_binding.session_id().clone(),
        );
        // The merge reply commits under the delegation's interaction (the
        // delivery correlation below): a reopened channel replays it framed
        // as this request's result, in the user's own words (S104 R3/R4).
        self.runtime.record_post_close_result_title(
            retained.runtime_binding.session_id(),
            retained.operation.domain_correlation().interaction_id(),
            retained.request.clone(),
        );
        let Some(handle) = self
            .start_post_close_merge(retained, work, result_spec)
            .await
        else {
            lock_unpoisoned(&self.merges_awaiting_commit).remove(&operation_id);
            return;
        };
        // The merged reply reaches a reopened channel once it commits; until
        // then the result is still on its way.
        let merges_awaiting_commit = Arc::clone(&self.merges_awaiting_commit);
        self.spawn_held("post-close result merge", async move {
            if let Err(error) = handle.wait().await {
                tracing::warn!(%error, %operation_id, "post-close voice result merge turn did not complete");
            }
            lock_unpoisoned(&merges_awaiting_commit).remove(&operation_id);
        });
    }

    /// Admit the post-close merge turn on the source member, or report why
    /// it could not be admitted.
    async fn start_post_close_merge(
        &self,
        retained: &RetainedDelegation,
        work: WorkSpec,
        result_spec: BoundedResultSpec,
    ) -> Option<meerkat_mob::WorkTurnHandle> {
        let Some(mob_handle) = retained.mob_handle.as_ref() else {
            tracing::warn!(
                operation_id = %retained.operation.operation_id(),
                "post-close voice delegation result has no source mob handle to merge into"
            );
            return None;
        };
        let operation_id = retained.operation.operation_id();
        let delivery_identity = match MobDeliveryIdentity::new(
            format!("live-delegation-merge:{operation_id}"),
            retained
                .operation
                .domain_correlation()
                .interaction_id()
                .to_string(),
        ) {
            Ok(identity) => identity,
            Err(error) => {
                tracing::warn!(
                    %error,
                    %operation_id,
                    "post-close voice delegation result has no valid merge delivery identity"
                );
                return None;
            }
        };
        match mob_handle
            .start_injected_context_work_for_identity_bounded(
                retained.source_identity.clone(),
                work,
                delivery_identity,
                result_spec,
            )
            .await
        {
            Ok(handle) => {
                tracing::info!(
                    operation_id = %retained.operation.operation_id(),
                    "post-close voice delegation result merged into the source member"
                );
                Some(handle)
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    operation_id = %retained.operation.operation_id(),
                    "post-close voice delegation result could not be merged"
                );
                None
            }
        }
    }

    /// Start the executor for one admitted delegation whose worker-start
    /// authority was granted.
    async fn start_delegation_service(
        &self,
        service: &DelegationExecutionService,
        request: DelegationExecutionRequest,
        source_identity: &AgentIdentity,
    ) -> Result<DelegationExecutionHandle, DelegationExecutionError> {
        #[cfg(test)]
        if self
            .source_busy_starts_for_test
            .fetch_update(
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |left| left.checked_sub(1),
            )
            .is_ok()
        {
            return Err(DelegationExecutionError::SourceBusy {
                source_identity: source_identity.clone(),
                waited_ms: 0,
            });
        }
        #[cfg(test)]
        if self
            .failed_starts_for_test
            .fetch_update(
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |left| left.checked_sub(1),
            )
            .is_ok()
        {
            return Err(DelegationExecutionError::Spawn(
                meerkat_mob::MobError::Internal("injected executor start failure".to_string()),
            ));
        }
        #[cfg(not(test))]
        let _ = source_identity;
        service.start(request).await
    }

    /// Report to the machine that an authorized worker start did not start
    /// (nothing physical exists).
    async fn report_unstarted_start(
        &self,
        runtime_binding: &LiveDelegationRuntimeBinding,
        admission: &LiveDelegationExecutionAdmission,
    ) -> Result<(), meerkat_runtime::RuntimeDriverError> {
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering;
            let faults = &self.start_report_faults_for_test;
            faults.reports.fetch_add(1, Ordering::AcqRel);
            if faults
                .transient
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
            {
                return Err(meerkat_runtime::RuntimeDriverError::Internal(
                    "transient fault of a test start report".to_string(),
                ));
            }
            if faults.refused.load(Ordering::Acquire) {
                return Err(meerkat_runtime::RuntimeDriverError::ValidationFailed {
                    reason: "the machine refused a test start report".to_string(),
                });
            }
        }
        self.runtime
            .resolve_live_delegation_worker_start(
                runtime_binding.runtime_id(),
                runtime_binding.fence_token(),
                runtime_binding.generation(),
                admission,
                false,
            )
            .await
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "this exact delegation boundary carries independent provider, runtime, fork, and operation authorities"
    )]
    async fn start_admitted_delegation(
        &self,
        provider_binding: &ProviderWebrtcBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
        channel_key: ActiveChannelKey,
        operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
        provisional: ProvisionalLiveHandoff,
        runtime_binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        mob_handle: meerkat_mob::MobHandle,
        source_identity: AgentIdentity,
        delegation: LiveSidebandDelegationRef,
        final_evidence: FinalLiveUserTranscriptCommitEvidence,
        reconciliation: LiveHandoffReconciliationReceipt,
        workgraph: Option<VoiceWorkGraph>,
        work: Option<VoiceWorkItem>,
        title: String,
        request_words: String,
        task: String,
        member: DelegationMemberOptions,
        append_lane: Arc<Mutex<()>>,
    ) -> Result<(), LiveDelegationStartFailure> {
        self.start_admitted_delegation_inner(
            provider_binding,
            control,
            channel_key,
            operation,
            provisional,
            runtime_binding,
            mob_handle,
            source_identity,
            delegation,
            final_evidence,
            reconciliation,
            workgraph,
            work,
            title,
            request_words,
            task,
            member,
            append_lane,
        )
        .await
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "this exact delegation boundary carries independent provider, runtime, fork, and operation authorities"
    )]
    async fn start_admitted_delegation_inner(
        &self,
        provider_binding: &ProviderWebrtcBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
        channel_key: ActiveChannelKey,
        operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
        provisional: ProvisionalLiveHandoff,
        runtime_binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        mob_handle: MobHandle,
        source_identity: AgentIdentity,
        delegation: LiveSidebandDelegationRef,
        final_evidence: FinalLiveUserTranscriptCommitEvidence,
        reconciliation: LiveHandoffReconciliationReceipt,
        workgraph: Option<VoiceWorkGraph>,
        work: Option<VoiceWorkItem>,
        title: String,
        request_words: String,
        task: String,
        member: DelegationMemberOptions,
        append_lane: Arc<Mutex<()>>,
    ) -> Result<(), LiveDelegationStartFailure> {
        let other = LiveDelegationStartFailure::Failed;
        let session_id = provider_binding.session_id();
        // Held from before the worker starts until the task that owns its
        // terminal (or its start cleanup) ends.
        let hold = self.hold_state("live delegation worker").ok_or_else(|| {
            other("live delegation not started: its mob state has stood down".to_string())
        })?;

        if reconciliation.disposition() != LiveHandoffReconciliation::Confirmed {
            return Err(other(
                "live delegation worker start requires Confirmed reconciliation".to_string(),
            ));
        }
        let committed_message_count =
            final_evidence.committed_message_count().ok_or_else(|| {
                other(
                    "confirmed live delegation is missing its exact transcript boundary"
                        .to_string(),
                )
            })?;

        let worker_identity = self
            .execution_policy
            .worker_identity(&source_identity, operation.operation_id());
        tracing::debug!(
            operation_id = %operation.operation_id(),
            "client-context control requesting generated worker-start authority"
        );
        let admission = self
            .runtime
            .authorize_live_delegation_worker_start_with_ownership(
                session_id,
                runtime_binding.runtime_id(),
                runtime_binding.fence_token(),
                runtime_binding.generation(),
                &operation,
                &provisional,
                worker_identity.as_str(),
                self.execution_policy.worker_ownership(),
            )
            .await
            .map_err(|error| other(error.to_string()))?;
        tracing::debug!(
            operation_id = %operation.operation_id(),
            "client-context control received generated worker-start authority"
        );
        let consequential = self
            .runtime
            .authorize_live_consequential_effect(
                session_id,
                runtime_binding.runtime_id(),
                runtime_binding.fence_token(),
                runtime_binding.generation(),
                &operation,
                &reconciliation,
            )
            .await
            .map_err(|error| other(error.to_string()))?;
        tracing::debug!(
            operation_id = %operation.operation_id(),
            "client-context control received consequential-effect authority"
        );
        admission
            .release_tool_execution(&consequential)
            .map_err(|error| other(error.to_string()))?;
        let result_spec =
            BoundedResultSpec::new("gpt_live_delegation", LIVE_DELEGATION_RESULT_BYTES)
                .map_err(|error| other(error.to_string()))?;
        // Continuations that arrived while this delegation waited for its
        // worker join the task itself, under generated steer authority: the
        // task is the worker's runtime input, so the runtime accounts for it.
        // Steers an earlier start of this request folded before it met a busy
        // source join first. From here every path records each folded steer's
        // delivery exactly once, or keeps them for the retry.
        let carried = self
            .take_folded_steers(&channel_key, operation.operation_id())
            .await;
        let (task, folded_continuations) = match self
            .fold_pending_continuations(&runtime_binding, &operation, &delegation, task, carried)
            .await
        {
            Ok(folded) => folded,
            Err(reason) => {
                // Nothing physical started. The machine records the start as
                // not started (its slot is released and the operation is held
                // Failed), and the schedule retires the request: it never runs
                // without the words the user spoke for it. A refusal of that
                // report cannot change, so it is not offered again.
                if let Err(refused) =
                    reconciled_cleanup_step_or_refused("refused-continuation-start-report", || {
                        self.report_unstarted_start(&runtime_binding, &admission)
                    })
                    .await
                {
                    tracing::warn!(
                        operation_id = %operation.operation_id(),
                        step = refused.step,
                        reason = %refused.reason,
                        "the machine refused the report that a retired start did not start"
                    );
                }
                tracing::warn!(
                    operation_id = %operation.operation_id(),
                    %reason,
                    "a held continuation could not join its delegation; the request is retired, not run"
                );
                return Err(other(format!("{reason}; the request was retired, not run")));
            }
        };
        let service = DelegationExecutionService::new(mob_handle.clone());
        let request = DelegationExecutionRequest::new_live(
            worker_identity.clone(),
            task,
            result_spec,
            admission.clone(),
        );
        let mut request = match self.execution_policy {
            LiveDelegationExecutionPolicy::DurableFork => {
                request.with_durable_fork(source_identity.clone(), Some(committed_message_count))
            }
            LiveDelegationExecutionPolicy::ExistingMember => request.with_existing_member(),
        };
        request.member = member;
        tracing::debug!(
            operation_id = %operation.operation_id(),
            "client-context control entering durable delegation service"
        );
        let execution = match self
            .start_delegation_service(&service, request, &source_identity)
            .await
        {
            Ok(execution) => {
                // The worker started with the folded words in its task.
                self.resolve_folded_steers(&runtime_binding, &folded_continuations, true)
                    .await;
                execution
            }
            Err(error) => {
                let failure = LiveDelegationStartFailure::from(&error);
                if let LiveDelegationStartFailure::SourceBusy { .. } = &failure {
                    // Nothing physical exists: the fork was never cut.
                    // Record the failed start so the machine can requeue the
                    // exact operation; no child retirement is owed. The
                    // retry runs the same request, so the steers folded into
                    // this start wait on its schedule entry for that retry.
                    // A refusal of the report cannot change: the request is
                    // retired instead of requeued.
                    return match reconciled_cleanup_step_or_refused(
                        "busy-source-start-report",
                        || self.report_unstarted_start(&runtime_binding, &admission),
                    )
                    .await
                    {
                        Ok(()) => {
                            if let Err(folded) = self
                                .keep_folded_steers(
                                    &channel_key,
                                    operation.operation_id(),
                                    folded_continuations,
                                )
                                .await
                            {
                                self.resolve_folded_steers(&runtime_binding, &folded, false)
                                    .await;
                            }
                            Err(failure)
                        }
                        Err(refused) => {
                            self.resolve_folded_steers(
                                &runtime_binding,
                                &folded_continuations,
                                false,
                            )
                            .await;
                            tracing::warn!(
                                operation_id = %operation.operation_id(),
                                step = refused.step,
                                reason = %refused.reason,
                                "the machine refused the report that a busy-source start did not start; the request is retired"
                            );
                            Err(other(format!(
                                "{failure}; the machine refused the report that the start did not start ({}); the request was retired, not run",
                                refused.reason
                            )))
                        }
                    };
                }
                // The executor did not start: the folded words reached no
                // worker.
                self.resolve_folded_steers(&runtime_binding, &folded_continuations, false)
                    .await;
                tracing::warn!(
                    operation_id = %operation.operation_id(),
                    kind = failure.kind(),
                    %failure,
                    "client-context delegation executor did not start"
                );
                let start_error = failure.to_string();
                let operation_id = operation.operation_id().clone();
                let runtime = Arc::clone(&self.runtime);
                let cleanup_binding = runtime_binding.clone();
                let cleanup_admission = admission.clone();
                let cleanup_tasks = Arc::clone(&self.failed_start_cleanups);
                let cleanup_operation_id = operation_id.clone();
                let (first_report_tx, first_report_rx) = oneshot::channel();
                let (cleanup_start_tx, cleanup_start_rx) = oneshot::channel();
                let cleanup = tokio::spawn(async move {
                    let _hold = hold;
                    let _ = cleanup_start_rx.await;
                    retire_failed_start_with_retry(
                        runtime,
                        cleanup_binding,
                        cleanup_admission,
                        service,
                        first_report_tx,
                    )
                    .await;
                    cleanup_tasks.lock().await.remove(&cleanup_operation_id);
                });
                self.failed_start_cleanups.lock().await.insert(
                    operation_id,
                    OwnedDelegationCleanup {
                        binding: runtime_binding.clone(),
                        task: cleanup,
                    },
                );
                let _ = cleanup_start_tx.send(());
                let report_error = first_report_rx
                    .await
                    .ok()
                    .flatten()
                    .map(|error| format!("; generated failed-start report pending retry: {error}"))
                    .unwrap_or_default();
                return Err(other(format!("{start_error}{report_error}")));
            }
        };
        tracing::debug!(
            operation_id = %operation.operation_id(),
            "durable live delegation worker accepted its bounded turn"
        );
        let retained = Arc::new(RetainedDelegation {
            operation,
            provisional,
            runtime_binding,
            admission,
            delegation,
            control,
            result: Mutex::new(RetainedDelegationResult {
                reconciliation: Some(reconciliation),
                ..RetainedDelegationResult::default()
            }),
            work,
            workgraph,
            title,
            request: request_words,
            append_lane,
            mob_handle: Some(mob_handle),
            source_identity,
            steer_delivery_chain: std::sync::Mutex::new(SteerDeliveryChain::default()),
            close_signal: CancellationToken::new(),
            terminal_observed_at: std::sync::OnceLock::new(),
        });
        let Some(cancellation) = execution.cancellation_handle() else {
            let operation_id = retained.operation.operation_id().clone();
            let cleanup_operation_id = operation_id.clone();
            let cleanup_tasks = Arc::clone(&self.failed_start_cleanups);
            let cleanup_runtime = Arc::clone(&self.runtime);
            let cleanup_binding = retained.runtime_binding.clone();
            let cleanup_admission = retained.admission.clone();
            let cleanup_coordinator = self.clone();
            let cleanup_retained = Arc::clone(&retained);
            let (cleanup_start_tx, cleanup_start_rx) = oneshot::channel();
            let cleanup = tokio::spawn(async move {
                let _hold = hold;
                let _ = cleanup_start_rx.await;
                retry_reconciled_cleanup_step("missing-cancellation-start-report", || {
                    cleanup_runtime.resolve_live_delegation_worker_start(
                        cleanup_binding.runtime_id(),
                        cleanup_binding.fence_token(),
                        cleanup_binding.generation(),
                        &cleanup_admission,
                        true,
                    )
                })
                .await;
                let realized = realize_terminal(
                    &cleanup_coordinator,
                    &cleanup_retained,
                    &service,
                    execution.await_terminal().await,
                )
                .await;
                if let Some(close) = realized.deferred_close {
                    cleanup_coordinator.settle_work_item_close(close).await;
                }
                cleanup_tasks.lock().await.remove(&cleanup_operation_id);
            });
            self.failed_start_cleanups.lock().await.insert(
                operation_id,
                OwnedDelegationCleanup {
                    binding: retained.runtime_binding.clone(),
                    task: cleanup,
                },
            );
            let _ = cleanup_start_tx.send(());
            return Err(other(
                "live execution lost cancellation binding; terminal cleanup retained".to_string(),
            ));
        };
        self.retained.lock().await.insert(
            retained.operation.operation_id().clone(),
            Arc::clone(&retained),
        );
        for (authority, continuation) in folded_continuations {
            self.reconcile_steer_at_commit(Arc::clone(&retained), authority, continuation);
        }
        self.deliver_pending_continuations(&retained).await;
        let task_coordinator = Arc::new(self.clone());
        let task_retained = Arc::clone(&retained);
        let task_channel_key = channel_key.clone();
        let task_cancellation = cancellation.clone();
        let (task_start_tx, task_start_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _hold = hold;
            let command = await_started_delegation_task_command(task_start_rx).await;
            if matches!(
                command,
                StartedDelegationTaskCommand::CleanupAfterStartPublicationFailure
            ) {
                cleanup_started_execution_after_publication_failure(
                    task_coordinator.as_ref(),
                    &task_retained,
                    &service,
                    &task_cancellation,
                    execution,
                )
                .await;
                // The cleanup ended the worker's run; settle its steers.
                let _ = task_retained.join_steer_deliveries().await;
                task_coordinator
                    .remove_retained_delegation(&task_retained)
                    .await;
                return;
            }
            let worker_terminal = execution.await_terminal().await;
            task_retained.mark_terminal_observed();
            tracing::info!(
                operation_id = %task_retained.operation.operation_id(),
                elapsed_since_terminal_ms = task_retained.elapsed_since_terminal_ms(),
                "live delegation worker terminal observed"
            );
            // The worker's run has ended, so every steer still waiting for
            // one of its boundaries resolves now; settle them before the
            // terminal is realized, never leaving a delivery behind it.
            if let Some(outcome) = task_retained.join_steer_deliveries().await {
                tracing::debug!(
                    operation_id = %task_retained.operation.operation_id(),
                    ?outcome,
                    "steer deliveries settled at the worker's terminal"
                );
            }
            let mut terminal = realize_terminal(
                task_coordinator.as_ref(),
                &task_retained,
                &service,
                worker_terminal,
            )
            .await;
            let deferred_close = terminal.deferred_close.take();
            tracing::info!(
                operation_id = %task_retained.operation.operation_id(),
                elapsed_since_terminal_ms = task_retained.elapsed_since_terminal_ms(),
                result_present = terminal.result_text.is_some(),
                terminal_ineligible = terminal.terminal_ineligible,
                terminal = ?terminal.terminal,
                channel_closed = terminal.channel_closed,
                "durable live delegation worker reached realized terminality"
            );
            task_coordinator
                .record_terminal_realization(&task_channel_key, &task_retained, terminal)
                .await;
            // The result's release now runs on its own task; the item's close
            // settles here, independent of it, and its dependents are
            // scheduled once it lands.
            if let Some(close) = deferred_close {
                #[cfg(test)]
                {
                    let gate = task_coordinator
                        .deferred_close_gate_for_test
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take();
                    if let Some((entered, resume)) = gate {
                        let _ = entered.send(());
                        let _ = resume.await;
                    }
                }
                task_coordinator.settle_work_item_close(close).await;
                task_coordinator
                    .pump_channel_schedule(&task_channel_key)
                    .await;
            }
        });
        self.active.lock().await.insert(
            retained.operation.operation_id().clone(),
            ActiveDelegation {
                retained: Arc::clone(&retained),
                cancellation,
                task,
            },
        );
        if let Err(error) = self
            .runtime
            .resolve_live_delegation_worker_start(
                retained.runtime_binding.runtime_id(),
                retained.runtime_binding.fence_token(),
                retained.runtime_binding.generation(),
                &retained.admission,
                true,
            )
            .await
        {
            let _ = task_start_tx
                .send(StartedDelegationTaskCommand::CleanupAfterStartPublicationFailure);
            return Err(other(format!(
                "generated successful worker-start publication failed; cleanup retained: {error}"
            )));
        }
        let _ = task_start_tx.send(StartedDelegationTaskCommand::Run);
        Ok(())
    }

    async fn record_terminal_realization(
        &self,
        channel_key: &ActiveChannelKey,
        retained: &Arc<RetainedDelegation>,
        terminal: RealizedDelegationTerminal,
    ) {
        let operation_id = retained.operation.operation_id().clone();
        {
            let mut result = retained.result.lock().await;
            result.result_text = terminal.result_text.clone();
            result.worker_session = terminal.worker_session.clone();
            result.terminal_ineligible |= terminal.terminal_ineligible;
        }
        let blocker_titles = terminal
            .blockers
            .iter()
            .map(|(_, title)| title.clone())
            .collect::<Vec<_>>();
        // The machine settled a blocked hand-back: Blocked while the channel
        // is bound (the item requeues once it is ready again), Cancelled once
        // the channel is unbound (a requeue needs the binding, so nothing
        // could serve it again). The schedule follows that settlement.
        let blocked_cancelled = terminal.terminal == LiveDelegationWorkerTerminalKind::Blocked
            && self
                .runtime
                .live_delegation_schedule_state(
                    retained.runtime_binding.session_id(),
                    &operation_id,
                )
                .await
                .ok()
                .flatten()
                == Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Cancelled);
        #[cfg(test)]
        {
            let gate = self
                .realization_lock_gate_for_test
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((entered, resume)) = gate {
                let _ = entered.send(());
                let _ = resume.await;
            }
        }
        // A hand-back the machine still holds Blocked whose channel's close
        // swept the schedule after that read (the sweep kept it as running
        // work) is cancelled like the blocked work the close finds.
        let mut cancelled_at_close = false;
        {
            let mut schedules = self.schedules.lock().await;
            if let Some(schedule) = schedules.get_mut(channel_key) {
                schedule.running.remove(&operation_id);
                if terminal.terminal == LiveDelegationWorkerTerminalKind::Blocked {
                    if blocked_cancelled {
                        schedule.pending.remove(&operation_id);
                    } else if schedule.closed {
                        schedule.pending.remove(&operation_id);
                        cancelled_at_close = true;
                    } else {
                        if let Some(pending) = schedule.pending.get_mut(&operation_id) {
                            pending.blocked = true;
                            pending.waited_on =
                                terminal.blockers.iter().map(|(id, _)| id.clone()).collect();
                        }
                        if !schedule.queue.contains(&operation_id) {
                            schedule.queue.push_back(operation_id.clone());
                        }
                    }
                } else {
                    schedule.pending.remove(&operation_id);
                    if terminal.terminal == LiveDelegationWorkerTerminalKind::Completed
                        && let (Some(work), Some(text)) =
                            (retained.work.as_ref(), terminal.result_text.as_ref())
                    {
                        schedule
                            .completed_results
                            .insert(work.id.clone(), (retained.title.clone(), text.clone()));
                    }
                }
                drop_drained_closed_schedule(&mut schedules, channel_key);
            }
        }
        if cancelled_at_close
            && let Err(error) = self
                .runtime
                .cancel_queued_live_delegation(&retained.runtime_binding, &retained.operation)
                .await
        {
            tracing::warn!(
                %error,
                %operation_id,
                "a blocked hand-back realized across its channel's close could not be cancelled"
            );
        }
        if (blocked_cancelled || cancelled_at_close)
            && let (Some(workgraph), Some(work)) =
                (retained.workgraph.as_ref(), retained.work.as_ref())
            && let Err(error) = workgraph
                .close(&work.id, meerkat::WorkStatus::Cancelled, None)
                .await
        {
            tracing::warn!(%error, %operation_id, "voice work item of a cancelled blocked hand-back could not be cancelled");
        }
        match terminal.terminal {
            LiveDelegationWorkerTerminalKind::Blocked => {
                self.narrate(
                    NarrationSubject::from_retained(retained),
                    LiveDelegationNarrationKind::Blocked,
                    0,
                    blocker_titles,
                    terminal.explicit_block,
                )
                .await;
                self.remove_retained_delegation(retained).await;
            }
            LiveDelegationWorkerTerminalKind::Completed if terminal.channel_closed => {
                // An existing member executed the turn in its own canonical
                // session; only an owned fork's result merges back, exactly
                // once even when the close sweep reaches it first (the result
                // text is taken under its lock).
                self.merge_result_after_channel_close(retained).await;
            }
            LiveDelegationWorkerTerminalKind::Completed if !terminal.terminal_ineligible => {
                // The Completed sentence and the result are released under one
                // hold of the channel's delegation append lane (see
                // `try_release_retained_result`), so another worker's
                // narration or result cannot land between them.
                self.schedule_result_delivery(Arc::clone(retained)).await;
            }
            LiveDelegationWorkerTerminalKind::Failed if !terminal.channel_closed => {
                let subject = NarrationSubject::from_retained(retained);
                if terminal.ended_without_answer {
                    self.narrate_ended_without_answer(subject).await;
                } else {
                    self.narrate(
                        subject,
                        LiveDelegationNarrationKind::Failed,
                        0,
                        Vec::new(),
                        false,
                    )
                    .await;
                }
                self.remove_retained_delegation(retained).await;
            }
            _ => {
                self.remove_retained_delegation(retained).await;
            }
        }
        self.pump_channel_schedule(channel_key).await;
    }

    async fn schedule_result_delivery(&self, retained: Arc<RetainedDelegation>) {
        let ready = {
            let result = retained.result.lock().await;
            !result.terminal_ineligible
                && result.reconciliation.is_some()
                && result.result_text.is_some()
        };
        if !ready {
            return;
        }
        let operation_id = retained.operation.operation_id().clone();
        let mut tasks = self.result_delivery_tasks.lock().await;
        if tasks.contains_key(&operation_id) {
            return;
        }
        let Some(hold) = self.hold_state("live delegation result delivery") else {
            return;
        };
        let coordinator = Arc::new(self.clone());
        let task_operation_id = operation_id.clone();
        let task_retained = Arc::clone(&retained);
        let tasks_owner = Arc::clone(&self.result_delivery_tasks);
        let (start_tx, start_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _hold = hold;
            let _ = start_rx.await;
            let session_id = task_retained.runtime_binding.session_id().clone();
            // A refused release waits for the session machine to commit a
            // transition, never on a timer: the release guards (the channel's
            // result slot, transcript confirmation, worker eligibility, the
            // channel binding) only change through committed transitions, and
            // the previous result's provider acknowledgement frees the slot
            // through one.
            let mut commits = coordinator
                .runtime
                .subscribe_session_machine_commits(&session_id)
                .await;
            loop {
                if task_retained.result.lock().await.terminal_ineligible
                    || task_retained.close_signal.is_cancelled()
                {
                    break;
                }
                // Mark the current generation seen before the attempt, so a
                // commit that lands during it wakes the wait below at once.
                if let Some(commits) = commits.as_mut() {
                    commits.borrow_and_update();
                }
                let error = match coordinator
                    .try_release_retained_result(&task_retained)
                    .await
                {
                    Ok(ResultReleaseOutcome::Settled) => break,
                    Ok(ResultReleaseOutcome::ClosedBeforeDispatch) => {
                        // The closer (or the ineligible terminal) owns the
                        // disposition: it merges the result into the source.
                        tracing::debug!(%task_operation_id, "owned live result release ended: closed before dispatch");
                        break;
                    }
                    Ok(ResultReleaseOutcome::ReservationHeld) => {
                        tracing::info!(%task_operation_id, "owned live result release ended: another attempt holds the delivery reservation and owns its outcome");
                        break;
                    }
                    Ok(ResultReleaseOutcome::NotReady(reason)) => reason.to_string(),
                    Err(error) => error,
                };
                // The provider binding may be gone for good: a worker
                // whose terminal landed after the transport retired
                // but before the machine recorded the close. Once the
                // machine no longer holds the channel active, the
                // result takes the post-close path (merged into the
                // source member) instead of retrying forever against
                // a channel that will never come back.
                // An unreadable machine state is unknown, not
                // inactive: the attempt is retried, never merged.
                if coordinator
                    .runtime
                    .live_channel_activity_for_session(
                        &session_id,
                        task_retained.runtime_binding.channel_id(),
                    )
                    .await
                    == Some(false)
                {
                    coordinator
                        .merge_result_after_channel_close(&task_retained)
                        .await;
                    break;
                }
                // The work is finished but its result is refused for now
                // (another result holds the channel's one result slot, for
                // example): the session must not keep telling the voice the
                // work is still running while the result waits.
                coordinator.note_finished_pending(&task_retained).await;
                tracing::debug!(%error, %task_operation_id, "owned live result release refused; waiting for the session machine to commit");
                let advanced = match commits.as_mut() {
                    Some(receiver) => tokio::select! {
                        biased;
                        () = task_retained.close_signal.cancelled() => break,
                        changed = receiver.changed() => changed.is_ok(),
                    },
                    None => false,
                };
                if !advanced {
                    // The runtime entry observed is gone (removed or
                    // replaced). Follow its successor, if any. With no
                    // entry the session holds no live channel, and no
                    // commit will ever come, so the result takes the
                    // post-close path.
                    commits = coordinator
                        .runtime
                        .subscribe_session_machine_commits(&session_id)
                        .await;
                    if commits.is_none() {
                        tracing::info!(%error, %task_operation_id, %session_id, "owned live result merges after close: the session has no runtime entry");
                        coordinator
                            .merge_result_after_channel_close(&task_retained)
                            .await;
                        break;
                    }
                }
            }
            tasks_owner.lock().await.remove(&task_operation_id);
        });
        tasks.insert(operation_id, task);
        drop(tasks);
        let _ = start_tx.send(());
    }

    async fn retain_and_realize_result_recovery(
        &self,
        recovery: meerkat_runtime::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
    ) {
        let operation_id = recovery.delivery().operation().operation_id().clone();
        {
            let mut pending = self.pending_result_recoveries.lock().await;
            if pending.contains_key(&operation_id) {
                tracing::warn!(%operation_id, "duplicate ambiguity recovery observation retained without replay");
                return;
            }
            pending.insert(operation_id.clone(), recovery.clone());
        }
        let mut tasks = self.result_recovery_tasks.lock().await;
        if tasks.contains_key(&operation_id) {
            return;
        }
        // Refused once the mob state is sealed: the recovery stays retained.
        let Some(hold) = self.hold_state("live delegation result recovery") else {
            return;
        };
        let runtime = Arc::clone(&self.runtime);
        let pending = Arc::clone(&self.pending_result_recoveries);
        let tasks_owner = Arc::clone(&self.result_recovery_tasks);
        let task_operation_id = operation_id.clone();
        let session_id = recovery.session_id().clone();
        let channel_id = recovery.closing_channel_id().clone();
        let cancellation = CancellationToken::new();
        let task_cancellation = cancellation.clone();
        let (start_tx, start_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _hold = hold;
            let _ = start_rx.await;
            let realization = await_result_recovery_attempt_or_shutdown(
                task_cancellation,
                runtime.realize_live_delegation_result_ambiguity_recovery(recovery),
            )
            .await;
            match realization {
                Some(Ok(())) => {
                    pending.lock().await.remove(&task_operation_id);
                }
                Some(Err(error)) => {
                    tracing::warn!(%error, %task_operation_id, "generated live result ambiguity recovery remains retained without replay");
                }
                None => {}
            }
            tasks_owner.lock().await.remove(&task_operation_id);
        });
        tasks.insert(
            operation_id,
            OwnedResultRecovery {
                session_id,
                channel_id,
                cancellation,
                task,
            },
        );
        drop(tasks);
        let _ = start_tx.send(());
    }

    async fn settle_result_recovery_tasks(&self, binding: &ProviderWebrtcBinding) {
        let pending_operation_ids = self
            .pending_result_recoveries
            .lock()
            .await
            .iter()
            .filter_map(|(operation_id, recovery)| {
                (recovery.session_id() == binding.session_id()
                    && recovery.closing_channel_id() == binding.channel_id())
                .then_some(operation_id.clone())
            })
            .collect::<Vec<_>>();
        let owned = {
            let mut tasks = self.result_recovery_tasks.lock().await;
            let operation_ids = tasks
                .iter()
                .filter_map(|(operation_id, recovery)| {
                    (recovery.session_id == *binding.session_id()
                        && recovery.channel_id == *binding.channel_id())
                    .then_some(operation_id.clone())
                })
                .collect::<Vec<_>>();
            operation_ids
                .into_iter()
                .filter_map(|operation_id| {
                    tasks
                        .remove(&operation_id)
                        .map(|recovery| (operation_id, recovery))
                })
                .collect::<Vec<_>>()
        };
        for (operation_id, recovery) in owned {
            cancel_and_settle_result_recovery(recovery).await;
            self.pending_result_recoveries
                .lock()
                .await
                .remove(&operation_id);
        }
        let mut pending = self.pending_result_recoveries.lock().await;
        for operation_id in pending_operation_ids {
            pending.remove(&operation_id);
        }
    }

    /// Settle a deferred voice work-item close. A typed failure is logged
    /// once at WARN; durable recovery of a stranded item belongs to the
    /// restart reconciler.
    async fn settle_work_item_close(&self, close: DeferredWorkItemClose) -> WorkItemSettleOutcome {
        let outcome = close.settle().await;
        if let WorkItemSettleOutcome::Failed { phase, attempts } = outcome {
            tracing::warn!(
                item = %close.item,
                status = ?close.status,
                ?phase,
                attempts,
                "voice work item could not be closed after its worker ended"
            );
        }
        outcome
    }

    async fn remove_retained_delegation(&self, retained: &Arc<RetainedDelegation>) {
        let operation_id = retained.operation.operation_id();
        let mut retained_by_operation = self.retained.lock().await;
        if retained_by_operation
            .get(operation_id)
            .is_some_and(|current| Arc::ptr_eq(current, retained))
        {
            retained_by_operation.remove(operation_id);
            // Its terminal is realized: a completed result already holds its
            // own entry until the merge commits.
            lock_unpoisoned(&self.running_after_close).remove(operation_id);
        }
        drop(retained_by_operation);

        let mut active = self.active.lock().await;
        if active
            .get(operation_id)
            .is_some_and(|current| Arc::ptr_eq(&current.retained, retained))
        {
            active.remove(operation_id);
        }
    }

    async fn settle_result_delivery_task(&self, operation_id: &OperationId) {
        let task = self.result_delivery_tasks.lock().await.remove(operation_id);
        if let Some(task) = task {
            let _ = task.await;
        }
    }

    async fn settle_failed_start_cleanups(&self, binding: &ProviderWebrtcBinding) {
        let tasks = {
            let mut cleanups = self.failed_start_cleanups.lock().await;
            let operation_ids = cleanups
                .iter()
                .filter_map(|(operation_id, cleanup)| {
                    (cleanup.binding.session_id() == binding.session_id()
                        && cleanup.binding.channel_id() == binding.channel_id()
                        && cleanup.binding.generation() == binding.runtime_generation().get()
                        && cleanup.binding.fence_token() == binding.runtime_fence().get())
                    .then_some(operation_id.clone())
                })
                .collect::<Vec<_>>();
            operation_ids
                .into_iter()
                .filter_map(|operation_id| {
                    cleanups.remove(&operation_id).map(|cleanup| cleanup.task)
                })
                .collect::<Vec<_>>()
        };
        for task in tasks {
            let _ = task.await;
        }
    }

    async fn release_exact_delegation_result_projection(
        control: &dyn ExperimentalGptLiveControlPlane,
        projection: ExactDelegationResultProjection<LiveDelegationResultDeliveryAuthority>,
        awaiting_peer_replies: Vec<String>,
        announcement: Option<LiveDelegationResultAnnouncement>,
    ) -> (
        Result<ExperimentalGptLiveResultDeliveryDispatch, ExperimentalGptLiveBridgeError>,
        ExactDelegationResultProjectionEvidence,
    ) {
        projection
            .dispatch(|authority, delegation, result_text| {
                control.release_delegation_context_awaiting_peer_replies(
                    authority,
                    delegation,
                    result_text,
                    awaiting_peer_replies,
                    announcement,
                )
            })
            .await
    }

    /// Members the worker's turn (`interaction`) asked over comms whose
    /// answers are not committed yet (see
    /// [`peer_replies::awaiting_peer_replies`]), read from the worker
    /// session's whole committed history. A read failure leaves the
    /// result an ordinary one: it is still delivered, only without the
    /// pending-answer notice.
    async fn awaiting_peer_replies(
        &self,
        retained: &RetainedDelegation,
        session_id: &SessionId,
        interaction: &str,
    ) -> Vec<String> {
        #[cfg(test)]
        if let Some(members) = self
            .awaiting_peer_replies_for_test
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return members;
        }
        use meerkat_core::service::{SessionHistoryQuery, SessionServiceHistoryExt};
        let service = self.mobs.session_service();
        let mut messages = Vec::new();
        loop {
            let page = match service
                .read_history(
                    session_id,
                    SessionHistoryQuery {
                        offset: messages.len(),
                        limit: Some(AWAITING_PEER_HISTORY_PAGE),
                    },
                )
                .await
            {
                Ok(page) => page,
                Err(error) => {
                    tracing::warn!(
                        %session_id,
                        %error,
                        "live delegation result released without reading pending peer requests"
                    );
                    return Vec::new();
                }
            };
            let read = page.messages.len();
            messages.extend(page.messages);
            if !page.has_more || read == 0 {
                break;
            }
        }
        let awaiting = peer_replies::awaiting_peer_replies(&messages, interaction);
        tracing::info!(
            operation_id = %retained.operation.operation_id(),
            elapsed_since_terminal_ms = retained.elapsed_since_terminal_ms(),
            %session_id,
            rows = messages.len(),
            members = awaiting.len(),
            "live delegation result release read the worker's pending peer requests"
        );
        awaiting
    }

    async fn try_release_retained_result(
        &self,
        retained: &Arc<RetainedDelegation>,
    ) -> Result<ResultReleaseOutcome, String> {
        let (
            reservation,
            reconciliation,
            result_text,
            worker_session,
            existing_release,
            existing_delivery,
        ) = {
            let mut result = retained.result.lock().await;
            let (Some(reconciliation), Some(result_text)) =
                (result.reconciliation.clone(), result.result_text.clone())
            else {
                return Ok(ResultReleaseOutcome::NotReady(
                    "the result has no reconciliation receipt or text yet",
                ));
            };
            if result.terminal_ineligible {
                // Marked by the close (or an ineligible terminal), which owns
                // the result's disposition.
                return Ok(ResultReleaseOutcome::ClosedBeforeDispatch);
            }
            let Some(reservation) = result.reserve_delivery() else {
                return Ok(ResultReleaseOutcome::ReservationHeld);
            };
            (
                reservation,
                reconciliation,
                result_text,
                result.worker_session.clone(),
                result.release_authority.clone(),
                result.delivery_authority.clone(),
            )
        };

        // Everything before the dispatch can wait: on the bootstrap barrier
        // inside the delivery authorization, and on the delegation lane. A
        // close cancels that wait (`close_signal`): the result never crossed
        // the provider boundary, so the closer merges it into the source and
        // the close never waits on it.
        let pre_dispatch = async {
            let release = match existing_release {
                Some(release) => release,
                None => {
                    let release = match self
                        .runtime
                        .authorize_live_delegation_result_release(
                            retained.runtime_binding.session_id(),
                            retained.runtime_binding.runtime_id(),
                            retained.runtime_binding.fence_token(),
                            retained.runtime_binding.generation(),
                            &retained.operation,
                            &reconciliation,
                        )
                        .await
                    {
                        Ok(release) => release,
                        Err(error) => {
                            retained.result.lock().await.release_delivery(reservation);
                            return Err(error.to_string());
                        }
                    };
                    retained.result.lock().await.release_authority = Some(release.clone());
                    release
                }
            };
            let delivery = match existing_delivery {
                Some(delivery) => delivery,
                None => {
                    // The release took the channel's result slot, but the
                    // delivery authorization below waits on the bootstrap
                    // barrier while the channel's summary is unacknowledged:
                    // finished work whose result has not reached the session,
                    // which is told first (#1820).
                    if self
                        .runtime
                        .live_context_holds_results(
                            retained.runtime_binding.session_id(),
                            retained.runtime_binding.channel_id(),
                        )
                        .await
                    {
                        self.note_finished_pending(retained).await;
                    }
                    let delivery = self
                        .runtime
                        .authorize_live_delegation_result_delivery(&release, &result_text)
                        .await;
                    let delivery = match delivery {
                        Ok(delivery) => delivery,
                        Err(error) => {
                            retained.result.lock().await.release_delivery(reservation);
                            return Err(error.to_string());
                        }
                    };
                    retained.result.lock().await.delivery_authority = Some(delivery.clone());
                    delivery
                }
            };

            // One delegation-lane append in flight per session: narration and
            // results of every worker on this channel share this lane. The
            // Completed sentence and the result it introduces go out under the
            // same hold, so nothing from another worker interleaves.
            let lane_guard = retained.append_lane.lock().await;
            Ok::<_, String>((delivery, lane_guard))
        };
        let (delivery, lane_guard) = tokio::select! {
            biased;
            () = retained.close_signal.cancelled() => {
                retained.result.lock().await.release_delivery(reservation);
                return Ok(ResultReleaseOutcome::ClosedBeforeDispatch);
            }
            prepared = pre_dispatch => prepared?,
        };
        tracing::info!(
            operation_id = %retained.operation.operation_id(),
            elapsed_since_terminal_ms = retained.elapsed_since_terminal_ms(),
            "live delegation result release and delivery authorized; delegation lane held"
        );
        let ambiguity_authority = delivery.clone();
        if retained.result.lock().await.terminal_ineligible {
            retained.result.lock().await.release_delivery(reservation);
            return Ok(ResultReleaseOutcome::ClosedBeforeDispatch);
        }
        // Read at release, after the worker's terminal committed: a peer
        // request its turn sent whose answer has not been committed yet.
        let awaiting_peer_replies = match &worker_session {
            Some(session_id) => {
                let interaction = retained
                    .operation
                    .domain_correlation()
                    .interaction_id()
                    .to_string();
                tracing::info!(
                    operation_id = %retained.operation.operation_id(),
                    elapsed_since_terminal_ms = retained.elapsed_since_terminal_ms(),
                    "live delegation result release reading the worker's pending peer requests"
                );
                self.awaiting_peer_replies(retained, session_id, &interaction)
                    .await
            }
            None => Vec::new(),
        };
        // The Completed sentence announces "the result follows". While a
        // member's answer is still pending, the result only says they were
        // asked, and the announcement is what the voice answered with an
        // invented reply (combined5 S102 R3: "They said they don't know" at
        // the narration's insertion point, before the pending-answer notice
        // and the result were sent). So it is not sent: the voice gets the
        // broker's pending-answer notice first, then the result.
        //
        // Otherwise the Completed sentence is released inside the result's own
        // provider event, ahead of the result text. Dispatched on its own and
        // acknowledged before the result, it sat committed at the provider for
        // that round trip with no result behind it, and the voice answered in
        // the gap with an invented outcome (Turbo S S101: "Two." and "3" for a
        // "0" result).
        let announcement = if awaiting_peer_replies.is_empty() {
            self.result_announcement(
                &NarrationSubject::from_retained(retained),
                LiveDelegationNarrationKind::Completed,
            )
            .await
        } else {
            tracing::info!(
                operation_id = %retained.operation.operation_id(),
                members = awaiting_peer_replies.len(),
                "live delegation result awaits members' answers; its Completed narration is not sent"
            );
            None
        };
        retained.result.lock().await.dispatch_crossed = true;
        let (dispatch, projection_evidence) = Self::release_exact_delegation_result_projection(
            retained.control.as_ref(),
            ExactDelegationResultProjection::new(
                delivery,
                retained.delegation.clone(),
                result_text,
            ),
            awaiting_peer_replies,
            announcement,
        )
        .await;
        tracing::info!(
            operation_id = %retained.operation.operation_id(),
            elapsed_since_terminal_ms = retained.elapsed_since_terminal_ms(),
            dispatched = dispatch.is_ok(),
            "live delegation result dispatched to the provider"
        );
        let resolution = match dispatch {
            Err(ExperimentalGptLiveBridgeError::ActiveBindingUnavailable) => {
                let mut result = retained.result.lock().await;
                result.dispatch_crossed = false;
                result.release_delivery(reservation);
                return Err("exact provider binding is temporarily unavailable".to_string());
            }
            Err(error) => {
                tracing::warn!(%error, "result delivery authority may have crossed the provider boundary; resolving ambiguous");
                self.resolve_ambiguous_result_delivery(&ambiguity_authority)
                    .await;
                self.remove_retained_delegation(retained).await;
                return Ok(ResultReleaseOutcome::Settled);
            }
            Ok(ExperimentalGptLiveResultDeliveryDispatch::AwaitingAcknowledgement(waiter)) => {
                match waiter.resolve().await {
                    Ok(resolution) => resolution,
                    Err(error) => {
                        tracing::warn!(%error, "accepted live result delivery lost acknowledgement; forcing ambiguity recovery");
                        self.resolve_ambiguous_result_delivery(&ambiguity_authority)
                            .await;
                        self.remove_retained_delegation(retained).await;
                        return Ok(ResultReleaseOutcome::Settled);
                    }
                }
            }
            Ok(ExperimentalGptLiveResultDeliveryDispatch::Resolved(resolution)) => resolution,
        };
        drop(lane_guard);
        let (authority, observation) = resolution.into_parts();
        if observation == LiveDelegationResultDeliveryObservation::Delivered {
            tracing::info!(
                operation_id = %retained.operation.operation_id(),
                elapsed_since_terminal_ms = retained.elapsed_since_terminal_ms(),
                delegation_ref_digest = %projection_evidence.delegation_ref_digest,
                result_digest = %projection_evidence.result_digest,
                "exact bounded live delegation result received provider append acknowledgement"
            );
        }
        let resolution = retry_reconciled_cleanup_step("result-delivery-resolution", || {
            self.runtime
                .resolve_live_delegation_result_delivery(&authority, observation)
        })
        .await;
        match resolution {
            LiveDelegationResultDeliveryResolution::Resolved(receipt) => {
                if receipt.retry_allowed() || receipt.recovery_required() {
                    self.remove_retained_delegation(retained).await;
                    return Err(
                        "generated terminal result delivery returned invalid retry or recovery facts"
                            .to_string(),
                    );
                }
            }
            LiveDelegationResultDeliveryResolution::AmbiguityRecovery(recovery) => {
                self.retain_and_realize_result_recovery(recovery).await;
            }
        }
        if observation == LiveDelegationResultDeliveryObservation::InterruptedByClose {
            // The channel closed before the provider took the result: it was
            // held behind an unanswered utterance, still in flight, or
            // refused. It never crossed the boundary (only delivered or
            // ambiguous results do), so it takes the post-close path and
            // merges into the source member as runtime work.
            retained.result.lock().await.dispatch_crossed = false;
            self.merge_result_after_channel_close(retained).await;
            return Ok(ResultReleaseOutcome::Settled);
        }
        self.remove_retained_delegation(retained).await;
        Ok(ResultReleaseOutcome::Settled)
    }

    async fn resolve_ambiguous_result_delivery(
        &self,
        authority: &LiveDelegationResultDeliveryAuthority,
    ) {
        let resolution =
            retry_reconciled_cleanup_step("ambiguous-result-delivery-resolution", || {
                self.runtime.resolve_live_delegation_result_delivery(
                    authority,
                    LiveDelegationResultDeliveryObservation::Ambiguous,
                )
            })
            .await;
        match resolution {
            LiveDelegationResultDeliveryResolution::AmbiguityRecovery(recovery) => {
                self.retain_and_realize_result_recovery(recovery).await;
            }
            LiveDelegationResultDeliveryResolution::Resolved(_) => {
                tracing::error!(
                    "generated ambiguous result delivery resolved without mandatory recovery"
                );
            }
        }
    }

    /// Supply only SessionDocument-sealed exact final-user evidence. Until the
    /// provider can prove its item/turn join, production never calls this and
    /// the worker's tool gate/result release remain closed.
    pub async fn reconcile_exact_final(
        &self,
        evidence: FinalLiveUserTranscriptCommitEvidence,
    ) -> Result<(), String> {
        let retained = self
            .retained
            .lock()
            .await
            .values()
            .find(|retained| {
                retained.runtime_binding.session_id() == evidence.session_id()
                    && retained.runtime_binding.channel_id() == evidence.channel_id()
                    && retained.operation.domain_correlation().interaction_id()
                        == evidence.interaction_id()
            })
            .cloned()
            .ok_or_else(|| "final transcript has no exact active delegation".to_string())?;
        let binding = retained.runtime_binding.clone();
        let receipt = self
            .runtime
            .reconcile_live_delegation_transcript(
                evidence.session_id(),
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                &retained.operation,
                &retained.provisional,
                &evidence,
            )
            .await
            .map_err(|error| error.to_string())?;
        if receipt.disposition() == LiveHandoffReconciliation::Confirmed {
            let witness = self
                .runtime
                .authorize_live_consequential_effect(
                    evidence.session_id(),
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    &retained.operation,
                    &receipt,
                )
                .await
                .map_err(|error| error.to_string())?;
            if let Err(error) = retained.admission.release_tool_execution(&witness)
                && error
                    != meerkat_runtime::live_execution::LiveExecutionAuthorityError::ToolExecutionAdmissionTerminal
            {
                return Err(error.to_string());
            }
            retained.result.lock().await.reconciliation = Some(receipt);
            self.schedule_result_delivery(Arc::clone(&retained)).await;
        } else if receipt.cancellation_required() {
            retained.result.lock().await.terminal_ineligible = true;
            let cancellation = self
                .runtime
                .authorize_live_delegation_transcript_cancellation(
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    &retained.admission,
                )
                .await
                .map_err(|error| error.to_string())?;
            let cancellation_handle = self
                .active
                .lock()
                .await
                .get(retained.operation.operation_id())
                .filter(|active| Arc::ptr_eq(&active.retained, &retained))
                .map(|active| active.cancellation.clone())
                .ok_or_else(|| {
                    "negative transcript has no exact active worker cancellation handle".to_string()
                })?;
            let outcome = cancellation_handle
                .cancel(&cancellation)
                .await
                .unwrap_or(LiveDelegationCancellationOutcome::Failed);
            self.runtime
                .resolve_live_delegation_cancellation(
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    &cancellation,
                    outcome,
                )
                .await
                .map_err(|error| error.to_string())?;
        } else {
            retained.result.lock().await.terminal_ineligible = true;
            self.remove_retained_delegation(&retained).await;
        }
        Ok(())
    }

    /// Close the channel's delegation intake in the machine under the exact
    /// binding of this close, so a delegation the lifecycle seam still
    /// carries past the close is refused admission. A channel already
    /// unbound, or bound under another incarnation, admits nothing under
    /// this binding any more.
    async fn close_delegation_intake(&self, binding: &ProviderWebrtcBinding) {
        let Ok(runtime_binding) = self
            .runtime
            .live_delegation_runtime_binding(binding.session_id(), binding.channel_id())
            .await
        else {
            return;
        };
        if runtime_binding.fence_token() != binding.runtime_fence().get()
            || runtime_binding.generation() != binding.runtime_generation().get()
        {
            return;
        }
        if let Err(error) = self
            .runtime
            .close_live_delegation_intake(&runtime_binding)
            .await
        {
            tracing::warn!(
                %error,
                channel_id = %binding.channel_id(),
                "the closed channel's delegation intake could not be closed"
            );
        }
    }

    async fn cancel_channel_binding(&self, binding: &ProviderWebrtcBinding) {
        // The intake closes first: nothing is admitted on this channel past
        // this sweep, so nothing admitted is left that no loop claims and no
        // sweep settles.
        self.close_delegation_intake(binding).await;
        let key = (binding.session_id().clone(), binding.channel_id().clone());
        self.active_user_turns.lock().await.remove(&key);
        // A delegation the lifecycle seam admitted but the channel loop never
        // claimed (a retirement cancelled the run before the loop read its
        // request) cannot run after the close: its control payload never
        // arrived. The machine settles it as cancelled, so it is never left
        // Created with no schedule and no worker.
        let unclaimed = {
            let mut completed = self.completed_delegation_turns.lock().await;
            let keys = completed
                .keys()
                .filter(|(session_id, channel_id, _)| {
                    session_id == binding.session_id() && channel_id == binding.channel_id()
                })
                .cloned()
                .collect::<Vec<_>>();
            keys.into_iter()
                .filter_map(|key| completed.remove(&key))
                .collect::<Vec<_>>()
        };
        for turn in unclaimed {
            if let Err(error) = self
                .runtime
                .cancel_queued_live_delegation(&turn.runtime_binding, &turn.operation)
                .await
            {
                tracing::warn!(
                    %error,
                    operation_id = %turn.operation.operation_id(),
                    "an admitted delegation the channel never claimed could not be cancelled at its close"
                );
            }
        }
        self.cancel_responses_executions_for_binding(binding).await;
        self.settle_result_recovery_tasks(binding).await;
        self.settle_failed_start_cleanups(binding).await;
        // Channel close cancels only the blocked work its schedule holds: a
        // worker already took such an item and handed it back. Every admitted
        // delegation that has not started keeps its generated admission (the
        // close cancelled it once, as work that never started, and the spoken
        // request was neither executed nor recorded, Turbo S S107): the
        // schedule stays, marked closed, and starts it on the operation's own
        // retired channel once a worker slot frees. Running workers keep
        // their machine custody and finish. Results merge into the source
        // member (an owned fork) or stay in the member's own canonical
        // session (an existing member) instead of reaching the closed
        // provider channel.
        let owned_workers =
            self.execution_policy.worker_ownership() == LiveDelegationWorkerOwnership::OwnedMember;
        let (blocked, waiting, running) = {
            let mut schedules = self.schedules.lock().await;
            match schedules.get_mut(&key) {
                Some(schedule) => {
                    schedule.closed = true;
                    let mut blocked = Vec::new();
                    let mut waiting = std::collections::BTreeSet::new();
                    for operation_id in &schedule.queue {
                        let Some(pending) = schedule.pending.get(operation_id) else {
                            continue;
                        };
                        if pending.runtime_binding.generation()
                            != binding.runtime_generation().get()
                            || pending.runtime_binding.fence_token()
                                != binding.runtime_fence().get()
                        {
                            continue;
                        }
                        if pending.blocked {
                            blocked.push(pending.clone());
                        } else {
                            waiting.insert(operation_id.clone());
                        }
                    }
                    let running = schedule.running.clone();
                    schedule
                        .queue
                        .retain(|operation_id| waiting.contains(operation_id));
                    schedule.pending.retain(|operation_id, _| {
                        waiting.contains(operation_id) || running.contains(operation_id)
                    });
                    // An owned delegation still waiting for its worker, mid-start
                    // or running finishes after the close and merges its result
                    // into the source member: a channel reopened on this
                    // session meanwhile is told the work is still finishing.
                    // Recorded under the schedule lock, while the item is still
                    // queued or running, so a worker that settles meanwhile
                    // cannot leave a stale entry behind.
                    if owned_workers {
                        let mut running_after_close = lock_unpoisoned(&self.running_after_close);
                        for operation_id in waiting.iter().chain(running.iter()) {
                            running_after_close
                                .insert(operation_id.clone(), binding.session_id().clone());
                        }
                    }
                    drop_drained_closed_schedule(&mut schedules, &key);
                    (blocked, waiting, running)
                }
                None => (
                    Vec::new(),
                    std::collections::BTreeSet::new(),
                    std::collections::BTreeSet::new(),
                ),
            }
        };
        for pending in blocked {
            if let Err(error) = self
                .runtime
                .cancel_queued_live_delegation(&pending.runtime_binding, &pending.operation)
                .await
            {
                tracing::warn!(
                    %error,
                    operation_id = %pending.operation.operation_id(),
                    "blocked live delegation could not be cancelled at channel close"
                );
            }
            if let (Some(workgraph), Some(work)) =
                (pending.workgraph.as_ref(), pending.work.as_ref())
                && let Err(error) = workgraph
                    .close(&work.id, meerkat::WorkStatus::Cancelled, None)
                    .await
            {
                tracing::warn!(%error, "blocked voice work item could not be cancelled");
            }
        }
        if !waiting.is_empty() {
            self.spawn_pump(key.clone());
        }
        let retained = self
            .retained
            .lock()
            .await
            .values()
            .filter(|retained| {
                retained.runtime_binding.session_id() == binding.session_id()
                    && retained.runtime_binding.channel_id() == binding.channel_id()
                    && retained.runtime_binding.generation() == binding.runtime_generation().get()
                    && retained.runtime_binding.fence_token() == binding.runtime_fence().get()
                    && !running.contains(retained.operation.operation_id())
            })
            .cloned()
            .collect::<Vec<_>>();
        for retained in retained {
            // Stop further delivery attempts, let an attempt already in
            // flight settle, then decide under the lock whether the result
            // ever reached the provider. A result that crossed the boundary
            // (delivered or ambiguous) is never also merged into the source.
            retained.result.lock().await.terminal_ineligible = true;
            // A release still waiting to dispatch (on the bootstrap barrier
            // or the delegation lane) ends now as ClosedBeforeDispatch; only
            // an append already in flight is awaited, and the provider close
            // settles it as InterruptedByClose. The close never waits on a
            // result that can no longer be delivered.
            retained.close_signal.cancel();
            self.settle_result_delivery_task(retained.operation.operation_id())
                .await;
            self.merge_result_after_channel_close(&retained).await;
        }
        self.settle_responses_retirement_debt_for_binding(binding)
            .await;
    }
}

impl meerkat::experimental_gpt_live::LivePostCloseWorkSource
    for ExperimentalLiveDelegationCoordinator
{
    fn has_undelivered_post_close_result(&self, session_id: &SessionId) -> bool {
        lock_unpoisoned(&self.running_after_close)
            .values()
            .chain(lock_unpoisoned(&self.merges_awaiting_commit).values())
            .any(|pending| pending == session_id)
    }
}

#[async_trait::async_trait]
impl ClientContextRestartRecoveryOwner for ExperimentalLiveDelegationCoordinator {
    async fn force_mob_restore(&self) -> Result<(), String> {
        self.mobs
            .ensure_restored()
            .await
            .map_err(|error| error.to_string())
    }

    async fn capture_client_context_restart_inventory(
        &self,
    ) -> Result<ClientContextRestartInventory, String> {
        ExperimentalLiveDelegationCoordinator::collect_client_context_restart_inventory(self).await
    }

    async fn capture_registered_client_context_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Vec<ClientContextRestartInventoryEntry>>, String> {
        self.registered_client_context_operations(session_id).await
    }

    async fn observe_client_context_restart_pass(
        &self,
        inventory: &ClientContextRestartInventory,
        observation_bound: std::time::Duration,
    ) -> Result<Vec<ExperimentalClientContextRestartReport>, String> {
        self.reconcile_client_context_inventory_after_restart(inventory, observation_bound)
            .await
    }

    fn session_attachments(&self) -> tokio::sync::watch::Receiver<u64> {
        self.runtime.subscribe_attachment_commits()
    }
}

#[async_trait::async_trait]
impl meerkat::experimental_gpt_live::ExperimentalLiveBoundChannelActivator
    for ExperimentalLiveDelegationCoordinator
{
    async fn prepare_bound_channel(
        &self,
        binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
    ) -> Result<(), String> {
        ExperimentalLiveDelegationCoordinator::prepare_bound_channel(self, binding, control).await
    }

    async fn run_bound_channel(
        &self,
        binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        control: Arc<dyn ExperimentalGptLiveControlPlane>,
    ) {
        ExperimentalLiveDelegationCoordinator::run_bound_channel(self, binding, control).await;
    }

    async fn observe_provider_lifecycle(
        &self,
        observation: &LiveSidebandObservation,
    ) -> Result<(), ExperimentalLiveLifecycleObservationError> {
        ExperimentalLiveDelegationCoordinator::observe_provider_lifecycle(self, observation).await
    }

    async fn deactivate_bound_channel(
        &self,
        binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), String> {
        ExperimentalLiveDelegationCoordinator::deactivate_bound_channel(self, binding).await
    }
}

/// A reconciled cleanup step the generated state refused outright: a
/// `ValidationFailed` is the machine's answer for this exact binding and
/// worker, and asking again cannot change it.
#[derive(Debug)]
struct CleanupStepRefused {
    step: &'static str,
    reason: String,
}

/// Like [`retry_reconciled_cleanup_step`], but a deterministic refusal
/// (`RuntimeDriverError::ValidationFailed`) ends the step with
/// [`CleanupStepRefused`] instead of being retried; only mechanical failures
/// are offered again.
async fn reconciled_cleanup_step_or_refused<T, F, Fut>(
    label: &'static str,
    mut step: F,
) -> Result<T, CleanupStepRefused>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, meerkat_runtime::RuntimeDriverError>>,
{
    let mut retry_delay = LIVE_DELEGATION_CLEANUP_RETRY_DELAY;
    loop {
        match step().await {
            Ok(value) => return Ok(value),
            Err(meerkat_runtime::RuntimeDriverError::ValidationFailed { reason }) => {
                return Err(CleanupStepRefused {
                    step: label,
                    reason,
                });
            }
            Err(error) => {
                tracing::warn!(%error, cleanup_step = label, "live delegation cleanup remains pending");
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay
                    .saturating_mul(2)
                    .min(LIVE_DELEGATION_CLEANUP_RETRY_MAX_DELAY);
            }
        }
    }
}

/// Retry an operation whose runtime entrypoint first reconciles exact generated
/// state. Callers must not use this for raw generated transitions.
async fn retry_reconciled_cleanup_step<T, E, F, Fut>(label: &'static str, mut step: F) -> T
where
    E: std::fmt::Display,
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
{
    let mut retry_delay = LIVE_DELEGATION_CLEANUP_RETRY_DELAY;
    loop {
        match step().await {
            Ok(value) => return value,
            Err(error) => {
                tracing::warn!(%error, cleanup_step = label, "live delegation cleanup remains pending");
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay
                    .saturating_mul(2)
                    .min(LIVE_DELEGATION_CLEANUP_RETRY_MAX_DELAY);
            }
        }
    }
}

async fn retire_failed_start_with_retry(
    runtime: Arc<meerkat_runtime::MeerkatMachine>,
    binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    admission: LiveDelegationExecutionAdmission,
    service: DelegationExecutionService,
    first_report_tx: oneshot::Sender<Option<String>>,
) {
    let first_report = runtime
        .resolve_live_delegation_worker_start(
            binding.runtime_id(),
            binding.fence_token(),
            binding.generation(),
            &admission,
            false,
        )
        .await;
    let first_report_error = first_report.as_ref().err().map(ToString::to_string);
    let _ = first_report_tx.send(first_report_error);
    if first_report.is_err() {
        retry_reconciled_cleanup_step("failed-start-report", || {
            runtime.resolve_live_delegation_worker_start(
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                &admission,
                false,
            )
        })
        .await;
    }
    let retirement = retry_reconciled_cleanup_step("failed-start-retirement-authority", || {
        runtime.authorize_live_delegation_worker_retirement(
            binding.runtime_id(),
            binding.fence_token(),
            binding.generation(),
            &admission,
        )
    })
    .await;
    retry_reconciled_cleanup_step("failed-start-physical-retirement", || {
        service.retire_live_failed_start(&admission, &retirement)
    })
    .await;
    retry_reconciled_cleanup_step("failed-start-retirement-resolution", || {
        runtime.resolve_live_delegation_worker_retirement(
            binding.runtime_id(),
            binding.fence_token(),
            binding.generation(),
            &retirement,
            true,
        )
    })
    .await;
}

async fn cleanup_started_execution_after_publication_failure(
    coordinator: &ExperimentalLiveDelegationCoordinator,
    retained: &RetainedDelegation,
    service: &DelegationExecutionService,
    cancellation: &DelegationCancellationHandle,
    execution: DelegationExecutionHandle,
) {
    let runtime = coordinator.runtime.as_ref();
    let binding = &retained.runtime_binding;
    let admission = &retained.admission;
    let refused = |refusal: CleanupStepRefused| {
        // The generated state refused this exact worker for good (for
        // example its binding is stale): asking again would loop forever
        // (Turbo S S104 R7). The worker's own terminal still settles it.
        tracing::warn!(
            operation_id = %retained.operation.operation_id(),
            cleanup_step = refusal.step,
            reason = %refusal.reason,
            "live delegation cleanup refused by the generated state; the worker settles at its terminal"
        );
    };
    let directive = match reconciled_cleanup_step_or_refused("successful-start-report", || {
        runtime.resolve_live_delegation_worker_start(
            binding.runtime_id(),
            binding.fence_token(),
            binding.generation(),
            admission,
            true,
        )
    })
    .await
    {
        Ok(()) => match reconciled_cleanup_step_or_refused("unpublished-start-abandonment", || {
            runtime.abandon_live_delegation(
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                admission,
            )
        })
        .await
        {
            Ok(directive) => Some(directive),
            Err(refusal) => {
                refused(refusal);
                None
            }
        },
        Err(refusal) => {
            refused(refusal);
            None
        }
    };
    if let Some(LiveDelegationCancellationDirective::CancellationAuthorized(authority)) = directive
    {
        let outcome =
            retry_reconciled_cleanup_step("unpublished-start-physical-cancellation", || async {
                match cancellation.cancel(&authority).await {
                    Ok(LiveDelegationCancellationOutcome::Failed) => {
                        Err("exact worker cancellation failed mechanically".to_string())
                    }
                    Err(error) => Err(error.to_string()),
                    Ok(outcome) => Ok(outcome),
                }
            })
            .await;
        if let Err(error) = runtime
            .resolve_live_delegation_cancellation(
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                &authority,
                outcome,
            )
            .await
        {
            tracing::warn!(%error, "cancellation observation publication was not replayed; terminal observation remains authoritative");
        }
    }
    let realized = realize_terminal(
        coordinator,
        retained,
        service,
        execution.await_terminal().await,
    )
    .await;
    if let Some(close) = realized.deferred_close {
        coordinator.settle_work_item_close(close).await;
    }
}

struct RealizedDelegationTerminal {
    /// The result of a completed terminal that may still be released: the
    /// worker's bounded answer, or the host sentence that stands in for an
    /// answer the worker did not give
    /// ([`WorkerTurnWithoutAnswer::HostSentenceStandsIn`]).
    result_text: Option<String>,
    terminal_ineligible: bool,
    terminal: LiveDelegationWorkerTerminalKind,
    /// The terminal is Failed because the worker's turn completed without an
    /// answer while its work item was not closed as completed
    /// ([`WorkerTurnWithoutAnswer::EndsFailed`]). Its Failed narration says
    /// that the request ended without an answer, not that it could not be
    /// completed.
    ended_without_answer: bool,
    blockers: Vec<(meerkat::WorkItemId, String)>,
    explicit_block: bool,
    /// The provider channel unbound before the terminal could be recorded
    /// under its binding; the worker was reconciled as revoked instead.
    channel_closed: bool,
    /// The session the worker's completed turn ran in, read again at result
    /// release for peer requests still awaiting an answer.
    worker_session: Option<SessionId>,
    /// The WorkGraph close the worker's item still needs. Settled by the
    /// delegation task after the terminal is recorded, never on the result's
    /// provider path; see [`DeferredWorkItemClose`].
    deferred_close: Option<DeferredWorkItemClose>,
}

/// Closing a voice work item its worker left open: best-effort WorkGraph
/// maintenance (a failure is logged and the classified terminal stands), so
/// it is settled after the terminal is recorded rather than before the
/// result's release. It does not depend on whether or when a result is
/// dispatched: failed and cancelled workers, and completed work whose channel
/// closed, settle it too. Its close is what lets dependent items become
/// ready, so the channel's schedule is pumped again after it.
struct DeferredWorkItemClose {
    workgraph: schedule::VoiceWorkGraph,
    item: meerkat::WorkItemId,
    status: meerkat::WorkStatus,
    summary: Option<String>,
}

/// Attempts at a deferred close before it is reported as failed, and the
/// pause before each retry (growing with the attempt).
const WORK_ITEM_SETTLE_ATTEMPTS: u32 = 3;
const WORK_ITEM_SETTLE_RETRY_PAUSE: std::time::Duration = std::time::Duration::from_millis(200);

/// What a deferred voice work-item close came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkItemSettleOutcome {
    Closed,
    AlreadyTerminal,
    /// The item no longer exists; nothing to close.
    NotFound,
    /// The close failed (at once for a permanent error, after the bounded
    /// retries for a transient one); `phase` is where it stopped.
    Failed {
        phase: WorkItemClosePhase,
        attempts: u32,
    },
}

impl DeferredWorkItemClose {
    /// Close the item, retrying a transient failure (a stale revision or a
    /// store error) a bounded number of times; a permanent one fails at once.
    /// Each attempt is replay-safe (see `VoiceWorkGraph::close`).
    async fn settle(&self) -> WorkItemSettleOutcome {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self
                .workgraph
                .close(&self.item, self.status, self.summary.as_deref())
                .await
            {
                Ok(WorkItemCloseOutcome::Closed) => return WorkItemSettleOutcome::Closed,
                Ok(WorkItemCloseOutcome::AlreadyTerminal) => {
                    return WorkItemSettleOutcome::AlreadyTerminal;
                }
                Ok(WorkItemCloseOutcome::NotFound) => return WorkItemSettleOutcome::NotFound,
                Err(failure) if failure.retryable && attempt < WORK_ITEM_SETTLE_ATTEMPTS => {
                    tracing::debug!(
                        item = %self.item,
                        attempt,
                        phase = ?failure.phase,
                        %failure,
                        "voice work item close failed; retrying"
                    );
                    tokio::time::sleep(WORK_ITEM_SETTLE_RETRY_PAUSE * attempt).await;
                }
                Err(failure) => {
                    tracing::debug!(
                        item = %self.item,
                        attempt,
                        phase = ?failure.phase,
                        %failure,
                        "voice work item close failed"
                    );
                    return WorkItemSettleOutcome::Failed {
                        phase: failure.phase,
                        attempts: attempt,
                    };
                }
            }
        }
    }
}

/// Retry a binding-fenced step while the worker's channel is still bound.
/// `None` means the channel unbound and the caller must switch to the
/// revoked-worker path instead of retrying forever.
async fn retry_while_channel_active<T, E, F, Fut>(
    runtime: &meerkat_runtime::MeerkatMachine,
    binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    label: &'static str,
    mut step: F,
) -> Option<T>
where
    E: std::fmt::Display,
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
{
    let mut retry_delay = LIVE_DELEGATION_CLEANUP_RETRY_DELAY;
    loop {
        match step().await {
            Ok(value) => return Some(value),
            Err(error) => {
                if !runtime
                    .live_channel_is_active_for_session(binding.session_id(), binding.channel_id())
                    .await
                {
                    tracing::info!(
                        cleanup_step = label,
                        "live channel unbound; switching to revoked worker reconciliation"
                    );
                    return None;
                }
                tracing::warn!(%error, cleanup_step = label, "live delegation cleanup remains pending");
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay
                    .saturating_mul(2)
                    .min(LIVE_DELEGATION_CLEANUP_RETRY_MAX_DELAY);
            }
        }
    }
}

async fn retry_bounded<T, E, F, Fut>(label: &'static str, attempts: usize, mut step: F) -> Option<T>
where
    E: std::fmt::Display,
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
{
    let mut retry_delay = LIVE_DELEGATION_CLEANUP_RETRY_DELAY;
    for attempt in 1..=attempts {
        match step().await {
            Ok(value) => return Some(value),
            Err(error) if attempt == attempts => {
                tracing::error!(%error, cleanup_step = label, attempts, "post-close live delegation step gave up");
            }
            Err(error) => {
                tracing::warn!(%error, cleanup_step = label, attempt, "post-close live delegation step remains pending");
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay
                    .saturating_mul(2)
                    .min(LIVE_DELEGATION_CLEANUP_RETRY_MAX_DELAY);
            }
        }
    }
    None
}

/// A worker's Mob bounded-turn terminal read against the WorkGraph item it
/// worked on.
struct ClassifiedWorkerTerminal {
    terminal: LiveDelegationWorkerTerminalKind,
    blockers: Vec<(meerkat::WorkItemId, String)>,
    explicit_block: bool,
    deferred_close: Option<DeferredWorkItemClose>,
    /// The item was closed as completed when the worker's turn ended. False
    /// for an item left open or closed otherwise, and when the delegation has
    /// no item or the item's state could not be read.
    item_completed: bool,
}

impl ClassifiedWorkerTerminal {
    /// No WorkGraph fact is available: the Mob terminal stands alone.
    fn mob_terminal_alone(terminal: LiveDelegationWorkerTerminalKind) -> Self {
        Self {
            terminal,
            blockers: Vec::new(),
            explicit_block: false,
            deferred_close: None,
            item_completed: false,
        }
    }
}

/// Combine the Mob bounded-turn terminal with the exact WorkGraph facts the
/// worker left behind. Only statuses, edges, and readiness are read.
async fn classify_worker_terminal(
    retained: &RetainedDelegation,
    mob_terminal: LiveDelegationWorkerTerminalKind,
    result_text: Option<&str>,
) -> ClassifiedWorkerTerminal {
    let (Some(workgraph), Some(work)) = (retained.workgraph.as_ref(), retained.work.as_ref())
    else {
        return ClassifiedWorkerTerminal::mob_terminal_alone(mob_terminal);
    };
    let disposition = match workgraph.disposition_after_worker_turn(&work.id).await {
        Ok(disposition) => disposition,
        Err(error) => {
            tracing::warn!(%error, "voice work item state unavailable; using the Mob terminal alone");
            return ClassifiedWorkerTerminal::mob_terminal_alone(mob_terminal);
        }
    };
    let item_completed = disposition == WorkItemDisposition::Completed;
    let close = |status: meerkat::WorkStatus, summary: Option<&str>| {
        Some(DeferredWorkItemClose {
            workgraph: workgraph.clone(),
            item: work.id.clone(),
            status,
            summary: summary.map(str::to_string),
        })
    };
    let (terminal, blockers, explicit_block, deferred_close) = match (mob_terminal, disposition) {
        (LiveDelegationWorkerTerminalKind::Completed, WorkItemDisposition::Completed) => (
            LiveDelegationWorkerTerminalKind::Completed,
            Vec::new(),
            false,
            None,
        ),
        (
            LiveDelegationWorkerTerminalKind::Completed,
            WorkItemDisposition::InProgress | WorkItemDisposition::ReleasedReady,
        ) => (
            LiveDelegationWorkerTerminalKind::Completed,
            Vec::new(),
            false,
            close(meerkat::WorkStatus::Completed, result_text),
        ),
        (LiveDelegationWorkerTerminalKind::Completed, WorkItemDisposition::Failed) => (
            LiveDelegationWorkerTerminalKind::Failed,
            Vec::new(),
            false,
            None,
        ),
        (LiveDelegationWorkerTerminalKind::Completed, WorkItemDisposition::Cancelled) => (
            LiveDelegationWorkerTerminalKind::Cancelled,
            Vec::new(),
            false,
            None,
        ),
        (
            LiveDelegationWorkerTerminalKind::Completed,
            WorkItemDisposition::Waiting {
                blockers,
                explicit_block,
            },
        ) => (
            LiveDelegationWorkerTerminalKind::Blocked,
            blockers,
            explicit_block,
            None,
        ),
        (terminal, disposition) => {
            let deferred = if disposition.is_terminal() {
                None
            } else {
                let status = if terminal == LiveDelegationWorkerTerminalKind::Cancelled {
                    meerkat::WorkStatus::Cancelled
                } else {
                    meerkat::WorkStatus::Failed
                };
                close(status, None)
            };
            (terminal, Vec::new(), false, deferred)
        }
    };
    ClassifiedWorkerTerminal {
        terminal,
        blockers,
        explicit_block,
        deferred_close,
        item_completed,
    }
}

async fn realize_terminal(
    coordinator: &ExperimentalLiveDelegationCoordinator,
    retained: &RetainedDelegation,
    service: &DelegationExecutionService,
    terminalized: DelegationTerminalizedExecution,
) -> RealizedDelegationTerminal {
    let runtime = coordinator.runtime.as_ref();
    let binding = &retained.runtime_binding;
    let admission = &retained.admission;
    let mob_terminal = match terminalized.terminal() {
        DelegationTurnTerminal::Completed(_) => LiveDelegationWorkerTerminalKind::Completed,
        DelegationTurnTerminal::Failed(error) => {
            tracing::warn!(
                operation_id = %admission.operation().operation_id(),
                %error,
                "live delegation worker turn failed"
            );
            live_worker_failure_terminal(error.failure())
        }
        _ => LiveDelegationWorkerTerminalKind::Failed,
    };
    let mob_result_text = match terminalized.terminal() {
        DelegationTurnTerminal::Completed(turn) => Some(turn.result().result().text().to_string()),
        DelegationTurnTerminal::Failed(_) => None,
        _ => None,
    };
    let worker_session = match terminalized.terminal() {
        DelegationTurnTerminal::Completed(turn) => Some(turn.result().session_id().clone()),
        _ => None,
    };
    let ClassifiedWorkerTerminal {
        terminal: classified,
        blockers,
        explicit_block,
        deferred_close,
        item_completed,
    } = classify_worker_terminal(retained, mob_terminal, mob_result_text.as_deref()).await;
    let without_answer =
        worker_turn_without_answer(classified, mob_result_text.as_deref(), item_completed);
    let (terminal_kind, mob_result_text, deferred_close) = match without_answer {
        None => (classified, mob_result_text, deferred_close),
        Some(WorkerTurnWithoutAnswer::HostSentenceStandsIn) => {
            tracing::warn!(
                operation_id = %admission.operation().operation_id(),
                "live delegation worker closed its work item as completed and ended without an answer; a host sentence stands in as its result"
            );
            (
                classified,
                Some(host_sentence_for_missing_answer(&retained.title)),
                deferred_close,
            )
        }
        Some(WorkerTurnWithoutAnswer::EndsFailed) => {
            tracing::warn!(
                operation_id = %admission.operation().operation_id(),
                "live delegation worker completed its turn without an answer; the delegation ends failed"
            );
            (
                LiveDelegationWorkerTerminalKind::Failed,
                None,
                deferred_close.map(|close| DeferredWorkItemClose {
                    status: meerkat::WorkStatus::Failed,
                    summary: None,
                    ..close
                }),
            )
        }
    };
    let ended_without_answer = without_answer == Some(WorkerTurnWithoutAnswer::EndsFailed);
    tracing::info!(
        operation_id = %admission.operation().operation_id(),
        elapsed_since_terminal_ms = retained.elapsed_since_terminal_ms(),
        workgraph = retained.workgraph.is_some(),
        terminal = ?terminal_kind,
        "live delegation worker terminal classified against its WorkGraph item"
    );
    if runtime
        .live_channel_is_active_for_session(binding.session_id(), binding.channel_id())
        .await
        && let Some(terminal_receipt) =
            retry_while_channel_active(runtime, binding, "worker-terminal-record", || {
                runtime.record_live_delegation_worker_terminal(
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    admission,
                    terminal_kind,
                )
            })
            .await
        && let Some(retirement) =
            retry_while_channel_active(runtime, binding, "worker-retirement-authority", || {
                runtime.authorize_live_delegation_worker_retirement(
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    admission,
                )
            })
            .await
    {
        retry_reconciled_cleanup_step("worker-physical-retirement", || {
            service.retire_live_terminalized(&terminalized, &retirement)
        })
        .await;
        let resolved =
            retry_while_channel_active(runtime, binding, "worker-retirement-resolution", || {
                runtime.resolve_live_delegation_worker_retirement(
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    &retirement,
                    true,
                )
            })
            .await;
        if resolved.is_some() {
            let result_text = retain_terminal_result(
                true,
                terminal_kind,
                terminal_receipt.late(),
                mob_result_text,
            );
            return RealizedDelegationTerminal {
                terminal_ineligible: result_text.is_none(),
                result_text,
                terminal: terminal_kind,
                ended_without_answer,
                blockers,
                explicit_block,
                channel_closed: false,
                worker_session,
                deferred_close,
            };
        }
    }
    RealizedDelegationTerminal {
        ended_without_answer,
        ..realize_terminal_after_channel_close(
            coordinator,
            retained,
            terminal_kind,
            blockers,
            explicit_block,
            mob_result_text,
            deferred_close,
        )
        .await
    }
}

/// The provider channel is gone. Release executor custody the way restart
/// reconciliation does: retire the owned child, then record the durable
/// terminal as revoked (late, never provider-eligible). The result itself
/// is returned so the caller can merge it into the source member.
async fn realize_terminal_after_channel_close(
    coordinator: &ExperimentalLiveDelegationCoordinator,
    retained: &RetainedDelegation,
    terminal_kind: LiveDelegationWorkerTerminalKind,
    blockers: Vec<(meerkat::WorkItemId, String)>,
    explicit_block: bool,
    mob_result_text: Option<String>,
    deferred_close: Option<DeferredWorkItemClose>,
) -> RealizedDelegationTerminal {
    let runtime = coordinator.runtime.as_ref();
    let session_id = retained.runtime_binding.session_id();
    let operation_id = retained.operation.operation_id().clone();
    if retained.admission.worker_ownership() == LiveDelegationWorkerOwnership::OwnedMember
        && let Some(mob_handle) = retained.mob_handle.as_ref()
        && let Err(error) = mob_handle
            .retire(AgentIdentity::from(retained.admission.worker_identity()))
            .await
    {
        tracing::debug!(%error, %operation_id, "post-close voice worker retirement reported an error");
    }
    let snapshot = retry_bounded(
        "post-close-worker-snapshot",
        POST_CLOSE_RECONCILE_ATTEMPTS,
        || async {
            runtime
                .live_delegation_recovery_snapshots(session_id)
                .await
                .map_err(|error| error.to_string())
                .and_then(|snapshots| {
                    snapshots
                        .into_iter()
                        .find(|snapshot| snapshot.operation_id() == &operation_id)
                        .ok_or_else(|| "worker operation has no durable snapshot".to_string())
                })
        },
    )
    .await;
    if let Some(snapshot) = snapshot {
        retry_bounded(
            "post-close-revoked-worker-reconciliation",
            POST_CLOSE_RECONCILE_ATTEMPTS,
            || {
                runtime.reconcile_revoked_live_delegation_worker_after_restart(
                    &snapshot,
                    terminal_kind,
                )
            },
        )
        .await;
    }
    let result_text = (terminal_kind == LiveDelegationWorkerTerminalKind::Completed)
        .then_some(mob_result_text)
        .flatten()
        .filter(|text| !text.trim().is_empty());
    RealizedDelegationTerminal {
        result_text,
        terminal_ineligible: true,
        terminal: terminal_kind,
        // Set by `realize_terminal`, which ruled on the worker's turn.
        ended_without_answer: false,
        blockers,
        explicit_block,
        channel_closed: true,
        worker_session: None,
        deferred_close,
    }
}

/// How a worker turn that completed without an answer ends its delegation.
///
/// The agent loop accepts an empty last reply once a tool call of the run
/// succeeded, so a completed turn can carry no answer text. Recorded
/// Completed with that blank text, the machine would hold a result as
/// eligible that can never be released, and the delegation would end without
/// a word to the voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkerTurnWithoutAnswer {
    /// The work item was closed as completed: the work was done. The
    /// delegation stays Completed, and one host-authored sentence stands in
    /// for the answer the worker did not give
    /// ([`host_sentence_for_missing_answer`]). It is the delegation's result
    /// wherever a result goes: released to the voice, handed to the requests
    /// that waited on it, merged into the source member after a close.
    HostSentenceStandsIn,
    /// The work item was not closed as completed: it was left open, or the
    /// delegation has no item, or the item's state could not be read. The
    /// delegation ends Failed, so the machine authorizes the Failed
    /// narration, and an item left open closes Failed with it. Whether the
    /// worker acted before it ended is not known, and the narration says so.
    EndsFailed,
}

/// Only a Completed terminal whose answer holds no text is such a turn. Every
/// other terminal, a blocked hand-back among them, is classified before this
/// rule and is unchanged by it.
fn worker_turn_without_answer(
    terminal: LiveDelegationWorkerTerminalKind,
    result_text: Option<&str>,
    item_completed: bool,
) -> Option<WorkerTurnWithoutAnswer> {
    if terminal != LiveDelegationWorkerTerminalKind::Completed
        || result_text.is_some_and(|text| !text.trim().is_empty())
    {
        return None;
    }
    Some(if item_completed {
        WorkerTurnWithoutAnswer::HostSentenceStandsIn
    } else {
        WorkerTurnWithoutAnswer::EndsFailed
    })
}

fn retain_terminal_result(
    retired: bool,
    terminal: LiveDelegationWorkerTerminalKind,
    late: bool,
    result_text: Option<String>,
) -> Option<String> {
    (retired && terminal == LiveDelegationWorkerTerminalKind::Completed && !late)
        .then_some(result_text)
        .flatten()
        .filter(|text| !text.trim().is_empty())
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    reason = "focused invariant tests use explicit assertion messages for impossible setup and timeout failures"
)]
mod tests {

    /// One delegation's steers land in authorization order: a later delivery
    /// that is ready at once still waits for the earlier one to finish.
    #[tokio::test]
    async fn steer_deliveries_of_one_delegation_run_in_chain_order() {
        let tasks = crate::state_tasks::StateTasks::new();
        let mut chain = SteerDeliveryChain::default();
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (release_first, first_gate) = oneshot::channel::<()>();
        let first_order = Arc::clone(&order);
        chain.push(tasks.hold("test steer").expect("hold"), async move {
            let _ = first_gate.await;
            first_order.lock().expect("order").push(1);
            SteerDeliveryOutcome::Delivered {
                boundary_sequence: 1,
            }
        });
        let second_order = Arc::clone(&order);
        chain.push(tasks.hold("test steer").expect("hold"), async move {
            second_order.lock().expect("order").push(2);
            SteerDeliveryOutcome::MissedRun
        });
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        assert!(
            order.lock().expect("order").is_empty(),
            "the second steer waits for the first"
        );
        let _ = release_first.send(());
        let last = chain.close().expect("a chained delivery");
        assert_eq!(
            last.await.expect("delivery task"),
            SteerDeliveryOutcome::MissedRun
        );
        assert_eq!(*order.lock().expect("order"), vec![1, 2]);
    }

    /// The worker's terminal joins the chain: the join waits for a steer still
    /// pending on the run's boundary, and closes the chain so a continuation
    /// arriving afterwards is not chained (it becomes an ordinary turn).
    #[tokio::test]
    async fn the_terminal_join_waits_for_a_pending_steer_and_closes_the_chain() {
        let tasks = crate::state_tasks::StateTasks::new();
        let mut chain = SteerDeliveryChain::default();
        let (release, gate) = oneshot::channel::<()>();
        chain.push(tasks.hold("test steer").expect("hold"), async move {
            let _ = gate.await;
            SteerDeliveryOutcome::MissedRun
        });
        let last = chain.close().expect("a chained delivery");
        assert!(chain.is_closed());
        assert!(chain.close().is_none(), "nothing is left to join twice");
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        assert!(
            !last.is_finished(),
            "the join waits while the steer is pending"
        );
        let _ = release.send(());
        assert_eq!(
            last.await.expect("delivery task"),
            SteerDeliveryOutcome::MissedRun
        );
    }
    use super::*;
    use meerkat_core::exact_operation::ExactOperationIdentity;
    use meerkat_core::interaction::InteractionId;

    async fn claimed_voice_item(workgraph: &schedule::VoiceWorkGraph) -> meerkat::WorkItemId {
        let item = workgraph
            .create_item(
                &meerkat_core::LiveChannelId::new("settle-test-channel"),
                &SessionId::new(),
                "settle-delegation",
                &OperationId::new(),
                "settle the item",
            )
            .await
            .expect("voice item")
            .id;
        workgraph.claim(&item, "worker").await.expect("claim");
        item
    }

    fn deferred_close(
        workgraph: &schedule::VoiceWorkGraph,
        item: meerkat::WorkItemId,
    ) -> DeferredWorkItemClose {
        DeferredWorkItemClose {
            workgraph: workgraph.clone(),
            item,
            status: meerkat::WorkStatus::Completed,
            summary: Some("a result".to_string()),
        }
    }

    fn settle_test_workgraph() -> schedule::VoiceWorkGraph {
        schedule::VoiceWorkGraph::new(meerkat::WorkGraphService::new(Arc::new(
            meerkat::MemoryWorkGraphStore::new(),
        )))
    }

    /// A transient store fault is retried: one fault, then the close lands;
    /// a fault on every attempt comes back as a typed `Failed` naming the
    /// step after the bounded attempts.
    #[tokio::test(start_paused = true)]
    async fn a_transient_close_fault_is_retried_then_reported_typed() {
        let workgraph = settle_test_workgraph();
        let item = claimed_voice_item(&workgraph).await;
        workgraph.inject_close_faults(1);
        assert_eq!(
            deferred_close(&workgraph, item).settle().await,
            WorkItemSettleOutcome::Closed
        );
        let item = claimed_voice_item(&workgraph).await;
        workgraph.inject_close_faults(usize::try_from(WORK_ITEM_SETTLE_ATTEMPTS).expect("small"));
        assert_eq!(
            deferred_close(&workgraph, item).settle().await,
            WorkItemSettleOutcome::Failed {
                phase: WorkItemClosePhase::Close,
                attempts: WORK_ITEM_SETTLE_ATTEMPTS,
            }
        );
    }

    /// A missing item (pruned by the store) is a typed no-op, not a failure,
    /// and a permanent error fails at once without retrying.
    #[tokio::test(start_paused = true)]
    async fn a_missing_item_is_a_no_op_and_a_permanent_error_is_not_retried() {
        let workgraph = settle_test_workgraph();
        assert_eq!(
            deferred_close(&workgraph, meerkat::WorkItemId::generated())
                .settle()
                .await,
            WorkItemSettleOutcome::NotFound
        );
        // Evidence with the result's digest id but different content is a
        // conflict: permanent, so one attempt.
        let item = claimed_voice_item(&workgraph).await;
        workgraph
            .add_conflicting_result_evidence(&item, "a result")
            .await;
        assert_eq!(
            deferred_close(&workgraph, item).settle().await,
            WorkItemSettleOutcome::Failed {
                phase: WorkItemClosePhase::Evidence,
                attempts: 1,
            }
        );
    }

    #[cfg(all(
        feature = "experimental-gpt-live-gate0-harness",
        not(target_arch = "wasm32")
    ))]
    mod parallel;

    mod dormant_members;

    /// Restart reconciliation reports a retirement still running past its
    /// budget (or not yet admitted) as in flight, never as broken.
    #[test]
    fn retirement_still_settling_covers_in_progress_and_pending_admission() {
        let in_progress = meerkat_mob::MobError::MemberRetirementInProgress {
            member_id: AgentIdentity::from("worker"),
            stage: "actor_retirement_saga".to_string(),
        };
        assert!(retirement_still_settling(&in_progress));
        assert!(retirement_still_settling(
            &meerkat_mob::MobError::SharedRetirementFailure(std::sync::Arc::new(in_progress))
        ));
        assert!(retirement_still_settling(
            &meerkat_mob::MobError::MemberRetirementAdmissionPending {
                member_id: AgentIdentity::from("worker"),
                stage: "actor_command_admission".to_string(),
            }
        ));
        assert!(!retirement_still_settling(
            &meerkat_mob::MobError::Internal("boom".to_string())
        ));
    }

    #[test]
    fn delegation_request_text_keeps_assistant_speech_as_a_labelled_section() {
        // Interjection mid-request (S100): the whole request is the task and
        // the backchannel is context under its own heading, never merged.
        let split = LiveDelegationExecutorInput {
            request_transcript: "please write the standup notes with two headings".into(),
            assistant_context: "mm-hm".into(),
        };
        let text = delegation_request_text(&split);
        let text = text
            .strip_prefix(&format!("{LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE}\n\n"))
            .expect("speech transcript preface");
        let (request, context) = text
            .split_once(&format!(
                "\n\n{LIVE_DELEGATION_ASSISTANT_CONTEXT_HEADING}\n"
            ))
            .expect("labelled context section");
        assert_eq!(request, "please write the standup notes with two headings");
        assert_eq!(context, "mm-hm");
        // Nothing spoken in the window: the task is the request alone.
        let quiet = LiveDelegationExecutorInput {
            request_transcript: " second task ".into(),
            assistant_context: String::new(),
        };
        assert_eq!(
            delegation_request_text(&quiet),
            format!("{LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE}\n\nsecond task")
        );
        // A native answer between two requests (S103) lands in the context
        // section; the request text carries only user transcript.
        let answered = LiveDelegationExecutorInput {
            request_transcript: "what day is it also add a summary".into(),
            assistant_context: "on it it is Tuesday".into(),
        };
        let text = delegation_request_text(&answered);
        assert!(text.starts_with(&format!(
            "{LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE}\n\nwhat day is it also add a summary\n\n"
        )));
        assert!(text.ends_with("\non it it is Tuesday"));
        assert_eq!(text.matches("Tuesday").count(), 1);
    }

    #[test]
    fn the_task_tells_the_worker_its_request_is_a_speech_transcript() {
        // S106: "notes dot md" was written as `notes-dot-md`.
        let text = delegation_request_text(&LiveDelegationExecutorInput {
            request_transcript: "write a note into a file called notes dot md".into(),
            assistant_context: String::new(),
        });
        let (preface, request) = text.split_once("\n\n").expect("preface, then request");
        assert_eq!(preface, LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE);
        assert_eq!(request, "write a note into a file called notes dot md");
        for spoken in [
            "speech transcript",
            "\"dot\" is \".\"",
            "\"slash\" is \"/\"",
            "\"underscore\" is \"_\"",
            "notes.md",
        ] {
            assert!(
                preface.contains(spoken),
                "{spoken:?} missing from {preface:?}"
            );
        }
    }

    #[test]
    fn live_and_recovered_cancelled_terminals_keep_the_same_typed_class() {
        assert_eq!(
            live_worker_failure_terminal(&meerkat_mob::BoundedTurnFailure::Cancelled {
                session_id: SessionId::new(),
            }),
            LiveDelegationWorkerTerminalKind::Cancelled,
        );
        assert_eq!(
            live_worker_failure_terminal(
                &meerkat_mob::BoundedTurnFailure::CompletedWithoutResult {
                    session_id: SessionId::new(),
                }
            ),
            LiveDelegationWorkerTerminalKind::Failed,
        );
        // A graceful stop ended the turn: its input was kept queued for the
        // next start, or aged out before it ran. Neither is the turn's own
        // failure.
        for failure in [
            meerkat_mob::BoundedTurnFailure::RequeuedAcrossStop {
                session_id: SessionId::new(),
                input_id: meerkat_core::lifecycle::InputId::new(),
            },
            meerkat_mob::BoundedTurnFailure::RequeueExpired {
                session_id: SessionId::new(),
                input_id: meerkat_core::lifecycle::InputId::new(),
            },
        ] {
            assert_eq!(
                live_worker_failure_terminal(&failure),
                LiveDelegationWorkerTerminalKind::Cancelled,
                "{failure:?}"
            );
        }
    }

    #[test]
    fn execution_policy_defaults_to_fork_and_existing_member_is_identity_preserving() {
        let source = AgentIdentity::from("selected-console-agent");
        let operation = OperationId::new();
        assert_eq!(
            LiveDelegationExecutionPolicy::default(),
            LiveDelegationExecutionPolicy::DurableFork
        );
        assert_ne!(
            LiveDelegationExecutionPolicy::default().worker_identity(&source, &operation),
            source
        );
        assert_eq!(
            LiveDelegationExecutionPolicy::ExistingMember.worker_identity(&source, &operation),
            source
        );
        assert_eq!(
            LiveDelegationExecutionPolicy::ExistingMember.worker_ownership(),
            meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::ExistingMember
        );
    }

    #[tokio::test]
    async fn restarted_default_coordinator_retains_borrowed_member_and_never_resubmits() {
        let mut sessions = crate::LocalSessionService::new();
        sessions.runtime_adapter = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent_without_blobs(Arc::new(
                meerkat_runtime::InMemoryRuntimeStore::new(),
            ))
            .expect("construct runtime authority"),
        );
        let runtime = Arc::clone(&sessions.runtime_adapter);
        let sessions = Arc::new(sessions);
        let mobs = Arc::new(
            crate::MobMcpState::new(sessions.clone(), meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let mob = meerkat_mob::MobBuilder::new(
            meerkat_mob::MobDefinition::implicit("existing-member-restart", "claude-sonnet-4-5"),
            meerkat_mob::MobStorage::in_memory(),
        )
        .with_session_service(sessions)
        .allow_ephemeral_sessions(true)
        .create()
        .await
        .expect("mob");
        let identity = AgentIdentity::from("existing-console-agent");
        let mut spec = meerkat_mob::SpawnMemberSpec::new("delegate", identity.as_str());
        spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        mob.spawn_spec(spec).await.expect("existing source");
        let session_id = mob
            .resolve_bridge_session_id(&identity)
            .await
            .expect("source session");
        let admission = runtime
            .__test_admit_confirmed_live_delegation(
                &session_id,
                identity.as_str(),
                meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::ExistingMember,
                "retained voice work",
            )
            .await
            .expect("generated existing admission");
        let execution = DelegationExecutionService::new(mob.clone())
            .start(
                DelegationExecutionRequest::new_live(
                    identity.clone(),
                    "retained voice work",
                    BoundedResultSpec::new("voice", 256).expect("bound"),
                    admission.clone(),
                )
                .with_existing_member(),
            )
            .await
            .expect("existing work");
        let binding = runtime
            .live_delegation_runtime_binding(
                &session_id,
                admission.operation().domain_correlation().channel_id(),
            )
            .await
            .expect("binding");
        runtime
            .resolve_live_delegation_worker_start(
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                &admission,
                true,
            )
            .await
            .expect("worker running");
        assert!(matches!(
            execution.await_terminal().await.terminal(),
            DelegationTurnTerminal::Completed(_)
        ));
        let snapshot = runtime
            .live_delegation_recovery_snapshots(&session_id)
            .await
            .expect("retained recovery snapshot")
            .remove(0);
        runtime
            .abandon_live_open_admission(&session_id, binding.channel_id())
            .await
            .expect("revoke original provider binding");

        // The replacement host deliberately uses the old/default fork policy.
        // Per-operation durable custody, not host config, controls cleanup.
        let coordinator = ExperimentalLiveDelegationCoordinator::new(Arc::clone(&runtime), mobs);
        let disposition = coordinator
            .reconcile_one_client_context_snapshot(
                &mob,
                &snapshot,
                tokio::time::Instant::now() + std::time::Duration::from_secs(2),
            )
            .await;
        assert!(
            matches!(
                disposition,
                ExperimentalClientContextRestartDisposition::Reconciled { completed: true }
            ),
            "{disposition:?}"
        );
        assert_eq!(
            mob.resolve_bridge_session_id(&identity).await,
            Some(session_id.clone())
        );
        let reconciled = runtime
            .live_delegation_recovery_snapshots(&session_id)
            .await
            .expect("reconciled snapshot")
            .remove(0);
        assert!(reconciled.late());
        assert!(!reconciled.result_eligible());
        assert!(matches!(
            coordinator
                .reconcile_one_client_context_snapshot(
                    &mob,
                    &reconciled,
                    tokio::time::Instant::now(),
                )
                .await,
            ExperimentalClientContextRestartDisposition::AlreadyReconciled
        ));
        mob.start_work_for_identity_bounded(
            identity,
            meerkat_mob::WorkSpec::new(
                "ordinary text after recovery",
                meerkat_mob::WorkOrigin::Internal,
            ),
            meerkat_core::types::HandlingMode::Queue,
            BoundedResultSpec::new("text", 256).expect("bound"),
        )
        .await
        .expect("admit text after recovery")
        .wait_bounded(BoundedResultSpec::new("text", 256).expect("bound"))
        .await
        .expect("text completes on retained source");
        mob.shutdown().await.expect("shutdown");
    }

    /// Turbo S S104 R7: the voice channel closed after the worker start was
    /// authorized but before the worker accepted its turn and published its
    /// start. The start still publishes under the closed channel's exact
    /// worker authority, the job runs to its terminal, and the session
    /// settles through the revoked-worker reconciliation instead of a cleanup
    /// that retried the refused start forever.
    #[tokio::test]
    async fn a_worker_start_published_after_its_channel_closed_runs_and_settles() {
        let mut sessions = crate::LocalSessionService::new();
        sessions.runtime_adapter = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent_without_blobs(Arc::new(
                meerkat_runtime::InMemoryRuntimeStore::new(),
            ))
            .expect("construct runtime authority"),
        );
        let runtime = Arc::clone(&sessions.runtime_adapter);
        let sessions = Arc::new(sessions);
        let mobs = Arc::new(
            crate::MobMcpState::new(sessions.clone(), meerkat_mob::MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        );
        let mob = meerkat_mob::MobBuilder::new(
            meerkat_mob::MobDefinition::implicit("start-after-close", "claude-sonnet-4-5"),
            meerkat_mob::MobStorage::in_memory(),
        )
        .with_session_service(sessions)
        .allow_ephemeral_sessions(true)
        .create()
        .await
        .expect("mob");
        let identity = AgentIdentity::from("start-after-close-agent");
        let mut spec = meerkat_mob::SpawnMemberSpec::new("delegate", identity.as_str());
        spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        mob.spawn_spec(spec).await.expect("source member");
        let session_id = mob
            .resolve_bridge_session_id(&identity)
            .await
            .expect("source session");
        let admission = runtime
            .__test_admit_confirmed_live_delegation(
                &session_id,
                identity.as_str(),
                meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::ExistingMember,
                "write the ode",
            )
            .await
            .expect("generated worker-start authority");
        let binding = runtime
            .live_delegation_runtime_binding(
                &session_id,
                admission.operation().domain_correlation().channel_id(),
            )
            .await
            .expect("binding");

        // The close completes first: the channel's provider binding is gone.
        runtime
            .abandon_live_open_admission(&session_id, binding.channel_id())
            .await
            .expect("close the voice channel");

        // Only then does the worker accept its turn and publish its start.
        let execution = DelegationExecutionService::new(mob.clone())
            .start(
                DelegationExecutionRequest::new_live(
                    identity.clone(),
                    "write the ode",
                    BoundedResultSpec::new("voice", 256).expect("bound"),
                    admission.clone(),
                )
                .with_existing_member(),
            )
            .await
            .expect("worker accepts its turn after the close");
        runtime
            .resolve_live_delegation_worker_start(
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                &admission,
                true,
            )
            .await
            .expect("the start publishes under the closed channel's exact worker authority");
        assert!(
            matches!(
                execution.await_terminal().await.terminal(),
                DelegationTurnTerminal::Completed(_)
            ),
            "the job runs"
        );

        // The session settles: the worker's terminal converges through the
        // revoked-worker reconciliation.
        let snapshot = runtime
            .live_delegation_recovery_snapshots(&session_id)
            .await
            .expect("recovery snapshot")
            .remove(0);
        let coordinator = ExperimentalLiveDelegationCoordinator::new(Arc::clone(&runtime), mobs);
        let disposition = coordinator
            .reconcile_one_client_context_snapshot(
                &mob,
                &snapshot,
                tokio::time::Instant::now() + std::time::Duration::from_secs(2),
            )
            .await;
        assert!(
            matches!(
                disposition,
                ExperimentalClientContextRestartDisposition::Reconciled { completed: true }
            ),
            "{disposition:?}"
        );
        mob.shutdown().await.expect("shutdown");
    }

    /// A deterministic refusal ends a reconciled cleanup step at once with a
    /// typed refusal; only mechanical failures are offered again.
    #[tokio::test]
    async fn a_refused_cleanup_step_ends_without_retrying() {
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let refused =
            reconciled_cleanup_step_or_refused::<(), _, _>("successful-start-report", || {
                attempts.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                async {
                    Err(meerkat_runtime::RuntimeDriverError::ValidationFailed {
                        reason: "worker start resolution has a stale exact binding".to_string(),
                    })
                }
            })
            .await
            .expect_err("a refusal is not retried");
        assert_eq!(attempts.load(std::sync::atomic::Ordering::Acquire), 1);
        assert_eq!(refused.step, "successful-start-report");

        let attempts = std::sync::atomic::AtomicUsize::new(0);
        reconciled_cleanup_step_or_refused("mechanical", || {
            let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            async move {
                if attempt == 0 {
                    Err(meerkat_runtime::RuntimeDriverError::Internal(
                        "transient store contention".to_string(),
                    ))
                } else {
                    Ok(())
                }
            }
        })
        .await
        .expect("a mechanical failure is offered again and succeeds");
        assert_eq!(attempts.load(std::sync::atomic::Ordering::Acquire), 2);
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum RestartRecoveryInvocation {
        ForceRestore,
        CaptureInventory,
        CaptureSession,
        ObservePass,
    }

    /// The serving attachments the scripted runtime commits: a test bumps
    /// the generation when a member is materialized.
    struct ScriptedAttachments(tokio::sync::watch::Sender<u64>);

    impl Default for ScriptedAttachments {
        fn default() -> Self {
            Self(tokio::sync::watch::Sender::new(0))
        }
    }

    #[derive(Default)]
    struct RestartRecoveryProbe {
        invocations: std::sync::Mutex<Vec<RestartRecoveryInvocation>>,
        observed_inventories: std::sync::Mutex<Vec<ClientContextRestartInventory>>,
        capture_entered: tokio::sync::Notify,
        observed: tokio::sync::Notify,
        /// The member sessions the scripted runtime holds registered, with
        /// their operations.
        registered: std::sync::Mutex<std::collections::HashMap<SessionId, Vec<OperationId>>>,
        /// Notified each time a capture finds a session unregistered.
        found_unregistered: tokio::sync::Notify,
        attachments: ScriptedAttachments,
        /// The scripted runtime is gone: its attachment notice is closed.
        runtime_gone: std::sync::atomic::AtomicBool,
        /// Session captures that fail before the next one reads.
        capture_failures: std::sync::atomic::AtomicUsize,
    }

    impl RestartRecoveryProbe {
        fn record(&self, invocation: RestartRecoveryInvocation) {
            self.invocations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(invocation);
        }

        fn invocations(&self) -> Vec<RestartRecoveryInvocation> {
            self.invocations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }

        fn observed_inventories(&self) -> Vec<ClientContextRestartInventory> {
            self.observed_inventories
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }

        /// The scripted runtime registers `session_id` with `operations`,
        /// with no serving attachment committed yet.
        fn register(&self, session_id: &SessionId, operations: &[OperationId]) {
            self.registered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(session_id.clone(), operations.to_vec());
        }

        /// The scripted runtime registers `session_id` with `operations` and
        /// commits its serving attachment: its member was materialized.
        fn materialize(&self, session_id: &SessionId, operations: &[OperationId]) {
            self.register(session_id, operations);
            self.commit_attachment();
        }

        /// A serving attachment the scripted runtime commits.
        fn commit_attachment(&self) {
            self.attachments
                .0
                .send_modify(|generation| *generation += 1);
        }
    }

    struct ScriptedRestartRecoveryOwner {
        probe: Arc<RestartRecoveryProbe>,
        restore_results: std::sync::Mutex<std::collections::VecDeque<Result<(), String>>>,
        inventory_results: std::sync::Mutex<
            std::collections::VecDeque<Result<ClientContextRestartInventory, String>>,
        >,
        pass_results: std::sync::Mutex<
            std::collections::VecDeque<Result<Vec<ExperimentalClientContextRestartReport>, String>>,
        >,
        default_in_flight: bool,
        capture_release: Option<Arc<tokio::sync::Notify>>,
    }

    impl ScriptedRestartRecoveryOwner {
        fn new(
            restore_results: Vec<Result<(), String>>,
            inventory_results: Vec<Result<ClientContextRestartInventory, String>>,
            pass_results: Vec<Result<Vec<ExperimentalClientContextRestartReport>, String>>,
            default_in_flight: bool,
        ) -> (Arc<Self>, Arc<RestartRecoveryProbe>) {
            Self::new_with_optional_capture_gate(
                restore_results,
                inventory_results,
                pass_results,
                default_in_flight,
                None,
            )
        }

        fn new_with_optional_capture_gate(
            restore_results: Vec<Result<(), String>>,
            inventory_results: Vec<Result<ClientContextRestartInventory, String>>,
            pass_results: Vec<Result<Vec<ExperimentalClientContextRestartReport>, String>>,
            default_in_flight: bool,
            capture_release: Option<Arc<tokio::sync::Notify>>,
        ) -> (Arc<Self>, Arc<RestartRecoveryProbe>) {
            let probe = Arc::new(RestartRecoveryProbe::default());
            (
                Arc::new(Self {
                    probe: Arc::clone(&probe),
                    restore_results: std::sync::Mutex::new(restore_results.into()),
                    inventory_results: std::sync::Mutex::new(inventory_results.into()),
                    pass_results: std::sync::Mutex::new(pass_results.into()),
                    default_in_flight,
                    capture_release,
                }),
                probe,
            )
        }

        fn report_for(
            operation_id: &OperationId,
            disposition: ExperimentalClientContextRestartDisposition,
        ) -> ExperimentalClientContextRestartReport {
            ExperimentalClientContextRestartReport {
                operation_id: operation_id.clone(),
                disposition,
            }
        }

        fn inventory(
            session_id: &SessionId,
            operation_ids: &[OperationId],
        ) -> ClientContextRestartInventory {
            ClientContextRestartInventory {
                entries: operation_ids
                    .iter()
                    .cloned()
                    .map(|operation_id| ClientContextRestartInventoryEntry {
                        session_id: session_id.clone(),
                        operation_id,
                    })
                    .collect(),
                deferred: Vec::new(),
            }
        }

        /// A startup inventory that read nothing and deferred `session_id`:
        /// its member was not materialized at the capture.
        fn deferring(session_id: &SessionId) -> ClientContextRestartInventory {
            ClientContextRestartInventory {
                entries: Vec::new(),
                deferred: vec![session_id.clone()],
            }
        }
    }

    #[async_trait::async_trait]
    impl ClientContextRestartRecoveryOwner for ScriptedRestartRecoveryOwner {
        async fn force_mob_restore(&self) -> Result<(), String> {
            self.probe.record(RestartRecoveryInvocation::ForceRestore);
            self.restore_results
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop_front()
                .unwrap_or(Ok(()))
        }

        async fn capture_client_context_restart_inventory(
            &self,
        ) -> Result<ClientContextRestartInventory, String> {
            self.probe
                .record(RestartRecoveryInvocation::CaptureInventory);
            if let Some(release) = &self.capture_release {
                let released = release.notified();
                tokio::pin!(released);
                released.as_mut().enable();
                self.probe.capture_entered.notify_waiters();
                released.await;
            }
            self.inventory_results
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop_front()
                .unwrap_or_else(|| Ok(ClientContextRestartInventory::default()))
        }

        async fn capture_registered_client_context_session(
            &self,
            session_id: &SessionId,
        ) -> Result<Option<Vec<ClientContextRestartInventoryEntry>>, String> {
            self.probe.record(RestartRecoveryInvocation::CaptureSession);
            if self
                .probe
                .capture_failures
                .fetch_update(
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                    |failures| failures.checked_sub(1),
                )
                .is_ok()
            {
                return Err("scripted session read failure".to_string());
            }
            let operations = self
                .probe
                .registered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(session_id)
                .cloned();
            let Some(operations) = operations else {
                self.probe.found_unregistered.notify_waiters();
                return Ok(None);
            };
            Ok(Some(
                operations
                    .into_iter()
                    .map(|operation_id| ClientContextRestartInventoryEntry {
                        session_id: session_id.clone(),
                        operation_id,
                    })
                    .collect(),
            ))
        }

        async fn observe_client_context_restart_pass(
            &self,
            inventory: &ClientContextRestartInventory,
            _observation_bound: std::time::Duration,
        ) -> Result<Vec<ExperimentalClientContextRestartReport>, String> {
            self.probe.record(RestartRecoveryInvocation::ObservePass);
            self.probe
                .observed_inventories
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(inventory.clone());
            self.probe.observed.notify_waiters();
            self.pass_results
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop_front()
                .unwrap_or_else(|| {
                    if self.default_in_flight {
                        let operation_id = inventory
                            .entries
                            .first()
                            .map(|entry| entry.operation_id.clone())
                            .unwrap_or_default();
                        Ok(vec![Self::report_for(
                            &operation_id,
                            ExperimentalClientContextRestartDisposition::InFlight,
                        )])
                    } else {
                        Ok(Vec::new())
                    }
                })
        }

        fn session_attachments(&self) -> tokio::sync::watch::Receiver<u64> {
            if self
                .probe
                .runtime_gone
                .load(std::sync::atomic::Ordering::Acquire)
            {
                let (gone, closed) = tokio::sync::watch::channel(0);
                drop(gone);
                return closed;
            }
            self.probe.attachments.0.subscribe()
        }
    }

    fn immediate_restart_reconcile_timing() -> ClientContextRestartReconcileTiming {
        ClientContextRestartReconcileTiming {
            observation_bound: std::time::Duration::ZERO,
            in_flight_delay: std::time::Duration::ZERO,
            retry_delay: std::time::Duration::ZERO,
            retry_max_delay: std::time::Duration::ZERO,
        }
    }

    fn test_bridge_admission(
        session_id: SessionId,
        binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        identity: &str,
    ) -> LiveBridgeOperationAdmission {
        let canonical_context_revision = meerkat_core::Session::with_id(session_id.clone())
            .canonical_context_revision()
            .expect("test Session mints canonical context revision");
        test_bridge_admission_with_revision(
            session_id,
            binding,
            identity,
            canonical_context_revision,
        )
    }

    fn test_bridge_admission_with_revision(
        session_id: SessionId,
        binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        identity: &str,
        canonical_context_revision: meerkat_core::CanonicalContextRevision,
    ) -> LiveBridgeOperationAdmission {
        let provider = meerkat_core::LiveBridgeProviderCorrelation::new(
            "turn:opaque",
            "delegation:opaque",
            "call:opaque",
        )
        .expect("provider correlation");
        let correlation = meerkat_core::LiveBridgeOperationCorrelation::new(
            binding.channel_id().clone(),
            InteractionId::new(),
            provider,
        )
        .expect("bridge correlation");
        LiveBridgeOperationAdmission::__test_new(
            session_id,
            binding,
            ExactOperationIdentity::for_domain(OperationId::new(), correlation),
            identity,
            canonical_context_revision,
            meerkat_core::LiveBridgeRequestDigest::derive("request").expect("request digest"),
        )
    }

    fn test_runtime_binding(
        session_id: SessionId,
        channel: &str,
        generation: u64,
    ) -> meerkat_runtime::live_execution::LiveDelegationRuntimeBinding {
        meerkat_runtime::live_execution::LiveDelegationRuntimeBinding::__test_new(
            session_id,
            meerkat_core::LiveChannelId::new(channel),
            meerkat_runtime::identifiers::LogicalRuntimeId::new("live:test-runtime"),
            generation + 100,
            generation,
        )
    }

    #[test]
    fn client_context_restart_reconciler_does_not_arm_without_tokio_runtime() {
        std::thread::spawn(|| {
            let armed = std::sync::atomic::AtomicBool::new(false);
            let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
            let (owner, probe) = ScriptedRestartRecoveryOwner::new(vec![], vec![], vec![], false);

            assert!(
                try_arm_client_context_restart_reconciler(
                    &armed,
                    owner,
                    Arc::clone(&inventory_ready),
                    immediate_restart_reconcile_timing(),
                )
                .is_none(),
                "sync composition must not panic or claim an arm without a Tokio runtime"
            );
            assert!(!armed.load(std::sync::atomic::Ordering::Acquire));
            assert!(!inventory_ready.is_ready());
            assert!(
                probe
                    .invocations
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_empty()
            );
        })
        .join()
        .expect("no-runtime arm probe thread exits cleanly");
    }

    #[tokio::test]
    async fn client_context_restart_reconciler_single_arm_reobserves_until_terminal() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let session_id = SessionId::new();
        let old_operation = OperationId::new();
        let broken_operation = OperationId::new();
        let fixed_inventory = ScriptedRestartRecoveryOwner::inventory(
            &session_id,
            &[old_operation.clone(), broken_operation.clone()],
        );
        let in_flight_inventory = ScriptedRestartRecoveryOwner::inventory(
            &session_id,
            std::slice::from_ref(&old_operation),
        );
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(
            vec![Err("restore temporarily unavailable".to_string()), Ok(())],
            vec![Ok(fixed_inventory.clone())],
            vec![
                Err("scan temporarily unavailable".to_string()),
                Ok(vec![
                    ScriptedRestartRecoveryOwner::report_for(
                        &old_operation,
                        ExperimentalClientContextRestartDisposition::InFlight,
                    ),
                    ScriptedRestartRecoveryOwner::report_for(
                        &broken_operation,
                        ExperimentalClientContextRestartDisposition::Broken {
                            reason: "permanent old-operation debt".to_string(),
                        },
                    ),
                ]),
                Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                    &old_operation,
                    ExperimentalClientContextRestartDisposition::Reconciled { completed: true },
                )]),
            ],
            false,
        );
        let first = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            Arc::clone(&inventory_ready),
            immediate_restart_reconcile_timing(),
        )
        .expect("first coordinator composition arms restart recovery");
        assert!(
            try_arm_client_context_restart_reconciler(
                &armed,
                Arc::clone(&owner),
                Arc::clone(&inventory_ready),
                immediate_restart_reconcile_timing(),
            )
            .is_none(),
            "the same coordinator cannot arm a duplicate restart driver"
        );
        first.await.expect("restart reconciliation task completes");
        assert!(
            try_arm_client_context_restart_reconciler(
                &armed,
                owner,
                Arc::clone(&inventory_ready),
                immediate_restart_reconcile_timing(),
            )
            .is_none(),
            "a completed startup reconciler remains one-shot for its coordinator lifetime"
        );
        assert_eq!(
            *probe
                .invocations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
            ],
            "the restart driver command alphabet is restore plus read-only observation only; no work-start, resubmit, or provider-release callback exists"
        );
        assert!(inventory_ready.is_ready());
        let new_active_operation = OperationId::new();
        let observed_inventories = probe
            .observed_inventories
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            observed_inventories.as_slice(),
            &[
                fixed_inventory.clone(),
                fixed_inventory.clone(),
                in_flight_inventory,
            ]
        );
        assert!(fixed_inventory.contains(&session_id, &old_operation));
        assert!(
            !fixed_inventory.contains(&session_id, &new_active_operation),
            "an operation admitted after readiness is outside every repeated recovery pass and cannot have its active channel abandoned"
        );
    }

    #[tokio::test]
    async fn client_context_restart_inventory_capture_precedes_live_prepare_readiness() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let capture_release = Arc::new(tokio::sync::Notify::new());
        let inventory = ScriptedRestartRecoveryOwner::inventory(
            &SessionId::new(),
            std::slice::from_ref(&OperationId::new()),
        );
        let (owner, probe) = ScriptedRestartRecoveryOwner::new_with_optional_capture_gate(
            vec![Ok(())],
            vec![Ok(inventory)],
            vec![Ok(Vec::new())],
            false,
            Some(Arc::clone(&capture_release)),
        );
        let capture_entered = probe.capture_entered.notified();
        tokio::pin!(capture_entered);
        capture_entered.as_mut().enable();
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            Arc::clone(&inventory_ready),
            immediate_restart_reconcile_timing(),
        )
        .expect("arm inventory-readiness ordering probe");
        capture_entered.await;
        assert!(!inventory_ready.is_ready());

        let prepare_wait = tokio::spawn({
            let inventory_ready = Arc::clone(&inventory_ready);
            async move { inventory_ready.wait().await }
        });
        tokio::task::yield_now().await;
        assert!(
            !prepare_wait.is_finished(),
            "bound-channel preparation remains gated while startup inventory capture is pending"
        );

        capture_release.notify_one();
        prepare_wait
            .await
            .expect("prepare readiness releases after inventory capture");
        task.await
            .expect("inventory-ordering restart reconciler completes");
        assert!(inventory_ready.is_ready());
        assert_eq!(
            *probe
                .invocations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::ObservePass,
            ]
        );
    }

    #[tokio::test]
    async fn client_context_restart_broken_debt_is_terminal_for_startup_driver() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let operation_id = OperationId::new();
        let inventory = ScriptedRestartRecoveryOwner::inventory(
            &SessionId::new(),
            std::slice::from_ref(&operation_id),
        );
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(
            vec![Ok(())],
            vec![Ok(inventory)],
            vec![Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                &operation_id,
                ExperimentalClientContextRestartDisposition::Broken {
                    reason: "unsanitized mechanical detail stays out of the warning".to_string(),
                },
            )])],
            true,
        );
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            inventory_ready,
            immediate_restart_reconcile_timing(),
        )
        .expect("arm permanent-debt restart probe");
        task.await
            .expect("permanent broken debt ends the startup driver");
        assert_eq!(
            *probe
                .invocations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::ObservePass,
            ],
            "permanent Broken debt is observable but is not retried as a transient scan failure"
        );
    }

    #[tokio::test]
    async fn client_context_restart_reconciler_drops_with_coordinator_owner() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let inventory = ScriptedRestartRecoveryOwner::inventory(
            &SessionId::new(),
            std::slice::from_ref(&OperationId::new()),
        );
        let (owner, probe) =
            ScriptedRestartRecoveryOwner::new(vec![Ok(())], vec![Ok(inventory)], vec![], true);
        let observed = probe.observed.notified();
        tokio::pin!(observed);
        observed.as_mut().enable();
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            inventory_ready,
            ClientContextRestartReconcileTiming {
                observation_bound: std::time::Duration::ZERO,
                in_flight_delay: std::time::Duration::from_millis(1),
                retry_delay: std::time::Duration::ZERO,
                retry_max_delay: std::time::Duration::ZERO,
            },
        )
        .expect("arm drop-sensitive restart reconciliation");
        observed.await;
        drop(owner);
        tokio::time::timeout(std::time::Duration::from_millis(100), task)
            .await
            .expect("weakly-owned restart driver exits after coordinator drop")
            .expect("restart driver exits cleanly");
        assert_eq!(Arc::strong_count(&probe), 1);
    }

    /// A member session MeerkatMachine holds no registration for is deferred
    /// at the startup capture. The inventory is ready while its member is
    /// dormant, and the session is read once, after the serving attachment
    /// that materializes the member; while the member stays dormant nothing
    /// reads it and no pass runs.
    #[tokio::test]
    async fn client_context_restart_captures_a_deferred_session_once_its_member_is_materialized() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let session_id = SessionId::new();
        let operation_id = OperationId::new();
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(
            vec![Ok(())],
            vec![Ok(ScriptedRestartRecoveryOwner::deferring(&session_id))],
            vec![Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                &operation_id,
                ExperimentalClientContextRestartDisposition::Reconciled { completed: true },
            )])],
            false,
        );
        let found_unregistered = probe.found_unregistered.notified();
        tokio::pin!(found_unregistered);
        found_unregistered.as_mut().enable();
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            Arc::clone(&inventory_ready),
            immediate_restart_reconcile_timing(),
        )
        .expect("arm restart reconciliation");
        found_unregistered.await;
        assert!(
            inventory_ready.is_ready(),
            "the inventory is ready while the member is dormant"
        );
        assert!(
            !task.is_finished(),
            "reconciliation still owes the dormant member's operations"
        );

        probe.materialize(&session_id, std::slice::from_ref(&operation_id));
        task.await.expect("restart reconciliation completes");
        assert_eq!(
            probe.invocations(),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::ObservePass,
            ],
            "the deferred session is captured after its member's attachment, and no pass ran while it was dormant"
        );
        assert_eq!(
            probe.observed_inventories(),
            vec![ScriptedRestartRecoveryOwner::inventory(
                &session_id,
                std::slice::from_ref(&operation_id),
            )],
            "its operation is observed once"
        );
        assert_eq!(
            inventory_ready
                .capture_deferred(owner.as_ref(), &session_id)
                .await,
            Ok(ClientContextRestartDeferredCapture::NotDeferred),
            "a captured session is never captured again"
        );
    }

    /// A captured operation whose source member is dormant again is observed
    /// again only after a serving attachment: nothing polls a dormant source.
    #[tokio::test]
    async fn client_context_restart_observes_a_dormant_source_again_only_after_an_attachment() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let session_id = SessionId::new();
        let operation_id = OperationId::new();
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(
            vec![Ok(())],
            vec![Ok(ScriptedRestartRecoveryOwner::inventory(
                &session_id,
                std::slice::from_ref(&operation_id),
            ))],
            vec![
                Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                    &operation_id,
                    ExperimentalClientContextRestartDisposition::SourceUnmaterialized,
                )]),
                Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                    &operation_id,
                    ExperimentalClientContextRestartDisposition::Reconciled { completed: true },
                )]),
            ],
            false,
        );
        let observed = probe.observed.notified();
        tokio::pin!(observed);
        observed.as_mut().enable();
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            inventory_ready,
            immediate_restart_reconcile_timing(),
        )
        .expect("arm restart reconciliation");
        observed.await;
        tokio::task::yield_now().await;
        assert_eq!(
            probe.invocations(),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::ObservePass,
            ],
            "a dormant source waits for a member's attachment, with no further pass"
        );
        assert!(!task.is_finished());

        probe.commit_attachment();
        task.await.expect("restart reconciliation completes");
        assert_eq!(
            probe.invocations(),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
            ]
        );
    }

    /// A deferred session is captured at most once, by whichever capture
    /// finds it registered first: the reconciler or a live channel's
    /// preparation. A capture while it is unregistered reads nothing and
    /// keeps it deferred.
    #[tokio::test]
    async fn a_deferred_session_is_captured_once_by_whichever_capture_comes_first() {
        let session_id = SessionId::new();
        let operation_id = OperationId::new();
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(vec![], vec![], vec![], false);
        let ledger = ClientContextRestartInventoryReady::default();
        ledger
            .publish_startup_inventory(vec![session_id.clone()])
            .await;
        assert!(ledger.is_ready());
        assert_eq!(
            ledger.capture_deferred(owner.as_ref(), &session_id).await,
            Ok(ClientContextRestartDeferredCapture::Unregistered)
        );
        assert_eq!(
            ledger.deferred_sessions().await,
            vec![session_id.clone()],
            "an unregistered session stays deferred"
        );

        probe.materialize(&session_id, std::slice::from_ref(&operation_id));
        let (first, second) = tokio::join!(
            ledger.capture_deferred(owner.as_ref(), &session_id),
            ledger.capture_deferred(owner.as_ref(), &session_id),
        );
        assert!(
            matches!(
                (&first, &second),
                (
                    Ok(ClientContextRestartDeferredCapture::Captured { operations: 1 }),
                    Ok(ClientContextRestartDeferredCapture::NotDeferred)
                ) | (
                    Ok(ClientContextRestartDeferredCapture::NotDeferred),
                    Ok(ClientContextRestartDeferredCapture::Captured { operations: 1 })
                )
            ),
            "exactly one capture reads the session: {first:?} {second:?}"
        );
        assert_eq!(
            ledger.take_captured().await,
            ScriptedRestartRecoveryOwner::inventory(
                &session_id,
                std::slice::from_ref(&operation_id)
            )
            .entries
        );
        assert!(
            ledger.take_captured().await.is_empty(),
            "captured operations are taken once"
        );
        assert!(!ledger.has_deferred_sessions().await);
        assert_eq!(
            probe
                .invocations()
                .into_iter()
                .filter(|invocation| *invocation == RestartRecoveryInvocation::CaptureSession)
                .count(),
            2,
            "the capture that came second found the session captured and read nothing"
        );
    }

    /// Without MeerkatMachine nothing is materialized again in this process:
    /// a reconciler waiting for a dormant member ends, and the member's
    /// durable operations are left for the next start.
    #[tokio::test]
    async fn client_context_restart_ends_when_the_runtime_is_gone() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let session_id = SessionId::new();
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(
            vec![Ok(())],
            vec![Ok(ScriptedRestartRecoveryOwner::deferring(&session_id))],
            vec![],
            false,
        );
        probe
            .runtime_gone
            .store(true, std::sync::atomic::Ordering::Release);
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            Arc::clone(&inventory_ready),
            immediate_restart_reconcile_timing(),
        )
        .expect("arm restart reconciliation");
        task.await.expect("restart reconciliation completes");
        assert_eq!(
            probe.invocations(),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::CaptureSession,
            ]
        );
        assert!(
            inventory_ready.has_deferred_sessions().await,
            "the dormant member's session stays deferred, never read"
        );
    }

    /// A registered deferred session whose read fails is read again after
    /// the capture backoff, not at the next attachment; it is captured once.
    #[tokio::test]
    async fn client_context_restart_retries_a_failed_deferred_capture_after_its_backoff() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let session_id = SessionId::new();
        let operation_id = OperationId::new();
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(
            vec![Ok(())],
            vec![Ok(ScriptedRestartRecoveryOwner::deferring(&session_id))],
            vec![Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                &operation_id,
                ExperimentalClientContextRestartDisposition::Reconciled { completed: true },
            )])],
            false,
        );
        probe.materialize(&session_id, std::slice::from_ref(&operation_id));
        probe
            .capture_failures
            .store(1, std::sync::atomic::Ordering::Release);
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            Arc::clone(&inventory_ready),
            immediate_restart_reconcile_timing(),
        )
        .expect("arm restart reconciliation");
        task.await.expect("restart reconciliation completes");
        assert_eq!(
            probe.invocations(),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::ObservePass,
            ]
        );
        assert_eq!(
            probe.observed_inventories(),
            vec![ScriptedRestartRecoveryOwner::inventory(
                &session_id,
                std::slice::from_ref(&operation_id),
            )]
        );
        assert!(!inventory_ready.has_deferred_sessions().await);
    }

    /// A live channel's preparation that captures a deferred session wakes the
    /// waiting reconciler, which observes the captured operation without an
    /// attachment: the session is registered but no attachment is committed.
    #[tokio::test]
    async fn a_capture_by_a_channel_preparation_wakes_the_waiting_reconciler() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let session_id = SessionId::new();
        let operation_id = OperationId::new();
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(
            vec![Ok(())],
            vec![Ok(ScriptedRestartRecoveryOwner::deferring(&session_id))],
            vec![Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                &operation_id,
                ExperimentalClientContextRestartDisposition::Reconciled { completed: true },
            )])],
            false,
        );
        let found_unregistered = probe.found_unregistered.notified();
        tokio::pin!(found_unregistered);
        found_unregistered.as_mut().enable();
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            Arc::clone(&inventory_ready),
            immediate_restart_reconcile_timing(),
        )
        .expect("arm restart reconciliation");
        found_unregistered.await;

        probe.register(&session_id, std::slice::from_ref(&operation_id));
        assert_eq!(
            inventory_ready
                .capture_deferred_before_channel(owner.as_ref(), &session_id)
                .await,
            Ok(ClientContextRestartDeferredCapture::Captured { operations: 1 }),
            "the preparation captures the session"
        );
        task.await.expect("restart reconciliation completes");
        assert_eq!(
            probe.invocations(),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::ObservePass,
            ],
            "the reconciler observed the operation the preparation captured, and read nothing again"
        );
        assert_eq!(
            probe.observed_inventories(),
            vec![ScriptedRestartRecoveryOwner::inventory(
                &session_id,
                std::slice::from_ref(&operation_id),
            )]
        );
    }

    /// While an operation is in flight it is observed on every interval, but
    /// the deferred sessions are checked again only after a serving
    /// attachment: a dormant member costs nothing per interval.
    #[tokio::test]
    async fn client_context_restart_checks_deferred_sessions_only_after_an_attachment() {
        let armed = std::sync::atomic::AtomicBool::new(false);
        let inventory_ready = Arc::new(ClientContextRestartInventoryReady::default());
        let live_session = SessionId::new();
        let live_operation = OperationId::new();
        let dormant_session = SessionId::new();
        let dormant_operation = OperationId::new();
        let in_flight = || -> Result<Vec<ExperimentalClientContextRestartReport>, String> {
            Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                &live_operation,
                ExperimentalClientContextRestartDisposition::InFlight,
            )])
        };
        let (owner, probe) = ScriptedRestartRecoveryOwner::new(
            vec![Ok(())],
            vec![Ok(ClientContextRestartInventory {
                deferred: vec![dormant_session.clone()],
                ..ScriptedRestartRecoveryOwner::inventory(
                    &live_session,
                    std::slice::from_ref(&live_operation),
                )
            })],
            vec![
                in_flight(),
                in_flight(),
                in_flight(),
                Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                    &live_operation,
                    ExperimentalClientContextRestartDisposition::Reconciled { completed: true },
                )]),
                Ok(vec![ScriptedRestartRecoveryOwner::report_for(
                    &dormant_operation,
                    ExperimentalClientContextRestartDisposition::Reconciled { completed: true },
                )]),
            ],
            false,
        );
        let task = try_arm_client_context_restart_reconciler(
            &armed,
            Arc::clone(&owner),
            Arc::clone(&inventory_ready),
            immediate_restart_reconcile_timing(),
        )
        .expect("arm restart reconciliation");
        // Every pass notifies; the fourth settles the live operation, and
        // nothing runs after it until an attachment.
        loop {
            let observed = probe.observed.notified();
            tokio::pin!(observed);
            observed.as_mut().enable();
            let passes = probe
                .invocations()
                .into_iter()
                .filter(|invocation| *invocation == RestartRecoveryInvocation::ObservePass)
                .count();
            if passes == 4 {
                break;
            }
            observed.await;
        }
        assert_eq!(
            probe.invocations(),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
            ],
            "the dormant member's session is checked once, not on every in-flight interval"
        );

        probe.materialize(&dormant_session, std::slice::from_ref(&dormant_operation));
        task.await.expect("restart reconciliation completes");
        assert_eq!(
            probe.invocations(),
            vec![
                RestartRecoveryInvocation::ForceRestore,
                RestartRecoveryInvocation::CaptureInventory,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::ObservePass,
                RestartRecoveryInvocation::CaptureSession,
                RestartRecoveryInvocation::ObservePass,
            ],
            "the attachment has the deferred session checked and its operation observed"
        );
    }

    /// A failure of a retried restart step warns on the first failure of a
    /// streak and then ever more rarely, at the failure count's powers of
    /// two; the rest are debug records.
    #[test]
    fn restart_step_warnings_fall_off_by_failure_count() {
        let mut warning = RetryWarning::default();
        let warned = (1..=20_u64)
            .filter(|_| warning.failed())
            .collect::<Vec<_>>();
        assert_eq!(warned, vec![1, 2, 4, 8, 16]);
        warning.reset();
        assert!(warning.failed(), "a new failure streak warns at once");
    }

    /// A live channel's wait for the startup inventory is bounded: it is
    /// refused typed past the bound and passes once the inventory is ready.
    #[tokio::test(start_paused = true)]
    async fn a_bounded_inventory_wait_is_refused_typed_until_the_inventory_is_ready() {
        let ready = ClientContextRestartInventoryReady::default();
        let bound = std::time::Duration::from_secs(30);
        assert_eq!(
            ready.wait_bounded(bound).await,
            Err(ClientContextRestartPrepareRefusal::InventoryPending { waited: bound })
        );
        ready.publish_startup_inventory(Vec::new()).await;
        assert_eq!(ready.wait_bounded(bound).await, Ok(()));
    }

    #[test]
    fn barge_in_user_start_preserves_frozen_assistant_interaction() {
        use meerkat_runtime::meerkat_machine::dsl::{
            AgentRuntimeId, FenceToken, Generation, MeerkatMachineAuthority, MeerkatMachineInput,
            MeerkatMachineMutator, MeerkatMachineState,
        };

        let channel_id = "live:barge-in".to_string();
        let runtime_id = AgentRuntimeId("runtime:barge-in".to_string());
        let fence_token = FenceToken(41);
        let generation = Generation(7);
        let first_interaction = InteractionId::new().to_string();
        let second_interaction = InteractionId::new().to_string();
        let first_user_turn = "provider:user:1".to_string();
        let first_assistant_turn = "provider:assistant:1".to_string();
        let second_user_turn = "provider:user:2".to_string();
        let fixture_session = "session:barge-in-authority-fixture".to_string();
        // Live channel bindings must name the registered session
        // (`live_channel_state_requires_registered_session`), so the recovered
        // fixture registers the same session its channel is bound to.
        let mut state = MeerkatMachineState {
            lifecycle_phase: meerkat_runtime::meerkat_machine::dsl::MeerkatPhase::Idle,
            session_id: Some(meerkat_runtime::meerkat_machine::dsl::SessionId(
                fixture_session.clone(),
            )),
            ..Default::default()
        };
        state
            .live_execution_runtime_id_by_channel
            .insert(channel_id.clone(), runtime_id.clone());
        state
            .live_execution_fence_by_channel
            .insert(channel_id.clone(), fence_token);
        state
            .live_execution_generation_by_channel
            .insert(channel_id.clone(), generation);
        state
            .live_channel_session_by_channel
            .insert(channel_id.clone(), fixture_session);
        let mut authority = MeerkatMachineAuthority::recover_from_state(state)
            .expect("recover exact generated barge-in fixture");

        for input in [
            MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                channel_id: channel_id.clone(),
                runtime_id: runtime_id.clone(),
                fence_token,
                generation,
                interaction_id: first_interaction.clone(),
                provider_turn_ref: first_user_turn.clone(),
            },
            MeerkatMachineInput::CompleteLiveInteraction {
                channel_id: channel_id.clone(),
                runtime_id: runtime_id.clone(),
                fence_token,
                generation,
                provider_turn_ref: first_user_turn,
            },
            MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
                channel_id: channel_id.clone(),
                runtime_id: runtime_id.clone(),
                fence_token,
                generation,
                assistant_turn_ref: first_assistant_turn.clone(),
                candidate_interaction_id: "unused-assistant-candidate".to_string(),
            },
            // This is the full-duplex ordering under review: the next user
            // turn starts before assistant turn 1 reaches playback terminal.
            MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                channel_id: channel_id.clone(),
                runtime_id,
                fence_token,
                generation,
                interaction_id: second_interaction.clone(),
                provider_turn_ref: second_user_turn.clone(),
            },
        ] {
            MeerkatMachineMutator::apply(&mut authority, input)
                .expect("generated custody accepts the exact barge-in ordering");
        }

        let state = authority.state();
        assert_eq!(
            state
                .live_assistant_interaction_by_turn
                .get(&first_assistant_turn),
            Some(&first_interaction),
            "barge-in cannot retarget the interrupted assistant output"
        );
        assert_eq!(
            state.live_active_interaction_by_channel.get(&channel_id),
            Some(&second_interaction),
            "the new user turn owns foreground input custody"
        );
        assert_eq!(
            state.live_provider_turn_by_channel.get(&channel_id),
            Some(&second_user_turn),
            "user-input custody advances independently of assistant output"
        );
    }

    #[test]
    fn responses_executor_task_preserves_request_and_appends_visible_report_instruction() {
        let task = responses_executor_task("check the garden irrigation");

        assert!(task.starts_with("check the garden irrigation\n\n"));
        assert!(task.contains("MEERKAT_BOUNDED_DELEGATION_REPORT_V1"));
        assert!(task.contains("loose best-effort completion report"));
        assert!(task.contains("not a structured schema or success guarantee"));
    }

    #[test]
    fn responses_executor_outcome_receipt_preserves_terminal_and_best_effort_text() {
        let operation_id = OperationId::new();
        let completed = responses_executor_outcome_receipt(
            &operation_id,
            DurableExecutorTerminalKind::Completed,
            Some("watered the north beds"),
        );
        assert!(completed.contains("MEERKAT_LIVE_EXECUTOR_OUTCOME_V1"));
        assert!(completed.contains(&operation_id.to_string()));
        assert!(completed.contains("watered the north beds"));

        let failed = responses_executor_outcome_receipt(
            &operation_id,
            DurableExecutorTerminalKind::Failed,
            Some("must not be projected as a successful result"),
        );
        assert!(failed.contains("failed"));
        assert!(!failed.contains("must not be projected"));
    }

    #[test]
    fn bounded_result_is_retained_only_for_retired_non_late_completion() {
        let completed = || Some("bounded executor result".to_string());
        assert_eq!(
            retain_terminal_result(
                true,
                LiveDelegationWorkerTerminalKind::Completed,
                false,
                completed(),
            )
            .as_deref(),
            Some("bounded executor result")
        );
        assert!(
            retain_terminal_result(
                true,
                LiveDelegationWorkerTerminalKind::Completed,
                true,
                completed(),
            )
            .is_none()
        );
        assert!(
            retain_terminal_result(
                true,
                LiveDelegationWorkerTerminalKind::Failed,
                false,
                completed(),
            )
            .is_none()
        );
        assert!(
            retain_terminal_result(
                false,
                LiveDelegationWorkerTerminalKind::Completed,
                false,
                completed(),
            )
            .is_none()
        );
        assert!(
            retain_terminal_result(
                true,
                LiveDelegationWorkerTerminalKind::Completed,
                false,
                Some("   ".to_string()),
            )
            .is_none()
        );
    }

    /// Only a completed worker turn without answer text is ruled on, and by
    /// its work item alone: closed as completed, the delegation stays
    /// completed and a host sentence stands in for the answer; otherwise it
    /// ends failed. A completed turn that carries an answer and every other
    /// terminal, a blocked hand-back among them, keep their class whatever
    /// their text and whatever the item.
    #[test]
    fn worker_terminal_without_answer_follows_its_work_item() {
        use LiveDelegationWorkerTerminalKind as Kind;
        use WorkerTurnWithoutAnswer::{EndsFailed, HostSentenceStandsIn};
        for (terminal, text, item_completed, expected) in [
            (Kind::Completed, Some(""), false, Some(EndsFailed)),
            (Kind::Completed, Some(" \n"), false, Some(EndsFailed)),
            (Kind::Completed, None, false, Some(EndsFailed)),
            (Kind::Completed, Some(""), true, Some(HostSentenceStandsIn)),
            (
                Kind::Completed,
                Some(" \n"),
                true,
                Some(HostSentenceStandsIn),
            ),
            (Kind::Completed, None, true, Some(HostSentenceStandsIn)),
            (Kind::Completed, Some("the answer"), false, None),
            (Kind::Completed, Some("the answer"), true, None),
            (Kind::Blocked, Some(""), false, None),
            (Kind::Cancelled, Some(""), false, None),
            (Kind::Failed, None, false, None),
            (Kind::Failed, None, true, None),
        ] {
            assert_eq!(
                worker_turn_without_answer(terminal, text, item_completed),
                expected,
                "{terminal:?} with {text:?}, item completed: {item_completed}"
            );
        }
    }

    #[tokio::test]
    async fn exact_bounded_result_and_delegation_ref_share_one_acknowledged_projection() {
        #[derive(Debug, Clone, PartialEq, Eq)]
        struct TestDeliveryAuthority(&'static str);

        #[derive(Debug, PartialEq, Eq)]
        struct TestAcknowledgement {
            authority: TestDeliveryAuthority,
            delegation_ref: String,
            result_digest: String,
        }

        let authority = TestDeliveryAuthority("delivery:exact-bounded-result");
        let retained_delegation = LiveSidebandDelegationRef::__from_provider_observation(
            "adapter:client-context".to_string(),
            "delegation:exact-retained-ref".to_string(),
        )
        .expect("provider delegation fixture");
        let bounded_executor_result = retain_terminal_result(
            true,
            LiveDelegationWorkerTerminalKind::Completed,
            false,
            Some("line one from executor\nline two remains byte-exact  ".to_string()),
        )
        .expect("retired exact bounded completion is projection-eligible");

        let (acknowledgement, projection_evidence) = ExactDelegationResultProjection::new(
            authority.clone(),
            retained_delegation.clone(),
            bounded_executor_result.clone(),
        )
        .dispatch(
            |received_authority, received_delegation, received_result| async move {
                assert_eq!(received_authority, authority);
                assert_eq!(received_delegation, retained_delegation);
                assert_eq!(received_result, bounded_executor_result);
                TestAcknowledgement {
                    authority: received_authority,
                    delegation_ref: received_delegation.adapter_key().to_string(),
                    result_digest: format!(
                        "sha256:{:x}",
                        Sha256::digest(received_result.as_bytes())
                    ),
                }
            },
        )
        .await;

        assert_eq!(
            acknowledgement.authority,
            TestDeliveryAuthority("delivery:exact-bounded-result"),
            "the acknowledgement resolves the same delivery authority consumed by the projection"
        );
        assert_eq!(
            acknowledgement.delegation_ref, "adapter:client-context",
            "the acknowledgement is correlated to the exact retained delegation ref"
        );
        assert_eq!(
            acknowledgement.result_digest,
            format!(
                "sha256:{:x}",
                Sha256::digest(b"line one from executor\nline two remains byte-exact  ")
            ),
            "the acknowledged projection carries a safe digest of the exact bounded final text"
        );
        assert_eq!(
            projection_evidence.result_digest, acknowledgement.result_digest,
            "the provider dispatch evidence is derived from the same exact bounded final"
        );
        assert_eq!(
            projection_evidence.delegation_ref_digest,
            format!("sha256:{:x}", Sha256::digest(b"adapter:client-context")),
            "the provider dispatch evidence is derived from the same retained delegation ref"
        );
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    struct ExactProjectionTestAgent {
        session: meerkat_core::Session,
        identity: meerkat_core::SessionLlmIdentity,
        transient: meerkat_core::TransientTurnContextStateHandle,
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[async_trait::async_trait]
    impl meerkat_session::SessionAgent for ExactProjectionTestAgent {
        async fn run_with_events(
            &mut self,
            _prompt: meerkat_core::ContentInput,
            _event_tx: tokio::sync::mpsc::Sender<meerkat_core::AgentEvent>,
        ) -> Result<meerkat_core::RunResult, meerkat_core::AgentError> {
            Ok(meerkat_core::RunResult {
                reasoning_effort: None,
                text: "unused".to_string(),
                session_id: self.session.id().clone(),
                usage: meerkat_core::Usage::default(),
                turns: 0,
                tool_calls: 0,
                terminal_cause_kind: None,
                structured_output: None,
                extraction_error: None,
                schema_warnings: None,
                skill_diagnostics: None,
                run_usage: None,
                request_usage: Vec::new(),
            })
        }

        fn set_skill_references(&mut self, _refs: Option<Vec<meerkat_core::skills::SkillKey>>) {}

        fn set_turn_tool_overlay(
            &mut self,
            _overlay: Option<meerkat_core::service::TurnToolOverlay>,
        ) -> Result<(), meerkat_core::AgentError> {
            Ok(())
        }

        fn hot_swap_llm_identity(
            &mut self,
            _client: Arc<dyn meerkat_core::AgentLlmClient>,
            identity: meerkat_core::SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), meerkat_core::AgentError> {
            self.identity = identity;
            Ok(())
        }

        fn cancel(&mut self) {}

        fn session_id(&self) -> SessionId {
            self.session.id().clone()
        }

        fn snapshot(&self) -> meerkat_session::ephemeral::SessionSnapshot {
            meerkat_session::ephemeral::SessionSnapshot {
                created_at: std::time::SystemTime::now(),
                updated_at: std::time::SystemTime::now(),
                message_count: self.session.messages().len(),
                total_tokens: 0,
                usage: meerkat_core::Usage::default(),
                last_assistant_text: None,
            }
        }

        fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::AgentError> {
            Ok(self.session.clone())
        }

        fn session_transcript_authority(
            &self,
        ) -> Result<
            meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot,
            meerkat_core::AgentError,
        > {
            meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot::from_session(
                &self.session,
            )
        }

        fn observed_session_tail(
            &self,
        ) -> meerkat_core::pending_continuation::ObservedSessionTailKind {
            meerkat_core::pending_continuation::observe_session_tail(self.session.messages())
        }

        fn durable_llm_identity(&self) -> Option<meerkat_core::SessionLlmIdentity> {
            Some(self.identity.clone())
        }

        fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
            self.transient.clone()
        }

        fn append_realtime_transcript_event(
            &mut self,
            event: meerkat_core::RealtimeTranscriptEvent,
        ) -> Result<meerkat_core::RealtimeTranscriptApplyOutcome, meerkat_core::AgentError>
        {
            Ok(self.session.append_realtime_transcript_event(event))
        }

        fn append_realtime_transcript_event_for_channel(
            &mut self,
            event: meerkat_core::RealtimeTranscriptEvent,
            channel_id: meerkat_core::LiveChannelId,
        ) -> Result<meerkat_core::RealtimeTranscriptApplyOutcome, meerkat_core::AgentError>
        {
            Ok(self
                .session
                .append_realtime_transcript_event_for_channel(event, channel_id))
        }
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    struct ExactProjectionTestAgentBuilder(SessionId);

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[async_trait::async_trait]
    impl meerkat_session::SessionAgentBuilder for ExactProjectionTestAgentBuilder {
        type Agent = ExactProjectionTestAgent;

        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn build_agent(
            &self,
            req: &meerkat_core::service::CreateSessionRequest,
            _event_tx: tokio::sync::mpsc::Sender<meerkat_core::AgentEvent>,
        ) -> Result<Self::Agent, meerkat_core::service::SessionError> {
            Ok(ExactProjectionTestAgent {
                session: meerkat_core::Session::with_id(self.0.clone()),
                identity: meerkat_core::SessionLlmIdentity {
                    model: req.model.clone(),
                    provider: meerkat_core::Provider::OpenAI,
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: None,
                },
                transient: meerkat_core::TransientTurnContextStateHandle::new(),
            })
        }
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    struct ExactProjectionControlCapture {
        authority: LiveDelegationResultDeliveryAuthority,
        delegation_matches_authority: bool,
        delegation_ref_digest: String,
        result_digest: String,
        result_text: String,
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[derive(Default)]
    struct ExactProjectionControl {
        capture: Mutex<Option<ExactProjectionControlCapture>>,
        narrations: Mutex<Vec<(LiveDelegationNarrationKind, String)>>,
        /// Every released result as (delegation adapter key, text), in order.
        releases: Mutex<Vec<(String, String)>>,
        /// The members each release reported as still owing an answer, in
        /// release order.
        awaiting_peer_replies: Mutex<Vec<Vec<String>>>,
        /// Narrations and result releases in the order the provider saw them.
        events: Mutex<Vec<ExactProjectionControlEvent>>,
        /// Announcements released inside their result's own event, as
        /// (delegation adapter key, announcement text), in release order.
        announced_releases: Mutex<Vec<(String, String)>>,
        /// Narration kinds dispatched as their own provider event (never an
        /// announcement carried by a result release).
        separate_narration_kinds: Mutex<Vec<LiveDelegationNarrationKind>>,
        /// Finished notices, as the delegation adapter key each named, in
        /// dispatch order.
        finished_notes: Mutex<Vec<String>>,
        /// The provider transport has been retired: every release and
        /// narration reports `ActiveBindingUnavailable`, as the real control
        /// plane does between the physical close and the machine's close.
        binding_unavailable: std::sync::atomic::AtomicBool,
        /// Every result release resolves as interrupted by close, as the
        /// owner's close settlement resolves a result the provider never took
        /// (for example one the broker held behind an unanswered utterance).
        interrupt_results_by_close: std::sync::atomic::AtomicBool,
        /// Canonical commit outcomes of continuations by id; an unscripted
        /// continuation never committed.
        continuation_commits: Mutex<
            std::collections::HashMap<
                String,
                meerkat::experimental_gpt_live::ExperimentalGptLiveContinuationCommit,
            >,
        >,
        /// What `next_observation` returns, in order. An empty script is a
        /// stream that has ended.
        scripted_observations: Mutex<std::collections::VecDeque<ScriptedObservation>>,
    }

    /// One step of a scripted provider observation stream.
    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    enum ScriptedObservation {
        /// The control consumer receives this observation.
        Observation(ExperimentalGptLiveControlObservation),
        /// The stream ends once this signal fires.
        EndAfter(oneshot::Receiver<()>),
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    impl ExactProjectionControl {
        async fn script_observations(&self, steps: impl IntoIterator<Item = ScriptedObservation>) {
            self.scripted_observations.lock().await.extend(steps);
        }
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum ExactProjectionControlEvent {
        Narration(LiveDelegationNarrationKind, String),
        Release(String),
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    struct ExactProjectionSideband;

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[async_trait::async_trait]
    impl meerkat_live::ProviderWebrtcSidebandSession for ExactProjectionSideband {
        async fn send_command(
            &self,
            _command: meerkat_live::LiveSidebandCommand,
        ) -> Result<
            meerkat_live::LiveSidebandCommandDelivery,
            meerkat_live::ProviderWebrtcBrokerError,
        > {
            Err(meerkat_live::ProviderWebrtcBrokerError::Unavailable)
        }

        async fn next_observation(
            &self,
        ) -> Result<Option<LiveSidebandObservation>, meerkat_live::ProviderWebrtcBrokerError>
        {
            Ok(None)
        }

        async fn close(&self) -> Result<(), meerkat_live::ProviderWebrtcBrokerError> {
            Ok(())
        }
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    struct ExactProjectionBoundReadyResolver;

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[async_trait::async_trait]
    impl meerkat_live::ProviderWebrtcPendingBoundReadyResolver for ExactProjectionBoundReadyResolver {
        async fn resolve(self: Box<Self>) -> Result<u64, meerkat_live::ProviderWebrtcBrokerError> {
            Ok(0)
        }
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[async_trait::async_trait]
    impl ExperimentalGptLiveControlPlane for ExactProjectionControl {
        async fn active_binding(&self, _session_id: &SessionId) -> Option<ProviderWebrtcBinding> {
            None
        }

        async fn release_delegation_context_awaiting_peer_replies(
            &self,
            authority: LiveDelegationResultDeliveryAuthority,
            delegation: LiveSidebandDelegationRef,
            text: String,
            peers: Vec<String>,
            announcement: Option<LiveDelegationResultAnnouncement>,
        ) -> Result<ExperimentalGptLiveResultDeliveryDispatch, ExperimentalGptLiveBridgeError>
        {
            self.awaiting_peer_replies.lock().await.push(peers);
            // The announcement reaches the provider in the result's own event,
            // ahead of the result text: recorded as that narration immediately
            // followed by the release, with nothing between them.
            if let Some(announcement) = announcement
                && !self
                    .binding_unavailable
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                let kind = announcement.authority().kind();
                let text = announcement.text().to_string();
                self.announced_releases
                    .lock()
                    .await
                    .push((delegation.adapter_key().to_string(), text.clone()));
                self.narrations.lock().await.push((kind, text.clone()));
                self.events
                    .lock()
                    .await
                    .push(ExactProjectionControlEvent::Narration(kind, text));
            }
            self.release_delegation_context(authority, delegation, text)
                .await
        }

        async fn next_observation(
            &self,
            _binding: &ProviderWebrtcBinding,
        ) -> Result<
            Option<ExperimentalGptLiveControlObservation>,
            meerkat_live::ProviderWebrtcBrokerError,
        > {
            let step = self.scripted_observations.lock().await.pop_front();
            match step {
                Some(ScriptedObservation::Observation(observation)) => Ok(Some(observation)),
                Some(ScriptedObservation::EndAfter(signal)) => {
                    let _ = signal.await;
                    Ok(None)
                }
                None => Ok(None),
            }
        }

        async fn append_session_context(
            &self,
            _authority: meerkat_runtime::live_execution::LiveContextAppendAuthority,
            _text: String,
        ) -> Result<
            meerkat::experimental_gpt_live::ExperimentalGptLiveAppendDispatch,
            ExperimentalGptLiveBridgeError,
        > {
            Err(ExperimentalGptLiveBridgeError::ActiveBindingUnavailable)
        }

        async fn release_delegation_context(
            &self,
            authority: LiveDelegationResultDeliveryAuthority,
            delegation: LiveSidebandDelegationRef,
            text: String,
        ) -> Result<ExperimentalGptLiveResultDeliveryDispatch, ExperimentalGptLiveBridgeError>
        {
            if self
                .binding_unavailable
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return Err(ExperimentalGptLiveBridgeError::ActiveBindingUnavailable);
            }
            self.releases
                .lock()
                .await
                .push((delegation.adapter_key().to_string(), text.clone()));
            self.events
                .lock()
                .await
                .push(ExactProjectionControlEvent::Release(
                    delegation.adapter_key().to_string(),
                ));
            *self.capture.lock().await = Some(ExactProjectionControlCapture {
                authority: authority.clone(),
                delegation_matches_authority: delegation.adapter_key()
                    == authority
                        .operation()
                        .domain_correlation()
                        .provider()
                        .delegation_item_id(),
                delegation_ref_digest: format!(
                    "sha256:{:x}",
                    Sha256::digest(delegation.adapter_key().as_bytes())
                ),
                result_digest: format!("sha256:{:x}", Sha256::digest(text.as_bytes())),
                result_text: text,
            });
            let observation = if self
                .interrupt_results_by_close
                .load(std::sync::atomic::Ordering::Acquire)
            {
                LiveDelegationResultDeliveryObservation::InterruptedByClose
            } else {
                LiveDelegationResultDeliveryObservation::Delivered
            };
            Ok(ExperimentalGptLiveResultDeliveryDispatch::Resolved(
                meerkat::experimental_gpt_live::ExperimentalGptLiveResultDeliveryResolution::__gate0_harness(
                    authority,
                    observation,
                ),
            ))
        }

        async fn narrate_delegation(
            &self,
            authority: meerkat_runtime::live_execution::LiveDelegationNarrationAuthority,
            _delegation: LiveSidebandDelegationRef,
            text: String,
        ) -> Result<ExperimentalGptLiveNarrationDispatch, ExperimentalGptLiveBridgeError> {
            if self
                .binding_unavailable
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return Err(ExperimentalGptLiveBridgeError::ActiveBindingUnavailable);
            }
            self.narrations
                .lock()
                .await
                .push((authority.kind(), text.clone()));
            self.separate_narration_kinds
                .lock()
                .await
                .push(authority.kind());
            self.events
                .lock()
                .await
                .push(ExactProjectionControlEvent::Narration(
                    authority.kind(),
                    text,
                ));
            Ok(ExperimentalGptLiveNarrationDispatch::Resolved(
                meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
            ))
        }

        async fn note_delegation_finished(
            &self,
            authority: meerkat_runtime::live_execution::LiveDelegationNarrationAuthority,
            delegation: LiveSidebandDelegationRef,
        ) -> Result<ExperimentalGptLiveNarrationDispatch, ExperimentalGptLiveBridgeError> {
            assert_eq!(
                authority.kind(),
                LiveDelegationNarrationKind::FinishedPending,
                "a finished notice is authorized only as FinishedPending"
            );
            self.finished_notes
                .lock()
                .await
                .push(delegation.adapter_key().to_string());
            Ok(ExperimentalGptLiveNarrationDispatch::Resolved(
                meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
            ))
        }

        async fn continuation_commit(
            &self,
            _binding: &ProviderWebrtcBinding,
            continuation_id: &str,
        ) -> meerkat::experimental_gpt_live::ExperimentalGptLiveContinuationCommit {
            self.continuation_commits
                .lock()
                .await
                .remove(continuation_id)
                .unwrap_or(
                    meerkat::experimental_gpt_live::ExperimentalGptLiveContinuationCommit::NotCommitted,
                )
        }
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[tokio::test]
    async fn retained_terminal_result_runs_control_ack_and_runtime_resolution_chain()
    -> Result<(), Box<dyn std::error::Error>> {
        for ownership in [
            meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::OwnedMember,
            meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::ExistingMember,
        ] {
            assert_retained_terminal_result_chain(ownership).await?;
        }
        Ok(())
    }

    /// A result the channel's close settles as interrupted by close (the
    /// broker held it behind an unanswered utterance, so the provider never
    /// took it) is delivered as runtime work: it takes the post-close merge
    /// into the source member, and is never dropped.
    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    /// A retired, projection-eligible owned-worker result retained on an
    /// admitted live channel, ready for release (the exact-projection
    /// fixtures).
    struct HeldResultFixture {
        coordinator: ExperimentalLiveDelegationCoordinator,
        retained: Arc<RetainedDelegation>,
        control: Arc<ExactProjectionControl>,
        operation: ExactOperationIdentity<LiveUserTurnCorrelation>,
        exact_result: String,
        provider_binding: ProviderWebrtcBinding,
        /// The channel's pending summary preparation, when the fixture has
        /// one ([`held_result_fixture_with`]).
        bootstrap: Option<meerkat_runtime::live_execution::LiveContextPreparationLease>,
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    async fn held_result_fixture(channel: &str) -> HeldResultFixture {
        held_result_fixture_with(channel, false).await
    }

    /// [`held_result_fixture`], optionally with the channel's historical
    /// summary still being prepared (`bootstrap_pending`): a result's
    /// delivery authorization then waits on the result barrier until the
    /// provider acknowledges the summary.
    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    async fn held_result_fixture_with(channel: &str, bootstrap_pending: bool) -> HeldResultFixture {
        use meerkat_core::service::{
            CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionService,
        };

        let session_id = SessionId::new();
        let channel_id = meerkat_core::LiveChannelId::new(channel);

        let session_service = Arc::new(meerkat_session::EphemeralSessionService::new(
            ExactProjectionTestAgentBuilder(session_id.clone()),
            1,
        ));
        SessionService::create_session(
            session_service.as_ref(),
            CreateSessionRequest {
                injected_context: Vec::new(),
                model: "exact-projection-test".to_string(),
                prompt: "unused".to_string().into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: None,
                labels: None,
            },
        )
        .await
        .expect("materialize canonical transcript owner");

        let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let _bindings = runtime
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare exact runtime binding");
        let identity = meerkat_core::SessionLlmIdentity {
            model: "experimental-live".to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        runtime
            .resolve_live_open_admission(&session_id, &channel_id, &identity)
            .await
            .expect("admit exact live channel");
        let execution_profile =
            meerkat_runtime::live_execution::LiveExecutionProfileSelection::__test_new(
                "test-client-context",
                meerkat_core::LiveExecutionMode::ClientContext,
                meerkat_core::LiveExecutionCapabilities {
                    function_bridge: false,
                    client_context: true,
                },
            )
            .expect("construct exact test execution profile");
        runtime
            .resolve_live_execution_profile_admission(&session_id, &channel_id, &execution_profile)
            .await
            .expect("admit exact client-context mode");
        let (stage, bootstrap) = if bootstrap_pending {
            let (stage, lease) = runtime
                .stage_experimental_live_execution_with_preparation(&session_id, &channel_id, 0)
                .await
                .expect("stage exact experimental live execution with its summary pending");
            (stage, Some(lease))
        } else {
            let stage = runtime
                .stage_experimental_live_execution(&session_id, &channel_id, 0)
                .await
                .expect("stage exact experimental live execution");
            (stage, None)
        };
        runtime
            .register_live_playback_owner(&stage, "test-exact-result-playback-owner")
            .await
            .expect("register exact playback owner");
        runtime
            .record_live_webrtc_token_issued(
                &session_id,
                &channel_id,
                "test-exact-result-token",
                100,
                1_000,
            )
            .await
            .expect("record exact signaling token");
        let mut answer_admission = runtime
            .resolve_live_webrtc_answer_admission(
                &session_id,
                &channel_id,
                "test-exact-result-token",
                101,
            )
            .await
            .expect("resolve exact signaling admission");
        assert!(answer_admission.admitted);
        let admitted_offer = meerkat_live::LiveWebrtcAdmittedOffer::from_machine_admission(
            channel_id.clone(),
            session_id.clone(),
            Some(meerkat_live::LiveWebrtcRuntimeBinding {
                generation: stage.binding().generation(),
                fence: stage.binding().fence_token(),
            }),
            "test-offer-sdp".to_string(),
            answer_admission
                .transport_seal
                .take()
                .expect("admitted answer carries one-use provider seal"),
        );
        let provider_offer = admitted_offer
            .into_provider_offer()
            .expect("consume exact signaling admission");
        let provider_binding = provider_offer.binding().clone();
        let answer = provider_offer.into_pending_bound_ready_answer(
            "test-answer-sdp".to_string(),
            Arc::new(ExactProjectionSideband),
            Box::new(ExactProjectionBoundReadyResolver),
        );
        let (_, _, pending_bound_ready) = answer.into_parts();
        let bound_ready = pending_bound_ready
            .__resolve_after_answer_delivery()
            .await
            .expect("provider acknowledges exact empty canonical seed");
        runtime
            .accept_live_webrtc_answer_and_bind_execution(&provider_binding, &bound_ready, 1)
            .await
            .expect("bind exact live execution after provider readiness");

        let turn = LiveSidebandTurnRef::__from_provider_observation(
            &channel_id,
            "turn:exact-result-projection".to_string(),
            "provider-private-turn-ref".to_string(),
        )
        .expect("provider turn fixture");
        let turn_started = runtime
            .observe_live_provider_turn_started(&LiveSidebandObservation::new(
                provider_binding.clone(),
                LiveSidebandObservationKind::TurnStarted {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("admit exact provider turn");
        let provider_turn_ref = turn_started.provider_turn_ref().to_string();
        let provider = OpaqueProviderCorrelation::new(
            "delegation:exact-result-projection",
            provider_turn_ref.clone(),
        )
        .expect("provider correlation fixture");
        let correlation = LiveUserTurnCorrelation::new(
            channel_id.clone(),
            turn_started.interaction_id(),
            provider,
        )
        .expect("live turn correlation fixture");
        let operation = ExactOperationIdentity::for_domain(OperationId::new(), correlation.clone());
        let provisional = ProvisionalLiveHandoff::new(
            correlation,
            "exact final delegated user input",
            LiveHandoffInputProvenance::NormalizedHandoff,
        )
        .expect("provisional handoff fixture");
        runtime
            .admit_live_delegation(turn_started.binding(), &operation, &provisional)
            .await
            .expect("admit exact live delegation");
        let runtime_id = turn_started.binding().runtime_id().clone();
        let fence_token = turn_started.binding().fence_token();
        let generation = turn_started.binding().generation();

        let final_transcript = session_service
            .commit_live_user_transcript_final(
                &session_id,
                provisional.clone(),
                Some(meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: provider_turn_ref,
                    previous_item_id: None,
                    content_index: 0,
                    text: "exact final delegated user input".to_string(),
                }),
            )
            .await
            .expect("commit exact final transcript evidence");
        let reconciliation = runtime
            .reconcile_live_delegation_transcript(
                &session_id,
                &runtime_id,
                fence_token,
                generation,
                &operation,
                &provisional,
                &final_transcript,
            )
            .await
            .expect("reconcile exact final transcript");
        let admission = runtime
            .authorize_live_delegation_worker_start_with_ownership(
                &session_id,
                &runtime_id,
                fence_token,
                generation,
                &operation,
                &provisional,
                "exact-result-projection-worker",
                meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::OwnedMember,
            )
            .await
            .expect("authorize exact bounded worker");
        runtime
            .resolve_live_delegation_worker_start(
                &runtime_id,
                fence_token,
                generation,
                &admission,
                true,
            )
            .await
            .expect("record exact bounded worker start");
        let terminal_receipt = runtime
            .record_live_delegation_worker_terminal(
                &runtime_id,
                fence_token,
                generation,
                &admission,
                LiveDelegationWorkerTerminalKind::Completed,
            )
            .await
            .expect("record exact completed bounded worker");
        let retirement = runtime
            .authorize_live_delegation_worker_retirement(
                &runtime_id,
                fence_token,
                generation,
                &admission,
            )
            .await
            .expect("authorize exact bounded worker retirement");
        runtime
            .resolve_live_delegation_worker_retirement(
                &runtime_id,
                fence_token,
                generation,
                &retirement,
                true,
            )
            .await
            .expect("record exact bounded worker retirement");
        let exact_result = retain_terminal_result(
            true,
            LiveDelegationWorkerTerminalKind::Completed,
            terminal_receipt.late(),
            Some("line one from executor\nline two remains byte-exact  ".to_string()),
        )
        .expect("retired exact bounded completion is projection-eligible");

        let control = Arc::new(ExactProjectionControl::default());
        let binding = turn_started.binding().clone();
        let retained = Arc::new(RetainedDelegation {
            operation: operation.clone(),
            provisional,
            runtime_binding: binding,
            admission,
            delegation: LiveSidebandDelegationRef::__from_provider_observation(
                "delegation:exact-result-projection".to_string(),
                "provider-private-delegation-ref".to_string(),
            )
            .expect("provider delegation fixture"),
            control: Arc::clone(&control) as Arc<dyn ExperimentalGptLiveControlPlane>,
            result: Mutex::new(RetainedDelegationResult {
                reconciliation: Some(reconciliation),
                result_text: Some(exact_result.clone()),
                ..RetainedDelegationResult::default()
            }),
            work: None,
            workgraph: None,
            title: "exact result projection".to_string(),
            request: "exact result projection, and read the result back to me".to_string(),
            append_lane: Arc::new(Mutex::new(())),
            mob_handle: None,
            source_identity: AgentIdentity::from("exact-result-source"),
            steer_delivery_chain: std::sync::Mutex::new(SteerDeliveryChain::default()),
            close_signal: CancellationToken::new(),
            terminal_observed_at: std::sync::OnceLock::new(),
        });
        let coordinator = ExperimentalLiveDelegationCoordinator::new(
            Arc::clone(&runtime),
            crate::MobMcpState::new_in_memory_with_archive_delay(0),
        );
        coordinator
            .retained
            .lock()
            .await
            .insert(operation.operation_id().clone(), Arc::clone(&retained));
        HeldResultFixture {
            coordinator,
            retained,
            control,
            operation,
            exact_result,
            provider_binding,
            bootstrap,
        }
    }

    /// #1820: a result whose release took the channel's result
    /// slot but whose delivery waits on the bootstrap barrier (the channel's
    /// historical summary is not acknowledged yet) has not reached the
    /// session: the session is told its work finished, once, before the
    /// release waits, and the result is not dispatched while it waits.
    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[tokio::test]
    async fn a_result_held_at_the_bootstrap_barrier_tells_the_session_its_work_finished_once() {
        let HeldResultFixture {
            coordinator,
            retained,
            control,
            provider_binding,
            bootstrap,
            ..
        } = held_result_fixture_with("live:bootstrap-held-result", true).await;
        assert!(bootstrap.is_some(), "the channel's summary is pending");
        coordinator
            .schedule_result_delivery(Arc::clone(&retained))
            .await;
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while control.finished_notes.lock().await.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a result held at the bootstrap barrier tells the session its work finished");
        // The release keeps waiting on the barrier; nothing asks again.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(
            control.finished_notes.lock().await.clone(),
            vec!["delegation:exact-result-projection".to_string()],
            "the session is told once"
        );
        {
            let result = retained.result.lock().await;
            assert!(
                result.release_authority.is_some(),
                "the result's release took the channel's result slot"
            );
            assert!(
                result.delivery_authority.is_none(),
                "its delivery waits on the bootstrap barrier"
            );
        }
        assert!(
            control.releases.lock().await.is_empty(),
            "the result is not dispatched while the barrier holds"
        );
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            coordinator.cancel_channel_binding(&provider_binding),
        )
        .await
        .expect("closing the channel never waits on the held result");
    }

    /// Close never waits on a result that has not dispatched (soak c43aa3db
    /// S99 run 3): a release waiting before dispatch (here on the delegation
    /// lane; in the soak inside the bootstrap-barrier wait of the delivery
    /// authorization) ends as `ClosedBeforeDispatch` when the channel
    /// closes, the close completes at once, and the result merges into the
    /// source member with its exact text.
    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[tokio::test]
    async fn closing_the_channel_never_waits_on_an_undispatched_result() {
        let HeldResultFixture {
            coordinator,
            retained,
            operation,
            exact_result,
            provider_binding,
            ..
        } = held_result_fixture("live:held-result-undispatched").await;
        // Another append holds the delegation lane, so the release waits
        // before dispatch.
        let lane = retained.append_lane.lock().await;
        coordinator
            .schedule_result_delivery(Arc::clone(&retained))
            .await;
        while !coordinator
            .result_delivery_tasks
            .lock()
            .await
            .contains_key(operation.operation_id())
        {
            tokio::task::yield_now().await;
        }
        tokio::task::yield_now().await;

        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            coordinator.cancel_channel_binding(&provider_binding),
        )
        .await
        .expect("closing the channel never waits on a result that cannot dispatch");
        drop(lane);

        assert_eq!(
            coordinator
                .post_close_merges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
            vec![(operation.operation_id().to_string(), exact_result)],
            "the undispatched result merges into the source member"
        );
        assert!(
            !retained.result.lock().await.dispatch_crossed,
            "the result never crossed the provider boundary"
        );
        assert!(
            !coordinator
                .retained
                .lock()
                .await
                .contains_key(operation.operation_id()),
            "the close retires the retained custody"
        );
    }

    /// Turbo S S104 R1: a reopened channel decides how to answer "what
    /// happened while I was gone" before the finished work reaches it. An
    /// owned worker still running when its channel closes is reported to
    /// later opens of its session until its custody ends; a merge that could
    /// not be admitted leaves nothing on its way.
    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[tokio::test]
    async fn an_owned_worker_running_at_close_is_reported_until_its_custody_ends() {
        use meerkat::experimental_gpt_live::LivePostCloseWorkSource as _;
        let HeldResultFixture {
            coordinator,
            retained,
            operation,
            provider_binding,
            ..
        } = held_result_fixture("live:post-close-running").await;
        let session_id = provider_binding.session_id().clone();
        let mut schedule = ChannelSchedule::new();
        schedule.running.insert(operation.operation_id().clone());
        coordinator.schedules.lock().await.insert(
            (session_id.clone(), provider_binding.channel_id().clone()),
            schedule,
        );
        assert!(
            !coordinator.has_undelivered_post_close_result(&session_id),
            "a running worker on an open channel is not post-close work"
        );

        coordinator.cancel_channel_binding(&provider_binding).await;
        assert!(
            coordinator.has_undelivered_post_close_result(&session_id),
            "the worker outlived its channel"
        );
        assert!(
            !coordinator.has_undelivered_post_close_result(&SessionId::new()),
            "only its own session is told"
        );

        // No source handle in this fixture: the merge is refused at once and
        // holds no entry of its own. The request's title is recorded under
        // the delegation's interaction before admission (S104 R3/R4): the
        // merge reply commits under it.
        coordinator
            .merge_result_into_source(&retained, "the result")
            .await;
        assert_eq!(
            coordinator.runtime.post_close_result_title(
                &session_id,
                operation.domain_correlation().interaction_id(),
            ),
            Some(retained.request.clone()),
            "the merge records its request's words under the delegation's interaction"
        );
        assert!(
            lock_unpoisoned(&coordinator.merges_awaiting_commit).is_empty(),
            "a merge that was not admitted is not awaited"
        );
        coordinator.remove_retained_delegation(&retained).await;
        assert!(
            !coordinator.has_undelivered_post_close_result(&session_id),
            "nothing is on its way once the custody ends"
        );
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[tokio::test]
    async fn a_result_interrupted_by_close_merges_into_the_source_member()
    -> Result<(), Box<dyn std::error::Error>> {
        let HeldResultFixture {
            coordinator,
            retained,
            control,
            operation,
            exact_result,
            ..
        } = held_result_fixture("live:held-result-close").await;

        control
            .interrupt_results_by_close
            .store(true, std::sync::atomic::Ordering::Release);
        coordinator
            .try_release_retained_result(&retained)
            .await
            .expect("an interrupted-by-close result settles");

        assert_eq!(
            coordinator
                .post_close_merges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
            vec![(operation.operation_id().to_string(), exact_result.clone())],
            "the result is routed to the post-close merge with its exact text"
        );
        assert!(
            !coordinator
                .retained
                .lock()
                .await
                .contains_key(operation.operation_id()),
            "the merge retires the retained custody"
        );
        assert!(
            retained.result.lock().await.result_text.is_none(),
            "the result text was taken by the merge, so no later path can merge it twice"
        );
        Ok(())
    }

    /// Results on one channel are released one at a time. Result B, refused
    /// while result A waits for its provider acknowledgement, is released by
    /// the commit of A's acknowledgement. The clock is paused, and no
    /// virtual time passes between that commit and B's release, so a timer
    /// never woke the release. A missed wakeup trips the deadlock detector
    /// (the paused clock jumps straight to its bound).
    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    #[tokio::test(start_paused = true)]
    async fn queued_result_is_released_by_the_previous_acknowledgement_commit()
    -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::service::{
            CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionService,
        };

        let session_id = SessionId::new();
        let channel_id = meerkat_core::LiveChannelId::new("live:two-results");

        let session_service = Arc::new(meerkat_session::EphemeralSessionService::new(
            ExactProjectionTestAgentBuilder(session_id.clone()),
            1,
        ));
        SessionService::create_session(
            session_service.as_ref(),
            CreateSessionRequest {
                injected_context: Vec::new(),
                model: "exact-projection-test".to_string(),
                prompt: "unused".to_string().into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: None,
                labels: None,
            },
        )
        .await
        .expect("materialize canonical transcript owner");

        let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let _bindings = runtime
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare exact runtime binding");
        let identity = meerkat_core::SessionLlmIdentity {
            model: "experimental-live".to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        runtime
            .resolve_live_open_admission(&session_id, &channel_id, &identity)
            .await
            .expect("admit exact live channel");
        let execution_profile =
            meerkat_runtime::live_execution::LiveExecutionProfileSelection::__test_new(
                "test-client-context",
                meerkat_core::LiveExecutionMode::ClientContext,
                meerkat_core::LiveExecutionCapabilities {
                    function_bridge: false,
                    client_context: true,
                },
            )
            .expect("construct exact test execution profile");
        runtime
            .resolve_live_execution_profile_admission(&session_id, &channel_id, &execution_profile)
            .await
            .expect("admit exact client-context mode");
        let stage = runtime
            .stage_experimental_live_execution(&session_id, &channel_id, 0)
            .await
            .expect("stage exact experimental live execution");
        runtime
            .register_live_playback_owner(&stage, "test-exact-result-playback-owner")
            .await
            .expect("register exact playback owner");
        runtime
            .record_live_webrtc_token_issued(
                &session_id,
                &channel_id,
                "test-exact-result-token",
                100,
                1_000,
            )
            .await
            .expect("record exact signaling token");
        let mut answer_admission = runtime
            .resolve_live_webrtc_answer_admission(
                &session_id,
                &channel_id,
                "test-exact-result-token",
                101,
            )
            .await
            .expect("resolve exact signaling admission");
        assert!(answer_admission.admitted);
        let admitted_offer = meerkat_live::LiveWebrtcAdmittedOffer::from_machine_admission(
            channel_id.clone(),
            session_id.clone(),
            Some(meerkat_live::LiveWebrtcRuntimeBinding {
                generation: stage.binding().generation(),
                fence: stage.binding().fence_token(),
            }),
            "test-offer-sdp".to_string(),
            answer_admission
                .transport_seal
                .take()
                .expect("admitted answer carries one-use provider seal"),
        );
        let provider_offer = admitted_offer
            .into_provider_offer()
            .expect("consume exact signaling admission");
        let provider_binding = provider_offer.binding().clone();
        let answer = provider_offer.into_pending_bound_ready_answer(
            "test-answer-sdp".to_string(),
            Arc::new(ExactProjectionSideband),
            Box::new(ExactProjectionBoundReadyResolver),
        );
        let (_, _, pending_bound_ready) = answer.into_parts();
        let bound_ready = pending_bound_ready
            .__resolve_after_answer_delivery()
            .await
            .expect("provider acknowledges exact empty canonical seed");
        runtime
            .accept_live_webrtc_answer_and_bind_execution(&provider_binding, &bound_ready, 1)
            .await
            .expect("bind exact live execution after provider readiness");

        let (operation_a, _provisional_a, binding_a, _admission_a, reconciliation_a, text_a) = {
            let turn = LiveSidebandTurnRef::__from_provider_observation(
                &channel_id,
                "turn:two-results-a".to_string(),
                "provider-private-turn-ref-a".to_string(),
            )
            .expect("provider turn fixture");
            let turn_started = runtime
                .observe_live_provider_turn_started(&LiveSidebandObservation::new(
                    provider_binding.clone(),
                    LiveSidebandObservationKind::TurnStarted {
                        turn,
                        role: meerkat_live::LiveSidebandTurnRole::User,
                    },
                ))
                .await
                .expect("admit exact provider turn");
            let provider_turn_ref = turn_started.provider_turn_ref().to_string();
            let provider = OpaqueProviderCorrelation::new(
                "delegation:two-results-a",
                provider_turn_ref.clone(),
            )
            .expect("provider correlation fixture");
            let correlation = LiveUserTurnCorrelation::new(
                channel_id.clone(),
                turn_started.interaction_id(),
                provider,
            )
            .expect("live turn correlation fixture");
            let operation =
                ExactOperationIdentity::for_domain(OperationId::new(), correlation.clone());
            let provisional = ProvisionalLiveHandoff::new(
                correlation,
                "delegated user input a",
                LiveHandoffInputProvenance::NormalizedHandoff,
            )
            .expect("provisional handoff fixture");
            runtime
                .admit_live_delegation(turn_started.binding(), &operation, &provisional)
                .await
                .expect("admit exact live delegation");
            let runtime_id = turn_started.binding().runtime_id().clone();
            let fence_token = turn_started.binding().fence_token();
            let generation = turn_started.binding().generation();

            let final_transcript = session_service
                .commit_live_user_transcript_final(
                    &session_id,
                    provisional.clone(),
                    Some(meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                        item_id: provider_turn_ref,
                        previous_item_id: None,
                        content_index: 0,
                        text: "delegated user input a".to_string(),
                    }),
                )
                .await
                .expect("commit exact final transcript evidence");
            let reconciliation = runtime
                .reconcile_live_delegation_transcript(
                    &session_id,
                    &runtime_id,
                    fence_token,
                    generation,
                    &operation,
                    &provisional,
                    &final_transcript,
                )
                .await
                .expect("reconcile exact final transcript");
            let admission = runtime
                .authorize_live_delegation_worker_start_with_ownership(
                    &session_id,
                    &runtime_id,
                    fence_token,
                    generation,
                    &operation,
                    &provisional,
                    "two-results-worker-a",
                    meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::OwnedMember,
                )
                .await
                .expect("authorize exact bounded worker");
            runtime
                .resolve_live_delegation_worker_start(
                    &runtime_id,
                    fence_token,
                    generation,
                    &admission,
                    true,
                )
                .await
                .expect("record exact bounded worker start");
            let terminal_receipt = runtime
                .record_live_delegation_worker_terminal(
                    &runtime_id,
                    fence_token,
                    generation,
                    &admission,
                    LiveDelegationWorkerTerminalKind::Completed,
                )
                .await
                .expect("record exact completed bounded worker");
            let retirement = runtime
                .authorize_live_delegation_worker_retirement(
                    &runtime_id,
                    fence_token,
                    generation,
                    &admission,
                )
                .await
                .expect("authorize exact bounded worker retirement");
            runtime
                .resolve_live_delegation_worker_retirement(
                    &runtime_id,
                    fence_token,
                    generation,
                    &retirement,
                    true,
                )
                .await
                .expect("record exact bounded worker retirement");
            let exact_result = retain_terminal_result(
                true,
                LiveDelegationWorkerTerminalKind::Completed,
                terminal_receipt.late(),
                Some("executor result a".to_string()),
            )
            .expect("retired exact bounded completion is projection-eligible");

            // The user turn ends; its result is released later as
            // deferred context, as in S105.
            runtime
                .observe_live_provider_turn_finished(&LiveSidebandObservation::new(
                    provider_binding.clone(),
                    LiveSidebandObservationKind::TurnFinished {
                        turn: LiveSidebandTurnRef::__from_provider_observation(
                            &channel_id,
                            "turn:two-results-a".to_string(),
                            "provider-private-turn-ref-a".to_string(),
                        )
                        .expect("provider turn fixture"),
                        role: meerkat_live::LiveSidebandTurnRole::User,
                        transcript: "delegated user input a".to_string(),
                    },
                ))
                .await
                .expect("finish provider turn a");
            (
                operation,
                provisional,
                turn_started.binding().clone(),
                admission,
                reconciliation,
                exact_result,
            )
        };

        let (operation_b, provisional_b, binding_b, admission_b, reconciliation_b, text_b) = {
            let turn = LiveSidebandTurnRef::__from_provider_observation(
                &channel_id,
                "turn:two-results-b".to_string(),
                "provider-private-turn-ref-b".to_string(),
            )
            .expect("provider turn fixture");
            let turn_started = runtime
                .observe_live_provider_turn_started(&LiveSidebandObservation::new(
                    provider_binding.clone(),
                    LiveSidebandObservationKind::TurnStarted {
                        turn,
                        role: meerkat_live::LiveSidebandTurnRole::User,
                    },
                ))
                .await
                .expect("admit exact provider turn");
            let provider_turn_ref = turn_started.provider_turn_ref().to_string();
            let provider = OpaqueProviderCorrelation::new(
                "delegation:two-results-b",
                provider_turn_ref.clone(),
            )
            .expect("provider correlation fixture");
            let correlation = LiveUserTurnCorrelation::new(
                channel_id.clone(),
                turn_started.interaction_id(),
                provider,
            )
            .expect("live turn correlation fixture");
            let operation =
                ExactOperationIdentity::for_domain(OperationId::new(), correlation.clone());
            let provisional = ProvisionalLiveHandoff::new(
                correlation,
                "delegated user input b",
                LiveHandoffInputProvenance::NormalizedHandoff,
            )
            .expect("provisional handoff fixture");
            runtime
                .admit_live_delegation(turn_started.binding(), &operation, &provisional)
                .await
                .expect("admit exact live delegation");
            let runtime_id = turn_started.binding().runtime_id().clone();
            let fence_token = turn_started.binding().fence_token();
            let generation = turn_started.binding().generation();

            let final_transcript = session_service
                .commit_live_user_transcript_final(
                    &session_id,
                    provisional.clone(),
                    Some(meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                        item_id: provider_turn_ref,
                        previous_item_id: None,
                        content_index: 0,
                        text: "delegated user input b".to_string(),
                    }),
                )
                .await
                .expect("commit exact final transcript evidence");
            let reconciliation = runtime
                .reconcile_live_delegation_transcript(
                    &session_id,
                    &runtime_id,
                    fence_token,
                    generation,
                    &operation,
                    &provisional,
                    &final_transcript,
                )
                .await
                .expect("reconcile exact final transcript");
            let admission = runtime
                .authorize_live_delegation_worker_start_with_ownership(
                    &session_id,
                    &runtime_id,
                    fence_token,
                    generation,
                    &operation,
                    &provisional,
                    "two-results-worker-b",
                    meerkat_runtime::live_execution::LiveDelegationWorkerOwnership::OwnedMember,
                )
                .await
                .expect("authorize exact bounded worker");
            runtime
                .resolve_live_delegation_worker_start(
                    &runtime_id,
                    fence_token,
                    generation,
                    &admission,
                    true,
                )
                .await
                .expect("record exact bounded worker start");
            let terminal_receipt = runtime
                .record_live_delegation_worker_terminal(
                    &runtime_id,
                    fence_token,
                    generation,
                    &admission,
                    LiveDelegationWorkerTerminalKind::Completed,
                )
                .await
                .expect("record exact completed bounded worker");
            let retirement = runtime
                .authorize_live_delegation_worker_retirement(
                    &runtime_id,
                    fence_token,
                    generation,
                    &admission,
                )
                .await
                .expect("authorize exact bounded worker retirement");
            runtime
                .resolve_live_delegation_worker_retirement(
                    &runtime_id,
                    fence_token,
                    generation,
                    &retirement,
                    true,
                )
                .await
                .expect("record exact bounded worker retirement");
            let exact_result = retain_terminal_result(
                true,
                LiveDelegationWorkerTerminalKind::Completed,
                terminal_receipt.late(),
                Some("executor result b".to_string()),
            )
            .expect("retired exact bounded completion is projection-eligible");

            // The user turn ends; its result is released later as
            // deferred context, as in S105.
            runtime
                .observe_live_provider_turn_finished(&LiveSidebandObservation::new(
                    provider_binding.clone(),
                    LiveSidebandObservationKind::TurnFinished {
                        turn: LiveSidebandTurnRef::__from_provider_observation(
                            &channel_id,
                            "turn:two-results-b".to_string(),
                            "provider-private-turn-ref-b".to_string(),
                        )
                        .expect("provider turn fixture"),
                        role: meerkat_live::LiveSidebandTurnRole::User,
                        transcript: "delegated user input b".to_string(),
                    },
                ))
                .await
                .expect("finish provider turn b");
            (
                operation,
                provisional,
                turn_started.binding().clone(),
                admission,
                reconciliation,
                exact_result,
            )
        };

        // A is released and its delivery authorized: it holds the channel's
        // result slot while its provider acknowledgement is outstanding.
        let release_a = runtime
            .authorize_live_delegation_result_release(
                binding_a.session_id(),
                binding_a.runtime_id(),
                binding_a.fence_token(),
                binding_a.generation(),
                &operation_a,
                &reconciliation_a,
            )
            .await
            .expect("release A");
        let delivery_a = runtime
            .authorize_live_delegation_result_delivery(&release_a, &text_a)
            .await
            .expect("authorize A's delivery");

        let control = Arc::new(ExactProjectionControl::default());
        let append_lane = Arc::new(Mutex::new(()));
        let retained_b = Arc::new(RetainedDelegation {
            operation: operation_b.clone(),
            provisional: provisional_b,
            runtime_binding: binding_b,
            admission: admission_b,
            delegation: LiveSidebandDelegationRef::__from_provider_observation(
                "delegation:two-results-b".to_string(),
                "provider-private-delegation-ref-b".to_string(),
            )
            .expect("provider delegation fixture"),
            control: Arc::clone(&control) as Arc<dyn ExperimentalGptLiveControlPlane>,
            result: Mutex::new(RetainedDelegationResult {
                reconciliation: Some(reconciliation_b),
                result_text: Some(text_b.clone()),
                ..RetainedDelegationResult::default()
            }),
            work: None,
            workgraph: None,
            title: "two results b".to_string(),
            request: "two results b".to_string(),
            append_lane: Arc::clone(&append_lane),
            mob_handle: None,
            source_identity: AgentIdentity::from("two-results-source"),
            steer_delivery_chain: std::sync::Mutex::new(SteerDeliveryChain::default()),
            close_signal: CancellationToken::new(),
            terminal_observed_at: std::sync::OnceLock::new(),
        });
        let coordinator = ExperimentalLiveDelegationCoordinator::new(
            Arc::clone(&runtime),
            crate::MobMcpState::new_in_memory_with_archive_delay(0),
        );
        coordinator
            .retained
            .lock()
            .await
            .insert(operation_b.operation_id().clone(), Arc::clone(&retained_b));
        coordinator
            .schedule_result_delivery(Arc::clone(&retained_b))
            .await;
        // Run until idle: with the clock paused, this sleep returns only
        // once every other task is parked, so B's release has been attempted
        // and refused on A's occupied slot. The length is a prime number of
        // milliseconds, so a periodic retry timer cannot fire in the same
        // tick the barrier ends and pass the no-time-elapsed check below.
        tokio::time::sleep(std::time::Duration::from_millis(997)).await;
        assert!(
            control.releases.lock().await.is_empty(),
            "B is refused while A holds the channel's result slot"
        );
        // #1820: while B's result waits behind A's, the session is told B's
        // work has finished, once, so the voice never answers "still
        // working on it" for finished work.
        assert_eq!(
            control.finished_notes.lock().await.clone(),
            vec!["delegation:two-results-b".to_string()],
            "B's refused result tells the session its work finished, once"
        );
        let delivery_task = coordinator
            .result_delivery_tasks
            .lock()
            .await
            .remove(operation_b.operation_id())
            .expect("B's release task is parked, not finished");

        let acknowledged_at = tokio::time::Instant::now();
        runtime
            .resolve_live_delegation_result_delivery(
                &delivery_a,
                LiveDelegationResultDeliveryObservation::Delivered,
            )
            .await
            .expect("commit A's provider acknowledgement");
        tokio::time::timeout(std::time::Duration::from_hours(1), delivery_task)
            .await
            .map_err(|_| "deadlock: B's release never woke after A's acknowledgement committed")?
            .expect("B's release task does not panic");
        assert_eq!(
            tokio::time::Instant::now(),
            acknowledged_at,
            "B was released by the acknowledgement's commit, with no timer in between"
        );
        assert_eq!(
            control.releases.lock().await.clone(),
            vec![("delegation:two-results-b".to_string(), text_b.clone())],
            "B's result reached the provider once"
        );
        assert_eq!(
            control.finished_notes.lock().await.len(),
            1,
            "B's release sends no second finished notice"
        );
        // #1820: the finished notice does not swallow the Completed
        // announcement B's release carries.
        assert_eq!(
            control.announced_releases.lock().await.clone(),
            vec![(
                "delegation:two-results-b".to_string(),
                narration_text(
                    LiveDelegationNarrationKind::Completed,
                    "two results b",
                    0,
                    &[],
                    false
                ),
            )],
            "B's release carries its Completed announcement after its finished notice"
        );
        Ok(())
    }

    #[cfg(feature = "experimental-gpt-live-gate0-harness")]
    async fn assert_retained_terminal_result_chain(
        ownership: meerkat_runtime::live_execution::LiveDelegationWorkerOwnership,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::service::{
            CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionService,
        };

        let session_id = SessionId::new();
        let channel_id = meerkat_core::LiveChannelId::new("live:exact-result-projection");

        let session_service = Arc::new(meerkat_session::EphemeralSessionService::new(
            ExactProjectionTestAgentBuilder(session_id.clone()),
            1,
        ));
        SessionService::create_session(
            session_service.as_ref(),
            CreateSessionRequest {
                injected_context: Vec::new(),
                model: "exact-projection-test".to_string(),
                prompt: "unused".to_string().into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: None,
                labels: None,
            },
        )
        .await
        .expect("materialize canonical transcript owner");

        let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let _bindings = runtime
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare exact runtime binding");
        let identity = meerkat_core::SessionLlmIdentity {
            model: "experimental-live".to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        runtime
            .resolve_live_open_admission(&session_id, &channel_id, &identity)
            .await
            .expect("admit exact live channel");
        let execution_profile =
            meerkat_runtime::live_execution::LiveExecutionProfileSelection::__test_new(
                "test-client-context",
                meerkat_core::LiveExecutionMode::ClientContext,
                meerkat_core::LiveExecutionCapabilities {
                    function_bridge: false,
                    client_context: true,
                },
            )
            .expect("construct exact test execution profile");
        runtime
            .resolve_live_execution_profile_admission(&session_id, &channel_id, &execution_profile)
            .await
            .expect("admit exact client-context mode");
        let stage = runtime
            .stage_experimental_live_execution(&session_id, &channel_id, 0)
            .await
            .expect("stage exact experimental live execution");
        runtime
            .register_live_playback_owner(&stage, "test-exact-result-playback-owner")
            .await
            .expect("register exact playback owner");
        runtime
            .record_live_webrtc_token_issued(
                &session_id,
                &channel_id,
                "test-exact-result-token",
                100,
                1_000,
            )
            .await
            .expect("record exact signaling token");
        let mut answer_admission = runtime
            .resolve_live_webrtc_answer_admission(
                &session_id,
                &channel_id,
                "test-exact-result-token",
                101,
            )
            .await
            .expect("resolve exact signaling admission");
        assert!(answer_admission.admitted);
        let admitted_offer = meerkat_live::LiveWebrtcAdmittedOffer::from_machine_admission(
            channel_id.clone(),
            session_id.clone(),
            Some(meerkat_live::LiveWebrtcRuntimeBinding {
                generation: stage.binding().generation(),
                fence: stage.binding().fence_token(),
            }),
            "test-offer-sdp".to_string(),
            answer_admission
                .transport_seal
                .take()
                .expect("admitted answer carries one-use provider seal"),
        );
        let provider_offer = admitted_offer
            .into_provider_offer()
            .expect("consume exact signaling admission");
        let provider_binding = provider_offer.binding().clone();
        let answer = provider_offer.into_pending_bound_ready_answer(
            "test-answer-sdp".to_string(),
            Arc::new(ExactProjectionSideband),
            Box::new(ExactProjectionBoundReadyResolver),
        );
        let (_, _, pending_bound_ready) = answer.into_parts();
        let bound_ready = pending_bound_ready
            .__resolve_after_answer_delivery()
            .await
            .expect("provider acknowledges exact empty canonical seed");
        runtime
            .accept_live_webrtc_answer_and_bind_execution(&provider_binding, &bound_ready, 1)
            .await
            .expect("bind exact live execution after provider readiness");

        let turn = LiveSidebandTurnRef::__from_provider_observation(
            &channel_id,
            "turn:exact-result-projection".to_string(),
            "provider-private-turn-ref".to_string(),
        )
        .expect("provider turn fixture");
        let turn_started = runtime
            .observe_live_provider_turn_started(&LiveSidebandObservation::new(
                provider_binding.clone(),
                LiveSidebandObservationKind::TurnStarted {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("admit exact provider turn");
        let provider_turn_ref = turn_started.provider_turn_ref().to_string();
        let provider = OpaqueProviderCorrelation::new(
            "delegation:exact-result-projection",
            provider_turn_ref.clone(),
        )
        .expect("provider correlation fixture");
        let correlation = LiveUserTurnCorrelation::new(
            channel_id.clone(),
            turn_started.interaction_id(),
            provider,
        )
        .expect("live turn correlation fixture");
        let operation = ExactOperationIdentity::for_domain(OperationId::new(), correlation.clone());
        let provisional = ProvisionalLiveHandoff::new(
            correlation,
            "exact final delegated user input",
            LiveHandoffInputProvenance::NormalizedHandoff,
        )
        .expect("provisional handoff fixture");
        runtime
            .admit_live_delegation(turn_started.binding(), &operation, &provisional)
            .await
            .expect("admit exact live delegation");
        let runtime_id = turn_started.binding().runtime_id().clone();
        let fence_token = turn_started.binding().fence_token();
        let generation = turn_started.binding().generation();

        let final_transcript = session_service
            .commit_live_user_transcript_final(
                &session_id,
                provisional.clone(),
                Some(meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: provider_turn_ref,
                    previous_item_id: None,
                    content_index: 0,
                    text: "exact final delegated user input".to_string(),
                }),
            )
            .await
            .expect("commit exact final transcript evidence");
        let reconciliation = runtime
            .reconcile_live_delegation_transcript(
                &session_id,
                &runtime_id,
                fence_token,
                generation,
                &operation,
                &provisional,
                &final_transcript,
            )
            .await
            .expect("reconcile exact final transcript");
        let admission = runtime
            .authorize_live_delegation_worker_start_with_ownership(
                &session_id,
                &runtime_id,
                fence_token,
                generation,
                &operation,
                &provisional,
                "exact-result-projection-worker",
                ownership,
            )
            .await
            .expect("authorize exact bounded worker");
        runtime
            .resolve_live_delegation_worker_start(
                &runtime_id,
                fence_token,
                generation,
                &admission,
                true,
            )
            .await
            .expect("record exact bounded worker start");
        let terminal_receipt = runtime
            .record_live_delegation_worker_terminal(
                &runtime_id,
                fence_token,
                generation,
                &admission,
                LiveDelegationWorkerTerminalKind::Completed,
            )
            .await
            .expect("record exact completed bounded worker");
        let retirement = runtime
            .authorize_live_delegation_worker_retirement(
                &runtime_id,
                fence_token,
                generation,
                &admission,
            )
            .await
            .expect("authorize exact bounded worker retirement");
        runtime
            .resolve_live_delegation_worker_retirement(
                &runtime_id,
                fence_token,
                generation,
                &retirement,
                true,
            )
            .await
            .expect("record exact bounded worker retirement");
        let exact_result = retain_terminal_result(
            true,
            LiveDelegationWorkerTerminalKind::Completed,
            terminal_receipt.late(),
            Some("line one from executor\nline two remains byte-exact  ".to_string()),
        )
        .expect("retired exact bounded completion is projection-eligible");

        let control = Arc::new(ExactProjectionControl::default());
        let binding = turn_started.binding().clone();
        let retained = Arc::new(RetainedDelegation {
            operation: operation.clone(),
            provisional,
            runtime_binding: binding,
            admission,
            delegation: LiveSidebandDelegationRef::__from_provider_observation(
                "delegation:exact-result-projection".to_string(),
                "provider-private-delegation-ref".to_string(),
            )
            .expect("provider delegation fixture"),
            control: Arc::clone(&control) as Arc<dyn ExperimentalGptLiveControlPlane>,
            result: Mutex::new(RetainedDelegationResult {
                reconciliation: Some(reconciliation),
                result_text: Some(exact_result.clone()),
                ..RetainedDelegationResult::default()
            }),
            work: None,
            workgraph: None,
            title: "exact result projection".to_string(),
            request: "exact result projection, and read the result back to me".to_string(),
            append_lane: Arc::new(Mutex::new(())),
            mob_handle: None,
            source_identity: AgentIdentity::from("exact-result-source"),
            steer_delivery_chain: std::sync::Mutex::new(SteerDeliveryChain::default()),
            close_signal: CancellationToken::new(),
            terminal_observed_at: std::sync::OnceLock::new(),
        });
        let coordinator = ExperimentalLiveDelegationCoordinator::new(
            Arc::clone(&runtime),
            crate::MobMcpState::new_in_memory_with_archive_delay(0),
        );
        coordinator
            .retained
            .lock()
            .await
            .insert(operation.operation_id().clone(), Arc::clone(&retained));

        coordinator
            .try_release_retained_result(&retained)
            .await
            .expect("production retained-result chain settles provider acknowledgement");

        let capture = control
            .capture
            .lock()
            .await
            .take()
            .expect("control plane received exact production projection");
        assert_eq!(capture.result_text, exact_result);
        assert!(capture.authority.authorizes_text(&capture.result_text));
        assert_eq!(capture.authority.operation(), &operation);
        assert!(capture.delegation_matches_authority);
        assert_eq!(
            capture.result_digest,
            format!("sha256:{:x}", Sha256::digest(exact_result.as_bytes()))
        );
        assert_eq!(
            capture.delegation_ref_digest,
            format!(
                "sha256:{:x}",
                Sha256::digest(b"delegation:exact-result-projection")
            )
        );
        let settled = runtime
            .resolve_live_delegation_result_delivery(
                &capture.authority,
                LiveDelegationResultDeliveryObservation::Delivered,
            )
            .await
            .expect("recover terminal provider-delivery resolution with the same authority");
        let LiveDelegationResultDeliveryResolution::Resolved(settled) = settled else {
            return Err("delivered terminal authority cannot become ambiguity recovery".into());
        };
        assert_eq!(
            settled.observation(),
            LiveDelegationResultDeliveryObservation::Delivered
        );
        assert_eq!(settled.authority().operation(), &operation);
        assert!(
            !coordinator
                .retained
                .lock()
                .await
                .contains_key(operation.operation_id()),
            "terminal provider acknowledgement retires exact retained custody"
        );
        Ok(())
    }

    #[test]
    fn responses_execution_requires_the_current_canonical_source_member() {
        let session_id = SessionId::new();
        let binding = test_runtime_binding(session_id.clone(), "channel:durable-owner", 9);
        let admission = test_bridge_admission(session_id, binding.clone(), "personal-agent");
        assert!(live_bridge_admission_matches_current_owner(
            &admission,
            &binding,
            &AgentIdentity::from("personal-agent")
        ));
        assert!(!live_bridge_admission_matches_current_owner(
            &admission,
            &binding,
            &AgentIdentity::from("helper-agent")
        ));

        let stale = test_runtime_binding(SessionId::new(), "channel:durable-owner", 10);
        assert!(!live_bridge_admission_matches_current_owner(
            &admission,
            &stale,
            &AgentIdentity::from("personal-agent")
        ));
    }

    #[tokio::test]
    async fn terminal_recording_retries_transient_custody_and_stops_on_exact_receipt() {
        let session_id = SessionId::new();
        let binding = test_runtime_binding(session_id.clone(), "terminal-retry", 1);
        let admission = test_bridge_admission(session_id, binding, "personal-agent");
        let receipt = LiveBridgeExecutionTerminalReceipt::__test_new(
            admission,
            meerkat_core::MeerkatExecutionTerminal::Cancelled,
            None,
        );
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let recovered = record_live_bridge_terminal_with_typed_recovery({
            let attempts = Arc::clone(&attempts);
            move || {
                let attempts = Arc::clone(&attempts);
                let receipt = receipt.clone();
                async move {
                    if attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                        Err(meerkat_runtime::RuntimeDriverError::RecoveryBackoff {
                            reason: "transient test recovery".to_string(),
                        })
                    } else {
                        Ok(receipt)
                    }
                }
            }
        })
        .await
        .expect("exact terminal receipt must settle transient custody");

        assert_eq!(
            recovered.terminal(),
            meerkat_core::MeerkatExecutionTerminal::Cancelled
        );
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn terminal_recording_never_retries_destroyed_session_authority() {
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let error = record_live_bridge_terminal_with_typed_recovery({
            let attempts = Arc::clone(&attempts);
            move || {
                let attempts = Arc::clone(&attempts);
                async move {
                    attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Err::<LiveBridgeExecutionTerminalReceipt, _>(
                        meerkat_runtime::RuntimeDriverError::NotReady {
                            state: meerkat_runtime::RuntimeState::Destroyed,
                        },
                    )
                }
            }
        })
        .await
        .expect_err("nonretryable mismatch must retain terminal custody");

        assert!(matches!(
            error,
            meerkat_runtime::RuntimeDriverError::NotReady {
                state: meerkat_runtime::RuntimeState::Destroyed
            }
        ));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A session whose host store scope the store refuses settles an outcome
    /// append once: a resend made in place would meet the same refusal. A
    /// store that could not serve now stays transient.
    #[test]
    fn a_store_refusal_until_reopen_settles_the_append_once() {
        use meerkat_core::service::SessionError;
        use meerkat_runtime::store::{RefusedScope, RuntimeStoreError};

        for refusal in [
            RuntimeStoreError::ScopeRefused {
                scopes: vec![RefusedScope::new("rt:refused", "the store refused a batch")],
            },
            RuntimeStoreError::RealmRefused {
                cause: "fenced out".to_string(),
            },
        ] {
            assert!(
                !session_error_is_transient(&SessionError::Store(Box::new(refusal.clone()))),
                "{refusal:?}"
            );
        }
        assert!(session_error_is_transient(&SessionError::Store(Box::new(
            RuntimeStoreError::Unavailable("down".to_string())
        ))));
    }

    #[tokio::test]
    async fn outcome_projection_retries_transient_append_until_exact_success() {
        let operation_id = OperationId::new();
        let shutdown = CancellationToken::new();
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let result = retry_responses_outcome_custody_step(
            &operation_id,
            &shutdown,
            "test-transient-append",
            {
                let attempts = Arc::clone(&attempts);
                move || {
                    let attempts = Arc::clone(&attempts);
                    async move {
                        if attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                            Err("transient append failure")
                        } else {
                            Ok(meerkat_core::AppendSystemContextStatus::Applied)
                        }
                    }
                }
            },
        )
        .await;

        assert_eq!(
            result,
            Some(meerkat_core::AppendSystemContextStatus::Applied)
        );
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn ambiguous_outcome_projection_replay_converges_as_duplicate_without_second_effect() {
        let operation_id = OperationId::new();
        let shutdown = CancellationToken::new();
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let committed_effects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let result = retry_responses_outcome_custody_step(
            &operation_id,
            &shutdown,
            "test-ambiguous-append",
            {
                let attempts = Arc::clone(&attempts);
                let committed_effects = Arc::clone(&committed_effects);
                move || {
                    let attempts = Arc::clone(&attempts);
                    let committed_effects = Arc::clone(&committed_effects);
                    async move {
                        let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if attempt == 0 {
                            committed_effects.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            Err("append committed but acknowledgement was lost")
                        } else {
                            Ok(meerkat_core::AppendSystemContextStatus::Duplicate)
                        }
                    }
                }
            },
        )
        .await;

        assert_eq!(
            result,
            Some(meerkat_core::AppendSystemContextStatus::Duplicate)
        );
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(
            committed_effects.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the stable append identity admits only one durable source-context effect"
        );
    }

    #[tokio::test]
    async fn projection_retry_shutdown_hands_unsettled_custody_to_restart_reconciliation() {
        let operation_id = OperationId::new();
        let shutdown = CancellationToken::new();
        let attempted = Arc::new(tokio::sync::Notify::new());
        let custody = Arc::new(Mutex::new(Some(PendingResponsesTerminalCustody {
            executor_terminal: DurableExecutorTerminalKind::Completed,
            bridge_terminal: LiveBridgeOperationTerminal::completed(
                "durable executor result",
                LIVE_DELEGATION_RESULT_BYTES,
            )
            .expect("test terminal"),
            result_digest: Some("sha256:test-result".to_string()),
            retirement_error: None,
        })));
        let retry_shutdown = shutdown.clone();
        let retry_attempted = Arc::clone(&attempted);
        let retry_custody = Arc::clone(&custody);
        let retry = tokio::spawn(async move {
            let result = retry_responses_outcome_custody_step(
                &operation_id,
                &retry_shutdown,
                "test-shutdown-handoff",
                move || {
                    retry_attempted.notify_one();
                    async { Err::<(), _>("projection remains unavailable") }
                },
            )
            .await;
            if result.is_some() {
                retry_custody.lock().await.take();
            }
            result
        });

        attempted.notified().await;
        shutdown.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(1), retry)
            .await
            .expect("shutdown must bound local projection retry")
            .expect("projection retry task joins");
        assert_eq!(result, None, "shutdown never fabricates projection success");
        assert!(
            custody.lock().await.is_some(),
            "unsettled terminal custody remains available for durable restart reconciliation"
        );
    }

    #[test]
    fn projection_retry_shutdown_waits_for_last_coordinator_owner() {
        let shutdown = Arc::new(ResponsesProjectionShutdown {
            cancellation: CancellationToken::new(),
        });
        let observation = shutdown.cancellation.clone();
        let second_owner = Arc::clone(&shutdown);

        drop(shutdown);
        assert!(
            !observation.is_cancelled(),
            "one coordinator clone cannot terminate shared projection custody"
        );
        drop(second_owner);
        assert!(
            observation.is_cancelled(),
            "last coordinator owner hands pending projection to restart recovery"
        );
    }

    #[tokio::test]
    async fn retirement_debt_converges_for_receipt_first_and_provider_first_orderings() {
        for channel in ["receipt-first", "provider-first"] {
            let session_id = SessionId::new();
            let binding = test_runtime_binding(session_id.clone(), channel, 1);
            let admission = test_bridge_admission(session_id.clone(), binding, "personal-agent");
            let pending = Mutex::new(PendingResponsesRetirementMap::new());

            reconcile_responses_retirement_custody(
                &pending,
                &session_id,
                admission.operation(),
                LiveBridgeRetirementDisposition::Unsettled,
            )
            .await;
            assert_eq!(pending.lock().await.len(), 1);

            reconcile_responses_retirement_custody(
                &pending,
                &session_id,
                admission.operation(),
                LiveBridgeRetirementDisposition::Retired,
            )
            .await;
            assert!(
                pending.lock().await.is_empty(),
                "the second persisted fact closes exact retirement debt regardless of ordering"
            );
        }
    }

    #[tokio::test]
    async fn close_after_projection_before_submission_keeps_only_exact_retirement_debt() {
        let session_id = SessionId::new();
        let binding = test_runtime_binding(session_id.clone(), "close-retirement-debt", 1);
        let admission = test_bridge_admission(session_id.clone(), binding, "personal-agent");
        let pending = Mutex::new(PendingResponsesRetirementMap::new());

        reconcile_responses_retirement_custody(
            &pending,
            &session_id,
            admission.operation(),
            LiveBridgeRetirementDisposition::Unsettled,
        )
        .await;
        let retained = pending
            .lock()
            .await
            .get(admission.operation().operation_id())
            .cloned()
            .expect("projection-first operation retains retirement debt");
        assert_eq!(retained.0, session_id);
        assert_eq!(&retained.1, admission.operation());

        reconcile_responses_retirement_custody(
            &pending,
            &session_id,
            admission.operation(),
            LiveBridgeRetirementDisposition::Retired,
        )
        .await;
        assert!(pending.lock().await.is_empty());
    }

    #[test]
    fn channel_shutdown_never_cancels_an_already_accepted_terminal() {
        let pending = PendingResponsesTerminalCustody {
            executor_terminal: DurableExecutorTerminalKind::Completed,
            bridge_terminal: LiveBridgeOperationTerminal::completed(
                "actual executor result",
                LIVE_DELEGATION_RESULT_BYTES,
            )
            .expect("test terminal"),
            result_digest: Some("sha256:test-result".to_string()),
            retirement_error: None,
        };
        let delivery_fenced = std::sync::atomic::AtomicBool::new(false);

        assert!(accepted_terminal_blocks_operation_cancellation(Some(
            &pending
        )));
        assert!(fence_provider_delivery_for_accepted_terminal(
            Some(&pending),
            &delivery_fenced,
        ));
        assert!(delivery_fenced.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(
            pending.executor_terminal,
            DurableExecutorTerminalKind::Completed,
            "bridge shutdown custody preserves the ordinary executor's actual terminal separately"
        );
        assert_eq!(
            pending.bridge_terminal.terminal(),
            meerkat_core::MeerkatExecutionTerminal::Completed,
            "channel shutdown never rewrites the executor's actual terminal"
        );
        assert_eq!(
            provider_output_after_delivery_fence(pending.bridge_terminal.clone(), true),
            None,
            "delivery fencing suppresses provider output without rewriting the physical terminal"
        );
        assert_eq!(
            pending.bridge_terminal.terminal(),
            meerkat_core::MeerkatExecutionTerminal::Completed,
            "provider suppression leaves the accepted physical terminal intact"
        );
        assert!(!accepted_terminal_blocks_operation_cancellation(None));
        let unaccepted_delivery = std::sync::atomic::AtomicBool::new(false);
        assert!(!fence_provider_delivery_for_accepted_terminal(
            None,
            &unaccepted_delivery,
        ));
        assert!(!unaccepted_delivery.load(std::sync::atomic::Ordering::Acquire));
    }

    #[tokio::test]
    async fn prepared_bound_channel_deactivates_without_starting_a_run() {
        let channels = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let binding = test_runtime_binding(SessionId::new(), "live-prepared", 1);
        reserve_bound_channel(&channels, binding.clone())
            .await
            .expect("reserve prepared channel");

        release_bound_channel(&channels, &binding)
            .await
            .expect("prepared deactivate is idempotent cleanup");

        assert!(channels.lock().await.is_empty());
    }

    #[tokio::test]
    async fn running_bound_channel_cancel_waits_for_run_completion() {
        let channels = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let binding = test_runtime_binding(SessionId::new(), "live-running", 1);
        reserve_bound_channel(&channels, binding.clone())
            .await
            .expect("reserve running channel");
        let cancellation = begin_bound_channel_run(&channels, &binding)
            .await
            .expect("begin exact channel run");

        let release_channels = Arc::clone(&channels);
        let release_binding = binding.clone();
        let release = tokio::spawn(async move {
            release_bound_channel(&release_channels, &release_binding).await
        });
        cancellation.cancelled().await;
        tokio::task::yield_now().await;
        assert!(
            !release.is_finished(),
            "deactivate returned before run exit"
        );

        finish_bound_channel_run(&channels, &binding).await;
        tokio::time::timeout(std::time::Duration::from_secs(1), release)
            .await
            .expect("deactivate cannot miss completion notification")
            .expect("deactivate task joins")
            .expect("deactivate succeeds");
        assert!(channels.lock().await.is_empty());
    }

    #[tokio::test]
    async fn completion_race_cannot_strand_bound_channel_deactivation() {
        for generation in 1..=64 {
            let channels = Arc::new(Mutex::new(std::collections::HashMap::new()));
            let binding =
                test_runtime_binding(SessionId::new(), "live-completion-race", generation);
            reserve_bound_channel(&channels, binding.clone())
                .await
                .expect("reserve raced channel");
            begin_bound_channel_run(&channels, &binding)
                .await
                .expect("begin raced run");

            let release_channels = Arc::clone(&channels);
            let release_binding = binding.clone();
            let release = tokio::spawn(async move {
                release_bound_channel(&release_channels, &release_binding).await
            });
            finish_bound_channel_run(&channels, &binding).await;
            tokio::time::timeout(std::time::Duration::from_secs(1), release)
                .await
                .expect("notification race cannot hang")
                .expect("raced deactivate task joins")
                .expect("raced deactivate succeeds");
            assert!(channels.lock().await.is_empty());
        }
    }

    #[tokio::test]
    async fn stale_bound_channel_deactivation_is_rejected_and_repeat_is_idempotent() {
        let channels = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let session_id = SessionId::new();
        let current = test_runtime_binding(session_id.clone(), "live-stale", 1);
        let stale = test_runtime_binding(session_id, "live-stale", 2);
        reserve_bound_channel(&channels, current.clone())
            .await
            .expect("reserve current channel");

        let error = release_bound_channel(&channels, &stale)
            .await
            .expect_err("stale incarnation cannot deactivate current channel");
        assert!(error.contains("does not match"));
        assert_eq!(channels.lock().await.len(), 1);

        release_bound_channel(&channels, &current)
            .await
            .expect("current prepared channel deactivates");
        release_bound_channel(&channels, &current)
            .await
            .expect("repeated deactivation is idempotent");
        assert!(channels.lock().await.is_empty());
    }

    #[test]
    fn one_result_delivery_reservation_prevents_duplicate_parent_context() {
        let mut result = RetainedDelegationResult::default();
        let first = result.reserve_delivery().expect("first reservation");
        assert!(result.reserve_delivery().is_none());

        result.release_delivery(first);
        assert!(result.reserve_delivery().is_some());

        result.terminal_ineligible = true;
        assert!(result.reserve_delivery().is_none());
    }

    #[test]
    fn responses_submission_digest_is_exact_and_separate_from_execution_terminal() {
        let terminal = LiveBridgeOperationTerminal::completed("exact output", 1024)
            .expect("completed terminal");
        let execution_digest =
            live_bridge_execution_result_digest(&terminal).expect("execution digest");
        let first =
            live_bridge_submission_output_digest("exact output").expect("submission digest");
        let second =
            live_bridge_submission_output_digest("exact output").expect("stable submission digest");
        assert_eq!(first, second);
        assert_ne!(first, execution_digest);
        assert!(live_bridge_submission_output_digest("").is_err());
    }

    #[tokio::test]
    async fn channel_shutdown_cancels_and_joins_owned_recovery() {
        let cancellation = CancellationToken::new();
        let waiter = cancellation.clone();
        let task = tokio::spawn(async move {
            waiter.cancelled().await;
        });
        let owned = OwnedResultRecovery {
            session_id: SessionId::new(),
            channel_id: meerkat_core::LiveChannelId::new("channel:shutdown"),
            cancellation,
            task,
        };
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            cancel_and_settle_result_recovery(owned),
        )
        .await
        .expect("recovery shutdown converges");
    }

    #[tokio::test]
    async fn failed_ambiguity_recovery_is_observed_once_without_blind_replay() {
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = Arc::clone(&attempts);
        let outcome =
            await_result_recovery_attempt_or_shutdown(CancellationToken::new(), async move {
                observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err::<(), _>("partially realized")
            })
            .await;
        assert_eq!(outcome, Some(Err("partially realized")));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn running_bridge_without_durable_child_is_broken_and_never_replayable() {
        let disposition = ExperimentalLiveDelegationCoordinator::classify_absent_responses_executor(
            DurableBoundedMemberState::Absent,
            meerkat_core::LiveBridgeOperationPhase::ExecutionRunning,
        );
        assert!(matches!(
            disposition,
            ExperimentalResponsesRestartDisposition::Broken { .. }
        ));
        assert!(matches!(
            ExperimentalLiveDelegationCoordinator::classify_absent_responses_executor(
                DurableBoundedMemberState::Absent,
                meerkat_core::LiveBridgeOperationPhase::PreFinalInference,
            ),
            ExperimentalResponsesRestartDisposition::NoExecutorBeforeFinalInput
        ));
    }
}

#[cfg(test)]
mod start_failure_tests {
    use super::*;

    #[test]
    fn source_busy_start_failure_is_typed_not_stringified() {
        let error = DelegationExecutionError::SourceBusy {
            source_identity: AgentIdentity::from("voice-executor"),
            waited_ms: 20_000,
        };
        let failure = LiveDelegationStartFailure::from(&error);
        assert_eq!(
            failure,
            LiveDelegationStartFailure::SourceBusy {
                source_identity: AgentIdentity::from("voice-executor"),
                waited_ms: 20_000,
            }
        );
        assert_eq!(failure.kind(), "source_busy");
        assert!(
            failure
                .to_string()
                .contains("still mid-turn after 20000 ms")
        );
    }
}
