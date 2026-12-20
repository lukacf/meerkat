//! In-memory runtime implementation of the shared async-operation lifecycle seam.
//!
//! Per-operation canonical lifecycle state lives in the MeerkatMachine DSL
//! authority (`op_statuses`, `op_terminal_outcomes`, `op_kinds`,
//! `op_sources`, `op_peer_ready`, `op_progress_counts`, `active_op_count`,
//! `wait_active`, `wait_operation_ids`). This shell layer owns pure mechanics: watcher
//! channels, timestamps, peer handles, snapshot assembly, FIFO eviction
//! bookkeeping, the completion feed buffer, and typed delivery of generated
//! admission/rejection feedback.
//!
//! Per-transition legality ("is `CompleteOp` legal on a `Provisioning` op?")
//! is NOT owned by the shell — it lives in the DSL's `from_status_valid`
//! guards on each op-lifecycle transition. The shell's only job on a
//! `GuardRejected` rejection is to ask the generated rejection resolver for
//! the public result class.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::task::{Context, Poll};

use meerkat_core::completion_feed::{
    CompletionBatch, CompletionEntry, CompletionFeed, CompletionSeq,
};

#[cfg(target_arch = "wasm32")]
use crate::tokio;
use meerkat_core::lifecycle::{RunId, WaitRequestId};
use meerkat_core::ops_lifecycle::{
    CompletionCursorConsumer, DEFAULT_MAX_COMPLETED, OperationCompletionWakeClass,
    OperationCompletionWatch, OperationId, OperationKind, OperationLifecycleAction,
    OperationLifecycleSnapshot, OperationPeerHandle, OperationProgressUpdate,
    OperationPublicResultClass, OperationResult, OperationSource, OperationSpec, OperationStatus,
    OperationTerminalOutcome, OpsLifecycleError, OpsLifecycleRegistry, OpsOwnerAdmission,
    WaitAllResult, WaitAllSatisfied,
};
use meerkat_core::time_compat::{Instant, SystemTime, UNIX_EPOCH};
use meerkat_core::types::SessionId;

use crate::meerkat_machine::dsl as mm_dsl;

// ---------------------------------------------------------------------------
// Serde-only persisted canonical state shells
// ---------------------------------------------------------------------------
//
// These structures preserve the persisted fact shape of `PersistedOpsSnapshot`.
// They are pure serde shells — no methods beyond read-only field accessors,
// no authority behavior. Optional generated facts that can be explicitly
// absent still serialize as present `null` so recovery can distinguish
// generated "none" from a missing persisted fact.

fn deserialize_required_operation_source<'de, D>(
    deserializer: D,
) -> Result<Option<OperationSource>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    <Option<OperationSource> as serde::Deserialize>::deserialize(deserializer)
}

/// Canonical per-operation state as captured in persisted snapshots.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OperationCanonicalState {
    status: OperationStatus,
    kind: OperationKind,
    #[serde(deserialize_with = "deserialize_required_operation_source")]
    operation_source: Option<OperationSource>,
    peer_ready: bool,
    progress_count: u32,
    watcher_count: u32,
    terminal_outcome: Option<OperationTerminalOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completion_sequence: Option<CompletionSeq>,
    terminal_buffered: bool,
}

/// Generated-owned public completion feed fact captured from DSL authority.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CompletionFeedCanonicalState {
    seq: CompletionSeq,
    kind: OperationKind,
    terminal_outcome: OperationTerminalOutcome,
}

/// Canonical registry-level state as captured in persisted snapshots.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RegistryCanonicalState {
    operations: HashMap<OperationId, OperationCanonicalState>,
    completion_feed_entries: HashMap<OperationId, CompletionFeedCanonicalState>,
    completed_order: VecDeque<OperationId>,
    max_completed: usize,
    max_concurrent: Option<usize>,
    active_count: usize,
    wait_request_id: Option<WaitRequestId>,
    wait_operation_ids: Vec<OperationId>,
    next_completion_seq: CompletionSeq,
}

impl RegistryCanonicalState {
    /// Maximum completed operations retained at capture time.
    pub fn max_completed(&self) -> usize {
        self.max_completed
    }

    /// Maximum concurrent non-terminal operations at capture time.
    pub fn max_concurrent(&self) -> Option<usize> {
        self.max_concurrent
    }

    /// Number of operations captured in the snapshot.
    pub fn operation_count(&self) -> usize {
        self.operations.len()
    }

    /// Number of generated-owned public completion feed entries captured.
    pub fn completion_feed_count(&self) -> usize {
        self.completion_feed_entries.len()
    }
}

// ---------------------------------------------------------------------------
// Serializable snapshot for persistence
// ---------------------------------------------------------------------------

/// Serializable snapshot of the ops lifecycle registry state.
///
/// Captured on terminal transitions for durable persistence. Contains
/// canonical state, operation specs, persisted completion feed entries, and
/// consumer cursor values. Wire format preserved verbatim from legacy
/// runtime versions for backward compatibility.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PersistedOpsSnapshot {
    /// Epoch identity at capture time.
    pub epoch_id: meerkat_core::RuntimeEpochId,
    /// Canonical machine-owned state at capture time.
    pub authority_state: RegistryCanonicalState,
    /// Per-operation specs for shell record reconstruction.
    pub operation_specs: HashMap<OperationId, meerkat_core::ops_lifecycle::OperationSpec>,
    /// Persisted completion feed projection metadata. Canonical feed truth is
    /// captured in `authority_state.completion_feed_entries`.
    pub completion_entries: Vec<CompletionEntry>,
    /// Exact bounded public-feed retention observed with `completion_entries`.
    ///
    /// Released 0.8.10 snapshots predate this carrier. Recovery of that
    /// released shape preserves the retained public suffix but does not invent
    /// an eviction gap from the sparse global completion sequence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completion_feed_retention: Option<PersistedCompletionFeedRetention>,
    /// Consumer cursor snapshot at capture time.
    pub cursors: meerkat_core::EpochCursorSnapshot,
}

impl PersistedOpsSnapshot {
    /// Whether the runtime this snapshot recovers into holds work only a live
    /// runtime does: a completion past every completion-consumer cursor that
    /// the generated wake classifier marks wake-worthy (the recovered runtime
    /// injects it as a continuation), or an operation the generated recovery
    /// classifier retains with no terminal outcome (a running detached job
    /// wait). A classification the generated authority refuses counts as
    /// work.
    ///
    /// The cursors are the ones the snapshot captured. A snapshot persists on
    /// terminal transitions and when the runtime injects a completion (the
    /// injected cursor advances), so an injected completion reads as
    /// delivered here. One the agent applied, or whose cursor write failed,
    /// reads as owed until a later snapshot carries its cursor, exactly as
    /// the recovered runtime reads it.
    pub(crate) fn holds_recovery_work(&self) -> bool {
        let delivered_through = self
            .cursors
            .agent_applied_cursor
            .max(self.cursors.runtime_observed_seq)
            .max(self.cursors.runtime_last_injected_seq);
        // A feed row of an operation whose stored record the recovery
        // discards (an ended operation a durable job record tells) is not
        // restored, so it is no work a recovery would do.
        let completion_owed =
            self.authority_state
                .completion_feed_entries
                .iter()
                .any(|(operation_id, entry)| {
                    entry.seq > delivered_through
                        && !matches!(
                            ShellState::operation_completion_wake_class(operation_id, entry.kind),
                            Ok(OperationCompletionWakeClass::Ignore)
                        )
                        && !self
                            .authority_state
                            .operations
                            .get(operation_id)
                            .is_some_and(|operation| {
                                matches!(
                                    ShellState::recovered_operation_record_disposition(
                                        operation_id,
                                        operation.status,
                                        operation.kind,
                                        operation.terminal_outcome.is_some(),
                                        operation.terminal_outcome.is_some(),
                                        operation.completion_sequence.is_some(),
                                        operation.operation_source.as_ref(),
                                    ),
                                    Ok(RecoveredOperationRecordDisposition::Discard)
                                )
                            })
                });
        completion_owed
            || self
                .authority_state
                .operations
                .iter()
                .any(|(operation_id, operation)| {
                    operation.terminal_outcome.is_none()
                        && !matches!(
                            ShellState::recovered_operation_record_disposition(
                                operation_id,
                                operation.status,
                                operation.kind,
                                false,
                                false,
                                operation.completion_sequence.is_some(),
                                operation.operation_source.as_ref(),
                            ),
                            Ok(RecoveredOperationRecordDisposition::Discard)
                        )
                })
    }
}

/// Store-owned facts about public completion rows actually evicted from the
/// bounded feed projection.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct PersistedCompletionFeedRetention {
    dropped_through: CompletionSeq,
    dropped_count: u64,
}

/// Why a reload cannot keep the operation it was asked to keep
/// ([`crate::RuntimeDriverError::ReloadOperationNotKept`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReloadOperationRefusal {
    /// The operation has ended: the stored row, or the record the replaced
    /// registration handed over, holds it past its running state.
    Ended,
    /// What stands under the operation's id is of another kind or source
    /// than the reload was asked to keep.
    AnotherKindOrSource,
    /// The operation's spec belongs to a different owner session.
    AnotherOwner,
    /// The stored row carries another epoch than the registration the
    /// reload replaces: another registration began it.
    AnotherEpoch,
}

impl std::fmt::Display for ReloadOperationRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Ended => "the operation has ended",
            Self::AnotherKindOrSource => "what stands under its id is of another kind or source",
            Self::AnotherOwner => "the operation belongs to another owner session",
            Self::AnotherEpoch => {
                "the stored row is of another epoch than the registration the reload replaces"
            }
        })
    }
}

impl ReloadOperationRefusal {
    /// The refusal's token for structured data: `ended`,
    /// `another_kind_or_source`, `another_owner` or `another_epoch`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ended => "ended",
            Self::AnotherKindOrSource => "another_kind_or_source",
            Self::AnotherOwner => "another_owner",
            Self::AnotherEpoch => "another_epoch",
        }
    }
}

/// Why a registry was not recovered with the operation a reload was asked
/// to keep.
#[derive(Debug)]
pub(crate) enum OperationRetentionError {
    /// The reload cannot keep the operation. Nothing was recovered.
    Refused {
        operation_id: OperationId,
        refusal: ReloadOperationRefusal,
    },
    /// The recovery itself failed.
    Lifecycle(OpsLifecycleError),
}

impl std::fmt::Display for OperationRetentionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused {
                operation_id,
                refusal,
            } => write!(f, "cannot keep operation {operation_id}: {refusal}"),
            Self::Lifecycle(error) => write!(f, "{error}"),
        }
    }
}

/// What a recovery answers when the operation it was asked to keep is not
/// held where it must be: by the stored row, or by the sealed snapshot the
/// replaced registration handed over.
fn preservation_request_matched_nothing(operation_id: &OperationId) -> OpsLifecycleError {
    OpsLifecycleError::Internal(format!(
        "ReloadRequired preservation request did not match exact durable operation {operation_id}"
    ))
}

/// Which operations a stored snapshot holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoredForm {
    /// Every operation inside the retention bound: the form every terminal
    /// transition stores.
    Whole,
    /// The form a registration keeps across its end for an untold end: the
    /// whole form without the operations whose end a durable job record
    /// tells. Written once, at the registry's retirement.
    KeptForAnUntoldEnd,
}

#[derive(Debug)]
pub struct OpsLifecyclePersistenceRequest {
    snapshot: PersistedOpsSnapshot,
    result_tx: std::sync::mpsc::SyncSender<Result<(), OpsLifecycleError>>,
}

impl OpsLifecyclePersistenceRequest {
    pub fn snapshot(&self) -> &PersistedOpsSnapshot {
        &self.snapshot
    }

    pub fn complete(self, result: Result<(), OpsLifecycleError>) {
        let _ = self.result_tx.send(result);
    }
}

/// A snapshot handed to the persistence worker, whose answer is still to
/// come.
#[derive(Debug)]
struct PendingPersist {
    result_rx: std::sync::mpsc::Receiver<Result<(), OpsLifecycleError>>,
}

impl PendingPersist {
    /// Wait for the worker's durable-store result. Returning success only
    /// means the snapshot write itself succeeded.
    ///
    /// The caller holds its turn among the registry's writers and has let
    /// the registry's state go ([`StateWrite::into_turn`]): a reader is
    /// answered during this wait, and no other writer changes the registry
    /// meanwhile. The wait is made without keeping a runtime worker's queue
    /// behind it ([`crate::worker_wait::wait_for_a_store_write`]).
    fn wait(self) -> Result<(), OpsLifecycleError> {
        crate::worker_wait::wait_for_a_store_write(|| self.result_rx.recv()).map_err(|_| {
            OpsLifecycleError::Internal(
                "ops lifecycle persistence worker dropped terminal snapshot before confirming durability"
                    .into(),
            )
        })?
    }
}

/// A terminal transition between its two holds of the registry's state: it
/// was applied, its snapshot was captured and handed to the persistence
/// worker, and the state was put back as it was before.
struct StagedTerminalTransition {
    /// The authority's state with the transition applied: the state the
    /// snapshot handed to the worker was captured from. It becomes the
    /// registry's once the store has answered for that snapshot.
    applied: mm_dsl::MeerkatMachineAuthoritySnapshot,
    pending: PendingPersist,
}

// ---------------------------------------------------------------------------
// Concrete completion feed buffer
// ---------------------------------------------------------------------------

/// Shared inner state of the completion feed buffer.
///
/// Protected by the registry's `RwLock<ShellState>` for writes, and by its
/// own `RwLock` for reads by external consumers (agent boundary, idle wake).
#[derive(Debug)]
struct FeedBufferInner {
    entries: VecDeque<CompletionEntry>,
    watermark: CompletionSeq,
    dropped_through: CompletionSeq,
    dropped_count: u64,
    max_retained: usize,
}

/// Shared completion feed buffer owned by the runtime registry.
///
/// The registry writes entries under its own write lock. External consumers
/// read through the [`RuntimeCompletionFeed`] handle.
#[derive(Debug)]
struct FeedBuffer {
    inner: RwLock<FeedBufferInner>,
    /// Atomic mirror of watermark for lock-free `watermark()` reads.
    watermark_atomic: AtomicU64,
    /// Notifies all waiters when new entries are appended.
    notify: tokio::sync::Notify,
}

impl FeedBuffer {
    fn new(max_retained: usize) -> Self {
        Self {
            inner: RwLock::new(FeedBufferInner {
                entries: VecDeque::new(),
                watermark: 0,
                dropped_through: 0,
                dropped_count: 0,
                max_retained,
            }),
            watermark_atomic: AtomicU64::new(0),
            notify: tokio::sync::Notify::new(),
        }
    }

    fn push(&self, entry: CompletionEntry, kept: &[&OperationId]) {
        let mut inner = self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let seq = entry.seq;
        inner.entries.push_back(entry);
        inner.watermark = seq;

        // Evict oldest if over capacity. The row of an operation the
        // registry keeps past its own retention bound (`kept`) is passed
        // over and does not count toward the capacity: the projection and
        // the generated authority share one retention boundary.
        let mut passed = 0;
        while inner.entries.len() > inner.max_retained + passed {
            if inner
                .entries
                .get(passed)
                .is_some_and(|row| kept.contains(&&row.operation_id))
            {
                passed += 1;
                continue;
            }
            if let Some(dropped) = inner.entries.remove(passed) {
                inner.dropped_through = inner.dropped_through.max(dropped.seq);
                inner.dropped_count = inner.dropped_count.saturating_add(1);
            }
        }

        drop(inner);

        self.watermark_atomic.store(seq, Ordering::Release);
        self.notify.notify_waiters();
    }

    fn recover_evicted_prefix(
        &self,
        retention: PersistedCompletionFeedRetention,
    ) -> Result<(), OpsLifecycleError> {
        let PersistedCompletionFeedRetention {
            dropped_through,
            dropped_count,
        } = retention;
        if (dropped_through == 0) != (dropped_count == 0) || dropped_count > dropped_through {
            return Err(OpsLifecycleError::Internal(
                "persisted completion-feed retention carrier is inconsistent".to_string(),
            ));
        }
        if dropped_count == 0 {
            return Ok(());
        }
        let mut inner = self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.dropped_through = dropped_through;
        inner.dropped_count = dropped_count;
        Ok(())
    }
}

/// Read-only handle to the runtime completion feed.
///
/// Implements [`CompletionFeed`] for external consumers. Obtained via
/// [`RuntimeOpsLifecycleRegistry::completion_feed()`].
#[derive(Debug, Clone)]
pub struct RuntimeCompletionFeed {
    buffer: Arc<FeedBuffer>,
    /// Generated completion-feed authority used only to reconstruct a suffix
    /// that rolled out of the bounded public projection. Weak avoids a
    /// registry/feed cycle; if the owner is gone the typed gap remains.
    authority: std::sync::Weak<RwLock<ShellState>>,
}

impl CompletionFeed for RuntimeCompletionFeed {
    fn watermark(&self) -> CompletionSeq {
        self.buffer.watermark_atomic.load(Ordering::Acquire)
    }

    fn list_since(&self, after_seq: CompletionSeq) -> CompletionBatch {
        let inner = self
            .buffer
            .inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entries: Vec<CompletionEntry> = inner
            .entries
            .iter()
            .filter(|e| e.seq > after_seq)
            .cloned()
            .collect();
        let watermark = inner.watermark;
        let dropped_count = inner.dropped_count;
        // Rows the projection still holds at or below its dropped prefix:
        // only a row kept with an operation past the retention bound can be
        // there. It was not dropped, so it is no part of the gap.
        let kept_below_dropped = inner
            .entries
            .iter()
            .filter(|entry| entry.seq <= inner.dropped_through)
            .count() as u64;
        let batch = CompletionBatch {
            entries,
            watermark,
            dropped_through: inner.dropped_through,
        };
        drop(inner);

        if batch.gap_after(after_seq).is_none() {
            return batch;
        }

        let Some(authority) = self.authority.upgrade() else {
            return batch;
        };
        let state = authority
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Ok(authority_entries) = state.completion_feed_authority_entries() else {
            // Keep the typed gap visible. A consumer must fail closed rather
            // than accepting a suffix that generated authority could not
            // reconstruct.
            return batch;
        };
        let reconstructed_dropped_count = (authority_entries
            .values()
            .filter(|entry| entry.seq <= batch.dropped_through)
            .count() as u64)
            .saturating_sub(kept_below_dropped);
        if reconstructed_dropped_count != dropped_count {
            // The public projection says more feed entries were evicted than
            // generated authority can reproduce. Keep the gap typed rather
            // than treating a partial reconstruction as complete custody.
            return batch;
        }
        let buffered_projection_by_id: HashMap<OperationId, CompletionEntry> = batch
            .entries
            .iter()
            .cloned()
            .map(|entry| (entry.operation_id.clone(), entry))
            .collect();
        let mut entries = authority_entries
            .into_iter()
            .filter(|(_, entry)| entry.seq > after_seq && entry.seq <= batch.watermark)
            .map(|(operation_id, entry)| {
                if let Some(buffered) = buffered_projection_by_id.get(&operation_id) {
                    return buffered.clone();
                }
                let display_name = state
                    .records
                    .get(&operation_id)
                    .map(|record| record.spec.display_name.clone())
                    .unwrap_or_default();
                let completed_at_ms = state.records.get(&operation_id).and_then(|record| {
                    record
                        .completed_at
                        .map(|completed_at| record.epoch_millis_for_instant(completed_at))
                });
                CompletionEntry {
                    seq: entry.seq,
                    operation_id,
                    kind: entry.kind,
                    display_name,
                    terminal_outcome: entry.terminal_outcome,
                    completed_at_ms,
                }
            })
            .collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.seq);
        CompletionBatch {
            entries,
            watermark: batch.watermark,
            // Generated authority reconstructed the complete semantic suffix,
            // so bounded projection eviction is no longer a consumer gap.
            dropped_through: 0,
        }
    }

    fn wait_for_advance(
        &self,
        after_seq: CompletionSeq,
    ) -> std::pin::Pin<Box<dyn Future<Output = CompletionSeq> + Send + '_>> {
        Box::pin(async move {
            loop {
                // Register the waiter BEFORE reading the watermark.
                // notify_waiters() in push() only wakes already-registered
                // listeners — if we read first and push() lands between the
                // read and notified().await, the wake is lost.
                let notified = self.buffer.notify.notified();
                let current = self.buffer.watermark_atomic.load(Ordering::Acquire);
                if current > after_seq {
                    return current;
                }
                notified.await;
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Shell-only per-operation record (not part of canonical machine state)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct OperationCompletionNotifier {
    tx: tokio::sync::oneshot::Sender<OperationTerminalOutcome>,
}

impl OperationCompletionNotifier {
    fn new(tx: tokio::sync::oneshot::Sender<OperationTerminalOutcome>) -> Self {
        Self { tx }
    }

    fn notify_after_generated_terminal(self, outcome: &OperationTerminalOutcome) {
        let _ = self.tx.send(outcome.clone());
    }
}

fn operation_completion_watch_from_receiver(
    rx: tokio::sync::oneshot::Receiver<OperationTerminalOutcome>,
) -> OperationCompletionWatch {
    Box::pin(async move {
        rx.await
            .map_err(|_| meerkat_core::ops_lifecycle::OperationCompletionWatchError::ChannelClosed)
    })
}

fn resolved_operation_completion_watch(
    outcome: OperationTerminalOutcome,
) -> OperationCompletionWatch {
    Box::pin(async move { Ok(outcome) })
}

/// Shell-owned data for a single operation. Canonical lifecycle state lives in
/// the DSL authority; this struct holds I/O concerns that the DSL has no
/// knowledge of.
#[derive(Debug)]
struct ShellRecord {
    spec: OperationSpec,
    peer_handle: Option<OperationPeerHandle>,
    /// Private waiter plumbing. Notifiers are drained only from
    /// `finalize_terminal()` after the generated authority has accepted and
    /// stored a terminal outcome.
    watchers: Vec<OperationCompletionNotifier>,
    // Monotonic timestamps for elapsed computation
    created_at: Instant,
    started_at: Option<Instant>,
    completed_at: Option<Instant>,
    // Wall-clock anchor captured at creation for epoch millis
    created_at_wall: SystemTime,
}

#[derive(Debug)]
struct PendingWaitState {
    wait_request_id: WaitRequestId,
    sender: tokio::sync::oneshot::Sender<WaitAllSatisfied>,
}

enum WaitAllAuthorityPlan {
    AlreadySatisfied(WaitAllSatisfied),
    ActivateBarrier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecoveredOperationRecordDisposition {
    Retain,
    Discard,
}

impl ShellRecord {
    fn new(spec: OperationSpec) -> Self {
        Self {
            spec,
            peer_handle: None,
            watchers: Vec::new(),
            created_at: Instant::now(),
            started_at: None,
            completed_at: None,
            created_at_wall: SystemTime::now(),
        }
    }

    fn epoch_millis(wall_anchor: &SystemTime) -> u64 {
        wall_anchor
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn epoch_millis_for_instant(&self, instant: Instant) -> u64 {
        // Compute wall time for a given instant using the wall-clock anchor:
        // wall_time = created_at_wall + (instant - created_at)
        let offset = instant.saturating_duration_since(self.created_at);
        let wall = self.created_at_wall + offset;
        Self::epoch_millis(&wall)
    }

    /// Notify all watchers with the given terminal outcome and drain the list.
    fn notify_watchers(&mut self, outcome: &OperationTerminalOutcome) {
        for watcher in std::mem::take(&mut self.watchers) {
            watcher.notify_after_generated_terminal(outcome);
        }
    }

    /// Mark the completion timestamp.
    fn mark_completed(&mut self) {
        self.completed_at = Some(Instant::now());
    }
}

// ---------------------------------------------------------------------------
// Combined shell state: DSL authority + shell records
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct ShellState {
    /// DSL authority — sole source of truth for per-op canonical state.
    dsl: DslAuthority,
    /// Shell-owned per-operation records (specs, watchers, timestamps, peer handles).
    records: HashMap<OperationId, ShellRecord>,
    /// The retained work of the run that started a starter job, by operation:
    /// passive identity data kept beside the machine's starter fact
    /// (`op_starter_work` is the fact; this is what it names). Process-only:
    /// never persisted and never restored, like the fact. Read only when the
    /// machine's classifier says a resume is admissible.
    starter_retained_work: HashMap<OperationId, meerkat_core::retained_work::RetainedWorkIdentity>,
    /// Pending wait-all coordination (oneshot channel).
    pending_wait: Option<PendingWaitState>,
    /// FIFO ordering of completed operation IDs for bounded eviction.
    completed_order: VecDeque<OperationId>,
    /// Maximum completed operations to retain.
    max_completed: usize,
    /// Maximum concurrent non-terminal operations (None = unlimited).
    max_concurrent: Option<usize>,
    /// Oneshot correlation id for the currently-pending `wait_all` future.
    ///
    /// Barrier membership (`wait_operation_ids`) and activation (`wait_active`)
    /// are DSL-owned. This field is pure transport mechanics — the identity
    /// the oneshot sender is tagged with so `Drop` can correlate cancellation.
    wait_request_id: Option<WaitRequestId>,
    /// Shared feed buffer for completion events.
    feed_buffer: Arc<FeedBuffer>,
    /// Persistence channel for durable snapshot writes (set via `set_persistence_channel`).
    persist_tx: Option<crate::tokio::sync::mpsc::UnboundedSender<OpsLifecyclePersistenceRequest>>,
    /// The registration that owned this registry is no longer the session's:
    /// an unregister retired it, or a discard or an exact removal sealed it.
    /// Final. No persistence channel is wired afterwards, and no holder's
    /// change of an operation is admitted ([`ShellState::admit_change`]).
    persistence_sealed: bool,
    /// Epoch ID for persistence snapshots.
    persist_epoch_id: Option<meerkat_core::RuntimeEpochId>,
    /// Shared cursor state for persistence snapshots.
    persist_cursor_state: Option<Arc<meerkat_core::EpochCursorState>>,
    /// Mechanical epoch fence closed by canonical owner teardown.
    ///
    /// Generated authority terminalizes each known operation. This bit closes
    /// the shell admission door so detached callbacks that retained an Arc to
    /// the registry cannot create or mutate operations after unregister.
    owner_retired: bool,
    /// An exact, idle member registration is being closed for a build
    /// edit. The unregister worker owns the strong reference. Dropping
    /// an uncommitted close reopens holder admission without an await.
    build_close: std::sync::Weak<()>,
    operation_ends: crate::tokio::sync::watch::Sender<()>,
    /// Quiescence counter of the session entry that owns this registry (a
    /// private one until [`RuntimeOpsLifecycleRegistry::bind_session_quiescence_counter`]
    /// hands the entry's over, and for a registry no session owns).
    /// Observation only. It lives under this state's lock, not the session
    /// authority's, so a change of this registry's authority bumps it twice,
    /// before and after.
    quiescence: crate::session_quiescence::SessionQuiescenceCounter,
}

/// Who asks the registry for a change of an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangeBy {
    /// A caller that holds the registry: a tool, a delivery, a callback of
    /// work the session started. Admitted only while the owner's admission
    /// is open.
    Holder,
    /// The owner's own teardown, which ends what the registry still holds
    /// live. Admitted until the owner is retired: the registration of a
    /// sealed registry can still be unregistered.
    OwnerTeardown,
}

/// Wrapper around the DSL authority that provides `Debug` output.
///
/// The generated `MeerkatMachineAuthority` does not derive `Debug`, but
/// `ShellState` requires it. This wrapper delegates to the inner state's
/// `Debug` impl.
struct DslAuthority(Box<mm_dsl::MeerkatMachineAuthority>);

impl std::fmt::Debug for DslAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DslAuthority")
            .field("state", self.0.state())
            .finish()
    }
}

/// Create a DSL authority initialized through generated authority. Per-op
/// transitions guard only on `op_statuses.contains_key(operation_id)`, so the
/// phase stays in `Idle` permanently (they all `to Idle`).
fn new_ops_dsl_authority() -> DslAuthority {
    DslAuthority(Box::new(
        crate::meerkat_machine::dsl_authority::new_initialized_authority(
            "ops lifecycle DSL Initialize must be accepted",
        ),
    ))
}

impl ShellState {
    fn new(max_completed: usize, max_concurrent: Option<usize>) -> Self {
        tracing::info!("RuntimeOpsLifecycleRegistry::ShellState creating dsl");
        let dsl = new_ops_dsl_authority();
        tracing::info!("RuntimeOpsLifecycleRegistry::ShellState created dsl");
        // Zero retention cannot preserve even the completion that just
        // advanced the cursor watermark. Normalize it to the smallest sound
        // bounded feed instead of publishing an immediately unauthorized row.
        let max_completed = max_completed.max(1);
        // The projection and generated completion authority must share one
        // retention boundary. A larger shell buffer can retain entries after
        // `EvictCompletedOp` removes their generated classifier, turning a
        // legitimate lagging cursor into an untyped stale-authority exit.
        let feed_capacity = max_completed.max(1);
        tracing::info!(
            feed_capacity,
            "RuntimeOpsLifecycleRegistry::ShellState creating feed buffer"
        );
        let feed_buffer = Arc::new(FeedBuffer::new(feed_capacity));
        tracing::info!("RuntimeOpsLifecycleRegistry::ShellState created feed buffer");
        Self {
            dsl,
            records: HashMap::new(),
            starter_retained_work: HashMap::new(),
            pending_wait: None,
            completed_order: VecDeque::new(),
            max_completed,
            max_concurrent,
            wait_request_id: None,
            // Entries are evicted by the same completed-operation bound as
            // generated authority. FeedBuffer records the exact lost prefix;
            // a lagging consumer therefore receives a typed gap rather than a
            // projection row whose classifier has already disappeared.
            feed_buffer,
            persist_tx: None,
            persistence_sealed: false,
            persist_epoch_id: None,
            persist_cursor_state: None,
            owner_retired: false,
            build_close: std::sync::Weak::new(),
            operation_ends: crate::tokio::sync::watch::channel(()).0,
            quiescence: crate::session_quiescence::SessionQuiescenceCounter::new(),
        }
    }

    fn ensure_owner_active(&self) -> Result<(), OpsLifecycleError> {
        if self.owner_retired {
            Err(OpsLifecycleError::OwnerRetired)
        } else {
            Ok(())
        }
    }

    /// The door of every change of an operation: a registration, a
    /// transition, a rollback.
    ///
    /// A holder's change is admitted only while the owner's admission is
    /// open. A registry whose owner is retired refuses it, and so does a
    /// sealed one: its registration left the session without an unregister,
    /// the stored row is the authority, and a change applied here would be
    /// answered `Ok` to a caller while nobody reads it and nothing stores
    /// it. Both answer [`OpsLifecycleError::OwnerRetired`];
    /// [`OpsLifecycleRegistry::owner_admission`] tells the two apart.
    ///
    /// What is not a change of an operation keeps
    /// [`Self::ensure_owner_active`]: reads, a wait for ends, the collection
    /// of ended operations, the completion cursors and the starter-job
    /// facts, none of which a sealed registry stores.
    fn admit_change(&self, by: ChangeBy) -> Result<(), OpsLifecycleError> {
        if by == ChangeBy::Holder && self.build_close.strong_count() > 0 {
            return Err(OpsLifecycleError::Unsupported(
                "this registration is closing for a member build update".to_owned(),
            ));
        }
        let closed = match by {
            ChangeBy::Holder => self.owner_retired || self.persistence_sealed,
            ChangeBy::OwnerTeardown => self.owner_retired,
        };
        if closed {
            Err(OpsLifecycleError::OwnerRetired)
        } else {
            Ok(())
        }
    }

    /// Apply a DSL input, mapping transition errors into
    /// [`OpsLifecycleError::Internal`]. Callers that need to distinguish
    /// guard rejections (legal-transition violations) from internal desync
    /// should use [`Self::dsl_apply_raw`] and classify the error themselves;
    /// this helper is for DSL inputs whose preconditions the caller has
    /// already fully validated (e.g., `RequestWaitAll`, `SatisfyWaitAll`).
    fn dsl_apply(
        &mut self,
        input: mm_dsl::MeerkatMachineInput,
        context: &str,
    ) -> Result<(), OpsLifecycleError> {
        self.dsl_apply_raw(input).map_err(|err| {
            OpsLifecycleError::Internal(format!("DSL rejected ops transition ({context}): {err:?}"))
        })
    }

    /// Apply a DSL input, returning the raw kernel-level rejection so callers
    /// can distinguish `GuardRejected` (a legitimate legality violation, e.g.,
    /// `complete_operation` on a `Provisioning` op) from
    /// `NoMatchingTransition` (a shell/DSL desync). Op-lifecycle entry points
    /// feed guard rejections into generated rejection feedback before surfacing
    /// public result classes.
    fn dsl_apply_raw(
        &mut self,
        input: mm_dsl::MeerkatMachineInput,
    ) -> Result<(), mm_dsl::MeerkatMachineTransitionError> {
        crate::session_quiescence::doors::counted_apply_under_other_lock(
            &mut self.dsl.0,
            &self.quiescence,
            input,
        )
        .map(|_transition| ())
    }

    fn dsl_apply_with_effects(
        &mut self,
        input: mm_dsl::MeerkatMachineInput,
        context: &str,
    ) -> Result<Vec<mm_dsl::MeerkatMachineEffect>, OpsLifecycleError> {
        let transition = crate::session_quiescence::doors::counted_apply_under_other_lock(
            &mut self.dsl.0,
            &self.quiescence,
            input,
        )
        .map_err(|err| {
            OpsLifecycleError::Internal(format!("DSL rejected ops transition ({context}): {err:?}"))
        })?;
        Ok(transition.into_effects())
    }

    /// Fail-closed read of a typed terminal payload entry: the payload IS the
    /// domain [`OperationTerminalOutcome`] (K8b fold — no JSON codec), but the
    /// shell still refuses to surface a payload whose variant disagrees with
    /// the recorded discriminant.
    fn checked_terminal_payload(
        kind: mm_dsl::OperationTerminalOutcomeKind,
        payload: &OperationTerminalOutcome,
        authority: &str,
        operation_id: &str,
    ) -> Result<OperationTerminalOutcome, OpsLifecycleError> {
        if mm_dsl::OperationTerminalOutcomeKind::from(payload) != kind {
            return Err(OpsLifecycleError::Internal(format!(
                "{authority} payload variant for {operation_id} does not match terminal outcome discriminant"
            )));
        }
        Ok(payload.clone())
    }

    /// Read the DSL operation status for `id`, or `None` if not registered.
    fn status(&self, id: &OperationId) -> Option<OperationStatus> {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        self.dsl
            .0
            .state()
            .op_statuses
            .get(&id_key)
            .copied()
            .map(OperationStatus::from)
    }

    fn require_status(&self, id: &OperationId) -> Result<OperationStatus, OpsLifecycleError> {
        self.status(id).ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated op lifecycle authority missing status for {id}"
            ))
        })
    }

    /// Read the DSL operation kind for `id`, or `None` if not registered.
    fn kind(&self, id: &OperationId) -> Option<OperationKind> {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        self.dsl
            .0
            .state()
            .op_kinds
            .get(&id_key)
            .copied()
            .map(OperationKind::from)
    }

    fn require_kind(&self, id: &OperationId) -> Result<OperationKind, OpsLifecycleError> {
        self.kind(id).ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated op lifecycle authority missing kind for {id}"
            ))
        })
    }

    fn operation_source(
        &self,
        id: &OperationId,
    ) -> Result<Option<OperationSource>, OpsLifecycleError> {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        self.dsl
            .0
            .state()
            .op_sources
            .get(&id_key)
            .map(|source| {
                source.to_domain().map_err(|error| {
                    OpsLifecycleError::Internal(format!(
                        "generated operation source authority has invalid source for {id}: {error}"
                    ))
                })
            })
            .transpose()
    }

    fn child_session_id_from_operation_source(
        operation_source: Option<&OperationSource>,
    ) -> Option<SessionId> {
        match operation_source {
            Some(OperationSource::SessionChild { session_id }) => Some(session_id.clone()),
            Some(OperationSource::BackendPeer { .. } | OperationSource::DetachedJob { .. })
            | None => None,
        }
    }

    fn align_spec_child_session_id_to_source(
        spec: &mut OperationSpec,
        operation_source: Option<&OperationSource>,
    ) {
        spec.child_session_id = Self::child_session_id_from_operation_source(operation_source);
    }

    /// Read the peer-ready flag for `id`.
    fn peer_ready(&self, id: &OperationId) -> Option<bool> {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        self.dsl.0.state().op_peer_ready.get(&id_key).copied()
    }

    fn require_peer_ready(&self, id: &OperationId) -> Result<bool, OpsLifecycleError> {
        self.peer_ready(id).ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated op peer wiring authority missing peer-ready fact for {id}"
            ))
        })
    }

    /// Read the progress counter for `id`.
    fn progress_count(&self, id: &OperationId) -> Option<u32> {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        self.dsl
            .0
            .state()
            .op_progress_counts
            .get(&id_key)
            .map(|v| (*v).min(u32::MAX as u64) as u32)
    }

    fn require_progress_count(&self, id: &OperationId) -> Result<u32, OpsLifecycleError> {
        self.progress_count(id).ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated op progress authority missing progress count for {id}"
            ))
        })
    }

    /// Read the terminal outcome for `id` by pairing the DSL's typed
    /// discriminant with the companion payload JSON. Returns `None` when the
    /// op has no recorded terminal discriminant.
    fn terminal_outcome(
        &self,
        id: &OperationId,
    ) -> Result<Option<OperationTerminalOutcome>, OpsLifecycleError> {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        let state = self.dsl.0.state();
        let status = self.status(id);
        let terminal = match status {
            Some(status) => Self::operation_status_is_terminal(id, status)?,
            None => false,
        };
        let kind = state.op_terminal_outcomes.get(&id_key).copied();
        let Some(kind) = kind else {
            if terminal {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated op terminal authority missing terminal outcome for {id}"
                )));
            }
            return Ok(None);
        };
        if !terminal {
            return Err(OpsLifecycleError::Internal(format!(
                "generated op terminal authority has terminal outcome for non-terminal {id}"
            )));
        }
        let payload = state.op_terminal_payload.get(&id_key).ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated op terminal authority missing terminal payload for {id}"
            ))
        })?;
        Self::checked_terminal_payload(kind, payload, "generated op terminal authority", &id_key)
            .map(Some)
    }

    /// Whether the operation is currently tracked in DSL state.
    fn contains(&self, id: &OperationId) -> bool {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        self.dsl.0.state().op_statuses.contains_key(&id_key)
    }

    /// Number of non-terminal operations (derived from DSL state).
    fn active_count(&self) -> usize {
        self.dsl.0.state().active_op_count as usize
    }

    /// Number of operations currently tracked (including terminal).
    fn operation_count(&self) -> usize {
        self.dsl.0.state().op_statuses.len()
    }

    /// Iterate over all tracked operation IDs (DSL keys converted to domain).
    fn operation_ids(&self) -> Result<Vec<OperationId>, OpsLifecycleError> {
        let mut ids = BTreeSet::new();
        let state = self.dsl.0.state();
        Self::collect_operation_id_keys(&mut ids, "op_statuses", state.op_statuses.keys())?;
        Self::collect_operation_id_keys(&mut ids, "op_kinds", state.op_kinds.keys())?;
        Self::collect_operation_id_keys(&mut ids, "op_sources", state.op_sources.keys())?;
        Self::collect_operation_id_keys(&mut ids, "op_peer_ready", state.op_peer_ready.keys())?;
        Self::collect_operation_id_keys(
            &mut ids,
            "op_progress_counts",
            state.op_progress_counts.keys(),
        )?;
        Self::collect_operation_id_keys(
            &mut ids,
            "op_terminal_outcomes",
            state.op_terminal_outcomes.keys(),
        )?;
        Self::collect_operation_id_keys(
            &mut ids,
            "op_terminal_payload",
            state.op_terminal_payload.keys(),
        )?;
        Self::collect_operation_id_keys(
            &mut ids,
            "op_completion_seq",
            state.op_completion_seq.keys(),
        )?;
        ids.extend(self.records.keys().cloned());
        Ok(ids.into_iter().collect())
    }

    fn collect_operation_id_keys<'a, I>(
        ids: &mut BTreeSet<OperationId>,
        field: &str,
        keys: I,
    ) -> Result<(), OpsLifecycleError>
    where
        I: IntoIterator<Item = &'a String>,
    {
        for key in keys {
            let id = serde_json::from_str::<OperationId>(key).map_err(|error| {
                OpsLifecycleError::Internal(format!(
                    "generated operation identity authority used invalid operation id key in {field}: {key}: {error}"
                ))
            })?;
            ids.insert(id);
        }
        Ok(())
    }

    fn has_generated_operation_record_fact(&self, id: &OperationId) -> bool {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        let state = self.dsl.0.state();
        state.op_statuses.contains_key(&id_key)
            || state.op_kinds.contains_key(&id_key)
            || state.op_sources.contains_key(&id_key)
            || state.op_peer_ready.contains_key(&id_key)
            || state.op_progress_counts.contains_key(&id_key)
            || state.op_terminal_outcomes.contains_key(&id_key)
            || state.op_terminal_payload.contains_key(&id_key)
            || state.op_completion_seq.contains_key(&id_key)
    }

    /// Read the DSL-minted completion sequence for a terminal operation.
    fn completion_sequence(&self, id: &OperationId) -> Option<CompletionSeq> {
        let id_key = mm_dsl::OperationId::from_domain(id).0;
        self.dsl.0.state().op_completion_seq.get(&id_key).copied()
    }

    fn completion_feed_authority_entries(
        &self,
    ) -> Result<HashMap<OperationId, CompletionFeedCanonicalState>, OpsLifecycleError> {
        let state = self.dsl.0.state();
        let sequence_keys: BTreeSet<String> =
            state.completion_feed_sequences.keys().cloned().collect();
        let companion_domains: [(&str, BTreeSet<String>); 3] = [
            (
                "completion_feed_kinds",
                state.completion_feed_kinds.keys().cloned().collect(),
            ),
            (
                "completion_feed_terminal_outcomes",
                state
                    .completion_feed_terminal_outcomes
                    .keys()
                    .cloned()
                    .collect(),
            ),
            (
                "completion_feed_terminal_payload",
                state
                    .completion_feed_terminal_payload
                    .keys()
                    .cloned()
                    .collect(),
            ),
        ];
        for (field, keys) in companion_domains {
            if keys != sequence_keys {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated completion feed authority has mismatched {field} domain"
                )));
            }
        }

        let mut entries = HashMap::new();
        for (id_key, seq) in &state.completion_feed_sequences {
            if !state.completion_sequence_claims.contains(seq) {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated completion feed authority sequence {seq} for {id_key} is not claimed"
                )));
            }
            let operation_id = serde_json::from_str::<OperationId>(id_key).map_err(|error| {
                OpsLifecycleError::Internal(format!(
                    "generated completion feed authority used invalid operation id key {id_key}: {error}"
                ))
            })?;
            let kind = state
                .completion_feed_kinds
                .get(id_key)
                .copied()
                .map(OperationKind::from)
                .ok_or_else(|| {
                    OpsLifecycleError::Internal(format!(
                        "generated completion feed authority missing kind for {id_key}"
                    ))
                })?;
            let outcome_kind = state
                .completion_feed_terminal_outcomes
                .get(id_key)
                .copied()
                .ok_or_else(|| {
                    OpsLifecycleError::Internal(format!(
                        "generated completion feed authority missing terminal outcome for {id_key}"
                    ))
                })?;
            let payload = state
                .completion_feed_terminal_payload
                .get(id_key)
                .ok_or_else(|| {
                    OpsLifecycleError::Internal(format!(
                        "generated completion feed authority missing terminal payload for {id_key}"
                    ))
                })?;
            let terminal_outcome = Self::checked_terminal_payload(
                outcome_kind,
                payload,
                "generated completion feed authority",
                id_key,
            )?;
            entries.insert(
                operation_id,
                CompletionFeedCanonicalState {
                    seq: *seq,
                    kind,
                    terminal_outcome,
                },
            );
        }
        Ok(entries)
    }

    fn completion_cursor(&self, consumer: CompletionCursorConsumer) -> CompletionSeq {
        let state = self.dsl.0.state();
        match consumer {
            CompletionCursorConsumer::AgentApplied => state.completion_agent_applied_cursor,
            CompletionCursorConsumer::RuntimeObserved => state.completion_runtime_observed_cursor,
            CompletionCursorConsumer::RuntimeInjected => state.completion_runtime_injected_cursor,
        }
    }

    fn completion_cursor_snapshot(&self) -> meerkat_core::EpochCursorSnapshot {
        meerkat_core::EpochCursorSnapshot {
            agent_applied_cursor: self.completion_cursor(CompletionCursorConsumer::AgentApplied),
            runtime_observed_seq: self.completion_cursor(CompletionCursorConsumer::RuntimeObserved),
            runtime_last_injected_seq: self
                .completion_cursor(CompletionCursorConsumer::RuntimeInjected),
        }
    }

    /// Build a snapshot from DSL state + shell record.
    fn snapshot(
        &self,
        id: &OperationId,
    ) -> Result<Option<OperationLifecycleSnapshot>, OpsLifecycleError> {
        let Some(shell) = self.records.get(id) else {
            if self.has_generated_operation_record_fact(id) {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated op lifecycle authority has operation facts without shell projection record for {id}"
                )));
            }
            return Ok(None);
        };
        let kind = self.require_kind(id)?;
        let status = self.require_status(id)?;
        let terminal = Self::operation_status_is_terminal(id, status)?;
        let public_result_class = Self::operation_public_result_class(id, status)?;
        let peer_ready = self.require_peer_ready(id)?;
        let progress_count = self.require_progress_count(id)?;
        let operation_source = self.operation_source(id)?;
        let terminal_outcome = self.terminal_outcome(id)?;

        let created_at_ms = ShellRecord::epoch_millis(&shell.created_at_wall);
        let started_at_ms = shell.started_at.map(|i| shell.epoch_millis_for_instant(i));
        let completed_at_ms = shell
            .completed_at
            .map(|i| shell.epoch_millis_for_instant(i));
        let elapsed_ms = shell.completed_at.map(|completed| {
            completed
                .saturating_duration_since(shell.created_at)
                .as_millis() as u64
        });

        Ok(Some(OperationLifecycleSnapshot {
            id: shell.spec.id.clone(),
            kind,
            owner_session_id: shell.spec.owner_session_id.clone(),
            display_name: shell.spec.display_name.clone(),
            source_label: shell.spec.source_label.clone(),
            child_session_id: Self::child_session_id_from_operation_source(
                operation_source.as_ref(),
            ),
            operation_source,
            expect_peer_channel: shell.spec.expect_peer_channel,
            status,
            terminal,
            public_result_class,
            peer_ready,
            progress_count,
            watcher_count: shell.watchers.len() as u32,
            terminal_outcome,
            peer_handle: shell.peer_handle.clone(),
            created_at_ms,
            started_at_ms,
            completed_at_ms,
            elapsed_ms,
        }))
    }

    /// Emit shell-side mechanics for a terminal transition: notify watchers,
    /// push generated-authorized CompletionEntry rows, retain in FIFO, evict
    /// as needed. Called AFTER the DSL transition has already persisted the
    /// terminal status + outcome.
    fn finalize_terminal(
        &mut self,
        id: &OperationId,
    ) -> Result<Option<CompletionEntry>, OpsLifecycleError> {
        let outcome = self.terminal_outcome(id)?.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated op terminal transition did not mint terminal outcome for {id}"
            ))
        })?;
        let kind = self.require_kind(id)?;

        // The end is durable. The watch only prompts another gated check.
        self.operation_ends.send_replace(());
        // Notify watchers and mark completion timestamp.
        if let Some(shell) = self.records.get_mut(id) {
            shell.notify_watchers(&outcome);
            shell.mark_completed();
        }

        if Self::operation_durability_class(id, kind)? == mm_dsl::OperationDurabilityClass::Discard
        {
            // An operation of the discard class is never a starter job (the
            // declaration is taken for a background tool operation only),
            // so the machine cannot hold it; a held answer here is a fault.
            if !self.collect_completed_unless_held(id)? {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated authority held an operation of the discard class: {id}"
                )));
            }
            self.records.remove(id);
            self.completed_order.retain(|queued| queued != id);
            return Ok(None);
        }

        let mut completion_entry = None;
        if Self::operation_completion_feed_class(id, kind)?
            == mm_dsl::OperationCompletionFeedClass::Emit
        {
            let feed_authority = self
                .completion_feed_authority_entries()?
                .remove(id)
                .ok_or_else(|| {
                    OpsLifecycleError::Internal(format!(
                        "generated op terminal transition did not mint completion feed authority for {id}"
                    ))
                })?;
            if feed_authority.kind != kind || feed_authority.terminal_outcome != outcome {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated completion feed authority drifted from terminal op authority for {id}"
                )));
            }
            let seq = self.completion_sequence(id).ok_or_else(|| {
                OpsLifecycleError::Internal(format!(
                    "generated op terminal transition did not mint completion sequence for {id}"
                ))
            })?;
            if feed_authority.seq != seq {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated completion feed authority sequence drifted for {id}"
                )));
            }
            let display_name = self
                .records
                .get(id)
                .map(|r| r.spec.display_name.clone())
                .unwrap_or_default();
            let completed_at_ms = self
                .records
                .get(id)
                .and_then(|r| r.completed_at.map(|i| r.epoch_millis_for_instant(i)));
            completion_entry = Some(CompletionEntry {
                seq: feed_authority.seq,
                operation_id: id.clone(),
                kind: feed_authority.kind,
                display_name,
                terminal_outcome: feed_authority.terminal_outcome,
                completed_at_ms,
            });
        }

        // FIFO retention + eviction. The generated machine answers for each
        // candidate, oldest first: evicted, or held because the resume of
        // its starting run's retained work is still owed for its end (and
        // the delivery owner has not refused it). A held operation is
        // passed over with its record and its retained work, and does not
        // count toward the bound: the registration's retained starter jobs
        // whose end no turn has taken stay past it, and nothing else.
        self.completed_order.push_back(id.clone());
        let mut held = 0;
        while self.completed_order.len() > self.max_completed + held {
            let Some(candidate) = self.completed_order.get(held).cloned() else {
                break;
            };
            if self.evict_completed_unless_held(&candidate)? {
                self.completed_order.remove(held);
                self.records.remove(&candidate);
                self.starter_retained_work.remove(&candidate);
            } else {
                held += 1;
            }
        }

        // Satisfy a pending wait request if all its ops are now terminal. On
        // authority-invariant corruption this propagates the typed fault (and
        // drops the barrier oneshot so the waiter resolves to Err) instead of
        // reporting the op terminal with a silently-hung barrier.
        self.maybe_satisfy_wait()?;
        Ok(completion_entry)
    }

    /// The operations the registry keeps past its retention bound: the
    /// oldest ended operations the last eviction passed over.
    fn kept_past_retention_bound(&self) -> impl Iterator<Item = &OperationId> {
        let over = self
            .completed_order
            .len()
            .saturating_sub(self.max_completed);
        self.completed_order.iter().take(over)
    }

    /// Ask the generated machine to evict the ended operation `id`. `true`
    /// when it was evicted, `false` when the machine holds it (the resume of
    /// its starting run's retained work is still owed for its end).
    fn evict_completed_unless_held(&mut self, id: &OperationId) -> Result<bool, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(id).0;
        let effects = self.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::EvictCompletedOp {
                operation_id: operation_id_key.clone(),
            },
            "EvictCompletedOp",
        )?;
        let mut evicted = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::EvictCompletedRecord { operation_id }
                    if operation_id == operation_id_key =>
                {
                    evicted = Some(true);
                }
                mm_dsl::MeerkatMachineEffect::CompletedOpEvictionHeld { operation_id }
                    if operation_id == operation_id_key =>
                {
                    evicted = Some(false);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated completed-operation eviction effect: {other:?}"
                    )));
                }
            }
        }
        evicted.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated completed-operation eviction authority emitted no effect for {id}"
            ))
        })
    }

    /// Ask the generated machine to collect the ended operation `id`.
    /// `true` when it was collected, `false` when the machine holds it (the
    /// resume of its starting run's retained work is still owed for its
    /// end, by the guards that hold it past the retention bound): a held
    /// operation keeps its machine record, and the caller keeps its own.
    fn collect_completed_unless_held(
        &mut self,
        id: &OperationId,
    ) -> Result<bool, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(id).0;
        let effects = self.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::CollectCompletedOp {
                operation_id: operation_id_key.clone(),
            },
            "CollectCompletedOp",
        )?;
        let mut collected = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::CollectCompletedResult => {
                    collected = Some(true);
                }
                mm_dsl::MeerkatMachineEffect::CompletedOpEvictionHeld { operation_id }
                    if operation_id == operation_id_key =>
                {
                    collected = Some(false);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated completed-operation collect effect: {other:?}"
                    )));
                }
            }
        }
        collected.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated completed-operation collect authority emitted no effect for {id}"
            ))
        })
    }

    fn publish_completion_entry(&self, entry: Option<CompletionEntry>) {
        if let Some(entry) = entry {
            let kept: Vec<&OperationId> = self.kept_past_retention_bound().collect();
            self.feed_buffer.push(entry, &kept);
        }
    }

    /// Read barrier membership from DSL state (sole owner).
    fn wait_operation_ids(&self) -> Result<Vec<OperationId>, OpsLifecycleError> {
        self.dsl
            .0
            .state()
            .wait_operation_ids
            .iter()
            .map(|key| {
                serde_json::from_str::<OperationId>(key).map_err(|error| {
                    OpsLifecycleError::Internal(format!(
                        "generated wait operation identity authority used invalid operation id key {key}: {error}"
                    ))
                })
            })
            .collect()
    }

    /// Whether the DSL has a barrier wait active.
    #[cfg(test)]
    fn wait_active(&self) -> bool {
        self.dsl.0.state().wait_active
    }

    fn wait_all_satisfied_from_effects(
        effects: &[mm_dsl::MeerkatMachineEffect],
    ) -> Result<Option<WaitAllSatisfied>, OpsLifecycleError> {
        let mut satisfied = None;
        for effect in effects {
            let mm_dsl::MeerkatMachineEffect::WaitAllSatisfied {
                wait_request_id,
                run_id,
                operation_ids,
            } = effect
            else {
                continue;
            };
            if satisfied.is_some() {
                return Err(OpsLifecycleError::Internal(
                    "generated wait_all authority emitted multiple satisfaction effects".into(),
                ));
            }
            let wait_uuid = uuid::Uuid::parse_str(&wait_request_id.0).map_err(|err| {
                OpsLifecycleError::Internal(format!(
                    "generated wait_all authority emitted invalid wait request id '{}': {err}",
                    wait_request_id.0
                ))
            })?;
            let mut ids = Vec::with_capacity(operation_ids.len());
            for operation_id in operation_ids {
                ids.push(
                    serde_json::from_str::<OperationId>(&operation_id.0).map_err(|err| {
                        OpsLifecycleError::Internal(format!(
                            "generated wait_all authority emitted invalid operation id '{}': {err}",
                            operation_id.0
                        ))
                    })?,
                );
            }
            satisfied = Some(WaitAllSatisfied {
                wait_request_id: WaitRequestId::from_uuid(wait_uuid),
                run_id: RunId::from_uuid(uuid::Uuid::parse_str(&run_id.0).map_err(|err| {
                    OpsLifecycleError::Internal(format!(
                        "generated wait_all authority emitted invalid run id '{}': {err}",
                        run_id.0
                    ))
                })?),
                operation_ids: ids,
            });
        }
        Ok(satisfied)
    }

    fn parse_wait_all_operation_id(
        raw: &str,
        context: &str,
    ) -> Result<OperationId, OpsLifecycleError> {
        serde_json::from_str::<OperationId>(raw).map_err(|err| {
            OpsLifecycleError::Internal(format!(
                "generated wait_all authority emitted invalid {context} operation id '{raw}': {err}"
            ))
        })
    }

    fn duplicate_wait_operation_id(operation_ids: &[OperationId]) -> Option<OperationId> {
        let mut seen = HashSet::new();
        operation_ids
            .iter()
            .find(|operation_id| !seen.insert((*operation_id).clone()))
            .cloned()
    }

    fn wait_all_admission_error_from_effects(
        wait_request_id: &WaitRequestId,
        effects: &[mm_dsl::MeerkatMachineEffect],
    ) -> Result<Option<OpsLifecycleError>, OpsLifecycleError> {
        let mut admission = None;
        for effect in effects {
            let mm_dsl::MeerkatMachineEffect::WaitAllAdmissionResolved {
                wait_request_id: resolved_wait_request_id,
                result,
                reject_reason,
                rejected_operation_id,
            } = effect
            else {
                continue;
            };
            if admission.is_some() {
                return Err(OpsLifecycleError::Internal(
                    "generated wait_all authority emitted multiple admission results".into(),
                ));
            }
            let resolved_uuid =
                uuid::Uuid::parse_str(&resolved_wait_request_id.0).map_err(|err| {
                    OpsLifecycleError::Internal(format!(
                        "generated wait_all authority emitted invalid wait request id '{}': {err}",
                        resolved_wait_request_id.0
                    ))
                })?;
            let resolved_wait_request_id = WaitRequestId::from_uuid(resolved_uuid);
            if &resolved_wait_request_id != wait_request_id {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated wait_all authority resolved wait request {resolved_wait_request_id} while shell requested {wait_request_id}"
                )));
            }
            admission = Some(match result {
                mm_dsl::WaitAllAdmissionResultKind::Accept => {
                    if reject_reason.is_some() || rejected_operation_id.is_some() {
                        return Err(OpsLifecycleError::Internal(
                            "generated wait_all authority accepted with rejection payload".into(),
                        ));
                    }
                    None
                }
                mm_dsl::WaitAllAdmissionResultKind::Reject => {
                    let reason = reject_reason.ok_or_else(|| {
                        OpsLifecycleError::Internal(
                            "generated wait_all authority rejected without reason".into(),
                        )
                    })?;
                    let error = match reason {
                        mm_dsl::WaitAllRejectReasonKind::DuplicateOperation => {
                            let raw = rejected_operation_id.as_deref().ok_or_else(|| {
                                OpsLifecycleError::Internal(
                                    "generated wait_all authority rejected duplicate without operation id"
                                        .into(),
                                )
                            })?;
                            OpsLifecycleError::DuplicateWaitOperation(
                                Self::parse_wait_all_operation_id(raw, "duplicate")?,
                            )
                        }
                        mm_dsl::WaitAllRejectReasonKind::WaitAlreadyActive => {
                            if rejected_operation_id.is_some() {
                                return Err(OpsLifecycleError::Internal(
                                    "generated wait_all authority rejected active wait with operation id"
                                        .into(),
                                ));
                            }
                            OpsLifecycleError::WaitAlreadyActive
                        }
                        mm_dsl::WaitAllRejectReasonKind::OperationNotFound => {
                            let raw = rejected_operation_id.as_deref().ok_or_else(|| {
                                OpsLifecycleError::Internal(
                                    "generated wait_all authority rejected missing operation without operation id"
                                        .into(),
                                )
                            })?;
                            OpsLifecycleError::NotFound(Self::parse_wait_all_operation_id(
                                raw, "missing",
                            )?)
                        }
                    };
                    Some(error)
                }
            });
        }
        admission.ok_or_else(|| {
            OpsLifecycleError::Internal(
                "generated wait_all authority emitted no admission result".into(),
            )
        })
    }

    fn resolve_wait_all_admission(
        &mut self,
        wait_request_id: &WaitRequestId,
        operation_ids: &[OperationId],
        dsl_ids: &BTreeSet<String>,
        dsl_id_tokens: &BTreeSet<mm_dsl::OperationId>,
        operation_token_by_id: &BTreeMap<String, mm_dsl::OperationId>,
        operation_id_by_token: &BTreeMap<mm_dsl::OperationId, String>,
    ) -> Result<(), OpsLifecycleError> {
        let duplicate = Self::duplicate_wait_operation_id(operation_ids)
            .map(|operation_id| mm_dsl::OperationId::from_domain(&operation_id).0);
        let not_found = operation_ids
            .iter()
            .find(|operation_id| !self.contains(operation_id))
            .map(|operation_id| mm_dsl::OperationId::from_domain(operation_id).0);
        let dsl_id_sequence: Vec<String> = operation_ids
            .iter()
            .map(|id| mm_dsl::OperationId::from_domain(id).0)
            .collect();
        let effects = self.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::ResolveWaitAllAdmission {
                wait_request_id: mm_dsl::WaitRequestId::from_domain(wait_request_id),
                operation_id_sequence: dsl_id_sequence,
                operation_ids: dsl_ids.clone(),
                operation_id_tokens: dsl_id_tokens.clone(),
                operation_token_by_id: operation_token_by_id.clone(),
                operation_id_by_token: operation_id_by_token.clone(),
                duplicate_operation_id: duplicate,
                not_found_operation_id: not_found,
            },
            "ResolveWaitAllAdmission",
        )?;
        if let Some(error) = Self::wait_all_admission_error_from_effects(wait_request_id, &effects)?
        {
            return Err(error);
        }
        Ok(())
    }

    fn try_satisfy_wait_all_authority(
        &mut self,
    ) -> Result<Option<WaitAllSatisfied>, OpsLifecycleError> {
        let Some(dsl_wait_request_id) = self.dsl.0.state().wait_request_id.clone() else {
            return Ok(None);
        };
        let Some(dsl_run_id) = self.dsl.0.state().wait_run_id.clone() else {
            return Err(OpsLifecycleError::Internal(
                "generated wait_all authority has active wait without run id".into(),
            ));
        };
        let dsl_operation_id_tokens = self.dsl.0.state().wait_operation_id_tokens.clone();
        let transition = match crate::session_quiescence::doors::counted_apply_under_other_lock(
            &mut self.dsl.0,
            &self.quiescence,
            mm_dsl::MeerkatMachineInput::SatisfyWaitAll {
                wait_request_id: dsl_wait_request_id,
                run_id: dsl_run_id,
                operation_id_tokens: dsl_operation_id_tokens,
            },
        ) {
            Ok(transition) => transition,
            Err(mm_dsl::MeerkatMachineTransitionError::GuardRejected { .. }) => return Ok(None),
            Err(err) => {
                return Err(OpsLifecycleError::Internal(format!(
                    "DSL rejected ops transition (SatisfyWaitAll): {err:?}"
                )));
            }
        };
        Self::wait_all_satisfied_from_effects(transition.effects())?
            .ok_or_else(|| {
                OpsLifecycleError::Internal(
                    "generated wait_all authority accepted satisfaction without effect".into(),
                )
            })
            .map(Some)
    }

    fn begin_wait_all_authority(
        &mut self,
        run_id: &RunId,
        wait_request_id: &WaitRequestId,
        operation_ids: &[OperationId],
    ) -> Result<WaitAllAuthorityPlan, OpsLifecycleError> {
        let mut dsl_ids = BTreeSet::new();
        let mut dsl_id_tokens = BTreeSet::new();
        let mut operation_token_by_id = BTreeMap::new();
        let mut operation_id_by_token = BTreeMap::new();
        for id in operation_ids {
            let token = mm_dsl::OperationId::from_domain(id);
            let raw_id = token.0.clone();
            dsl_ids.insert(raw_id.clone());
            dsl_id_tokens.insert(token.clone());
            operation_token_by_id.insert(raw_id.clone(), token.clone());
            operation_id_by_token.insert(token, raw_id);
        }
        self.resolve_wait_all_admission(
            wait_request_id,
            operation_ids,
            &dsl_ids,
            &dsl_id_tokens,
            &operation_token_by_id,
            &operation_id_by_token,
        )?;
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::RequestWaitAll {
                run_id: mm_dsl::RunId::from_domain(run_id),
                wait_request_id: mm_dsl::WaitRequestId::from_domain(wait_request_id),
                operation_id_sequence: operation_ids
                    .iter()
                    .map(|id| mm_dsl::OperationId::from_domain(id).0)
                    .collect(),
                operation_ids: dsl_ids,
                operation_id_tokens: dsl_id_tokens,
                operation_token_by_id,
                operation_id_by_token,
            },
            "RequestWaitAll",
        )?;
        if let Some(satisfied) = self.try_satisfy_wait_all_authority()? {
            return Ok(WaitAllAuthorityPlan::AlreadySatisfied(satisfied));
        }
        Ok(WaitAllAuthorityPlan::ActivateBarrier)
    }

    /// Exactly what owner teardown could terminalize, except the running
    /// member's own seat. A provisioning or retiring seat is still work.
    fn holds_member_operations(&self, session: &SessionId) -> Result<bool, OpsLifecycleError> {
        let own = OperationSource::session_child(session.clone());
        for (id, status) in self.owner_termination_targets()? {
            if status != OperationStatus::Running
                || self.require_kind(&id)? != OperationKind::MobMemberChild
                || self.operation_source(&id)?.as_ref() != Some(&own)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn owner_termination_targets(
        &self,
    ) -> Result<Vec<(OperationId, OperationStatus)>, OpsLifecycleError> {
        let mut targets = Vec::new();
        for id in self.operation_ids()? {
            let status = self.require_status(&id)?;
            if !Self::operation_status_is_terminal(&id, status)? {
                targets.push((id, status));
            }
        }
        Ok(targets)
    }

    fn operation_status_is_terminal(
        operation_id: &OperationId,
        status: OperationStatus,
    ) -> Result<bool, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let effects = Self::apply_stateless_classifier(
            mm_dsl::MeerkatMachineInput::ClassifyOperationTerminality {
                operation_id: operation_id_key.clone(),
                status: mm_dsl::OperationStatus::from(status),
            },
            "ClassifyOperationTerminality",
        )?;
        let mut terminal = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::OperationTerminal { operation_id }
                    if operation_id == operation_id_key =>
                {
                    terminal = Some(true);
                }
                mm_dsl::MeerkatMachineEffect::OperationNonTerminal { operation_id }
                    if operation_id == operation_id_key =>
                {
                    terminal = Some(false);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated operation terminality effect: {other:?}"
                    )));
                }
            }
        }
        terminal.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated operation terminality authority emitted no effect for {operation_id}"
            ))
        })
    }

    fn operation_public_result_class(
        operation_id: &OperationId,
        status: OperationStatus,
    ) -> Result<OperationPublicResultClass, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let effects = Self::apply_stateless_classifier(
            mm_dsl::MeerkatMachineInput::ClassifyOperationPublicResult {
                operation_id: operation_id_key.clone(),
                status: mm_dsl::OperationStatus::from(status),
            },
            "ClassifyOperationPublicResult",
        )?;
        let mut result = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::OperationPublicResultClassified {
                    operation_id,
                    result: classified,
                } if operation_id == operation_id_key => {
                    result = Some(OperationPublicResultClass::from(classified));
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated operation public-result effect: {other:?}"
                    )));
                }
            }
        }
        result.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated operation public-result authority emitted no effect for {operation_id}"
            ))
        })
    }

    fn operation_transition_rejection_is_idempotent(
        operation_id: &OperationId,
        action: OperationLifecycleAction,
        status: OperationStatus,
    ) -> Result<bool, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let action = mm_dsl::OpLifecycleActionKind::from(action);
        let status = mm_dsl::OperationStatus::from(status);
        let effects = Self::apply_stateless_classifier(
            mm_dsl::MeerkatMachineInput::ClassifyOperationTransitionIdempotence {
                operation_id: operation_id_key.clone(),
                action,
                status,
            },
            "ClassifyOperationTransitionIdempotence",
        )?;
        let mut idempotent = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::OperationTransitionIdempotentSuccess {
                    operation_id,
                    action: effect_action,
                    status: effect_status,
                } if operation_id == operation_id_key
                    && effect_action == action
                    && effect_status == status =>
                {
                    idempotent = Some(true);
                }
                mm_dsl::MeerkatMachineEffect::OperationTransitionNotIdempotent {
                    operation_id,
                    action: effect_action,
                    status: effect_status,
                } if operation_id == operation_id_key
                    && effect_action == action
                    && effect_status == status =>
                {
                    idempotent = Some(false);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated operation transition-idempotence effect: {other:?}"
                    )));
                }
            }
        }
        idempotent.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated operation transition-idempotence authority emitted no effect for {operation_id}"
            ))
        })
    }

    fn operation_completion_feed_class(
        operation_id: &OperationId,
        kind: OperationKind,
    ) -> Result<mm_dsl::OperationCompletionFeedClass, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let kind = mm_dsl::OperationKind::from(kind);
        let effects = Self::apply_stateless_classifier(
            mm_dsl::MeerkatMachineInput::ClassifyOperationCompletionFeed {
                operation_id: operation_id_key.clone(),
                kind,
            },
            "ClassifyOperationCompletionFeed",
        )?;
        let mut class = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::OperationCompletionFeedClassified {
                    operation_id,
                    result,
                } if operation_id == operation_id_key => {
                    class = Some(result);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated operation completion-feed effect: {other:?}"
                    )));
                }
            }
        }
        class.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated operation completion-feed authority emitted no effect for {operation_id}"
            ))
        })
    }

    fn operation_completion_wake_class(
        operation_id: &OperationId,
        kind: OperationKind,
    ) -> Result<OperationCompletionWakeClass, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let kind = mm_dsl::OperationKind::from(kind);
        let effects = Self::apply_stateless_classifier(
            mm_dsl::MeerkatMachineInput::ClassifyOperationCompletionWake {
                operation_id: operation_id_key.clone(),
                kind,
            },
            "ClassifyOperationCompletionWake",
        )?;
        let mut class = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::OperationCompletionWakeClassified {
                    operation_id,
                    result,
                } if operation_id == operation_id_key => {
                    class = Some(OperationCompletionWakeClass::from(result));
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated operation completion-wake effect: {other:?}"
                    )));
                }
            }
        }
        class.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated operation completion-wake authority emitted no effect for {operation_id}"
            ))
        })
    }

    /// Ask the generated classifier, on this registry's own instance, whether
    /// this ended operation continues the agent that started it, and hand
    /// back the job the starter fact names.
    fn operation_starter_continuation(
        &mut self,
        operation_id: &OperationId,
    ) -> Result<Option<meerkat_core::ops_lifecycle::OperationStarterJob>, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let effects = self.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::ClassifyOperationStarterContinuation {
                operation_id: operation_id_key.clone(),
            },
            "ClassifyOperationStarterContinuation",
        )?;
        let mut continues = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::OperationStarterContinuationClassified {
                    operation_id,
                    continues: answer,
                } if operation_id == operation_id_key => {
                    continues = Some(answer);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated operation starter-continuation effect: {other:?}"
                    )));
                }
            }
        }
        let continues = continues.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated operation starter-continuation authority emitted no effect for {operation_id}"
            ))
        })?;
        if !continues {
            return Ok(None);
        }
        // The classifier said yes only for an operation that holds the
        // starter fact; hand back the job it names.
        self.dsl
            .0
            .state()
            .op_starter_jobs
            .get(&operation_id_key)
            .map(|job_id| meerkat_core::ops_lifecycle::OperationStarterJob {
                job_id: job_id.clone(),
            })
            .map(Some)
            .ok_or_else(|| {
                OpsLifecycleError::Internal(format!(
                    "generated starter-continuation authority accepted {operation_id} without a starter fact"
                ))
            })
    }

    /// Ask the generated classifier, on this registry's own instance, whether
    /// the turn this ended starter job is owed may be asked as a resume of
    /// the starting run's retained work, and hand back that work.
    fn operation_starter_resume(
        &mut self,
        operation_id: &OperationId,
    ) -> Result<Option<meerkat_core::retained_work::RetainedWorkIdentity>, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let effects = self.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::ClassifyOperationStarterResume {
                operation_id: operation_id_key.clone(),
            },
            "ClassifyOperationStarterResume",
        )?;
        let mut admissible = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::OperationStarterResumeClassified {
                    operation_id,
                    admissible: answer,
                } if operation_id == operation_id_key => {
                    admissible = Some(answer);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated operation starter-resume effect: {other:?}"
                    )));
                }
            }
        }
        let admissible = admissible.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated operation starter-resume authority emitted no effect for {operation_id}"
            ))
        })?;
        if !admissible {
            return Ok(None);
        }
        // The classifier said yes only for an operation whose fact names
        // retained work; hand back the identity kept beside it.
        self.starter_retained_work
            .get(operation_id)
            .cloned()
            .map(Some)
            .ok_or_else(|| {
                OpsLifecycleError::Internal(format!(
                    "generated starter-resume authority accepted {operation_id} without retained work"
                ))
            })
    }

    fn operation_durability_class(
        operation_id: &OperationId,
        kind: OperationKind,
    ) -> Result<mm_dsl::OperationDurabilityClass, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let kind = mm_dsl::OperationKind::from(kind);
        let effects = Self::apply_stateless_classifier(
            mm_dsl::MeerkatMachineInput::ClassifyOperationDurability {
                operation_id: operation_id_key.clone(),
                kind,
            },
            "ClassifyOperationDurability",
        )?;
        let mut class = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::OperationDurabilityClassified {
                    operation_id,
                    result,
                } if operation_id == operation_id_key => {
                    class = Some(result);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated operation durability effect: {other:?}"
                    )));
                }
            }
        }
        class.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated operation durability authority emitted no effect for {operation_id}"
            ))
        })
    }

    fn recovered_operation_record_disposition(
        operation_id: &OperationId,
        status: OperationStatus,
        kind: OperationKind,
        terminal_outcome_present: bool,
        terminal_payload_present: bool,
        completion_sequence_present: bool,
        source: Option<&OperationSource>,
    ) -> Result<RecoveredOperationRecordDisposition, OpsLifecycleError> {
        let operation_id_key = mm_dsl::OperationId::from_domain(operation_id).0;
        let effects = Self::apply_stateless_classifier(
            mm_dsl::MeerkatMachineInput::ClassifyRecoveredOperationRecord {
                operation_id: operation_id_key.clone(),
                status: mm_dsl::OperationStatus::from(status),
                kind: mm_dsl::OperationKind::from(kind),
                terminal_outcome_present,
                terminal_payload_present,
                completion_sequence_present,
                source: source.map(mm_dsl::OperationSource::from_domain),
            },
            "ClassifyRecoveredOperationRecord",
        )?;
        let mut disposition = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::RetainTerminalRecord { operation_id }
                    if operation_id == operation_id_key =>
                {
                    disposition = Some(RecoveredOperationRecordDisposition::Retain);
                }
                mm_dsl::MeerkatMachineEffect::DiscardRecoveredOperationRecord { operation_id }
                    if operation_id == operation_id_key =>
                {
                    disposition = Some(RecoveredOperationRecordDisposition::Discard);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated recovered-operation classification effect: {other:?}"
                    )));
                }
            }
        }
        disposition.ok_or_else(|| {
            OpsLifecycleError::Internal(format!(
                "generated recovered-operation classifier emitted no effect for {operation_id}"
            ))
        })
    }

    fn apply_stateless_classifier(
        input: mm_dsl::MeerkatMachineInput,
        label: &'static str,
    ) -> Result<Vec<mm_dsl::MeerkatMachineEffect>, OpsLifecycleError> {
        let mut authority = crate::meerkat_machine::dsl_authority::new_initialized_authority(
            "ops stateless classifier Initialize must be accepted",
        );
        let transition =
            mm_dsl::MeerkatMachineMutator::apply(&mut authority, input).map_err(|err| {
                OpsLifecycleError::Internal(format!(
                    "DSL rejected ops transition ({label}): {err:?}"
                ))
            })?;
        Ok(transition.into_effects())
    }

    /// Check whether a pending barrier wait is now satisfied and resolve it.
    ///
    /// Barrier membership and the "all members terminal" decision both live
    /// in the DSL: `wait_operation_ids` carries the set, `wait_active`
    /// signals a pending barrier, and `SatisfyWaitAll`'s
    /// `all_members_terminal` guard owns the fixed-point test. The shell
    /// echoes the DSL-owned request id and typed operation tokens into
    /// `SatisfyWaitAll` so the transition can clear the barrier before
    /// rendering the handoff effect. It still fires idempotently on every
    /// terminal transition and lets the DSL guard reject early firings as a
    /// no-op. On acceptance (transition returns `Ok`), the shell selects the
    /// correlated oneshot and delivers the `WaitAllSatisfied` obligation
    /// token.
    ///
    /// `wait_request_id` is the shell-owned oneshot correlation id that
    /// selects which sender to notify; when the DSL barrier satisfies
    /// without a live correlation (post-recovery, or duplicate resolution),
    /// the oneshot simply remains pending. That benign no-correlation case is
    /// the only path that leaves the oneshot pending: on authority-invariant
    /// corruption the pending sender is dropped so the waiter's
    /// `WaitAllFuture` resolves to `Err` and the typed
    /// [`OpsLifecycleError`] propagates to the terminal transition caller
    /// instead of reporting the op complete with a silently-hung barrier.
    fn maybe_satisfy_wait(&mut self) -> Result<(), OpsLifecycleError> {
        let satisfied = match self.try_satisfy_wait_all_authority() {
            Ok(Some(satisfied)) => satisfied,
            Ok(None) => return Ok(()),
            Err(err) => {
                // Authority-invariant corruption: do NOT report the op complete
                // with a silently-pending barrier oneshot. Drop the sender so
                // the waiter's `WaitAllFuture` resolves to `Err` via its
                // `Poll::Ready(Err(_))` arm (the same mechanism
                // `cancel_wait_all_internal` uses), then propagate the typed
                // fault. The invariant is already broken, so we do not attempt
                // a `CancelWaitAll` rollback on the corrupt machine.
                if let Some(pending) = self.pending_wait.take() {
                    drop(pending.sender);
                }
                self.wait_request_id = None;
                return Err(err);
            }
        };
        let shell_wait_id = self.wait_request_id.take();
        if shell_wait_id
            .as_ref()
            .is_some_and(|id| id != &satisfied.wait_request_id)
        {
            tracing::error!(
                shell_wait_request_id = ?shell_wait_id,
                authority_wait_request_id = %satisfied.wait_request_id,
                "generated wait_all authority satisfied a different wait request"
            );
        }
        if let Some(pending) = self.pending_wait.take() {
            if pending.wait_request_id == satisfied.wait_request_id {
                let _ = pending.sender.send(satisfied);
            } else if let Some(shell_wait_id) = shell_wait_id {
                tracing::error!(
                    shell_wait_request_id = %shell_wait_id,
                    pending_wait_request_id = %pending.wait_request_id,
                    authority_wait_request_id = %satisfied.wait_request_id,
                    "generated wait_all authority satisfied without a matching pending waiter"
                );
            }
        }
        Ok(())
    }

    /// Put the authority's state back to `snapshot`: the state before a
    /// transition that is waiting for, or was refused, its durable write, or
    /// the state with a transition applied once the store has answered for
    /// it. Counted on the session's quiescence counter.
    fn restore_authority(&mut self, snapshot: mm_dsl::MeerkatMachineAuthoritySnapshot) {
        crate::session_quiescence::doors::counted_restore_snapshot_under_other_lock(
            &mut self.dsl.0,
            &self.quiescence,
            snapshot,
        );
    }

    /// Whether an end is still untold, asked of the generated machine
    /// (`ClassifyCompletionNoticeOwed`) under the lock the caller holds.
    fn completion_notice_owed(&mut self) -> Result<bool, OpsLifecycleError> {
        let effects = self.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::ClassifyCompletionNoticeOwed,
            "ClassifyCompletionNoticeOwed",
        )?;
        let mut owed = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::CompletionNoticeOwedClassified { owed: answer } => {
                    owed = Some(answer);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated completion-notice-owed effect: {other:?}"
                    )));
                }
            }
        }
        owed.ok_or_else(|| {
            OpsLifecycleError::Internal(
                "generated completion-notice-owed authority emitted no effect".into(),
            )
        })
    }

    /// Hand a snapshot of the current state, in `form`, to the persistence
    /// worker, if a persistence channel is wired: `None` when none is, and
    /// nothing is written.
    ///
    /// The snapshot (authority, entries and cursors) is captured under the
    /// state's lock, which the caller holds. The caller then lets the state
    /// go, keeps its turn among the registry's writers and waits for the
    /// store's answer ([`PendingPersist::wait`]): the state's lock is never
    /// held across that wait.
    fn begin_persist(&self, form: StoredForm) -> Result<Option<PendingPersist>, OpsLifecycleError> {
        let (tx, epoch_id, cursor_state) = match (
            &self.persist_tx,
            &self.persist_epoch_id,
            &self.persist_cursor_state,
        ) {
            (Some(tx), Some(epoch_id), Some(cs)) => (tx, epoch_id, cs),
            _ => return Ok(None),
        };

        let snapshot = self.capture_snapshot(epoch_id.clone(), cursor_state, form)?;
        let (result_tx, result_rx) = std::sync::mpsc::sync_channel(1);
        let request = OpsLifecyclePersistenceRequest {
            snapshot,
            result_tx,
        };

        tx.send(request).map_err(|_| {
            OpsLifecycleError::Internal(
                "ops lifecycle persistence channel closed before terminal snapshot could be queued"
                    .into(),
            )
        })?;
        Ok(Some(PendingPersist { result_rx }))
    }

    /// The operations the generated machine holds as told from a durable
    /// job record (`op_end_told_from_record`). The machine keeps the set;
    /// this only reads it.
    fn operations_told_from_a_record(&self) -> Result<HashSet<OperationId>, OpsLifecycleError> {
        let mut ids = BTreeSet::new();
        Self::collect_operation_id_keys(
            &mut ids,
            "op_end_told_from_record",
            self.dsl.0.state().op_end_told_from_record.iter(),
        )?;
        Ok(ids.into_iter().collect())
    }

    /// Capture the persisted snapshot for the current state, in `form`.
    fn capture_snapshot(
        &self,
        epoch_id: meerkat_core::RuntimeEpochId,
        _cursor_state: &meerkat_core::EpochCursorState,
        form: StoredForm,
    ) -> Result<PersistedOpsSnapshot, OpsLifecycleError> {
        // An operation kept past the retention bound (the resume of its
        // starting run's retained work is still owed) is stored as evicted,
        // and its feed
        // row as dropped: a restart keeps no retained work, so the recovered
        // registry would release it at once, and the stored form stays the
        // one a registry with no such operation writes.
        let past_bound: HashSet<OperationId> = self.kept_past_retention_bound().cloned().collect();
        // The snapshot a registration keeps for an untold end holds no
        // operation whose end a durable job record tells: that record
        // tells the end to the session built again, and a still-running
        // job's operation, which the teardown ended, would otherwise come
        // back as an end of the job. Such an operation and its feed row
        // are left out; they are not counted as dropped rows.
        let left_out: HashSet<OperationId> = match form {
            StoredForm::Whole => HashSet::new(),
            StoredForm::KeptForAnUntoldEnd => self.operations_told_from_a_record()?,
        };
        let mut operations: HashMap<OperationId, OperationCanonicalState> = HashMap::new();
        for op_id in self.operation_ids()? {
            if past_bound.contains(&op_id) || left_out.contains(&op_id) {
                continue;
            }
            let status = self.require_status(&op_id)?;
            let kind = self.require_kind(&op_id)?;
            if Self::operation_durability_class(&op_id, kind)?
                != mm_dsl::OperationDurabilityClass::Retain
            {
                continue;
            }
            let peer_ready = self.require_peer_ready(&op_id)?;
            let progress_count = self.require_progress_count(&op_id)?;
            let operation_source = self.operation_source(&op_id)?;
            let terminal_outcome = self.terminal_outcome(&op_id)?;
            let completion_sequence = self.completion_sequence(&op_id);
            if terminal_outcome.is_some() && completion_sequence.is_none() {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated op terminal authority missing completion sequence for retained terminal {op_id}"
                )));
            }
            if terminal_outcome.is_none() && completion_sequence.is_some() {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated op terminal authority has completion sequence for non-terminal {op_id}"
                )));
            }
            let terminal_buffered = terminal_outcome.is_some();
            let watcher_count = self
                .records
                .get(&op_id)
                .map(|r| r.watchers.len() as u32)
                .unwrap_or(0);
            operations.insert(
                op_id,
                OperationCanonicalState {
                    status,
                    kind,
                    operation_source,
                    peer_ready,
                    progress_count,
                    watcher_count,
                    terminal_outcome,
                    completion_sequence,
                    terminal_buffered,
                },
            );
        }
        let operation_specs: HashMap<OperationId, OperationSpec> = self
            .records
            .iter()
            .filter(|(id, _)| operations.contains_key(*id))
            .map(|(id, record)| {
                let mut spec = record.spec.clone();
                let operation_source = operations
                    .get(id)
                    .and_then(|state| state.operation_source.as_ref());
                Self::align_spec_child_session_id_to_source(&mut spec, operation_source);
                (id.clone(), spec)
            })
            .collect();
        let completed_order: VecDeque<OperationId> = self
            .completed_order
            .iter()
            .filter(|id| operations.contains_key(*id))
            .cloned()
            .collect();
        let active_count = operations
            .iter()
            .filter(|(id, state)| {
                matches!(
                    Self::operation_status_is_terminal(id, state.status),
                    Ok(false)
                )
            })
            .count();
        let mut authority_completion_entries = self.completion_feed_authority_entries()?;
        authority_completion_entries.retain(|operation_id, _| {
            !past_bound.contains(operation_id) && !left_out.contains(operation_id)
        });
        let (published_completion_entries_by_id, completion_feed_retention): (
            HashMap<OperationId, CompletionEntry>,
            PersistedCompletionFeedRetention,
        ) = {
            let inner = self
                .feed_buffer
                .inner
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut entries = HashMap::new();
            let mut dropped_through = inner.dropped_through;
            let mut dropped_count = inner.dropped_count;
            for entry in &inner.entries {
                if past_bound.contains(&entry.operation_id) {
                    dropped_through = dropped_through.max(entry.seq);
                    dropped_count = dropped_count.saturating_add(1);
                    continue;
                }
                if left_out.contains(&entry.operation_id) {
                    continue;
                }
                if !authority_completion_entries.contains_key(&entry.operation_id) {
                    return Err(OpsLifecycleError::Internal(format!(
                        "public completion feed projection for {} has no generated authority",
                        entry.operation_id
                    )));
                }
                if entries
                    .insert(entry.operation_id.clone(), entry.clone())
                    .is_some()
                {
                    return Err(OpsLifecycleError::Internal(format!(
                        "public completion feed projection for {} appeared more than once",
                        entry.operation_id
                    )));
                }
            }
            (
                entries,
                PersistedCompletionFeedRetention {
                    dropped_through,
                    dropped_count,
                },
            )
        };
        let mut completion_entries: Vec<CompletionEntry> = authority_completion_entries
            .iter()
            .map(|(operation_id, authority_entry)| {
                if let Some(projection) = published_completion_entries_by_id.get(operation_id) {
                    if projection.seq != authority_entry.seq
                        || projection.kind != authority_entry.kind
                        || projection.terminal_outcome != authority_entry.terminal_outcome
                    {
                        return Err(OpsLifecycleError::Internal(format!(
                            "public completion feed projection for {operation_id} drifted from generated authority"
                        )));
                    }
                    return Ok(projection.clone());
                }

                let display_name = self
                    .records
                    .get(operation_id)
                    .map(|record| record.spec.display_name.clone())
                    .unwrap_or_default();
                let completed_at_ms = self.records.get(operation_id).and_then(|record| {
                    record
                        .completed_at
                        .map(|completed_at| record.epoch_millis_for_instant(completed_at))
                });

                Ok(CompletionEntry {
                    seq: authority_entry.seq,
                    operation_id: operation_id.clone(),
                    kind: authority_entry.kind,
                    display_name,
                    terminal_outcome: authority_entry.terminal_outcome.clone(),
                    completed_at_ms,
                })
            })
            .collect::<Result<_, _>>()?;
        completion_entries.sort_by_key(|entry| entry.seq);

        let authority_state = RegistryCanonicalState {
            operations,
            completion_feed_entries: authority_completion_entries,
            completed_order,
            max_completed: self.max_completed,
            max_concurrent: self.max_concurrent,
            active_count,
            wait_request_id: self.wait_request_id.clone(),
            wait_operation_ids: self.wait_operation_ids()?,
            next_completion_seq: self.dsl.0.state().next_completion_seq,
        };

        Ok(PersistedOpsSnapshot {
            epoch_id,
            authority_state,
            operation_specs,
            completion_entries,
            completion_feed_retention: Some(completion_feed_retention),
            cursors: self.completion_cursor_snapshot(),
        })
    }

    fn shell_record_mut(
        &mut self,
        id: &OperationId,
    ) -> Result<&mut ShellRecord, OpsLifecycleError> {
        self.records
            .get_mut(id)
            .ok_or_else(|| OpsLifecycleError::NotFound(id.clone()))
    }

    fn collect_wait_outcomes(
        &self,
        operation_ids: &[OperationId],
    ) -> Result<Vec<(OperationId, OperationTerminalOutcome)>, OpsLifecycleError> {
        operation_ids
            .iter()
            .map(|operation_id| {
                let outcome = self.terminal_outcome(operation_id)?.ok_or_else(|| {
                    OpsLifecycleError::Internal(format!(
                        "wait_all completed without terminal outcome for {operation_id}"
                    ))
                })?;
                Ok((operation_id.clone(), outcome))
            })
            .collect()
    }
}

impl Default for ShellState {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_COMPLETED, None)
    }
}

// ---------------------------------------------------------------------------
// Public configuration & registry
// ---------------------------------------------------------------------------

/// Configuration for [`RuntimeOpsLifecycleRegistry`].
#[derive(Debug, Clone)]
pub struct OpsLifecycleConfig {
    /// Maximum number of completed operations to retain (default: 256).
    /// Values below one are normalized to one.
    pub max_completed: usize,
    /// Maximum concurrent non-terminal operations (None = unlimited).
    pub max_concurrent: Option<usize>,
}

impl Default for OpsLifecycleConfig {
    fn default() -> Self {
        Self {
            max_completed: DEFAULT_MAX_COMPLETED,
            max_concurrent: None,
        }
    }
}

/// Per-runtime shared registry for async operation lifecycle truth.
///
/// Per-operation canonical lifecycle state is owned by the DSL authority
/// embedded in the shell. This struct manages I/O concerns: watcher
/// channels, timestamps, peer handles, snapshot assembly, FIFO eviction,
/// and the completion feed buffer.
///
/// TWO LOCKS. A call that changes the registry is a writer. Writers take
/// turns: one runs at a time, for the whole of its call. Inside its turn a
/// writer holds the state's lock only while it reads and changes the state.
/// A write that waits for the store (the end of an operation, the two
/// cursor writes) hands its snapshot to the persistence worker and waits
/// for the store's answer with the state's lock let go and its turn kept.
/// So a reader, which takes the state's lock alone, never waits for a store
/// write: it is answered during the wait. What it is told depends on the
/// write. An operation's end is shown to no reader before it is durable:
/// until the store has answered, the registry is as it was before the end.
/// A cursor write is applied before its snapshot is handed over and is
/// shown at once, whatever the store answers later. A second writer waits
/// for the first one's turn, as it would wait for its own write: the
/// snapshots are whole images, written in the order of the turns, each
/// holding everything the ones before it held. An export of the registry
/// for persistence takes a turn too, so it is never older than a snapshot
/// that is with the store.
#[derive(Debug)]
pub struct RuntimeOpsLifecycleRegistry {
    state: Arc<RwLock<ShellState>>,
    /// The writers' turn. It guards no data: the state is under its own
    /// lock, taken inside the turn.
    writer_turn: std::sync::Mutex<()>,
    job_end_delivery_ledger: InstalledJobEndDeliveryLedger,
}

/// A writer's turn among the registry's writers, with the state let go.
struct WriterTurn<'a> {
    /// Held for the length of the turn. It guards no data.
    _held: std::sync::MutexGuard<'a, ()>,
}

/// A writer's hold of the registry: its turn and, inside it, the state
/// locked for writing.
struct StateWrite<'a> {
    // Declared first, so let go first: the state before the turn.
    state: RwLockWriteGuard<'a, ShellState>,
    turn: WriterTurn<'a>,
}

impl<'a> StateWrite<'a> {
    /// Let the state go and keep the turn: readers are answered, and no
    /// other writer changes the registry.
    fn into_turn(self) -> WriterTurn<'a> {
        let Self { state, turn } = self;
        drop(state);
        turn
    }
}

impl std::ops::Deref for StateWrite<'_> {
    type Target = ShellState;

    fn deref(&self) -> &ShellState {
        &self.state
    }
}

impl std::ops::DerefMut for StateWrite<'_> {
    fn deref_mut(&mut self) -> &mut ShellState {
        &mut self.state
    }
}

/// Holds the sealed registry's write lock until the replacement is published.
/// An aborted start or a rejected transition restores the entire prior set
/// before a holder can read any of the staged records.
#[must_use]
pub(crate) struct PendingOwnerReloadRecords<'a> {
    state: StateWrite<'a>,
    previous: Option<mm_dsl::MeerkatMachineAuthoritySnapshot>,
    left: Vec<OperationId>,
}

impl PendingOwnerReloadRecords<'_> {
    pub(crate) fn commit(mut self) {
        self.previous = None;
        if !self.left.is_empty() {
            tracing::info!(
                operations = ?self.left,
                "a reload left operations behind: the registration it put in place does not hold them"
            );
        }
    }
}

impl Drop for PendingOwnerReloadRecords<'_> {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            self.state.restore_authority(previous);
        }
    }
}

/// The ledgers of job end delivery installed on a registry, one per record
/// scope, in the order their scopes were first installed: handles to the
/// owners of the durable job records, not facts of this registry. The facts
/// they write are typed state of those records' own machine.
#[derive(Default)]
struct InstalledJobEndDeliveryLedger(
    std::sync::Mutex<Vec<Arc<dyn meerkat_core::ops_lifecycle::JobEndDeliveryLedger>>>,
);

impl std::fmt::Debug for InstalledJobEndDeliveryLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let installed = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        f.debug_struct("InstalledJobEndDeliveryLedger")
            .field("installed", &installed)
            .finish()
    }
}

/// The ledgers of several record scopes installed on one registry, asked as
/// one.
///
/// Two owners of durable job records can serve one session under different
/// scopes: a host's own job route under the host's realm, the session's
/// tools under the realm of the session's build. Each holds only the
/// records of its scope, so a question is put to each in turn, and the one
/// that holds a record of an operation answers for it. A ledger that holds
/// none answers `NoRecord`, which decides nothing while another is still to
/// be asked. A ledger that answers for fewer operations than it was asked
/// said nothing of the rest: they read as `Unreadable` and are claimed as
/// `Unknown`, never as `NoRecord`, unless another ledger holds their record.
struct JobEndDeliveryLedgers(Vec<Arc<dyn meerkat_core::ops_lifecycle::JobEndDeliveryLedger>>);

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl meerkat_core::ops_lifecycle::JobEndDeliveryLedger for JobEndDeliveryLedgers {
    async fn durable_jobs_behind(
        &self,
        operations: &[OperationId],
    ) -> Vec<meerkat_core::ops_lifecycle::DurableJobBehind> {
        use meerkat_core::ops_lifecycle::DurableJobBehind;
        let mut answers = vec![DurableJobBehind::NoRecord; operations.len()];
        for ledger in &self.0 {
            // A ledger that could not read its records leaves the operation
            // open: the record may stand in another scope.
            let open: Vec<usize> = (0..operations.len())
                .filter(|&index| {
                    matches!(
                        answers[index],
                        DurableJobBehind::NoRecord | DurableJobBehind::Unreadable
                    )
                })
                .collect();
            if open.is_empty() {
                break;
            }
            let asked: Vec<OperationId> = open
                .iter()
                .map(|&index| operations[index].clone())
                .collect();
            let mut answered = ledger.durable_jobs_behind(&asked).await.into_iter();
            for index in open {
                match answered.next() {
                    Some(DurableJobBehind::NoRecord) => {}
                    Some(answer) => answers[index] = answer,
                    // The ledger answered for fewer operations than it was
                    // asked: it said nothing of this one, which is not "no
                    // record".
                    None => answers[index] = DurableJobBehind::Unreadable,
                }
            }
        }
        answers
    }

    async fn claim_end_host_events(
        &self,
        operations: &[OperationId],
    ) -> Vec<meerkat_core::ops_lifecycle::EndHostEventClaim> {
        use meerkat_core::ops_lifecycle::EndHostEventClaim;
        let mut claims = vec![EndHostEventClaim::NoRecord; operations.len()];
        for ledger in &self.0 {
            // An operation is claimed at the one ledger that holds its
            // record. `Unknown` of one ledger (it could not read or write)
            // leaves the operation open for the next, and stands when no
            // other holds the record: no event is emitted on a guess.
            let open: Vec<usize> = (0..operations.len())
                .filter(|&index| {
                    matches!(
                        claims[index],
                        EndHostEventClaim::NoRecord | EndHostEventClaim::Unknown
                    )
                })
                .collect();
            if open.is_empty() {
                break;
            }
            let asked: Vec<OperationId> = open
                .iter()
                .map(|&index| operations[index].clone())
                .collect();
            let mut answered = ledger.claim_end_host_events(&asked).await.into_iter();
            for index in open {
                match answered.next() {
                    Some(EndHostEventClaim::NoRecord) => {}
                    Some(claim) => claims[index] = claim,
                    // The ledger answered for fewer operations than it was
                    // asked: nothing is known of this one's event, and
                    // `NoRecord` would emit it.
                    None => claims[index] = EndHostEventClaim::Unknown,
                }
            }
        }
        claims
    }

    async fn record_ends_taken(&self, operations: &[OperationId]) {
        // Each ledger writes the take to the records it holds and nothing
        // for an operation it holds no record of.
        for ledger in &self.0 {
            ledger.record_ends_taken(operations).await;
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RuntimeOpsDiagnosticSnapshot {
    pub operation_count: usize,
    pub active_count: usize,
    pub wait_request_id: Option<WaitRequestId>,
    pub pending_wait_present: bool,
    pub pending_wait_request_id: Option<WaitRequestId>,
    pub wait_operation_ids: Vec<OperationId>,
    pub operations: Vec<OperationLifecycleSnapshot>,
}

impl Default for RuntimeOpsLifecycleRegistry {
    fn default() -> Self {
        Self {
            state: Arc::new(RwLock::new(ShellState::default())),
            writer_turn: std::sync::Mutex::new(()),
            job_end_delivery_ledger: InstalledJobEndDeliveryLedger::default(),
        }
    }
}

impl RuntimeOpsLifecycleRegistry {
    pub fn new() -> Self {
        let dsl = new_ops_dsl_authority();
        let feed_capacity = DEFAULT_MAX_COMPLETED.max(1);
        let feed_buffer = Arc::new(FeedBuffer::new(feed_capacity));
        Self {
            state: Arc::new(RwLock::new(ShellState {
                dsl,
                records: HashMap::new(),
                starter_retained_work: HashMap::new(),
                pending_wait: None,
                completed_order: VecDeque::new(),
                max_completed: DEFAULT_MAX_COMPLETED,
                max_concurrent: None,
                wait_request_id: None,
                feed_buffer,
                persist_tx: None,
                persistence_sealed: false,
                persist_epoch_id: None,
                persist_cursor_state: None,
                owner_retired: false,
                build_close: std::sync::Weak::new(),
                operation_ends: crate::tokio::sync::watch::channel(()).0,
                quiescence: crate::session_quiescence::SessionQuiescenceCounter::new(),
            })),
            writer_turn: std::sync::Mutex::new(()),
            job_end_delivery_ledger: InstalledJobEndDeliveryLedger::default(),
        }
    }

    pub fn with_config(config: OpsLifecycleConfig) -> Self {
        Self {
            state: Arc::new(RwLock::new(ShellState::new(
                config.max_completed,
                config.max_concurrent,
            ))),
            writer_turn: std::sync::Mutex::new(()),
            job_end_delivery_ledger: InstalledJobEndDeliveryLedger::default(),
        }
    }

    fn recover_completion_feed_entry(
        shell: &mut ShellState,
        operation_id: &OperationId,
        entry: &CompletionFeedCanonicalState,
    ) -> Result<(), OpsLifecycleError> {
        let expected_operation_id = mm_dsl::OperationId::from_domain(operation_id).0;
        let terminal_outcome_kind =
            mm_dsl::OperationTerminalOutcomeKind::from(&entry.terminal_outcome);
        let effects = shell.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::RecoverCompletionFeedEntry {
                operation_id: expected_operation_id.clone(),
                kind: mm_dsl::OperationKind::from(entry.kind),
                terminal_outcome: terminal_outcome_kind,
                terminal_payload: entry.terminal_outcome.clone(),
                completion_sequence: entry.seq,
            },
            "RecoverCompletionFeedEntry",
        )?;
        let recovered = effects.iter().find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::CompletionFeedEntryRecovered {
                operation_id,
                seq,
                kind,
                terminal_outcome,
                terminal_payload,
            } => Some((
                operation_id,
                *seq,
                OperationKind::from(*kind),
                *terminal_outcome,
                terminal_payload,
            )),
            _ => None,
        });
        let Some((operation_id, seq, kind, terminal_outcome, terminal_payload)) = recovered else {
            return Err(OpsLifecycleError::Internal(
                "generated completion-feed recovery emitted no recovered entry".into(),
            ));
        };
        if operation_id != &expected_operation_id
            || seq != entry.seq
            || kind != entry.kind
            || terminal_outcome != terminal_outcome_kind
            || terminal_payload != &entry.terminal_outcome
        {
            return Err(OpsLifecycleError::Internal(format!(
                "generated completion-feed recovery drifted for {operation_id}"
            )));
        }
        Ok(())
    }

    /// Hand this registry the quiescence counter of the session entry that
    /// owns it. Called once, where the entry is built, before the entry is
    /// published; from then on every change of this registry's authority
    /// moves the entry's counter. Observation only: no transition reads it.
    pub(crate) fn bind_session_quiescence_counter(
        &self,
        counter: crate::session_quiescence::SessionQuiescenceCounter,
    ) {
        // A poisoned lock still binds: the counter is plain observation state
        // and a registry left on its private counter would hide its changes
        // from the entry's quiescence read.
        let _turn = self.take_turn();
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.quiescence = counter;
    }

    /// Read the generated operation authorities without changing this
    /// registration. The actual close repeats the check under the fence.
    pub fn holds_member_operations(&self, session: &SessionId) -> Result<bool, OpsLifecycleError> {
        self.read_state()?.holds_member_operations(session)
    }

    /// A durable end, including that of a detached wait, can unblock an
    /// edit after the last run has already settled.
    pub fn subscribe_operation_ends(
        &self,
    ) -> Result<crate::tokio::sync::watch::Receiver<()>, OpsLifecycleError> {
        Ok(self.read_state()?.operation_ends.subscribe())
    }

    /// Called under the registration and session mutation gates, after the
    /// last run and every admitted input have settled. Hold the same lock
    /// that admits RegisterOp. Only the mechanical admission fence changes,
    /// so this never waits for a writer's store acknowledgement. An end
    /// pending persistence is still visible as open until its commit.
    pub(crate) fn fence_member_operations(
        &self,
        session: &SessionId,
    ) -> Result<Option<Arc<()>>, OpsLifecycleError> {
        let mut state = self
            .state
            .write()
            .map_err(|_| OpsLifecycleError::Internal("ops lifecycle registry poisoned".into()))?;
        if state.build_close.strong_count() > 0 || state.holds_member_operations(session)? {
            return Ok(None);
        }
        let fence = Arc::new(());
        state.build_close = Arc::downgrade(&fence);
        Ok(Some(fence))
    }

    /// The open operations and the standing member operations of this
    /// registry, from ONE hold of its lock taken without waiting: `None`
    /// when the lock is write-held. A writer holds that lock while it
    /// applies a transition and captures its snapshot, and again while it
    /// commits; it does not hold it while the store writes. Everything is
    /// read from the registry authority's own state (`op_statuses`,
    /// `op_kinds`, `op_sources`). Observation only.
    ///
    /// OPEN: every operation whose status is `Provisioning`, `Running` or
    /// `Retiring`, except an operation of kind `MobMemberChild` in `Running`.
    /// IN TRANSIT, counted among the open ones: every operation of kind
    /// `MobMemberChild` in `Provisioning` or `Retiring`, a member being
    /// seated or retired under this registry's session. An operation in
    /// one of those two statuses whose kind the authority does not hold is
    /// open and not in transit.
    /// STANDING: every operation of kind `MobMemberChild` in `Running`, a
    /// member seated under this registry's session, by its id and its
    /// source, in operation id order.
    ///
    /// Counted OPEN and never standing: an operation in `Running` whose kind
    /// the authority does not hold (a recovered state can hold a status with
    /// no kind), and one whose key is not an operation id, which has no
    /// identity to return.
    pub(crate) fn try_open_and_standing_member_operations(
        &self,
    ) -> Option<OpenAndStandingMemberOperations> {
        let state = match self.state.try_read() {
            Ok(state) => state,
            // A poisoned registry is still read, as its diagnostic read does.
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        let machine = state.dsl.0.state();
        let mut open = 0;
        let mut members_in_transit = 0;
        let mut standing_members = Vec::new();
        for (key, status) in &machine.op_statuses {
            match status {
                mm_dsl::OperationStatus::Provisioning | mm_dsl::OperationStatus::Retiring => {
                    open += 1;
                    if matches!(
                        machine.op_kinds.get(key),
                        Some(mm_dsl::OperationKind::MobMemberChild)
                    ) {
                        members_in_transit += 1;
                    }
                }
                mm_dsl::OperationStatus::Running => {
                    let seated_member = matches!(
                        machine.op_kinds.get(key),
                        Some(mm_dsl::OperationKind::MobMemberChild)
                    );
                    match serde_json::from_str::<OperationId>(key) {
                        Ok(operation_id) if seated_member => {
                            standing_members.push(
                                crate::session_quiescence::StandingMemberOperation {
                                    operation_id,
                                    // A source the authority holds and that
                                    // does not read as one is returned as
                                    // none: it matches nothing.
                                    source: machine
                                        .op_sources
                                        .get(key)
                                        .and_then(|source| source.to_domain().ok()),
                                },
                            );
                        }
                        // Another kind, no kind held, or no identity: open.
                        _ => open += 1,
                    }
                }
                _ => {}
            }
        }
        standing_members.sort_by(|a, b| a.operation_id.cmp(&b.operation_id));
        Some(OpenAndStandingMemberOperations {
            open,
            members_in_transit,
            standing_members,
        })
    }

    /// Wire a persistence channel for durable snapshot writes.
    ///
    /// After this call, terminal transitions (complete/fail/cancel/abort)
    /// capture a snapshot and queue it to the channel. A dedicated
    /// persistence task should drain the channel and write to the store.
    pub fn set_persistence_channel(
        &self,
        tx: crate::tokio::sync::mpsc::UnboundedSender<OpsLifecyclePersistenceRequest>,
        epoch_id: meerkat_core::RuntimeEpochId,
        cursor_state: Arc<meerkat_core::EpochCursorState>,
    ) {
        let _turn = self.take_turn();
        if let Ok(mut state) = self.state.write() {
            if state.owner_retired || state.persistence_sealed {
                tracing::warn!(
                    "ignored attempt to rewire a terminally sealed ops persistence channel"
                );
                return;
            }
            state.persist_tx = Some(tx);
            state.persist_epoch_id = Some(epoch_id);
            state.persist_cursor_state = Some(cursor_state);
        }
    }

    /// Terminalize every live operation, persist those generated transitions,
    /// then close both lifecycle admission and the persistence producer.
    ///
    /// The writers' turn, held for the whole call, excludes every callback
    /// that retained this registry and would change it; a reader is answered
    /// between the transitions. Each terminal transition waits for its
    /// durable worker acknowledgement; taking the sender afterward therefore
    /// leaves no queued write behind. The unregister coordinator must join
    /// the owned worker before publishing final lifecycle deletion in the
    /// RuntimeStore.
    pub(crate) fn retire_owner_for_unregister(
        &self,
        reason: String,
    ) -> Result<(), OpsLifecycleError> {
        let closed_sender = {
            let state = self.write_state()?;
            if state.owner_retired {
                return Ok(());
            }
            let mut state = self.terminate_owner_in_turn(state, &reason)?;
            // An end is untold: the unregister's verdict will keep this
            // registry's snapshot for the next registration. It is written
            // once more here, while the persistence is still open, in the
            // form that holds no operation whose end a durable job record
            // tells. The machine answers whether an end is untold and holds
            // the set of such operations; nothing is decided here. A
            // registry with no untold end writes nothing more.
            if state.completion_notice_owed()?
                && let Some(pending) = state.begin_persist(StoredForm::KeptForAnUntoldEnd)?
            {
                let turn = state.into_turn();
                pending.wait()?;
                state = self.write_state_in(turn)?;
            }
            state.owner_retired = true;
            state.persistence_sealed = true;
            state.persist_epoch_id = None;
            state.persist_cursor_state = None;
            state.persist_tx.take()
        };
        drop(closed_sender);
        Ok(())
    }

    /// Seal process-local operation production after the owning runtime shell
    /// loses durable authority.
    ///
    /// Unlike ordinary unregister, this deliberately does not synthesize
    /// terminal operation transitions and does not persist the uncertain live
    /// image. The durable store remains the only recovery authority. Taking the
    /// producer lets the machine join the exact persistence worker before a
    /// replacement registration is admitted. `owner_retired` stays false:
    /// callbacks that retained the old Arc may still read its operation
    /// identity, while the seal refuses every change they would make of an
    /// operation ([`ShellState::admit_change`]) and prevents them from
    /// publishing that uncertain image. The recovered successor owns
    /// canonical terminalization.
    pub(crate) fn seal_owner_for_reload_required_discard(&self) -> Result<(), OpsLifecycleError> {
        self.seal_owner()
    }

    /// Seal the registry of a registration that is removed from its session
    /// without an unregister: the one a predecessor settlement published for
    /// its drain, and the one an archive recovered.
    ///
    /// The removal writes nothing and ends no operation, so the stored row
    /// stays the authority and whichever registration the session has next
    /// recovers from it. A caller that was handed this registry before the
    /// removal (a job's delivery is, when it is routed) keeps it afterwards.
    /// From the seal on it reads the operations as the registration left
    /// them, is refused every change, and can store nothing: the producer
    /// is taken here, so the machine can join the registration's persistence
    /// worker before a successor registers.
    pub(crate) fn seal_owner_for_registration_removal(&self) -> Result<(), OpsLifecycleError> {
        self.seal_owner()
    }

    /// Close the persistence producer and the door of every holder's change.
    ///
    /// The seal takes the writers' turn, so it waits for a write in flight:
    /// a change that reached the registry before the seal is a change of the
    /// session's own registration and stands as written. No snapshot is
    /// queued behind it, because each writer waits for its own store answer
    /// inside its turn. Dropping the producer therefore ends the persistence
    /// worker's loop with nothing left to write.
    fn seal_owner(&self) -> Result<(), OpsLifecycleError> {
        let closed_sender = {
            let mut state = self.write_state()?;
            state.persistence_sealed = true;
            state.persist_epoch_id = None;
            state.persist_cursor_state = None;
            state.persist_tx.take()
        };
        drop(closed_sender);
        Ok(())
    }

    /// Test-support entry to the exact ReloadRequired discard seal, for
    /// consumers that must observe a sealed owner registry without driving a
    /// full durability-reload discard.
    #[cfg(any(test, feature = "test-support"))]
    pub fn seal_owner_for_reload_required_discard_for_test(&self) -> Result<(), OpsLifecycleError> {
        self.seal_owner_for_reload_required_discard()
    }

    /// Stage, on this registry, the operations that the reload of its
    /// owner's registration leaves behind: each operation that has not ended
    /// here and that `successor`, the registry of the registration the
    /// reload puts in this one's place, does not hold.
    ///
    /// The reload's worker calls this where it publishes the successor,
    /// under the same hold of the sessions, so whoever can read the
    /// successor's registration can read the record
    /// ([`OpsLifecycleRegistry::operation_left_at_owner_reload`]). This
    /// registry is sealed by then. The record is no change of an operation:
    /// it ends none, and nothing stores it. Which operations have not ended
    /// is the machine's word (`ClassifyOperationTerminality`), and the
    /// machine takes the record only for an operation it holds not ended
    /// and keeps the set (`op_left_at_owner_reload`).
    ///
    /// An operation the successor holds, running or ended, is not recorded:
    /// it stands there, and its holder follows the successor.
    pub(crate) fn prepare_operations_left_at_owner_reload(
        &self,
        successor: &RuntimeOpsLifecycleRegistry,
    ) -> Result<PendingOwnerReloadRecords<'_>, OpsLifecycleError> {
        let held_by_successor = successor.read_state()?.operation_ids()?;
        let state = self.write_state()?;
        let left: Vec<OperationId> = state
            .owner_termination_targets()?
            .into_iter()
            .map(|(id, _status)| id)
            .filter(|id| !held_by_successor.contains(id))
            .collect();
        let mut pending = PendingOwnerReloadRecords {
            previous: (!left.is_empty()).then(|| state.dsl.0.snapshot()),
            state,
            left,
        };
        for id in &pending.left {
            pending.state.dsl_apply(
                mm_dsl::MeerkatMachineInput::RecordOperationLeftAtOwnerReload {
                    operation_id: mm_dsl::OperationId::from_domain(id).0,
                },
                "RecordOperationLeftAtOwnerReload",
            )?;
        }
        Ok(pending)
    }

    /// Test-support entry to the record a reload leaves on the registry of
    /// the registration it replaces, for consumers that must observe a
    /// registry whose operation was left without driving a full reload.
    #[cfg(any(test, feature = "test-support"))]
    pub fn record_operations_left_at_owner_reload_for_test(
        &self,
        successor: &RuntimeOpsLifecycleRegistry,
    ) -> Result<(), OpsLifecycleError> {
        self.prepare_operations_left_at_owner_reload(successor)?
            .commit();
        Ok(())
    }

    /// Open persistence for a registry reconstructed from durable authority
    /// by a mechanical registration: an exact ReloadRequired cold
    /// replacement, an archive's recovery, a predecessor settlement. No
    /// sealed or retired registry can cross this boundary: a seal is final,
    /// and what follows it is a registry recovered anew from the stored row.
    pub(crate) fn install_recovered_persistence_channel(
        &self,
        tx: crate::tokio::sync::mpsc::UnboundedSender<OpsLifecyclePersistenceRequest>,
        epoch_id: meerkat_core::RuntimeEpochId,
        cursor_state: Arc<meerkat_core::EpochCursorState>,
    ) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;
        if state.owner_retired || state.persistence_sealed || state.persist_tx.is_some() {
            return Err(OpsLifecycleError::Internal(
                "recovered operation registry is already retired, sealed, or has a persistence \
                 owner"
                    .to_string(),
            ));
        }
        state.persist_tx = Some(tx);
        state.persist_epoch_id = Some(epoch_id);
        state.persist_cursor_state = Some(cursor_state);
        Ok(())
    }

    /// Recover from a persisted snapshot.
    ///
    /// Rebuilds DSL state, retaining terminal operations and running
    /// `DetachedJobWait` bindings while stripping every other non-terminal
    /// operation. ReloadRequired recovery may preserve one exact typed record
    /// separately through `from_recovered_preserving_operation`. Fresh
    /// shell records come from specs; completion entries are seeded only after
    /// generated recovery authority accepts them.
    pub fn from_recovered(snapshot: PersistedOpsSnapshot) -> Result<Self, OpsLifecycleError> {
        Self::from_recovered_with_preservation(snapshot, None)
    }

    /// Recover one exact non-terminal operation for a ReloadRequired cold
    /// replacement. Ordinary cold startup continues to apply the generated
    /// discard classification. The explicit expectation must match the exact
    /// persisted identity, kind, and source before the record is retained.
    ///
    /// `snapshot` is the stored operations row. Without `handed` it is the
    /// sealed snapshot of the registration the reload replaces, which that
    /// registration wrote, and the operation is kept as the row holds it.
    ///
    /// `handed` is that sealed snapshot when it was not stored: the store
    /// refuses the replaced registration's handle, so nothing of it is
    /// written. The kept operation then crosses as the replaced registration
    /// held it: its record there is taken onto the stored row, in place of
    /// the row's own when the row holds the operation too (a row written
    /// while the operation was provisioning does not take a started
    /// operation back). Nothing else of the handed snapshot is recovered.
    /// What the store holds stands against it: the record is taken only onto
    /// a row of the replaced registration's own epoch, never over an end the
    /// row holds, and never over another operation under its id.
    ///
    /// Check the owner session, kind, source and live status in both
    /// records before replacing either. A mismatch or a different stored
    /// epoch yields a typed [`ReloadOperationRefusal`]. An operation the
    /// replaced registration does not hold matches nothing, whether its
    /// snapshot was stored or handed over.
    pub(crate) fn from_recovered_preserving_operation(
        mut snapshot: PersistedOpsSnapshot,
        owner_session_id: &SessionId,
        preservation: &meerkat_core::OperationRetentionRequest,
        handed: Option<&PersistedOpsSnapshot>,
    ) -> Result<Self, OperationRetentionError> {
        let operation_id = preservation.operation_id();
        let refused = |refusal| OperationRetentionError::Refused {
            operation_id: operation_id.clone(),
            refusal,
        };
        // Whether the reload can keep `record`: it is the operation asked
        // for, and it has not ended.
        // Check both copies before the handoff overwrites the durable
        // spec. The canonical operation carries kind and source, but only
        // the spec identifies the session that owns it.
        let keepable = |record: &OperationCanonicalState, spec: &OperationSpec| {
            if &spec.owner_session_id != owner_session_id {
                return Err(refused(ReloadOperationRefusal::AnotherOwner));
            }
            if &spec.id != operation_id {
                return Err(OperationRetentionError::Lifecycle(
                    preservation_request_matched_nothing(operation_id),
                ));
            }
            if spec.kind != record.kind
                || spec.operation_source != record.operation_source
                || record.kind != preservation.expected_kind()
                || record.operation_source.as_ref() != Some(preservation.expected_source())
            {
                return Err(refused(ReloadOperationRefusal::AnotherKindOrSource));
            }
            if !matches!(
                record.status,
                OperationStatus::Provisioning | OperationStatus::Running
            ) || record.terminal_outcome.is_some()
                || record.completion_sequence.is_some()
            {
                return Err(refused(ReloadOperationRefusal::Ended));
            }
            Ok(())
        };
        if let Some(handed) = handed
            && snapshot.epoch_id != handed.epoch_id
        {
            return Err(refused(ReloadOperationRefusal::AnotherEpoch));
        }
        match (
            snapshot.authority_state.operations.get(operation_id),
            snapshot.operation_specs.get(operation_id),
        ) {
            (Some(stored), Some(spec)) => keepable(stored, spec)?,
            (None, None) => {}
            _ => {
                return Err(OperationRetentionError::Lifecycle(
                    preservation_request_matched_nothing(operation_id),
                ));
            }
        }
        if let Some(handed) = handed {
            let (Some(state), Some(spec)) = (
                handed.authority_state.operations.get(operation_id),
                handed.operation_specs.get(operation_id),
            ) else {
                return Err(OperationRetentionError::Lifecycle(
                    preservation_request_matched_nothing(operation_id),
                ));
            };
            keepable(state, spec)?;
            snapshot
                .authority_state
                .operations
                .insert(operation_id.clone(), state.clone());
            snapshot
                .operation_specs
                .insert(operation_id.clone(), spec.clone());
        }
        Self::from_recovered_with_preservation(snapshot, Some(preservation))
            .map_err(OperationRetentionError::Lifecycle)
    }

    fn from_recovered_with_preservation(
        snapshot: PersistedOpsSnapshot,
        preservation: Option<&meerkat_core::OperationRetentionRequest>,
    ) -> Result<Self, OpsLifecycleError> {
        let PersistedOpsSnapshot {
            epoch_id: _,
            authority_state,
            operation_specs,
            completion_entries,
            completion_feed_retention,
            cursors,
        } = snapshot;
        let max_completed = authority_state.max_completed;
        let max_concurrent = authority_state.max_concurrent;
        let next_completion_seq = authority_state.next_completion_seq;
        let authority_completion_entries = authority_state.completion_feed_entries;
        let authority_operations = authority_state.operations;
        if let Some(expected) = preservation {
            let exact_match = authority_operations
                .get(expected.operation_id())
                .is_some_and(|op| {
                    op.kind == expected.expected_kind()
                        && op.operation_source.as_ref() == Some(expected.expected_source())
                        && matches!(
                            op.status,
                            OperationStatus::Provisioning | OperationStatus::Running
                        )
                        && op.terminal_outcome.is_none()
                        && op.completion_sequence.is_none()
                });
            if !exact_match {
                return Err(preservation_request_matched_nothing(
                    expected.operation_id(),
                ));
            }
        }
        let mut shell = ShellState::new(max_completed, max_concurrent);

        // Replay every persisted op through generated recovery authority.
        // The transition accepts terminal records with outcome/sequence
        // witnesses plus running DetachedJobWait records with their typed
        // source. Other non-terminal rows remain volatile.
        let mut retained_ids: HashSet<OperationId> = HashSet::new();
        // The stored records the generated classification discards although
        // they hold a completion sequence, so a feed row. Nothing of a
        // discarded record is restored: its feed row and its projection row
        // are left out below as well. Only an ended operation a durable job
        // record tells is discarded with a sequence (a record discarded for
        // not having ended has none, and a capacity slot has no feed row);
        // its row is the end the teardown gave the operation, never the
        // job's. A feed row of any other operation without its generated
        // record still fails the recovery.
        let mut discarded_ids: HashSet<OperationId> = HashSet::new();
        for (op_id, op_state) in authority_operations {
            let terminal_outcome = op_state
                .terminal_outcome
                .as_ref()
                .map(mm_dsl::OperationTerminalOutcomeKind::from);
            let terminal_payload = op_state.terminal_outcome.clone();
            let disposition = ShellState::recovered_operation_record_disposition(
                &op_id,
                op_state.status,
                op_state.kind,
                terminal_outcome.is_some(),
                terminal_payload.is_some(),
                op_state.completion_sequence.is_some(),
                op_state.operation_source.as_ref(),
            )?;
            if disposition == RecoveredOperationRecordDisposition::Discard {
                let preserve_exact_operation = preservation.is_some_and(|expected| {
                    expected.operation_id() == &op_id
                        && expected.expected_kind() == op_state.kind
                        && op_state.operation_source.as_ref() == Some(expected.expected_source())
                }) && matches!(
                    op_state.status,
                    OperationStatus::Provisioning | OperationStatus::Running
                ) && op_state.terminal_outcome.is_none()
                    && op_state.completion_sequence.is_none();
                if !preserve_exact_operation {
                    if op_state.completion_sequence.is_some() {
                        discarded_ids.insert(op_id);
                    }
                    continue;
                }
                let spec = operation_specs.get(&op_id).ok_or_else(|| {
                    OpsLifecycleError::Internal(format!(
                        "ReloadRequired operation {op_id} has no exact persisted operation spec"
                    ))
                })?;
                if spec.kind != op_state.kind
                    || spec.operation_source.as_ref() != op_state.operation_source.as_ref()
                {
                    return Err(OpsLifecycleError::Internal(format!(
                        "ReloadRequired operation {op_id} persisted spec drifted from generated authority"
                    )));
                }
                let effects = shell.dsl_apply_with_effects(
                    mm_dsl::MeerkatMachineInput::RegisterOp {
                        operation_id: mm_dsl::OperationId::from_domain(&op_id).0,
                        kind: mm_dsl::OperationKind::from_domain(&spec.kind),
                        source: spec
                            .operation_source
                            .as_ref()
                            .map(mm_dsl::OperationSource::from_domain),
                        max_concurrent: max_concurrent.map(|limit| limit as u64),
                    },
                    "RecoverReloadRequiredOperation",
                )?;
                if let Some(error) = op_registration_error_from_effects(&op_id, &effects)? {
                    return Err(error);
                }
                if op_state.status == OperationStatus::Running {
                    apply_op_transition(
                        &mut shell,
                        ChangeBy::Holder,
                        &op_id,
                        mm_dsl::MeerkatMachineInput::StartOp {
                            operation_id: mm_dsl::OperationId::from_domain(&op_id).0,
                        },
                        mm_dsl::OpLifecycleActionKind::Start,
                    )?;
                }
                retained_ids.insert(op_id);
                continue;
            }
            if let Some(spec_source) = operation_specs
                .get(&op_id)
                .and_then(|spec| spec.operation_source.as_ref())
                && op_state.operation_source.as_ref() != Some(spec_source)
            {
                return Err(OpsLifecycleError::Internal(format!(
                    "persisted operation source mirror for {op_id} drifted from generated authority"
                )));
            }
            let recovery = mm_dsl::MeerkatMachineInput::RecoverOpRecord {
                operation_id: mm_dsl::OperationId::from_domain(&op_id).0,
                status: mm_dsl::OperationStatus::from(op_state.status),
                kind: mm_dsl::OperationKind::from(op_state.kind),
                source: op_state
                    .operation_source
                    .as_ref()
                    .map(mm_dsl::OperationSource::from_domain),
                peer_ready: op_state.peer_ready,
                progress_count: u64::from(op_state.progress_count),
                terminal_outcome,
                terminal_payload,
                completion_sequence: op_state.completion_sequence,
            };
            shell.dsl_apply(recovery, "RecoverOpRecord")?;
            let recovered_seq = shell.completion_sequence(&op_id);
            if op_state.completion_sequence != recovered_seq {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated op recovery completion sequence mismatch for {op_id}"
                )));
            }
            retained_ids.insert(op_id);
        }
        shell.dsl_apply(
            mm_dsl::MeerkatMachineInput::RecoverOpsCompletionCursor {
                next_completion_seq,
            },
            "RecoverOpsCompletionCursor",
        )?;
        shell.dsl_apply(
            mm_dsl::MeerkatMachineInput::RecoverCompletionConsumerCursors {
                agent_applied_cursor: cursors.agent_applied_cursor,
                runtime_observed_cursor: cursors.runtime_observed_seq,
                runtime_injected_cursor: cursors.runtime_last_injected_seq,
            },
            "RecoverCompletionConsumerCursors",
        )?;

        // Rebuild completed_order from generated completion-sequence truth,
        // never from the persisted shell ordering mirror.
        let mut recovered_completed: Vec<(CompletionSeq, OperationId)> = retained_ids
            .iter()
            .filter_map(|id| shell.completion_sequence(id).map(|seq| (seq, id.clone())))
            .collect();
        recovered_completed.sort_by_key(|(seq, _)| *seq);
        shell.completed_order = recovered_completed.into_iter().map(|(_, id)| id).collect();

        // Recover generated-owned feed authority for entries whose operation
        // record is no longer retained. Retained records already wrote their
        // feed authority through RecoverOpRecord above. The feed row of a
        // record the classification discarded is not recovered.
        for (operation_id, entry) in &authority_completion_entries {
            if !retained_ids.contains(operation_id) && !discarded_ids.contains(operation_id) {
                Self::recover_completion_feed_entry(&mut shell, operation_id, entry)?;
            }
        }

        let canonical_feed_entries = shell.completion_feed_authority_entries()?;
        for (operation_id, entry) in &authority_completion_entries {
            if discarded_ids.contains(operation_id) {
                continue;
            }
            let Some(recovered_entry) = canonical_feed_entries.get(operation_id) else {
                return Err(OpsLifecycleError::Internal(format!(
                    "persisted completion feed authority for {operation_id} was not recovered"
                )));
            };
            if recovered_entry != entry {
                return Err(OpsLifecycleError::Internal(format!(
                    "persisted completion feed authority drifted from generated recovery for {operation_id}"
                )));
            }
        }

        // Projection rows may carry display metadata only after generated
        // feed authority has decided the operation id, sequence, kind, and
        // terminal outcome. Any semantic drift fails closed.
        let mut projection_entries_by_id: HashMap<OperationId, CompletionEntry> = HashMap::new();
        for entry in completion_entries {
            if discarded_ids.contains(&entry.operation_id) {
                continue;
            }
            let Some(authority_entry) = canonical_feed_entries.get(&entry.operation_id) else {
                return Err(OpsLifecycleError::Internal(format!(
                    "persisted completion feed projection for {} has no generated feed authority",
                    entry.operation_id
                )));
            };
            if authority_entry.seq != entry.seq
                || authority_entry.kind != entry.kind
                || authority_entry.terminal_outcome != entry.terminal_outcome
            {
                return Err(OpsLifecycleError::Internal(format!(
                    "persisted completion feed projection for {} drifted from generated feed authority",
                    entry.operation_id
                )));
            }
            projection_entries_by_id.insert(entry.operation_id.clone(), entry);
        }

        let mut recovered_entries: Vec<(OperationId, CompletionFeedCanonicalState)> =
            canonical_feed_entries.into_iter().collect();
        recovered_entries.sort_by_key(|(_, entry)| entry.seq);
        if let Some(retention) = completion_feed_retention {
            // A suffix that held only rows of discarded records recovers as
            // empty: that is not a store without its retained suffix.
            if retention.dropped_count > 0
                && recovered_entries.is_empty()
                && discarded_ids.is_empty()
            {
                return Err(OpsLifecycleError::Internal(
                    "persisted completion-feed retention has no retained public suffix".to_string(),
                ));
            }
            if recovered_entries
                .first()
                .is_some_and(|(_, entry)| entry.seq <= retention.dropped_through)
            {
                return Err(OpsLifecycleError::Internal(
                    "persisted completion-feed retention overlaps the retained public suffix"
                        .to_string(),
                ));
            }
            shell.feed_buffer.recover_evicted_prefix(retention)?;
        }
        for (operation_id, entry) in recovered_entries {
            let projection = projection_entries_by_id.get(&operation_id);
            let display_name = operation_specs
                .get(&operation_id)
                .map(|spec| spec.display_name.clone())
                .or_else(|| projection.map(|entry| entry.display_name.clone()))
                .unwrap_or_default();
            let completed_at_ms = projection.and_then(|entry| entry.completed_at_ms);
            shell.feed_buffer.push(
                CompletionEntry {
                    seq: entry.seq,
                    operation_id,
                    kind: entry.kind,
                    display_name,
                    terminal_outcome: entry.terminal_outcome,
                    completed_at_ms,
                },
                &[],
            );
        }

        // Rebuild shell records from specs (fresh timestamps, no watchers)
        // — only for operations still retained in the DSL state.
        for (op_id, spec) in operation_specs {
            if retained_ids.contains(&op_id) {
                let mut spec = spec;
                let operation_source = shell.operation_source(&op_id)?;
                ShellState::align_spec_child_session_id_to_source(
                    &mut spec,
                    operation_source.as_ref(),
                );
                shell.records.insert(
                    op_id,
                    ShellRecord {
                        spec,
                        peer_handle: None,
                        watchers: Vec::new(),
                        created_at: Instant::now(),
                        started_at: None,
                        completed_at: None,
                        created_at_wall: SystemTime::now(),
                    },
                );
            }
        }

        Ok(Self {
            state: Arc::new(RwLock::new(shell)),
            writer_turn: std::sync::Mutex::new(()),
            job_end_delivery_ledger: InstalledJobEndDeliveryLedger::default(),
        })
    }

    /// Capture a serializable snapshot of the current state for persistence.
    ///
    /// Includes authority state, operation specs, completion entries, and
    /// generated completion-consumer cursor values.
    ///
    /// The export takes the writers' turn. While the snapshot of an
    /// operation's end is with the store, the end is not in the state; an
    /// export captured then, and written by its caller after that snapshot,
    /// would take the end back out of the stored state. So an export is
    /// never older than a snapshot already handed to the persistence worker.
    pub fn capture_persistence_snapshot(
        &self,
        epoch_id: meerkat_core::RuntimeEpochId,
        cursor_state: &meerkat_core::EpochCursorState,
    ) -> Result<PersistedOpsSnapshot, OpsLifecycleError> {
        let _turn = self.take_turn();
        let state = self
            .state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.capture_snapshot(epoch_id, cursor_state, StoredForm::Whole)
    }

    /// Whether a job the session's own agent started is still owed its end's
    /// turn, for the empty-resume verdict (`ResolveEmptyResumeRetirement`): a
    /// registration that holds such a job is not retired by a notice-only
    /// wake for something else.
    ///
    /// The rule is the machine's: for each operation that holds the starter
    /// fact this asks `ClassifyOperationStarterOutstanding` on the registry's
    /// own instance (not ended, or ended as completed, failed or cancelled
    /// with a completion neither the wake nor the agent's boundary has
    /// taken). The shell only walks the operations that hold the fact.
    pub fn starter_job_outstanding(&self) -> Result<bool, OpsLifecycleError> {
        let mut state = self.write_state()?;
        let held: Vec<String> = state
            .dsl
            .0
            .state()
            .op_starter_jobs
            .keys()
            .cloned()
            .collect();
        for operation_id_key in held {
            let effects = state.dsl_apply_with_effects(
                mm_dsl::MeerkatMachineInput::ClassifyOperationStarterOutstanding {
                    operation_id: operation_id_key.clone(),
                },
                "ClassifyOperationStarterOutstanding",
            )?;
            let mut outstanding = None;
            for effect in effects {
                match effect {
                    mm_dsl::MeerkatMachineEffect::OperationStarterOutstandingClassified {
                        operation_id,
                        outstanding: answer,
                    } if operation_id == operation_id_key => {
                        outstanding = Some(answer);
                    }
                    other => {
                        return Err(OpsLifecycleError::Internal(format!(
                            "unexpected generated starter-outstanding effect: {other:?}"
                        )));
                    }
                }
            }
            match outstanding {
                Some(true) => return Ok(true),
                Some(false) => {}
                None => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "generated starter-outstanding authority emitted no effect for {operation_id_key}"
                    )));
                }
            }
        }
        // A starter whose run holds retained work is owed its turn until a
        // turn of the agent has taken its end: its end is handed to the
        // retained-work carrier, and the resume is admitted a moment later
        // by the delivery owner. The machine's resume classifier answers.
        let retained: Vec<OperationId> = state.starter_retained_work.keys().cloned().collect();
        for operation_id in retained {
            if state.operation_starter_resume(&operation_id)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a job end that a run of the agent carried is still taken by
    /// no completed run, for the empty-resume verdict
    /// (`ResolveEmptyResumeRetirement`): a registration that holds such an
    /// end is not retired by a notice-only wake, because its unregister
    /// deletes this registry's state, and with it the carry that tells the
    /// end to the next run.
    ///
    /// The rule is the machine's: this asks
    /// `ClassifyAgentCompletionCarryOutstanding` on the registry's own
    /// instance and reads which arm answered.
    pub fn carried_completion_outstanding(&self) -> Result<bool, OpsLifecycleError> {
        let mut state = self.write_state()?;
        let effects = state.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::ClassifyAgentCompletionCarryOutstanding,
            "ClassifyAgentCompletionCarryOutstanding",
        )?;
        let mut outstanding = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::AgentCompletionCarryOutstandingClassified {
                    outstanding: answer,
                } if outstanding.is_none() => {
                    outstanding = Some(answer);
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated carry-outstanding effect: {other:?}"
                    )));
                }
            }
        }
        outstanding.ok_or_else(|| {
            OpsLifecycleError::Internal(
                "generated carry-outstanding classification emitted no answer".into(),
            )
        })
    }

    /// Whether an end is still untold: a completion whose kind wakes stands
    /// on this registration's feed above the agent's applied cursor, so no
    /// model request of this registration has carried it.
    ///
    /// The rule is the machine's: this asks `ClassifyCompletionNoticeOwed`
    /// on the registry's own instance, which is the one that holds the feed
    /// and the cursors. The unregister of the session reads the answer for
    /// the operations snapshot's durability verdict; it may ask a retired
    /// registry, whose instance still answers.
    pub fn completion_notice_owed(&self) -> Result<bool, OpsLifecycleError> {
        self.write_state()?.completion_notice_owed()
    }

    /// The end of the starter job `job_id` as the retained-work carrier
    /// delivers it, when this registration's generated resume classifier
    /// says the job's turn may still be asked as a resume of the starting
    /// run's retained work. The shell only finds the operation the fact
    /// names for that job and builds the record; the machine decides.
    pub fn starter_job_end_for_resume(
        &self,
        job_id: &str,
    ) -> Result<Option<crate::starter_job_end::StarterJobEnd>, OpsLifecycleError> {
        let (operation_id, retained_work) = {
            let mut state = self.write_state()?;
            let named: Option<OperationId> = {
                let facts = &state.dsl.0.state().op_starter_jobs;
                state
                    .starter_retained_work
                    .keys()
                    .find(|operation_id| {
                        facts
                            .get(&mm_dsl::OperationId::from_domain(operation_id).0)
                            .is_some_and(|named| named == job_id)
                    })
                    .cloned()
            };
            let Some(operation_id) = named else {
                return Ok(None);
            };
            let Some(retained_work) = state.operation_starter_resume(&operation_id)? else {
                return Ok(None);
            };
            (operation_id, retained_work)
        };
        // The stored end, from the registration's own completion feed.
        let Some(entry) = self
            .completion_feed_handle()
            .list_since(0)
            .entries
            .into_iter()
            .find(|entry| entry.operation_id == operation_id)
        else {
            return Ok(None);
        };
        let record = crate::runtime_loop::starter_job_record_for_entry(&entry, job_id.to_string());
        let result_digest = crate::starter_job_end::starter_job_end_result_digest(&record)
            .map_err(OpsLifecycleError::Internal)?;
        Ok(Some(crate::starter_job_end::StarterJobEnd {
            job_id: job_id.to_string(),
            record,
            retained_work,
            result_digest,
        }))
    }

    /// The delivery owner refused the committed delivery of the starter job
    /// `job_id`'s end for good: no resume is owed for it any more, so the
    /// bounded retention of ended operations takes the operation in its
    /// turn. The registration's resume classifier is not touched. For a job
    /// this registration holds no retained starter fact for, nothing is
    /// done.
    pub fn release_starter_job_end_delivery(&self, job_id: &str) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;
        let named: Option<OperationId> = {
            let facts = &state.dsl.0.state().op_starter_jobs;
            state
                .starter_retained_work
                .keys()
                .find(|operation_id| {
                    facts
                        .get(&mm_dsl::OperationId::from_domain(operation_id).0)
                        .is_some_and(|named| named == job_id)
                })
                .cloned()
        };
        let Some(operation_id) = named else {
            return Ok(());
        };
        state.dsl_apply(
            mm_dsl::MeerkatMachineInput::ReleaseOperationStarterDelivery {
                operation_id: mm_dsl::OperationId::from_domain(&operation_id).0,
            },
            "ReleaseOperationStarterDelivery",
        )
    }

    /// Snapshot generated completion-consumer cursor state.
    pub fn completion_cursor_snapshot(&self) -> meerkat_core::EpochCursorSnapshot {
        let state = self
            .state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.completion_cursor_snapshot()
    }

    /// Return a read handle to the completion feed.
    pub fn completion_feed_handle(&self) -> Arc<dyn CompletionFeed> {
        let state = self
            .state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::new(RuntimeCompletionFeed {
            buffer: Arc::clone(&state.feed_buffer),
            authority: Arc::downgrade(&self.state),
        })
    }

    /// Run `body` while this registry's lock is write-held, as a writer
    /// holds it while it applies or commits a transition. Test seam of the
    /// quiescence read's rows.
    #[cfg(test)]
    pub(crate) fn with_write_lock_held_for_test<R>(&self, body: impl FnOnce() -> R) -> R {
        let _turn = self.take_turn();
        let _held = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        body()
    }

    /// Capture a stable diagnostic snapshot of the canonical ops lifecycle state.
    pub(crate) fn diagnostic_snapshot(
        &self,
    ) -> Result<RuntimeOpsDiagnosticSnapshot, OpsLifecycleError> {
        let state = self
            .state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut operations = state
            .operation_ids()?
            .into_iter()
            .map(|id| state.snapshot(&id))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        operations.sort_by(|left, right| left.display_name.cmp(&right.display_name));
        Ok(RuntimeOpsDiagnosticSnapshot {
            operation_count: state.operation_count(),
            active_count: state.active_count(),
            wait_request_id: state.wait_request_id.clone(),
            pending_wait_present: state.pending_wait.is_some(),
            pending_wait_request_id: state
                .pending_wait
                .as_ref()
                .map(|pending_wait| pending_wait.wait_request_id.clone()),
            wait_operation_ids: state.wait_operation_ids()?,
            operations,
        })
    }

    fn read_state(&self) -> Result<RwLockReadGuard<'_, ShellState>, OpsLifecycleError> {
        self.state
            .read()
            .map_err(|_| OpsLifecycleError::Internal("ops lifecycle registry poisoned".into()))
    }

    /// Take the writers' turn. A turn can last as long as a store write (a
    /// writer keeps it while it waits for its durable write), so a turn
    /// that is taken is waited for without keeping a runtime worker's queue
    /// behind the wait.
    fn take_turn(&self) -> WriterTurn<'_> {
        let held = match self.writer_turn.try_lock() {
            Ok(turn) => turn,
            // The turn guards no data: a writer that panicked in its turn
            // left nothing of the turn's behind.
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                let turn = || {
                    self.writer_turn
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                };
                if self.turns_last_as_long_as_a_store_write() {
                    crate::worker_wait::wait_for_a_store_write(turn)
                } else {
                    crate::worker_wait::wait_for_another_thread(turn)
                }
            }
        };
        WriterTurn { _held: held }
    }

    /// Whether a writer's turn in this registry can last as long as a store
    /// write: whether the registry hands its snapshots to a persistence
    /// worker now. Without one a turn is a section in memory, and the wait
    /// for it is no wait for a store.
    fn turns_last_as_long_as_a_store_write(&self) -> bool {
        self.state
            .read()
            .is_ok_and(|state| state.persist_tx.is_some())
    }

    /// Take the writers' turn and, inside it, the state for writing.
    fn write_state(&self) -> Result<StateWrite<'_>, OpsLifecycleError> {
        self.write_state_in(self.take_turn())
    }

    /// Take the state for writing inside a turn the caller holds: the turn
    /// of a writer that let the state go while the store wrote its snapshot.
    fn write_state_in<'a>(
        &'a self,
        turn: WriterTurn<'a>,
    ) -> Result<StateWrite<'a>, OpsLifecycleError> {
        let state = self
            .state
            .write()
            .map_err(|_| OpsLifecycleError::Internal("ops lifecycle registry poisoned".into()))?;
        Ok(StateWrite { state, turn })
    }

    /// Apply the terminal transition `input` of operation `id` and answer
    /// once it stands: at once when no persistence channel is wired,
    /// otherwise once the store has answered for its snapshot. A transition
    /// the machine refuses, or whose write fails, leaves the registry as it
    /// was and is the error.
    ///
    /// The state is let go while the store writes, and the caller's turn
    /// among the writers is kept: the state the transition was staged on is
    /// the state it is committed on.
    fn apply_terminal_op_transition_durably<'a>(
        &'a self,
        mut state: StateWrite<'a>,
        by: ChangeBy,
        id: &OperationId,
        input: mm_dsl::MeerkatMachineInput,
        action: mm_dsl::OpLifecycleActionKind,
    ) -> Result<StateWrite<'a>, OpsLifecycleError> {
        let Some(staged) = stage_terminal_op_transition(&mut state, by, id, input, action)? else {
            return Ok(state);
        };
        let turn = state.into_turn();
        staged.pending.wait()?;
        let mut state = self.write_state_in(turn)?;
        state.restore_authority(staged.applied);
        Ok(state)
    }

    /// End operation `id` through the terminal transition `input`: the
    /// transition, durable where persistence is wired, then the shell's
    /// mechanics of an end (watchers, retention, the completion feed).
    fn end_operation(
        &self,
        id: &OperationId,
        input: mm_dsl::MeerkatMachineInput,
        action: mm_dsl::OpLifecycleActionKind,
    ) -> Result<(), OpsLifecycleError> {
        let state = self.write_state()?;
        let mut state =
            self.apply_terminal_op_transition_durably(state, ChangeBy::Holder, id, input, action)?;
        let completion_entry = state.finalize_terminal(id)?;
        state.publish_completion_entry(completion_entry);
        Ok(())
    }

    /// End every live operation of the owner, each in its own durable
    /// write, inside the turn the caller holds.
    ///
    /// This is the owner's teardown and not a holder's change
    /// ([`ChangeBy::OwnerTeardown`]): it runs on a sealed registry too, in
    /// memory, since a sealed registry writes nothing.
    fn terminate_owner_in_turn<'a>(
        &'a self,
        mut state: StateWrite<'a>,
        reason: &str,
    ) -> Result<StateWrite<'a>, OpsLifecycleError> {
        state.admit_change(ChangeBy::OwnerTeardown)?;
        let to_terminate = state.owner_termination_targets()?;

        for (op_id, _status) in &to_terminate {
            let terminal_outcome = OperationTerminalOutcome::Terminated {
                reason: reason.to_owned(),
            };
            let outcome_kind = mm_dsl::OperationTerminalOutcomeKind::from(&terminal_outcome);

            state = self.apply_terminal_op_transition_durably(
                state,
                ChangeBy::OwnerTeardown,
                op_id,
                mm_dsl::MeerkatMachineInput::TerminateOp {
                    operation_id: mm_dsl::OperationId::from_domain(op_id).0,
                    outcome: outcome_kind,
                    payload: terminal_outcome,
                },
                mm_dsl::OpLifecycleActionKind::Terminate,
            )?;

            if let Some(entry) = state.finalize_terminal(op_id)? {
                state.publish_completion_entry(Some(entry));
            }
        }
        Ok(state)
    }

    fn cancel_wait_all_internal(
        &self,
        wait_request_id: &WaitRequestId,
    ) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;
        match state.wait_request_id.as_ref() {
            Some(active) if active == wait_request_id => {
                // Clear the DSL barrier via the dedicated `CancelWaitAll`
                // transition. Unlike `SatisfyWaitAll`, it does not require
                // every member to be terminal (the request was dropped, not
                // resolved) and does not emit the `WaitAllSatisfied`.
                state.dsl_apply(
                    mm_dsl::MeerkatMachineInput::CancelWaitAll,
                    "CancelWaitAll(cancel)",
                )?;
                state.wait_request_id = None;
                if state
                    .pending_wait
                    .as_ref()
                    .is_some_and(|pending| pending.wait_request_id == *wait_request_id)
                {
                    state.pending_wait = None;
                }
                Ok(())
            }
            _ => {
                if state
                    .pending_wait
                    .as_ref()
                    .is_some_and(|pending| pending.wait_request_id == *wait_request_id)
                {
                    state.pending_wait = None;
                }
                Ok(())
            }
        }
    }
}

enum WaitAllFutureState {
    Ready(Option<Result<WaitAllResult, OpsLifecycleError>>),
    Waiting(tokio::sync::oneshot::Receiver<WaitAllSatisfied>),
    Done,
}

struct WaitAllFuture<'a> {
    registry: &'a RuntimeOpsLifecycleRegistry,
    wait_request_id: WaitRequestId,
    state: WaitAllFutureState,
}

impl Future for WaitAllFuture<'_> {
    type Output = Result<WaitAllResult, OpsLifecycleError>;

    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match &mut self.state {
            WaitAllFutureState::Ready(result) => {
                let ready = result.take().unwrap_or_else(|| {
                    Err(OpsLifecycleError::Internal(
                        "wait_all future polled after completion".into(),
                    ))
                });
                self.state = WaitAllFutureState::Done;
                Poll::Ready(ready)
            }
            WaitAllFutureState::Waiting(receiver) => match std::pin::Pin::new(receiver).poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(satisfied)) => {
                    let outcomes = match self.registry.read_state() {
                        Ok(state) => state.collect_wait_outcomes(&satisfied.operation_ids),
                        Err(err) => Err(err),
                    };
                    self.state = WaitAllFutureState::Done;
                    Poll::Ready(outcomes.map(|outcomes| WaitAllResult {
                        outcomes,
                        satisfied,
                    }))
                }
                Poll::Ready(Err(_)) => {
                    self.state = WaitAllFutureState::Done;
                    Poll::Ready(Err(OpsLifecycleError::Internal(
                        "wait_all completion channel dropped".into(),
                    )))
                }
            },
            WaitAllFutureState::Done => Poll::Ready(Err(OpsLifecycleError::Internal(
                "wait_all future polled after completion".into(),
            ))),
        }
    }
}

impl Drop for WaitAllFuture<'_> {
    fn drop(&mut self) {
        if matches!(self.state, WaitAllFutureState::Waiting(_))
            && let Err(err) = self
                .registry
                .cancel_wait_all_internal(&self.wait_request_id)
        {
            tracing::error!(
                wait_request_id = %self.wait_request_id,
                error = %err,
                "generated wait_all authority rejected cancellation during drop"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Generated op lifecycle result-class feedback
// ---------------------------------------------------------------------------

fn op_lifecycle_action_label(action: mm_dsl::OpLifecycleActionKind) -> &'static str {
    match action {
        mm_dsl::OpLifecycleActionKind::Start => "provisioning_succeeded",
        mm_dsl::OpLifecycleActionKind::Fail => "fail_operation",
        mm_dsl::OpLifecycleActionKind::PeerReady => "peer_ready",
        mm_dsl::OpLifecycleActionKind::ProgressReported => "report_progress",
        mm_dsl::OpLifecycleActionKind::Complete => "complete_operation",
        mm_dsl::OpLifecycleActionKind::Abort => "abort_provisioning",
        mm_dsl::OpLifecycleActionKind::Cancel => "cancel_operation",
        mm_dsl::OpLifecycleActionKind::RetireRequested => "request_retire",
        mm_dsl::OpLifecycleActionKind::RetireCompleted => "mark_retired",
        mm_dsl::OpLifecycleActionKind::Terminate => "terminate_owner",
    }
}

fn op_lifecycle_rejection_error_from_effects(
    id: &OperationId,
    requested_action: mm_dsl::OpLifecycleActionKind,
    effects: &[mm_dsl::MeerkatMachineEffect],
) -> Result<OpsLifecycleError, OpsLifecycleError> {
    let expected_id = mm_dsl::OperationId::from_domain(id).0;
    let mut rejection = None;
    for effect in effects {
        let mm_dsl::MeerkatMachineEffect::OpLifecycleTransitionRejected {
            operation_id,
            action,
            reason,
            status,
        } = effect
        else {
            continue;
        };
        if rejection.is_some() {
            return Err(OpsLifecycleError::Internal(
                "generated op lifecycle authority emitted multiple rejection results".into(),
            ));
        }
        if operation_id != &expected_id || *action != requested_action {
            return Err(OpsLifecycleError::Internal(format!(
                "generated op lifecycle authority resolved {operation_id}/{action:?} while shell requested {expected_id}/{requested_action:?}"
            )));
        }
        let error = match reason {
            mm_dsl::OpLifecycleRejectReasonKind::OperationNotFound => {
                if status.is_some() {
                    return Err(OpsLifecycleError::Internal(
                        "generated op lifecycle authority emitted not-found with status".into(),
                    ));
                }
                OpsLifecycleError::NotFound(id.clone())
            }
            mm_dsl::OpLifecycleRejectReasonKind::InvalidTransition => {
                let status = status.ok_or_else(|| {
                    OpsLifecycleError::Internal(
                        "generated op lifecycle authority emitted invalid-transition without status"
                            .into(),
                    )
                })?;
                OpsLifecycleError::InvalidTransition {
                    id: id.clone(),
                    status: OperationStatus::from(status),
                    action: op_lifecycle_action_label(requested_action),
                }
            }
            mm_dsl::OpLifecycleRejectReasonKind::PeerNotExpected => {
                if status.is_none() {
                    return Err(OpsLifecycleError::Internal(
                        "generated op lifecycle authority emitted peer-not-expected without status"
                            .into(),
                    ));
                }
                OpsLifecycleError::PeerNotExpected(id.clone())
            }
            mm_dsl::OpLifecycleRejectReasonKind::AlreadyPeerReady => {
                if status.is_none() {
                    return Err(OpsLifecycleError::Internal(
                        "generated op lifecycle authority emitted already-peer-ready without status"
                            .into(),
                    ));
                }
                OpsLifecycleError::AlreadyPeerReady(id.clone())
            }
        };
        rejection = Some(error);
    }
    rejection.ok_or_else(|| {
        OpsLifecycleError::Internal(
            "generated op lifecycle authority emitted no rejection result".into(),
        )
    })
}

fn classify_generated_op_rejection(
    state: &mut ShellState,
    err: mm_dsl::MeerkatMachineTransitionError,
    id: &OperationId,
    action: mm_dsl::OpLifecycleActionKind,
) -> OpsLifecycleError {
    match err {
        mm_dsl::MeerkatMachineTransitionError::GuardRejected { .. } => {
            match state.dsl_apply_with_effects(
                mm_dsl::MeerkatMachineInput::ResolveOpLifecycleTransitionRejection {
                    operation_id: mm_dsl::OperationId::from_domain(id).0,
                    action,
                },
                "ResolveOpLifecycleTransitionRejection",
            ) {
                Ok(effects) => op_lifecycle_rejection_error_from_effects(id, action, &effects)
                    .unwrap_or_else(|err| err),
                Err(err) => err,
            }
        }
        other => OpsLifecycleError::Internal(format!(
            "DSL rejected ops transition ({}): {other:?}",
            op_lifecycle_action_label(action)
        )),
    }
}

fn apply_op_transition(
    state: &mut ShellState,
    by: ChangeBy,
    id: &OperationId,
    input: mm_dsl::MeerkatMachineInput,
    action: mm_dsl::OpLifecycleActionKind,
) -> Result<(), OpsLifecycleError> {
    state.admit_change(by)?;
    state
        .dsl_apply_raw(input)
        .map_err(|err| classify_generated_op_rejection(state, err, id, action))
}

/// Apply the terminal transition `input` under the state's lock and hand
/// its snapshot to the persistence worker.
///
/// With no persistence channel wired the transition stands as applied, and
/// `None` is answered. With one, the snapshot is captured from the state
/// with the transition applied, and the state is put back as it was before:
/// until the store has answered, a reader is told the registry without the
/// transition. The caller lets the state go, waits for that answer, and
/// either makes the transition stand ([`ShellState::restore_authority`] with
/// the staged state) or leaves the registry as it is. A failed capture or
/// hand-over leaves the registry as it was and is the error.
fn stage_terminal_op_transition(
    state: &mut ShellState,
    by: ChangeBy,
    id: &OperationId,
    input: mm_dsl::MeerkatMachineInput,
    action: mm_dsl::OpLifecycleActionKind,
) -> Result<Option<StagedTerminalTransition>, OpsLifecycleError> {
    let previous = state.dsl.0.snapshot();
    apply_op_transition(state, by, id, input, action)?;
    match state.begin_persist(StoredForm::Whole) {
        Ok(None) => Ok(None),
        Ok(Some(pending)) => {
            let applied = state.dsl.0.snapshot();
            state.restore_authority(previous);
            Ok(Some(StagedTerminalTransition { applied, pending }))
        }
        Err(err) => {
            state.restore_authority(previous);
            Err(err)
        }
    }
}

fn op_registration_error_from_effects(
    id: &OperationId,
    effects: &[mm_dsl::MeerkatMachineEffect],
) -> Result<Option<OpsLifecycleError>, OpsLifecycleError> {
    let expected_id = mm_dsl::OperationId::from_domain(id).0;
    let mut admission = None;
    for effect in effects {
        let mm_dsl::MeerkatMachineEffect::OpRegistrationAdmissionResolved {
            operation_id,
            result,
            reject_reason,
            max_concurrent_limit,
            active_op_count,
        } = effect
        else {
            continue;
        };
        if admission.is_some() {
            return Err(OpsLifecycleError::Internal(
                "generated op registration authority emitted multiple admission results".into(),
            ));
        }
        if operation_id != &expected_id {
            return Err(OpsLifecycleError::Internal(format!(
                "generated op registration authority resolved {operation_id} while shell requested {expected_id}"
            )));
        }
        admission = Some(match result {
            mm_dsl::OpRegistrationAdmissionResultKind::Accept => {
                if reject_reason.is_some() {
                    return Err(OpsLifecycleError::Internal(
                        "generated op registration authority accepted with rejection reason".into(),
                    ));
                }
                None
            }
            mm_dsl::OpRegistrationAdmissionResultKind::Reject => {
                let reason = reject_reason.ok_or_else(|| {
                    OpsLifecycleError::Internal(
                        "generated op registration authority rejected without reason".into(),
                    )
                })?;
                let error = match reason {
                    mm_dsl::OpRegistrationRejectReasonKind::AlreadyRegistered => {
                        OpsLifecycleError::AlreadyRegistered(id.clone())
                    }
                    mm_dsl::OpRegistrationRejectReasonKind::MaxConcurrentExceeded => {
                        let limit = max_concurrent_limit.ok_or_else(|| {
                            OpsLifecycleError::Internal(
                                "generated op registration authority rejected capacity without limit"
                                    .into(),
                            )
                        })?;
                        OpsLifecycleError::MaxConcurrentExceeded {
                            limit: limit as usize,
                            active: *active_op_count as usize,
                        }
                    }
                };
                Some(error)
            }
        });
    }
    admission.ok_or_else(|| {
        OpsLifecycleError::Internal(
            "generated op registration authority emitted no admission result".into(),
        )
    })
}

impl OpsLifecycleRegistry for RuntimeOpsLifecycleRegistry {
    fn register_operation(&self, spec: OperationSpec) -> Result<(), OpsLifecycleError> {
        self.register_operation_with_admission_limit(spec, None)
    }

    fn register_operation_with_admission_limit(
        &self,
        mut spec: OperationSpec,
        max_concurrent: Option<usize>,
    ) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.admit_change(ChangeBy::Holder)?;
        let operation_id = spec.id.clone();
        let kind = spec.kind;
        let max_concurrent = max_concurrent
            .or(state.max_concurrent)
            .map(|limit| limit as u64);

        let effects = state.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::RegisterOp {
                operation_id: mm_dsl::OperationId::from_domain(&operation_id).0,
                kind: mm_dsl::OperationKind::from_domain(&kind),
                source: spec
                    .operation_source
                    .as_ref()
                    .map(mm_dsl::OperationSource::from_domain),
                max_concurrent,
            },
            "RegisterOp",
        )?;
        if let Some(error) = op_registration_error_from_effects(&operation_id, &effects)? {
            return Err(error);
        }

        let authority_operation_source = state.operation_source(&operation_id)?;
        ShellState::align_spec_child_session_id_to_source(
            &mut spec,
            authority_operation_source.as_ref(),
        );

        // Insert shell record.
        state.records.insert(operation_id, ShellRecord::new(spec));
        Ok(())
    }

    fn provisioning_succeeded(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;

        apply_op_transition(
            &mut state,
            ChangeBy::Holder,
            id,
            mm_dsl::MeerkatMachineInput::StartOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
            },
            mm_dsl::OpLifecycleActionKind::Start,
        )?;

        // Shell concern: record the started timestamp.
        if let Some(shell) = state.records.get_mut(id) {
            shell.started_at = Some(Instant::now());
        }
        Ok(())
    }

    fn provisioning_failed(
        &self,
        id: &OperationId,
        error: String,
    ) -> Result<(), OpsLifecycleError> {
        let terminal_outcome = OperationTerminalOutcome::Failed { error };
        let outcome_kind = mm_dsl::OperationTerminalOutcomeKind::from(&terminal_outcome);

        self.end_operation(
            id,
            mm_dsl::MeerkatMachineInput::FailOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                outcome: outcome_kind,
                payload: terminal_outcome,
            },
            mm_dsl::OpLifecycleActionKind::Fail,
        )
    }

    fn peer_ready(
        &self,
        id: &OperationId,
        peer: OperationPeerHandle,
    ) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;

        apply_op_transition(
            &mut state,
            ChangeBy::Holder,
            id,
            mm_dsl::MeerkatMachineInput::PeerReadyOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
            },
            mm_dsl::OpLifecycleActionKind::PeerReady,
        )?;

        // Shell concern: store the peer handle.
        if let Some(shell) = state.records.get_mut(id) {
            shell.peer_handle = Some(peer);
        }
        Ok(())
    }

    fn register_watcher(
        &self,
        id: &OperationId,
    ) -> Result<OperationCompletionWatch, OpsLifecycleError> {
        let mut state = self.write_state()?;

        if !state.contains(id) {
            return Err(OpsLifecycleError::NotFound(id.clone()));
        }

        // If already terminal, return an already-resolved watch.
        if let Some(outcome) = state.terminal_outcome(id)? {
            return Ok(resolved_operation_completion_watch(outcome));
        }

        // Shell concern: create the channel and store the sender.
        let shell = state.shell_record_mut(id)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let watch = operation_completion_watch_from_receiver(rx);
        shell.watchers.push(OperationCompletionNotifier::new(tx));
        Ok(watch)
    }

    fn report_progress(
        &self,
        id: &OperationId,
        _update: OperationProgressUpdate,
    ) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;

        apply_op_transition(
            &mut state,
            ChangeBy::Holder,
            id,
            mm_dsl::MeerkatMachineInput::ProgressReportedOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
            },
            mm_dsl::OpLifecycleActionKind::ProgressReported,
        )?;
        Ok(())
    }

    fn complete_operation(
        &self,
        id: &OperationId,
        result: OperationResult,
    ) -> Result<(), OpsLifecycleError> {
        let terminal_outcome = OperationTerminalOutcome::Completed(result);
        let outcome_kind = mm_dsl::OperationTerminalOutcomeKind::from(&terminal_outcome);

        self.end_operation(
            id,
            mm_dsl::MeerkatMachineInput::CompleteOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                outcome: outcome_kind,
                payload: terminal_outcome,
            },
            mm_dsl::OpLifecycleActionKind::Complete,
        )
    }

    fn fail_operation(&self, id: &OperationId, error: String) -> Result<(), OpsLifecycleError> {
        let terminal_outcome = OperationTerminalOutcome::Failed { error };
        let outcome_kind = mm_dsl::OperationTerminalOutcomeKind::from(&terminal_outcome);

        self.end_operation(
            id,
            mm_dsl::MeerkatMachineInput::FailOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                outcome: outcome_kind,
                payload: terminal_outcome,
            },
            mm_dsl::OpLifecycleActionKind::Fail,
        )
    }

    fn abort_provisioning(
        &self,
        id: &OperationId,
        reason: Option<String>,
    ) -> Result<(), OpsLifecycleError> {
        let terminal_outcome = OperationTerminalOutcome::Aborted { reason };
        let outcome_kind = mm_dsl::OperationTerminalOutcomeKind::from(&terminal_outcome);

        self.end_operation(
            id,
            mm_dsl::MeerkatMachineInput::AbortOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                outcome: outcome_kind,
                payload: terminal_outcome,
            },
            mm_dsl::OpLifecycleActionKind::Abort,
        )
    }

    fn rollback_unreturned_operation(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.admit_change(ChangeBy::Holder)?;
        let expected_id = mm_dsl::OperationId::from_domain(id).0;
        let effects = state.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::RollbackUnreturnedOp {
                operation_id: expected_id.clone(),
            },
            "RollbackUnreturnedOp",
        )?;
        let mut acknowledgements = effects.iter().filter(|effect| {
            matches!(
                effect,
                mm_dsl::MeerkatMachineEffect::UnreturnedOpRolledBack { operation_id }
                    if operation_id == &expected_id
            )
        });
        if acknowledgements.next().is_none() || acknowledgements.next().is_some() {
            return Err(OpsLifecycleError::Internal(format!(
                "generated rollback authority did not emit exactly one matching acknowledgement for {id}"
            )));
        }
        state.records.remove(id);
        state.starter_retained_work.remove(id);
        state.completed_order.retain(|queued| queued != id);
        Ok(())
    }

    fn owner_admission(&self) -> Result<OpsOwnerAdmission, OpsLifecycleError> {
        let state = self.read_state()?;
        Ok(if state.owner_retired {
            OpsOwnerAdmission::Retired
        } else if state.persistence_sealed {
            OpsOwnerAdmission::Sealed
        } else {
            OpsOwnerAdmission::Open
        })
    }

    fn operation_left_at_owner_reload(&self, id: &OperationId) -> Result<bool, OpsLifecycleError> {
        let state = self.read_state()?;
        Ok(state
            .dsl
            .0
            .state()
            .op_left_at_owner_reload
            .contains(&mm_dsl::OperationId::from_domain(id).0))
    }

    fn cancel_operation(
        &self,
        id: &OperationId,
        reason: Option<String>,
    ) -> Result<(), OpsLifecycleError> {
        let terminal_outcome = OperationTerminalOutcome::Cancelled { reason };
        let outcome_kind = mm_dsl::OperationTerminalOutcomeKind::from(&terminal_outcome);

        self.end_operation(
            id,
            mm_dsl::MeerkatMachineInput::CancelOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                outcome: outcome_kind,
                payload: terminal_outcome,
            },
            mm_dsl::OpLifecycleActionKind::Cancel,
        )
    }

    fn request_retire(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;

        apply_op_transition(
            &mut state,
            ChangeBy::Holder,
            id,
            mm_dsl::MeerkatMachineInput::RetireRequestedOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
            },
            mm_dsl::OpLifecycleActionKind::RetireRequested,
        )?;
        Ok(())
    }

    fn mark_retired(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
        let terminal_outcome = OperationTerminalOutcome::Retired;
        let outcome_kind = mm_dsl::OperationTerminalOutcomeKind::from(&terminal_outcome);

        self.end_operation(
            id,
            mm_dsl::MeerkatMachineInput::RetireCompletedOp {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                outcome: outcome_kind,
                payload: terminal_outcome,
            },
            mm_dsl::OpLifecycleActionKind::RetireCompleted,
        )
    }

    fn snapshot(
        &self,
        id: &OperationId,
    ) -> Result<Option<OperationLifecycleSnapshot>, OpsLifecycleError> {
        let state = self.read_state()?;
        state.snapshot(id)
    }

    fn list_operations(&self) -> Result<Vec<OperationLifecycleSnapshot>, OpsLifecycleError> {
        let state = self.read_state()?;
        let mut snapshots = Vec::new();
        for id in state.operation_ids()? {
            let snapshot = state.snapshot(&id)?.ok_or_else(|| {
                OpsLifecycleError::Internal(format!(
                    "operation {id} was present in generated lifecycle authority but produced no public snapshot"
                ))
            })?;
            snapshots.push(snapshot);
        }
        snapshots.sort_by(|left, right| left.display_name.cmp(&right.display_name));
        Ok(snapshots)
    }

    fn classify_operation_terminality(
        &self,
        id: &OperationId,
        status: OperationStatus,
    ) -> Result<bool, OpsLifecycleError> {
        ShellState::operation_status_is_terminal(id, status)
    }

    fn classify_operation_public_result(
        &self,
        id: &OperationId,
    ) -> Result<OperationPublicResultClass, OpsLifecycleError> {
        let state = self.read_state()?;
        let status = match state.status(id) {
            Some(status) => status,
            None if state.records.contains_key(id)
                || state.has_generated_operation_record_fact(id) =>
            {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated op lifecycle authority missing status for {id}"
                )));
            }
            None => OperationStatus::Absent,
        };
        ShellState::operation_public_result_class(id, status)
    }

    fn classify_operation_completion_wake(
        &self,
        id: &OperationId,
        kind: OperationKind,
    ) -> Result<OperationCompletionWakeClass, OpsLifecycleError> {
        ShellState::operation_completion_wake_class(id, kind)
    }

    fn declare_operation_starter_job(
        &self,
        id: &OperationId,
        job_id: &str,
    ) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.ensure_owner_active()?;
        state.dsl_apply(
            mm_dsl::MeerkatMachineInput::DeclareOperationStarterJob {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                job_id: job_id.to_string(),
                work: mm_dsl::StarterWorkKind::Unbound,
            },
            "DeclareOperationStarterJob",
        )
    }

    fn declare_operation_starter_job_with_retained_work(
        &self,
        id: &OperationId,
        job_id: &str,
        retained_work: meerkat_core::retained_work::RetainedWorkIdentity,
    ) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.ensure_owner_active()?;
        state.dsl_apply(
            mm_dsl::MeerkatMachineInput::DeclareOperationStarterJob {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                job_id: job_id.to_string(),
                work: mm_dsl::StarterWorkKind::Retained,
            },
            "DeclareOperationStarterJob",
        )?;
        state
            .starter_retained_work
            .insert(id.clone(), retained_work);
        Ok(())
    }

    fn classify_operation_starter_resume(
        &self,
        id: &OperationId,
    ) -> Result<Option<meerkat_core::retained_work::RetainedWorkIdentity>, OpsLifecycleError> {
        self.write_state()?.operation_starter_resume(id)
    }

    fn settle_operation_starter_job(
        &self,
        id: &OperationId,
        end_kind: meerkat_core::ops_lifecycle::StarterJobEndKind,
        applied_by: meerkat_core::ops_lifecycle::StarterJobEndApplier,
    ) -> Result<(), OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.dsl_apply(
            mm_dsl::MeerkatMachineInput::SettleOperationStarterJob {
                operation_id: mm_dsl::OperationId::from_domain(id).0,
                end_kind: mm_dsl::StarterJobEndKind::from(end_kind),
                applied_by: mm_dsl::StarterJobEndApplier::from(applied_by),
            },
            "SettleOperationStarterJob",
        )
    }

    fn classify_operation_starter_continuation(
        &self,
        id: &OperationId,
    ) -> Result<Option<meerkat_core::ops_lifecycle::OperationStarterJob>, OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.operation_starter_continuation(id)
    }

    fn classify_operation_transition_idempotence(
        &self,
        id: &OperationId,
        action: OperationLifecycleAction,
    ) -> Result<bool, OpsLifecycleError> {
        let state = self.read_state()?;
        let status = match state.status(id) {
            Some(status) => status,
            None if state.records.contains_key(id)
                || state.has_generated_operation_record_fact(id) =>
            {
                return Err(OpsLifecycleError::Internal(format!(
                    "generated op lifecycle authority missing status for {id}"
                )));
            }
            None => OperationStatus::Absent,
        };
        ShellState::operation_transition_rejection_is_idempotent(id, action, status)
    }

    fn terminate_owner(&self, reason: String) -> Result<(), OpsLifecycleError> {
        let state = self.write_state()?;
        if state.owner_retired {
            return Ok(());
        }
        self.terminate_owner_in_turn(state, &reason)
            .map(|_state| ())
    }

    fn collect_completed(
        &self,
    ) -> Result<Vec<(OperationId, OperationTerminalOutcome)>, OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.ensure_owner_active()?;

        let ids: Vec<OperationId> = state.completed_order.iter().cloned().collect();
        let mut collected = Vec::with_capacity(ids.len());
        for id in ids {
            let outcome = state.terminal_outcome(&id)?;
            // The machine answers for each ended operation: collected, or
            // held because the resume of its starting run's retained work
            // is still owed for its end. A held operation is left in place
            // with its record and its retained work, and is not returned. A
            // collected operation's retained work goes with its record, as
            // the machine's starter entries do; its feed entry stays.
            if !state.collect_completed_unless_held(&id)? {
                continue;
            }
            state.completed_order.retain(|queued| queued != &id);
            state.records.remove(&id);
            state.starter_retained_work.remove(&id);
            if let Some(outcome) = outcome {
                collected.push((id, outcome));
            }
        }
        Ok(collected)
    }

    fn install_job_end_delivery_ledger(
        &self,
        ledger: Arc<dyn meerkat_core::ops_lifecycle::JobEndDeliveryLedger>,
    ) {
        let mut installed = self
            .job_end_delivery_ledger
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // One ledger per record scope: a rebuilt owner of a scope replaces
        // its earlier ledger, and the ledger of another scope stays.
        match installed
            .iter_mut()
            .find(|held| held.record_scope() == ledger.record_scope())
        {
            Some(held) => *held = ledger,
            None => installed.push(ledger),
        }
    }

    fn job_end_delivery_ledger(
        &self,
    ) -> Option<Arc<dyn meerkat_core::ops_lifecycle::JobEndDeliveryLedger>> {
        let mut installed = self
            .job_end_delivery_ledger
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match installed.len() {
            0 => None,
            1 => installed.pop(),
            _ => Some(Arc::new(JobEndDeliveryLedgers(installed))),
        }
    }

    fn completion_feed(&self) -> Option<Arc<dyn CompletionFeed>> {
        Some(self.completion_feed_handle())
    }

    fn completion_cursor(
        &self,
        consumer: CompletionCursorConsumer,
    ) -> Result<Option<CompletionSeq>, OpsLifecycleError> {
        let state = self.read_state()?;
        Ok(Some(state.completion_cursor(consumer)))
    }

    fn advance_completion_cursor(
        &self,
        consumer: CompletionCursorConsumer,
        cursor: CompletionSeq,
        projection: Option<&meerkat_core::EpochCursorState>,
    ) -> Result<CompletionSeq, OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.ensure_owner_active()?;
        let previous = state.completion_cursor(consumer);
        let input = match consumer {
            CompletionCursorConsumer::AgentApplied => {
                mm_dsl::MeerkatMachineInput::AdvanceAgentCompletionCursor { cursor }
            }
            CompletionCursorConsumer::RuntimeObserved => {
                mm_dsl::MeerkatMachineInput::AdvanceRuntimeObservedCompletionCursor { cursor }
            }
            CompletionCursorConsumer::RuntimeInjected => {
                mm_dsl::MeerkatMachineInput::AdvanceRuntimeInjectedCompletionCursor { cursor }
            }
        };
        let effects = state.dsl_apply_with_effects(input, "AdvanceCompletionCursor")?;
        let advanced = effects
            .iter()
            .find_map(|effect| match (consumer, effect) {
                (
                    CompletionCursorConsumer::AgentApplied,
                    mm_dsl::MeerkatMachineEffect::AgentCompletionCursorAdvanced { cursor },
                ) => Some(*cursor),
                (
                    CompletionCursorConsumer::RuntimeObserved,
                    mm_dsl::MeerkatMachineEffect::RuntimeObservedCompletionCursorAdvanced {
                        cursor,
                    },
                ) => Some(*cursor),
                (
                    CompletionCursorConsumer::RuntimeInjected,
                    mm_dsl::MeerkatMachineEffect::RuntimeInjectedCompletionCursorAdvanced {
                        cursor,
                    },
                ) => Some(*cursor),
                _ => None,
            })
            .ok_or_else(|| {
                OpsLifecycleError::Internal(format!(
                    "generated completion cursor transition emitted no feedback for {consumer:?}"
                ))
            })?;
        if let Some(projection) = projection {
            projection.project_authorized_completion_cursor(consumer, advanced);
        }
        // A completion the runtime injected as a continuation is recorded
        // durably with the snapshot, so a restart does not read it as owed
        // recovery work and wake its owner for it. The injected cursor moves
        // only after the continuation input itself is durable, so a crash
        // before this write re-presents the completion, never loses it. The
        // agent-applied cursor is not written here: it moves at the agent's
        // model-call boundary, before the notice it applied is committed
        // with the round, so a durable advance there could lose the
        // completion to a crash during the model call. Until a later
        // snapshot carries it, such a completion reads as owed at the next
        // start: one extra wake and one repeated notice, never a loss. A
        // failed write leaves the stored cursor behind, which at worst wakes
        // the owner at its next start: it does not fail the advance.
        let written =
            if advanced > previous && consumer == CompletionCursorConsumer::RuntimeInjected {
                state.begin_persist(StoredForm::Whole)
            } else {
                Ok(None)
            };
        // The advance stands whatever the store answers, so the state is let
        // go before the wait for that answer. The turn is kept until it has
        // come: the next writer's snapshot is written after this one.
        let turn = state.into_turn();
        if let Err(error) = written.and_then(|pending| pending.map_or(Ok(()), PendingPersist::wait))
        {
            tracing::warn!(
                ?consumer,
                %error,
                "the advanced completion cursor was not persisted; the next start reads the completion as owed"
            );
        }
        drop(turn);
        Ok(advanced)
    }

    fn classify_completion_told_through(
        &self,
        run_id: &RunId,
    ) -> Result<Option<meerkat_core::ops_lifecycle::CompletionToldThrough>, OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.ensure_owner_active()?;
        let effects = state.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::ClassifyAgentCompletionToldThrough {
                run_id: mm_dsl::RunId::from_domain(run_id),
            },
            "ClassifyAgentCompletionToldThrough",
        )?;
        let mut answer = None;
        for effect in effects {
            match effect {
                mm_dsl::MeerkatMachineEffect::AgentCompletionToldThrough {
                    cursor,
                    first_told_after,
                } if answer.is_none() => {
                    answer = Some(meerkat_core::ops_lifecycle::CompletionToldThrough::new(
                        cursor,
                        first_told_after,
                    ));
                }
                other => {
                    return Err(OpsLifecycleError::Internal(format!(
                        "unexpected generated told-through effect: {other:?}"
                    )));
                }
            }
        }
        answer.map(Some).ok_or_else(|| {
            OpsLifecycleError::Internal(
                "generated told-through classification emitted no answer".into(),
            )
        })
    }

    fn carry_completion_cursor(
        &self,
        run_id: &RunId,
        cursor: CompletionSeq,
    ) -> Result<CompletionSeq, OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.ensure_owner_active()?;
        let effects = state.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::CarryAgentCompletionCursor {
                run_id: mm_dsl::RunId::from_domain(run_id),
                cursor,
            },
            "CarryAgentCompletionCursor",
        )?;
        // Nothing is written: the carry is a fact of this process. A
        // snapshot written while a run carries holds the agent-applied
        // cursor, which completed runs alone have moved, so a restart reads
        // an end a run in flight was told as not taken: it is told again,
        // never lost.
        effects
            .into_iter()
            .find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::AgentCompletionCursorCarried { cursor } => {
                    Some(cursor)
                }
                _ => None,
            })
            .ok_or_else(|| {
                OpsLifecycleError::Internal(
                    "generated completion carry emitted no carried cursor".into(),
                )
            })
    }

    fn commit_carried_completions(
        &self,
        run_id: &RunId,
        projection: Option<&meerkat_core::EpochCursorState>,
    ) -> Result<Option<CompletionSeq>, OpsLifecycleError> {
        let mut state = self.write_state()?;
        state.ensure_owner_active()?;
        let effects = state.dsl_apply_with_effects(
            mm_dsl::MeerkatMachineInput::CommitAgentCarriedCompletions {
                run_id: mm_dsl::RunId::from_domain(run_id),
            },
            "CommitAgentCarriedCompletions",
        )?;
        // The arm that takes this run's carry emits the advanced cursor; the
        // arm for a run that carries nothing emits none.
        let advanced = effects.into_iter().find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::AgentCompletionCursorAdvanced { cursor } => Some(cursor),
            _ => None,
        });
        if let (Some(advanced), Some(projection)) = (advanced, projection) {
            projection.project_authorized_completion_cursor(
                CompletionCursorConsumer::AgentApplied,
                advanced,
            );
        }
        // The take is written with the snapshot. The run that told these
        // ends has committed as completed, so the write can lose nothing: a
        // host that stops before it reads the ends as not taken and tells
        // them again, and a host that stops after it reads them as taken.
        // Without the write the stored cursor would stay behind until a
        // later operation ends, and a registration started from it would
        // tell a settled end a second time. A commit that took nothing
        // writes nothing. A failed write leaves the stored cursor behind,
        // which at worst tells the ends once more at the next start: it does
        // not fail the commit.
        let written = if advanced.is_some() {
            state.begin_persist(StoredForm::Whole)
        } else {
            Ok(None)
        };
        // The take stands whatever the store answers, so the state is let go
        // before the wait for that answer. The turn is kept until it has
        // come: the next writer's snapshot is written after this one.
        let turn = state.into_turn();
        if let Err(error) = written.and_then(|pending| pending.map_or(Ok(()), PendingPersist::wait))
        {
            tracing::warn!(
                %error,
                "the cursor a completed run's commit raised was not persisted; the next start tells the ends it took again"
            );
        }
        drop(turn);
        Ok(advanced)
    }

    fn wait_all(
        &self,
        run_id: &RunId,
        ids: &[OperationId],
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<WaitAllResult, OpsLifecycleError>> + Send + '_>,
    > {
        let wait_request_id = WaitRequestId::new();
        let owned_ids = ids.to_vec();

        let state = match self.write_state() {
            Ok(mut state) => {
                if let Err(error) = state.ensure_owner_active() {
                    return Box::pin(WaitAllFuture {
                        registry: self,
                        wait_request_id,
                        state: WaitAllFutureState::Ready(Some(Err(error))),
                    });
                }
                match state.begin_wait_all_authority(run_id, &wait_request_id, &owned_ids) {
                    Ok(WaitAllAuthorityPlan::AlreadySatisfied(satisfied)) => {
                        let outcomes =
                            state
                                .collect_wait_outcomes(&satisfied.operation_ids)
                                .map(|outcomes| WaitAllResult {
                                    outcomes,
                                    satisfied,
                                });
                        WaitAllFutureState::Ready(Some(outcomes))
                    }
                    Ok(WaitAllAuthorityPlan::ActivateBarrier) => {
                        if state.pending_wait.is_some() {
                            // Roll back the DSL barrier we just activated so the
                            // registry is not stuck in a wait-active state with
                            // no correlation oneshot to resolve. `CancelWaitAll`
                            // is the no-obligation clearer (members need not be
                            // terminal).
                            let rollback = state.dsl_apply(
                                mm_dsl::MeerkatMachineInput::CancelWaitAll,
                                "CancelWaitAll(rollback)",
                            );
                            return Box::pin(WaitAllFuture {
                                registry: self,
                                wait_request_id,
                                state: WaitAllFutureState::Ready(Some(Err(match rollback {
                                    Ok(()) => OpsLifecycleError::Internal(
                                        "wait_all started while a pending wait sender already existed"
                                            .into(),
                                    ),
                                    Err(err) => err,
                                }))),
                            });
                        }
                        state.wait_request_id = Some(wait_request_id.clone());
                        let (sender, receiver) = tokio::sync::oneshot::channel();
                        state.pending_wait = Some(PendingWaitState {
                            wait_request_id: wait_request_id.clone(),
                            sender,
                        });
                        WaitAllFutureState::Waiting(receiver)
                    }
                    Err(err) => WaitAllFutureState::Ready(Some(Err(err))),
                }
            }
            Err(err) => WaitAllFutureState::Ready(Some(Err(err))),
        };

        Box::pin(WaitAllFuture {
            registry: self,
            wait_request_id,
            state,
        })
    }
}

/// What a quiescence read takes from an operations registry in one hold of
/// its lock (`try_open_and_standing_member_operations`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenAndStandingMemberOperations {
    /// Operations in `Provisioning`, `Running` or `Retiring`, except a
    /// `MobMemberChild` in `Running`.
    pub(crate) open: usize,
    /// Of `open`: the operations of kind `MobMemberChild` in `Provisioning`
    /// or `Retiring`, a member being seated or retired under this
    /// registry's session.
    pub(crate) members_in_transit: usize,
    /// Every `MobMemberChild` in `Running`, in operation id order.
    pub(crate) standing_members: Vec<crate::session_quiescence::StandingMemberOperation>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::comms::{PeerId, TrustedPeerDescriptor};
    use meerkat_core::lifecycle::RunId;
    use meerkat_core::ops_lifecycle::{OperationKind, OpsLifecycleRegistry};
    use meerkat_core::types::SessionId;
    use std::sync::atomic::Ordering;
    use uuid::Uuid;

    fn test_run_id() -> RunId {
        RunId(Uuid::from_u128(1))
    }

    fn background_spec(name: &str) -> OperationSpec {
        OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: SessionId::new(),
            display_name: name.into(),
            source_label: "test".into(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        }
    }

    fn starter_job(job_id: &str) -> Option<meerkat_core::ops_lifecycle::OperationStarterJob> {
        Some(meerkat_core::ops_lifecycle::OperationStarterJob {
            job_id: job_id.into(),
        })
    }

    /// Registers a running background tool operation and declares `job_id`
    /// as its starter job, as the session tool's own fresh start does.
    fn started_by_the_agent(registry: &RuntimeOpsLifecycleRegistry, job_id: &str) -> OperationId {
        let spec = background_spec(job_id);
        let id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        registry.declare_operation_starter_job(&id, job_id).unwrap();
        id
    }

    use meerkat_core::ops_lifecycle::{
        StarterJobEndApplier as Applier, StarterJobEndKind as EndKind,
    };

    /// The registry's answer whether a starter job is still owed its turn.
    fn outstanding(registry: &RuntimeOpsLifecycleRegistry) -> bool {
        registry
            .starter_job_outstanding()
            .expect("the registry answers whether a starter job is outstanding")
    }

    fn done(id: &OperationId) -> OperationResult {
        OperationResult {
            id: id.clone(),
            content: "done".into(),
            is_error: false,
            duration_ms: 1,
            tokens_used: 0,
        }
    }

    /// The registry's answer whether an end is still untold.
    fn notice_owed(registry: &RuntimeOpsLifecycleRegistry) -> bool {
        registry
            .completion_notice_owed()
            .expect("the registry answers whether an end is untold")
    }

    /// Registers a running background operation that nothing declares.
    fn running(registry: &RuntimeOpsLifecycleRegistry, name: &str) -> OperationId {
        let spec = background_spec(name);
        let id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        id
    }

    /// An end is untold from the moment a background operation ends until
    /// the agent's boundary has applied its completion. The runtime's own
    /// cursors (its wake observed and injected the completion) tell the
    /// agent nothing.
    #[test]
    fn an_end_is_untold_until_the_agents_boundary_applies_it() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        assert!(!notice_owed(&registry), "an empty registry owes nothing");

        let id = running(&registry, "ends-untold");
        assert!(!notice_owed(&registry), "a running operation is no end");

        registry.complete_operation(&id, done(&id)).unwrap();
        assert!(notice_owed(&registry), "the end is untold");
        let seq = registry.completion_feed_handle().list_since(0).entries[0].seq;

        for consumer in [
            CompletionCursorConsumer::RuntimeObserved,
            CompletionCursorConsumer::RuntimeInjected,
        ] {
            registry
                .advance_completion_cursor(consumer, seq, None)
                .unwrap();
            assert!(
                notice_owed(&registry),
                "{consumer:?} moved: the agent was still told nothing"
            );
        }

        registry
            .advance_completion_cursor(CompletionCursorConsumer::AgentApplied, seq, None)
            .unwrap();
        assert!(
            !notice_owed(&registry),
            "the agent's boundary applied the end: it is told"
        );
    }

    /// An operation the teardown itself terminates is not an untold end: a
    /// registration that ends with only live operations owes nothing. An
    /// end from before the teardown stays owed across it, and the retired
    /// registry still answers.
    #[test]
    fn an_operation_the_teardown_terminates_is_not_an_untold_end() {
        let only_live = RuntimeOpsLifecycleRegistry::new();
        let live = running(&only_live, "still-live");
        only_live
            .retire_owner_for_unregister("the registration ends".into())
            .unwrap();
        assert_eq!(
            only_live.snapshot(&live).unwrap().unwrap().status,
            OperationStatus::Terminated
        );
        assert!(
            !notice_owed(&only_live),
            "the teardown's own end was counted as untold"
        );

        let with_an_end = RuntimeOpsLifecycleRegistry::new();
        let ended = running(&with_an_end, "ended-before");
        with_an_end
            .complete_operation(&ended, done(&ended))
            .unwrap();
        running(&with_an_end, "still-live");
        with_an_end
            .retire_owner_for_unregister("the registration ends".into())
            .unwrap();
        assert!(
            notice_owed(&with_an_end),
            "the end from before the teardown is no longer owed after it"
        );
    }

    /// The answer survives a recovery: it is raised again from the records
    /// the snapshot restores, for an untold end and not for an operation a
    /// teardown terminated, and an end the agent's boundary had applied
    /// comes back told.
    #[test]
    fn a_recovered_registry_answers_untold_as_the_one_that_wrote_the_snapshot() {
        let recovered = |registry: &RuntimeOpsLifecycleRegistry| {
            let cursor_state = meerkat_core::EpochCursorState::new();
            let snapshot = registry
                .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
                .unwrap();
            RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap()
        };

        let untold = RuntimeOpsLifecycleRegistry::new();
        let ended = running(&untold, "ended-untold");
        untold.complete_operation(&ended, done(&ended)).unwrap();
        running(&untold, "still-live");
        untold
            .retire_owner_for_unregister("the registration ends".into())
            .unwrap();
        assert!(notice_owed(&recovered(&untold)), "the untold end was lost");

        let only_live = RuntimeOpsLifecycleRegistry::new();
        running(&only_live, "still-live");
        only_live
            .retire_owner_for_unregister("the registration ends".into())
            .unwrap();
        assert!(
            !notice_owed(&recovered(&only_live)),
            "a recovered teardown end was counted as untold"
        );

        let told = RuntimeOpsLifecycleRegistry::new();
        let ended = running(&told, "ended-told");
        told.complete_operation(&ended, done(&ended)).unwrap();
        let seq = told.completion_feed_handle().list_since(0).entries[0].seq;
        told.advance_completion_cursor(CompletionCursorConsumer::AgentApplied, seq, None)
            .unwrap();
        assert!(
            !notice_owed(&recovered(&told)),
            "an end the agent's boundary applied came back untold"
        );
    }

    /// Registers a running background operation whose typed source is a
    /// detached job, as the shell's job manager states it for a job of the
    /// durable job store.
    fn running_with_a_record(registry: &RuntimeOpsLifecycleRegistry, job_id: &str) -> OperationId {
        let spec = OperationSpec {
            operation_source: Some(OperationSource::detached_job("realm-a", job_id)),
            ..background_spec(job_id)
        };
        let id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        id
    }

    /// Registers a running wait on a detached job: the same typed source,
    /// another kind.
    fn waiting_on_a_job(registry: &RuntimeOpsLifecycleRegistry, job_id: &str) -> OperationId {
        let spec = OperationSpec {
            kind: OperationKind::DetachedJobWait,
            operation_source: Some(OperationSource::detached_job("realm-a", job_id)),
            ..background_spec(job_id)
        };
        let id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        id
    }

    /// An end a durable job record tells is not an untold end of the
    /// registry: a background tool operation whose typed source is a
    /// detached job ends, by any of its ends, and nothing is owed. A wait on
    /// the same job carries the same source and has no record of its own
    /// end: that end is owed. The answer is the same after a recovery.
    #[test]
    fn an_end_a_durable_job_record_tells_is_not_an_untold_end() {
        let recovered = |registry: &RuntimeOpsLifecycleRegistry| {
            let cursor_state = meerkat_core::EpochCursorState::new();
            let snapshot = registry
                .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
                .unwrap();
            RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap()
        };

        let registry = RuntimeOpsLifecycleRegistry::new();
        let completed = running_with_a_record(&registry, "job-completed");
        registry
            .complete_operation(&completed, done(&completed))
            .unwrap();
        let failed = running_with_a_record(&registry, "job-failed");
        registry.fail_operation(&failed, "boom".into()).unwrap();
        let cancelled = running_with_a_record(&registry, "job-cancelled");
        registry
            .cancel_operation(&cancelled, Some("stopped".into()))
            .unwrap();
        assert!(
            !notice_owed(&registry),
            "an end its job's record tells was counted as untold"
        );
        assert!(
            !notice_owed(&recovered(&registry)),
            "a recovered end its job's record tells was counted as untold"
        );

        let wait = waiting_on_a_job(&registry, "job-completed");
        registry.complete_operation(&wait, done(&wait)).unwrap();
        assert!(
            notice_owed(&registry),
            "a wait's end has no record of its own and was not counted"
        );
        assert!(
            notice_owed(&recovered(&registry)),
            "the wait's untold end was lost in a recovery"
        );
    }

    /// The snapshot a registration keeps for an untold end is written once
    /// more at the registry's retirement, without the operations whose end
    /// a durable job record tells: a wait's untold end beside a shell job
    /// that runs on leaves a kept snapshot that holds the wait's end only,
    /// so the next registration is told that end and never that the job was
    /// terminated. A registry that owes nothing writes its whole form, as
    /// before.
    #[test]
    fn the_kept_snapshot_holds_no_operation_its_job_record_tells() {
        let wired = || {
            let registry = RuntimeOpsLifecycleRegistry::new();
            let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
            registry.set_persistence_channel(
                tx,
                meerkat_core::RuntimeEpochId::new(),
                Arc::new(meerkat_core::EpochCursorState::new()),
            );
            let persisted = Arc::new(std::sync::Mutex::new(Vec::<PersistedOpsSnapshot>::new()));
            let recorded = Arc::clone(&persisted);
            // Answers every persistence request; it ends when the registry's
            // sender is dropped.
            std::thread::spawn(move || {
                while let Some(request) = rx.blocking_recv() {
                    recorded
                        .lock()
                        .expect("recorded snapshots")
                        .push(request.snapshot().clone());
                    request.complete(Ok(()));
                }
            });
            (registry, persisted)
        };
        let last = |persisted: &Arc<std::sync::Mutex<Vec<PersistedOpsSnapshot>>>| {
            persisted
                .lock()
                .expect("recorded snapshots")
                .last()
                .cloned()
                .expect("a snapshot was written")
        };

        // A wait ends untold beside a shell job that runs on and a shell job
        // that ended.
        let (registry, persisted) = wired();
        let wait = waiting_on_a_job(&registry, "job-awaited");
        registry.complete_operation(&wait, done(&wait)).unwrap();
        let ended_job = running_with_a_record(&registry, "job-ended");
        registry
            .complete_operation(&ended_job, done(&ended_job))
            .unwrap();
        let running_job = running_with_a_record(&registry, "job-running-on");
        registry
            .retire_owner_for_unregister("the registration ends".into())
            .unwrap();
        assert_eq!(
            registry.snapshot(&running_job).unwrap().unwrap().status,
            OperationStatus::Terminated,
            "the teardown ends the live operation in the retired registry"
        );

        let kept = last(&persisted);
        let stored: HashSet<OperationId> =
            kept.authority_state.operations.keys().cloned().collect();
        assert_eq!(
            stored,
            HashSet::from([wait.clone()]),
            "the kept snapshot holds an operation its job's record tells"
        );
        let stored_feed: Vec<OperationId> = kept
            .completion_entries
            .iter()
            .map(|entry| entry.operation_id.clone())
            .collect();
        assert_eq!(
            stored_feed,
            vec![wait.clone()],
            "the kept snapshot's feed holds an end its job's record tells"
        );
        assert_eq!(
            kept.authority_state
                .completion_feed_entries
                .keys()
                .cloned()
                .collect::<HashSet<_>>(),
            HashSet::from([wait.clone()]),
        );

        // The next registration recovers the wait's end, untold, and no
        // state of either shell job.
        let next = RuntimeOpsLifecycleRegistry::from_recovered(kept).unwrap();
        assert!(notice_owed(&next), "the wait's untold end was lost");
        let told: Vec<(OperationId, OperationTerminalOutcome)> = next
            .completion_feed_handle()
            .list_since(0)
            .entries
            .into_iter()
            .map(|entry| (entry.operation_id, entry.terminal_outcome))
            .collect();
        assert_eq!(told.len(), 1, "the recovered feed holds more than the wait");
        assert_eq!(told[0].0, wait);
        assert!(
            matches!(told[0].1, OperationTerminalOutcome::Completed(_)),
            "the wait's end came back as another end: {:?}",
            told[0].1
        );
        for job in [&ended_job, &running_job] {
            assert!(
                next.snapshot(job).unwrap().is_none(),
                "the next registration holds state of a shell job's operation"
            );
        }

        // Only shell jobs: nothing is owed, and the retirement writes the
        // whole form, the teardown's own end in it.
        let (only_jobs, persisted) = wired();
        let running_job = running_with_a_record(&only_jobs, "job-running-on");
        only_jobs
            .retire_owner_for_unregister("the registration ends".into())
            .unwrap();
        assert!(!notice_owed(&only_jobs));
        assert!(
            last(&persisted)
                .authority_state
                .operations
                .contains_key(&running_job),
            "a registry that owes nothing wrote the kept form"
        );
    }

    /// The whole form of a stored snapshot, as a registry that owes nothing
    /// leaves it at its retirement, holds the end the teardown gave a shell
    /// job's operation while the job ran on. Whatever verdict keeps that
    /// snapshot, its recovery restores nothing of an ended operation its
    /// job's record tells: no record and no feed row, for the end of the
    /// teardown and for an end of the job alike. A background operation
    /// with no such source that ended beside them comes back with its feed
    /// row, and so does a wait on a job.
    #[test]
    fn a_recovery_restores_nothing_of_an_ended_operation_its_job_record_tells() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let plain = running(&registry, "plain-ended");
        registry.complete_operation(&plain, done(&plain)).unwrap();
        let wait = waiting_on_a_job(&registry, "job-awaited");
        registry.complete_operation(&wait, done(&wait)).unwrap();
        let ended_job = running_with_a_record(&registry, "job-ended");
        registry
            .complete_operation(&ended_job, done(&ended_job))
            .unwrap();
        let running_job = running_with_a_record(&registry, "job-running-on");
        registry
            .retire_owner_for_unregister("the registration ends".into())
            .unwrap();
        assert_eq!(
            registry.snapshot(&running_job).unwrap().unwrap().status,
            OperationStatus::Terminated,
            "staging: the teardown ends the live operation in the retired registry"
        );

        // The whole form, with the teardown's end of the running job in it.
        let cursor_state = meerkat_core::EpochCursorState::new();
        let whole = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        for job in [&ended_job, &running_job] {
            assert!(
                whole.authority_state.operations.contains_key(job),
                "staging: the whole form holds the shell job's operation"
            );
        }

        let next = RuntimeOpsLifecycleRegistry::from_recovered(whole).unwrap();
        for job in [&ended_job, &running_job] {
            assert!(
                next.snapshot(job).unwrap().is_none(),
                "the recovery restored the record of an operation its job's record tells"
            );
        }
        let told: HashSet<OperationId> = next
            .completion_feed_handle()
            .list_since(0)
            .entries
            .into_iter()
            .map(|entry| entry.operation_id)
            .collect();
        assert_eq!(
            told,
            HashSet::from([plain.clone(), wait.clone()]),
            "the recovered feed holds another set of ends than the two with no job record"
        );
        for kept in [&plain, &wait] {
            assert!(
                next.snapshot(kept).unwrap().is_some(),
                "the recovery dropped an ended operation that has no job record"
            );
        }

        // A stored whole form that holds only the teardown's end of a shell
        // job's operation holds no work for a recovery.
        let only_job = RuntimeOpsLifecycleRegistry::new();
        running_with_a_record(&only_job, "job-running-on");
        only_job
            .retire_owner_for_unregister("the registration ends".into())
            .unwrap();
        let stored = only_job
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        assert!(
            !stored.holds_recovery_work(),
            "the teardown's end of a shell job's operation was counted as recovery work"
        );
    }

    /// The operations whose typed source the generated machine holds.
    fn operations_with_a_source(registry: &RuntimeOpsLifecycleRegistry) -> HashSet<OperationId> {
        let state = registry.read_state().unwrap();
        let mut ids = BTreeSet::new();
        ShellState::collect_operation_id_keys(
            &mut ids,
            "op_sources",
            state.dsl.0.state().op_sources.keys(),
        )
        .unwrap();
        ids.into_iter().collect()
    }

    /// A registry that keeps one ended operation, with its persistence
    /// wired to a recorder of the snapshots it stores.
    fn keeping_one_ended_operation() -> (
        RuntimeOpsLifecycleRegistry,
        Arc<std::sync::Mutex<Vec<PersistedOpsSnapshot>>>,
    ) {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 1,
            max_concurrent: None,
        });
        let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let persisted = Arc::new(std::sync::Mutex::new(Vec::<PersistedOpsSnapshot>::new()));
        let recorded = Arc::clone(&persisted);
        // Answers every persistence request; it ends when the registry's
        // sender is dropped.
        std::thread::spawn(move || {
            while let Some(request) = rx.blocking_recv() {
                recorded
                    .lock()
                    .expect("recorded snapshots")
                    .push(request.snapshot().clone());
                request.complete(Ok(()));
            }
        });
        (registry, persisted)
    }

    /// The bounded retention drops an ended operation whole: the generated
    /// machine keeps no fact of it, its typed source included. The registry
    /// then answers the dropped operation as one it does not hold and lists
    /// the operations it does hold, and a later registration under the same
    /// id has the source its own spec states. Two shell jobs end in a
    /// registry that keeps one ended operation, so the first is dropped.
    #[test]
    fn an_operation_the_retention_drops_leaves_no_fact_behind() {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 1,
            max_concurrent: None,
        });
        let dropped = running_with_a_record(&registry, "job-first");
        registry
            .complete_operation(&dropped, done(&dropped))
            .unwrap();
        let kept = running_with_a_record(&registry, "job-second");
        registry.complete_operation(&kept, done(&kept)).unwrap();

        let mut faults = Vec::new();
        let sourced = operations_with_a_source(&registry);
        if sourced != HashSet::from([kept.clone()]) {
            faults.push(format!(
                "the machine holds a typed source for {} operations, the dropped one among them: {}",
                sourced.len(),
                sourced.contains(&dropped)
            ));
        }
        match registry.snapshot(&dropped) {
            Ok(None) => {}
            other => faults.push(format!(
                "the dropped operation is not answered as one the registry does not hold: {:?}",
                other.map(|operation| operation.map(|operation| operation.status))
            )),
        }
        match registry.list_operations() {
            Ok(listed) if listed.len() == 1 && listed[0].id == kept => {}
            other => faults.push(format!(
                "the registry does not list the one operation it holds: {:?}",
                other.map(|listed| listed.len())
            )),
        }

        // A later registration under the dropped id that states no source.
        registry
            .register_operation(OperationSpec {
                id: dropped.clone(),
                ..background_spec("job-first-again")
            })
            .unwrap();
        match registry.snapshot(&dropped) {
            Ok(Some(registered)) if registered.operation_source.is_none() => {}
            other => faults.push(format!(
                "a registration that states no source has one: {:?}",
                other.map(|operation| operation.map(|operation| operation.operation_source))
            )),
        }
        assert!(faults.is_empty(), "{faults:#?}");
    }

    /// A registry that dropped an ended operation goes on as before: with
    /// its persistence wired, the next operation ends and is stored, and the
    /// registry retires, ending what still runs.
    #[test]
    fn a_registry_that_dropped_an_operation_still_ends_operations_and_retires() {
        let (registry, persisted) = keeping_one_ended_operation();
        let dropped = running_with_a_record(&registry, "job-first");
        registry
            .complete_operation(&dropped, done(&dropped))
            .unwrap();
        let second = running_with_a_record(&registry, "job-second");
        registry.complete_operation(&second, done(&second)).unwrap();
        assert!(
            !registry
                .read_state()
                .unwrap()
                .records
                .contains_key(&dropped),
            "staging: the retention dropped the first operation"
        );
        let third = running_with_a_record(&registry, "job-third");
        let still_running = running(&registry, "still-running");

        let mut faults = Vec::new();
        match registry.complete_operation(&third, done(&third)) {
            Ok(()) => {
                let stored = persisted
                    .lock()
                    .expect("recorded snapshots")
                    .last()
                    .cloned()
                    .expect("a snapshot was written");
                if !stored.authority_state.operations.contains_key(&third)
                    || stored.authority_state.operations.contains_key(&dropped)
                {
                    faults.push(
                        "the stored snapshot does not hold the ended operation without the dropped one"
                            .to_string(),
                    );
                }
            }
            Err(error) => faults.push(format!(
                "an operation could not end after the retention dropped another: {error}"
            )),
        }
        match registry.retire_owner_for_unregister("the registration ends".into()) {
            Ok(()) => {
                let ended = registry
                    .snapshot(&still_running)
                    .map(|operation| operation.map(|operation| operation.status));
                if !matches!(ended, Ok(Some(OperationStatus::Terminated))) {
                    faults.push(format!(
                        "the retirement did not end the running operation: {ended:?}"
                    ));
                }
            }
            Err(error) => faults.push(format!(
                "the registry could not retire after the retention dropped an operation: {error}"
            )),
        }
        assert!(faults.is_empty(), "{faults:#?}");
    }

    /// A drain of the ended operations takes an operation's typed source
    /// with its record, as the retention does: the registry answers a
    /// drained operation as one it does not hold and lists what it holds.
    #[test]
    fn an_operation_a_drain_collects_leaves_no_source_behind() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let drained = running_with_a_record(&registry, "job-drained");
        registry
            .complete_operation(&drained, done(&drained))
            .unwrap();
        let running_on = running_with_a_record(&registry, "job-running-on");
        let collected = registry.collect_completed().unwrap();
        assert_eq!(
            collected.len(),
            1,
            "staging: the drain collects the ended one"
        );

        let mut faults = Vec::new();
        let sourced = operations_with_a_source(&registry);
        if sourced != HashSet::from([running_on.clone()]) {
            faults.push(format!(
                "the machine holds a typed source for {} operations, the drained one among them: {}",
                sourced.len(),
                sourced.contains(&drained)
            ));
        }
        match registry.snapshot(&drained) {
            Ok(None) => {}
            other => faults.push(format!(
                "the drained operation is not answered as one the registry does not hold: {:?}",
                other.map(|operation| operation.map(|operation| operation.status))
            )),
        }
        match registry.list_operations() {
            Ok(listed) if listed.len() == 1 && listed[0].id == running_on => {}
            other => faults.push(format!(
                "the registry does not list the one operation it holds: {:?}",
                other.map(|listed| listed.len())
            )),
        }
        assert!(faults.is_empty(), "{faults:#?}");
    }

    #[test]
    fn an_end_its_live_attempt_observed_continues_the_starter_of_a_declared_operation() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let classify = |id: &OperationId| {
            registry
                .classify_operation_starter_continuation(id)
                .unwrap()
        };

        // Still running: no end, nothing to continue.
        let running = started_by_the_agent(&registry, "job-running");
        assert_eq!(classify(&running), None);

        let completed = started_by_the_agent(&registry, "job-completed");
        registry
            .complete_operation(&completed, done(&completed))
            .unwrap();
        assert_eq!(classify(&completed), starter_job("job-completed"));

        let failed = started_by_the_agent(&registry, "job-failed");
        registry.fail_operation(&failed, "boom".into()).unwrap();
        assert_eq!(classify(&failed), starter_job("job-failed"));

        let cancelled = started_by_the_agent(&registry, "job-cancelled");
        registry
            .cancel_operation(&cancelled, Some("cancelled by caller".into()))
            .unwrap();
        assert_eq!(classify(&cancelled), starter_job("job-cancelled"));

        // The same end without the declaration (the host's start, a monitor,
        // a recovery registration): nothing.
        let undeclared_spec = background_spec("job-undeclared");
        let undeclared = undeclared_spec.id.clone();
        registry.register_operation(undeclared_spec).unwrap();
        registry.provisioning_succeeded(&undeclared).unwrap();
        registry.fail_operation(&undeclared, "boom".into()).unwrap();
        assert_eq!(classify(&undeclared), None);

        // An operation the registry never held: nothing.
        assert_eq!(classify(&OperationId::new()), None);

        // An end the registry made itself: the owner is terminated while the
        // declared operation still runs.
        registry.terminate_owner("owner stopped".into()).unwrap();
        assert_eq!(
            registry.snapshot(&running).unwrap().map(|op| op.status),
            Some(OperationStatus::Terminated)
        );
        assert_eq!(classify(&running), None);
    }

    /// The fact is declared only for a registered background tool operation
    /// that has not ended.
    #[test]
    fn the_starter_fact_is_refused_for_another_kind_an_ended_or_an_unknown_operation() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let wait_spec = OperationSpec {
            kind: OperationKind::DetachedJobWait,
            operation_source: Some(OperationSource::detached_job("realm-a", "job-awaited")),
            ..background_spec("job-awaited")
        };
        let wait = wait_spec.id.clone();
        registry.register_operation(wait_spec).unwrap();
        registry.provisioning_succeeded(&wait).unwrap();
        assert!(
            registry
                .declare_operation_starter_job(&wait, "job-awaited")
                .is_err(),
            "an await binding is not a background tool operation"
        );

        let ended_spec = background_spec("job-ended");
        let ended = ended_spec.id.clone();
        registry.register_operation(ended_spec).unwrap();
        registry.provisioning_succeeded(&ended).unwrap();
        registry.fail_operation(&ended, "boom".into()).unwrap();
        assert!(
            registry
                .declare_operation_starter_job(&ended, "job-ended")
                .is_err(),
            "an ended operation takes no starter fact"
        );
        assert_eq!(
            registry
                .classify_operation_starter_continuation(&ended)
                .unwrap(),
            None
        );

        assert!(
            registry
                .declare_operation_starter_job(&OperationId::new(), "job-unknown")
                .is_err()
        );
        let unnamed = started_by_the_agent(&registry, "job-named");
        assert!(
            registry
                .declare_operation_starter_job(&unnamed, "")
                .is_err(),
            "the fact names a job"
        );
    }

    /// Who applied the end: the producer withdraws the fact before it applies
    /// an end its live attempt did not observe, and that end continues
    /// nothing. A withdrawal after the end changes nothing.
    #[test]
    fn a_withdrawn_starter_fact_continues_nothing_and_a_late_withdrawal_changes_nothing() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let classify = |id: &OperationId| {
            registry
                .classify_operation_starter_continuation(id)
                .unwrap()
        };

        // A recovery pass finds the worker lost: it withdraws, then fails
        // the operation the registry still holds from the agent's start.
        let lost = started_by_the_agent(&registry, "job-lost");
        registry
            .settle_operation_starter_job(&lost, EndKind::WorkerLost, Applier::RecoveryPass)
            .unwrap();
        registry
            .fail_operation(&lost, "non-resumable shell worker was lost".into())
            .unwrap();
        assert_eq!(
            registry.snapshot(&lost).unwrap().map(|op| op.status),
            Some(OperationStatus::Failed)
        );
        assert_eq!(classify(&lost), None, "a lost worker continues nothing");

        // The live attempt's own end, then a late withdrawal (a second cancel
        // call, a pass that runs after the end): the answer stands.
        let observed = started_by_the_agent(&registry, "job-observed");
        registry
            .cancel_operation(&observed, Some("cancelled by caller".into()))
            .unwrap();
        registry
            .settle_operation_starter_job(&observed, EndKind::Cancelled, Applier::CancelEntry)
            .unwrap();
        assert_eq!(classify(&observed), starter_job("job-observed"));

        // Settling what was never declared, or never registered, is not an
        // error.
        registry
            .settle_operation_starter_job(
                &OperationId::new(),
                EndKind::WorkerLost,
                Applier::RecoveryPass,
            )
            .unwrap();
    }

    /// Which end keeps the starter fact, read on the registry's machine for
    /// every kind of end and every applier: a completed or failed end applied
    /// by the attempt or by a recovery pass, and a cancellation applied by
    /// the attempt. Every other pair withdraws the fact of a running job.
    #[test]
    fn only_an_end_the_jobs_own_attempt_observed_keeps_the_starter_fact() {
        let kinds = [
            EndKind::Completed,
            EndKind::Failed,
            EndKind::Cancelled,
            EndKind::WorkerLost,
            EndKind::NeedsAttention,
        ];
        let appliers = [
            Applier::LiveAttempt,
            Applier::RecoveryPass,
            Applier::CancelEntry,
            Applier::StartCall,
        ];
        let mut kept = Vec::new();
        for kind in kinds {
            for applier in appliers {
                let registry = RuntimeOpsLifecycleRegistry::new();
                let id = started_by_the_agent(&registry, "job-settled");
                registry
                    .settle_operation_starter_job(&id, kind, applier)
                    .unwrap_or_else(|error| {
                        panic!("{kind:?} applied by {applier:?} was refused: {error}")
                    });
                if outstanding(&registry) {
                    kept.push((kind, applier));
                }
            }
        }
        assert_eq!(
            kept,
            vec![
                (EndKind::Completed, Applier::LiveAttempt),
                (EndKind::Completed, Applier::RecoveryPass),
                (EndKind::Failed, Applier::LiveAttempt),
                (EndKind::Failed, Applier::RecoveryPass),
                (EndKind::Cancelled, Applier::LiveAttempt),
            ]
        );
    }

    /// A starter job is owed its turn from its declaration until its end is
    /// taken by the wake or by the agent's own boundary; a withdrawn fact and
    /// an end the registry made itself owe nothing.
    #[test]
    fn a_starter_job_is_outstanding_until_its_end_is_taken() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        assert!(!outstanding(&registry));

        // The host's job owes nothing.
        let hosts_spec = background_spec("job-of-the-host");
        let hosts = hosts_spec.id.clone();
        registry.register_operation(hosts_spec).unwrap();
        registry.provisioning_succeeded(&hosts).unwrap();
        assert!(!outstanding(&registry));

        // The agent's own running job does.
        let own = started_by_the_agent(&registry, "job-own");
        assert!(outstanding(&registry));

        // Still owed after it ended, until the wake takes the completion.
        registry.complete_operation(&own, done(&own)).unwrap();
        assert!(outstanding(&registry));
        let cursor_state = meerkat_core::EpochCursorState::new();
        let watermark = registry.completion_feed_handle().watermark();
        registry
            .advance_completion_cursor(
                CompletionCursorConsumer::RuntimeInjected,
                watermark,
                Some(&cursor_state),
            )
            .unwrap();
        assert!(
            !outstanding(&registry),
            "the wake took the end: nothing is owed"
        );

        // A job whose fact was withdrawn owes nothing, running or ended.
        let lost = started_by_the_agent(&registry, "job-lost");
        registry
            .settle_operation_starter_job(&lost, EndKind::WorkerLost, Applier::RecoveryPass)
            .unwrap();
        assert!(!outstanding(&registry));

        // A declared job the registry ends itself owes nothing either.
        let running = started_by_the_agent(&registry, "job-terminated");
        assert!(outstanding(&registry));
        registry.terminate_owner("owner stopped".into()).unwrap();
        assert_eq!(
            registry.snapshot(&running).unwrap().map(|op| op.status),
            Some(OperationStatus::Terminated)
        );
        assert!(!outstanding(&registry));
    }

    fn retained_work(run: &str) -> meerkat_core::retained_work::RetainedWorkIdentity {
        meerkat_core::retained_work::RetainedWorkIdentity::new(
            format!("rt:session:{run}"),
            RunId::new(),
            Vec::new(),
            BTreeMap::new(),
            None,
        )
    }

    /// A background job the agent started in a run that holds retained work.
    fn started_with_retained_work(
        registry: &RuntimeOpsLifecycleRegistry,
        job_id: &str,
    ) -> (
        OperationId,
        meerkat_core::retained_work::RetainedWorkIdentity,
    ) {
        let spec = background_spec(job_id);
        let id = spec.id.clone();
        let work = retained_work(job_id);
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        registry
            .declare_operation_starter_job_with_retained_work(&id, job_id, work.clone())
            .unwrap();
        (id, work)
    }

    /// The turn an ended starter job is owed may be asked as a resume of the
    /// starting run's retained work only on the registration that holds the
    /// fact with that work, for an end the job's own attempt observed, and
    /// until a turn of the agent has taken the end. The lookup the delivery
    /// owner confirms a committed row with answers the same.
    #[test]
    fn a_retained_starters_resume_is_admissible_only_for_an_observed_end_no_turn_has_taken() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let resume = |id: &OperationId| registry.classify_operation_starter_resume(id).unwrap();
        let by_job = |job_id: &str| registry.starter_job_end_for_resume(job_id).unwrap();

        // Still running: nothing to resume yet.
        let (own, work) = started_with_retained_work(&registry, "job-retained");
        assert_eq!(resume(&own), None);
        assert_eq!(by_job("job-retained"), None);

        // Ended by its own attempt: the resume names the starting run's work,
        // and the lookup by job hands back the record a job-end turn carries.
        registry.complete_operation(&own, done(&own)).unwrap();
        assert_eq!(resume(&own), Some(work.clone()));
        let end = by_job("job-retained").expect("the registration owes the end");
        assert_eq!(end.job_id, "job-retained");
        assert_eq!(end.retained_work, work);
        assert_eq!(
            end.record.persisted_background_job_id(),
            Some("job-retained")
        );
        assert_eq!(
            end.result_digest,
            crate::starter_job_end::starter_job_end_result_digest(&end.record).unwrap()
        );
        // The digest names the job's result, not the moment a record value
        // was built: the wake and the delivery owner's confirmation build
        // the record at different times and must agree.
        let mut built_later = end.record.clone();
        built_later.created_at = meerkat_core::types::MessageTimestamp::UNIX_EPOCH;
        assert_ne!(built_later.created_at, end.record.created_at);
        assert_eq!(
            crate::starter_job_end::starter_job_end_result_digest(&built_later).unwrap(),
            end.result_digest
        );
        // Asked again, the registration builds the record again and names
        // the same result.
        let again = by_job("job-retained").expect("the registration still owes the end");
        assert_eq!(again.result_digest, end.result_digest);
        assert_eq!(again.retained_work, end.retained_work);
        assert_eq!(by_job("another-job"), None);

        // The wake's own cursor does not take the end: the registration is
        // still owed the turn while the delivery owner admits the resume.
        let cursor_state = meerkat_core::EpochCursorState::new();
        let watermark = registry.completion_feed_handle().watermark();
        registry
            .advance_completion_cursor(
                CompletionCursorConsumer::RuntimeInjected,
                watermark,
                Some(&cursor_state),
            )
            .unwrap();
        assert_eq!(resume(&own), Some(work));
        assert!(
            outstanding(&registry),
            "a retained starter is owed until a turn takes its end"
        );

        // A turn of the agent took the end: nothing is left to resume.
        registry
            .advance_completion_cursor(
                CompletionCursorConsumer::AgentApplied,
                watermark,
                Some(&cursor_state),
            )
            .unwrap();
        assert_eq!(resume(&own), None);
        assert_eq!(by_job("job-retained"), None);
        assert!(!outstanding(&registry));

        // A starter whose run holds no retained work has nothing to resume:
        // its turn is the job-end continuation.
        let unbound = started_by_the_agent(&registry, "job-unbound");
        registry
            .complete_operation(&unbound, done(&unbound))
            .unwrap();
        assert_eq!(resume(&unbound), None);
        assert_eq!(by_job("job-unbound"), None);

        // An end the attempt did not observe withdraws the fact, retained
        // work included.
        let (lost, _) = started_with_retained_work(&registry, "job-lost");
        registry
            .settle_operation_starter_job(&lost, EndKind::WorkerLost, Applier::RecoveryPass)
            .unwrap();
        registry
            .fail_operation(&lost, "non-resumable shell worker was lost".into())
            .unwrap();
        assert_eq!(resume(&lost), None);
        assert_eq!(by_job("job-lost"), None);
    }

    /// The bounded retention of ended operations does not take the end of a
    /// starter job while the resume of its starting run's retained work is
    /// still owed. From the end on, with no hand-over yet, the registration
    /// keeps the fact, the work, the record and the completion entry
    /// together, and the lookup the delivery owner confirms a committed row
    /// with answers the same end. Once a turn of the agent has taken the
    /// end, the next eviction releases the operation. Controls: a starter
    /// whose fact was withdrawn before its end, and a starter with no
    /// retained work, leave with the retention as before.
    #[test]
    fn retention_keeps_a_starter_end_whose_delivery_is_held_until_a_turn_takes_it() {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 1,
            max_concurrent: None,
        });
        let by_job = |job_id: &str| registry.starter_job_end_for_resume(job_id).unwrap();
        // One more operation that ends: the retention limit is one.
        let another_ends = |name: &str| {
            let spec = background_spec(name);
            let id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&id).unwrap();
            registry.complete_operation(&id, done(&id)).unwrap();
        };

        let (own, work) = started_with_retained_work(&registry, "job-held");
        registry.complete_operation(&own, done(&own)).unwrap();
        let end = by_job("job-held").expect("the registration owes the end");

        another_ends("another-1");
        let kept = by_job("job-held").expect("the held end outlives the retention count");
        assert_eq!(kept.retained_work, work);
        assert_eq!(kept.result_digest, end.result_digest);
        assert!(
            registry.snapshot(&own).unwrap().is_some(),
            "the record is kept with the fact"
        );

        // A turn of the agent takes the end: the next eviction releases the
        // operation, record and fact together.
        let cursor_state = meerkat_core::EpochCursorState::new();
        let watermark = registry.completion_feed_handle().watermark();
        for consumer in [
            CompletionCursorConsumer::RuntimeInjected,
            CompletionCursorConsumer::AgentApplied,
        ] {
            registry
                .advance_completion_cursor(consumer, watermark, Some(&cursor_state))
                .unwrap();
        }
        another_ends("another-2");
        assert_eq!(by_job("job-held"), None);
        assert!(
            registry.snapshot(&own).unwrap().is_none(),
            "the record is gone once a turn took the end"
        );

        // Control: a fact that was withdrawn before the retention turned
        // over is not kept.
        let (lost, _) = started_with_retained_work(&registry, "job-withdrawn");
        registry
            .settle_operation_starter_job(&lost, EndKind::WorkerLost, Applier::RecoveryPass)
            .unwrap();
        registry
            .fail_operation(&lost, "non-resumable shell worker was lost".into())
            .unwrap();
        another_ends("another-3");
        assert_eq!(by_job("job-withdrawn"), None);
        assert!(registry.snapshot(&lost).unwrap().is_none());

        // Control: a starter whose run holds no retained work is owed no
        // resume and is not kept.
        let unbound = background_spec("job-unbound");
        let unbound_id = unbound.id.clone();
        registry.register_operation(unbound).unwrap();
        registry.provisioning_succeeded(&unbound_id).unwrap();
        registry
            .declare_operation_starter_job(&unbound_id, "job-unbound")
            .unwrap();
        registry
            .complete_operation(&unbound_id, done(&unbound_id))
            .unwrap();
        another_ends("another-4");
        assert!(registry.snapshot(&unbound_id).unwrap().is_none());
    }

    /// A registry with a retention limit of one, and one more operation
    /// that ends on it.
    fn retention_of_one() -> RuntimeOpsLifecycleRegistry {
        RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 1,
            max_concurrent: None,
        })
    }

    fn another_ends(registry: &RuntimeOpsLifecycleRegistry, name: &str) -> OperationId {
        let spec = background_spec(name);
        let id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        registry.complete_operation(&id, done(&id)).unwrap();
        id
    }

    /// Every owed end is held from its end, not from a hand-over, and each
    /// leaves at its own end of entitlement. Three starter jobs of a governed
    /// run end and none is handed over: the retention (a limit of one) keeps
    /// all three and nothing else. The delivery owner's refusal releases one,
    /// for good and however often it is said; a turn that takes the ends
    /// releases the rest in one pass.
    #[test]
    fn the_retention_holds_every_owed_starter_end_from_its_end_and_releases_each_at_its_own() {
        let registry = retention_of_one();
        let kept = |id: &OperationId| registry.snapshot(id).unwrap().is_some();
        let owed = |job_id: &str| {
            registry
                .starter_job_end_for_resume(job_id)
                .unwrap()
                .is_some()
        };
        let (first, _) = started_with_retained_work(&registry, "job-first");
        let (second, _) = started_with_retained_work(&registry, "job-second");
        let (third, _) = started_with_retained_work(&registry, "job-third");
        // A refusal said before the job has ended names no delivery and
        // marks nothing: the third end is held below like the others.
        registry
            .release_starter_job_end_delivery("job-third")
            .unwrap();
        for id in [&first, &second, &third] {
            registry.complete_operation(id, done(id)).unwrap();
        }
        let plain = another_ends(&registry, "plain");
        let newest = another_ends(&registry, "newest");
        assert!(kept(&first) && kept(&second) && kept(&third));
        assert!(!kept(&plain) && kept(&newest));
        assert!(owed("job-first") && owed("job-second") && owed("job-third"));

        // The delivery owner refuses the second end's delivery for good. A
        // refusal for a job this registration does not know does nothing.
        registry
            .release_starter_job_end_delivery("job-unknown")
            .unwrap();
        registry
            .release_starter_job_end_delivery("job-second")
            .unwrap();
        registry
            .release_starter_job_end_delivery("job-second")
            .unwrap();
        let fourth = another_ends(&registry, "fourth");
        assert!(kept(&first) && !kept(&second) && kept(&third));
        assert!(!kept(&newest) && kept(&fourth));
        assert!(owed("job-first") && !owed("job-second") && owed("job-third"));

        // A turn takes the ends: the next eviction releases every operation
        // that was held, in one pass.
        let cursor_state = meerkat_core::EpochCursorState::new();
        registry
            .advance_completion_cursor(
                CompletionCursorConsumer::AgentApplied,
                registry.completion_feed_handle().watermark(),
                Some(&cursor_state),
            )
            .unwrap();
        let fifth = another_ends(&registry, "fifth");
        assert!(!kept(&first) && !kept(&third) && !kept(&fourth) && kept(&fifth));
    }

    /// A host's drain of the ended operations does not take the end of a
    /// starter job while the resume of its starting run's retained work is
    /// still owed. The drain returns the other ended operations and leaves
    /// the owed one in place and out of its answer: the record, the fact and
    /// the retained work stay together, and the lookup the delivery owner
    /// confirms a committed row with answers the same end. A second drain
    /// changes nothing. Once a turn of the agent has taken the end, the next
    /// drain returns the operation. Controls in the same drain: an ended
    /// operation nobody declared, and a starter end whose delivery was
    /// refused, are drained at once.
    #[test]
    fn a_drain_leaves_a_starter_end_whose_resume_is_owed_and_takes_it_once_a_turn_did() {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 8,
            max_concurrent: None,
        });
        let by_job = |job_id: &str| registry.starter_job_end_for_resume(job_id).unwrap();
        let drain = || -> Vec<OperationId> {
            registry
                .collect_completed()
                .unwrap()
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        };

        let (own, work) = started_with_retained_work(&registry, "job-held");
        registry.complete_operation(&own, done(&own)).unwrap();
        let end = by_job("job-held").expect("the registration owes the end");
        let other = another_ends(&registry, "another");
        let (refused, _) = started_with_retained_work(&registry, "job-refused");
        registry
            .complete_operation(&refused, done(&refused))
            .unwrap();
        registry
            .release_starter_job_end_delivery("job-refused")
            .unwrap();

        let drained = drain();
        assert!(
            drained.contains(&other) && drained.contains(&refused),
            "the drain left an operation nothing holds: {drained:?}"
        );
        assert!(
            !drained.contains(&own),
            "the drain took an end whose resume is owed"
        );
        let kept = by_job("job-held").expect("the owed end outlives the drain");
        assert_eq!(kept.retained_work, work);
        assert_eq!(kept.result_digest, end.result_digest);
        assert!(
            registry.snapshot(&own).unwrap().is_some(),
            "the record is kept with the fact"
        );
        assert!(
            registry.snapshot(&other).unwrap().is_none()
                && registry.snapshot(&refused).unwrap().is_none(),
            "a drained operation kept its record"
        );

        // A second drain finds only the held operation and leaves it.
        assert!(drain().is_empty(), "a second drain took the owed end");
        assert!(by_job("job-held").is_some());

        // A turn of the agent takes the end: the next drain returns it.
        let cursor_state = meerkat_core::EpochCursorState::new();
        let watermark = registry.completion_feed_handle().watermark();
        for consumer in [
            CompletionCursorConsumer::RuntimeInjected,
            CompletionCursorConsumer::AgentApplied,
        ] {
            registry
                .advance_completion_cursor(consumer, watermark, Some(&cursor_state))
                .unwrap();
        }
        assert_eq!(drain(), std::slice::from_ref(&own));
        assert!(
            registry.snapshot(&own).unwrap().is_none(),
            "the record is gone once a turn took the end and a drain collected it"
        );
    }

    /// A host's drain of the ended operations takes a starter job's entries
    /// with its record. Three jobs the agent started have ended: one whose
    /// work the registration retains and one whose work it does not, both
    /// taken by a turn of the agent, and one whose delivery was refused.
    /// The drain returns all three, and afterwards the machine holds for
    /// none of them a starter fact (`op_starter_jobs`), a work kind
    /// (`op_starter_work`) or a refused mark (`op_starter_delivery_refused`),
    /// and the registry no retained work (`starter_retained_work`).
    ///
    /// Their completion-feed entries stay, as a drain leaves them for every
    /// kind of operation: the public feed still lists the three rows, and
    /// the snapshot capture, which refuses a public row that has no machine
    /// entry, still answers.
    ///
    /// What a drain costs: an end that is not held (its work is not
    /// retained, or its delivery was refused) and that the runtime's wake
    /// has not yet taken loses its fact at the drain, so the wake classifies
    /// it as no continuation and it is told as a notice only
    /// (`the_starter_fact_goes_with_collection_and_is_not_restored_by_recovery`
    /// shows that case). An end whose resume is owed is not drained at all
    /// (the row above).
    #[test]
    fn a_drain_takes_a_collected_starter_jobs_entries_and_leaves_its_feed_entry() {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 8,
            max_concurrent: None,
        });
        // What the machine and the registry still hold for one operation, by
        // the name of the map.
        let held = |id: &OperationId| -> Vec<&'static str> {
            let state = registry.read_state().unwrap();
            let machine = state.dsl.0.state();
            let key = mm_dsl::OperationId::from_domain(id).0;
            let mut names = Vec::new();
            if machine.op_starter_jobs.contains_key(&key) {
                names.push("op_starter_jobs");
            }
            if machine.op_starter_work.contains_key(&key) {
                names.push("op_starter_work");
            }
            if machine.op_starter_delivery_refused.contains(&key) {
                names.push("op_starter_delivery_refused");
            }
            if state.starter_retained_work.contains_key(id) {
                names.push("starter_retained_work");
            }
            if machine.completion_feed_sequences.contains_key(&key) {
                names.push("completion_feed_sequences");
            }
            names
        };

        let (retained, _) = started_with_retained_work(&registry, "job-retained");
        let unbound = started_by_the_agent(&registry, "job-unbound");
        let (refused, _) = started_with_retained_work(&registry, "job-refused");
        for id in [&retained, &unbound, &refused] {
            registry.complete_operation(id, done(id)).unwrap();
        }
        registry
            .release_starter_job_end_delivery("job-refused")
            .unwrap();
        // A turn of the agent takes the ends.
        let cursor_state = meerkat_core::EpochCursorState::new();
        let watermark = registry.completion_feed_handle().watermark();
        for consumer in [
            CompletionCursorConsumer::RuntimeInjected,
            CompletionCursorConsumer::AgentApplied,
        ] {
            registry
                .advance_completion_cursor(consumer, watermark, Some(&cursor_state))
                .unwrap();
        }
        assert_eq!(
            held(&retained),
            [
                "op_starter_jobs",
                "op_starter_work",
                "starter_retained_work",
                "completion_feed_sequences"
            ],
            "what an ended starter job with retained work holds before a drain"
        );
        assert_eq!(
            held(&unbound),
            [
                "op_starter_jobs",
                "op_starter_work",
                "completion_feed_sequences"
            ],
            "what an ended starter job without retained work holds before a drain"
        );
        assert_eq!(
            held(&refused),
            [
                "op_starter_jobs",
                "op_starter_work",
                "op_starter_delivery_refused",
                "starter_retained_work",
                "completion_feed_sequences"
            ],
            "what a refused starter end holds before a drain"
        );

        let drained: Vec<OperationId> = registry
            .collect_completed()
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        for id in [&retained, &unbound, &refused] {
            assert!(drained.contains(id), "the drain left {id}: {drained:?}");
            assert!(registry.snapshot(id).unwrap().is_none());
            assert_eq!(
                held(id),
                ["completion_feed_sequences"],
                "a drained starter job left more than its feed entry"
            );
        }

        // The feed entries stay: the public feed lists the rows, and the
        // snapshot capture still answers.
        let listed: Vec<OperationId> = registry
            .completion_feed_handle()
            .list_since(0)
            .entries
            .into_iter()
            .map(|entry| entry.operation_id)
            .collect();
        for id in [&retained, &unbound, &refused] {
            assert!(
                listed.contains(id),
                "the public feed lost a drained row: {listed:?}"
            );
        }
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state);
        assert!(
            snapshot.is_ok(),
            "the snapshot capture refused the drained state: {:?}",
            snapshot.err()
        );
    }

    /// The feed keeps the row of an operation kept past the bound, so a turn
    /// that reaches its boundary before the resume still tells that end, and
    /// it still types the gap the rows dropped beside it left: a kept row is
    /// not counted as a dropped one that the generated authority gave back.
    #[test]
    fn the_feed_keeps_the_row_of_an_operation_kept_past_the_bound_and_types_the_gap_beside_it() {
        let registry = retention_of_one();
        let feed = registry.completion_feed_handle();
        let (own, _) = started_with_retained_work(&registry, "job-held");
        registry.complete_operation(&own, done(&own)).unwrap();
        let rows = |batch: &meerkat_core::completion_feed::CompletionBatch| {
            batch
                .entries
                .iter()
                .map(|entry| entry.operation_id.clone())
                .collect::<Vec<_>>()
        };

        // One more end: both rows are there and nothing was dropped.
        let first = another_ends(&registry, "another-1");
        let batch = feed.list_since(0);
        assert_eq!(rows(&batch), [own.clone(), first.clone()]);
        assert_eq!(batch.gap_after(0), None);

        // A second one: the first one's row is dropped, the kept row stays,
        // and the gap is typed for a reader behind it.
        let second = another_ends(&registry, "another-2");
        let batch = feed.list_since(0);
        assert_eq!(rows(&batch), [own.clone(), second.clone()]);
        let gap = batch
            .gap_after(0)
            .expect("the dropped row leaves a typed gap");
        assert_eq!(gap.dropped_through, 2);

        // A turn takes the end: the next eviction releases the operation
        // and its row together.
        let cursor_state = meerkat_core::EpochCursorState::new();
        registry
            .advance_completion_cursor(
                CompletionCursorConsumer::AgentApplied,
                feed.watermark(),
                Some(&cursor_state),
            )
            .unwrap();
        let third = another_ends(&registry, "another-3");
        assert_eq!(rows(&feed.list_since(0)), [third]);
        assert!(registry.snapshot(&own).unwrap().is_none());
    }

    /// The persisted snapshot stores an operation kept past the bound as
    /// evicted and its feed row as dropped: a restart keeps no retained
    /// work, and the stored form is the one a registry with no such
    /// operation writes, so it recovers as before.
    #[test]
    fn a_persisted_snapshot_stores_an_operation_kept_past_the_bound_as_evicted() {
        let registry = retention_of_one();
        let (own, _) = started_with_retained_work(&registry, "job-held");
        registry.complete_operation(&own, done(&own)).unwrap();
        another_ends(&registry, "another-1");
        let last = another_ends(&registry, "another-2");
        assert!(registry.snapshot(&own).unwrap().is_some());

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();
        assert!(recovered.snapshot(&own).unwrap().is_none());
        assert!(recovered.snapshot(&last).unwrap().is_some());
        let batch = recovered.completion_feed_handle().list_since(0);
        assert_eq!(
            batch
                .entries
                .iter()
                .map(|entry| entry.operation_id.clone())
                .collect::<Vec<_>>(),
            [last]
        );
        assert_eq!(
            batch.gap_after(0).map(|gap| gap.dropped_through),
            Some(2),
            "the kept row is stored as dropped with the row beside it"
        );
    }

    /// A restart keeps no retained work: the record read back names no
    /// starter, so its end can never be asked as a resume, and the lookup by
    /// job answers none. The delivery owner then refuses a row committed
    /// before the restart for good.
    #[test]
    fn a_recovered_registration_owes_no_resume_for_a_job_started_before_the_restart() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let (id, work) = started_with_retained_work(&registry, "job-before-restart");
        registry.complete_operation(&id, done(&id)).unwrap();
        assert_eq!(
            registry.classify_operation_starter_resume(&id).unwrap(),
            Some(work)
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();
        assert_eq!(
            recovered.classify_operation_starter_resume(&id).unwrap(),
            None
        );
        assert_eq!(
            recovered
                .starter_job_end_for_resume("job-before-restart")
                .unwrap(),
            None
        );
        assert!(!outstanding(&recovered));
    }

    /// A start that is rolled back takes its fact with it: nothing is owed,
    /// and an operation registered again under the same id begins without a
    /// fact, so its end continues nothing unless it is declared again.
    #[test]
    fn a_rolled_back_start_leaves_no_starter_fact_for_a_later_registration() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("job-rolled-back");
        let id = spec.id.clone();
        registry.register_operation(spec.clone()).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        registry
            .declare_operation_starter_job(&id, "job-rolled-back")
            .unwrap();
        assert!(outstanding(&registry));

        registry.rollback_unreturned_operation(&id).unwrap();
        assert!(!outstanding(&registry), "a rolled-back start owes no turn");
        assert!(registry.snapshot(&id).unwrap().is_none());

        // The same id, registered again by a start that declares nothing.
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        assert!(!outstanding(&registry));
        registry.complete_operation(&id, done(&id)).unwrap();
        assert_eq!(
            registry
                .classify_operation_starter_continuation(&id)
                .unwrap(),
            None,
            "the later registration begins without the earlier fact"
        );
        assert!(!outstanding(&registry));
    }

    /// The fact goes with the operation's record: a restart does not restore
    /// it, and collecting the completed operation removes it. The end here
    /// is one the runtime's wake has not taken and whose work is not
    /// retained, so nothing holds it against a drain: the drain costs it its
    /// continuation, and it is told as a notice only.
    #[test]
    fn the_starter_fact_goes_with_collection_and_is_not_restored_by_recovery() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let id = started_by_the_agent(&registry, "job-before-restart");
        registry.fail_operation(&id, "boom".into()).unwrap();
        assert_eq!(
            registry
                .classify_operation_starter_continuation(&id)
                .unwrap(),
            starter_job("job-before-restart"),
            "the live registration continues its starter"
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();
        let read_back = recovered
            .snapshot(&id)
            .unwrap()
            .expect("the terminal record survives the restart");
        assert_eq!(read_back.status, OperationStatus::Failed);
        assert_eq!(
            recovered
                .classify_operation_starter_continuation(&id)
                .unwrap(),
            None,
            "a record read back after a restart names no starter"
        );
        assert!(
            recovered
                .declare_operation_starter_job(&id, "job-before-restart")
                .is_err(),
            "and none can be declared for its ended operation"
        );

        assert!(
            outstanding(&registry),
            "the end is not taken yet: the job is still owed its turn"
        );
        assert!(
            !outstanding(&recovered),
            "a recovered registry holds no starter job"
        );

        // Collection removes the operation's own maps and its starter
        // entries and keeps the feed entry: the end no longer continues its
        // starter, and no turn is owed for it.
        let collected = registry.collect_completed().unwrap();
        assert_eq!(collected.len(), 1);
        assert!(registry.snapshot(&id).unwrap().is_none());
        assert_eq!(
            registry
                .classify_operation_starter_continuation(&id)
                .unwrap(),
            None,
            "the fact went with the collected record"
        );
        assert!(
            !outstanding(&registry),
            "a drained end owes no turn of its own"
        );
    }

    #[tokio::test]
    async fn late_watchers_resolve_immediately() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("late");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let watch = registry.register_watcher(&op_id).unwrap();
        match watch
            .await
            .expect("operation completion watch should resolve")
        {
            OperationTerminalOutcome::Completed(result) => assert_eq!(result.content, "done"),
            other => panic!("expected completed outcome, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dropped_watch_sender_is_waiter_error_not_terminal_outcome() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let watch = operation_completion_watch_from_receiver(rx);
        drop(tx);

        assert_eq!(
            watch.await,
            Err(meerkat_core::ops_lifecycle::OperationCompletionWatchError::ChannelClosed)
        );
    }

    #[test]
    fn peer_ready_requires_peer_expectation() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("no-peer");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        let result = registry.peer_ready(
            &op_id,
            OperationPeerHandle {
                peer_name: meerkat_core::comms::PeerName::new("peer").unwrap(),
                trusted_peer: TrustedPeerDescriptor::test_only_unsigned_typed(
                    "peer",
                    PeerId::new(),
                    "inproc://peer",
                )
                .unwrap(),
            },
        );
        assert!(matches!(result, Err(OpsLifecycleError::PeerNotExpected(_))));
    }

    /// K8b pinning test: the terminal payload carried through the generated
    /// machine IS the typed domain outcome — no JSON codec exists in either
    /// direction. Every variant classifies to its matching discriminant, the
    /// fail-closed read returns the exact payload when the discriminant
    /// matches, and rejects any discriminant/variant disagreement.
    #[test]
    fn typed_terminal_payload_classifies_and_reads_back_each_variant() {
        let op_id = OperationId::new();
        let outcomes = vec![
            (
                OperationTerminalOutcome::Completed(OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 7,
                    tokens_used: 42,
                }),
                mm_dsl::OperationTerminalOutcomeKind::Completed,
            ),
            (
                OperationTerminalOutcome::Failed {
                    error: "boom".into(),
                },
                mm_dsl::OperationTerminalOutcomeKind::Failed,
            ),
            (
                OperationTerminalOutcome::Aborted {
                    reason: Some("user aborted".into()),
                },
                mm_dsl::OperationTerminalOutcomeKind::Aborted,
            ),
            (
                OperationTerminalOutcome::Aborted { reason: None },
                mm_dsl::OperationTerminalOutcomeKind::Aborted,
            ),
            (
                OperationTerminalOutcome::Cancelled {
                    reason: Some("cancelled".into()),
                },
                mm_dsl::OperationTerminalOutcomeKind::Cancelled,
            ),
            (
                OperationTerminalOutcome::Cancelled { reason: None },
                mm_dsl::OperationTerminalOutcomeKind::Cancelled,
            ),
            (
                OperationTerminalOutcome::Retired,
                mm_dsl::OperationTerminalOutcomeKind::Retired,
            ),
            (
                OperationTerminalOutcome::Terminated {
                    reason: "owner stopped".into(),
                },
                mm_dsl::OperationTerminalOutcomeKind::Terminated,
            ),
        ];

        for (outcome, expected_kind) in &outcomes {
            assert_eq!(
                mm_dsl::OperationTerminalOutcomeKind::from(outcome),
                *expected_kind,
                "typed payload {outcome:?} must classify to {expected_kind:?}"
            );
            let read = ShellState::checked_terminal_payload(
                *expected_kind,
                outcome,
                "test authority",
                "test-op",
            )
            .expect("matching discriminant must read back the exact payload");
            assert_eq!(&read, outcome);
        }

        // Discriminant/variant disagreement fails closed.
        let err = ShellState::checked_terminal_payload(
            mm_dsl::OperationTerminalOutcomeKind::Completed,
            &OperationTerminalOutcome::Retired,
            "test authority",
            "test-op",
        )
        .expect_err("variant mismatch must be rejected");
        assert!(matches!(err, OpsLifecycleError::Internal(_)));
    }

    /// K8b machine-ownership pin: a terminal payload whose variant disagrees
    /// with the transition's terminal kind is rejected by the generated
    /// machine guard (`payload_variant_matches_kind`) — not by any shell
    /// decode step. Drives the DSL input directly to prove the guard owns
    /// the invariant.
    #[test]
    fn generated_guard_rejects_terminal_payload_variant_mismatch() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("variant-mismatch");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        let mut state = registry.write_state().unwrap();
        let err = state
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::CompleteOp {
                    operation_id: mm_dsl::OperationId::from_domain(&op_id).0,
                    outcome: mm_dsl::OperationTerminalOutcomeKind::Completed,
                    // Variant mismatch: Completed kind with a Retired payload.
                    payload: OperationTerminalOutcome::Retired,
                },
                "CompleteOp",
            )
            .expect_err("machine must reject payload variant mismatch");
        // The kernel reports guard rejections without naming the guard; the
        // discriminating pin is the pair: identical input EXCEPT the payload
        // variant is guard-rejected here, then accepted below. Status
        // (`Running`) and discriminant (`Completed`) are identical in both
        // calls, so `payload_variant_matches_kind` is the only differing
        // guard.
        assert!(
            matches!(
                &err,
                OpsLifecycleError::Internal(message)
                    if message.contains("GuardRejected") && message.contains("CompleteOp")
            ),
            "expected generated guard rejection for CompleteOp, got: {err:?}"
        );
        drop(state);

        // RetireCompletedOp requires the unit Retired payload; a data-carrying
        // payload is rejected by the same guard shape.
        registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect("matching variant must complete");
    }

    #[test]
    fn duplicate_registration_rejection_is_generated() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("duplicate");
        let op_id = spec.id.clone();

        registry.register_operation(spec.clone()).unwrap();
        let result = registry.register_operation(spec);

        assert!(matches!(
            result,
            Err(OpsLifecycleError::AlreadyRegistered(id)) if id == op_id
        ));
    }

    #[test]
    fn invalid_transition_rejection_is_generated() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("invalid-transition");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();

        let result = registry.complete_operation(
            &op_id,
            OperationResult {
                id: op_id.clone(),
                content: "too-early".into(),
                is_error: false,
                duration_ms: 1,
                tokens_used: 0,
            },
        );

        assert!(matches!(
            result,
            Err(OpsLifecycleError::InvalidTransition {
                id,
                status: OperationStatus::Provisioning,
                action: "complete_operation",
            }) if id == op_id
        ));
    }

    #[tokio::test]
    async fn multi_listener_completion() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("multi");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        let watch1 = registry.register_watcher(&op_id).unwrap();
        let watch2 = registry.register_watcher(&op_id).unwrap();
        let watch3 = registry.register_watcher(&op_id).unwrap();

        registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "multi-done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        for watch in [watch1, watch2, watch3] {
            match watch
                .await
                .expect("operation completion watch should resolve")
            {
                OperationTerminalOutcome::Completed(result) => {
                    assert_eq!(result.content, "multi-done");
                }
                other => panic!("expected completed, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn wait_all_returns_all_outcomes() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec_a = background_spec("a");
        let id_a = spec_a.id.clone();
        registry.register_operation(spec_a).unwrap();
        registry.provisioning_succeeded(&id_a).unwrap();

        let spec_b = background_spec("b");
        let id_b = spec_b.id.clone();
        registry.register_operation(spec_b).unwrap();
        registry.provisioning_succeeded(&id_b).unwrap();

        registry
            .complete_operation(
                &id_a,
                OperationResult {
                    id: id_a.clone(),
                    content: "a-done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();
        registry.fail_operation(&id_b, "b-error".into()).unwrap();

        let wait_result = registry
            .wait_all(&test_run_id(), &[id_a.clone(), id_b.clone()])
            .await
            .unwrap();
        assert_eq!(wait_result.outcomes.len(), 2);
        assert_eq!(wait_result.outcomes[0].0, id_a);
        assert!(matches!(
            wait_result.outcomes[0].1,
            OperationTerminalOutcome::Completed(_)
        ));
        assert_eq!(wait_result.outcomes[1].0, id_b);
        assert!(matches!(
            wait_result.outcomes[1].1,
            OperationTerminalOutcome::Failed { .. }
        ));
        // Obligation carries the awaited IDs
        assert_eq!(wait_result.satisfied.operation_ids.len(), 2);
        assert_ne!(wait_result.satisfied.wait_request_id.to_string(), "");
    }

    /// Exercises the trait `wait_all` path (via `dyn OpsLifecycleRegistry`)
    /// which must submit WaitAll through the DSL for cross-machine handoff.
    #[tokio::test]
    async fn wait_all_trait_path_submits_through_authority() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("trait-wait");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        // Call through trait object to exercise the trait impl, not the inherent method.
        let trait_ref: &dyn OpsLifecycleRegistry = &registry;
        let wait_result = trait_ref
            .wait_all(&test_run_id(), std::slice::from_ref(&op_id))
            .await
            .unwrap();
        assert_eq!(wait_result.outcomes.len(), 1);
        assert!(matches!(
            wait_result.outcomes[0].1,
            OperationTerminalOutcome::Completed(_)
        ));
        // Obligation carries the validated ID
        assert_eq!(wait_result.satisfied.operation_ids, vec![op_id]);
        assert_ne!(wait_result.satisfied.wait_request_id.to_string(), "");
        let state = registry.read_state().unwrap();
        assert!(
            !state.wait_active(),
            "already-satisfied wait_all must be cleared by generated satisfaction authority"
        );
        assert!(state.wait_operation_ids().unwrap().is_empty());
    }

    #[tokio::test]
    async fn wait_all_duplicate_rejection_is_generated() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("duplicate-wait");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        let result = registry
            .wait_all(&test_run_id(), &[op_id.clone(), op_id.clone()])
            .await;

        assert!(matches!(
            result,
            Err(OpsLifecycleError::DuplicateWaitOperation(id)) if id == op_id
        ));
        let state = registry.read_state().unwrap();
        assert!(
            !state.wait_active(),
            "duplicate wait rejection must not create a shell or machine barrier"
        );
        assert!(state.wait_operation_ids().unwrap().is_empty());
    }

    #[tokio::test]
    async fn wait_all_active_rejection_is_generated() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("active-wait");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        let active_wait = registry.wait_all(&test_run_id(), std::slice::from_ref(&op_id));
        let result = registry
            .wait_all(&test_run_id(), std::slice::from_ref(&op_id))
            .await;

        assert!(matches!(result, Err(OpsLifecycleError::WaitAlreadyActive)));
        drop(active_wait);
        let state = registry.read_state().unwrap();
        assert!(!state.wait_active());
        assert!(state.wait_operation_ids().unwrap().is_empty());
    }

    #[tokio::test]
    async fn wait_all_unknown_operation_rejection_is_generated() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let op_id = OperationId::new();

        let result = registry
            .wait_all(&test_run_id(), std::slice::from_ref(&op_id))
            .await;

        assert!(matches!(result, Err(OpsLifecycleError::NotFound(id)) if id == op_id));
        let state = registry.read_state().unwrap();
        assert!(!state.wait_active());
        assert!(state.wait_operation_ids().unwrap().is_empty());
    }

    #[tokio::test]
    async fn wait_all_resolves_from_authority_owned_wait_request() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let run_id = test_run_id();

        let spec = background_spec("pending");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        let wait_fut = registry.wait_all(&run_id, std::slice::from_ref(&op_id));
        tokio::pin!(wait_fut);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut wait_fut)
                .await
                .is_err()
        );

        let active_wait_request_id = {
            let state = registry.read_state().unwrap();
            let wait_request_id = match state.wait_request_id.clone() {
                Some(wait_request_id) => wait_request_id,
                None => panic!("wait request should be active"),
            };
            assert_eq!(
                state.wait_operation_ids().unwrap().as_slice(),
                std::slice::from_ref(&op_id)
            );
            wait_request_id
        };

        registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let wait_result = wait_fut.await.unwrap();
        assert_eq!(
            wait_result.satisfied.wait_request_id,
            active_wait_request_id
        );
        assert_eq!(wait_result.satisfied.operation_ids, vec![op_id.clone()]);
        assert!(matches!(
            wait_result.outcomes.as_slice(),
            [(returned_id, OperationTerminalOutcome::Completed(_))] if *returned_id == op_id
        ));
        assert!(registry.read_state().unwrap().wait_request_id.is_none());
    }

    /// #1654 store contract: a terminal transition with persistence wired must
    /// not wedge the runtime thread it runs on. The persistence worker writes
    /// through the store while the transition holds the thread for its reply,
    /// so the store's persist path must not wait on anything a task on that
    /// thread can hold across an await: such a task never resumes to release
    /// it, and no timer on the thread can fire either.
    ///
    /// Production shape: a current_thread caller runtime, the worker on its
    /// own thread and runtime. `hold` is a task on the caller thread that
    /// keeps whatever store state a runtime caller can hold across one await,
    /// then releases it. The std-thread `recv_timeout` is only the harness's
    /// hang guard.
    fn assert_terminal_persist_does_not_wedge<S, H, F>(
        make_store: impl FnOnce() -> S + Send + 'static,
        hold: H,
    ) where
        S: crate::store::RuntimeStore + 'static,
        H: FnOnce(Arc<S>, crate::tokio::sync::oneshot::Sender<()>) -> F + Send + 'static,
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let runtime = crate::tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("caller runtime");
            runtime.block_on(async move {
                let store = Arc::new(make_store());
                let registry = RuntimeOpsLifecycleRegistry::new();
                let (tx, mut rx) =
                    crate::tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
                registry.set_persistence_channel(
                    tx,
                    meerkat_core::RuntimeEpochId::new(),
                    Arc::new(meerkat_core::EpochCursorState::new()),
                );
                let worker_store = Arc::clone(&store);
                let runtime_id =
                    crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new());
                std::thread::spawn(move || {
                    let worker = crate::tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("worker runtime");
                    worker.block_on(async move {
                        while let Some(request) = rx.recv().await {
                            let result = crate::store::RuntimeStore::persist_ops_lifecycle(
                                worker_store.as_ref(),
                                &runtime_id,
                                request.snapshot(),
                            )
                            .await
                            .map_err(|error| OpsLifecycleError::Internal(error.to_string()));
                            request.complete(result);
                        }
                    });
                });

                let spec = background_spec("persist-behind-held-store-state");
                let op_id = spec.id.clone();
                registry.register_operation(spec).unwrap();
                registry.provisioning_succeeded(&op_id).unwrap();

                let (held_tx, held_rx) = crate::tokio::sync::oneshot::channel();
                let holder = crate::tokio::spawn(hold(Arc::clone(&store), held_tx));
                held_rx.await.expect("holder takes its store state");

                registry
                    .complete_operation(
                        &op_id,
                        OperationResult {
                            id: op_id.clone(),
                            content: "done".into(),
                            is_error: false,
                            duration_ms: 1,
                            tokens_used: 0,
                        },
                    )
                    .expect("durable terminal transition");
                holder.await.expect("holder task");
                let _ = done_tx.send(());
            });
        });
        done_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the terminal transition must not wedge its runtime thread behind store state held by one of its tasks");
    }

    /// The in-memory store: a task holds the store's shared state lock across
    /// one await (as any store operation does).
    #[test]
    fn in_memory_store_terminal_persist_does_not_wedge_behind_its_state_lock() {
        assert_terminal_persist_does_not_wedge(
            crate::store::InMemoryRuntimeStore::new,
            |store, held| async move {
                let guard = store.hold_state_lock_for_test().await;
                let _ = held.send(());
                crate::tokio::task::yield_now().await;
                drop(guard);
            },
        );
    }

    /// The SQLite store: it keeps no async state of its own (every operation
    /// opens its connection and runs its transaction inside one blocking
    /// section), so the most a runtime task can hold across an await is a
    /// store operation in flight on the blocking pool.
    #[cfg(feature = "sqlite-store")]
    #[test]
    fn sqlite_store_terminal_persist_does_not_wedge_behind_an_in_flight_store_operation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("runtime.sqlite3");
        assert_terminal_persist_does_not_wedge(
            move || {
                let _dir = dir;
                crate::store::SqliteRuntimeStore::new(path).expect("sqlite runtime store")
            },
            |store, held| async move {
                let other = crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new());
                let in_flight = crate::tokio::spawn({
                    let store = Arc::clone(&store);
                    async move {
                        crate::store::RuntimeStore::load_ops_lifecycle(store.as_ref(), &other).await
                    }
                });
                let _ = held.send(());
                crate::tokio::task::yield_now().await;
                in_flight
                    .await
                    .expect("in-flight store operation")
                    .expect("load ops lifecycle");
            },
        );
    }

    /// How long a row waits for an answer that must come at once.
    const ROW_BOUND: std::time::Duration = std::time::Duration::from_secs(5);

    /// A persistence worker a row answers for: it takes each snapshot the
    /// registry hands over, tells the row which one it holds, and answers it
    /// with what the row sends. A row that ends without sending an answer (a
    /// failed assertion) has every held and later snapshot answered as
    /// written, so no thread of the row stays behind.
    struct HeldPersistence {
        took: std::sync::mpsc::Receiver<PersistedOpsSnapshot>,
        answers: std::sync::mpsc::Sender<Result<(), OpsLifecycleError>>,
    }

    impl HeldPersistence {
        fn wire(registry: &RuntimeOpsLifecycleRegistry) -> Self {
            let (tx, mut rx) =
                crate::tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
            registry.set_persistence_channel(
                tx,
                meerkat_core::RuntimeEpochId::new(),
                Arc::new(meerkat_core::EpochCursorState::new()),
            );
            let (took_tx, took) = std::sync::mpsc::channel();
            let (answers, answered) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                while let Some(request) = rx.blocking_recv() {
                    let _ = took_tx.send(request.snapshot().clone());
                    request.complete(answered.recv().unwrap_or(Ok(())));
                }
            });
            Self { took, answers }
        }

        /// The snapshot the worker holds, once it holds one.
        fn held(&self) -> PersistedOpsSnapshot {
            self.took
                .recv_timeout(ROW_BOUND)
                .expect("the persistence worker takes the snapshot handed to it")
        }

        /// Answer the snapshot the worker holds, or the next one it takes.
        fn answer(&self, result: Result<(), OpsLifecycleError>) {
            let _ = self.answers.send(result);
        }

        /// Run a transition of the row's setup: its one snapshot is answered
        /// as written.
        fn written<R>(&self, transition: impl FnOnce() -> R) -> R {
            self.answer(Ok(()));
            let result = transition();
            self.held();
            result
        }
    }

    /// Run `transition` on a thread of its own and answer once the
    /// persistence worker holds its snapshot: the transition is then waiting
    /// for its durable write.
    fn waiting_for_its_durable_write<R: Send + 'static>(
        held: &HeldPersistence,
        transition: impl FnOnce() -> R + Send + 'static,
    ) -> (std::thread::JoinHandle<R>, PersistedOpsSnapshot) {
        let waiting = std::thread::spawn(transition);
        let snapshot = held.held();
        (waiting, snapshot)
    }

    /// How long a row gives a writer's thread to reach the writers' turn
    /// that another writer holds.
    const TURN_REACH: std::time::Duration = std::time::Duration::from_millis(200);

    /// Run `transition` on a thread of its own and answer once it has had
    /// time to reach the writers' turn, which the caller's first writer
    /// holds: its thread has started and [`TURN_REACH`] has passed. A row
    /// that answers the first writer's store write at once could see the
    /// second writer start only after the first had ended, and would then
    /// say nothing about the turn.
    fn waiting_for_its_turn<R: Send + 'static>(
        transition: impl FnOnce() -> R + Send + 'static,
    ) -> std::thread::JoinHandle<R> {
        let (asking_tx, asking_rx) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn(move || {
            let _ = asking_tx.send(());
            transition()
        });
        asking_rx
            .recv_timeout(ROW_BOUND)
            .expect("the writer's thread starts");
        std::thread::sleep(TURN_REACH);
        waiting
    }

    /// Run `reads` on a thread of its own and take its answer within the
    /// row's bound. A read that waits for a store write does not answer.
    fn read_within_the_bound<R: Send + 'static>(
        what: &str,
        reads: impl FnOnce() -> R + Send + 'static,
    ) -> R {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(reads());
        });
        rx.recv_timeout(ROW_BOUND).unwrap_or_else(|_| {
            panic!(
                "{what} did not answer within {ROW_BOUND:?}: it waited for the store's answer to another caller's write"
            )
        })
    }

    /// What a reader of the registry is told.
    #[derive(Debug, PartialEq)]
    struct Read {
        /// The status of every operation, in display name order.
        listed: Vec<OperationStatus>,
        admission: OpsOwnerAdmission,
        feed_rows: usize,
        /// The open operations, as the quiescence read takes them.
        open: Option<usize>,
        agent_applied: Option<CompletionSeq>,
        runtime_injected: Option<CompletionSeq>,
    }

    fn read(registry: &RuntimeOpsLifecycleRegistry) -> Read {
        let cursor = |consumer| {
            registry
                .completion_cursor(consumer)
                .expect("the registry answers a completion cursor")
        };
        Read {
            listed: registry
                .list_operations()
                .expect("the registry lists its operations")
                .into_iter()
                .map(|operation| operation.status)
                .collect(),
            admission: registry
                .owner_admission()
                .expect("the registry answers its owner admission"),
            feed_rows: registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .len(),
            open: registry
                .try_open_and_standing_member_operations()
                .map(|operations| operations.open),
            agent_applied: cursor(CompletionCursorConsumer::AgentApplied),
            runtime_injected: cursor(CompletionCursorConsumer::RuntimeInjected),
        }
    }

    /// The read of a registry shared with the thread that reads it.
    fn read_of(registry: &Arc<RuntimeOpsLifecycleRegistry>) -> impl FnOnce() -> Read + use<> {
        let registry = Arc::clone(registry);
        move || read(&registry)
    }

    /// An operation's end waits for the store's answer to its snapshot. A
    /// reader that asks meanwhile is answered at once, with the registry as
    /// it was before the end: the end is shown to no reader until it is
    /// durable. Once the store has answered, the end is there, with its feed
    /// row.
    #[test]
    fn a_read_answers_while_an_operations_end_waits_for_its_durable_write() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let op_id = running(&registry, "ends-while-read");
        let before = read(&registry);
        assert_eq!(before.listed, vec![OperationStatus::Running]);

        let (ending, snapshot) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            let op_id = op_id.clone();
            move || registry.complete_operation(&op_id, done(&op_id))
        });
        assert_eq!(
            snapshot
                .authority_state
                .operations
                .get(&op_id)
                .map(|operation| operation.status),
            Some(OperationStatus::Completed),
            "the snapshot handed to the store holds the end"
        );

        let during = read_within_the_bound(
            "a read of the registry while an operation's end waits for its durable write",
            read_of(&registry),
        );
        assert_eq!(
            during, before,
            "until the store has answered, a reader is told the registry as it was"
        );

        held.answer(Ok(()));
        ending
            .join()
            .expect("the ending thread")
            .expect("the end is durable");
        let after = read(&registry);
        assert_eq!(after.listed, vec![OperationStatus::Completed]);
        assert_eq!(after.feed_rows, 1);
        assert_eq!(after.open, Some(0));
    }

    /// An end whose durable write fails is refused, as before, and no reader
    /// was told it at any time: not while its write was in flight, and not
    /// after.
    #[test]
    fn an_end_whose_durable_write_fails_is_shown_to_no_reader() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let op_id = running(&registry, "end-not-written");
        let before = read(&registry);

        let (ending, _) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            let op_id = op_id.clone();
            move || registry.fail_operation(&op_id, "the row ends it".into())
        });
        let during = read_within_the_bound(
            "a read of the registry while an operation's end waits for a write that will fail",
            read_of(&registry),
        );
        assert_eq!(during, before);

        held.answer(Err(OpsLifecycleError::Internal(
            "injected persistence failure".into(),
        )));
        let refused = ending
            .join()
            .expect("the ending thread")
            .expect_err("the failed write refuses the end");
        assert!(
            matches!(&refused, OpsLifecycleError::Internal(message) if message.contains("injected persistence failure")),
            "unexpected refusal: {refused:?}"
        );
        assert_eq!(read(&registry), before);
    }

    /// The advance of the runtime-injected completion cursor writes a
    /// snapshot and waits for the store's answer. A reader that asks
    /// meanwhile is answered at once. The advance stands whatever the store
    /// answers, so the reader is told the advanced cursor.
    #[test]
    fn a_read_answers_while_the_injected_cursor_waits_for_its_durable_write() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let op_id = running(&registry, "injected");
        held.written(|| registry.complete_operation(&op_id, done(&op_id)))
            .expect("the end is durable");
        let seq = registry.completion_feed_handle().list_since(0).entries[0].seq;

        let (advancing, snapshot) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            move || {
                registry.advance_completion_cursor(
                    CompletionCursorConsumer::RuntimeInjected,
                    seq,
                    None,
                )
            }
        });
        assert_eq!(snapshot.cursors.runtime_last_injected_seq, seq);

        let during = read_within_the_bound(
            "a read of the registry while the injected cursor waits for its durable write",
            read_of(&registry),
        );
        assert_eq!(during.listed, vec![OperationStatus::Completed]);
        assert_eq!(during.runtime_injected, Some(seq));

        held.answer(Ok(()));
        assert_eq!(
            advancing.join().expect("the advancing thread"),
            Ok(seq),
            "the advance answers the cursor it reached"
        );
    }

    /// A completed run's commit takes the ends the run carried, writes a
    /// snapshot and waits for the store's answer (the runtime loop's commit
    /// of a completed run does this for every run that was told an end). A
    /// reader that asks meanwhile, as a mob does for the operations of the
    /// members that report to that session, is answered at once.
    #[test]
    fn a_read_answers_while_a_completed_runs_carried_ends_wait_for_their_durable_write() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let op_id = running(&registry, "told-in-the-run");
        held.written(|| registry.complete_operation(&op_id, done(&op_id)))
            .expect("the end is durable");
        let told = registry.completion_feed_handle().list_since(0).entries[0].seq;
        let run = RunId::new();
        registry
            .carry_completion_cursor(&run, told)
            .expect("the run's boundary carries the end");

        let (committing, snapshot) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            let run = run.clone();
            move || registry.commit_carried_completions(&run, None)
        });
        assert_eq!(snapshot.cursors.agent_applied_cursor, told);

        let during = read_within_the_bound(
            "a read of the registry while a completed run's carried ends wait for their durable write",
            read_of(&registry),
        );
        assert_eq!(during.listed, vec![OperationStatus::Completed]);
        assert_eq!(during.agent_applied, Some(told));

        held.answer(Ok(()));
        assert_eq!(
            committing.join().expect("the committing thread"),
            Ok(Some(told)),
            "the commit answers the cursor it raised"
        );
    }

    /// The two cursor writes answer their caller only once the store has
    /// answered for their snapshot, although the cursor itself is shown at
    /// once. Their caller relies on that order: it writes its own record of
    /// the job ends a completed run took after the registry's commit has
    /// answered. Each write here is held at the store, and its call has not
    /// answered when [`TURN_REACH`] has passed; it answers when the store
    /// does.
    #[test]
    fn a_cursor_write_answers_only_after_its_durable_write() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let op_id = running(&registry, "told");
        held.written(|| registry.complete_operation(&op_id, done(&op_id)))
            .expect("the end is durable");
        let seq = registry.completion_feed_handle().list_since(0).entries[0].seq;

        let (advancing, _) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            move || {
                registry.advance_completion_cursor(
                    CompletionCursorConsumer::RuntimeInjected,
                    seq,
                    None,
                )
            }
        });
        std::thread::sleep(TURN_REACH);
        assert!(
            !advancing.is_finished(),
            "the advance of the injected cursor answered before the store answered for its snapshot"
        );
        held.answer(Ok(()));
        assert_eq!(advancing.join().expect("the advancing thread"), Ok(seq));

        let run = RunId::new();
        registry
            .carry_completion_cursor(&run, seq)
            .expect("the run's boundary carries the end");
        let (committing, _) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            let run = run.clone();
            move || registry.commit_carried_completions(&run, None)
        });
        std::thread::sleep(TURN_REACH);
        assert!(
            !committing.is_finished(),
            "the commit of a completed run's carried ends answered before the store answered for its snapshot"
        );
        held.answer(Ok(()));
        assert_eq!(
            committing.join().expect("the committing thread"),
            Ok(Some(seq))
        );
    }

    /// An owner's teardown ends each live operation in its own durable
    /// write. A reader is answered while each of them is in flight, and is
    /// told the operations whose end the store has answered for as ended and
    /// the others as they were.
    #[test]
    fn a_read_answers_between_the_durable_writes_of_an_owners_teardown() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        running(&registry, "a-first");
        running(&registry, "b-second");
        let ended = |read: &Read| {
            read.listed
                .iter()
                .filter(|status| **status == OperationStatus::Terminated)
                .count()
        };

        let (ending, _) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            move || registry.terminate_owner("the owner ends".into())
        });
        let during_the_first = read_within_the_bound(
            "a read of the registry during the first write of an owner's teardown",
            read_of(&registry),
        );
        assert_eq!(ended(&during_the_first), 0);
        assert_eq!(during_the_first.open, Some(2));

        held.answer(Ok(()));
        held.held();
        let during_the_second = read_within_the_bound(
            "a read of the registry during the second write of an owner's teardown",
            read_of(&registry),
        );
        assert_eq!(ended(&during_the_second), 1);
        assert_eq!(during_the_second.open, Some(1));

        held.answer(Ok(()));
        ending
            .join()
            .expect("the ending thread")
            .expect("the teardown ends both operations");
        let after = read(&registry);
        assert_eq!(ended(&after), 2);
        assert_eq!(after.feed_rows, 2);
    }

    /// Two ends of one registry are written one after the other: the second
    /// one's snapshot is taken once the first is durable and holds it, so no
    /// snapshot written later lacks an end answered for earlier. The second
    /// end has reached the writers' turn before the first one's write is
    /// answered: a second end that did not wait for its turn would be staged
    /// on the registry as it was before the first, and its snapshot would
    /// lack the first end.
    #[test]
    fn an_end_that_follows_another_is_written_after_it_and_holds_it() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let first = running(&registry, "a-first");
        let second = running(&registry, "b-second");
        let end = |op_id: &OperationId| {
            let registry = Arc::clone(&registry);
            let op_id = op_id.clone();
            move || registry.complete_operation(&op_id, done(&op_id))
        };
        let status_in = |snapshot: &PersistedOpsSnapshot, op_id: &OperationId| {
            snapshot
                .authority_state
                .operations
                .get(op_id)
                .map(|operation| operation.status)
        };

        let (ending_first, first_snapshot) = waiting_for_its_durable_write(&held, end(&first));
        assert_eq!(
            status_in(&first_snapshot, &second),
            Some(OperationStatus::Running)
        );
        let ending_second = waiting_for_its_turn(end(&second));

        held.answer(Ok(()));
        let second_snapshot = held.held();
        assert_eq!(
            status_in(&second_snapshot, &first),
            Some(OperationStatus::Completed),
            "the second end's snapshot holds the first end"
        );
        assert_eq!(
            status_in(&second_snapshot, &second),
            Some(OperationStatus::Completed)
        );
        held.answer(Ok(()));
        for ending in [ending_first, ending_second] {
            ending
                .join()
                .expect("the ending thread")
                .expect("the end is durable");
        }
        assert_eq!(read(&registry).feed_rows, 2);
    }

    /// An end whose write the store refuses is put back, and the end that
    /// waited for its turn behind it is written without it: a refused end
    /// does not become durable through a later snapshot.
    #[test]
    fn an_end_that_follows_a_refused_one_is_written_without_it() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let first = running(&registry, "a-first");
        let second = running(&registry, "b-second");
        let end = |op_id: &OperationId| {
            let registry = Arc::clone(&registry);
            let op_id = op_id.clone();
            move || registry.complete_operation(&op_id, done(&op_id))
        };
        let status_in = |snapshot: &PersistedOpsSnapshot, op_id: &OperationId| {
            snapshot
                .authority_state
                .operations
                .get(op_id)
                .map(|operation| operation.status)
        };

        let (ending_first, _) = waiting_for_its_durable_write(&held, end(&first));
        let ending_second = waiting_for_its_turn(end(&second));

        held.answer(Err(OpsLifecycleError::Internal(
            "injected persistence failure".into(),
        )));
        let second_snapshot = held.held();
        assert_eq!(
            status_in(&second_snapshot, &first),
            Some(OperationStatus::Running),
            "the second end's snapshot does not hold the refused end"
        );
        assert_eq!(
            status_in(&second_snapshot, &second),
            Some(OperationStatus::Completed)
        );
        held.answer(Ok(()));
        ending_first
            .join()
            .expect("the ending thread")
            .expect_err("the refused write refuses the first end");
        ending_second
            .join()
            .expect("the ending thread")
            .expect("the second end is durable");
        let after = read(&registry);
        assert_eq!(
            after.listed,
            vec![OperationStatus::Running, OperationStatus::Completed]
        );
        assert_eq!(after.feed_rows, 1);
    }

    /// An export of the registry for persistence takes the writers' turn:
    /// it is not answered while an end waits for its durable write, and once
    /// that write is answered it holds the end. An export captured in
    /// between, and written by its caller after the end's snapshot, would
    /// take the end back out of the stored state.
    #[test]
    fn an_export_for_persistence_waits_for_the_write_in_flight() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let op_id = running(&registry, "ends-before-the-export");
        let (ending, _) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            let op_id = op_id.clone();
            move || registry.complete_operation(&op_id, done(&op_id))
        });

        let (asking_tx, asking_rx) = std::sync::mpsc::channel();
        let (exported_tx, exported_rx) = std::sync::mpsc::channel();
        let exporting = std::thread::spawn({
            let registry = Arc::clone(&registry);
            move || {
                let _ = asking_tx.send(());
                let _ = exported_tx.send(registry.capture_persistence_snapshot(
                    meerkat_core::RuntimeEpochId::new(),
                    &meerkat_core::EpochCursorState::new(),
                ));
            }
        });
        asking_rx
            .recv_timeout(ROW_BOUND)
            .expect("the exporting thread asks");
        assert!(
            exported_rx
                .recv_timeout(std::time::Duration::from_millis(200))
                .is_err(),
            "the export must wait for the end whose write is in flight"
        );

        held.answer(Ok(()));
        ending
            .join()
            .expect("the ending thread")
            .expect("the end is durable");
        let exported = exported_rx
            .recv_timeout(ROW_BOUND)
            .expect("the export answers once the write is answered")
            .expect("the export");
        exporting.join().expect("the exporting thread");
        assert_eq!(
            exported
                .authority_state
                .operations
                .get(&op_id)
                .map(|operation| operation.status),
            Some(OperationStatus::Completed),
            "the export holds the end whose write was in flight"
        );
    }

    /// A persistence worker that goes away while an end waits for it: it
    /// took the end's snapshot and ended without an answer. The end is
    /// refused and the registry is as it was. So is an end asked for after
    /// the worker is gone, whose snapshot cannot be handed over at all. The
    /// writers' turn is free after each: the next writer is not kept
    /// waiting.
    #[test]
    fn an_end_whose_persistence_worker_goes_away_is_refused_and_frees_the_turn() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (tx, mut rx) =
            crate::tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let op_id = running(&registry, "its-worker-goes");
        let before = read(&registry);
        let worker = std::thread::spawn(move || {
            // The end's snapshot, the only one that waits for an answer:
            // taken and let go unanswered, and the channel with it.
            let unanswered = loop {
                let request = rx.blocking_recv().expect("the end's snapshot");
                let ends = request
                    .snapshot()
                    .authority_state
                    .operations
                    .values()
                    .any(|operation| operation.status == OperationStatus::Completed);
                if ends {
                    break request;
                }
                request.complete(Ok(()));
            };
            drop(unanswered);
        });

        let refused = registry
            .complete_operation(&op_id, done(&op_id))
            .expect_err("an end whose snapshot is never answered is refused");
        worker.join().expect("the worker");
        assert!(
            matches!(&refused, OpsLifecycleError::Internal(message) if message.contains("dropped terminal snapshot")),
            "{refused:?}"
        );
        assert_eq!(read(&registry), before, "the registry is as it was");

        let refused = registry
            .complete_operation(&op_id, done(&op_id))
            .expect_err("an end whose snapshot cannot be handed over is refused");
        assert!(
            matches!(&refused, OpsLifecycleError::Internal(message) if message.contains("channel closed")),
            "{refused:?}"
        );
        assert_eq!(read(&registry), before, "the registry is as it was");

        let after_a_later_writer = read_within_the_bound("a writer that follows both refusals", {
            let registry = Arc::clone(&registry);
            move || {
                running(&registry, "registered-after");
                read(&registry)
            }
        });
        assert_eq!(
            after_a_later_writer.listed.len(),
            2,
            "the writers' turn is free: a later writer registered its operation"
        );
    }

    /// A transition that waits for its durable write on a worker of a
    /// multi-thread runtime must not keep, behind that worker, the task the
    /// store's answer waits for.
    ///
    /// The store is the host store adapter. Its snapshot write takes the
    /// runtime's scope, as every call of that runtime does, and a scope is
    /// handed to the call that queued for it at the moment its holder lets
    /// go. Here the task that ends the operation lets go of the scope as its
    /// last act before the end (its own store call of the runtime ends), and
    /// another store call of the same runtime, made from a task of the same
    /// tokio runtime, was queued for it. That task is woken on the worker
    /// that then waits for the durable write. A task woken on a worker goes
    /// to that worker's LIFO slot, which no other worker takes from: with the
    /// worker held by the wait, the scope's new holder never runs, the
    /// persistence worker waits for the scope, and the wait never ends,
    /// while the runtime's other worker is idle.
    #[test]
    fn a_durable_write_waited_for_on_a_runtime_worker_lets_the_queued_store_call_run() {
        use crate::store::RuntimeStore;
        use crate::store::spi::{
            RUNTIME_FAMILY, ScopeId, SpiRealm, SpiRealmConfig, SpiRuntimeStore,
        };

        let runtime = crate::tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("caller runtime");
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        runtime.spawn(async move {
            let host = Arc::new(crate::store::spi::test_host::TestHost::new());
            let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
                .await
                .expect("realm opens");
            let store = Arc::new(
                SpiRuntimeStore::open(Arc::clone(&realm))
                    .await
                    .expect("store opens"),
            );
            let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new());

            // The registry and its persistence worker, as production wires
            // them: the worker on a thread and a runtime of its own, writing
            // every snapshot through the store.
            let registry = RuntimeOpsLifecycleRegistry::new();
            let (tx, mut rx) =
                crate::tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
            registry.set_persistence_channel(
                tx,
                meerkat_core::RuntimeEpochId::new(),
                Arc::new(meerkat_core::EpochCursorState::new()),
            );
            std::thread::spawn({
                let store = Arc::clone(&store);
                let runtime_id = runtime_id.clone();
                move || {
                    let worker = crate::tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("worker runtime");
                    worker.block_on(async move {
                        while let Some(request) = rx.recv().await {
                            let result = RuntimeStore::persist_ops_lifecycle(
                                store.as_ref(),
                                &runtime_id,
                                request.snapshot(),
                            )
                            .await
                            .map_err(|error| OpsLifecycleError::Internal(error.to_string()));
                            request.complete(result);
                        }
                    });
                }
            });
            let op_id = running(&registry, "ends-behind-a-queued-store-call");

            // From a poll of its own, whatever the setup above did: a worker
            // stops using its LIFO slot after a few tasks in a row from it,
            // and a task that yields is polled next from the run queue.
            crate::tokio::task::yield_now().await;

            // This task's own store call of the runtime, about to end: it
            // holds the runtime's scope.
            let scope = ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone());
            let own_call = realm.lock_scopes(std::slice::from_ref(&scope)).await;
            // Another store call of the same runtime, from a task of this
            // tokio runtime. It tells this task that it started and, in the
            // same poll, queues for the scope: when this task runs again,
            // the call is queued.
            let record = crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(
                crate::input_state::StoredInputState::new_accepted(
                    meerkat_core::lifecycle::InputId::new(),
                ),
            )
            .expect("machine snapshot");
            let (started_tx, started_rx) = crate::tokio::sync::oneshot::channel();
            let queued = crate::tokio::spawn({
                let store = Arc::clone(&store);
                let runtime_id = runtime_id.clone();
                async move {
                    let _ = started_tx.send(());
                    RuntimeStore::persist_input_state(store.as_ref(), &runtime_id, &record).await
                }
            });
            started_rx.await.expect("the queued store call starts");

            // The own call ends: the scope is handed to the queued call and
            // its task is woken on this worker. This task goes on to the
            // operation's end without yielding.
            drop(own_call);
            registry
                .complete_operation(&op_id, done(&op_id))
                .expect("the end is durable");
            queued
                .await
                .expect("the queued store call's task")
                .expect("the queued store call lands");
            let _ = done_tx.send(());
        });
        let ended = done_rx.recv_timeout(ROW_BOUND);
        // A worker still held by the wait would hold a plain drop for good.
        runtime.shutdown_background();
        ended.expect(
            "the operation's end must not wait for a store call whose task is queued behind the worker that waits",
        );
    }

    /// A writer that finds the writers' turn taken waits for it as it would
    /// wait for its own write: on a worker of a runtime this crate builds
    /// the worker is handed back. Here the turn is held by an end that
    /// waits for its durable write, and the store's answers come from a
    /// task of the waiting writer's own runtime, which has one worker.
    #[test]
    fn a_writer_that_waits_for_its_turn_on_a_runtime_worker_hands_the_worker_back() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let first = running(&registry, "holds-the-turn");
        let second = running(&registry, "waits-for-the-turn");
        let (ending_first, _) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            let first = first.clone();
            move || registry.complete_operation(&first, done(&first))
        });

        let runtime = crate::tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .on_thread_start(crate::worker_wait::mark_own_runtime_thread)
            .enable_all()
            .build()
            .expect("caller runtime");
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn({
            let registry = Arc::clone(&registry);
            async move {
                // The store's answers to both writes. This task runs only
                // once the task below has let the runtime's one worker go.
                drop(crate::tokio::spawn(async move {
                    held.answer(Ok(()));
                    held.answer(Ok(()));
                }));
                let _ = done_tx.send(registry.complete_operation(&second, done(&second)));
            }
        });
        let ended = done_rx.recv_timeout(ROW_BOUND);
        // A worker still held by the wait would hold a plain drop for good.
        runtime.shutdown_background();
        ended
            .expect("a writer that waits for its turn must not keep its runtime's worker")
            .expect("the second end is durable");
        ending_first
            .join()
            .expect("the ending thread")
            .expect("the first end is durable");
        assert_eq!(read(&registry).feed_rows, 2);
    }

    /// The same wait on a runtime whose threads carry no mark, with a task
    /// in the waiting worker's slot. An operation's end holds the writers'
    /// turn while it waits for its durable write. A task wakes another task
    /// on its own worker, which puts that task in the worker's slot, and
    /// goes on in the same poll to advance the agent-applied cursor, as an
    /// agent does at a model-call boundary: it waits for its turn on the
    /// worker. The task in the slot runs meanwhile, on the runtime's other
    /// worker, before the turn is given.
    #[test]
    fn a_cursor_advance_that_waits_for_its_turn_on_an_unmarked_worker_lets_the_slots_task_run() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        // An end that is durable already: what the cursor advances to.
        let told = running(&registry, "told");
        held.written(|| registry.complete_operation(&told, done(&told)))
            .expect("the end is durable");
        let seq = registry.completion_feed_handle().list_since(0).entries[0].seq;
        // The end that holds the turn.
        let holds = running(&registry, "holds-the-turn");
        let (ending, _) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            let holds = holds.clone();
            move || registry.complete_operation(&holds, done(&holds))
        });

        let runtime = crate::tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("caller runtime");
        let (slot_ran_tx, slot_ran) = std::sync::mpsc::channel();
        let (advanced_tx, advanced) = std::sync::mpsc::channel();
        runtime.spawn({
            let registry = Arc::clone(&registry);
            async move {
                // From a poll of its own: a task that yields is polled next
                // from the run queue, and its worker uses its slot again.
                crate::tokio::task::yield_now().await;
                // Woken on this worker: it takes this worker's slot.
                drop(crate::tokio::spawn(async move {
                    let _ = slot_ran_tx.send(());
                }));
                // The same poll goes on to the cursor. The turn is taken.
                let _ = advanced_tx.send(registry.advance_completion_cursor(
                    CompletionCursorConsumer::AgentApplied,
                    seq,
                    None,
                ));
            }
        });
        let slots_task = slot_ran.recv_timeout(ROW_BOUND);
        let advanced_meanwhile = advanced.try_recv().is_ok();
        held.answer(Ok(()));
        let advance = advanced.recv_timeout(ROW_BOUND);
        // A worker still held by the wait would hold a plain drop for good.
        runtime.shutdown_background();
        slots_task.expect(
            "the task in the slot of a worker that waits for the writers' turn must run while it waits",
        );
        assert!(
            !advanced_meanwhile,
            "the advance was given the turn while the end in front of it waited for the store"
        );
        assert_eq!(
            advance.expect("the advance answers once the turn is free"),
            Ok(seq)
        );
        ending
            .join()
            .expect("the ending thread")
            .expect("the end is durable");
    }

    /// A writer's turn lasts as long as a store write only in a registry
    /// that hands its snapshots to a persistence worker: from the moment a
    /// channel is installed until the owner's retirement takes it away. A
    /// wait for the turn of a registry without one is a wait for a section
    /// in memory, and is not told as a wait for a store write on a runtime
    /// that cannot hand a worker back.
    #[test]
    fn a_turn_lasts_as_long_as_a_store_write_only_while_the_registry_persists() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        assert!(!registry.turns_last_as_long_as_a_store_write());

        let _held = HeldPersistence::wire(&registry);
        assert!(registry.turns_last_as_long_as_a_store_write());

        // No operation is live, so the retirement writes nothing.
        registry
            .retire_owner_for_unregister("the owner unregisters".into())
            .expect("the owner retires");
        assert!(!registry.turns_last_as_long_as_a_store_write());
    }

    /// A host that builds its own multi-thread runtime passes
    /// `host_stack::mark_runtime_thread` as the runtime's thread-start hook,
    /// and a wait on that runtime then hands its worker back as on a runtime
    /// of this crate. The runtime here has one worker, and the store's
    /// answer comes from a task of that runtime: without the mark the wait
    /// keeps the one worker and the answer never comes.
    #[test]
    fn an_end_made_on_a_host_built_runtime_with_the_exported_mark_hands_the_worker_back() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let op_id = running(&registry, "ends-on-a-host-runtime");

        let runtime = crate::tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .on_thread_start(crate::host_stack::mark_runtime_thread)
            .enable_all()
            .build()
            .expect("host runtime");
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn({
            let registry = Arc::clone(&registry);
            async move {
                // The store's answer. This task runs only once the task
                // below has let the runtime's one worker go.
                drop(crate::tokio::spawn(async move {
                    held.answer(Ok(()));
                }));
                let _ = done_tx.send(registry.complete_operation(&op_id, done(&op_id)));
            }
        });
        let ended = done_rx.recv_timeout(ROW_BOUND);
        // A worker still held by the wait would hold a plain drop for good.
        runtime.shutdown_background();
        ended
            .expect("an end made on a marked host runtime must not keep that runtime's worker")
            .expect("the end is durable");
        assert_eq!(read(&registry).feed_rows, 1);
    }

    /// The same on a host-built runtime with ONE worker and the real host
    /// store adapter: a host with one CPU that builds its own runtime. One
    /// durable wait is made on the worker, and what the snapshot write waits
    /// for is the runtime's scope, held by a store call that a task of this
    /// runtime made and that is handed the scope as the waiting task lets go
    /// of it. Only this runtime can run that store call's tasks. With the
    /// exported mark the wait hands the worker back and they run; without it
    /// the one worker stays in the wait and the store never answers.
    #[test]
    fn a_durable_write_waited_for_on_a_one_worker_host_runtime_lets_its_store_task_complete() {
        use crate::store::RuntimeStore;
        use crate::store::spi::{
            RUNTIME_FAMILY, ScopeId, SpiRealm, SpiRealmConfig, SpiRuntimeStore,
        };

        let runtime = crate::tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .on_thread_start(crate::host_stack::mark_runtime_thread)
            .enable_all()
            .build()
            .expect("host runtime");
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        runtime.spawn(async move {
            let host = Arc::new(crate::store::spi::test_host::TestHost::new());
            let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
                .await
                .expect("realm opens");
            let store = Arc::new(
                SpiRuntimeStore::open(Arc::clone(&realm))
                    .await
                    .expect("store opens"),
            );
            let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new());

            // The registry and its persistence worker, as production wires
            // them: the worker on a thread and a runtime of its own, writing
            // every snapshot through the store.
            let registry = RuntimeOpsLifecycleRegistry::new();
            let (tx, mut rx) =
                crate::tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
            registry.set_persistence_channel(
                tx,
                meerkat_core::RuntimeEpochId::new(),
                Arc::new(meerkat_core::EpochCursorState::new()),
            );
            std::thread::spawn({
                let store = Arc::clone(&store);
                let runtime_id = runtime_id.clone();
                move || {
                    let worker = crate::tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("worker runtime");
                    worker.block_on(async move {
                        while let Some(request) = rx.recv().await {
                            let result = RuntimeStore::persist_ops_lifecycle(
                                store.as_ref(),
                                &runtime_id,
                                request.snapshot(),
                            )
                            .await
                            .map_err(|error| OpsLifecycleError::Internal(error.to_string()));
                            request.complete(result);
                        }
                    });
                }
            });
            let op_id = running(&registry, "ends-on-a-one-worker-host-runtime");

            // This task's own store call of the runtime, about to end: it
            // holds the runtime's scope. Another store call of the same
            // runtime, from a task of this runtime, queues for it.
            let scope = ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone());
            let own_call = realm.lock_scopes(std::slice::from_ref(&scope)).await;
            let record = crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(
                crate::input_state::StoredInputState::new_accepted(
                    meerkat_core::lifecycle::InputId::new(),
                ),
            )
            .expect("machine snapshot");
            let (started_tx, started_rx) = crate::tokio::sync::oneshot::channel();
            let queued = crate::tokio::spawn({
                let store = Arc::clone(&store);
                let runtime_id = runtime_id.clone();
                async move {
                    let _ = started_tx.send(());
                    RuntimeStore::persist_input_state(store.as_ref(), &runtime_id, &record).await
                }
            });
            started_rx.await.expect("the queued store call starts");

            // The own call ends: the scope is handed to the queued call.
            // This task goes on to the operation's end without yielding.
            drop(own_call);
            registry
                .complete_operation(&op_id, done(&op_id))
                .expect("the end is durable");
            queued
                .await
                .expect("the queued store call's task")
                .expect("the queued store call lands");
            let _ = done_tx.send(());
        });
        let ended = done_rx.recv_timeout(ROW_BOUND);
        // A worker still held by the wait would hold a plain drop for good.
        runtime.shutdown_background();
        ended.expect(
            "a durable wait on a one-worker host runtime that carries the mark must let that runtime's store task complete",
        );
    }

    /// How long a terminal transition takes, measured: the transition's own
    /// duration, with a persistence worker on its own thread writing every
    /// snapshot through `store`, as in production. The transition takes the
    /// registry's lock, captures the snapshot and hands it to the worker,
    /// lets the lock go while it waits for the store's answer, and takes
    /// the lock again to commit. The snapshot grows with every round (ended
    /// operations are kept), so the later rounds are the longer ones.
    ///
    /// The quiescence read waits for the registry's lock up to a bound
    /// (`OPERATIONS_REGISTRY_READ_WAIT`); the figures printed here, which
    /// include the store's write, are what that bound was chosen from.
    /// Nothing is asserted on them: a slow host makes a read answer "could
    /// not be read", never a wrong word.
    fn measure_terminal_persist_hold<S>(label: &str, make_store: impl FnOnce() -> S)
    where
        S: crate::store::RuntimeStore + 'static,
    {
        const ROUNDS: usize = 200;
        let store = Arc::new(make_store());
        let registry = RuntimeOpsLifecycleRegistry::new();
        let (tx, mut rx) =
            crate::tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(&SessionId::new());
        let worker = std::thread::spawn(move || {
            let worker = crate::tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("worker runtime");
            worker.block_on(async move {
                while let Some(request) = rx.recv().await {
                    let result = crate::store::RuntimeStore::persist_ops_lifecycle(
                        store.as_ref(),
                        &runtime_id,
                        request.snapshot(),
                    )
                    .await
                    .map_err(|error| OpsLifecycleError::Internal(error.to_string()));
                    request.complete(result);
                }
            });
        });

        let mut holds = Vec::with_capacity(ROUNDS);
        for round in 0..ROUNDS {
            let spec = background_spec(&format!("measured-{round}"));
            let op_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&op_id).unwrap();
            let started = std::time::Instant::now();
            registry
                .complete_operation(
                    &op_id,
                    OperationResult {
                        id: op_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .expect("durable terminal transition");
            holds.push(started.elapsed());
        }
        drop(registry);
        worker.join().expect("persistence worker");

        // The snapshot holds every operation kept so far, so the first
        // rounds (a registry with few operations) and the last ones (about
        // two hundred) are told apart.
        fn median_and_longest(
            holds: &[std::time::Duration],
        ) -> (std::time::Duration, std::time::Duration) {
            let mut sorted = holds.to_vec();
            sorted.sort_unstable();
            (
                sorted.get(sorted.len() / 2).copied().unwrap_or_default(),
                sorted.last().copied().unwrap_or_default(),
            )
        }
        let (first_median, first_longest) = median_and_longest(holds.get(..20).unwrap_or_default());
        let (last_median, last_longest) =
            median_and_longest(holds.get(ROUNDS - 20..).unwrap_or_default());
        let (median, longest) = median_and_longest(&holds);
        eprintln!(
            "ROW the hold of a terminal persist, {label}: transitions 1 to 20: median {first_median:?}, longest {first_longest:?}; transitions {} to {ROUNDS}: median {last_median:?}, longest {last_longest:?}; all {ROUNDS}: median {median:?}, longest {longest:?}",
            ROUNDS - 19,
        );
    }

    #[test]
    fn the_hold_of_a_terminal_persist_is_measured_on_the_in_memory_store() {
        measure_terminal_persist_hold("in-memory store", crate::store::InMemoryRuntimeStore::new);
    }

    #[cfg(feature = "sqlite-store")]
    #[test]
    fn the_hold_of_a_terminal_persist_is_measured_on_the_sqlite_store() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("runtime.sqlite3");
        measure_terminal_persist_hold("SQLite store", move || {
            crate::store::SqliteRuntimeStore::new(path).expect("sqlite runtime store")
        });
    }

    #[tokio::test]
    async fn terminal_transition_rolls_back_publication_when_persistence_fails() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let worker = std::thread::spawn(move || {
            let request = rx.blocking_recv().expect("persistence request");
            let _ = request.result_tx.send(Err(OpsLifecycleError::Internal(
                "injected persistence failure".to_string(),
            )));
        });

        let spec = background_spec("feed-after-persist");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        let watch = registry.register_watcher(&op_id).unwrap();

        let err = registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect_err("persistence failure must fail the terminal transition");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("injected persistence failure")),
            "unexpected persistence error: {err:?}"
        );
        worker.join().expect("persistence worker");

        let feed = registry.completion_feed_handle();
        let batch = feed.list_since(0);
        assert!(
            batch.entries.is_empty(),
            "completion feed must not publish entries before durable snapshot success"
        );
        assert_eq!(batch.watermark, 0);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), watch)
                .await
                .is_err(),
            "watchers must not resolve before durable terminal snapshot success"
        );
        assert_eq!(
            registry.snapshot(&op_id).unwrap().unwrap().status,
            OperationStatus::Running,
            "failed persistence must roll the generated terminal transition back"
        );

        let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let worker = std::thread::spawn(move || {
            let request = rx.blocking_recv().expect("second persistence request");
            let _ = request.result_tx.send(Ok(()));
        });
        registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect("rolled-back terminal transition should remain retryable");
        worker.join().expect("second persistence worker");

        let batch = feed.list_since(0);
        assert_eq!(batch.entries.len(), 1);
        assert_eq!(batch.entries[0].operation_id, op_id);
    }

    /// Only the runtime-injected completion cursor's advance is written
    /// durably. An injected continuation is durable before its cursor moves;
    /// the agent-applied cursor moves at the agent's model-call boundary,
    /// before the notice it applied is committed with its round, so a crash
    /// after that boundary must present the completion again: its advance
    /// writes no snapshot, and the injected advance writes one carrying its
    /// cursor.
    #[tokio::test]
    async fn only_the_injected_completion_cursor_advance_is_persisted() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let persisted = Arc::new(std::sync::Mutex::new(Vec::<PersistedOpsSnapshot>::new()));
        let recorded = Arc::clone(&persisted);
        // Answers every persistence request; it ends when the registry's
        // sender is dropped.
        std::thread::spawn(move || {
            while let Some(request) = rx.blocking_recv() {
                recorded
                    .lock()
                    .expect("recorded snapshots")
                    .push(request.snapshot().clone());
                request.complete(Ok(()));
            }
        });

        let spec = background_spec("cursor-persistence");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect("the completion is durable");
        let seq = registry.completion_feed_handle().list_since(0).entries[0].seq;
        let written = || persisted.lock().expect("recorded snapshots").len();
        let before = written();

        registry
            .advance_completion_cursor(CompletionCursorConsumer::AgentApplied, seq, None)
            .expect("the agent-applied cursor advances");
        assert_eq!(
            written(),
            before,
            "the agent-applied advance writes no snapshot"
        );

        registry
            .advance_completion_cursor(CompletionCursorConsumer::RuntimeInjected, seq, None)
            .expect("the injected cursor advances");
        let snapshots = persisted.lock().expect("recorded snapshots").clone();
        assert_eq!(
            snapshots.len(),
            before + 1,
            "the injected advance writes one snapshot"
        );
        assert_eq!(
            snapshots
                .last()
                .map(|snapshot| snapshot.cursors.runtime_last_injected_seq),
            Some(seq),
            "the written snapshot carries the injected cursor"
        );
    }

    /// A snapshot is written at every operation's end, also while a run is
    /// in flight. An end a boundary of that run placed in a request is
    /// carried, not taken: the snapshot holds the agent-applied cursor as
    /// completed runs left it, so a host that stops before the run commits
    /// reads the end as not taken and tells it again. Once the carrying run
    /// has committed as completed, the next snapshot holds the end as taken.
    #[tokio::test]
    async fn a_snapshot_taken_while_a_run_carries_holds_the_committed_cursor_only() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let persisted = Arc::new(std::sync::Mutex::new(Vec::<PersistedOpsSnapshot>::new()));
        let recorded = Arc::clone(&persisted);
        // Answers every persistence request; it ends when the registry's
        // sender is dropped.
        std::thread::spawn(move || {
            while let Some(request) = rx.blocking_recv() {
                recorded
                    .lock()
                    .expect("recorded snapshots")
                    .push(request.snapshot().clone());
                request.complete(Ok(()));
            }
        });
        // One background operation ends: its completion's feed sequence.
        let end_one = |name: &str| {
            let spec = background_spec(name);
            let op_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&op_id).unwrap();
            registry
                .complete_operation(
                    &op_id,
                    OperationResult {
                        id: op_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .expect("the completion is durable");
            registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .iter()
                .find(|entry| entry.operation_id == op_id)
                .map(|entry| entry.seq)
                .expect("the completion is in the feed")
        };
        let last_written_agent_cursor = || {
            persisted
                .lock()
                .expect("recorded snapshots")
                .last()
                .map(|snapshot| snapshot.cursors.agent_applied_cursor)
        };

        let told = end_one("told-in-the-running-turn");
        let run = RunId::new();
        // The running turn's boundary places the end in a request.
        registry
            .carry_completion_cursor(&run, told)
            .expect("the boundary carries the end");

        // Another operation ends while that run is in flight: its terminal
        // transition writes a snapshot.
        let later = end_one("ends-while-the-run-is-in-flight");
        assert!(later > told);
        assert_eq!(
            last_written_agent_cursor(),
            Some(0),
            "a snapshot written while the run carries holds no end as taken"
        );

        // The run commits as completed: the end it carried is taken, and
        // the next snapshot says so.
        assert_eq!(
            registry
                .commit_carried_completions(&run, None)
                .expect("the commit is answered"),
            Some(told)
        );
        end_one("ends-after-the-commit");
        assert_eq!(
            last_written_agent_cursor(),
            Some(told),
            "the snapshot after the commit holds the committed telling"
        );
    }

    /// A host that stops while a run carries an end starts again from the
    /// snapshot the row above shows. The registry recovered from it answers
    /// the first run after the start that nothing above the committed
    /// cursor is taken, and its feed lists the end to that run: the end is
    /// told again. The carry itself is not stored; it is one process's fact.
    #[tokio::test]
    async fn a_registry_recovered_from_a_snapshot_taken_while_a_run_carried_lists_the_end_again() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let persisted = Arc::new(std::sync::Mutex::new(Vec::<PersistedOpsSnapshot>::new()));
        let recorded = Arc::clone(&persisted);
        std::thread::spawn(move || {
            while let Some(request) = rx.blocking_recv() {
                recorded
                    .lock()
                    .expect("recorded snapshots")
                    .push(request.snapshot().clone());
                request.complete(Ok(()));
            }
        });
        let end_one = |name: &str| {
            let spec = background_spec(name);
            let op_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&op_id).unwrap();
            registry
                .complete_operation(
                    &op_id,
                    OperationResult {
                        id: op_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .expect("the completion is durable");
            registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .iter()
                .find(|entry| entry.operation_id == op_id)
                .map(|entry| entry.seq)
                .expect("the completion is in the feed")
        };

        let told = end_one("told-in-the-running-turn");
        let run = RunId::new();
        registry
            .carry_completion_cursor(&run, told)
            .expect("the boundary carries the end");
        // Another operation ends while that run is in flight: the snapshot
        // its terminal transition writes is the last one before the stop.
        let later = end_one("ends-while-the-run-is-in-flight");
        let at_the_stop = persisted
            .lock()
            .expect("recorded snapshots")
            .last()
            .cloned()
            .expect("a snapshot was written while the run carried");

        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(at_the_stop)
            .expect("the registry recovers from the snapshot");
        let first_run_after_the_start = RunId::new();
        let answer = recovered
            .classify_completion_told_through(&first_run_after_the_start)
            .expect("the recovered registry answers")
            .expect("the recovered registry holds cursor authority");
        assert_eq!(
            answer.cursor, 0,
            "the recovered registry holds an end as taken that no completed run took"
        );
        // The carry is not stored, so the recovered registry holds no fact
        // that the end was told before the stop: the first run is told it as
        // for the first time, and the boundary, which emits a host event for
        // every end above `first_told_after`, emits this end's event again.
        assert_eq!(
            answer.first_told_after, 0,
            "the recovered registry holds a telling that only the stopped process knew"
        );
        let listed: Vec<_> = recovered
            .completion_feed_handle()
            .list_since(answer.cursor)
            .entries
            .iter()
            .map(|entry| entry.seq)
            .collect();
        assert!(
            listed.contains(&told),
            "the first run after the start is not listed the end the stopped run carried: {listed:?}"
        );
        assert!(
            listed.contains(&later),
            "the end that came while the run was in flight is not listed: {listed:?}"
        );
    }

    /// What a settled end leaves behind. The commit of the run that carried
    /// an end writes the cursor it raised: the stored state holds the end as
    /// taken at once, not only when a later operation ends and writes the
    /// next snapshot. A host that stops right after the commit starts again
    /// from that state, and the registry recovered from it lists the settled
    /// end to no run: nothing of it is left for the next registration to
    /// tell again. A commit that takes nothing writes nothing.
    #[tokio::test]
    async fn a_completed_commit_writes_the_cursor_so_the_settled_end_is_told_to_no_later_registration()
     {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let persisted = Arc::new(std::sync::Mutex::new(Vec::<PersistedOpsSnapshot>::new()));
        let recorded = Arc::clone(&persisted);
        std::thread::spawn(move || {
            while let Some(request) = rx.blocking_recv() {
                recorded
                    .lock()
                    .expect("recorded snapshots")
                    .push(request.snapshot().clone());
                request.complete(Ok(()));
            }
        });
        let end_one = |name: &str| {
            let spec = background_spec(name);
            let op_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&op_id).unwrap();
            registry
                .complete_operation(
                    &op_id,
                    OperationResult {
                        id: op_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .expect("the completion is durable");
            registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .iter()
                .find(|entry| entry.operation_id == op_id)
                .map(|entry| entry.seq)
                .expect("the completion is in the feed")
        };
        let written = || persisted.lock().expect("recorded snapshots").len();

        // Two ends overlap: both are in the feed before any run takes one.
        let first = end_one("the-first-end");
        let second = end_one("the-second-end");
        assert!(second > first);
        let run = RunId::new();
        registry
            .carry_completion_cursor(&run, second)
            .expect("the boundary carries both ends");
        let before_commit = written();

        // A commit of a run that carries nothing takes nothing and writes
        // nothing.
        assert_eq!(
            registry
                .commit_carried_completions(&RunId::new(), None)
                .expect("the commit is answered"),
            None
        );
        assert_eq!(
            written(),
            before_commit,
            "a commit that took nothing wrote a snapshot"
        );

        // The carrying run commits as completed: both ends are taken, and
        // the stored state says so at once.
        assert_eq!(
            registry
                .commit_carried_completions(&run, None)
                .expect("the commit is answered"),
            Some(second)
        );
        let at_the_commit = persisted
            .lock()
            .expect("recorded snapshots")
            .last()
            .cloned()
            .expect("a snapshot was written");
        assert_eq!(
            at_the_commit.cursors.agent_applied_cursor, second,
            "the stored cursor does not hold the ends the completed run took"
        );
        assert_eq!(
            written(),
            before_commit + 1,
            "the taking commit wrote one snapshot"
        );

        // A registration that starts from that state tells neither end.
        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(at_the_commit)
            .expect("the registry recovers from the snapshot");
        let answer = recovered
            .classify_completion_told_through(&RunId::new())
            .expect("the recovered registry answers")
            .expect("the recovered registry holds cursor authority");
        assert_eq!(answer.cursor, second);
        let listed: Vec<_> = recovered
            .completion_feed_handle()
            .list_since(answer.cursor)
            .entries
            .iter()
            .map(|entry| entry.seq)
            .collect();
        assert!(
            listed.is_empty(),
            "the recovered registration lists a settled end again: {listed:?}"
        );
        assert!(
            !recovered
                .carried_completion_outstanding()
                .expect("the recovered registry answers"),
            "the recovered registration holds a settled end as owed"
        );
    }

    /// The registry's answer to the empty-resume verdict: an end a run
    /// carried is outstanding until that run commits as completed. Another
    /// run's commit takes nothing.
    #[test]
    fn the_registry_answers_a_carried_end_as_outstanding_until_its_run_commits() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let outstanding = || {
            registry
                .carried_completion_outstanding()
                .expect("the registry answers whether a carried end is outstanding")
        };
        assert!(!outstanding(), "nothing carried owes nothing");

        let carrying = RunId::new();
        registry
            .carry_completion_cursor(&carrying, 3)
            .expect("the boundary carries the end");
        assert!(outstanding(), "an end carried and not taken is owed");

        assert_eq!(
            registry
                .commit_carried_completions(&RunId::new(), None)
                .expect("the commit is answered"),
            None
        );
        assert!(outstanding(), "another run's commit takes nothing");

        assert_eq!(
            registry
                .commit_carried_completions(&carrying, None)
                .expect("the commit is answered"),
            Some(3)
        );
        assert!(!outstanding(), "the carrying run's commit settles the end");
    }

    /// How a [`ScopedJobEndLedger`] answers what it is asked.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum LedgerAnswers {
        /// One answer per operation, from its table of records.
        FromItsRecords,
        /// It cannot read its records: `Unreadable` to the read, `Unknown`
        /// to the claim, and no take is written.
        CannotRead,
        /// From its records, but one answer fewer than it was asked.
        OneShort,
    }

    /// A ledger of job end delivery over a table of records under one
    /// record scope. It keeps what it was asked, claimed and told.
    struct ScopedJobEndLedger {
        scope: &'static str,
        /// The job id it answers for every operation it holds a record of.
        job: &'static str,
        records: Vec<OperationId>,
        answers: LedgerAnswers,
        asked: std::sync::Mutex<Vec<Vec<OperationId>>>,
        claimed: std::sync::Mutex<Vec<OperationId>>,
        taken: std::sync::Mutex<Vec<OperationId>>,
    }

    impl ScopedJobEndLedger {
        fn new(scope: &'static str, job: &'static str, records: &[OperationId]) -> Arc<Self> {
            Self::answering(scope, job, records, LedgerAnswers::FromItsRecords)
        }

        fn answering(
            scope: &'static str,
            job: &'static str,
            records: &[OperationId],
            answers: LedgerAnswers,
        ) -> Arc<Self> {
            Arc::new(Self {
                scope,
                job,
                records: records.to_vec(),
                answers,
                asked: std::sync::Mutex::new(Vec::new()),
                claimed: std::sync::Mutex::new(Vec::new()),
                taken: std::sync::Mutex::new(Vec::new()),
            })
        }

        fn asked(&self) -> Vec<Vec<OperationId>> {
            self.asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }

        fn taken(&self) -> Vec<OperationId> {
            self.taken
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    #[async_trait::async_trait]
    impl meerkat_core::ops_lifecycle::JobEndDeliveryLedger for ScopedJobEndLedger {
        async fn durable_jobs_behind(
            &self,
            operations: &[OperationId],
        ) -> Vec<meerkat_core::ops_lifecycle::DurableJobBehind> {
            use meerkat_core::ops_lifecycle::DurableJobBehind;
            self.asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(operations.to_vec());
            let mut answers: Vec<DurableJobBehind> = operations
                .iter()
                .map(|operation| {
                    if self.answers == LedgerAnswers::CannotRead {
                        DurableJobBehind::Unreadable
                    } else if self.records.contains(operation) {
                        DurableJobBehind::Job(self.job.to_string())
                    } else {
                        DurableJobBehind::NoRecord
                    }
                })
                .collect();
            if self.answers == LedgerAnswers::OneShort {
                answers.pop();
            }
            answers
        }

        async fn claim_end_host_events(
            &self,
            operations: &[OperationId],
        ) -> Vec<meerkat_core::ops_lifecycle::EndHostEventClaim> {
            use meerkat_core::ops_lifecycle::EndHostEventClaim;
            let mut claimed = self
                .claimed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut claims: Vec<EndHostEventClaim> = operations
                .iter()
                .map(|operation| {
                    if self.answers == LedgerAnswers::CannotRead {
                        EndHostEventClaim::Unknown
                    } else if !self.records.contains(operation) {
                        EndHostEventClaim::NoRecord
                    } else if claimed.contains(operation) {
                        EndHostEventClaim::RecordedBefore
                    } else {
                        claimed.push(operation.clone());
                        EndHostEventClaim::RecordedNow
                    }
                })
                .collect();
            if self.answers == LedgerAnswers::OneShort {
                claims.pop();
            }
            claims
        }

        async fn record_ends_taken(&self, operations: &[OperationId]) {
            if self.answers == LedgerAnswers::CannotRead {
                return;
            }
            self.taken
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend(
                    operations
                        .iter()
                        .filter(|operation| self.records.contains(operation))
                        .cloned(),
                );
        }

        fn record_scope(&self) -> String {
            self.scope.to_string()
        }
    }

    /// Two owners of durable job records serve one session under different
    /// record scopes: the session's tools under the realm of the session's
    /// build, a host's own job route under the host's realm. Both install a
    /// ledger on the session's registry, the route's after the session's.
    /// The registry keeps both and asks both. An end is answered by the
    /// ledger that holds its record, whichever was installed later; its host
    /// event is claimed there, once; the take of a completed run is written
    /// there; an operation neither holds has no record.
    #[tokio::test]
    async fn ledgers_of_two_record_scopes_are_both_kept_and_the_one_holding_the_record_answers() {
        use meerkat_core::ops_lifecycle::{DurableJobBehind, EndHostEventClaim};
        let registry = RuntimeOpsLifecycleRegistry::new();
        let of_session = OperationId::new();
        let of_route = OperationId::new();
        let of_neither = OperationId::new();
        let session = ScopedJobEndLedger::new(
            "member-realm",
            "session-job",
            std::slice::from_ref(&of_session),
        );
        let route =
            ScopedJobEndLedger::new("host-realm", "route-job", std::slice::from_ref(&of_route));
        registry.install_job_end_delivery_ledger(session.clone());
        registry.install_job_end_delivery_ledger(route.clone());
        let ledger = registry
            .job_end_delivery_ledger()
            .expect("the registry holds the installed ledgers");
        let operations = [of_session.clone(), of_route.clone(), of_neither];

        assert_eq!(
            ledger.durable_jobs_behind(&operations).await,
            vec![
                DurableJobBehind::Job("session-job".to_string()),
                DurableJobBehind::Job("route-job".to_string()),
                DurableJobBehind::NoRecord,
            ],
            "each end is answered by the ledger that holds its record, and an operation neither holds by no record"
        );
        assert_eq!(
            ledger.claim_end_host_events(&operations).await,
            vec![
                EndHostEventClaim::RecordedNow,
                EndHostEventClaim::RecordedNow,
                EndHostEventClaim::NoRecord,
            ],
            "each end's host event is claimed at the ledger that holds its record"
        );
        assert_eq!(
            ledger.claim_end_host_events(&operations).await,
            vec![
                EndHostEventClaim::RecordedBefore,
                EndHostEventClaim::RecordedBefore,
                EndHostEventClaim::NoRecord,
            ],
            "a second claim finds each event recorded before"
        );
        ledger.record_ends_taken(&operations).await;
        assert_eq!(
            session.taken(),
            vec![of_session],
            "the take of the session's end is written by the session's ledger"
        );
        assert_eq!(
            route.taken(),
            vec![of_route],
            "the take of the route's end is written by the route's ledger"
        );
    }

    /// A later build of the session's tools installs its ledger under the
    /// record scope an earlier build used. The registry keeps one ledger of
    /// that scope, the last: the earlier one is asked nothing more. The
    /// ledger of another scope stays installed through it.
    #[tokio::test]
    async fn a_ledger_installed_under_a_record_scope_replaces_the_one_installed_under_it_before() {
        use meerkat_core::ops_lifecycle::DurableJobBehind;
        let registry = RuntimeOpsLifecycleRegistry::new();
        let of_session = OperationId::new();
        let of_route = OperationId::new();
        let earlier = ScopedJobEndLedger::new(
            "member-realm",
            "earlier-build",
            std::slice::from_ref(&of_session),
        );
        let later = ScopedJobEndLedger::new(
            "member-realm",
            "later-build",
            std::slice::from_ref(&of_session),
        );
        registry.install_job_end_delivery_ledger(earlier.clone());
        registry.install_job_end_delivery_ledger(later.clone());
        let ledger = registry
            .job_end_delivery_ledger()
            .expect("the registry holds a ledger");
        assert_eq!(
            ledger
                .durable_jobs_behind(std::slice::from_ref(&of_session))
                .await,
            vec![DurableJobBehind::Job("later-build".to_string())],
            "the ledger installed last under the scope answers"
        );
        assert!(
            earlier.asked().is_empty(),
            "the ledger the later one replaced was asked: {:?}",
            earlier.asked()
        );

        let route =
            ScopedJobEndLedger::new("host-realm", "route-job", std::slice::from_ref(&of_route));
        registry.install_job_end_delivery_ledger(route.clone());
        let rebuilt =
            ScopedJobEndLedger::new("member-realm", "rebuilt", std::slice::from_ref(&of_session));
        registry.install_job_end_delivery_ledger(rebuilt.clone());
        let ledger = registry
            .job_end_delivery_ledger()
            .expect("the registry holds the installed ledgers");
        assert_eq!(
            ledger
                .durable_jobs_behind(&[of_session.clone(), of_route.clone()])
                .await,
            vec![
                DurableJobBehind::Job("rebuilt".to_string()),
                DurableJobBehind::Job("route-job".to_string()),
            ],
            "the scope's last ledger answers its end, and the other scope's ledger still answers its own"
        );
        assert_eq!(
            later.asked().len(),
            1,
            "the ledger that was replaced was asked again: {:?}",
            later.asked()
        );
        assert!(earlier.asked().is_empty());
    }

    /// One of two ledgers on a registry cannot read its records. An end
    /// whose record the other holds is still answered, claimed and taken
    /// there, whichever of the two is asked first; and the holder, asked
    /// first, leaves the other unasked. An end neither can show to hold
    /// (the readable one holds no record of it, the other cannot say) reads
    /// as unreadable and is claimed as unknown: its event is not emitted on
    /// a guess, and no take is written for it.
    #[tokio::test]
    async fn a_ledger_that_cannot_read_leaves_an_end_to_the_ledger_that_holds_its_record() {
        use meerkat_core::ops_lifecycle::{DurableJobBehind, EndHostEventClaim};
        let held = OperationId::new();
        let held_by_none = OperationId::new();
        let operations = [held.clone(), held_by_none];

        // The ledger that cannot read is asked first.
        let registry = RuntimeOpsLifecycleRegistry::new();
        let blind = ScopedJobEndLedger::answering(
            "member-realm",
            "session-job",
            &[],
            LedgerAnswers::CannotRead,
        );
        let route = ScopedJobEndLedger::new("host-realm", "route-job", std::slice::from_ref(&held));
        registry.install_job_end_delivery_ledger(blind.clone());
        registry.install_job_end_delivery_ledger(route.clone());
        let ledger = registry
            .job_end_delivery_ledger()
            .expect("the registry holds the installed ledgers");
        assert_eq!(
            ledger.durable_jobs_behind(&operations).await,
            vec![
                DurableJobBehind::Job("route-job".to_string()),
                DurableJobBehind::Unreadable,
            ],
            "the holder answers its end after a ledger that could not read; an end no ledger shows to hold stays unreadable"
        );
        let claims = ledger.claim_end_host_events(&operations).await;
        assert_eq!(
            claims,
            vec![EndHostEventClaim::RecordedNow, EndHostEventClaim::Unknown],
            "the holder claims its end's event after a ledger that could not read; the other end's event stays unknown"
        );
        assert!(
            !claims[1].emits(),
            "an event no ledger could account for would be emitted on a guess"
        );
        ledger.record_ends_taken(&operations).await;
        assert_eq!(route.taken(), vec![held.clone()]);
        assert!(
            blind.taken().is_empty(),
            "a ledger that cannot read wrote a take"
        );

        // The holder is asked first: the other is not asked for its end.
        let registry = RuntimeOpsLifecycleRegistry::new();
        let route = ScopedJobEndLedger::new("host-realm", "route-job", std::slice::from_ref(&held));
        let blind = ScopedJobEndLedger::answering(
            "member-realm",
            "session-job",
            &[],
            LedgerAnswers::CannotRead,
        );
        registry.install_job_end_delivery_ledger(route.clone());
        registry.install_job_end_delivery_ledger(blind.clone());
        let ledger = registry
            .job_end_delivery_ledger()
            .expect("the registry holds the installed ledgers");
        assert_eq!(
            ledger
                .durable_jobs_behind(std::slice::from_ref(&held))
                .await,
            vec![DurableJobBehind::Job("route-job".to_string())]
        );
        assert!(
            blind.asked().is_empty(),
            "an end its holder answered was put to a second ledger: {:?}",
            blind.asked()
        );
    }

    /// A ledger answers for one operation fewer than it was asked. The
    /// combined ledger does not read the missing answer as "no record",
    /// which would emit the end's event: the end reads as unreadable and
    /// its event is claimed as unknown. The operations it did answer for
    /// keep their answers.
    #[tokio::test]
    async fn a_ledger_that_answers_for_fewer_operations_than_asked_is_not_read_as_no_record() {
        use meerkat_core::ops_lifecycle::{DurableJobBehind, EndHostEventClaim};
        let answered = OperationId::new();
        let unanswered = OperationId::new();
        let operations = [answered.clone(), unanswered.clone()];
        let registry = RuntimeOpsLifecycleRegistry::new();
        let short = ScopedJobEndLedger::answering(
            "member-realm",
            "session-job",
            &operations,
            LedgerAnswers::OneShort,
        );
        let route = ScopedJobEndLedger::new("host-realm", "route-job", &[]);
        registry.install_job_end_delivery_ledger(short);
        registry.install_job_end_delivery_ledger(route);
        let ledger = registry
            .job_end_delivery_ledger()
            .expect("the registry holds the installed ledgers");
        assert_eq!(
            ledger.durable_jobs_behind(&operations).await,
            vec![
                DurableJobBehind::Job("session-job".to_string()),
                DurableJobBehind::Unreadable,
            ],
            "an operation a ledger gave no answer for was read as holding no record"
        );
        let claims = ledger.claim_end_host_events(&operations).await;
        assert_eq!(
            claims,
            vec![EndHostEventClaim::RecordedNow, EndHostEventClaim::Unknown],
            "an operation a ledger gave no claim for was claimed as holding no record"
        );
        assert!(
            !claims[1].emits(),
            "the event of an end a ledger said nothing of would be emitted"
        );
    }

    /// A ledger of job end delivery that records what it is told was taken.
    #[derive(Default)]
    struct RecordingJobEndLedger {
        taken: std::sync::Mutex<Vec<OperationId>>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::ops_lifecycle::JobEndDeliveryLedger for RecordingJobEndLedger {
        async fn durable_jobs_behind(
            &self,
            operations: &[OperationId],
        ) -> Vec<meerkat_core::ops_lifecycle::DurableJobBehind> {
            operations
                .iter()
                .map(|_| meerkat_core::ops_lifecycle::DurableJobBehind::NoRecord)
                .collect()
        }

        async fn claim_end_host_events(
            &self,
            operations: &[OperationId],
        ) -> Vec<meerkat_core::ops_lifecycle::EndHostEventClaim> {
            operations
                .iter()
                .map(|_| meerkat_core::ops_lifecycle::EndHostEventClaim::RecordedNow)
                .collect()
        }

        async fn record_ends_taken(&self, operations: &[OperationId]) {
            self.taken
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend(operations.iter().cloned());
        }
    }

    /// The take names the ends a completed run took from the completion
    /// feed, between the cursor before the commit and the cursor after it.
    /// An end the feed's bounded window dropped between the two can no longer
    /// be named. The registry's commit still takes it, so this registration
    /// tells it to no later run; the ledger is not told that it was taken, so
    /// its durable record keeps it as taken by no completed run. What a
    /// registration built later does with such a record is the composition
    /// rows' rule (an end no record holds as taken is told again, with no
    /// second host event); this row holds the registry's and the ledger's
    /// side of it.
    #[tokio::test]
    async fn an_end_the_feed_window_dropped_before_the_commit_is_not_recorded_as_taken() {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 1,
            max_concurrent: None,
        });
        let ledger = Arc::new(RecordingJobEndLedger::default());
        registry.install_job_end_delivery_ledger(ledger.clone());
        let end_one = |label: &str| {
            let spec = background_spec(label);
            let operation_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&operation_id).unwrap();
            registry
                .complete_operation(
                    &operation_id,
                    OperationResult {
                        id: operation_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .unwrap();
            let seq = registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .iter()
                .find(|entry| entry.operation_id == operation_id)
                .map(|entry| entry.seq)
                .expect("the completion is in the feed");
            (operation_id, seq)
        };

        // A run's boundary tells the first end and carries it.
        let run = RunId::new();
        let (first_operation, first) = end_one("the-first-end");
        registry
            .carry_completion_cursor(&run, first)
            .expect("the boundary carries the first end");

        // The second end pushes the first out of the feed's window before
        // the run commits; the run's next boundary carries the second too.
        let (second_operation, second) = end_one("the-second-end");
        assert!(second > first);
        let window = registry.completion_feed_handle().list_since(0);
        assert_eq!(
            window.gap_after(0).map(|gap| gap.dropped_through),
            Some(first),
            "the first end is still in the feed's window"
        );
        registry
            .carry_completion_cursor(&run, second)
            .expect("the boundary carries the second end");

        // The run commits as completed.
        let taken_through =
            meerkat_core::ops_lifecycle::take_carried_completions(&registry, &run, None)
                .await
                .expect("the take is answered");
        assert_eq!(
            taken_through,
            Some(second),
            "the registry's commit takes both ends"
        );
        let recorded = ledger
            .taken
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(
            recorded,
            vec![second_operation],
            "the ledger was told of an end the take could not name, or not of the end it could"
        );
        assert!(
            !recorded.contains(&first_operation),
            "the dropped end was recorded as taken"
        );

        // This registration tells neither end to a later run.
        let answer = registry
            .classify_completion_told_through(&RunId::new())
            .expect("the registry answers")
            .expect("the registry holds cursor authority");
        assert_eq!(answer.cursor, second);
        assert!(
            !registry
                .carried_completion_outstanding()
                .expect("the registry answers"),
            "the registration holds a taken end as owed"
        );
    }

    #[test]
    fn bounded_completion_feed_reports_exact_evicted_cursor_gap() {
        let buffer = Arc::new(FeedBuffer::new(1));
        for seq in 1..=2 {
            let operation_id = OperationId::new();
            buffer.push(
                CompletionEntry {
                    seq,
                    operation_id: operation_id.clone(),
                    kind: OperationKind::BackgroundToolOp,
                    display_name: format!("completion-{seq}"),
                    terminal_outcome: OperationTerminalOutcome::Completed(OperationResult {
                        id: operation_id,
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    }),
                    completed_at_ms: None,
                },
                &[],
            );
        }
        let feed = RuntimeCompletionFeed {
            buffer,
            authority: std::sync::Weak::new(),
        };

        let batch = feed.list_since(0);
        assert_eq!(
            batch
                .entries
                .iter()
                .map(|entry| entry.seq)
                .collect::<Vec<_>>(),
            vec![2]
        );
        assert_eq!(
            batch.gap_after(0),
            Some(meerkat_core::completion_feed::CompletionFeedGap {
                requested_after_seq: 0,
                dropped_through: 1,
                watermark: 2,
            })
        );
        assert_eq!(
            batch.gap_after(1),
            None,
            "a cursor at the exact eviction boundary can read the retained suffix"
        );
    }

    #[test]
    fn runtime_completion_feed_rehydrates_evicted_obligation_from_generated_authority() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        {
            let state = registry.read_state().unwrap();
            let mut buffer = state
                .feed_buffer
                .inner
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            buffer.max_retained = 1;
        }

        for label in ["first", "second"] {
            let spec = background_spec(label);
            let operation_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&operation_id).unwrap();
            registry
                .complete_operation(
                    &operation_id,
                    OperationResult {
                        id: operation_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .unwrap();
        }

        let batch = registry.completion_feed_handle().list_since(0);
        assert_eq!(
            batch
                .entries
                .iter()
                .map(|entry| entry.seq)
                .collect::<Vec<_>>(),
            vec![1, 2],
            "the generated authority must reconstruct the evicted completion"
        );
        assert_eq!(
            batch.gap_after(0),
            None,
            "successful authority reconstruction closes the bounded projection gap"
        );
    }

    #[test]
    fn generated_and_projection_retention_expose_one_typed_gap() {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 1,
            max_concurrent: None,
        });
        for label in ["first", "second"] {
            let spec = background_spec(label);
            let operation_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&operation_id).unwrap();
            registry
                .complete_operation(
                    &operation_id,
                    OperationResult {
                        id: operation_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .unwrap();
        }

        let batch = registry.completion_feed_handle().list_since(0);
        assert_eq!(
            batch
                .entries
                .iter()
                .map(|entry| entry.seq)
                .collect::<Vec<_>>(),
            vec![2]
        );
        assert_eq!(
            batch.gap_after(0),
            Some(meerkat_core::completion_feed::CompletionFeedGap {
                requested_after_seq: 0,
                dropped_through: 1,
                watermark: 2,
            }),
            "authority and projection eviction must meet at one typed retention boundary"
        );
    }

    #[tokio::test]
    async fn dropping_wait_all_future_cancels_active_wait_request() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let run_id = test_run_id();

        let spec = background_spec("cancelled-wait");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        let wait_fut = registry.wait_all(&run_id, std::slice::from_ref(&op_id));
        drop(wait_fut);

        let state = registry.read_state().unwrap();
        assert!(state.wait_request_id.is_none());
        assert!(state.wait_operation_ids().unwrap().is_empty());
        assert!(!state.wait_active());
    }

    /// id 101: an authority-invariant corruption surfaced during a terminal
    /// transition must NOT report the op terminal with a silently-hung barrier.
    /// The terminal call must return the typed `Internal` fault, AND the awaited
    /// `wait_all` future must resolve to `Err` (via the dropped-sender arm)
    /// instead of hanging forever.
    #[tokio::test]
    async fn satisfy_wait_authority_fault_fails_terminal_and_unblocks_waiter() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let run_id = test_run_id();

        let spec = background_spec("corrupt-barrier");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        // Activate a barrier whose waiter is still pending.
        let wait_fut = registry.wait_all(&run_id, std::slice::from_ref(&op_id));
        tokio::pin!(wait_fut);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut wait_fut)
                .await
                .is_err(),
            "barrier waiter must still be pending before corruption"
        );
        assert!(registry.read_state().unwrap().wait_request_id.is_some());

        // Corrupt the generated wait authority: an active wait_request_id with
        // no wait_run_id forces `try_satisfy_wait_all_authority` down its
        // non-GuardRejected `Internal` arm during the terminal transition.
        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            machine_state.wait_run_id = None;
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        // The terminal transition must FAIL with the typed authority fault, not
        // report the op complete.
        let err = registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect_err("corrupt wait authority must fail the terminal transition");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("active wait without run id")),
            "unexpected terminal error: {err:?}"
        );

        // The waiter must resolve to Err (dropped sender), not hang.
        let waiter_result = tokio::time::timeout(std::time::Duration::from_secs(1), &mut wait_fut)
            .await
            .expect("waiter must resolve, not hang, after authority corruption");
        match waiter_result {
            Err(OpsLifecycleError::Internal(message)) => assert!(
                message.contains("wait_all completion channel dropped"),
                "unexpected waiter error message: {message}"
            ),
            other => panic!("expected dropped-channel Internal error, got {other:?}"),
        }
    }

    /// id 97: a poisoned registry lock must surface as a typed `Internal` fault
    /// from `completion_cursor`, NOT laundered into `Ok(None)` (which means "no
    /// generated cursor authority") or a bare `None`.
    #[test]
    fn completion_cursor_propagates_poison_not_none() {
        let registry = std::sync::Arc::new(RuntimeOpsLifecycleRegistry::new());

        // Poison the registry RwLock by panicking while holding the write guard.
        let poison_registry = std::sync::Arc::clone(&registry);
        let join = std::thread::spawn(move || {
            let _guard = poison_registry.write_state().unwrap();
            panic!("intentional panic to poison ops lifecycle registry lock");
        });
        assert!(
            join.join().is_err(),
            "poisoning thread must have panicked while holding the write guard"
        );

        let trait_ref: &dyn OpsLifecycleRegistry = registry.as_ref();
        let result = trait_ref.completion_cursor(CompletionCursorConsumer::AgentApplied);
        match result {
            Err(OpsLifecycleError::Internal(message)) => assert!(
                message.contains("ops lifecycle registry poisoned"),
                "unexpected cursor error message: {message}"
            ),
            other => panic!("poisoned registry must surface typed Internal fault, got {other:?}"),
        }
    }

    #[test]
    fn member_build_close_protects_late_operations_and_waits_except_the_running_own_seat() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let session = SessionId::new();
        let mut seat = member_spec("owner").0;
        seat.operation_source = Some(OperationSource::session_child(session.clone()));
        seat.child_session_id = Some(session.clone());
        let seat_id = seat.id.clone();
        registry.register_operation(seat).unwrap();
        assert!(registry.holds_member_operations(&session).unwrap());
        registry.provisioning_succeeded(&seat_id).unwrap();
        assert!(!registry.holds_member_operations(&session).unwrap());
        assert!(registry.holds_member_operations(&SessionId::new()).unwrap());
        let mut ends = registry.subscribe_operation_ends().unwrap();
        let operation = running(&registry, "late background tool");
        let wait = waiting_on_a_job(&registry, "late job");
        for id in [operation, wait] {
            assert!(registry.holds_member_operations(&session).unwrap());
            assert!(
                registry
                    .fence_member_operations(&session)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                registry.snapshot(&id).unwrap().unwrap().status,
                OperationStatus::Running
            );
            registry.complete_operation(&id, done(&id)).unwrap();
            assert!(ends.has_changed().unwrap());
            ends.borrow_and_update();
        }
        let guard = registry.fence_member_operations(&session).unwrap().unwrap();
        assert!(matches!(
            registry.register_operation(background_spec("racing")),
            Err(OpsLifecycleError::Unsupported(_))
        ));
        drop(guard);
        registry
            .register_operation(background_spec("after cancelled close"))
            .unwrap();
    }

    #[test]
    fn terminate_owner_only_targets_non_terminal_operations() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let running_spec = background_spec("running");
        let running_id = running_spec.id.clone();
        registry.register_operation(running_spec).unwrap();
        registry.provisioning_succeeded(&running_id).unwrap();

        let completed_spec = background_spec("completed");
        let completed_id = completed_spec.id.clone();
        registry.register_operation(completed_spec).unwrap();
        registry.provisioning_succeeded(&completed_id).unwrap();
        registry
            .complete_operation(
                &completed_id,
                OperationResult {
                    id: completed_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        registry.terminate_owner("shutdown".into()).unwrap();

        assert!(matches!(
            registry.snapshot(&running_id).unwrap().unwrap().status,
            OperationStatus::Terminated
        ));
        assert!(matches!(
            registry.snapshot(&completed_id).unwrap().unwrap().status,
            OperationStatus::Completed
        ));
    }

    #[test]
    fn owner_admission_reports_open_sealed_and_retired_owner_registries() {
        let sealed = RuntimeOpsLifecycleRegistry::new();
        let running_spec = background_spec("sealed-running");
        let running_id = running_spec.id.clone();
        sealed.register_operation(running_spec).unwrap();
        sealed.provisioning_succeeded(&running_id).unwrap();
        assert_eq!(sealed.owner_admission().unwrap(), OpsOwnerAdmission::Open);
        sealed.seal_owner_for_reload_required_discard().unwrap();
        assert_eq!(sealed.owner_admission().unwrap(), OpsOwnerAdmission::Sealed);
        assert_eq!(
            sealed.snapshot(&running_id).unwrap().unwrap().status,
            OperationStatus::Running,
            "a ReloadRequired seal synthesizes no terminal transition"
        );

        let retired = RuntimeOpsLifecycleRegistry::new();
        retired
            .retire_owner_for_unregister("owner unregistered".into())
            .unwrap();
        assert_eq!(
            retired.owner_admission().unwrap(),
            OpsOwnerAdmission::Retired
        );
    }

    #[test]
    fn unregister_retirement_fences_detached_late_callbacks() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let running_spec = background_spec("detached-running");
        let running_id = running_spec.id.clone();
        registry.register_operation(running_spec).unwrap();
        registry.provisioning_succeeded(&running_id).unwrap();

        registry
            .retire_owner_for_unregister("owner unregistered".into())
            .unwrap();
        assert!(matches!(
            registry.snapshot(&running_id).unwrap().unwrap().status,
            OperationStatus::Terminated
        ));

        let late_result = OperationResult {
            id: running_id.clone(),
            content: "late detached completion".into(),
            is_error: false,
            duration_ms: 1,
            tokens_used: 0,
        };
        assert_eq!(
            registry.complete_operation(&running_id, late_result),
            Err(OpsLifecycleError::OwnerRetired)
        );
        assert_eq!(
            registry.register_operation(background_spec("late-new-op")),
            Err(OpsLifecycleError::OwnerRetired)
        );
        assert_eq!(
            registry.report_progress(
                &running_id,
                OperationProgressUpdate {
                    message: "late progress".into(),
                    percent: None,
                },
            ),
            Err(OpsLifecycleError::OwnerRetired)
        );
    }

    /// A sealed registry is no longer its session's: the registration that
    /// owned it left the session without a teardown, the stored row is the
    /// authority, and a successor owns what the registry left running. Its
    /// operations stay readable as they were. Every change of an operation
    /// is refused, as it is for a retired owner: a caller that kept the
    /// registry is never answered `Ok` for a change that nobody reads.
    #[test]
    fn a_sealed_registry_refuses_every_change_of_an_operation() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let running_id = running(&registry, "sealed-running");
        let provisioning_spec = background_spec("sealed-provisioning");
        let provisioning_id = provisioning_spec.id.clone();
        registry.register_operation(provisioning_spec).unwrap();

        registry.seal_owner_for_reload_required_discard().unwrap();

        let late_progress = || OperationProgressUpdate {
            message: "late progress".into(),
            percent: None,
        };
        let answers: Vec<(&str, Result<(), OpsLifecycleError>)> = vec![
            (
                "progress",
                registry.report_progress(&running_id, late_progress()),
            ),
            (
                "complete",
                registry.complete_operation(&running_id, done(&running_id)),
            ),
            (
                "fail",
                registry.fail_operation(&running_id, "late failure".into()),
            ),
            (
                "cancel",
                registry.cancel_operation(&running_id, Some("late cancel".into())),
            ),
            ("request retire", registry.request_retire(&running_id)),
            (
                "provisioning succeeded",
                registry.provisioning_succeeded(&provisioning_id),
            ),
            (
                "provisioning failed",
                registry.provisioning_failed(&provisioning_id, "late failure".into()),
            ),
            (
                "abort provisioning",
                registry.abort_provisioning(&provisioning_id, Some("late abort".into())),
            ),
            (
                "rollback",
                registry.rollback_unreturned_operation(&provisioning_id),
            ),
            (
                "register",
                registry.register_operation(background_spec("late-new-operation")),
            ),
        ];
        let not_refused: Vec<_> = answers
            .iter()
            .filter(|(_, answer)| *answer != Err(OpsLifecycleError::OwnerRetired))
            .collect();
        let status = |id: &OperationId| {
            registry
                .snapshot(id)
                .expect("a sealed registry is read")
                .map(|operation| operation.status)
        };

        assert!(
            not_refused.is_empty(),
            "a sealed registry answered these changes otherwise than as refused for a retired \
             owner: {not_refused:?}. It now holds the running operation as {:?}, the \
             provisioning one as {:?}, and {} operations in all",
            status(&running_id),
            status(&provisioning_id),
            registry.list_operations().unwrap().len(),
        );
        assert_eq!(
            registry.owner_admission().unwrap(),
            OpsOwnerAdmission::Sealed
        );
        assert_eq!(status(&running_id), Some(OperationStatus::Running));
        assert_eq!(
            status(&provisioning_id),
            Some(OperationStatus::Provisioning)
        );
        assert_eq!(
            registry.list_operations().unwrap().len(),
            2,
            "a sealed registry takes no new operation"
        );
    }

    /// A change whose durable write is in flight when its registry is sealed
    /// was made while the registry was still the session's. The seal waits
    /// for the store's answer to it: the change stands, and it is in the
    /// snapshot the store was handed, which is what a successor recovers.
    #[test]
    fn a_seal_waits_for_the_write_in_flight_and_leaves_it_standing() {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let held = HeldPersistence::wire(&registry);
        let id = running(&registry, "ends-while-the-registry-is-sealed");

        let (ending, handed) = waiting_for_its_durable_write(&held, {
            let registry = Arc::clone(&registry);
            let id = id.clone();
            move || registry.complete_operation(&id, done(&id))
        });
        let sealing = waiting_for_its_turn({
            let registry = Arc::clone(&registry);
            move || registry.seal_owner_for_reload_required_discard()
        });
        assert!(
            !sealing.is_finished(),
            "the seal answered while the durable write of a change made before it was in flight"
        );

        held.answer(Ok(()));
        ending
            .join()
            .expect("the ending thread ends")
            .expect("the end whose write was in flight stands");
        sealing
            .join()
            .expect("the sealing thread ends")
            .expect("the seal answers once the write in flight is answered");

        assert!(
            handed
                .completion_entries
                .iter()
                .any(|entry| entry.operation_id == id),
            "the snapshot the store was handed holds the end"
        );
        assert_eq!(
            registry.snapshot(&id).unwrap().map(|ended| ended.status),
            Some(OperationStatus::Completed)
        );
        assert_eq!(
            registry.owner_admission().unwrap(),
            OpsOwnerAdmission::Sealed
        );
    }

    /// The registration of a sealed registry can still be unregistered: a
    /// discard that seals and then fails leaves it in the session. The
    /// owner's teardown is not a holder's change, so it passes the seal: it
    /// ends what the registry still holds live, in memory, and retires the
    /// owner. A sealed registry writes nothing, so the stored row stays as
    /// the registration left it.
    #[test]
    fn the_owners_teardown_ends_the_operations_of_a_sealed_registry_and_stores_nothing() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let held = HeldPersistence::wire(&registry);
        let id = running(&registry, "live-when-the-registry-was-sealed");
        registry
            .seal_owner_for_registration_removal()
            .expect("the registry is sealed");

        registry
            .retire_owner_for_unregister("the registration ends".into())
            .expect("the owner of a sealed registry is retired");

        assert_eq!(
            registry.snapshot(&id).unwrap().map(|ended| ended.status),
            Some(OperationStatus::Terminated),
            "the teardown ends what the sealed registry still held live"
        );
        assert_eq!(
            registry.owner_admission().unwrap(),
            OpsOwnerAdmission::Retired
        );
        assert!(
            held.took
                .recv_timeout(std::time::Duration::from_millis(50))
                .is_err(),
            "a sealed registry handed a snapshot to its persistence worker"
        );
    }

    /// A seal is final. A persistence channel is opened only for a registry
    /// recovered anew from the stored row, never for one that was sealed:
    /// its image is not the session's any more.
    #[test]
    fn a_sealed_registry_takes_no_persistence_channel_again() {
        let wire = |registry: &RuntimeOpsLifecycleRegistry| {
            let (tx, rx) =
                crate::tokio::sync::mpsc::unbounded_channel::<OpsLifecyclePersistenceRequest>();
            let installed = registry.install_recovered_persistence_channel(
                tx,
                meerkat_core::RuntimeEpochId::new(),
                Arc::new(meerkat_core::EpochCursorState::new()),
            );
            (installed, rx)
        };

        let recovered = RuntimeOpsLifecycleRegistry::new();
        let (installed, _open) = wire(&recovered);
        installed.expect("a registry recovered anew takes its persistence channel");

        let sealed = RuntimeOpsLifecycleRegistry::new();
        sealed
            .seal_owner_for_registration_removal()
            .expect("the registry is sealed");
        let (installed, _closed) = wire(&sealed);
        assert!(
            matches!(installed, Err(OpsLifecycleError::Internal(_))),
            "a sealed registry answered a new persistence channel {installed:?}"
        );
        assert_eq!(sealed.owner_admission().unwrap(), OpsOwnerAdmission::Sealed);
    }

    #[test]
    fn collect_completed_drains_terminal_operations() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec_a = background_spec("a");
        let id_a = spec_a.id.clone();
        registry.register_operation(spec_a).unwrap();
        registry.provisioning_succeeded(&id_a).unwrap();
        registry
            .complete_operation(
                &id_a,
                OperationResult {
                    id: id_a.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let spec_b = background_spec("b");
        let id_b = spec_b.id.clone();
        registry.register_operation(spec_b).unwrap();

        let collected = registry.collect_completed().unwrap();
        assert_eq!(collected.len(), 1);
        assert_eq!(collected[0].0, id_a);

        assert!(registry.snapshot(&id_a).unwrap().is_none());
        assert!(registry.snapshot(&id_b).unwrap().is_some());

        let collected2 = registry.collect_completed().unwrap();
        assert!(collected2.is_empty());
    }

    #[test]
    fn bounded_completed_retention_evicts_oldest() {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: 3,
            max_concurrent: None,
        });

        let mut ids = Vec::new();
        for i in 0..5 {
            let spec = background_spec(&format!("op-{i}"));
            let id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&id).unwrap();
            registry
                .complete_operation(
                    &id,
                    OperationResult {
                        id: id.clone(),
                        content: format!("done-{i}"),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
                .unwrap();
            ids.push(id);
        }

        assert!(registry.snapshot(&ids[0]).unwrap().is_none());
        assert!(registry.snapshot(&ids[1]).unwrap().is_none());
        assert!(registry.snapshot(&ids[2]).unwrap().is_some());
        assert!(registry.snapshot(&ids[3]).unwrap().is_some());
        assert!(registry.snapshot(&ids[4]).unwrap().is_some());
    }

    #[test]
    fn recovered_snapshot_retains_only_machine_accepted_terminal_records() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let completed_spec = background_spec("completed");
        let completed_id = completed_spec.id.clone();
        registry.register_operation(completed_spec).unwrap();
        registry.provisioning_succeeded(&completed_id).unwrap();
        registry
            .complete_operation(
                &completed_id,
                OperationResult {
                    id: completed_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let running_spec = background_spec("running");
        let running_id = running_spec.id.clone();
        registry.register_operation(running_spec).unwrap();
        registry.provisioning_succeeded(&running_id).unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();

        assert!(recovered.snapshot(&completed_id).unwrap().is_some());
        assert!(recovered.snapshot(&running_id).unwrap().is_none());

        let collected = recovered.collect_completed().unwrap();
        assert_eq!(collected.len(), 1);
        assert_eq!(collected[0].0, completed_id);
    }

    #[test]
    fn recovered_snapshot_retains_running_detached_job_wait_binding() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner_session_id = SessionId::new();
        let job_id = "job_recovery_wait";
        let operation_id = OperationId::for_detached_job_wait(&owner_session_id, "realm-a", job_id);
        let source = OperationSource::detached_job("realm-a", job_id);
        registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::DetachedJobWait,
                owner_session_id: owner_session_id.clone(),
                display_name: "await detached job".into(),
                source_label: "await_job".into(),
                operation_source: Some(source.clone()),
                child_session_id: None,
                expect_peer_channel: false,
            })
            .unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();
        let wait = recovered
            .snapshot(&operation_id)
            .unwrap()
            .expect("running await binding survives recovery");

        assert_eq!(wait.status, OperationStatus::Running);
        assert_eq!(wait.owner_session_id, owner_session_id);
        assert_eq!(wait.operation_source, Some(source));
        assert!(wait.terminal_outcome.is_none());
        assert!(
            recovered
                .completion_feed()
                .expect("completion feed")
                .list_since(0)
                .entries
                .is_empty(),
            "recovery of a wait binding must not mint completion"
        );
    }

    #[test]
    fn reload_required_preservation_requires_exact_id_kind_and_source() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner_session_id = SessionId::new();
        let child_session_id = SessionId::new();
        let operation_id = OperationId::new();
        let source = OperationSource::session_child(child_session_id.clone());
        registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: owner_session_id.clone(),
                display_name: "reload-required exact operation".into(),
                source_label: "reload_required_exact".into(),
                operation_source: Some(source.clone()),
                child_session_id: Some(child_session_id),
                expect_peer_channel: false,
            })
            .unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        let snapshot = registry
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .unwrap();

        let exact = meerkat_core::OperationRetentionRequest::new(
            operation_id.clone(),
            OperationKind::BackgroundToolOp,
            source.clone(),
        );
        let recovered = RuntimeOpsLifecycleRegistry::from_recovered_preserving_operation(
            snapshot.clone(),
            &owner_session_id,
            &exact,
            None,
        )
        .expect("exact operation preservation reconstructs generated authority");
        assert_eq!(
            recovered
                .snapshot(&operation_id)
                .unwrap()
                .expect("exact operation retained")
                .status,
            OperationStatus::Running
        );

        // An operation the row does not hold, with no record handed over.
        let mut foreign = snapshot.clone();
        foreign
            .operation_specs
            .get_mut(&operation_id)
            .unwrap()
            .owner_session_id = SessionId::new();
        for (stored, handed) in [(&foreign, &snapshot), (&snapshot, &foreign)] {
            let error = RuntimeOpsLifecycleRegistry::from_recovered_preserving_operation(
                stored.clone(),
                &owner_session_id,
                &exact,
                Some(handed),
            )
            .expect_err("the operation owner must agree before the handoff");
            assert!(
                matches!(error, OperationRetentionError::Refused { refusal, .. }
                if refusal.as_str() == "another_owner")
            );
        }

        let not_held = meerkat_core::OperationRetentionRequest::new(
            OperationId::new(),
            OperationKind::BackgroundToolOp,
            source.clone(),
        );
        let error = RuntimeOpsLifecycleRegistry::from_recovered_preserving_operation(
            snapshot.clone(),
            &owner_session_id,
            &not_held,
            None,
        )
        .expect_err("an operation the row does not hold must fail closed");
        assert!(error.to_string().contains("did not match"));

        // The row holds the id under another kind, or another source: typed.
        for mismatch in [
            meerkat_core::OperationRetentionRequest::new(
                operation_id.clone(),
                OperationKind::DetachedJobWait,
                source.clone(),
            ),
            meerkat_core::OperationRetentionRequest::new(
                operation_id.clone(),
                OperationKind::BackgroundToolOp,
                OperationSource::session_child(SessionId::new()),
            ),
        ] {
            let error = RuntimeOpsLifecycleRegistry::from_recovered_preserving_operation(
                snapshot.clone(),
                &owner_session_id,
                &mismatch,
                None,
            )
            .expect_err("mismatched preservation authority must fail closed");
            assert!(
                matches!(
                    error,
                    OperationRetentionError::Refused {
                        refusal: ReloadOperationRefusal::AnotherKindOrSource,
                        ..
                    }
                ),
                "a kept operation under another kind or source is refused, typed: {error}"
            );
        }
    }

    #[test]
    fn capacity_slot_terminal_is_not_persisted_or_recovered() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let mut spec = background_spec("capacity");
        spec.kind = OperationKind::BackgroundToolCapacitySlot;
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry.mark_retired(&operation_id).unwrap();

        assert!(registry.snapshot(&operation_id).unwrap().is_none());

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        assert!(
            !snapshot
                .authority_state
                .operations
                .contains_key(&operation_id)
        );
        assert!(!snapshot.operation_specs.contains_key(&operation_id));
        assert!(snapshot.completion_entries.is_empty());

        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();
        assert!(recovered.snapshot(&operation_id).unwrap().is_none());
    }

    #[test]
    fn rollback_unreturned_background_operation_restores_absence_without_completion() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("unreturned");
        let operation_id = spec.id.clone();

        registry
            .register_operation(spec)
            .expect("register unreturned operation");
        registry
            .provisioning_succeeded(&operation_id)
            .expect("start unreturned operation");
        registry
            .rollback_unreturned_operation(&operation_id)
            .expect("generated rollback should restore absence");

        assert!(
            registry
                .snapshot(&operation_id)
                .expect("snapshot after rollback")
                .is_none(),
            "never-returned operation must not retain public lifecycle state"
        );
        let feed = registry
            .completion_feed()
            .expect("runtime registry exposes completion feed");
        assert!(
            feed.list_since(0).entries.is_empty(),
            "never-returned operation must not mint a phantom completion"
        );
    }

    #[test]
    fn recovered_snapshot_uses_authority_operation_source() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let child_session_id = SessionId::new();
        let operation_source = OperationSource::session_child(child_session_id.clone());
        let spec = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: SessionId::new(),
            display_name: "source-recovery".into(),
            source_label: "test".into(),
            operation_source: Some(operation_source.clone()),
            child_session_id: Some(child_session_id),
            expect_peer_channel: true,
        };
        let operation_id = spec.id.clone();

        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry.mark_retired(&operation_id).unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let mut snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        assert_eq!(
            snapshot
                .authority_state
                .operations
                .get(&operation_id)
                .and_then(|state| state.operation_source.as_ref()),
            Some(&operation_source)
        );

        snapshot
            .operation_specs
            .get_mut(&operation_id)
            .expect("persisted spec")
            .operation_source = None;
        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();
        assert_eq!(
            recovered
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .operation_source,
            Some(operation_source)
        );
    }

    #[test]
    fn recovered_snapshot_rejects_operation_source_mirror_drift() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let child_session_id = SessionId::new();
        let operation_source = OperationSource::session_child(child_session_id.clone());
        let spec = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: SessionId::new(),
            display_name: "source-drift".into(),
            source_label: "test".into(),
            operation_source: Some(operation_source),
            child_session_id: Some(child_session_id),
            expect_peer_channel: true,
        };
        let operation_id = spec.id.clone();

        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry.mark_retired(&operation_id).unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let mut snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        snapshot
            .operation_specs
            .get_mut(&operation_id)
            .expect("persisted spec")
            .operation_source = Some(OperationSource::session_child(SessionId::new()));

        let err = RuntimeOpsLifecycleRegistry::from_recovered(snapshot)
            .expect_err("source mirror drift must fail recovery");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("operation source mirror")),
            "unexpected recovery error: {err:?}"
        );
    }

    #[test]
    fn persisted_authority_state_serializes_explicit_no_operation_source() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("explicit-no-source");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let value = serde_json::to_value(&snapshot).unwrap();
        let operations = value
            .get("authority_state")
            .and_then(|state| state.get("operations"))
            .and_then(serde_json::Value::as_object)
            .expect("serialized authority operations");
        let persisted_state = operations
            .values()
            .next()
            .and_then(serde_json::Value::as_object)
            .expect("serialized operation state");

        assert!(
            persisted_state
                .get("operation_source")
                .is_some_and(serde_json::Value::is_null),
            "generated explicit no-source fact must be serialized as present null: {persisted_state:?}"
        );

        let recovered_snapshot = serde_json::from_value::<PersistedOpsSnapshot>(value).unwrap();
        assert_eq!(
            recovered_snapshot
                .authority_state
                .operations
                .get(&operation_id)
                .expect("round-tripped operation")
                .operation_source,
            None
        );
    }

    #[test]
    fn persisted_authority_state_rejects_missing_operation_source_fact() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("missing-source-fact");
        registry.register_operation(spec).unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let mut value = serde_json::to_value(&snapshot).unwrap();
        let operations = value
            .get_mut("authority_state")
            .and_then(|state| state.get_mut("operations"))
            .and_then(serde_json::Value::as_object_mut)
            .expect("serialized authority operations");
        let operation_state = operations
            .values_mut()
            .next()
            .and_then(serde_json::Value::as_object_mut)
            .expect("serialized operation state");
        assert!(operation_state.remove("operation_source").is_some());

        let err = serde_json::from_value::<PersistedOpsSnapshot>(value)
            .expect_err("missing generated source fact must fail recovery snapshot decoding");
        assert!(
            err.to_string().contains("operation_source"),
            "unexpected decode error: {err}"
        );
    }

    #[test]
    fn persisted_authority_state_rejects_missing_completion_feed_authority() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("missing-feed-authority");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry
            .complete_operation(
                &operation_id,
                OperationResult {
                    id: operation_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let mut value = serde_json::to_value(&snapshot).unwrap();
        let authority_state = value
            .get_mut("authority_state")
            .and_then(serde_json::Value::as_object_mut)
            .expect("serialized authority state");
        assert!(authority_state.remove("completion_feed_entries").is_some());

        let err = serde_json::from_value::<PersistedOpsSnapshot>(value)
            .expect_err("missing generated feed authority must fail recovery snapshot decoding");
        assert!(
            err.to_string().contains("completion_feed_entries"),
            "unexpected decode error: {err}"
        );
    }

    #[test]
    fn public_child_session_projection_uses_authority_operation_source() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let authority_child_session_id = SessionId::new();
        let stale_shell_child_session_id = SessionId::new();
        let operation_source = OperationSource::session_child(authority_child_session_id.clone());
        let spec = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: SessionId::new(),
            display_name: "child-projection".into(),
            source_label: "test".into(),
            operation_source: Some(operation_source),
            child_session_id: Some(stale_shell_child_session_id),
            expect_peer_channel: true,
        };
        let operation_id = spec.id.clone();

        registry.register_operation(spec).unwrap();

        assert_eq!(
            registry
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .child_session_id,
            Some(authority_child_session_id.clone())
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        assert_eq!(
            snapshot
                .operation_specs
                .get(&operation_id)
                .expect("persisted spec")
                .child_session_id,
            Some(authority_child_session_id)
        );
    }

    #[test]
    fn generated_terminal_payload_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("terminal-payload-drift");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry
            .complete_operation(
                &operation_id,
                OperationResult {
                    id: operation_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state
                .op_terminal_payload
                .insert(operation_id_key, OperationTerminalOutcome::Retired);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = match registry.register_watcher(&operation_id) {
            Ok(_) => panic!("invalid generated terminal payload must reject watcher projection"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("payload variant") && message.contains("does not match terminal outcome discriminant")),
            "unexpected watcher error: {err:?}"
        );
        let err = registry
            .snapshot(&operation_id)
            .expect_err("invalid generated terminal payload must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("does not match terminal outcome discriminant")),
            "unexpected public snapshot error: {err:?}"
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let err = match registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
        {
            Ok(_) => panic!("invalid generated terminal payload must reject persistence snapshot"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("payload variant") && message.contains("does not match terminal outcome discriminant")),
            "unexpected snapshot error: {err:?}"
        );

        let err = match registry.collect_completed() {
            Ok(_) => panic!("invalid generated terminal payload must reject collection"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("payload variant") && message.contains("does not match terminal outcome discriminant")),
            "unexpected collection error: {err:?}"
        );
    }

    #[test]
    fn generated_terminal_payload_missing_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("terminal-payload-missing");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry
            .fail_operation(&operation_id, "boom".into())
            .unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state.op_terminal_payload.remove(&operation_id_key);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = match registry.register_watcher(&operation_id) {
            Ok(_) => panic!("missing generated terminal payload must reject watcher projection"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing terminal payload")),
            "unexpected watcher error: {err:?}"
        );
        let err = registry
            .snapshot(&operation_id)
            .expect_err("missing generated terminal payload must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing terminal payload")),
            "unexpected public snapshot error: {err:?}"
        );
    }

    #[test]
    fn generated_terminal_status_without_outcome_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("terminal-outcome-missing");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry
            .fail_operation(&operation_id, "boom".into())
            .unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state.op_terminal_outcomes.remove(&operation_id_key);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = registry
            .snapshot(&operation_id)
            .expect_err("terminal status without outcome must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing terminal outcome")),
            "unexpected public snapshot error: {err:?}"
        );

        let err = match registry.collect_completed() {
            Ok(_) => panic!("terminal status without outcome must reject collection"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing terminal outcome")),
            "unexpected collection error: {err:?}"
        );
    }

    #[test]
    fn generated_operation_source_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let child_session_id = SessionId::new();
        let operation_source = OperationSource::session_child(child_session_id.clone());
        let spec = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: SessionId::new(),
            display_name: "source-authority-drift".into(),
            source_label: "test".into(),
            operation_source: Some(operation_source),
            child_session_id: Some(child_session_id),
            expect_peer_channel: true,
        };
        let operation_id = spec.id.clone();

        registry.register_operation(spec).unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state
                .op_sources
                .get_mut(&operation_id_key)
                .expect("generated operation source")
                .session_id = None;
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = registry
            .snapshot(&operation_id)
            .expect_err("invalid generated operation source must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("generated operation source authority has invalid source")),
            "unexpected public snapshot error: {err:?}"
        );
        let err = registry
            .list_operations()
            .expect_err("invalid generated operation source must reject public operation list");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("generated operation source authority has invalid source")),
            "unexpected operation list error: {err:?}"
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let err = match registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
        {
            Ok(_) => panic!("invalid generated operation source must reject persistence snapshot"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("generated operation source authority has invalid source")),
            "unexpected snapshot error: {err:?}"
        );
    }

    #[test]
    fn generated_operation_id_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            machine_state.op_statuses.insert(
                "not-json-operation-id".into(),
                mm_dsl::OperationStatus::Running,
            );
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = registry
            .list_operations()
            .expect_err("invalid generated operation id must reject public operation list");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("invalid operation id key")),
            "unexpected operation list error: {err:?}"
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let err = match registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
        {
            Ok(_) => panic!("invalid generated operation id must reject persistence snapshot"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("invalid operation id key")),
            "unexpected persistence snapshot error: {err:?}"
        );
    }

    #[test]
    fn generated_missing_kind_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("missing-kind");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state.op_kinds.remove(&operation_id_key);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = registry
            .snapshot(&operation_id)
            .expect_err("missing generated kind must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing kind")),
            "unexpected public snapshot error: {err:?}"
        );
        let err = registry
            .list_operations()
            .expect_err("missing generated kind must reject public list");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing kind")),
            "unexpected public list error: {err:?}"
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let err = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .expect_err("missing generated kind must reject persistence snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing kind")),
            "unexpected persistence snapshot error: {err:?}"
        );
    }

    #[test]
    fn generated_missing_status_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("missing-status");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state.op_statuses.remove(&operation_id_key);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = registry
            .snapshot(&operation_id)
            .expect_err("missing generated status must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing status")),
            "unexpected public snapshot error: {err:?}"
        );
        let err = registry
            .list_operations()
            .expect_err("missing generated status must reject public list");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing status")),
            "unexpected public list error: {err:?}"
        );
        let err = registry
            .classify_operation_public_result(&operation_id)
            .expect_err("missing generated status must reject public-result classification");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing status")),
            "unexpected public-result error: {err:?}"
        );
    }

    #[test]
    fn generated_retiring_public_result_remains_running_until_terminal() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("retiring-public-result");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry.request_retire(&operation_id).unwrap();

        let snapshot = registry.snapshot(&operation_id).unwrap().unwrap();
        assert_eq!(snapshot.status, OperationStatus::Retiring);
        assert!(snapshot.terminal_outcome.is_none());
        assert!(!snapshot.terminal);
        assert_eq!(
            snapshot.public_result_class,
            OperationPublicResultClass::Running
        );
        assert_eq!(
            registry
                .classify_operation_public_result(&operation_id)
                .unwrap(),
            OperationPublicResultClass::Running
        );
    }

    #[test]
    fn generated_missing_peer_ready_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("missing-peer-ready");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state.op_peer_ready.remove(&operation_id_key);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = registry
            .snapshot(&operation_id)
            .expect_err("missing generated peer-ready fact must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing peer-ready")),
            "unexpected public snapshot error: {err:?}"
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let err = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .expect_err("missing generated peer-ready fact must reject persistence snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing peer-ready")),
            "unexpected persistence snapshot error: {err:?}"
        );
    }

    #[test]
    fn generated_missing_progress_count_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("missing-progress-count");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state.op_progress_counts.remove(&operation_id_key);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let err = registry
            .snapshot(&operation_id)
            .expect_err("missing generated progress count must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing progress count")),
            "unexpected public snapshot error: {err:?}"
        );

        let cursor_state = meerkat_core::EpochCursorState::new();
        let err = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .expect_err("missing generated progress count must reject persistence snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing progress count")),
            "unexpected persistence snapshot error: {err:?}"
        );
    }

    #[test]
    fn generated_terminal_sequence_missing_persistence_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("terminal-sequence-missing");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry
            .complete_operation(
                &operation_id,
                OperationResult {
                    id: operation_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        {
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            let operation_id_key = mm_dsl::OperationId::from_domain(&operation_id).0;
            machine_state.op_completion_seq.remove(&operation_id_key);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }

        let cursor_state = meerkat_core::EpochCursorState::new();
        let err = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .expect_err("missing generated terminal sequence must reject persistence snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("missing completion sequence")),
            "unexpected persistence snapshot error: {err:?}"
        );
    }

    #[test]
    fn generated_record_without_shell_projection_fails_closed() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("missing-shell-record");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();

        {
            let mut state = registry.write_state().unwrap();
            state.records.remove(&operation_id);
        }

        let err = registry
            .snapshot(&operation_id)
            .expect_err("generated operation without shell record must reject public snapshot");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("without shell projection record")),
            "unexpected public snapshot error: {err:?}"
        );
        let err = registry
            .list_operations()
            .expect_err("generated operation without shell record must reject public list");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("without shell projection record")),
            "unexpected public list error: {err:?}"
        );
    }

    #[test]
    fn recovered_snapshot_rebuilds_child_session_mirror_from_authority() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let child_session_id = SessionId::new();
        let operation_source = OperationSource::session_child(child_session_id.clone());
        let spec = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: SessionId::new(),
            display_name: "child-drift".into(),
            source_label: "test".into(),
            operation_source: Some(operation_source),
            child_session_id: Some(child_session_id.clone()),
            expect_peer_channel: true,
        };
        let operation_id = spec.id.clone();

        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry.mark_retired(&operation_id).unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let mut snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        snapshot
            .operation_specs
            .get_mut(&operation_id)
            .expect("persisted spec")
            .child_session_id = Some(SessionId::new());

        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();
        assert_eq!(
            recovered
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .child_session_id,
            Some(child_session_id)
        );
    }

    #[test]
    fn completion_wake_class_is_generated_by_operation_kind() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let operation_id = OperationId::new();

        assert_eq!(
            registry
                .classify_operation_completion_wake(&operation_id, OperationKind::BackgroundToolOp)
                .unwrap(),
            OperationCompletionWakeClass::Wake
        );
        assert_eq!(
            registry
                .classify_operation_completion_wake(&operation_id, OperationKind::MobMemberChild)
                .unwrap(),
            OperationCompletionWakeClass::Ignore
        );
        assert_eq!(
            registry
                .classify_operation_completion_wake(
                    &operation_id,
                    OperationKind::BackgroundToolCapacitySlot,
                )
                .unwrap(),
            OperationCompletionWakeClass::Ignore
        );
    }

    #[test]
    fn recovered_snapshot_rejects_completion_feed_without_generated_record() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let running_spec = background_spec("running");
        let running_id = running_spec.id.clone();
        registry.register_operation(running_spec.clone()).unwrap();
        registry.provisioning_succeeded(&running_id).unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let mut snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        snapshot.completion_entries.push(CompletionEntry {
            seq: 1,
            operation_id: running_id.clone(),
            kind: running_spec.kind,
            display_name: running_spec.display_name,
            terminal_outcome: OperationTerminalOutcome::Completed(OperationResult {
                id: running_id,
                content: "phantom".into(),
                is_error: false,
                duration_ms: 1,
                tokens_used: 0,
            }),
            completed_at_ms: None,
        });

        let err = match RuntimeOpsLifecycleRegistry::from_recovered(snapshot) {
            Ok(_) => panic!("public completion feed must not recover without generated op truth"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("no generated feed authority")),
            "unexpected recovery error: {err:?}"
        );
    }

    #[test]
    fn captured_snapshot_rejects_completion_feed_projection_without_generated_authority() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let phantom_id = OperationId::new();
        {
            let state = registry.read_state().unwrap();
            state.feed_buffer.push(
                CompletionEntry {
                    seq: 1,
                    operation_id: phantom_id.clone(),
                    kind: OperationKind::BackgroundToolOp,
                    display_name: "phantom".into(),
                    terminal_outcome: OperationTerminalOutcome::Completed(OperationResult {
                        id: phantom_id,
                        content: "phantom".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    }),
                    completed_at_ms: None,
                },
                &[],
            );
        }

        let cursor_state = meerkat_core::EpochCursorState::new();
        let err = match registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
        {
            Ok(_) => panic!("phantom public completion projection must fail snapshot capture"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("no generated authority")),
            "unexpected capture error: {err:?}"
        );
    }

    #[test]
    fn recovered_snapshot_rejects_feed_authority_beyond_completion_cursor() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec = background_spec("terminal");
        let operation_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        registry
            .complete_operation(
                &operation_id,
                OperationResult {
                    id: operation_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let mut snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        let phantom_id = OperationId::new();
        let phantom_result = OperationResult {
            id: phantom_id.clone(),
            content: "phantom".into(),
            is_error: false,
            duration_ms: 1,
            tokens_used: 0,
        };
        let phantom_entry = CompletionFeedCanonicalState {
            seq: snapshot.authority_state.next_completion_seq + 1,
            kind: OperationKind::BackgroundToolOp,
            terminal_outcome: OperationTerminalOutcome::Completed(phantom_result.clone()),
        };
        snapshot
            .authority_state
            .completion_feed_entries
            .insert(phantom_id.clone(), phantom_entry);
        snapshot.completion_entries.push(CompletionEntry {
            seq: snapshot.authority_state.next_completion_seq + 1,
            operation_id: phantom_id.clone(),
            kind: OperationKind::BackgroundToolOp,
            display_name: "phantom".into(),
            terminal_outcome: OperationTerminalOutcome::Completed(phantom_result),
            completed_at_ms: None,
        });

        let err = match RuntimeOpsLifecycleRegistry::from_recovered(snapshot) {
            Ok(_) => panic!("feed authority must not advance the recovered completion cursor"),
            Err(err) => err,
        };
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("RecoverCompletionFeedEntry")),
            "unexpected recovery error: {err:?}"
        );
    }

    #[test]
    fn recovered_completed_order_uses_generated_completion_sequences() {
        let registry = RuntimeOpsLifecycleRegistry::new();

        let spec_a = background_spec("a");
        let id_a = spec_a.id.clone();
        registry.register_operation(spec_a).unwrap();
        registry.provisioning_succeeded(&id_a).unwrap();
        registry
            .complete_operation(
                &id_a,
                OperationResult {
                    id: id_a.clone(),
                    content: "a".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let spec_b = background_spec("b");
        let id_b = spec_b.id.clone();
        registry.register_operation(spec_b).unwrap();
        registry.provisioning_succeeded(&id_b).unwrap();
        registry
            .complete_operation(
                &id_b,
                OperationResult {
                    id: id_b.clone(),
                    content: "b".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let cursor_state = meerkat_core::EpochCursorState::new();
        let mut snapshot = registry
            .capture_persistence_snapshot(meerkat_core::RuntimeEpochId::new(), &cursor_state)
            .unwrap();
        snapshot.authority_state.completed_order = VecDeque::from([id_b.clone(), id_a.clone()]);

        let recovered = RuntimeOpsLifecycleRegistry::from_recovered(snapshot).unwrap();
        let collected = recovered.collect_completed().unwrap();

        assert_eq!(collected[0].0, id_a);
        assert_eq!(collected[1].0, id_b);
    }

    #[test]
    fn max_concurrent_enforcement() {
        let registry = RuntimeOpsLifecycleRegistry::with_config(OpsLifecycleConfig {
            max_completed: DEFAULT_MAX_COMPLETED,
            max_concurrent: Some(2),
        });

        let spec_a = background_spec("a");
        let id_a = spec_a.id.clone();
        registry.register_operation(spec_a).unwrap();

        let spec_b = background_spec("b");
        registry.register_operation(spec_b).unwrap();

        let spec_c = background_spec("c");
        let result = registry.register_operation(spec_c);
        assert!(matches!(
            result,
            Err(OpsLifecycleError::MaxConcurrentExceeded {
                limit: 2,
                active: 2,
            })
        ));

        registry.provisioning_succeeded(&id_a).unwrap();
        registry
            .complete_operation(
                &id_a,
                OperationResult {
                    id: id_a.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();

        let spec_d = background_spec("d");
        assert!(registry.register_operation(spec_d).is_ok());
    }

    #[test]
    fn snapshot_includes_timestamps() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let spec = background_spec("timed");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();

        let snap1 = registry.snapshot(&op_id).unwrap().unwrap();
        assert!(snap1.created_at_ms > 0);
        assert!(snap1.started_at_ms.is_none());
        assert!(snap1.completed_at_ms.is_none());
        assert!(snap1.elapsed_ms.is_none());

        registry.provisioning_succeeded(&op_id).unwrap();
        let snap2 = registry.snapshot(&op_id).unwrap().unwrap();
        assert!(snap2.started_at_ms.is_some());
        assert!(snap2.started_at_ms.unwrap() >= snap2.created_at_ms);

        registry
            .complete_operation(
                &op_id,
                OperationResult {
                    id: op_id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .unwrap();
        let snap3 = registry.snapshot(&op_id).unwrap().unwrap();
        assert!(snap3.completed_at_ms.is_some());
        assert!(snap3.elapsed_ms.is_some());
        assert!(snap3.completed_at_ms.unwrap() >= snap3.started_at_ms.unwrap());
    }

    #[test]
    fn snapshot_includes_peer_handle() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let child_session_id = SessionId::new();
        let spec = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: SessionId::new(),
            display_name: "peer-test".into(),
            source_label: "test".into(),
            operation_source: Some(OperationSource::session_child(child_session_id.clone())),
            child_session_id: Some(child_session_id),
            expect_peer_channel: true,
        };
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();

        let snap1 = registry.snapshot(&op_id).unwrap().unwrap();
        assert!(snap1.peer_handle.is_none());

        let handle = OperationPeerHandle {
            peer_name: meerkat_core::comms::PeerName::new("member-x").unwrap(),
            trusted_peer: TrustedPeerDescriptor::test_only_unsigned_typed(
                "member-x",
                PeerId::new(),
                "inproc://x",
            )
            .unwrap(),
        };
        registry.peer_ready(&op_id, handle).unwrap();

        let snap2 = registry.snapshot(&op_id).unwrap().unwrap();
        assert_eq!(
            snap2.peer_handle.as_ref().unwrap().peer_name.as_str(),
            "member-x"
        );
    }

    /// The quiescence counter at the registry's restore
    /// (`stage_terminal_op_transition`): a terminal transition whose
    /// snapshot is handed to the persistence worker puts the registry's
    /// authority back until the store has answered, and a refused write
    /// leaves it there. The registry's authority is under the registry's own
    /// lock, so the apply and the restore each bump before and after.
    #[tokio::test]
    async fn the_quiescence_counter_moves_twice_at_the_restore_after_a_failed_persist() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let counter = crate::session_quiescence::SessionQuiescenceCounter::new();
        registry.bind_session_quiescence_counter(counter.clone());
        let (tx, mut rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let worker = std::thread::spawn(move || {
            let request = rx.blocking_recv().expect("persistence request");
            let _ = request.result_tx.send(Err(OpsLifecycleError::Internal(
                "injected persistence failure".to_string(),
            )));
        });

        let spec = background_spec("restored-after-persist");
        let op_id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&op_id).unwrap();
        let open = |registry: &RuntimeOpsLifecycleRegistry| {
            registry
                .try_open_and_standing_member_operations()
                .map(|operations| operations.open)
        };
        assert_eq!(open(&registry), Some(1));

        let before = counter.load();
        let err = registry
            .fail_operation(&op_id, "the row ends it".into())
            .expect_err("the failed persist fails the terminal transition");
        assert!(
            matches!(&err, OpsLifecycleError::Internal(message) if message.contains("injected persistence failure")),
            "unexpected persistence error: {err:?}"
        );
        worker.join().expect("persistence worker");
        assert_eq!(
            counter.load(),
            before + 4,
            "the terminal apply bumps twice and the restore bumps twice"
        );
        assert_eq!(
            open(&registry),
            Some(1),
            "the restore put the running operation back"
        );
    }

    /// The quiescence counter at `try_satisfy_wait_all_authority`, the
    /// SatisfyWaitAll apply: a terminal transition that satisfies an active
    /// wait counts two more than the same transition with no wait.
    #[tokio::test]
    async fn the_quiescence_counter_moves_twice_at_the_satisfied_wait_all() {
        let terminal_bumps = |with_wait: bool| async move {
            let registry = RuntimeOpsLifecycleRegistry::new();
            let counter = crate::session_quiescence::SessionQuiescenceCounter::new();
            registry.bind_session_quiescence_counter(counter.clone());
            let spec = background_spec("awaited");
            let op_id = spec.id.clone();
            registry.register_operation(spec).unwrap();
            registry.provisioning_succeeded(&op_id).unwrap();
            // The wait is admitted when `wait_all` is called, not when its
            // future is first polled.
            let run_id = test_run_id();
            let wait = with_wait.then(|| registry.wait_all(&run_id, std::slice::from_ref(&op_id)));
            let before = counter.load();
            registry
                .fail_operation(&op_id, "the row ends it".into())
                .unwrap();
            let moved = counter.load() - before;
            if let Some(wait) = wait {
                let waited = tokio::time::timeout(std::time::Duration::from_secs(10), wait)
                    .await
                    .expect("the satisfied wait resolves")
                    .expect("the wait answers");
                assert_eq!(waited.outcomes.len(), 1);
            }
            moved
        };
        let without_wait = terminal_bumps(false).await;
        let with_wait = terminal_bumps(true).await;
        assert_eq!(
            without_wait, 2,
            "the terminal apply alone bumps before and after"
        );
        assert_eq!(
            with_wait,
            without_wait + 2,
            "the SatisfyWaitAll apply bumps before and after"
        );
    }

    fn member_spec(name: &str) -> (OperationSpec, OperationSource) {
        let child_session_id = SessionId::new();
        let source = OperationSource::session_child(child_session_id.clone());
        (
            OperationSpec {
                id: OperationId::new(),
                kind: OperationKind::MobMemberChild,
                owner_session_id: SessionId::new(),
                display_name: name.into(),
                source_label: "test".into(),
                operation_source: Some(source.clone()),
                child_session_id: Some(child_session_id),
                expect_peer_channel: true,
            },
            source,
        )
    }

    fn standing(
        id: &OperationId,
        source: &OperationSource,
    ) -> crate::session_quiescence::StandingMemberOperation {
        crate::session_quiescence::StandingMemberOperation {
            operation_id: id.clone(),
            source: Some(source.clone()),
        }
    }

    /// A seated member (a `MobMemberChild` in `Running`) is standing, not
    /// open, and is returned by its id and its source. In `Provisioning` and
    /// in `Retiring` it is open. Every other kind is open as before. Each of
    /// these registry transitions bumps the quiescence counter twice.
    #[test]
    fn a_seated_member_operation_is_standing_not_open_and_is_returned_by_identity() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let counter = crate::session_quiescence::SessionQuiescenceCounter::new();
        registry.bind_session_quiescence_counter(counter.clone());
        let read = |registry: &RuntimeOpsLifecycleRegistry| {
            let operations = registry
                .try_open_and_standing_member_operations()
                .expect("the registry's lock is free");
            (operations.open, operations.standing_members)
        };
        assert_eq!(read(&registry), (0, vec![]), "an empty registry");

        // Provisioning: a spawn in flight is open.
        let (spec, source) = member_spec("member");
        let member = spec.id.clone();
        let at = counter.load();
        registry.register_operation(spec).unwrap();
        assert_eq!(counter.load() - at, 2, "the registration bumps twice");
        assert_eq!(
            read(&registry),
            (1, vec![]),
            "Provisioning: open, not standing"
        );

        // Running: the member is seated.
        let at = counter.load();
        registry.provisioning_succeeded(&member).unwrap();
        assert_eq!(counter.load() - at, 2, "the seating bumps twice");
        assert_eq!(
            read(&registry),
            (0, vec![standing(&member, &source)]),
            "Running: standing with its session-child source, not open"
        );

        // A background operation beside it is open; the member stays standing.
        let background = background_spec("beside the member");
        let background_id = background.id.clone();
        let at = counter.load();
        registry.register_operation(background).unwrap();
        assert_eq!(counter.load() - at, 2);
        assert_eq!(read(&registry), (1, vec![standing(&member, &source)]));
        let at = counter.load();
        registry.provisioning_succeeded(&background_id).unwrap();
        assert_eq!(counter.load() - at, 2);
        assert_eq!(
            read(&registry),
            (1, vec![standing(&member, &source)]),
            "a running background operation is open; the standing list is unchanged"
        );

        // Two members: both, in operation id order.
        let (second_spec, second_source) = member_spec("second member");
        let second = second_spec.id.clone();
        registry.register_operation(second_spec).unwrap();
        registry.provisioning_succeeded(&second).unwrap();
        let mut both = vec![
            standing(&member, &source),
            standing(&second, &second_source),
        ];
        both.sort_by(|a, b| a.operation_id.cmp(&b.operation_id));
        assert_eq!(read(&registry), (1, both), "two members, in id order");

        // The background operation and the second member end.
        let at = counter.load();
        registry
            .fail_operation(&background_id, "the row ends it".into())
            .unwrap();
        assert_eq!(counter.load() - at, 2);
        registry.mark_retired(&second).unwrap();
        assert_eq!(read(&registry), (0, vec![standing(&member, &source)]));

        // Retiring: a retirement in flight is open and no longer standing.
        let at = counter.load();
        registry.request_retire(&member).unwrap();
        assert_eq!(counter.load() - at, 2, "the retirement's start bumps twice");
        assert_eq!(read(&registry), (1, vec![]), "Retiring: open, not standing");

        // Terminal: neither.
        let at = counter.load();
        registry.mark_retired(&member).unwrap();
        assert_eq!(counter.load() - at, 2, "the retirement's end bumps twice");
        assert_eq!(read(&registry), (0, vec![]), "terminal: neither");
    }

    /// What is counted open and never standing, and what a standing member
    /// without a readable source looks like: an operation in `Running` whose
    /// kind the authority does not hold is open; a member whose source the
    /// authority does not hold is standing with no source.
    #[test]
    fn a_running_operation_without_a_kind_is_open_and_a_member_without_a_source_has_none() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let (kindless_spec, _) = member_spec("kind removed");
        let kindless = kindless_spec.id.clone();
        registry.register_operation(kindless_spec).unwrap();
        registry.provisioning_succeeded(&kindless).unwrap();
        let (sourceless_spec, _) = member_spec("source removed");
        let sourceless = sourceless_spec.id.clone();
        registry.register_operation(sourceless_spec).unwrap();
        registry.provisioning_succeeded(&sourceless).unwrap();
        {
            // A recovered state can hold a status with no kind, or with no
            // source: the generated invariants admit both.
            let mut state = registry.write_state().unwrap();
            let mut machine_state = state.dsl.0.state().clone();
            machine_state
                .op_kinds
                .remove(&mm_dsl::OperationId::from_domain(&kindless).0);
            machine_state
                .op_sources
                .remove(&mm_dsl::OperationId::from_domain(&sourceless).0);
            state.dsl = DslAuthority(Box::new(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(machine_state).unwrap(),
            ));
        }
        let operations = registry
            .try_open_and_standing_member_operations()
            .expect("the registry's lock is free");
        assert_eq!(
            operations.open, 1,
            "the running operation whose kind is not held is open"
        );
        assert_eq!(
            operations.standing_members,
            vec![crate::session_quiescence::StandingMemberOperation {
                operation_id: sourceless,
                source: None,
            }],
            "the member whose source is not held is standing, with no source"
        );
    }
}
