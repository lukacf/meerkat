//! EphemeralSessionService — in-memory session lifecycle with no persistence.
//!
//! Each session gets a dedicated tokio task that exclusively owns the `Agent`.
//! Communication happens through channels, generalized from `SessionRuntime` in
//! `meerkat-rpc`.

use async_trait::async_trait;
use indexmap::IndexMap;
use meerkat_core::error::AgentError;
use meerkat_core::event::{AgentEvent, EventEnvelope, EventSourceIdentity};
use meerkat_core::image_content::{MissingBlobBehavior, hydrate_deferred_turn_state};
use meerkat_core::lifecycle::core_executor::{
    BoundSessionCommit, CoreApplyOutput, CoreApplyTerminal,
    CoreInteractionTerminalPublicationReceipt,
};
use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
use meerkat_core::service::{
    AppendSystemContextRequest, AppendSystemContextResult, CreateSessionRequest,
    DeferredPromptPolicy, MobToolAuthorityContext, SessionControlError, SessionError,
    SessionHistoryPage, SessionHistoryQuery, SessionInfo, SessionQuery, SessionService,
    SessionServiceCommsExt, SessionServiceControlExt, SessionServiceHistoryExt, SessionSummary,
    SessionUsage, SessionView, StageToolResultsDisposition, StageToolResultsRequest,
    StageToolResultsResult, StartTurnRequest, TurnToolOverlay,
};
use meerkat_core::session_document::{
    SessionArchiveDisposition, SessionArchiveRuntimeObservation, SessionDocumentEffect,
    SessionDocumentKey, SessionDocumentLifecycle, SessionDocumentMachineAuthority,
};
use meerkat_core::time_compat::SystemTime;
use meerkat_core::types::{ContentInput, RunResult, SessionId, ToolResult, Usage};
use meerkat_core::{
    CancelAfterBoundaryCommand, CancelAfterBoundarySender, ConsumedDeferredTurnInputs,
    DeferredFirstTurnPhase, InputId, RealtimeTranscriptApplyOutcome, RealtimeTranscriptEvent,
    RealtimeTranscriptMaterializedMessage, RunId, SessionDeferredTurnState, SessionLlmIdentity,
    SnapshotProjectionError, TurnStateHandle,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

// Tokio re-exports: on wasm32, use the crate-level alias (tokio_with_wasm).
#[cfg(target_arch = "wasm32")]
use crate::tokio;
#[cfg(target_arch = "wasm32")]
use crate::tokio::sync::{Mutex, OwnedSemaphorePermit, RwLock, mpsc, oneshot, watch};
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::{Mutex, OwnedSemaphorePermit, RwLock, mpsc, oneshot, watch};

#[cfg(test)]
use crate::staged_registry::MaterializationStatus;
use crate::staged_registry::{PromotionTicket, StagedSessionRegistry};
pub use crate::turn_admission::ObservedSessionTailKind;
use crate::turn_admission::{
    BeginOutcome, ClaimOutcome, RuntimeKeepAliveOutcome, RuntimeKeepAliveRequest,
    SessionTeardownAuthorization, StartTurnDispatchAuthorization, StartTurnDisposition,
    StartTurnDispositionOutcome, StartTurnPublicTerminal, TurnAdmissionPhase,
    TurnAdmissionProjection, TurnAdmissionSlot,
};

/// Capacity for the internal agent event channel.
const EVENT_CHANNEL_CAPACITY: usize = 256;

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
const LOSSLESS_EVENT_PROJECTION_WARN_DEPTH: usize = 1_024;

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
const LOSSLESS_EVENT_PROJECTION_WARN_INTERVAL_MS: u64 = 60_000;

/// Capacity for session command channel.
const COMMAND_CHANNEL_CAPACITY: usize = 8;

/// Store authority against which one actor-local HeadCanonical successor is
/// prepared.
#[derive(Debug, Clone)]
pub enum HeadCanonicalRuntimeBoundaryAuthority {
    Root,
    Successor {
        store_revision: u64,
        boundary_head: meerkat_core::session_store::SessionHead,
        committed_head_token: String,
    },
}

impl PartialEq for HeadCanonicalRuntimeBoundaryAuthority {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Root, Self::Root) => true,
            (
                Self::Successor {
                    store_revision: left_revision,
                    committed_head_token: left_token,
                    ..
                },
                Self::Successor {
                    store_revision: right_revision,
                    committed_head_token: right_token,
                    ..
                },
            ) => left_revision == right_revision && left_token == right_token,
            _ => false,
        }
    }
}

impl Eq for HeadCanonicalRuntimeBoundaryAuthority {}

impl HeadCanonicalRuntimeBoundaryAuthority {
    #[must_use]
    pub const fn root() -> Self {
        Self::Root
    }

    pub fn successor(
        store_revision: u64,
        boundary_head: meerkat_core::session_store::SessionHead,
        committed_head_token: String,
    ) -> Result<Self, meerkat_core::SessionStoreError> {
        if store_revision == 0 || committed_head_token.is_empty() {
            return Err(meerkat_core::SessionStoreError::Internal(
                "head-canonical successor authority requires a non-zero revision and token"
                    .to_string(),
            ));
        }
        let derived = meerkat_core::session_head_cas_token(&boundary_head)?;
        if derived != committed_head_token {
            return Err(
                meerkat_core::SessionStoreError::TranscriptRevisionConflict {
                    id: boundary_head.id,
                    expected: derived,
                    actual: committed_head_token,
                },
            );
        }
        Ok(Self::Successor {
            store_revision,
            boundary_head,
            committed_head_token: derived,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadCanonicalDeferredProjectionSource {
    LiveActorState,
    ExplicitOverride,
}

/// Exact bounded request sent to the actor that owns the live Session.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct HeadCanonicalRuntimeBoundaryPrepareRequest {
    authority: HeadCanonicalRuntimeBoundaryAuthority,
    observed_head: Option<meerkat_core::session_store::SessionHead>,
    deferred_turn_state: SessionDeferredTurnState,
    request_projection_token: String,
    blob_store: Arc<dyn meerkat_core::BlobStore>,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
impl HeadCanonicalRuntimeBoundaryPrepareRequest {
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        authority: HeadCanonicalRuntimeBoundaryAuthority,
        observed_head: Option<meerkat_core::session_store::SessionHead>,
        live_deferred_turn_state: SessionDeferredTurnState,
        projection_source: HeadCanonicalDeferredProjectionSource,
        deferred_turn_state_override: Option<SessionDeferredTurnState>,
        role: &str,
        blob_store: Arc<dyn meerkat_core::BlobStore>,
    ) -> Result<Self, AgentError> {
        let deferred_turn_state = match (projection_source, deferred_turn_state_override) {
            (HeadCanonicalDeferredProjectionSource::LiveActorState, None) => {
                live_deferred_turn_state
            }
            (HeadCanonicalDeferredProjectionSource::ExplicitOverride, Some(state)) => state,
            (HeadCanonicalDeferredProjectionSource::LiveActorState, Some(_)) => {
                return Err(AgentError::InternalError(
                    "live actor HeadCanonical projection cannot carry an explicit override"
                        .to_string(),
                ));
            }
            (HeadCanonicalDeferredProjectionSource::ExplicitOverride, None) => {
                return Err(AgentError::InternalError(
                    "explicit HeadCanonical projection is missing its deferred-turn override"
                        .to_string(),
                ));
            }
        };
        let projection = serde_json::to_vec(&(
            format!("{authority:?}"),
            observed_head.as_ref(),
            &deferred_turn_state,
            projection_source as u8,
            role,
        ))
        .map_err(|error| {
            AgentError::InternalError(format!(
                "failed to bind HeadCanonical request projection: {error}"
            ))
        })?;
        let request_projection_token = format!("{:x}", Sha256::digest(projection));
        Ok(Self {
            authority,
            observed_head,
            deferred_turn_state,
            request_projection_token,
            blob_store,
        })
    }

    pub fn into_parts(
        self,
    ) -> (
        HeadCanonicalRuntimeBoundaryAuthority,
        Option<meerkat_core::session_store::SessionHead>,
        SessionDeferredTurnState,
        String,
        Arc<dyn meerkat_core::BlobStore>,
    ) {
        (
            self.authority,
            self.observed_head,
            self.deferred_turn_state,
            self.request_projection_token,
            self.blob_store,
        )
    }
}

#[derive(Debug, Clone)]
pub struct PreparedHeadCanonicalRuntimeBoundary {
    committed: BoundSessionCommit,
    successor_head_token: String,
    conversation_digest: String,
    message_count: usize,
}

impl PreparedHeadCanonicalRuntimeBoundary {
    pub fn new(committed: BoundSessionCommit) -> Result<Self, meerkat_core::SessionStoreError> {
        let boundary = committed.head_canonical().ok_or_else(|| {
            meerkat_core::SessionStoreError::Internal(
                "actor-prepared boundary is not HeadCanonical".to_string(),
            )
        })?;
        let successor = boundary.mutation().successor_head();
        Ok(Self {
            successor_head_token: boundary.mutation().successor_head_token().to_string(),
            conversation_digest: successor.head_revision.clone(),
            message_count: usize::try_from(successor.message_count).map_err(|_| {
                meerkat_core::SessionStoreError::Internal(
                    "HeadCanonical successor message count exceeds host index range".to_string(),
                )
            })?,
            committed,
        })
    }

    #[must_use]
    pub fn committed(&self) -> &BoundSessionCommit {
        &self.committed
    }

    #[must_use]
    pub fn successor_head_token(&self) -> &str {
        &self.successor_head_token
    }

    #[must_use]
    pub fn conversation_digest(&self) -> &str {
        &self.conversation_digest
    }

    #[must_use]
    pub const fn message_count(&self) -> usize {
        self.message_count
    }

    #[must_use]
    pub fn into_committed(self) -> BoundSessionCommit {
        self.committed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadCanonicalRuntimeBoundaryAcknowledgeOutcome {
    Applied,
    AlreadyAcknowledgedExact,
}

/// Drive the canonical session-document archive authority for the standalone
/// profile and require its exact mechanical action vector before the service
/// mutates either live or archived registries.
fn authorize_standalone_archive(id: &SessionId) -> Result<(), SessionError> {
    let mut authority = SessionDocumentMachineAuthority::new();
    let document_key = SessionDocumentKey::new(id.to_string());
    authority
        .recover_session_lifecycle_terminal(document_key.clone(), SessionDocumentLifecycle::Active)
        .map_err(|error| {
            SessionError::Agent(AgentError::InternalError(format!(
                "generated session document authority rejected standalone lifecycle recovery for \
                 session {id}: {error}"
            )))
        })?;
    let effects = authority
        .archive_session_document(
            document_key,
            false,
            false,
            SessionArchiveRuntimeObservation::Absent,
        )
        .map_err(|error| {
            SessionError::Agent(AgentError::InternalError(format!(
                "generated session document authority rejected standalone archive for session \
                 {id}: {error}"
            )))
        })?;
    require_standalone_archive_verdict(id, effects)
}

fn require_standalone_archive_verdict(
    id: &SessionId,
    effects: Vec<SessionDocumentEffect>,
) -> Result<(), SessionError> {
    match effects.as_slice() {
        [
            SessionDocumentEffect::SessionArchiveResolved {
                disposition: SessionArchiveDisposition::Archive,
                write_document: false,
                retire_runtime: false,
            },
        ] => Ok(()),
        [
            SessionDocumentEffect::SessionArchiveResolved {
                disposition,
                write_document,
                retire_runtime,
            },
        ] => Err(SessionError::Agent(AgentError::InternalError(format!(
            "generated session document authority returned invalid standalone archive verdict \
                 for session {id}: disposition={disposition:?}, \
                 write_document={write_document}, retire_runtime={retire_runtime}"
        )))),
        [] => Err(SessionError::Agent(AgentError::InternalError(format!(
            "generated session document authority returned no standalone archive verdict for \
             session {id}"
        )))),
        _ => Err(SessionError::Agent(AgentError::InternalError(format!(
            "generated session document authority returned an ambiguous or unexpected standalone \
             archive effect vector for session {id}"
        )))),
    }
}

/// Synthetic typed gap marker. It carries sequence zero because it is not a
/// canonical session event.
fn stream_lagged_marker(session_id: SessionId, dropped: u64) -> EventEnvelope<AgentEvent> {
    EventEnvelope::new_session(
        session_id,
        0,
        None,
        AgentEvent::StreamTruncated {
            reason: meerkat_core::event::StreamTruncationReason::StreamLagged { dropped },
        },
    )
}

fn lag_aware_session_event_stream(
    session_id: SessionId,
    rx: tokio::sync::broadcast::Receiver<Arc<EventEnvelope<AgentEvent>>>,
) -> meerkat_core::comms::EventStream {
    Box::pin(futures::stream::unfold(
        (rx, session_id),
        |(mut rx, stream_session_id)| async move {
            match rx.recv().await {
                Ok(event) => Some((Arc::unwrap_or_clone(event), (rx, stream_session_id))),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(dropped)) => {
                    let marker = stream_lagged_marker(stream_session_id.clone(), dropped);
                    Some((marker, (rx, stream_session_id)))
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => None,
            }
        },
    ))
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
struct LosslessEventProjectionSink {
    tx: mpsc::UnboundedSender<QueuedLosslessEvent>,
    queued_events: Arc<AtomicUsize>,
    high_water_events: AtomicUsize,
    last_warning_at_ms: AtomicU64,
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
impl LosslessEventProjectionSink {
    fn new(
        tx: mpsc::UnboundedSender<QueuedLosslessEvent>,
        queued_events: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            tx,
            queued_events,
            high_water_events: AtomicUsize::new(0),
            last_warning_at_ms: AtomicU64::new(0),
        }
    }

    fn observe_backlog(&self, session_id: Option<&SessionId>) {
        let queued_events = self.queued_events.load(Ordering::Relaxed);
        let prior_high_water = self
            .high_water_events
            .fetch_max(queued_events, Ordering::Relaxed);
        let high_water_events = prior_high_water.max(queued_events);
        if queued_events < LOSSLESS_EVENT_PROJECTION_WARN_DEPTH {
            return;
        }

        let now_ms = SystemTime::now()
            .duration_since(meerkat_core::time_compat::UNIX_EPOCH)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        let mut last_warning_at_ms = self.last_warning_at_ms.load(Ordering::Relaxed);
        loop {
            if now_ms.saturating_sub(last_warning_at_ms)
                < LOSSLESS_EVENT_PROJECTION_WARN_INTERVAL_MS
            {
                return;
            }
            match self.last_warning_at_ms.compare_exchange_weak(
                last_warning_at_ms,
                now_ms,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => last_warning_at_ms = observed,
            }
        }

        tracing::warn!(
            session_id = ?session_id,
            queued_events,
            high_water_events,
            warning_threshold_events = LOSSLESS_EVENT_PROJECTION_WARN_DEPTH,
            degraded_event_projection = true,
            "lossless durable event projection backlog is growing"
        );
    }
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub(crate) struct QueuedLosslessEvent {
    envelope: Arc<EventEnvelope<AgentEvent>>,
    queued_events: Arc<AtomicUsize>,
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
impl QueuedLosslessEvent {
    pub(crate) fn new(
        envelope: Arc<EventEnvelope<AgentEvent>>,
        queued_events: Arc<AtomicUsize>,
    ) -> Self {
        queued_events.fetch_add(1, Ordering::Relaxed);
        Self {
            envelope,
            queued_events,
        }
    }

    pub(crate) fn envelope(&self) -> &EventEnvelope<AgentEvent> {
        self.envelope.as_ref()
    }
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
impl Drop for QueuedLosslessEvent {
    fn drop(&mut self) {
        self.queued_events.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub(crate) type LosslessEventProjectionStream =
    std::pin::Pin<Box<dyn futures::Stream<Item = QueuedLosslessEvent> + Send>>;

/// A session event subscription bound to the exact live actor incarnation
/// it attached to.
#[non_exhaustive]
pub struct LiveActorEventSubscription {
    /// The actor incarnation whose events `stream` carries.
    pub actor: LiveSessionActorWitness,
    /// Sequence space of the stream's envelope sequences.
    pub epoch: meerkat_core::comms::SessionEventEpoch,
    /// That incarnation's events; ends when the actor ends.
    pub stream: meerkat_core::comms::EventStream,
}

/// One session's event sequence space inside one session service, shared by
/// all of the session's actor incarnations (including one revived after
/// archive).
///
/// It allocates every envelope sequence, so a predecessor actor that is
/// still publishing (a shutdown drain, a turn stuck in a tool) never reuses a
/// sequence its successor allocated, and it names the journal of the
/// current incarnation, so an event published by a replaced incarnation is
/// reported on the current incarnation's stream as a typed gap instead of
/// being skipped silently.
pub(crate) struct SessionEventLine {
    epoch: meerkat_core::comms::SessionEventEpoch,
    allocated: std::sync::atomic::AtomicU64,
    current: std::sync::Mutex<std::sync::Weak<SessionEventJournal>>,
}

impl SessionEventLine {
    fn new() -> Self {
        Self::starting_at(0)
    }

    fn starting_at(allocated: u64) -> Self {
        Self {
            epoch: meerkat_core::comms::SessionEventEpoch::new(),
            allocated: std::sync::atomic::AtomicU64::new(allocated),
            current: std::sync::Mutex::new(std::sync::Weak::new()),
        }
    }

    /// Allocate the next sequence.
    fn allocate(&self) -> u64 {
        self.allocated
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1)
    }

    /// Newest allocated sequence.
    fn allocated(&self) -> u64 {
        self.allocated.load(Ordering::Acquire)
    }

    /// Reserve `count` sequences; returns the sequence just below the range.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    fn reserve(&self, count: u64) -> u64 {
        self.allocated.fetch_add(count, Ordering::AcqRel)
    }

    /// Give back the unused end `(keep, reserved_end]` of a reservation, if
    /// nothing was allocated after it. If something was, those numbers stay
    /// unused: numbering gaps with no events behind them.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    fn release_reservation(&self, reserved_end: u64, keep: u64) {
        if keep < reserved_end {
            let _ = self.allocated.compare_exchange(
                reserved_end,
                keep,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    /// Claim `(observed, through]` iff nothing was allocated since
    /// `observed` was read.
    fn try_claim(&self, observed: u64, through: u64) -> bool {
        self.allocated
            .compare_exchange(observed, through, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Record sequences assigned elsewhere (the durable event store).
    fn advance_to(&self, seq: u64) {
        self.allocated.fetch_max(seq, Ordering::AcqRel);
    }

    fn lock_current(&self) -> std::sync::MutexGuard<'_, std::sync::Weak<SessionEventJournal>> {
        self.current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn install(&self, journal: &Arc<SessionEventJournal>) {
        *self.lock_current() = Arc::downgrade(journal);
    }

    fn current(&self) -> Option<Arc<SessionEventJournal>> {
        self.lock_current().upgrade()
    }
}

/// A session's event line as a stored-only publication holds it
/// ([`EphemeralSessionService::stored_only_event_line`]): the publication
/// reserves its batch's sequences from the line, appends with the
/// reservation's floor, gives back what it did not use, and records the
/// canonical rows, exactly as a live actor's exact terminal batch does.
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub(crate) struct StoredOnlyEventLine {
    line: Arc<SessionEventLine>,
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
impl StoredOnlyEventLine {
    /// Reserve `count` sequences; returns the sequence just below the range.
    pub(crate) fn reserve(&self, count: u64) -> u64 {
        self.line.reserve(count)
    }

    /// Give back the unused end `(keep, reserved_end]` of a reservation, if
    /// nothing was allocated after it.
    pub(crate) fn release_reservation(&self, reserved_end: u64, keep: u64) {
        self.line.release_reservation(reserved_end, keep);
    }

    /// Record sequences the durable event store assigned.
    pub(crate) fn advance_to(&self, seq: u64) {
        self.line.advance_to(seq);
    }

    /// Newest allocated sequence.
    #[cfg(test)]
    pub(crate) fn allocated(&self) -> u64 {
        self.line.allocated()
    }
}

/// Tail of a session's durable event stream: the newest envelope sequence
/// the session published durably, possibly before a restart. A new sequence
/// space for such a session starts above it, so sequences stay monotonic
/// against the durable log and a restarted host keeps counting up.
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
#[async_trait]
pub(crate) trait SessionEventTailSource: Send + Sync {
    async fn durable_stream_tail(&self, id: &SessionId) -> Option<u64>;
}

struct RetainedSessionEvent {
    envelope: Arc<EventEnvelope<AgentEvent>>,
    bytes: usize,
    position: u64,
}

/// Bounded replay window of one actor incarnation.
struct SessionEventReplayWindow {
    /// Retained envelopes with their encoded size and the sequence position
    /// they stand for: an envelope's own sequence, or, for the typed gap
    /// marker of a replaced incarnation's late event, that event's sequence.
    retained: std::collections::VecDeque<RetainedSessionEvent>,
    /// Encoded bytes of `retained`.
    bytes: usize,
    /// Sequence of the newest envelope no longer retained: the newest evicted
    /// envelope, or the incarnation's starting sequence before any eviction.
    floor_seq: u64,
    /// Envelopes of this incarnation evicted from the window.
    evicted: u64,
}

/// Live publication and bounded replay for one actor incarnation's events.
///
/// Publication appends to the replay window and fans out to the live
/// broadcasts under one lock, and replaying subscriptions capture the window
/// and their live receiver under the same lock, so replay and live delivery
/// never overlap or leave a gap between them. Nothing is deep-copied under
/// the lock: the window holds shared envelopes.
pub(crate) struct SessionEventJournal {
    session_id: SessionId,
    session_event_tx: tokio::sync::broadcast::Sender<Arc<EventEnvelope<AgentEvent>>>,
    /// Owned-event broadcast reserved for the public synchronous raw receiver.
    /// Normal streams use the shared-envelope lane above, so large payloads
    /// are cloned only while a raw receiver is actually attached.
    raw_session_event_tx: tokio::sync::broadcast::Sender<EventEnvelope<AgentEvent>>,
    replay: std::sync::Mutex<SessionEventReplayWindow>,
    limits: meerkat_core::comms::SessionEventReplayLimits,
    line: Arc<SessionEventLine>,
    /// Sequence this incarnation starts after.
    start_seq: u64,
}

impl SessionEventJournal {
    /// A journal for a new incarnation, installed as the line's current one.
    fn install(
        session_id: SessionId,
        line: Arc<SessionEventLine>,
        limits: meerkat_core::comms::SessionEventReplayLimits,
    ) -> Arc<Self> {
        Self::install_with_live_capacity(session_id, line, limits, EVENT_CHANNEL_CAPACITY)
    }

    fn install_with_live_capacity(
        session_id: SessionId,
        line: Arc<SessionEventLine>,
        limits: meerkat_core::comms::SessionEventReplayLimits,
        live_capacity: usize,
    ) -> Arc<Self> {
        let (session_event_tx, session_event_rx) = tokio::sync::broadcast::channel(live_capacity);
        drop(session_event_rx);
        let (raw_session_event_tx, raw_session_event_rx) =
            tokio::sync::broadcast::channel(live_capacity);
        drop(raw_session_event_rx);
        let start_seq = line.allocated();
        let journal = Arc::new(Self {
            session_id,
            session_event_tx,
            raw_session_event_tx,
            replay: std::sync::Mutex::new(SessionEventReplayWindow {
                retained: std::collections::VecDeque::new(),
                bytes: 0,
                floor_seq: start_seq,
                evicted: 0,
            }),
            limits,
            line,
            start_seq,
        });
        journal.line.install(&journal);
        journal
    }

    fn lock_replay(&self) -> std::sync::MutexGuard<'_, SessionEventReplayWindow> {
        self.replay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn is_current(&self) -> bool {
        self.line
            .current()
            .is_some_and(|current| std::ptr::eq(Arc::as_ptr(&current), self))
    }

    fn publish(&self, envelope: Arc<EventEnvelope<AgentEvent>>) {
        // Measure and copy outside the lock.
        let bytes = meerkat_core::comms::encoded_envelope_len(envelope.as_ref());
        let raw_envelope =
            (self.raw_session_event_tx.receiver_count() > 0).then(|| envelope.as_ref().clone());
        let seq = envelope.seq;
        self.line.advance_to(seq);
        self.retain_and_send(envelope, bytes, seq);
        if let Some(raw_envelope) = raw_envelope {
            let _ = self.raw_session_event_tx.send(raw_envelope);
        }
        // A replaced incarnation still publishing (its shutdown drain, a
        // turn it could not interrupt): its event is on its own stream, and
        // the current incarnation's stream reports it as a typed gap.
        if !self.is_current()
            && let Some(current) = self.line.current()
        {
            current.publish_foreign_gap(seq);
        }
    }

    fn retain_and_send(
        &self,
        envelope: Arc<EventEnvelope<AgentEvent>>,
        bytes: usize,
        position: u64,
    ) {
        let mut replay = self.lock_replay();
        replay.retained.push_back(RetainedSessionEvent {
            envelope: Arc::clone(&envelope),
            bytes,
            position,
        });
        replay.bytes = replay.bytes.saturating_add(bytes);
        while replay.retained.len() > self.limits.max_envelopes
            || replay.bytes > self.limits.max_bytes
        {
            let Some(evicted) = replay.retained.pop_front() else {
                break;
            };
            replay.bytes = replay.bytes.saturating_sub(evicted.bytes);
            replay.floor_seq = replay.floor_seq.max(evicted.position);
            replay.evicted = replay.evicted.saturating_add(1);
        }
        let _ = self.session_event_tx.send(envelope);
    }

    /// Record, on this (current) incarnation's stream, that a replaced
    /// incarnation of the session published sequence `seq` on its own.
    fn publish_foreign_gap(&self, seq: u64) {
        let mut marker = stream_lagged_marker(self.session_id.clone(), 1);
        marker.event_id = self.line.epoch.marker_event_id(seq, 1);
        let marker = Arc::new(marker);
        let bytes = meerkat_core::comms::encoded_envelope_len(marker.as_ref());
        self.retain_and_send(marker, bytes, seq);
    }

    fn subscribe_raw(&self) -> tokio::sync::broadcast::Receiver<EventEnvelope<AgentEvent>> {
        self.raw_session_event_tx.subscribe()
    }

    fn epoch(&self) -> meerkat_core::comms::SessionEventEpoch {
        self.line.epoch
    }

    fn subscribe(
        &self,
        cursor: meerkat_core::comms::SessionEventCursor,
    ) -> Result<meerkat_core::comms::EventStream, meerkat_core::comms::StreamError> {
        use meerkat_core::comms::{SessionEventCursor, SessionEventCursorRejection};
        let reject = |reason| meerkat_core::comms::StreamError::CursorRejected { cursor, reason };
        let after = match cursor {
            SessionEventCursor::Live => None,
            SessionEventCursor::Earliest => Some(None),
            SessionEventCursor::After { epoch, seq } => {
                if epoch != self.line.epoch {
                    return Err(reject(SessionEventCursorRejection::EpochMismatch {
                        current: self.line.epoch,
                    }));
                }
                let tail = self.line.allocated();
                if seq > tail {
                    return Err(reject(SessionEventCursorRejection::AheadOfTail { tail }));
                }
                Some(Some(seq))
            }
            _ => return Err(reject(SessionEventCursorRejection::ReplayUnsupported)),
        };
        // Capture the window (shared envelopes only) and the live receiver
        // under the publication lock; copy nothing here.
        let (dropped, gap_position, replayed, rx) = {
            let replay = self.lock_replay();
            let (dropped, replayed) = match after {
                None => (0, Vec::new()),
                Some(None) => (
                    replay.evicted,
                    replay
                        .retained
                        .iter()
                        .map(|retained| Arc::clone(&retained.envelope))
                        .collect::<Vec<_>>(),
                ),
                Some(Some(after)) => {
                    // Sequences are monotonic per space, so the unretained
                    // span `(after, floor_seq]` is bounded by its width.
                    let dropped = if after < replay.floor_seq {
                        let span = replay.floor_seq - after;
                        if after >= self.start_seq {
                            span.min(replay.evicted)
                        } else {
                            span
                        }
                    } else {
                        0
                    };
                    // Resume right after the last retained entry whose
                    // position is at or below the cursor, so a typed marker
                    // that followed it is replayed, not stepped over, while
                    // a marker standing for a sequence the cursor already
                    // covers is not.
                    let first = replay
                        .retained
                        .iter()
                        .rposition(|retained| retained.position != 0 && retained.position <= after)
                        .map_or(0, |last_seen| last_seen + 1);
                    (
                        dropped,
                        replay
                            .retained
                            .iter()
                            .skip(first)
                            .map(|retained| Arc::clone(&retained.envelope))
                            .collect::<Vec<_>>(),
                    )
                }
            };
            (
                dropped,
                replay.floor_seq,
                replayed,
                self.session_event_tx.subscribe(),
            )
        };
        let gap = (dropped > 0).then(|| {
            let mut marker = stream_lagged_marker(self.session_id.clone(), dropped);
            marker.event_id = self.line.epoch.marker_event_id(gap_position, dropped);
            marker
        });
        let head = gap
            .into_iter()
            .chain(replayed.into_iter().map(Arc::unwrap_or_clone));
        Ok(Box::pin(futures::StreamExt::chain(
            futures::stream::iter(head),
            lag_aware_session_event_stream(self.session_id.clone(), rx),
        )))
    }
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
async fn publish_session_event_to_channels(
    lossless_event_projection_tx: &Arc<
        tokio::sync::Mutex<Option<Arc<LosslessEventProjectionSink>>>,
    >,
    event_journal: &SessionEventJournal,
    envelope: EventEnvelope<AgentEvent>,
) {
    let envelope = Arc::new(envelope);
    let lossless_sink = lossless_event_projection_tx.lock().await.clone();
    if let Some(lossless_sink) = lossless_sink.as_ref() {
        let queued = QueuedLosslessEvent::new(
            Arc::clone(&envelope),
            Arc::clone(&lossless_sink.queued_events),
        );
        if lossless_sink.tx.send(queued).is_err() {
            tracing::error!(
                session_id = ?envelope.source_session_id(),
                "lossless durable event projection sink closed"
            );
            let mut slot = lossless_event_projection_tx.lock().await;
            if slot
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, lossless_sink))
            {
                *slot = None;
            }
        } else {
            lossless_sink.observe_backlog(envelope.source_session_id());
        }
    }
    event_journal.publish(envelope);
}

#[cfg(test)]
mod session_event_stream_tests {
    use super::*;
    use futures::StreamExt;

    #[tokio::test]
    async fn lagged_session_subscription_yields_typed_gap_before_retained_events()
    -> Result<(), String> {
        let session_id = SessionId::new();
        let (tx, rx) = tokio::sync::broadcast::channel(2);
        let mut stream = lag_aware_session_event_stream(session_id.clone(), rx);

        for seq in 1..=3 {
            tx.send(Arc::new(EventEnvelope::new_session(
                session_id.clone(),
                seq,
                None,
                AgentEvent::StreamTruncated {
                    reason: meerkat_core::event::StreamTruncationReason::ChannelFull,
                },
            )))
            .map_err(|_| "test receiver unexpectedly closed".to_string())?;
        }

        let gap = stream
            .next()
            .await
            .ok_or_else(|| "expected lag marker".to_string())?;
        assert_eq!(gap.source_session_id(), Some(&session_id));
        assert_eq!(
            gap.seq, 0,
            "synthetic gap marker is not a canonical sequence"
        );
        assert!(matches!(
            gap.payload,
            AgentEvent::StreamTruncated {
                reason: meerkat_core::event::StreamTruncationReason::StreamLagged { dropped: 1 }
            }
        ));

        let retained = stream
            .next()
            .await
            .ok_or_else(|| "expected first retained event".to_string())?;
        assert_eq!(retained.seq, 2);
        Ok(())
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn lossless_projection_sink_receives_every_event_when_broadcast_lags()
    -> Result<(), String> {
        const EVENT_COUNT: u64 = 1_100;
        let session_id = SessionId::new();
        let journal = SessionEventJournal::install_with_live_capacity(
            session_id.clone(),
            Arc::new(SessionEventLine::new()),
            meerkat_core::comms::SessionEventReplayLimits {
                max_envelopes: 2,
                max_bytes: usize::MAX,
            },
            2,
        );
        let mut broadcast_stream = journal
            .subscribe(meerkat_core::comms::SessionEventCursor::Live)
            .map_err(|error| error.to_string())?;
        let (lossless_tx, mut lossless_rx) = mpsc::unbounded_channel::<QueuedLosslessEvent>();
        let queued_events = Arc::new(AtomicUsize::new(0));
        let lossless_sink = Arc::new(LosslessEventProjectionSink::new(lossless_tx, queued_events));
        let lossless_slot = Arc::new(tokio::sync::Mutex::new(Some(Arc::clone(&lossless_sink))));

        for seq in 1..=EVENT_COUNT {
            publish_session_event_to_channels(
                &lossless_slot,
                &journal,
                EventEnvelope::new_session(
                    session_id.clone(),
                    seq,
                    None,
                    AgentEvent::StreamTruncated {
                        reason: meerkat_core::event::StreamTruncationReason::ChannelFull,
                    },
                ),
            )
            .await;
        }
        *lossless_slot.lock().await = None;
        assert_eq!(
            lossless_sink.high_water_events.load(Ordering::Relaxed),
            EVENT_COUNT as usize
        );
        assert_ne!(
            lossless_sink.last_warning_at_ms.load(Ordering::Relaxed),
            0,
            "crossing the queue-depth threshold must arm a rate-limited warning"
        );
        drop(lossless_sink);

        let mut lossless_seqs = Vec::new();
        while let Some(event) = lossless_rx.recv().await {
            lossless_seqs.push(event.envelope().seq);
        }
        assert_eq!(lossless_seqs, (1..=EVENT_COUNT).collect::<Vec<_>>());

        let gap = broadcast_stream
            .next()
            .await
            .ok_or_else(|| "expected broadcast lag marker".to_string())?;
        assert!(matches!(
            gap.payload,
            AgentEvent::StreamTruncated {
                reason: meerkat_core::event::StreamTruncationReason::StreamLagged {
                    dropped: 1_098
                }
            }
        ));
        Ok(())
    }

    fn journal_event(session_id: &SessionId, seq: u64) -> Arc<EventEnvelope<AgentEvent>> {
        Arc::new(EventEnvelope::new_session(
            session_id.clone(),
            seq,
            None,
            AgentEvent::StreamTruncated {
                reason: meerkat_core::event::StreamTruncationReason::ChannelFull,
            },
        ))
    }

    fn limits(max_envelopes: usize) -> meerkat_core::comms::SessionEventReplayLimits {
        meerkat_core::comms::SessionEventReplayLimits {
            max_envelopes,
            max_bytes: usize::MAX,
        }
    }

    /// A journal on a fresh line, publishing through the line's allocator.
    fn journal(max_envelopes: usize) -> (SessionId, Arc<SessionEventJournal>) {
        let session_id = SessionId::new();
        let journal = SessionEventJournal::install(
            session_id.clone(),
            Arc::new(SessionEventLine::new()),
            limits(max_envelopes),
        );
        (session_id, journal)
    }

    fn publish_next(journal: &SessionEventJournal, session_id: &SessionId) -> u64 {
        let seq = journal.line.allocate();
        journal.publish(journal_event(session_id, seq));
        seq
    }

    fn after(journal: &SessionEventJournal, seq: u64) -> meerkat_core::comms::SessionEventCursor {
        meerkat_core::comms::SessionEventCursor::After {
            epoch: journal.epoch(),
            seq,
        }
    }

    async fn next_seqs(
        stream: &mut meerkat_core::comms::EventStream,
        count: usize,
    ) -> Result<Vec<u64>, String> {
        let mut seqs = Vec::with_capacity(count);
        for _ in 0..count {
            let envelope = stream
                .next()
                .await
                .ok_or_else(|| "stream ended early".to_string())?;
            seqs.push(envelope.seq);
        }
        Ok(seqs)
    }

    fn lagged_by(envelope: &EventEnvelope<AgentEvent>) -> Option<u64> {
        match envelope.payload {
            AgentEvent::StreamTruncated {
                reason: meerkat_core::event::StreamTruncationReason::StreamLagged { dropped },
            } if envelope.seq == 0 => Some(dropped),
            _ => None,
        }
    }

    #[tokio::test]
    async fn earliest_subscription_replays_events_published_before_it_attached()
    -> Result<(), String> {
        use meerkat_core::comms::SessionEventCursor;
        let (session_id, journal) = journal(1_024);
        for _ in 1..=3 {
            publish_next(&journal, &session_id);
        }
        let mut live = journal
            .subscribe(SessionEventCursor::Live)
            .map_err(|error| error.to_string())?;
        let mut earliest = journal
            .subscribe(SessionEventCursor::Earliest)
            .map_err(|error| error.to_string())?;
        let mut from_two = journal
            .subscribe(after(&journal, 2))
            .map_err(|error| error.to_string())?;
        publish_next(&journal, &session_id);

        assert_eq!(next_seqs(&mut earliest, 4).await?, vec![1, 2, 3, 4]);
        assert_eq!(next_seqs(&mut from_two, 2).await?, vec![3, 4]);
        assert_eq!(next_seqs(&mut live, 1).await?, vec![4]);
        Ok(())
    }

    #[tokio::test]
    async fn replay_older_than_the_window_yields_a_typed_gap_first() -> Result<(), String> {
        use meerkat_core::comms::SessionEventCursor;
        let (session_id, journal) = journal(3);
        for _ in 1..=5 {
            publish_next(&journal, &session_id);
        }
        let mut earliest = journal
            .subscribe(SessionEventCursor::Earliest)
            .map_err(|error| error.to_string())?;
        let gap = earliest.next().await.ok_or("expected a gap marker")?;
        assert_eq!(lagged_by(&gap), Some(2));
        assert_eq!(next_seqs(&mut earliest, 3).await?, vec![3, 4, 5]);

        let mut from_one = journal
            .subscribe(after(&journal, 1))
            .map_err(|error| error.to_string())?;
        let second_gap = from_one.next().await.ok_or("expected a gap marker")?;
        assert_eq!(lagged_by(&second_gap), Some(1));
        assert_eq!(next_seqs(&mut from_one, 3).await?, vec![3, 4, 5]);

        // The same gap replayed again carries the same event id, so a
        // consumer deduplicating by event id does not see it as new.
        let mut again = journal
            .subscribe(SessionEventCursor::Earliest)
            .map_err(|error| error.to_string())?;
        let replayed_gap = again.next().await.ok_or("expected a gap marker")?;
        assert_eq!(replayed_gap.event_id, gap.event_id);

        let mut retained = journal
            .subscribe(after(&journal, 3))
            .map_err(|error| error.to_string())?;
        publish_next(&journal, &session_id);
        assert_eq!(
            next_seqs(&mut retained, 3).await?,
            vec![4, 5, 6],
            "a retained cursor replays without a gap marker"
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_byte_budget_evicts_as_well_as_the_envelope_bound() -> Result<(), String> {
        use meerkat_core::comms::SessionEventCursor;
        let session_id = SessionId::new();
        let one = meerkat_core::comms::encoded_envelope_len(journal_event(&session_id, 1).as_ref());
        let journal = SessionEventJournal::install(
            session_id.clone(),
            Arc::new(SessionEventLine::new()),
            meerkat_core::comms::SessionEventReplayLimits {
                max_envelopes: 1_024,
                max_bytes: one * 2 + one / 2,
            },
        );
        for _ in 1..=5 {
            publish_next(&journal, &session_id);
        }
        let mut earliest = journal
            .subscribe(SessionEventCursor::Earliest)
            .map_err(|error| error.to_string())?;
        let gap = earliest.next().await.ok_or("expected a gap marker")?;
        assert_eq!(lagged_by(&gap), Some(3), "byte evictions are counted");
        assert_eq!(next_seqs(&mut earliest, 2).await?, vec![4, 5]);
        Ok(())
    }

    #[tokio::test]
    async fn cursor_ahead_of_the_tail_or_from_another_space_is_rejected_typed() -> Result<(), String>
    {
        use meerkat_core::comms::{
            SessionEventCursor, SessionEventCursorRejection, SessionEventEpoch, StreamError,
        };
        let (session_id, journal) = journal(1_024);
        publish_next(&journal, &session_id);
        let Err(ahead) = journal.subscribe(after(&journal, 7)) else {
            return Err("a cursor ahead of the tail must be rejected".to_string());
        };
        assert_eq!(
            ahead,
            StreamError::CursorRejected {
                cursor: after(&journal, 7),
                reason: SessionEventCursorRejection::AheadOfTail { tail: 1 },
            }
        );
        let foreign = SessionEventCursor::After {
            epoch: SessionEventEpoch::new(),
            seq: 0,
        };
        let Err(mismatch) = journal.subscribe(foreign) else {
            return Err("a cursor from another sequence space must be rejected".to_string());
        };
        assert_eq!(
            mismatch,
            StreamError::CursorRejected {
                cursor: foreign,
                reason: SessionEventCursorRejection::EpochMismatch {
                    current: journal.epoch(),
                },
            }
        );
        Ok(())
    }

    #[tokio::test]
    async fn successor_incarnation_continues_the_session_sequence() -> Result<(), String> {
        use meerkat_core::comms::SessionEventCursor;
        let session_id = SessionId::new();
        let line = Arc::new(SessionEventLine::new());
        let predecessor =
            SessionEventJournal::install(session_id.clone(), Arc::clone(&line), limits(1_024));
        for _ in 1..=4 {
            publish_next(&predecessor, &session_id);
        }
        drop(predecessor);

        let successor = SessionEventJournal::install(session_id.clone(), line, limits(1_024));
        assert_eq!(
            successor.start_seq, 4,
            "the successor continues after seq 4"
        );
        publish_next(&successor, &session_id);
        // A cursor from the predecessor stays meaningful: nothing the
        // successor published is skipped, and the predecessor's unretained
        // events are reported as a typed gap rather than silently lost.
        let mut from_predecessor = successor
            .subscribe(after(&successor, 2))
            .map_err(|error| error.to_string())?;
        let gap = from_predecessor
            .next()
            .await
            .ok_or("expected a gap marker")?;
        assert_eq!(lagged_by(&gap), Some(2));
        assert_eq!(next_seqs(&mut from_predecessor, 1).await?, vec![5]);

        let mut earliest = successor
            .subscribe(SessionEventCursor::Earliest)
            .map_err(|error| error.to_string())?;
        assert_eq!(
            next_seqs(&mut earliest, 1).await?,
            vec![5],
            "earliest is the current incarnation's first event, without a gap"
        );
        Ok(())
    }

    /// A replaced incarnation still publishing after its successor started
    /// (its shutdown drain, a turn it could not interrupt) allocates from the
    /// shared space: no sequence is reused, a cursor at its sequence is not
    /// rejected as ahead of the successor's tail, and the successor's stream
    /// reports the event as a typed gap instead of skipping it silently.
    #[tokio::test]
    async fn a_predecessor_publishing_after_its_successor_started_never_overlaps()
    -> Result<(), String> {
        let session_id = SessionId::new();
        let line = Arc::new(SessionEventLine::new());
        let predecessor =
            SessionEventJournal::install(session_id.clone(), Arc::clone(&line), limits(1_024));
        publish_next(&predecessor, &session_id);
        let successor =
            SessionEventJournal::install(session_id.clone(), Arc::clone(&line), limits(1_024));
        let mut successor_stream = successor
            .subscribe(meerkat_core::comms::SessionEventCursor::Earliest)
            .map_err(|error| error.to_string())?;

        let own = publish_next(&successor, &session_id);
        let late = publish_next(&predecessor, &session_id);
        let own_after = publish_next(&successor, &session_id);
        assert_eq!((own, late, own_after), (2, 3, 4), "one shared allocation");

        let first = successor_stream.next().await.ok_or("successor event")?;
        assert_eq!(first.seq, own);
        let gap = successor_stream.next().await.ok_or("typed gap")?;
        assert_eq!(
            lagged_by(&gap),
            Some(1),
            "the predecessor's late event is not silent"
        );
        let next = successor_stream.next().await.ok_or("successor event")?;
        assert_eq!(next.seq, own_after);

        let mut from_late = successor
            .subscribe(after(&successor, late))
            .map_err(|error| error.to_string())?;
        assert_eq!(
            next_seqs(&mut from_late, 1).await?,
            vec![own_after],
            "the predecessor's sequence is inside the shared tail, not ahead of it"
        );

        // Resuming right after the successor's own event replays the marker
        // that followed it: window [own 2, marker(pred 3), own 4], After(2).
        let mut from_own = successor
            .subscribe(after(&successor, own))
            .map_err(|error| error.to_string())?;
        let marker = from_own.next().await.ok_or("the marker after the cursor")?;
        assert_eq!(
            lagged_by(&marker),
            Some(1),
            "the marker is not stepped over"
        );
        assert_eq!(next_seqs(&mut from_own, 1).await?, vec![own_after]);
        Ok(())
    }

    /// Exact terminal batches plan against the shared allocation and claim
    /// the planned range only if nothing was allocated meanwhile; under
    /// contention with other allocations every sequence is still unique and
    /// every batch contiguous.
    #[test]
    fn terminal_batches_under_allocation_contention_stay_unique_and_contiguous()
    -> Result<(), String> {
        const THREADS: usize = 4;
        const ROUNDS: usize = 200;
        let line = Arc::new(SessionEventLine::new());
        let workers: Vec<_> = (0..THREADS)
            .map(|worker| {
                let line = Arc::clone(&line);
                std::thread::spawn(move || {
                    let mut journal = RuntimeInteractionTerminalJournal::default();
                    let mut seqs = Vec::new();
                    for round in 0..ROUNDS {
                        if (round + worker) % 2 == 0 {
                            seqs.push(vec![line.allocate()]);
                        } else {
                            let batch = (0..3)
                                .map(|_| AgentEvent::InteractionComplete {
                                    interaction_id: meerkat_core::InteractionId::new(),
                                    result: "done".to_owned(),
                                    structured_output: None,
                                })
                                .collect();
                            let (_, envelopes) = journal
                                .append_exact_batch(&line, batch)
                                .map_err(|error| error.to_string())?;
                            seqs.push(envelopes.iter().map(|envelope| envelope.seq).collect());
                        }
                    }
                    Ok::<_, String>(seqs)
                })
            })
            .collect();
        let mut all = Vec::new();
        for worker in workers {
            let batches = worker
                .join()
                .unwrap_or_else(|_| Err("worker panicked".to_string()))?;
            for batch in batches {
                assert!(
                    batch.windows(2).all(|pair| pair[1] == pair[0] + 1),
                    "a terminal batch is contiguous: {batch:?}"
                );
                all.extend(batch);
            }
        }
        let total = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), total, "no sequence is allocated twice");
        assert_eq!(line.allocated(), u64::try_from(total).unwrap_or(u64::MAX));
        Ok(())
    }

    /// Replay and live delivery never overlap or leave a gap, whenever a
    /// subscriber attaches relative to concurrent publication.
    #[test]
    fn subscriptions_racing_publication_see_every_event_exactly_once() -> Result<(), String> {
        use meerkat_core::comms::SessionEventCursor;
        const EVENTS: u64 = 2_000;
        const SUBSCRIBERS: usize = 16;
        // The live lane holds every event, so only the replay/live handover
        // is exercised (a lagging live lane is covered above).
        let session_id = SessionId::new();
        let journal = SessionEventJournal::install_with_live_capacity(
            session_id.clone(),
            Arc::new(SessionEventLine::new()),
            limits(usize::MAX),
            usize::try_from(EVENTS).unwrap_or(usize::MAX) + 1,
        );
        let publisher = {
            let journal = Arc::clone(&journal);
            std::thread::spawn(move || {
                for _ in 0..EVENTS {
                    publish_next(&journal, &session_id);
                }
            })
        };
        let mut subscriptions = Vec::with_capacity(SUBSCRIBERS);
        for _ in 0..SUBSCRIBERS {
            subscriptions.push(
                journal
                    .subscribe(SessionEventCursor::Earliest)
                    .map_err(|error| error.to_string())?,
            );
            std::thread::yield_now();
        }
        publisher
            .join()
            .map_err(|_| "publisher panicked".to_string())?;
        drop(journal);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(|error| error.to_string())?;
        for stream in subscriptions {
            let seqs: Vec<u64> = runtime.block_on(async move {
                stream
                    .map(|envelope| envelope.seq)
                    .collect::<Vec<_>>()
                    .await
            });
            assert_eq!(seqs, (1..=EVENTS).collect::<Vec<_>>());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Session state
// ---------------------------------------------------------------------------

/// Observable state of a session, projected from generated turn-admission
/// authority.
type SessionState = TurnAdmissionProjection;

/// A live session actor's turn activity, as published by its generated
/// turn-admission projection.
///
/// Obtained from [`EphemeralSessionService::session_activity_watch`]. It is
/// pinned to the actor it was taken from: when that actor exits, the watch
/// closes and the session reads as inactive.
#[derive(Debug, Clone)]
pub struct SessionActivityWatch {
    state_rx: watch::Receiver<SessionState>,
}

impl SessionActivityWatch {
    /// Whether the actor's turn is active as last published.
    pub fn is_active(&self) -> bool {
        self.state_rx.borrow().is_active
    }

    /// Resolve once the actor has no active turn. The current value is
    /// checked first, so a turn that already ended resolves at once; an actor
    /// that exited (closed watch) has no active turn either.
    pub async fn wait_inactive(&mut self) {
        let _closed = self.state_rx.wait_for(|state| !state.is_active).await;
    }
}

/// Snapshot of session metadata for read/list operations.
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    pub message_count: usize,
    pub total_tokens: u64,
    pub usage: Usage,
    pub last_assistant_text: Option<String>,
}

/// Bounded actor-owned transcript authority used to compare a live SessionTask
/// with the exact committed store boundary.
///
/// This carrier deliberately excludes the transcript body. Implementations
/// must derive it from their canonical live `Session`; runtime-backed wrappers
/// cannot silently omit the capability and force ordinary authority checks
/// back through an O(document) export.
/// The session task's last published transcript authority. Errors carry the
/// agent's message (the agent error type is not `Clone`).
type PublishedTranscriptAuthority = Result<SessionTranscriptAuthoritySnapshot, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTranscriptAuthoritySnapshot {
    // A lookup hint for the next Live open. No transcript or playback text
    // crosses this boundary. Settlement rechecks the exact channel in the actor.
    #[cfg(feature = "live")]
    playback_owner: Option<meerkat_core::LiveChannelId>,
    session_id: SessionId,
    transcript_revision: String,
    message_count: usize,
    mutation_generation: u64,
}

impl SessionTranscriptAuthoritySnapshot {
    pub fn from_session(session: &meerkat_core::Session) -> Result<Self, AgentError> {
        Ok(Self {
            session_id: session.id().clone(),
            #[cfg(feature = "live")]
            playback_owner: session
                .active_live_assistant_playback_target()
                .map(|target| meerkat_core::LiveChannelId::new(target.channel_id())),
            transcript_revision: session.transcript_content_digest().map_err(|error| {
                AgentError::InternalError(format!(
                    "failed to derive live transcript authority for session {}: {error}",
                    session.id()
                ))
            })?,
            message_count: session.messages().len(),
            // SessionTask replaces this placeholder with its actor-owned
            // monotonic generation before the snapshot crosses the service
            // boundary.
            mutation_generation: 0,
        })
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn transcript_revision(&self) -> &str {
        &self.transcript_revision
    }

    #[must_use]
    pub const fn message_count(&self) -> usize {
        self.message_count
    }

    #[must_use]
    pub const fn mutation_generation(&self) -> u64 {
        self.mutation_generation
    }

    fn bind_actor_generation(mut self, generation: u64) -> Self {
        self.mutation_generation = generation;
        self
    }
}

/// Transcript authority bound to one exact live actor incarnation.
///
/// The inner snapshot fences transcript ABA within the actor. The witness
/// fences remove-and-recreate ABA for the same logical `SessionId`.
#[derive(Clone)]
pub struct LiveSessionTranscriptAuthoritySnapshot {
    actor_witness: LiveSessionActorWitness,
    authority: SessionTranscriptAuthoritySnapshot,
}

impl LiveSessionTranscriptAuthoritySnapshot {
    #[cfg(feature = "live")]
    pub(crate) fn playback_owner(&self) -> Option<meerkat_core::LiveChannelId> {
        self.authority.playback_owner.clone()
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        self.authority.session_id()
    }

    #[must_use]
    pub fn transcript_revision(&self) -> &str {
        self.authority.transcript_revision()
    }

    #[must_use]
    pub const fn message_count(&self) -> usize {
        self.authority.message_count()
    }

    #[must_use]
    pub const fn mutation_generation(&self) -> u64 {
        self.authority.mutation_generation()
    }
}

impl PartialEq for LiveSessionTranscriptAuthoritySnapshot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(
            &self.actor_witness.incarnation,
            &other.actor_witness.incarnation,
        ) && self.authority == other.authority
    }
}

impl Eq for LiveSessionTranscriptAuthoritySnapshot {}

/// Opaque identity for one exact in-process session actor.
///
/// A [`SessionId`] names the logical session and is intentionally reusable
/// across actor recovery.  This witness instead names the concrete handle
/// stored in the session service registry.  Callers may clone and compare it,
/// but cannot manufacture authority over a replacement actor.
#[derive(Clone)]
pub struct LiveSessionActorWitness {
    session_id: SessionId,
    incarnation: Arc<LiveSessionActorIncarnation>,
}

struct LiveSessionActorIncarnation {
    live: AtomicBool,
    // Issued only at an exact fresh host mint. Retirement or a member
    // attachment ends it; neither a resume nor a registry entry can reissue it.
    standalone_mint: AtomicBool,
    transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
}

/// Where the actor owner expects the original ID allocation, before it
/// hydrates build options. A request to mint under a supplied ID is not one.
pub(crate) enum ActorMintOrigin {
    Allocated(Arc<meerkat_core::session::FreshSessionAllocation>),
    BuilderAllocates,
    Unclassified(Option<Arc<meerkat_core::session::FreshSessionAllocation>>),
}

impl ActorMintOrigin {
    pub(crate) fn from_request(req: &CreateSessionRequest) -> Self {
        let Some(build) = &req.build else {
            return Self::BuilderAllocates;
        };
        let allocation = build
            .resume_session
            .as_ref()
            .and_then(meerkat_core::Session::fresh_allocation);
        if build.mob_member_binding.is_some()
            || !matches!(
                build.session_build_intent(),
                meerkat_core::service::SessionBuildIntent::Mint
            )
        {
            return Self::Unclassified(allocation);
        }
        if build.resume_session.is_some() {
            return allocation.map_or(Self::Unclassified(None), Self::Allocated);
        }
        match &build.runtime_build_mode {
            meerkat_core::RuntimeBuildMode::StandaloneEphemeral => Self::BuilderAllocates,
            meerkat_core::RuntimeBuildMode::SessionOwned(_) => Self::Unclassified(None),
        }
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) fn durable_resume(self) -> Self {
        match self {
            Self::Allocated(allocation) => Self::Unclassified(Some(allocation)),
            Self::BuilderAllocates => Self::Unclassified(None),
            other => other,
        }
    }

    fn for_registration(
        self,
        id: &SessionId,
        snapshot: &Result<meerkat_core::Session, AgentError>,
    ) -> ActorAllocationAtInsert {
        let built = snapshot.as_ref().ok().filter(|session| session.id() == id);
        let built_allocation = built.and_then(meerkat_core::Session::fresh_allocation);
        let (allocation, eligible) = match self {
            Self::Allocated(original) => (Some(original), true),
            Self::BuilderAllocates => (built_allocation, true),
            Self::Unclassified(original) => (original.or(built_allocation), false),
        };
        let standalone = eligible && built.is_some_and(|session| matches!(
            session.try_session_metadata(), Ok(Some(metadata)) if metadata.mob_member_binding.is_none()
        ));
        ActorAllocationAtInsert {
            allocation,
            standalone,
        }
    }
}

struct ActorAllocationAtInsert {
    allocation: Option<Arc<meerkat_core::session::FreshSessionAllocation>>,
    standalone: bool,
}

impl ActorAllocationAtInsert {
    /// A refused create has not used the seed. Every successful create spends
    /// it, including a member or resumed actor, before the handle is visible.
    fn commit(self, actor: &LiveSessionActorWitness) {
        if self
            .allocation
            .is_some_and(|claim| claim.claim_for(actor.session_id()))
            && self.standalone
        {
            actor
                .incarnation
                .standalone_mint
                .store(true, Ordering::Release);
        }
    }
}

/// A session's turn finalization boundary was held when a non-waiting caller
/// tried to take it: a turn (or another boundary holder) has it now. Nothing
/// was asked of the actor. It grants nothing and prescribes no retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the session's turn boundary is held")]
pub struct TurnBoundaryHeld;

/// Why a non-waiting controller pin returned no client.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TryPinControllerError {
    /// The session's turn boundary is held now; nothing was asked of the
    /// actor.
    #[error("the session's turn boundary is held")]
    TurnBoundaryHeld,
    /// The exact actor could not be pinned: it is gone, replaced or failed.
    #[error(transparent)]
    Session(SessionError),
}

/// One-shot publication cell for the exact actor inserted by a service create.
///
/// The slot lives at the ephemeral registry boundary so both native and wasm
/// persistent facades can publish the witness synchronously after insertion,
/// before an eager first turn reaches its first suspension point.
#[derive(Clone, Default)]
pub struct LiveSessionActorWitnessSlot {
    witness: Arc<OnceLock<LiveSessionActorWitness>>,
}

impl LiveSessionActorWitnessSlot {
    /// Capture the exact actor witness once it has been published by the
    /// session service. An empty slot proves only that actor construction did
    /// not reach its atomic registry-publication boundary.
    pub fn witness(&self) -> Option<LiveSessionActorWitness> {
        self.witness.get().cloned()
    }

    /// Publish the service-minted actor identity at registry insertion.
    #[doc(hidden)]
    pub fn publish(&self, witness: LiveSessionActorWitness) -> Result<(), SessionError> {
        self.witness.set(witness).map_err(|duplicate| {
            SessionError::Agent(AgentError::InternalError(format!(
                "live actor witness for session {} was published more than once",
                duplicate.session_id()
            )))
        })
    }
}

impl LiveSessionActorWitness {
    fn new(
        session_id: SessionId,
        transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    ) -> Self {
        Self {
            session_id,
            incarnation: Arc::new(LiveSessionActorIncarnation {
                live: AtomicBool::new(true),
                standalone_mint: AtomicBool::new(false),
                transient_turn_context_state,
            }),
        }
    }

    /// Whether this exact live actor still holds its host's fresh standalone
    /// mint. A negative answer is unknown, not evidence that it is a member.
    pub fn is_current_standalone_mint(&self) -> bool {
        self.is_live() && self.incarnation.standalone_mint.load(Ordering::Acquire)
    }

    /// End the standalone evidence before a mob attaches this actor. This
    /// only removes evidence and cannot affect a replacement actor.
    pub fn relinquish_standalone_mint(&self) {
        self.incarnation
            .standalone_mint
            .store(false, Ordering::Release);
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    fn is_handle(&self, handle: &SessionHandle) -> bool {
        self.session_id == handle.actor_witness.session_id
            && Arc::ptr_eq(&self.incarnation, &handle.actor_witness.incarnation)
    }

    fn same_incarnation(&self, other: &Self) -> bool {
        self.session_id == other.session_id && Arc::ptr_eq(&self.incarnation, &other.incarnation)
    }

    /// Whether this exact actor incarnation has not been revoked.
    ///
    /// Session registries revoke a witness before removing or replacing its
    /// actor. Callers that sample this while holding the registry's stable
    /// lifecycle boundary can therefore use it as an exact-incarnation
    /// liveness check, never as logical-session authority by itself.
    pub fn is_live(&self) -> bool {
        self.incarnation.live.load(Ordering::Acquire)
    }

    /// This exact actor incarnation as executor attachments identify it (see
    /// [`meerkat_core::lifecycle::CoreExecutorActorIdentity`]): an
    /// observation for comparison with the actor an attachment serves, not
    /// authority.
    pub fn executor_actor_identity(&self) -> meerkat_core::lifecycle::CoreExecutorActorIdentity {
        meerkat_core::lifecycle::CoreExecutorActorIdentity::new(self.incarnation.clone())
    }

    fn revoke(&self) {
        self.incarnation
            .transient_turn_context_state
            .revoke_boundary_actor();
        self.incarnation.live.store(false, Ordering::Release);
    }
}

/// A live MCP attachment attempt observed only while the actor incarnation
/// that attached it is still the live one: every observation checks that
/// witness before and after its read, so a replaced or retired actor answers
/// `NotCurrent` and its successor's router is never consulted.
struct ActorBoundAttempt {
    actor: LiveSessionActorWitness,
    inner: Arc<dyn meerkat_core::mcp_attachment::McpAttachmentAttemptObserver>,
}

impl ActorBoundAttempt {
    fn bind(
        mut receipt: meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
        actor: LiveSessionActorWitness,
    ) -> meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt {
        receipt.attempt = receipt
            .attempt
            .observed_through(|inner| Arc::new(Self { actor, inner }));
        receipt
    }

    fn current(
        &self,
        readiness: meerkat_core::mcp_attachment::McpAttachmentReadiness,
    ) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
        if self.actor.is_live() {
            readiness
        } else {
            meerkat_core::mcp_attachment::McpAttachmentReadiness::NotCurrent
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl meerkat_core::mcp_attachment::McpAttachmentAttemptObserver for ActorBoundAttempt {
    async fn observe(&self, tool: &str) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
        if !self.actor.is_live() {
            return meerkat_core::mcp_attachment::McpAttachmentReadiness::NotCurrent;
        }
        let readiness = self.inner.observe(tool).await;
        self.current(readiness)
    }

    async fn wait(
        &self,
        tool: &str,
        timeout: std::time::Duration,
    ) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
        if !self.actor.is_live() {
            return meerkat_core::mcp_attachment::McpAttachmentReadiness::NotCurrent;
        }
        let readiness = self.inner.wait(tool, timeout).await;
        self.current(readiness)
    }

    async fn setup_failure(&self) -> Option<meerkat_core::mcp_attachment::McpStdioSetupFailure> {
        if !self.actor.is_live() {
            return None;
        }
        let failure = self.inner.setup_failure().await;
        self.actor.is_live().then_some(failure).flatten()
    }

    /// Host and operator only, never model context
    /// ([`meerkat_core::mcp_attachment::McpStdioStderrTail`]).
    async fn stderr_tail(&self) -> Option<meerkat_core::mcp_attachment::McpStdioStderrTail> {
        if !self.actor.is_live() {
            return None;
        }
        let tail = self.inner.stderr_tail().await;
        self.actor.is_live().then_some(tail).flatten()
    }
}

#[cfg(test)]
mod actor_bound_attempt_tests {
    use super::*;
    use meerkat_core::mcp_attachment::{
        LiveMcpAttachmentReceipt, McpAttachmentAttempt, McpAttachmentAttemptObserver,
        McpAttachmentOutcome, McpAttachmentReadiness, McpStdioSetupFailure,
        McpStdioSetupFailureClass, McpStdioSetupPhase, McpStdioStderrTail,
    };

    /// Always usable; revokes `revoke_during` while it reads, when set.
    struct UsableInner {
        revoke_during: Option<LiveSessionActorWitness>,
    }

    impl UsableInner {
        fn answer(&self) -> McpAttachmentReadiness {
            if let Some(actor) = &self.revoke_during {
                actor.revoke();
            }
            McpAttachmentReadiness::Usable {
                connection_generation: 7,
            }
        }
    }

    #[async_trait]
    impl McpAttachmentAttemptObserver for UsableInner {
        async fn observe(&self, _tool: &str) -> McpAttachmentReadiness {
            self.answer()
        }

        async fn wait(&self, _tool: &str, _timeout: std::time::Duration) -> McpAttachmentReadiness {
            self.answer()
        }

        async fn setup_failure(&self) -> Option<McpStdioSetupFailure> {
            self.answer();
            Some(McpStdioSetupFailure::new(
                "tools",
                3,
                McpStdioSetupPhase::Initialize,
                McpStdioSetupFailureClass::TimedOut,
                true,
            ))
        }

        async fn stderr_tail(&self) -> Option<McpStdioStderrTail> {
            self.answer();
            Some(McpStdioStderrTail::new("tail".to_string(), 4, false, true))
        }
    }

    fn bound(
        actor: &LiveSessionActorWitness,
        revoke_during: Option<LiveSessionActorWitness>,
    ) -> LiveMcpAttachmentReceipt {
        ActorBoundAttempt::bind(
            LiveMcpAttachmentReceipt {
                outcome: McpAttachmentOutcome {
                    persisted: false,
                    staged: true,
                },
                attempt: McpAttachmentAttempt::new(
                    "tools",
                    Arc::new(UsableInner { revoke_during }),
                ),
            },
            actor.clone(),
        )
    }

    fn actor() -> LiveSessionActorWitness {
        LiveSessionActorWitness::new(
            SessionId::new(),
            meerkat_core::TransientTurnContextStateHandle::new(),
        )
    }

    /// The attempt answers only while the actor incarnation that attached
    /// it is live, checked before and after each read.
    #[tokio::test]
    async fn an_attempt_answers_only_while_its_attaching_actor_is_live() {
        let live = actor();
        let receipt = bound(&live, None);
        assert_eq!(
            receipt.attempt.observe("echo").await,
            McpAttachmentReadiness::Usable {
                connection_generation: 7
            }
        );
        live.revoke();
        assert_eq!(
            receipt.attempt.observe("echo").await,
            McpAttachmentReadiness::NotCurrent
        );
        assert_eq!(
            receipt
                .attempt
                .wait("echo", std::time::Duration::from_millis(10))
                .await,
            McpAttachmentReadiness::NotCurrent
        );

        // Replaced while the read was in flight: caught after it.
        let replaced = actor();
        let receipt = bound(&replaced, Some(replaced.clone()));
        assert_eq!(
            receipt.attempt.observe("echo").await,
            McpAttachmentReadiness::NotCurrent
        );
        let replaced = actor();
        let receipt = bound(&replaced, Some(replaced.clone()));
        assert_eq!(
            receipt
                .attempt
                .wait("echo", std::time::Duration::from_millis(10))
                .await,
            McpAttachmentReadiness::NotCurrent
        );
    }

    /// The attempt's setup failure and stderr tail are forwarded only while
    /// the attaching actor is live, checked before and after each read.
    #[tokio::test]
    async fn setup_diagnostics_answer_only_while_the_attaching_actor_is_live() {
        let live = actor();
        let receipt = bound(&live, None);
        assert_eq!(
            receipt
                .attempt
                .setup_failure()
                .await
                .map(|failure| failure.attempt),
            Some(3)
        );
        assert_eq!(
            receipt.attempt.stderr_tail().await.map(|tail| tail.text),
            Some("tail".to_string())
        );
        live.revoke();
        assert!(receipt.attempt.setup_failure().await.is_none());
        assert!(receipt.attempt.stderr_tail().await.is_none());

        // Replaced while the read was in flight: caught after it.
        let replaced = actor();
        let receipt = bound(&replaced, Some(replaced.clone()));
        assert!(receipt.attempt.setup_failure().await.is_none());
        let replaced = actor();
        let receipt = bound(&replaced, Some(replaced.clone()));
        assert!(receipt.attempt.stderr_tail().await.is_none());
    }
}

impl PartialEq for LiveSessionActorWitness {
    fn eq(&self, other: &Self) -> bool {
        self.session_id == other.session_id && Arc::ptr_eq(&self.incarnation, &other.incarnation)
    }
}

impl Eq for LiveSessionActorWitness {}

impl std::fmt::Debug for LiveSessionActorWitness {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LiveSessionActorWitness")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl meerkat_core::lifecycle::CoreExecutorActorIncarnation for LiveSessionActorIncarnation {
    fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }
}

/// Service-owned registry for exact in-process session actor incarnations.
///
/// A logical [`SessionId`] may be reused after recovery, so removal is fenced
/// by [`LiveSessionActorWitness`] identity. Removing actor A can therefore
/// never revoke or remove a later actor B for the same logical session.
#[derive(Default)]
pub struct LiveSessionActorRegistry {
    current: std::sync::Mutex<IndexMap<SessionId, LiveSessionActorWitness>>,
}

impl LiveSessionActorRegistry {
    fn lock_current(
        &self,
    ) -> std::sync::MutexGuard<'_, IndexMap<SessionId, LiveSessionActorWitness>> {
        self.current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mint, store, and synchronously publish one exact actor incarnation.
    ///
    /// Existing current actors are never replaced implicitly. If slot
    /// publication fails, the newly stored incarnation is removed and
    /// revoked before this method returns.
    pub fn insert_and_publish(
        &self,
        slot: &LiveSessionActorWitnessSlot,
        session_id: SessionId,
        transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    ) -> Result<LiveSessionActorWitness, SessionError> {
        let mut current = self.lock_current();
        if current.contains_key(&session_id) {
            return Err(SessionError::Agent(AgentError::InternalError(format!(
                "live session actor is already registered: {session_id}"
            ))));
        }

        let witness =
            LiveSessionActorWitness::new(session_id.clone(), transient_turn_context_state);
        current.insert(session_id.clone(), witness.clone());
        if let Err(error) = slot.publish(witness.clone()) {
            let removed = current.swap_remove(&session_id);
            drop(current);
            if let Some(removed) = removed {
                removed.revoke();
            }
            return Err(error);
        }

        Ok(witness)
    }

    /// Return the exact actor currently registered for a logical session.
    pub fn current(&self, session_id: &SessionId) -> Option<LiveSessionActorWitness> {
        self.lock_current().get(session_id).cloned()
    }

    /// Return whether a logical session currently has a registered actor.
    pub fn contains(&self, session_id: &SessionId) -> bool {
        self.lock_current().contains_key(session_id)
    }

    /// Remove and synchronously revoke `witness` only if it is still current.
    pub fn compare_remove(&self, witness: &LiveSessionActorWitness) -> bool {
        let removed = {
            let mut current = self.lock_current();
            match current.get(witness.session_id()) {
                Some(candidate) if candidate == witness => {
                    current.swap_remove(witness.session_id())
                }
                Some(_) | None => None,
            }
        };
        let Some(removed) = removed else {
            return false;
        };
        removed.revoke();
        true
    }

    /// Remove and synchronously revoke whichever actor is currently registered.
    ///
    /// This session-scoped operation is only for callers that own the service's
    /// archive/discard boundary and therefore exclude replacement. Delayed or
    /// incarnation-scoped cleanup must use [`Self::compare_remove`] instead.
    pub fn remove_current(&self, session_id: &SessionId) -> bool {
        let removed = self.lock_current().swap_remove(session_id);
        let Some(removed) = removed else {
            return false;
        };
        removed.revoke();
        true
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod live_session_actor_registry_tests {
    use super::*;

    fn transient_turn_context_state() -> meerkat_core::TransientTurnContextStateHandle {
        meerkat_core::TransientTurnContextStateHandle::new()
    }

    #[test]
    fn duplicate_current_actor_is_rejected_without_replacement() {
        let registry = LiveSessionActorRegistry::default();
        let session_id = SessionId::new();
        let first_slot = LiveSessionActorWitnessSlot::default();
        let first = registry
            .insert_and_publish(
                &first_slot,
                session_id.clone(),
                transient_turn_context_state(),
            )
            .expect("first actor should register");
        let duplicate_slot = LiveSessionActorWitnessSlot::default();

        let error = registry
            .insert_and_publish(
                &duplicate_slot,
                session_id.clone(),
                transient_turn_context_state(),
            )
            .expect_err("a current actor must not be replaced implicitly");

        assert!(error.to_string().contains("already registered"));
        assert_eq!(registry.current(&session_id), Some(first.clone()));
        assert_eq!(first_slot.witness(), Some(first.clone()));
        assert!(duplicate_slot.witness().is_none());
        assert!(first.is_live());
        assert!(!first.is_current_standalone_mint());
    }

    #[test]
    fn standalone_evidence_ends_for_the_exact_actor_only() {
        let seed = meerkat_core::Session::new();
        let actor =
            || LiveSessionActorWitness::new(seed.id().clone(), transient_turn_context_state());
        let prepare = |standalone| ActorAllocationAtInsert {
            allocation: seed.fresh_allocation(),
            standalone,
        };
        let first = actor();
        drop(prepare(true)); // preparation refused before registry insertion
        assert!(!first.is_current_standalone_mint());
        prepare(true).commit(&first);
        let observed = first.clone();
        assert!(observed.is_current_standalone_mint());
        first.relinquish_standalone_mint();
        assert!(observed.is_live());
        assert!(!observed.is_current_standalone_mint());
        first.revoke();

        let replacement = actor();
        assert_ne!(observed, replacement);
        prepare(true).commit(&replacement);
        assert!(!replacement.is_current_standalone_mint());
        assert!(replacement.is_live());
    }

    #[test]
    fn member_registration_spends_the_allocation_without_attesting_a_root() {
        let seed = meerkat_core::Session::new();
        let actor = LiveSessionActorWitness::new(seed.id().clone(), transient_turn_context_state());
        ActorAllocationAtInsert {
            allocation: seed.fresh_allocation(),
            standalone: false,
        }
        .commit(&actor);
        assert!(!actor.is_current_standalone_mint());
        assert!(
            !seed
                .fresh_allocation()
                .expect("original seed")
                .claim_for(seed.id())
        );
    }

    #[test]
    fn stale_compare_remove_cannot_remove_or_revoke_replacement() {
        let registry = LiveSessionActorRegistry::default();
        let session_id = SessionId::new();
        let actor_a = registry
            .insert_and_publish(
                &LiveSessionActorWitnessSlot::default(),
                session_id.clone(),
                transient_turn_context_state(),
            )
            .expect("actor A should register");
        assert!(registry.remove_current(&session_id));
        assert!(!actor_a.is_live());

        let actor_b = registry
            .insert_and_publish(
                &LiveSessionActorWitnessSlot::default(),
                session_id.clone(),
                transient_turn_context_state(),
            )
            .expect("actor B should register");

        assert!(!registry.compare_remove(&actor_a));
        assert_eq!(registry.current(&session_id), Some(actor_b.clone()));
        assert!(actor_b.is_live());
    }

    #[test]
    fn exact_current_actor_remove_revokes_and_clears_registration() {
        let registry = LiveSessionActorRegistry::default();
        let session_id = SessionId::new();
        let actor_b = registry
            .insert_and_publish(
                &LiveSessionActorWitnessSlot::default(),
                session_id.clone(),
                transient_turn_context_state(),
            )
            .expect("actor B should register");

        assert!(registry.compare_remove(&actor_b));
        assert!(!actor_b.is_live());
        assert!(!registry.contains(&session_id));
        assert!(registry.current(&session_id).is_none());
    }
}

/// Internal result of one admitted session turn.
///
/// The public turn result intentionally preserves the original `AgentError`.
/// Runtime-backed callers additionally consume the exact machine-terminal
/// witness produced by the concrete agent after its current run was admitted.
#[derive(Debug)]
pub(crate) struct SessionTurnExecutionOutcome {
    pub(crate) result: Result<RunResult, meerkat_core::error::AgentError>,
    pub(crate) machine_terminal_failure:
        Result<Option<meerkat_core::TurnErrorMetadata>, meerkat_core::error::AgentError>,
}

impl SessionTurnExecutionOutcome {
    fn without_machine_terminal(
        result: Result<RunResult, meerkat_core::error::AgentError>,
    ) -> Self {
        Self {
            result,
            machine_terminal_failure: Ok(None),
        }
    }

    pub(crate) fn into_runtime_parts(
        self,
    ) -> Result<
        (
            Result<RunResult, meerkat_core::error::AgentError>,
            Option<meerkat_core::TurnErrorMetadata>,
        ),
        meerkat_core::error::AgentError,
    > {
        let machine_terminal_failure = self.machine_terminal_failure?;
        if self.result.is_ok() && machine_terminal_failure.is_some() {
            return Err(meerkat_core::error::AgentError::InternalError(
                "runtime turn returned success with a machine-terminal failure witness".to_string(),
            ));
        }
        Ok((self.result, machine_terminal_failure))
    }

    fn into_public_result(self) -> Result<RunResult, meerkat_core::error::AgentError> {
        let (result, _machine_terminal_failure) = self.into_runtime_parts()?;
        result
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Commands sent from the service to a session task.
enum SessionCommand {
    /// Attach one reviewed MCP server to the exact actor's own router,
    /// between turns.
    AttachMcpServer {
        expected_actor: LiveSessionActorWitness,
        attachment: Box<meerkat_core::mcp_attachment::LiveMcpAttachment>,
        reply_tx: oneshot::Sender<
            Result<
                meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
                meerkat_core::mcp_attachment::LiveMcpAttachError,
            >,
        >,
    },
    /// Remove only the installed connection of this exact live add.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    RetireMcpServer {
        expected_actor: LiveSessionActorWitness,
        attempt: meerkat_core::mcp_attachment::McpAttachmentAttempt,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::mcp_attachment::LiveMcpAttachError>>,
    },
    /// Setup-only query against the exact actor already owning the client.
    PinControllerClient {
        expected_actor: LiveSessionActorWitness,
        reply_tx: oneshot::Sender<Result<meerkat_core::ControllerModelClient, AgentError>>,
    },
    /// Execute through the already-materialized agent without committing the
    /// bridge request or result to its canonical Session document.
    StartLiveBridgeOperation {
        request: LiveBridgeSessionOperationRequest,
        cancellation: tokio::sync::watch::Receiver<bool>,
        accepted_tx: oneshot::Sender<
            Result<LiveBridgeSessionOperationTerminalReceiver, meerkat_core::error::AgentError>,
        >,
    },
    /// Side-effect-free eligibility preflight for the exact live member.
    ValidateLiveBridgeMemberEligibility {
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    StartTurn {
        prompt: meerkat_core::types::ContentInput,
        /// Ordinary ordered System messages appended at this admitted turn
        /// boundary, immediately before the turn-authored transcript rows.
        system_messages: Vec<String>,
        /// Host-attached injected context materialized as typed
        /// injected-context user messages before the turn's user message.
        injected_context: Vec<meerkat_core::types::ContentInput>,
        runtime: Box<meerkat_core::service::StartTurnRuntimeSemantics>,
        /// Runtime facts of the dispatched run; empty for a direct turn.
        run_context: Box<RuntimeTurnRunContext>,
        event_tx: Option<mpsc::Sender<EventEnvelope<AgentEvent>>>,
        result_tx: oneshot::Sender<SessionTurnExecutionOutcome>,
        active_admission: Option<RuntimeContextAdmissionGuard>,
    },
    ReplaceClient {
        client: Arc<dyn meerkat_core::AgentLlmClient>,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    HotSwapLlmIdentity {
        client: Arc<dyn meerkat_core::AgentLlmClient>,
        // Boxed: identity + request policy are large inline values (typed
        // provider-params carrier); keep command variants size-balanced.
        identity: Box<SessionLlmIdentity>,
        request_policy: Box<meerkat_core::SessionLlmRequestPolicy>,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    StageToolFilter {
        filter: meerkat_core::ToolFilter,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    SetToolVisibilityState {
        // Boxed: the visibility state carries full ToolName-keyed catalogs.
        state: Option<Box<meerkat_core::SessionToolVisibilityState>>,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    SyncSessionFromDurableSnapshot {
        // Boxed: a full Session is by far the largest payload on this channel.
        session: Box<meerkat_core::Session>,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    /// Export the full session (messages + metadata) for persistence.
    ExportSession {
        reply_tx: oneshot::Sender<Result<meerkat_core::Session, AgentError>>,
    },
    /// Observe only exact transcript authority; never export the full body.
    ObserveSessionTranscriptAuthority {
        reply_tx: oneshot::Sender<Result<SessionTranscriptAuthoritySnapshot, AgentError>>,
    },
    /// Export only if the actor still has the exact observed transcript
    /// generation and authority.
    ExportSessionIfTranscriptAuthority {
        expected: SessionTranscriptAuthoritySnapshot,
        reply_tx: oneshot::Sender<Result<Option<meerkat_core::Session>, AgentError>>,
    },
    /// Classify a callback-result batch against actor-owned canonical
    /// transcript state without exporting that state across the command seam.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    ClassifyCallbackResultIngress {
        results: Vec<ToolResult>,
        reply_tx: oneshot::Sender<
            Result<meerkat_core::session::CallbackResultIngress, AgentError>,
        >,
    },
    ReconcileRuntimeCompactionProjections {
        intents: Vec<meerkat_core::CompactionProjectionIntent>,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    /// Publish what the build queued on the agent's event channel, for a
    /// create made with [`BuildEventPublication::ByCaller`]. It publishes
    /// nothing once the session's first turn has started.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    PublishBuildEvents {
        reply_tx: oneshot::Sender<()>,
    },
    AbortUncommittedCompactionProjections {
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    ExecutionSnapshot {
        reply_tx: oneshot::Sender<
            Result<Option<meerkat_core::AgentExecutionSnapshot>, SnapshotProjectionError>,
        >,
    },
    ToolScopeSnapshot {
        reply_tx: oneshot::Sender<Option<meerkat_core::ToolScopeSnapshot>>,
    },
    ToolCatalogView {
        reply_tx: oneshot::Sender<Option<meerkat_core::ToolCatalogView>>,
    },
    VisibleToolDefs {
        reply_tx: oneshot::Sender<Vec<meerkat_core::ToolDef>>,
    },
    ExternalToolSurfaceSnapshot {
        reply_tx: oneshot::Sender<Option<meerkat_core::ExternalToolSurfaceSnapshot>>,
    },
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    PublishInteractionTerminalsExactBatch {
        expected_actor: Option<LiveSessionActorWitness>,
        events: Vec<AgentEvent>,
        event_store: Arc<dyn crate::event_store::EventStore>,
        reply_tx: oneshot::Sender<
            Result<
                Vec<
                    meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt,
                >,
                SessionError,
            >,
        >,
    },
    PublishRuntimeInteractionTerminals {
        expected_actor: LiveSessionActorWitness,
        events: Vec<AgentEvent>,
        reply_tx: oneshot::Sender<Result<Vec<CoreInteractionTerminalPublicationReceipt>, SessionError>>,
    },
    PublishBoundaryAppendsDiscarded {
        expected_actor: LiveSessionActorWitness,
        discarded: meerkat_core::event::BoundaryAppendsDiscarded,
        reply_tx: oneshot::Sender<Result<(), SessionError>>,
    },
    PublishSettledRunTerminal {
        expected_actor: LiveSessionActorWitness,
        settled: meerkat_core::lifecycle::SettledRunTerminal,
        reply_tx: oneshot::Sender<Result<(), SessionError>>,
    },
    RecordLiveTerminalError {
        cause: meerkat_core::live_adapter::LiveAdapterErrorCode,
        reply_tx: oneshot::Sender<()>,
    },
    RecordLiveOutputAudioDegraded {
        dropped: u64,
        reply_tx: oneshot::Sender<()>,
    },
    RecordLiveTurnAccounting {
        accounting: meerkat_core::live_adapter::LiveResponseAccounting,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    AppendExternalUserContent {
        content: ContentInput,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    DeliverStagedPromptForLiveOpen {
        reply_tx: oneshot::Sender<
            Result<StagedPromptLiveOpenDelivery, meerkat_core::error::AgentError>,
        >,
    },
    AppendExternalAssistantOutput {
        blocks: Vec<meerkat_core::types::AssistantBlock>,
        stop_reason: meerkat_core::types::StopReason,
        usage: Usage,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    AppendRealtimeTranscriptEvent {
        event: RealtimeTranscriptEvent,
        channel_id: Option<meerkat_core::LiveChannelId>,
        reply_tx: oneshot::Sender<
            Result<RealtimeTranscriptApplyOutcome, meerkat_core::error::AgentError>,
        >,
    },
    PublishLiveChannelClosed {
        channel_id: meerkat_core::LiveChannelId,
        reason: meerkat_core::LiveChannelCloseReason,
        reopen_recommended: bool,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    AdmitLiveAssistantPlaybackTarget {
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        context_observation_id: Option<meerkat_core::LiveContextObservationId>,
        reply_tx: oneshot::Sender<
            Result<meerkat_core::LiveAssistantPlaybackTarget, meerkat_core::error::AgentError>,
        >,
    },
    ResolveLiveAssistantPlaybackTarget {
        channel_id: meerkat_core::LiveChannelId,
        item_id: String,
        content_index: u32,
        reply_tx: oneshot::Sender<Option<meerkat_core::LiveAssistantPlaybackTarget>>,
    },
    ResolveLiveAssistantPlaybackOnChannelClose {
        channel_id: meerkat_core::LiveChannelId,
        reply_tx: oneshot::Sender<
            Result<
                Option<meerkat_core::LiveAssistantPlaybackTruncationEvidence>,
                meerkat_core::error::AgentError,
            >,
        >,
    },
    CommitLiveUserTranscriptFinal {
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: Option<RealtimeTranscriptEvent>,
        reply_tx: oneshot::Sender<
            Result<
                meerkat_core::FinalLiveUserTranscriptCommitEvidence,
                meerkat_core::error::AgentError,
            >,
        >,
    },
    CommitLiveUserTranscriptRepresented {
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: RealtimeTranscriptEvent,
        represented: Vec<meerkat_core::RepresentedLiveUserRow>,
        reply_tx: oneshot::Sender<
            Result<
                meerkat_core::FinalLiveUserTranscriptCommitEvidence,
                meerkat_core::error::AgentError,
            >,
        >,
    },
    CommitLiveAssistantPlaybackTruncation {
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        evidence: meerkat_core::LiveAssistantPlaybackEvidence,
        reply_tx: oneshot::Sender<
            Result<
                meerkat_core::LiveAssistantPlaybackTruncationEvidence,
                meerkat_core::error::AgentError,
            >,
        >,
    },
    CommitLiveAssistantPlaybackComplete {
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        stop_reason: meerkat_core::StopReason,
        usage: meerkat_core::TurnUsage,
        reply_tx: oneshot::Sender<
            Result<
                meerkat_core::LiveAssistantPlaybackTruncationEvidence,
                meerkat_core::error::AgentError,
            >,
        >,
    },
    ObserveLiveAssistantPlaybackTerminal {
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        evidence: meerkat_core::LiveAssistantPlaybackEvidence,
        stop_reason: meerkat_core::StopReason,
        usage: meerkat_core::TurnUsage,
        reply_tx: oneshot::Sender<
            Result<
                crate::live_transcript_authority::LiveAssistantPlaybackObservationResult,
                meerkat_core::error::AgentError,
            >,
        >,
    },
    ObserveLiveAssistantPlaybackFinal {
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        reply_tx: oneshot::Sender<
            Result<
                Option<meerkat_core::LiveAssistantPlaybackTruncationEvidence>,
                meerkat_core::error::AgentError,
            >,
        >,
    },
    DispatchExternalToolCall {
        call: meerkat_core::ToolCall,
        timeout_policy: meerkat_core::ToolDispatchTimeoutPolicy,
        reply_tx: oneshot::Sender<
            Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_core::error::AgentError>,
        >,
    },
    ToolApplication {
        control: Arc<meerkat_core::ToolApplicationControlRequest>,
        context: meerkat_core::ToolDispatchContext,
        reply_tx: oneshot::Sender<Result<serde_json::Value, meerkat_core::error::AgentError>>,
    },
    SettleToolApplication {
        actor: LiveSessionActorWitness,
        control: Arc<meerkat_core::ToolApplicationControlRequest>,
        outcome: meerkat_core::ToolApplicationExecutionOutcome,
        reply_tx: oneshot::Sender<ToolApplicationSessionSettlement>,
    },
    UpdateMobToolAuthority {
        authority_context: Option<MobToolAuthorityContext>,
        reply_tx: oneshot::Sender<Result<(), meerkat_core::error::AgentError>>,
    },
    ApplyMcpAttachmentIntent {
        mutation: meerkat_core::McpAttachmentIntentMutation,
        reply_tx: oneshot::Sender<
            Result<meerkat_core::McpAttachmentIntentRecorded, meerkat_core::error::AgentError>,
        >,
    },
    GovernedSystemContextControl {
        control: meerkat_core::service::SystemContextAppendControl,
        reply_tx: oneshot::Sender<Result<AppendSystemContextResult, SessionControlError>>,
    },
    AppendSystemMessageControl {
        req: AppendSystemContextRequest,
        reply_tx: oneshot::Sender<
            Result<meerkat_core::service::AppendSystemContextStatus, AgentError>,
        >,
    },
    #[cfg_attr(not(feature = "session-store"), allow(dead_code))]
    AppendSystemNoticeControl {
        record: meerkat_core::types::SystemNoticeRecord,
        reply_tx: oneshot::Sender<
            Result<meerkat_core::service::AppendSystemContextStatus, AgentError>,
        >,
    },
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    ActivateInstructionControl {
        request: meerkat_core::InstructionActivationRequest,
        reply_tx: oneshot::Sender<
            Result<
                Result<
                    meerkat_core::InstructionActivationMutation,
                    meerkat_core::InstructionActivationError,
                >,
                AgentError,
            >,
        >,
    },
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    SetSessionInstructionControl {
        write: meerkat_core::SessionInstructionWrite,
        reply_tx: oneshot::Sender<
            Result<
                Result<
                    meerkat_core::SessionInstructionReceipt,
                    meerkat_core::service::SessionInstructionError,
                >,
                AgentError,
            >,
        >,
    },
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    RecordInstructionTargetControl {
        record: meerkat_core::InstructionTargetRecord,
        reply_tx: oneshot::Sender<
            Result<
                Result<
                    meerkat_core::InstructionRecordReceipt,
                    meerkat_core::service::SessionInstructionError,
                >,
                AgentError,
            >,
        >,
    },
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    ReleaseInstructionTargetControl {
        mob_id: String,
        reply_tx: oneshot::Sender<
            Result<
                Result<
                    meerkat_core::InstructionReleaseDisposition,
                    meerkat_core::service::SessionInstructionError,
                >,
                AgentError,
            >,
        >,
    },
    PrepareHeadCanonicalRuntimeBoundary {
        request: HeadCanonicalRuntimeBoundaryPrepareRequest,
        reply_tx: oneshot::Sender<Result<PreparedHeadCanonicalRuntimeBoundary, AgentError>>,
    },
    AcknowledgeHeadCanonicalRuntimeBoundary {
        successor_head_token: String,
        reply_tx:
            oneshot::Sender<Result<HeadCanonicalRuntimeBoundaryAcknowledgeOutcome, AgentError>>,
    },
    AcknowledgeHeadCanonicalCompactionFinalization {
        committed: meerkat_core::SessionHeadMetadataIdentity,
        reply_tx: oneshot::Sender<Result<(), AgentError>>,
    },
}

impl SessionCommand {
    /// Conservatively advance actor-owned transcript generation for every
    /// command except the explicitly listed non-mutating ones: the
    /// body/authority observations themselves, the live-bridge operations
    /// that never commit to the canonical document, the terminal
    /// publications, and the read-only snapshot/diagnostic commands whose
    /// handlers only borrow the agent immutably (`&self`) in both the running
    /// and the draining actor loop.
    ///
    /// Read-only commands must not advance: an optimistic reader
    /// (`PersistentSessionService::read`) observes the generation, reads, and
    /// re-observes, retrying on any change. A status poller issuing
    /// `ExecutionSnapshot` faster than one read iteration used to invalidate
    /// every iteration and starve a staged run's start indefinitely (#1226).
    ///
    /// The default-mutating shape is intentional: a newly added command
    /// cannot silently create an ABA hole by forgetting to opt into
    /// generation advancement. Only add a command to the non-advancing arms
    /// after verifying its handler cannot mutate transcript or authority
    /// state.
    fn advances_transcript_authority_generation(&self) -> bool {
        match self {
            Self::StartLiveBridgeOperation { .. }
            | Self::PinControllerClient { .. }
            | Self::ValidateLiveBridgeMemberEligibility { .. }
            | Self::ExportSession { .. }
            | Self::ObserveSessionTranscriptAuthority { .. }
            | Self::ExportSessionIfTranscriptAuthority { .. }
            | Self::PublishBoundaryAppendsDiscarded { .. }
            | Self::PublishSettledRunTerminal { .. }
            | Self::PublishRuntimeInteractionTerminals { .. }
            // Read-only snapshots and lookups (#1226).
            | Self::ExecutionSnapshot { .. }
            | Self::ToolScopeSnapshot { .. }
            | Self::ToolCatalogView { .. }
            | Self::VisibleToolDefs { .. }
            | Self::ExternalToolSurfaceSnapshot { .. }
            | Self::ResolveLiveAssistantPlaybackTarget { .. } => false,
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            Self::ClassifyCallbackResultIngress { .. } => false,
            // Forwards queued events to the session's stream; it reads no
            // transcript and changes no authority state.
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            Self::PublishBuildEvents { .. } => false,
            _ => true,
        }
    }
}

/// Lightweight summary updated after each turn, readable without querying the task.
#[derive(Clone)]
struct SessionSummaryCache {
    updated_at: SystemTime,
    message_count: usize,
    total_tokens: u64,
    usage: Usage,
    last_assistant_text: Option<String>,
}

/// Why a committed live channel close was not published as
/// `AgentEvent::LiveChannelClosed` on the session event stream. Every
/// committed close is either published in order or ends in one of these,
/// which whoever observed it logs; it is never lost silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LiveChannelClosedNotPublished {
    /// The session has no running actor, so its stream has no observers.
    #[error("the session has no running actor")]
    SessionNotRunning,
    /// The session actor exited before it took the notice.
    #[error("the session actor exited before publishing the close")]
    ActorExited,
    /// The session actor took the notice while draining for shutdown.
    #[error("the session actor was draining for shutdown")]
    ActorDraining,
}

/// One committed live channel close waiting in a session's close outbox.
struct LiveChannelClosedNotice {
    session_id: SessionId,
    channel_id: meerkat_core::LiveChannelId,
    reason: meerkat_core::LiveChannelCloseReason,
    reopen_recommended: bool,
}

fn spawn_live_close_notice_forwarder(
    command_tx: mpsc::WeakSender<SessionCommand>,
    notices: mpsc::UnboundedReceiver<LiveChannelClosedNotice>,
) {
    #[cfg(not(target_arch = "wasm32"))]
    tokio::spawn(forward_live_close_notices(command_tx, notices));
    #[cfg(target_arch = "wasm32")]
    crate::tokio::task::spawn(forward_live_close_notices(command_tx, notices));
}

/// Carry close notices onto the session command queue one at a time, in
/// close order. The forwarder holds only a weak sender, so it never keeps an
/// otherwise-unreferenced actor alive, and it ends when the session handle
/// drops the outbox.
async fn forward_live_close_notices(
    command_tx: mpsc::WeakSender<SessionCommand>,
    mut notices: mpsc::UnboundedReceiver<LiveChannelClosedNotice>,
) {
    while let Some(notice) = notices.recv().await {
        let session_id = notice.session_id.clone();
        let channel_id = notice.channel_id.clone();
        let reason = notice.reason;
        if let Err(not_published) = publish_live_close_notice(&command_tx, notice).await {
            tracing::warn!(
                %session_id,
                channel = %channel_id,
                ?reason,
                ?not_published,
                "a committed live channel close was not published on the session event stream"
            );
        }
    }
}

async fn publish_live_close_notice(
    command_tx: &mpsc::WeakSender<SessionCommand>,
    notice: LiveChannelClosedNotice,
) -> Result<(), LiveChannelClosedNotPublished> {
    let (reply_tx, reply_rx) = oneshot::channel();
    {
        let command_tx = command_tx
            .upgrade()
            .ok_or(LiveChannelClosedNotPublished::ActorExited)?;
        command_tx
            .send(SessionCommand::PublishLiveChannelClosed {
                channel_id: notice.channel_id,
                reason: notice.reason,
                reopen_recommended: notice.reopen_recommended,
                reply_tx,
            })
            .await
            .map_err(|_| LiveChannelClosedNotPublished::ActorExited)?;
    }
    match reply_rx.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(LiveChannelClosedNotPublished::ActorDraining),
        Err(_) => Err(LiveChannelClosedNotPublished::ActorExited),
    }
}

/// What the built session actually recorded. If only its launch policy is
/// missing, it can still state the visibility of a rebuild of this session.
/// Neither read queues a command on the actor whose turn requested it.
enum InstalledToolRestrictions {
    Complete(meerkat_core::PredecessorToolRestrictions),
    Incomplete {
        predecessor_error: String,
        visibility: Result<meerkat_core::InheritedVisibilityEvidence, String>,
    },
}

impl InstalledToolRestrictions {
    fn capture(id: &SessionId, snapshot: Result<meerkat_core::Session, AgentError>) -> Self {
        let session = match snapshot {
            Ok(session) if session.id() == id => session,
            other => {
                let reason = match other {
                    Ok(_) => format!("tool restrictions for {id} came from a different session"),
                    Err(error) => error.to_string(),
                };
                return Self::Incomplete {
                    predecessor_error: reason.clone(),
                    visibility: Err(reason),
                };
            }
        };
        match meerkat_core::PredecessorToolRestrictions::from_committed_session(&session) {
            Ok(full) => Self::Complete(full),
            Err(error) => Self::Incomplete {
                predecessor_error: error.to_string(),
                visibility: meerkat_core::InheritedVisibilityEvidence::from_committed_session(
                    &session,
                )
                .map_err(|error| error.to_string()),
            },
        }
    }

    fn predecessor(&self) -> Result<meerkat_core::PredecessorToolRestrictions, &str> {
        match self {
            Self::Complete(full) => Ok(full.clone()),
            Self::Incomplete {
                predecessor_error, ..
            } => Err(predecessor_error),
        }
    }

    fn visibility(&self) -> Result<meerkat_core::InheritedVisibilityEvidence, &str> {
        use meerkat_core::InheritedVisibilityEvidence;
        match self {
            Self::Complete(full) => Ok(full.inherited_visibility().cloned().map_or(
                InheritedVisibilityEvidence::Unrestricted,
                InheritedVisibilityEvidence::Ceiling,
            )),
            Self::Incomplete { visibility, .. } => {
                visibility.as_ref().cloned().map_err(String::as_str)
            }
        }
    }
}

/// What the build of a live session's agent reported on the session's event
/// channel before the session ran a turn, and which turn it belongs to.
///
/// A build that leaves a preloaded skill out reports it with a
/// `skill_resolution_failed` event. What a build queued is published
/// outside a turn, when the build ends, so the session's stream has it for
/// a session that runs no turn. Two things are then still owed, and kept
/// here until they are taken:
///
/// - The same envelopes, to the own sink of the first turn that starts,
///   once and ahead of the run's events.
/// - The list of skills, to the answers of the first turn that ends with a
///   run result. A turn that ends in an error, a pending callback or an
///   interrupt has no run result to carry the list, so it does not use the
///   list up: a caller that reads answers and no events still learns it
///   from the next turn that ends with a result. An answer written for the
///   build itself, which names a skill before any turn has answered,
///   settles the list in that turn's place.
#[derive(Default)]
struct BuildReport {
    /// The envelopes the first turn's own sink is owed, until it has
    /// received them.
    owed_to_first_turn: Vec<EventEnvelope<AgentEvent>>,
    /// The skills the build asked for and left out.
    skill_resolution_failures: Vec<meerkat_core::SkillResolutionFailure>,
    /// A turn has started since the build. From then on nothing published
    /// outside a turn is the build's.
    turn_started: bool,
    /// The inputs the running turn applied at its start, kept while no turn
    /// has ended with a run result yet. A direct turn applies none.
    running_turn_inputs: Option<Vec<InputId>>,
    /// The inputs the answering turn applied at its start: the first turn
    /// after the build that ended with a run result. Empty once an answer
    /// written for the build itself settled what the build owes.
    answering_turn_inputs: Option<Vec<InputId>>,
    /// A turn started after the answering turn ended.
    later_turn_started: bool,
}

/// What published an event outside a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PublishedOutsideATurn {
    /// The publication of what a build queued: when the build ended, or at
    /// the latest when the first turn starts.
    ForTheBuild,
    /// A reconciliation between turns.
    ByAReconciliation,
}

impl BuildReport {
    /// Record an event published outside a turn, before the session's
    /// first turn started. A skill it reports as left out is kept for the
    /// answering turn. The first turn's own sink is owed what was published
    /// for the build, and a skill report whoever published it, so that a
    /// reconciliation that ran first does not take the report away from the
    /// turn. Anything else a reconciliation forwards is on the session's
    /// stream only, and so is everything after the first turn started.
    fn published_outside_a_turn(
        &mut self,
        envelope: &EventEnvelope<AgentEvent>,
        by: PublishedOutsideATurn,
    ) {
        if self.turn_started {
            return;
        }
        let failure = meerkat_core::SkillResolutionFailure::of_event(&envelope.payload);
        if by == PublishedOutsideATurn::ForTheBuild || failure.is_some() {
            self.owed_to_first_turn.push(envelope.clone());
        }
        if let Some(failure) = failure {
            self.skill_resolution_failures.push(failure);
        }
    }

    /// No turn has started since the build.
    fn awaits_first_turn(&self) -> bool {
        !self.turn_started
    }

    /// No turn has ended with a run result since the build: the list is
    /// still owed to an answer.
    fn awaits_answering_turn(&self) -> bool {
        self.answering_turn_inputs.is_none()
    }

    /// A turn starts. `inputs` are the inputs it applies, given while the
    /// list is still owed to an answer. The first turn after the build
    /// takes what its own sink is owed; a later one takes nothing.
    fn turn_started(&mut self, inputs: Option<Vec<InputId>>) -> Vec<EventEnvelope<AgentEvent>> {
        if self.answering_turn_inputs.is_some() {
            self.later_turn_started = true;
        } else {
            self.running_turn_inputs = inputs;
        }
        if self.turn_started {
            return Vec::new();
        }
        self.turn_started = true;
        std::mem::take(&mut self.owed_to_first_turn)
    }

    /// The running turn ended. The first one that ends with a run result is
    /// the answering turn.
    fn turn_ended(&mut self, with_run_result: bool) {
        let inputs = self.running_turn_inputs.take();
        if with_run_result && self.answering_turn_inputs.is_none() {
            self.answering_turn_inputs = Some(inputs.unwrap_or_default());
        }
    }

    /// The skills the build left out, for an answer read without naming an
    /// input: the list until a turn starts after the answering turn ended.
    fn skill_resolution_failures(&self) -> Vec<meerkat_core::SkillResolutionFailure> {
        if self.later_turn_started {
            return Vec::new();
        }
        self.skill_resolution_failures.clone()
    }

    /// The skills the build left out, for the answer of the request that
    /// entered as `input`: the list when the answering turn applied that
    /// input at its start.
    fn skill_resolution_failures_for_input(
        &self,
        input: &InputId,
    ) -> Vec<meerkat_core::SkillResolutionFailure> {
        let applied_by_answering_turn = self
            .answering_turn_inputs
            .as_ref()
            .is_some_and(|inputs| inputs.contains(input));
        if !applied_by_answering_turn {
            return Vec::new();
        }
        self.skill_resolution_failures.clone()
    }

    /// The skills the build left out, for an answer written for the build
    /// itself and not for a turn: a create that answers when its session is
    /// built, while its first turn runs on. An answer that names a skill
    /// settles what the build owes. It stands where the answering turn's
    /// answer would, so no turn's answer carries the list after it, whether
    /// the turn that is running ends with a run result or not.
    fn answered_for_the_build(&mut self) -> Vec<meerkat_core::SkillResolutionFailure> {
        let failures = self.skill_resolution_failures();
        if !failures.is_empty() && self.answering_turn_inputs.is_none() {
            self.answering_turn_inputs = Some(Vec::new());
        }
        failures
    }
}

type SharedBuildReport = Arc<std::sync::Mutex<BuildReport>>;

fn lock_build_report(report: &SharedBuildReport) -> std::sync::MutexGuard<'_, BuildReport> {
    report
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Who publishes what a session's build queued on its event channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuildEventPublication {
    /// The create publishes it when the build ends, before the session is
    /// registered.
    AtBuildEnd,
    /// The caller publishes it with
    /// [`EphemeralSessionService::publish_build_events`] once what it
    /// installs after the create is in place: a durable event projection
    /// installed before the publication records the events, and one
    /// installed after it would not.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    ByCaller,
}

/// The mob member the built session names itself: its typed member binding.
/// Where the session's own metadata carries none, it is the binding the
/// build stated (`stated`, the create request's
/// [`SessionBuildOptions::mob_member_binding`]): a builder that records
/// nothing of the build on the session it answers still built that session
/// as the member its creator stated. A binding the session records is the
/// one answered; where the build stated another mob or another member, that
/// is logged as a warning and nothing is refused, since the recorded
/// binding is what the stored session answers once it is no longer live.
/// `None` for a session built as no member, or the reason when the session
/// the build answered is not this one or its metadata does not decode.
fn built_as_member(
    id: &SessionId,
    stated: Option<meerkat_core::MobMemberBinding>,
    snapshot: &Result<meerkat_core::Session, AgentError>,
) -> Result<Option<meerkat_core::MobMemberBinding>, String> {
    match snapshot {
        Ok(session) if session.id() == id => session
            .try_session_metadata()
            .map(|metadata| {
                let recorded = metadata.and_then(|metadata| metadata.mob_member_binding);
                if let (Some(recorded), Some(stated)) = (&recorded, &stated)
                    && (recorded.mob_id != stated.mob_id || recorded.member != stated.member)
                {
                    tracing::warn!(
                        session_id = %id,
                        recorded_mob_id = %recorded.mob_id,
                        recorded_member = %recorded.member,
                        stated_mob_id = %stated.mob_id,
                        stated_member = %stated.member,
                        "the member binding the built session records is not the one its build \
                         stated; the recorded binding is the one answered"
                    );
                }
                recorded.or(stated)
            })
            .map_err(|error| error.to_string()),
        Ok(_) => Err(format!(
            "the member binding for {id} came from a different session"
        )),
        Err(error) => Err(error.to_string()),
    }
}

/// Handle stored in the sessions map.
struct SessionHandle {
    /// Exact incarnation identity for this registry entry.  Logical-session
    /// recovery creates a new witness even when it reuses the same SessionId.
    actor_witness: LiveSessionActorWitness,
    /// The spawner restrictions (launch policy and visibility ceiling) the
    /// session's build actually resolved, read from the built agent's own
    /// session (so a resumed session's restored restrictions count), kept so
    /// a successor can keep them. A rebuild of this session needs only the
    /// visibility portion, not the predecessor's launch policy.
    tool_restrictions: Arc<InstalledToolRestrictions>,
    #[cfg(not(target_arch = "wasm32"))]
    // Read by the durable-convergence fatalization (`session-store`) and the
    // test-only abort helper; other builds keep the handle alive without
    // reading it.
    #[cfg_attr(not(any(test, feature = "session-store")), allow(dead_code))]
    task_handle: tokio::task::JoinHandle<()>,
    /// The runtime the session task runs on. A standalone mint cannot speak
    /// for an actor whose runtime has begun shutting down.
    #[cfg(not(target_arch = "wasm32"))]
    actor_runtime: SessionTaskRuntime,
    command_tx: mpsc::Sender<SessionCommand>,
    state_tx: watch::Sender<SessionState>,
    state_rx: watch::Receiver<SessionState>,
    summary_rx: watch::Receiver<SessionSummaryCache>,
    /// The session task's transcript authority as of its last command or
    /// turn, so observations never wait behind a running turn.
    transcript_authority_rx: watch::Receiver<PublishedTranscriptAuthority>,
    /// The session task's visible tool definitions as of its last command or
    /// turn, so live open and refresh never wait behind a running turn.
    visible_tool_defs_rx: watch::Receiver<Arc<[Arc<meerkat_core::ToolDef>]>>,
    llm_identity_rx: watch::Receiver<SessionLlmIdentity>,
    /// Mutexed shell around generated session turn-admission authority.
    turn_admission: Arc<std::sync::Mutex<TurnAdmissionSlot>>,
    created_at: SystemTime,
    /// Key-value labels attached at session creation.
    labels: BTreeMap<String, String>,
    /// The mob member the session's build made it: the typed member binding
    /// of the built agent's own session, read before the agent moved into
    /// its task (where that session's metadata carries none, the binding
    /// the create request's build stated), or why it could not be read. It
    /// stands for the actor's life: the store-only writers of a binding
    /// refuse a live session.
    built_as_member: Result<Option<meerkat_core::MobMemberBinding>, String>,
    /// Public event injector for pushing external events.
    /// Extracted from the agent before it moves into its task.
    event_injector: Option<Arc<dyn meerkat_core::EventInjector>>,
    /// Internal runtime injector for interaction-scoped streaming.
    interaction_event_injector: Option<Arc<dyn meerkat_core::event_injector::SubscribableInjector>>,
    /// Optional comms runtime for keep-alive commands and stream attachment.
    comms_runtime: Option<Arc<dyn meerkat_core::agent::CommsRuntime>>,
    /// Session-attributed peer-send surface with post-commit observation.
    observed_comms_sender: Option<Arc<meerkat_core::ObservedCommsSender>>,
    /// Shared runtime control state for system-context appends.
    transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    /// Mechanical gate closed when an archive snapshot is taken.
    archive_snapshot_gate: Arc<ArchiveSnapshotGate>,
    /// Native Agent publication retained by this exact actor registry entry.
    /// It can be read during a turn without sending an actor command.
    tool_application_observation_reader: Option<meerkat_core::ToolApplicationObservationReader>,
    tool_application_executor: Option<meerkat_core::ToolApplicationExecutor>,
    tool_application_custody: Arc<ToolApplicationCustody>,
    /// Runtime-owned turn phase handle for active-boundary probes.
    turn_state_handle: Option<Arc<dyn TurnStateHandle>>,
    /// Shared control state for deferred first-turn prompt and staged tool results.
    deferred_turn_state: Arc<std::sync::Mutex<SessionDeferredTurnState>>,
    /// Capacity currently held by live work for this session. Additional
    /// runtime-routed inputs for the same running session join this lease
    /// instead of consuming another global slot.
    active_capacity_lease: Arc<std::sync::Mutex<SessionActiveCapacityLease>>,
    /// Wakes the running turn loop when an interrupt is requested.
    interrupt_notify: Arc<tokio::sync::Notify>,
    /// Wakes the actor into its generated-authorized shutdown drain without
    /// competing for capacity on the ordinary command queue.
    shutdown_notify: Arc<tokio::sync::Notify>,
    /// Typed command sender for cancel-after-boundary requests; the agent
    /// task owns the receiver and drains it at the next boundary.
    cancel_after_boundary_handle: Option<CancelAfterBoundarySender>,
    /// Live broadcast and bounded replay for session-wide event subscription.
    event_journal: Arc<SessionEventJournal>,
    /// What this actor's build reported before the session ran a turn, and
    /// which turn's answers it belongs to. Written by the session task and
    /// by the create, read here for the answers of the first turn.
    build_report: SharedBuildReport,
    /// Singular unbounded queue reserved for an installed persistent event
    /// projector. UI subscribers stay on the lossy broadcast lane, so UI lag
    /// cannot drop projector input.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    lossless_event_projection_tx: Arc<tokio::sync::Mutex<Option<Arc<LosslessEventProjectionSink>>>>,
    /// In-order outbox for committed live channel closes, created with its
    /// forwarder on the first close. A close never waits on the actor (which
    /// does not read commands during a turn); the forwarder carries each
    /// notice onto the command queue in close order.
    live_close_notices: std::sync::Mutex<Option<mpsc::UnboundedSender<LiveChannelClosedNotice>>>,
}

/// Suspends the live run of one session from outside the session service,
/// as a graceful requeue stop does
/// ([`EphemeralSessionService::suspend_run_if_current`]): the session task
/// drops the run's turn at its next await point and ends it suspended, with
/// no terminal and no closing write. The session's store checkpointer holds
/// one, for a run whose writer's fence stayed closed through its whole
/// dispatch wait with no other writer found (a store fence gap).
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
#[derive(Clone)]
pub(crate) struct RunSuspensionHandle {
    turn_admission: Arc<std::sync::Mutex<TurnAdmissionSlot>>,
    turn_state_handle: Option<Arc<dyn TurnStateHandle>>,
    interrupt_notify: Arc<tokio::sync::Notify>,
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
impl RunSuspensionHandle {
    /// Ask the session task to drop `run_id`'s turn and end it suspended.
    /// `false`, with nothing asked, when `run_id` is not the session's
    /// active run or the turn admission refuses the interrupt.
    pub(crate) fn suspend_if_current(&self, run_id: &RunId) -> bool {
        let woke = {
            let mut slot = lock_turn_admission(&self.turn_admission);
            let active_run_id = self
                .turn_state_handle
                .as_deref()
                .and_then(|turn_state| turn_state.snapshot().active_run_id);
            if active_run_id.as_ref() != Some(run_id) {
                return false;
            }
            match slot.request_suspend() {
                Ok(woke) => woke,
                Err(_) => return false,
            }
        };
        if woke {
            wake_interrupt_notify(&self.interrupt_notify);
        }
        true
    }
}

/// Cancellation-safe custody of one generated turn-admission claim.
///
/// Public turns claim the canonical slot before awaiting the outer runtime
/// finalization boundary. That preserves the public `SESSION_BUSY` contract
/// instead of turning concurrent turns into a serialized queue. If the caller
/// is cancelled, loses the actor incarnation, or fails before command
/// delivery, dropping this guard returns `Admitted -> Idle` through the same
/// generated authority. Successful command delivery transfers finalization to
/// the session task.
struct StartTurnAdmissionClaim {
    actor_witness: LiveSessionActorWitness,
    validated_identity: Option<SessionLlmIdentity>,
    turn_admission: Arc<std::sync::Mutex<TurnAdmissionSlot>>,
    state_tx: watch::Sender<SessionState>,
    transferred_to_session_task: bool,
}

impl StartTurnAdmissionClaim {
    fn claim(
        id: &SessionId,
        handle: &SessionHandle,
        validated_identity: Option<SessionLlmIdentity>,
    ) -> Result<Self, SessionError> {
        let custody = handle
            .tool_application_custody
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if custody.closed || custody.lifecycle_reservations != 0 {
            return Err(SessionError::NotFound { id: id.clone() });
        }
        let projection = {
            let mut slot = lock_turn_admission(&handle.turn_admission);
            match slot
                .claim()
                .map_err(|_| SessionError::Busy { id: id.clone() })?
            {
                ClaimOutcome::Admitted => slot.projection(),
                // ShuttingDown means the session was archived or discarded;
                // the public contract for callers is NotFound (archived).
                ClaimOutcome::ShutdownTerminal(_) => {
                    return Err(SessionError::NotFound { id: id.clone() });
                }
            }
        };
        drop(custody);
        handle.state_tx.send_replace(projection);
        Ok(Self {
            actor_witness: handle.actor_witness.clone(),
            validated_identity,
            turn_admission: Arc::clone(&handle.turn_admission),
            state_tx: handle.state_tx.clone(),
            transferred_to_session_task: false,
        })
    }

    fn belongs_to(&self, handle: &SessionHandle) -> bool {
        self.actor_witness.is_handle(handle)
    }

    fn requires_prompt_validation(&self, identity: &SessionLlmIdentity) -> bool {
        self.validated_identity.as_ref() != Some(identity)
    }

    fn transfer_to_session_task(mut self) {
        self.transferred_to_session_task = true;
    }
}

impl Drop for StartTurnAdmissionClaim {
    fn drop(&mut self) {
        if self.transferred_to_session_task {
            return;
        }
        let projection = {
            let mut slot = lock_turn_admission(&self.turn_admission);
            slot.abort_claim().ok().map(|_| slot.projection())
        };
        if let Some(projection) = projection {
            self.state_tx.send_replace(projection);
        }
    }
}

/// The failure of a turn claim that was refused, as the execution start
/// returns it: the claim's error, paired with the reserved admission its
/// caller gets back.
///
/// A refused claim took nothing: no claim exists, no command was built, and
/// the reserved admission is still the execution start's. A not-found
/// refusal hands it back, as the execution start's other not-found answers
/// do: a not-found answer does not prove that the turn did not run, and the
/// returned admission is what tells such a refusal from one that came after
/// the turn started. A busy refusal answers without it, as it did.
fn refused_turn_claim<A>(
    error: SessionError,
    reserved_admission: &mut Option<A>,
) -> (SessionError, Option<A>) {
    let returned_admission = match &error {
        SessionError::NotFound { .. } => reserved_admission.take(),
        _ => None,
    };
    (error, returned_admission)
}

impl SessionHandle {
    fn revoke_actor(&self) {
        self.tool_application_custody.close();
        if let Some(executor) = &self.tool_application_executor {
            executor.close_admission();
        }
        self.actor_witness.revoke();
    }
}

/// The runtime a session task runs on: the runtime that created the session,
/// an embedding host's for a member's or a hosted session's actor. It is kept
/// to tell whether that runtime has stopped, which ends the task (see
/// `EphemeralSessionService::session_task_ended_with_its_runtime`).
#[cfg(not(target_arch = "wasm32"))]
struct SessionTaskRuntime {
    handle: Option<tokio::runtime::Handle>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SessionTaskRuntime {
    /// The runtime a task spawned here runs on.
    fn current() -> Self {
        Self {
            handle: tokio::runtime::Handle::try_current().ok(),
        }
    }

    /// Whether this runtime has begun to shut down. A runtime's shutdown
    /// closes its task list before it drops any of the tasks it held, and
    /// from then on it cancels every task spawned on it before `spawn`
    /// returns, so the probe answers at once; a live runtime has not run the
    /// probe yet, or ran it.
    fn has_stopped(&self) -> bool {
        use futures::FutureExt as _;
        self.handle.as_ref().is_some_and(|handle| {
            let probe = tokio::task::unconstrained(handle.spawn(std::future::ready(())));
            matches!(probe.now_or_never(), Some(Err(error)) if error.is_cancelled())
        })
    }
}

/// Mechanical custody only. Native ingress, tool scope and execution policy
/// still authorize every call; this count prevents retiring its exact actor
/// before any returned session effects have been settled durably.
#[derive(Default)]
struct ToolApplicationCustody {
    state: std::sync::Mutex<ToolApplicationCustodyState>,
    drained: tokio::sync::Notify,
}

#[derive(Default)]
struct ToolApplicationCustodyState {
    closed: bool,
    operations: usize,
    lifecycle_reservations: usize,
}

impl ToolApplicationCustody {
    fn acquire(
        self: &Arc<Self>,
        id: &SessionId,
    ) -> Result<ToolApplicationCustodyLease, SessionError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed || state.lifecycle_reservations != 0 {
            return Err(SessionError::NotFound { id: id.clone() });
        }
        state.operations += 1;
        Ok(ToolApplicationCustodyLease(Arc::clone(self)))
    }

    fn close_if_idle<T>(
        &self,
        id: &SessionId,
        close: impl FnOnce() -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.operations != 0 {
            return Err(SessionError::Busy { id: id.clone() });
        }
        let result = close()?;
        state.closed = true;
        Ok(result)
    }

    fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .closed = true;
    }

    #[cfg(any(test, all(feature = "session-store", not(target_arch = "wasm32"))))]
    fn reserve_lifecycle(
        self: &Arc<Self>,
        id: &SessionId,
    ) -> Result<ToolApplicationLifecycleReservation, SessionError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.operations != 0 {
            return Err(SessionError::Busy { id: id.clone() });
        }
        state.lifecycle_reservations += 1;
        Ok(ToolApplicationLifecycleReservation(Arc::clone(self)))
    }

    async fn wait_drained(&self) {
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .operations
                == 0
            {
                return;
            }
            notified.await;
        }
    }
}

struct ToolApplicationCustodyLease(Arc<ToolApplicationCustody>);

#[cfg(any(test, all(feature = "session-store", not(target_arch = "wasm32"))))]
pub(crate) struct ToolApplicationLifecycleReservation(Arc<ToolApplicationCustody>);

#[cfg(any(test, all(feature = "session-store", not(target_arch = "wasm32"))))]
impl Drop for ToolApplicationLifecycleReservation {
    fn drop(&mut self) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.lifecycle_reservations -= 1;
    }
}

impl Drop for ToolApplicationCustodyLease {
    fn drop(&mut self) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.operations -= 1;
        if state.operations == 0 {
            self.0.drained.notify_waiters();
        }
    }
}

/// Retains the exact command sender and actor until native IO and all session
/// settlement finish. It can never be redirected through a logical ID lookup.
pub(crate) struct AdmittedToolApplication {
    actor: LiveSessionActorWitness,
    command_tx: mpsc::Sender<SessionCommand>,
    executor: meerkat_core::ToolApplicationExecutor,
    _custody: ToolApplicationCustodyLease,
}

impl AdmittedToolApplication {
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) fn actor(&self) -> &LiveSessionActorWitness {
        &self.actor
    }

    /// A failed durable boundary cannot leave this projection available while
    /// registry retirement waits. The exact entered calls retain their own
    /// tasks, but cannot enter again or publish through this failed actor.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) fn quarantine_after_durable_failure(&self) {
        self._custody.0.close();
        self.executor.close_admission();
        self.actor.revoke();
    }

    pub(crate) async fn execute(
        &self,
        request: meerkat_core::ToolApplicationRequest,
        context: meerkat_core::ToolDispatchContext,
    ) -> meerkat_core::ToolApplicationExecutionOutcome {
        self.executor.execute(request, context).await
    }

    pub(crate) async fn settle(
        &self,
        control: Arc<meerkat_core::ToolApplicationControlRequest>,
        outcome: meerkat_core::ToolApplicationExecutionOutcome,
    ) -> Result<ToolApplicationSessionSettlement, SessionError> {
        let failures = outcome.settlement_failures();
        if !self.actor.is_live() {
            return Ok((
                outcome.into_refused_result(AgentError::Cancelled),
                false,
                failures,
            ));
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        if let Err(error) = self
            .command_tx
            .send(SessionCommand::SettleToolApplication {
                actor: self.actor.clone(),
                control,
                outcome,
                reply_tx,
            })
            .await
        {
            if let SessionCommand::SettleToolApplication { outcome, .. } = error.0 {
                return Ok((
                    outcome.into_refused_result(AgentError::Cancelled),
                    false,
                    failures,
                ));
            }
            return Err(SessionError::NotFound {
                id: self.actor.session_id().clone(),
            });
        }
        reply_rx.await.map_err(|_| {
            SessionError::NotFound {
                id: self.actor.session_id().clone(),
            }
            .with_settlement_failures(failures)
        })
    }
}

struct ArchiveSnapshotGate {
    closed: AtomicBool,
    apply_lock: std::sync::Mutex<()>,
}

impl ArchiveSnapshotGate {
    fn open() -> Arc<Self> {
        Arc::new(Self {
            closed: AtomicBool::new(false),
            apply_lock: std::sync::Mutex::new(()),
        })
    }

    fn enter_apply(&self) -> Result<std::sync::MutexGuard<'_, ()>, SessionError> {
        let guard = self
            .apply_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closed.load(Ordering::Acquire) {
            Err(session_archive_snapshot_taken_error())
        } else {
            Ok(guard)
        }
    }

    fn close_for_snapshot(&self) {
        let _guard = self
            .apply_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.closed.store(true, Ordering::Release);
    }
}

fn session_archive_snapshot_taken_error() -> SessionError {
    SessionError::FailedWithData {
        message: "session archive snapshot already taken; runtime system context rejected"
            .to_string(),
        data: serde_json::json!({
            "reason": "archive_snapshot_taken",
        }),
    }
}

pub struct RuntimeContextAdmissionGuard {
    active_capacity_lease: Option<Arc<std::sync::Mutex<SessionActiveCapacityLease>>>,
    active_permit: Option<OwnedSemaphorePermit>,
}

#[derive(Default)]
struct SessionActiveCapacityLease {
    permit: Option<OwnedSemaphorePermit>,
    leases: usize,
    /// In-flight staged→active promotion bound to this lease. Settled at
    /// final release through the registry-owned materialization status: an
    /// uncommitted promotion restores the staged reservation, a committed one
    /// lets the permit drop back to the gate. There are no shell-side
    /// restore flags — the registry status *is* the verdict.
    promotion: Option<PromotionTicket>,
}

#[derive(Default)]
struct ActiveCapacityLeaseRelease {
    permit: Option<OwnedSemaphorePermit>,
    promotion: Option<PromotionTicket>,
}

impl ActiveCapacityLeaseRelease {
    /// Settle a final lease release: an in-flight promotion is resolved
    /// through the registry (restore staged vs release capacity); otherwise
    /// the permit drops and capacity returns to the gate.
    fn settle(self) {
        match self.promotion {
            Some(ticket) => ticket.settle(self.permit),
            None => drop(self.permit),
        }
    }
}

impl Drop for RuntimeContextAdmissionGuard {
    fn drop(&mut self) {
        if let Some(active_capacity_lease) = self.active_capacity_lease.take() {
            release_active_capacity_lease(&active_capacity_lease).settle();
        }
        // A capacity-only admission (`active_permit`) drops with the guard,
        // returning the permit to the gate.
    }
}

impl RuntimeContextAdmissionGuard {
    /// Commit an in-flight staged→active promotion: the run is genuinely
    /// beginning, so the registry-owned status flips `Promoting -> Active`
    /// and the final lease release returns capacity to the gate instead of
    /// restoring the staged reservation. No-op for admissions that did not
    /// originate from a staged reservation.
    fn commit_promotion(&self) {
        let Some(active_capacity_lease) = self.active_capacity_lease.as_ref() else {
            return;
        };
        let ticket = lock_active_capacity_lease(active_capacity_lease)
            .promotion
            .take();
        if let Some(ticket) = ticket {
            ticket.commit();
        }
    }

    pub(crate) fn into_create_session_permit(mut self) -> Option<OwnedSemaphorePermit> {
        if let Some(active_capacity_lease) = self.active_capacity_lease.take() {
            let released = release_active_capacity_lease(&active_capacity_lease);
            // The capacity unit is being repurposed for a new session, so an
            // in-flight promotion can no longer be restored: commit it through
            // the registry before handing the permit over.
            if let Some(ticket) = released.promotion {
                ticket.commit();
            }
            return released.permit;
        }
        self.active_permit.take()
    }
}

struct SessionTaskControl {
    // Source-event publication remains bound to this exact actor incarnation.
    actor_witness: LiveSessionActorWitness,
    /// The session's hosting claim (#1813), owned by the task:
    /// released only when the task future completes, after the actor's last
    /// durable write. Dropping the handle merely signals shutdown and does
    /// not join, so the handle must not own it.
    _hosting_claim: meerkat_core::session_hosting::HostingClaim,
    state_tx: watch::Sender<SessionState>,
    summary_tx: watch::Sender<SessionSummaryCache>,
    transcript_authority_tx: watch::Sender<PublishedTranscriptAuthority>,
    visible_tool_defs_tx: watch::Sender<Arc<[Arc<meerkat_core::ToolDef>]>>,
    llm_identity_tx: watch::Sender<SessionLlmIdentity>,
    turn_admission: Arc<std::sync::Mutex<TurnAdmissionSlot>>,
    interrupt_notify: Arc<tokio::sync::Notify>,
    shutdown_notify: Arc<tokio::sync::Notify>,
    event_journal: Arc<SessionEventJournal>,
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    lossless_event_projection_tx: Arc<tokio::sync::Mutex<Option<Arc<LosslessEventProjectionSink>>>>,
    /// What the build reported before the first turn; shared with the
    /// session's handle, which reads it for that turn's answers.
    build_report: SharedBuildReport,
    archive_snapshot_gate: Arc<ArchiveSnapshotGate>,
    /// Session-context DSL handle (W2-E / issue #264). `None` on standalone
    /// / ephemeral builds that have no runtime-backed DSL authority. The
    /// session task's `publish_summary` helper fires
    /// `AdvanceSessionContext` through this handle after every canonical
    /// session-truth mutation so the realtime projection consumer observes
    /// a typed `SessionContextAdvanced` effect.
    session_context: Option<Arc<dyn meerkat_core::handles::SessionContextHandle>>,
}

impl SessionTaskControl {
    /// Publish the actor's current transcript authority (bound to this
    /// incarnation's generation) for observers that must not wait on the
    /// task. Called whenever the task is between commands and turns.
    /// Publish the actor's visible tool definitions when they changed.
    fn publish_visible_tool_defs<A: SessionAgent>(&self, agent: &A) {
        let current = agent.visible_tool_defs_shared();
        self.visible_tool_defs_tx.send_if_modified(|published| {
            let unchanged = published.len() == current.len()
                && published
                    .iter()
                    .zip(current.iter())
                    .all(|(published, current)| Arc::ptr_eq(published, current));
            if unchanged {
                false
            } else {
                *published = current;
                true
            }
        });
    }

    fn publish_transcript_authority<A: SessionAgent>(&self, agent: &A, generation: u64) {
        agent.publish_idle_tool_application_observations();
        let current: PublishedTranscriptAuthority = agent
            .session_transcript_authority()
            .map(|snapshot| snapshot.bind_actor_generation(generation))
            .map_err(|error| error.to_string());
        self.transcript_authority_tx.send_if_modified(|published| {
            if *published == current {
                false
            } else {
                *published = current;
                true
            }
        });
    }

    /// Publish first to the singular installed-projector lane, then fan out to
    /// best-effort broadcast subscribers. The dedicated queue absorbs bursts
    /// without letting a slow projector perturb live session ordering or lose
    /// its input through a UI-oriented broadcast ring. EventStore append
    /// remains asynchronous derived state rather than session authority.
    async fn publish_session_event(&self, envelope: EventEnvelope<AgentEvent>) {
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        publish_session_event_to_channels(
            &self.lossless_event_projection_tx,
            &self.event_journal,
            envelope,
        )
        .await;
        #[cfg(not(all(feature = "session-store", not(target_arch = "wasm32"))))]
        self.event_journal.publish(Arc::new(envelope));
    }

    /// Publish what is queued on the agent's event channel while no turn
    /// reads it: what a build reported, what a reconciliation between turns
    /// finalized. Each event goes to the session's stream now, so it waits
    /// for no turn and does not end with the actor. Before the session's
    /// first turn the build report records it for that turn (see
    /// [`BuildReport::published_outside_a_turn`]).
    async fn publish_events_queued_outside_a_turn(
        &self,
        agent_event_rx: &mut mpsc::Receiver<AgentEvent>,
        next_seq: &SessionEventLine,
        source: &EventSourceIdentity,
        by: PublishedOutsideATurn,
    ) {
        while let Ok(event) = agent_event_rx.try_recv() {
            let envelope = stamp_event_envelope(next_seq, source, event);
            lock_build_report(&self.build_report).published_outside_a_turn(&envelope, by);
            self.publish_session_event(envelope).await;
        }
    }

    fn advance_session_context_at(&self, observed_at: SystemTime, reason: &'static str) {
        let Some(handle) = self.session_context.as_ref() else {
            return;
        };
        let observed_ms = summary_updated_at_ms(observed_at);
        let current_ms = handle.current_watermark_ms();
        let updated_at_ms = observed_ms.max(current_ms.saturating_add(1));
        if let Err(err) = handle.context_advanced(updated_at_ms) {
            tracing::debug!(
                error = %err,
                reason,
                "AdvanceSessionContext rejected by DSL; projection refresh will rely on later ticks"
            );
        }
    }

    /// Update the summary watch channel and fire the DSL
    /// `AdvanceSessionContext` input so the realtime projection consumer
    /// receives a typed `SessionContextAdvanced` effect (W2-E).
    ///
    /// Monotonic: the DSL guard filters out non-advancing ticks, so a
    /// single call site at every mutation is correct even if two sites
    /// fire back-to-back without an intervening advance.
    fn publish_summary(&self, snapshot: SessionSummaryCache) {
        let updated_at = snapshot.updated_at;
        self.summary_tx.send_replace(snapshot);
        self.advance_session_context_at(updated_at, "summary");
    }
}

/// Convert a `SystemTime` summary timestamp into monotonic milliseconds
/// for the DSL's `AdvanceSessionContext` input. `UNIX_EPOCH`-relative.
/// Saturates to `u64::MAX` on dates far in the future (unreachable under
/// any realistic clock).
///
/// Uses [`meerkat_core::time_compat::UNIX_EPOCH`] so the same `SystemTime`
/// alias applies on both native and wasm32 (which uses `web_time`).
fn summary_updated_at_ms(updated_at: SystemTime) -> u64 {
    updated_at
        .duration_since(meerkat_core::time_compat::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Agent abstraction
// ---------------------------------------------------------------------------

/// A session builder that carries a host's MCP attempt guards, so the
/// session routers a surface builds itself install the same installation as
/// the agents' own routers ([`EphemeralSessionService::mcp_attempt_guards`]).
/// The guards' type is the builder's; this crate does not name it.
pub trait McpAttemptGuardSource {
    /// The host's guard installation.
    type Guards;

    /// The installed guards, if any.
    fn mcp_attempt_guards(&self) -> Option<&Self::Guards>;
}

/// What a live open did with a session's staged create-time prompt
/// ([`EphemeralSessionService::deliver_staged_prompt_for_live_open`]).
#[derive(Debug)]
#[non_exhaustive]
pub enum StagedPromptLiveOpenDelivery {
    /// No create-time prompt was staged, or a turn already consumed it.
    NothingStaged,
    /// Committed as the session's next user row, ahead of the realtime seed.
    Delivered,
    /// A `RunStarted` hook refused it; it stays staged for the first turn.
    Refused(meerkat_core::error::AgentError),
    /// The session's turn boundary was held, so an open that never waits
    /// behind a turn asked nothing of the actor. A turn in flight has already
    /// consumed a staged prompt; any other holder leaves it staged for the
    /// next open or the first turn. Only the non-waiting delivery
    /// (`PersistentSessionService::try_deliver_staged_prompt_for_live_open`)
    /// answers this.
    TurnBoundaryHeld,
}

/// Trait for building agents from session creation requests.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionAgentBuilder: Send + Sync {
    /// The concrete agent type.
    #[cfg(not(target_arch = "wasm32"))]
    type Agent: SessionAgent + Send + 'static;
    #[cfg(target_arch = "wasm32")]
    type Agent: SessionAgent + 'static;

    /// Resolve whether the selected model accepts inline video user content.
    ///
    /// Implementations with a richer configured model registry can override
    /// this; the default uses the canonical model capability catalog.
    async fn model_supports_inline_video(&self, identity: &SessionLlmIdentity) -> Option<bool> {
        meerkat_models::inline_video_support_for(identity.provider, &identity.model)
    }

    /// How operator-instruction entries lower for the model and binding
    /// `identity` names, as this builder serves them
    /// (`meerkat_core::ModelRegistry::instruction_lowering_for_identity`),
    /// or `None` when this builder cannot tell. A session's instruction read
    /// reports it, so a status read can say why a pending change waits.
    async fn instruction_lowering_for_identity(
        &self,
        identity: &SessionLlmIdentity,
    ) -> Option<meerkat_core::InstructionLowering> {
        let _ = identity;
        None
    }

    /// The auth binding a build that names `auth_binding` records in its
    /// session's metadata: the same binding stamped with the realm that
    /// declares it (a binding a realm inherits is recorded under its owner).
    /// `Ok(None)` when this builder does not resolve bindings, so a caller
    /// compares the named form alone. A binding this builder cannot resolve
    /// is an error.
    async fn recorded_auth_binding(
        &self,
        auth_binding: &meerkat_core::AuthBindingRef,
    ) -> Result<Option<meerkat_core::AuthBindingRef>, SessionError> {
        let _ = auth_binding;
        Ok(None)
    }

    /// Where this builder's agents keep the durable comms identity (the key
    /// pair) of each session they build with session-scoped comms
    /// ([`meerkat_core::SessionCommsIdentityRoot`]): a session service over
    /// this builder reports it, so a host that records a session's comms
    /// endpoint before its first build reads the key that build loads.
    ///
    /// REQUIRED, deliberately without a default: a builder that wraps
    /// another forwards it, and one that builds no comms of its own says so
    /// ([`meerkat_core::SessionCommsIdentityRoot::NotKept`]). A default would
    /// let a wrapper drop the root its inner builder uses, and a host would
    /// then record an endpoint from a key the session's first build never
    /// loads. A wrapper that does not answer does not compile:
    ///
    /// ```compile_fail
    /// use meerkat_core::AgentEvent;
    /// use meerkat_core::service::{CreateSessionRequest, SessionError};
    /// use meerkat_session::SessionAgentBuilder;
    ///
    /// struct Wrapper<B>(B);
    ///
    /// #[async_trait::async_trait]
    /// impl<B: SessionAgentBuilder> SessionAgentBuilder for Wrapper<B> {
    ///     type Agent = B::Agent;
    ///
    ///     async fn build_agent(
    ///         &self,
    ///         req: &CreateSessionRequest,
    ///         event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ///     ) -> Result<B::Agent, SessionError> {
    ///         self.0.build_agent(req, event_tx).await
    ///     }
    /// }
    /// ```
    ///
    /// and the same wrapper that forwards it does:
    ///
    /// ```no_run
    /// use meerkat_core::AgentEvent;
    /// use meerkat_core::service::{CreateSessionRequest, SessionError};
    /// use meerkat_session::SessionAgentBuilder;
    ///
    /// struct Wrapper<B>(B);
    ///
    /// #[async_trait::async_trait]
    /// impl<B: SessionAgentBuilder> SessionAgentBuilder for Wrapper<B> {
    ///     type Agent = B::Agent;
    ///
    ///     fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
    ///         self.0.session_comms_identity_root()
    ///     }
    ///
    ///     async fn build_agent(
    ///         &self,
    ///         req: &CreateSessionRequest,
    ///         event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ///     ) -> Result<B::Agent, SessionError> {
    ///         self.0.build_agent(req, event_tx).await
    ///     }
    /// }
    /// ```
    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot;

    /// Build an agent for a new session.
    ///
    /// The session the agent holds is the session's document, so what the
    /// request tells a build to write into it is the builder's to write:
    /// the request's `build.initial_metadata_entries` among it. The session
    /// service hands the labels a create names to the build as one of those
    /// entries ([`crate::SESSION_LABELS_KEY`]), and a builder that does not
    /// write it leaves the session's document, and with it the session's
    /// saved catalog entry, without labels.
    ///
    /// So a create that names labels reaches the builder with build options
    /// also when its caller gave none: the default options and that one
    /// entry. A builder that tells a request without `build` from one with
    /// default options sees such a create as the second.
    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<Self::Agent, SessionError>;

    /// Build an agent for a new session from a request the caller owns.
    ///
    /// A builder may move tool dispatchers out of `req` (for example
    /// `build.external_tools`) so the agent's composed tool surface owns them
    /// exclusively. Session-time binding (owner session, ops registry) can
    /// only rebind an exclusively owned dispatcher; one still shared with the
    /// request would be refused. Everything else in `req` stays readable
    /// after the call. The default builds from the borrowed request.
    async fn build_agent_taking_tools(
        &self,
        req: &mut CreateSessionRequest,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<Self::Agent, SessionError> {
        self.build_agent(req, event_tx).await
    }

    /// Reconcile durable compaction stages for an exact session before its
    /// live [`SessionAgent`] has been materialized.
    ///
    /// The runtime calls this seam only when its authoritative compaction
    /// outbox is empty. An empty outbox is still semantic authority: every
    /// durable stage for `session_id` is an uncommitted crash/cancellation
    /// orphan and must be aborted. The builder owns this pre-materialization
    /// boundary because it owns construction-time access to the canonical
    /// memory backend. Generic builders fail closed until they explicitly
    /// provide that backend-owned reconciliation.
    async fn abort_absent_session_compaction_stages(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        Err(SessionError::Unsupported(format!(
            "session builder cannot reconcile durable compaction stages before session {session_id} is materialized"
        )))
    }

    /// Finalize the durable compaction stages of `projections`, committed
    /// rewrites of the exact session `session_id` that no live
    /// [`SessionAgent`] hosts, and answer the records each one published,
    /// in `projections` order.
    ///
    /// The persistent service calls this seam for a cold settle of the
    /// session's owed projections
    /// (`PersistentSessionService::settle_owed_compaction_projections`).
    /// Every projection names a row the runtime's compaction outbox holds
    /// pending, so each stage is committed authority and its finalization is
    /// idempotent. The builder owns this boundary because it owns
    /// construction-time access to the canonical memory backend. Generic
    /// builders fail closed until they explicitly provide it, and a builder
    /// that wraps another forwards it.
    async fn finalize_absent_session_compaction_stages(
        &self,
        session_id: &SessionId,
        projections: &[meerkat_core::memory::CompactionProjectionId],
    ) -> Result<Vec<Vec<meerkat_core::memory::MemoryRecord>>, SessionError> {
        let _ = projections;
        Err(SessionError::Unsupported(format!(
            "session builder cannot finalize the durable compaction stages of session {session_id} without its live agent"
        )))
    }

    /// End the background work the archived session `session` started and
    /// left running.
    ///
    /// The persistent service calls this seam once the archive of the
    /// session is durable, with the session as it was archived. Nothing of
    /// an archived session reads the result of work it started, so work
    /// that outlives its turn (a background shell job) is ended and does
    /// not run on without an owner. The builder owns this boundary because
    /// it owns construction-time access to the stores such work is recorded
    /// in. A builder whose agents start no such work has none to end, which
    /// is the default; a builder that wraps another forwards it.
    ///
    /// The archive stands whatever this answers: an error says the work
    /// could not be asked to end, and is the caller's to report. `deadline`
    /// is the archive's own: an implementation asks no further work once it
    /// has passed and leaves the rest untouched, since the archive must not
    /// be held past its budget. The call is also dropped when the deadline
    /// ends at one of its awaits, so each step of an implementation must
    /// leave the work either asked or untouched.
    async fn end_archived_session_background_work(
        &self,
        session: &meerkat_core::Session,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<(), SessionError> {
        let _ = (session, deadline);
        Ok(())
    }

    /// The background work the archived session `session` started that has
    /// not ended, each named by the id its own read takes (a background
    /// shell job's job id).
    ///
    /// It reads and ends nothing. Asked after
    /// [`Self::end_archived_session_background_work`] it names the work that
    /// was asked to end and has not ended yet, and the work that call did
    /// not reach. Work named here may end a moment later; whether it has is
    /// read from the work itself.
    ///
    /// `Some` is this builder's answer after it looked, and an empty list is
    /// then its word that none is left. `None` says the builder did not or
    /// could not look, which is the default: "not known" is never "none
    /// left". A builder that wraps another forwards the call; one that does
    /// not answers "not known" for every session.
    ///
    /// # Errors
    ///
    /// The record of the session's work could not be read: nothing is known
    /// of it, which is not the same as none.
    async fn archived_session_background_work_not_ended(
        &self,
        session: &meerkat_core::Session,
    ) -> Result<Option<Vec<String>>, SessionError> {
        let _ = session;
        Ok(None)
    }
}

/// Trait abstracting over the agent's run/cancel interface.
pub struct SessionAgentTurnInput {
    pub work_authorization: Option<meerkat_core::WorkAuthorizationContext>,
    pub prompt: meerkat_core::types::ContentInput,
    /// Host-attached injected context for this turn. Each entry materializes
    /// as a separate typed injected-context user message immediately before
    /// the turn's user message. Must be empty when `typed_turn_appends` is
    /// non-empty (the runtime authored the whole transcript for the turn).
    pub injected_context: Vec<meerkat_core::types::ContentInput>,
    pub handling_mode: meerkat_core::types::HandlingMode,
    pub render_metadata: Option<meerkat_core::types::RenderMetadata>,
    pub typed_turn_appends: Vec<meerkat_core::lifecycle::run_primitive::ConversationAppend>,
    /// Runtime-admitted model request context. The core projector applies it
    /// for this turn only; it never becomes canonical session transcript.
    pub request_contexts: Vec<meerkat_core::lifecycle::TurnRequestContext>,
    pub transcript_identity: Option<meerkat_core::types::TranscriptMessageIdentity>,
    pub execution_kind: Option<meerkat_core::lifecycle::RuntimeExecutionKind>,
}

/// The input of a resumed run: the run a durable session left open, which
/// the runtime dispatches again under its original id.
///
/// It carries no prompt. The run's inputs are already in the session, and the
/// agent re-enters its loop from the session's run cursor.
#[derive(Debug)]
#[non_exhaustive]
pub struct SessionAgentResumeInput {
    /// The run the runtime resumed. The agent refuses a run cursor that
    /// names another run.
    pub run_id: meerkat_core::lifecycle::RunId,
    /// The provisional checkpoint receipt the session was materialized from.
    /// The resumed run's next checkpoint chains from it.
    pub receipt: meerkat_core::RunCheckpointReceipt,
    pub work_authorization: Option<meerkat_core::WorkAuthorizationContext>,
    /// Runtime-admitted model request context, for this run only.
    pub request_contexts: Vec<meerkat_core::lifecycle::TurnRequestContext>,
    pub transcript_identity: Option<meerkat_core::types::TranscriptMessageIdentity>,
    /// The interrupted tool calls whose notices the session's runtime still
    /// owes, unacknowledged: a resumed round answers a call of its own run
    /// whose process had started with these custody facts instead of
    /// dispatching it again.
    pub interrupted_calls: Vec<meerkat_core::tool_process::InterruptedToolCall>,
}

/// Runtime facts of one dispatched run that the persistent session service
/// hands to its session task with the turn. They never travel in the public
/// turn request.
#[derive(Debug, Default)]
pub(crate) struct RuntimeTurnRunContext {
    /// The runtime's id for the dispatched run.
    pub(crate) run_id: Option<meerkat_core::lifecycle::RunId>,
    /// The inputs the runtime bound to the run when it dispatched it.
    pub(crate) run_start_input_ids: Vec<meerkat_core::lifecycle::InputId>,
    /// For a resumed run, the provisional checkpoint receipt the session was
    /// materialized from.
    pub(crate) resume_receipt: Option<meerkat_core::RunCheckpointReceipt>,
    /// A snapshot can be empty. Without a receipt, its presence distinguishes
    /// an input restart from a fresh dispatch.
    pub(crate) resume_interrupted_calls:
        Option<Vec<meerkat_core::tool_process::InterruptedToolCall>>,
}

/// Exact noncommitting input for one already-bound durable session agent.
///
/// The snapshot is the same clone whose revision was sealed before machine
/// admission. `dispatch_admission` is process-local and reaches the actual
/// member dispatcher through [`meerkat_core::ToolDispatchContext`].
#[derive(Clone)]
pub struct LiveBridgeSessionOperationRequest {
    pub operation_id: Arc<str>,
    pub snapshot: meerkat_core::Session,
    pub semantic_request: meerkat_core::types::ContentInput,
    pub dispatch_admission: meerkat_core::LiveBridgeToolDispatchAdmission,
    pub run_permit: meerkat_core::LiveBridgeNoncommittingRunPermit,
}

impl std::fmt::Debug for LiveBridgeSessionOperationRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LiveBridgeSessionOperationRequest")
            .field("operation_id", &"[REDACTED]")
            .field("session_id", &"[REDACTED]")
            .field("semantic_request", &"[REDACTED]")
            .field("dispatch_admission", &self.dispatch_admission)
            .field("run_permit", &self.run_permit)
            .finish()
    }
}

pub type LiveBridgeSessionOperationTerminalReceiver =
    oneshot::Receiver<Result<RunResult, meerkat_core::error::AgentError>>;

pub type LiveBridgePreparedSessionOperation = meerkat_core::LiveBridgePreparedOperation;

/// Result, actual session mutation, and known native settlement diagnostics.
/// The diagnostics remain available if durable publication later fails.
pub type ToolApplicationSessionSettlement = (
    Result<serde_json::Value, AgentError>,
    bool,
    Vec<meerkat_core::ops::ToolDispatchSettlementFailure>,
);

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionAgent: Send {
    /// Mint the native, exact-owner application executor. Custom agents that
    /// do not provide it retain the serialized `tool_application` path.
    fn tool_application_executor(&self) -> Option<meerkat_core::ToolApplicationExecutor> {
        None
    }

    /// Apply an opaque result only to the Agent that minted its executor.
    /// The native settlement reports actual session changes even on error.
    fn settle_tool_application(
        &mut self,
        outcome: meerkat_core::ToolApplicationExecutionOutcome,
    ) -> ToolApplicationSessionSettlement {
        let failures = outcome.settlement_failures();
        (
            outcome.into_refused_result(AgentError::ConfigError(
                "tool application settlement is not supported by this session agent".into(),
            )),
            false,
            failures,
        )
    }

    /// Publish canonical host observations between native actor commands.
    fn publish_idle_tool_application_observations(&self) {}

    /// Process-only host observations published by this exact live Agent.
    fn tool_application_observation_reader(
        &self,
    ) -> Option<meerkat_core::tool_application::ToolApplicationObservationReader> {
        None
    }

    /// Validate that this exact live member supports the experimental bridge
    /// before any live channel or provider transport is opened.
    fn validate_live_bridge_member_eligibility(
        &self,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "live bridge execution is unsupported by this session agent".to_string(),
        ))
    }

    /// Validate support and exact live-session identity before the session
    /// actor transfers custody to the accepted operation.
    fn validate_live_bridge_operation(
        &self,
        _request: &LiveBridgeSessionOperationRequest,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "live bridge execution is unsupported by this session agent".to_string(),
        ))
    }

    /// Mint operation-local execution material from this exact actor-owned
    /// member before acceptance. The returned future must not borrow or mutate
    /// this SessionAgent, allowing ordinary actor commands to proceed while it
    /// runs.
    fn prepare_live_bridge_operation(
        &self,
        _request: LiveBridgeSessionOperationRequest,
        _cancellation: tokio::sync::watch::Receiver<bool>,
    ) -> Result<LiveBridgePreparedSessionOperation, meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "live bridge execution is unsupported by this session agent".to_string(),
        ))
    }

    /// Release what the agent's construction handed it (its MCP router's
    /// own surface lineages). The session task awaits this before it reports
    /// its exit, so an ordinary observed actor exit means they are released.
    /// Limits: a task that panics or is aborted never runs this; its agent is
    /// dropped instead, which closes the router's connections without
    /// releasing its lineages, and the surface's lineage fence keeps a later
    /// holder's staging and connection safe from them.
    async fn release_owned_resources(&mut self) {}

    /// Run the agent with the given prompt, streaming events.
    async fn run_with_events(
        &mut self,
        prompt: meerkat_core::types::ContentInput,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError>;

    /// Reconcile/finalize compaction memory stages authorized by the exact
    /// RuntimeStore atomic outbox. Standalone agents have no such authority.
    async fn reconcile_runtime_compaction_projections(
        &mut self,
        intents: &[meerkat_core::CompactionProjectionIntent],
    ) -> Result<(), meerkat_core::error::AgentError> {
        if intents.is_empty() {
            Ok(())
        } else {
            Err(meerkat_core::error::AgentError::ConfigError(
                "runtime compaction projection reconciliation is unsupported by this session agent"
                    .to_string(),
            ))
        }
    }

    /// Await a supervised sticky-fallback control transaction whose original
    /// run future may have been dropped by a hard interrupt. Runtime-backed
    /// agents publish or compensate the retained saga before the session task
    /// reports the turn result; agents without sticky fallback state are a
    /// no-op.
    async fn settle_inflight_sticky_model_fallback(
        &mut self,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Ok(())
    }

    /// Abort any invisible compaction-memory stage owned by a run future that
    /// was dropped by a hard interrupt before the runtime could atomically
    /// commit its session snapshot and outbox intent.
    ///
    /// SessionTask invokes this only for the hard-interrupt path. Successful
    /// runs must retain their stage until RuntimeStore::atomic_apply commits the
    /// paired transcript rewrite.
    async fn abort_uncommitted_compaction_projections(
        &mut self,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Ok(())
    }

    /// Consume the exact current-run machine-terminal failure witness, if the
    /// concrete agent produced one. Implementations must not infer this from a
    /// post-only snapshot; `Ok(None)` is the safe default for agents without
    /// generated turn-machine authority.
    fn take_runtime_terminal_failure_witness(
        &mut self,
    ) -> Result<Option<meerkat_core::TurnErrorMetadata>, meerkat_core::error::AgentError> {
        Ok(None)
    }

    /// Run the next turn.
    ///
    /// `handling_mode` and `render_metadata` are runtime-owned semantics:
    /// the runtime routes Queue/Steer BEFORE calling the executor, so by
    /// the time this method runs the routing decision is already made.
    /// These parameters are present on the trait because the session task
    /// forwards them from `StartTurnRequest`, but implementations should
    /// not act on them — the runtime is the canonical owner.
    ///
    /// The default rejects non-Queue handling_mode and non-None render_metadata
    /// to prevent silent flattening on paths that can't honor them (§5).
    async fn run_turn_with_events(
        &mut self,
        input: SessionAgentTurnInput,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        if input.work_authorization.is_some() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "work authorization is not supported by this session agent".to_string(),
            ));
        }
        if input.handling_mode != meerkat_core::types::HandlingMode::Queue {
            return Err(meerkat_core::error::AgentError::ConfigError(format!(
                "handling_mode {:?} requires a runtime-backed surface",
                input.handling_mode,
            )));
        }
        if input.render_metadata.is_some() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "render_metadata requires a runtime-backed surface".to_string(),
            ));
        }
        if !input.typed_turn_appends.is_empty() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "typed turn appends require a runtime-backed surface".to_string(),
            ));
        }
        if input.transcript_identity.is_some() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "transcript identity requires a runtime-backed surface".to_string(),
            ));
        }
        if !input.injected_context.is_empty() {
            // The plain run entry cannot materialize typed injected-context
            // messages; silently folding them into the prompt would launder
            // the typed role away (§5). Fail closed.
            return Err(meerkat_core::error::AgentError::ConfigError(
                "injected context is not supported by this session agent".to_string(),
            ));
        }
        if !input.request_contexts.is_empty() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "transient turn context is not supported by this session agent".to_string(),
            ));
        }
        self.run_with_events(input.prompt, event_tx).await
    }

    /// Continue from the existing session transcript without pushing a new user
    /// message. Used for deferred first-turn prompts and staged callback
    /// tool-result continuations.
    async fn run_pending_with_events(
        &mut self,
        transcript_identity: Option<meerkat_core::types::TranscriptMessageIdentity>,
        _execution_kind: Option<meerkat_core::lifecycle::RuntimeExecutionKind>,
        request_contexts: Vec<meerkat_core::lifecycle::TurnRequestContext>,
        work_authorization: Option<meerkat_core::WorkAuthorizationContext>,
        _event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        if work_authorization.is_some() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "work authorization is not supported by this session agent".to_string(),
            ));
        }
        if transcript_identity.is_some() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "transcript identity requires a runtime-backed surface".to_string(),
            ));
        }
        if !request_contexts.is_empty() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "transient turn context is not supported by this session agent".to_string(),
            ));
        }
        Err(meerkat_core::error::AgentError::ConfigError(
            "run_pending_with_events is not supported by this session agent".to_string(),
        ))
    }

    /// Continue the run the session's durable run cursor names, from its
    /// last committed round, instead of starting a turn.
    ///
    /// The runtime dispatches a resumed run with
    /// [`meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun`]. An agent
    /// without durable round commits cannot resume one.
    async fn resume_run_with_events(
        &mut self,
        input: SessionAgentResumeInput,
        _event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(format!(
            "this session agent cannot resume run {}",
            input.run_id
        )))
    }

    /// Record the inputs the runtime bound to the run this turn starts, so a
    /// durable session's run cursor names every input of the run. The
    /// runtime calls it before every runtime-dispatched turn; an agent
    /// without durable round commits ignores it.
    fn set_run_start_input_ids(&mut self, _input_ids: Vec<meerkat_core::lifecycle::InputId>) {}

    /// Supply an input restart, including any interrupted calls. Even an
    /// empty snapshot requires the agent to check for legacy submissions.
    /// A fresh run or cursor resume clears the staged restart with None.
    fn set_run_start_interrupted_calls(
        &mut self,
        calls: Option<&[meerkat_core::tool_process::InterruptedToolCall]>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        if calls.is_none() {
            return Ok(());
        }
        Err(meerkat_core::error::AgentError::ConfigError(
            "this session agent cannot restart a run from inputs".to_string(),
        ))
    }

    /// Stage skill references to resolve and inject on the next turn.
    fn set_skill_references(&mut self, refs: Option<Vec<meerkat_core::skills::SkillKey>>);

    /// Infallible cleanup after the run future is dropped. Implementations
    /// accepting a work context must release their active reference here as
    /// well as on normal return; it must not survive into another invocation.
    fn clear_work_authorization(&mut self) {}

    /// Apply or clear a per-turn tool overlay.
    fn set_turn_tool_overlay(
        &mut self,
        overlay: Option<TurnToolOverlay>,
    ) -> Result<(), meerkat_core::error::AgentError>;

    /// Stage the runtime batch's resolved reasoning-effort preference for the
    /// next run (`None` clears it). An agent that cannot lower it onto its
    /// requests refuses a present one rather than dropping it silently.
    fn set_turn_request_reasoning(
        &mut self,
        disposition: Option<meerkat_core::lifecycle::run_primitive::ReasoningBatchDisposition>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        match disposition {
            None => Ok(()),
            Some(_) => Err(meerkat_core::error::AgentError::ConfigError(
                "request reasoning preference is not supported by this session agent".to_string(),
            )),
        }
    }

    /// Apply staged callback tool results before the next continuation turn.
    fn apply_pending_tool_results(
        &mut self,
        results: Vec<meerkat_core::ToolResult>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        if results.is_empty() {
            return Ok(());
        }
        Err(meerkat_core::error::AgentError::ConfigError(
            "staged tool-result continuations are not supported by this session agent".to_string(),
        ))
    }

    /// Retain this actor's actual immutable selected client during native
    /// setup. No serialized identity can provide a client. Custom builders
    /// that do not support pinning remain unavailable for governed setup.
    fn pin_controller_client(&self) -> Option<meerkat_core::ControllerModelClient> {
        None
    }

    /// Attach one reviewed MCP server to this member's own router, between
    /// turns. Builders without a live MCP attachment surface refuse.
    async fn attach_mcp_server(
        &mut self,
        attachment: meerkat_core::mcp_attachment::LiveMcpAttachment,
    ) -> Result<
        meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
        meerkat_core::mcp_attachment::LiveMcpAttachError,
    > {
        let _ = attachment;
        Err(meerkat_core::mcp_attachment::LiveMcpAttachError::Unsupported)
    }

    /// Withdraw an installed reviewed MCP add through this actor's own
    /// grant service. A custom builder must opt in.
    async fn retire_mcp_server(
        &mut self,
        attempt: &meerkat_core::mcp_attachment::McpAttachmentAttempt,
    ) -> Result<(), meerkat_core::mcp_attachment::LiveMcpAttachError> {
        let _ = attempt;
        Err(meerkat_core::mcp_attachment::LiveMcpAttachError::Unsupported)
    }

    /// Replace the LLM client for subsequent turns with another client for
    /// the session's current model. A client for another provider or model
    /// is refused with `AgentError::ClientModelChangeRequiresHotSwap`; a model
    /// change goes through `hot_swap_llm_identity`.
    fn replace_client(
        &mut self,
        _client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "live client replacement is not supported by this session agent".to_string(),
        ))
    }

    /// Atomically update the live client and the session's durable LLM identity.
    fn hot_swap_llm_identity(
        &mut self,
        client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
        identity: SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), meerkat_core::error::AgentError>;

    /// Stage an external tool visibility filter for subsequent turns.
    fn stage_external_tool_filter(
        &mut self,
        _filter: meerkat_core::ToolFilter,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Ok(())
    }

    /// Replace the canonical tool visibility state carried by the live session.
    fn set_tool_visibility_state(
        &mut self,
        _state: Option<meerkat_core::SessionToolVisibilityState>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "tool visibility updates are not supported by this session agent".to_string(),
        ))
    }

    /// Handle a newly admitted application request without borrowing an old run.
    async fn tool_application(
        &mut self,
        _request: meerkat_core::ToolApplicationRequest,
        _context: meerkat_core::ToolDispatchContext,
    ) -> Result<serde_json::Value, meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "tool applications are not supported by this session agent".into(),
        ))
    }

    /// Dispatch an external tool call through the session's canonical dispatcher.
    async fn dispatch_external_tool_call(
        &mut self,
        _call: meerkat_core::ToolCall,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "external live tool dispatch is not supported by this session agent".to_string(),
        ))
    }

    /// Dispatch an external tool call with a caller-specific timeout policy.
    async fn dispatch_external_tool_call_with_timeout_policy(
        &mut self,
        call: meerkat_core::ToolCall,
        _timeout_policy: meerkat_core::ToolDispatchTimeoutPolicy,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_core::error::AgentError> {
        self.dispatch_external_tool_call(call).await
    }

    /// Cancel the currently running turn.
    fn cancel(&mut self);

    /// Cancel a turn whose run future a hard interrupt has dropped, and
    /// return the run's canonical terminal event.
    ///
    /// The dropped future never reaches the agent's own failure path, so an
    /// agent that published `RunStarted` returns `RunFailed` (error class
    /// `cancelled`) here and the session task publishes it on the session
    /// event stream. The default cancels and returns `None`, which is right
    /// only for agents that publish no run lifecycle events.
    fn cancel_dropped_run(&mut self) -> Option<AgentEvent> {
        self.cancel();
        None
    }

    /// End the run-scoped tool grants of the run
    /// [`Self::cancel_dropped_run`] just cancelled. The cancel is
    /// synchronous, so the session task awaits this right after it. The
    /// default ends nothing, which is right only for an agent without a tool
    /// grant gate.
    async fn end_dropped_run_tool_grants(&mut self) {}

    /// End a turn whose run future a graceful requeue stop's suspension has
    /// dropped, with no terminal and no closing write, and say how the run
    /// ended: resumable from its last round commit, or past its final save.
    /// The default (`None`) is for an agent without durable round commits:
    /// the session task then cancels the run as for a hard interrupt.
    fn suspend_dropped_run(&mut self) -> Option<meerkat_core::DroppedRunSuspension> {
        None
    }

    /// Typed command sender for cancel-after-boundary requests.
    ///
    /// Implementations expose a supported exact-cancellation capability only
    /// when this sender is paired with [`Self::turn_state_handle`]. A sender
    /// alone cannot prove which run owns a queued command.
    fn cancel_after_boundary_handle(&self) -> Option<CancelAfterBoundarySender> {
        None
    }

    /// Runtime-owned turn-state handle, when the agent was built through a
    /// machine-backed runtime binding.
    fn turn_state_handle(&self) -> Option<Arc<dyn TurnStateHandle>> {
        None
    }

    /// Session-context advancement handle (W2-E / issue #264).
    ///
    /// Runtime-backed agents expose the session's DSL handle here. The
    /// session task fires `context_advanced(updated_at_ms)` on every
    /// `summary_tx.send_replace` so the realtime projection consumer
    /// observes canonical session-truth advancement as a typed effect
    /// instead of polling a watch channel.
    ///
    /// Explicit standalone agents and tests without runtime bindings return
    /// `None`; the task has no runtime context observer to notify. Browser
    /// agents use `SessionOwned` bindings and expose the canonical handle.
    fn session_context_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::handles::SessionContextHandle>> {
        None
    }

    /// Get the session ID.
    fn session_id(&self) -> SessionId;

    /// Take a snapshot of the current session state.
    fn snapshot(&self) -> SessionSnapshot;

    /// Take a diagnostic snapshot of the live execution state, if supported.
    fn execution_snapshot(
        &self,
    ) -> Result<Option<meerkat_core::AgentExecutionSnapshot>, SnapshotProjectionError> {
        Ok(None)
    }

    /// Take a diagnostic snapshot of the live tool-scope state, if supported.
    fn tool_scope_snapshot(&self) -> Option<meerkat_core::ToolScopeSnapshot> {
        None
    }

    /// How the live session's next model request projects its tool catalog
    /// ([`meerkat_core::ToolCatalogView`]), if supported.
    fn tool_catalog_view(&self) -> Option<meerkat_core::ToolCatalogView> {
        None
    }

    /// Snapshot the canonical visible tool definitions for the live session.
    fn visible_tool_defs(&self) -> Vec<meerkat_core::ToolDef> {
        Vec::new()
    }

    /// The visible tool definitions as shared handles, for publication.
    /// Implementations whose tools keep their allocation while unchanged
    /// should override this so republication is detected by pointer.
    fn visible_tool_defs_shared(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
        self.visible_tool_defs()
            .into_iter()
            .map(Arc::new)
            .collect::<Vec<_>>()
            .into()
    }

    /// Take a diagnostic snapshot of the live external tool-surface state, if supported.
    fn external_tool_surface_snapshot(&self) -> Option<meerkat_core::ExternalToolSurfaceSnapshot> {
        None
    }

    /// Clone the full session (messages + metadata) for persistence.
    ///
    /// This is more expensive than `snapshot()` because it includes the
    /// full message history. Only called by `PersistentSessionService`
    /// after each turn.
    fn session_clone(&self) -> Result<meerkat_core::Session, AgentError>;

    /// Observe the live transcript's exact bounded authority without exporting
    /// or cloning its accumulated document.
    fn session_transcript_authority(
        &self,
    ) -> Result<SessionTranscriptAuthoritySnapshot, AgentError>;

    /// Classify callback-result ingress against the actor-owned canonical
    /// Session. Implementations with direct session access should override
    /// this; the default remains exact for lightweight/test agents.
    fn classify_callback_result_ingress(
        &self,
        incoming: &[ToolResult],
    ) -> Result<meerkat_core::session::CallbackResultIngress, AgentError> {
        self.session_clone()?
            .classify_callback_result_ingress(incoming)
    }

    /// Return the durable LLM identity authored by the concrete agent builder.
    ///
    /// Factory-backed agents resolve this through the same model registry path
    /// that constructs the runtime client and persisted session metadata. Mock
    /// or legacy agents without durable metadata may return `None`.
    fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
        None
    }

    /// Observe the session transcript tail.
    ///
    /// This is deliberately a typed observation, not a pending-boundary
    /// decision. Generated turn-admission authority owns which tail kinds can
    /// admit pending continuation.
    fn observed_session_tail(&self) -> ObservedSessionTailKind;

    /// Update the `keep_alive` flag in the session's durable metadata.
    ///
    /// Called by the session task when the runtime overrides keep-alive on a
    /// live session. This ensures subsequent inheriting calls observe the
    /// updated value.
    fn update_keep_alive(&mut self, _keep_alive: bool) {}

    /// Apply one change to the session's durable MCP attachment intents.
    fn apply_mcp_attachment_intent(
        &mut self,
        _mutation: meerkat_core::McpAttachmentIntentMutation,
    ) -> Result<meerkat_core::McpAttachmentIntentRecorded, meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "MCP attachment intents are not supported by this session agent".to_string(),
        ))
    }

    /// Update the canonical mob operator authority persisted on the session.
    fn update_mob_tool_authority_context(
        &mut self,
        _authority_context: Option<MobToolAuthorityContext>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "mob tool authority updates are not supported by this session agent".to_string(),
        ))
    }

    /// Append ordinary ordered System messages at the current transcript tail.
    ///
    fn append_system_messages(&mut self, _contents: Vec<String>) -> Result<(), AgentError> {
        Err(AgentError::ConfigError(
            "ordinary System-message append is not supported by this session agent".to_string(),
        ))
    }

    /// Append one ordinary ordered System message with explicit control identity.
    fn append_system_message_control(
        &mut self,
        _req: AppendSystemContextRequest,
    ) -> Result<meerkat_core::service::AppendSystemContextStatus, AgentError> {
        Err(AgentError::ConfigError(
            "ordinary System-message control append is not supported by this session agent"
                .to_string(),
        ))
    }

    /// Apply a native-owner context command at the actual actor mutation seam.
    /// Unsupported agents cannot downgrade it to the unauthenticated method.
    fn append_governed_system_context(
        &mut self,
        _control: meerkat_core::service::SystemContextAppendControl,
    ) -> Result<AppendSystemContextResult, SessionControlError> {
        Err(meerkat_core::OperationAuthorizationError::Unavailable.into())
    }

    /// Append one typed system notice to the canonical Session document once
    /// (no turn).
    fn append_system_notice_control(
        &mut self,
        _record: meerkat_core::types::SystemNoticeRecord,
    ) -> Result<meerkat_core::service::AppendSystemContextStatus, AgentError> {
        Err(AgentError::ConfigError(
            "typed system-notice control append is not supported by this session agent".to_string(),
        ))
    }

    /// Append one typed chronological instruction activation to the actor-owned
    /// canonical Session document.
    fn activate_instruction_control(
        &mut self,
        _request: meerkat_core::InstructionActivationRequest,
    ) -> Result<meerkat_core::InstructionActivationMutation, meerkat_core::InstructionActivationError>
    {
        Err(meerkat_core::InstructionActivationError::Unsupported(
            "this session agent does not expose the canonical Session document".to_string(),
        ))
    }

    /// Record one session-owned operator-instruction write in the
    /// actor-owned canonical Session document. It changes the recorded
    /// target only; the next fresh run start applies it.
    fn set_session_instruction_control(
        &mut self,
        _write: meerkat_core::SessionInstructionWrite,
    ) -> Result<
        meerkat_core::SessionInstructionReceipt,
        meerkat_core::service::SessionInstructionError,
    > {
        Err(meerkat_core::service::SessionInstructionError::DurabilityUnavailable)
    }

    /// Record a mob member's operator-instruction snapshot in the
    /// actor-owned canonical Session document.
    fn record_instruction_target_control(
        &mut self,
        _record: meerkat_core::InstructionTargetRecord,
    ) -> Result<
        meerkat_core::InstructionRecordReceipt,
        meerkat_core::service::SessionInstructionError,
    > {
        Err(meerkat_core::service::SessionInstructionError::DurabilityUnavailable)
    }

    /// Release a mob member session's operator-instruction target on behalf
    /// of the mob that owns it, in the actor-owned canonical Session
    /// document: the target empties and is unowned.
    fn release_instruction_target_control(
        &mut self,
        _mob_id: &str,
    ) -> Result<
        meerkat_core::InstructionReleaseDisposition,
        meerkat_core::service::SessionInstructionError,
    > {
        Err(meerkat_core::service::SessionInstructionError::DurabilityUnavailable)
    }

    /// At a turn's run start, after its start disposition is resolved and
    /// before any input of the run is appended: apply the session's pending
    /// operator instructions when the session-document authority authorizes
    /// it. `run_id` is the run a runtime dispatched, if any; an agent that
    /// runs its own run identity names the run it runs. An agent without a
    /// canonical Session document applies nothing.
    fn apply_run_start_operator_instructions(
        &mut self,
        _run_start: meerkat_core::InstructionRunStart,
        _run_id: Option<meerkat_core::lifecycle::RunId>,
    ) -> Result<meerkat_core::RunStartInstructionOutcome, meerkat_core::error::AgentError> {
        Ok(meerkat_core::RunStartInstructionOutcome::NotNeeded)
    }

    /// Conclude the turn's run start once the turn ends. The agent reports
    /// from its own run whether that run started: a run that never started
    /// (a refusal or a veto before it, an interrupt before it began) takes
    /// back the operator-instruction entry its run start applied and
    /// restores the recorded target, so the changes stay pending. Returns
    /// whether an entry was taken back. An agent that applies nothing has
    /// nothing to conclude.
    fn conclude_run_start_operator_instructions(
        &mut self,
    ) -> Result<bool, meerkat_core::error::AgentError> {
        Ok(false)
    }

    async fn prepare_head_canonical_runtime_boundary(
        &mut self,
        _request: HeadCanonicalRuntimeBoundaryPrepareRequest,
    ) -> Result<PreparedHeadCanonicalRuntimeBoundary, AgentError> {
        Err(AgentError::ConfigError(
            "HeadCanonical boundary preparation is not supported by this session agent".to_string(),
        ))
    }

    fn acknowledge_head_canonical_runtime_boundary(
        &mut self,
        _successor_head_token: &str,
    ) -> Result<HeadCanonicalRuntimeBoundaryAcknowledgeOutcome, AgentError> {
        Err(AgentError::ConfigError(
            "HeadCanonical boundary acknowledgement is not supported by this session agent"
                .to_string(),
        ))
    }

    /// Adopt the runtime's store-owned HeadCanonical compaction finalization
    /// as this agent's metadata baseline
    /// (`Session::acknowledge_head_canonical_compaction_finalization`).
    fn acknowledge_head_canonical_compaction_finalization(
        &mut self,
        _committed: &meerkat_core::SessionHeadMetadataIdentity,
    ) -> Result<(), AgentError> {
        Err(AgentError::ConfigError(
            "HeadCanonical compaction finalization acknowledgement is not supported by this session agent"
                .to_string(),
        ))
    }

    /// Admit a staged create-time prompt that a live open delivers in place
    /// of a turn: the `RunStarted` hooks a turn carrying it would run. A
    /// denial keeps the prompt staged. The default (an agent without hooks)
    /// admits it.
    async fn admit_staged_prompt_for_live_open(
        &mut self,
        _prompt: &ContentInput,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Ok(())
    }

    /// Append externally-produced user content into the canonical transcript.
    fn append_external_user_content(
        &mut self,
        _content: ContentInput,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "external user content append is not supported by this session agent".to_string(),
        ))
    }

    /// Append externally-produced assistant output into the canonical transcript.
    ///
    /// Returns the `assistant_message_id` core minted for the committed row
    /// (see `Session::append_external_assistant_blocks`), or `None` when no
    /// row was committed. The session task stamps the `text_complete` and
    /// `turn_completed` it publishes for this commit with that id.
    fn append_external_assistant_output(
        &mut self,
        _blocks: Vec<meerkat_core::types::AssistantBlock>,
        _stop_reason: meerkat_core::types::StopReason,
        _usage: Usage,
    ) -> Result<Option<meerkat_core::types::AssistantMessageId>, meerkat_core::error::AgentError>
    {
        Err(meerkat_core::error::AgentError::ConfigError(
            "external assistant output append is not supported by this session agent".to_string(),
        ))
    }

    /// Record the usage of an externally-produced turn that committed no
    /// output (#1883: a failed live response). It advances session usage and
    /// the budget; it commits no row and publishes no turn terminal.
    fn record_external_turn_usage(
        &mut self,
        _usage: meerkat_core::TurnUsage,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "external turn usage recording is not supported by this session agent".to_string(),
        ))
    }

    /// Apply an identity-bearing provider realtime transcript event.
    fn append_realtime_transcript_event(
        &mut self,
        _event: RealtimeTranscriptEvent,
    ) -> Result<RealtimeTranscriptApplyOutcome, meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "realtime transcript append is not supported by this session agent".to_string(),
        ))
    }

    fn append_realtime_transcript_event_for_channel(
        &mut self,
        _event: RealtimeTranscriptEvent,
        _channel_id: meerkat_core::LiveChannelId,
    ) -> Result<RealtimeTranscriptApplyOutcome, meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "channel-scoped realtime transcript append is not supported by this session agent"
                .to_string(),
        ))
    }

    /// Observe one exact unmaterialized spoken segment before generated
    /// playback-prefix authority decides whether canonical truncation is legal.
    fn staged_realtime_assistant_segment_text(
        &self,
        _response_id: &str,
        _item_id: &str,
        _content_index: u32,
    ) -> Option<String> {
        None
    }

    fn staged_realtime_assistant_segment_is_final(
        &self,
        _response_id: &str,
        _item_id: &str,
        _content_index: u32,
    ) -> bool {
        false
    }

    /// Admit the exact foreground assistant playback target once.
    fn admit_live_assistant_playback_target(
        &mut self,
        _channel_id: &meerkat_core::LiveChannelId,
        _interaction_id: meerkat_core::InteractionId,
        _response_id: &str,
        _item_id: &str,
        _content_index: u32,
    ) -> Result<meerkat_core::LiveAssistantPlaybackTarget, meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "live assistant playback target admission is not supported by this session agent"
                .to_string(),
        ))
    }

    fn admit_live_assistant_playback_target_with_context_observation(
        &mut self,
        channel_id: &meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
        observation_id: Option<meerkat_core::LiveContextObservationId>,
    ) -> Result<meerkat_core::LiveAssistantPlaybackTarget, meerkat_core::error::AgentError> {
        if observation_id.is_some() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "atomic assistant context observation is not supported by this session agent"
                    .into(),
            ));
        }
        self.admit_live_assistant_playback_target(
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
        )
    }

    /// Resolve the exact durable target for a terminal playback report.
    fn live_assistant_playback_target(
        &self,
        _channel_id: &meerkat_core::LiveChannelId,
        _item_id: &str,
        _content_index: u32,
    ) -> Option<meerkat_core::LiveAssistantPlaybackTarget> {
        None
    }

    fn live_assistant_playback_target_for_channel(
        &self,
        _channel_id: &meerkat_core::LiveChannelId,
    ) -> Option<meerkat_core::LiveAssistantPlaybackTarget> {
        None
    }

    /// Check before retiring another target. Receipts are keyed by provider item.
    fn has_live_assistant_playback_settlement(&self, _item_id: &str) -> bool {
        false
    }

    fn live_assistant_playback_settlement(
        &self,
        _channel_id: &meerkat_core::LiveChannelId,
        _interaction_id: meerkat_core::InteractionId,
        _response_id: &str,
        _item_id: &str,
        _content_index: u32,
    ) -> Option<meerkat_core::LiveAssistantPlaybackSettlement> {
        None
    }

    fn resolve_live_assistant_playback_target(
        &mut self,
        _channel_id: &meerkat_core::LiveChannelId,
        _interaction_id: meerkat_core::InteractionId,
        _response_id: &str,
        _item_id: &str,
        _content_index: u32,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::ConfigError(
            "live assistant playback target resolution is not supported by this session agent"
                .to_string(),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn observe_live_assistant_playback_terminal(
        &mut self,
        channel_id: &meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
        evidence: meerkat_core::LiveAssistantPlaybackEvidence,
        stop_reason: meerkat_core::StopReason,
        usage: meerkat_core::TurnUsage,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantPlaybackTerminalObserved {
                channel_id: channel_id.to_string(),
                interaction_id,
                response_id: response_id.to_string(),
                item_id: item_id.to_string(),
                content_index,
                evidence,
                stop_reason,
                usage,
            },
        )
        .map(|_| ())
    }

    /// Get request-only state for exact active-turn transient context.
    fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle;

    /// Replace live semantic session state from durable authority while preserving live mechanics.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    fn sync_session_from_durable_snapshot(
        &mut self,
        _session: meerkat_core::Session,
    ) -> Result<(), meerkat_core::error::AgentError> {
        Err(meerkat_core::error::AgentError::DurableSnapshotSyncUnsupported)
    }

    /// Get an event injector for pushing external events.
    ///
    /// Called once before the agent moves into its dedicated task. The returned
    /// injector is stored in the session handle for surfaces to access.
    fn event_injector(&self) -> Option<Arc<dyn meerkat_core::EventInjector>> {
        None
    }

    /// Internal runtime injector for interaction-scoped streaming.
    #[doc(hidden)]
    fn interaction_event_injector(
        &self,
    ) -> Option<Arc<dyn meerkat_core::event_injector::SubscribableInjector>> {
        None
    }

    /// Get the comms runtime used by this agent, if any.
    ///
    /// Called once before the agent moves into its dedicated task. The returned
    /// runtime is stored in the session handle for surfaces that need comms
    /// command execution and stream attachment.
    fn comms_runtime(&self) -> Option<Arc<dyn meerkat_core::agent::CommsRuntime>> {
        None
    }

    fn observed_comms_sender(&self) -> Option<Arc<meerkat_core::ObservedCommsSender>> {
        None
    }
}

#[cfg(test)]
fn validate_prompt_video_input_against_capability(
    prompt: &ContentInput,
    identity: &SessionLlmIdentity,
    supports_inline_video: bool,
) -> Result<(), SessionError> {
    let blocks = match prompt {
        ContentInput::Text(_) => return Ok(()),
        ContentInput::Blocks(blocks) => blocks,
    };

    meerkat_core::validate_inline_video_blocks(blocks)
        .map_err(|err| SessionError::Agent(AgentError::ConfigError(err)))?;

    if meerkat_core::has_video(blocks) && !supports_inline_video {
        return Err(SessionError::Agent(AgentError::ConfigError(format!(
            "inline video input is not supported by model '{}' on provider '{}'",
            identity.model,
            identity.provider.as_str()
        ))));
    }

    Ok(())
}

fn wake_interrupt_notify(notify: &tokio::sync::Notify) {
    notify.notify_waiters();
    notify.notify_one();
}

// ---------------------------------------------------------------------------
// EphemeralSessionService
// ---------------------------------------------------------------------------

/// The service's live session handles.
///
/// Access is closure-scoped and synchronous: no guard ever escapes to a
/// caller, so the map cannot be held across an `.await`. That matters because
/// a session task serves no commands while its turn runs. A caller holding the
/// map while it awaits a task reply (or any other I/O) would pin it for that
/// whole turn, and because the lock is fair, every later writer (a new
/// session's insert) and every later reader of any session would queue behind
/// it. Callers clone what they need (for example the command sender, see
/// [`EphemeralSessionService::session_command_tx`]) and talk to the session
/// task with the map released.
#[derive(Default)]
struct SessionTable {
    inner: RwLock<IndexMap<SessionId, SessionHandle>>,
}

impl SessionTable {
    /// Run `f` over the map under a shared lock. `f` is synchronous, so the
    /// lock is released before the caller can await anything.
    async fn read<T>(&self, f: impl FnOnce(&IndexMap<SessionId, SessionHandle>) -> T) -> T {
        let sessions = self.inner.read().await;
        f(&sessions)
    }

    /// Run `f` over the map under the exclusive lock. `f` is synchronous, so
    /// the lock is released before the caller can await anything.
    async fn write<T>(&self, f: impl FnOnce(&mut IndexMap<SessionId, SessionHandle>) -> T) -> T {
        let mut sessions = self.inner.write().await;
        f(&mut sessions)
    }

    /// Run `f` over one session's handle, if it is registered.
    async fn with_handle<T>(
        &self,
        id: &SessionId,
        f: impl FnOnce(&SessionHandle) -> T,
    ) -> Option<T> {
        self.read(|sessions| sessions.get(id).map(f)).await
    }

    /// Whether `id` has a live handle.
    async fn contains(&self, id: &SessionId) -> bool {
        self.read(|sessions| sessions.contains_key(id)).await
    }
}

/// One removed actor's completion: its exact task join, shared so that a
/// cancelled or retried waiter awaits the same task. The abort handle only
/// observes completion, to prune finished entries; it never aborts.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct RemovedActorExit {
    actor: LiveSessionActorWitness,
    finished: tokio::task::AbortHandle,
    exit: futures::future::Shared<futures::future::BoxFuture<'static, ()>>,
    /// The service's count of retained exits when this one was retained:
    /// its place in the order of retention.
    retained_seq: u64,
}

/// One read of the removed session actors a session service still retains,
/// taken in one hold of the retained exits' lock.
///
/// A session actor that was removed from the service's table may still be
/// running until its task ends. `pending` names the session of every such
/// actor whose task has not finished, in the order the actors were retained
/// (oldest first); a session appears once per such actor. `retained_total`
/// is how many removed actors this service has ever retained: it only grows,
/// so two reads with the same `retained_total` saw no removal between them.
///
/// Provisional: an observation-only read for a host's idle observation. Not a
/// stable contract; it may change or be removed in any release.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct RemovedActorExitsRead {
    /// How many removed actors this service has ever retained. Only grows.
    pub retained_total: u64,
    /// The session of every retained actor whose task has not finished,
    /// oldest retention first.
    pub pending: Vec<SessionId>,
}

impl RemovedActorExitsRead {
    /// How many removed actors of `session_id` have not finished.
    #[doc(hidden)]
    #[must_use]
    pub fn pending_for(&self, session_id: &SessionId) -> usize {
        self.pending
            .iter()
            .filter(|pending| *pending == session_id)
            .count()
    }
}

/// Published together when the live handle is removed. The restrictions
/// come from that handle's build, not from its summary or its transcript.
struct ArchivedSession {
    view: SessionView,
    /// A later registration supersedes this build. Its historical view stays
    /// readable, but a discard of the new actor must not revive old evidence.
    tool_restrictions: Option<Arc<InstalledToolRestrictions>>,
}

/// In-memory session service with no persistence.
///
/// Sessions are kept alive as tokio tasks. All state is lost on process exit.
pub struct EphemeralSessionService<B: SessionAgentBuilder> {
    sessions: SessionTable,
    /// The tasks of actors removed from `sessions` that may still be running.
    /// An actor task owns its session's hosting claim (#1813) until it
    /// completes, so teardown that must hand the session to another owner
    /// awaits these exact joins; an absent registry entry never proves exit.
    #[cfg(not(target_arch = "wasm32"))]
    removed_actor_exits: std::sync::Mutex<HashMap<SessionId, Vec<RemovedActorExit>>>,
    /// How many removed actors were ever retained in `removed_actor_exits`.
    /// Only grows; written and read inside that lock's hold.
    #[cfg(not(target_arch = "wasm32"))]
    removed_actor_exits_retained: std::sync::atomic::AtomicU64,
    archived_sessions: RwLock<IndexMap<SessionId, ArchivedSession>>,
    /// Stable outer boundary for overlapping turns and live identity/tool
    /// mutations of one logical session. Weak entries keep the same mutex
    /// across every current holder and waiter without retaining rejected or
    /// retired session IDs forever.
    turn_finalization_gates: Mutex<HashMap<SessionId, std::sync::Weak<Mutex<()>>>>,
    /// Event sequence space per session, shared by the session's successive
    /// actor incarnations. Kept for the service's lifetime (like
    /// `archived_sessions`, one small entry per session), so a session revived
    /// after archive keeps counting up instead of reusing sequences a
    /// subscriber already observed.
    session_event_lines: std::sync::Mutex<HashMap<SessionId, Arc<SessionEventLine>>>,
    /// Bounds of each actor incarnation's replay window.
    session_event_replay_limits: std::sync::RwLock<meerkat_core::comms::SessionEventReplayLimits>,
    /// Durable stream tail a new sequence space starts above (installed by
    /// the persistent service when it projects events durably).
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    session_event_tail_source: std::sync::RwLock<Option<Arc<dyn SessionEventTailSource>>>,
    builder: B,
    /// Single typed owner of session materialization status, staged-capacity
    /// custody, and the global active-capacity admission seam.
    ///
    /// The registry holds the canonical materialization status per session
    /// (`Staged`/`Promoting`/`Active`), CUSTODY of each staged session's
    /// reserved capacity permit, and the global concurrency gate behind one
    /// lock, so staged-ness is never re-derived from permit-existence in a
    /// handle-side slot. The staged→active promotion verdict
    /// (`begin_promotion`) is single-winner and owned here. The embedded
    /// semaphore remains a pure RESOURCE GATE: it bounds how many sessions
    /// hold live work at once and never decides whether a session is a
    /// valid/admitted authority — that decision is owned by runtime/machine
    /// admission.
    staged_registry: Arc<StagedSessionRegistry>,
    /// Notified when a new session handle is stored. Used by CLI --stdin
    /// to avoid polling for the session to appear.
    session_registered: tokio::sync::Notify,
    /// The runtime machine that hosts this service's session runtimes,
    /// created on first use and owned by this instance: it lives and dies
    /// with the service, so no other service can ever be handed it.
    #[cfg(feature = "runtime-machine")]
    runtime_adapter: std::sync::Mutex<Option<Arc<meerkat_runtime::MeerkatMachine>>>,
    #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
    fail_next_durable_sync: std::sync::atomic::AtomicBool,
    #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
    fail_next_discard: std::sync::atomic::AtomicBool,
    #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
    fatalized_actor_task_terminations: std::sync::atomic::AtomicUsize,
}

impl<B: SessionAgentBuilder + 'static> EphemeralSessionService<B> {
    /// The auth binding a build of this service that names `auth_binding`
    /// records in its session's metadata (see
    /// [`SessionAgentBuilder::recorded_auth_binding`]).
    pub async fn recorded_auth_binding(
        &self,
        auth_binding: &meerkat_core::AuthBindingRef,
    ) -> Result<Option<meerkat_core::AuthBindingRef>, SessionError> {
        self.builder.recorded_auth_binding(auth_binding).await
    }

    /// How operator-instruction entries lower for `identity`, as this
    /// service's builder serves it
    /// ([`SessionAgentBuilder::instruction_lowering_for_identity`]).
    /// The persistent service, its only caller, is built with the session
    /// store.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn instruction_lowering_for_identity(
        &self,
        identity: &SessionLlmIdentity,
    ) -> Option<meerkat_core::InstructionLowering> {
        self.builder
            .instruction_lowering_for_identity(identity)
            .await
    }

    /// Where this service's builds keep the durable comms identity of each
    /// session they build with session-scoped comms: its builder's answer
    /// ([`SessionAgentBuilder::session_comms_identity_root`]).
    pub fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        self.builder.session_comms_identity_root()
    }

    /// Finalize the durable compaction stages of `projections` for a session
    /// no live actor of this service hosts, through this service's builder
    /// ([`SessionAgentBuilder::finalize_absent_session_compaction_stages`]).
    /// The persistent service's cold settle is its only caller.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn finalize_absent_session_compaction_stages(
        &self,
        session_id: &SessionId,
        projections: &[meerkat_core::memory::CompactionProjectionId],
    ) -> Result<Vec<Vec<meerkat_core::memory::MemoryRecord>>, SessionError> {
        self.builder
            .finalize_absent_session_compaction_stages(session_id, projections)
            .await
    }

    /// End the background work the archived session `session` left running,
    /// through this service's builder
    /// ([`SessionAgentBuilder::end_archived_session_background_work`]).
    /// The persistent service's archive is its only caller.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn end_archived_session_background_work(
        &self,
        session: &meerkat_core::Session,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<(), SessionError> {
        self.builder
            .end_archived_session_background_work(session, deadline)
            .await
    }

    /// The background work of the archived session `session` that has not
    /// ended, through this service's builder
    /// ([`SessionAgentBuilder::archived_session_background_work_not_ended`]).
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn archived_session_background_work_not_ended(
        &self,
        session: &meerkat_core::Session,
    ) -> Result<Option<Vec<String>>, SessionError> {
        self.builder
            .archived_session_background_work_not_ended(session)
            .await
    }

    /// The host's MCP attempt guards this service's builder carries, if any.
    pub fn mcp_attempt_guards(&self) -> Option<&B::Guards>
    where
        B: McpAttemptGuardSource,
    {
        self.builder.mcp_attempt_guards()
    }

    /// Deliver a hard interrupt to one exact live run.
    ///
    /// The turn-admission slot serializes this comparison with turn
    /// completion and successor admission. A stale request therefore resolves
    /// as `false` and can never set the ambient successor's interrupt bit.
    pub async fn interrupt_run_if_current(
        &self,
        id: &SessionId,
        expected_run_id: &RunId,
    ) -> Result<bool, SessionError> {
        self.sessions
            .read(|sessions| -> Result<bool, SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                let woke = {
                    let mut slot = lock_turn_admission(&handle.turn_admission);
                    let active_run_id = handle
                        .turn_state_handle
                        .as_deref()
                        .and_then(|turn_state| turn_state.snapshot().active_run_id);
                    if active_run_id.as_ref() != Some(expected_run_id) {
                        return Ok(false);
                    }
                    slot.request_interrupt()
                        .map_err(|_| SessionError::NotRunning { id: id.clone() })?
                };
                if woke {
                    wake_interrupt_notify(&handle.interrupt_notify);
                }
                Ok(true)
            })
            .await
    }

    /// Suspend one exact live run for a graceful requeue stop.
    ///
    /// The turn is dropped at its next await point exactly as a hard
    /// interrupt drops it, but the run then ends suspended: no terminal and
    /// no closing write, so its last committed round stays the point the next
    /// start resumes from, and the turn answers `AgentError::RunSuspended`.
    /// The same exact-run comparison as [`Self::interrupt_run_if_current`]
    /// applies: a stale request resolves as `false`.
    pub async fn suspend_run_if_current(
        &self,
        id: &SessionId,
        expected_run_id: &RunId,
    ) -> Result<bool, SessionError> {
        self.sessions
            .read(|sessions| -> Result<bool, SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                let woke = {
                    let mut slot = lock_turn_admission(&handle.turn_admission);
                    let active_run_id = handle
                        .turn_state_handle
                        .as_deref()
                        .and_then(|turn_state| turn_state.snapshot().active_run_id);
                    if active_run_id.as_ref() != Some(expected_run_id) {
                        return Ok(false);
                    }
                    slot.request_suspend()
                        .map_err(|_| SessionError::NotRunning { id: id.clone() })?
                };
                if woke {
                    wake_interrupt_notify(&handle.interrupt_notify);
                }
                Ok(true)
            })
            .await
    }

    /// A handle that suspends the live run of session `id` as
    /// [`Self::suspend_run_if_current`] does, without this service: the
    /// session's store checkpointer holds it, so a run whose writer's fence
    /// stayed closed through its whole dispatch wait with no other writer
    /// found (a store fence gap) is dropped at that wait and ends suspended.
    /// `None` while no actor of the session is live.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn run_suspension_handle(
        &self,
        id: &SessionId,
    ) -> Option<RunSuspensionHandle> {
        self.sessions
            .with_handle(id, |handle| RunSuspensionHandle {
                turn_admission: Arc::clone(&handle.turn_admission),
                turn_state_handle: handle.turn_state_handle.clone(),
                interrupt_notify: Arc::clone(&handle.interrupt_notify),
            })
            .await
    }

    /// Deliver cooperative cancellation to one exact live run.
    ///
    /// Machine-owned boundary handles must use this run-scoped seam. The
    /// command itself retains the witness, so a turn transition between this
    /// validation and agent observation cannot redirect the request to a
    /// successor run.
    pub async fn cancel_after_boundary_for_run(
        &self,
        id: &SessionId,
        expected_run_id: &RunId,
    ) -> Result<(), SessionError> {
        self.sessions
            .read(|sessions| -> Result<(), SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;

                let Some(cancel_after_boundary_handle) =
                    handle.cancel_after_boundary_handle.as_ref()
                else {
                    return Err(SessionError::Unsupported(
                        "cancel_after_boundary".to_string(),
                    ));
                };
                let Some(turn_state_handle) = handle.turn_state_handle.as_deref() else {
                    return Err(SessionError::Unsupported(
                        "cancel_after_boundary_exact_run_authority".to_string(),
                    ));
                };
                let current_run_id = turn_state_handle.snapshot().active_run_id;
                if current_run_id.as_ref() != Some(expected_run_id) {
                    return Err(SessionError::NotRunning { id: id.clone() });
                }

                {
                    let mut slot = lock_turn_admission(&handle.turn_admission);
                    slot.authorize_cancel_after_boundary()
                        .map_err(|_| SessionError::NotRunning { id: id.clone() })?;
                    // The agent task owns the receiver. If the exact run already ended,
                    // send failure is benign; a delivered stale command is rejected by
                    // the run-id check in Agent::observe_cancel_after_boundary_request.
                    let _ = cancel_after_boundary_handle
                        .send(CancelAfterBoundaryCommand::for_run(expected_run_id.clone()));
                }
                wake_interrupt_notify(&handle.interrupt_notify);
                Ok(())
            })
            .await
    }

    fn build_runtime_receipt(
        run_id: RunId,
        boundary: RunApplyBoundary,
        contributing_input_ids: Vec<InputId>,
        session: &meerkat_core::Session,
    ) -> Result<RunBoundaryReceiptDraft, SessionError> {
        // Served from the session's retained SHA-256 midstate, so an ordinary
        // append costs O(delta). Re-serializing every message and hashing the
        // result cost a full pass over the document on every turn, which is
        // what made a one-word reply on a large transcript scale with the
        // transcript instead of with the reply.
        //
        // This digest is minted and checked inside one commit — the boundary
        // validator only ever sees a receipt produced moments earlier against
        // the snapshot it was produced from — so the format is an internal
        // agreement, not a persisted wire contract.
        let digest = session.transcript_content_digest().map_err(|err| {
            SessionError::Agent(AgentError::InternalError(format!(
                "failed to digest session transcript for runtime receipt: {err}"
            )))
        })?;

        // Dogma K10: the boundary sequence is machine-owned; the session
        // service returns an UNSEQUENCED draft and the runtime driver mints
        // the final receipt from the generated per-run boundary counter.
        Ok(RunBoundaryReceiptDraft {
            run_id,
            boundary,
            contributing_input_ids,
            conversation_digest: Some(digest),
            message_count: session.messages().len(),
        })
    }

    fn callback_pending_terminal(error: &SessionError) -> Option<CoreApplyTerminal> {
        match error {
            SessionError::Agent(AgentError::CallbackPending {
                tool_use_id,
                tool_name,
                args,
                dedupe_key,
            }) => Some(CoreApplyTerminal::CallbackPending {
                tool_use_id: tool_use_id.clone(),
                tool_name: tool_name.clone(),
                args: args.clone(),
                dedupe_key: dedupe_key.as_deref().cloned(),
            }),
            SessionError::Agent(AgentError::CallbackBatchPending { pending_tool_calls }) => {
                Some(CoreApplyTerminal::CallbackBatchPending {
                    pending_tool_calls: pending_tool_calls.clone(),
                })
            }
            _ => None,
        }
    }

    async fn build_runtime_output(
        &self,
        id: &SessionId,
        run_id: RunId,
        boundary: RunApplyBoundary,
        contributing_input_ids: Vec<InputId>,
        terminal: Option<CoreApplyTerminal>,
    ) -> Result<CoreApplyOutput, SessionError> {
        let session = self.export_session(id).await?;
        let receipt =
            Self::build_runtime_receipt(run_id, boundary, contributing_input_ids, &session)?;

        // Hand the boundary the session we already have, so nothing
        // downstream deserializes these bytes back into it. `with_session`
        // performs the single serialization and seals the typed session to
        // the exact bytes it produced.
        CoreApplyOutput::new(receipt, terminal)
            .with_session(std::sync::Arc::new(session))
            .map_err(|err| {
                SessionError::Agent(AgentError::InternalError(format!(
                    "failed to serialize session snapshot for runtime commit: {err}"
                )))
            })
    }

    async fn require_inline_video_support(
        &self,
        identity: &SessionLlmIdentity,
    ) -> Result<(), meerkat_core::UnsupportedModelCapabilityEvidence> {
        match self.builder.model_supports_inline_video(identity).await {
            Some(true) => Ok(()),
            Some(false) => Err(
                meerkat_core::UnsupportedModelCapabilityEvidence::inline_video(
                    identity.provider,
                    identity.model.clone(),
                    meerkat_core::UnsupportedModelCapabilityReason::CapabilityDisabled,
                ),
            ),
            None => Err(
                meerkat_core::UnsupportedModelCapabilityEvidence::inline_video(
                    identity.provider,
                    identity.model.clone(),
                    meerkat_core::UnsupportedModelCapabilityReason::ProviderModelProfileMissing,
                ),
            ),
        }
    }

    fn missing_durable_llm_identity_error(context: &str) -> SessionError {
        SessionError::Agent(AgentError::ConfigError(format!(
            "{context} requires durable LLM identity from the session agent"
        )))
    }

    async fn validate_prompt_video_input(
        &self,
        prompt: &ContentInput,
        identity: &SessionLlmIdentity,
    ) -> Result<(), SessionError> {
        let blocks = match prompt {
            ContentInput::Text(_) => return Ok(()),
            ContentInput::Blocks(blocks) => blocks,
        };

        meerkat_core::validate_inline_video_blocks(blocks)
            .map_err(|err| SessionError::Agent(AgentError::ConfigError(err)))?;

        if meerkat_core::has_video(blocks)
            && let Err(evidence) = self.require_inline_video_support(identity).await
        {
            return Err(SessionError::Agent(AgentError::ConfigError(
                evidence.to_string(),
            )));
        }

        Ok(())
    }

    fn validate_tool_result_video(results: &[ToolResult]) -> Result<(), SessionError> {
        if results.iter().any(ToolResult::has_video) {
            return Err(SessionError::Agent(AgentError::ConfigError(
                "video blocks are not supported in tool results".to_string(),
            )));
        }
        Ok(())
    }

    /// The session's event sequence space, shared with every actor
    /// incarnation of the session in this service. A new space starts above
    /// the session's durable stream tail when one is known.
    async fn session_event_line(&self, id: &SessionId) -> Arc<SessionEventLine> {
        if let Some(line) = self
            .session_event_lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
        {
            return Arc::clone(line);
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        let durable_tail = {
            let source = self
                .session_event_tail_source
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            match source {
                Some(source) => source.durable_stream_tail(id).await,
                None => None,
            }
        };
        let line = Arc::clone(
            self.session_event_lines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(id.clone())
                .or_insert_with(|| Arc::new(SessionEventLine::new())),
        );
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        if let Some(tail) = durable_tail {
            line.advance_to(tail);
        }
        line
    }

    /// The session's event line for a stored-only publication, reconciled
    /// with `durable_tail`, the session's durable stream tail the caller read
    /// after it proved no actor of the session is hosted here.
    ///
    /// A line outlives the actors that used it, and a line that already
    /// exists is returned without consulting the durable log, so it may be
    /// behind rows appended outside it, or hold numbers an earlier actor
    /// allocated and never published. Advancing it to the durable tail first,
    /// then reserving the publication's sequences from it, keeps a stored-only
    /// row above both, and keeps every later actor of the session in this
    /// service allocating above the stored-only rows.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn stored_only_event_line(
        &self,
        id: &SessionId,
        durable_tail: Option<u64>,
    ) -> StoredOnlyEventLine {
        let line = self.session_event_line(id).await;
        if let Some(tail) = durable_tail {
            line.advance_to(tail);
        }
        StoredOnlyEventLine { line }
    }

    /// Start new sequence spaces above the session's durable stream tail.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) fn install_session_event_tail_source(
        &self,
        source: Arc<dyn SessionEventTailSource>,
    ) {
        *self
            .session_event_tail_source
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(source);
    }

    /// Bound the replay window each subsequently created actor incarnation
    /// keeps ([`meerkat_core::comms::SessionEventReplayLimits`]; default 1024
    /// envelopes and 4 MiB per live actor).
    pub fn set_session_event_replay_limits(
        &self,
        limits: meerkat_core::comms::SessionEventReplayLimits,
    ) {
        *self
            .session_event_replay_limits
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = limits;
    }

    fn session_event_replay_limits(&self) -> meerkat_core::comms::SessionEventReplayLimits {
        *self
            .session_event_replay_limits
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Create a new ephemeral session service.
    pub fn new(builder: B, max_sessions: usize) -> Self {
        Self {
            sessions: SessionTable::default(),
            #[cfg(not(target_arch = "wasm32"))]
            removed_actor_exits: std::sync::Mutex::new(HashMap::new()),
            #[cfg(not(target_arch = "wasm32"))]
            removed_actor_exits_retained: std::sync::atomic::AtomicU64::new(0),
            archived_sessions: RwLock::new(IndexMap::new()),
            turn_finalization_gates: Mutex::new(HashMap::new()),
            session_event_lines: std::sync::Mutex::new(HashMap::new()),
            session_event_replay_limits: std::sync::RwLock::new(
                meerkat_core::comms::SessionEventReplayLimits::default(),
            ),
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            session_event_tail_source: std::sync::RwLock::new(None),
            builder,
            staged_registry: Arc::new(StagedSessionRegistry::bounded(max_sessions)),
            session_registered: tokio::sync::Notify::new(),
            #[cfg(feature = "runtime-machine")]
            runtime_adapter: std::sync::Mutex::new(None),
            #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
            fail_next_durable_sync: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
            fail_next_discard: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
            fatalized_actor_task_terminations: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// The runtime machine hosting this service's session runtimes, created
    /// on first use and owned by this instance.
    #[cfg(feature = "runtime-machine")]
    pub fn canonical_runtime_adapter(
        &self,
    ) -> Result<Arc<meerkat_runtime::MeerkatMachine>, meerkat_runtime::RuntimeDriverError> {
        self.acquire_canonical_runtime_adapter(None)
    }

    /// Acquire this service's one runtime owner, adopting an explicit owner
    /// only before initialization. Cloned handles to that owner remain valid.
    #[cfg(feature = "runtime-machine")]
    pub fn acquire_canonical_runtime_adapter(
        &self,
        explicit: Option<Arc<meerkat_runtime::MeerkatMachine>>,
    ) -> Result<Arc<meerkat_runtime::MeerkatMachine>, meerkat_runtime::RuntimeDriverError> {
        use meerkat_runtime::traits::ControllerReadinessFailure;
        if explicit
            .as_ref()
            .is_some_and(|adapter| adapter.has_runtime_persistence())
        {
            return Err(
                meerkat_runtime::RuntimeDriverError::ControllerReadinessUnavailable {
                    reason: ControllerReadinessFailure::UnsupportedScope,
                },
            );
        }
        let mut owner = self
            .runtime_adapter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = owner.as_ref() {
            if explicit
                .as_ref()
                .is_some_and(|adapter| !existing.shares_runtime_execution_owner_with(adapter))
            {
                return Err(
                    meerkat_runtime::RuntimeDriverError::ControllerReadinessUnavailable {
                        reason: ControllerReadinessFailure::AuthorityChanged,
                    },
                );
            }
            return Ok(Arc::clone(existing));
        }
        let adapter =
            explicit.unwrap_or_else(|| Arc::new(meerkat_runtime::MeerkatMachine::ephemeral()));
        *owner = Some(Arc::clone(&adapter));
        Ok(adapter)
    }

    #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) fn fail_next_durable_sync(&self) {
        self.fail_next_durable_sync
            .store(true, std::sync::atomic::Ordering::Release);
    }

    #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) fn fail_next_discard(&self) {
        self.fail_next_discard
            .store(true, std::sync::atomic::Ordering::Release);
    }

    #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) fn fatalized_actor_task_terminations(&self) -> usize {
        self.fatalized_actor_task_terminations
            .load(std::sync::atomic::Ordering::Acquire)
    }

    async fn turn_finalization_gate_for_session(&self, id: &SessionId) -> Arc<Mutex<()>> {
        let mut gates = self.turn_finalization_gates.lock().await;
        gates.retain(|_, gate| gate.strong_count() != 0);
        if let Some(gate) = gates.get(id).and_then(std::sync::Weak::upgrade) {
            return gate;
        }

        let gate = Arc::new(Mutex::new(()));
        gates.insert(id.clone(), Arc::downgrade(&gate));
        gate
    }

    /// Acquire the exact per-session outer boundary shared by direct turns,
    /// runtime turns, and the multi-command LLM reconfigure transaction.
    pub async fn acquire_runtime_turn_finalization_guard(
        &self,
        id: &SessionId,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        self.turn_finalization_gate_for_session(id)
            .await
            .lock_owned()
            .await
    }

    /// Acquire a global active-capacity permit through the single typed
    /// admission seam.
    ///
    /// This is a resource gate (concurrency limit), not lifecycle authority:
    /// success means there is spare capacity, failure means the global active
    /// ceiling is reached. It never decides whether a session is a valid
    /// admitted authority — that decision is owned by runtime/machine
    /// admission. The permit is reserved inside the
    /// [`StagedSessionRegistry`] lock so capacity accounting can never
    /// interleave with a concurrent status transition.
    fn try_acquire_active_permit(&self) -> Result<Option<OwnedSemaphorePermit>, SessionError> {
        self.staged_registry.reserve_capacity()
    }

    fn acquire_runtime_context_admission_for_handle(
        &self,
        id: &SessionId,
        handle: &SessionHandle,
    ) -> Result<RuntimeContextAdmissionGuard, SessionError> {
        // The staged branch is gated by the registry-owned single-winner
        // promotion verdict, never by permit presence: `begin_promotion`
        // flips `Staged -> Promoting` and hands over custody of the staged
        // capacity permit. A loser (already promoting/active) falls through
        // to the non-staged admission paths.
        if let Some(promotion) = self.staged_registry.begin_promotion(id) {
            let pending_first_turn = {
                let state = lock_deferred_turn_state(&handle.deferred_turn_state);
                matches!(state.first_turn_phase(), DeferredFirstTurnPhase::Pending)
            };
            let ticket = if pending_first_turn {
                // The deferred first turn is still pending: keep the
                // promotion in flight so a pre-run failure settles back to
                // `Staged` (reservation restored) while a genuine run-begin
                // commits it to `Active`.
                Some(PromotionTicket::new(
                    Arc::clone(&self.staged_registry),
                    id.clone(),
                ))
            } else {
                // No deferred first turn left to protect: commit immediately
                // so a pre-run failure releases capacity instead of
                // re-staging it for a reservation that no longer exists.
                self.staged_registry.complete_promotion(id);
                None
            };
            return Ok(acquire_active_capacity_lease(
                Arc::clone(&handle.active_capacity_lease),
                promotion.permit,
                ticket,
            ));
        }
        if let Some(admission) =
            try_join_active_capacity_lease(Arc::clone(&handle.active_capacity_lease))
        {
            return Ok(admission);
        }
        match self.staged_registry.reserve(id) {
            Ok(outcome) => Ok(acquire_active_capacity_lease(
                Arc::clone(&handle.active_capacity_lease),
                outcome.permit,
                None,
            )),
            Err(err) => {
                if let Some(admission) =
                    try_join_active_capacity_lease(Arc::clone(&handle.active_capacity_lease))
                {
                    Ok(admission)
                } else {
                    Err(err)
                }
            }
        }
    }

    pub fn ensure_active_capacity_available(&self) -> Result<(), SessionError> {
        self.staged_registry.ensure_capacity_available()
    }

    /// Current typed materialization status for a session as owned by the
    /// admission registry. Exposed for tests that assert the singular status
    /// fact is recorded/cleared with the session lifecycle.
    #[cfg(test)]
    fn materialization_status(&self, id: &SessionId) -> Option<MaterializationStatus> {
        self.staged_registry.status(id)
    }

    fn archived_view_from_handle(id: &SessionId, handle: &SessionHandle) -> SessionView {
        let cache = handle.summary_rx.borrow();
        let llm_identity = handle.llm_identity_rx.borrow().clone();
        SessionView {
            state: SessionInfo {
                session_id: id.clone(),
                created_at: handle.created_at,
                updated_at: cache.updated_at,
                message_count: cache.message_count,
                is_active: false,
                model: llm_identity.model,
                provider: llm_identity.provider,
                last_assistant_text: cache.last_assistant_text.clone(),
                labels: handle.labels.clone(),
            },
            billing: SessionUsage {
                total_tokens: cache.total_tokens,
                usage: cache.usage.clone(),
            },
        }
    }

    /// Mechanical registry witness for the live session actor.
    ///
    /// Unlike `SessionService::has_live_session`, this deliberately performs
    /// no actor RPC or durable-authority arbitration, so an in-flight turn
    /// cannot stall host-health observation.
    pub async fn live_session_actor_registered(&self, id: &SessionId) -> bool {
        self.sessions
            .with_handle(id, |handle| !handle.command_tx.is_closed())
            .await
            .unwrap_or(false)
    }

    /// Subscribe to the live session actor's turn activity, or `None` when no
    /// live actor is registered for `id` (no turn can be active).
    ///
    /// The watch carries the same generated turn-admission projection that
    /// [`SessionService::read`] reports as `is_active`, so a caller can await
    /// the exact moment the actor's turn ends instead of re-reading. Taking
    /// the watch pins this actor: a later same-id replacement is not observed.
    pub async fn session_activity_watch(&self, id: &SessionId) -> Option<SessionActivityWatch> {
        self.sessions
            .with_handle(id, |handle| SessionActivityWatch {
                state_rx: handle.state_rx.clone(),
            })
            .await
    }

    /// Observe whether the actor-owned Session document is export-visible.
    ///
    /// The live registry is the sole owner of ephemeral export visibility:
    /// creation installs an entry and archive/removal removes it. Archived
    /// summary views are deliberately excluded, matching `export_session`.
    /// This observation holds the same registry lock as export but does not
    /// queue an actor command behind an in-flight turn. A retained entry whose
    /// actor exited remains a fault, rather than fabricated absence. The
    /// result is not a lease on this actor or authority over its metadata.
    pub async fn export_session_visible(&self, id: &SessionId) -> Result<bool, SessionError> {
        self.sessions
            .read(|sessions| -> Result<bool, SessionError> {
                let Some(handle) = sessions.get(id) else {
                    return Ok(false);
                };
                if handle.command_tx.is_closed() {
                    return Err(SessionError::Agent(AgentError::InternalError(
                        "Session task has exited".to_string(),
                    )));
                }
                Ok(true)
            })
            .await
    }

    /// Abort the registered actor task for `id` while leaving its registry
    /// entry in place, then wait until the actor's command receiver is gone.
    ///
    /// Models an actor whose task exited without the registry observing it,
    /// so callers can prove that registry-only reads do not mistake the
    /// stale entry for a live actor. Returns `false` when no entry exists.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) async fn abort_live_session_actor_task_for_test(&self, id: &SessionId) -> bool {
        let Some(command_tx) = self
            .sessions
            .with_handle(id, |handle| {
                handle.task_handle.abort();
                handle.command_tx.clone()
            })
            .await
        else {
            return false;
        };
        command_tx.closed().await;
        true
    }

    /// Capture the exact currently registered live actor incarnation.
    ///
    /// This is a registry observation only.  Persistent/runtime-backed
    /// callers that need the observation to remain stable must use the
    /// persistent service's turn-boundary lease rather than retaining this
    /// clone by itself.
    pub async fn live_session_actor_witness(
        &self,
        id: &SessionId,
    ) -> Option<LiveSessionActorWitness> {
        self.sessions
            .with_handle(id, |handle| {
                (!handle.command_tx.is_closed()).then(|| handle.actor_witness.clone())
            })
            .await
            .flatten()
    }

    /// An allocation belonging to the exact live standalone actor, not just a
    /// registered sender. On native hosts shutdown can precede receiver drop.
    pub async fn standalone_mint_actor_witness(
        &self,
        id: &SessionId,
    ) -> Option<LiveSessionActorWitness> {
        self.sessions
            .with_handle(id, |handle| {
                if handle.command_tx.is_closed()
                    || !handle.actor_witness.is_current_standalone_mint()
                {
                    return None;
                }
                #[cfg(not(target_arch = "wasm32"))]
                if handle.actor_runtime.handle.is_none() || handle.actor_runtime.has_stopped() {
                    return None;
                }
                Some(handle.actor_witness.clone())
            })
            .await
            .flatten()
    }

    /// Whether `id`'s session task ended because the runtime it ran on
    /// stopped: the actor this service still holds for the session (not
    /// retired or replaced) runs on a runtime that has begun to shut down.
    /// That runtime is the one that created the session, an embedding
    /// host's for a member's or a hosted session's actor. A task that
    /// panicked, or that this service retired, ended some other way.
    ///
    /// The runtime's stop alone decides it: a runtime that has begun to shut
    /// down drops every task it holds, the session's included, so the task
    /// has ended or is ending. Whether its command channel has closed yet is
    /// not asked. The stopping runtime drops the task's future in pieces,
    /// and a turn's result sender goes before the task's command receiver,
    /// so the runtime loop serving the session, which outlives the host's
    /// runtime, can see the turn's result channel closed while the command
    /// channel is still open. A check that also required the closed command
    /// channel would answer `false` there, and the loop would take the failed
    /// turn's own path (a discarded provisional tail and replayed inputs, or
    /// an executor stop for a resumed run) after the host's runtime stopped.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn session_task_ended_with_its_runtime(&self, id: &SessionId) -> bool {
        self.sessions
            .with_handle(id, |handle| {
                handle.actor_witness.is_live() && handle.actor_runtime.has_stopped()
            })
            .await
            .unwrap_or(false)
    }

    /// The run a live actor of `id` is running right now: the run id its
    /// turn handle has published. `None` when no live actor of the session
    /// is held here, when it is between runs, and when a newly admitted
    /// turn has not published its run yet.
    ///
    /// Read from the registry's handle only: no command is sent to the
    /// session's task, so the read never waits behind a running model call.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn live_active_run_id(&self, id: &SessionId) -> Option<meerkat_core::RunId> {
        self.sessions
            .with_handle(id, |handle| {
                if handle.command_tx.is_closed() || !handle.actor_witness.is_live() {
                    return None;
                }
                handle
                    .turn_state_handle
                    .as_ref()
                    .and_then(|turn| turn.snapshot().active_run_id)
            })
            .await
            .flatten()
    }

    /// Read the native Agent's complete display projection only while its
    /// exact actor and run remain current. Registry custody and the published
    /// turn handle provide the fence; no command waits behind the running LLM.
    pub(crate) async fn observe_live_tool_applications(
        &self,
        id: &SessionId,
    ) -> Result<
        Option<(
            LiveSessionActorWitness,
            meerkat_core::RunId,
            Vec<meerkat_core::ToolApplicationObservation>,
        )>,
        SessionError,
    > {
        self.sessions
            .with_handle(id, |handle| {
                if handle.command_tx.is_closed()
                    || !handle.actor_witness.is_live()
                    || handle.archive_snapshot_gate.closed.load(Ordering::Acquire)
                {
                    return Err(SessionError::NotFound { id: id.clone() });
                }
                let admission = lock_turn_admission(&handle.turn_admission);
                if admission.phase() == TurnAdmissionPhase::ShuttingDown {
                    return Err(SessionError::NotFound { id: id.clone() });
                }
                let active_run = handle
                    .turn_state_handle
                    .as_ref()
                    .and_then(|turn| turn.snapshot().active_run_id);
                let Some(active_run) = active_run else {
                    return if admission.projection().is_active {
                        Err(SessionError::Unsupported(
                            "tool application run is not published yet".into(),
                        ))
                    } else {
                        Ok(None)
                    };
                };
                let Some(turn) = handle.turn_state_handle.as_ref() else {
                    return Err(SessionError::Unsupported(
                        "tool application turn handle is unavailable".into(),
                    ));
                };
                let Some(reader) = handle.tool_application_observation_reader.as_ref() else {
                    return Err(SessionError::Unsupported(
                        "live tool application observations are unavailable".into(),
                    ));
                };
                let Some((run_id, observations)) = reader.snapshot() else {
                    return Err(SessionError::Unsupported(
                        "live tool application observations are not published yet".into(),
                    ));
                };
                if run_id != active_run || turn.snapshot().active_run_id.as_ref() != Some(&run_id) {
                    return Err(SessionError::Unsupported(
                        "tool application observation run changed".into(),
                    ));
                }
                Ok(Some((handle.actor_witness.clone(), run_id, observations)))
            })
            .await
            .unwrap_or(Err(SessionError::NotFound { id: id.clone() }))
    }

    /// Revalidate the same actor/run after a caller's asynchronous native
    /// lifecycle read. Observations never outlive their original live owner.
    #[cfg(feature = "session-store")]
    pub(crate) async fn live_tool_application_run_is_current(
        &self,
        id: &SessionId,
        actor: &LiveSessionActorWitness,
        run_id: &meerkat_core::RunId,
    ) -> bool {
        self.sessions
            .with_handle(id, |handle| {
                let admission = lock_turn_admission(&handle.turn_admission);
                actor.is_handle(handle)
                    && admission.phase() != TurnAdmissionPhase::ShuttingDown
                    && !handle.archive_snapshot_gate.closed.load(Ordering::Acquire)
                    && actor.is_live()
                    && !handle.command_tx.is_closed()
                    && handle
                        .turn_state_handle
                        .as_ref()
                        .is_some_and(|turn| turn.snapshot().active_run_id.as_ref() == Some(run_id))
            })
            .await
            .unwrap_or(false)
    }

    /// Validate the exact current member bridge policy and isolated-client
    /// capability without consuming operation authority or performing I/O.
    pub async fn validate_live_bridge_member_eligibility(
        &self,
        id: &SessionId,
    ) -> Result<(), SessionError> {
        let command_tx = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                sessions
                    .get(id)
                    .filter(|handle| !handle.command_tx.is_closed())
                    .map(|handle| handle.command_tx.clone())
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ValidateLiveBridgeMemberEligibility { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task exited before live bridge eligibility preflight".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped live bridge eligibility preflight".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Transfer one noncommitting bridge operation to the exact live session
    /// actor. A successful return is the acceptance boundary; all later
    /// outcomes arrive through the terminal receiver and are not retryable as
    /// a fresh invocation.
    pub async fn start_live_bridge_operation(
        &self,
        id: &SessionId,
        request: LiveBridgeSessionOperationRequest,
        cancellation: tokio::sync::watch::Receiver<bool>,
    ) -> Result<LiveBridgeSessionOperationTerminalReceiver, SessionError> {
        let command_tx = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                sessions
                    .get(id)
                    .filter(|handle| !handle.command_tx.is_closed())
                    .map(|handle| handle.command_tx.clone())
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })
            })
            .await?;
        let (accepted_tx, accepted_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::StartLiveBridgeOperation {
                request,
                cancellation,
                accepted_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task exited before live bridge custody transfer".to_string(),
                ))
            })?;
        accepted_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped live bridge acceptance".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Reserve runtime capacity for one exact actor incarnation.
    ///
    /// Unlike the persisted-session compatibility path, this never falls
    /// back to a capacity-only permit.  A removed, exited, or replaced actor
    /// is a typed `NotFound`, so the caller cannot carry resource capacity as
    /// if it were actor authority.
    pub async fn acquire_runtime_context_admission_for_actor(
        &self,
        witness: &LiveSessionActorWitness,
    ) -> Result<RuntimeContextAdmissionGuard, SessionError> {
        self.sessions
            .read(
                |sessions| -> Result<RuntimeContextAdmissionGuard, SessionError> {
                    let handle = sessions
                        .get(witness.session_id())
                        .filter(|handle| {
                            witness.is_handle(handle) && !handle.command_tx.is_closed()
                        })
                        .ok_or_else(|| SessionError::NotFound {
                            id: witness.session_id().clone(),
                        })?;
                    self.acquire_runtime_context_admission_for_handle(witness.session_id(), handle)
                },
            )
            .await
    }

    async fn installed_tool_restrictions(
        &self,
        id: &SessionId,
    ) -> Result<Arc<InstalledToolRestrictions>, SessionError> {
        let installed = |handle: &SessionHandle| Arc::clone(&handle.tool_restrictions);
        if let Some(recorded) = self.sessions.with_handle(id, installed).await {
            return Ok(recorded);
        }
        // Archive holds this write lock from before live removal through
        // publication. Registration retires the archived build under it too.
        let archived = self.archived_sessions.read().await;
        if let Some(recorded) = archived
            .get(id)
            .and_then(|entry| entry.tool_restrictions.as_ref())
        {
            return Ok(Arc::clone(recorded));
        }
        // A registration may have landed after the fast-path miss. Keep the
        // archive lock across this recheck so it cannot move back to archive.
        self.sessions
            .with_handle(id, installed)
            .await
            .ok_or_else(|| SessionError::NotFound { id: id.clone() })
    }

    /// The spawner restrictions this service handed to the session's build
    /// (live or archived). Never waits on the session's running turn.
    pub async fn predecessor_tool_restrictions(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::PredecessorToolRestrictions, SessionError> {
        self.installed_tool_restrictions(id)
            .await?
            .predecessor()
            .map_err(|reason| {
                SessionError::Unsupported(format!(
                    "inherited tool restriction evidence for session {id}: {reason}"
                ))
            })
    }

    /// The visibility this session's own build recorded, including when it
    /// could not state a predecessor launch policy. Never exports the actor.
    pub async fn inherited_visibility_for_rebuild(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::InheritedVisibilityEvidence, SessionError> {
        self.installed_tool_restrictions(id)
            .await?
            .visibility()
            .map_err(|reason| {
                SessionError::Unsupported(format!(
                    "inherited visibility for session {id}: {reason}"
                ))
            })
    }

    /// Export the full session (messages and metadata) for persistence.
    pub async fn export_session(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::Session, SessionError> {
        let (command_tx, deferred_turn_state) = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                Ok((
                    handle.command_tx.clone(),
                    Arc::clone(&handle.deferred_turn_state),
                ))
            })
            .await?;

        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ExportSession { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;

        let mut session = reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)?;

        let state = live_deferred_turn_state_for_durable_write(&deferred_turn_state);
        session.set_deferred_turn_state(state).map_err(|err| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                "failed to serialize deferred-turn state: {err}"
            )))
        })?;

        Ok(session)
    }

    /// Observe the live actor's transcript authority as the session task last
    /// published it, without sending the task a command. A task in the middle
    /// of a turn answers nothing until the turn ends; this reads the authority
    /// it published before the turn instead. Observation-only readers (session
    /// views, presence checks) use it; callers that need an observation
    /// ordered after their own commands use
    /// [`Self::observe_session_transcript_authority`].
    pub async fn observe_published_session_transcript_authority(
        &self,
        id: &SessionId,
    ) -> Result<LiveSessionTranscriptAuthoritySnapshot, SessionError> {
        let (actor_witness, task_exited, published) = self
            .sessions
            .with_handle(id, |handle| {
                (
                    handle.actor_witness.clone(),
                    handle.command_tx.is_closed(),
                    handle.transcript_authority_rx.borrow().clone(),
                )
            })
            .await
            .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
        if task_exited {
            return Err(SessionError::Agent(AgentError::InternalError(
                "Session task has exited".to_string(),
            )));
        }
        let authority =
            published.map_err(|message| SessionError::Agent(AgentError::InternalError(message)))?;
        if !actor_witness.is_live() {
            return Err(SessionError::NotFound { id: id.clone() });
        }
        Ok(LiveSessionTranscriptAuthoritySnapshot {
            actor_witness,
            authority,
        })
    }

    /// Observe exact actor-owned transcript authority without cloning the
    /// accumulated Session document.
    pub async fn observe_session_transcript_authority(
        &self,
        id: &SessionId,
    ) -> Result<LiveSessionTranscriptAuthoritySnapshot, SessionError> {
        let (actor_witness, command_tx) = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                Ok((handle.actor_witness.clone(), handle.command_tx.clone()))
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ObserveSessionTranscriptAuthority { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        let authority = reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the transcript-authority reply".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)?;
        if !actor_witness.is_live() {
            return Err(SessionError::NotFound { id: id.clone() });
        }
        Ok(LiveSessionTranscriptAuthoritySnapshot {
            actor_witness,
            authority,
        })
    }

    /// Export the live actor only when its transcript authority and mutation
    /// generation still equal a prior bounded observation. The comparison and
    /// clone execute in one SessionTask command, closing the observation/export
    /// race without parking or hashing another full document.
    pub async fn export_session_if_transcript_authority(
        &self,
        id: &SessionId,
        expected: LiveSessionTranscriptAuthoritySnapshot,
    ) -> Result<Option<meerkat_core::Session>, SessionError> {
        if expected.session_id() != id {
            return Err(SessionError::Agent(AgentError::InternalError(format!(
                "transcript-authority export for {id} received snapshot for {}",
                expected.session_id()
            ))));
        }
        let Some((command_tx, deferred_turn_state)) = self
            .sessions
            .read(|sessions| {
                sessions
                    .get(id)
                    .filter(|handle| expected.actor_witness.is_handle(handle))
                    .map(|handle| {
                        (
                            handle.command_tx.clone(),
                            Arc::clone(&handle.deferred_turn_state),
                        )
                    })
            })
            .await
        else {
            return Ok(None);
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ExportSessionIfTranscriptAuthority {
                expected: expected.authority.clone(),
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        let Some(mut session) = reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the generation-bound export reply".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)?
        else {
            return Ok(None);
        };
        let still_current = self
            .sessions
            .with_handle(id, |handle| {
                expected.actor_witness.is_handle(handle) && expected.actor_witness.is_live()
            })
            .await
            .unwrap_or(false);
        if !still_current {
            return Ok(None);
        }
        let state = live_deferred_turn_state_for_durable_write(&deferred_turn_state);
        session.set_deferred_turn_state(state).map_err(|error| {
            SessionError::Agent(AgentError::InternalError(format!(
                "failed to serialize generation-bound deferred-turn state: {error}"
            )))
        })?;
        Ok(Some(session))
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn classify_callback_result_ingress(
        &self,
        id: &SessionId,
        results: Vec<ToolResult>,
    ) -> Result<meerkat_core::session::CallbackResultIngress, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ClassifyCallbackResultIngress { results, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Reconcile/finalize invisible compaction memory stages from the exact
    /// runtime atomic outbox.
    pub async fn reconcile_runtime_compaction_projections(
        &self,
        id: &SessionId,
        intents: Vec<meerkat_core::CompactionProjectionIntent>,
    ) -> Result<(), SessionError> {
        // The map is released before the durable abort or the actor round
        // trip; see `session_command_tx`.
        let command_tx = self
            .sessions
            .with_handle(id, |session| session.command_tx.clone())
            .await;
        let command_tx = match command_tx {
            Some(command_tx) => command_tx,
            None if intents.is_empty() => {
                // Runtime attachment may precede SessionTask
                // materialization. The empty outbox must still reach the
                // durable memory owner so crash-before-atomic-commit stages
                // are aborted; declaring success here would orphan them.
                return self
                    .builder
                    .abort_absent_session_compaction_stages(id)
                    .await;
            }
            None => return Err(SessionError::NotFound { id: id.clone() }),
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ReconcileRuntimeCompactionProjections { intents, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task exited before compaction projection reconciliation".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped compaction projection reconciliation reply".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Abort the live compaction transaction after RuntimeStore rejected the
    /// boundary and its authoritative outbox was observed empty.
    pub async fn abort_uncommitted_compaction_projections(
        &self,
        id: &SessionId,
    ) -> Result<(), SessionError> {
        let command_tx = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                Ok(sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?
                    .command_tx
                    .clone())
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AbortUncommittedCompactionProjections { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task exited before uncommitted compaction abort".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped uncommitted compaction abort reply".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn set_session_tool_visibility_state(
        &self,
        id: &SessionId,
        state: Option<meerkat_core::SessionToolVisibilityState>,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::SetToolVisibilityState {
                state: state.map(Box::new),
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Apply one already-authorized live identity update while the caller
    /// holds this session's turn-finalization boundary.
    pub async fn apply_runtime_session_llm_identity_under_runtime_turn_boundary(
        &self,
        id: &SessionId,
        client: Arc<dyn meerkat_core::AgentLlmClient>,
        identity: SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::HotSwapLlmIdentity {
                client,
                identity: Box::new(identity),
                request_policy: Box::new(request_policy),
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Apply already-authorized visibility state while the caller holds the
    /// same turn-finalization boundary as the identity update.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub async fn apply_runtime_session_tool_visibility_state_under_runtime_turn_boundary(
        &self,
        id: &SessionId,
        state: Option<meerkat_core::SessionToolVisibilityState>,
    ) -> Result<(), SessionError> {
        self.set_session_tool_visibility_state(id, state).await
    }

    /// Get a diagnostic snapshot of the live execution state for a session.
    pub async fn execution_snapshot(
        &self,
        id: &SessionId,
    ) -> Result<Option<meerkat_core::AgentExecutionSnapshot>, SessionError> {
        let command_tx = {
            let command_tx = self.session_command_tx(id).await?;
            command_tx.clone()
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ExecutionSnapshot { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;

        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(|e: SnapshotProjectionError| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    e.to_string(),
                ))
            })
    }

    /// Get a diagnostic snapshot of the live tool-scope state for a session.
    pub async fn tool_scope_snapshot(
        &self,
        id: &SessionId,
    ) -> Result<Option<meerkat_core::ToolScopeSnapshot>, SessionError> {
        let command_tx = {
            let command_tx = self.session_command_tx(id).await?;
            command_tx.clone()
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ToolScopeSnapshot { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;

        reply_rx.await.map_err(|_| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                "Session task dropped the reply channel".to_string(),
            ))
        })
    }

    /// The visible tool names of the live session `id` at a fork boundary,
    /// for the child's fork notice ([`meerkat_core::fork_notice`]): the
    /// tools its session task last published (see
    /// [`Self::published_live_visible_tool_defs`]). No command is sent, so a
    /// source in the middle of a turn, such as one forking itself from one
    /// of its own tool calls, is read as of its last turn boundary instead
    /// of waiting on that turn.
    pub async fn fork_source_tools(
        &self,
        id: &SessionId,
    ) -> meerkat_core::fork_notice::ForkSeedSourceTools {
        use meerkat_core::fork_notice::{ForkSeedSourceTools, ForkToolsNotComparedReason};
        let published = self
            .sessions
            .with_handle(id, |handle| {
                (!handle.command_tx.is_closed()).then(|| {
                    handle
                        .visible_tool_defs_rx
                        .borrow()
                        .iter()
                        .map(|tool| tool.name.clone())
                        .collect::<Vec<_>>()
                })
            })
            .await
            .flatten();
        match published {
            Some(names) => ForkSeedSourceTools::Read { names },
            None => ForkSeedSourceTools::NotRead {
                reason: ForkToolsNotComparedReason::SourceNotLive,
            },
        }
    }

    /// How a live session's next model request projects its tool catalog:
    /// the catalog mode and how each catalog entry shows to the model
    /// ([`meerkat_core::ToolCatalogView`]). Read through the session task
    /// without changing anything; `None` when the session's agent cannot
    /// report it.
    pub async fn tool_catalog_view(
        &self,
        id: &SessionId,
    ) -> Result<Option<meerkat_core::ToolCatalogView>, SessionError> {
        let command_tx = {
            let command_tx = self.session_command_tx(id).await?;
            command_tx.clone()
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ToolCatalogView { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;

        reply_rx.await.map_err(|_| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                "Session task dropped the reply channel".to_string(),
            ))
        })
    }

    /// Get the canonical visible tool definitions for a live session.
    pub async fn live_visible_tool_defs(
        &self,
        id: &SessionId,
    ) -> Result<Vec<meerkat_core::ToolDef>, SessionError> {
        let command_tx = {
            let command_tx = self.session_command_tx(id).await?;
            command_tx.clone()
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::VisibleToolDefs { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;

        reply_rx.await.map_err(|_| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                "Session task dropped the reply channel".to_string(),
            ))
        })
    }

    /// The live session's visible tool definitions as the session task last
    /// published them, without sending the task a command. A task in the
    /// middle of a turn answers nothing until the turn ends; live open and
    /// refresh read this instead.
    pub async fn published_live_visible_tool_defs(
        &self,
        id: &SessionId,
    ) -> Result<Vec<meerkat_core::ToolDef>, SessionError> {
        let (task_exited, published) = self
            .sessions
            .with_handle(id, |handle| {
                (
                    handle.command_tx.is_closed(),
                    Arc::clone(&handle.visible_tool_defs_rx.borrow()),
                )
            })
            .await
            .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
        if task_exited {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ),
            ));
        }
        Ok(published.iter().map(|tool| tool.as_ref().clone()).collect())
    }

    /// Get a diagnostic snapshot of the live external tool-surface state for a session.
    pub async fn external_tool_surface_snapshot(
        &self,
        id: &SessionId,
    ) -> Result<Option<meerkat_core::ExternalToolSurfaceSnapshot>, SessionError> {
        let command_tx = {
            let command_tx = self.session_command_tx(id).await?;
            command_tx.clone()
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ExternalToolSurfaceSnapshot { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;

        reply_rx.await.map_err(|_| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                "Session task dropped the reply channel".to_string(),
            ))
        })
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn reserve_tool_application_lifecycle(
        &self,
        id: &SessionId,
    ) -> Result<Option<ToolApplicationLifecycleReservation>, SessionError> {
        self.sessions
            .with_handle(id, |handle| {
                handle.tool_application_custody.reserve_lifecycle(id)
            })
            .await
            .transpose()
    }

    pub(crate) async fn admit_concurrent_tool_application(
        &self,
        id: &SessionId,
    ) -> Result<Option<AdmittedToolApplication>, SessionError> {
        self.sessions
            .with_handle(id, |handle| {
                if !handle.actor_witness.is_live()
                    || handle.command_tx.is_closed()
                    || handle.archive_snapshot_gate.closed.load(Ordering::Acquire)
                    || lock_turn_admission(&handle.turn_admission).phase()
                        == TurnAdmissionPhase::ShuttingDown
                {
                    return Err(SessionError::NotFound { id: id.clone() });
                }
                let Some(executor) = handle.tool_application_executor.as_ref() else {
                    return Ok(None);
                };
                let custody = handle.tool_application_custody.acquire(id)?;
                Ok(Some(AdmittedToolApplication {
                    actor: handle.actor_witness.clone(),
                    command_tx: handle.command_tx.clone(),
                    executor: executor.clone(),
                    _custody: custody,
                }))
            })
            .await
            .unwrap_or_else(|| Err(SessionError::NotFound { id: id.clone() }))
    }

    /// Stop new actor work and cancel active turns before waiting for entered
    /// application settlement. Waiting for a turn guard before interrupting
    /// would deadlock a mutation returned while the model is still running.
    pub(crate) async fn drain_tool_applications_for_shutdown(&self) -> Result<(), SessionError> {
        let custody = self
            .sessions
            .read(|sessions| {
                let mut custody = Vec::with_capacity(sessions.len());
                for (id, handle) in sessions {
                    handle.tool_application_custody.close();
                    if let Some(executor) = &handle.tool_application_executor {
                        executor.close_admission();
                    }
                    let mut slot = lock_turn_admission(&handle.turn_admission);
                    if matches!(
                        slot.phase(),
                        TurnAdmissionPhase::Admitted | TurnAdmissionPhase::Running
                    ) {
                        let wake = slot.request_interrupt().map_err(|error| {
                            SessionError::Agent(AgentError::InternalError(format!(
                                "session {id} could not interrupt for application drain: {error}"
                            )))
                        })?;
                        if wake {
                            wake_interrupt_notify(&handle.interrupt_notify);
                        }
                    }
                    custody.push(Arc::clone(&handle.tool_application_custody));
                }
                Ok::<_, SessionError>(custody)
            })
            .await?;
        for custody in custody {
            custody.wait_drained().await;
        }
        Ok(())
    }

    pub(crate) async fn dispatch_tool_application(
        &self,
        control: Arc<meerkat_core::ToolApplicationControlRequest>,
        context: meerkat_core::ToolDispatchContext,
    ) -> Result<serde_json::Value, SessionError> {
        let command_tx = self.session_command_tx(control.session_id()).await?.clone();
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ToolApplication {
                control,
                context,
                reply_tx,
            })
            .await
            .map_err(|_| SessionError::Agent(AgentError::Cancelled))?;
        reply_rx
            .await
            .map_err(|_| SessionError::Agent(AgentError::Cancelled))?
            .map_err(SessionError::Agent)
    }

    /// Dispatch an external tool call through the live session task.
    pub async fn dispatch_external_tool_call(
        &self,
        id: &SessionId,
        call: meerkat_core::ToolCall,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, SessionError> {
        self.dispatch_external_tool_call_with_timeout_policy(
            id,
            call,
            meerkat_core::ToolDispatchTimeoutPolicy::Disabled,
        )
        .await
    }

    /// Dispatch an external tool call through the live session task with a
    /// caller-specific timeout policy.
    pub async fn dispatch_external_tool_call_with_timeout_policy(
        &self,
        id: &SessionId,
        call: meerkat_core::ToolCall,
        timeout_policy: meerkat_core::ToolDispatchTimeoutPolicy,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, SessionError> {
        let command_tx = {
            let command_tx = self.session_command_tx(id).await?;
            command_tx.clone()
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::DispatchExternalToolCall {
                call,
                timeout_policy,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;

        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Get shared deferred-turn control state for a session, if available.
    pub async fn deferred_turn_state(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<std::sync::Mutex<SessionDeferredTurnState>>> {
        self.sessions
            .read(
                |sessions| -> Option<Arc<std::sync::Mutex<SessionDeferredTurnState>>> {
                    sessions
                        .get(session_id)
                        .map(|h| Arc::clone(&h.deferred_turn_state))
                },
            )
            .await
    }

    /// Drop a live session handle without archiving it.
    ///
    /// This is used when a runtime-backed turn mutates the in-memory session
    /// but fails to durably commit its boundary. Discarding the live handle
    /// forces subsequent access to recover from the last persisted snapshot.
    ///
    /// Idempotent: "the live handle is not present" is the desired end state,
    /// so discarding an already-discarded (or never-materialized) session is a
    /// success, not a `NotFound`. The runtime loop's `StopRuntimeExecutor`
    /// clean exit discards the live handle as it quiesces, so a teardown drain
    /// (`unregister_session`) that awaits that quiescence can race an explicit
    /// caller-side discard; both must converge on `Ok(())`. Every production
    /// caller already encodes this (`Ok(()) | Err(NotFound) => Ok(())`); this
    /// makes the contract itself idempotent.
    pub async fn discard_live_session(&self, id: &SessionId) -> Result<(), SessionError> {
        #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
        if self
            .fail_next_discard
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            return Err(SessionError::Agent(AgentError::InternalError(
                "synthetic live-session discard failure".to_string(),
            )));
        }
        let removed = self
            .sessions
            .write(|sessions| -> Result<_, SessionError> {
                let Some(handle) = sessions.get(id) else {
                    return Ok(None);
                };
                let projection = Self::request_live_session_handle_shutdown(id, handle)?;
                handle.revoke_actor();
                let Some(handle) = sessions.swap_remove(id) else {
                    return Err(SessionError::Agent(AgentError::InternalError(format!(
                        "session {id} disappeared during exact live actor discard"
                    ))));
                };
                Ok(Some((handle, projection)))
            })
            .await?;
        let Some((handle, projection)) = removed else {
            return Ok(());
        };
        self.shutdown_removed_live_session_handle(id, handle, projection);
        Ok(())
    }

    /// Revoke, unregister, and terminate a live actor after durable authority
    /// advanced but the ordinary generated shutdown transition itself failed.
    ///
    /// This is a fatal convergence fallback, not a successful lifecycle
    /// transition. Revocation prevents the detached actor from publishing or
    /// being addressed again; a later access must materialize from durable
    /// authority.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn fatalize_live_session_after_durable_convergence_failure(
        &self,
        id: &SessionId,
    ) {
        let witness = self
            .sessions
            .with_handle(id, |handle| handle.actor_witness.clone())
            .await;
        if let Some(witness) = witness {
            self.fatalize_live_session_actor_after_durable_convergence_failure(&witness)
                .await;
        }
    }

    /// Fatal cleanup has different semantics from an explicit discard: entered
    /// App work cannot keep a failed durable projection alive. Compare the
    /// exact actor, revoke it before removing the registry entry, and terminate
    /// without waiting on App leases that may themselves need the caller's
    /// held turn-finalization boundary. Their owned tasks return typed custody
    /// refusals with their retained settlement diagnostics.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn fatalize_live_session_actor_after_durable_convergence_failure(
        &self,
        witness: &LiveSessionActorWitness,
    ) -> bool {
        let id = witness.session_id();
        let handle = self
            .sessions
            .write(|sessions| {
                let handle = sessions.get(id)?;
                if !witness.is_handle(handle) {
                    return None;
                }
                handle.revoke_actor();
                sessions.swap_remove(id)
            })
            .await;
        let Some(handle) = handle else {
            return false;
        };
        self.staged_registry.forget(id);
        handle.archive_snapshot_gate.close_for_snapshot();
        handle.task_handle.abort();
        if let Err(error) = handle.task_handle.await
            && !error.is_cancelled()
        {
            tracing::error!(
                %error,
                %id,
                "fatalized session actor task terminated unexpectedly"
            );
        }
        #[cfg(test)]
        self.fatalized_actor_task_terminations
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        true
    }

    /// Drop only the actor incarnation named by `witness`.
    ///
    /// Returns `false` when the actor is already absent or a replacement with
    /// the same logical SessionId is current.  In particular, stale cleanup
    /// can never remove the replacement.
    pub async fn discard_live_session_actor(
        &self,
        witness: &LiveSessionActorWitness,
    ) -> Result<bool, SessionError> {
        let removed = self
            .sessions
            .write(|sessions| -> Result<_, SessionError> {
                let Some(handle) = sessions.get(witness.session_id()) else {
                    return Ok(None);
                };
                if !witness.is_handle(handle) {
                    return Ok(None);
                }
                let projection =
                    Self::request_live_session_handle_shutdown(witness.session_id(), handle)?;
                handle.revoke_actor();
                let Some(handle) = sessions.swap_remove(witness.session_id()) else {
                    return Err(SessionError::Agent(AgentError::InternalError(format!(
                        "session {} disappeared during exact live actor discard",
                        witness.session_id()
                    ))));
                };
                Ok(Some((handle, projection)))
            })
            .await?;
        let Some((handle, projection)) = removed else {
            return Ok(false);
        };
        self.shutdown_removed_live_session_handle(witness.session_id(), handle, projection);
        Ok(true)
    }

    fn request_live_session_handle_shutdown(
        id: &SessionId,
        handle: &SessionHandle,
    ) -> Result<TurnAdmissionProjection, SessionError> {
        let projection = handle.tool_application_custody.close_if_idle(id, || {
            let mut slot = lock_turn_admission(&handle.turn_admission);
            slot.request_shutdown().map_err(|error| {
                SessionError::Agent(AgentError::InternalError(format!(
                    "session {id} could not enter generated shutdown state: {error}"
                )))
            })?;
            Ok(slot.projection())
        })?;
        if let Some(executor) = &handle.tool_application_executor {
            executor.close_admission();
        }
        Ok(projection)
    }

    fn shutdown_removed_live_session_handle(
        &self,
        id: &SessionId,
        handle: SessionHandle,
        projection: TurnAdmissionProjection,
    ) {
        // Clear the singular typed materialization record. For a staged
        // session the registry-held capacity permit drops with it, so the
        // registry never retains a phantom record (or orphaned reservation)
        // for a session whose handle no longer exists.
        self.staged_registry.forget(id);
        handle.archive_snapshot_gate.close_for_snapshot();
        handle.state_tx.send_replace(projection);
        handle.shutdown_notify.notify_one();
        // Dropping the rest of the handle closes the command channel; the
        // task then drains and exits on its own. Its join is retained, never
        // awaited here, so this discard stays non-blocking.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let SessionHandle {
                actor_witness,
                task_handle,
                ..
            } = handle;
            self.retain_removed_actor_exit(id, actor_witness, task_handle);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn retain_removed_actor_exit(
        &self,
        id: &SessionId,
        actor: LiveSessionActorWitness,
        task: tokio::task::JoinHandle<()>,
    ) {
        use futures::FutureExt as _;
        let finished = task.abort_handle();
        let exit = async move {
            // The task's own outcome (including a panic) is reported by the
            // task; the waiter only needs its completion.
            let _ = task.await;
        }
        .boxed()
        .shared();
        let mut exits = self
            .removed_actor_exits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        exits.retain(|_, removed| {
            removed.retain(|entry| !entry.finished.is_finished());
            !removed.is_empty()
        });
        // Counted inside the hold, so a read never sees an entry its total
        // does not include.
        let retained_seq = self
            .removed_actor_exits_retained
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .saturating_add(1);
        exits.entry(id.clone()).or_default().push(RemovedActorExit {
            actor,
            finished,
            exit,
            retained_seq,
        });
    }

    /// One read of the removed actors this service still retains: the
    /// session of each whose task has not finished, and how many were ever
    /// retained. It takes the retained exits' lock for the read only, waits
    /// for nothing and changes nothing (a finished entry is not pruned here).
    ///
    /// Provisional: an observation-only read for a host's idle observation.
    /// Not a stable contract; it may change or be removed in any release.
    #[cfg(not(target_arch = "wasm32"))]
    #[doc(hidden)]
    pub fn removed_actor_exits_read(&self) -> RemovedActorExitsRead {
        let exits = self
            .removed_actor_exits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut pending: Vec<(u64, SessionId)> = exits
            .iter()
            .flat_map(|(id, removed)| {
                removed
                    .iter()
                    .filter(|entry| !entry.finished.is_finished())
                    .map(move |entry| (entry.retained_seq, id.clone()))
            })
            .collect();
        pending.sort_by_key(|(retained_seq, _)| *retained_seq);
        RemovedActorExitsRead {
            retained_total: self
                .removed_actor_exits_retained
                .load(std::sync::atomic::Ordering::SeqCst),
            pending: pending.into_iter().map(|(_, id)| id).collect(),
        }
    }

    /// Wait until every actor removed for `id` has exited, so its hosting
    /// claim (#1813) is released. Never call this from the actor's own task.
    /// A cancelled wait leaves the joins retained for the next waiter.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn await_removed_actor_exit(&self, id: &SessionId) {
        self.await_removed_actor_exits_where(id, |_| true).await;
    }

    /// Wait until the exact removed actor incarnation named by `witness` has
    /// exited. A later actor for the same session is never waited on.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn await_removed_actor_exit_exact(&self, witness: &LiveSessionActorWitness) {
        self.await_removed_actor_exits_where(witness.session_id(), |actor| {
            actor.same_incarnation(witness)
        })
        .await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn await_removed_actor_exits_where(
        &self,
        id: &SessionId,
        selected: impl Fn(&LiveSessionActorWitness) -> bool,
    ) {
        let pending: Vec<RemovedActorExit> = self
            .removed_actor_exits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .map(|removed| {
                removed
                    .iter()
                    .filter(|entry| selected(&entry.actor))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        for entry in &pending {
            entry.exit.clone().await;
        }
        let mut exits = self
            .removed_actor_exits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(removed) = exits.get_mut(id) {
            removed.retain(|entry| !pending.iter().any(|done| done.exit.ptr_eq(&entry.exit)));
            if removed.is_empty() {
                exits.remove(id);
            }
        }
    }

    /// Wait until every removed actor of every session has exited.
    #[cfg(not(target_arch = "wasm32"))]
    async fn await_all_removed_actor_exits(&self) {
        let ids: Vec<SessionId> = self
            .removed_actor_exits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.await_removed_actor_exit(&id).await;
        }
    }

    /// Prepare one exact active-turn model boundary delivery and wait until its
    /// actor is parked immediately before consumption. The returned non-clone
    /// authority is tied to the exact registry actor allocation captured here;
    /// replacement or removal revokes it before any shutdown await.
    pub async fn prepare_transient_turn_context_for_active_turn(
        &self,
        id: &SessionId,
        expected_run_id: &RunId,
        delivery: meerkat_core::TurnBoundaryDelivery,
    ) -> Result<
        meerkat_core::PreparedTransientTurnContextBoundary,
        meerkat_core::CoreBoundaryStageError,
    > {
        let (actor_witness, state) = self
            .sessions
            .read(
                |sessions| -> Result<_, meerkat_core::CoreBoundaryStageError> {
                    let handle = sessions.get(id).ok_or_else(|| {
                        meerkat_core::CoreBoundaryStageError::stale(format!(
                            "session {id} has no live actor"
                        ))
                    })?;
                    if handle.command_tx.is_closed() || !handle.actor_witness.is_live() {
                        return Err(meerkat_core::CoreBoundaryStageError::stale(format!(
                            "session {id} actor is closed"
                        )));
                    }
                    Ok((
                        handle.actor_witness.clone(),
                        handle.transient_turn_context_state.clone(),
                    ))
                },
            )
            .await?;

        let prepared = state
            .prepare_active_turn_boundary(expected_run_id, delivery)
            .await?;

        let still_exact = self
            .sessions
            .with_handle(id, |handle| {
                actor_witness.is_handle(handle)
                    && actor_witness.is_live()
                    && !handle.command_tx.is_closed()
            })
            .await
            .unwrap_or(false);
        if !still_exact {
            drop(prepared);
            return Err(meerkat_core::CoreBoundaryStageError::stale(format!(
                "session {id} actor was replaced while preparing boundary"
            )));
        }
        Ok(prepared)
    }

    /// Report that the live image of `run_id` in session `id` will be
    /// discarded without being committed: the owning durable service resyncs
    /// it from durable authority before its next turn. Every durable boundary
    /// delivery the runner applied during that run is marked discarded, so the
    /// runtime redelivers its input once instead of consuming it.
    pub async fn discard_uncommitted_boundary_deliveries(&self, id: &SessionId, run_id: &RunId) {
        let state = self
            .sessions
            .with_handle(id, |handle| handle.transient_turn_context_state.clone())
            .await;
        if let Some(state) = state {
            state.discard_uncommitted_durable_deliveries(run_id);
        }
    }

    /// Publish machine-produced interaction terminals into the exact actor's
    /// in-memory event journal. The journal has the same lifetime as the actor
    /// and owns atomic exact publication/replay; it does not promise storage
    /// after process or page teardown.
    pub async fn publish_runtime_interaction_terminals_for_actor(
        &self,
        witness: &LiveSessionActorWitness,
        events: &[AgentEvent],
    ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, SessionError> {
        let command_tx = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                sessions
                    .get(witness.session_id())
                    .filter(|handle| {
                        witness.is_handle(handle)
                            && witness.is_live()
                            && !handle.command_tx.is_closed()
                    })
                    .map(|handle| handle.command_tx.clone())
                    .ok_or_else(|| SessionError::NotFound {
                        id: witness.session_id().clone(),
                    })
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::PublishRuntimeInteractionTerminals {
                expected_actor: witness.clone(),
                events: events.to_vec(),
                reply_tx,
            })
            .await
            .map_err(|_| SessionError::NotFound {
                id: witness.session_id().clone(),
            })?;
        reply_rx.await.map_err(|_| SessionError::NotFound {
            id: witness.session_id().clone(),
        })?
    }

    /// Publish an exact interaction-terminal batch only to the actor named by
    /// `witness`.
    ///
    /// The registry read lock is held only long enough to compare the sealed
    /// incarnation and clone that actor's command sender. An arbitrarily slow
    /// actor callback therefore cannot block removal or replacement, while a
    /// late predecessor callback can never resolve the logical SessionId to a
    /// successor actor.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn publish_interaction_terminals_exact_batch_for_actor(
        &self,
        witness: &LiveSessionActorWitness,
        events: Vec<AgentEvent>,
        event_store: Arc<dyn crate::event_store::EventStore>,
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        SessionError,
    > {
        let command_tx = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                sessions
                    .get(witness.session_id())
                    .filter(|handle| {
                        witness.is_handle(handle)
                            && witness.is_live()
                            && !handle.command_tx.is_closed()
                    })
                    .map(|handle| handle.command_tx.clone())
                    .ok_or_else(|| SessionError::NotFound {
                        id: witness.session_id().clone(),
                    })
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::PublishInteractionTerminalsExactBatch {
                expected_actor: Some(witness.clone()),
                events,
                event_store,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Exact session actor has exited".to_string(),
                ))
            })?;
        reply_rx.await.map_err(|_| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                "Exact session actor dropped interaction-terminal reply channel".to_string(),
            ))
        })?
    }

    /// Publish the run terminal of a run the runtime settled without
    /// resuming it, through its exact actor. The payload cannot inject
    /// arbitrary events or choose a source sequence.
    pub async fn publish_settled_run_terminal_for_actor(
        &self,
        witness: &LiveSessionActorWitness,
        settled: &meerkat_core::lifecycle::SettledRunTerminal,
    ) -> Result<(), SessionError> {
        if settled.session_id() != witness.session_id() {
            return Err(SessionError::Agent(AgentError::InternalError(
                "settled run terminal session does not match the exact actor".to_string(),
            )));
        }
        let command_tx = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                sessions
                    .get(witness.session_id())
                    .filter(|handle| {
                        witness.is_handle(handle)
                            && witness.is_live()
                            && !handle.command_tx.is_closed()
                    })
                    .map(|handle| handle.command_tx.clone())
                    .ok_or_else(|| SessionError::NotFound {
                        id: witness.session_id().clone(),
                    })
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::PublishSettledRunTerminal {
                expected_actor: witness.clone(),
                settled: settled.clone(),
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "exact session actor exited before settled run terminal publication"
                        .to_string(),
                ))
            })?;
        reply_rx.await.map_err(|_| {
            SessionError::Agent(AgentError::InternalError(
                "exact session actor dropped settled run terminal publication reply".to_string(),
            ))
        })?
    }

    /// Publish a resolved discarded application through its exact actor.
    /// The payload cannot inject arbitrary events or choose a source sequence.
    pub async fn publish_boundary_appends_discarded_for_actor(
        &self,
        witness: &LiveSessionActorWitness,
        discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), SessionError> {
        if discarded.session_id != *witness.session_id() {
            return Err(SessionError::Agent(AgentError::InternalError(
                "boundary discard session does not match the exact actor".to_string(),
            )));
        }
        let command_tx = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                sessions
                    .get(witness.session_id())
                    .filter(|handle| {
                        witness.is_handle(handle)
                            && witness.is_live()
                            && !handle.command_tx.is_closed()
                    })
                    .map(|handle| handle.command_tx.clone())
                    .ok_or_else(|| SessionError::NotFound {
                        id: witness.session_id().clone(),
                    })
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::PublishBoundaryAppendsDiscarded {
                expected_actor: witness.clone(),
                discarded: discarded.clone(),
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "exact session actor exited before boundary discard publication".to_string(),
                ))
            })?;
        reply_rx.await.map_err(|_| {
            SessionError::Agent(AgentError::InternalError(
                "exact session actor dropped boundary discard publication reply".to_string(),
            ))
        })?
    }

    /// Record a typed live-adapter terminal error onto the session's owned
    /// event stream.
    ///
    /// Routes the typed [`LiveAdapterErrorCode`] through the session task so it
    /// is stamped and broadcast as a terminal `RunFailed` event to session
    /// subscribers, instead of being laundered into a warning log + `Ok(())`.
    ///
    /// [`LiveAdapterErrorCode`]: meerkat_core::live_adapter::LiveAdapterErrorCode
    pub async fn record_live_terminal_error(
        &self,
        id: &SessionId,
        cause: meerkat_core::live_adapter::LiveAdapterErrorCode,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::RecordLiveTerminalError { cause, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx.await.map_err(|_| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                "Session task dropped the reply channel".to_string(),
            ))
        })
    }

    /// Record a live transport output-audio delivery degradation (K16).
    ///
    /// Routes the dropped-packet count through the session task so it is
    /// stamped and broadcast as a typed `StreamTruncated` event
    /// (`OutputAudioDegraded`) to session subscribers, instead of remaining a
    /// transport-local counter with no live reader.
    pub async fn record_live_output_audio_degraded(
        &self,
        id: &SessionId,
        dropped: u64,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::RecordLiveOutputAudioDegraded { dropped, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx.await.map_err(|_| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                "Session task dropped reply".to_string(),
            ))
        })
    }

    /// Record the accounting of a live response that ended without
    /// completing (#1883).
    ///
    /// Measured usage advances session usage and the budget; an unmeasured
    /// response publishes `TurnUsageAccountingUnmeasured`. Nothing is
    /// committed to the transcript and no turn terminal is published.
    pub async fn record_live_turn_accounting(
        &self,
        id: &SessionId,
        accounting: meerkat_core::live_adapter::LiveResponseAccounting,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::RecordLiveTurnAccounting {
                accounting,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Deliver the session's staged create-time prompt for a live open: run
    /// the `RunStarted` hooks a turn carrying it would run and, when they
    /// admit it, commit it as the session's next user row, so the realtime
    /// seed carries it. Consumed exactly once: a later first turn finds no
    /// staged prompt, and one a turn already consumed is never delivered here.
    pub async fn deliver_staged_prompt_for_live_open(
        &self,
        id: &SessionId,
    ) -> Result<StagedPromptLiveOpenDelivery, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::DeliverStagedPromptForLiveOpen { reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Append externally-produced user content into the canonical transcript.
    pub async fn append_external_user_content(
        &self,
        id: &SessionId,
        content: ContentInput,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AppendExternalUserContent { content, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Append externally-produced assistant output into the canonical transcript.
    pub async fn append_external_assistant_output(
        &self,
        id: &SessionId,
        blocks: Vec<meerkat_core::types::AssistantBlock>,
        stop_reason: meerkat_core::types::StopReason,
        usage: Usage,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AppendExternalAssistantOutput {
                blocks,
                stop_reason,
                usage,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Enqueue the typed fact that the runtime closed one of the session's
    /// live channels (`AgentEvent::LiveChannelClosed`) for the session event
    /// stream. Called after the close committed; observers learn the cause
    /// and the reopen recommendation without polling channel status.
    ///
    /// This never waits on the session actor, which does not read commands
    /// while a turn runs. The notice joins the session's close outbox, and
    /// its forwarder puts it on the command queue in close order, after every
    /// command already queued, so the actor publishes it after the events it
    /// owed before the close. `Ok` means enqueued. A notice the actor later
    /// refuses (it exited or drained for shutdown) is logged by the forwarder
    /// as a typed [`LiveChannelClosedNotPublished`].
    pub async fn enqueue_live_channel_closed(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
        reason: meerkat_core::LiveChannelCloseReason,
        reopen_recommended: bool,
    ) -> Result<(), LiveChannelClosedNotPublished> {
        let notice = LiveChannelClosedNotice {
            session_id: id.clone(),
            channel_id,
            reason,
            reopen_recommended,
        };
        self.sessions
            .read(|sessions| {
                let handle = sessions
                    .get(id)
                    .filter(|handle| !handle.command_tx.is_closed())
                    .ok_or(LiveChannelClosedNotPublished::SessionNotRunning)?;
                let mut outbox = handle
                    .live_close_notices
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let notices = outbox.get_or_insert_with(|| {
                    let (notices_tx, notices_rx) = mpsc::unbounded_channel();
                    spawn_live_close_notice_forwarder(handle.command_tx.downgrade(), notices_rx);
                    notices_tx
                });
                // The forwarder only stops when this handle drops its sender,
                // so a send from a live handle always lands.
                notices
                    .send(notice)
                    .map_err(|_| LiveChannelClosedNotPublished::ActorExited)
            })
            .await
    }

    /// Apply an identity-bearing provider realtime transcript event.
    pub async fn append_realtime_transcript_event(
        &self,
        id: &SessionId,
        event: RealtimeTranscriptEvent,
    ) -> Result<RealtimeTranscriptApplyOutcome, SessionError> {
        self.append_realtime_transcript_event_with_origin(id, event, None)
            .await
    }

    pub async fn append_realtime_transcript_event_for_channel(
        &self,
        id: &SessionId,
        event: RealtimeTranscriptEvent,
        channel_id: meerkat_core::LiveChannelId,
    ) -> Result<RealtimeTranscriptApplyOutcome, SessionError> {
        self.append_realtime_transcript_event_with_origin(id, event, Some(channel_id))
            .await
    }

    async fn append_realtime_transcript_event_with_origin(
        &self,
        id: &SessionId,
        event: RealtimeTranscriptEvent,
        channel_id: Option<meerkat_core::LiveChannelId>,
    ) -> Result<RealtimeTranscriptApplyOutcome, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AppendRealtimeTranscriptEvent {
                event,
                channel_id,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Admit the exact foreground assistant target in the owning session
    /// actor. Replay returns the original interaction; no terminal caller can
    /// mint or replace it.
    pub async fn admit_live_assistant_playback_target(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
    ) -> Result<meerkat_core::LiveAssistantPlaybackTarget, SessionError> {
        self.admit_live_assistant_playback_target_with_context_observation(
            id,
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn admit_live_assistant_playback_target_with_context_observation(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        context_observation_id: Option<meerkat_core::LiveContextObservationId>,
    ) -> Result<meerkat_core::LiveAssistantPlaybackTarget, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AdmitLiveAssistantPlaybackTarget {
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                context_observation_id,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Resolve a previously admitted target. This read never creates an
    /// interaction identity.
    pub async fn live_assistant_playback_target(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
        item_id: String,
        content_index: u32,
    ) -> Result<Option<meerkat_core::LiveAssistantPlaybackTarget>, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ResolveLiveAssistantPlaybackTarget {
                channel_id,
                item_id,
                content_index,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx.await.map_err(|_| {
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                "Session task dropped the reply channel".to_string(),
            ))
        })
    }

    /// Abandon the exact pending assistant output on channel close through
    /// SessionDocument's close-specific Unmeasured terminal authority.
    pub async fn resolve_live_assistant_playback_on_channel_close(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
    ) -> Result<Option<meerkat_core::LiveAssistantPlaybackTruncationEvidence>, SessionError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.sessions
            .read(|sessions| -> Result<(), SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                // Serialize command enqueue with turn admission, not turn execution.
                // A pending tool run owns the agent and must never strand close
                // behind its own completion or acquire cancellation by this path.
                let slot = lock_turn_admission(&handle.turn_admission);
                if slot.phase() == TurnAdmissionPhase::ShuttingDown {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::Cancelled,
                    ));
                }
                if slot.phase() != TurnAdmissionPhase::Idle {
                    return Err(SessionError::Busy { id: id.clone() });
                }
                handle
                    .command_tx
                    .try_send(SessionCommand::ResolveLiveAssistantPlaybackOnChannelClose {
                        channel_id,
                        reply_tx,
                    })
                    .map_err(|error| match error {
                        mpsc::error::TrySendError::Full(_) => SessionError::Busy { id: id.clone() },
                        mpsc::error::TrySendError::Closed(_) => {
                            SessionError::Agent(meerkat_core::error::AgentError::Cancelled)
                        }
                    })?;
                Ok(())
            })
            .await?;
        reply_rx
            .await
            .map_err(|_| SessionError::Agent(meerkat_core::error::AgentError::Cancelled))?
            .map_err(SessionError::Agent)
    }

    /// Commit provider-final live user input through canonical transcript and
    /// SessionDocument authority, returning non-forgeable reconciliation
    /// evidence only after both steps succeed in the session actor.
    ///
    /// `None` is the explicit terminal missing-input observation. A present
    /// event must be `UserTranscriptFinal` for the exact provider user-turn
    /// correlation carried by `provisional`.
    pub async fn commit_live_user_transcript_final(
        &self,
        id: &SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: Option<RealtimeTranscriptEvent>,
    ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::CommitLiveUserTranscriptFinal {
                provisional,
                final_event,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Confirm a client delegation that re-presents user rows the live
    /// transcript already committed: verified against those rows, appending
    /// none (see `live_transcript_authority::commit_represented_live_user_transcript`).
    pub async fn commit_live_user_transcript_represented(
        &self,
        id: &SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: RealtimeTranscriptEvent,
        represented: Vec<meerkat_core::RepresentedLiveUserRow>,
    ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::CommitLiveUserTranscriptRepresented {
                provisional,
                final_event,
                represented,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Apply an assistant playback-prefix observation only after generated
    /// SessionDocument authority classifies the exact interaction evidence.
    #[allow(clippy::too_many_arguments)]
    pub async fn commit_live_assistant_playback_truncation(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        evidence: meerkat_core::LiveAssistantPlaybackEvidence,
    ) -> Result<meerkat_core::LiveAssistantPlaybackTruncationEvidence, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::CommitLiveAssistantPlaybackTruncation {
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                evidence,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn commit_live_assistant_playback_complete(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        stop_reason: meerkat_core::StopReason,
        usage: meerkat_core::TurnUsage,
    ) -> Result<meerkat_core::LiveAssistantPlaybackTruncationEvidence, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::CommitLiveAssistantPlaybackComplete {
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                stop_reason,
                usage,
                reply_tx,
            })
            .await
            .map_err(|_| SessionError::Agent(meerkat_core::error::AgentError::Cancelled))?;
        reply_rx
            .await
            .map_err(|_| SessionError::Agent(meerkat_core::error::AgentError::Cancelled))?
            .map_err(SessionError::Agent)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn observe_live_assistant_playback_terminal(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
        evidence: meerkat_core::LiveAssistantPlaybackEvidence,
        stop_reason: meerkat_core::StopReason,
        usage: meerkat_core::TurnUsage,
    ) -> Result<
        crate::live_transcript_authority::LiveAssistantPlaybackObservationResult,
        SessionError,
    > {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ObserveLiveAssistantPlaybackTerminal {
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                evidence,
                stop_reason,
                usage,
                reply_tx,
            })
            .await
            .map_err(|_| SessionError::Agent(meerkat_core::error::AgentError::Cancelled))?;
        reply_rx
            .await
            .map_err(|_| SessionError::Agent(meerkat_core::error::AgentError::Cancelled))?
            .map_err(SessionError::Agent)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn observe_live_assistant_playback_final(
        &self,
        id: &SessionId,
        channel_id: meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: String,
        item_id: String,
        content_index: u32,
    ) -> Result<Option<meerkat_core::LiveAssistantPlaybackTruncationEvidence>, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ObserveLiveAssistantPlaybackFinal {
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                reply_tx,
            })
            .await
            .map_err(|_| SessionError::Agent(meerkat_core::error::AgentError::Cancelled))?;
        reply_rx
            .await
            .map_err(|_| SessionError::Agent(meerkat_core::error::AgentError::Cancelled))?
            .map_err(SessionError::Agent)
    }

    #[cfg_attr(not(feature = "session-store"), allow(dead_code))]
    pub(crate) async fn append_system_notice_control(
        &self,
        id: &SessionId,
        record: meerkat_core::types::SystemNoticeRecord,
    ) -> Result<meerkat_core::service::AppendSystemContextStatus, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AppendSystemNoticeControl { record, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    pub(crate) async fn append_governed_system_context(
        &self,
        control: meerkat_core::service::SystemContextAppendControl,
    ) -> Result<AppendSystemContextResult, SessionControlError> {
        let command_tx = self.session_command_tx(control.session_id()).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::GovernedSystemContextControl { control, reply_tx })
            .await
            .map_err(|_| SessionError::Agent(AgentError::Cancelled))?;
        reply_rx
            .await
            .map_err(|_| SessionError::Agent(AgentError::Cancelled))?
    }

    pub(crate) async fn append_system_message_control(
        &self,
        id: &SessionId,
        req: AppendSystemContextRequest,
    ) -> Result<meerkat_core::service::AppendSystemContextStatus, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AppendSystemMessageControl { req, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(|error| match error {
                // Retryable once the callback batch resolves.
                AgentError::ControlAppendBlockedByCallbackBatch => {
                    SessionError::Busy { id: id.clone() }
                }
                other => SessionError::Agent(other),
            })
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn activate_instruction_control(
        &self,
        id: &SessionId,
        request: meerkat_core::InstructionActivationRequest,
    ) -> Result<meerkat_core::InstructionActivationMutation, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ActivateInstructionControl { request, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)?
            .map_err(|error| SessionError::FailedWithData {
                message: error.to_string(),
                data: serde_json::json!({
                    "instruction_activation_code": error.code(),
                }),
            })
    }

    /// Send one session-owned operator-instruction write to the live actor,
    /// which records it in its canonical Session document. The actor serves
    /// no command while a turn runs, so a write never lands inside a run.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn set_session_instruction_control(
        &self,
        id: &SessionId,
        write: meerkat_core::SessionInstructionWrite,
    ) -> Result<
        meerkat_core::SessionInstructionReceipt,
        meerkat_core::service::SessionInstructionError,
    > {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::SetSessionInstructionControl { write, reply_tx })
            .await
            .map_err(|_| session_task_exited())?;
        reply_rx
            .await
            .map_err(|_| session_task_dropped_reply())?
            .map_err(SessionError::Agent)?
    }

    /// Send a mob member's operator-instruction snapshot to the live actor.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn record_instruction_target_control(
        &self,
        id: &SessionId,
        record: meerkat_core::InstructionTargetRecord,
    ) -> Result<
        meerkat_core::InstructionRecordReceipt,
        meerkat_core::service::SessionInstructionError,
    > {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::RecordInstructionTargetControl { record, reply_tx })
            .await
            .map_err(|_| session_task_exited())?;
        reply_rx
            .await
            .map_err(|_| session_task_dropped_reply())?
            .map_err(SessionError::Agent)?
    }

    /// Send a mob's release of its member session's operator-instruction
    /// target to the live actor.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn release_instruction_target_control(
        &self,
        id: &SessionId,
        mob_id: String,
    ) -> Result<
        meerkat_core::InstructionReleaseDisposition,
        meerkat_core::service::SessionInstructionError,
    > {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ReleaseInstructionTargetControl { mob_id, reply_tx })
            .await
            .map_err(|_| session_task_exited())?;
        reply_rx
            .await
            .map_err(|_| session_task_dropped_reply())?
            .map_err(SessionError::Agent)?
    }

    pub async fn prepare_head_canonical_runtime_boundary(
        &self,
        id: &SessionId,
        authority: HeadCanonicalRuntimeBoundaryAuthority,
        observed_head: Option<meerkat_core::session_store::SessionHead>,
        blob_store: Arc<dyn meerkat_core::BlobStore>,
        role: &str,
        deferred_turn_state_override: Option<SessionDeferredTurnState>,
    ) -> Result<PreparedHeadCanonicalRuntimeBoundary, SessionError> {
        let (command_tx, live_deferred_turn_state) = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                Ok((
                    handle.command_tx.clone(),
                    lock_deferred_turn_state(&handle.deferred_turn_state).clone(),
                ))
            })
            .await?;
        let projection_source = if deferred_turn_state_override.is_some() {
            HeadCanonicalDeferredProjectionSource::ExplicitOverride
        } else {
            HeadCanonicalDeferredProjectionSource::LiveActorState
        };
        let request = HeadCanonicalRuntimeBoundaryPrepareRequest::try_new(
            authority,
            observed_head,
            live_deferred_turn_state,
            projection_source,
            deferred_turn_state_override,
            role,
            blob_store,
        )
        .map_err(SessionError::Agent)?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::PrepareHeadCanonicalRuntimeBoundary { request, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    pub async fn acknowledge_head_canonical_runtime_boundary(
        &self,
        id: &SessionId,
        successor_head_token: String,
    ) -> Result<HeadCanonicalRuntimeBoundaryAcknowledgeOutcome, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AcknowledgeHeadCanonicalRuntimeBoundary {
                successor_head_token,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    /// Adopt the runtime's store-owned HeadCanonical compaction finalization
    /// (`committed` is the finalized head's metadata identity) as the live
    /// agent's metadata baseline. `NotFound` when no live actor exists.
    pub async fn acknowledge_head_canonical_compaction_finalization(
        &self,
        id: &SessionId,
        committed: meerkat_core::SessionHeadMetadataIdentity,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(
                SessionCommand::AcknowledgeHeadCanonicalCompactionFinalization {
                    committed,
                    reply_tx,
                },
            )
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(AgentError::InternalError(
                    "Session task dropped the reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn sync_session_from_durable_snapshot(
        &self,
        id: &SessionId,
        session: meerkat_core::Session,
    ) -> Result<(), SessionError> {
        #[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
        if self
            .fail_next_durable_sync
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            return Err(SessionError::Agent(AgentError::InternalError(
                "synthetic durable-session sync failure".to_string(),
            )));
        }
        if session.id() != id {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(format!(
                    "durable snapshot session id {} does not match live session {id}",
                    session.id()
                )),
            ));
        }
        session.validate_for_resume()?;
        let command_tx = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                Ok(sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?
                    .command_tx
                    .clone())
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::SyncSessionFromDurableSnapshot {
                session: Box::new(session),
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    pub async fn apply_runtime_turn(
        &self,
        id: &SessionId,
        run_id: RunId,
        req: StartTurnRequest,
        boundary: RunApplyBoundary,
        contributing_input_ids: Vec<InputId>,
    ) -> Result<CoreApplyOutput, SessionError> {
        Self::require_runtime_execution_kind_stamp(&req)?;
        // An ephemeral session keeps no provisional tail, so it never
        // carries a resume receipt: a resumed dispatch here is refused.
        let run_context = RuntimeTurnRunContext {
            run_id: Some(run_id.clone()),
            run_start_input_ids: contributing_input_ids.clone(),
            resume_receipt: None,
            resume_interrupted_calls: None,
        };
        let execution = self
            .start_runtime_turn_execution(id, req, run_context)
            .await?;
        let (result, machine_terminal_failure) =
            execution.into_runtime_parts().map_err(|error| {
                SessionError::runtime_executor_stopped(format!(
                    "runtime terminal-witness projection failed after live mutation: {error}"
                ))
            })?;
        match result.map_err(SessionError::Agent) {
            Ok(run_result) => {
                self.build_runtime_output(
                    id,
                    run_id,
                    boundary,
                    contributing_input_ids,
                    Some(CoreApplyTerminal::RunResult(Box::new(run_result))),
                )
                .await
            }
            Err(SessionError::Agent(meerkat_core::error::AgentError::NoPendingBoundary)) => {
                let terminal = self.resolve_no_pending_boundary_terminal(id).await?;
                self.build_runtime_output(
                    id,
                    run_id,
                    boundary,
                    contributing_input_ids,
                    Some(terminal),
                )
                .await
            }
            Err(error) => {
                if let Some(error) = machine_terminal_failure {
                    self.build_runtime_output(
                        id,
                        run_id,
                        boundary,
                        contributing_input_ids,
                        Some(CoreApplyTerminal::MachineTerminalFailure { error }),
                    )
                    .await
                } else if let Some(terminal) = Self::callback_pending_terminal(&error) {
                    self.build_runtime_output(
                        id,
                        run_id,
                        boundary,
                        contributing_input_ids,
                        Some(terminal),
                    )
                    .await
                } else {
                    Err(error)
                }
            }
        }
    }

    pub(crate) async fn resolve_no_pending_boundary_terminal(
        &self,
        id: &SessionId,
    ) -> Result<CoreApplyTerminal, SessionError> {
        self.sessions
            .read(|sessions| -> Result<CoreApplyTerminal, SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                let terminal = {
                let mut slot = lock_turn_admission(&handle.turn_admission);
                slot.resolve_last_start_turn_public_terminal()
            }
            .map_err(|error| {
                SessionError::Agent(AgentError::InternalError(format!(
                    "generated turn authority did not confirm NoPendingBoundary terminal: {error}"
                )))
            })?;
                match terminal {
                    StartTurnPublicTerminal::NoPendingBoundary => {
                        Ok(CoreApplyTerminal::NoPendingBoundary)
                    }
                }
            })
            .await
    }

    fn require_runtime_execution_kind_stamp(req: &StartTurnRequest) -> Result<(), SessionError> {
        if req
            .runtime
            .turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.execution_kind)
            .is_some()
        {
            return Ok(());
        }

        Err(SessionError::Agent(
            meerkat_core::error::AgentError::InternalError(
                "runtime_execution_kind not set: runtime-backed turn did not stamp RuntimeTurnMetadata.execution_kind"
                    .to_string(),
            ),
        ))
    }

    pub async fn acquire_runtime_context_admission(
        &self,
        id: &SessionId,
    ) -> Result<RuntimeContextAdmissionGuard, SessionError> {
        self.sessions
            .read(
                |sessions| -> Result<RuntimeContextAdmissionGuard, SessionError> {
                    let handle = sessions
                        .get(id)
                        .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                    self.acquire_runtime_context_admission_for_handle(id, handle)
                },
            )
            .await
    }

    pub async fn join_active_runtime_context_admission(
        &self,
        id: &SessionId,
    ) -> Result<Option<RuntimeContextAdmissionGuard>, SessionError> {
        self.sessions
            .read(
                |sessions| -> Result<Option<RuntimeContextAdmissionGuard>, SessionError> {
                    let handle = sessions
                        .get(id)
                        .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                    Ok(try_join_active_capacity_lease(Arc::clone(
                        &handle.active_capacity_lease,
                    )))
                },
            )
            .await
    }

    #[cfg(feature = "session-store")]
    pub(crate) async fn acquire_runtime_capacity_admission(
        &self,
    ) -> Result<RuntimeContextAdmissionGuard, SessionError> {
        let active_permit = self.try_acquire_active_permit()?;
        Ok(RuntimeContextAdmissionGuard {
            active_capacity_lease: None,
            active_permit,
        })
    }

    pub(crate) async fn start_runtime_turn_execution(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
        run_context: RuntimeTurnRunContext,
    ) -> Result<SessionTurnExecutionOutcome, SessionError> {
        self.start_turn_execution_with_admission_recovering_not_found(
            id,
            req,
            None,
            None,
            None,
            run_context,
        )
        .await
        .map_err(|(error, _admission)| error)
    }

    #[cfg(feature = "session-store")]
    pub(crate) async fn start_runtime_turn_execution_with_admission_recovering_not_found(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
        admission: RuntimeContextAdmissionGuard,
        run_context: RuntimeTurnRunContext,
    ) -> Result<SessionTurnExecutionOutcome, (SessionError, Option<RuntimeContextAdmissionGuard>)>
    {
        self.start_turn_execution_with_admission_recovering_not_found(
            id,
            req,
            Some(admission),
            None,
            None,
            run_context,
        )
        .await
    }

    async fn start_turn_with_admission(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
        reserved_admission: Option<RuntimeContextAdmissionGuard>,
    ) -> Result<RunResult, SessionError> {
        self.start_turn_with_admission_recovering_not_found(id, req, reserved_admission)
            .await
            .map_err(|(error, _admission)| error)
    }

    /// Execute a turn while the caller owns this session's stable outer
    /// turn-finalization boundary.
    pub async fn start_turn_under_runtime_turn_finalization_boundary(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
    ) -> Result<RunResult, SessionError> {
        self.start_turn_with_admission(id, req, None).await
    }

    async fn start_turn_with_admission_recovering_not_found(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
        mut reserved_admission: Option<RuntimeContextAdmissionGuard>,
    ) -> Result<RunResult, (SessionError, Option<RuntimeContextAdmissionGuard>)> {
        let outcome = self
            .start_turn_execution_with_admission_recovering_not_found(
                id,
                req,
                reserved_admission.take(),
                None,
                None,
                RuntimeTurnRunContext::default(),
            )
            .await?;
        outcome
            .into_public_result()
            .map_err(|error| (SessionError::Agent(error), None))
    }

    #[allow(
        clippy::result_large_err,
        reason = "its session-map closure answers with the typed session error and the \
                  reserved admission guard, the pair this function returns so its caller \
                  gets the admission back"
    )]
    async fn start_turn_execution_with_admission_recovering_not_found(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
        mut reserved_admission: Option<RuntimeContextAdmissionGuard>,
        mut preclaimed_turn: Option<StartTurnAdmissionClaim>,
        admission_notification: Option<oneshot::Sender<()>>,
        run_context: RuntimeTurnRunContext,
    ) -> Result<SessionTurnExecutionOutcome, (SessionError, Option<RuntimeContextAdmissionGuard>)>
    {
        let (result_tx, result_rx) = oneshot::channel();

        let prompt: meerkat_core::types::ContentInput = req.prompt.clone();

        // Phase 1: observe the actor and its identity with the map held only
        // for the synchronous read (see `SessionTable`).
        let observed = self
            .sessions
            .with_handle(id, |handle| {
                if preclaimed_turn
                    .as_ref()
                    .is_some_and(|claim| !claim.belongs_to(handle))
                {
                    return None;
                }
                Some((
                    handle.actor_witness.clone(),
                    handle.llm_identity_rx.borrow().clone(),
                ))
            })
            .await
            .flatten();
        let Some((actor_witness, identity)) = observed else {
            return Err((
                SessionError::NotFound { id: id.clone() },
                reserved_admission.take(),
            ));
        };

        // Phase 2: model-catalog validation runs with the map released.
        if preclaimed_turn
            .as_ref()
            .is_none_or(|claim| claim.requires_prompt_validation(&identity))
        {
            self.validate_prompt_video_input(&prompt, &identity)
                .await
                .map_err(|error| (error, None))?;
        }

        // Phase 3: claim admission and build the command against the same
        // actor allocation, again under a synchronous map read.
        let (command_tx, command, turn_claim) = self
            .sessions
            .read(
                |sessions| -> Result<_, (SessionError, Option<RuntimeContextAdmissionGuard>)> {
                    let Some(handle) = sessions
                        .get(id)
                        .filter(|handle| actor_witness.is_handle(handle))
                    else {
                        return Err((
                            SessionError::NotFound { id: id.clone() },
                            reserved_admission.take(),
                        ));
                    };

                    // Atomic busy check via compare-and-swap. This is the single
                    // point of admission — if two callers race, exactly one wins.
                    let turn_claim = match preclaimed_turn.take() {
                        Some(claim) => claim,
                        None => Self::claim_start_turn(id, handle, Some(identity))
                            .map_err(|error| refused_turn_claim(error, &mut reserved_admission))?,
                    };

                    let mut system_messages = req
                        .runtime
                        .turn_metadata
                        .as_ref()
                        .map(|metadata| metadata.system_prompts.clone())
                        .unwrap_or_default();
                    // Runtime metadata is assembled by upstream ordered contributors;
                    // the explicit StartTurn field is the final System append at this
                    // same boundary. Preserve duplicates and exact content.
                    system_messages.extend(req.system_prompt);

                    let active_admission = if let Some(admission) = reserved_admission.take() {
                        admission
                    } else {
                        self.acquire_runtime_context_admission_for_handle(id, handle)
                            .map_err(|err| (err, None))?
                    };

                    let command = SessionCommand::StartTurn {
                        prompt,
                        system_messages,
                        injected_context: req.injected_context,
                        runtime: Box::new(req.runtime),
                        run_context: Box::new(run_context),
                        event_tx: req.event_tx,
                        result_tx,
                        active_admission: Some(active_admission),
                    };
                    Ok((handle.command_tx.clone(), command, turn_claim))
                },
            )
            .await?;

        // Phase 4: hand the command to the actor with the map released.
        if command_tx.send(command).await.is_err() {
            // Dropping the rejected command drops its admission guard; the
            // final lease release settles staged-restore vs capacity
            // release through the registry-owned promotion status. The
            // turn-claim guard separately restores Admitted -> Idle.
            return Err((
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                )),
                None,
            ));
        }
        turn_claim.transfer_to_session_task();
        if let Some(admission_notification) = admission_notification {
            let _ = admission_notification.send(());
        }

        let result = result_rx.await.map_err(|_| {
            (
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped the result channel".to_string(),
                )),
                None,
            )
        })?;

        Ok(result)
    }

    /// Run an ordinary standalone turn, acknowledging only after generated
    /// admission and command handoff have transferred execution to the actor.
    /// The returned future still owns the turn-finalization boundary through
    /// terminal completion; an admission observer is not its cancellation owner.
    pub async fn start_turn_with_admission_notification(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
        admission_notification: Option<oneshot::Sender<()>>,
    ) -> Result<RunResult, SessionError> {
        // Observe, validate with the map released, then claim against the
        // same actor allocation (see `SessionTable`).
        let (actor_witness, identity) = self
            .sessions
            .with_handle(id, |handle| {
                (
                    handle.actor_witness.clone(),
                    handle.llm_identity_rx.borrow().clone(),
                )
            })
            .await
            .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
        self.validate_prompt_video_input(&req.prompt, &identity)
            .await?;
        let preclaimed_turn = self
            .sessions
            .read(|sessions| {
                let handle = sessions
                    .get(id)
                    .filter(|handle| actor_witness.is_handle(handle))
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                Self::claim_start_turn(id, handle, Some(identity))
            })
            .await?;
        let _turn_finalization_guard = self.acquire_runtime_turn_finalization_guard(id).await;
        self.start_turn_execution_with_admission_recovering_not_found(
            id,
            req,
            None,
            Some(preclaimed_turn),
            admission_notification,
            RuntimeTurnRunContext::default(),
        )
        .await
        .map_err(|(error, _admission)| error)?
        .into_public_result()
        .map_err(SessionError::Agent)
    }

    /// Clone one session's command sender without retaining the service-wide
    /// session map.
    ///
    /// The session actor serves no commands while a turn runs, so a caller
    /// that awaits an actor reply can wait for a whole turn. Holding the map's
    /// read guard across that wait parks every later writer (a new session's
    /// insert, archive) and, because the lock is fair, every later reader of
    /// any session behind it. Every actor round trip therefore takes the
    /// sender here and talks to the actor with the map released.
    async fn session_command_tx(
        &self,
        id: &SessionId,
    ) -> Result<mpsc::Sender<SessionCommand>, SessionError> {
        self.sessions
            .with_handle(id, |handle| handle.command_tx.clone())
            .await
            .ok_or_else(|| SessionError::NotFound { id: id.clone() })
    }

    /// Get the event injector for a session, if available.
    ///
    /// Returns `None` if the session doesn't exist, has no comms runtime,
    /// or the comms runtime doesn't support event injection.
    pub async fn event_injector(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn meerkat_core::EventInjector>> {
        self.sessions
            .read(|sessions| -> Option<Arc<dyn meerkat_core::EventInjector>> {
                sessions
                    .get(session_id)
                    .and_then(|h| h.event_injector.clone())
            })
            .await
    }

    #[doc(hidden)]
    pub async fn interaction_event_injector(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn meerkat_core::event_injector::SubscribableInjector>> {
        self.sessions
            .read(
                |sessions| -> Option<Arc<dyn meerkat_core::event_injector::SubscribableInjector>> {
                    sessions
                        .get(session_id)
                        .and_then(|h| h.interaction_event_injector.clone())
                },
            )
            .await
    }

    /// Get shared system-context control state for a session, if available.
    pub async fn transient_turn_context_state(
        &self,
        session_id: &SessionId,
    ) -> Option<meerkat_core::TransientTurnContextStateHandle> {
        self.sessions
            .read(
                |sessions| -> Option<meerkat_core::TransientTurnContextStateHandle> {
                    sessions
                        .get(session_id)
                        .map(|h| h.transient_turn_context_state.clone())
                },
            )
            .await
    }

    /// Query the actual selected client of this exact actor during setup.
    ///
    /// This is a command to the owning actor, not a cached identity lookup.
    /// It is intended for first/recovered governed setup before accepting its
    /// input. An active actor serves commands only after its current turn;
    /// callers must retain the returned pin, not repeat this query per call.
    pub async fn pin_controller_client_for_actor(
        &self,
        expected_actor: &LiveSessionActorWitness,
    ) -> Result<meerkat_core::ControllerModelClient, SessionError> {
        let id = expected_actor.session_id();
        let command_tx = self
            .sessions
            .read(|sessions| {
                sessions
                    .get(id)
                    .filter(|handle| expected_actor.is_handle(handle) && expected_actor.is_live())
                    .map(|handle| handle.command_tx.clone())
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })
            })
            .await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::PinControllerClient {
                expected_actor: expected_actor.clone(),
                reply_tx,
            })
            .await
            .map_err(|_| SessionError::NotFound { id: id.clone() })?;
        let controller = reply_rx
            .await
            .map_err(|_| SessionError::NotFound { id: id.clone() })?
            .map_err(SessionError::Agent)?;
        if !expected_actor.is_live() {
            return Err(SessionError::NotFound { id: id.clone() });
        }
        Ok(controller)
    }

    /// [`Self::pin_controller_client_for_actor`] for a caller that must not
    /// wait behind a turn: the session's turn finalization boundary is only
    /// tried, never waited for. A held boundary answers
    /// [`TryPinControllerError::TurnBoundaryHeld`] at once and nothing is
    /// asked of the actor. Under the boundary the actor is between turns, so
    /// it answers the pin command at once. The boundary is released before
    /// this returns; the caller retains the returned pin.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn try_pin_controller_client_for_actor(
        &self,
        expected_actor: &LiveSessionActorWitness,
    ) -> Result<meerkat_core::ControllerModelClient, TryPinControllerError> {
        let Ok(_turn_finalization_guard) = self
            .turn_finalization_gate_for_session(expected_actor.session_id())
            .await
            .try_lock_owned()
        else {
            return Err(TryPinControllerError::TurnBoundaryHeld);
        };
        self.pin_controller_client_for_actor(expected_actor)
            .await
            .map_err(TryPinControllerError::Session)
    }

    /// Attach one reviewed MCP server to the exact live actor's own router.
    /// The actor runs it between turns; another or a retired actor refuses
    /// as not current.
    pub async fn attach_live_mcp_server_for_actor(
        &self,
        expected_actor: &LiveSessionActorWitness,
        attachment: meerkat_core::mcp_attachment::LiveMcpAttachment,
    ) -> Result<
        meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
        meerkat_core::mcp_attachment::LiveMcpAttachError,
    > {
        self.send_mcp_command(expected_actor, |reply_tx| SessionCommand::AttachMcpServer {
            expected_actor: expected_actor.clone(),
            attachment: Box::new(attachment),
            reply_tx,
        })
        .await
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn retire_live_mcp_server_for_actor(
        &self,
        expected_actor: &LiveSessionActorWitness,
        attempt: meerkat_core::mcp_attachment::McpAttachmentAttempt,
    ) -> Result<(), meerkat_core::mcp_attachment::LiveMcpAttachError> {
        self.send_mcp_command(expected_actor, |reply_tx| SessionCommand::RetireMcpServer {
            expected_actor: expected_actor.clone(),
            attempt,
            reply_tx,
        })
        .await
    }

    async fn send_mcp_command<T>(
        &self,
        expected_actor: &LiveSessionActorWitness,
        command: impl FnOnce(
            oneshot::Sender<Result<T, meerkat_core::mcp_attachment::LiveMcpAttachError>>,
        ) -> SessionCommand,
    ) -> Result<T, meerkat_core::mcp_attachment::LiveMcpAttachError> {
        use meerkat_core::mcp_attachment::{LiveMcpAttachError, McpAttachmentRefusal};
        let not_current = || LiveMcpAttachError::Refused(McpAttachmentRefusal::NotCurrent);
        let id = expected_actor.session_id();
        let command_tx = self
            .sessions
            .read(|sessions| {
                sessions
                    .get(id)
                    .filter(|handle| expected_actor.is_handle(handle) && expected_actor.is_live())
                    .map(|handle| handle.command_tx.clone())
            })
            .await
            .ok_or_else(not_current)?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(command(reply_tx))
            .await
            .map_err(|_| not_current())?;
        reply_rx.await.map_err(|_| not_current())?
    }

    /// Get the current live durable LLM identity for a session.
    pub async fn live_session_llm_identity(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionLlmIdentity, SessionError> {
        self.sessions
            .read(|sessions| -> Result<SessionLlmIdentity, SessionError> {
                let handle = sessions
                    .get(session_id)
                    .ok_or_else(|| SessionError::NotFound {
                        id: session_id.clone(),
                    })?;
                Ok(handle.llm_identity_rx.borrow().clone())
            })
            .await
    }

    /// Get the comms runtime for a session, if available.
    pub async fn comms_runtime(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn meerkat_core::agent::CommsRuntime>> {
        self.sessions
            .read(
                |sessions| -> Option<Arc<dyn meerkat_core::agent::CommsRuntime>> {
                    sessions
                        .get(session_id)
                        .and_then(|h| h.comms_runtime.clone())
                },
            )
            .await
    }

    pub async fn send_comms(
        &self,
        session_id: &SessionId,
        command: meerkat_core::CommsCommand,
    ) -> Option<Result<meerkat_core::SendReceipt, meerkat_core::SendError>> {
        let sender = self
            .sessions
            .read(|sessions| {
                sessions
                    .get(session_id)
                    .and_then(|handle| handle.observed_comms_sender.clone())
            })
            .await?;
        Some(sender.send(command).await)
    }

    /// Wait for a session to be registered.
    ///
    /// Returns when the next session handle is stored. Used by CLI `--stdin`
    /// to wait for the session to become available before starting the stdin reader.
    pub async fn wait_session_registered(&self) {
        self.session_registered.notified().await;
    }

    /// Shut down all sessions on a legacy best-effort basis.
    ///
    /// Authorization failures are logged and the affected live handles remain
    /// registered. Call [`Self::try_shutdown`] when shutdown failure must be
    /// propagated to the caller.
    pub async fn shutdown(&self) {
        if let Err(error) = self.try_shutdown().await {
            tracing::error!(%error, "best-effort session service shutdown was incomplete");
        }
    }

    /// Shut down all sessions, returning the first typed authorization failure.
    ///
    /// Every session is attempted. Handles whose generated teardown authority
    /// rejects shutdown remain registered for a later retry.
    pub async fn try_shutdown(&self) -> Result<(), SessionError> {
        self.drain_tool_applications_for_shutdown().await?;
        let (handles, first_error) = self
            .sessions
            .write(|sessions| {
                let pending = std::mem::take(&mut *sessions);
                let mut handles = Vec::with_capacity(pending.len());
                let mut first_error = None;
                for (session_id, handle) in pending {
                    match Self::request_live_session_handle_shutdown(&session_id, &handle) {
                        Ok(projection) => {
                            handle.revoke_actor();
                            handles.push((session_id, handle, projection));
                        }
                        Err(error) => {
                            tracing::error!(
                                %error,
                                %session_id,
                                "session service shutdown could not authorize exact actor teardown"
                            );
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                            sessions.insert(session_id, handle);
                        }
                    }
                }
                (handles, first_error)
            })
            .await;
        for (session_id, handle, projection) in handles {
            self.shutdown_removed_live_session_handle(&session_id, handle, projection);
        }
        // Shutdown is terminal: it returns only once every removed actor has
        // finished its last durable write and released its hosting claim, so a
        // successor owner can take the sessions.
        #[cfg(not(target_arch = "wasm32"))]
        self.await_all_removed_actor_exits().await;
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// The skills the build of this live session's agent asked for and left
    /// out, for the surface that answers for that build.
    ///
    /// The build reports each with a `skill_resolution_failed` event; this
    /// is the same list for a caller that reads an answer and not the event
    /// stream. The answering turn is the first turn after the build that
    /// ends with a run result: a turn that ends in an error, a pending
    /// callback or an interrupt has no result to carry the list and does
    /// not use it up. The list holds from the build until a turn starts
    /// after the answering turn ended, so the answering turn's answer reads
    /// it and no later turn's answer does. A caller whose request entered
    /// as a runtime input reads
    /// [`Self::build_skill_resolution_failures_for_input`] instead, which
    /// does not depend on when it is read. Empty for a session that is not
    /// live.
    pub async fn build_skill_resolution_failures(
        &self,
        id: &SessionId,
    ) -> Vec<meerkat_core::SkillResolutionFailure> {
        self.sessions
            .with_handle(id, |session| {
                lock_build_report(&session.build_report).skill_resolution_failures()
            })
            .await
            .unwrap_or_default()
    }

    /// [`Self::build_skill_resolution_failures`] for the request whose
    /// runtime input is `input_id`: the list when the answering turn (the
    /// first turn after the build that ended with a run result) applied
    /// that input at its start, and empty for every other input, whenever
    /// it is read while the session is live. Each request the answering
    /// turn applied at its start reads the list, and a request a later turn
    /// applied reads none, although that later turn may have started before
    /// the answering turn's answer was written. An input a run takes after
    /// its start is not counted: its request reads none.
    pub async fn build_skill_resolution_failures_for_input(
        &self,
        id: &SessionId,
        input_id: &InputId,
    ) -> Vec<meerkat_core::SkillResolutionFailure> {
        self.sessions
            .with_handle(id, |session| {
                lock_build_report(&session.build_report)
                    .skill_resolution_failures_for_input(input_id)
            })
            .await
            .unwrap_or_default()
    }

    /// [`Self::build_skill_resolution_failures`] for an answer written for
    /// the build itself and not for a turn: a create that answers when its
    /// session is built, while its first turn runs on. An answer that names
    /// a skill settles what the build owes: no turn's answer carries the
    /// list after it, also when the turn that is running ends without a run
    /// result. Call it only for an answer that writes the list.
    pub async fn settle_build_skill_resolution_failures(
        &self,
        id: &SessionId,
    ) -> Vec<meerkat_core::SkillResolutionFailure> {
        self.sessions
            .with_handle(id, |session| {
                lock_build_report(&session.build_report).answered_for_the_build()
            })
            .await
            .unwrap_or_default()
    }

    /// Publish what the build of this live session queued on its event
    /// channel, for a create made with [`BuildEventPublication::ByCaller`].
    /// Returns once the session's stream has it. A session that is not
    /// live, or whose actor is exiting, publishes nothing; a session whose
    /// first turn already started published it at that turn's start.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn publish_build_events(&self, id: &SessionId) {
        // The map is released before the actor round trip; see
        // `session_command_tx`.
        let command_tx = self
            .sessions
            .with_handle(id, |session| session.command_tx.clone())
            .await;
        let Some(command_tx) = command_tx else {
            return;
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        if command_tx
            .send(SessionCommand::PublishBuildEvents { reply_tx })
            .await
            .is_err()
        {
            return;
        }
        let _ = reply_rx.await;
    }

    /// Subscribe to session-wide events.
    ///
    /// This stream is available as soon as the session is registered and emits
    /// all agent events produced by the session task, regardless of which
    /// interaction triggered them. If this bounded subscriber falls behind,
    /// it emits an explicit `StreamTruncated(StreamLagged)` marker before
    /// continuing with retained events; it never silently skips the gap.
    pub async fn subscribe_session_events(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::comms::EventStream, meerkat_core::comms::StreamError> {
        self.sessions
            .read(|sessions| -> Result<meerkat_core::comms::EventStream, meerkat_core::comms::StreamError> {
            let handle = sessions
                .get(id)
                .ok_or_else(|| meerkat_core::comms::StreamError::NotFound(format!("session {id}")))?;
            handle
                .event_journal
                .subscribe(meerkat_core::comms::SessionEventCursor::Live)
            })
            .await
    }

    /// Subscribe to session-wide events starting at a typed cursor.
    ///
    /// Each actor incarnation retains a bounded window of its latest envelopes
    /// ([`Self::set_session_event_replay_limits`]; by default 1024 envelopes
    /// and 4 MiB), so a subscriber that attaches after a freshly created or
    /// restored actor already started its first run still observes that run
    /// from its first event with [`meerkat_core::comms::SessionEventCursor::Earliest`].
    /// Replay and live delivery are captured atomically with respect to
    /// publication; a position older than the retained window yields a typed
    /// `StreamTruncated(StreamLagged)` marker before the first retained event,
    /// and a sequence the session has not published is rejected as
    /// [`meerkat_core::comms::SessionEventCursorRejection::AheadOfTail`].
    pub async fn subscribe_session_events_from(
        &self,
        id: &SessionId,
        cursor: meerkat_core::comms::SessionEventCursor,
    ) -> Result<meerkat_core::comms::SessionEventSubscription, meerkat_core::comms::StreamError>
    {
        self.subscribe_live_actor_session_events_from(id, cursor)
            .await
            .map(|subscription| {
                meerkat_core::comms::SessionEventSubscription::new(
                    Some(subscription.epoch),
                    subscription.stream,
                )
            })
    }

    /// [`Self::subscribe_session_events_from`], also returning the exact live
    /// actor incarnation the stream belongs to.
    ///
    /// The witness and the stream are captured under the same registry read,
    /// so the stream is that incarnation's for its whole life: it ends when
    /// that actor ends, and the witness is revoked before the actor is
    /// removed or replaced. Hosts use it to order a predecessor's remaining
    /// events before a successor's.
    pub async fn subscribe_live_actor_session_events_from(
        &self,
        id: &SessionId,
        cursor: meerkat_core::comms::SessionEventCursor,
    ) -> Result<LiveActorEventSubscription, meerkat_core::comms::StreamError> {
        self.sessions
            .read(
                |sessions| -> Result<LiveActorEventSubscription, meerkat_core::comms::StreamError> {
                    let handle = sessions.get(id).ok_or_else(|| {
                        meerkat_core::comms::StreamError::NotFound(format!("session {id}"))
                    })?;
                    Ok(LiveActorEventSubscription {
                        actor: handle.actor_witness.clone(),
                        epoch: handle.event_journal.epoch(),
                        stream: handle.event_journal.subscribe(cursor)?,
                    })
                },
            )
            .await
    }

    /// Install the singular lossless event stream consumed by the persistent
    /// service's durable projector.
    ///
    /// This is deliberately not a general subscription API. Ordinary readers
    /// use the bounded broadcast stream above and receive typed truncation
    /// markers when they lag. The durable projector gets one dedicated MPSC
    /// queue so persistence never depends on broadcast retention and projector
    /// latency does not become part of live session execution ordering.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn install_lossless_event_projection_stream(
        &self,
        id: &SessionId,
    ) -> Result<LosslessEventProjectionStream, meerkat_core::comms::StreamError> {
        let slot = self
            .sessions
            .read(|sessions| -> Result<_, meerkat_core::comms::StreamError> {
                let handle = sessions.get(id).ok_or_else(|| {
                    meerkat_core::comms::StreamError::NotFound(format!("session {id}"))
                })?;
                Ok(Arc::clone(&handle.lossless_event_projection_tx))
            })
            .await?;

        let (tx, rx) = mpsc::unbounded_channel();
        let queued_events = Arc::new(AtomicUsize::new(0));
        let mut current = slot.lock().await;
        if current.as_ref().is_some_and(|sink| !sink.tx.is_closed()) {
            return Err(meerkat_core::comms::StreamError::Internal(format!(
                "lossless event projection stream already installed for session {id}"
            )));
        }
        *current = Some(Arc::new(LosslessEventProjectionSink::new(
            tx,
            queued_events,
        )));
        drop(current);

        Ok(Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })))
    }

    /// Wait until the session summary reflects a mutation newer than `after`.
    ///
    /// This is intentionally summary-backed rather than agent-event-backed:
    /// runtime-owned context-only appends mutate canonical session state but do
    /// not necessarily produce user-visible agent events. Callers that need an
    /// authoritative "session changed" witness, such as realtime projection
    /// refresh, should follow this mutation boundary instead of the event lane.
    pub async fn wait_for_session_mutation_after(
        &self,
        id: &SessionId,
        after: SystemTime,
    ) -> Result<SystemTime, meerkat_core::comms::StreamError> {
        let mut rx = self
            .sessions
            .with_handle(id, |handle| handle.summary_rx.clone())
            .await
            .ok_or_else(|| meerkat_core::comms::StreamError::NotFound(format!("session {id}")))?;

        loop {
            let current = rx.borrow().updated_at;
            if current > after {
                return Ok(current);
            }
            rx.changed()
                .await
                .map_err(|_| meerkat_core::comms::StreamError::Closed)?;
        }
    }

    /// Get a raw broadcast receiver for a session's events.
    ///
    /// Unlike [`Self::subscribe_session_events`] which returns an `EventStream`,
    /// this returns the raw `broadcast::Receiver` which supports synchronous
    /// `try_recv()` — useful for WASM where async polling with noop wakers
    /// doesn't work reliably.
    pub async fn subscribe_session_events_raw(
        &self,
        id: &SessionId,
    ) -> Result<
        tokio::sync::broadcast::Receiver<EventEnvelope<AgentEvent>>,
        meerkat_core::comms::StreamError,
    > {
        self.sessions
            .read(
                |sessions| -> Result<
                    tokio::sync::broadcast::Receiver<EventEnvelope<AgentEvent>>,
                    meerkat_core::comms::StreamError,
                > {
                    let handle = sessions.get(id).ok_or_else(|| {
                        meerkat_core::comms::StreamError::NotFound(format!("session {id}"))
                    })?;
                    Ok(handle.event_journal.subscribe_raw())
                },
            )
            .await
    }

    fn is_session_state_active(state: SessionState) -> bool {
        state.is_active
    }

    /// Whether a live session's actor runs a turn: its turn activity as the
    /// actor last published it, and `false` once the actor has gone (its
    /// command channel is closed), whatever it published last. What the
    /// persistent service's list and summary say of a session.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    fn handle_runs_a_turn(handle: &SessionHandle) -> bool {
        !handle.command_tx.is_closed() && handle.state_rx.borrow().is_active
    }

    /// Whether the live actor of session `id` runs a turn: `false` when no
    /// actor is registered for it. Read from memory.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn live_actor_runs_a_turn(&self, id: &SessionId) -> bool {
        self.sessions
            .with_handle(id, Self::handle_runs_a_turn)
            .await
            .unwrap_or(false)
    }

    /// The sessions whose live actor runs a turn, in one pass over the
    /// registry. Read from memory.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) async fn sessions_running_a_turn(&self) -> std::collections::HashSet<SessionId> {
        self.sessions
            .read(|sessions| {
                sessions
                    .iter()
                    .filter(|(_, handle)| Self::handle_runs_a_turn(handle))
                    .map(|(session_id, _)| session_id.clone())
                    .collect()
            })
            .await
    }

    fn claim_start_turn(
        id: &SessionId,
        handle: &SessionHandle,
        validated_identity: Option<SessionLlmIdentity>,
    ) -> Result<StartTurnAdmissionClaim, SessionError> {
        StartTurnAdmissionClaim::claim(id, handle, validated_identity)
    }

    fn request_start_turn(id: &SessionId, handle: &SessionHandle) -> Result<(), SessionError> {
        Self::claim_start_turn(id, handle, None)
            .map(StartTurnAdmissionClaim::transfer_to_session_task)
    }

    fn try_abort_admitted_turn(handle: &SessionHandle) {
        let projection = {
            let mut slot = lock_turn_admission(&handle.turn_admission);
            let phase = slot.abort_claim().ok();
            phase.map(|_| slot.projection())
        };
        if let Some(projection) = projection {
            handle.state_tx.send_replace(projection);
        }
    }
}

impl<B: SessionAgentBuilder + 'static> EphemeralSessionService<B> {
    pub(crate) async fn create_session_with_admission(
        &self,
        req: CreateSessionRequest,
        reserved_create_admission: Option<RuntimeContextAdmissionGuard>,
    ) -> Result<RunResult, SessionError> {
        self.create_session_with_admission_and_witness(req, reserved_create_admission, None)
            .await
            .map(|(result, _witness)| result)
    }

    /// Create an actor and return its exact registry witness in the same
    /// future completion as the public result.  The witness is minted before
    /// registry insertion and no suspension occurs between successful
    /// insertion and the deferred-create return, allowing an outer lifecycle
    /// transaction to publish exact cleanup authority without a sampling gap.
    #[doc(hidden)]
    pub async fn create_session_with_admission_and_witness(
        &self,
        req: CreateSessionRequest,
        reserved_create_admission: Option<RuntimeContextAdmissionGuard>,
        actor_witness_slot: Option<&LiveSessionActorWitnessSlot>,
    ) -> Result<(RunResult, LiveSessionActorWitness), SessionError> {
        let origin = ActorMintOrigin::from_request(&req);
        self.create_session_with_origin(
            req,
            reserved_create_admission,
            actor_witness_slot,
            origin,
            BuildEventPublication::AtBuildEnd,
        )
        .await
    }

    pub(crate) async fn create_session_with_origin(
        &self,
        mut req: CreateSessionRequest,
        reserved_create_admission: Option<RuntimeContextAdmissionGuard>,
        actor_witness_slot: Option<&LiveSessionActorWitnessSlot>,
        origin: ActorMintOrigin,
        build_event_publication: BuildEventPublication,
    ) -> Result<(RunResult, LiveSessionActorWitness), SessionError> {
        // Remove the one-shot carrier before any builder or reusable build
        // options can retain it. Deferred creation has no admitted first work.
        let initial_work_authorization = req
            .build
            .as_mut()
            .and_then(|build| build.initial_work_authorization.take());
        // The hosting intent moves into the task; reusable build options never
        // retain a claim.
        let hosting_intent = req
            .build
            .as_mut()
            .map(|build| std::mem::take(&mut build.hosting))
            .unwrap_or_default();
        if req.initial_turn == meerkat_core::service::InitialTurnPolicy::Defer
            && initial_work_authorization.is_some()
        {
            return Err(SessionError::Unsupported(
                "initial work authorization requires an eager turn; attach deferred work to its StartTurnRequest".to_string(),
            ));
        }
        let prompt = req.prompt.clone();
        let injected_context = req.injected_context.clone();
        let caller_event_tx = req.event_tx.clone();
        let defer_initial_turn =
            req.initial_turn == meerkat_core::service::InitialTurnPolicy::Defer;
        // Injected context is a first-turn submit-work fact; the deferred
        // create path has no first turn to attach it to and the deferred-turn
        // staging slot does not carry it. Fail closed rather than silently
        // dropping host-provided context.
        if defer_initial_turn && !injected_context.is_empty() {
            return Err(SessionError::Unsupported(
                "injected_context is not supported on a deferred session create; deliver it \
                 with the first turn's StartTurnRequest"
                    .to_string(),
            ));
        }
        // The labels a create names are the session's own. They are handed
        // to the build as the session's metadata entry under the labels
        // key, so the session's document holds them before its task starts
        // and every save carries them. A create that names none, or an
        // empty set, changes nothing of its build.
        let named_labels = req.labels.clone().filter(|labels| !labels.is_empty());
        if let Some(named) = named_labels.as_ref() {
            let entry = named
                .iter()
                .map(|(key, value)| (key.clone(), serde_json::Value::String(value.clone())))
                .collect();
            req.build
                .get_or_insert_with(Default::default)
                .initial_metadata_entries
                .insert(
                    crate::SESSION_LABELS_KEY.to_string(),
                    serde_json::Value::Object(entry),
                );
        }
        let resumed_session = req
            .build
            .as_ref()
            .and_then(|build| build.resume_session.as_ref());
        // Under a create that names no labels the session's are what its
        // build gives its document: the build's own entry under the labels
        // key when it carries one, and otherwise the labels of the stored
        // document it builds from. The live read answers the same.
        let builds_own_entry = req.build.as_ref().and_then(|build| {
            build
                .initial_metadata_entries
                .get(crate::SESSION_LABELS_KEY)
        });
        let labels = match (named_labels, builds_own_entry) {
            (Some(named), _) => named,
            (None, Some(entry)) => crate::labels_from_entry(entry),
            (None, None) => resumed_session
                .map(|session| crate::labels_from_metadata(session.metadata()))
                .unwrap_or_default(),
        };
        let resumed_session_id = resumed_session.map(|session| session.id().clone());
        let runtime_binding_session_id =
            req.build
                .as_ref()
                .and_then(|build| match &build.runtime_build_mode {
                    meerkat_core::RuntimeBuildMode::SessionOwned(bindings) => {
                        Some(bindings.session_id().clone())
                    }
                    meerkat_core::RuntimeBuildMode::StandaloneEphemeral => None,
                });
        if let (Some(resumed_session_id), Some(runtime_binding_session_id)) =
            (&resumed_session_id, &runtime_binding_session_id)
            && resumed_session_id != runtime_binding_session_id
        {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(format!(
                    "runtime binding session {runtime_binding_session_id} does not match resumed session {resumed_session_id}"
                )),
            ));
        }
        let expected_session_id = runtime_binding_session_id.or(resumed_session_id);
        let resumed_deferred_turn_state = resumed_session
            .map(meerkat_core::Session::try_deferred_turn_state)
            .transpose()
            .map_err(|err| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "generated deferred-turn authority rejected session creation restore: {err}"
                )))
            })?
            .flatten();
        let mut deferred_turn_state = resumed_deferred_turn_state.clone().unwrap_or_default();
        let resumed_session_is_deferred_template =
            resumed_session.is_some_and(meerkat_core::Session::is_deferred_template);
        if let Some(blob_store) = req
            .build
            .as_ref()
            .and_then(|build| build.blob_store_override.clone())
        {
            hydrate_deferred_turn_state(
                blob_store.as_ref(),
                &mut deferred_turn_state,
                // Session creation hydrates blobs that were just externalized;
                // a missing blob here is a hard fault, not evicted history.
                MissingBlobBehavior::Error,
            )
            .await
            .map_err(|err| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "failed to hydrate deferred-turn state during session creation: {err}"
                )))
            })?;
        }
        if defer_initial_turn && (resumed_session.is_none() || resumed_session_is_deferred_template)
        {
            deferred_turn_state.mark_initial_turn_pending();
        }
        if defer_initial_turn && req.deferred_prompt_policy == DeferredPromptPolicy::Stage {
            deferred_turn_state.stage_initial_prompt(prompt.clone(), SystemTime::now());
        }
        let deferred_turn_state = Arc::new(std::sync::Mutex::new(deferred_turn_state));

        let create_capacity_permit = match reserved_create_admission {
            Some(admission) => admission.into_create_session_permit(),
            None => self.try_acquire_active_permit()?,
        };

        // Create the permanent event channel for this session.
        let (agent_event_tx, mut agent_event_rx) =
            mpsc::channel::<AgentEvent>(EVENT_CHANNEL_CAPACITY);

        // Build the agent
        // The agent takes exclusive ownership of the request's tool
        // dispatchers so session-time binding reaches them.
        let mut req = req;
        // The member the build states this session to be, read before the
        // builder takes the request.
        let stated_member = req
            .build
            .as_ref()
            .and_then(|build| build.mob_member_binding.clone());
        let agent = self
            .builder
            .build_agent_taking_tools(&mut req, agent_event_tx.clone())
            .await?;
        // The built agent now owns the restored session. Holding the request's
        // copy through an eager first turn would make its append copy the
        // entire transcript. Keep the other options for initial turn metadata.
        if let Some(build) = req.build.as_mut() {
            build.resume_session = None;
        }
        // The restrictions the build actually resolved (a resumed session's
        // restored launch policy and ceiling included), from the agent's own
        // session before it moves into its task.
        let session_id = agent.session_id();
        let snapshot = agent.session_clone();
        let allocation_at_insert = origin.for_registration(&session_id, &snapshot);
        let built_as_member = built_as_member(&session_id, stated_member, &snapshot);
        let tool_restrictions = Arc::new(InstalledToolRestrictions::capture(&session_id, snapshot));
        let llm_identity = agent
            .durable_llm_identity()
            .ok_or_else(|| Self::missing_durable_llm_identity_error("session creation"))?;
        self.validate_prompt_video_input(&prompt, &llm_identity)
            .await?;
        if let Some(expected_session_id) = expected_session_id.as_ref()
            && expected_session_id != &session_id
        {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(format!(
                    "built agent session {session_id} does not match requested session {expected_session_id}"
                )),
            ));
        }
        // #1813: no actor without its runtime owner's hosting claim. The claim
        // moves into the session task below.
        let hosting_claim = hosting_intent.resolve(&session_id)?;
        let created_at = SystemTime::now();
        let transient_turn_context_state = agent.transient_turn_context_state();
        let actor_witness =
            LiveSessionActorWitness::new(session_id.clone(), transient_turn_context_state.clone());
        let turn_admission_slot = TurnAdmissionSlot::new();
        let initial_session_state = turn_admission_slot.projection();
        let turn_admission = Arc::new(std::sync::Mutex::new(turn_admission_slot));
        let active_capacity_lease =
            Arc::new(std::sync::Mutex::new(SessionActiveCapacityLease::default()));
        // Deferred sessions hand the reserved capacity permit to the registry
        // (recorded below, once the handle is stored): the registry owns
        // staged-permit custody, there is no handle-side permit slot. Eager
        // sessions thread the permit into the active-capacity lease.
        let (eager_active_admission, staged_create_permit) = if defer_initial_turn {
            (None, Some(create_capacity_permit))
        } else {
            (
                Some(acquire_active_capacity_lease(
                    Arc::clone(&active_capacity_lease),
                    create_capacity_permit,
                    None,
                )),
                None,
            )
        };

        // Extract the event injector before the agent moves into its task.
        let event_injector = agent.event_injector();
        let interaction_event_injector = agent.interaction_event_injector();
        let comms_runtime = agent.comms_runtime();
        let observed_comms_sender = agent.observed_comms_sender();
        let cancel_after_boundary_handle = agent.cancel_after_boundary_handle();
        let turn_state_handle = agent.turn_state_handle();
        agent.publish_idle_tool_application_observations();
        let tool_application_observation_reader = agent.tool_application_observation_reader();
        let tool_application_executor = agent.tool_application_executor();
        let tool_application_custody = Arc::new(ToolApplicationCustody::default());
        // W2-E: capture the session-context DSL handle so the session task
        // can fire `AdvanceSessionContext` on every summary-publish site.
        let session_context = agent.session_context_handle();
        // Create session task channels
        let (command_tx, command_rx) = mpsc::channel::<SessionCommand>(COMMAND_CHANNEL_CAPACITY);
        let archive_snapshot_gate = ArchiveSnapshotGate::open();
        let (state_tx, state_rx) = watch::channel(initial_session_state);
        let state_tx_handle = state_tx.clone();
        // Seed the summary from the built agent's session, so a resumed or
        // forked session reports its committed transcript and usage from the
        // actor's birth: the watch is otherwise only published at turn end,
        // durable sync and a few commands, and a read during the first turn
        // would report no preview and zero tokens. `updated_at` stays the
        // actor's creation time, as before: it is the mutation clock
        // `wait_for_session_mutation_after` follows.
        let initial_summary = agent.snapshot();
        let (summary_tx, summary_rx) = watch::channel(SessionSummaryCache {
            updated_at: created_at,
            message_count: initial_summary.message_count,
            total_tokens: initial_summary.total_tokens,
            usage: initial_summary.usage,
            last_assistant_text: initial_summary.last_assistant_text,
        });
        let (llm_identity_tx, llm_identity_rx) = watch::channel(llm_identity);
        let (transcript_authority_tx, transcript_authority_rx) = watch::channel(
            agent
                .session_transcript_authority()
                .map(|snapshot| snapshot.bind_actor_generation(0))
                .map_err(|error| error.to_string()),
        );
        let (visible_tool_defs_tx, visible_tool_defs_rx) =
            watch::channel(agent.visible_tool_defs_shared());
        let event_journal = SessionEventJournal::install(
            session_id.clone(),
            self.session_event_line(&session_id).await,
            self.session_event_replay_limits(),
        );
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        let lossless_event_projection_tx = Arc::new(tokio::sync::Mutex::new(None));
        // What the build queued on the session's channel (a preloaded skill
        // it left out) is published now, outside a turn, so the session's
        // stream has it although the session may never run a turn. The
        // first turn's own sink and answers still receive it: the report
        // keeps it for them. Nothing here suspends, and no reader exists
        // before the session is registered below.
        let build_report = SharedBuildReport::default();
        match build_event_publication {
            BuildEventPublication::AtBuildEnd => {
                let source = EventSourceIdentity::session(session_id.clone());
                let mut report = lock_build_report(&build_report);
                while let Ok(event) = agent_event_rx.try_recv() {
                    let envelope = stamp_event_envelope(&event_journal.line, &source, event);
                    report.published_outside_a_turn(&envelope, PublishedOutsideATurn::ForTheBuild);
                    event_journal.publish(Arc::new(envelope));
                }
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            BuildEventPublication::ByCaller => {}
        }
        let interrupt_notify = Arc::new(tokio::sync::Notify::new());
        let shutdown_notify = Arc::new(tokio::sync::Notify::new());

        // Spawn the session task using the platform-appropriate task API, on
        // the runtime this call runs on.
        #[cfg(not(target_arch = "wasm32"))]
        let actor_runtime = SessionTaskRuntime::current();
        #[cfg(not(target_arch = "wasm32"))]
        let make_session_task = || {
            session_task(
                agent,
                session_id.clone(),
                agent_event_tx,
                agent_event_rx,
                command_rx,
                Arc::clone(&deferred_turn_state),
                SessionTaskControl {
                    actor_witness: actor_witness.clone(),
                    _hosting_claim: hosting_claim,
                    state_tx,
                    summary_tx,
                    transcript_authority_tx,
                    visible_tool_defs_tx,
                    llm_identity_tx,
                    turn_admission: Arc::clone(&turn_admission),
                    interrupt_notify: interrupt_notify.clone(),
                    shutdown_notify: Arc::clone(&shutdown_notify),
                    event_journal: Arc::clone(&event_journal),
                    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
                    lossless_event_projection_tx: Arc::clone(&lossless_event_projection_tx),
                    build_report: Arc::clone(&build_report),
                    session_context: session_context.clone(),
                    archive_snapshot_gate: Arc::clone(&archive_snapshot_gate),
                },
            )
        };
        // The task that runs every turn of the session is built in its own
        // frame and boxed before the spawn. That keeps the future out of the
        // two frames that held it whole: this creating frame, which now keeps
        // only the task's arguments, and the entry frame of `tokio::spawn`,
        // which takes its future by value. In a debug build tokio already
        // boxes any future over 2 KiB at that entry, so no deeper frame of
        // the spawn held a copy of this one. A member's materialization runs
        // on the host's runtime, whose workers also run the session's turns.
        #[cfg(all(feature = "runtime-machine", not(target_arch = "wasm32")))]
        let task_handle = tokio::spawn(meerkat_runtime::stack_relief::box_in_own_frame(
            make_session_task,
        ));
        #[cfg(all(not(feature = "runtime-machine"), not(target_arch = "wasm32")))]
        let task_handle = tokio::spawn(make_session_task());
        #[cfg(target_arch = "wasm32")]
        crate::tokio::task::spawn(session_task(
            agent,
            session_id.clone(),
            agent_event_tx,
            agent_event_rx,
            command_rx,
            Arc::clone(&deferred_turn_state),
            SessionTaskControl {
                actor_witness: actor_witness.clone(),
                _hosting_claim: hosting_claim,
                state_tx,
                summary_tx,
                transcript_authority_tx,
                visible_tool_defs_tx,
                llm_identity_tx,
                turn_admission: Arc::clone(&turn_admission),
                interrupt_notify: interrupt_notify.clone(),
                shutdown_notify: Arc::clone(&shutdown_notify),
                event_journal: Arc::clone(&event_journal),
                #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
                lossless_event_projection_tx: Arc::clone(&lossless_event_projection_tx),
                build_report: Arc::clone(&build_report),
                session_context: session_context.clone(),
                archive_snapshot_gate: Arc::clone(&archive_snapshot_gate),
            },
        ));

        // Store the handle
        let handle = SessionHandle {
            actor_witness: actor_witness.clone(),
            tool_restrictions,
            #[cfg(not(target_arch = "wasm32"))]
            task_handle,
            #[cfg(not(target_arch = "wasm32"))]
            actor_runtime,
            command_tx: command_tx.clone(),
            state_tx: state_tx_handle,
            state_rx,
            summary_rx,
            transcript_authority_rx,
            visible_tool_defs_rx,
            llm_identity_rx,
            turn_admission: Arc::clone(&turn_admission),
            created_at,
            labels,
            built_as_member,
            event_injector,
            interaction_event_injector,
            comms_runtime,
            observed_comms_sender,
            transient_turn_context_state,
            archive_snapshot_gate,
            tool_application_observation_reader,
            tool_application_executor,
            tool_application_custody,
            turn_state_handle,
            deferred_turn_state,
            active_capacity_lease,
            interrupt_notify,
            shutdown_notify,
            cancel_after_boundary_handle,
            event_journal,
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            lossless_event_projection_tx,
            build_report,
            live_close_notices: std::sync::Mutex::new(None),
        };

        // Take the archive lock before the live table, as archive does. Only
        // a successful registration supersedes an earlier build's evidence.
        let mut archived = self.archived_sessions.write().await;
        let rejected_handle = self
            .sessions
            .write(|sessions| {
                if sessions.contains_key(&session_id) {
                    Some(handle)
                } else {
                    allocation_at_insert.commit(&actor_witness);
                    sessions.insert(session_id.clone(), handle);
                    if let Some(previous) = archived.get_mut(&session_id) {
                        previous.tool_restrictions = None;
                    }
                    // Record the singular typed materialization fact keyed by
                    // session id. For a deferred session the registry also takes
                    // CUSTODY of the reserved capacity permit — staged-ness is
                    // never re-derived from permit-presence elsewhere.
                    match staged_create_permit {
                        Some(permit) => self.staged_registry.record_staged(&session_id, permit),
                        None => self.staged_registry.record_active(&session_id),
                    }
                    // Notify waiters (e.g., CLI --stdin) that a session is available.
                    self.session_registered.notify_waiters();
                    None
                }
            })
            .await;
        drop(archived);
        if let Some(handle) = rejected_handle {
            // Duplicate IDs are unexpected but can happen if the builder returns a reused ID.
            // Stop the task so it does not leak in the background.
            let projection = match Self::request_live_session_handle_shutdown(&session_id, &handle)
            {
                Ok(projection) => projection,
                Err(error) => {
                    tracing::error!(
                        %error,
                        %session_id,
                        "duplicate session actor could not enter generated shutdown state; actor parked"
                    );
                    let _park_task = tokio::spawn(async move {
                        let _parked_handle = handle;
                        std::future::pending::<()>().await;
                    });
                    return Err(error);
                }
            };
            handle.revoke_actor();
            handle.state_tx.send_replace(projection);
            handle.shutdown_notify.notify_one();
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(format!(
                    "Duplicate session ID generated: {session_id}"
                )),
            ));
        }

        // Exact cleanup authority is published at the actor registry
        // linearization point. In particular, eager create must not wait for
        // its first turn before making the witness observable: that future can
        // be cancelled while the actor remains registered.
        if let Some(actor_witness_slot) = actor_witness_slot
            && let Err(error) = actor_witness_slot.publish(actor_witness.clone())
        {
            // Slot reuse is a malformed transaction, but the just-minted
            // actor is already visible. Compare-and-remove that exact
            // incarnation before returning so the older witness retained
            // by the slot cannot strand an unaddressable replacement.
            if let Err(cleanup_error) = self.discard_live_session_actor(&actor_witness).await {
                tracing::error!(
                    publish_error = %error,
                    %cleanup_error,
                    %session_id,
                    "actor witness publication and exact actor cleanup both failed"
                );
                return Err(cleanup_error);
            }
            return Err(error);
        }

        if defer_initial_turn {
            return Ok((
                RunResult {
                    reasoning_effort: None,
                    text: String::new(),
                    session_id,
                    turns: 0,
                    tool_calls: 0,
                    usage: Usage::default(),
                    terminal_cause_kind: None,
                    structured_output: None,
                    extraction_error: None,
                    schema_warnings: None,
                    skill_diagnostics: None,
                    run_usage: None,
                    request_usage: Vec::new(),
                },
                actor_witness,
            ));
        }

        // Claim the canonical turn slot for the eager first turn.
        self.sessions
            .read(|sessions| -> Result<_, SessionError> {
                let handle = sessions.get(&session_id).ok_or_else(|| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                        "fresh session handle missing for eager first turn: {session_id}"
                    )))
                })?;
                if let Err(error) = Self::request_start_turn(&session_id, handle) {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(format!(
                            "fresh session failed to admit eager first turn: {error}"
                        )),
                    ));
                }
                Ok(())
            })
            .await?;

        // Dogma K10: `RuntimeTurnMetadata` (via `build.initial_turn_metadata`)
        // is the ONLY carrier of initial-turn render/skill facts — there is no
        // request-level duplicate left to merge.
        let initial_turn_metadata = req
            .build
            .as_ref()
            .and_then(|build| build.initial_turn_metadata.as_ref())
            .cloned();
        let initial_handling_mode = initial_turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.handling_mode)
            .unwrap_or(meerkat_core::types::HandlingMode::Queue);
        let initial_turn_tool_overlay = initial_turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.turn_tool_overlay.clone());
        let initial_system_messages = initial_turn_metadata
            .as_ref()
            .map(|metadata| metadata.system_prompts.clone())
            .unwrap_or_default();
        let initial_runtime = meerkat_core::service::StartTurnRuntimeSemantics::new(
            initial_handling_mode,
            initial_turn_tool_overlay,
            initial_turn_metadata,
        )
        .with_work_authorization(initial_work_authorization);

        // Run the first turn
        let (result_tx, result_rx) = oneshot::channel();
        if command_tx
            .send(SessionCommand::StartTurn {
                prompt,
                system_messages: initial_system_messages,
                injected_context,
                run_context: Box::default(),
                runtime: Box::new(initial_runtime),
                event_tx: caller_event_tx,
                result_tx,
                active_admission: eager_active_admission,
            })
            .await
            .is_err()
        {
            self.sessions
                .with_handle(&session_id, Self::try_abort_admitted_turn)
                .await;
            self.sessions
                .write(|sessions| {
                    if let Some(handle) = sessions.swap_remove(&session_id) {
                        handle.revoke_actor();
                    }
                })
                .await;
            self.staged_registry.forget(&session_id);
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(
                    "Session task exited before first turn".to_string(),
                ),
            ));
        }

        let result = match result_rx.await {
            Ok(result) => result,
            Err(_) => {
                self.sessions
                    .write(|sessions| {
                        if let Some(handle) = sessions.swap_remove(&session_id) {
                            handle.revoke_actor();
                        }
                    })
                    .await;
                self.staged_registry.forget(&session_id);
                return Err(SessionError::Agent(
                    meerkat_core::error::AgentError::InternalError(
                        "Session task dropped the result channel".to_string(),
                    ),
                ));
            }
        };

        result
            .into_public_result()
            .map(|result| (result, actor_witness))
            .map_err(SessionError::Agent)
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<B: SessionAgentBuilder + 'static> SessionService for EphemeralSessionService<B> {
    async fn tool_application(
        self: Arc<Self>,
        control: Arc<meerkat_core::ToolApplicationControlRequest>,
    ) -> Result<serde_json::Value, SessionError> {
        control
            .claim()
            .map_err(|error| SessionError::Agent(AgentError::InternalError(error.to_string())))?;
        #[cfg(feature = "runtime-machine")]
        let context = {
            let owner = self
                .runtime_adapter
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            match owner {
                Some(owner) => owner
                    .prepare_tool_application(Arc::clone(&control))
                    .map_err(|error| {
                        SessionError::Agent(AgentError::InternalError(error.to_string()))
                    })?,
                None => meerkat_core::ToolDispatchContext::default()
                    .with_tool_application_control(Arc::clone(&control)),
            }
        };
        #[cfg(not(feature = "runtime-machine"))]
        let context = meerkat_core::ToolDispatchContext::default()
            .with_tool_application_control(Arc::clone(&control));
        // The owned task, rather than HTTP delivery, retains the action and
        // any native session settlement after physical handoff.
        tokio::spawn(async move {
            let Some(admitted) = self
                .admit_concurrent_tool_application(control.session_id())
                .await?
            else {
                return self.dispatch_tool_application(control, context).await;
            };
            let outcome = admitted.execute(control.request().clone(), context).await;
            match outcome.into_immediate_result() {
                Ok(result) => result.map_err(SessionError::Agent),
                Err(outcome) => {
                    let (result, _, failures) =
                        admitted.settle(Arc::clone(&control), *outcome).await?;
                    if result.is_ok() {
                        control.revalidate_async().await.map_err(|error| {
                            SessionError::Agent(
                                AgentError::tool(error.into()).with_settlement_failures(failures),
                            )
                        })?;
                    }
                    result.map_err(SessionError::Agent)
                }
            }
        })
        .await
        .map_err(|error| {
            SessionError::Agent(AgentError::InternalError(format!(
                "tool application execution task failed: {error}"
            )))
        })?
    }

    async fn read_no_action_record(
        &self,
        id: &SessionId,
    ) -> Result<Option<meerkat_core::NoActionRecord>, SessionError> {
        // The session's own record, read from the session its actor holds:
        // the session's task answers, so this read waits for a running turn
        // to end, as the service's other reads of the session body do.
        Ok(self.export_session(id).await?.no_action_record())
    }

    async fn read_tool_application_observations(
        &self,
        id: &SessionId,
    ) -> Result<Vec<meerkat_core::ToolApplicationObservation>, SessionError> {
        if let Some((_, _, observations)) = self.observe_live_tool_applications(id).await? {
            return Ok(observations);
        }
        // Read the actor's between-command publication under turn admission.
        // An export command could queue behind a newly admitted model turn.
        self.sessions
            .with_handle(id, |handle| {
                let admission = lock_turn_admission(&handle.turn_admission);
                if !handle.actor_witness.is_live()
                    || handle.command_tx.is_closed()
                    || handle.archive_snapshot_gate.closed.load(Ordering::Acquire)
                    || admission.phase() == TurnAdmissionPhase::ShuttingDown
                {
                    return Err(SessionError::NotFound { id: id.clone() });
                }
                if admission.projection().is_active
                    || handle
                        .turn_state_handle
                        .as_ref()
                        .is_some_and(|turn| turn.snapshot().active_run_id.is_some())
                {
                    return Err(SessionError::Unsupported(
                        "tool application observation run changed".into(),
                    ));
                }
                handle
                    .tool_application_observation_reader
                    .as_ref()
                    .and_then(|reader| reader.idle_snapshot())
                    .ok_or_else(|| {
                        SessionError::Unsupported(
                            "idle tool application observations are unavailable".into(),
                        )
                    })
            })
            .await
            .unwrap_or(Err(SessionError::NotFound { id: id.clone() }))
    }

    async fn create_session(&self, req: CreateSessionRequest) -> Result<RunResult, SessionError> {
        self.create_session_with_admission(req, None).await
    }

    async fn start_turn(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
    ) -> Result<RunResult, SessionError> {
        // Claim through the generated turn-admission authority before waiting
        // on the runtime-finalization mutex. The claim is the canonical Busy
        // decision; the outer mutex protects identity + turn finalization but
        // must never turn overlapping public turns into a queue.
        self.start_turn_with_admission_notification(id, req, None)
            .await
    }

    async fn reconcile_runtime_compaction_projections(
        &self,
        id: &SessionId,
        intents: Vec<meerkat_core::CompactionProjectionIntent>,
    ) -> Result<(), SessionError> {
        EphemeralSessionService::reconcile_runtime_compaction_projections(self, id, intents).await
    }

    async fn abort_uncommitted_compaction_projections(
        &self,
        id: &SessionId,
    ) -> Result<(), SessionError> {
        EphemeralSessionService::abort_uncommitted_compaction_projections(self, id).await
    }

    async fn set_session_client(
        &self,
        id: &SessionId,
        client: Arc<dyn meerkat_core::AgentLlmClient>,
    ) -> Result<(), SessionError> {
        let _turn_finalization_guard = self.acquire_runtime_turn_finalization_guard(id).await;
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ReplaceClient { client, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    async fn hot_swap_session_llm_identity(
        &self,
        id: &SessionId,
        client: Arc<dyn meerkat_core::AgentLlmClient>,
        identity: SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), SessionError> {
        let _turn_finalization_guard = self.acquire_runtime_turn_finalization_guard(id).await;
        self.apply_runtime_session_llm_identity_under_runtime_turn_boundary(
            id,
            client,
            identity,
            request_policy,
        )
        .await
    }

    async fn set_session_tool_visibility_state(
        &self,
        id: &SessionId,
        state: Option<meerkat_core::SessionToolVisibilityState>,
    ) -> Result<(), SessionError> {
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        {
            let _turn_finalization_guard = self.acquire_runtime_turn_finalization_guard(id).await;
            self.apply_runtime_session_tool_visibility_state_under_runtime_turn_boundary(id, state)
                .await
        }
        #[cfg(not(all(feature = "session-store", not(target_arch = "wasm32"))))]
        {
            let _ = (id, state);
            Err(SessionError::Unsupported(
                "set_session_tool_visibility_state".to_string(),
            ))
        }
    }

    async fn set_session_tool_filter(
        &self,
        id: &SessionId,
        filter: meerkat_core::ToolFilter,
    ) -> Result<(), SessionError> {
        let _turn_finalization_guard = self.acquire_runtime_turn_finalization_guard(id).await;
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::StageToolFilter { filter, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    async fn interrupt(&self, id: &SessionId) -> Result<(), SessionError> {
        self.sessions
            .read(|sessions| -> Result<(), SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                let woke = {
                    let mut slot = lock_turn_admission(&handle.turn_admission);
                    slot.request_interrupt()
                        .map_err(|_| SessionError::NotRunning { id: id.clone() })?
                };
                if woke {
                    wake_interrupt_notify(&handle.interrupt_notify);
                }
                Ok(())
            })
            .await
    }

    async fn interrupt_run_if_current(
        &self,
        id: &SessionId,
        expected_run_id: &RunId,
    ) -> Result<bool, SessionError> {
        EphemeralSessionService::interrupt_run_if_current(self, id, expected_run_id).await
    }

    async fn cancel_after_boundary(&self, id: &SessionId) -> Result<(), SessionError> {
        // Preserve the ordinary SessionService API's "current active run"
        // semantics by resolving the current witness once, then delegating to
        // the exact run-scoped command path.
        let expected_run_id = self
            .sessions
            .read(|sessions| -> Result<_, SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                if handle.cancel_after_boundary_handle.is_none() {
                    return Err(SessionError::Unsupported(
                        "cancel_after_boundary".to_string(),
                    ));
                }
                let turn_state_handle = handle.turn_state_handle.as_deref().ok_or_else(|| {
                    SessionError::Unsupported(
                        "cancel_after_boundary_exact_run_authority".to_string(),
                    )
                })?;
                turn_state_handle
                    .snapshot()
                    .active_run_id
                    .ok_or_else(|| SessionError::NotRunning { id: id.clone() })
            })
            .await?;
        self.cancel_after_boundary_for_run(id, &expected_run_id)
            .await
    }

    async fn cancel_after_boundary_for_run(
        &self,
        id: &SessionId,
        expected_run_id: &RunId,
    ) -> Result<(), SessionError> {
        EphemeralSessionService::cancel_after_boundary_for_run(self, id, expected_run_id).await
    }

    async fn read(&self, id: &SessionId) -> Result<SessionView, SessionError> {
        let live = self
            .sessions
            .with_handle(id, |handle| {
                // Serve live reads from the service-owned summary/watch state instead
                // of round-tripping through the session task. This keeps read-side
                // snapshots responsive on sync surfaces such as wasm exports.
                let state = *handle.state_rx.borrow();
                let summary = handle.summary_rx.borrow().clone();
                let live_identity = handle.llm_identity_rx.borrow().clone();
                SessionView {
                    state: SessionInfo {
                        session_id: id.clone(),
                        created_at: handle.created_at,
                        updated_at: summary.updated_at,
                        message_count: summary.message_count,
                        is_active: Self::is_session_state_active(state),
                        model: live_identity.model,
                        provider: live_identity.provider,
                        last_assistant_text: summary.last_assistant_text,
                        labels: handle.labels.clone(),
                    },
                    billing: SessionUsage {
                        total_tokens: summary.total_tokens,
                        usage: summary.usage,
                    },
                }
            })
            .await;
        match live {
            Some(view) => Ok(view),
            None => self
                .archived_sessions
                .read()
                .await
                .get(id)
                .map(|archived| archived.view.clone())
                .ok_or_else(|| SessionError::NotFound { id: id.clone() }),
        }
    }

    async fn read_mob_member_binding(
        &self,
        id: &SessionId,
    ) -> Result<Option<meerkat_core::MobMemberBinding>, SessionError> {
        // Answered from what the session's build left on its handle, so the
        // read never waits behind a running turn. Only a live session has
        // one: an archived session is no longer listed, and is not found.
        self.sessions
            .with_handle(id, |handle| handle.built_as_member.clone())
            .await
            .ok_or_else(|| SessionError::NotFound { id: id.clone() })?
            .map_err(|reason| {
                SessionError::Agent(AgentError::InternalError(format!(
                    "the member binding of session {id} could not be read from its build: {reason}"
                )))
            })
    }

    async fn list(&self, query: SessionQuery) -> Result<Vec<SessionSummary>, SessionError> {
        self.sessions
            .read(|sessions| -> Result<Vec<SessionSummary>, SessionError> {
                let mut summaries: Vec<SessionSummary> = sessions
                    .iter()
                    .map(|(session_id, h)| {
                        let state = *h.state_rx.borrow();
                        let cache = h.summary_rx.borrow();
                        SessionSummary {
                            session_id: session_id.clone(),
                            created_at: h.created_at,
                            updated_at: cache.updated_at,
                            message_count: cache.message_count,
                            total_tokens: cache.total_tokens,
                            is_active: Self::is_session_state_active(state),
                            labels: h.labels.clone(),
                        }
                    })
                    .collect();

                // Filter by labels if specified (all k/v pairs must match).
                if let Some(ref filter_labels) = query.labels {
                    summaries.retain(|s| {
                        filter_labels
                            .iter()
                            .all(|(k, v)| s.labels.get(k) == Some(v))
                    });
                }

                if let Some(offset) = query.offset {
                    if offset < summaries.len() {
                        summaries = summaries.split_off(offset);
                    } else {
                        summaries.clear();
                    }
                }
                if let Some(limit) = query.limit {
                    summaries.truncate(limit);
                }

                Ok(summaries)
            })
            .await
    }

    async fn has_live_session(&self, id: &SessionId) -> Result<bool, SessionError> {
        Ok(self.sessions.contains(id).await)
    }

    async fn archive(&self, id: &SessionId) -> Result<(), SessionError> {
        // Every remaining awaitable realization resource is acquired before
        // asking either generated machine to authorize the lifecycle change.
        // Archive and registration take the archive registry before the live
        // table. Its table guard covers a synchronous closure only, so no
        // caller waits for the archive registry while holding the live table.
        let mut archived_sessions = self.archived_sessions.write().await;
        let (handle, projection) = self
            .sessions
            .write(|sessions| -> Result<_, SessionError> {
                let handle = sessions
                    .get(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                // Standalone archive still changes the canonical session-document
                // lifecycle fact. Obtain its generated Active -> Archived verdict
                // before mutating the live actor's turn-admission authority.
                authorize_standalone_archive(id)?;
                let projection = Self::request_live_session_handle_shutdown(id, handle)?;
                handle.revoke_actor();
                let handle = sessions
                    .swap_remove(id)
                    .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
                Ok((handle, projection))
            })
            .await?;
        archived_sessions.insert(
            id.clone(),
            ArchivedSession {
                view: Self::archived_view_from_handle(id, &handle),
                tool_restrictions: Some(Arc::clone(&handle.tool_restrictions)),
            },
        );
        drop(archived_sessions);
        self.shutdown_removed_live_session_handle(id, handle, projection);
        Ok(())
    }

    async fn update_session_mcp_attachment_intent(
        &self,
        id: &SessionId,
        mutation: meerkat_core::McpAttachmentIntentMutation,
    ) -> Result<meerkat_core::McpAttachmentIntentRecorded, SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::ApplyMcpAttachmentIntent { mutation, reply_tx })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    async fn update_session_mob_authority_context(
        &self,
        id: &SessionId,
        authority_context: Option<MobToolAuthorityContext>,
    ) -> Result<(), SessionError> {
        let command_tx = self.session_command_tx(id).await?;
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::UpdateMobToolAuthority {
                authority_context,
                reply_tx,
            })
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task has exited".to_string(),
                ))
            })?;
        reply_rx
            .await
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "Session task dropped reply channel".to_string(),
                ))
            })?
            .map_err(SessionError::Agent)
    }

    async fn subscribe_session_events(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::comms::EventStream, meerkat_core::comms::StreamError> {
        EphemeralSessionService::<B>::subscribe_session_events(self, id).await
    }

    async fn subscribe_session_events_from(
        &self,
        id: &SessionId,
        cursor: meerkat_core::comms::SessionEventCursor,
    ) -> Result<meerkat_core::comms::SessionEventSubscription, meerkat_core::comms::StreamError>
    {
        EphemeralSessionService::<B>::subscribe_session_events_from(self, id, cursor).await
    }
}

/// An ephemeral session keeps no durable session document, so its operator
/// instructions refuse with `durability_unavailable` (the trait defaults).
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<B: SessionAgentBuilder + 'static> meerkat_core::service::SessionServiceInstructionExt
    for EphemeralSessionService<B>
{
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<B: SessionAgentBuilder + 'static> SessionServiceControlExt for EphemeralSessionService<B> {
    async fn append_system_context(
        &self,
        id: &SessionId,
        req: AppendSystemContextRequest,
    ) -> Result<AppendSystemContextResult, SessionControlError> {
        #[cfg(feature = "runtime-machine")]
        let governed = self
            .runtime_adapter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|owner| owner.has_native_work_authorization_host());
        #[cfg(feature = "runtime-machine")]
        if governed {
            let control =
                meerkat_core::service::SystemContextAppendControl::unavailable(id.clone(), req)?;
            return self.append_governed_system_context(control).await;
        }
        let status = self
            .append_system_message_control(id, req)
            .await
            .map_err(SessionControlError::Session)?;
        Ok(AppendSystemContextResult { status })
    }

    async fn append_authenticated_system_context(
        &self,
        control: Arc<meerkat_core::service::SystemContextControlRequest>,
    ) -> Result<AppendSystemContextResult, SessionControlError> {
        #[cfg(feature = "runtime-machine")]
        let prepared = {
            let owner = self
                .runtime_adapter
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            match owner {
                Some(owner) => owner.prepare_context_append_observed(Arc::clone(&control)),
                None => meerkat_core::authorization::ObservedAuthorizationResult::unobserved(Err(
                    meerkat_core::OperationAuthorizationError::Unavailable,
                )),
            }
        };
        #[cfg(not(feature = "runtime-machine"))]
        let prepared = meerkat_core::authorization::ObservedAuthorizationResult::unobserved(Err(
            meerkat_core::OperationAuthorizationError::Unavailable,
        ));
        self.append_governed_system_context(
            meerkat_core::service::SystemContextAppendControl::from_observed_preparation(
                control, prepared,
            ),
        )
        .await
    }

    async fn append_authorized_system_context(
        &self,
        prepared: meerkat_core::service::PreparedSystemContextAppend,
    ) -> Result<AppendSystemContextResult, SessionControlError> {
        #[cfg(feature = "runtime-machine")]
        {
            let valid = self
                .runtime_adapter
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .is_some_and(|owner| owner.owns_context_append(&prepared));
            if valid {
                return self
                    .append_governed_system_context(
                        meerkat_core::service::SystemContextAppendControl::authorized(prepared),
                    )
                    .await;
            }
        }
        let _ = prepared;
        Err(meerkat_core::OperationAuthorizationError::Unavailable.into())
    }

    async fn stage_tool_results(
        &self,
        id: &SessionId,
        req: StageToolResultsRequest,
    ) -> Result<StageToolResultsResult, SessionError> {
        Self::validate_tool_result_video(&req.results)?;
        let session = self.export_session(id).await?;
        if matches!(
            session.classify_callback_result_ingress(&req.results)?,
            meerkat_core::session::CallbackResultIngress::AlreadyApplied
        ) {
            return Ok(StageToolResultsResult {
                accepted_result_count: 0,
                disposition: StageToolResultsDisposition::AlreadyApplied,
            });
        }
        let state = self
            .deferred_turn_state(id)
            .await
            .ok_or_else(|| SessionError::NotFound { id: id.clone() })?;
        let accepted = {
            let mut guard = lock_deferred_turn_state(&state);
            guard
                .try_stage_tool_results(req.results, SystemTime::now())
                .map_err(|error| {
                    SessionError::Agent(meerkat_core::error::AgentError::ConfigError(
                        error.to_string(),
                    ))
                })?
        };
        Ok(StageToolResultsResult {
            accepted_result_count: accepted,
            disposition: if accepted == 0 {
                StageToolResultsDisposition::AlreadyStaged
            } else {
                StageToolResultsDisposition::Staged
            },
        })
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<B: SessionAgentBuilder + 'static> SessionServiceCommsExt for EphemeralSessionService<B> {
    async fn comms_runtime(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn meerkat_core::agent::CommsRuntime>> {
        EphemeralSessionService::<B>::comms_runtime(self, session_id).await
    }

    async fn send_comms(
        &self,
        session_id: &SessionId,
        command: meerkat_core::CommsCommand,
    ) -> Option<Result<meerkat_core::SendReceipt, meerkat_core::SendError>> {
        EphemeralSessionService::<B>::send_comms(self, session_id, command).await
    }

    async fn event_injector(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn meerkat_core::EventInjector>> {
        EphemeralSessionService::<B>::event_injector(self, session_id).await
    }

    async fn interaction_event_injector(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn meerkat_core::event_injector::SubscribableInjector>> {
        EphemeralSessionService::<B>::interaction_event_injector(self, session_id).await
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<B: SessionAgentBuilder + 'static> SessionServiceHistoryExt for EphemeralSessionService<B> {
    async fn read_history(
        &self,
        id: &SessionId,
        query: SessionHistoryQuery,
    ) -> Result<SessionHistoryPage, SessionError> {
        match self.export_session(id).await {
            Ok(session) => Ok(SessionHistoryPage::from_messages(
                session.id().clone(),
                session.messages(),
                query,
            )),
            Err(SessionError::NotFound { .. }) => {
                if self.archived_sessions.read().await.contains_key(id) {
                    Err(SessionError::PersistenceDisabled)
                } else {
                    Err(SessionError::NotFound { id: id.clone() })
                }
            }
            Err(err) => Err(err),
        }
    }
}

// ---------------------------------------------------------------------------
// Session task
// ---------------------------------------------------------------------------

/// Long-lived task that exclusively owns a session agent and processes commands.
fn stamp_event_envelope(
    next_seq: &SessionEventLine,
    source: &EventSourceIdentity,
    event: AgentEvent,
) -> EventEnvelope<AgentEvent> {
    let seq = next_seq.allocate();
    // mob_id is optional and only set when a surface/runtime has mob context.
    EventEnvelope::new_with_source(source.clone(), seq, None, event)
}

/// Exact publication journal for an ephemeral session actor. It stores
/// machine-produced terminals without deriving or changing their meaning.
#[derive(Default)]
struct RuntimeInteractionTerminalJournal {
    rows: HashMap<meerkat_core::InteractionId, CoreInteractionTerminalPublicationReceipt>,
}

impl RuntimeInteractionTerminalJournal {
    /// Validate the entire batch before advancing the actor sequencer or
    /// recording a row. Identical retries return the original receipts and
    /// never rebroadcast terminal events.
    fn append_exact_batch(
        &mut self,
        next_seq: &SessionEventLine,
        events: Vec<AgentEvent>,
    ) -> Result<
        (
            Vec<CoreInteractionTerminalPublicationReceipt>,
            Vec<EventEnvelope<AgentEvent>>,
        ),
        SessionError,
    > {
        // The sequence space is shared with any other incarnation of the
        // session: plan against the current allocation and claim the planned
        // range only if nothing was allocated meanwhile, else plan again.
        loop {
            let observed = next_seq.allocated();
            let (receipts, inserted, candidate_seq) = self.plan_exact_batch(observed, &events)?;
            if candidate_seq == observed || next_seq.try_claim(observed, candidate_seq) {
                for receipt in &receipts {
                    self.rows.insert(receipt.interaction_id(), receipt.clone());
                }
                return Ok((receipts, inserted));
            }
        }
    }

    /// Validate a batch against the published rows and assign its new
    /// terminals the sequences after `observed`, without recording anything.
    #[allow(clippy::type_complexity)]
    fn plan_exact_batch(
        &self,
        observed: u64,
        events: &[AgentEvent],
    ) -> Result<
        (
            Vec<CoreInteractionTerminalPublicationReceipt>,
            Vec<EventEnvelope<AgentEvent>>,
            u64,
        ),
        SessionError,
    > {
        let mut identities = std::collections::HashSet::with_capacity(events.len());
        let mut receipts = Vec::with_capacity(events.len());
        let mut inserted = Vec::new();
        let mut candidate_seq = observed;
        let mut replay_tail = None;
        for event in events {
            // The typed receipt constructor validates the event family and
            // binds its canonical identity and payload digest.
            let candidate = CoreInteractionTerminalPublicationReceipt::try_new(event, 1)
                .map_err(runtime_terminal_publication_error)?;
            if !identities.insert(candidate.interaction_id()) {
                return Err(runtime_terminal_publication_error(
                    "an interaction occurs more than once in one terminal batch",
                ));
            }
            if let Some(existing) = self.rows.get(&candidate.interaction_id()) {
                if existing.payload_digest() != candidate.payload_digest() {
                    return Err(runtime_terminal_publication_error(
                        "interaction terminal replay conflicts with the published payload",
                    ));
                }
                if !inserted.is_empty()
                    || replay_tail.is_some_and(|tail: u64| {
                        tail.checked_add(1) != Some(existing.terminal_seq())
                    })
                {
                    return Err(runtime_terminal_publication_error(
                        "interaction terminal replay must be a contiguous batch prefix",
                    ));
                }
                replay_tail = Some(existing.terminal_seq());
                receipts.push(existing.clone());
                continue;
            }
            candidate_seq = candidate_seq.checked_add(1).ok_or_else(|| {
                runtime_terminal_publication_error("session event sequence overflow")
            })?;
            let receipt = CoreInteractionTerminalPublicationReceipt::try_new(event, candidate_seq)
                .map_err(runtime_terminal_publication_error)?;
            inserted.push(EventEnvelope::new_with_source(
                EventSourceIdentity::interaction(receipt.interaction_id()),
                candidate_seq,
                None,
                event.clone(),
            ));
            receipts.push(receipt);
        }
        Ok((receipts, inserted, candidate_seq))
    }
}

fn runtime_terminal_publication_error(error: impl std::fmt::Display) -> SessionError {
    SessionError::Agent(AgentError::InternalError(error.to_string()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod runtime_interaction_terminal_journal_tests {
    use super::*;

    fn terminal(id: meerkat_core::InteractionId, text: &str) -> AgentEvent {
        AgentEvent::InteractionComplete {
            interaction_id: id,
            result: text.to_owned(),
            structured_output: None,
        }
    }

    #[test]
    fn exact_batch_replays_receipts_without_advancing_or_rebroadcasting() {
        let mut journal = RuntimeInteractionTerminalJournal::default();
        let seq = SessionEventLine::starting_at(7);
        let first = terminal(meerkat_core::InteractionId::new(), "first");
        let second = terminal(meerkat_core::InteractionId::new(), "second");
        let events = vec![first, second];
        let (published, envelopes) = journal.append_exact_batch(&seq, events.clone()).unwrap();
        assert_eq!(seq.allocated(), 9);
        assert_eq!(envelopes.len(), 2);
        for (receipt, envelope) in published.iter().zip(&envelopes) {
            assert_eq!(receipt.terminal_seq(), envelope.seq);
            assert_eq!(
                envelope.source,
                EventSourceIdentity::interaction(receipt.interaction_id())
            );
        }
        let (replayed, envelopes) = journal.append_exact_batch(&seq, events).unwrap();
        assert_eq!(published, replayed);
        assert!(envelopes.is_empty());
        assert_eq!(seq.allocated(), 9);
    }

    #[test]
    fn conflicting_duplicate_nonterminal_and_nonprefix_batches_commit_nothing() {
        let mut journal = RuntimeInteractionTerminalJournal::default();
        let seq = SessionEventLine::starting_at(0);
        let prior_id = meerkat_core::InteractionId::new();
        let prior = terminal(prior_id, "prior");
        journal
            .append_exact_batch(&seq, vec![prior.clone()])
            .unwrap();
        let next = terminal(meerkat_core::InteractionId::new(), "next");
        for invalid in [
            vec![next.clone(), terminal(prior_id, "conflicting")],
            vec![next.clone(), next.clone()],
            vec![
                next.clone(),
                AgentEvent::TextDelta {
                    delta: "invalid".to_owned(),
                    assistant_message_id: None,
                },
            ],
            vec![next.clone(), prior.clone()],
        ] {
            assert!(journal.append_exact_batch(&seq, invalid).is_err());
            assert_eq!(seq.allocated(), 1);
            assert_eq!(journal.rows.len(), 1);
        }
        let (receipts, envelopes) = journal.append_exact_batch(&seq, vec![prior, next]).unwrap();
        assert_eq!(receipts.len(), 2);
        assert_eq!(envelopes.len(), 1);
        assert_eq!(seq.allocated(), 2);
    }

    #[test]
    fn sequence_overflow_commits_no_partial_terminal_batch() {
        let mut journal = RuntimeInteractionTerminalJournal::default();
        let seq = SessionEventLine::starting_at(u64::MAX - 1);
        let events = vec![
            terminal(meerkat_core::InteractionId::new(), "first"),
            terminal(meerkat_core::InteractionId::new(), "second"),
        ];
        assert!(journal.append_exact_batch(&seq, events).is_err());
        assert_eq!(seq.allocated(), u64::MAX - 1);
        assert!(journal.rows.is_empty());
    }
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
async fn publish_interaction_terminal_batch(
    session_id: &SessionId,
    next_seq: &SessionEventLine,
    control: &SessionTaskControl,
    event_store: &dyn crate::event_store::EventStore,
    expected_actor: Option<&LiveSessionActorWitness>,
    events: Vec<AgentEvent>,
) -> Result<
    Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
    SessionError,
> {
    if let Some(expected_actor) = expected_actor
        && (!expected_actor.same_incarnation(&control.actor_witness) || !expected_actor.is_live())
    {
        return Err(SessionError::NotFound {
            id: expected_actor.session_id().clone(),
        });
    }
    if events.len() > crate::event_store::MAX_EXACT_INTERACTION_TERMINAL_BATCH {
        return Err(SessionError::Store(Box::new(
            crate::event_store::EventStoreError::InvalidExactInteractionTerminalBatch {
                reason: format!(
                    "batch contains {} terminals, exceeding the maximum of {}",
                    events.len(),
                    crate::event_store::MAX_EXACT_INTERACTION_TERMINAL_BATCH
                ),
            },
        )));
    }

    let mut terminals = Vec::with_capacity(events.len());
    for event in events {
        let interaction_id = match &event {
            AgentEvent::InteractionComplete { interaction_id, .. }
            | AgentEvent::InteractionCallbackPending { interaction_id, .. }
            | AgentEvent::InteractionFailed { interaction_id, .. } => *interaction_id,
            _ => {
                return Err(SessionError::Agent(
                    meerkat_core::error::AgentError::InternalError(
                        "runtime terminal publication received a non-interaction event".to_string(),
                    ),
                ));
            }
        };
        terminals.push((
            interaction_id,
            EventEnvelope::new_with_source(
                EventSourceIdentity::interaction(interaction_id),
                0,
                None,
                event,
            ),
        ));
    }
    crate::event_store::validate_exact_interaction_terminal_batch(&terminals)
        .map_err(|error| SessionError::Store(Box::new(error)))?;
    if terminals.is_empty() {
        return Ok(Vec::new());
    }

    // Reserve the batch's sequences in the shared space; the store assigns
    // canonical sequences above the floor (possibly above the reservation,
    // when its durable tail is ahead), which are then recorded. The unused
    // end of the reservation (all of it for an exact replay, which inserts
    // nothing) is given back unless another incarnation allocated after it.
    // Sequences that stay unused are numbering gaps with no events behind
    // them: nothing was published under them, so no gap marker is published
    // (a marker would claim dropped events that never existed). Seeding new
    // spaces from the durable stream tail keeps the store's assignment inside
    // the reservation in the ordinary case.
    let batch_len = u64::try_from(terminals.len()).unwrap_or(u64::MAX);
    let stream_seq_floor = next_seq.reserve(batch_len);
    let reserved_end = stream_seq_floor.saturating_add(batch_len);
    let appends = match event_store
        .append_interaction_terminals_exact_batch(session_id, stream_seq_floor, &terminals)
        .await
    {
        Ok(appends) => appends,
        Err(error) => {
            next_seq.release_reservation(reserved_end, stream_seq_floor);
            return Err(SessionError::Store(Box::new(error)));
        }
    };
    if appends.len() != terminals.len() {
        return Err(SessionError::Agent(
            meerkat_core::error::AgentError::InternalError(format!(
                "exact interaction batch returned {} receipts for {} terminals",
                appends.len(),
                terminals.len()
            )),
        ));
    }

    // Validate the complete store result before mutating the live sequencer or
    // broadcasting any row. A malformed custom EventStore therefore cannot
    // create a half-published in-memory batch.
    let mut receipts = Vec::with_capacity(terminals.len());
    let mut inserted = Vec::new();
    let mut saw_inserted = false;
    let mut replay_tail: Option<u64> = None;
    let mut expected_insert_stream_seq: Option<u64> = None;
    let mut canonical_tail = stream_seq_floor;
    for ((interaction_id, requested), append) in terminals.iter().zip(appends) {
        let (was_inserted, stored) = match append {
            crate::event_store::ExactInteractionAppend::Inserted(stored) => (true, stored),
            crate::event_store::ExactInteractionAppend::Replayed(stored) => (false, stored),
        };
        let stored_envelope = stored.to_envelope();
        crate::event_store::validate_exact_interaction_terminal(*interaction_id, &stored_envelope)
            .map_err(|error| SessionError::Store(Box::new(error)))?;
        if stored.mob_id != requested.mob_id
            || !crate::event_store::interaction_terminal_events_semantically_equal(
                &stored.event,
                &requested.payload,
            )
        {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(format!(
                    "exact interaction batch returned a non-canonical row for {interaction_id}"
                )),
            ));
        }

        if was_inserted {
            saw_inserted = true;
            let expected = match expected_insert_stream_seq {
                Some(previous) => previous.checked_add(1),
                None => stream_seq_floor
                    .max(replay_tail.unwrap_or(0))
                    .checked_add(1),
            }
            .ok_or_else(|| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    "session event stream sequence overflow in exact terminal batch".to_string(),
                ))
            })?;
            if stored.stream_seq != expected {
                return Err(SessionError::Agent(
                    meerkat_core::error::AgentError::InternalError(format!(
                        "exact interaction batch inserted stream seq {}, expected {expected}",
                        stored.stream_seq
                    )),
                ));
            }
            expected_insert_stream_seq = Some(stored.stream_seq);
            inserted.push((stored.stream_seq, stored.to_envelope()));
        } else {
            if saw_inserted {
                return Err(SessionError::Agent(
                    meerkat_core::error::AgentError::InternalError(
                        "exact interaction batch returned a replay after an inserted suffix row"
                            .to_string(),
                    ),
                ));
            }
            if stored.stream_seq == 0 {
                return Err(SessionError::Agent(
                    meerkat_core::error::AgentError::InternalError(
                        "exact interaction replay returned zero stream sequence".to_string(),
                    ),
                ));
            }
            if let Some(previous) = replay_tail {
                let expected = previous.checked_add(1).ok_or_else(|| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                        "exact interaction replay prefix sequence overflow".to_string(),
                    ))
                })?;
                if stored.stream_seq != expected {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(format!(
                            "exact interaction replay prefix stream seq {}, expected {expected}",
                            stored.stream_seq
                        )),
                    ));
                }
            }
            replay_tail = Some(stored.stream_seq);
        }
        canonical_tail = canonical_tail.max(stored.stream_seq);
        receipts.push(
            meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt::try_new(
                &stored.event,
                stored.seq,
            )
            .map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                    error.to_string(),
                ))
            })?,
        );
    }

    inserted.sort_unstable_by_key(|(stream_seq, _)| *stream_seq);
    let actor_still_exact = expected_actor.is_none_or(|expected_actor| {
        expected_actor.same_incarnation(&control.actor_witness) && expected_actor.is_live()
    });
    let inserted_tail = inserted
        .last()
        .map_or(stream_seq_floor, |(stream_seq, _)| *stream_seq);
    next_seq.release_reservation(reserved_end, inserted_tail);
    next_seq.advance_to(canonical_tail);
    if actor_still_exact {
        for (_, envelope) in inserted {
            control.publish_session_event(envelope).await;
        }
    }
    Ok(receipts)
}

/// Render a typed [`LiveAdapterErrorCode`] into the human-readable display
/// projection carried by the `RunFailed` event's `error`/`message` fields.
///
/// The typed cause remains authoritative on the wire (it is the source of this
/// projection); this is purely the display mirror, never the routing fact.
fn render_live_terminal_error_message(
    cause: &meerkat_core::live_adapter::LiveAdapterErrorCode,
) -> String {
    use meerkat_core::live_adapter::LiveAdapterErrorCode as Code;
    match cause {
        Code::ConnectionFailed => "live channel connection failed".to_string(),
        Code::ConnectionLost => "live channel connection lost".to_string(),
        Code::ConfigRejected { reason } => {
            format!("live channel configuration rejected: {reason}")
        }
        Code::ProviderError => "live channel provider error".to_string(),
        Code::AuthenticationFailed => "live channel authentication failed".to_string(),
        Code::InternalError => "live channel internal error".to_string(),
        Code::Other { raw } => format!("live channel error: {raw}"),
        _ => "live channel terminal error".to_string(),
    }
}

fn lock_deferred_turn_state(
    state: &Arc<std::sync::Mutex<SessionDeferredTurnState>>,
) -> std::sync::MutexGuard<'_, SessionDeferredTurnState> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            tracing::warn!("deferred-turn state lock poisoned; continuing with inner state");
            poisoned.into_inner()
        }
    }
}

/// The live deferred-turn state a durable write of the session carries.
///
/// The live handle owns the deferred first turn: its phase, staged prompt and
/// staged tool results. Every durable write of a live session (an export, a
/// run checkpoint) stamps this value, never a copy the session's agent was
/// built from, so the store records the first turn's start.
pub(crate) fn live_deferred_turn_state_for_durable_write(
    state: &Arc<std::sync::Mutex<SessionDeferredTurnState>>,
) -> SessionDeferredTurnState {
    lock_deferred_turn_state(state).clone()
}

fn lock_active_capacity_lease(
    lease: &Arc<std::sync::Mutex<SessionActiveCapacityLease>>,
) -> std::sync::MutexGuard<'_, SessionActiveCapacityLease> {
    lease
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn acquire_active_capacity_lease(
    active_capacity_lease: Arc<std::sync::Mutex<SessionActiveCapacityLease>>,
    permit: Option<OwnedSemaphorePermit>,
    promotion: Option<PromotionTicket>,
) -> RuntimeContextAdmissionGuard {
    let mut lease = lock_active_capacity_lease(&active_capacity_lease);
    if lease.leases == 0 {
        lease.permit = permit;
        lease.promotion = promotion;
    } else {
        // An existing lease already holds this session's capacity unit, so
        // the incoming permit folds back into the gate (capacity tokens are
        // fungible). An in-flight promotion binds to the shared lease so the
        // FINAL release settles it through the registry.
        drop(permit);
        if lease.promotion.is_none() {
            lease.promotion = promotion;
        }
    }
    lease.leases = lease.leases.saturating_add(1);
    drop(lease);
    RuntimeContextAdmissionGuard {
        active_capacity_lease: Some(active_capacity_lease),
        active_permit: None,
    }
}

fn try_join_active_capacity_lease(
    active_capacity_lease: Arc<std::sync::Mutex<SessionActiveCapacityLease>>,
) -> Option<RuntimeContextAdmissionGuard> {
    let mut lease = lock_active_capacity_lease(&active_capacity_lease);
    if lease.leases == 0 {
        return None;
    }
    lease.leases = lease.leases.saturating_add(1);
    drop(lease);
    Some(RuntimeContextAdmissionGuard {
        active_capacity_lease: Some(active_capacity_lease),
        active_permit: None,
    })
}

fn release_active_capacity_lease(
    active_capacity_lease: &Arc<std::sync::Mutex<SessionActiveCapacityLease>>,
) -> ActiveCapacityLeaseRelease {
    let mut lease = lock_active_capacity_lease(active_capacity_lease);
    if lease.leases == 0 {
        return ActiveCapacityLeaseRelease::default();
    }
    lease.leases -= 1;
    if lease.leases == 0 {
        ActiveCapacityLeaseRelease {
            permit: lease.permit.take(),
            promotion: lease.promotion.take(),
        }
    } else {
        ActiveCapacityLeaseRelease::default()
    }
}

fn lock_turn_admission(
    slot: &Arc<std::sync::Mutex<TurnAdmissionSlot>>,
) -> std::sync::MutexGuard<'_, TurnAdmissionSlot> {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The refusal of a turn whose metadata names a reasoning effort level the
/// live session is not at.
///
/// A turn's `reasoning_effort` is session configuration: the executor that
/// runs the turn applies it first, through an LLM reconfigure, so the session
/// is at that state when the turn starts (`Set(level)`: the session's level
/// is `level`; `Clear`: it has none). An executor that applies no per-turn
/// reconfigure hands the metadata over unchanged; running its turn would drop
/// the field, so the turn is refused instead. `None` when the field is absent
/// or the session is where the field says.
fn unapplied_turn_reasoning_effort(
    turn: Option<
        &meerkat_core::lifecycle::run_primitive::TurnMetadataOverride<
            meerkat_core::model_profile::capabilities::EffortLevel,
        >,
    >,
    session_level: Option<meerkat_core::model_profile::capabilities::EffortLevel>,
) -> Option<meerkat_core::error::AgentError> {
    use meerkat_core::lifecycle::run_primitive::TurnMetadataOverride;
    // A level is quoted; the absent state is spelled out, so that it never
    // reads as the level `none`.
    let level = |level: Option<meerkat_core::model_profile::capabilities::EffortLevel>| {
        level.map_or_else(
            || "no level".to_string(),
            |level| format!("'{}'", level.as_wire_str()),
        )
    };
    let wanted = match turn? {
        TurnMetadataOverride::Set(wanted) => Some(*wanted),
        TurnMetadataOverride::Clear => None,
    };
    (wanted != session_level).then(|| {
        meerkat_core::error::AgentError::ConfigError(format!(
            "{TURN_REASONING_EFFORT_NOT_APPLIED}: the turn asks for {} and the session is at {}",
            level(wanted),
            level(session_level),
        ))
    })
}

/// How the refusal of [`unapplied_turn_reasoning_effort`] starts.
const TURN_REASONING_EFFORT_NOT_APPLIED: &str =
    "the turn's reasoning_effort was not applied to the session before the turn";

/// Roll an admitted turn back to `Idle` from within the session task when a
/// preflight check fails before the run starts.
fn abort_admitted_turn(control: &SessionTaskControl) {
    let projection = {
        let mut slot = lock_turn_admission(&control.turn_admission);
        let phase = slot.abort_claim().ok();
        phase.map(|_| slot.projection())
    };
    if let Some(projection) = projection {
        control.state_tx.send_replace(projection);
    }
}

fn merge_content_inputs(
    deferred: meerkat_core::types::ContentInput,
    turn: meerkat_core::types::ContentInput,
) -> meerkat_core::types::ContentInput {
    match (&deferred, &turn) {
        (
            meerkat_core::types::ContentInput::Text(deferred_text),
            meerkat_core::types::ContentInput::Text(turn_text),
        ) => meerkat_core::types::ContentInput::Text(format!("{deferred_text}\n\n{turn_text}")),
        _ => {
            let mut blocks = deferred.into_blocks();
            blocks.extend(turn.into_blocks());
            meerkat_core::types::ContentInput::Blocks(blocks)
        }
    }
}

/// Lower the staged create-time prompt into the turn that consumed it.
///
/// A direct turn (no typed appends) commits its prompt as the user row, so the
/// staged prompt is merged ahead of it. A runtime-authored turn commits only
/// its typed appends: the staged prompt is folded into the first User append
/// (staged content first), or inserted as one User append after the leading
/// InjectedContext appends when the turn has none, and the provider prompt is
/// recomputed from the final appends. Either way the run-start hooks and
/// `RunStarted` see exactly the rows the turn commits. InjectedContext,
/// System and notice appends are never modified. A turn whose input carries
/// directed interaction custody is refused while a prompt is staged: its
/// `RunStarted` content must equal the directed input's own projection.
fn lower_staged_initial_prompt(
    staged: Option<&meerkat_core::types::ContentInput>,
    prompt: meerkat_core::types::ContentInput,
    mut appends: Vec<meerkat_core::lifecycle::run_primitive::ConversationAppend>,
    directed_turn: bool,
) -> Result<
    (
        meerkat_core::types::ContentInput,
        Vec<meerkat_core::lifecycle::run_primitive::ConversationAppend>,
    ),
    AgentError,
> {
    use meerkat_core::lifecycle::run_primitive::{
        ConversationAppend, ConversationAppendRole, CoreRenderable,
        model_projection_content_input_from_conversation_appends,
    };
    use meerkat_core::types::ContentInput;

    let Some(staged) = staged else {
        return Ok((prompt, appends));
    };
    // Fail closed whatever the turn carries: a directed turn's `RunStarted`
    // must equal its input's own projection, with or without typed appends.
    if directed_turn {
        return Err(AgentError::StagedPromptDirectedTurnRefused);
    }
    if appends.is_empty() {
        return Ok((merge_content_inputs(staged.clone(), prompt), appends));
    }
    if let Some(first_user) = appends
        .iter_mut()
        .find(|append| append.role == ConversationAppendRole::User)
    {
        let turn = match &first_user.content {
            CoreRenderable::Text { text } => ContentInput::Text(text.clone()),
            CoreRenderable::Blocks { blocks } => ContentInput::Blocks(blocks.clone()),
            _ => {
                return Err(AgentError::ConfigError(
                    "role=user transcript append only accepts operator text or content blocks"
                        .to_string(),
                ));
            }
        };
        first_user.content =
            core_renderable_from_content_input(merge_content_inputs(staged.clone(), turn));
    } else {
        let position = appends
            .iter()
            .take_while(|append| append.role == ConversationAppendRole::InjectedContext)
            .count();
        appends.insert(
            position,
            ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::User,
                content: core_renderable_from_content_input(staged.clone()),
                identity: None,
            },
        );
    }
    let prompt = model_projection_content_input_from_conversation_appends(&appends);
    Ok((prompt, appends))
}

fn core_renderable_from_content_input(
    content: meerkat_core::types::ContentInput,
) -> meerkat_core::lifecycle::run_primitive::CoreRenderable {
    use meerkat_core::lifecycle::run_primitive::CoreRenderable;
    match content {
        meerkat_core::types::ContentInput::Text(text) => CoreRenderable::Text { text },
        meerkat_core::types::ContentInput::Blocks(blocks) => CoreRenderable::Blocks { blocks },
    }
}

fn restore_deferred_turn_inputs(
    deferred_turn_state: &Arc<std::sync::Mutex<SessionDeferredTurnState>>,
    consumed: ConsumedDeferredTurnInputs,
) {
    let mut guard = lock_deferred_turn_state(deferred_turn_state);
    guard.restore_consumed_turn_inputs(consumed);
}

/// D1 drain obligation: called from both `ShuttingDown` entry points (the
/// out-of-band shutdown wake and the `StartTurn` finalize-to-shutdown path).
/// Closes the command channel so senders receive an error, drains any
/// already-buffered commands resolving each waiter with its typed
/// benign/terminal outcome, then closes the machine-owned drain obligation
/// and authorizes session teardown.
async fn drain_session_task_commands<A: SessionAgent>(
    commands: &mut mpsc::Receiver<SessionCommand>,
    agent: &mut A,
    session_id: &SessionId,
    control: &SessionTaskControl,
    next_seq: &SessionEventLine,
    source: &EventSourceIdentity,
    transcript_authority_generation: &mut u64,
) -> SessionTeardownAuthorization {
    // Prevent any new commands from entering the buffer.
    commands.close();

    // Drain buffered commands and resolve their waiters.
    while let Ok(cmd) = commands.try_recv() {
        if cmd.advances_transcript_authority_generation() {
            *transcript_authority_generation = (*transcript_authority_generation).saturating_add(1);
        }
        match cmd {
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::RetireMcpServer { reply_tx, .. } => {
                let _ = reply_tx.send(Err(
                    meerkat_core::mcp_attachment::LiveMcpAttachError::Refused(
                        meerkat_core::mcp_attachment::McpAttachmentRefusal::NotCurrent,
                    ),
                ));
            }
            SessionCommand::AttachMcpServer { reply_tx, .. } => {
                let _ = reply_tx.send(Err(
                    meerkat_core::mcp_attachment::LiveMcpAttachError::Refused(
                        meerkat_core::mcp_attachment::McpAttachmentRefusal::NotCurrent,
                    ),
                ));
            }
            SessionCommand::PinControllerClient { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::OperationRefused {
                    refusal: meerkat_core::authorization::OperationRefused::new(
                        meerkat_core::authorization::OperationRefusalKind::ReprepareRequired,
                    ),
                }));
            }
            SessionCommand::StartLiveBridgeOperation { accepted_tx, .. } => {
                let _ = accepted_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::ValidateLiveBridgeMemberEligibility { reply_tx } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::StartTurn { result_tx, .. } => {
                // Machine is in ShuttingDown; dispatch authorization resolves
                // `Cancelled` for this phase. Reply directly without
                // attempting a claim (the slot is already ShuttingDown).
                let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(Err(
                    meerkat_core::error::AgentError::Cancelled,
                )));
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::PublishInteractionTerminalsExactBatch { reply_tx, .. } => {
                let _ = reply_tx.send(Err(SessionError::Agent(
                    meerkat_core::error::AgentError::Cancelled,
                )));
            }
            SessionCommand::PublishBoundaryAppendsDiscarded { reply_tx, .. } => {
                let _ = reply_tx.send(Err(SessionError::Agent(AgentError::Cancelled)));
            }
            SessionCommand::PublishSettledRunTerminal { reply_tx, .. } => {
                let _ = reply_tx.send(Err(SessionError::Agent(AgentError::Cancelled)));
            }
            SessionCommand::PublishRuntimeInteractionTerminals { reply_tx, .. } => {
                let _ = reply_tx.send(Err(SessionError::Agent(AgentError::Cancelled)));
            }
            SessionCommand::ExportSession { reply_tx } => {
                let _ = reply_tx.send(agent.session_clone());
            }
            SessionCommand::ObserveSessionTranscriptAuthority { reply_tx } => {
                let result = agent.session_transcript_authority().map(|snapshot| {
                    snapshot.bind_actor_generation(*transcript_authority_generation)
                });
                let _ = reply_tx.send(result);
            }
            SessionCommand::ExportSessionIfTranscriptAuthority { expected, reply_tx } => {
                let result = agent
                    .session_transcript_authority()
                    .map(|snapshot| {
                        snapshot.bind_actor_generation(*transcript_authority_generation)
                    })
                    .and_then(|current| {
                        if current == expected {
                            agent.session_clone().map(Some)
                        } else {
                            Ok(None)
                        }
                    });
                let _ = reply_tx.send(result);
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::ClassifyCallbackResultIngress { results, reply_tx } => {
                let _ = reply_tx.send(agent.classify_callback_result_ingress(&results));
            }
            SessionCommand::ReconcileRuntimeCompactionProjections { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::PublishBuildEvents { reply_tx } => {
                // The actor is exiting before it ran a turn: what its build
                // queued ends with it.
                let _ = reply_tx.send(());
            }
            SessionCommand::AbortUncommittedCompactionProjections { reply_tx } => {
                // Cleanup is still mandatory while shutting down: dropping
                // this command would strand an invisible stage after the
                // runtime already proved its atomic boundary did not commit.
                let result = agent.abort_uncommitted_compaction_projections().await;
                let _ = reply_tx.send(result);
            }
            SessionCommand::ExecutionSnapshot { reply_tx } => {
                let _ = reply_tx.send(agent.execution_snapshot());
            }
            SessionCommand::ToolScopeSnapshot { reply_tx } => {
                let _ = reply_tx.send(agent.tool_scope_snapshot());
            }
            SessionCommand::ToolCatalogView { reply_tx } => {
                let _ = reply_tx.send(agent.tool_catalog_view());
            }
            SessionCommand::VisibleToolDefs { reply_tx } => {
                let _ = reply_tx.send(agent.visible_tool_defs());
            }
            SessionCommand::ExternalToolSurfaceSnapshot { reply_tx } => {
                let _ = reply_tx.send(agent.external_tool_surface_snapshot());
            }
            SessionCommand::RecordLiveTerminalError { cause, reply_tx } => {
                let message = render_live_terminal_error_message(&cause);
                let failed = stamp_event_envelope(
                    next_seq,
                    source,
                    AgentEvent::RunFailed {
                        identity: Default::default(),
                        session_id: session_id.clone(),
                        terminal_cause_kind: None,
                        error_report: meerkat_core::event::AgentErrorReport {
                            class: meerkat_core::event::AgentErrorClass::Terminal,
                            reason: None,
                            message,
                        },
                    },
                );
                control.publish_session_event(failed).await;
                let _ = reply_tx.send(());
            }
            SessionCommand::RecordLiveOutputAudioDegraded { dropped, reply_tx } => {
                let truncated = stamp_event_envelope(
                    next_seq,
                    source,
                    AgentEvent::StreamTruncated {
                        reason: meerkat_core::event::StreamTruncationReason::OutputAudioDegraded {
                            dropped,
                        },
                    },
                );
                control.publish_session_event(truncated).await;
                let _ = reply_tx.send(());
            }
            // Mutations during drain — resolve with Cancelled; the session
            // is exiting and the change cannot be committed durably.
            SessionCommand::AppendExternalUserContent { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::DeliverStagedPromptForLiveOpen { reply_tx } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::AppendExternalAssistantOutput { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::RecordLiveTurnAccounting { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::AppendRealtimeTranscriptEvent { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::PublishLiveChannelClosed { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::AdmitLiveAssistantPlaybackTarget { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::ResolveLiveAssistantPlaybackTarget { reply_tx, .. } => {
                let _ = reply_tx.send(None);
            }
            SessionCommand::ResolveLiveAssistantPlaybackOnChannelClose { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::CommitLiveUserTranscriptFinal { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::CommitLiveUserTranscriptRepresented { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::CommitLiveAssistantPlaybackTruncation { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::CommitLiveAssistantPlaybackComplete { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::ObserveLiveAssistantPlaybackTerminal { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::ObserveLiveAssistantPlaybackFinal { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::DispatchExternalToolCall { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::ToolApplication { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::SettleToolApplication {
                outcome, reply_tx, ..
            } => {
                let failures = outcome.settlement_failures();
                let _ = reply_tx.send((
                    outcome.into_refused_result(AgentError::Cancelled),
                    false,
                    failures,
                ));
            }
            SessionCommand::UpdateMobToolAuthority { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::ApplyMcpAttachmentIntent { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::GovernedSystemContextControl { reply_tx, .. } => {
                let _ = reply_tx.send(Err(SessionError::Agent(AgentError::Cancelled).into()));
            }
            SessionCommand::AppendSystemMessageControl { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            SessionCommand::AppendSystemNoticeControl { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::ActivateInstructionControl { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::SetSessionInstructionControl { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::RecordInstructionTargetControl { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::ReleaseInstructionTargetControl { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            SessionCommand::PrepareHeadCanonicalRuntimeBoundary { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            SessionCommand::AcknowledgeHeadCanonicalRuntimeBoundary { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            SessionCommand::AcknowledgeHeadCanonicalCompactionFinalization { reply_tx, .. } => {
                let _ = reply_tx.send(Err(AgentError::Cancelled));
            }
            SessionCommand::ReplaceClient { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::HotSwapLlmIdentity { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            SessionCommand::StageToolFilter { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::SetToolVisibilityState { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
            #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
            SessionCommand::SyncSessionFromDurableSnapshot { reply_tx, .. } => {
                let _ = reply_tx.send(Err(meerkat_core::error::AgentError::Cancelled));
            }
        }
    }

    // Close the machine-owned drain obligation and authorize teardown. A
    // generated-authority failure parks the actor fail-closed: dropping the
    // task would otherwise make mechanical control flow the teardown authority.
    let teardown_authorization = {
        let mut slot = lock_turn_admission(&control.turn_admission);
        slot.resolve_pending_admission_drained()
            .and_then(|()| slot.authorize_session_teardown())
    };
    match teardown_authorization {
        Ok(authorization) => authorization,
        Err(error) => {
            tracing::error!(
                %error,
                "generated session teardown authorization failed after command drain; actor parked"
            );
            std::future::pending::<SessionTeardownAuthorization>().await
        }
    }
}

async fn session_task<A: SessionAgent>(
    mut agent: A,
    session_id: SessionId,
    agent_event_tx: mpsc::Sender<AgentEvent>,
    mut agent_event_rx: mpsc::Receiver<AgentEvent>,
    mut commands: mpsc::Receiver<SessionCommand>,
    deferred_turn_state: Arc<std::sync::Mutex<SessionDeferredTurnState>>,
    control: SessionTaskControl,
) {
    // Every sequence comes from the session's shared sequence space, so a
    // predecessor incarnation still publishing never reuses one of ours.
    let next_seq = Arc::clone(&control.event_journal.line);
    let mut runtime_interaction_terminals = RuntimeInteractionTerminalJournal::default();
    // Lives on the SessionTask incarnation, not inside replaceable Session
    // state. Durable sync and compaction rollback therefore cannot recreate a
    // previously observed generation under the same actor witness.
    let mut transcript_authority_generation: u64 = 0;
    // The service captures this canonical identity immediately after agent
    // construction and uses it as the registry key. Never re-read a custom
    // SessionAgent's potentially mutable identity inside the task.
    let source = EventSourceIdentity::session(session_id.clone());

    let teardown_authorization = loop {
        // Between commands and turns: publish what observers may read
        // without waiting on this task.
        control.publish_transcript_authority(&agent, transcript_authority_generation);
        control.publish_visible_tool_defs(&agent);
        let cmd = tokio::select! {
            biased;
            () = control.shutdown_notify.notified() => {
                break drain_session_task_commands(
                    &mut commands,
                    &mut agent,
                    &session_id,
                    &control,
                    &next_seq,
                    &source,
                    &mut transcript_authority_generation,
                )
                .await;
            }
            command = commands.recv() => command,
        };
        let Some(cmd) = cmd else {
            let shutdown_projection = {
                let mut slot = lock_turn_admission(&control.turn_admission);
                slot.request_shutdown().map(|_| slot.projection())
            };
            let projection = match shutdown_projection {
                Ok(projection) => projection,
                Err(error) => {
                    tracing::error!(
                        %error,
                        %session_id,
                        "closed session command channel could not enter generated shutdown state; actor parked"
                    );
                    std::future::pending::<TurnAdmissionProjection>().await
                }
            };
            control.state_tx.send_replace(projection);
            break drain_session_task_commands(
                &mut commands,
                &mut agent,
                &session_id,
                &control,
                &next_seq,
                &source,
                &mut transcript_authority_generation,
            )
            .await;
        };
        if cmd.advances_transcript_authority_generation() {
            transcript_authority_generation = transcript_authority_generation.saturating_add(1);
        }

        match cmd {
            SessionCommand::StartTurn {
                prompt,
                system_messages,
                injected_context,
                runtime,
                run_context,
                event_tx,
                result_tx,
                active_admission,
            } => {
                let runtime = *runtime;
                let RuntimeTurnRunContext {
                    run_id: dispatched_run_id,
                    run_start_input_ids,
                    resume_receipt,
                    resume_interrupted_calls,
                } = *run_context;
                // The run a runtime dispatched, kept for the operator-instruction
                // run start before a resumed run's dispatch consumes it. An
                // entry names the run the agent itself runs: this one when the
                // runtime started it, else one the agent picks.
                let instruction_run_id = dispatched_run_id.clone();
                let work_authorization = runtime.work_authorization;
                let metadata = runtime.turn_metadata;
                let render_metadata = metadata
                    .as_ref()
                    .and_then(|metadata| metadata.render_metadata.clone());
                let handling_mode = metadata
                    .as_ref()
                    .and_then(|metadata| metadata.handling_mode)
                    .unwrap_or(runtime.handling_mode);
                let skill_references = metadata
                    .as_ref()
                    .and_then(|metadata| metadata.skill_references.clone());
                // The metadata's overlay stands before the request's flat
                // one, except where it holds only the runtime's statements
                // about the turn: those are nobody's tool selection, and
                // the flat overlay then decides the turn's tools.
                let turn_tool_overlay =
                    meerkat_core::service::TurnToolOverlay::of_turn_metadata_or_request(
                        metadata
                            .as_ref()
                            .and_then(|metadata| metadata.turn_tool_overlay.clone()),
                        runtime.turn_tool_overlay,
                    );
                // #345 / dogma K13: forward the full typed keep-alive
                // tri-state to the machine. The metadata carrier is
                // `Option<KeepAliveDirective>`: Enable(policy) -> Enable,
                // Disable -> Disable, absent -> Preserve. No collapse.
                let keep_alive_request =
                    match metadata.as_ref().and_then(|metadata| metadata.keep_alive) {
                        Some(
                            meerkat_core::lifecycle::run_primitive::KeepAliveDirective::Enable(_),
                        ) => RuntimeKeepAliveRequest::Enable,
                        Some(
                            meerkat_core::lifecycle::run_primitive::KeepAliveDirective::Disable,
                        ) => RuntimeKeepAliveRequest::Disable,
                        None => RuntimeKeepAliveRequest::Preserve,
                    };
                let typed_turn_appends = runtime.typed_turn_appends;
                let prompt = if typed_turn_appends.is_empty() {
                    prompt
                } else {
                    meerkat_core::lifecycle::run_primitive::model_projection_content_input_from_conversation_appends(
                        &typed_turn_appends,
                    )
                };
                let execution_kind = metadata
                    .as_ref()
                    .and_then(|metadata| metadata.execution_kind);
                let request_reasoning = metadata
                    .as_ref()
                    .and_then(|metadata| metadata.request_reasoning_disposition);
                let transcript_identity = metadata
                    .as_ref()
                    .and_then(|metadata| metadata.transcript_message_identity());
                let request_contexts = metadata
                    .as_ref()
                    .map(|metadata| {
                        metadata
                            .transient_turn_context
                            .iter()
                            .chain(metadata.request_only_context.iter())
                            .chain(metadata.transient_turn_context_appends.iter())
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                // `active_admission` is held for the whole turn. On any
                // pre-run failure path below it simply drops at the end of
                // this arm: the final lease release settles staged-restore
                // vs capacity-release through the registry-owned promotion
                // status, so there is no shell-side restore flag plumbing.
                let dispatch_authorization = {
                    let mut slot = lock_turn_admission(&control.turn_admission);
                    slot.authorize_start_turn_dispatch()
                };
                match dispatch_authorization {
                    Ok(StartTurnDispatchAuthorization::Authorized) => {}
                    Ok(StartTurnDispatchAuthorization::Cancelled) => {
                        let _ =
                            result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                                Err(meerkat_core::error::AgentError::Cancelled),
                            ));
                        continue;
                    }
                    Err(error) => {
                        let _ =
                            result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                                Err(meerkat_core::error::AgentError::InternalError(format!(
                                    "generated turn authority rejected dispatch: {error}"
                                ))),
                            ));
                        continue;
                    }
                }

                // Every runtime-backed turn's metadata arrives here. A turn
                // that names a reasoning effort level runs only on a session
                // that is already at it: nothing below applies the field, so
                // a turn whose executor did not is refused, never run without
                // it. Nothing was consumed yet; the admitted turn rolls back.
                let session_reasoning_effort = control
                    .llm_identity_tx
                    .borrow()
                    .provider_params
                    .as_ref()
                    .and_then(|params| params.reasoning_effort);
                if let Some(refusal) = unapplied_turn_reasoning_effort(
                    metadata
                        .as_ref()
                        .and_then(|metadata| metadata.reasoning_effort.as_ref()),
                    session_reasoning_effort,
                ) {
                    abort_admitted_turn(&control);
                    let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                        Err(refusal),
                    ));
                    continue;
                }

                let mut consumed_deferred_inputs = {
                    let mut guard = lock_deferred_turn_state(&deferred_turn_state);
                    guard.consume_for_started_turn()
                };
                // The staged create-time prompt lands in the rows this turn
                // commits, and the run-start hooks and `RunStarted` see exactly
                // those rows. A turn carrying directed interaction custody is
                // refused while a prompt is staged; every refusal restores it.
                let directed_turn = metadata
                    .as_ref()
                    .is_some_and(|metadata| !metadata.directed_interaction_ids.is_empty());
                let lowered = lower_staged_initial_prompt(
                    consumed_deferred_inputs
                        .pending_initial_prompt()
                        .map(|staged| &staged.prompt),
                    prompt,
                    typed_turn_appends,
                    directed_turn,
                );
                let (prompt, typed_turn_appends) = match lowered {
                    Ok(lowered) => lowered,
                    Err(error) => {
                        restore_deferred_turn_inputs(
                            &deferred_turn_state,
                            consumed_deferred_inputs,
                        );
                        abort_admitted_turn(&control);
                        let _ = result_tx.send(
                            SessionTurnExecutionOutcome::without_machine_terminal(Err(error)),
                        );
                        continue;
                    }
                };
                let flattened_tool_results = consumed_deferred_inputs
                    .pending_tool_results()
                    .iter()
                    .flat_map(|pending| pending.results.clone())
                    .collect::<Vec<_>>();
                // Consumed tool-results count; the SAME value feeds the staging
                // disposition and the apply authorization so the two agree.
                let pending_tool_results_count =
                    u64::try_from(flattened_tool_results.len()).unwrap_or(u64::MAX);

                let resolution = {
                    let mut slot = lock_turn_admission(&control.turn_admission);
                    slot.resolve_start_turn_disposition(
                        execution_kind,
                        &prompt,
                        agent.observed_session_tail(),
                        pending_tool_results_count,
                    )
                };
                let resolution = match resolution {
                    Ok(StartTurnDispositionOutcome::Resolved(resolution)) => resolution,
                    Ok(StartTurnDispositionOutcome::ShutdownTerminal(_)) => {
                        // Machine entered ShuttingDown between claim and
                        // disposition: archive raced the admitted window.
                        // Restore deferred inputs and cancel the waiter.
                        restore_deferred_turn_inputs(
                            &deferred_turn_state,
                            consumed_deferred_inputs,
                        );
                        let _ =
                            result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                                Err(meerkat_core::error::AgentError::Cancelled),
                            ));
                        continue;
                    }
                    Err(error) => {
                        restore_deferred_turn_inputs(
                            &deferred_turn_state,
                            consumed_deferred_inputs,
                        );
                        abort_admitted_turn(&control);
                        let _ =
                            result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                                Err(meerkat_core::error::AgentError::InternalError(format!(
                                    "illegal start-turn disposition transition: {error}"
                                ))),
                            ));
                        continue;
                    }
                };
                let disposition = resolution.disposition;
                if matches!(disposition, StartTurnDisposition::NoPendingBoundary) {
                    let terminal = resolution.public_terminal;
                    restore_deferred_turn_inputs(&deferred_turn_state, consumed_deferred_inputs);
                    abort_admitted_turn(&control);
                    let result = if terminal == Some(StartTurnPublicTerminal::NoPendingBoundary) {
                        Err(meerkat_core::error::AgentError::NoPendingBoundary)
                    } else {
                        Err(meerkat_core::error::AgentError::InternalError(
                            "generated turn authority omitted NoPendingBoundary terminal witness"
                                .to_string(),
                        ))
                    };
                    let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                        result,
                    ));
                    continue;
                }
                if let Some(terminal) = resolution.public_terminal {
                    restore_deferred_turn_inputs(&deferred_turn_state, consumed_deferred_inputs);
                    abort_admitted_turn(&control);
                    let _ = result_tx.send(
                        SessionTurnExecutionOutcome::without_machine_terminal(Err(
                            meerkat_core::error::AgentError::InternalError(format!(
                                "generated turn authority emitted terminal {terminal:?} for runnable disposition {disposition:?}"
                            )),
                        )),
                    );
                    continue;
                }
                if matches!(disposition, StartTurnDisposition::RunPending)
                    && !injected_context.is_empty()
                {
                    // A pending continuation replays the existing boundary;
                    // there is no user message to attach injected context to.
                    // Fail closed rather than silently dropping host-provided
                    // context.
                    restore_deferred_turn_inputs(&deferred_turn_state, consumed_deferred_inputs);
                    abort_admitted_turn(&control);
                    let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                        Err(meerkat_core::error::AgentError::ConfigError(
                            "injected_context is not supported on a pending continuation turn"
                                .to_string(),
                        )),
                    ));
                    continue;
                }
                // A resumed run re-enters the run its session's cursor names.
                // It needs the run the runtime resumed and the receipt its
                // next checkpoint chains from, and it appends nothing: no
                // injected context and no staged callback results, which
                // belong to a pending continuation of an ended run.
                let mut resume_target = None;
                if matches!(disposition, StartTurnDisposition::ResumeRun) {
                    let refusal = if !injected_context.is_empty() {
                        Some(meerkat_core::error::AgentError::ConfigError(
                            "injected_context is not supported on a resumed run".to_string(),
                        ))
                    } else if pending_tool_results_count > 0 {
                        Some(meerkat_core::error::AgentError::InternalError(
                            "a resumed run found staged callback tool results; they belong to a \
                             pending continuation, not to an open run"
                                .to_string(),
                        ))
                    } else {
                        match (dispatched_run_id, resume_receipt) {
                            (Some(run_id), Some(receipt)) => {
                                resume_target = Some((run_id, receipt));
                                None
                            }
                            _ => Some(meerkat_core::error::AgentError::InternalError(
                                "a resumed run was dispatched without its run and checkpoint receipt"
                                    .to_string(),
                            )),
                        }
                    };
                    if let Some(refusal) = refusal {
                        restore_deferred_turn_inputs(
                            &deferred_turn_state,
                            consumed_deferred_inputs,
                        );
                        abort_admitted_turn(&control);
                        let _ = result_tx.send(
                            SessionTurnExecutionOutcome::without_machine_terminal(Err(refusal)),
                        );
                        continue;
                    }
                }
                if matches!(
                    disposition,
                    StartTurnDisposition::RunPending | StartTurnDisposition::ResumeRun
                ) {
                    // A pending continuation replays the existing boundary and
                    // a resumed run re-enters its open run; neither commits a
                    // user row, so neither can deliver the staged prompt: keep
                    // it pending for the next content turn.
                    restore_deferred_turn_inputs(
                        &deferred_turn_state,
                        consumed_deferred_inputs.take_initial_prompt(),
                    );
                }
                let persist_runtime_keep_alive = {
                    let mut slot = lock_turn_admission(&control.turn_admission);
                    slot.resolve_runtime_keep_alive(keep_alive_request)
                };
                let persist_runtime_keep_alive = match persist_runtime_keep_alive {
                    Ok(RuntimeKeepAliveOutcome::Decided(decision)) => decision,
                    Ok(RuntimeKeepAliveOutcome::ShutdownTerminal(_)) => {
                        // Machine entered ShuttingDown between disposition and
                        // keep-alive: archive raced in the admitted window.
                        restore_deferred_turn_inputs(
                            &deferred_turn_state,
                            consumed_deferred_inputs,
                        );
                        let _ =
                            result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                                Err(meerkat_core::error::AgentError::Cancelled),
                            ));
                        continue;
                    }
                    Err(error) => {
                        restore_deferred_turn_inputs(
                            &deferred_turn_state,
                            consumed_deferred_inputs,
                        );
                        abort_admitted_turn(&control);
                        let _ =
                            result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                                Err(meerkat_core::error::AgentError::InternalError(format!(
                                    "generated turn authority rejected keep_alive intent: {error}"
                                ))),
                            ));
                        continue;
                    }
                };

                agent.set_skill_references(skill_references);
                // While the build's report is still owed to an answer, keep
                // the inputs this turn applies before the agent takes them:
                // the turn that ends with a run result answers for the build.
                let inputs_owed_an_answer = lock_build_report(&control.build_report)
                    .awaits_answering_turn()
                    .then(|| run_start_input_ids.clone());
                // Every runtime dispatch names the inputs it bound to its run;
                // a direct turn names none, which also clears the previous
                // run's.
                agent.set_run_start_input_ids(run_start_input_ids);
                // A cursor resume passes its calls with the receipt.
                // An input restart uses the same private runtime facts.
                let interrupted = if resume_target.is_none() {
                    resume_interrupted_calls.as_deref()
                } else {
                    None
                };
                if let Err(error) = agent.set_run_start_interrupted_calls(interrupted) {
                    restore_deferred_turn_inputs(&deferred_turn_state, consumed_deferred_inputs);
                    abort_admitted_turn(&control);
                    let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                        Err(error),
                    ));
                    continue;
                }
                if let Err(error) = agent.set_turn_tool_overlay(turn_tool_overlay) {
                    restore_deferred_turn_inputs(&deferred_turn_state, consumed_deferred_inputs);
                    abort_admitted_turn(&control);
                    let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                        Err(error),
                    ));
                    continue;
                }
                if let Err(error) = agent.set_turn_request_reasoning(request_reasoning) {
                    let _ = agent.set_turn_tool_overlay(None);
                    restore_deferred_turn_inputs(&deferred_turn_state, consumed_deferred_inputs);
                    abort_admitted_turn(&control);
                    let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                        Err(error),
                    ));
                    continue;
                }
                // The canonical SessionDocumentMachine owns the authorized
                // apply count; the agent's apply becomes the gated effect
                // handler. Fail closed: a machine drive error, an absent verdict,
                // or a count that disagrees with the staged disposition takes the
                // same pre-run failure path as a rejected apply (and never
                // commits the pending results).
                let apply_authorization = {
                    let mut authority = SessionDocumentMachineAuthority::new();
                    authority
                        .apply_pending_tool_results(
                            SessionDocumentKey::new(session_id.to_string()),
                            pending_tool_results_count,
                        )
                        .map_err(|err| {
                            meerkat_core::error::AgentError::InternalError(format!(
                                "generated session document authority rejected pending \
                                 tool-results apply: {err}"
                            ))
                        })
                        .and_then(|effects| {
                            effects
                                .iter()
                                .find_map(|effect| match effect {
                                    SessionDocumentEffect::SessionToolResultsApplied {
                                        applied_count,
                                        ..
                                    } => Some(*applied_count),
                                    _ => None,
                                })
                                .ok_or_else(|| {
                                    meerkat_core::error::AgentError::InternalError(
                                        "generated session document authority returned no \
                                         pending tool-results apply verdict"
                                            .to_string(),
                                    )
                                })
                        })
                        .and_then(|applied_count| {
                            if applied_count == pending_tool_results_count {
                                Ok(())
                            } else {
                                Err(meerkat_core::error::AgentError::InternalError(format!(
                                    "generated session document authority authorized \
                                     {applied_count} pending tool-results but the staged \
                                     disposition consumed {pending_tool_results_count}"
                                )))
                            }
                        })
                };
                let apply_result = match apply_authorization {
                    Ok(()) => agent.apply_pending_tool_results(flattened_tool_results),
                    Err(error) => Err(error),
                };
                if let Err(error) = apply_result {
                    let _ = agent.set_turn_tool_overlay(None);
                    restore_deferred_turn_inputs(&deferred_turn_state, consumed_deferred_inputs);
                    abort_admitted_turn(&control);
                    let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                        Err(error),
                    ));
                    continue;
                }
                match persist_runtime_keep_alive {
                    crate::turn_admission::RuntimeKeepAlivePersistenceDecision::PersistEnabled => {
                        agent.update_keep_alive(true);
                    }
                    crate::turn_admission::RuntimeKeepAlivePersistenceDecision::PersistDisabled => {
                        agent.update_keep_alive(false);
                    }
                    crate::turn_admission::RuntimeKeepAlivePersistenceDecision::PreserveExisting => {}
                }
                let begin_outcome = {
                    let mut slot = lock_turn_admission(&control.turn_admission);
                    slot.begin().map(|outcome| (outcome, slot.projection()))
                };
                match begin_outcome {
                    Ok((BeginOutcome::Running, projection)) => {
                        control.state_tx.send_replace(projection);
                        // Operator instructions apply at a fresh run start,
                        // before any input of the run: the session-document
                        // authority decides, and the one coalesced entry lands
                        // at the tail (after a pending tail the run continues
                        // from). A resumed run applies nothing.
                        let instruction_run_start = match disposition {
                            StartTurnDisposition::RunContentTurn
                            | StartTurnDisposition::RunPending => {
                                meerkat_core::InstructionRunStart::FreshRun
                            }
                            StartTurnDisposition::ResumeRun => {
                                meerkat_core::InstructionRunStart::ResumeRun
                            }
                            StartTurnDisposition::NoPendingBoundary => {
                                meerkat_core::InstructionRunStart::NoRun
                            }
                        };
                        // A resumed run's batch carries the system prompts its
                        // original start already appended: the provisional
                        // tail its actor was seeded from holds them, so they
                        // are not appended a second time.
                        let system_append = match agent.apply_run_start_operator_instructions(
                            instruction_run_start,
                            instruction_run_id,
                        ) {
                            Err(error) => Err(error),
                            Ok(_)
                                if system_messages.is_empty()
                                    || matches!(disposition, StartTurnDisposition::ResumeRun) =>
                            {
                                Ok(())
                            }
                            Ok(_) => agent.append_system_messages(system_messages),
                        };
                        if let Err(error) = system_append {
                            // The run never starts: the operator-instruction
                            // entry its run start applied is taken back, so
                            // the changes stay pending for the next one.
                            let taken_back = agent.conclude_run_start_operator_instructions();
                            let error = match taken_back {
                                Ok(_) => error,
                                Err(failure) => error.with_ancillary_failure(
                                    "failed to take back the operator-instruction entry of a run \
                                     that never started",
                                    failure,
                                ),
                            };
                            let _ = agent.set_turn_tool_overlay(None);
                            let resolve_projection = {
                                let mut slot = lock_turn_admission(&control.turn_admission);
                                slot.resolve().ok().map(|_| slot.projection())
                            };
                            if let Some(projection) = resolve_projection {
                                control.state_tx.send_replace(projection);
                            }
                            let finalize = {
                                let mut slot = lock_turn_admission(&control.turn_admission);
                                slot.finalize().map(|outcome| (outcome, slot.projection()))
                            };
                            let shutting_down = match finalize {
                                Ok((outcome, projection)) => {
                                    control.state_tx.send_replace(projection);
                                    outcome.next_phase == TurnAdmissionPhase::ShuttingDown
                                }
                                Err(finalize_error) => {
                                    tracing::error!(
                                        error = %finalize_error,
                                        "failed to finalize turn after System-message append refusal"
                                    );
                                    false
                                }
                            };
                            drop(active_admission);
                            let _ = result_tx.send(
                                SessionTurnExecutionOutcome::without_machine_terminal(Err(error)),
                            );
                            if shutting_down {
                                break drain_session_task_commands(
                                    &mut commands,
                                    &mut agent,
                                    &session_id,
                                    &control,
                                    &next_seq,
                                    &source,
                                    &mut transcript_authority_generation,
                                )
                                .await;
                            }
                            continue;
                        }
                        // The run is genuinely beginning: commit any in-flight
                        // staged->active promotion so the registry-owned
                        // status flips `Promoting -> Active` and the final
                        // lease release returns capacity to the gate instead
                        // of restoring the staged reservation.
                        if let Some(admission) = active_admission.as_ref() {
                            admission.commit_promotion();
                        }
                    }
                    Ok((BeginOutcome::ShutdownTerminal(_), _projection)) => {
                        // Machine entered ShuttingDown between keep-alive and
                        // begin: archive yanked the admitted window just before
                        // the run would have started.
                        let _ = agent.set_turn_tool_overlay(None);
                        restore_deferred_turn_inputs(
                            &deferred_turn_state,
                            consumed_deferred_inputs,
                        );
                        let _ =
                            result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                                Err(meerkat_core::error::AgentError::Cancelled),
                            ));
                        continue;
                    }
                    Err(error) => {
                        let _ = agent.set_turn_tool_overlay(None);
                        restore_deferred_turn_inputs(
                            &deferred_turn_state,
                            consumed_deferred_inputs,
                        );
                        let _ =
                            result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(
                                Err(meerkat_core::error::AgentError::InternalError(format!(
                                    "illegal begin-run transition: {error}"
                                ))),
                            ));
                        continue;
                    }
                }
                // A content run that publishes no `RunStarted` and leaves the
                // transcript as it found it delivered nothing: a run-start
                // veto, a refusal before the run, an interrupt before it
                // started. The staged prompt it consumed then stays pending.
                let staged_prompt_message_count = consumed_deferred_inputs
                    .pending_initial_prompt()
                    .is_some()
                    .then(|| agent.snapshot().message_count);
                let mut run_started_observed = false;
                // The run begins. What the build's report owes this turn is
                // handed over in a future of its own, boxed (see
                // `hand_the_builds_report_to_a_starting_turn`): the envelopes
                // it moves are not part of this task's poll frame, which lies
                // under every frame of the turn.
                let mut event_stream_open = hand_the_builds_report_to_a_starting_turn(
                    &control,
                    &mut agent_event_rx,
                    &next_seq,
                    &source,
                    event_tx.as_ref(),
                    inputs_owed_an_answer,
                )
                .await;

                // Scope the pinned future so its mutable borrow of `agent` is
                // released before we call `agent.snapshot()`.
                let (result, resolved_projection, interrupted, suspended) = {
                    #[cfg(not(target_arch = "wasm32"))]
                    type RunFut<'a> = std::pin::Pin<
                        Box<
                            dyn std::future::Future<
                                    Output = Result<RunResult, meerkat_core::error::AgentError>,
                                > + Send
                                + 'a,
                        >,
                    >;
                    #[cfg(target_arch = "wasm32")]
                    type RunFut<'a> = std::pin::Pin<
                        Box<
                            dyn std::future::Future<
                                    Output = Result<RunResult, meerkat_core::error::AgentError>,
                                > + 'a,
                        >,
                    >;
                    // Dispatch based on the canonical disposition computed above.
                    // NoPendingBoundary was already handled before Running state.
                    let run_fut: RunFut<'_> = match disposition {
                        StartTurnDisposition::RunContentTurn => {
                            Box::pin(agent.run_turn_with_events(
                                SessionAgentTurnInput {
                                    work_authorization,
                                    prompt,
                                    injected_context,
                                    handling_mode,
                                    render_metadata,
                                    typed_turn_appends,
                                    request_contexts,
                                    transcript_identity,
                                    execution_kind,
                                },
                                agent_event_tx.clone(),
                            ))
                        }
                        StartTurnDisposition::RunPending => {
                            Box::pin(agent.run_pending_with_events(
                                transcript_identity,
                                execution_kind,
                                request_contexts,
                                work_authorization,
                                agent_event_tx.clone(),
                            ))
                        }
                        StartTurnDisposition::ResumeRun => match resume_target.take() {
                            Some((run_id, receipt)) => Box::pin(agent.resume_run_with_events(
                                SessionAgentResumeInput {
                                    run_id,
                                    receipt,
                                    work_authorization,
                                    request_contexts,
                                    transcript_identity,
                                    interrupted_calls: resume_interrupted_calls.unwrap_or_default(),
                                },
                                agent_event_tx.clone(),
                            )),
                            // Checked before the run began; kept total rather
                            // than assumed.
                            None => Box::pin(async {
                                Err::<RunResult, _>(meerkat_core::error::AgentError::InternalError(
                                    "a resumed run lost its run and checkpoint receipt".to_string(),
                                ))
                            }),
                        },
                        StartTurnDisposition::NoPendingBoundary => {
                            // Already handled above — unreachable here.
                            unreachable!("NoPendingBoundary handled before Running state")
                        }
                    };
                    // run_fut is already Pin<Box<...>>, no tokio::pin! needed.
                    let mut run_fut = run_fut;
                    let mut interrupted = false;
                    let mut resolved_projection = None;

                    let r = loop {
                        if lock_turn_admission(&control.turn_admission).interrupt_pending() {
                            interrupted = true;
                            break Err(meerkat_core::error::AgentError::Cancelled);
                        }
                        let interrupt_wait = control.interrupt_notify.notified();
                        tokio::pin!(interrupt_wait);
                        if lock_turn_admission(&control.turn_admission).interrupt_pending() {
                            interrupted = true;
                            break Err(meerkat_core::error::AgentError::Cancelled);
                        }
                        tokio::select! {
                            result = &mut run_fut => {
                                let mut slot = lock_turn_admission(&control.turn_admission);
                                if slot.interrupt_pending() {
                                    interrupted = true;
                                    break Err(meerkat_core::error::AgentError::Cancelled);
                                }
                                resolved_projection = slot.resolve().ok().map(|_| slot.projection());
                                break result;
                            }
                            () = &mut interrupt_wait => {
                                let interrupt_pending =
                                    lock_turn_admission(&control.turn_admission).interrupt_pending();
                                if interrupt_pending {
                                    interrupted = true;
                                    break Err(meerkat_core::error::AgentError::Cancelled);
                                }
                            }
                            Some(event) = agent_event_rx.recv() => {
                                run_started_observed |= matches!(
                                    event,
                                    AgentEvent::RunStarted { .. } | AgentEvent::RunResumed { .. }
                                );
                                let envelope = stamp_event_envelope(
                                    &next_seq,
                                    &source,
                                    event,
                                );
                                control.publish_session_event(envelope.clone()).await;
                                if event_stream_open
                                    && let Some(ref tx) = event_tx
                                    && tx.send(envelope).await.is_err()
                                {
                                    event_stream_open = false;
                                    tracing::warn!("session event stream receiver dropped; continuing without streaming events");
                                }
                            }
                        }
                    };
                    drop(run_fut);
                    // Clear the exact work context synchronously before custom
                    // cancellation callbacks or event publication can suspend.
                    agent.clear_work_authorization();
                    // An interrupt asked as a suspension (by a graceful
                    // requeue stop, or by the session's checkpointer for a
                    // store fence gap) ends the dropped run suspended: no
                    // terminal and no closing write, so its last round commit
                    // stays its resume point. An agent without durable rounds
                    // cannot suspend, and its run is cancelled as for a hard
                    // interrupt.
                    let suspension = if interrupted
                        && lock_turn_admission(&control.turn_admission).suspend_requested()
                    {
                        agent.suspend_dropped_run()
                    } else {
                        None
                    };
                    // What the dropped run's turn answers, and whether the run
                    // still owes the cancelled terminal a hard interrupt
                    // publishes.
                    let (resumable_suspension, cancel_dropped) = match &suspension {
                        Some(meerkat_core::DroppedRunSuspension::Resumable { run_id }) => {
                            (Some(run_id.clone()), false)
                        }
                        // Past its final save the run's work is committed and
                        // nothing is left to resume, and a run that takes no
                        // round commits cannot be suspended: the suspension
                        // cleared nothing of either, and each ends as a stop
                        // ends it, cancelled with its terminal on the stream
                        // (none if the run already published one). Its inputs
                        // are never requeued; past the final save, the next
                        // start's recovery commits that save.
                        Some(
                            meerkat_core::DroppedRunSuspension::PastFinalSave { .. }
                            | meerkat_core::DroppedRunSuspension::NotResumable { .. },
                        )
                        | None => (None, interrupted),
                    };
                    let mut dropped_run_terminal = if cancel_dropped {
                        let terminal = agent.cancel_dropped_run();
                        // The cancel realized the run's end: its run-scoped
                        // tool grants end with it, before its terminal is
                        // published.
                        agent.end_dropped_run_tool_grants().await;
                        terminal
                    } else {
                        None
                    };
                    let r = match &resumable_suspension {
                        Some(run_id) => Err(meerkat_core::error::AgentError::RunSuspended {
                            run_id: run_id.clone(),
                        }),
                        None => r,
                    };

                    // Drain any remaining events, then publish the dropped
                    // run's terminal after everything the run had queued.
                    while let Some(event) = agent_event_rx
                        .try_recv()
                        .ok()
                        .or_else(|| dropped_run_terminal.take())
                    {
                        run_started_observed |= matches!(
                            event,
                            AgentEvent::RunStarted { .. } | AgentEvent::RunResumed { .. }
                        );
                        let envelope = stamp_event_envelope(&next_seq, &source, event);
                        control.publish_session_event(envelope.clone()).await;
                        if event_stream_open
                            && let Some(ref tx) = event_tx
                            && tx.send(envelope).await.is_err()
                        {
                            event_stream_open = false;
                            tracing::warn!(
                                "session event stream receiver dropped while draining events"
                            );
                        }
                    }

                    (
                        r,
                        resolved_projection,
                        interrupted,
                        resumable_suspension.is_some(),
                    )
                }; // run_fut dropped here

                let (result, mut post_run_cleanup_failed) =
                    match agent.settle_inflight_sticky_model_fallback().await {
                        Ok(()) => (result, false),
                        Err(error) => (Err(error), true),
                    };
                // The settlement publishes a fallback it committed on the
                // agent's channel after the drain above: forward it with this
                // turn, so it does not wait in the channel for the next one.
                while let Ok(event) = agent_event_rx.try_recv() {
                    let envelope = stamp_event_envelope(&next_seq, &source, event);
                    control.publish_session_event(envelope.clone()).await;
                    if event_stream_open
                        && let Some(ref tx) = event_tx
                        && tx.send(envelope).await.is_err()
                    {
                        event_stream_open = false;
                    }
                }
                // A suspended run keeps its uncommitted compaction stages, as a
                // crash keeps them: the next start reconciles them with the
                // run's provisional tail.
                let result = if interrupted && !suspended {
                    match agent.abort_uncommitted_compaction_projections().await {
                        Ok(()) => result,
                        Err(abort_error) => {
                            post_run_cleanup_failed = true;
                            match result {
                                Err(primary) => Err(primary.with_ancillary_failure(
                                    "failed to abort hard-interrupted compaction projection",
                                    abort_error,
                                )),
                                Ok(_) => Err(abort_error),
                            }
                        }
                    }
                } else {
                    result
                };
                if let Some(identity) = agent.durable_llm_identity() {
                    control.llm_identity_tx.send_replace(identity);
                }

                let (result, result_identity_failed) = match result {
                    Ok(run_result) if run_result.session_id != session_id => (
                        Err(meerkat_core::error::AgentError::InternalError(format!(
                            "agent turn returned session {}, expected {session_id}",
                            run_result.session_id
                        ))),
                        true,
                    ),
                    result => (result, false),
                };
                let machine_terminal_failure = agent.take_runtime_terminal_failure_witness();
                let resolve_projection = resolved_projection.or_else(|| {
                    let mut slot = lock_turn_admission(&control.turn_admission);
                    slot.resolve().ok().map(|_| slot.projection())
                });
                if let Some(projection) = resolve_projection {
                    control.state_tx.send_replace(projection);
                }

                // The agent reports whether its run started: the
                // operator-instruction entry a run start applied for a run
                // that never started (a refusal or a veto before it, an
                // interrupt before it began) is taken back, so no entry names
                // a run that never ran and the changes stay pending for the
                // next run start.
                let taken_back = agent.conclude_run_start_operator_instructions();
                let (result, entry_taken_back) = match taken_back {
                    Ok(taken_back) => (result, taken_back),
                    Err(failure) => (
                        Err(match result {
                            Err(primary) => primary.with_ancillary_failure(
                                "failed to take back the operator-instruction entry of a run \
                                 that never started",
                                failure,
                            ),
                            Ok(_) => failure,
                        }),
                        false,
                    ),
                };

                // Update cached summary
                let snap = agent.snapshot();
                // The entry taken back was appended before the run, not by it.
                let message_count_after_run = snap.message_count + usize::from(entry_taken_back);
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
                if let Some(message_count_before_run) = staged_prompt_message_count
                    && result.is_err()
                    && !run_started_observed
                    && message_count_after_run == message_count_before_run
                {
                    restore_deferred_turn_inputs(
                        &deferred_turn_state,
                        consumed_deferred_inputs.take_initial_prompt(),
                    );
                }

                // Release the turn lock AFTER setting state to Idle and
                // updating the summary, so the next caller sees consistent state.
                let (result, cleanup_failed) = if let Err(error) = agent.set_turn_tool_overlay(None)
                {
                    tracing::error!(
                        error = %error,
                        "failed to clear turn tool overlay; failing turn to avoid stale scope"
                    );
                    let result = match result {
                        Err(primary) if primary.requires_session_teardown() => Err(primary
                            .with_ancillary_failure("failed to clear turn tool overlay", &error)),
                        _ => Err(error),
                    };
                    (result, true)
                } else {
                    (result, result_identity_failed || post_run_cleanup_failed)
                };
                let finalize = {
                    let mut slot = lock_turn_admission(&control.turn_admission);
                    let finalize = slot.finalize();
                    finalize.map(|outcome| (outcome, slot.projection()))
                };
                let shutting_down = match finalize {
                    Ok((outcome, projection)) => {
                        control.state_tx.send_replace(projection);
                        outcome.next_phase == TurnAdmissionPhase::ShuttingDown
                    }
                    Err(error) => {
                        tracing::error!(
                            error = %error,
                            "failed to finalize session turn admission state"
                        );
                        false
                    }
                };
                drop(active_admission);
                // Recorded before the turn's waiter hears: an answer of this
                // turn reads the build's report by its input, and only a turn
                // that ends with a run result has an answer to carry it.
                lock_build_report(&control.build_report).turn_ended(result.is_ok());
                let _ = result_tx.send(SessionTurnExecutionOutcome {
                    result,
                    machine_terminal_failure: if cleanup_failed {
                        Ok(None)
                    } else {
                        machine_terminal_failure
                    },
                });
                if shutting_down {
                    // D1: drain queued admission work before exiting.
                    break drain_session_task_commands(
                        &mut commands,
                        &mut agent,
                        &session_id,
                        &control,
                        &next_seq,
                        &source,
                        &mut transcript_authority_generation,
                    )
                    .await;
                }
            }
            // Every command that is not a turn is handled in a future of its
            // own, boxed (see `session_task_command`): what its arms hold is
            // not part of this task's poll frame, which lies under every frame
            // of a turn.
            command => {
                session_task_command(
                    command,
                    SessionTaskCommandScope {
                        agent: &mut agent,
                        session_id: &session_id,
                        agent_event_rx: &mut agent_event_rx,
                        deferred_turn_state: &deferred_turn_state,
                        control: &control,
                        next_seq: &next_seq,
                        source: &source,
                        runtime_interaction_terminals: &mut runtime_interaction_terminals,
                        transcript_authority_generation,
                    },
                )
                .await;
            }
        }
    };
    // An ordinary exit releases what the agent owned before it is reported.
    // This is not a cleanup receipt: a panic or abort skips it, a removed-
    // exit join discards the task's JoinError, and `complete_task_exit` is a
    // unit marker, so an observed exit does not prove the release completed.
    agent.release_owned_resources().await;
    teardown_authorization.complete_task_exit();
}

#[cfg(not(target_arch = "wasm32"))]
type BuildReportHandOverFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>>;
#[cfg(target_arch = "wasm32")]
type BuildReportHandOverFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = bool> + 'a>>;

/// [`hand_the_builds_report_to_a_starting_turn_unboxed`], built and boxed in
/// its own frame: the session task starts every turn through it.
///
/// A turn's whole path is polled beneath the session task's poll frame, and
/// at opt-level 0 that frame reserves a slot for every value its function
/// moves (see [`session_task_command`]). The hand-over moves event envelopes
/// by value, into the session's stream and into the turn's own sink. Only
/// the first turn after a build has any to move, and it moves them before
/// its run begins; inline, their slots lay under every frame of every turn.
/// Here they belong to a frame that exists only while the hand-over runs.
#[inline(never)]
fn hand_the_builds_report_to_a_starting_turn<'a>(
    control: &'a SessionTaskControl,
    agent_event_rx: &'a mut mpsc::Receiver<AgentEvent>,
    next_seq: &'a SessionEventLine,
    source: &'a EventSourceIdentity,
    event_tx: Option<&'a mpsc::Sender<EventEnvelope<AgentEvent>>>,
    inputs_owed_an_answer: Option<Vec<InputId>>,
) -> BuildReportHandOverFuture<'a> {
    Box::pin(hand_the_builds_report_to_a_starting_turn_unboxed(
        control,
        agent_event_rx,
        next_seq,
        source,
        event_tx,
        inputs_owed_an_answer,
    ))
}

/// A turn's run begins: what the build's report owes it. Awaited through
/// [`hand_the_builds_report_to_a_starting_turn`], its boxed form.
///
/// If the turn is the first after the build, what is still queued outside a
/// turn is published (nothing, where the build's publication already ran),
/// and the turn's own sink, `event_tx`, is given what it is owed, once and
/// ahead of the run's events. A later turn is owed nothing.
/// `inputs_owed_an_answer` are the inputs the turn applies, given while the
/// build's list of skills is still owed to an answer.
///
/// Returns whether the turn's own sink still takes events: `false` once its
/// receiver is gone, and the turn then runs without streaming to it.
async fn hand_the_builds_report_to_a_starting_turn_unboxed(
    control: &SessionTaskControl,
    agent_event_rx: &mut mpsc::Receiver<AgentEvent>,
    next_seq: &SessionEventLine,
    source: &EventSourceIdentity,
    event_tx: Option<&mpsc::Sender<EventEnvelope<AgentEvent>>>,
    inputs_owed_an_answer: Option<Vec<InputId>>,
) -> bool {
    if lock_build_report(&control.build_report).awaits_first_turn() {
        control
            .publish_events_queued_outside_a_turn(
                agent_event_rx,
                next_seq,
                source,
                PublishedOutsideATurn::ForTheBuild,
            )
            .await;
    }
    let owed_to_this_turn =
        lock_build_report(&control.build_report).turn_started(inputs_owed_an_answer);
    let Some(event_tx) = event_tx else {
        return true;
    };
    for envelope in owed_to_this_turn {
        if event_tx.send(envelope).await.is_err() {
            tracing::warn!(
                "session event stream receiver dropped; continuing without streaming events"
            );
            return false;
        }
    }
    true
}

/// What a command of the session task that is not a turn reads and changes:
/// the task's own values, lent for one command
/// (see [`session_task_command`]).
struct SessionTaskCommandScope<'a, A> {
    agent: &'a mut A,
    session_id: &'a SessionId,
    agent_event_rx: &'a mut mpsc::Receiver<AgentEvent>,
    deferred_turn_state: &'a Arc<std::sync::Mutex<SessionDeferredTurnState>>,
    control: &'a SessionTaskControl,
    next_seq: &'a SessionEventLine,
    source: &'a EventSourceIdentity,
    runtime_interaction_terminals: &'a mut RuntimeInteractionTerminalJournal,
    /// The task's transcript authority generation, after this command
    /// advanced it.
    transcript_authority_generation: u64,
}

#[cfg(not(target_arch = "wasm32"))]
type SessionTaskCommandFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>;
#[cfg(target_arch = "wasm32")]
type SessionTaskCommandFuture<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>>;

/// [`session_task_command_unboxed`], built and boxed in its own frame: the
/// session task handles every command that is not a turn through it.
///
/// A turn's whole path is polled beneath the session task's poll frame, and
/// at opt-level 0 a poll frame reserves a slot for every local of every arm
/// of its function. With the commands' arms inline, close to half of that
/// frame was theirs (160 KB of 343 KB in the build the worker-stack rows of
/// `meerkat-mob-mcp`, `tests/fork_relink.rs`, measure), under every frame of
/// a turn that uses none of it. Here their locals belong to a frame that
/// exists only while a command is handled, and their state lives on the heap
/// for that time. Nothing about the handling changes: the task awaits the
/// future where the arm stood, polls it to completion and drops it there.
#[inline(never)]
fn session_task_command<A: SessionAgent>(
    cmd: SessionCommand,
    scope: SessionTaskCommandScope<'_, A>,
) -> SessionTaskCommandFuture<'_> {
    Box::pin(session_task_command_unboxed(cmd, scope))
}

/// One command of the session task that is not a turn. Awaited through
/// [`session_task_command`], its boxed form.
async fn session_task_command_unboxed<A: SessionAgent>(
    cmd: SessionCommand,
    scope: SessionTaskCommandScope<'_, A>,
) {
    let SessionTaskCommandScope {
        agent,
        session_id,
        agent_event_rx,
        deferred_turn_state,
        control,
        next_seq,
        source,
        runtime_interaction_terminals,
        transcript_authority_generation,
    } = scope;
    match cmd {
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::RetireMcpServer {
            expected_actor,
            attempt,
            reply_tx,
        } => {
            let result = if expected_actor.is_live()
                && expected_actor.same_incarnation(&control.actor_witness)
            {
                agent.retire_mcp_server(&attempt).await
            } else {
                Err(meerkat_core::mcp_attachment::LiveMcpAttachError::Refused(
                    meerkat_core::mcp_attachment::McpAttachmentRefusal::NotCurrent,
                ))
            };
            let _ = reply_tx.send(result);
        }
        SessionCommand::AttachMcpServer {
            expected_actor,
            attachment,
            reply_tx,
        } => {
            let outcome = if expected_actor.is_live()
                && expected_actor.same_incarnation(&control.actor_witness)
            {
                // The attempt is observed only through this exact actor
                // incarnation.
                agent
                    .attach_mcp_server(*attachment)
                    .await
                    .map(|receipt| ActorBoundAttempt::bind(receipt, expected_actor.clone()))
            } else {
                Err(meerkat_core::mcp_attachment::LiveMcpAttachError::Refused(
                    meerkat_core::mcp_attachment::McpAttachmentRefusal::NotCurrent,
                ))
            };
            let _ = reply_tx.send(outcome);
        }
        SessionCommand::PinControllerClient {
            expected_actor,
            reply_tx,
        } => {
            let controller = if expected_actor.is_live()
                && expected_actor.same_incarnation(&control.actor_witness)
            {
                agent.pin_controller_client()
            } else {
                None
            };
            let _ = reply_tx.send(controller.ok_or_else(|| AgentError::OperationRefused {
                refusal: meerkat_core::authorization::OperationRefused::new(
                    meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
                ),
            }));
        }
        SessionCommand::ValidateLiveBridgeMemberEligibility { reply_tx } => {
            let _ = reply_tx.send(agent.validate_live_bridge_member_eligibility());
        }
        SessionCommand::StartLiveBridgeOperation {
            request,
            cancellation,
            accepted_tx,
        } => {
            if let Err(error) = agent.validate_live_bridge_operation(&request) {
                let _ = accepted_tx.send(Err(error));
                return;
            }
            let execution = match agent.prepare_live_bridge_operation(request, cancellation) {
                Ok(execution) => execution,
                Err(error) => {
                    let _ = accepted_tx.send(Err(error));
                    return;
                }
            };
            let (terminal_tx, terminal_rx) = oneshot::channel();
            if accepted_tx.send(Ok(terminal_rx)).is_err() {
                return;
            }
            tokio::spawn(async move {
                let result = execution.await;
                let _ = terminal_tx.send(result);
            });
        }
        SessionCommand::ReplaceClient { client, reply_tx } => {
            let _ = reply_tx.send(agent.replace_client(client));
        }
        SessionCommand::HotSwapLlmIdentity {
            client,
            identity,
            request_policy,
            reply_tx,
        } => {
            let result = agent.hot_swap_llm_identity(client, (*identity).clone(), *request_policy);
            if result.is_ok() {
                control.llm_identity_tx.send_replace(*identity);
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::StageToolFilter { filter, reply_tx } => {
            let _ = reply_tx.send(agent.stage_external_tool_filter(filter));
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::SetToolVisibilityState { state, reply_tx } => {
            let _ = reply_tx.send(agent.set_tool_visibility_state(state.map(|state| *state)));
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::SyncSessionFromDurableSnapshot { session, reply_tx } => {
            let durable_deferred_turn_state = session.try_deferred_turn_state().map_err(|err| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to restore durable deferred-turn state during live session sync: {err}"
                ))
            });
            let result = match durable_deferred_turn_state {
                Ok(durable_deferred_turn_state) => {
                    let result = agent.sync_session_from_durable_snapshot(*session);
                    if result.is_ok()
                        && let Some(durable_deferred_turn_state) = durable_deferred_turn_state
                    {
                        *lock_deferred_turn_state(deferred_turn_state) =
                            durable_deferred_turn_state;
                    }
                    result
                }
                Err(err) => Err(err),
            };
            if result.is_ok() {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::ExportSession { reply_tx } => {
            let _ = reply_tx.send(agent.session_clone());
        }
        SessionCommand::ObserveSessionTranscriptAuthority { reply_tx } => {
            let result = agent
                .session_transcript_authority()
                .map(|snapshot| snapshot.bind_actor_generation(transcript_authority_generation));
            let _ = reply_tx.send(result);
        }
        SessionCommand::ExportSessionIfTranscriptAuthority { expected, reply_tx } => {
            let result = agent
                .session_transcript_authority()
                .map(|snapshot| snapshot.bind_actor_generation(transcript_authority_generation))
                .and_then(|current| {
                    if current == expected {
                        agent.session_clone().map(Some)
                    } else {
                        Ok(None)
                    }
                });
            let _ = reply_tx.send(result);
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::ClassifyCallbackResultIngress { results, reply_tx } => {
            let _ = reply_tx.send(agent.classify_callback_result_ingress(&results));
        }
        SessionCommand::ReconcileRuntimeCompactionProjections { intents, reply_tx } => {
            let result = agent
                .reconcile_runtime_compaction_projections(&intents)
                .await;
            // The runtime reconciles between turns, when no turn reads
            // the agent's event channel: forward what the agent queued
            // (a finalized compaction's `CompactionCompleted`) to the
            // session's event stream before the runtime hears back, so
            // it neither waits for the next turn nor ends with the actor.
            control
                .publish_events_queued_outside_a_turn(
                    agent_event_rx,
                    next_seq,
                    source,
                    PublishedOutsideATurn::ByAReconciliation,
                )
                .await;
            let _ = reply_tx.send(result);
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::PublishBuildEvents { reply_tx } => {
            // What the build queued is the build's until the first turn
            // starts. A first turn that already started (a create that runs
            // its first turn at once is asked after it) published it at its
            // own start, and what is on the channel now belongs to the
            // turns, which forward it to the stream and to their own sinks.
            if lock_build_report(&control.build_report).awaits_first_turn() {
                control
                    .publish_events_queued_outside_a_turn(
                        agent_event_rx,
                        next_seq,
                        source,
                        PublishedOutsideATurn::ForTheBuild,
                    )
                    .await;
            }
            let _ = reply_tx.send(());
        }
        SessionCommand::AbortUncommittedCompactionProjections { reply_tx } => {
            let result = agent.abort_uncommitted_compaction_projections().await;
            let _ = reply_tx.send(result);
        }
        SessionCommand::ExecutionSnapshot { reply_tx } => {
            let _ = reply_tx.send(agent.execution_snapshot());
        }
        SessionCommand::ToolScopeSnapshot { reply_tx } => {
            let _ = reply_tx.send(agent.tool_scope_snapshot());
        }
        SessionCommand::ToolCatalogView { reply_tx } => {
            let _ = reply_tx.send(agent.tool_catalog_view());
        }
        SessionCommand::VisibleToolDefs { reply_tx } => {
            let _ = reply_tx.send(agent.visible_tool_defs());
        }
        SessionCommand::ExternalToolSurfaceSnapshot { reply_tx } => {
            let _ = reply_tx.send(agent.external_tool_surface_snapshot());
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::PublishInteractionTerminalsExactBatch {
            expected_actor,
            events,
            event_store,
            reply_tx,
        } => {
            let result = publish_interaction_terminal_batch(
                session_id,
                next_seq,
                control,
                event_store.as_ref(),
                expected_actor.as_ref(),
                events,
            )
            .await;
            let _ = reply_tx.send(result);
        }
        SessionCommand::PublishBoundaryAppendsDiscarded {
            expected_actor,
            discarded,
            reply_tx,
        } => {
            let result = if discarded.session_id != *session_id
                || !expected_actor.same_incarnation(&control.actor_witness)
                || !expected_actor.is_live()
            {
                Err(SessionError::NotFound {
                    id: expected_actor.session_id().clone(),
                })
            } else {
                if !discarded.input_ids.is_empty() {
                    let event = stamp_event_envelope(
                        next_seq,
                        source,
                        AgentEvent::BoundaryAppendsDiscarded(discarded),
                    );
                    control.publish_session_event(event).await;
                }
                Ok(())
            };
            let _ = reply_tx.send(result);
        }
        SessionCommand::PublishSettledRunTerminal {
            expected_actor,
            settled,
            reply_tx,
        } => {
            let result = if settled.session_id() != session_id
                || !expected_actor.same_incarnation(&control.actor_witness)
                || !expected_actor.is_live()
            {
                Err(SessionError::NotFound {
                    id: expected_actor.session_id().clone(),
                })
            } else {
                let event = stamp_event_envelope(next_seq, source, settled.run_failed_event());
                control.publish_session_event(event).await;
                Ok(())
            };
            let _ = reply_tx.send(result);
        }
        SessionCommand::PublishRuntimeInteractionTerminals {
            expected_actor,
            events,
            reply_tx,
        } => {
            let result = if !expected_actor.same_incarnation(&control.actor_witness)
                || !expected_actor.is_live()
            {
                Err(SessionError::NotFound {
                    id: expected_actor.session_id().clone(),
                })
            } else {
                match runtime_interaction_terminals.append_exact_batch(next_seq, events) {
                    Ok((receipts, inserted)) => {
                        for envelope in inserted {
                            control.publish_session_event(envelope).await;
                        }
                        Ok(receipts)
                    }
                    Err(error) => Err(error),
                }
            };
            let _ = reply_tx.send(result);
        }
        SessionCommand::RecordLiveTerminalError { cause, reply_tx } => {
            let message = render_live_terminal_error_message(&cause);
            let failed = stamp_event_envelope(
                next_seq,
                source,
                AgentEvent::RunFailed {
                    identity: Default::default(),
                    session_id: session_id.clone(),
                    terminal_cause_kind: None,
                    error_report: meerkat_core::event::AgentErrorReport {
                        class: meerkat_core::event::AgentErrorClass::Terminal,
                        reason: None,
                        message,
                    },
                },
            );
            control.publish_session_event(failed).await;
            let _ = reply_tx.send(());
        }
        SessionCommand::RecordLiveOutputAudioDegraded { dropped, reply_tx } => {
            let truncated = stamp_event_envelope(
                next_seq,
                source,
                AgentEvent::StreamTruncated {
                    reason: meerkat_core::event::StreamTruncationReason::OutputAudioDegraded {
                        dropped,
                    },
                },
            );
            control.publish_session_event(truncated).await;
            let _ = reply_tx.send(());
        }
        SessionCommand::RecordLiveTurnAccounting {
            accounting,
            reply_tx,
        } => {
            // #1883: a failed live response commits nothing and
            // publishes no turn terminal; only its accounting is
            // recorded. Measured usage advances session usage and the
            // budget; an absent one is the routed unmeasured fact.
            let result = match accounting {
                meerkat_core::live_adapter::LiveResponseAccounting::Measured { usage } => {
                    let result = agent.record_external_turn_usage(usage);
                    if result.is_ok() {
                        let snap = agent.snapshot();
                        control.publish_summary(SessionSummaryCache {
                            updated_at: snap.updated_at,
                            message_count: snap.message_count,
                            total_tokens: snap.total_tokens,
                            usage: snap.usage,
                            last_assistant_text: snap.last_assistant_text,
                        });
                    }
                    result
                }
                meerkat_core::live_adapter::LiveResponseAccounting::Unmeasured { unmeasured } => {
                    let envelope = stamp_event_envelope(
                        next_seq,
                        source,
                        AgentEvent::TurnUsageAccountingUnmeasured {
                            session_id: session_id.clone(),
                            unmeasured,
                        },
                    );
                    control.publish_session_event(envelope).await;
                    Ok(())
                }
            };
            let _ = reply_tx.send(result);
        }
        SessionCommand::DeliverStagedPromptForLiveOpen { reply_tx } => {
            // Consume the deferred inputs, keep only the staged prompt and
            // restore the first-turn phase and staged tool results at
            // once: a live open delivers the prompt, the first turn still
            // starts the session.
            let mut consumed = {
                let mut guard = lock_deferred_turn_state(deferred_turn_state);
                guard.consume_for_started_turn()
            };
            let staged = consumed.take_initial_prompt();
            restore_deferred_turn_inputs(deferred_turn_state, consumed);
            let Some(prompt) = staged
                .pending_initial_prompt()
                .map(|pending| pending.prompt.clone())
            else {
                let _ = reply_tx.send(Ok(StagedPromptLiveOpenDelivery::NothingStaged));
                return;
            };
            let result = match agent.admit_staged_prompt_for_live_open(&prompt).await {
                Err(refusal) => {
                    restore_deferred_turn_inputs(deferred_turn_state, staged);
                    Ok(StagedPromptLiveOpenDelivery::Refused(refusal))
                }
                Ok(()) => match agent.append_external_user_content(prompt) {
                    Ok(()) => {
                        let snap = agent.snapshot();
                        control.publish_summary(SessionSummaryCache {
                            updated_at: snap.updated_at,
                            message_count: snap.message_count,
                            total_tokens: snap.total_tokens,
                            usage: snap.usage,
                            last_assistant_text: snap.last_assistant_text,
                        });
                        Ok(StagedPromptLiveOpenDelivery::Delivered)
                    }
                    Err(error) => {
                        restore_deferred_turn_inputs(deferred_turn_state, staged);
                        Err(error)
                    }
                },
            };
            let _ = reply_tx.send(result);
        }
        SessionCommand::AppendExternalUserContent { content, reply_tx } => {
            let result = agent.append_external_user_content(content);
            if result.is_ok() {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::AppendExternalAssistantOutput {
            blocks,
            stop_reason,
            usage,
            reply_tx,
        } => {
            // Project both `Text` (display) and `Transcript` (spoken)
            // lanes to the rendered text stream — they share the same
            // surface for end-user display.
            let text_content = blocks
                .iter()
                .filter_map(|block| match block {
                    meerkat_core::types::AssistantBlock::Text { text, .. }
                    | meerkat_core::types::AssistantBlock::Transcript { text, .. } => {
                        Some(text.as_str())
                    }
                    _ => None,
                })
                .collect::<String>();
            let usage_for_event = meerkat_core::TurnUsage::try_from_usage(usage.clone()).ok();
            let result = agent.append_external_assistant_output(blocks, stop_reason, usage);
            if let Ok(assistant_message_id) = &result {
                // The id core minted for the committed row; `None` when
                // the drain committed no row.
                let assistant_message_id = *assistant_message_id;
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
                if !text_content.is_empty() {
                    let envelope = stamp_event_envelope(
                        next_seq,
                        source,
                        AgentEvent::TextComplete {
                            content: text_content,
                            assistant_message_id,
                        },
                    );
                    control.publish_session_event(envelope).await;
                }
                // The completion is published whether or not the host
                // supplied normalized accounting. Withholding it when the
                // number is missing would let an accounting gap erase a
                // semantic fact the caller has already observed.
                let envelope = stamp_event_envelope(
                    next_seq,
                    source,
                    AgentEvent::TurnCompleted {
                        stop_reason,
                        usage: usage_for_event,
                        assistant_message_id,
                    },
                );
                control.publish_session_event(envelope).await;
            }
            let _ = reply_tx.send(result.map(|_| ()));
        }
        SessionCommand::PublishLiveChannelClosed {
            channel_id,
            reason,
            reopen_recommended,
            reply_tx,
        } => {
            let envelope = stamp_event_envelope(
                next_seq,
                source,
                AgentEvent::LiveChannelClosed {
                    session_id: session_id.clone(),
                    channel_id: channel_id.to_string(),
                    reason,
                    reopen_recommended,
                },
            );
            control.publish_session_event(envelope).await;
            let _ = reply_tx.send(Ok(()));
        }
        SessionCommand::AppendRealtimeTranscriptEvent {
            event,
            channel_id,
            reply_tx,
        } => {
            let result = match channel_id {
                Some(channel) => agent.append_realtime_transcript_event_for_channel(event, channel),
                None => agent.append_realtime_transcript_event(event),
            };
            if let Ok(outcome) = &result {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
                for materialized in &outcome.materialized_messages {
                    if let RealtimeTranscriptMaterializedMessage::Assistant {
                        text,
                        stop_reason: Some(stop_reason),
                        usage,
                        ..
                    } = materialized
                    {
                        if !text.is_empty() {
                            let envelope = stamp_event_envelope(
                                next_seq,
                                source,
                                AgentEvent::TextComplete {
                                    content: text.clone(),
                                    assistant_message_id: None,
                                },
                            );
                            control.publish_session_event(envelope).await;
                        }
                        let envelope = stamp_event_envelope(
                            next_seq,
                            source,
                            AgentEvent::TurnCompleted {
                                stop_reason: *stop_reason,
                                usage: usage.clone(),
                                assistant_message_id: None,
                            },
                        );
                        control.publish_session_event(envelope).await;
                    }
                }
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::AdmitLiveAssistantPlaybackTarget {
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
            context_observation_id,
            reply_tx,
        } => {
            let result = crate::live_transcript_authority::admit_live_assistant_playback_target_with_context_observation(
                agent,
                session_id,
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                context_observation_id,
            );
            let _ = reply_tx.send(result);
        }
        SessionCommand::ResolveLiveAssistantPlaybackTarget {
            channel_id,
            item_id,
            content_index,
            reply_tx,
        } => {
            let target = agent.live_assistant_playback_target(&channel_id, &item_id, content_index);
            let _ = reply_tx.send(target);
        }
        SessionCommand::ResolveLiveAssistantPlaybackOnChannelClose {
            channel_id,
            reply_tx,
        } => {
            let result =
                crate::live_transcript_authority::resolve_live_assistant_playback_on_channel_close(
                    agent, session_id, channel_id,
                );
            let _ = reply_tx.send(result);
        }
        SessionCommand::CommitLiveUserTranscriptFinal {
            provisional,
            final_event,
            reply_tx,
        } => {
            let result = crate::live_transcript_authority::commit_final_live_user_transcript(
                agent,
                session_id,
                provisional,
                final_event,
            );
            if result.is_ok() {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::CommitLiveUserTranscriptRepresented {
            provisional,
            final_event,
            represented,
            reply_tx,
        } => {
            let result = crate::live_transcript_authority::commit_represented_live_user_transcript(
                agent,
                session_id,
                provisional,
                final_event,
                &represented,
            );
            if result.is_ok() {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::CommitLiveAssistantPlaybackTruncation {
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
            evidence,
            reply_tx,
        } => {
            let result =
                crate::live_transcript_authority::commit_live_assistant_playback_truncation(
                    agent,
                    session_id,
                    channel_id,
                    interaction_id,
                    response_id,
                    item_id,
                    content_index,
                    evidence,
                );
            if matches!(
                result.as_ref().map(|receipt| receipt.disposition()),
                Ok(meerkat_core::LiveAssistantPlaybackTruncationDisposition::CommittedReportedPrefix)
            ) {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::CommitLiveAssistantPlaybackComplete {
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
            stop_reason,
            usage,
            reply_tx,
        } => {
            let result = crate::live_transcript_authority::commit_live_assistant_playback_complete(
                agent,
                session_id,
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                stop_reason,
                usage,
            );
            let _ = reply_tx.send(result);
        }
        SessionCommand::ObserveLiveAssistantPlaybackTerminal {
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
            evidence,
            stop_reason,
            usage,
            reply_tx,
        } => {
            let result = crate::live_transcript_authority::observe_live_assistant_playback_terminal_with_completion(
                agent,
                session_id,
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                evidence,
                stop_reason,
                usage,
            );
            if matches!(&result, Ok(crate::LiveAssistantPlaybackObservationResult::Resolved(receipt))
                if receipt.continues_provider_group())
            {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::ObserveLiveAssistantPlaybackFinal {
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
            reply_tx,
        } => {
            let result = crate::live_transcript_authority::observe_live_assistant_playback_final(
                agent,
                session_id,
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
            );
            let _ = reply_tx.send(result);
        }
        SessionCommand::SettleToolApplication {
            actor,
            control: request_control,
            mut outcome,
            reply_tx,
        } => {
            let result = if actor.is_live() && actor.same_incarnation(&control.actor_witness) {
                // Settlement can wait behind a model turn. A revoked
                // viewer or invocation must not publish a private result
                // or transcript append, while entered effects still settle.
                if let Err(error) = request_control.revalidate_async().await {
                    outcome = outcome.withhold_result(AgentError::tool(error.into()));
                }
                agent.settle_tool_application(outcome)
            } else {
                let failures = outcome.settlement_failures();
                (
                    outcome.into_refused_result(AgentError::Cancelled),
                    false,
                    failures,
                )
            };
            if result.1 {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::ToolApplication {
            control: request_control,
            context,
            reply_tx,
        } => {
            if reply_tx.is_closed() {
                return;
            }
            let result = match request_control.revalidate_async().await {
                Err(error) => Err(AgentError::InternalError(error.to_string())),
                Ok(()) if reply_tx.is_closed() => return,
                // Once admitted, finish native settlement even if the
                // browser stops waiting. Dropping a dispatched future can
                // otherwise discard effects after transport handoff.
                Ok(()) => {
                    agent
                        .tool_application(request_control.request().clone(), context)
                        .await
                }
            };
            let result = match result {
                Ok(value) => request_control
                    .revalidate_async()
                    .await
                    .map(|()| value)
                    .map_err(|error| AgentError::InternalError(error.to_string())),
                Err(error) => Err(error),
            };
            let snap = agent.snapshot();
            control.publish_summary(SessionSummaryCache {
                updated_at: snap.updated_at,
                message_count: snap.message_count,
                total_tokens: snap.total_tokens,
                usage: snap.usage,
                last_assistant_text: snap.last_assistant_text,
            });
            let _ = reply_tx.send(result);
        }
        SessionCommand::DispatchExternalToolCall {
            call,
            timeout_policy,
            reply_tx,
        } => {
            let result = agent
                .dispatch_external_tool_call_with_timeout_policy(call, timeout_policy)
                .await;
            if result.is_ok() {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::UpdateMobToolAuthority {
            authority_context,
            reply_tx,
        } => {
            let _ = reply_tx.send(agent.update_mob_tool_authority_context(authority_context));
        }
        SessionCommand::ApplyMcpAttachmentIntent { mutation, reply_tx } => {
            // A caller that is already gone owns no settlement for the
            // change, so it is not applied.
            if !reply_tx.is_closed() {
                let _ = reply_tx.send(agent.apply_mcp_attachment_intent(mutation));
            }
        }
        SessionCommand::AppendSystemNoticeControl { record, reply_tx } => {
            let result = match control.archive_snapshot_gate.enter_apply() {
                Ok(_gate) => agent.append_system_notice_control(record),
                Err(error) => Err(AgentError::InternalError(error.to_string())),
            };
            if result.is_ok() {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::GovernedSystemContextControl {
            control: command,
            reply_tx,
        } => {
            let result = match control.archive_snapshot_gate.enter_apply() {
                Ok(_gate) => agent.append_governed_system_context(command),
                Err(error) => {
                    Err(SessionError::Agent(AgentError::InternalError(error.to_string())).into())
                }
            };
            // Refusal may have staged a protected control observation.
            let snap = agent.snapshot();
            control.publish_summary(SessionSummaryCache {
                updated_at: snap.updated_at,
                message_count: snap.message_count,
                total_tokens: snap.total_tokens,
                usage: snap.usage,
                last_assistant_text: snap.last_assistant_text,
            });
            let _ = reply_tx.send(result);
        }
        SessionCommand::AppendSystemMessageControl { req, reply_tx } => {
            let result = match control.archive_snapshot_gate.enter_apply() {
                Ok(_gate) => agent.append_system_message_control(req),
                Err(error) => Err(AgentError::InternalError(error.to_string())),
            };
            if result.is_ok() {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::SetSessionInstructionControl { write, reply_tx } => {
            let result = match control.archive_snapshot_gate.enter_apply() {
                Ok(_gate) => Ok(agent.set_session_instruction_control(write)),
                Err(error) => Err(AgentError::InternalError(error.to_string())),
            };
            let _ = reply_tx.send(result);
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::RecordInstructionTargetControl { record, reply_tx } => {
            let result = match control.archive_snapshot_gate.enter_apply() {
                Ok(_gate) => Ok(agent.record_instruction_target_control(record)),
                Err(error) => Err(AgentError::InternalError(error.to_string())),
            };
            let _ = reply_tx.send(result);
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::ReleaseInstructionTargetControl { mob_id, reply_tx } => {
            let result = match control.archive_snapshot_gate.enter_apply() {
                Ok(_gate) => Ok(agent.release_instruction_target_control(&mob_id)),
                Err(error) => Err(AgentError::InternalError(error.to_string())),
            };
            let _ = reply_tx.send(result);
        }
        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        SessionCommand::ActivateInstructionControl { request, reply_tx } => {
            let result = match control.archive_snapshot_gate.enter_apply() {
                Ok(_gate) => Ok(agent.activate_instruction_control(request)),
                Err(error) => Err(AgentError::InternalError(error.to_string())),
            };
            if matches!(result, Ok(Ok(_))) {
                let snap = agent.snapshot();
                control.publish_summary(SessionSummaryCache {
                    updated_at: snap.updated_at,
                    message_count: snap.message_count,
                    total_tokens: snap.total_tokens,
                    usage: snap.usage,
                    last_assistant_text: snap.last_assistant_text,
                });
            }
            let _ = reply_tx.send(result);
        }
        SessionCommand::PrepareHeadCanonicalRuntimeBoundary { request, reply_tx } => {
            let result = agent.prepare_head_canonical_runtime_boundary(request).await;
            let _ = reply_tx.send(result);
        }
        SessionCommand::AcknowledgeHeadCanonicalRuntimeBoundary {
            successor_head_token,
            reply_tx,
        } => {
            let result = agent.acknowledge_head_canonical_runtime_boundary(&successor_head_token);
            let _ = reply_tx.send(result);
        }
        SessionCommand::AcknowledgeHeadCanonicalCompactionFinalization {
            committed,
            reply_tx,
        } => {
            let result = agent.acknowledge_head_canonical_compaction_finalization(&committed);
            let _ = reply_tx.send(result);
        }
        // The session task runs a turn in its own frame and hands none here;
        // kept total rather than assumed: the turn's waiter is answered.
        SessionCommand::StartTurn { result_tx, .. } => {
            let _ = result_tx.send(SessionTurnExecutionOutcome::without_machine_terminal(Err(
                AgentError::InternalError(
                    "a turn start reached the session task's command handler".to_string(),
                ),
            )));
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod runtime_turn_metadata_tests {
    use super::*;
    use async_trait::async_trait;
    use meerkat_core::handles::TurnStateHandle;
    use meerkat_core::lifecycle::RuntimeExecutionKind;
    use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;
    use meerkat_core::service::{
        DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions, SessionService,
    };
    use meerkat_core::skills::{SkillKey, SkillName};
    use meerkat_runtime::handles::RuntimeTurnStateHandle;
    use std::sync::{Arc, Mutex};

    #[test]
    fn success_with_machine_terminal_witness_is_rejected_for_every_session_backend() {
        let outcome = SessionTurnExecutionOutcome {
            result: Ok(RunResult {
                reasoning_effort: None,
                text: "impossible success".to_string(),
                session_id: SessionId::new(),
                usage: Usage::default(),
                turns: 1,
                tool_calls: 0,
                terminal_cause_kind: None,
                structured_output: None,
                extraction_error: None,
                schema_warnings: None,
                skill_diagnostics: None,
                run_usage: None,
                request_usage: Vec::new(),
            }),
            machine_terminal_failure: Ok(Some(meerkat_core::TurnErrorMetadata::terminal(
                meerkat_core::TurnTerminalCauseKind::ToolFailure,
                meerkat_core::TurnTerminalOutcome::Failed,
                "forged witness",
            ))),
        };

        let error = outcome
            .into_runtime_parts()
            .expect_err("success plus a failure witness must fail closed");
        assert!(
            error
                .to_string()
                .contains("success with a machine-terminal failure witness")
        );
    }

    fn test_llm_identity(model: &str) -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: model.to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        }
    }

    #[derive(Clone, Default)]
    struct MetadataProbeBuilder {
        observed_skill_references: Arc<Mutex<Vec<Option<Vec<SkillKey>>>>>,
        observed_context_texts: Arc<Mutex<Vec<String>>>,
        run_context_counts: Arc<Mutex<Vec<usize>>>,
        fail_flow_overlay_set: bool,
        session_context_handle: Option<Arc<RecordingSessionContextHandle>>,
    }

    struct MetadataProbeAgent {
        session_id: SessionId,
        session: meerkat_core::Session,
        identity: SessionLlmIdentity,
        observed_skill_references: Arc<Mutex<Vec<Option<Vec<SkillKey>>>>>,
        observed_context_texts: Arc<Mutex<Vec<String>>>,
        run_context_counts: Arc<Mutex<Vec<usize>>>,
        fail_flow_overlay_set: bool,
        transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
        session_context_handle: Option<Arc<RecordingSessionContextHandle>>,
    }

    #[derive(Debug, Default)]
    struct RecordingSessionContextHandle {
        ticks: Mutex<Vec<u64>>,
    }

    impl meerkat_core::handles::SessionContextHandle for RecordingSessionContextHandle {
        fn context_advanced(
            &self,
            updated_at_ms: u64,
        ) -> Result<bool, meerkat_core::handles::DslTransitionError> {
            let mut ticks = self
                .ticks
                .lock()
                .expect("session context ticks lock poisoned");
            if ticks
                .last()
                .is_some_and(|current| updated_at_ms <= *current)
            {
                return Ok(false);
            }
            ticks.push(updated_at_ms);
            Ok(true)
        }

        fn current_watermark_ms(&self) -> u64 {
            self.ticks
                .lock()
                .expect("session context ticks lock poisoned")
                .last()
                .copied()
                .unwrap_or(0)
        }

        fn install_observer(
            &self,
            _observer: Arc<dyn meerkat_core::handles::SessionContextAdvancedObserver>,
        ) {
        }

        fn install_observer_with_baseline(
            &self,
            _observer: Arc<dyn meerkat_core::handles::SessionContextAdvancedObserver>,
        ) -> u64 {
            // Recording handle never dispatches observer callbacks; the
            // watermark read is the entire critical section.
            self.current_watermark_ms()
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgentBuilder for MetadataProbeBuilder {
        type Agent = MetadataProbeAgent;

        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn build_agent(
            &self,
            req: &CreateSessionRequest,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<Self::Agent, SessionError> {
            let session = req
                .build
                .as_ref()
                .and_then(|build| build.resume_session.clone())
                .unwrap_or_default();
            let session_id = session.id().clone();
            Ok(MetadataProbeAgent {
                session_id,
                session,
                identity: test_llm_identity(&req.model),
                observed_skill_references: Arc::clone(&self.observed_skill_references),
                observed_context_texts: Arc::clone(&self.observed_context_texts),
                run_context_counts: Arc::clone(&self.run_context_counts),
                fail_flow_overlay_set: self.fail_flow_overlay_set,
                transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
                session_context_handle: self.session_context_handle.clone(),
            })
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgent for MetadataProbeAgent {
        async fn run_with_events(
            &mut self,
            _prompt: ContentInput,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            self.run_context_counts
                .lock()
                .expect("run context counts lock poisoned")
                .push(
                    self.observed_context_texts
                        .lock()
                        .expect("observed context texts lock poisoned")
                        .len(),
                );
            Ok(RunResult {
                reasoning_effort: None,
                text: "ok".to_string(),
                session_id: self.session_id.clone(),
                usage: Usage::default(),
                turns: 1,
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

        fn set_skill_references(&mut self, refs: Option<Vec<SkillKey>>) {
            self.observed_skill_references
                .lock()
                .expect("observed skill references lock poisoned")
                .push(refs);
        }

        fn set_turn_tool_overlay(
            &mut self,
            overlay: Option<TurnToolOverlay>,
        ) -> Result<(), AgentError> {
            if self.fail_flow_overlay_set && overlay.is_some() {
                return Err(AgentError::ConfigError(
                    "synthetic flow overlay failure".to_string(),
                ));
            }
            Ok(())
        }

        fn hot_swap_llm_identity(
            &mut self,
            _client: Arc<dyn meerkat_core::AgentLlmClient>,
            _identity: SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn cancel(&mut self) {}

        fn session_id(&self) -> SessionId {
            self.session_id.clone()
        }

        fn snapshot(&self) -> SessionSnapshot {
            SessionSnapshot {
                created_at: SystemTime::now(),
                updated_at: SystemTime::now(),
                message_count: 0,
                total_tokens: 0,
                usage: Usage::default(),
                last_assistant_text: None,
            }
        }

        fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::error::AgentError> {
            Ok(self.session.clone())
        }

        fn session_transcript_authority(
            &self,
        ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::error::AgentError> {
            SessionTranscriptAuthoritySnapshot::from_session(&self.session)
        }

        fn observed_session_tail(&self) -> ObservedSessionTailKind {
            ObservedSessionTailKind::Empty
        }

        fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
            Some(self.identity.clone())
        }

        fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
            self.transient_turn_context_state.clone()
        }

        #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
        fn sync_session_from_durable_snapshot(
            &mut self,
            session: meerkat_core::Session,
        ) -> Result<(), AgentError> {
            if session.id() != &self.session_id {
                return Err(AgentError::InternalError(format!(
                    "snapshot session id {} did not match live session {}",
                    session.id(),
                    self.session_id
                )));
            }
            self.session = session;
            Ok(())
        }

        fn session_context_handle(
            &self,
        ) -> Option<Arc<dyn meerkat_core::handles::SessionContextHandle>> {
            self.session_context_handle.as_ref().map(|handle| {
                Arc::clone(handle) as Arc<dyn meerkat_core::handles::SessionContextHandle>
            })
        }
    }

    /// A session that already published durably (before a restart) starts its
    /// new sequence space above the durable stream tail, so its sequences stay
    /// monotonic against the durable log.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn a_new_sequence_space_starts_above_the_durable_stream_tail() {
        struct Tail(u64);
        #[async_trait]
        impl SessionEventTailSource for Tail {
            async fn durable_stream_tail(&self, _id: &SessionId) -> Option<u64> {
                Some(self.0)
            }
        }
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::new(Mutex::new(Vec::new())),
                observed_context_texts: Arc::new(Mutex::new(Vec::new())),
                run_context_counts: Arc::new(Mutex::new(Vec::new())),
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            2,
        );
        service.install_session_event_tail_source(Arc::new(Tail(41)));
        let session = SessionId::new();
        let line = service.session_event_line(&session).await;
        assert_eq!(
            line.allocate(),
            42,
            "the space continues above the durable tail"
        );
        let same = service.session_event_line(&session).await;
        assert!(
            Arc::ptr_eq(&line, &same),
            "one space per session in the service"
        );
    }

    fn with_recorded_visibility(
        session: meerkat_core::Session,
        state: &meerkat_core::SessionToolVisibilityState,
    ) -> meerkat_core::Session {
        // A stored session from a build that recorded visibility but no launch policy.
        let mut document = serde_json::to_value(session).expect("encode session");
        document["metadata"][meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY] =
            serde_json::to_value(state).expect("encode recorded visibility");
        serde_json::from_value(document).expect("decode session")
    }

    #[tokio::test]
    async fn a_live_or_archived_rebuild_reads_installed_visibility_without_a_launch_policy()
    -> Result<(), &'static str> {
        use futures::FutureExt as _;
        use meerkat_core::{
            InheritedVisibilityEvidence, SessionToolVisibilityState, ToolFilter, ToolName,
            ToolProvenance, ToolSourceKind, ToolVisibilityWitness,
        };

        let state = SessionToolVisibilityState {
            inherited_base_filter: ToolFilter::Allow(["kept".to_owned()].into_iter().collect()),
            filter_witnesses: [(
                ToolName::from("kept"),
                ToolVisibilityWitness {
                    last_seen_provenance: Some(ToolProvenance::new(
                        ToolSourceKind::Callback,
                        "probe",
                    )),
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let session = with_recorded_visibility(meerkat_core::Session::new(), &state);
        let id = session.id().clone();
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::new(Mutex::new(Vec::new())),
                observed_context_texts: Arc::new(Mutex::new(Vec::new())),
                run_context_counts: Arc::new(Mutex::new(Vec::new())),
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            1,
        );
        let request = |session| {
            let mut build = SessionBuildOptions::default();
            build.resume_existing_session(session);
            CreateSessionRequest {
                injected_context: Vec::new(),
                model: "metadata-probe-model".to_owned(),
                prompt: "".into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(build),
                labels: None,
            }
        };
        let created = service
            .create_session(request(session.clone()))
            .await
            .expect("install resumed probe");
        assert_eq!(created.session_id, id);

        // The current-thread actor cannot serve a command during this poll.
        let live = service
            .inherited_visibility_for_rebuild(&id)
            .now_or_never()
            .expect("an uncontended installed read needs no actor reply")
            .expect("live visibility");
        let InheritedVisibilityEvidence::Ceiling(ceiling) = &live else {
            return Err("a recorded allow-list must not become unrestricted");
        };
        assert_eq!(ceiling.filter(), &state.inherited_base_filter);
        assert_eq!(ceiling.witnesses(), &state.filter_witnesses);
        assert!(matches!(
            service.predecessor_tool_restrictions(&id).await,
            Err(SessionError::Unsupported(_))
        ));

        // Stop the archive at live removal. It must already hold the same
        // publication lock that a visibility reader takes on a live miss.
        let live_table = service.sessions.inner.read().await;
        let mut archive = std::pin::pin!(service.archive(&id));
        assert!(archive.as_mut().now_or_never().is_none());
        assert!(service.archived_sessions.try_read().is_err());
        drop(live_table);
        archive.await.expect("archive probe");

        // With the handle gone, a reader waits for publication instead of
        // returning NotFound or an older archived build. No sleeps or actor replies.
        let publishing = service.archived_sessions.write().await;
        let mut read = std::pin::pin!(service.inherited_visibility_for_rebuild(&id));
        assert!(read.as_mut().now_or_never().is_none());
        drop(publishing);
        assert_eq!(read.await.expect("archived visibility"), live);
        assert!(matches!(
            service.predecessor_tool_restrictions(&id).await,
            Err(SessionError::Unsupported(_))
        ));

        // Hold a shared archive lock until registration is queued for its
        // write lock. A reader now misses the live table and queues behind
        // the writer. It must return the new build, not the retired archive.
        let next = SessionToolVisibilityState {
            inherited_base_filter: ToolFilter::Allow(Default::default()),
            ..Default::default()
        };
        let replacement_request = request(with_recorded_visibility(session, &next));
        let held = service.archived_sessions.read().await;
        let read_during_registration = async {
            while service.archived_sessions.try_read().is_ok() {
                tokio::task::yield_now().await;
            }
            let mut reader = std::pin::pin!(service.inherited_visibility_for_rebuild(&id));
            assert!(reader.as_mut().now_or_never().is_none());
            drop(held);
            reader.await
        };
        let (replacement, observed) =
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                tokio::try_join!(
                    service.create_session(replacement_request),
                    read_during_registration
                )
            })
            .await
            .expect("registration and its queued reader finish")
            .expect("reinstall and read probe");
        assert_eq!(replacement.session_id, id);
        let InheritedVisibilityEvidence::Ceiling(replaced) = observed else {
            return Err("the replacement must retain its empty allow-list");
        };
        assert_eq!(replaced.filter(), &next.inherited_base_filter);
        assert_eq!(replaced.witnesses(), &next.filter_witnesses);
        service
            .discard_live_session(&id)
            .await
            .expect("discard without archiving");
        assert_eq!(
            service
                .read(&id)
                .await
                .expect("historical view")
                .state
                .session_id,
            id
        );
        assert!(
            matches!(service.inherited_visibility_for_rebuild(&id).await,
            Err(SessionError::NotFound { id: missing }) if missing == id)
        );
        assert!(matches!(service.predecessor_tool_restrictions(&id).await,
            Err(SessionError::NotFound { id: missing }) if missing == id));
        let absent = SessionId::new();
        assert!(
            matches!(service.inherited_visibility_for_rebuild(&absent).await,
            Err(SessionError::NotFound { id }) if id == absent)
        );
        Ok(())
    }

    #[test]
    fn an_installed_read_never_invents_missing_visibility_or_borrows_another_sessions() {
        use meerkat_core::{
            InheritedVisibilityEvidence, Session, SessionToolVisibilityState, ToolFilter,
        };

        let session =
            with_recorded_visibility(Session::new(), &SessionToolVisibilityState::default());
        let id = session.id().clone();
        assert_eq!(
            InstalledToolRestrictions::capture(&id, Ok(session.clone())).visibility(),
            Ok(InheritedVisibilityEvidence::Unrestricted)
        );
        let foreign = InstalledToolRestrictions::capture(&SessionId::new(), Ok(session));
        assert!(foreign.visibility().is_err());
        assert!(foreign.predecessor().is_err());

        let unwitnessed = with_recorded_visibility(
            Session::new(),
            &SessionToolVisibilityState {
                inherited_base_filter: ToolFilter::Allow(["kept".to_owned()].into_iter().collect()),
                ..Default::default()
            },
        );
        for session in [Session::new(), unwitnessed] {
            let id = session.id().clone();
            let installed = InstalledToolRestrictions::capture(&id, Ok(session));
            assert!(installed.visibility().is_err());
            assert!(installed.predecessor().is_err());
        }
    }

    /// Isolate the interval between native runtime stop and receiver drop.
    /// The registered actor and its channel stay on the test runtime. Only
    /// the runtime handle sampled by the registry is supplied separately.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_stopped_runtime_refuses_a_standalone_mint_while_its_channel_is_open() {
        let actor_runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("actor runtime");
        let observed_runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime whose lifetime the registry observes");
        let service = EphemeralSessionService::new(MetadataProbeBuilder::default(), 1);
        let mut build = SessionBuildOptions::default();
        let id = build.mint_fresh_session();
        let metadata = serde_json::from_value(serde_json::json!({
            "schema_version": meerkat_core::session::session_metadata_schema_version(),
            "model": "gpt-5.5", "provider": meerkat_core::Provider::OpenAI,
            "max_tokens": 1024, "tooling": {}
        }))
        .expect("standalone session metadata");
        build
            .resume_session
            .as_mut()
            .expect("fresh seed")
            .set_session_metadata(metadata)
            .expect("install metadata on the original allocation");
        let request = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.5".to_owned(),
            prompt: "".into(),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(build),
            labels: None,
        };
        let witness = actor_runtime.block_on(async {
            let (created, witness) = service
                .create_session_with_admission_and_witness(request, None, None)
                .await
                .expect("register a fresh standalone actor");
            assert_eq!(created.session_id, id);
            service
                .sessions
                .write(|sessions| {
                    sessions
                        .get_mut(&id)
                        .expect("registered actor")
                        .actor_runtime
                        .handle = Some(observed_runtime.handle().clone());
                })
                .await;
            assert_eq!(
                service.standalone_mint_actor_witness(&id).await,
                Some(witness.clone())
            );
            witness
        });

        drop(observed_runtime);
        actor_runtime.block_on(async {
            assert_eq!(
                service.live_session_actor_witness(&id).await,
                Some(witness.clone())
            );
            assert!(
                witness.is_current_standalone_mint(),
                "allocation and registration remain live"
            );
            assert_eq!(service.standalone_mint_actor_witness(&id).await, None);
            service
                .discard_live_session(&id)
                .await
                .expect("discard the test actor");
        });
    }

    /// The service answers which mob member a session it runs was built as
    /// from the session its build produced: the typed member binding of a
    /// session built as a member, none for a session built as no member
    /// whatever its labels say, and not found for a session it does not run,
    /// an archived one included.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_live_session_answers_the_mob_member_it_was_built_as() {
        let service = EphemeralSessionService::new(MetadataProbeBuilder::default(), 2);
        let member = meerkat_core::MobMemberBinding {
            mob_id: "alpha".to_owned(),
            role: "reviewers".to_owned(),
            member: "reviewer".to_owned(),
        };
        // Both sessions carry the two labels that name the member.
        let request = |built_as: Option<&meerkat_core::MobMemberBinding>| {
            let mut build = SessionBuildOptions::default();
            let id = build.mint_fresh_session();
            let mut metadata = serde_json::json!({
                "schema_version": meerkat_core::session::session_metadata_schema_version(),
                "model": "gpt-5.5", "provider": meerkat_core::Provider::OpenAI,
                "max_tokens": 1024, "tooling": {}
            });
            if let Some(built_as) = built_as {
                metadata["mob_member_binding"] =
                    serde_json::to_value(built_as).expect("the binding serializes");
            }
            build
                .resume_session
                .as_mut()
                .expect("fresh seed")
                .set_session_metadata(serde_json::from_value(metadata).expect("session metadata"))
                .expect("install metadata on the fresh session");
            let request = CreateSessionRequest {
                injected_context: Vec::new(),
                model: "gpt-5.5".to_owned(),
                prompt: "".into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(build),
                labels: Some(BTreeMap::from([
                    ("mob_id".to_owned(), "alpha".to_owned()),
                    ("agent_identity".to_owned(), "reviewer".to_owned()),
                ])),
            };
            (id, request)
        };

        let (members, members_request) = request(Some(&member));
        service
            .create_session(members_request)
            .await
            .expect("create the session built as the member");
        let (labelled, labelled_request) = request(None);
        service
            .create_session(labelled_request)
            .await
            .expect("create the session built as no member");

        assert_eq!(
            service
                .read_mob_member_binding(&members)
                .await
                .expect("the member's session answers"),
            Some(member),
            "a session built as a member answers its typed binding"
        );
        assert_eq!(
            service
                .read_mob_member_binding(&labelled)
                .await
                .expect("the labelled session answers"),
            None,
            "a session built as no member answers none, whatever its labels say"
        );
        assert!(
            matches!(
                service.read_mob_member_binding(&SessionId::new()).await,
                Err(SessionError::NotFound { .. })
            ),
            "a session the service does not run is not found"
        );
        service.archive(&members).await.expect("archive the member");
        assert!(
            matches!(
                service.read_mob_member_binding(&members).await,
                Err(SessionError::NotFound { .. })
            ),
            "an archived session is no longer run, and is not found"
        );
    }

    /// A session whose builder records nothing of the build on the session
    /// it answers is still built as the member its creator stated: where the
    /// built session's own metadata carries no member binding, the service
    /// answers the binding the create request's build states. A binding the
    /// session carries is the one answered.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_live_session_answers_the_member_its_build_stated_where_its_session_records_none() {
        let service = EphemeralSessionService::new(MetadataProbeBuilder::default(), 2);
        let member = |name: &str| meerkat_core::MobMemberBinding {
            mob_id: "alpha".to_owned(),
            role: "reviewers".to_owned(),
            member: name.to_owned(),
        };
        let stated = member("reviewer");
        let recorded = member("recorded");
        // Every build states `stated`; the session it answers records
        // `recorded`, or nothing.
        let request = |recorded: Option<&meerkat_core::MobMemberBinding>| {
            let mut build = SessionBuildOptions::default();
            let id = build.mint_fresh_session();
            build.mob_member_binding = Some(stated.clone());
            let mut metadata = serde_json::json!({
                "schema_version": meerkat_core::session::session_metadata_schema_version(),
                "model": "gpt-5.5", "provider": meerkat_core::Provider::OpenAI,
                "max_tokens": 1024, "tooling": {}
            });
            if let Some(recorded) = recorded {
                metadata["mob_member_binding"] =
                    serde_json::to_value(recorded).expect("the binding serializes");
            }
            build
                .resume_session
                .as_mut()
                .expect("fresh seed")
                .set_session_metadata(serde_json::from_value(metadata).expect("session metadata"))
                .expect("install metadata on the fresh session");
            let request = CreateSessionRequest {
                injected_context: Vec::new(),
                model: "gpt-5.5".to_owned(),
                prompt: "".into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(build),
                labels: None,
            };
            (id, request)
        };

        let (silent, silent_request) = request(None);
        service
            .create_session(silent_request)
            .await
            .expect("create the session that records no binding");
        let (carrying, carrying_request) = request(Some(&recorded));
        service
            .create_session(carrying_request)
            .await
            .expect("create the session that records a binding");

        assert_eq!(
            service
                .read_mob_member_binding(&silent)
                .await
                .expect("the session that records none answers"),
            Some(stated.clone()),
            "a session that records no binding answers the one its build stated"
        );
        assert_eq!(
            service
                .read_mob_member_binding(&carrying)
                .await
                .expect("the session that records one answers"),
            Some(recorded),
            "a binding the session carries is the one answered"
        );
    }

    /// The warnings logged on the thread that installs this subscriber that
    /// carry a recorded member binding, each as its fields by name.
    #[derive(Clone, Default)]
    struct BindingWarnings(Arc<Mutex<Vec<std::collections::BTreeMap<String, String>>>>);

    /// One event's fields by name, each as it is written.
    #[derive(Default)]
    struct EventFields(std::collections::BTreeMap<String, String>);

    impl tracing::field::Visit for EventFields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.insert(field.name().to_owned(), format!("{value:?}"));
        }
    }

    impl tracing::Subscriber for BindingWarnings {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.level() == &tracing::Level::WARN
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = EventFields::default();
            event.record(&mut fields);
            if fields.0.contains_key("recorded_member") {
                self.0.lock().expect("the warnings lock").push(fields.0);
            }
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    /// A build that states another mob, or another member, than the binding
    /// the built session records is answered the recorded binding, and one
    /// warning says so, naming the session and both bindings. A build that
    /// states the recorded mob and member, whatever role it states, or that
    /// states none, is answered the recorded binding without a warning.
    #[test]
    fn a_build_that_states_another_member_than_its_session_records_is_warned_about() {
        const ANSWERED: &str = "the recorded binding is the one answered";
        let id = SessionId::new();
        let member = |mob: &str, role: &str, name: &str| meerkat_core::MobMemberBinding {
            mob_id: mob.to_owned(),
            role: role.to_owned(),
            member: name.to_owned(),
        };
        let recorded = member("alpha", "reviewers", "recorded");
        let mut session = meerkat_core::Session::with_id(id.clone());
        session
            .set_session_metadata(
                serde_json::from_value(serde_json::json!({
                    "schema_version": meerkat_core::session::session_metadata_schema_version(),
                    "model": "gpt-5.5", "provider": meerkat_core::Provider::OpenAI,
                    "max_tokens": 1024, "tooling": {},
                    "mob_member_binding": recorded,
                }))
                .expect("session metadata"),
            )
            .expect("install metadata on the session");
        let snapshot = Ok(session);

        let warnings = BindingWarnings::default();
        let capture = tracing::Dispatch::new(warnings.clone());
        // A second registered dispatcher makes callsite interest come from
        // every dispatcher, so a callsite another thread reached first under
        // no subscriber still reaches this one.
        let _anchor = tracing::Dispatch::new(BindingWarnings::default());
        let _guard = tracing::dispatcher::set_default(&capture);

        for (case, stated, warned) in [
            (
                "another member",
                Some(member("alpha", "reviewers", "stated")),
                true,
            ),
            (
                "another mob",
                Some(member("beta", "reviewers", "recorded")),
                true,
            ),
            (
                "another role only",
                Some(member("alpha", "writers", "recorded")),
                false,
            ),
            ("the recorded binding", Some(recorded.clone()), false),
            ("none", None, false),
        ] {
            warnings.0.lock().expect("the warnings lock").clear();
            let answer = built_as_member(&id, stated.clone(), &snapshot);
            assert_eq!(
                answer,
                Ok(Some(recorded.clone())),
                "{case}: the recorded binding is the one answered"
            );
            let logged = warnings.0.lock().expect("the warnings lock").clone();
            let expected: Vec<std::collections::BTreeMap<String, String>> = stated
                .filter(|_| warned)
                .map(|stated| {
                    [
                        ("session_id", id.to_string()),
                        ("recorded_mob_id", recorded.mob_id.clone()),
                        ("recorded_member", recorded.member.clone()),
                        ("stated_mob_id", stated.mob_id),
                        ("stated_member", stated.member),
                    ]
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect()
                })
                .into_iter()
                .collect();
            let named: Vec<std::collections::BTreeMap<String, String>> = logged
                .iter()
                .map(|fields| {
                    fields
                        .iter()
                        .filter(|(name, _)| name.as_str() != "message")
                        .map(|(name, value)| (name.clone(), value.clone()))
                        .collect()
                })
                .collect();
            assert_eq!(named, expected, "{case}: the warnings logged");
            assert!(
                logged.iter().all(|fields| fields
                    .get("message")
                    .is_some_and(|message| message.contains(ANSWERED))),
                "{case}: the warning says which binding is answered: {logged:?}"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn export_visibility_preserves_archive_absence_and_exited_actor_faults() {
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::new(Mutex::new(Vec::new())),
                observed_context_texts: Arc::new(Mutex::new(Vec::new())),
                run_context_counts: Arc::new(Mutex::new(Vec::new())),
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            2,
        );
        let request = || CreateSessionRequest {
            injected_context: Vec::new(),
            model: "metadata-probe-model".to_owned(),
            prompt: "".into(),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: None,
            labels: None,
        };
        let unknown = SessionId::new();
        assert!(
            !service
                .export_session_visible(&unknown)
                .await
                .expect("absent visibility")
        );
        assert!(matches!(
            service.export_session(&unknown).await,
            Err(SessionError::NotFound { .. })
        ));
        let archived = service
            .create_session(request())
            .await
            .expect("create archived probe")
            .session_id;
        assert!(
            service
                .export_session_visible(&archived)
                .await
                .expect("live visibility")
        );
        assert_eq!(
            service
                .export_session(&archived)
                .await
                .expect("live export")
                .id(),
            &archived
        );
        service.archive(&archived).await.expect("archive probe");
        service
            .read(&archived)
            .await
            .expect("archived summary remains readable");
        assert!(
            !service
                .export_session_visible(&archived)
                .await
                .expect("archived export visibility")
        );
        assert!(matches!(
            service.export_session(&archived).await,
            Err(SessionError::NotFound { .. })
        ));
        let exited = service
            .create_session(request())
            .await
            .expect("create exit probe")
            .session_id;
        assert!(
            service
                .abort_live_session_actor_task_for_test(&exited)
                .await
        );
        assert!(!service.live_session_actor_registered(&exited).await);
        assert!(matches!(
            service.export_session_visible(&exited).await,
            Err(SessionError::Agent(AgentError::InternalError(_)))
        ));
        assert!(matches!(
            service.export_session(&exited).await,
            Err(SessionError::Agent(AgentError::InternalError(_)))
        ));
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn runtime_terminal_publication_targets_exact_actor_and_replays_once() {
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::new(Mutex::new(Vec::new())),
                observed_context_texts: Arc::new(Mutex::new(Vec::new())),
                run_context_counts: Arc::new(Mutex::new(Vec::new())),
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            1,
        );
        let create_request = |resume_session| CreateSessionRequest {
            injected_context: Vec::new(),
            model: "metadata-probe-model".to_owned(),
            prompt: "".into(),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                resume_session,
                ..Default::default()
            }),
            labels: None,
        };
        let created = service.create_session(create_request(None)).await.unwrap();
        let witness = service
            .live_session_actor_witness(&created.session_id)
            .await
            .unwrap();
        let mut events = service
            .subscribe_session_events_raw(&created.session_id)
            .await
            .unwrap();
        let interaction_id = meerkat_core::InteractionId::new();
        let terminal = AgentEvent::InteractionComplete {
            interaction_id,
            result: "committed".to_owned(),
            structured_output: None,
        };
        let first = service
            .publish_runtime_interaction_terminals_for_actor(
                &witness,
                std::slice::from_ref(&terminal),
            )
            .await
            .unwrap();
        let second = service
            .publish_runtime_interaction_terminals_for_actor(
                &witness,
                std::slice::from_ref(&terminal),
            )
            .await
            .unwrap();
        assert_eq!(first, second);
        let event = events.try_recv().unwrap();
        assert_eq!(
            event.source,
            EventSourceIdentity::interaction(interaction_id)
        );
        assert!(
            events.try_recv().is_err(),
            "replay must not broadcast twice"
        );

        service
            .discard_live_session(&created.session_id)
            .await
            .unwrap();
        let replacement = meerkat_core::Session::with_id(created.session_id.clone());
        service
            .create_session(create_request(Some(replacement)))
            .await
            .unwrap();
        assert!(matches!(
            service
                .publish_runtime_interaction_terminals_for_actor(&witness, &[terminal])
                .await,
            Err(SessionError::NotFound { .. }),
        ));
        let mut replacement_events = service
            .subscribe_session_events_raw(&created.session_id)
            .await
            .unwrap();
        assert!(
            replacement_events.try_recv().is_err(),
            "predecessor publication must not reach successor actor"
        );
        service
            .discard_live_session(&created.session_id)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn absent_session_compaction_reconciliation_requires_builder_owned_empty_authority_seam()
    {
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::new(Mutex::new(Vec::new())),
                observed_context_texts: Arc::new(Mutex::new(Vec::new())),
                run_context_counts: Arc::new(Mutex::new(Vec::new())),
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            1,
        );
        let missing_session_id = SessionId::new();

        let empty_error = service
            .reconcile_runtime_compaction_projections(&missing_session_id, Vec::new())
            .await
            .expect_err("generic builders must not silently ignore empty runtime authority");
        assert!(
            matches!(empty_error, SessionError::Unsupported(_)),
            "an absent session needs an explicit builder-owned durable-memory seam: {empty_error}"
        );

        let intent = meerkat_core::CompactionProjectionIntent {
            projection: serde_json::from_value(serde_json::json!({
                "session_id": &missing_session_id,
                "parent_revision": "missing-parent",
                "revision": "missing-revision",
                "commit_fingerprint": "sha256:absent-session-regression-fixture",
            }))
            .expect("valid projection fixture"),
            summary_tokens: 1,
            messages_before: 2,
            messages_after: 1,
            summary_source: None,
            estimated_history_tokens_after: None,
            instruction_snapshot: None,
        };
        let error = service
            .reconcile_runtime_compaction_projections(&missing_session_id, vec![intent])
            .await
            .expect_err("non-empty runtime outbox requires its live session agent");
        assert!(
            matches!(error, SessionError::NotFound { ref id } if id == &missing_session_id),
            "non-empty reconciliation must fail closed for an absent session: {error}"
        );
    }

    #[derive(Clone)]
    struct BoundaryPhaseProbeBuilder {
        turn_state: Arc<RuntimeTurnStateHandle>,
    }

    struct BoundaryPhaseProbeAgent {
        session_id: SessionId,
        identity: SessionLlmIdentity,
        turn_state: Arc<RuntimeTurnStateHandle>,
        transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgentBuilder for BoundaryPhaseProbeBuilder {
        type Agent = BoundaryPhaseProbeAgent;

        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn build_agent(
            &self,
            req: &CreateSessionRequest,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<Self::Agent, SessionError> {
            Ok(BoundaryPhaseProbeAgent {
                session_id: SessionId::new(),
                identity: test_llm_identity(&req.model),
                turn_state: Arc::clone(&self.turn_state),
                transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
            })
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgent for BoundaryPhaseProbeAgent {
        async fn run_with_events(
            &mut self,
            _prompt: ContentInput,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            Ok(RunResult {
                reasoning_effort: None,
                text: "ok".to_string(),
                session_id: self.session_id.clone(),
                usage: Usage::default(),
                turns: 1,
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

        fn cancel(&mut self) {}

        fn set_skill_references(&mut self, _refs: Option<Vec<SkillKey>>) {}

        fn set_turn_tool_overlay(
            &mut self,
            _overlay: Option<TurnToolOverlay>,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn hot_swap_llm_identity(
            &mut self,
            _client: Arc<dyn meerkat_core::AgentLlmClient>,
            _identity: SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn session_id(&self) -> SessionId {
            self.session_id.clone()
        }

        fn snapshot(&self) -> SessionSnapshot {
            SessionSnapshot {
                created_at: SystemTime::now(),
                updated_at: SystemTime::now(),
                message_count: 0,
                total_tokens: 0,
                usage: Usage::default(),
                last_assistant_text: None,
            }
        }

        fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::error::AgentError> {
            Ok(meerkat_core::Session::with_id(self.session_id.clone()))
        }

        fn session_transcript_authority(
            &self,
        ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::error::AgentError> {
            let session = self.session_clone()?;
            SessionTranscriptAuthoritySnapshot::from_session(&session)
        }

        fn observed_session_tail(&self) -> ObservedSessionTailKind {
            ObservedSessionTailKind::Empty
        }

        fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
            Some(self.identity.clone())
        }

        fn turn_state_handle(&self) -> Option<Arc<dyn TurnStateHandle>> {
            let handle: Arc<dyn TurnStateHandle> = self.turn_state.clone();
            Some(handle)
        }

        fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
            self.transient_turn_context_state.clone()
        }
    }

    #[tokio::test]
    async fn materialization_status_is_owned_by_registry_across_lifecycle() {
        let turn_state = Arc::new(RuntimeTurnStateHandle::ephemeral());
        let service = EphemeralSessionService::new(
            BoundaryPhaseProbeBuilder {
                turn_state: Arc::clone(&turn_state),
            },
            1,
        );

        // A deferred-first-turn session reserves capacity and is recorded as
        // `Staged` by the single registry owner — not re-derived from
        // permit-existence plus handle-existence.
        let created = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "phase-probe".to_string(),
                prompt: ContentInput::Text("hello".to_string()),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: None,
                labels: None,
            })
            .await
            .expect("create deferred session");

        assert_eq!(
            service.materialization_status(&created.session_id),
            Some(MaterializationStatus::Staged),
            "deferred session is recorded Staged by the registry"
        );

        // The single global permit is held by the staged reservation, so a
        // second session must fail closed rather than be admitted silently.
        let second = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "phase-probe".to_string(),
                prompt: ContentInput::Text("again".to_string()),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: None,
                labels: None,
            })
            .await;
        let err = second.expect_err("capacity gate must reject the second session");
        assert!(
            format!("{err}").contains("Max sessions reached"),
            "expected typed capacity-exhaustion error, got: {err}"
        );

        // Archiving the session clears the typed status through the same owner
        // and frees the capacity permit.
        service
            .archive(&created.session_id)
            .await
            .expect("archive deferred session");
        assert_eq!(
            service.materialization_status(&created.session_id),
            None,
            "archive clears the registry status with the handle"
        );
        service
            .ensure_active_capacity_available()
            .expect("capacity freed after archive");
    }

    #[tokio::test]
    async fn eager_initial_turn_forwards_full_runtime_metadata_carrier() {
        let observed_skill_references = Arc::new(Mutex::new(Vec::new()));
        let observed_context_texts = Arc::new(Mutex::new(Vec::new()));
        let run_context_counts = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::clone(&observed_skill_references),
                observed_context_texts,
                run_context_counts,
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            1,
        );
        let skill = SkillKey::builtin(SkillName::parse("metadata-probe").expect("valid skill"));

        service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "metadata-probe-model".to_string(),
                prompt: ContentInput::Text("hello".to_string()),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::RunImmediately,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    initial_turn_metadata: Some(RuntimeTurnMetadata {
                        execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                        skill_references: Some(vec![skill.clone()]),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("eager first turn should run");

        assert_eq!(
            *observed_skill_references
                .lock()
                .expect("observed skill references lock poisoned"),
            vec![Some(vec![skill])],
            "eager first turn must forward the full runtime metadata carrier"
        );
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn durable_snapshot_sync_preserves_live_deferred_turn_handle_without_authority_state() {
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::new(Mutex::new(Vec::new())),
                observed_context_texts: Arc::new(Mutex::new(Vec::new())),
                run_context_counts: Arc::new(Mutex::new(Vec::new())),
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            1,
        );
        let created = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "metadata-probe-model".to_string(),
                prompt: ContentInput::Text("staged".to_string()),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Stage,
                build: None,
                labels: None,
            })
            .await
            .expect("deferred session should create");
        let deferred_state = service
            .deferred_turn_state(&created.session_id)
            .await
            .expect("deferred-turn state handle should exist");
        assert_eq!(
            lock_deferred_turn_state(&deferred_state).first_turn_phase(),
            DeferredFirstTurnPhase::Pending
        );

        let before_sync = service
            .observe_session_transcript_authority(&created.session_id)
            .await
            .expect("pre-sync transcript authority");
        let durable = meerkat_core::Session::with_id(created.session_id.clone());
        service
            .sync_session_from_durable_snapshot(&created.session_id, durable)
            .await
            .expect("durable sync should succeed");
        let after_sync = service
            .observe_session_transcript_authority(&created.session_id)
            .await
            .expect("post-sync transcript authority");

        assert_eq!(
            before_sync.transcript_revision(),
            after_sync.transcript_revision(),
            "fixture must exercise equal-revision whole-Session replacement"
        );
        assert_eq!(before_sync.message_count(), after_sync.message_count());
        assert_ne!(
            before_sync.mutation_generation(),
            after_sync.mutation_generation(),
            "SessionTask generation must survive equal-body Session replacement"
        );
        assert!(
            service
                .export_session_if_transcript_authority(&created.session_id, before_sync)
                .await
                .expect("stale conditional export")
                .is_none(),
            "pre-replacement authority must not export the replacement Session"
        );
        assert!(
            service
                .export_session_if_transcript_authority(&created.session_id, after_sync)
                .await
                .expect("current conditional export")
                .is_some(),
            "current actor generation should export atomically"
        );

        let guard = lock_deferred_turn_state(&deferred_state);
        assert_eq!(guard.first_turn_phase(), DeferredFirstTurnPhase::Pending);
        assert!(
            guard.pending_initial_prompt().is_some(),
            "missing durable authority state must not replace staged live deferred prompt"
        );
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn durable_snapshot_sync_updates_live_deferred_turn_handle_from_authority_state() {
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::new(Mutex::new(Vec::new())),
                observed_context_texts: Arc::new(Mutex::new(Vec::new())),
                run_context_counts: Arc::new(Mutex::new(Vec::new())),
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            1,
        );
        let created = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "metadata-probe-model".to_string(),
                prompt: ContentInput::Text("staged".to_string()),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Stage,
                build: None,
                labels: None,
            })
            .await
            .expect("deferred session should create");
        let deferred_state = service
            .deferred_turn_state(&created.session_id)
            .await
            .expect("deferred-turn state handle should exist");
        assert_eq!(
            lock_deferred_turn_state(&deferred_state).first_turn_phase(),
            DeferredFirstTurnPhase::Pending
        );

        let mut durable = meerkat_core::Session::with_id(created.session_id.clone());
        durable
            .set_deferred_turn_state(SessionDeferredTurnState::default())
            .expect("generated deferred-turn authority should authorize default state");
        service
            .sync_session_from_durable_snapshot(&created.session_id, durable)
            .await
            .expect("durable sync should succeed");

        let guard = lock_deferred_turn_state(&deferred_state);
        assert_eq!(guard.first_turn_phase(), DeferredFirstTurnPhase::Inactive);
        assert!(
            guard.pending_initial_prompt().is_none(),
            "explicit generated durable state should replace staged live deferred prompt"
        );
    }

    #[tokio::test]
    async fn start_turn_runtime_metadata_is_sole_skill_carrier() {
        let observed_skill_references = Arc::new(Mutex::new(Vec::new()));
        let observed_context_texts = Arc::new(Mutex::new(Vec::new()));
        let run_context_counts = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            MetadataProbeBuilder {
                observed_skill_references: Arc::clone(&observed_skill_references),
                observed_context_texts,
                run_context_counts,
                fail_flow_overlay_set: false,
                session_context_handle: None,
            },
            1,
        );
        let canonical =
            SkillKey::builtin(SkillName::parse("runtime-canonical-skill").expect("valid skill"));

        let result = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "metadata-probe-model".to_string(),
                prompt: ContentInput::Text("defer".to_string()),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions::default()),
                labels: None,
            })
            .await
            .expect("deferred session should create");

        service
            .start_turn(
                &result.session_id,
                StartTurnRequest {
                    injected_context: Vec::new(),
                    prompt: ContentInput::Text("go".to_string()),
                    system_prompt: None,
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                        meerkat_core::types::HandlingMode::Queue,
                        None,
                        Some(RuntimeTurnMetadata {
                            execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                            skill_references: Some(vec![canonical.clone()]),
                            ..Default::default()
                        }),
                    ),
                },
            )
            .await
            .expect("turn should run with canonical runtime metadata");

        assert_eq!(
            *observed_skill_references
                .lock()
                .expect("observed skill references lock poisoned"),
            vec![Some(vec![canonical])],
            "canonical RuntimeTurnMetadata must be the only skill carrier once present"
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod injected_context_turn_tests {
    use super::*;
    use async_trait::async_trait;
    use meerkat_core::service::{
        DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions, SessionService,
    };
    use std::sync::{Arc, Mutex};

    type WorkContextObservations = Arc<Mutex<Vec<Option<meerkat_core::WorkAuthorizationContext>>>>;

    fn probe_llm_identity(model: &str) -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: model.to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        }
    }

    /// Builder for a probe agent that overrides `run_turn_with_events` and
    /// records each turn's `(prompt, injected_context)` pair, so tests can
    /// assert the service threads the typed injected-context carrier through
    /// the session task in delivery order.
    #[derive(Clone)]
    struct InjectedContextProbeBuilder {
        observed_turns: Arc<Mutex<Vec<(String, Vec<String>)>>>,
        observed_work_contexts: Option<WorkContextObservations>,
    }

    struct InjectedContextProbeAgent {
        session_id: SessionId,
        session: meerkat_core::Session,
        identity: SessionLlmIdentity,
        observed_turns: Arc<Mutex<Vec<(String, Vec<String>)>>>,
        observed_work_contexts: Option<WorkContextObservations>,
        transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgentBuilder for InjectedContextProbeBuilder {
        type Agent = InjectedContextProbeAgent;

        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn build_agent(
            &self,
            req: &CreateSessionRequest,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<Self::Agent, SessionError> {
            assert!(
                req.build
                    .as_ref()
                    .and_then(|build| build.initial_work_authorization.as_ref())
                    .is_none(),
                "one-shot work context must be consumed before agent construction"
            );
            let session = req
                .build
                .as_ref()
                .and_then(|build| build.resume_session.clone())
                .unwrap_or_default();
            let session_id = session.id().clone();
            Ok(InjectedContextProbeAgent {
                session_id,
                session,
                identity: probe_llm_identity(&req.model),
                observed_turns: Arc::clone(&self.observed_turns),
                observed_work_contexts: self.observed_work_contexts.clone(),
                transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
            })
        }
    }

    impl InjectedContextProbeAgent {
        fn ok_result(&self) -> RunResult {
            RunResult {
                reasoning_effort: None,
                text: "ok".to_string(),
                session_id: self.session_id.clone(),
                usage: Usage::default(),
                turns: 1,
                tool_calls: 0,
                terminal_cause_kind: None,
                structured_output: None,
                extraction_error: None,
                schema_warnings: None,
                skill_diagnostics: None,
                run_usage: None,
                request_usage: Vec::new(),
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgent for InjectedContextProbeAgent {
        async fn run_with_events(
            &mut self,
            prompt: ContentInput,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            self.session.push(meerkat_core::types::Message::User(
                meerkat_core::types::UserMessage::text(prompt.text_content()),
            ));
            self.observed_turns
                .lock()
                .expect("observed turns lock poisoned")
                .push((prompt.text_content(), Vec::new()));
            Ok(self.ok_result())
        }

        async fn run_turn_with_events(
            &mut self,
            input: SessionAgentTurnInput,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            if let Some(observed) = &self.observed_work_contexts {
                observed
                    .lock()
                    .expect("work contexts")
                    .push(input.work_authorization);
            }
            self.session.push(meerkat_core::types::Message::User(
                meerkat_core::types::UserMessage::text(input.prompt.text_content()),
            ));
            self.observed_turns
                .lock()
                .expect("observed turns lock poisoned")
                .push((
                    input.prompt.text_content(),
                    input
                        .injected_context
                        .iter()
                        .map(ContentInput::text_content)
                        .collect(),
                ));
            Ok(self.ok_result())
        }

        async fn run_pending_with_events(
            &mut self,
            _transcript_identity: Option<meerkat_core::types::TranscriptMessageIdentity>,
            _execution_kind: Option<meerkat_core::lifecycle::RuntimeExecutionKind>,
            _request_contexts: Vec<meerkat_core::lifecycle::TurnRequestContext>,
            work_authorization: Option<meerkat_core::WorkAuthorizationContext>,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            if let Some(observed) = &self.observed_work_contexts {
                observed
                    .lock()
                    .expect("work contexts")
                    .push(work_authorization);
            }
            Ok(self.ok_result())
        }

        fn set_skill_references(&mut self, _refs: Option<Vec<meerkat_core::skills::SkillKey>>) {}

        fn set_turn_tool_overlay(
            &mut self,
            _overlay: Option<TurnToolOverlay>,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn hot_swap_llm_identity(
            &mut self,
            _client: Arc<dyn meerkat_core::AgentLlmClient>,
            _identity: SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn cancel(&mut self) {}

        fn session_id(&self) -> SessionId {
            self.session_id.clone()
        }

        fn snapshot(&self) -> SessionSnapshot {
            SessionSnapshot {
                created_at: SystemTime::now(),
                updated_at: SystemTime::now(),
                message_count: self.session.messages().len(),
                total_tokens: 0,
                usage: Usage::default(),
                last_assistant_text: None,
            }
        }

        fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::error::AgentError> {
            Ok(self.session.clone())
        }

        fn session_transcript_authority(
            &self,
        ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::error::AgentError> {
            SessionTranscriptAuthoritySnapshot::from_session(&self.session)
        }

        fn append_system_messages(&mut self, contents: Vec<String>) -> Result<(), AgentError> {
            for content in contents {
                self.session.append_system_message(content);
            }
            Ok(())
        }

        fn observed_session_tail(&self) -> ObservedSessionTailKind {
            ObservedSessionTailKind::Empty
        }

        fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
            Some(self.identity.clone())
        }

        fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
            self.transient_turn_context_state.clone()
        }
    }

    fn create_request(
        prompt: &str,
        injected_context: Vec<ContentInput>,
        initial_turn: InitialTurnPolicy,
    ) -> CreateSessionRequest {
        CreateSessionRequest {
            model: "injected-context-probe".to_string(),
            prompt: ContentInput::Text(prompt.to_string()),
            injected_context,
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions::default()),
            labels: None,
        }
    }

    struct AttachmentOnlyAuthorization;

    impl meerkat_core::WorkAuthorization for AttachmentOnlyAuthorization {
        fn prepare(
            &self,
            _binding: &meerkat_core::PreparedAuthorizationBinding,
        ) -> Result<
            Arc<dyn meerkat_core::PreparedOperationAuthorization>,
            meerkat_core::OperationAuthorizationError,
        > {
            Err(
                meerkat_core::OperationRefused::new(meerkat_core::OperationRefusalKind::Denied)
                    .into(),
            )
        }
    }

    fn attachment_context() -> meerkat_core::WorkAuthorizationContext {
        meerkat_core::WorkAuthorizationContext::new(
            Arc::new(AttachmentOnlyAuthorization),
            meerkat_core::OperationExecutionScope::Domain,
        )
    }

    #[tokio::test]
    async fn eager_resume_releases_request_history_before_the_first_append() {
        use meerkat_core::types::{Message, UserMessage};

        // A Vec<Message> can grow on append, but moving a message preserves
        // its content allocation. Copying the transcript would replace it.
        fn first_content(session: &meerkat_core::Session) -> usize {
            let Message::User(first) = &session.messages()[0] else {
                panic!("expected resumed user message");
            };
            first.content.as_ptr().addr()
        }

        let service = EphemeralSessionService::new(
            InjectedContextProbeBuilder {
                observed_turns: Arc::new(Mutex::new(Vec::new())),
                observed_work_contexts: None,
            },
            1,
        );
        let mut history = meerkat_core::Session::new();
        history.push(Message::User(UserMessage::text("old")));
        let original = first_content(&history);
        let mut request = create_request("next", Vec::new(), InitialTurnPolicy::RunImmediately);
        request
            .build
            .as_mut()
            .expect("build options")
            .resume_session = Some(history);
        let created = service.create_session(request).await.expect("eager resume");
        let resumed = service
            .export_session(&created.session_id)
            .await
            .expect("resumed session");
        assert_eq!(resumed.messages().len(), 2);
        assert_eq!(first_content(&resumed), original);
    }

    #[tokio::test]
    async fn eager_work_context_is_consumed_before_build_and_followup_none_is_explicit() {
        let observed = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            InjectedContextProbeBuilder {
                observed_turns: Arc::new(Mutex::new(Vec::new())),
                observed_work_contexts: Some(Arc::clone(&observed)),
            },
            1,
        );
        let selected = attachment_context();
        let mut request = create_request("initial", Vec::new(), InitialTurnPolicy::RunImmediately);
        request
            .build
            .as_mut()
            .expect("build options")
            .initial_work_authorization = Some(selected.clone());
        let created = service.create_session(request).await.expect("eager create");
        service
            .start_turn(
                &created.session_id,
                StartTurnRequest {
                    prompt: "next caller".into(),
                    injected_context: Vec::new(),
                    system_prompt: None,
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
                },
            )
            .await
            .expect("follow-up turn");
        let observed = observed.lock().expect("work contexts");
        assert_eq!(observed.len(), 2);
        assert!(
            observed[0]
                .as_ref()
                .expect("initial context")
                .same_context(&selected)
        );
        assert!(
            observed[1].is_none(),
            "a new caller must not inherit the initial context"
        );
    }

    #[tokio::test]
    async fn deferred_create_refuses_a_one_shot_work_context_before_building() {
        let observed = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            InjectedContextProbeBuilder {
                observed_turns: Arc::clone(&observed),
                observed_work_contexts: None,
            },
            1,
        );
        let mut request = create_request("deferred", Vec::new(), InitialTurnPolicy::Defer);
        request
            .build
            .as_mut()
            .expect("build options")
            .initial_work_authorization = Some(attachment_context());
        let error = service
            .create_session(request)
            .await
            .expect_err("no first work to bind");
        assert!(matches!(error, SessionError::Unsupported(_)));
        assert!(observed.lock().expect("observed turns").is_empty());
        service
            .ensure_active_capacity_available()
            .expect("refusal reserves no session capacity");
    }

    /// Eager create threads `CreateSessionRequest.injected_context` through
    /// the session task into the first turn's `SessionAgentTurnInput`, in
    /// delivery order (prompt-bearing create is submit-work).
    #[tokio::test]
    async fn eager_create_threads_injected_context_to_first_turn() {
        let observed_turns = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            InjectedContextProbeBuilder {
                observed_work_contexts: None,
                observed_turns: Arc::clone(&observed_turns),
            },
            1,
        );

        service
            .create_session(create_request(
                "first prompt",
                vec![
                    ContentInput::Text("ambient one".to_string()),
                    ContentInput::Text("ambient two".to_string()),
                ],
                InitialTurnPolicy::RunImmediately,
            ))
            .await
            .expect("eager create with injected context should run");

        assert_eq!(
            *observed_turns.lock().expect("observed turns lock poisoned"),
            vec![(
                "first prompt".to_string(),
                vec!["ambient one".to_string(), "ambient two".to_string()],
            )],
            "create-path injected context must reach the agent turn input in order"
        );
    }

    /// `StartTurnRequest.injected_context` threads through the session task
    /// into `SessionAgentTurnInput` for an ordinary follow-up turn.
    #[tokio::test]
    async fn start_turn_threads_injected_context_to_agent() {
        let observed_turns = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            InjectedContextProbeBuilder {
                observed_work_contexts: None,
                observed_turns: Arc::clone(&observed_turns),
            },
            1,
        );

        let created = service
            .create_session(create_request(
                "defer",
                Vec::new(),
                InitialTurnPolicy::Defer,
            ))
            .await
            .expect("deferred session should create");

        service
            .start_turn(
                &created.session_id,
                StartTurnRequest {
                    prompt: ContentInput::Text("turn prompt".to_string()),
                    injected_context: vec![ContentInput::Text("turn ambient".to_string())],
                    system_prompt: None,
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
                },
            )
            .await
            .expect("turn with injected context should run");

        assert_eq!(
            *observed_turns.lock().expect("observed turns lock poisoned"),
            vec![("turn prompt".to_string(), vec!["turn ambient".to_string()],)],
            "turn-path injected context must reach the agent turn input"
        );
    }

    #[tokio::test]
    async fn start_turn_appends_all_system_carriers_in_exact_order_between_users() {
        let observed_turns = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            InjectedContextProbeBuilder {
                observed_work_contexts: None,
                observed_turns: Arc::clone(&observed_turns),
            },
            1,
        );
        let created = service
            .create_session(create_request(
                "defer",
                Vec::new(),
                InitialTurnPolicy::Defer,
            ))
            .await
            .expect("deferred session should create");

        service
            .start_turn(
                &created.session_id,
                StartTurnRequest {
                    prompt: ContentInput::Text("first user".to_string()),
                    injected_context: Vec::new(),
                    system_prompt: None,
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
                },
            )
            .await
            .expect("first turn should run");

        let metadata = meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
            system_prompts: vec![
                String::new(),
                " repeated ".to_string(),
                " repeated ".to_string(),
            ],
            ..Default::default()
        };
        service
            .start_turn(
                &created.session_id,
                StartTurnRequest {
                    prompt: ContentInput::Text("second user".to_string()),
                    injected_context: Vec::new(),
                    system_prompt: Some(" explicit ".to_string()),
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                        meerkat_core::types::HandlingMode::Queue,
                        None,
                        Some(metadata),
                    ),
                },
            )
            .await
            .expect("second turn should append Systems then run");

        service
            .start_turn(
                &created.session_id,
                StartTurnRequest {
                    prompt: ContentInput::Text("third user".to_string()),
                    injected_context: Vec::new(),
                    system_prompt: Some(String::new()),
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
                },
            )
            .await
            .expect("third turn should preserve an empty System append");

        let session = service
            .export_session(&created.session_id)
            .await
            .expect("export exact transcript");
        let rows = session
            .messages()
            .iter()
            .map(|message| match message {
                meerkat_core::types::Message::User(user) => ("user", user.text_content()),
                meerkat_core::types::Message::System(system) => ("system", system.content.clone()),
                other => panic!("unexpected probe transcript row: {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            vec![
                ("user", "first user".to_string()),
                ("system", String::new()),
                ("system", " repeated ".to_string()),
                ("system", " repeated ".to_string()),
                ("system", " explicit ".to_string()),
                ("user", "second user".to_string()),
                ("system", String::new()),
                ("user", "third user".to_string()),
            ],
            "System rows are ordinary ordered transcript data; carrier order, duplicates, and exact bytes must survive"
        );
    }

    /// Deferred create has no first turn to attach injected context to; the
    /// service fails closed instead of silently dropping host context.
    #[tokio::test]
    async fn deferred_create_rejects_injected_context() {
        let observed_turns = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            InjectedContextProbeBuilder {
                observed_work_contexts: None,
                observed_turns: Arc::clone(&observed_turns),
            },
            1,
        );

        let err = service
            .create_session(create_request(
                "defer",
                vec![ContentInput::Text("dropped ambient".to_string())],
                InitialTurnPolicy::Defer,
            ))
            .await
            .expect_err("deferred create with injected context must fail closed");
        assert!(
            matches!(err, SessionError::Unsupported(_)),
            "expected typed Unsupported rejection, got {err:?}"
        );
        assert!(
            observed_turns
                .lock()
                .expect("observed turns lock poisoned")
                .is_empty(),
            "no turn may run after the fail-closed rejection"
        );
    }

    /// Wrapper that keeps the trait-default `run_turn_with_events`, proving
    /// the default entry fails closed on injected context instead of folding
    /// it into the prompt (which would launder the typed role away).
    struct DefaultGuardAgent(InjectedContextProbeAgent);

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgent for DefaultGuardAgent {
        async fn run_with_events(
            &mut self,
            prompt: ContentInput,
            event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            self.0.run_with_events(prompt, event_tx).await
        }

        fn set_skill_references(&mut self, refs: Option<Vec<meerkat_core::skills::SkillKey>>) {
            self.0.set_skill_references(refs);
        }

        fn set_turn_tool_overlay(
            &mut self,
            overlay: Option<TurnToolOverlay>,
        ) -> Result<(), AgentError> {
            self.0.set_turn_tool_overlay(overlay)
        }

        fn hot_swap_llm_identity(
            &mut self,
            client: Arc<dyn meerkat_core::AgentLlmClient>,
            identity: SessionLlmIdentity,
            request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), AgentError> {
            self.0
                .hot_swap_llm_identity(client, identity, request_policy)
        }

        fn cancel(&mut self) {
            self.0.cancel();
        }

        fn session_id(&self) -> SessionId {
            self.0.session_id()
        }

        fn snapshot(&self) -> SessionSnapshot {
            self.0.snapshot()
        }

        fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::error::AgentError> {
            self.0.session_clone()
        }

        fn session_transcript_authority(
            &self,
        ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::error::AgentError> {
            self.0.session_transcript_authority()
        }

        fn observed_session_tail(&self) -> ObservedSessionTailKind {
            self.0.observed_session_tail()
        }

        fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
            self.0.transient_turn_context_state()
        }
    }

    #[tokio::test]
    async fn default_turn_entry_rejects_injected_context() {
        let observed_turns = Arc::new(Mutex::new(Vec::new()));
        let mut agent = DefaultGuardAgent(InjectedContextProbeAgent {
            observed_work_contexts: None,
            session_id: SessionId::new(),
            session: meerkat_core::Session::new(),
            identity: probe_llm_identity("default-guard"),
            observed_turns: Arc::clone(&observed_turns),
            transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
        });

        let (event_tx, _event_rx) = mpsc::channel(4);
        let err = agent
            .run_turn_with_events(
                SessionAgentTurnInput {
                    work_authorization: None,
                    prompt: ContentInput::Text("prompt".to_string()),
                    injected_context: vec![ContentInput::Text("ambient".to_string())],
                    handling_mode: meerkat_core::types::HandlingMode::Queue,
                    render_metadata: None,
                    typed_turn_appends: Vec::new(),
                    request_contexts: Vec::new(),
                    transcript_identity: None,
                    execution_kind: None,
                },
                event_tx,
            )
            .await
            .expect_err("default turn entry must fail closed on injected context");
        assert!(
            matches!(err, AgentError::ConfigError(_)),
            "expected typed config error, got {err:?}"
        );
        assert!(
            observed_turns
                .lock()
                .expect("observed turns lock poisoned")
                .is_empty(),
            "the run must not start after the fail-closed rejection"
        );
    }

    #[tokio::test]
    async fn default_turn_entry_rejects_unsupported_transient_context() {
        let observed_turns = Arc::new(Mutex::new(Vec::new()));
        let mut agent = DefaultGuardAgent(InjectedContextProbeAgent {
            observed_work_contexts: None,
            session_id: SessionId::new(),
            session: meerkat_core::Session::new(),
            identity: probe_llm_identity("default-guard"),
            observed_turns: Arc::clone(&observed_turns),
            transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
        });
        let context = meerkat_core::lifecycle::TurnRequestContext::new("request-only facts")
            .expect("valid request context");
        let (event_tx, _event_rx) = mpsc::channel(4);
        let err = agent
            .run_turn_with_events(
                SessionAgentTurnInput {
                    work_authorization: None,
                    prompt: ContentInput::Text("prompt".to_string()),
                    injected_context: Vec::new(),
                    handling_mode: meerkat_core::types::HandlingMode::Queue,
                    render_metadata: None,
                    typed_turn_appends: Vec::new(),
                    request_contexts: vec![context],
                    transcript_identity: None,
                    execution_kind: None,
                },
                event_tx,
            )
            .await
            .expect_err("unsupported request context must fail before the provider runs");
        assert!(matches!(err, AgentError::ConfigError(_)));
        assert!(observed_turns.lock().expect("observed turns").is_empty());
    }
}

#[cfg(test)]
mod archive_snapshot_gate_tests {
    use super::*;

    #[test]
    fn standalone_archive_verdict_fails_closed_on_missing_ambiguous_or_wrong_effects() {
        let session_id = SessionId::new();
        assert!(require_standalone_archive_verdict(&session_id, Vec::new()).is_err());
        assert!(
            require_standalone_archive_verdict(
                &session_id,
                vec![SessionDocumentEffect::SessionArchiveResolved {
                    disposition: SessionArchiveDisposition::AlreadyArchived,
                    write_document: false,
                    retire_runtime: false,
                }],
            )
            .is_err()
        );
        assert!(
            require_standalone_archive_verdict(
                &session_id,
                vec![SessionDocumentEffect::SessionArchiveResolved {
                    disposition: SessionArchiveDisposition::Archive,
                    write_document: true,
                    retire_runtime: false,
                }],
            )
            .is_err()
        );
        assert!(
            require_standalone_archive_verdict(
                &session_id,
                vec![
                    SessionDocumentEffect::SessionArchiveResolved {
                        disposition: SessionArchiveDisposition::Archive,
                        write_document: false,
                        retire_runtime: false,
                    },
                    SessionDocumentEffect::SessionArchiveResolved {
                        disposition: SessionArchiveDisposition::Archive,
                        write_document: false,
                        retire_runtime: false,
                    },
                ],
            )
            .is_err()
        );
        assert!(
            require_standalone_archive_verdict(
                &session_id,
                vec![SessionDocumentEffect::SessionArchiveResolved {
                    disposition: SessionArchiveDisposition::Archive,
                    write_document: false,
                    retire_runtime: false,
                }],
            )
            .is_ok(),
            "the exact standalone action vector is authorized"
        );
    }

    #[test]
    fn archive_snapshot_gate_rejects_context_after_snapshot_close() {
        let gate = ArchiveSnapshotGate::open();
        let open_guard = gate.enter_apply();
        assert!(open_guard.is_ok(), "open gate admits context apply");
        drop(open_guard);

        gate.close_for_snapshot();

        let closed_guard = gate.enter_apply();
        assert!(
            closed_guard.is_err(),
            "closed archive gate rejects queued context apply"
        );
        let err = match closed_guard {
            Ok(_) => return,
            Err(err) => err,
        };
        assert_eq!(
            err.structured_data()
                .and_then(|data| data.get("reason").cloned()),
            Some(serde_json::Value::String(
                "archive_snapshot_taken".to_string()
            ))
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod admission_window_tests {
    use super::*;
    use async_trait::async_trait;
    use meerkat_core::service::{
        InitialTurnPolicy, SessionBuildOptions, SessionService, StartTurnRequest,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn test_llm_identity(model: &str) -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: model.to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        }
    }

    #[derive(Clone)]
    struct AdmissionProbeBuilder {
        run_calls: Arc<AtomicUsize>,
        cancel_calls: Arc<AtomicUsize>,
        compaction_abort_calls: Arc<AtomicUsize>,
        cancel_after_boundary_tx: CancelAfterBoundarySender,
        turn_admission_for_run: Arc<Mutex<Option<Arc<Mutex<TurnAdmissionSlot>>>>>,
        interrupt_before_success: bool,
        /// Ask a suspension instead of the hard interrupt, and answer it with
        /// this outcome from `suspend_dropped_run`.
        suspend_before_success: Option<meerkat_core::DroppedRunSuspension>,
        /// How many times the session ended a dropped run's tool grants.
        dropped_run_grant_ends: Arc<AtomicUsize>,
    }

    struct AdmissionProbeAgent {
        session_id: SessionId,
        identity: SessionLlmIdentity,
        run_calls: Arc<AtomicUsize>,
        cancel_calls: Arc<AtomicUsize>,
        compaction_abort_calls: Arc<AtomicUsize>,
        cancel_after_boundary_tx: CancelAfterBoundarySender,
        turn_admission_for_run: Arc<Mutex<Option<Arc<Mutex<TurnAdmissionSlot>>>>>,
        interrupt_before_success: bool,
        suspend_before_success: Option<meerkat_core::DroppedRunSuspension>,
        dropped_run_grant_ends: Arc<AtomicUsize>,
        active_work_authorization: Option<meerkat_core::WorkAuthorizationContext>,
        transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgentBuilder for AdmissionProbeBuilder {
        type Agent = AdmissionProbeAgent;

        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn build_agent(
            &self,
            req: &CreateSessionRequest,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<Self::Agent, SessionError> {
            Ok(AdmissionProbeAgent {
                session_id: SessionId::new(),
                identity: test_llm_identity(&req.model),
                run_calls: Arc::clone(&self.run_calls),
                cancel_calls: Arc::clone(&self.cancel_calls),
                compaction_abort_calls: Arc::clone(&self.compaction_abort_calls),
                cancel_after_boundary_tx: self.cancel_after_boundary_tx.clone(),
                turn_admission_for_run: Arc::clone(&self.turn_admission_for_run),
                interrupt_before_success: self.interrupt_before_success,
                suspend_before_success: self.suspend_before_success.clone(),
                dropped_run_grant_ends: Arc::clone(&self.dropped_run_grant_ends),
                active_work_authorization: None,
                transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
            })
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgent for AdmissionProbeAgent {
        async fn run_with_events(
            &mut self,
            _prompt: ContentInput,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            if self.interrupt_before_success || self.suspend_before_success.is_some() {
                let turn_admission = self
                    .turn_admission_for_run
                    .lock()
                    .expect("turn admission probe lock poisoned")
                    .clone()
                    .expect("turn admission probe installed");
                let mut slot = lock_turn_admission(&turn_admission);
                if self.suspend_before_success.is_some() {
                    slot.request_suspend()
                        .expect("running turn should accept suspension probe");
                } else {
                    slot.request_interrupt()
                        .expect("running turn should accept interrupt probe");
                }
            }
            self.run_calls.fetch_add(1, Ordering::SeqCst);
            Ok(RunResult {
                reasoning_effort: None,
                text: "ran".to_string(),
                session_id: self.session_id.clone(),
                usage: Usage::default(),
                turns: 1,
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

        async fn run_turn_with_events(
            &mut self,
            input: SessionAgentTurnInput,
            event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            // Deliberately retain the context across future completion/drop:
            // this custom host relies on the session's cleanup contract.
            self.active_work_authorization = input.work_authorization;
            self.run_with_events(input.prompt, event_tx).await
        }

        fn clear_work_authorization(&mut self) {
            self.active_work_authorization = None;
        }

        fn set_skill_references(&mut self, _refs: Option<Vec<meerkat_core::skills::SkillKey>>) {}

        fn set_turn_tool_overlay(
            &mut self,
            _overlay: Option<TurnToolOverlay>,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn hot_swap_llm_identity(
            &mut self,
            _client: Arc<dyn meerkat_core::AgentLlmClient>,
            _identity: SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn cancel(&mut self) {
            assert!(
                self.active_work_authorization.is_none(),
                "work context must clear before the cancellation/terminal callback"
            );
            self.cancel_calls.fetch_add(1, Ordering::SeqCst);
        }

        async fn abort_uncommitted_compaction_projections(&mut self) -> Result<(), AgentError> {
            self.compaction_abort_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn suspend_dropped_run(&mut self) -> Option<meerkat_core::DroppedRunSuspension> {
            self.suspend_before_success.clone()
        }

        async fn end_dropped_run_tool_grants(&mut self) {
            self.dropped_run_grant_ends.fetch_add(1, Ordering::SeqCst);
        }

        fn cancel_after_boundary_handle(&self) -> Option<CancelAfterBoundarySender> {
            Some(self.cancel_after_boundary_tx.clone())
        }

        fn session_id(&self) -> SessionId {
            self.session_id.clone()
        }

        fn snapshot(&self) -> SessionSnapshot {
            SessionSnapshot {
                created_at: SystemTime::now(),
                updated_at: SystemTime::now(),
                message_count: 0,
                total_tokens: 0,
                usage: Usage::default(),
                last_assistant_text: None,
            }
        }

        fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::error::AgentError> {
            Ok(meerkat_core::Session::new())
        }

        fn session_transcript_authority(
            &self,
        ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::error::AgentError> {
            let session = self.session_clone()?;
            SessionTranscriptAuthoritySnapshot::from_session(&session)
        }

        fn observed_session_tail(&self) -> ObservedSessionTailKind {
            ObservedSessionTailKind::Empty
        }

        fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
            Some(self.identity.clone())
        }

        fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
            self.transient_turn_context_state.clone()
        }
    }

    fn create_request() -> CreateSessionRequest {
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "admission-window-test".to_string(),
            prompt: ContentInput::Text("defer".to_string()),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions::default()),
            labels: None,
        }
    }

    fn start_turn_request() -> StartTurnRequest {
        StartTurnRequest {
            injected_context: Vec::new(),
            prompt: ContentInput::Text("go".to_string()),
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
        }
    }

    fn probe_builder(
        run_calls: Arc<AtomicUsize>,
        cancel_calls: Arc<AtomicUsize>,
        compaction_abort_calls: Arc<AtomicUsize>,
        cancel_after_boundary_tx: CancelAfterBoundarySender,
    ) -> AdmissionProbeBuilder {
        AdmissionProbeBuilder {
            run_calls,
            cancel_calls,
            compaction_abort_calls,
            cancel_after_boundary_tx,
            turn_admission_for_run: Arc::new(Mutex::new(None)),
            interrupt_before_success: false,
            suspend_before_success: None,
            dropped_run_grant_ends: Arc::new(AtomicUsize::new(0)),
        }
    }

    async fn create_admitted_session(
        service: &EphemeralSessionService<AdmissionProbeBuilder>,
    ) -> (SessionId, mpsc::Sender<SessionCommand>) {
        let result = service
            .create_session(create_request())
            .await
            .expect("create deferred session");
        let command_tx = {
            service
                .sessions
                .with_handle(&result.session_id, |handle| {
                    EphemeralSessionService::<AdmissionProbeBuilder>::request_start_turn(
                        &result.session_id,
                        handle,
                    )
                    .expect("admit turn before command delivery");
                    handle.command_tx.clone()
                })
                .await
                .expect("session handle")
        };
        (result.session_id, command_tx)
    }

    async fn deliver_start_turn(
        command_tx: mpsc::Sender<SessionCommand>,
    ) -> Result<RunResult, AgentError> {
        let (result_tx, result_rx) = oneshot::channel();
        let request = start_turn_request();
        command_tx
            .send(SessionCommand::StartTurn {
                prompt: request.prompt,
                system_messages: request.system_prompt.into_iter().collect(),
                injected_context: request.injected_context,
                run_context: Box::default(),
                runtime: Box::new(request.runtime),
                event_tx: request.event_tx,
                result_tx,
                active_admission: None,
            })
            .await
            .expect("send start turn");
        let outcome = result_rx.await.expect("receive start turn result");
        outcome
            .machine_terminal_failure
            .expect("test turn terminal witness should project");
        outcome.result
    }

    #[tokio::test]
    async fn hard_interrupt_during_admission_cancels_before_agent_poll() {
        let run_calls = Arc::new(AtomicUsize::new(0));
        let cancel_calls = Arc::new(AtomicUsize::new(0));
        let compaction_abort_calls = Arc::new(AtomicUsize::new(0));
        let (cancel_after_boundary_tx, _cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        let service = EphemeralSessionService::new(
            probe_builder(
                Arc::clone(&run_calls),
                Arc::clone(&cancel_calls),
                Arc::clone(&compaction_abort_calls),
                cancel_after_boundary_tx,
            ),
            1,
        );
        let (session_id, command_tx) = create_admitted_session(&service).await;

        service
            .interrupt(&session_id)
            .await
            .expect("admitted turn accepts hard interrupt");
        let result = deliver_start_turn(command_tx).await;

        assert!(matches!(result, Err(AgentError::Cancelled)));
        assert_eq!(run_calls.load(Ordering::SeqCst), 0);
        assert_eq!(cancel_calls.load(Ordering::SeqCst), 1);
        assert_eq!(compaction_abort_calls.load(Ordering::SeqCst), 1);

        let next = service
            .start_turn(&session_id, start_turn_request())
            .await
            .expect("next turn should run after interrupted compaction cleanup");
        assert_eq!(next.text, "ran");
        assert_eq!(compaction_abort_calls.load(Ordering::SeqCst), 1);
    }

    /// A hard interrupt cancels the dropped run, then has the agent end the
    /// dropped run's run-scoped tool grants, once. A turn that runs to its
    /// end ends them at its own terminal: the session asks nothing more.
    #[tokio::test]
    async fn a_hard_interrupt_ends_the_dropped_runs_tool_grants() {
        let (cancel_after_boundary_tx, _cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        let builder = probe_builder(
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
            cancel_after_boundary_tx,
        );
        let grant_ends = Arc::clone(&builder.dropped_run_grant_ends);
        let service = EphemeralSessionService::new(builder, 1);
        let (session_id, command_tx) = create_admitted_session(&service).await;

        service
            .interrupt(&session_id)
            .await
            .expect("admitted turn accepts hard interrupt");
        let result = deliver_start_turn(command_tx).await;
        assert!(matches!(result, Err(AgentError::Cancelled)));
        assert_eq!(
            grant_ends.load(Ordering::SeqCst),
            1,
            "the cancelled run's grants are ended once"
        );

        let next = service
            .start_turn(&session_id, start_turn_request())
            .await
            .expect("the next turn runs");
        assert_eq!(next.text, "ran");
        assert_eq!(
            grant_ends.load(Ordering::SeqCst),
            1,
            "a turn that ran to its end asks nothing more"
        );
    }

    #[tokio::test]
    async fn boundary_cancel_during_admission_requires_exact_run_authority() {
        let run_calls = Arc::new(AtomicUsize::new(0));
        let (cancel_after_boundary_tx, mut cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        let service = EphemeralSessionService::new(
            probe_builder(
                Arc::clone(&run_calls),
                Arc::new(AtomicUsize::new(0)),
                Arc::new(AtomicUsize::new(0)),
                cancel_after_boundary_tx,
            ),
            1,
        );
        let (session_id, command_tx) = create_admitted_session(&service).await;

        let error = service
            .cancel_after_boundary(&session_id)
            .await
            .expect_err("a sender without exact run authority must be unsupported");
        assert!(matches!(
            error,
            SessionError::Unsupported(operation)
                if operation == "cancel_after_boundary_exact_run_authority"
        ));
        assert!(matches!(
            cancel_after_boundary_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));

        let result = deliver_start_turn(command_tx)
            .await
            .expect("start turn should run cooperatively");
        assert_eq!(result.text, "ran");
        assert_eq!(run_calls.load(Ordering::SeqCst), 1);
        // No further command is queued after the single delivery.
        assert!(matches!(
            cancel_after_boundary_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test]
    async fn hard_interrupt_pending_when_run_result_is_ready_wins_over_success() {
        let run_calls = Arc::new(AtomicUsize::new(0));
        let cancel_calls = Arc::new(AtomicUsize::new(0));
        let compaction_abort_calls = Arc::new(AtomicUsize::new(0));
        let turn_admission_for_run = Arc::new(Mutex::new(None));
        let (cancel_after_boundary_tx, _cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        let mut builder = probe_builder(
            Arc::clone(&run_calls),
            Arc::clone(&cancel_calls),
            Arc::clone(&compaction_abort_calls),
            cancel_after_boundary_tx,
        );
        builder.turn_admission_for_run = Arc::clone(&turn_admission_for_run);
        builder.interrupt_before_success = true;
        let service = EphemeralSessionService::new(builder, 1);
        let result = service
            .create_session(create_request())
            .await
            .expect("create deferred session");
        {
            let turn_admission = service
                .sessions
                .with_handle(&result.session_id, |handle| {
                    Arc::clone(&handle.turn_admission)
                })
                .await
                .expect("session handle");
            *turn_admission_for_run
                .lock()
                .expect("turn admission probe lock poisoned") = Some(turn_admission);
        }

        struct RejectingAuthorization;
        impl meerkat_core::WorkAuthorization for RejectingAuthorization {
            fn prepare(
                &self,
                _binding: &meerkat_core::PreparedAuthorizationBinding,
            ) -> Result<
                Arc<dyn meerkat_core::PreparedOperationAuthorization>,
                meerkat_core::OperationAuthorizationError,
            > {
                Err(
                    meerkat_core::OperationRefused::new(meerkat_core::OperationRefusalKind::Denied)
                        .into(),
                )
            }
        }
        let mut request = start_turn_request();
        request.runtime.work_authorization = Some(meerkat_core::WorkAuthorizationContext::new(
            Arc::new(RejectingAuthorization),
            meerkat_core::OperationExecutionScope::Domain,
        ));
        let result = service.start_turn(&result.session_id, request).await;

        assert!(matches!(
            result,
            Err(SessionError::Agent(AgentError::Cancelled))
        ));
        assert_eq!(run_calls.load(Ordering::SeqCst), 1);
        assert_eq!(cancel_calls.load(Ordering::SeqCst), 1);
        assert_eq!(compaction_abort_calls.load(Ordering::SeqCst), 1);
    }

    /// A graceful requeue stop's suspension drops the turn as a hard
    /// interrupt does, and the agent's report decides how the turn ends:
    /// - resumable: the turn answers `RunSuspended`, publishes no cancelled
    ///   terminal, and keeps its uncommitted compaction stages;
    /// - past its final save: it ends as a stop ends it, cancelled with its
    ///   terminal (RED before: no terminal reached the stream), so its inputs
    ///   are never requeued, and its stages are aborted;
    /// - not resumable (no round commits): the same, and the runtime never
    ///   suspends it.
    /// Unrun: written while Cargo is not run.
    #[tokio::test]
    async fn a_suspended_turn_ends_by_the_agents_report() {
        let run_id = meerkat_core::lifecycle::RunId::new();
        for (outcome, suspended, cancels, aborts) in [
            (
                meerkat_core::DroppedRunSuspension::Resumable {
                    run_id: run_id.clone(),
                },
                true,
                0,
                0,
            ),
            (
                meerkat_core::DroppedRunSuspension::PastFinalSave {
                    run_id: run_id.clone(),
                },
                false,
                1,
                1,
            ),
            (
                meerkat_core::DroppedRunSuspension::NotResumable {
                    run_id: run_id.clone(),
                },
                false,
                1,
                1,
            ),
        ] {
            let run_calls = Arc::new(AtomicUsize::new(0));
            let cancel_calls = Arc::new(AtomicUsize::new(0));
            let compaction_abort_calls = Arc::new(AtomicUsize::new(0));
            let turn_admission_for_run = Arc::new(Mutex::new(None));
            let (cancel_after_boundary_tx, _cancel_after_boundary_rx) =
                tokio::sync::mpsc::unbounded_channel();
            let mut builder = probe_builder(
                Arc::clone(&run_calls),
                Arc::clone(&cancel_calls),
                Arc::clone(&compaction_abort_calls),
                cancel_after_boundary_tx,
            );
            builder.turn_admission_for_run = Arc::clone(&turn_admission_for_run);
            builder.suspend_before_success = Some(outcome.clone());
            let service = EphemeralSessionService::new(builder, 1);
            let created = service
                .create_session(create_request())
                .await
                .expect("create deferred session");
            {
                let turn_admission = service
                    .sessions
                    .with_handle(&created.session_id, |handle| {
                        Arc::clone(&handle.turn_admission)
                    })
                    .await
                    .expect("session handle");
                *turn_admission_for_run
                    .lock()
                    .expect("turn admission probe lock poisoned") = Some(turn_admission);
            }

            let result = service
                .start_turn(&created.session_id, start_turn_request())
                .await;

            if suspended {
                assert!(
                    matches!(
                        &result,
                        Err(SessionError::Agent(AgentError::RunSuspended { run_id: suspended_run }))
                            if *suspended_run == run_id
                    ),
                    "{outcome:?}: {result:?}"
                );
            } else {
                assert!(
                    matches!(&result, Err(SessionError::Agent(AgentError::Cancelled))),
                    "{outcome:?}: {result:?}"
                );
            }
            assert_eq!(run_calls.load(Ordering::SeqCst), 1, "{outcome:?}");
            assert_eq!(cancel_calls.load(Ordering::SeqCst), cancels, "{outcome:?}");
            assert_eq!(
                compaction_abort_calls.load(Ordering::SeqCst),
                aborts,
                "{outcome:?}"
            );
        }
    }

    #[tokio::test]
    async fn boundary_cancel_on_aborted_admission_requires_exact_run_authority() {
        let run_calls = Arc::new(AtomicUsize::new(0));
        let (cancel_after_boundary_tx, mut cancel_after_boundary_rx) =
            tokio::sync::mpsc::unbounded_channel();
        let service = EphemeralSessionService::new(
            probe_builder(
                Arc::clone(&run_calls),
                Arc::new(AtomicUsize::new(0)),
                Arc::new(AtomicUsize::new(0)),
                cancel_after_boundary_tx,
            ),
            1,
        );
        let (session_id, _command_tx) = create_admitted_session(&service).await;

        let error = service
            .cancel_after_boundary(&session_id)
            .await
            .expect_err("a sender without exact run authority must be unsupported");
        assert!(matches!(
            error,
            SessionError::Unsupported(operation)
                if operation == "cancel_after_boundary_exact_run_authority"
        ));
        assert!(matches!(
            cancel_after_boundary_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        {
            service
                .sessions
                .with_handle(
                    &session_id,
                    EphemeralSessionService::<AdmissionProbeBuilder>::try_abort_admitted_turn,
                )
                .await
                .expect("session handle");
        }
        // Aborting the admission does not synthesize another command; staleness
        // reset is now core-owned via the run-start flush, so no clear helper
        // re-touches the carrier here.
        assert!(matches!(
            cancel_after_boundary_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));

        let result = service
            .start_turn(&session_id, start_turn_request())
            .await
            .expect("next turn should run");
        assert_eq!(result.text, "ran");
        assert_eq!(run_calls.load(Ordering::SeqCst), 1);
    }
}

/// Shell-level interleaving tests for the 0.7.2 disciplined-shell-inputs
/// archive/teardown seam (undisciplined-shell-inputs-072.json entries 15-20).
///
/// These drive the racy orders deterministically: teardown commits between an
/// input's decision point and its delivery, and every pending waiter must
/// resolve with a typed benign/terminal outcome — never a dropped reply
/// channel, never an internal error for a legitimate interleaving.
///
/// Expected colors after Stage A codegen (DSL landed, shell not yet rewired):
/// - `pending_start_turn_resolves_cancelled_when_archive_wins`: RED
/// - `queued_context_application_resolves_after_archive_mid_turn`: RED
/// - `begin_window_shutdown_yank_resolves_cancelled`: RED
/// - `archive_closes_drain_obligation_before_task_exit`: RED
/// - `post_archive_context_application_returns_typed_not_found`: GREEN (pin)
/// - `start_turn_processed_after_archive_resolves_cancelled`: GREEN (pin)
#[cfg(test)]
#[allow(clippy::expect_used)]
mod archive_shutdown_drain_tests {
    use super::*;
    use async_trait::async_trait;
    use meerkat_core::service::{
        InitialTurnPolicy, SessionBuildOptions, SessionService, StartTurnRequest,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    const WAITER_TIMEOUT: Duration = Duration::from_secs(10);

    fn test_llm_identity(model: &str) -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: model.to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        }
    }

    /// Probe hooks shared between the test body and the agent running inside
    /// the session task.
    #[derive(Clone)]
    struct DrainProbeHooks {
        entered_run: Arc<tokio::sync::Notify>,
        release_run: Arc<tokio::sync::Semaphore>,
        entered_control: Arc<tokio::sync::Notify>,
        release_control: Arc<tokio::sync::Semaphore>,
        actor_dropped: Arc<tokio::sync::Notify>,
        /// When set, the next pending-tool-results effect handler fires
        /// `request_shutdown` on the installed turn-admission slot. That
        /// handler is the last synchronous agent seam before `begin`, so this
        /// deterministically simulates archive committing its teardown
        /// transition between admitted preflight and begin.
        yank_shutdown_before_begin: Arc<AtomicBool>,
        turn_admission: Arc<std::sync::Mutex<Option<Arc<std::sync::Mutex<TurnAdmissionSlot>>>>>,
        /// What the next run holds for as long as its future lives, so a row
        /// can act when that run is dropped.
        run_held: Arc<std::sync::Mutex<Option<RunHeld>>>,
    }

    /// An object a probe run holds (see `DrainProbeHooks::run_held`).
    type RunHeld = Box<dyn std::any::Any + Send>;

    impl DrainProbeHooks {
        fn new() -> Self {
            Self {
                entered_run: Arc::new(tokio::sync::Notify::new()),
                release_run: Arc::new(tokio::sync::Semaphore::new(0)),
                entered_control: Arc::new(tokio::sync::Notify::new()),
                release_control: Arc::new(tokio::sync::Semaphore::new(0)),
                actor_dropped: Arc::new(tokio::sync::Notify::new()),
                yank_shutdown_before_begin: Arc::new(AtomicBool::new(false)),
                turn_admission: Arc::new(std::sync::Mutex::new(None)),
                run_held: Arc::new(std::sync::Mutex::new(None)),
            }
        }

        /// What the next run holds, taken by that run.
        fn take_run_held(&self) -> Option<RunHeld> {
            self.run_held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        }

        async fn install_turn_admission<B: SessionAgentBuilder + 'static>(
            &self,
            service: &EphemeralSessionService<B>,
            session_id: &SessionId,
        ) {
            let turn_admission = service
                .sessions
                .with_handle(session_id, |handle| Arc::clone(&handle.turn_admission))
                .await
                .expect("session handle");
            *self
                .turn_admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(turn_admission);
        }
    }

    #[derive(Clone)]
    struct DrainProbeBuilder {
        hooks: DrainProbeHooks,
    }

    struct DrainProbeAgent {
        session_id: SessionId,
        identity: SessionLlmIdentity,
        hooks: DrainProbeHooks,
        transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    }

    impl Drop for DrainProbeAgent {
        fn drop(&mut self) {
            self.hooks.actor_dropped.notify_one();
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgentBuilder for DrainProbeBuilder {
        type Agent = DrainProbeAgent;

        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn build_agent(
            &self,
            req: &CreateSessionRequest,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<Self::Agent, SessionError> {
            Ok(DrainProbeAgent {
                session_id: SessionId::new(),
                identity: test_llm_identity(&req.model),
                hooks: self.hooks.clone(),
                transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
            })
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgent for DrainProbeAgent {
        async fn run_with_events(
            &mut self,
            _prompt: ContentInput,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            let _held = self.hooks.take_run_held();
            self.hooks.entered_run.notify_one();
            self.hooks
                .release_run
                .acquire()
                .await
                .expect("drain probe run release semaphore should stay open")
                .forget();
            Ok(RunResult {
                reasoning_effort: None,
                text: "ran".to_string(),
                session_id: self.session_id.clone(),
                usage: Usage::default(),
                turns: 1,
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
            _overlay: Option<TurnToolOverlay>,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn apply_pending_tool_results(
            &mut self,
            results: Vec<meerkat_core::ToolResult>,
        ) -> Result<(), AgentError> {
            if !results.is_empty() {
                return Err(AgentError::ConfigError(
                    "drain probe does not support pending tool results".to_string(),
                ));
            }
            if self
                .hooks
                .yank_shutdown_before_begin
                .swap(false, Ordering::SeqCst)
            {
                let turn_admission = self
                    .hooks
                    .turn_admission
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
                    .ok_or_else(|| {
                        AgentError::InternalError(
                            "drain probe has no installed turn-admission slot".to_string(),
                        )
                    })?;
                lock_turn_admission(&turn_admission)
                    .request_shutdown()
                    .map_err(|error| {
                        AgentError::InternalError(format!(
                            "drain probe failed to yank shutdown before begin: {error}"
                        ))
                    })?;
            }
            Ok(())
        }

        async fn abort_uncommitted_compaction_projections(&mut self) -> Result<(), AgentError> {
            self.hooks.entered_control.notify_one();
            self.hooks
                .release_control
                .acquire()
                .await
                .expect("drain probe control release semaphore should stay open")
                .forget();
            Ok(())
        }

        fn hot_swap_llm_identity(
            &mut self,
            _client: Arc<dyn meerkat_core::AgentLlmClient>,
            _identity: SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn cancel(&mut self) {}

        fn session_id(&self) -> SessionId {
            self.session_id.clone()
        }

        fn snapshot(&self) -> SessionSnapshot {
            SessionSnapshot {
                created_at: SystemTime::now(),
                updated_at: SystemTime::now(),
                message_count: 0,
                total_tokens: 0,
                usage: Usage::default(),
                last_assistant_text: None,
            }
        }

        fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::error::AgentError> {
            Ok(meerkat_core::Session::new())
        }

        fn session_transcript_authority(
            &self,
        ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::error::AgentError> {
            let session = self.session_clone()?;
            SessionTranscriptAuthoritySnapshot::from_session(&session)
        }

        fn observed_session_tail(&self) -> ObservedSessionTailKind {
            ObservedSessionTailKind::Empty
        }

        fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
            Some(self.identity.clone())
        }

        fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
            self.transient_turn_context_state.clone()
        }
    }

    fn create_request() -> CreateSessionRequest {
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "archive-drain-test".to_string(),
            prompt: ContentInput::Text("defer".to_string()),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions::default()),
            labels: None,
        }
    }

    fn start_turn_request() -> StartTurnRequest {
        StartTurnRequest {
            injected_context: Vec::new(),
            prompt: ContentInput::Text("go".to_string()),
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
        }
    }

    async fn command_tx_for<B: SessionAgentBuilder + 'static>(
        service: &EphemeralSessionService<B>,
        session_id: &SessionId,
    ) -> mpsc::Sender<SessionCommand> {
        service
            .sessions
            .with_handle(session_id, |handle| handle.command_tx.clone())
            .await
            .expect("session handle")
    }

    async fn turn_admission_for<B: SessionAgentBuilder + 'static>(
        service: &EphemeralSessionService<B>,
        session_id: &SessionId,
    ) -> Arc<std::sync::Mutex<TurnAdmissionSlot>> {
        service
            .sessions
            .with_handle(session_id, |handle| Arc::clone(&handle.turn_admission))
            .await
            .expect("session handle")
    }

    /// Entry 16/18 ("Archive-Unregister-Command-Leapfrog"): a runtime context
    /// application queued behind archive's `Shutdown` command must resolve
    /// its waiter with a typed benign outcome — the appends are dropped with
    /// the archived session — instead of the session task exiting and
    /// dropping the reply channel.
    #[tokio::test]
    async fn pending_start_turn_resolves_cancelled_when_archive_wins() {
        let hooks = DrainProbeHooks::new();
        let service = Arc::new(EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        ));
        let created = service
            .create_session(create_request())
            .await
            .expect("create deferred session");
        let session_id = created.session_id.clone();
        let command_tx = command_tx_for(service.as_ref(), &session_id).await;

        // Occupy the session task with a live run.
        let turn_service = Arc::clone(&service);
        let turn_session = session_id.clone();
        let turn = tokio::spawn(async move {
            turn_service
                .start_turn(&turn_session, start_turn_request())
                .await
        });
        tokio::time::timeout(WAITER_TIMEOUT, hooks.entered_run.notified())
            .await
            .expect("turn should enter the probe run");

        // Archive (queues Shutdown), THEN deliver the racing start-turn via
        // the pre-archive handle: it queues behind Shutdown.
        service.archive(&session_id).await.expect("archive");
        let (result_tx, result_rx) = oneshot::channel();
        let request = start_turn_request();
        command_tx
            .send(SessionCommand::StartTurn {
                prompt: request.prompt,
                system_messages: request.system_prompt.into_iter().collect(),
                injected_context: request.injected_context,
                run_context: Box::default(),
                runtime: Box::new(request.runtime),
                event_tx: request.event_tx,
                result_tx,
                active_admission: None,
            })
            .await
            .expect("pre-archive handle accepts the queued start-turn");

        hooks.release_run.add_permits(1);
        let run_result = tokio::time::timeout(WAITER_TIMEOUT, turn)
            .await
            .expect("turn task should finish")
            .expect("turn task should not panic")
            .expect("committed turn must succeed");
        assert_eq!(run_result.text, "ran");

        let pending = tokio::time::timeout(WAITER_TIMEOUT, result_rx)
            .await
            .expect("pending start-turn waiter should settle")
            .expect(
                "start-turn racing archive must resolve with the typed cancellation, \
                 not a dropped result channel",
            );
        assert!(
            matches!(pending.result, Err(AgentError::Cancelled)),
            "pending start-turn must resolve with the typed cancellation, got {pending:?}"
        );
    }

    /// S101: a committed live channel close never waits on a member session
    /// that is busy in a turn. While the turn is held, every close enqueue
    /// completes without yielding, more closes than the command queue holds
    /// included. Nothing is published while the turn runs; after the turn
    /// releases, the actor publishes every `LiveChannelClosed`, in close
    /// order.
    #[tokio::test]
    async fn live_channel_closed_enqueues_during_a_held_turn_and_publishes_after_it() {
        use futures::FutureExt as _;

        let hooks = DrainProbeHooks::new();
        let service = Arc::new(EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        ));
        let session_id = service
            .create_session(create_request())
            .await
            .expect("create member session")
            .session_id;
        let mut events = service
            .subscribe_session_events_raw(&session_id)
            .await
            .expect("subscribe to session events");

        let turn_service = Arc::clone(&service);
        let turn_session = session_id.clone();
        let turn = tokio::spawn(async move {
            turn_service
                .start_turn(&turn_session, start_turn_request())
                .await
        });
        tokio::time::timeout(WAITER_TIMEOUT, hooks.entered_run.notified())
            .await
            .expect("turn should enter the probe run");

        let closes = COMMAND_CHANNEL_CAPACITY + 2;
        for index in 0..closes {
            service
                .enqueue_live_channel_closed(
                    &session_id,
                    meerkat_core::LiveChannelId::new(format!("channel-{index}")),
                    meerkat_core::LiveChannelCloseReason::ClientRequested,
                    false,
                )
                .now_or_never()
                .expect("a close enqueue never waits on the busy session")
                .expect("a running session accepts the close notice");
        }
        tokio::task::yield_now().await;
        while let Ok(envelope) = events.try_recv() {
            assert!(
                !matches!(envelope.payload, AgentEvent::LiveChannelClosed { .. }),
                "LiveChannelClosed must not publish while the turn holds the actor"
            );
        }

        hooks.release_run.add_permits(1);
        let mut published = Vec::new();
        while published.len() < closes {
            let envelope = tokio::time::timeout(WAITER_TIMEOUT, events.recv())
                .await
                .expect("the actor publishes the closes after the turn releases")
                .expect("session event stream stays open");
            if let AgentEvent::LiveChannelClosed { channel_id, .. } = envelope.payload {
                published.push(channel_id);
            }
        }
        let expected: Vec<String> = (0..closes)
            .map(|index| format!("channel-{index}"))
            .collect();
        assert_eq!(published, expected, "closes publish in close order");
        tokio::time::timeout(WAITER_TIMEOUT, turn)
            .await
            .expect("turn task should finish")
            .expect("turn task should not panic")
            .expect("held turn completes");
    }

    #[tokio::test]
    async fn live_channel_closed_for_a_session_with_no_actor_is_a_typed_drop() {
        let service = EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: DrainProbeHooks::new(),
            },
            1,
        );
        let outcome = service
            .enqueue_live_channel_closed(
                &SessionId::new(),
                meerkat_core::LiveChannelId::new("channel"),
                meerkat_core::LiveChannelCloseReason::ClientRequested,
                false,
            )
            .await;
        assert_eq!(
            outcome,
            Err(LiveChannelClosedNotPublished::SessionNotRunning)
        );
    }

    #[tokio::test]
    async fn live_close_refuses_pending_turn_without_cancel_or_late_mutation() {
        let hooks = DrainProbeHooks::new();
        let service = Arc::new(EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        ));
        let session_id = service
            .create_session(create_request())
            .await
            .expect("create pending-turn fixture")
            .session_id;
        let turn_service = Arc::clone(&service);
        let turn_session = session_id.clone();
        let turn = tokio::spawn(async move {
            turn_service
                .start_turn(&turn_session, start_turn_request())
                .await
        });
        hooks.entered_run.notified().await;
        let channel_id = meerkat_core::LiveChannelId::new("pending-tool-close");
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            service
                .resolve_live_assistant_playback_on_channel_close(&session_id, channel_id.clone()),
        )
        .await
        .expect("close must not wait for an ordinary pending tool turn");
        assert!(matches!(result, Err(SessionError::Busy { .. })));
        hooks.release_run.add_permits(1);
        assert_eq!(
            turn.await
                .expect("join pending turn")
                .expect("ordinary turn completes")
                .text,
            "ran",
            "close cannot acquire cancellation authority for an ordinary run"
        );
        assert!(
            service
                .resolve_live_assistant_playback_on_channel_close(&session_id, channel_id)
                .await
                .expect("retry close after pending turn settles")
                .is_none(),
            "retry observes no manufactured playback target"
        );
    }

    /// Pin (GREEN): a start-turn the task DOES dequeue after archive's
    /// shutdown transition already resolves with the typed cancellation via
    /// `AuthorizeStartTurnDispatchShuttingDown` -> `Cancelled`.
    #[tokio::test]
    async fn start_turn_processed_after_archive_resolves_cancelled() {
        let hooks = DrainProbeHooks::new();
        let service = EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        );
        let created = service
            .create_session(create_request())
            .await
            .expect("create deferred session");
        let session_id = created.session_id.clone();
        let command_tx = command_tx_for(&service, &session_id).await;
        let turn_admission = turn_admission_for(&service, &session_id).await;

        // Claim the admission (the start-turn decision point), then let the
        // archive teardown transition commit BEFORE the command is delivered.
        {
            service
                .sessions
                .with_handle(&session_id, |handle| {
                    EphemeralSessionService::<DrainProbeBuilder>::request_start_turn(
                        &session_id,
                        handle,
                    )
                    .expect("idle session admits the turn");
                })
                .await
                .expect("session handle");
        }
        {
            let mut slot = lock_turn_admission(&turn_admission);
            slot.request_shutdown()
                .expect("admitted slot accepts shutdown");
        }

        let (result_tx, result_rx) = oneshot::channel();
        let request = start_turn_request();
        command_tx
            .send(SessionCommand::StartTurn {
                prompt: request.prompt,
                system_messages: request.system_prompt.into_iter().collect(),
                injected_context: request.injected_context,
                run_context: Box::default(),
                runtime: Box::new(request.runtime),
                event_tx: request.event_tx,
                result_tx,
                active_admission: None,
            })
            .await
            .expect("live handle accepts the start-turn command");

        let pending = tokio::time::timeout(WAITER_TIMEOUT, result_rx)
            .await
            .expect("start-turn waiter should settle")
            .expect("start-turn waiter must resolve");
        assert!(
            matches!(pending.result, Err(AgentError::Cancelled)),
            "start-turn dispatched into ShuttingDown must cancel cleanly, got {pending:?}"
        );
    }

    /// Entries 19/20 (begin-window flavor of the mid-arm yank): archive's
    /// shutdown transition commits between the admitted preflight and the
    /// begin step. The waiter must see the typed cancellation, not an
    /// "illegal begin-run transition" internal error.
    #[tokio::test]
    async fn begin_window_shutdown_yank_resolves_cancelled() {
        let hooks = DrainProbeHooks::new();
        let service = EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        );
        let created = service
            .create_session(create_request())
            .await
            .expect("create deferred session");
        let session_id = created.session_id.clone();
        hooks.install_turn_admission(&service, &session_id).await;
        hooks
            .yank_shutdown_before_begin
            .store(true, Ordering::SeqCst);

        let result = tokio::time::timeout(
            WAITER_TIMEOUT,
            service.start_turn(&session_id, start_turn_request()),
        )
        .await
        .expect("begin-window shutdown yank must settle the start-turn waiter");

        assert!(
            matches!(result, Err(SessionError::Agent(AgentError::Cancelled))),
            "a start-turn yanked into ShuttingDown before begin must cancel cleanly, \
             got {result:?}"
        );
    }

    #[tokio::test]
    async fn archive_does_not_wait_for_saturated_command_queue() {
        let hooks = DrainProbeHooks::new();
        let service = Arc::new(EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            2,
        ));
        let created = service
            .create_session(create_request())
            .await
            .expect("create deferred session");
        let session_id = created.session_id.clone();
        let other_session_id = service
            .create_session(create_request())
            .await
            .expect("create unrelated deferred session")
            .session_id;
        let command_tx = command_tx_for(service.as_ref(), &session_id).await;

        // Hold the actor inside a run so its command receiver cannot drain.
        let turn_service = Arc::clone(&service);
        let turn_session = session_id.clone();
        let turn = tokio::spawn(async move {
            turn_service
                .start_turn(&turn_session, start_turn_request())
                .await
        });
        tokio::time::timeout(WAITER_TIMEOUT, hooks.entered_run.notified())
            .await
            .expect("turn should enter the probe run");

        // Fill every command slot. Archive must use the out-of-band shutdown
        // wake rather than competing for ordinary command capacity.
        let mut queued_probe_replies = Vec::with_capacity(COMMAND_CHANNEL_CAPACITY);
        for _ in 0..COMMAND_CHANNEL_CAPACITY {
            let (reply_tx, reply_rx) = oneshot::channel();
            command_tx
                .send(SessionCommand::VisibleToolDefs { reply_tx })
                .await
                .expect("blocked actor keeps its command receiver alive");
            queued_probe_replies.push(reply_rx);
        }

        tokio::time::timeout(Duration::from_secs(1), service.archive(&session_id))
            .await
            .expect("archive must not wait for shutdown command capacity")
            .expect("archive must succeed");

        assert!(
            !service
                .has_live_session(&session_id)
                .await
                .expect("archived session live query"),
            "archive must remove the exact live actor"
        );
        assert!(
            service
                .archived_sessions
                .read()
                .await
                .contains_key(&session_id),
            "archive must publish the archived view"
        );

        // Unrelated session B stays promptly readable through both the public
        // live-query and the read path used by interrupt dispatch.
        let other_is_live = tokio::time::timeout(
            Duration::from_secs(1),
            service.has_live_session(&other_session_id),
        )
        .await
        .expect("archive A must not block live-session reads for B")
        .expect("B live-session query should succeed");
        assert!(other_is_live);
        let other_interrupt =
            tokio::time::timeout(Duration::from_secs(1), service.interrupt(&other_session_id))
                .await
                .expect("archive A must not block interrupt-relevant registry access for B");
        assert!(
            matches!(other_interrupt, Err(SessionError::NotRunning { .. })),
            "idle B should remain promptly readable and report NotRunning, got {other_interrupt:?}"
        );
        // The in-flight turn finishes, observes ShuttingDown, and drains every
        // command that was buffered before archive closed the actor channel.
        hooks.release_run.add_permits(1);
        let run_result = tokio::time::timeout(WAITER_TIMEOUT, turn)
            .await
            .expect("turn task should finish")
            .expect("turn task should not panic")
            .expect("in-flight turn must complete");
        assert_eq!(run_result.text, "ran");
        for reply in queued_probe_replies {
            tokio::time::timeout(WAITER_TIMEOUT, reply)
                .await
                .expect("queued command must drain")
                .expect("queued command reply sender must remain live");
        }
        service
            .archive(&other_session_id)
            .await
            .expect("cleanup unrelated session");
    }

    /// The non-waiting controller pin: while a turn runs (it holds the
    /// session's turn boundary) the pin answers at once that the boundary is
    /// held and sends nothing to the actor; once the turn ends it reaches the
    /// idle actor.
    #[tokio::test]
    async fn try_pin_answers_busy_while_a_turn_runs_and_reaches_the_idle_actor() {
        let hooks = DrainProbeHooks::new();
        let service = Arc::new(EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        ));
        let created = service
            .create_session(create_request())
            .await
            .expect("create session");
        let session_id = created.session_id;
        let witness = service
            .live_session_actor_witness(&session_id)
            .await
            .expect("live actor witness");

        let turn_service = Arc::clone(&service);
        let turn_session = session_id.clone();
        let turn = tokio::spawn(async move {
            turn_service
                .start_turn(&turn_session, start_turn_request())
                .await
        });
        tokio::time::timeout(WAITER_TIMEOUT, hooks.entered_run.notified())
            .await
            .expect("turn should enter the probe run");
        let busy = tokio::time::timeout(
            Duration::from_secs(2),
            service.try_pin_controller_client_for_actor(&witness),
        )
        .await
        .expect("a running turn is never waited for");
        assert!(
            matches!(busy, Err(TryPinControllerError::TurnBoundaryHeld)),
            "a running turn holds the boundary: {:?}",
            busy.as_ref().err()
        );

        hooks.release_run.add_permits(1);
        tokio::time::timeout(WAITER_TIMEOUT, turn)
            .await
            .expect("turn task should finish")
            .expect("turn task should not panic")
            .expect("the turn completes");
        let pinned = tokio::time::timeout(
            WAITER_TIMEOUT,
            service.try_pin_controller_client_for_actor(&witness),
        )
        .await
        .expect("an idle actor answers");
        assert!(
            !matches!(pinned, Err(TryPinControllerError::TurnBoundaryHeld)),
            "a free boundary reaches the actor: {:?}",
            pinned.as_ref().err()
        );
        service.archive(&session_id).await.expect("cleanup");
    }

    #[tokio::test]
    async fn discard_live_session_actor_does_not_wait_for_saturated_command_queue() {
        let hooks = DrainProbeHooks::new();
        let service = Arc::new(EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        ));
        let created = service
            .create_session(create_request())
            .await
            .expect("create session");
        let session_id = created.session_id;
        let command_tx = command_tx_for(service.as_ref(), &session_id).await;
        let witness = service
            .live_session_actor_witness(&session_id)
            .await
            .expect("live actor witness");

        let (control_reply_tx, control_reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AbortUncommittedCompactionProjections {
                reply_tx: control_reply_tx,
            })
            .await
            .expect("send actor-blocking control command");
        tokio::time::timeout(WAITER_TIMEOUT, hooks.entered_control.notified())
            .await
            .expect("actor should enter the blocking control command");

        let mut queued_probe_replies = Vec::with_capacity(COMMAND_CHANNEL_CAPACITY);
        for _ in 0..COMMAND_CHANNEL_CAPACITY {
            let (reply_tx, reply_rx) = oneshot::channel();
            command_tx
                .send(SessionCommand::VisibleToolDefs { reply_tx })
                .await
                .expect("blocked actor keeps its command receiver alive");
            queued_probe_replies.push(reply_rx);
        }

        tokio::time::timeout(
            Duration::from_secs(1),
            service.discard_live_session_actor(&witness),
        )
        .await
        .expect("discard must not wait for shutdown command capacity")
        .expect("discard should succeed");

        hooks.release_control.add_permits(1);
        tokio::time::timeout(WAITER_TIMEOUT, control_reply_rx)
            .await
            .expect("in-flight control command must resolve")
            .expect("in-flight control reply sender must remain live")
            .expect("in-flight control command must complete");
        for reply in queued_probe_replies {
            tokio::time::timeout(WAITER_TIMEOUT, reply)
                .await
                .expect("queued command must drain")
                .expect("queued command reply sender must remain live");
        }
        tokio::time::timeout(WAITER_TIMEOUT, command_tx.closed())
            .await
            .expect("Notify-driven shutdown must close the actor command channel");
    }

    /// Regression (0.7.2): `discard_live_session` must be idempotent.
    ///
    /// The runtime-loop drain in `unregister_session` (D1) quiesces the loop,
    /// whose `StopRuntimeExecutor` clean exit discards the live handle. A caller
    /// that then explicitly discards the same session (e.g. same-process mob
    /// restart in `smoke_mob_resume`) raced that teardown and got `NotFound`,
    /// which `.expect()` turned into a panic. "Not live" is the desired end
    /// state, so a redundant discard must be `Ok(())`. This is a regular
    /// (non-live, CI-gated) guard for the behavior the smoke lane caught.
    #[tokio::test]
    async fn discard_live_session_is_idempotent() {
        let hooks = DrainProbeHooks::new();
        let service = EphemeralSessionService::new(DrainProbeBuilder { hooks }, 1);
        let created = service
            .create_session(create_request())
            .await
            .expect("create session");
        let session_id = created.session_id.clone();

        // First discard removes the live handle.
        service
            .discard_live_session(&session_id)
            .await
            .expect("first discard removes the live handle");

        // Second discard of the now-absent handle must be a benign no-op, NOT
        // `NotFound` — this is the exact interleaving the teardown drain
        // produces against an explicit caller discard.
        service
            .discard_live_session(&session_id)
            .await
            .expect("second discard is idempotent, not NotFound");

        // A never-materialized session is likewise `Ok(())`.
        let never_live = SessionId::new();
        service
            .discard_live_session(&never_live)
            .await
            .expect("discarding a never-materialized session is idempotent");
    }

    /// The retained exits read: a removed actor that is still running is
    /// pending under its session, in the order of retention, and counted in
    /// the total; once its task has finished it is no longer pending, before
    /// anything prunes its entry, and the total has not moved back.
    #[tokio::test]
    async fn removed_actor_exits_read_names_a_pending_exit_until_the_actor_has_finished() {
        let hooks = DrainProbeHooks::new();
        let service = Arc::new(EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            2,
        ));
        assert_eq!(
            service.removed_actor_exits_read(),
            RemovedActorExitsRead::default(),
            "nothing was ever removed"
        );

        let created = service
            .create_session(create_request())
            .await
            .expect("create session");
        let session_id = created.session_id;
        let command_tx = command_tx_for(service.as_ref(), &session_id).await;
        let witness = service
            .live_session_actor_witness(&session_id)
            .await
            .expect("live actor witness");
        // Hold the actor inside a control command, so that it is still
        // running after its removal.
        let (control_reply_tx, control_reply_rx) = oneshot::channel();
        command_tx
            .send(SessionCommand::AbortUncommittedCompactionProjections {
                reply_tx: control_reply_tx,
            })
            .await
            .expect("send actor-blocking control command");
        tokio::time::timeout(WAITER_TIMEOUT, hooks.entered_control.notified())
            .await
            .expect("actor should enter the blocking control command");
        assert_eq!(
            service.removed_actor_exits_read(),
            RemovedActorExitsRead::default(),
            "a live session is not a removed one"
        );

        service
            .discard_live_session_actor(&witness)
            .await
            .expect("discard should succeed");
        let held = service.removed_actor_exits_read();
        assert_eq!(held.retained_total, 1);
        assert_eq!(held.pending, vec![session_id.clone()]);
        assert_eq!(held.pending_for(&session_id), 1);
        assert_eq!(held.pending_for(&SessionId::new()), 0);

        hooks.release_control.add_permits(1);
        let _ = tokio::time::timeout(WAITER_TIMEOUT, control_reply_rx)
            .await
            .expect("in-flight control command must resolve");
        // No waiter and no later removal prunes the entry here: a finished
        // entry is simply not pending.
        tokio::time::timeout(WAITER_TIMEOUT, async {
            while !service.removed_actor_exits_read().pending.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the removed actor finishes once it is released");
        let after = service.removed_actor_exits_read();
        assert_eq!(after.retained_total, 1, "the total only grows");
        assert!(after.pending.is_empty());

        // A second removal moves the total, whatever became of the first.
        let second = service
            .create_session(create_request())
            .await
            .expect("create a second session");
        service
            .discard_live_session(&second.session_id)
            .await
            .expect("discard the second session");
        assert_eq!(service.removed_actor_exits_read().retained_total, 2);
        tokio::time::timeout(
            WAITER_TIMEOUT,
            service.await_removed_actor_exit(&second.session_id),
        )
        .await
        .expect("the second removed actor exits");
        let settled = service.removed_actor_exits_read();
        assert_eq!(settled.retained_total, 2);
        assert!(settled.pending.is_empty());
    }

    /// D1: archive teardown is only complete once the machine-owned drain
    /// obligation has closed — the session task must flush pending admission
    /// work and fire `ResolvePendingAdmissionDrained` before it exits.
    #[tokio::test]
    async fn archive_closes_drain_obligation_before_task_exit() {
        let hooks = DrainProbeHooks::new();
        let service = EphemeralSessionService::new(DrainProbeBuilder { hooks }, 1);
        let created = service
            .create_session(create_request())
            .await
            .expect("create deferred session");
        let session_id = created.session_id.clone();
        let command_tx = command_tx_for(&service, &session_id).await;
        let turn_admission = turn_admission_for(&service, &session_id).await;

        service.archive(&session_id).await.expect("archive");

        // The session task exits once it has observed the out-of-band shutdown
        // wake; the command channel closes with it.
        tokio::time::timeout(WAITER_TIMEOUT, command_tx.closed())
            .await
            .expect("session task should exit after archive");

        let slot = lock_turn_admission(&turn_admission);
        assert_eq!(slot.phase(), TurnAdmissionPhase::ShuttingDown);
        assert!(
            !slot.admission_drain_pending(),
            "the session task must close the machine-owned drain obligation \
             (ResolvePendingAdmissionDrained) before it exits"
        );
    }

    #[tokio::test]
    async fn closed_command_channel_authorizes_teardown_before_task_exit() {
        let hooks = DrainProbeHooks::new();
        let service = EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        );
        let created = service
            .create_session(create_request())
            .await
            .expect("create deferred session");
        let turn_admission = turn_admission_for(&service, &created.session_id).await;

        drop(service);

        tokio::time::timeout(WAITER_TIMEOUT, hooks.actor_dropped.notified())
            .await
            .expect("closed command channel must let the actor exit");
        let slot = lock_turn_admission(&turn_admission);
        assert_eq!(slot.phase(), TurnAdmissionPhase::ShuttingDown);
        assert!(
            !slot.admission_drain_pending(),
            "channel-close teardown must close the generated drain obligation before actor exit"
        );
    }

    #[tokio::test]
    async fn shutdown_preserves_legacy_unit_return() {
        let service = EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: DrainProbeHooks::new(),
            },
            1,
        );

        let shutdown_output: () = service.shutdown().await;
        assert_eq!(shutdown_output, ());
    }

    /// A host's runtime that stops while a session's turn is in flight takes
    /// the session task with it. The runtime loop serving the session runs on
    /// a runtime that outlives the host's, and before it writes anything for
    /// the turn it asks whether the task ended with its runtime. The stopping
    /// runtime closes its task list first, then drops each task's future in
    /// pieces: the turn's result sender goes before the task's command
    /// receiver. Here the probe run holds that drop part way, after the
    /// runtime closed and before the command receiver goes, and the task is
    /// asked there, then again once the drop has finished. Both times it has
    /// ended with its runtime: a stopped runtime runs nothing more of it.
    ///
    /// The session is asked at the same two moments whether it is active.
    /// This service's read and list answer what the actor last published,
    /// so the session reads as active at both, also once its task is gone.
    /// What the persistent service's list and summary ask, whether the live
    /// actor runs a turn, answers by the command channel as well: active
    /// while the runtime still drops the task, whose command channel is
    /// open, and not active once the task is dropped and the channel is
    /// closed.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    #[test]
    fn a_session_task_ended_with_its_runtime_while_the_runtime_still_drops_it() {
        // Reports that the run is being dropped, then holds the dropping
        // thread until the row releases it, for at most the waiter bound so
        // a red row cannot hold the stopping runtime for good.
        struct HeldDrop {
            dropping: std::sync::mpsc::Sender<()>,
            release: std::sync::mpsc::Receiver<()>,
        }

        impl Drop for HeldDrop {
            fn drop(&mut self) {
                let _ = self.dropping.send(());
                let _ = self.release.recv_timeout(WAITER_TIMEOUT);
            }
        }

        // The host's runtime, which creates the session and so runs its
        // task, and another runtime of the process, which outlives it.
        let host = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("the host's runtime");
        let process = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("the process's runtime");
        let hooks = DrainProbeHooks::new();
        let service = Arc::new(EphemeralSessionService::new(
            DrainProbeBuilder {
                hooks: hooks.clone(),
            },
            1,
        ));
        let session_id = host
            .block_on(service.create_session(create_request()))
            .expect("create the session on the host's runtime")
            .session_id;
        let (dropping_tx, dropping_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let held: RunHeld = Box::new(HeldDrop {
            dropping: dropping_tx,
            release: release_rx,
        });
        *hooks
            .run_held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(held);
        let turn = {
            let service = Arc::clone(&service);
            let session_id = session_id.clone();
            process
                .spawn(async move { service.start_turn(&session_id, start_turn_request()).await })
        };
        process.block_on(async {
            tokio::time::timeout(WAITER_TIMEOUT, hooks.entered_run.notified())
                .await
                .expect("the turn enters the held run");
        });

        let stopping = std::thread::spawn(move || host.shutdown_timeout(WAITER_TIMEOUT));
        dropping_rx
            .recv_timeout(WAITER_TIMEOUT)
            .expect("the stopping runtime drops the session task's run");
        // Whether the session's read and its list entry say that it is
        // active, in that order (`None` where one does not answer for it),
        // then whether its live actor runs a turn, asked for the one session
        // and for all of them.
        let activity = |service: &Arc<EphemeralSessionService<DrainProbeBuilder>>| {
            let read = process
                .block_on(service.read(&session_id))
                .ok()
                .map(|view| view.state.is_active);
            let listed = process
                .block_on(service.list(meerkat_core::service::SessionQuery::default()))
                .ok()
                .and_then(|sessions| {
                    sessions
                        .into_iter()
                        .find(|summary| summary.session_id == session_id)
                        .map(|summary| summary.is_active)
                });
            let actor = process.block_on(service.live_actor_runs_a_turn(&session_id));
            let among = process
                .block_on(service.sessions_running_a_turn())
                .contains(&session_id);
            ((read, listed), (actor, among))
        };
        let while_dropping =
            process.block_on(service.session_task_ended_with_its_runtime(&session_id));
        let active_while_dropping = activity(&service);
        drop(release_tx);
        stopping.join().expect("the host's runtime stops");
        let once_dropped =
            process.block_on(service.session_task_ended_with_its_runtime(&session_id));
        let active_once_dropped = activity(&service);
        let turn_result =
            process.block_on(async move { tokio::time::timeout(WAITER_TIMEOUT, turn).await });
        let turn_lost_its_result = matches!(turn_result, Ok(Ok(Err(_))));

        assert_eq!(
            (while_dropping, once_dropped, turn_lost_its_result),
            (true, true, true),
            "a session task whose runtime stopped has ended with that runtime while the \
             runtime still drops it, before its command receiver goes, as after; the \
             turn's caller lost its result"
        );
        assert_eq!(
            (active_while_dropping, active_once_dropped),
            (
                ((Some(true), Some(true)), (true, true)),
                ((Some(true), Some(true)), (false, false)),
            ),
            "a session whose task's runtime stopped inside a turn: its read and its list \
             entry say active while the runtime still drops the task and once the task is \
             dropped, as its actor last published; whether its live actor runs a turn, asked \
             for the one session and for all, says so only while the task is being dropped"
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod inline_video_admission_tests {
    use super::*;
    use async_trait::async_trait;
    use meerkat_core::Provider;
    use meerkat_core::service::{
        DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions, SessionService,
        StartTurnRequest,
    };
    use meerkat_core::types::{ContentBlock, VideoData};
    use std::sync::{Arc, Mutex};

    fn identity(provider: Provider, model: &str) -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: model.to_string(),
            provider,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        }
    }

    fn inline_video_prompt() -> ContentInput {
        ContentInput::Blocks(vec![
            ContentBlock::Text {
                text: "describe this".to_string(),
            },
            ContentBlock::Video {
                media_type: "video/mp4".to_string(),
                duration_ms: 1_000,
                data: VideoData::Inline {
                    data: "AAAA".to_string(),
                },
            },
        ])
    }

    struct BuilderIdentityProbe {
        identity: Option<SessionLlmIdentity>,
        committed_identity_before_turn_failure: Option<SessionLlmIdentity>,
        validated_identities: Arc<Mutex<Vec<SessionLlmIdentity>>>,
        run_result_session_id: Option<SessionId>,
    }

    struct BuilderIdentityAgent {
        session_id: SessionId,
        identity: Option<SessionLlmIdentity>,
        committed_identity_before_turn_failure: Option<SessionLlmIdentity>,
        run_result_session_id: Option<SessionId>,
        transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle,
    }

    struct NoopAgentLlmClient {
        model: String,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl meerkat_core::AgentLlmClient for NoopAgentLlmClient {
        async fn stream_response(
            &self,
            _messages: &[meerkat_core::Message],
            _tools: &[Arc<meerkat_core::ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<
                &meerkat_core::lifecycle::run_primitive::ProviderParamsOverride,
            >,
        ) -> Result<meerkat_core::LlmStreamResult, AgentError> {
            Err(AgentError::ConfigError(
                "noop test client should not be called".to_string(),
            ))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        fn model(&self) -> &str {
            &self.model
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgentBuilder for BuilderIdentityProbe {
        type Agent = BuilderIdentityAgent;

        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn model_supports_inline_video(&self, identity: &SessionLlmIdentity) -> Option<bool> {
            self.validated_identities
                .lock()
                .expect("validated identities lock poisoned")
                .push(identity.clone());
            Some(
                self.identity
                    .as_ref()
                    .is_some_and(|expected| identity == expected),
            )
        }

        async fn build_agent(
            &self,
            _req: &CreateSessionRequest,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<Self::Agent, SessionError> {
            Ok(BuilderIdentityAgent {
                session_id: SessionId::new(),
                identity: self.identity.clone(),
                committed_identity_before_turn_failure: self
                    .committed_identity_before_turn_failure
                    .clone(),
                run_result_session_id: self.run_result_session_id.clone(),
                transient_turn_context_state: meerkat_core::TransientTurnContextStateHandle::new(),
            })
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl SessionAgent for BuilderIdentityAgent {
        async fn run_with_events(
            &mut self,
            _prompt: ContentInput,
            _event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<RunResult, AgentError> {
            if let Some(target) = self.committed_identity_before_turn_failure.take() {
                self.identity = Some(target.clone());
                return Err(AgentError::llm(
                    target.provider.as_str(),
                    meerkat_core::error::LlmFailureReason::InvalidModel(target.model.clone()),
                    "backup terminal failure",
                ));
            }

            // Deliberately mutate the identity reported by the agent whenever
            // an alternate result identity is configured. The session task
            // must compare against its pre-run canonical ID, not ask the agent
            // for a potentially changed ID after the turn.
            if let Some(run_result_session_id) = &self.run_result_session_id {
                self.session_id = run_result_session_id.clone();
            }
            Ok(RunResult {
                reasoning_effort: None,
                text: "ok".to_string(),
                session_id: self
                    .run_result_session_id
                    .clone()
                    .unwrap_or_else(|| self.session_id.clone()),
                usage: Usage::default(),
                turns: 1,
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
            _overlay: Option<TurnToolOverlay>,
        ) -> Result<(), AgentError> {
            Ok(())
        }

        fn hot_swap_llm_identity(
            &mut self,
            _client: Arc<dyn meerkat_core::AgentLlmClient>,
            identity: SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), AgentError> {
            self.identity = Some(identity);
            Ok(())
        }

        fn cancel(&mut self) {}

        fn session_id(&self) -> SessionId {
            self.session_id.clone()
        }

        fn snapshot(&self) -> SessionSnapshot {
            SessionSnapshot {
                created_at: SystemTime::now(),
                updated_at: SystemTime::now(),
                message_count: 0,
                total_tokens: 0,
                usage: Usage::default(),
                last_assistant_text: None,
            }
        }

        fn session_clone(&self) -> Result<meerkat_core::Session, meerkat_core::error::AgentError> {
            Ok(meerkat_core::Session::new())
        }

        fn session_transcript_authority(
            &self,
        ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::error::AgentError> {
            let session = self.session_clone()?;
            SessionTranscriptAuthoritySnapshot::from_session(&session)
        }

        fn observed_session_tail(&self) -> ObservedSessionTailKind {
            ObservedSessionTailKind::Empty
        }

        fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
            self.identity.clone()
        }

        fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
            self.transient_turn_context_state.clone()
        }
    }

    fn create_request(
        prompt: ContentInput,
        initial_turn: InitialTurnPolicy,
    ) -> CreateSessionRequest {
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "providerless-video-alias".to_string(),
            prompt,
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions::default()),
            labels: None,
        }
    }

    fn start_turn_request(prompt: ContentInput) -> StartTurnRequest {
        StartTurnRequest {
            injected_context: Vec::new(),
            prompt,
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
        }
    }

    #[test]
    fn provider_gemini_capability_false_rejects_inline_video() {
        let result = validate_prompt_video_input_against_capability(
            &inline_video_prompt(),
            &identity(Provider::Gemini, "gemini-3.5-flash"),
            false,
        );

        let message = match result {
            Err(SessionError::Agent(AgentError::ConfigError(message))) => Some(message),
            _ => None,
        };

        assert!(
            message
                .as_deref()
                .is_some_and(|message| message.contains("not supported by model"))
        );
    }

    #[test]
    fn provider_not_gemini_capability_true_accepts_inline_video() {
        let result = validate_prompt_video_input_against_capability(
            &inline_video_prompt(),
            &identity(Provider::OpenAI, "openai-video-capable-test-model"),
            true,
        );

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn create_session_rejects_builder_session_identity_mismatch_before_spawn() {
        let durable_identity = identity(Provider::Other, "identity-mismatch-test");
        let service = EphemeralSessionService::new(
            BuilderIdentityProbe {
                identity: Some(durable_identity),
                committed_identity_before_turn_failure: None,
                validated_identities: Arc::new(Mutex::new(Vec::new())),
                run_result_session_id: None,
            },
            1,
        );
        let expected_session = meerkat_core::Session::new();
        let expected_session_id = expected_session.id().clone();
        let mut request = create_request(
            ContentInput::Text("defer".to_string()),
            InitialTurnPolicy::Defer,
        );
        request
            .build
            .get_or_insert_with(Default::default)
            .resume_session = Some(expected_session);

        let error = service
            .create_session(request)
            .await
            .expect_err("builder must not replace the requested session identity");
        assert!(
            error
                .to_string()
                .contains("does not match requested session"),
            "unexpected identity validation error: {error}"
        );
        assert!(
            !service
                .has_live_session(&expected_session_id)
                .await
                .expect("live-session lookup"),
            "identity mismatch must fail before actor registration"
        );
    }

    #[tokio::test]
    async fn session_turn_rejects_agent_result_identity_mismatch_before_reply() {
        let durable_identity = identity(Provider::Other, "turn-identity-mismatch-test");
        let returned_session_id = SessionId::new();
        let service = EphemeralSessionService::new(
            BuilderIdentityProbe {
                identity: Some(durable_identity),
                committed_identity_before_turn_failure: None,
                validated_identities: Arc::new(Mutex::new(Vec::new())),
                run_result_session_id: Some(returned_session_id.clone()),
            },
            1,
        );

        let error = service
            .create_session(create_request(
                ContentInput::Text("run".to_string()),
                InitialTurnPolicy::RunImmediately,
            ))
            .await
            .expect_err("turn result must not replace the actor session identity");
        assert!(
            error.to_string().contains("agent turn returned session"),
            "unexpected turn identity validation error: {error}"
        );
        assert!(
            error.to_string().contains(&returned_session_id.to_string()),
            "identity error must identify the rejected result ID"
        );
    }

    #[tokio::test]
    async fn create_session_validates_initial_video_against_builder_identity() {
        let durable_identity = identity(Provider::Gemini, "providerless-video-alias");
        let validated_identities = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            BuilderIdentityProbe {
                identity: Some(durable_identity.clone()),
                committed_identity_before_turn_failure: None,
                validated_identities: Arc::clone(&validated_identities),
                run_result_session_id: None,
            },
            1,
        );

        let result = service
            .create_session(create_request(
                inline_video_prompt(),
                InitialTurnPolicy::Defer,
            ))
            .await
            .expect("builder-owned Gemini identity should allow inline video");

        let live_identity = service
            .live_session_llm_identity(&result.session_id)
            .await
            .expect("live identity");
        assert_eq!(live_identity, durable_identity);
        assert_eq!(
            *validated_identities
                .lock()
                .expect("validated identities lock poisoned"),
            vec![durable_identity]
        );
    }

    #[tokio::test]
    async fn create_session_rejects_without_builder_identity() {
        let validated_identities = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            BuilderIdentityProbe {
                identity: None,
                committed_identity_before_turn_failure: None,
                validated_identities: Arc::clone(&validated_identities),
                run_result_session_id: None,
            },
            1,
        );

        let result = service
            .create_session(create_request(
                ContentInput::Text("defer".to_string()),
                InitialTurnPolicy::Defer,
            ))
            .await;

        let message = match result {
            Err(SessionError::Agent(AgentError::ConfigError(message))) => Some(message),
            _ => None,
        };
        assert!(
            message
                .as_deref()
                .is_some_and(|message| message.contains("durable LLM identity"))
        );
        assert!(
            validated_identities
                .lock()
                .expect("validated identities lock poisoned")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn start_turn_validates_video_against_builder_seeded_live_identity() {
        let durable_identity = identity(Provider::Gemini, "providerless-video-alias");
        let validated_identities = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            BuilderIdentityProbe {
                identity: Some(durable_identity.clone()),
                committed_identity_before_turn_failure: None,
                validated_identities: Arc::clone(&validated_identities),
                run_result_session_id: None,
            },
            1,
        );

        let result = service
            .create_session(create_request(
                ContentInput::Text("defer".to_string()),
                InitialTurnPolicy::Defer,
            ))
            .await
            .expect("create session");
        validated_identities
            .lock()
            .expect("validated identities lock poisoned")
            .clear();

        service
            .start_turn(
                &result.session_id,
                start_turn_request(inline_video_prompt()),
            )
            .await
            .expect("builder-seeded live identity should allow inline video turn");

        assert_eq!(
            *validated_identities
                .lock()
                .expect("validated identities lock poisoned"),
            vec![durable_identity]
        );
    }

    #[tokio::test]
    async fn failed_turn_republishes_settled_sticky_fallback_identity() {
        let primary_identity = identity(Provider::Anthropic, "primary-model");
        let backup_identity = identity(Provider::OpenAI, "backup-model");
        let service = EphemeralSessionService::new(
            BuilderIdentityProbe {
                identity: Some(primary_identity.clone()),
                committed_identity_before_turn_failure: Some(backup_identity.clone()),
                validated_identities: Arc::new(Mutex::new(Vec::new())),
                run_result_session_id: None,
            },
            1,
        );
        let result = service
            .create_session(create_request(
                ContentInput::Text("defer".to_string()),
                InitialTurnPolicy::Defer,
            ))
            .await
            .expect("create session");
        assert_eq!(
            service
                .live_session_llm_identity(&result.session_id)
                .await
                .expect("initial live identity"),
            primary_identity
        );

        let turn_error = service
            .start_turn(
                &result.session_id,
                start_turn_request(ContentInput::Text("run".to_string())),
            )
            .await
            .expect_err("backup terminal failure must remain the turn result");
        assert!(matches!(
            turn_error,
            SessionError::Agent(AgentError::Llm { .. })
        ));
        assert_eq!(
            service
                .live_session_llm_identity(&result.session_id)
                .await
                .expect("settled fallback live identity"),
            backup_identity,
            "the live identity watch must mirror the committed fallback even when its retry fails"
        );
    }

    #[tokio::test]
    async fn hot_swap_replaces_builder_seeded_live_identity() {
        let durable_identity = identity(Provider::Gemini, "providerless-video-alias");
        let validated_identities = Arc::new(Mutex::new(Vec::new()));
        let service = EphemeralSessionService::new(
            BuilderIdentityProbe {
                identity: Some(durable_identity),
                committed_identity_before_turn_failure: None,
                validated_identities,
                run_result_session_id: None,
            },
            1,
        );
        let result = service
            .create_session(create_request(
                ContentInput::Text("defer".to_string()),
                InitialTurnPolicy::Defer,
            ))
            .await
            .expect("create session");

        let target_identity = identity(Provider::OpenAI, "gpt-5.4");
        service
            .hot_swap_session_llm_identity(
                &result.session_id,
                Arc::new(NoopAgentLlmClient {
                    model: target_identity.model.clone(),
                }),
                target_identity.clone(),
                meerkat_core::SessionLlmRequestPolicy {
                    model: target_identity.model.clone(),
                    credential_identity: None,
                    provider_params: None,
                    provider_tool_defaults: None,
                    provider_native_tools: meerkat_core::ProviderNativeToolPolicy::Inherit,
                    operator_instruction_lowering:
                        meerkat_core::InstructionLowering::LeadingPrefixOnly,
                },
            )
            .await
            .expect("hot-swap should update the live identity watch");

        let live_identity = service
            .live_session_llm_identity(&result.session_id)
            .await
            .expect("live identity");
        assert_eq!(live_identity, target_identity);
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn public_turn_identity_and_visibility_paths_share_the_runtime_finalization_gate() {
        let service = Arc::new(EphemeralSessionService::new(
            BuilderIdentityProbe {
                identity: Some(identity(Provider::OpenAI, "gate-probe")),
                committed_identity_before_turn_failure: None,
                validated_identities: Arc::new(Mutex::new(Vec::new())),
                run_result_session_id: None,
            },
            1,
        ));
        let created = service
            .create_session(create_request(
                ContentInput::Text("deferred gate probe".to_string()),
                InitialTurnPolicy::Defer,
            ))
            .await
            .expect("create deferred gate-probe session");
        let session_id = created.session_id;
        let held_guard = service
            .acquire_runtime_turn_finalization_guard(&session_id)
            .await;

        let mut start_turn_task = {
            let service = Arc::clone(&service);
            let session_id = session_id.clone();
            tokio::spawn(async move {
                SessionService::start_turn(
                    service.as_ref(),
                    &session_id,
                    start_turn_request(ContentInput::Text("blocked turn".to_string())),
                )
                .await
            })
        };
        let mut identity_task = {
            let service = Arc::clone(&service);
            let session_id = session_id.clone();
            tokio::spawn(async move {
                let target = identity(Provider::OpenAI, "gate-probe-target");
                SessionService::hot_swap_session_llm_identity(
                    service.as_ref(),
                    &session_id,
                    Arc::new(NoopAgentLlmClient {
                        model: target.model.clone(),
                    }),
                    target.clone(),
                    meerkat_core::SessionLlmRequestPolicy {
                        model: target.model,
                        credential_identity: None,
                        provider_params: None,
                        provider_tool_defaults: None,
                        provider_native_tools: meerkat_core::ProviderNativeToolPolicy::Inherit,
                        operator_instruction_lowering:
                            meerkat_core::InstructionLowering::LeadingPrefixOnly,
                    },
                )
                .await
            })
        };
        let mut visibility_task = {
            let service = Arc::clone(&service);
            let session_id = session_id.clone();
            tokio::spawn(async move {
                SessionService::set_session_tool_visibility_state(
                    service.as_ref(),
                    &session_id,
                    None,
                )
                .await
            })
        };

        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                if service
                    .read(&session_id)
                    .await
                    .expect("read preclaimed turn projection")
                    .state
                    .is_active
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("blocked public turn should publish its admission claim");
        let overlapping_turn = SessionService::start_turn(
            service.as_ref(),
            &session_id,
            start_turn_request(ContentInput::Text("overlapping turn".to_string())),
        )
        .await
        .expect_err("a second public turn must not queue behind the finalization gate");
        assert!(matches!(
            overlapping_turn,
            SessionError::Busy { ref id } if id == &session_id
        ));

        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut start_turn_task,)
                .await
                .is_err(),
            "public start_turn bypassed the held runtime-finalization gate"
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut identity_task,)
                .await
                .is_err(),
            "public hot_swap_session_llm_identity bypassed the held runtime-finalization gate"
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut visibility_task,)
                .await
                .is_err(),
            "public set_session_tool_visibility_state bypassed the held runtime-finalization gate"
        );
        {
            let gates = service.turn_finalization_gates.lock().await;
            assert_eq!(gates.len(), 1, "overlapping paths must share one gate");
            assert!(gates.contains_key(&session_id));
        }

        drop(held_guard);

        let start_turn_result =
            tokio::time::timeout(std::time::Duration::from_secs(1), start_turn_task)
                .await
                .expect("start_turn should proceed after releasing the gate")
                .expect("start_turn task should not panic");
        let identity_result =
            tokio::time::timeout(std::time::Duration::from_secs(1), identity_task)
                .await
                .expect("identity mutation should proceed after releasing the gate")
                .expect("identity mutation task should not panic");
        let visibility_result =
            tokio::time::timeout(std::time::Duration::from_secs(1), visibility_task)
                .await
                .expect("visibility mutation should proceed after releasing the gate")
                .expect("visibility mutation task should not panic");

        start_turn_result.expect("turn should proceed under the released boundary");
        identity_result.expect("identity mutation should proceed under the released boundary");
        assert!(matches!(
            visibility_result,
            Err(SessionError::Agent(AgentError::ConfigError(ref message)))
                if message == "tool visibility updates are not supported by this session agent"
        ));

        let replacement_id = SessionId::new();
        let replacement_guard = service
            .acquire_runtime_turn_finalization_guard(&replacement_id)
            .await;
        {
            let gates = service.turn_finalization_gates.lock().await;
            assert_eq!(gates.len(), 1, "dead weak gate entries must be reaped");
            assert!(!gates.contains_key(&session_id));
            assert!(gates.contains_key(&replacement_id));
        }
        drop(replacement_guard);
    }
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
fn session_task_exited() -> SessionError {
    SessionError::Agent(AgentError::InternalError(
        "Session task has exited".to_string(),
    ))
}

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
fn session_task_dropped_reply() -> SessionError {
    SessionError::Agent(AgentError::InternalError(
        "Session task dropped the reply channel".to_string(),
    ))
}

#[cfg(test)]
mod tool_application_custody_tests;

#[cfg(test)]
mod staged_prompt_lowering_tests;

#[cfg(test)]
mod settled_fallback_event_tests;

#[cfg(test)]
mod build_event_publication_tests;

#[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
mod operator_instruction_tests;

#[cfg(test)]
mod turn_reasoning_effort_tests;

#[cfg(test)]
mod turn_claim_refusal_tests;
