//! Facade member-host live adapters (phase 6b, DEC-P6B-L10/L11).
//!
//! [`ServiceMemberLiveHost`] is the owned `meerkat_runtime::member_live::
//! MemberLiveHost` implementation the mob host daemon (and any live-capable
//! runtime composition) installs on `MeerkatMachine::set_member_live_host`.
//! It builds the borrowing [`LiveOrchestrator`] per trait call — the SAME
//! extracted pipeline `rkat-rpc`'s `live/*` handlers run — so a
//! bridge-delivered open executes the identical S1-S12 sequence, including
//! the fail-closed open-failure cleanup and the mob-owned peer-ingress
//! skip. Bootstrap URLs mint against the composition's advertised base URL,
//! so cross-host correctness is by-construction (DL6, seam S5).
//!
//! [`ServiceLiveToolDispatcher`] closes the §16.2 tool-parity gap: live
//! tool calls raised mid-turn on a member-host channel dispatch into the
//! owning session's dispatcher through the canonical
//! `dispatch_external_tool_call_with_timeout_policy` service seam — the
//! same seam `rkat-rpc`'s `RuntimeLiveToolDispatcher` shims.

use std::sync::Arc;

use async_trait::async_trait;
use meerkat_contracts::wire::supervisor_bridge::{BridgeLiveControlOutcome, BridgeLiveControlVerb};
use meerkat_contracts::{LiveCloseStatus, LiveOpenResult, LiveOpenTransport, RealtimeTurningMode};
#[cfg(feature = "openai-live")]
use meerkat_contracts::{WireLiveExecutionIdentityOverrideV1, WireLiveExecutionIdentityVersion};
use meerkat_core::connection::RealmId;
#[cfg(feature = "openai-live")]
use meerkat_core::live_adapter::LiveInputChunk;
use meerkat_core::types::SessionId;
use meerkat_live::{LiveAdapterHost, LiveChannelId, LiveWsState};
#[cfg(feature = "live-webrtc")]
use meerkat_live::{
    LiveWebrtcAdmittedOffer, LiveWebrtcAnswerTransport, LiveWebrtcBindingRequest, LiveWebrtcError,
    ProviderWebrtcPendingBoundReadySeal,
};
use meerkat_llm_core::realtime_session::RealtimeSessionFactory;
use meerkat_runtime::MeerkatMachine;
#[cfg(feature = "openai-live")]
use meerkat_runtime::member_live::MemberLiveExecutionOpen;
use meerkat_runtime::member_live::{
    MEMBER_LIVE_OPEN_CEILING, MemberLiveError, MemberLiveHost, MemberLiveStatus,
};

#[cfg(feature = "openai-live")]
use crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError;
use crate::service_factory::FactoryAgentBuilder;
use crate::session_runtime::admission::StagedCapacityAdmissions;
use crate::session_runtime::errors::{LiveChannelVerbError, LiveIngressError, LiveOpenError};
#[cfg(feature = "openai-live")]
use crate::session_runtime::live_orchestration::ExperimentalLiveChannelOpenError;
#[cfg(feature = "openai-live")]
use crate::session_runtime::live_orchestration::ExperimentalLivePendingChannel;
use crate::session_runtime::live_orchestration::{
    LiveOrchestrator, LiveSeedWindow, LiveSessionAddressing, LiveSessionIngressReconciler,
    LiveTransportContext, RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError,
};
use crate::session_runtime::runtime_state::ArchiveRuntimeCleanup;
use crate::{PersistentSessionService, SessionAgentBuilder, StagedSessionRegistry};

/// Provider-neutral client bootstrap for a fresh channel required after an
/// ambiguous experimental-live delivery. The variant is the only exposed
/// reason; result content, digests, provider identifiers, and internal
/// authority remain sealed server-side.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExperimentalLiveReplacementRequired {
    CanonicalContext {
        open: LiveOpenResult,
        canonical_seed_cursor: u64,
        pending_receipt: String,
    },
    DelegationResult {
        open: LiveOpenResult,
        canonical_seed_cursor: u64,
        pending_receipt: String,
    },
}

/// Public-safe projection of one machine-minted playback owner readiness.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[derive(Clone)]
pub struct ExperimentalLivePlaybackOwnerReadiness {
    channel_id: LiveChannelId,
    readiness_receipt: String,
}

/// Machine-projected strict phase. Active is the only variant carrying the
/// opaque receipt accepted by provider-affecting facade operations.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExperimentalLiveChannelPhaseStatus {
    Pending,
    Active { activation_receipt: String },
    Revoked,
    Closed,
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
pub use meerkat_runtime::live_execution::{
    LiveContextPreparationFailure, LiveContextPreparationStage, LiveContextPreparationStatus,
};

/// Complete stateless custody projection sourced from one machine receipt.
/// Durable target identity remains resolved from `session_id` by the owning
/// Mob host; no caller-supplied identity or mode is trusted here.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[derive(Clone, PartialEq, Eq)]
pub struct ExperimentalLiveChannelCustodyStatus {
    session_id: SessionId,
    channel_id: LiveChannelId,
    execution_mode: meerkat_core::LiveExecutionMode,
    phase: ExperimentalLiveChannelPhaseStatus,
    context_preparation: LiveContextPreparationStatus,
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
impl std::fmt::Debug for ExperimentalLiveChannelCustodyStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExperimentalLiveChannelCustodyStatus")
            .field("session_id", &"[REDACTED]")
            .field("channel_id", &"[REDACTED]")
            .field("execution_mode", &self.execution_mode)
            .field("phase", &self.phase)
            .field("context_preparation", &self.context_preparation)
            .finish()
    }
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
impl ExperimentalLiveChannelCustodyStatus {
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        &self.channel_id
    }

    #[must_use]
    pub const fn execution_mode(&self) -> meerkat_core::LiveExecutionMode {
        self.execution_mode
    }

    #[must_use]
    pub const fn phase(&self) -> &ExperimentalLiveChannelPhaseStatus {
        &self.phase
    }

    #[must_use]
    pub const fn context_preparation(&self) -> &LiveContextPreparationStatus {
        &self.context_preparation
    }
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
impl ExperimentalLiveChannelPhaseStatus {
    #[must_use]
    pub fn activation_receipt(&self) -> Option<&str> {
        match self {
            Self::Active { activation_receipt } => Some(activation_receipt),
            Self::Pending | Self::Revoked | Self::Closed => None,
        }
    }
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
impl std::fmt::Debug for ExperimentalLivePlaybackOwnerReadiness {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExperimentalLivePlaybackOwnerReadiness")
            .field("channel_id", &"[REDACTED]")
            .field("readiness_receipt", &"[REDACTED]")
            .finish()
    }
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
impl ExperimentalLivePlaybackOwnerReadiness {
    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        &self.channel_id
    }

    #[must_use]
    pub fn readiness_receipt(&self) -> &str {
        &self.readiness_receipt
    }
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
impl ExperimentalLiveReplacementRequired {
    /// Existing machine-issued custody for registering the replacement's
    /// playback owner before answering its WebRTC offer.
    pub fn pending_receipt(&self) -> &str {
        match self {
            Self::CanonicalContext {
                pending_receipt, ..
            }
            | Self::DelegationResult {
                pending_receipt, ..
            } => pending_receipt,
        }
    }

    #[must_use]
    pub fn open(&self) -> &LiveOpenResult {
        match self {
            Self::CanonicalContext { open, .. } | Self::DelegationResult { open, .. } => open,
        }
    }

    #[must_use]
    pub const fn canonical_seed_cursor(&self) -> u64 {
        match self {
            Self::CanonicalContext {
                canonical_seed_cursor,
                ..
            }
            | Self::DelegationResult {
                canonical_seed_cursor,
                ..
            } => *canonical_seed_cursor,
        }
    }
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[derive(Debug, thiserror::Error)]
pub enum ExperimentalLiveContextRecoveryError {
    #[error("failed to close ambiguous live channel: {0}")]
    Close(#[from] ExperimentalLiveChannelCloseError),
    #[error("failed to prepare replacement live channel: {0}")]
    Authority(#[from] crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError),
    #[error("failed to project canonical replacement seed: {0}")]
    Projection(#[from] RealtimeSessionOpenProjectionError),
    #[error(transparent)]
    Summary(#[from] crate::session_runtime::live_summary::LiveContextSummaryError),
    #[error("failed to stage replacement context preparation: {0}")]
    Preparation(#[from] ExperimentalLiveChannelOpenError),
    #[error("failed to open exact replacement live channel: {0}")]
    Open(#[from] LiveOpenError),
    #[error("replacement canonical seed cursor did not match generated recovery authority")]
    SeedCursorMismatch,
    #[error("replacement channel closed before publication")]
    ClosedBeforePublication,
    #[error("replacement custody validation failed: {0}")]
    Custody(#[from] meerkat_runtime::RuntimeDriverError),
    #[error("replacement provider binding failed: {binding}; cleanup failed: {cleanup}")]
    BindingCleanup {
        binding: crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError,
        cleanup: String,
    },
}

/// A replacement open's failure as a recovery error. A refused execution
/// profile selection is a channel binding failure; a failed abandonment of
/// the open admission it rode on is reported as a binding cleanup failure,
/// like a failed close of a replacement that was already published.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
fn replacement_open_error(error: LiveOpenError) -> ExperimentalLiveContextRecoveryError {
    use crate::session_runtime::errors::LiveExecutionProfileAdmissionError;
    let binding = ExperimentalLiveOpenAuthorityError::ChannelBindingFailed;
    match error {
        LiveOpenError::ExecutionProfileAdmission(LiveExecutionProfileAdmissionError::Refused(
            _,
        )) => ExperimentalLiveContextRecoveryError::Authority(binding),
        LiveOpenError::ExecutionProfileAdmission(
            LiveExecutionProfileAdmissionError::AbandonmentFailed { abandonment, .. },
        ) => ExperimentalLiveContextRecoveryError::BindingCleanup {
            binding,
            cleanup: abandonment.to_string(),
        },
        error => error.into(),
    }
}

#[cfg(feature = "live-webrtc")]
#[derive(Clone, Copy)]
enum LiveWebrtcAnswerDeliveryDisposition {
    Accept,
    Reject,
}

#[cfg(feature = "live-webrtc")]
enum LiveWebrtcPostDeliverySettlement {
    Plain,
    PendingBoundReady {
        pending: ProviderWebrtcPendingBoundReadySeal,
        binder: Arc<dyn LiveWebrtcBoundReadyBinder>,
    },
}

/// Surface-neutral delivery custody for one machine-accepted WebRTC answer.
/// A surface must confirm that its response was published; drop or explicit
/// rejection closes the exact sequence-keyed provider binding.
#[cfg(feature = "live-webrtc")]
pub struct LiveWebrtcAnswerDeliveryCustody {
    decision_tx: tokio::sync::oneshot::Sender<LiveWebrtcAnswerDeliveryDisposition>,
    cleanup_task: tokio::task::JoinHandle<Result<(), String>>,
}

#[cfg(feature = "live-webrtc")]
impl LiveWebrtcAnswerDeliveryCustody {
    pub async fn delivered(self) -> Result<(), LiveWebrtcAnswerCoordinatorError> {
        let Self {
            decision_tx,
            cleanup_task,
        } = self;
        decision_tx
            .send(LiveWebrtcAnswerDeliveryDisposition::Accept)
            .map_err(|_| LiveWebrtcAnswerCoordinatorError::CoordinatorStopped)?;
        Self::await_cleanup(cleanup_task).await
    }

    pub async fn rejected(self) -> Result<(), LiveWebrtcAnswerCoordinatorError> {
        let Self {
            decision_tx,
            cleanup_task,
        } = self;
        decision_tx
            .send(LiveWebrtcAnswerDeliveryDisposition::Reject)
            .map_err(|_| LiveWebrtcAnswerCoordinatorError::CoordinatorStopped)?;
        Self::await_cleanup(cleanup_task).await
    }

    async fn await_cleanup(
        cleanup_task: tokio::task::JoinHandle<Result<(), String>>,
    ) -> Result<(), LiveWebrtcAnswerCoordinatorError> {
        cleanup_task
            .await
            .map_err(|_| LiveWebrtcAnswerCoordinatorError::CoordinatorStopped)?
            .map_err(LiveWebrtcAnswerCoordinatorError::Settlement)
    }
}

#[cfg(feature = "live-webrtc")]
async fn rejected_answer_error_after_cleanup(
    cleanup_task: tokio::task::JoinHandle<Result<(), String>>,
    primary: LiveWebrtcAnswerCoordinatorError,
) -> LiveWebrtcAnswerCoordinatorError {
    match cleanup_task.await {
        Ok(Ok(())) => primary,
        Ok(Err(cleanup)) => LiveWebrtcAnswerCoordinatorError::Settlement(format!(
            "{primary}; rejected-answer cleanup also failed: {cleanup}"
        )),
        Err(join) => LiveWebrtcAnswerCoordinatorError::Settlement(format!(
            "{primary}; rejected-answer cleanup task failed: {join}"
        )),
    }
}

/// Accepted answer plus publication custody. Answer SDP is transport material,
/// while generated authority remains inside the coordinator.
#[cfg(feature = "live-webrtc")]
pub struct CoordinatedLiveWebrtcAnswer {
    pub answer_sdp: String,
    pub session_id: SessionId,
    pub delivery_custody: LiveWebrtcAnswerDeliveryCustody,
}

#[cfg(feature = "live-webrtc")]
#[derive(Debug, thiserror::Error)]
pub enum LiveWebrtcAnswerCoordinatorError {
    #[error("the WebRTC answer channel is not bound")]
    UnboundChannel,
    #[error("WebRTC answer lifecycle authority failed: {0}")]
    LifecycleAuthority(String),
    #[error("WebRTC answer clock failed: {0}")]
    Clock(String),
    #[error("WebRTC answer admission authority failed: {0}")]
    AdmissionAuthority(String),
    #[error("WebRTC answer admission was rejected")]
    AdmissionRejected {
        session_id: SessionId,
        authority: meerkat_runtime::meerkat_machine::LiveWebrtcAnswerAdmissionAuthority,
    },
    #[error("admitted WebRTC answer omitted its generated transport seal")]
    MissingTransportSeal { session_id: SessionId },
    #[error("WebRTC runtime binding authority failed: {0}")]
    RuntimeBindingAuthority(String),
    #[error("WebRTC pending-phase authority failed: {0}")]
    PendingPhaseAuthority(String),
    #[error("WebRTC provider answer failed")]
    TransportRejected {
        session_id: SessionId,
        source: LiveWebrtcError,
        authority: meerkat_runtime::meerkat_machine::LiveChannelRequestRejectionAuthority,
    },
    #[error("WebRTC answer rejection authority failed: {0}")]
    RejectionAuthority(String),
    #[error("WebRTC answer result authority failed: {0}")]
    ResultAuthority(String),
    #[error("WebRTC answer result authority returned a non-answered state")]
    ResultRejected,
    #[error("WebRTC answer coordinator stopped before publishing a result")]
    CoordinatorStopped,
    #[error("WebRTC answer produced bound-ready evidence without a configured binder")]
    MissingBoundReadyBinder,
    #[error("WebRTC bound-ready activation failed: {0}")]
    BoundChannelActivation(String),
    #[error("WebRTC answer settlement failed: {0}")]
    Settlement(String),
}

#[cfg(feature = "live-webrtc")]
#[async_trait]
pub trait LiveWebrtcBoundReadyBinder: Send + Sync {
    async fn bind_answer_ready(
        &self,
        runtime: Arc<MeerkatMachine>,
        binding: &LiveWebrtcBindingRequest,
        receipt: meerkat_live::ProviderWebrtcBoundReadyReceipt,
        answer_observation_sequence: u64,
    ) -> Result<Box<dyn LiveWebrtcBoundReadyCustody>, LiveWebrtcBoundReadyBindFailure>;
}

#[cfg(feature = "live-webrtc")]
pub struct LiveWebrtcBoundReadyBindFailure {
    detail: String,
    rollback: Option<Box<dyn LiveWebrtcBoundReadyCustody>>,
}

#[cfg(feature = "live-webrtc")]
impl LiveWebrtcBoundReadyBindFailure {
    pub(crate) fn before_binding(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            rollback: None,
        }
    }

    pub(crate) fn after_binding(
        detail: impl Into<String>,
        rollback: Box<dyn LiveWebrtcBoundReadyCustody>,
    ) -> Self {
        Self {
            detail: detail.into(),
            rollback: Some(rollback),
        }
    }

    fn into_parts(self) -> (String, Option<Box<dyn LiveWebrtcBoundReadyCustody>>) {
        (self.detail, self.rollback)
    }
}

#[cfg(feature = "live-webrtc")]
#[async_trait]
pub trait LiveWebrtcBoundReadyCustody: Send {
    async fn commit(self: Box<Self>) -> Result<(), String>;
    async fn rollback(self: Box<Self>) -> Result<(), String>;
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[derive(Debug, thiserror::Error)]
pub enum ExperimentalLiveChannelCloseError {
    #[error("the experimental live channel is not active for the session")]
    BindingMismatch,
    #[error("experimental live close lifecycle authority failed: {0}")]
    LifecycleAuthority(String),
    #[error("experimental live physical transport authority failed: {0}")]
    PhysicalAuthority(ExperimentalLiveOpenAuthorityError),
    #[error("experimental live terminal fault projection remains incomplete: {0}")]
    TerminalProjection(meerkat_live::LiveAdapterHostError),
    #[error(transparent)]
    Semantic(#[from] LiveChannelVerbError),
}

/// Session event publication for every committed live channel close: the
/// runtime reports each close here, and the owning session's actor publishes
/// `AgentEvent::LiveChannelClosed` on its event stream. That stream is not
/// under the closed channel's binding, so it is never stale. A session with no
/// running actor has no stream observers.
struct ServiceLiveChannelClosePublisher<B: SessionAgentBuilder + 'static> {
    service: std::sync::Weak<PersistentSessionService<B>>,
    host: std::sync::Weak<LiveAdapterHost>,
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static>
    meerkat_runtime::live_execution::LiveChannelCloseEventPublisher
    for ServiceLiveChannelClosePublisher<B>
{
    async fn publish_live_channel_closed(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        reason: meerkat_core::LiveChannelCloseReason,
        reopen_recommended: bool,
    ) {
        let Some(service) = self.service.upgrade() else {
            tracing::info!(
                %session_id,
                channel = %channel_id,
                ?reason,
                not_published = ?meerkat_session::LiveChannelClosedNotPublished::SessionNotRunning,
                "a committed live channel close has no session service to publish on"
            );
            return;
        };
        // The runtime calls this inside the committed close. The session
        // publishes through its own command loop, which a running member
        // turn holds for the turn's whole duration, so the close only
        // enqueues: the session's close outbox carries the event onto its
        // command queue in close order and the actor publishes it after the
        // turn. Close settlement never depends on that publication.
        if let Err(not_published) = service
            .enqueue_live_channel_closed(session_id, channel_id.clone(), reason, reopen_recommended)
            .await
        {
            tracing::info!(
                %session_id,
                channel = %channel_id,
                ?reason,
                ?not_published,
                "a committed live channel close has no session event stream to publish on"
            );
        }
    }

    async fn retire_live_session_close_tombstones(&self, session_id: &SessionId) {
        if let Some(host) = self.host.upgrade() {
            host.retire_session_close_tombstones(session_id).await;
        }
    }
}

/// A reported linear RMS (0.0 to 1.0) in the machine's millionths; anything
/// non-finite or non-positive is silence. Built with its only users, the
/// experimental live media-health report paths.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[must_use]
pub fn live_media_health_rms_micros(max_rms: f64) -> u64 {
    if max_rms.is_finite() && max_rms > 0.0 {
        // Bounded to 0..=1_000_000 before the cast, so it cannot truncate.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let micros = (max_rms.min(1.0) * 1_000_000.0).round() as u64;
        micros
    } else {
        0
    }
}

/// A `live/media_health` report that could not be judged or acted on.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExperimentalLiveMediaHealthError {
    /// The runtime refused the report: the channel is not active, or the
    /// report names an output the runtime did not request, or one already
    /// judged.
    #[error("live media health report refused: {0}")]
    Refused(String),
    /// The report was judged a media fault, but the channel's close failed.
    #[error(transparent)]
    Close(#[from] ExperimentalLiveChannelCloseError),
}

#[cfg(feature = "live-webrtc")]
fn live_webrtc_answer_rejection_reason(
    error: &LiveWebrtcError,
) -> meerkat_runtime::meerkat_machine::dsl::LiveChannelRequestRejectionReason {
    use meerkat_runtime::meerkat_machine::dsl::LiveChannelRequestRejectionReason;
    match error {
        LiveWebrtcError::ChannelNotFound(_) => LiveChannelRequestRejectionReason::ChannelNotFound,
        LiveWebrtcError::Json(_) => LiveChannelRequestRejectionReason::InvalidPayload,
        _ => LiveChannelRequestRejectionReason::WebrtcAnswerError,
    }
}

#[cfg(feature = "live-webrtc")]
async fn record_live_webrtc_answer_rejection(
    runtime: &MeerkatMachine,
    session_id: &SessionId,
    channel_id: &LiveChannelId,
    error: LiveWebrtcError,
) -> LiveWebrtcAnswerCoordinatorError {
    let rejection = live_webrtc_answer_rejection_reason(&error);
    match runtime
        .resolve_live_channel_request_rejection_reason_result(
            session_id,
            channel_id,
            meerkat_runtime::meerkat_machine::dsl::LiveChannelRequestPublicKind::WebrtcAnswer,
            rejection,
        )
        .await
    {
        Ok(authority) => LiveWebrtcAnswerCoordinatorError::TransportRejected {
            session_id: session_id.clone(),
            source: error,
            authority,
        },
        Err(authority_error) => {
            LiveWebrtcAnswerCoordinatorError::RejectionAuthority(authority_error.to_string())
        }
    }
}

/// One shared answer coordinator for RPC and member/Meta surfaces.
/// Generated admission is resolved before the provider transport can see the
/// offer, and exact cleanup remains owned until response publication settles.
#[cfg(feature = "live-webrtc")]
pub async fn coordinate_live_webrtc_answer(
    runtime: Arc<MeerkatMachine>,
    answer_transport: Arc<dyn LiveWebrtcAnswerTransport>,
    bound_ready_binder: Option<Arc<dyn LiveWebrtcBoundReadyBinder>>,
    channel_id: LiveChannelId,
    token: String,
    offer_sdp: String,
) -> Result<CoordinatedLiveWebrtcAnswer, LiveWebrtcAnswerCoordinatorError> {
    let session_id = match runtime.live_session_for_webrtc_token(&token).await {
        Some(session_id) => session_id,
        None => runtime
            .live_session_for_active_channel(&channel_id)
            .await
            .ok_or(LiveWebrtcAnswerCoordinatorError::UnboundChannel)?,
    };
    let live_lifecycle_lease = runtime
        .acquire_live_open_lifecycle_lease(&session_id)
        .await
        .map_err(|error| LiveWebrtcAnswerCoordinatorError::LifecycleAuthority(error.to_string()))?;
    let observed_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| LiveWebrtcAnswerCoordinatorError::Clock(error.to_string()))?
        .as_millis()
        .try_into()
        .map_err(|_| {
            LiveWebrtcAnswerCoordinatorError::Clock(
                "system clock milliseconds overflowed u64".to_string(),
            )
        })?;
    let admission = runtime
        .resolve_live_webrtc_answer_admission(&session_id, &channel_id, &token, observed_at_ms)
        .await
        .map_err(|error| LiveWebrtcAnswerCoordinatorError::AdmissionAuthority(error.to_string()))?;
    if !admission.admitted {
        return Err(LiveWebrtcAnswerCoordinatorError::AdmissionRejected {
            session_id,
            authority: admission,
        });
    }
    let runtime_binding = runtime
        .live_webrtc_runtime_binding(&session_id)
        .await
        .map_err(|error| {
            LiveWebrtcAnswerCoordinatorError::RuntimeBindingAuthority(error.to_string())
        })?;
    let transport_seal = admission.transport_seal.ok_or_else(|| {
        LiveWebrtcAnswerCoordinatorError::MissingTransportSeal {
            session_id: session_id.clone(),
        }
    })?;
    let admitted_offer = LiveWebrtcAdmittedOffer::from_machine_admission(
        channel_id.clone(),
        session_id.clone(),
        runtime_binding,
        offer_sdp,
        transport_seal,
    );
    let binding = admitted_offer.binding_request();
    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
    let (decision_tx, decision_rx) = tokio::sync::oneshot::channel();
    let (settlement_tx, settlement_rx) =
        tokio::sync::oneshot::channel::<LiveWebrtcPostDeliverySettlement>();
    let (liveness_tx, mut liveness_rx) = tokio::sync::oneshot::channel::<()>();
    let task_runtime = Arc::clone(&runtime);
    let task_transport = Arc::clone(&answer_transport);
    let task_session = session_id.clone();
    let task_channel = channel_id.clone();
    let task_binding: LiveWebrtcBindingRequest = binding.clone();
    let cleanup_task = tokio::spawn(async move {
        let construction_transport = Arc::clone(&task_transport);
        let mut answer_task = tokio::spawn(async move {
            construction_transport
                .answer_admitted_offer(admitted_offer)
                .await
        });
        let (caller_gone, answer_joined) = tokio::select! {
            _ = &mut liveness_rx => {
                answer_task.abort();
                (true, answer_task.await)
            }
            joined = &mut answer_task => (false, joined),
        };
        let cleanup = match answer_joined {
            Ok(Ok(answer)) if caller_gone => task_transport
                .reject_answer(&task_binding, answer.answer_observation_sequence)
                .await
                .map_err(|error| error.to_string()),
            Ok(Ok(answer)) => {
                let sequence = answer.answer_observation_sequence;
                if answer_tx.send(Ok(answer)).is_err() {
                    task_transport
                        .reject_answer(&task_binding, sequence)
                        .await
                        .map_err(|error| error.to_string())
                } else {
                    let settlement = settlement_rx.await.ok();
                    match decision_rx.await {
                        Ok(LiveWebrtcAnswerDeliveryDisposition::Accept) => {
                            let Some(settlement) = settlement else {
                                return task_transport
                                    .reject_answer(&task_binding, sequence)
                                    .await
                                    .map_err(|error| error.to_string())
                                    .and_then(|()| {
                                        Err("answer delivery accepted without settlement custody"
                                            .to_string())
                                    });
                            };
                            match settlement {
                                LiveWebrtcPostDeliverySettlement::Plain => {
                                    task_transport.accept_answer(&task_binding, sequence).await;
                                    Ok(())
                                }
                                LiveWebrtcPostDeliverySettlement::PendingBoundReady {
                                    pending,
                                    binder,
                                } => {
                                    let receipt = match pending
                                        .__resolve_after_answer_delivery()
                                        .await
                                    {
                                        Ok(receipt) => receipt,
                                        Err(error) => {
                                            let physical = task_transport
                                                .reject_answer(&task_binding, sequence)
                                                .await
                                                .map_err(|close| close.to_string());
                                            return match physical {
                                                Ok(()) => Err(format!(
                                                    "provider bound-ready seed failed after answer delivery: {error}"
                                                )),
                                                Err(close) => Err(format!(
                                                    "provider bound-ready seed failed after answer delivery: {error}; exact answer close also failed: {close}"
                                                )),
                                            };
                                        }
                                    };
                                    let custody = match binder
                                        .bind_answer_ready(
                                            Arc::clone(&task_runtime),
                                            &task_binding,
                                            receipt,
                                            sequence,
                                        )
                                        .await
                                    {
                                        Ok(custody) => custody,
                                        Err(error) => {
                                            let (detail, rollback) = error.into_parts();
                                            let semantic = match rollback {
                                                Some(custody) => custody.rollback().await,
                                                None => Ok(()),
                                            };
                                            let physical = task_transport
                                                .reject_answer(&task_binding, sequence)
                                                .await
                                                .map_err(|close| close.to_string());
                                            return match (physical, semantic) {
                                                (Ok(()), Ok(())) => Err(format!(
                                                    "bound-ready activation failed after answer delivery: {detail}"
                                                )),
                                                (Err(close), Ok(())) => Err(format!(
                                                    "bound-ready activation failed after answer delivery: {detail}; exact answer close also failed: {close}"
                                                )),
                                                (Ok(()), Err(rollback)) => Err(format!(
                                                    "bound-ready activation failed after answer delivery: {detail}; semantic rollback also failed: {rollback}"
                                                )),
                                                (Err(close), Err(rollback)) => Err(format!(
                                                    "bound-ready activation failed after answer delivery: {detail}; exact answer close failed: {close}; semantic rollback also failed: {rollback}"
                                                )),
                                            };
                                        }
                                    };
                                    if let Err(error) = custody.commit().await {
                                        let physical = task_transport
                                            .reject_answer(&task_binding, sequence)
                                            .await
                                            .map_err(|close| close.to_string());
                                        return match physical {
                                            Ok(()) => Err(format!(
                                                "bound-ready activation commit failed after answer delivery: {error}"
                                            )),
                                            Err(close) => Err(format!(
                                                "bound-ready activation commit failed after answer delivery: {error}; exact answer close also failed: {close}"
                                            )),
                                        };
                                    }
                                    task_transport.accept_answer(&task_binding, sequence).await;
                                    Ok(())
                                }
                            }
                        }
                        Ok(LiveWebrtcAnswerDeliveryDisposition::Reject) | Err(_) => task_transport
                            .reject_answer(&task_binding, sequence)
                            .await
                            .map_err(|error| error.to_string()),
                    }
                }
            }
            Ok(Err(error)) => {
                let rejection = record_live_webrtc_answer_rejection(
                    &task_runtime,
                    &task_session,
                    &task_channel,
                    error,
                )
                .await;
                let _ = answer_tx.send(Err(rejection));
                Ok(())
            }
            Err(join_error) => {
                if !caller_gone {
                    let rejection = record_live_webrtc_answer_rejection(
                        &task_runtime,
                        &task_session,
                        &task_channel,
                        LiveWebrtcError::PeerCreation {
                            detail: format!("WebRTC answer construction task failed: {join_error}"),
                        },
                    )
                    .await;
                    let _ = answer_tx.send(Err(rejection));
                }
                task_transport
                    .wait_for_construction_cleanup(&task_binding)
                    .await
                    .map_err(|error| error.to_string())
            }
        };
        drop(live_lifecycle_lease);
        cleanup
    });
    let _caller_liveness = liveness_tx;
    let mut answer = match answer_rx.await {
        Ok(result) => result?,
        Err(_) => {
            let _ = cleanup_task.await;
            return Err(LiveWebrtcAnswerCoordinatorError::CoordinatorStopped);
        }
    };
    let sequence = answer.answer_observation_sequence;
    let settlement = if let Some(pending) = answer.pending_bound_ready.take() {
        let Some(binder) = bound_ready_binder else {
            let _ = decision_tx.send(LiveWebrtcAnswerDeliveryDisposition::Reject);
            return Err(rejected_answer_error_after_cleanup(
                cleanup_task,
                LiveWebrtcAnswerCoordinatorError::MissingBoundReadyBinder,
            )
            .await);
        };
        LiveWebrtcPostDeliverySettlement::PendingBoundReady { pending, binder }
    } else {
        let result_authority = runtime
            .resolve_live_webrtc_answer_result(&session_id, &channel_id, sequence)
            .await
            .map_err(|error| LiveWebrtcAnswerCoordinatorError::ResultAuthority(error.to_string()));
        match result_authority {
            Ok(authority)
                if authority.answered
                    && matches!(
                        authority.status,
                        meerkat_runtime::meerkat_machine::dsl::LiveWebrtcAnswerPublicStatus::Answered
                    ) =>
            {
                LiveWebrtcPostDeliverySettlement::Plain
            }
            Ok(_) => {
                let _ = decision_tx.send(LiveWebrtcAnswerDeliveryDisposition::Reject);
                return Err(
                    rejected_answer_error_after_cleanup(
                        cleanup_task,
                        LiveWebrtcAnswerCoordinatorError::ResultRejected,
                    )
                    .await,
                );
            }
            Err(error) => {
                let _ = decision_tx.send(LiveWebrtcAnswerDeliveryDisposition::Reject);
                return Err(rejected_answer_error_after_cleanup(cleanup_task, error).await);
            }
        }
    };
    if settlement_tx.send(settlement).is_err() {
        let _ = decision_tx.send(LiveWebrtcAnswerDeliveryDisposition::Reject);
        let _ = cleanup_task.await;
        return Err(LiveWebrtcAnswerCoordinatorError::CoordinatorStopped);
    }
    Ok(CoordinatedLiveWebrtcAnswer {
        answer_sdp: answer.answer_sdp,
        session_id,
        delivery_custody: LiveWebrtcAnswerDeliveryCustody {
            decision_tx,
            cleanup_task,
        },
    })
}

/// Fail-closed member-host ingress hook (DEC-P6B-L5): bridge live commands
/// are member-addressed and a member session's peer ingress is mob-owned —
/// the exact §16.5 invariant — so the session-owned branch is unreachable
/// by construction on this surface. Reaching it is a composition fault,
/// never a silent skip.
pub struct MobOwnedOnlyIngress;

#[async_trait]
impl LiveSessionIngressReconciler for MobOwnedOnlyIngress {
    async fn ensure_session_owned_live_ingress(
        &self,
        session_id: &SessionId,
    ) -> Result<(), LiveIngressError> {
        Err(LiveIngressError::Internal(format!(
            "member-host live open reached session-owned peer ingress for {session_id}; \
             member sessions are mob-owned by construction"
        )))
    }
}

static MOB_OWNED_ONLY_INGRESS: MobOwnedOnlyIngress = MobOwnedOnlyIngress;

/// Construction material for [`ServiceMemberLiveHost`] (DEC-P6B-L10).
///
/// Honest-by-construction field choices for the host role: the staged
/// registry and capacity ledger start EMPTY (the host never defers session
/// creation — members materialize through `MaterializeMember`, so the
/// pipeline's staged branches structurally never fire). Only the mob can
/// restore a cold member and its ingress. Realm facts are the daemon's own.
pub struct ServiceMemberLiveHostConfig<B: SessionAgentBuilder + 'static = FactoryAgentBuilder> {
    /// The daemon's runtime-backed session service.
    pub service: Arc<PersistentSessionService<B>>,
    /// The daemon's `MeerkatMachine`.
    pub runtime_adapter: Arc<MeerkatMachine>,
    /// The composed live adapter host.
    pub host: Arc<LiveAdapterHost>,
    /// The composed live WS transport state (token mint).
    /// Optional member-open WebSocket transport. Cleanup/status do not depend
    /// on it, so WebRTC-only session compositions still install this host as
    /// the transport-neutral lifecycle cleanup seam.
    pub ws_state: Option<Arc<LiveWsState>>,
    /// Validated `--live-ws-advertise` absolute base URL (DL6).
    pub base_url: Option<String>,
    /// Per-open realtime session factory over the host's own realm chain.
    pub session_factory: Arc<dyn RealtimeSessionFactory>,
    /// The daemon's realm id.
    pub realm_id: Option<RealmId>,
    /// The daemon's instance id.
    pub instance_id: Option<String>,
    /// The daemon's backend label.
    pub backend: Option<String>,
}

/// Owned facade wrapper implementing the machine-injected
/// [`MemberLiveHost`] over the ONE extracted live pipeline (ADJ-P6B-1 /
/// DEC-P6B-L1: the pipeline stays a borrowing struct; this wrapper builds
/// it per trait call from its `Arc`ed composition). The builder parameter
/// admits any shared [`SessionAgentBuilder`] service while defaulting to
/// [`FactoryAgentBuilder`] for existing callers.
pub struct ServiceMemberLiveHost<B: SessionAgentBuilder + 'static = FactoryAgentBuilder> {
    service: Arc<PersistentSessionService<B>>,
    staged_sessions: Arc<StagedSessionRegistry>,
    staged_capacity_admissions: StagedCapacityAdmissions,
    runtime_adapter: Arc<MeerkatMachine>,
    actor_witness_slots: Arc<
        std::sync::Mutex<std::collections::HashMap<SessionId, crate::LiveSessionActorWitnessSlot>>,
    >,
    host: Arc<LiveAdapterHost>,
    ws_state: Option<Arc<LiveWsState>>,
    base_url: Option<String>,
    #[cfg(feature = "live-webrtc")]
    webrtc_state: Option<Arc<meerkat_live::LiveWebrtcState>>,
    session_factory: Arc<dyn RealtimeSessionFactory>,
    realm_id: Option<RealmId>,
    instance_id: Option<String>,
    backend: Option<String>,
    #[cfg(feature = "openai-live")]
    context_summary_policy: Option<crate::session_runtime::live_summary::LiveContextSummaryPolicy>,
    #[cfg(feature = "openai-live")]
    execution_identity_authority:
        Option<Arc<dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider>>,
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
type MirrorAuthority = Arc<dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider>;

/// The authority stays with the exact channel until generated close. A
/// transport can stop publishing before the machine resolves an ambiguous
/// delivery. Its replacement must retain that channel's authorization and
/// instructions even if another caller is now opening the same session.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
struct MirrorChannel {
    authority: MirrorAuthority,
    control: Option<Arc<dyn crate::experimental_gpt_live::ExperimentalGptLiveControlPlane>>,
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[derive(Default)]
struct MirrorChannels {
    controls:
        tokio::sync::Mutex<std::collections::HashMap<(SessionId, LiveChannelId), MirrorChannel>>,
    control_changed: tokio::sync::Notify,
    replacements: tokio::sync::Mutex<
        std::collections::HashMap<
            SessionId,
            (MirrorAuthority, ExperimentalLiveReplacementRequired),
        >,
    >,
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
impl MirrorChannels {
    async fn pending_for(
        &self,
        session_id: &SessionId,
        authority: &MirrorAuthority,
    ) -> Option<ExperimentalLiveReplacementRequired> {
        self.replacements
            .lock()
            .await
            .get(session_id)
            .filter(|(owner, _)| Arc::ptr_eq(owner, authority))
            .map(|(_, replacement)| replacement.clone())
    }

    async fn release_control(&self, key: &(SessionId, LiveChannelId), authority: &MirrorAuthority) {
        if let Some(channel) = self.controls.lock().await.get_mut(key)
            && Arc::ptr_eq(&channel.authority, authority)
        {
            channel.control = None;
        }
    }

    async fn control(
        &self,
        key: &(SessionId, LiveChannelId),
    ) -> Option<Arc<dyn crate::experimental_gpt_live::ExperimentalGptLiveControlPlane>> {
        self.controls.lock().await.get(key)?.control.clone()
    }

    async fn recovery_owner(
        &self,
        key: &(SessionId, LiveChannelId),
    ) -> Result<MirrorAuthority, String> {
        let mut controls = self.controls.lock().await;
        let channel = controls
            .get_mut(key)
            .ok_or_else(|| "exact live recovery authority is unavailable".to_string())?;
        channel.control = None;
        Ok(Arc::clone(&channel.authority))
    }
}

/// Shared production composition for canonical context mirroring. It wraps
/// the owning host's delegation activator, retains exact provider controls by
/// generated channel identity, and publishes typed replacement-required
/// bootstraps after ambiguous delivery.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
pub struct ExperimentalGptLiveContextMirrorHost<
    B: SessionAgentBuilder + 'static = FactoryAgentBuilder,
> {
    runtime: Arc<MeerkatMachine>,
    member_host: Arc<ServiceMemberLiveHost<B>>,
    open_authority: Arc<dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider>,
    downstream_activator:
        Arc<dyn crate::experimental_gpt_live::ExperimentalLiveBoundChannelActivator>,
    channels: Arc<MirrorChannels>,
    /// The runtime this mirror host was built on: the host's. The runtime
    /// asks for an ambiguous delivery's replacement from its own serving
    /// runtime, and the replacement open may create the session's actor,
    /// whose session task, and every turn it runs, lives on the runtime that
    /// creates it. So the open runs on this runtime. `None` when built
    /// outside a Tokio runtime.
    host_runtime: Option<tokio::runtime::Handle>,
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
impl<B: SessionAgentBuilder + 'static> ExperimentalGptLiveContextMirrorHost<B> {
    async fn retire_bound_channel(
        &self,
        binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        reason: meerkat_core::LiveChannelCloseReason,
    ) -> Result<(), crate::experimental_gpt_live::ExperimentalLivePumpRetirementError> {
        let close = self
            .member_host
            .close_live_channel_for(
                Some(self.open_authority.as_ref()),
                binding.channel_id(),
                reason,
            )
            .await;
        match close {
            Ok(_) => {}
            Err(ExperimentalLiveChannelCloseError::BindingMismatch)
                if self
                    .runtime
                    .live_session_for_active_channel(binding.channel_id())
                    .await
                    .is_none() =>
            {
                // An exact concurrent close already committed and unbound
                // this channel. Pump retirement is idempotently complete.
            }
            Err(error) => {
                return Err(classify_pump_retirement_failure(
                    &self.runtime,
                    binding.channel_id(),
                    error,
                ));
            }
        }
        self.runtime
            .retire_live_assistant_output_handles(binding.session_id(), binding.channel_id());
        Ok(())
    }

    #[must_use]
    pub fn new(
        runtime: Arc<MeerkatMachine>,
        member_host: Arc<ServiceMemberLiveHost<B>>,
        open_authority: Arc<
            dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        >,
        downstream_activator: Arc<
            dyn crate::experimental_gpt_live::ExperimentalLiveBoundChannelActivator,
        >,
    ) -> Arc<Self> {
        let host = Arc::new(Self {
            runtime: Arc::clone(&runtime),
            member_host,
            open_authority,
            downstream_activator,
            channels: Arc::default(),
            host_runtime: tokio::runtime::Handle::try_current().ok(),
        });
        runtime.set_live_context_mirror_host(Arc::clone(&host)
            as Arc<dyn meerkat_runtime::live_context_mirror::LiveContextMirrorHost>);
        host
    }

    /// Give a second host registration its own admission and transport while
    /// retaining the installed machine mirror, member and delegation owner.
    /// The activator used to bind the channel determines its recovery owner.
    #[must_use]
    pub fn for_shared_host(
        &self,
        open_authority: Arc<
            dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        >,
    ) -> Arc<Self> {
        Arc::new(Self {
            runtime: Arc::clone(&self.runtime),
            member_host: Arc::clone(&self.member_host),
            open_authority,
            downstream_activator: Arc::clone(&self.downstream_activator),
            channels: Arc::clone(&self.channels),
            host_runtime: self.host_runtime.clone(),
        })
    }

    /// Run a replacement open on the host's runtime and await it. Dropping
    /// the returned future aborts the open, as dropping the open itself
    /// would. An open that ends without an answer fails by that kind only:
    /// its own report goes to the host's log.
    async fn open_replacement_on_host_runtime(
        &self,
        open: impl std::future::Future<Output = Result<ExperimentalLiveReplacementRequired, String>>
        + Send
        + 'static,
    ) -> Result<ExperimentalLiveReplacementRequired, String> {
        struct AbortOnDrop(
            tokio::task::JoinHandle<Result<ExperimentalLiveReplacementRequired, String>>,
        );
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let Some(handle) = self.host_runtime.as_ref() else {
            return open.await;
        };
        let mut task = AbortOnDrop(handle.spawn(open));
        match (&mut task.0).await {
            Ok(replacement) => replacement,
            Err(error) => {
                let ended = if error.is_panic() {
                    "panicked"
                } else {
                    "was cancelled: the host's runtime stopped"
                };
                tracing::error!(%error, "a live replacement open on the host's runtime {ended}");
                Err(format!(
                    "the live replacement open on the host's runtime {ended}; inspect host logs"
                ))
            }
        }
    }

    /// Read the pending client renegotiation bootstrap for this session. The
    /// exact same value remains available until its replacement answer binds
    /// or generated close authority retires that exact channel.
    pub async fn pending_replacement_required(
        &self,
        session_id: &SessionId,
    ) -> Option<ExperimentalLiveReplacementRequired> {
        self.channels
            .pending_for(session_id, &self.open_authority)
            .await
    }

    async fn publish_replacement(
        &self,
        session_id: SessionId,
        owner: MirrorAuthority,
        replacement: ExperimentalLiveReplacementRequired,
    ) -> Result<(), String> {
        // Serialize with close feedback, then consult the generated receipt:
        // close may have completed after open returned but before publication.
        let mut replacements = self.channels.replacements.lock().await;
        let custody = self
            .runtime
            .validate_live_channel_custody_by_pending_receipt(
                &session_id,
                &LiveChannelId::new(&replacement.open().channel_id),
                replacement.pending_receipt(),
            )
            .await
            .map_err(|error| error.to_string())?;
        if matches!(
            custody.state(),
            meerkat_runtime::meerkat_machine::LiveChannelCustodyState::Closed
                | meerkat_runtime::meerkat_machine::LiveChannelCustodyState::Revoked
        ) {
            drop(replacements);
            owner
                .unbind_channel(
                    &LiveChannelId::new(&replacement.open().channel_id),
                    &session_id,
                )
                .await;
            return Err(ExperimentalLiveContextRecoveryError::ClosedBeforePublication.to_string());
        }
        replacements.insert(session_id, (owner, replacement));
        Ok(())
    }
}

/// Type a failed pump-exit close by how it may be retried, from typed error
/// variants and machine state, never from message text.
///
/// - Another close of the channel executing right now is `CloseInFlight`.
/// - A terminal projection refused with `SessionBusy` is `SessionBusy`.
/// - Everything else is `Permanent`, including the string-only
///   `LifecycleAuthority` sources, which carry no typed retry kind.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
fn classify_pump_retirement_failure(
    runtime: &MeerkatMachine,
    channel_id: &LiveChannelId,
    error: ExperimentalLiveChannelCloseError,
) -> crate::experimental_gpt_live::ExperimentalLivePumpRetirementError {
    use crate::experimental_gpt_live::ExperimentalLivePumpRetirementError;
    if runtime.live_channel_close_in_flight(channel_id) {
        return ExperimentalLivePumpRetirementError::CloseInFlight(error.to_string());
    }
    match &error {
        ExperimentalLiveChannelCloseError::TerminalProjection(
            meerkat_live::LiveAdapterHostError::ProjectionError(
                meerkat_live::LiveProjectionError::SessionBusy(_),
            ),
        ) => ExperimentalLivePumpRetirementError::SessionBusy(error.to_string()),
        ExperimentalLiveChannelCloseError::BindingMismatch
        | ExperimentalLiveChannelCloseError::LifecycleAuthority(_)
        | ExperimentalLiveChannelCloseError::PhysicalAuthority(_)
        | ExperimentalLiveChannelCloseError::TerminalProjection(_)
        | ExperimentalLiveChannelCloseError::Semantic(_) => {
            ExperimentalLivePumpRetirementError::Permanent(error.to_string())
        }
    }
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[async_trait]
impl<B: SessionAgentBuilder + 'static>
    crate::experimental_gpt_live::ExperimentalLiveBoundChannelActivator
    for ExperimentalGptLiveContextMirrorHost<B>
{
    async fn prepare_bound_channel(
        &self,
        binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        control: Arc<dyn crate::experimental_gpt_live::ExperimentalGptLiveControlPlane>,
    ) -> Result<(), String> {
        let key = (binding.session_id().clone(), binding.channel_id().clone());
        self.downstream_activator
            .prepare_bound_channel(binding, Arc::clone(&control))
            .await?;
        self.channels.controls.lock().await.insert(
            key,
            MirrorChannel {
                authority: Arc::clone(&self.open_authority),
                control: Some(control),
            },
        );
        self.channels.control_changed.notify_waiters();
        Ok(())
    }

    async fn run_bound_channel(
        &self,
        binding: meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        control: Arc<dyn crate::experimental_gpt_live::ExperimentalGptLiveControlPlane>,
    ) {
        let key = (binding.session_id().clone(), binding.channel_id().clone());
        let caught_up = self
            .member_host
            .catch_up_live_context_after_bind(&binding)
            .await
            .is_ok();
        if caught_up {
            let mut replacements = self.channels.replacements.lock().await;
            if replacements
                .get(binding.session_id())
                .is_some_and(|(owner, replacement)| {
                    Arc::ptr_eq(owner, &self.open_authority)
                        && replacement.open().channel_id == binding.channel_id().as_str()
                })
            {
                replacements.remove(binding.session_id());
            }
            drop(replacements);
            self.downstream_activator
                .run_bound_channel(binding.clone(), control)
                .await;
        } else {
            let _ = self
                .downstream_activator
                .deactivate_bound_channel(&binding)
                .await;
        }
        self.channels
            .release_control(&key, &self.open_authority)
            .await;
    }

    async fn observe_provider_lifecycle(
        &self,
        observation: &meerkat_live::LiveSidebandObservation,
    ) -> Result<(), crate::experimental_gpt_live::ExperimentalLiveLifecycleObservationError> {
        if matches!(
            observation.kind(),
            meerkat_live::LiveSidebandObservationKind::TurnStarted {
                role: meerkat_live::LiveSidebandTurnRole::Assistant,
                ..
            }
        ) && let Err(error) = self
            .runtime
            .observe_live_assistant_turn_started(observation)
            .await
        {
            // A refusal while the channel is still bound in the machine fails
            // this fact alone; a channel the machine no longer binds under
            // this observation's fence and generation is lost custody.
            let binding = observation.binding();
            let bound = self
                .runtime
                .live_delegation_runtime_binding(binding.session_id(), binding.channel_id())
                .await
                .is_ok_and(|runtime_binding| {
                    runtime_binding.generation() == binding.runtime_generation().get()
                        && runtime_binding.fence_token() == binding.runtime_fence().get()
                });
            return Err(if bound {
                crate::experimental_gpt_live::ExperimentalLiveLifecycleObservationError::Refused(
                    error.to_string(),
                )
            } else {
                crate::experimental_gpt_live::ExperimentalLiveLifecycleObservationError::CustodyLost(
                    error.to_string(),
                )
            });
        }
        self.downstream_activator
            .observe_provider_lifecycle(observation)
            .await
    }

    async fn deactivate_bound_channel(
        &self,
        binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), String> {
        self.downstream_activator
            .deactivate_bound_channel(binding)
            .await?;
        self.channels
            .release_control(
                &(binding.session_id().clone(), binding.channel_id().clone()),
                &self.open_authority,
            )
            .await;
        Ok(())
    }

    async fn retire_bound_channel_after_pump_exit(
        &self,
        binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), crate::experimental_gpt_live::ExperimentalLivePumpRetirementError> {
        self.retire_bound_channel(
            binding,
            meerkat_core::LiveChannelCloseReason::ProviderClosed,
        )
        .await
    }

    async fn retire_bound_channel_after_playback_failure(
        &self,
        binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), crate::experimental_gpt_live::ExperimentalLivePumpRetirementError> {
        self.retire_bound_channel(binding, meerkat_core::LiveChannelCloseReason::Error)
            .await
    }

    async fn await_pump_retirement_retry(
        &self,
        binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
        error: &crate::experimental_gpt_live::ExperimentalLivePumpRetirementError,
    ) -> bool {
        use crate::experimental_gpt_live::ExperimentalLivePumpRetirementError;
        match error {
            ExperimentalLivePumpRetirementError::CloseInFlight(_) => {
                // Wait for the other close to end, committed or failed; the
                // retry then finds the channel unbound or runs its own close.
                loop {
                    let ended = self.runtime.live_channel_close_ended();
                    tokio::pin!(ended);
                    ended.as_mut().enable();
                    if !self
                        .runtime
                        .live_channel_close_in_flight(binding.channel_id())
                    {
                        return true;
                    }
                    ended.await;
                }
            }
            ExperimentalLivePumpRetirementError::SessionBusy(_) => {
                // The terminal projection was refused because the close
                // released the channel from the turn boundary the member
                // turn still holds: wait for that turn to free the boundary.
                drop(
                    self.member_host
                        .service
                        .acquire_runtime_turn_finalization_guard(binding.session_id())
                        .await,
                );
                true
            }
            ExperimentalLivePumpRetirementError::Permanent(_) => false,
        }
    }

    async fn pending_replacement_required(
        &self,
        session_id: &SessionId,
    ) -> Option<ExperimentalLiveReplacementRequired> {
        ExperimentalGptLiveContextMirrorHost::pending_replacement_required(self, session_id).await
    }
}

#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
#[async_trait]
impl<B: SessionAgentBuilder + 'static> meerkat_runtime::live_context_mirror::LiveContextMirrorHost
    for ExperimentalGptLiveContextMirrorHost<B>
{
    async fn committed_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<
        (
            meerkat_core::lifecycle::core_executor::BoundSessionCommit,
            String,
        ),
        String,
    > {
        if self
            .member_host
            .context_summary_policy
            .as_ref()
            .is_some_and(|policy| {
                policy.bootstrap_mode()
                    == crate::session_runtime::live_summary::LiveContextBootstrapMode::Concurrent
            })
        {
            return self
                .member_host
                .service
                .export_live_context_committed_boundary_nonblocking(session_id)
                .await
                .map_err(|error| error.to_string());
        }
        self.member_host
            .service
            .export_live_context_committed_boundary(session_id)
            .await
            .map_err(|error| error.to_string())
    }

    async fn append_context(
        &self,
        authority: meerkat_runtime::live_execution::LiveContextAppendAuthority,
        context: String,
    ) -> Result<
        (
            meerkat_runtime::live_execution::LiveContextAppendAuthority,
            meerkat_core::LiveAppendDeliveryOutcome,
        ),
        String,
    > {
        let key = (
            authority.session_id().clone(),
            authority.channel_id().clone(),
        );
        let Some(control) = self.channels.control(&key).await else {
            return Ok((
                authority,
                meerkat_core::LiveAppendDeliveryOutcome::Ambiguous,
            ));
        };
        // Keep the same one-use authority custody for terminal resolution if
        // provider mechanics fail without a typed delivery observation. The
        // conservative outcome is ambiguity, which generated state turns into
        // close/reseed authority and never into a blind retry.
        let unresolved_authority = authority.clone();
        let dispatch = match control.append_session_context(authority, context).await {
            Ok(dispatch) => dispatch,
            Err(_) => {
                return Ok((
                    unresolved_authority,
                    meerkat_core::LiveAppendDeliveryOutcome::Ambiguous,
                ));
            }
        };
        let resolution = match dispatch {
            crate::experimental_gpt_live::ExperimentalGptLiveAppendDispatch::Resolved(
                resolution,
            ) => resolution,
            crate::experimental_gpt_live::ExperimentalGptLiveAppendDispatch::AwaitingAcknowledgement(
                waiter,
            ) => waiter.resolve().await.map_err(|error| error.to_string())?,
        };
        Ok(resolution.into_parts())
    }

    async fn wait_bootstrap_control_ready(
        &self,
        lease: &meerkat_runtime::live_execution::LiveContextPreparationLease,
    ) -> Result<(), String> {
        let key = (lease.session_id().clone(), lease.channel_id().clone());
        let cancellation = lease.cancellation_token();
        loop {
            let changed = self.channels.control_changed.notified();
            if cancellation.is_cancelled() {
                return Err("bootstrap provider-control handoff was cancelled".into());
            }
            if self.channels.control(&key).await.is_some() {
                return Ok(());
            }
            tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err("bootstrap provider-control handoff was cancelled".into()),
                () = changed => {}
            }
        }
    }

    async fn append_bootstrap_context(
        &self,
        authority: meerkat_runtime::live_execution::LiveContextBootstrapAppendAuthority,
        context: String,
    ) -> Result<
        (
            meerkat_runtime::live_execution::LiveContextBootstrapAppendAuthority,
            meerkat_core::LiveAppendDeliveryOutcome,
        ),
        String,
    > {
        let key = (
            authority.session_id().clone(),
            authority.channel_id().clone(),
        );
        let control = self
            .channels
            .control(&key)
            .await
            .ok_or_else(|| "exact bootstrap provider control is unavailable".to_string())?;
        control
            .append_bootstrap_context(authority, context)
            .await
            .map_err(|error| error.to_string())
    }

    async fn recover_ambiguous_append(
        &self,
        authority: meerkat_runtime::live_execution::LiveContextAmbiguityRecoveryAuthority,
    ) -> Result<(), String> {
        let session_id = authority.session_id().clone();
        let owner = self
            .channels
            .recovery_owner(&(session_id.clone(), authority.closing_channel_id().clone()))
            .await?;
        let member_host = Arc::clone(&self.member_host);
        let open_authority = Arc::clone(&owner);
        let replacement = self
            .open_replacement_on_host_runtime(async move {
                member_host
                    .open_live_context_replacement(open_authority.as_ref(), authority)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await?;
        self.publish_replacement(session_id, owner, replacement)
            .await
    }

    async fn recover_ambiguous_delegation_result(
        &self,
        authority: meerkat_runtime::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
    ) -> Result<(), String> {
        let session_id = authority.session_id().clone();
        let owner = self
            .channels
            .recovery_owner(&(session_id.clone(), authority.closing_channel_id().clone()))
            .await?;
        let member_host = Arc::clone(&self.member_host);
        let open_authority = Arc::clone(&owner);
        let replacement = self
            .open_replacement_on_host_runtime(async move {
                member_host
                    .open_live_result_replacement(open_authority.as_ref(), authority)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await?;
        self.publish_replacement(session_id, owner, replacement)
            .await
    }

    async fn retire_closed_channel(
        &self,
        session_id: &SessionId,
        authority: &meerkat_live::LiveChannelCloseCommitAuthority,
    ) {
        self.channels.controls.lock().await.remove(&(
            session_id.clone(),
            LiveChannelId::new(authority.channel_id()),
        ));
        let mut replacements = self.channels.replacements.lock().await;
        if replacements
            .get(session_id)
            .is_some_and(|(_, replacement)| replacement.open().channel_id == authority.channel_id())
        {
            replacements.remove(session_id);
        }
    }
}

impl<B: SessionAgentBuilder + 'static> ServiceMemberLiveHost<B> {
    #[must_use]
    pub fn new(config: ServiceMemberLiveHostConfig<B>) -> Self {
        // Every committed live channel close reports on the owning session's
        // event stream (`AgentEvent::LiveChannelClosed`). Held weakly: the
        // runtime outlives no service it reports to.
        config
            .runtime_adapter
            .set_live_channel_close_publisher(Arc::new(ServiceLiveChannelClosePublisher {
                service: Arc::downgrade(&config.service),
                host: Arc::downgrade(&config.host),
            }));
        Self {
            service: config.service,
            staged_sessions: Arc::new(StagedSessionRegistry::new()),
            staged_capacity_admissions: Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            runtime_adapter: config.runtime_adapter,
            actor_witness_slots: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            host: config.host,
            ws_state: config.ws_state,
            base_url: config.base_url,
            #[cfg(feature = "live-webrtc")]
            webrtc_state: None,
            session_factory: config.session_factory,
            realm_id: config.realm_id,
            instance_id: config.instance_id,
            backend: config.backend,
            #[cfg(feature = "openai-live")]
            context_summary_policy: None,
            #[cfg(feature = "openai-live")]
            execution_identity_authority: None,
        }
    }

    /// Serve [`MemberLiveHost::open_with_execution_identity`] through this
    /// execution-identity authority (the composing surface's own, such as
    /// the authority behind `rkat-rpc`'s strict `live/open`), and close the
    /// channels it opens through it on [`MemberLiveHost::close_explicit`].
    /// Without one, that open refuses typed.
    #[cfg(feature = "openai-live")]
    #[must_use]
    pub fn with_execution_identity_authority(
        mut self,
        authority: Arc<dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider>,
    ) -> Self {
        self.execution_identity_authority = Some(authority);
        self
    }

    /// Apply one host-owned summary policy to strict initial and replacement
    /// opens. Use a dedicated host for opt-in console voice; stock live opens
    /// and the durable background session remain unchanged.
    #[cfg(feature = "openai-live")]
    #[must_use]
    pub fn with_context_summary_policy(
        mut self,
        policy: crate::session_runtime::live_summary::LiveContextSummaryPolicy,
    ) -> Self {
        self.context_summary_policy = Some(policy);
        self
    }

    /// Forget the summary this host retained for `session`, so its next open
    /// generates a fresh one. Hosts that retire a member session can call
    /// this; an open also forgets a retained summary on its own once the
    /// session is archived or gone, or its transcript was rewritten.
    #[cfg(feature = "openai-live")]
    pub fn forget_live_context_summary(&self, session: &SessionId) {
        if let Some(policy) = &self.context_summary_policy {
            policy.retention().forget(session);
        }
    }

    /// Read-only provenance of the summary this host retained for `session`:
    /// what a later open may seed ahead of the rows committed since. Never
    /// lifecycle or admission authority.
    #[cfg(feature = "openai-live")]
    pub fn retained_live_context_summary(
        &self,
        session: &SessionId,
    ) -> Option<crate::session_runtime::live_summary::LiveContextSummaryProvenance> {
        self.context_summary_policy
            .as_ref()?
            .retention()
            .get(session)
            .map(|retained| retained.provenance())
    }

    /// Forget every retained summary whose session is archived, retired,
    /// destroyed or gone, and return how many were forgotten. Each retain
    /// already sweeps a bounded number of the least recently retained
    /// sessions; a host that archives or retires many member sessions can
    /// call this after doing so.
    #[cfg(feature = "openai-live")]
    pub async fn prune_retained_live_context_summaries(&self) -> usize {
        let Some(policy) = &self.context_summary_policy else {
            return 0;
        };
        self.orchestrator()
            .sweep_retained_live_context_summaries(
                policy,
                None,
                crate::session_runtime::live_summary::LIVE_CONTEXT_RETAINED_SUMMARY_CAPACITY,
            )
            .await
    }

    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    async fn catch_up_live_context_after_bind(
        &self,
        binding: &meerkat_runtime::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), String> {
        let preparation = self
            .runtime_adapter
            .live_context_preparation_status(binding.session_id(), binding.channel_id())
            .await
            .map_err(|error| error.to_string())?;
        if preparation
            != meerkat_runtime::live_execution::LiveContextPreparationStatus::NotRequested
        {
            self.runtime_adapter
                .notify_committed_live_context(binding.session_id());
            return Ok(());
        }
        let (committed, authority_token) = self
            .service
            .export_live_context_committed_boundary(binding.session_id())
            .await
            .map_err(|error| error.to_string())?;
        self.runtime_adapter
            .enqueue_committed_parent_session_boundary(
                binding.session_id(),
                &committed,
                &authority_token,
            )
            .await
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub(crate) fn orchestrator(&self) -> LiveOrchestrator<'_, B> {
        let actor_witness_slots = Arc::clone(&self.actor_witness_slots);
        LiveOrchestrator {
            service: &self.service,
            staged_sessions: &self.staged_sessions,
            staged_capacity_admissions: &self.staged_capacity_admissions,
            runtime_adapter: &self.runtime_adapter,
            host: Some(Arc::clone(&self.host)),
            config_runtime: None,
            default_llm_client: None,
            agent_llm_client_decorator: None,
            external_tools: None,
            archive_runtime_cleanup: ArchiveRuntimeCleanup {
                runtime_adapter: Arc::clone(&self.runtime_adapter),
                pending_session_event_streams: None,
                mcp_state: None,
                mob_state: None,
            },
            realm_id: self.realm_id.as_ref(),
            instance_id: self.instance_id.as_deref(),
            backend: self.backend.as_deref(),
            ingress_reconciler: Some(&MOB_OWNED_ONLY_INGRESS),
            actor_witness_capture: Arc::new(move |session_id, actor_witness_slot| {
                actor_witness_slots
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(session_id, actor_witness_slot);
            }),
            // Bridge live commands are member-addressed: the member's mob
            // checked the member before it asked this host.
            session_addressing: LiveSessionAddressing::MobMember,
        }
    }

    /// Serve WebRTC for member opens with this signaling state: tokens mint
    /// against it, and the composing surface answers the offers on it (as
    /// `rkat-rpc`'s `live/webrtc/answer` does). Lifecycle also needs it to
    /// physically close a channel's peer before terminalizing a member
    /// session. A host without it refuses a WebRTC open typed
    /// (`TransportUnsupported`).
    #[cfg(feature = "live-webrtc")]
    #[must_use]
    pub fn with_webrtc_cleanup_state(mut self, state: Arc<meerkat_live::LiveWebrtcState>) -> Self {
        self.webrtc_state = Some(state);
        self
    }

    /// Complete a WebRTC bootstrap through the same machine-admitted answer
    /// coordinator used by RPC. Meta/member surfaces supply only their
    /// composed transport and foreign offer material.
    #[cfg(feature = "live-webrtc")]
    pub async fn answer_webrtc_offer(
        &self,
        answer_transport: Arc<dyn LiveWebrtcAnswerTransport>,
        bound_ready_binder: Option<Arc<dyn LiveWebrtcBoundReadyBinder>>,
        channel_id: LiveChannelId,
        token: String,
        offer_sdp: String,
    ) -> Result<CoordinatedLiveWebrtcAnswer, LiveWebrtcAnswerCoordinatorError> {
        coordinate_live_webrtc_answer(
            Arc::clone(&self.runtime_adapter),
            answer_transport,
            bound_ready_binder,
            channel_id,
            token,
            offer_sdp,
        )
        .await
    }

    /// Register the sole playback owner against the exact current pending
    /// receipt. The returned receipt is an opaque projection; the sealed
    /// authority is reacquired from the machine before answer IO.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn register_experimental_live_playback_owner(
        &self,
        channel_id: &LiveChannelId,
        pending_receipt: &str,
    ) -> Result<ExperimentalLivePlaybackOwnerReadiness, meerkat_runtime::RuntimeDriverError> {
        let session_id = self
            .experimental_live_session_for_channel(channel_id)
            .await?;
        let stage = self
            .runtime_adapter
            .validate_live_pending_channel_receipt(&session_id, channel_id, pending_receipt)
            .await?;
        let readiness = self
            .runtime_adapter
            .register_live_playback_owner(&stage, &uuid::Uuid::new_v4().to_string())
            .await?;
        Ok(ExperimentalLivePlaybackOwnerReadiness {
            channel_id: channel_id.clone(),
            readiness_receipt: readiness.readiness_id().to_string(),
        })
    }

    /// Answer a strict pending channel only after reacquiring exact pending
    /// and playback-owner authority. No provider IO begins on a caller-only
    /// channel or receipt assertion.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    #[allow(clippy::too_many_arguments)]
    pub async fn answer_experimental_live_webrtc_offer(
        &self,
        answer_transport: Arc<dyn LiveWebrtcAnswerTransport>,
        bound_ready_binder: Arc<dyn LiveWebrtcBoundReadyBinder>,
        channel_id: LiveChannelId,
        pending_receipt: &str,
        readiness_receipt: &str,
        token: String,
        offer_sdp: String,
    ) -> Result<CoordinatedLiveWebrtcAnswer, LiveWebrtcAnswerCoordinatorError> {
        let session_id = self
            .experimental_live_session_for_channel(&channel_id)
            .await
            .map_err(|error| {
                LiveWebrtcAnswerCoordinatorError::PendingPhaseAuthority(error.to_string())
            })?;
        self.runtime_adapter
            .validate_live_playback_owner_readiness(
                &session_id,
                &channel_id,
                pending_receipt,
                readiness_receipt,
            )
            .await
            .map_err(|error| {
                LiveWebrtcAnswerCoordinatorError::PendingPhaseAuthority(error.to_string())
            })?;
        self.answer_webrtc_offer(
            answer_transport,
            Some(bound_ready_binder),
            channel_id,
            token,
            offer_sdp,
        )
        .await
    }

    /// Read the machine-owned strict phase without maintaining a facade
    /// mirror.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn experimental_live_channel_phase(
        &self,
        channel_id: &LiveChannelId,
    ) -> Result<Option<meerkat_core::LiveExecutionChannelPhase>, meerkat_runtime::RuntimeDriverError>
    {
        let session_id = self
            .experimental_live_session_for_channel(channel_id)
            .await?;
        self.runtime_adapter
            .live_execution_channel_phase(&session_id, channel_id)
            .await
    }

    /// Reacquire strict channel custody from the original opaque pending
    /// receipt. Active custody carries the exact machine activation receipt.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn validate_experimental_live_channel_custody(
        &self,
        channel_id: &LiveChannelId,
        pending_receipt: &str,
    ) -> Result<ExperimentalLiveChannelCustodyStatus, meerkat_runtime::RuntimeDriverError> {
        let session_id = self
            .experimental_live_session_for_channel(channel_id)
            .await?;
        let projection = self
            .runtime_adapter
            .validate_live_channel_custody_by_pending_receipt(
                &session_id,
                channel_id,
                pending_receipt,
            )
            .await?;
        Ok(Self::project_experimental_live_custody(projection))
    }

    /// Reacquire strict channel custody from an exact active receipt.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn validate_experimental_live_channel_custody_by_activation(
        &self,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
    ) -> Result<ExperimentalLiveChannelCustodyStatus, meerkat_runtime::RuntimeDriverError> {
        let session_id = self
            .experimental_live_session_for_channel(channel_id)
            .await?;
        let projection = self
            .runtime_adapter
            .validate_live_channel_custody_by_activation_receipt(
                &session_id,
                channel_id,
                activation_receipt,
            )
            .await?;
        Ok(Self::project_experimental_live_custody(projection))
    }

    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    fn project_experimental_live_custody(
        projection: meerkat_runtime::meerkat_machine::LiveChannelCustodyProjection,
    ) -> ExperimentalLiveChannelCustodyStatus {
        let phase = match projection.state() {
            meerkat_runtime::meerkat_machine::LiveChannelCustodyState::Pending(_) => {
                ExperimentalLiveChannelPhaseStatus::Pending
            }
            meerkat_runtime::meerkat_machine::LiveChannelCustodyState::Active(activation) => {
                ExperimentalLiveChannelPhaseStatus::Active {
                    activation_receipt: activation.activation_receipt().to_string(),
                }
            }
            meerkat_runtime::meerkat_machine::LiveChannelCustodyState::Revoked => {
                ExperimentalLiveChannelPhaseStatus::Revoked
            }
            meerkat_runtime::meerkat_machine::LiveChannelCustodyState::Closed => {
                ExperimentalLiveChannelPhaseStatus::Closed
            }
        };
        ExperimentalLiveChannelCustodyStatus {
            session_id: projection.session_id().clone(),
            channel_id: projection.channel_id().clone(),
            execution_mode: projection.mode(),
            context_preparation: projection.preparation(),
            phase,
        }
    }

    /// Reacquire the exact active receipt. Callers receive no authority they
    /// can use for provider IO; provider-affecting facade methods authorize
    /// and consume their own one-use control immediately before dispatch.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn validate_experimental_live_activation(
        &self,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
    ) -> Result<(), meerkat_runtime::RuntimeDriverError> {
        let session_id = self
            .experimental_live_session_for_channel(channel_id)
            .await?;
        self.runtime_adapter
            .validate_live_channel_activation_receipt(&session_id, channel_id, activation_receipt)
            .await
            .map(|_| ())
    }

    /// Revoke the exact playback owner on local owner loss. The machine owns
    /// the phase transition; this never retires the durable Mob member.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    #[allow(clippy::too_many_arguments)]
    pub async fn revoke_experimental_live_playback_owner(
        &self,
        channel_id: &LiveChannelId,
        pending_receipt: &str,
        readiness_receipt: &str,
        activation_receipt: Option<&str>,
    ) -> Result<(), meerkat_runtime::RuntimeDriverError> {
        let session_id = self
            .experimental_live_session_for_channel(channel_id)
            .await?;
        let readiness = match activation_receipt {
            Some(activation_receipt) => {
                self.runtime_adapter
                    .validate_live_active_playback_owner_readiness(
                        &session_id,
                        channel_id,
                        activation_receipt,
                        pending_receipt,
                        readiness_receipt,
                    )
                    .await?
            }
            None => {
                self.runtime_adapter
                    .validate_live_playback_owner_readiness(
                        &session_id,
                        channel_id,
                        pending_receipt,
                        readiness_receipt,
                    )
                    .await?
            }
        };
        self.runtime_adapter
            .revoke_live_playback_owner(&readiness)
            .await
            .map(|_| ())
    }

    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    async fn experimental_live_session_for_channel(
        &self,
        channel_id: &LiveChannelId,
    ) -> Result<SessionId, meerkat_runtime::RuntimeDriverError> {
        self.runtime_adapter
            .live_session_for_status_channel(channel_id)
            .await
            .ok_or_else(|| meerkat_runtime::RuntimeDriverError::ValidationFailed {
                reason: "experimental live channel has no current machine-owned session"
                    .to_string(),
            })
    }

    /// Whether this host mints WebRTC bootstraps for its opens.
    fn serves_webrtc(&self) -> bool {
        #[cfg(feature = "live-webrtc")]
        {
            self.webrtc_state.is_some()
        }
        #[cfg(not(feature = "live-webrtc"))]
        {
            false
        }
    }

    /// A host that serves no WebRTC refuses a WebRTC open typed, before the
    /// pipeline connects a provider (the pipeline itself would refuse it
    /// only at its bootstrap mint, after the provider opened).
    fn refuse_unserved_webrtc(
        &self,
        transport: Option<LiveOpenTransport>,
    ) -> Result<(), MemberLiveError> {
        if transport == Some(LiveOpenTransport::Webrtc) && !self.serves_webrtc() {
            return Err(MemberLiveError::TransportUnsupported {
                requested: "webrtc".to_string(),
            });
        }
        Ok(())
    }

    fn transport_context(&self) -> LiveTransportContext<'_> {
        let context = LiveTransportContext::new(self.ws_state.as_deref(), self.base_url.as_deref());
        #[cfg(feature = "live-webrtc")]
        let context = context.with_webrtc(self.webrtc_state.as_deref());
        context
    }

    /// Truncate one stock-realtime provider item through the canonical live
    /// orchestrator. The caller supplies only the legacy provider cursor;
    /// interaction identity remains owned by the orchestrator and never
    /// crosses this facade.
    pub async fn truncate_stock_live_output(
        &self,
        channel_id: &LiveChannelId,
        item_id: &str,
        content_index: u32,
        audio_played_ms: u64,
        reported_playback_prefix: Option<String>,
    ) -> Result<meerkat_contracts::LiveTruncateResult, LiveChannelVerbError> {
        self.orchestrator()
            .truncate_live_output(
                &self.host,
                self.transport_context(),
                channel_id,
                None,
                crate::session_runtime::live_orchestration::LiveTruncateCursor {
                    output_id: None,
                    item_id: Some(item_id.to_string()),
                    content_index: Some(content_index),
                    audio_played_ms,
                    reported_playback_prefix,
                },
            )
            .await
    }

    /// Resolve an experimental assistant output through its machine-sealed,
    /// public-safe address. Provider response and item identifiers never
    /// cross this facade.
    #[cfg(feature = "openai-live")]
    pub async fn truncate_live_output(
        &self,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
        output_id: &str,
        audio_played_ms: u64,
        reported_playback_prefix: Option<String>,
    ) -> Result<meerkat_contracts::LiveTruncateResult, LiveChannelVerbError> {
        self.consume_experimental_live_active_control(
            channel_id,
            activation_receipt,
            "truncate_live_output",
        )
        .await?;
        self.orchestrator()
            .truncate_live_output(
                &self.host,
                self.transport_context(),
                channel_id,
                None,
                crate::session_runtime::live_orchestration::LiveTruncateCursor {
                    output_id: Some(output_id.to_string()),
                    item_id: None,
                    content_index: None,
                    audio_played_ms,
                    reported_playback_prefix,
                },
            )
            .await
    }

    /// Commit the full staged assistant final only after the playback owner
    /// reports exact completion for the machine-sealed output address.
    #[cfg(feature = "openai-live")]
    pub async fn complete_live_playback(
        &self,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
        output_id: &str,
    ) -> Result<meerkat_contracts::LivePlaybackCompleteResult, LiveChannelVerbError> {
        self.consume_experimental_live_active_control(
            channel_id,
            activation_receipt,
            "complete_live_playback",
        )
        .await?;
        self.orchestrator()
            .complete_live_playback(&self.host, channel_id, None, output_id)
            .await
    }

    /// Send one full-duplex input chunk only after exact active receipt
    /// validation and one-use control consumption immediately before the
    /// shared provider IO path.
    #[cfg(feature = "openai-live")]
    pub async fn send_experimental_live_input(
        &self,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
        chunk: LiveInputChunk,
    ) -> Result<meerkat_contracts::LiveSendInputResult, LiveChannelVerbError> {
        self.consume_experimental_live_active_control(
            channel_id,
            activation_receipt,
            "send_live_input",
        )
        .await?;
        self.orchestrator()
            .send_live_input(&self.host, channel_id, None, chunk)
            .await
    }

    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    async fn consume_experimental_live_active_control(
        &self,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
        operation: &str,
    ) -> Result<(), LiveChannelVerbError> {
        let session_id = self
            .runtime_adapter
            .live_session_for_active_channel(channel_id)
            .await
            .ok_or_else(|| LiveChannelVerbError::HostCommit {
                message: "experimental live channel is not active".to_string(),
            })?;
        let activation = self
            .runtime_adapter
            .validate_live_channel_activation_receipt(&session_id, channel_id, activation_receipt)
            .await
            .map_err(|error| LiveChannelVerbError::HostCommit {
                message: format!("active live receipt rejected: {error}"),
            })?;
        let authority = self
            .runtime_adapter
            .authorize_live_active_channel_control(&activation, operation)
            .await
            .map_err(|error| LiveChannelVerbError::HostCommit {
                message: format!("active live control rejected: {error}"),
            })?;
        self.runtime_adapter
            .consume_live_active_channel_control(authority)
            .await
            .map_err(|error| LiveChannelVerbError::HostCommit {
                message: format!("active live control dispatch rejected: {error}"),
            })?;
        Ok(())
    }

    /// Execute one provider-affecting control only after consuming exact
    /// active-channel authority immediately before the shared IO path.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn control_experimental_live_channel(
        &self,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
        verb: BridgeLiveControlVerb,
    ) -> Result<BridgeLiveControlOutcome, LiveChannelVerbError> {
        self.consume_experimental_live_active_control(
            channel_id,
            activation_receipt,
            "control_live_channel",
        )
        .await?;
        self.orchestrator()
            .control_live_channel(&self.host, self.transport_context(), channel_id, None, verb)
            .await
    }

    /// Build the typed, session-sealed projection used by a composed surface
    /// before it enters the shared effectful S5-S12 open pipeline.
    #[doc(hidden)]
    pub async fn prepare_open_projection(
        &self,
        session: &SessionId,
        turning_mode: RealtimeTurningMode,
        seed_window: Option<LiveSeedWindow>,
    ) -> Result<RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError> {
        self.orchestrator()
            .live_open_projection_for_session(session, turning_mode, seed_window)
            .await
    }

    /// Continue a composed surface's typed projection through the exact
    /// shared S5-S12 member-open pipeline.
    #[doc(hidden)]
    pub async fn open_from_projection(
        &self,
        session: &SessionId,
        projection: RealtimeSessionOpenProjection,
        transport: Option<LiveOpenTransport>,
    ) -> Result<LiveOpenResult, LiveOpenError> {
        self.orchestrator()
            .open_live_channel_from_projection(
                &self.host,
                self.transport_context(),
                self.session_factory.as_ref(),
                session,
                projection,
                transport,
            )
            .await
    }

    /// Open a strict channel-scoped execution identity through Meerkat's one
    /// shared prepare/project/S5-S12/bind/cleanup coordinator.
    #[cfg(feature = "openai-live")]
    pub async fn open_with_execution_identity(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        session: &SessionId,
        execution_identity: &WireLiveExecutionIdentityOverrideV1,
        turning_mode: Option<RealtimeTurningMode>,
        seed_window: Option<LiveSeedWindow>,
        transport: Option<LiveOpenTransport>,
    ) -> Result<ExperimentalLivePendingChannel, ExperimentalLiveChannelOpenError> {
        if let Some(policy) = &self.context_summary_policy {
            if seed_window.is_some() {
                return Err(crate::session_runtime::live_summary::LiveContextSummaryError::ConflictingSeedPolicy.into());
            }
            return self
                .open_with_execution_identity_and_summary(
                    authority,
                    session,
                    execution_identity,
                    turning_mode,
                    policy,
                    transport,
                )
                .await;
        }
        self.orchestrator()
            .open_live_channel_with_execution_identity(
                &self.host,
                self.transport_context(),
                authority,
                session,
                execution_identity,
                turning_mode,
                seed_window,
                transport,
            )
            .await
    }

    /// Opt-in voice open with a generated factual summary of the selected
    /// agent's exact current window, without changing its transcript or model.
    #[cfg(feature = "openai-live")]
    async fn open_with_execution_identity_and_summary(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        session: &SessionId,
        execution_identity: &WireLiveExecutionIdentityOverrideV1,
        turning_mode: Option<RealtimeTurningMode>,
        summary: &crate::session_runtime::live_summary::LiveContextSummaryPolicy,
        transport: Option<LiveOpenTransport>,
    ) -> Result<ExperimentalLivePendingChannel, ExperimentalLiveChannelOpenError> {
        self.orchestrator()
            .open_live_channel_with_execution_identity_and_summary(
                &self.host,
                self.transport_context(),
                authority,
                session,
                execution_identity,
                turning_mode,
                summary,
                transport,
            )
            .await
    }

    #[cfg(feature = "openai-live")]
    async fn prepare_strict_replacement_projection(
        &self,
        session: &SessionId,
        pending: &mut dyn crate::experimental_gpt_live::ExperimentalLivePendingOpen,
    ) -> Result<
        (
            RealtimeSessionOpenProjection,
            Option<crate::session_runtime::live_summary::LiveContextSummaryBoundary>,
        ),
        ExperimentalLiveContextRecoveryError,
    > {
        let (mut projection, boundary) = match &self.context_summary_policy {
            Some(policy) if policy.bootstrap_mode()
                == crate::session_runtime::live_summary::LiveContextBootstrapMode::Concurrent => {
                let (projection, boundary) = self.orchestrator()
                    .live_open_concurrent_summary_projection_for_session(
                        session, RealtimeTurningMode::ProviderManaged, policy,
                    ).await?;
                (projection, Some(boundary))
            }
            Some(policy) => {
                (self.orchestrator()
                    .live_open_summary_projection_for_session(
                        session,
                        RealtimeTurningMode::ProviderManaged,
                        policy,
                    )
                    .await?, None)
            }
            None => {
                (self.orchestrator()
                    .realtime_session_open_projection_for_mirrored_channel(
                        session,
                        RealtimeTurningMode::ProviderManaged,
                        None,
                    )
                    .await?, None)
            }
        };
        if let Some(summary) = projection.context_summary() {
            pending.set_context_summary(summary.clone())?;
        }
        pending.apply_execution_identity(&mut projection);
        Ok((projection, boundary))
    }

    /// Bounded pre-open summary for a replacement open: same rule as the
    /// ordinary pipeline (see `pre_open_concurrent_summary`). Returns the
    /// outcome and the boundary cursor when a concurrent boundary exists.
    #[cfg(feature = "openai-live")]
    async fn resolve_replacement_pre_open_summary(
        &self,
        session: &SessionId,
        pending: &mut dyn crate::experimental_gpt_live::ExperimentalLivePendingOpen,
        projection: &mut RealtimeSessionOpenProjection,
        boundary: Option<crate::session_runtime::live_summary::LiveContextSummaryBoundary>,
    ) -> Result<
        (
            Option<crate::session_runtime::live_summary::LivePreOpenSummary>,
            Option<u64>,
        ),
        ExperimentalLiveContextRecoveryError,
    > {
        let Some(policy) = &self.context_summary_policy else {
            return Ok((None, None));
        };
        pending.set_late_summary_lane(policy.late_summary_lane());
        let Some(boundary) = boundary else {
            return Ok((None, None));
        };
        let cursor = boundary.canonical_message_cursor();
        let outcome = self
            .orchestrator()
            .pre_open_concurrent_summary(
                session,
                RealtimeTurningMode::ProviderManaged,
                policy,
                pending,
                projection,
                boundary,
                // A recovery replacement's seed cursor is fixed by generated
                // recovery authority; a retained seed reads to the committed
                // head, which may be past it.
                crate::session_runtime::live_summary::RetainedSeedAdmission::Refused,
            )
            .await?;
        Ok((Some(outcome), Some(cursor)))
    }

    /// Stage the replacement's execution. Its execution profile was already
    /// admitted inside the replacement open, before the channel was
    /// published.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    async fn stage_live_replacement_execution(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        canonical_seed_cursor: u64,
        reserved_cursor: Option<u64>,
    ) -> Result<
        (
            meerkat_runtime::meerkat_machine::ExperimentalLiveExecutionStageAuthority,
            Option<meerkat_runtime::live_execution::LiveContextPreparationLease>,
        ),
        meerkat_runtime::RuntimeDriverError,
    > {
        match reserved_cursor {
            Some(cursor) => self
                .runtime_adapter
                .stage_experimental_live_execution_with_preparation(session_id, channel_id, cursor)
                .await
                .map(|(stage, lease)| (stage, Some(lease))),
            None => self
                .runtime_adapter
                .stage_experimental_live_execution(session_id, channel_id, canonical_seed_cursor)
                .await
                .map(|stage| (stage, None)),
        }
    }

    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    async fn validate_bound_replacement(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        stage: &meerkat_runtime::meerkat_machine::ExperimentalLiveExecutionStageAuthority,
    ) -> Result<(), ExperimentalLiveContextRecoveryError> {
        let custody = self
            .runtime_adapter
            .validate_live_channel_custody_by_pending_receipt(
                stage.binding().session_id(),
                stage.binding().channel_id(),
                stage.pending_receipt(),
            )
            .await?;
        if matches!(
            custody.state(),
            meerkat_runtime::meerkat_machine::LiveChannelCustodyState::Closed
                | meerkat_runtime::meerkat_machine::LiveChannelCustodyState::Revoked
        ) {
            // Registration may have completed after the exact close observed
            // no provider custody. Retire only these newly arrived mechanics.
            authority
                .unbind_channel(stage.binding().channel_id(), stage.binding().session_id())
                .await;
            return Err(ExperimentalLiveContextRecoveryError::ClosedBeforePublication);
        }
        Ok(())
    }

    /// Realize generated ambiguity recovery without pretending an existing
    /// browser WebRTC peer can reconnect transparently. This closes the exact
    /// old channel, opens the generated replacement identity, and returns the
    /// fresh signaling bootstrap. Generated execution binding remains pending
    /// until the client's new answer acknowledges the canonical seed.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn open_live_context_replacement(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        recovery: meerkat_runtime::live_execution::LiveContextAmbiguityRecoveryAuthority,
    ) -> Result<ExperimentalLiveReplacementRequired, ExperimentalLiveContextRecoveryError> {
        let profile_id = authority
            .bound_execution_profile_id(recovery.closing_channel_id(), recovery.session_id())
            .await?;
        self.orchestrator()
            .close_experimental_live_channel_for_context_recovery(&self.host, authority, &recovery)
            .await?
            .ok_or(ExperimentalLiveChannelCloseError::BindingMismatch)?;

        let execution_identity = WireLiveExecutionIdentityOverrideV1 {
            version: WireLiveExecutionIdentityVersion::V1,
            profile_id,
        };
        let mut pending = authority
            .prepare_open(recovery.session_id(), &execution_identity)
            .await?;
        let (mut projection, boundary) = self
            .prepare_strict_replacement_projection(recovery.session_id(), pending.as_mut())
            .await?;
        let (pre_open, boundary_cursor) = self
            .resolve_replacement_pre_open_summary(
                recovery.session_id(),
                pending.as_mut(),
                &mut projection,
                boundary,
            )
            .await?;
        let provider_seed_cursor = projection.open_config.canonical_message_cursor();
        let reserved_cursor = boundary_cursor.unwrap_or(provider_seed_cursor);
        if reserved_cursor != recovery.canonical_seed_cursor() {
            return Err(ExperimentalLiveContextRecoveryError::SeedCursorMismatch);
        }
        let result = self
            .orchestrator()
            .open_live_channel_from_projection_for_recovery(
                &self.host,
                self.transport_context(),
                pending.session_factory(),
                recovery.session_id(),
                projection,
                Some(LiveOpenTransport::Webrtc),
                &recovery,
                pending.execution_profile(),
            )
            .await
            .map_err(replacement_open_error)?;

        let replacement_channel_id = LiveChannelId::new(&result.channel_id);
        let (stage, preparation_lease) = match self
            .stage_live_replacement_execution(
                recovery.session_id(),
                &replacement_channel_id,
                // Seeded at open covers the boundary's rows like a
                // before-open summary; a late summary keeps its lease.
                if matches!(
                    pre_open,
                    Some(crate::session_runtime::live_summary::LivePreOpenSummary::Seeded)
                ) {
                    reserved_cursor
                } else {
                    provider_seed_cursor
                },
                match pre_open {
                    Some(crate::session_runtime::live_summary::LivePreOpenSummary::Late(_)) => {
                        boundary_cursor
                    }
                    _ => None,
                },
            )
            .await
        {
            Ok(stage) => stage,
            Err(_) => {
                let binding =
                crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError::ChannelBindingFailed;
                authority
                    .unbind_channel(&replacement_channel_id, recovery.session_id())
                    .await;
                if let Err(cleanup) = self
                    .orchestrator()
                    .close_live_channel_for(
                        &self.host,
                        &replacement_channel_id,
                        Some(recovery.session_id()),
                        meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                    )
                    .await
                {
                    return Err(ExperimentalLiveContextRecoveryError::BindingCleanup {
                        binding,
                        cleanup: cleanup.to_string(),
                    });
                }
                return Err(ExperimentalLiveContextRecoveryError::Authority(binding));
            }
        };

        if let (
            Some(crate::session_runtime::live_summary::LivePreOpenSummary::Late(pregeneration)),
            Some(lease),
            Some(reserved),
        ) = (pre_open, preparation_lease, boundary_cursor)
            && let Err(error) = self
                .orchestrator()
                .start_live_context_preparation_from_pregeneration(
                    pending.as_mut(),
                    lease,
                    pregeneration,
                    reserved,
                )
                .await
        {
            self.orchestrator()
                .close_live_channel_for(
                    &self.host,
                    &replacement_channel_id,
                    Some(recovery.session_id()),
                    meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                )
                .await
                .map_err(ExperimentalLiveChannelCloseError::from)?;
            return Err(error.into());
        }

        if let Err(binding) = authority
            .register_context_recovery_for_answer(recovery.clone())
            .await
        {
            authority
                .unbind_channel(&replacement_channel_id, recovery.session_id())
                .await;
            if let Err(cleanup) = self
                .orchestrator()
                .close_live_channel_for(
                    &self.host,
                    &replacement_channel_id,
                    Some(recovery.session_id()),
                    meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                )
                .await
            {
                return Err(ExperimentalLiveContextRecoveryError::BindingCleanup {
                    binding,
                    cleanup: cleanup.to_string(),
                });
            }
            return Err(ExperimentalLiveContextRecoveryError::Authority(binding));
        }
        if let Err(binding) = pending.bind_opened(&result).await {
            authority
                .unbind_channel(&replacement_channel_id, recovery.session_id())
                .await;
            let cleanup = self
                .orchestrator()
                .close_live_channel_for(
                    &self.host,
                    &replacement_channel_id,
                    Some(recovery.session_id()),
                    meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                )
                .await
                .map(|_| ())
                .map_err(|error| error.to_string());
            return Err(ExperimentalLiveContextRecoveryError::BindingCleanup {
                binding,
                cleanup: cleanup.err().unwrap_or_default(),
            });
        }
        self.validate_bound_replacement(authority, &stage).await?;
        Ok(ExperimentalLiveReplacementRequired::CanonicalContext {
            open: result,
            canonical_seed_cursor: recovery.canonical_seed_cursor(),
            pending_receipt: stage.pending_receipt().to_string(),
        })
    }

    /// Realize generated delegation-result ambiguity recovery through the
    /// same exact close, fresh open, seed, and answer bootstrap choreography
    /// as context recovery, while retaining the distinct result authority.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn open_live_result_replacement(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        recovery: meerkat_runtime::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
    ) -> Result<ExperimentalLiveReplacementRequired, ExperimentalLiveContextRecoveryError> {
        let profile_id = authority
            .bound_execution_profile_id(recovery.closing_channel_id(), recovery.session_id())
            .await?;
        self.orchestrator()
            .close_experimental_live_channel_for_result_recovery(&self.host, authority, &recovery)
            .await?
            .ok_or(ExperimentalLiveChannelCloseError::BindingMismatch)?;

        let execution_identity = WireLiveExecutionIdentityOverrideV1 {
            version: WireLiveExecutionIdentityVersion::V1,
            profile_id,
        };
        let mut pending = authority
            .prepare_open(recovery.session_id(), &execution_identity)
            .await?;
        let (mut projection, boundary) = self
            .prepare_strict_replacement_projection(recovery.session_id(), pending.as_mut())
            .await?;
        let (pre_open, boundary_cursor) = self
            .resolve_replacement_pre_open_summary(
                recovery.session_id(),
                pending.as_mut(),
                &mut projection,
                boundary,
            )
            .await?;
        let provider_seed_cursor = projection.open_config.canonical_message_cursor();
        let reserved_cursor = boundary_cursor.unwrap_or(provider_seed_cursor);
        if reserved_cursor != recovery.canonical_seed_cursor() {
            return Err(ExperimentalLiveContextRecoveryError::SeedCursorMismatch);
        }
        let result = self
            .orchestrator()
            .open_live_channel_from_projection_for_result_recovery(
                &self.host,
                self.transport_context(),
                pending.session_factory(),
                recovery.session_id(),
                projection,
                Some(LiveOpenTransport::Webrtc),
                &recovery,
                pending.execution_profile(),
            )
            .await
            .map_err(replacement_open_error)?;

        let replacement_channel_id = LiveChannelId::new(&result.channel_id);
        let (stage, preparation_lease) = match self
            .stage_live_replacement_execution(
                recovery.session_id(),
                &replacement_channel_id,
                // Seeded at open covers the boundary's rows like a
                // before-open summary; a late summary keeps its lease.
                if matches!(
                    pre_open,
                    Some(crate::session_runtime::live_summary::LivePreOpenSummary::Seeded)
                ) {
                    reserved_cursor
                } else {
                    provider_seed_cursor
                },
                match pre_open {
                    Some(crate::session_runtime::live_summary::LivePreOpenSummary::Late(_)) => {
                        boundary_cursor
                    }
                    _ => None,
                },
            )
            .await
        {
            Ok(stage) => stage,
            Err(_) => {
                let binding =
                crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError::ChannelBindingFailed;
                authority
                    .unbind_channel(&replacement_channel_id, recovery.session_id())
                    .await;
                if let Err(cleanup) = self
                    .orchestrator()
                    .close_live_channel_for(
                        &self.host,
                        &replacement_channel_id,
                        Some(recovery.session_id()),
                        meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                    )
                    .await
                {
                    return Err(ExperimentalLiveContextRecoveryError::BindingCleanup {
                        binding,
                        cleanup: cleanup.to_string(),
                    });
                }
                return Err(ExperimentalLiveContextRecoveryError::Authority(binding));
            }
        };

        if let (
            Some(crate::session_runtime::live_summary::LivePreOpenSummary::Late(pregeneration)),
            Some(lease),
            Some(reserved),
        ) = (pre_open, preparation_lease, boundary_cursor)
            && let Err(error) = self
                .orchestrator()
                .start_live_context_preparation_from_pregeneration(
                    pending.as_mut(),
                    lease,
                    pregeneration,
                    reserved,
                )
                .await
        {
            self.orchestrator()
                .close_live_channel_for(
                    &self.host,
                    &replacement_channel_id,
                    Some(recovery.session_id()),
                    meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                )
                .await
                .map_err(ExperimentalLiveChannelCloseError::from)?;
            return Err(error.into());
        }

        if let Err(binding) = authority
            .register_result_recovery_for_answer(recovery.clone())
            .await
        {
            authority
                .unbind_channel(&replacement_channel_id, recovery.session_id())
                .await;
            if let Err(cleanup) = self
                .orchestrator()
                .close_live_channel_for(
                    &self.host,
                    &replacement_channel_id,
                    Some(recovery.session_id()),
                    meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                )
                .await
            {
                return Err(ExperimentalLiveContextRecoveryError::BindingCleanup {
                    binding,
                    cleanup: cleanup.to_string(),
                });
            }
            return Err(ExperimentalLiveContextRecoveryError::Authority(binding));
        }
        if let Err(binding) = pending.bind_opened(&result).await {
            authority
                .unbind_channel(&replacement_channel_id, recovery.session_id())
                .await;
            let cleanup = self
                .orchestrator()
                .close_live_channel_for(
                    &self.host,
                    &replacement_channel_id,
                    Some(recovery.session_id()),
                    meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                )
                .await
                .map(|_| ())
                .map_err(|error| error.to_string());
            return Err(ExperimentalLiveContextRecoveryError::BindingCleanup {
                binding,
                cleanup: cleanup.err().unwrap_or_default(),
            });
        }
        self.validate_bound_replacement(authority, &stage).await?;
        Ok(ExperimentalLiveReplacementRequired::DelegationResult {
            open: result,
            canonical_seed_cursor: recovery.canonical_seed_cursor(),
            pending_receipt: stage.pending_receipt().to_string(),
        })
    }

    /// Retire a bound strict open that its caller could not publish.
    #[cfg(feature = "openai-live")]
    pub async fn cleanup_execution_identity_publication_failure(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        session: &SessionId,
        channel: &LiveChannelId,
    ) -> Result<(), LiveChannelVerbError> {
        self.orchestrator()
            .cleanup_experimental_live_channel_after_publication_failure(
                &self.host, authority, session, channel,
            )
            .await
    }

    /// One close coordinator for ordinary and experimental channels. The
    /// exact experimental authority selects physical custody internally;
    /// surfaces never probe provider errors or retain an owner map.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn close_live_channel(
        &self,
        authority: Option<&dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider>,
        channel: &LiveChannelId,
    ) -> Result<LiveCloseStatus, ExperimentalLiveChannelCloseError> {
        self.close_live_channel_for(
            authority,
            channel,
            meerkat_core::LiveChannelCloseReason::ClientRequested,
        )
        .await
    }

    /// [`Self::close_live_channel`] naming why the channel closes (carried
    /// to the committed close's `AgentEvent::LiveChannelClosed`).
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn close_live_channel_for(
        &self,
        authority: Option<&dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider>,
        channel: &LiveChannelId,
        reason: meerkat_core::LiveChannelCloseReason,
    ) -> Result<LiveCloseStatus, ExperimentalLiveChannelCloseError> {
        if let Some(authority) = authority
            && let Some(result) = meerkat_live::traced_live_close_step(
                Some(channel),
                "close_experimental",
                self.orchestrator()
                    .close_experimental_live_channel_for(&self.host, authority, channel, reason),
            )
            .await?
        {
            return Ok(result.status);
        }
        let session = self
            .runtime_adapter
            .live_session_for_active_channel(channel)
            .await
            .ok_or(ExperimentalLiveChannelCloseError::BindingMismatch)?;
        let lifecycle_lease = meerkat_live::traced_live_close_step(
            Some(channel),
            "lifecycle_lease",
            self.runtime_adapter
                .acquire_live_open_lifecycle_lease(&session),
        )
        .await
        .map_err(|error| {
            ExperimentalLiveChannelCloseError::LifecycleAuthority(error.to_string())
        })?;
        if self
            .runtime_adapter
            .live_session_for_active_channel(channel)
            .await
            .as_ref()
            != Some(&session)
        {
            return Err(ExperimentalLiveChannelCloseError::BindingMismatch);
        }
        let result = meerkat_live::traced_live_close_step(
            Some(channel),
            "close_verb",
            self.orchestrator()
                .close_live_channel(&self.host, channel, Some(&session)),
        )
        .await?;
        self.runtime_adapter
            .retire_live_assistant_output_handles(&session, channel);
        if let Some(authority) = authority {
            meerkat_live::traced_live_close_step(
                Some(channel),
                "unbind_channel",
                authority.unbind_channel(channel, &session),
            )
            .await;
        }
        drop(lifecycle_lease);
        Ok(result.status)
    }

    /// Strict close from an exact pending handle.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn close_experimental_live_pending_channel(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        channel_id: &LiveChannelId,
        pending_receipt: &str,
    ) -> Result<LiveCloseStatus, ExperimentalLiveChannelCloseError> {
        self.close_experimental_live_channel_with_receipt(
            authority,
            channel_id,
            &meerkat_runtime::meerkat_machine::LiveChannelCloseReceipt::Pending(
                pending_receipt.to_string(),
            ),
        )
        .await
    }

    /// Strict close from an exact active handle.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn close_experimental_live_active_channel(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
    ) -> Result<LiveCloseStatus, ExperimentalLiveChannelCloseError> {
        self.close_experimental_live_channel_with_receipt(
            authority,
            channel_id,
            &meerkat_runtime::meerkat_machine::LiveChannelCloseReceipt::Activation(
                activation_receipt.to_string(),
            ),
        )
        .await
    }

    /// Judge the client's raw decoded-audio counters for the output the
    /// runtime requested media health for (the channel's first assistant
    /// output; `live/media_health`). A media fault closes the channel through
    /// the strict active close before the verdict returns.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    pub async fn report_experimental_live_media_health(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        channel_id: &LiveChannelId,
        activation_receipt: &str,
        report: &meerkat_contracts::LiveMediaHealthParams,
    ) -> Result<meerkat_contracts::LiveMediaHealthResult, ExperimentalLiveMediaHealthError> {
        if report.channel_id != channel_id.as_str() {
            return Err(ExperimentalLiveMediaHealthError::Refused(
                "the report names another channel".to_string(),
            ));
        }
        let session_id = self
            .experimental_live_session_for_channel(channel_id)
            .await
            .map_err(|error| ExperimentalLiveMediaHealthError::Refused(error.to_string()))?;
        let judgement = self
            .runtime_adapter
            .observe_live_media_health(
                &session_id,
                channel_id,
                &report.output_id,
                report.decoded_frames,
                report.audible_frames,
                live_media_health_rms_micros(report.max_rms),
            )
            .await
            .map_err(|error| ExperimentalLiveMediaHealthError::Refused(error.to_string()))?;
        if !judgement.media_faulted() {
            return Ok(meerkat_contracts::LiveMediaHealthResult {
                verdict: meerkat_contracts::LiveMediaHealthVerdict::Audible,
                reopen_recommended: false,
            });
        }
        tracing::warn!(
            %session_id,
            channel = %channel_id,
            decoded_frames = report.decoded_frames,
            audible_frames = report.audible_frames,
            reopen_recommended = judgement.reopen_recommended(),
            "the channel's first assistant output decoded silent; closing it on a media fault"
        );
        // The committed close reports `LiveChannelClosed` (reason
        // `media_fault`) on the session event stream through the runtime's
        // close publisher.
        self.close_experimental_live_active_channel(authority, channel_id, activation_receipt)
            .await?;
        Ok(meerkat_contracts::LiveMediaHealthResult {
            verdict: meerkat_contracts::LiveMediaHealthVerdict::MediaFault,
            reopen_recommended: judgement.reopen_recommended(),
        })
    }

    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    async fn close_experimental_live_channel_with_receipt(
        &self,
        authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
        channel_id: &LiveChannelId,
        receipt: &meerkat_runtime::meerkat_machine::LiveChannelCloseReceipt,
    ) -> Result<LiveCloseStatus, ExperimentalLiveChannelCloseError> {
        let session_id = self
            .experimental_live_session_for_channel(channel_id)
            .await
            .map_err(|error| {
                ExperimentalLiveChannelCloseError::LifecycleAuthority(error.to_string())
            })?;
        let validated = async {
            match receipt {
                meerkat_runtime::meerkat_machine::LiveChannelCloseReceipt::Pending(value) => {
                    self.runtime_adapter
                        .validate_live_channel_custody_by_pending_receipt(
                            &session_id,
                            channel_id,
                            value,
                        )
                        .await
                }
                meerkat_runtime::meerkat_machine::LiveChannelCloseReceipt::Activation(value) => {
                    self.runtime_adapter
                        .validate_live_channel_custody_by_activation_receipt(
                            &session_id,
                            channel_id,
                            value,
                        )
                        .await
                }
            }
        };
        meerkat_live::traced_live_close_step(Some(channel_id), "validate_close_custody", validated)
            .await
            .map_err(|error| {
                ExperimentalLiveChannelCloseError::LifecycleAuthority(error.to_string())
            })?;
        let close_custody = meerkat_live::traced_live_close_step(
            Some(channel_id),
            "revoke_close_custody",
            self.runtime_adapter.revoke_live_channel_close_custody(
                &session_id,
                channel_id,
                receipt,
            ),
        )
        .await
        .map_err(|error| {
            ExperimentalLiveChannelCloseError::LifecycleAuthority(error.to_string())
        })?;
        if close_custody.session_id() != &session_id || close_custody.channel_id() != channel_id {
            return Err(ExperimentalLiveChannelCloseError::LifecycleAuthority(
                "generated close custody did not match the exact channel binding".to_string(),
            ));
        }
        for recovery_channel in close_custody.recovery_channel_ids() {
            if self
                .runtime_adapter
                .live_session_for_active_channel(recovery_channel)
                .await
                .as_ref()
                == Some(&session_id)
            {
                self.close_live_channel(Some(authority), recovery_channel)
                    .await?;
            }
        }
        if close_custody.already_closed() {
            self.service
                .release_live_projection_turn_boundary_waiters(&session_id, channel_id);
            let physical = meerkat_live::traced_live_close_step(
                Some(channel_id),
                "physical_close_already_closed",
                authority.close_physical_if_bound_with(
                    channel_id,
                    &session_id,
                    crate::experimental_gpt_live::ExperimentalLiveCloseConvergence::WithinBound,
                ),
            )
            .await
            .map_err(ExperimentalLiveChannelCloseError::PhysicalAuthority)?;
            meerkat_live::traced_live_close_step(
                Some(channel_id),
                "report_terminal",
                physical.report_terminal(&self.host, &session_id, channel_id),
            )
            .await
            .map_err(ExperimentalLiveChannelCloseError::TerminalProjection)?;
            meerkat_live::traced_live_close_step(
                Some(channel_id),
                "unbind_channel",
                authority.unbind_channel(channel_id, &session_id),
            )
            .await;
            return Ok(LiveCloseStatus::Closed);
        }
        meerkat_live::traced_live_close_step(
            Some(channel_id),
            "close_live_channel",
            self.close_live_channel(Some(authority), channel_id),
        )
        .await
    }
}

#[async_trait]
impl<B: SessionAgentBuilder + 'static> MemberLiveHost for ServiceMemberLiveHost<B> {
    async fn open(
        &self,
        session: &SessionId,
        turning_mode: Option<RealtimeTurningMode>,
        transport: Option<LiveOpenTransport>,
    ) -> Result<LiveOpenResult, MemberLiveError> {
        self.refuse_unserved_webrtc(transport)?;
        // ADJ-P6B-3: the member-side open runs under its OWN ceiling,
        // strictly inside the controlling bridge deadline, so the member
        // fails closed and replies typed BEFORE the caller times out. On
        // abort, any partially installed binding is evicted through the
        // shared fail-closed cleanup.
        let orchestrator = self.orchestrator();
        let opened = tokio::time::timeout(
            MEMBER_LIVE_OPEN_CEILING,
            orchestrator.open_live_channel(
                &self.host,
                self.transport_context(),
                Some(self.session_factory.as_ref()),
                session,
                turning_mode,
                transport,
            ),
        )
        .await;
        match opened {
            Ok(result) => result.map_err(member_live_error_from_open),
            Err(_elapsed) => {
                if let Some(channel_id) = self
                    .runtime_adapter
                    .live_active_channel_for_session(session)
                    .await
                {
                    self.orchestrator()
                        .close_live_channel_after_open_failure(&self.host, session, &channel_id)
                        .await;
                }
                Err(MemberLiveError::Unavailable {
                    reason: format!(
                        "live open exceeded the member ceiling of {}s and was aborted fail-closed",
                        MEMBER_LIVE_OPEN_CEILING.as_secs()
                    ),
                })
            }
        }
    }

    /// The strict open behind a session-scoped `live/open` with an
    /// execution identity, through the authority this host was composed
    /// with ([`ServiceMemberLiveHost::with_execution_identity_authority`]),
    /// under the member open ceiling.
    #[cfg(feature = "openai-live")]
    async fn open_with_execution_identity(
        &self,
        session: &SessionId,
        execution_identity: &WireLiveExecutionIdentityOverrideV1,
        turning_mode: Option<RealtimeTurningMode>,
        transport: Option<LiveOpenTransport>,
    ) -> Result<MemberLiveExecutionOpen, MemberLiveError> {
        let Some(authority) = self.execution_identity_authority.as_deref() else {
            return Err(MemberLiveError::Unavailable {
                reason: "this member live host serves no channel-scoped execution identity"
                    .to_string(),
            });
        };
        self.refuse_unserved_webrtc(transport)?;
        // The inherent strict open of the same name; this trait method wraps
        // it.
        let opened = tokio::time::timeout(
            MEMBER_LIVE_OPEN_CEILING,
            Self::open_with_execution_identity(
                self,
                authority,
                session,
                execution_identity,
                turning_mode,
                None,
                transport,
            ),
        )
        .await;
        match opened {
            Ok(Ok(pending)) => {
                let session_id = pending.session_id().clone();
                let pending_receipt = pending.pending_receipt().to_string();
                Ok(MemberLiveExecutionOpen::new(
                    pending.into_open(),
                    session_id,
                    pending_receipt,
                ))
            }
            Ok(Err(error)) => Err(member_live_error_from_execution_open(error, transport)),
            Err(_elapsed) => {
                // An aborted strict open is retired as an unpublished one is:
                // the authority's binding first, then the channel.
                if let Some(channel_id) = self
                    .runtime_adapter
                    .live_active_channel_for_session(session)
                    .await
                    && let Err(error) = self
                        .cleanup_execution_identity_publication_failure(
                            authority,
                            session,
                            &channel_id,
                        )
                        .await
                {
                    tracing::warn!(
                        %error,
                        channel = %channel_id,
                        "aborted member execution-identity open left its channel for reconciliation"
                    );
                }
                Err(MemberLiveError::Unavailable {
                    reason: format!(
                        "live open exceeded the member ceiling of {}s and was aborted fail-closed",
                        MEMBER_LIVE_OPEN_CEILING.as_secs()
                    ),
                })
            }
        }
    }

    async fn close(
        &self,
        session: &SessionId,
        channel_id: &str,
    ) -> Result<LiveCloseStatus, MemberLiveError> {
        let channel = LiveChannelId::new(channel_id);
        #[cfg(feature = "live-webrtc")]
        if let Some(webrtc_state) = self.webrtc_state.as_ref() {
            webrtc_state
                .close_peer_checked(&channel)
                .await
                .map_err(|error| MemberLiveError::Unavailable {
                    reason: format!(
                        "WebRTC physical cleanup failed for live channel '{channel_id}': {error}"
                    ),
                })?;
        }
        self.orchestrator()
            .close_live_channel(&self.host, &channel, Some(session))
            .await
            .map(|result| result.status)
            .map_err(member_live_error_from_verb)
    }

    /// A channel of `session` opened under a channel-scoped execution
    /// identity closes through this host's execution-identity authority, as
    /// a strict `live/close` closes one; any other channel closes as
    /// [`MemberLiveHost::close`] closes it.
    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    async fn close_explicit(
        &self,
        session: &SessionId,
        channel_id: &str,
    ) -> Result<LiveCloseStatus, MemberLiveError> {
        let channel = LiveChannelId::new(channel_id);
        if let Some(authority) = self.execution_identity_authority.as_deref()
            && self
                .runtime_adapter
                .live_session_for_status_channel(&channel)
                .await
                .as_ref()
                == Some(session)
            && matches!(
                self.runtime_adapter
                    .live_execution_channel_phase(session, &channel)
                    .await,
                Ok(Some(_))
            )
        {
            return self
                .close_live_channel(Some(authority), &channel)
                .await
                .map_err(member_live_error_from_execution_close);
        }
        MemberLiveHost::close(self, session, channel_id).await
    }

    async fn status(
        &self,
        session: &SessionId,
        channel_id: Option<String>,
    ) -> Result<MemberLiveStatus, MemberLiveError> {
        // ADJ-P6B-2: absent channel ⇒ resolve the member's active channel
        // (the reply-loss discovery primitive); none active ⇒ typed
        // ChannelNotFound — an honest "nothing to reconcile".
        let channel = match channel_id {
            Some(channel_id) => LiveChannelId::new(channel_id),
            None => self
                .runtime_adapter
                .live_active_channel_for_session(session)
                .await
                .ok_or(MemberLiveError::ChannelNotFound)?,
        };
        let status = self
            .orchestrator()
            .live_channel_status(&self.host, &channel, Some(session))
            .await
            .map_err(member_live_error_from_verb)?;
        Ok(MemberLiveStatus {
            channel_id: channel.to_string(),
            status,
        })
    }

    async fn control(
        &self,
        session: &SessionId,
        channel_id: &str,
        verb: BridgeLiveControlVerb,
    ) -> Result<BridgeLiveControlOutcome, MemberLiveError> {
        let channel = LiveChannelId::new(channel_id);
        self.orchestrator()
            .control_live_channel(
                &self.host,
                self.transport_context(),
                &channel,
                Some(session),
                verb,
            )
            .await
            .map_err(member_live_error_from_verb)
    }
}

/// Exhaustive projection of a member open under a channel-scoped execution
/// identity onto the member live vocabulary: the open's own failures project
/// as a stock open's do, and an authority refusal is the host's `Unavailable`
/// with the authority's sanitized reason.
#[cfg(feature = "openai-live")]
fn member_live_error_from_execution_open(
    error: ExperimentalLiveChannelOpenError,
    transport: Option<LiveOpenTransport>,
) -> MemberLiveError {
    match error {
        ExperimentalLiveChannelOpenError::InvalidTransport => {
            MemberLiveError::TransportUnsupported {
                requested: match transport {
                    Some(LiveOpenTransport::Websocket) => "websocket",
                    Some(LiveOpenTransport::Webrtc) => "webrtc",
                    Some(_) => "unknown",
                    None => "default",
                }
                .to_string(),
            }
        }
        ExperimentalLiveChannelOpenError::Open(error) => member_live_error_from_open(error),
        ExperimentalLiveChannelOpenError::Authority(
            error @ ExperimentalLiveOpenAuthorityError::ChannelBindingFailed,
        ) => MemberLiveError::Internal {
            reason: error.to_string(),
        },
        ExperimentalLiveChannelOpenError::Authority(
            error @ (ExperimentalLiveOpenAuthorityError::Unavailable
            | ExperimentalLiveOpenAuthorityError::AccessDenied
            | ExperimentalLiveOpenAuthorityError::DurableTargetUnavailable
            | ExperimentalLiveOpenAuthorityError::MemberIneligible
            | ExperimentalLiveOpenAuthorityError::InvalidExecutionIdentity
            | ExperimentalLiveOpenAuthorityError::BindingUseDenied
            | ExperimentalLiveOpenAuthorityError::AdmissionFailed),
        ) => MemberLiveError::Unavailable {
            reason: error.to_string(),
        },
        // Another open still holds the open-projection admission: transient,
        // as for a stock open.
        error @ ExperimentalLiveChannelOpenError::Projection(
            RealtimeSessionOpenProjectionError::Backpressured,
        ) => MemberLiveError::Unavailable {
            reason: error.to_string(),
        },
        error @ (ExperimentalLiveChannelOpenError::Summary(_)
        | ExperimentalLiveChannelOpenError::ExecutionProfile(_)) => MemberLiveError::Unavailable {
            reason: error.to_string(),
        },
        error @ (ExperimentalLiveChannelOpenError::Projection(_)
        | ExperimentalLiveChannelOpenError::BindingCleanup { .. }) => MemberLiveError::Internal {
            reason: error.to_string(),
        },
    }
}

/// Exhaustive projection of an execution-identity channel's close onto the
/// member live vocabulary.
#[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
fn member_live_error_from_execution_close(
    error: ExperimentalLiveChannelCloseError,
) -> MemberLiveError {
    match error {
        ExperimentalLiveChannelCloseError::BindingMismatch => MemberLiveError::ChannelNotFound,
        ExperimentalLiveChannelCloseError::Semantic(error) => member_live_error_from_verb(error),
        error @ (ExperimentalLiveChannelCloseError::LifecycleAuthority(_)
        | ExperimentalLiveChannelCloseError::PhysicalAuthority(_)) => {
            MemberLiveError::Unavailable {
                reason: error.to_string(),
            }
        }
        error @ ExperimentalLiveChannelCloseError::TerminalProjection(_) => {
            MemberLiveError::Internal {
                reason: error.to_string(),
            }
        }
    }
}

/// Exhaustive `LiveOpenError → MemberLiveError` projection (the §16.6
/// cause table's member column; DEC-P6B-L3/L4). NO wildcard arm: a new
/// pipeline variant forces this surface to decide.
#[must_use]
pub fn member_live_error_from_open(error: LiveOpenError) -> MemberLiveError {
    use crate::session_runtime::errors::LiveOpenPrecheckError;

    match error {
        LiveOpenError::SessionNotFound { .. } => MemberLiveError::Unavailable {
            reason: error.to_string(),
        },
        // DEC-P6B-L4 (§16.6 erratum): #302 fires BEFORE the provider is
        // resolved (S2 < S4) — fabricating a provider string for
        // `LiveAdapterUnavailable` would be folklore. On the member host
        // the state is composition-impossible anyway; the typed truth is
        // "no live transport".
        LiveOpenError::RealtimeFactoryMissing => MemberLiveError::TransportUnavailable,
        LiveOpenError::NoTransportConfigured | LiveOpenError::WebsocketNotConfigured => {
            MemberLiveError::TransportUnavailable
        }
        LiveOpenError::AdmissionRejectedAlreadyBound { .. } => MemberLiveError::ChannelAlreadyBound,
        LiveOpenError::AdmissionRejectedLifecycleClosed => MemberLiveError::Unavailable {
            reason: "session lifecycle is closed to live channel admission".to_string(),
        },
        LiveOpenError::Precheck(LiveOpenPrecheckError::ModelNotRealtime { model, provider }) => {
            MemberLiveError::ModelNotRealtime {
                model,
                provider: provider.to_string(),
            }
        }
        LiveOpenError::Precheck(LiveOpenPrecheckError::ProviderHasNoLiveAdapter { provider }) => {
            MemberLiveError::AdapterUnavailable {
                provider: provider.to_string(),
            }
        }
        LiveOpenError::ProviderUnsupportedByFactory { provider } => {
            MemberLiveError::AdapterUnavailable {
                provider: provider.to_string(),
            }
        }
        LiveOpenError::WebrtcNotConfigured | LiveOpenError::WebrtcNotCompiled => {
            MemberLiveError::TransportUnsupported {
                requested: "webrtc".to_string(),
            }
        }
        LiveOpenError::UnsupportedTransport => MemberLiveError::TransportUnsupported {
            requested: "unknown".to_string(),
        },
        // Another open on the host still holds the open-projection admission:
        // transient, and the same open succeeds on a later retry.
        LiveOpenError::OpenConfig(RealtimeSessionOpenProjectionError::Backpressured) => {
            MemberLiveError::Unavailable {
                reason: error.to_string(),
            }
        }
        error @ (LiveOpenError::SessionStateFault(_)
        | LiveOpenError::OpenConfig(_)
        | LiveOpenError::AdmissionAuthority(_)
        | LiveOpenError::AdmissionRejectedChannelCollision { .. }
        | LiveOpenError::AdmissionRejectedRevokedChannel { .. }
        | LiveOpenError::AdmissionRejectedNoReason
        | LiveOpenError::ExecutionProfileAdmission(_)
        | LiveOpenError::MissingHostHandoff
        | LiveOpenError::HostOpenSessionAlreadyBound { .. }
        | LiveOpenError::HostOpen(_)
        | LiveOpenError::Precheck(LiveOpenPrecheckError::SessionLookup { .. })
        | LiveOpenError::AdapterOpen(_)
        | LiveOpenError::AdapterAttach(_)
        | LiveOpenError::Ingress(_)
        | LiveOpenError::TokenMint(_)
        | LiveOpenError::AudioPolicyMissing
        | LiveOpenError::AudioFormatUnmappable { .. }
        | LiveOpenError::WebrtcClock(_)
        | LiveOpenError::WebrtcTokenMint(_)) => MemberLiveError::Internal {
            reason: error.to_string(),
        },
    }
}

/// Exhaustive `LiveChannelVerbError → MemberLiveError` projection
/// (DEC-P6B-L3 §3 verb table). Unbound channels and pin mismatches are the
/// typed `ChannelNotFound` (a channel of another member is unaddressable
/// through this member's lane); host not-found/not-ready classes degrade
/// `Unavailable`; everything else is `Internal`.
#[must_use]
pub fn member_live_error_from_verb(error: LiveChannelVerbError) -> MemberLiveError {
    use meerkat_runtime::meerkat_machine::dsl::{
        LiveChannelRequestRejectionReason, LiveCommandRejectionReason,
    };

    match error {
        LiveChannelVerbError::UnboundCommand { .. }
        | LiveChannelVerbError::UnboundRequest { .. }
        | LiveChannelVerbError::SessionPinMismatch { .. } => MemberLiveError::ChannelNotFound,
        LiveChannelVerbError::CommandRejected {
            authority, detail, ..
        } => match authority.rejection {
            LiveCommandRejectionReason::ChannelNotFound
            | LiveCommandRejectionReason::NoAdapter
            | LiveCommandRejectionReason::ChannelNotReady => {
                MemberLiveError::Unavailable { reason: detail }
            }
            LiveCommandRejectionReason::UnsupportedCommand
            | LiveCommandRejectionReason::AdapterError
            | LiveCommandRejectionReason::InternalHostError => {
                MemberLiveError::Internal { reason: detail }
            }
        },
        LiveChannelVerbError::RequestRejected {
            authority, detail, ..
        } => {
            let reason = detail.unwrap_or_else(|| "live channel request rejected".to_string());
            match authority.rejection {
                LiveChannelRequestRejectionReason::ChannelNotFound
                | LiveChannelRequestRejectionReason::NoAdapter => {
                    MemberLiveError::Unavailable { reason }
                }
                LiveChannelRequestRejectionReason::InvalidToken
                | LiveChannelRequestRejectionReason::InvalidPayload
                | LiveChannelRequestRejectionReason::WebrtcAnswerError
                | LiveChannelRequestRejectionReason::InternalHostError => {
                    MemberLiveError::Internal { reason }
                }
            }
        }
        error @ LiveChannelVerbError::CloseSettlementBusy { .. } => MemberLiveError::Unavailable {
            reason: error.to_string(),
        },
        error @ (LiveChannelVerbError::RejectionAuthorityFailed { .. }
        | LiveChannelVerbError::ResultAuthority { .. }
        | LiveChannelVerbError::CommitOmitted
        | LiveChannelVerbError::HostCommit { .. }
        | LiveChannelVerbError::ResultProjection { .. }
        | LiveChannelVerbError::RefreshConfig(_)) => MemberLiveError::Internal {
            reason: error.to_string(),
        },
    }
}

/// Live tool dispatch over the canonical service seam (DEC-P6B-L11): the
/// member host installs this on its `LiveAdapterHost` so live tool calls
/// raised mid-turn dispatch into the owning session's dispatcher —
/// identical semantics to `rkat-rpc`'s `RuntimeLiveToolDispatcher` (two
/// one-line adapters over ONE service method, no dual semantics).
pub struct ServiceLiveToolDispatcher {
    service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
}

impl ServiceLiveToolDispatcher {
    #[must_use]
    pub fn new(service: Arc<PersistentSessionService<FactoryAgentBuilder>>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl meerkat_live::LiveToolDispatcher for ServiceLiveToolDispatcher {
    async fn dispatch_live_tool_call(
        &self,
        session_id: &SessionId,
        call: meerkat_core::ToolCall,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_live::LiveToolDispatchError> {
        self.service
            .dispatch_external_tool_call_with_timeout_policy(
                session_id,
                call,
                meerkat_core::ToolDispatchTimeoutPolicy::Disabled,
            )
            .await
            .map_err(|err| meerkat_live::LiveToolDispatchError::from_session_error(session_id, err))
    }
}

#[cfg(all(test, feature = "live-webrtc", feature = "openai-live"))]
mod mirror_channels_tests {
    use super::*;

    struct NoBinderOpenAuthority;

    #[async_trait]
    impl crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider for NoBinderOpenAuthority {
        async fn prepare_open(
            &self,
            _canonical_session_id: &SessionId,
            _execution_identity: &meerkat_contracts::WireLiveExecutionIdentityOverrideV1,
        ) -> Result<
            Box<dyn crate::experimental_gpt_live::ExperimentalLivePendingOpen>,
            crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError,
        > {
            Err(crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError::Unavailable)
        }

        async fn unbind_channel(
            &self,
            _channel_id: &LiveChannelId,
            _canonical_session_id: &SessionId,
        ) {
        }

        async fn close_physical_if_bound(
            &self,
            _channel_id: &LiveChannelId,
            _canonical_session_id: &SessionId,
        ) -> Result<
            crate::experimental_gpt_live::ExperimentalLivePhysicalClose,
            crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError,
        > {
            Ok(crate::experimental_gpt_live::ExperimentalLivePhysicalClose::NotBound)
        }
    }

    fn replacement_open_result(channel_id: &str) -> meerkat_contracts::LiveOpenResult {
        serde_json::from_value(serde_json::json!({
            "channel_id": channel_id,
            "transport": {
                "transport": "webrtc",
                "token": "fresh-token",
                "answer_method": "live/webrtc/answer"
            },
            "capabilities": {
                "audio_in": true,
                "audio_out": true,
                "text_in": true,
                "text_out": true,
                "image_in": false,
                "video_in": false,
                "transcript_supported": true,
                "barge_in_supported": true,
                "provider_native_resume": false
            },
            "continuity": {"mode": "transcript_only"}
        }))
        .expect("replacement open result")
    }

    #[tokio::test]
    async fn mirror_channels_keep_the_exact_authority_through_recovery_and_replacement() {
        let channels = MirrorChannels::default();
        let console: MirrorAuthority = Arc::new(NoBinderOpenAuthority);
        let peer: MirrorAuthority = Arc::new(NoBinderOpenAuthority);
        let session = SessionId::new();
        let original = (session.clone(), LiveChannelId::new("external"));
        let other = (session.clone(), LiveChannelId::new("console"));
        for (key, owner) in [(&original, &peer), (&other, &console)] {
            channels.controls.lock().await.insert(
                key.clone(),
                MirrorChannel {
                    authority: Arc::clone(owner),
                    control: None,
                },
            );
        }
        channels.release_control(&original, &peer).await;
        let recovered = channels
            .recovery_owner(&original)
            .await
            .expect("original registration survives transport shutdown");
        assert!(Arc::ptr_eq(&recovered, &peer));
        assert!(Arc::ptr_eq(
            &channels
                .recovery_owner(&other)
                .await
                .expect("Console registration"),
            &console
        ));
        assert!(
            channels
                .recovery_owner(&(SessionId::new(), original.1.clone()))
                .await
                .is_err()
        );
        channels.controls.lock().await.remove(&original);
        assert!(channels.recovery_owner(&original).await.is_err());
        let replacement = ExperimentalLiveReplacementRequired::CanonicalContext {
            open: replacement_open_result("new-external"),
            canonical_seed_cursor: 14,
            pending_receipt: "external-receipt".to_string(),
        };
        channels
            .replacements
            .lock()
            .await
            .insert(session.clone(), (recovered, replacement.clone()));
        assert!(channels.pending_for(&session, &console).await.is_none());
        assert_eq!(
            channels.pending_for(&session, &peer).await,
            Some(replacement)
        );
    }
}

#[cfg(all(test, feature = "live-webrtc", feature = "openai-live"))]
mod pump_retirement_classification_tests {
    use super::*;
    use crate::experimental_gpt_live::ExperimentalLivePumpRetirementError;

    #[test]
    fn a_close_executing_on_the_channel_makes_the_failure_in_flight() {
        let runtime = MeerkatMachine::ephemeral();
        let channel = LiveChannelId::new("pump-retirement-in-flight");
        let outer = runtime.begin_live_channel_close(&channel);
        let nested = runtime.begin_live_channel_close(&channel);
        assert!(matches!(
            classify_pump_retirement_failure(
                &runtime,
                &channel,
                ExperimentalLiveChannelCloseError::BindingMismatch,
            ),
            ExperimentalLivePumpRetirementError::CloseInFlight(_)
        ));
        drop(nested);
        assert!(
            runtime.live_channel_close_in_flight(&channel),
            "a nested close path ending does not end the outer close"
        );
        drop(outer);
        assert!(!runtime.live_channel_close_in_flight(&channel));
        assert!(matches!(
            classify_pump_retirement_failure(
                &runtime,
                &channel,
                ExperimentalLiveChannelCloseError::BindingMismatch,
            ),
            ExperimentalLivePumpRetirementError::Permanent(_)
        ));
    }

    #[test]
    fn a_busy_terminal_projection_is_session_busy_and_other_failures_are_permanent() {
        let runtime = MeerkatMachine::ephemeral();
        let channel = LiveChannelId::new("pump-retirement-kinds");
        assert!(matches!(
            classify_pump_retirement_failure(
                &runtime,
                &channel,
                ExperimentalLiveChannelCloseError::TerminalProjection(
                    meerkat_live::LiveAdapterHostError::ProjectionError(
                        meerkat_live::LiveProjectionError::SessionBusy(SessionId::new()),
                    ),
                ),
            ),
            ExperimentalLivePumpRetirementError::SessionBusy(_)
        ));
        assert!(matches!(
            classify_pump_retirement_failure(
                &runtime,
                &channel,
                ExperimentalLiveChannelCloseError::LifecycleAuthority(
                    "string-only lifecycle failure".to_string(),
                ),
            ),
            ExperimentalLivePumpRetirementError::Permanent(_)
        ));
    }

    #[tokio::test]
    async fn a_close_ending_wakes_waiters_registered_before_it_ended() {
        let runtime = MeerkatMachine::ephemeral();
        let channel = LiveChannelId::new("pump-retirement-close-ended");
        let close = runtime.begin_live_channel_close(&channel);
        let ended = runtime.live_channel_close_ended();
        tokio::pin!(ended);
        ended.as_mut().enable();
        assert!(futures::poll!(ended.as_mut()).is_pending());
        drop(close);
        assert!(futures::poll!(ended.as_mut()).is_ready());
    }
}

#[cfg(all(test, feature = "live-webrtc", feature = "openai-live"))]
mod replacement_open_error_tests {
    use super::{ExperimentalLiveContextRecoveryError, replacement_open_error};
    use crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError;
    use crate::session_runtime::errors::{LiveExecutionProfileAdmissionError, LiveOpenError};
    use meerkat_runtime::RuntimeDriverError;

    fn synthetic(reason: &str) -> RuntimeDriverError {
        RuntimeDriverError::ValidationFailed {
            reason: reason.to_string(),
        }
    }

    #[test]
    fn a_failed_abandonment_after_a_refused_profile_is_a_binding_cleanup_failure() {
        let refused = replacement_open_error(LiveOpenError::ExecutionProfileAdmission(
            LiveExecutionProfileAdmissionError::Refused(synthetic("synthetic profile refusal")),
        ));
        assert!(
            matches!(
                &refused,
                ExperimentalLiveContextRecoveryError::Authority(
                    ExperimentalLiveOpenAuthorityError::ChannelBindingFailed
                )
            ),
            "an abandoned admission is a binding failure: {refused:?}"
        );

        let unabandoned = replacement_open_error(LiveOpenError::ExecutionProfileAdmission(
            LiveExecutionProfileAdmissionError::AbandonmentFailed {
                refusal: synthetic("synthetic profile refusal"),
                abandonment: synthetic("synthetic abandonment failure"),
            },
        ));
        assert!(
            matches!(
                &unabandoned,
                ExperimentalLiveContextRecoveryError::BindingCleanup {
                    binding: ExperimentalLiveOpenAuthorityError::ChannelBindingFailed,
                    cleanup,
                } if cleanup.contains("synthetic abandonment failure")
            ),
            "a failed abandonment is reported, never claimed done: {unabandoned:?}"
        );
    }
}
