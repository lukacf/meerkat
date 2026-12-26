//! Live-channel orchestration.
//!
//! Populated by W2-A. Hosts the surface-agnostic helper free functions
//! that build live projection snapshots and decide when a live channel
//! needs a forced close vs in-place refresh. Canonical `Message::System` rows
//! remain ordinary ordered seed messages and are never flattened into
//! provider session instructions.
//!
//! Gated by the `live` feature on the `meerkat` facade so surfaces
//! that don't ship a live channel (CLI today, MCP-server, embedded
//! examples) don't pull in the `meerkat-live` dependency.
//!
//! The load-bearing open, recovery, staged-materialization, configuration, and
//! propagation methods are owned by `LiveOrchestrator<'a>`. RPC supplies its
//! surface-specific adapters and policy inputs instead of reimplementing the
//! lifecycle orchestration.
//!
//! Since phase 6b (DL4, ADJ-P6B-5) `LiveOrchestrator` IS the single
//! live pipeline home: the full open sequencing (S1-S12, including the
//! fail-closed `close_live_channel_after_open_failure` cleanup), the
//! channel verbs (close/status/control/send_input), and the session-pin
//! discipline all live here. `rkat-rpc` drives it through thin
//! `SessionRuntime` delegates (frozen wire strings); the member host
//! drives the identical pipeline through
//! `meerkat::surface::ServiceMemberLiveHost` implementing
//! `meerkat_runtime::member_live::MemberLiveHost`. Per-call transport
//! inputs (WS state, advertised base URL, cfg'd webrtc) ride
//! `LiveTransportContext`; the machine admission and token authorities
//! remain the owning session's `MeerkatMachine` — one pipeline, one
//! admission path, two surfaces.
//!
//! The free functions below only depend on `meerkat-llm-core`,
//! `meerkat-core`, and the model catalog — they do NOT import
//! `meerkat-live`, so they compile unconditionally; everything consuming
//! `LiveAdapterHost` sits behind the `live` feature gate.

use meerkat_core::service::SessionError;
use meerkat_core::types::{Message, SessionId};
use meerkat_core::{Session, SessionLlmIdentity, SessionToolVisibilityState};
use meerkat_llm_core::realtime_session::RealtimeSessionOpenConfig;
use std::num::NonZeroUsize;

use crate::session_runtime::errors::LiveOpenPrecheckError;

/// How long a requested closure may go unsettled before the owner retires the
/// transport locally: counted from an accepted `session.close` that the
/// provider never confirms, and also from the first close request when the
/// provider never accepts one (the remote side already hung up). One close
/// request observes the drain for this whole bound, so a channel whose
/// remote is gone converges on its first request instead of failing every
/// retry with the same unavailable error. Recovery-driven closes keep the
/// binding for retry so a slow but progressing drain can settle.
///
/// It stays below the mob's 15 s member live close timeout, so a mob close
/// of a channel whose provider never confirms converges on its first
/// request instead of timing out.
///
/// Lives here, outside the provider-gated experimental module, because the
/// close verb applies it on every feature set.
pub const LIVE_CLOSE_CONFIRMATION_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// How long an accepted playback terminal (a truncation or completion the
/// adapter queued for the provider) may wait for its settlement. The
/// settlement resolves when the provider's acknowledging observation crosses
/// the projection sink and SessionDocument terminal authority, when the
/// channel closes, when its playback waiters are failed, or when the pump
/// terminates. It can wait forever only if a connected provider never sends
/// that observation, so this is a failure bound on the provider, not a pacing
/// timer. Past it the terminal is treated as ambiguous: the exact target is
/// retained for projection-owner retry and the channel closes with
/// `LiveChannelCloseReason::Error`.
pub const LIVE_PLAYBACK_TERMINAL_SETTLEMENT_BOUND: std::time::Duration =
    std::time::Duration::from_secs(30);

/// The hang guard of one deferred close-time playback settlement: how long it
/// may wait, in total, for the member's turn-finalization boundary and for
/// that turn's commit to land. A member turn is bounded by its own tool
/// round; ten minutes covers the longest ordinary turn. Past it the
/// settlement is given up with a warning and the deferral stays recorded on
/// the closed channel. This is a failure bound, not a pacing timer: retries
/// are driven by `PersistentSessionService::live_authority_advanced`.
pub const LIVE_CLOSE_DEFERRED_SETTLEMENT_BOUND: std::time::Duration =
    std::time::Duration::from_mins(10);

#[cfg(feature = "openai-live")]
use crate::session_runtime::live_summary;

/// Apply the B19 (realtime-capability) gate to a resolved LLM identity.
/// Shared between the staged-session and live-session branches of
/// `precheck_live_open` so both paths enforce identical catalog capability
/// contracts. B18 (provider has a wired live adapter) is owned by the concrete
/// realtime factory at the live-open surface because the factory mints the
/// adapter.
pub fn precheck_identity(identity: &SessionLlmIdentity) -> Result<(), LiveOpenPrecheckError> {
    let realtime_capable = meerkat_models::capabilities_for(identity.provider, &identity.model)
        .map(|caps| caps.realtime)
        .unwrap_or(false);
    apply_precheck_gates(identity.provider, &identity.model, realtime_capable)
}

/// Pure B19 helper: model realtime capability is catalog-owned. Provider
/// adapter support is deliberately not checked here; the
/// [`RealtimeSessionFactory`](meerkat_llm_core::realtime_session::RealtimeSessionFactory)
/// support predicate owns that fact.
pub fn apply_precheck_gates(
    provider: meerkat_core::Provider,
    model: &str,
    realtime_capable: bool,
) -> Result<(), LiveOpenPrecheckError> {
    if !realtime_capable {
        return Err(LiveOpenPrecheckError::ModelNotRealtime {
            model: model.to_string(),
            provider: provider.as_str(),
        });
    }
    Ok(())
}

/// P1#5: build a [`meerkat_core::live_adapter::LiveProjectionSnapshot`] from the resolved
/// [`RealtimeSessionOpenConfig`].
///
/// Mirror of `build_live_projection_snapshot` in
/// `meerkat-rpc::handlers::live`; we duplicate here so
/// `propagate_config_to_live_channels` can run from the runtime layer
/// without depending on handler-private helpers.
///
/// R8: this builder stamps `snapshot_version: 0` as a placeholder. The
/// caller (`propagate_config_to_live_channels`) overwrites it with
/// `host.next_snapshot_version(channel_id)` before dispatch so adapters
/// gating on `snapshot_version` for stale-refresh detection see strictly
/// increasing generations. Do not treat the field returned here as the
/// final stamp.
#[must_use]
pub fn build_live_projection_snapshot_for_runtime(
    session_id: &SessionId,
    open_config: &RealtimeSessionOpenConfig,
) -> meerkat_core::live_adapter::LiveProjectionSnapshot {
    meerkat_core::live_adapter::LiveProjectionSnapshot {
        session_id: session_id.clone(),
        snapshot_version: 0,
        seed_messages: open_config.seed_messages().to_vec(),
        visible_tools: open_config.visible_tools.clone(),
        canonical_system_messages: open_config.canonical_system_messages_ref().to_vec(),
        model_id: open_config.llm_identity.model.clone(),
        provider_id: open_config.llm_identity.provider,
        audio_config: None,
        user_content_identities: open_config.user_content_identities.clone(),
        user_content_tombstones: open_config.user_content_tombstones.clone(),
        canonical_user_image_decoded_bytes: open_config.canonical_user_image_decoded_bytes,
        transcript_rewrite_generation: open_config.transcript_rewrite_generation,
    }
}

/// Pure helper deciding whether a newly resolved live identity represents
/// a channel-bound identity swap relative to the identity the channel was
/// opened with.
///
/// Returns `true` when the channel must be closed (so the SDK can reopen
/// against the new identity); `false` when an in-place `Refresh` is safe.
///
/// Callers must obtain `bound_identity` from generated live-open admission
/// authority. Missing generated identity is handled as a fail-closed channel
/// close before this comparison is reached.
///
/// Provider params are intentionally NOT checked here. Provider parameters
/// are projected through in-place refresh semantics and do not necessarily
/// require a new provider connection. The durable auth binding is checked
/// because live adapters resolve credentials at open/attach time; a changed
/// binding means the already-open provider session may be authenticated with
/// stale credentials and must be closed + reopened.
///
/// Audio-rate change is intentionally NOT checked here. The OpenAI
/// Refresh guard rejects it, but R11's typed runtime path is scoped to
/// channel-bound LLM identity until `audio_config` is plumbed into the
/// projection snapshot. Audio mismatches still surface as the existing async
/// `LiveAdapterErrorCode::ConfigRejected` error from the adapter.
#[must_use]
pub fn live_channel_requires_close_for_identity_change(
    bound_identity: &SessionLlmIdentity,
    new_identity: &SessionLlmIdentity,
) -> bool {
    bound_identity.model != new_identity.model
        || bound_identity.provider != new_identity.provider
        || bound_identity.auth_binding != new_identity.auth_binding
}

#[cfg(all(
    feature = "session-store",
    feature = "live",
    not(target_arch = "wasm32")
))]
fn live_channel_identity_swap_reason(
    bound_identity: &SessionLlmIdentity,
    new_identity: &SessionLlmIdentity,
) -> meerkat_core::live_adapter::LiveConfigRejectionReason {
    meerkat_core::live_adapter::LiveConfigRejectionReason::ChannelIdentitySwap {
        from_model: bound_identity.model.clone(),
        from_provider: bound_identity.provider,
        to_model: new_identity.model.clone(),
        to_provider: new_identity.provider,
        auth_binding_changed: bound_identity.auth_binding != new_identity.auth_binding,
    }
}

#[cfg(all(
    feature = "session-store",
    feature = "live",
    not(target_arch = "wasm32")
))]
fn live_channel_identity_swap_context(
    bound_identity: &SessionLlmIdentity,
    new_identity: &SessionLlmIdentity,
) -> &'static str {
    if bound_identity.model == new_identity.model
        && bound_identity.provider == new_identity.provider
        && bound_identity.auth_binding != new_identity.auth_binding
    {
        "auth_binding_swap"
    } else {
        "model_swap"
    }
}

/// Decide whether `propagate_config_to_live_channels` should hot-swap a
/// given session's live LLM identity to the new global model.
///
/// The rule is:
///
/// - If the session's current model already equals the new global, the
///   hot-swap would be a no-op — skip it (the per-channel Refresh
///   fan-out below still runs).
/// - Otherwise propagate the new global to the session. A `config/patch`
///   that mutates `agent.model` is a global policy change and the live
///   path must reflect it, including for sessions that pinned a model at
///   `session/create` time (s72: a session created with an explicit
///   `model: "gpt-realtime-2"` against a non-realtime global must still
///   re-resolve to the new non-realtime global so the next `live/open`
///   precheck rejects via B19).
///
/// G5 (P1) revisited: the original G5 rule attempted to preserve
/// "per-session overrides" by skipping when `current_session_model`
/// differed from the prior global model. That heuristic conflated two
/// distinct cases — (a) a session that explicitly chose its initial
/// model via `CreateSessionRequest.model` while the global differed, and
/// (b) a session that was later reconfigured via `llm_reconfigure`. Both
/// cases produced `current != prior_global`, but only (b) carries a
/// "sticky override" intent. Without a typed override marker on
/// `SessionMetadata` we cannot disambiguate; broadcasting the new global
/// is the correct default for `config/patch agent.model` because that
/// patch is itself a global policy change. Sessions that need a sticky
/// override should issue a session-scoped reconfigure after the patch.
/// The rule therefore depends only on the session's current model and
/// the new global model.
#[must_use]
pub fn should_apply_global_model_hot_swap(
    current_session_model: &str,
    new_global_model: &str,
) -> bool {
    current_session_model != new_global_model
}

/// R3-2-4 (P1+P2): pure rule deciding whether a `config/set` or
/// `config/patch` commit should fan out
/// `propagate_config_to_live_channels` to active live channels.
///
/// **Field set consulted by the propagate body** (verified against
/// `LiveOrchestrator::propagate_config_to_live_channels`
/// at the time of writing):
///
/// - `agent.model` — read as `new_global_model` and threaded into the
///   per-session hot-swap rule via [`should_apply_global_model_hot_swap`].
///   This is the ONLY `Config` field the propagate path currently
///   consults. Per-session live identity is re-resolved via
///   `live_session_llm_identity` (session-bound state, not config),
///   and the per-channel `Refresh` snapshot is rebuilt from the
///   session, not the config.
///
/// If the propagate body grows to consult additional fields (e.g.
/// `agent.provider`, realtime audio defaults, tool catalog scopes),
/// extend this helper AND the regression tests in
/// `crates/meerkat/tests/session_runtime_live_orchestration.rs`. Keeping the
/// predicate field set in lock-step with the propagate body is the
/// whole point of the helper: an under-fired propagate (P2) leaves
/// live channels stale; an over-fired propagate (P1) retargets or
/// closes channels for unrelated config edits.
///
/// Returns `true` iff a propagate-affecting field actually changed.
/// `false` short-circuits the orchestrator fan-out — the per-session
/// hot-swap loop and per-channel Refresh dispatch are skipped, which
/// is correct: there is nothing to propagate.
#[must_use]
pub fn should_fire_live_propagation(
    prior: &meerkat_core::config::Config,
    new: &meerkat_core::config::Config,
) -> bool {
    prior.agent.model != new.agent.model
}

/// Why a per-session global hot-swap was skipped during config propagation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveHotSwapSkipReason {
    /// The session's current model already matches the new global model, or a
    /// session-scoped override is in effect — the swap would be a no-op.
    /// A live channel opened under an independently selected execution
    /// profile is skipped with this reason too: a session identity change
    /// does not govern it.
    NoOpOrOverride,
    /// The session's live LLM identity could not be looked up.
    IdentityLookupFailed(String),
}

/// Why a per-channel refresh was dropped (not delivered) during config
/// propagation. Channels that were intentionally closed for a rejection are
/// recorded separately as `closed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveChannelRefreshFailure {
    /// Building the refreshed open_config failed.
    OpenConfigBuildFailed(String),
    /// Stamping the snapshot version failed.
    SnapshotVersionFailed(String),
    /// Enqueueing the Refresh command failed.
    EnqueueFailed(String),
    /// The refresh queue acceptance was rejected by generated authority.
    QueueAcceptanceRejected(String),
}

/// Typed failure of a config-rejection live-channel close.
///
/// Returned by `close_live_channel_for_config_rejection` so the propagation
/// report carries the fault instead of laundering it into tracing while the
/// channel is reported as cleanly closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveChannelCloseFailure {
    /// Signaling the terminal error on the channel failed.
    SignalFailed(String),
    /// The generated close authority rejected the terminal cleanup.
    CloseAuthorityRejected(String),
    /// The close authority omitted the host commit handoff.
    CommitHandoffMissing,
    /// The host close commit failed after the generated terminal cleanup.
    HostCommitFailed(String),
}

/// Aggregated typed outcome of `LiveOrchestrator::propagate_config_to_live_channels`.
///
/// Replaces the prior pure-logging fan-out: each per-session hot-swap and
/// per-channel refresh outcome is recorded so the caller (the config/patch
/// handler) receives a structured report rather than relying on tracing to
/// observe a propagation that silently failed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[must_use]
pub struct LiveConfigPropagationReport {
    /// Sessions hot-swapped to the new global model.
    pub swapped: Vec<SessionId>,
    /// Sessions whose hot-swap was skipped, with the typed reason.
    pub skipped: Vec<(SessionId, LiveHotSwapSkipReason)>,
    /// Sessions whose hot-swap reconfigure failed.
    pub swap_failed: Vec<(SessionId, String)>,
    /// Live channels refreshed in place.
    pub refreshed: Vec<SessionId>,
    /// Live channels closed (identity swap / non-realtime / missing identity).
    pub closed: Vec<SessionId>,
    /// Live channels whose refresh was dropped, with the typed failure.
    pub refresh_failed: Vec<(SessionId, LiveChannelRefreshFailure)>,
    /// Live channels whose config-rejection close itself failed, with the
    /// typed failure. These channels are NOT in `closed`: the close did not
    /// complete, and reporting them as closed would launder the fault.
    pub close_failed: Vec<(SessionId, LiveChannelCloseFailure)>,
}

impl LiveConfigPropagationReport {
    /// `true` when every channel was either refreshed, intentionally closed, or
    /// deliberately skipped — i.e. no refresh was silently dropped and no
    /// hot-swap failed unexpectedly.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.swap_failed.is_empty()
            && self.refresh_failed.is_empty()
            && self.close_failed.is_empty()
    }
}

/// Caller-selected bound for the canonical transcript seed used by a live
/// provider open. The count covers serialized replayable dialogue/tool
/// messages after image hydration. System rows use the separate
/// full-active-transcript instruction projection; SystemNotice remains
/// replayable history and consumes budget in its authored position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveSeedWindow {
    max_chars: NonZeroUsize,
}

impl LiveSeedWindow {
    pub fn new(max_chars: usize) -> Result<Self, LiveSeedProjectionError> {
        NonZeroUsize::new(max_chars)
            .map(|max_chars| Self { max_chars })
            .ok_or(LiveSeedProjectionError::ZeroWindow)
    }

    #[must_use]
    pub fn max_chars(self) -> usize {
        self.max_chars.get()
    }
}

/// Completeness of a provider replay seed relative to canonical history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveSeedProjectionStatus {
    Complete,
    /// A bounded generated factual summary, not a lossless transcript replay.
    Summarized,
    /// Media opens with no historical seed; a separate owner obligation
    /// retains the source prefix until quiet provider acknowledgement.
    ContextPending,
    Windowed {
        dropped_messages: usize,
        included_compaction_summary: bool,
    },
}

impl LiveSeedProjectionStatus {
    #[must_use]
    pub fn has_known_gaps(self) -> bool {
        matches!(
            self,
            Self::Windowed { .. } | Self::Summarized | Self::ContextPending
        )
    }
}

/// Selected realtime seed plus the typed completeness fact consumed by the
/// live/open continuity projection.
#[derive(Debug, Clone)]
pub struct LiveSeedMessageProjection {
    pub messages: Vec<Message>,
    pub status: LiveSeedProjectionStatus,
}

/// Failures selecting a bounded live seed before any channel/provider state is
/// minted.
#[derive(Debug, thiserror::Error)]
pub enum LiveSeedProjectionError {
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error("live seed window must be greater than zero")]
    ZeroWindow,
    #[error("failed to serialize live seed projection: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("live seed projection size overflowed usize")]
    SizeOverflow,
}

/// Provider-neutral open projection: the mechanical provider config plus the
/// canonical seed-completeness fact used by public continuity reporting.
#[derive(Debug, Clone)]
pub struct RealtimeSessionOpenProjection {
    pub open_config: RealtimeSessionOpenConfig,
    pub seed_status: LiveSeedProjectionStatus,
    /// Written and read only by the live orchestrator (`mod orchestrator`).
    #[cfg(all(
        feature = "session-store",
        feature = "live",
        not(target_arch = "wasm32")
    ))]
    owner_session_id: SessionId,
    /// A `RunStarted` hook refused the staged create-time prompt this
    /// projection's open found, so the open goes ahead without it. Written by
    /// the open projections, read at the open result (`staged_prompt_refused`
    /// advisory).
    #[cfg(all(
        feature = "session-store",
        feature = "live",
        not(target_arch = "wasm32")
    ))]
    staged_prompt_refused: bool,
    #[cfg(feature = "openai-live")]
    summary: Option<super::live_summary::LiveContextSummary>,
    /// The reasoning-effort preference the open authority seals for the
    /// member turns this channel's delegations start (#1823).
    #[cfg(feature = "openai-live")]
    member_turn_reasoning:
        Option<meerkat_core::lifecycle::run_primitive::RequestReasoningPreference>,
}

impl RealtimeSessionOpenProjection {
    /// Seal `preference` for the member turns this channel's delegations
    /// start; the open's machine admission records it on the channel.
    #[cfg(feature = "openai-live")]
    pub(crate) fn set_member_turn_reasoning(
        &mut self,
        preference: Option<meerkat_core::lifecycle::run_primitive::RequestReasoningPreference>,
    ) {
        self.member_turn_reasoning = preference;
    }

    #[cfg(all(
        feature = "session-store",
        feature = "live",
        not(target_arch = "wasm32")
    ))]
    fn member_turn_reasoning(
        &self,
    ) -> Option<meerkat_core::lifecycle::run_primitive::RequestReasoningPreference> {
        #[cfg(feature = "openai-live")]
        {
            self.member_turn_reasoning
        }
        #[cfg(not(feature = "openai-live"))]
        {
            None
        }
    }

    #[cfg(feature = "openai-live")]
    pub(crate) fn context_summary(&self) -> Option<&super::live_summary::LiveContextSummary> {
        self.summary.as_ref()
    }

    /// Whether a `RunStarted` hook refused the session's staged create-time
    /// prompt when this projection's open found it, so the open goes ahead
    /// without it and the prompt stays staged. The open result reports it as
    /// the `staged_prompt_refused` advisory.
    #[cfg(all(
        feature = "session-store",
        feature = "live",
        not(target_arch = "wasm32")
    ))]
    #[must_use]
    pub fn staged_prompt_refused(&self) -> bool {
        self.staged_prompt_refused
    }

    /// Apply a legacy per-open System overlay while retaining the durable
    /// session's canonical drift witness and projection-owner seal.
    #[doc(hidden)]
    pub fn append_ephemeral_system_overlay(&mut self, content: String) {
        self.open_config.append_ephemeral_system_overlay(content);
    }
}

/// Typed failure at the live-open projection boundary. Surfaces classify seed
/// policy rejection directly instead of recovering its class from strings or
/// JSON-shaped session errors.
#[derive(Debug, thiserror::Error)]
pub enum RealtimeSessionOpenProjectionError {
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error(transparent)]
    Seed(#[from] LiveSeedProjectionError),
    #[error(transparent)]
    Llm(#[from] meerkat_llm_core::LlmError),
    #[error(transparent)]
    Summary(#[from] super::errors::LiveContextSummaryError),
    #[error(
        "live open projection belongs to session {projection_session_id}, not requested session {requested_session_id}"
    )]
    SessionMismatch {
        requested_session_id: SessionId,
        projection_session_id: SessionId,
    },
    /// Another live open on this host still holds the process's
    /// open-projection admission, which admits one worst-case projection at
    /// a time and queues no waiter. The holder keeps it until its provider
    /// has acknowledged its seed. Nothing was projected or opened; the same
    /// open succeeds when retried after the holder lets go.
    #[error("live open refused: another live open is being prepared on this host; retry shortly")]
    Backpressured,
}

/// Test hook: the next ready summary's seeded projection reports
/// `ConflictingProjection`, as when the committed head no longer projects
/// exactly from the summary's snapshot (S106 R1 on #1784).
#[cfg(all(test, feature = "openai-live"))]
pub(crate) static FORCE_SEEDED_PROJECTION_CONFLICT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Typed failure for the shared strict execution-identity open flow.
#[cfg(feature = "openai-live")]
#[derive(Debug, thiserror::Error)]
pub enum ExperimentalLiveChannelOpenError {
    #[error("live/open execution_identity requires transport 'webrtc'")]
    InvalidTransport,
    #[error(transparent)]
    Authority(#[from] crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError),
    #[error(transparent)]
    Projection(#[from] RealtimeSessionOpenProjectionError),
    #[error(transparent)]
    Summary(#[from] super::live_summary::LiveContextSummaryError),
    #[error(transparent)]
    Open(#[from] crate::session_runtime::errors::LiveOpenError),
    #[error("experimental live execution profile admission failed: {0}")]
    ExecutionProfile(String),
    #[error("experimental live channel binding failed: {binding}; cleanup failed: {cleanup}")]
    BindingCleanup {
        binding: crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError,
        cleanup: String,
    },
}

/// The strict open flow's projection of a live-open failure. A refused
/// execution profile selection keeps its own error; a failed abandonment of
/// the open admission it rode on is reported as a binding cleanup failure,
/// like a failed close of a channel that was already published.
#[cfg(feature = "openai-live")]
fn experimental_live_open_error(
    error: crate::session_runtime::errors::LiveOpenError,
) -> ExperimentalLiveChannelOpenError {
    use crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError;
    use crate::session_runtime::errors::{LiveExecutionProfileAdmissionError, LiveOpenError};
    match error {
        LiveOpenError::ExecutionProfileAdmission(LiveExecutionProfileAdmissionError::Refused(
            refusal,
        )) => ExperimentalLiveChannelOpenError::ExecutionProfile(refusal.to_string()),
        LiveOpenError::ExecutionProfileAdmission(
            LiveExecutionProfileAdmissionError::AbandonmentFailed { abandonment, .. },
        ) => ExperimentalLiveChannelOpenError::BindingCleanup {
            binding: ExperimentalLiveOpenAuthorityError::ChannelBindingFailed,
            cleanup: abandonment.to_string(),
        },
        error => ExperimentalLiveChannelOpenError::Open(error),
    }
}

/// Opaque pending-phase carrier returned by the shared strict open flow.
///
/// The receipt is machine-minted and may only be used to reacquire the exact
/// current pending authority. Surfaces must not infer phase from a successful
/// provider open or retain a parallel phase ledger.
#[cfg(feature = "openai-live")]
pub struct ExperimentalLivePendingChannel {
    open: meerkat_contracts::LiveOpenResult,
    session_id: SessionId,
    channel_id: meerkat_core::LiveChannelId,
    pending_receipt: String,
    execution_mode: meerkat_core::LiveExecutionMode,
}

#[cfg(feature = "openai-live")]
impl std::fmt::Debug for ExperimentalLivePendingChannel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExperimentalLivePendingChannel")
            .field("open", &self.open)
            .field("session_id", &"[REDACTED]")
            .field("channel_id", &"[REDACTED]")
            .field("pending_receipt", &"[REDACTED]")
            .field("execution_mode", &self.execution_mode)
            .finish()
    }
}

#[cfg(feature = "openai-live")]
impl ExperimentalLivePendingChannel {
    #[must_use]
    pub fn open(&self) -> &meerkat_contracts::LiveOpenResult {
        &self.open
    }

    #[must_use]
    pub fn into_open(self) -> meerkat_contracts::LiveOpenResult {
        self.open
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub fn channel_id(&self) -> &meerkat_core::LiveChannelId {
        &self.channel_id
    }

    #[must_use]
    pub fn pending_receipt(&self) -> &str {
        &self.pending_receipt
    }

    #[must_use]
    pub const fn execution_mode(&self) -> meerkat_core::LiveExecutionMode {
        self.execution_mode
    }
}

fn realtime_projection_messages_full(session: &Session) -> Result<Vec<Message>, SessionError> {
    session
        .messages_for_model_boundary()
        .map_err(|error| SessionError::Agent(error.into()))
}

/// Project replayable dialogue/tool history for realtime delivery.
///
/// Every active System row remains in its authored transcript position. For a
/// versioned prompt key, only the latest durable version reaches the provider.
pub fn realtime_projection_messages(session: &Session) -> Result<Vec<Message>, SessionError> {
    realtime_projection_messages_full(session)
}

fn serialized_message_chars(message: &Message) -> Result<usize, LiveSeedProjectionError> {
    Ok(serde_json::to_string(message)?.chars().count())
}

fn checked_message_chars(
    costs: &[usize],
    mut range: std::ops::Range<usize>,
) -> Result<usize, LiveSeedProjectionError> {
    range.try_fold(0usize, |total, index| {
        total
            .checked_add(costs[index])
            .ok_or(LiveSeedProjectionError::SizeOverflow)
    })
}

fn checked_unselected_message_chars(
    costs: &[usize],
    selected: &[bool],
    mut range: std::ops::Range<usize>,
) -> Result<usize, LiveSeedProjectionError> {
    range.try_fold(0usize, |total, index| {
        if selected[index] {
            Ok(total)
        } else {
            total
                .checked_add(costs[index])
                .ok_or(LiveSeedProjectionError::SizeOverflow)
        }
    })
}

/// Select a bounded, deterministic projection. Existing typed compaction
/// summary content is the optional head; the tail is retained only at complete
/// conversational-turn boundaries, with contiguous System, SystemNotice, and
/// injected-context rows glued to the user message they precede.
pub fn realtime_projection_messages_with_window(
    session: &Session,
    window: LiveSeedWindow,
) -> Result<LiveSeedMessageProjection, LiveSeedProjectionError> {
    let projected = realtime_projection_messages_full(session)?;
    let costs = projected
        .iter()
        .map(serialized_message_chars)
        .collect::<Result<Vec<_>, _>>()?;
    let total_chars = checked_message_chars(&costs, 0..costs.len())?;
    if total_chars <= window.max_chars() {
        return Ok(LiveSeedMessageProjection {
            messages: projected,
            status: LiveSeedProjectionStatus::Complete,
        });
    }

    let mut selected = vec![false; projected.len()];
    let mut remaining = window.max_chars();

    let summary_index = (0..projected.len()).rev().find(|index| {
        matches!(
            &projected[*index],
            Message::User(user) if user.transcript_role.is_compaction_summary()
        )
    });
    let included_compaction_summary = summary_index.is_some_and(|index| {
        if costs[index] <= remaining {
            selected[index] = true;
            remaining -= costs[index];
            true
        } else {
            false
        }
    });
    let tail_start = summary_index.map_or(0, |index| index + 1);

    let mut turn_starts = Vec::new();
    for index in tail_start..projected.len() {
        if matches!(
            &projected[index],
            Message::User(user) if user.transcript_role.is_conversational()
        ) {
            let mut start = index;
            while start > tail_start
                && match &projected[start - 1] {
                    Message::System(_) | Message::SystemNotice(_) => true,
                    Message::User(user) => user.transcript_role.is_injected_context(),
                    _ => false,
                }
            {
                start -= 1;
            }
            turn_starts.push(start);
        }
    }

    if !turn_starts.is_empty() {
        let mut retained_suffix_start = None;
        for turn_index in (0..turn_starts.len()).rev() {
            let start = turn_starts[turn_index];
            let end = turn_starts
                .get(turn_index + 1)
                .copied()
                .unwrap_or(projected.len());
            let turn_chars = checked_unselected_message_chars(&costs, &selected, start..end)?;
            if turn_chars > remaining {
                break;
            }
            remaining -= turn_chars;
            retained_suffix_start = Some(start);
        }
        if let Some(start) = retained_suffix_start {
            selected
                .iter_mut()
                .take(projected.len())
                .skip(start)
                .for_each(|keep| *keep = true);
        }
    }

    let retained_count = selected.iter().filter(|keep| **keep).count();
    let dropped_messages = projected.len().saturating_sub(retained_count);
    let messages = projected
        .into_iter()
        .zip(selected)
        .filter_map(|(message, keep)| keep.then_some(message))
        .collect();
    Ok(LiveSeedMessageProjection {
        messages,
        status: LiveSeedProjectionStatus::Windowed {
            dropped_messages,
            included_compaction_summary,
        },
    })
}

/// Read the typed visibility state directly from the session without
/// going through the realtime projection. Used by RPC tests to verify
/// projection equivalence; kept un-gated so `meerkat-rpc` test builds
/// can call into it even when the upstream `meerkat` crate is not
/// itself built in test mode.
#[allow(clippy::expect_used)]
pub fn exported_tool_visibility_state(session: &Session) -> SessionToolVisibilityState {
    session
        .tool_visibility_state()
        .expect("exported visibility state should decode")
        .unwrap_or_default()
}

/// Synthesize a builtin tool visibility witness that matches the agent
/// loop's provenance identity for the builtin source. Used by
/// RPC tests; kept un-gated for the same reason as
/// [`exported_tool_visibility_state`].
#[must_use]
pub fn builtin_tool_visibility_witness() -> meerkat_core::ToolVisibilityWitness {
    let provenance = meerkat_core::ToolProvenance {
        kind: meerkat_core::ToolSourceKind::Builtin,
        source_id: "builtin".into(),
        artifact: None,
    };
    meerkat_core::ToolVisibilityWitness {
        last_seen_provenance: Some(provenance),
    }
}

// Re-exported for the experimental GPT Live tests only; every other caller
// lives inside `orchestrator`. Without `openai-live` nothing imports it, so
// the gate names that feature too instead of leaving an unused import in the
// default-feature lib test build.
#[cfg(all(
    test,
    feature = "session-store",
    feature = "live",
    feature = "openai-live",
    not(target_arch = "wasm32")
))]
#[cfg_attr(not(test), allow(unused_imports))]
pub(crate) use orchestrator::{
    DeferredCloseSettlementGiveUp, DeferredCloseSettlementOutcome,
    settle_live_close_playback_deferred,
};

// The GPT Live transport names a row it cannot hand to a closing channel the
// way the close's settlement does. That transport is compiled only with
// `openai-live`, so the gate names the feature too: without it nothing imports
// this and the build would warn.
#[cfg(all(
    feature = "session-store",
    feature = "live",
    feature = "openai-live",
    not(target_arch = "wasm32")
))]
pub(crate) use orchestrator::unrecorded_live_row_identity;
/// Phase 4 R1: surface-agnostic [`LiveOrchestrator`] that owns the
/// load-bearing live-channel methods previously stranded on
/// `meerkat-rpc::SessionRuntime`.
///
/// `LiveOrchestrator<'a>` is a borrowing struct: surfaces hand it the
/// concrete references they own and the orchestrator drives the
/// recovery / staged-promotion / refresh / hot-swap flows. The RPC
/// shell wraps this in a thin shim that translates the typed
/// [`LiveOpenPrecheckError`] / [`SessionError`] onto `RpcError`.
#[cfg(all(
    feature = "session-store",
    feature = "live",
    not(target_arch = "wasm32")
))]
pub use orchestrator::{
    LiveOrchestrator, LiveSessionAddressing, LiveSessionIngressReconciler, LiveTransportContext,
    LiveTruncateCursor, build_live_projection_snapshot, continuity_from_snapshot,
    live_audio_config_from_capabilities, live_close_result_from_machine_authority,
    live_refresh_result_from_machine_authority, live_ws_audio_format_param,
    wire_live_status_from_machine_authority,
};

#[cfg(all(
    feature = "session-store",
    feature = "live",
    not(target_arch = "wasm32")
))]
mod orchestrator {
    use std::sync::Arc;

    use meerkat_contracts::wire::supervisor_bridge::{
        BridgeLiveControlOutcome, BridgeLiveControlVerb,
    };
    use meerkat_contracts::{
        LiveCloseResult, LiveCommitInputResult, LiveInterruptResult, LiveOpenResult,
        LiveOpenTransport, LiveRefreshResult, LiveSendInputResult, LiveTruncateResult,
        RealtimeCapabilities, RealtimeTurningMode, WireLiveAdapterStatus,
        WireLiveDegradationReason,
    };
    use meerkat_core::live_adapter::{
        LiveAdapterCommand, LiveAudioConfig, LiveContinuityMode, LiveInputChunk,
        LiveProjectionSnapshot, LiveResponseModality, LiveTransportBootstrap,
    };
    use meerkat_core::service::{CreateSessionRequest, InitialTurnPolicy, SessionError};
    use meerkat_core::types::{ContentInput, SessionId};
    use meerkat_core::{
        DeferredPromptPolicy, RealtimeOpenProjectionAdmission, SessionLlmIdentity,
        SurfaceSessionRecoveryOverrides,
    };
    use meerkat_live::{
        LiveAdapterHost, LiveAdapterHostError, LiveChannelCloseObservation, LiveChannelId,
        LiveWsState,
    };
    use meerkat_llm_core::realtime_session::{RealtimeSessionFactory, RealtimeSessionOpenConfig};
    use meerkat_runtime::{MeerkatMachine, SessionLlmReconfigureRequest, SessionServiceRuntimeExt};
    use meerkat_session::{PersistentSessionService, SessionAgentBuilder};

    use super::{
        LiveChannelCloseFailure, LiveChannelRefreshFailure, LiveConfigPropagationReport,
        LiveHotSwapSkipReason, LiveSeedMessageProjection, LiveSeedProjectionStatus, LiveSeedWindow,
        RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError,
        build_live_projection_snapshot_for_runtime, live_channel_identity_swap_context,
        live_channel_identity_swap_reason, live_channel_requires_close_for_identity_change,
        precheck_identity, realtime_projection_messages, realtime_projection_messages_with_window,
        should_apply_global_model_hot_swap,
    };

    use crate::service_factory::FactoryAgentBuilder;
    use crate::session_runtime::admission::{
        StagedCapacityAdmissions, take_staged_capacity_admission,
    };
    use crate::session_runtime::errors::{
        LiveChannelVerbError, LiveExecutionProfileAdmissionError, LiveIngressError, LiveOpenError,
        LiveOpenPrecheckError,
    };
    use crate::session_runtime::recovery::{RecoveryContext, RecoveryRuntimeBindingMode};
    use crate::session_runtime::runtime_state::ArchiveRuntimeCleanup;
    use crate::session_runtime::staged_promotion::PendingPromotionCleanup;
    use crate::{StagedLifecycleError, StagedSessionRegistry};
    use meerkat_core::error::AgentError;
    use meerkat_runtime::meerkat_machine::dsl::{
        LiveChannelRequestPublicKind, LiveCommandPublicKind, LiveOpenAdmissionRejection,
    };

    #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
    #[derive(Clone, Copy)]
    enum ExperimentalLiveClosePurpose {
        Explicit,
        ContextRecovery,
        ResultRecovery,
    }

    /// How the surface that owns a [`LiveOrchestrator`] addresses the
    /// sessions it opens and recovers.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum LiveSessionAddressing {
        /// Sessions addressed by their id alone (a session-scoped
        /// `live/open` and the reads behind it). Such a surface neither
        /// restores a mob member's session from storage nor opens a live
        /// channel on one: the member's mob restores it and opens its
        /// channels after checking the member (eligible, not retiring or in
        /// cleanup or revoke, not Broken). Both are refused with
        /// [`SessionError::mob_member_session_addressed_by_id`].
        SessionScoped,
        /// Mob member sessions addressed through their mob, which checked
        /// the member before it asked (the member live host).
        MobMember,
    }

    /// Surface-agnostic live-channel orchestrator.
    ///
    /// Borrows the resolved infrastructure from a calling surface
    /// (RPC, REST, embedded examples) and exposes the W2-A
    /// load-bearing methods that previously lived on
    /// `meerkat-rpc::SessionRuntime`. The builder parameter keeps the
    /// persistent service concrete without limiting the pipeline to the
    /// facade's [`FactoryAgentBuilder`]; the default preserves existing
    /// facade and RPC source compatibility.
    pub struct LiveOrchestrator<'a, B: SessionAgentBuilder + 'static = FactoryAgentBuilder> {
        /// Persistent session service.
        pub service: &'a Arc<PersistentSessionService<B>>,
        /// Staged session registry.
        pub staged_sessions: &'a Arc<StagedSessionRegistry>,
        /// Service-owned capacity ledger for staged sessions.
        pub staged_capacity_admissions: &'a StagedCapacityAdmissions,
        /// Runtime adapter (`MeerkatMachine`).
        pub runtime_adapter: &'a Arc<MeerkatMachine>,
        /// Optional live-adapter host (owned `Arc` clone). `None`
        /// disables refresh / close fan-out
        /// (`propagate_config_to_live_channels` becomes a no-op).
        pub host: Option<Arc<LiveAdapterHost>>,
        /// Shared config runtime (for generation stamping).
        pub config_runtime: Option<Arc<meerkat_core::ConfigRuntime>>,
        /// Default LLM client override applied to fresh sessions.
        pub default_llm_client: Option<Arc<dyn crate::LlmClient>>,
        /// Optional decorator wrapped around session LLM clients (kept
        /// here so the orchestrator can build a [`RecoveryContext`]
        /// without a separate plumbing seam).
        pub agent_llm_client_decorator: Option<meerkat_core::AgentLlmClientDecorator>,
        /// Optional external tool dispatcher (RPC's callback dispatcher,
        /// REST's external bridge, etc.).
        pub external_tools: Option<Arc<dyn meerkat_core::AgentToolDispatcher>>,
        /// Surface-supplied archive cleanup for failed recoveries.
        pub archive_runtime_cleanup: ArchiveRuntimeCleanup,
        /// Active realm id (cloned from the slot once per call).
        pub realm_id: Option<&'a meerkat_core::connection::RealmId>,
        /// Active instance id.
        pub instance_id: Option<&'a str>,
        /// Active backend label.
        pub backend: Option<&'a str>,
        /// Surface hook for SESSION-OWNED peer-ingress reconciliation on
        /// `live/open` (DEC-P6B-L5). The pipeline owns the mob-owned skip;
        /// this hook owns the session-owned branch. `None` fails closed
        /// when a session-owned reconcile is actually required — callers
        /// that never open (precheck/config/propagate paths) pass `None`.
        pub ingress_reconciler: Option<&'a dyn LiveSessionIngressReconciler>,
        /// Exact service-minted actor authority handoff. Deferred live/open
        /// materialization must publish this slot to the owning surface before
        /// ingress reconciliation can attach its runtime executor.
        pub actor_witness_capture:
            crate::session_runtime::staged_promotion::ActorWitnessSlotCaptureFn,
        /// How this surface addresses sessions: a session-scoped one never
        /// restores a mob member's session from storage
        /// ([`Self::recover_live_session_for_realtime_open`]).
        pub session_addressing: LiveSessionAddressing,
    }

    /// Per-call transport-stage inputs for the open/verb pipeline methods
    /// (DEC-P6B-L1/L8/L12). Surfaces own these per connection (RPC router
    /// state) or per composition (member host), not per runtime — so they
    /// ride a borrowing context instead of widening the base struct.
    #[derive(Clone, Copy)]
    pub struct LiveTransportContext<'a> {
        /// Live WebSocket transport state (token mint) when composed.
        pub ws_state: Option<&'a LiveWsState>,
        /// Advertised absolute base URL for minted WS bootstraps
        /// (DEC-P6B-L12: `rkat-rpc` passes its `scheme://local_addr`
        /// single-host default; the member host passes the operator's
        /// `--live-ws-advertise` URL — cross-host correctness is
        /// by-construction, zero member-side special-casing).
        pub base_url: Option<&'a str>,
        /// WebRTC transport state when compiled + composed. The member
        /// host never enables the feature; a `transport=webrtc` request
        /// degrades typed exactly as the non-compiled arm.
        #[cfg(feature = "live-webrtc")]
        pub webrtc: Option<&'a meerkat_live::LiveWebrtcState>,
    }

    impl<'a> LiveTransportContext<'a> {
        /// Construct the transport context without assuming that downstream
        /// crates compiled the same optional transport feature set. Feature-
        /// gated fields are initialized inside the owning crate, so Cargo
        /// feature unification cannot make an external struct literal stale.
        #[must_use]
        pub const fn new(ws_state: Option<&'a LiveWsState>, base_url: Option<&'a str>) -> Self {
            Self {
                ws_state,
                base_url,
                #[cfg(feature = "live-webrtc")]
                webrtc: None,
            }
        }

        /// Attach the optional WebRTC transport when the composing surface
        /// explicitly enables and owns it.
        #[cfg(feature = "live-webrtc")]
        #[must_use]
        pub const fn with_webrtc(
            mut self,
            webrtc: Option<&'a meerkat_live::LiveWebrtcState>,
        ) -> Self {
            self.webrtc = webrtc;
            self
        }
    }

    /// Caller playback cursor for `live/truncate` (A7): the assistant
    /// item to truncate and how much of its audio the client actually
    /// played — one typed carrier for the three cursor facts.
    pub struct LiveTruncateCursor {
        /// Opaque generated assistant output address for experimental live.
        pub output_id: Option<String>,
        /// Legacy provider item address retained for stock realtime channels.
        pub item_id: Option<String>,
        pub content_index: Option<u32>,
        pub audio_played_ms: u64,
        /// Exact playback-path transcript prefix reported by the caller. When
        /// absent, SessionDocument classifies coverage as `Unmeasured` and no
        /// canonical assistant replacement is authorized.
        pub reported_playback_prefix: Option<String>,
    }

    /// Surface hook carrying the SESSION-OWNED half of the S10
    /// peer-ingress reconciliation (DEC-P6B-L5). The RPC surface
    /// reconciles executor + drain context; the member host installs the
    /// fail-closed `MobOwnedOnlyIngress` (member sessions are mob-owned by
    /// construction, so the hook is unreachable there).
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    pub trait LiveSessionIngressReconciler: Send + Sync {
        /// Ensure the session-owned live controller session can receive
        /// ordinary peer ingress.
        async fn ensure_session_owned_live_ingress(
            &self,
            session_id: &SessionId,
        ) -> Result<(), LiveIngressError>;
    }

    /// Settle a closed channel's pending assistant playback row once the
    /// member's turn boundary is free. Runs off the close path: `live/close`
    /// records its result first and this task follows. The whole settlement is
    /// bounded by [`super::LIVE_CLOSE_DEFERRED_SETTLEMENT_BOUND`]; a session that is gone has
    /// nothing left to settle and resolves the deferral as well.
    ///
    /// Projections the transport deferred while the close was in flight
    /// (`deferred_projections`, in arrival order) are applied once the
    /// settlement has found the session consistent at the boundary: the
    /// channel's projections wait for the boundary again from here on, and
    /// the host keeps the closed channel reachable through `retention` until
    /// they have landed. `output_hold` keeps the closed channel's generated
    /// assistant outputs addressable until then, so an output start the
    /// member turn's boundary parked until after the close still finds its
    /// handle; the close's retirement of those outputs runs when it ends.
    ///
    /// A settlement that gives up (the member turn ended with an error, or the
    /// hang guard) never drops the rows it still holds: they are applied in
    /// arrival order at the next point each can land
    /// ([`replay_deferred_rows_after_give_up`]).
    ///
    /// A settlement that wins the boundary while the member turn's boundary
    /// commit is still landing in the store is `Busy` (see
    /// `PersistentSessionService::resolve_live_assistant_playback_on_channel_close_within`).
    /// The task then waits for `PersistentSessionService::live_authority_advanced`
    /// (the commit acknowledged, a persist landed, or the live actor resynced
    /// or discarded) and tries again, so the turn's rows and checkpoint
    /// receipt are never synchronized away from under its finalization. No
    /// timer paces the retries; the whole settlement is bounded once by
    /// [`super::LIVE_CLOSE_DEFERRED_SETTLEMENT_BOUND`].
    ///
    /// `replay` is the custody of the replay this close detached (taken
    /// before the close was recorded): the settlement ends it when it has
    /// applied its rows, or hands it to the task that replays the rows it
    /// still holds, which ends it when the last of them has landed.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn settle_live_close_playback_deferred<B: SessionAgentBuilder + 'static>(
        service: Arc<PersistentSessionService<B>>,
        runtime: Arc<MeerkatMachine>,
        host: LiveAdapterHost,
        deferred_projections: Vec<meerkat_core::live_adapter::LiveAdapterObservation>,
        session_id: SessionId,
        channel_id: LiveChannelId,
        mut output_hold: Option<
            meerkat_runtime::meerkat_machine::LiveAssistantOutputRetirementHold,
        >,
        mut replay: meerkat_runtime::meerkat_machine::LiveCloseReplayCustody,
    ) -> DeferredCloseSettlementOutcome {
        let mut retention = host
            .retain_channel_close_projection(&session_id, &channel_id)
            .await
            .ok();
        service.restore_live_projection_turn_boundary_wait(&session_id, &channel_id);
        // A provider-managed unmeasured release carries the segment's observed
        // text. The close's leftover settlement below resolves a still-active
        // target as Unmeasured with no text, so such releases (and the output
        // starts they commit against, in arrival order) land first. Lists
        // without one keep the settlement-first order.
        // Each row keeps its position in the close's list, so a row that is
        // not recorded is named exactly.
        let rows: std::collections::VecDeque<_> =
            deferred_projections.into_iter().enumerate().collect();
        let (mut transcript_first, deferred_projections) = if rows
            .iter()
            .any(|(_, observation)| is_unmeasured_playback_release(observation))
        {
            (rows, std::collections::VecDeque::new())
        } else {
            (std::collections::VecDeque::new(), rows)
        };
        // One documented hang guard bounds the whole settlement. The member
        // turn may itself be waiting on this close, and a stopped turn commits
        // no boundary, so a deferral that can never settle must not hold this
        // task (and the closed channel's retention) forever.
        let deadline = tokio::time::Instant::now() + super::LIVE_CLOSE_DEFERRED_SETTLEMENT_BOUND;
        let mut give_up = None;
        while let Some((index, observation)) = transcript_first.front() {
            // Registered before the attempt: an advance that lands between a
            // refusal and the wait below is not lost.
            let advanced = service.live_authority_advanced();
            tokio::pin!(advanced);
            advanced.as_mut().enable();
            match tokio::time::timeout_at(
                deadline,
                host.apply_observation(&channel_id, observation),
            )
            .await
            {
                Err(_) => {
                    give_up = Some(DeferredCloseSettlementGiveUp::HangGuard);
                    break;
                }
                Ok(Err(meerkat_live::LiveAdapterHostError::ProjectionError(
                    meerkat_live::LiveProjectionError::SessionBusy(_),
                ))) => {
                    if service.live_projection_turn_boundary_released(&session_id, &channel_id) {
                        // A close released this channel's projections from
                        // the held turn boundary after this settlement
                        // restored the wait. Replaying deferred projections
                        // at the boundary is this settlement's job: re-arm the
                        // wait, and the retry waits on the boundary itself.
                        service
                            .restore_live_projection_turn_boundary_wait(&session_id, &channel_id);
                        continue;
                    }
                    if service.live_transcript_awaits_no_boundary_commit(&session_id) {
                        give_up = Some(DeferredCloseSettlementGiveUp::BoundaryNotCommitted);
                        break;
                    }
                    tracing::info!(
                        target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                        channel = %channel_id,
                        "deferred live transcript projection waits for the member turn's commit to land"
                    );
                    if tokio::time::timeout_at(deadline, advanced).await.is_err() {
                        give_up = Some(DeferredCloseSettlementGiveUp::HangGuard);
                        break;
                    }
                }
                Ok(Ok(outcome)) => {
                    tracing::info!(
                        target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                        channel = %channel_id,
                        ?observation,
                        ?outcome,
                        "deferred live projection applied before the close settlement"
                    );
                    transcript_first.pop_front();
                }
                Ok(Err(error)) => {
                    if report_unrecorded_live_row(
                        &service,
                        &session_id,
                        &channel_id,
                        observation,
                        Some(*index),
                        &error,
                        transcript_first.iter().skip(1).map(|(_, row)| row),
                    ) {
                        replay.mark_row_unrecorded();
                    }
                    transcript_first.pop_front();
                }
            }
        }
        if let Some(reason) = give_up {
            let rows: std::collections::VecDeque<_> = transcript_first
                .into_iter()
                .chain(deferred_projections)
                .collect();
            tracing::warn!(
                %channel_id,
                ?reason,
                deferred_projections = rows.len(),
                "deferred live transcript projections gave up waiting for the member turn boundary; the deferral stays recorded and the rows land at the next boundary"
            );
            replay_deferred_rows_after_give_up(
                service,
                host,
                DeferredRowsCustody {
                    _retention: retention,
                    _output_hold: output_hold,
                },
                rows,
                session_id,
                channel_id,
                replay,
            );
            return DeferredCloseSettlementOutcome::GaveUp(reason);
        }
        loop {
            let advanced = service.live_authority_advanced();
            tokio::pin!(advanced);
            advanced.as_mut().enable();
            match meerkat_live::traced_live_close_step(
                Some(&channel_id),
                "deferred_settlement",
                service.resolve_live_assistant_playback_on_channel_close_within(
                    &session_id,
                    channel_id.clone(),
                    deadline.saturating_duration_since(tokio::time::Instant::now()),
                ),
            )
            .await
            {
                // Either the turn boundary stayed held to the guard (the wait
                // below then ends at once), or the member turn's boundary
                // commit is still landing in the store: wait for it to land.
                Err(SessionError::Busy { .. }) => {
                    let reason = if service.live_transcript_awaits_no_boundary_commit(&session_id) {
                        // The member turn ended with an error: no boundary
                        // commit is coming for this image, so do not wait.
                        Some(DeferredCloseSettlementGiveUp::BoundaryNotCommitted)
                    } else {
                        tracing::info!(
                            target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                            channel = %channel_id,
                            "deferred live close settlement waits for the member turn's commit to land"
                        );
                        tokio::time::timeout_at(deadline, advanced)
                            .await
                            .is_err()
                            .then_some(DeferredCloseSettlementGiveUp::HangGuard)
                    };
                    if let Some(reason) = reason {
                        tracing::warn!(
                            %channel_id,
                            ?reason,
                            deferred_projections = deferred_projections.len(),
                            "deferred live close settlement gave up waiting for the member turn boundary; the deferral stays recorded and the rows land at the next boundary"
                        );
                        replay_deferred_rows_after_give_up(
                            Arc::clone(&service),
                            host,
                            DeferredRowsCustody {
                                _retention: retention,
                                _output_hold: output_hold,
                            },
                            deferred_projections,
                            session_id.clone(),
                            channel_id.clone(),
                            replay,
                        );
                        return DeferredCloseSettlementOutcome::GaveUp(reason);
                    }
                }
                Ok(_) => break,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        %channel_id,
                        "deferred live close settlement found nothing to settle"
                    );
                    break;
                }
            }
        }
        let mut rows = deferred_projections;
        // Ended here once the rows are applied, unless the rows left over
        // take it with them to the replay.
        let mut replay = Some(replay);
        while let Some((index, observation)) = rows.front() {
            match meerkat_live::traced_live_close_step(
                Some(&channel_id),
                "deferred_projection",
                host.apply_observation(&channel_id, observation),
            )
            .await
            {
                Ok(outcome) => {
                    tracing::info!(
                        target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                        channel = %channel_id,
                        ?observation,
                        ?outcome,
                        "deferred live projection applied at the member turn boundary"
                    );
                    rows.pop_front();
                }
                Err(meerkat_live::LiveAdapterHostError::ProjectionError(
                    meerkat_live::LiveProjectionError::SessionBusy(_),
                )) => {
                    // The channel was released again while a member turn holds
                    // the boundary (a later close of the channel). The rows
                    // left wait for the boundary on the replay, which takes
                    // over their custody; playback is settled already.
                    tracing::info!(
                        target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                        channel = %channel_id,
                        deferred_projections = rows.len(),
                        "deferred live projections wait for the member turn boundary after the close settlement"
                    );
                    replay_deferred_rows_after_give_up(
                        Arc::clone(&service),
                        host.owned_handle(),
                        DeferredRowsCustody {
                            _retention: retention.take(),
                            _output_hold: output_hold.take(),
                        },
                        std::mem::take(&mut rows),
                        session_id.clone(),
                        channel_id.clone(),
                        replay.take(),
                    );
                    break;
                }
                Err(error) => {
                    if report_unrecorded_live_row(
                        &service,
                        &session_id,
                        &channel_id,
                        observation,
                        Some(*index),
                        &error,
                        rows.iter().skip(1).map(|(_, row)| row),
                    ) && let Some(replay) = replay.as_mut()
                    {
                        replay.mark_row_unrecorded();
                    }
                    rows.pop_front();
                }
            }
        }
        drop(retention);
        drop(output_hold);
        if let Err(error) = runtime
            .resolve_live_close_settlement(&session_id, &channel_id)
            .await
        {
            tracing::warn!(%error, %channel_id, "deferred live close settlement could not be resolved in the machine");
        }
        // Every row this settlement held was applied or reported: the
        // replay this close detached has ended.
        if let Some(replay) = replay {
            replay.finish().await;
        }
        DeferredCloseSettlementOutcome::Settled
    }

    /// How one deferred close settlement ended.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum DeferredCloseSettlementOutcome {
        /// Playback settled (or there was nothing left to settle) and the
        /// deferral was resolved.
        Settled,
        /// The settlement stopped; the deferral stays recorded on the closed
        /// channel.
        GaveUp(DeferredCloseSettlementGiveUp),
    }

    /// Why a deferred close settlement stopped without settling.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum DeferredCloseSettlementGiveUp {
        /// The member turn ended with an error, so no boundary commit is
        /// coming for the live transcript held ahead of the store.
        BoundaryNotCommitted,
        /// No signal arrived within [`super::LIVE_CLOSE_DEFERRED_SETTLEMENT_BOUND`].
        HangGuard,
    }

    /// What keeps a closed channel's deferred rows applicable: the host's
    /// close-projection retention and the hold on its generated outputs.
    struct DeferredRowsCustody {
        _retention: Option<meerkat_live::LiveChannelCloseProjectionLease>,
        _output_hold: Option<meerkat_runtime::meerkat_machine::LiveAssistantOutputRetirementHold>,
    }

    /// Apply the rows a given-up close settlement still held, in arrival
    /// order, each at the next point it can land: once the member turn
    /// releases the session boundary (the channel's projections wait for it
    /// again). After a member turn that ended with an error that is at once:
    /// the ordinary projection resynchronizes the live transcript the turn
    /// left ahead of the store, as the member's next turn would. A projection
    /// refused as busy waits for live authority to advance. Nothing bounds
    /// the wait, so a row is never dropped for taking long; the rows are held
    /// in memory only and are lost if the process exits first. A row the
    /// session refuses for any other reason is reported and the rest
    /// continue. The GaveUp outcome and the recorded deferral are unchanged.
    ///
    /// This task is the replay a close detaches, and `replay` is its custody
    /// in the session machine. Every caller hands one over (`Some`), or has
    /// handed its own to an earlier call for the same close (`None` is never
    /// passed with rows). The task ends the custody when the last row has
    /// landed or was reported: cleanly, or as rows unrecorded when the
    /// session refused one. A task that is cancelled or panics drops the
    /// custody, which reports the replay as interrupted.
    fn replay_deferred_rows_after_give_up<B: SessionAgentBuilder + 'static>(
        service: Arc<PersistentSessionService<B>>,
        host: LiveAdapterHost,
        custody: DeferredRowsCustody,
        mut rows: std::collections::VecDeque<(
            usize,
            meerkat_core::live_adapter::LiveAdapterObservation,
        )>,
        session_id: SessionId,
        channel_id: LiveChannelId,
        replay: impl Into<Option<meerkat_runtime::meerkat_machine::LiveCloseReplayCustody>>,
    ) {
        let mut replay = replay.into();
        if rows.is_empty() {
            // Nothing to replay: what kept the rows applicable ends now, as
            // before, and the replay ends with nothing detached.
            drop(custody);
            if let Some(replay) = replay {
                tokio::spawn(replay.finish());
            }
            return;
        }
        tokio::spawn(async move {
            while let Some((index, observation)) = rows.front() {
                let advanced = service.live_authority_advanced();
                tokio::pin!(advanced);
                advanced.as_mut().enable();
                match host.apply_observation(&channel_id, observation).await {
                    Ok(outcome) => {
                        tracing::info!(
                            target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                            channel = %channel_id,
                            ?observation,
                            ?outcome,
                            "deferred live projection applied at the boundary after its close settlement gave up"
                        );
                        rows.pop_front();
                    }
                    Err(meerkat_live::LiveAdapterHostError::ProjectionError(
                        meerkat_live::LiveProjectionError::SessionBusy(_),
                    )) => {
                        if service.live_projection_turn_boundary_released(&session_id, &channel_id)
                        {
                            // A later close released the channel again: the
                            // rows wait on the boundary itself.
                            service.restore_live_projection_turn_boundary_wait(
                                &session_id,
                                &channel_id,
                            );
                            continue;
                        }
                        advanced.await;
                    }
                    Err(error) => {
                        if report_unrecorded_live_row(
                            &service,
                            &session_id,
                            &channel_id,
                            observation,
                            Some(*index),
                            &error,
                            rows.iter().skip(1).map(|(_, row)| row),
                        ) && let Some(replay) = replay.as_mut()
                        {
                            replay.mark_row_unrecorded();
                        }
                        rows.pop_front();
                    }
                }
            }
            drop(custody);
            // The one end of the replay this close detached.
            if let Some(replay) = replay {
                replay.finish().await;
            }
        });
    }

    /// The `RuntimeNotice` category recorded for a deferred live row the
    /// session refused.
    const LIVE_TRANSCRIPT_ROW_UNRECORDED_NOTICE: &str = "live_transcript_row_unrecorded";

    /// The last resort for a deferred row the session refused for a reason
    /// other than a held boundary: see [`record_unrecorded_live_row`].
    /// `later_rows` are the rows of the same list still to be applied after
    /// it. A refused output start is not reported while those rows settle
    /// the speech of its provider item (see
    /// [`later_rows_settle_item_speech`]): the session applies them by its
    /// usual rules, or refuses one and it is reported itself, so no notice
    /// names speech that lands. A second spoken segment of a provider turn
    /// whose output starts both waited behind the member turn is replayed
    /// that way: its start finds the turn's output still bound to the first
    /// segment, while its release commits under the target the start
    /// admitted.
    ///
    /// Answers whether the row was reported as not recorded (`false` for an
    /// output start left to its later rows).
    #[must_use]
    fn report_unrecorded_live_row<'a, B, L>(
        service: &Arc<PersistentSessionService<B>>,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        observation: &meerkat_core::live_adapter::LiveAdapterObservation,
        row_index: Option<usize>,
        error: &meerkat_live::LiveAdapterHostError,
        later_rows: L,
    ) -> bool
    where
        B: SessionAgentBuilder + 'static,
        L: IntoIterator<Item = &'a meerkat_core::live_adapter::LiveAdapterObservation>,
    {
        let refusal = unrecorded_live_row_refusal(error);
        if let Some(item) = output_start_item(observation)
            && later_rows_settle_item_speech(later_rows, item)
        {
            tracing::info!(
                target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                %session_id,
                channel = %channel_id,
                provider_item_id = item,
                row_index,
                refusal,
                "a refused live output start is left to the later rows that settle its provider item's speech"
            );
            return false;
        }
        record_unrecorded_live_row(
            service,
            session_id,
            channel_id,
            observation,
            row_index,
            refusal,
        );
        true
    }

    /// The provider item id of a deferred output start.
    fn output_start_item(
        observation: &meerkat_core::live_adapter::LiveAdapterObservation,
    ) -> Option<&str> {
        use meerkat_core::live_adapter::LiveAdapterObservation as Row;
        match observation {
            Row::WithContextObservation { observation, .. } => output_start_item(observation),
            Row::AssistantOutputStarted {
                provider_item_id, ..
            } => Some(provider_item_id),
            _ => None,
        }
    }

    /// Whether `later_rows` settle the speech of provider item `item`. A
    /// playback terminal (an unmeasured segment's release among them), a
    /// playback completion or a truncation of the item settles it. Text the
    /// item stages (its final transcript or its spoken transcript deltas)
    /// settles it only when a later completion of the same response records
    /// it: one that is neither cancelled nor a tool call (the session's own
    /// decision, read through `realtime_completion_records_staged_text`),
    /// with no barge-in interrupt of that response before it. An interrupt
    /// discards the text every in-flight response staged, and the session
    /// ignores the text and completions that arrive afterwards for a response
    /// it discarded. A closed channel completes nothing on its own.
    fn later_rows_settle_item_speech<'a, L>(later_rows: L, item: &str) -> bool
    where
        L: IntoIterator<Item = &'a meerkat_core::live_adapter::LiveAdapterObservation>,
    {
        use meerkat_core::live_adapter::LiveAdapterObservation as Row;
        use meerkat_core::realtime_transcript_revision::realtime_completion_records_staged_text;
        let mut staged_responses: Vec<&str> = Vec::new();
        let mut interrupted_responses: Vec<&str> = Vec::new();
        for later in later_rows {
            let mut row = later;
            while let Row::WithContextObservation { observation, .. } = row {
                row = observation;
            }
            let staged_response = match row {
                Row::AssistantPlaybackTerminalObserved {
                    provider_item_id, ..
                }
                | Row::AssistantPlaybackCompleted {
                    provider_item_id, ..
                } if provider_item_id == item => return true,
                Row::AssistantTranscriptTruncated {
                    provider_item_id, ..
                } if provider_item_id.as_deref() == Some(item) => return true,
                Row::TurnCompleted {
                    response_id: Some(response_id),
                    stop_reason,
                    ..
                } if staged_responses.contains(&response_id.as_str()) => {
                    if realtime_completion_records_staged_text(*stop_reason) {
                        return true;
                    }
                    // A cancelled or tool-call completion records none of
                    // the text its response staged.
                    staged_responses.retain(|staged| *staged != response_id.as_str());
                    continue;
                }
                // A barge-in discards every in-flight response, the one it
                // names among them, for good: the text they staged and what
                // they stage afterwards.
                Row::TurnInterrupted { response_id } => {
                    interrupted_responses.append(&mut staged_responses);
                    if let Some(response_id) = response_id.as_deref().filter(|id| !id.is_empty()) {
                        interrupted_responses.push(response_id);
                    }
                    continue;
                }
                Row::AssistantTranscriptFinal {
                    provider_item_id,
                    response_id,
                    ..
                } if provider_item_id == item => response_id,
                Row::AssistantTranscriptDelta {
                    provider_item_id,
                    response_id,
                    ..
                } if provider_item_id.as_deref() == Some(item) => response_id,
                _ => continue,
            };
            if let Some(response_id) = staged_response.as_deref().filter(|id| !id.is_empty())
                && !interrupted_responses.contains(&response_id)
            {
                staged_responses.push(response_id);
            }
        }
        false
    }

    /// A live row that is not recorded: a typed warning and a typed runtime
    /// notice in the session's transcript say so, naming the channel, the row
    /// kind, its provider item id, its position in the list its close held
    /// (when it reached one) and the refusal class, never the row's content.
    /// The notice is recorded at the session's turn boundary on its own task,
    /// so it never delays its caller; it can itself be refused.
    fn record_unrecorded_live_row<B: SessionAgentBuilder + 'static>(
        service: &Arc<PersistentSessionService<B>>,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        observation: &meerkat_core::live_adapter::LiveAdapterObservation,
        row_index: Option<usize>,
        refusal: &'static str,
    ) {
        let (row, provider_item_id) = unrecorded_live_row_identity(observation);
        tracing::warn!(
            target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
            %session_id,
            channel = %channel_id,
            row,
            provider_item_id,
            row_index,
            refusal,
            "live transcript row was refused; it is not recorded"
        );
        let payload = serde_json::json!({
            "channel_id": channel_id.to_string(),
            "row": row,
            "provider_item_id": provider_item_id,
            "row_index": row_index,
            "refusal": refusal,
        });
        let notice = meerkat_core::types::SystemNoticeMessage::with_block(
            meerkat_core::types::SystemNoticeKind::Generic,
            Some(
                "A live transcript row from a closed channel could not be recorded; its content is not in this transcript."
                    .to_owned(),
            ),
            meerkat_core::types::SystemNoticeBlock::RuntimeNotice {
                category: LIVE_TRANSCRIPT_ROW_UNRECORDED_NOTICE.to_owned(),
                detail: Some(payload.to_string()),
                payload: Some(payload),
                content: Vec::new(),
            },
        );
        let service = Arc::clone(service);
        let session_id = session_id.clone();
        tokio::spawn(async move {
            let _boundary = service
                .acquire_runtime_turn_finalization_guard(&session_id)
                .await;
            if let Err(error) = service
                .append_system_notice_under_runtime_turn_boundary(&session_id, notice.into())
                .await
            {
                tracing::warn!(
                    target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                    %session_id,
                    %error,
                    "the notice for an unrecorded live transcript row could not be recorded"
                );
            }
        });
    }

    /// The kind and provider item id of a deferred live row, for the
    /// unrecorded-row notice; never its content.
    pub(crate) fn unrecorded_live_row_identity(
        observation: &meerkat_core::live_adapter::LiveAdapterObservation,
    ) -> (&'static str, Option<&str>) {
        use meerkat_core::live_adapter::LiveAdapterObservation as Row;
        match observation {
            Row::WithContextObservation { observation, .. } => {
                unrecorded_live_row_identity(observation)
            }
            Row::UserTranscriptFinal {
                provider_item_id, ..
            } => ("user_transcript_final", provider_item_id.as_deref()),
            Row::UserContentCommitted { item_id, .. } => {
                ("user_content_committed", Some(item_id.as_str()))
            }
            Row::AssistantOutputStarted {
                provider_item_id, ..
            } => ("assistant_output_started", Some(provider_item_id.as_str())),
            Row::AssistantPlaybackTerminalObserved {
                provider_item_id, ..
            } => (
                "assistant_playback_terminal",
                Some(provider_item_id.as_str()),
            ),
            Row::AssistantPlaybackCompleted {
                provider_item_id, ..
            } => (
                "assistant_playback_completed",
                Some(provider_item_id.as_str()),
            ),
            Row::AssistantTranscriptFinal {
                provider_item_id, ..
            } => (
                "assistant_transcript_final",
                Some(provider_item_id.as_str()),
            ),
            Row::AssistantTranscriptTruncated {
                provider_item_id, ..
            } => (
                "assistant_transcript_truncated",
                provider_item_id.as_deref(),
            ),
            Row::AssistantTranscriptDelta {
                provider_item_id, ..
            } => ("assistant_transcript_delta", provider_item_id.as_deref()),
            Row::AssistantTextDelta {
                provider_item_id, ..
            } => ("assistant_text_delta", provider_item_id.as_deref()),
            _ => ("other_observation", None),
        }
    }

    /// The typed class of a deferred row's refusal, for the unrecorded-row
    /// notice; never the refusal's message.
    fn unrecorded_live_row_refusal(error: &meerkat_live::LiveAdapterHostError) -> &'static str {
        use meerkat_live::{LiveAdapterHostError as Host, LiveProjectionError as Projection};
        match error {
            Host::ProjectionError(Projection::SessionNotFound(_)) => "session_not_found",
            Host::ProjectionError(Projection::Rejected(_)) => "rejected",
            Host::ProjectionError(Projection::SessionBusy(_)) => "session_busy",
            Host::ProjectionError(Projection::SessionNotRunning(_)) => "session_not_running",
            Host::ProjectionError(
                Projection::CapabilityDisabled { code, .. } | Projection::Session { code, .. },
            ) => code,
            Host::ProjectionError(_) => "projection_refused",
            Host::ChannelNotFound(_) => "channel_not_found",
            _ => "host_refused",
        }
    }

    fn is_unmeasured_playback_release(
        observation: &meerkat_core::live_adapter::LiveAdapterObservation,
    ) -> bool {
        use meerkat_core::live_adapter::LiveAdapterObservation;
        match observation {
            LiveAdapterObservation::WithContextObservation { observation, .. } => {
                is_unmeasured_playback_release(observation)
            }
            LiveAdapterObservation::AssistantPlaybackTerminalObserved { evidence, .. } => matches!(
                evidence,
                meerkat_core::LiveAssistantPlaybackEvidence::ProviderManagedUnmeasured(_)
            ),
            _ => false,
        }
    }

    /// The realtime open-projection admission owner for `service`.
    ///
    /// Production uses the one process-wide owner, which admits a single
    /// worst-case projection at a time and refuses concurrent opens as
    /// backpressured. The facade's unit tests run many independent services in
    /// parallel in one process, so there each persistent service gets its own
    /// owner (as meerkat-openai's test factories do): a test's opens contend
    /// only with that test's own opens, never with an unrelated test's.
    #[cfg(not(test))]
    fn realtime_open_projection_admission<B: SessionAgentBuilder + 'static>(
        _service: &Arc<PersistentSessionService<B>>,
    ) -> RealtimeOpenProjectionAdmission {
        RealtimeOpenProjectionAdmission::global().clone()
    }

    #[cfg(test)]
    fn realtime_open_projection_admission<B: SessionAgentBuilder + 'static>(
        service: &Arc<PersistentSessionService<B>>,
    ) -> RealtimeOpenProjectionAdmission {
        static OWNERS: std::sync::OnceLock<
            std::sync::Mutex<std::collections::HashMap<usize, RealtimeOpenProjectionAdmission>>,
        > = std::sync::OnceLock::new();
        let key = Arc::as_ptr(service).cast::<()>() as usize;
        OWNERS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(key)
            .or_insert_with(|| {
                RealtimeOpenProjectionAdmission::new(
                    meerkat_core::image_content::REALTIME_OPEN_PROJECTION_MEMORY_BUDGET_BYTES,
                    meerkat_core::image_content::REALTIME_OPEN_PROJECTION_MEMORY_BUDGET_BYTES,
                )
                .unwrap_or_else(|_| RealtimeOpenProjectionAdmission::global().clone())
            })
            .clone()
    }

    /// Take `service`'s open-projection admission for one live open. An
    /// admission another open still holds is the typed, retryable
    /// [`RealtimeSessionOpenProjectionError::Backpressured`]; invalid limits
    /// stay an internal fault.
    fn admit_open_projection<B: SessionAgentBuilder + 'static>(
        service: &Arc<PersistentSessionService<B>>,
    ) -> Result<meerkat_core::RealtimeOpenProjectionLease, RealtimeSessionOpenProjectionError> {
        realtime_open_projection_admission(service)
            .try_acquire()
            .map_err(|error| match error {
                meerkat_core::RealtimeOpenProjectionAdmissionError::Backpressured { .. } => {
                    RealtimeSessionOpenProjectionError::Backpressured
                }
                meerkat_core::RealtimeOpenProjectionAdmissionError::InvalidLimits { .. } => {
                    SessionError::Agent(AgentError::InternalError(error.to_string())).into()
                }
            })
    }

    /// Forget the retained summaries of up to `limit` sessions other than
    /// `except`, least recently retained first, whose durable source is
    /// archived (archived, retired or destroyed) or absent. Returns how many
    /// were forgotten. An unobservable source keeps its entry: the open that
    /// would reuse it validates it again.
    #[cfg(feature = "openai-live")]
    async fn sweep_retained_live_context_summaries<B: SessionAgentBuilder + 'static>(
        service: &PersistentSessionService<B>,
        retention: &super::live_summary::LiveContextSummaryRetention,
        except: Option<&SessionId>,
        limit: usize,
    ) -> usize {
        let mut forgotten = 0;
        for session_id in retention.least_recent_sessions(except, limit) {
            if matches!(
                service.observe_live_durable_source(&session_id).await,
                Ok(meerkat_session::LiveDurableSourceObservation::Archived
                    | meerkat_session::LiveDurableSourceObservation::Absent)
            ) {
                retention.forget(&session_id);
                forgotten += 1;
            }
        }
        forgotten
    }

    /// Whether an open projection may wait behind a running turn to deliver
    /// the session's staged create-time prompt.
    #[derive(Clone, Copy)]
    enum StagedPromptDeliveryWait {
        /// The ordinary open and the summary open, which wait for the turn
        /// boundary anyway.
        BehindRunningTurn,
        /// The mirrored-channel open and the concurrent summary open, which
        /// never wait behind a running turn: the boundary is only tried.
        NeverBehindRunningTurn,
    }

    impl<B: SessionAgentBuilder + 'static> LiveOrchestrator<'_, B> {
        fn recovery_context(&self) -> RecoveryContext<'_, B> {
            RecoveryContext {
                service: self.service,
                runtime_adapter: self.runtime_adapter,
                realm_id: self.realm_id,
                instance_id: self.instance_id,
                backend: self.backend,
                default_llm_client: self.default_llm_client.clone(),
                agent_llm_client_decorator: self.agent_llm_client_decorator.clone(),
                external_tools: self.external_tools.clone(),
                config_runtime: self.config_runtime.clone(),
            }
        }

        /// Take back the runtime registration a failed recovery created.
        /// The session was not archived: it keeps what it owns
        /// ([`ArchiveRuntimeCleanup::run_runtime_only`]).
        async fn cleanup_recovered_runtime_if_new(
            &self,
            session_id: &SessionId,
            runtime_was_registered: bool,
        ) -> Result<(), SessionError> {
            if runtime_was_registered {
                return Ok(());
            }
            self.archive_runtime_cleanup
                .run_runtime_only(session_id)
                .await
        }

        /// Promote a staged (deferred) session into the live service map
        /// without running a turn, so realtime-open paths can find it.
        pub async fn materialize_staged_session_for_realtime_open(
            &self,
            session_id: &SessionId,
        ) -> Result<(), SessionError> {
            let pending_session = match self.staged_sessions.begin_promotion(session_id).await {
                Ok(slot) => slot,
                Err(StagedLifecycleError::AlreadyPromoting(_)) => {
                    return Err(SessionError::Busy {
                        id: session_id.clone(),
                    });
                }
                Err(e) => {
                    return Err(SessionError::Agent(
                        meerkat_core::error::AgentError::InternalError(format!(
                            "staged session lifecycle error for {session_id}: {e}"
                        )),
                    ));
                }
            };

            let Some(slot) = pending_session else {
                return Ok(());
            };

            let staged_capacity_admission =
                take_staged_capacity_admission(self.staged_capacity_admissions, session_id);
            let mut promotion_cleanup = PendingPromotionCleanup::new(
                Arc::clone(self.staged_sessions),
                Arc::clone(self.staged_capacity_admissions),
                session_id,
                &slot,
                staged_capacity_admission,
            );

            let crate::PromotingSlot {
                build_config,
                labels,
                deferred_prompt,
                deferred_injected_context,
                ..
            } = slot;
            // Realtime-open promotion stages the deferred prompt as a pending
            // continuation, and the pending-continuation turn lane rejects
            // injected context (there is no StartTurnRequest to carry it).
            // Fail closed rather than silently dropping the deferred
            // injected context; `promotion_cleanup` restores the staged slot
            // on this early return, so a later `turn/start` promotion still
            // delivers it.
            if !deferred_injected_context.is_empty() {
                return Err(SessionError::Unsupported(
                    "a deferred session created with injected_context cannot be promoted by \
                     realtime open; promote it with turn/start"
                        .to_string(),
                ));
            }
            let mut build_config = *build_config;

            if build_config.llm_client_override.is_none()
                && let Some(client) = self.default_llm_client.as_ref()
            {
                build_config.llm_client_override = Some(Arc::clone(client));
                promotion_cleanup.update_build_config(&build_config);
            }

            let runtime_generation = if build_config.config_generation.is_none() {
                if let Some(runtime) = self.config_runtime.as_ref() {
                    runtime.get().await.ok().map(|snapshot| snapshot.generation)
                } else {
                    None
                }
            } else {
                None
            };

            let mut build = build_config.to_session_build_options();
            build.realm_id = build.realm_id.or_else(|| self.realm_id.cloned());
            build.instance_id = build
                .instance_id
                .or_else(|| self.instance_id.map(ToString::to_string));
            build.backend = build.backend.or_else(|| {
                self.backend
                    .and_then(meerkat_core::RecoveryBackendKind::parse)
            });
            build.config_generation = build.config_generation.or(runtime_generation);

            let (prompt, deferred_prompt_policy) = match deferred_prompt {
                Some(prompt) => (prompt, DeferredPromptPolicy::Stage),
                None => (
                    ContentInput::Text(String::new()),
                    DeferredPromptPolicy::Discard,
                ),
            };

            let create_req = CreateSessionRequest {
                injected_context: Vec::new(),
                model: build_config.model.clone(),
                prompt,
                system_prompt: build_config.system_prompt.clone(),
                max_tokens: build_config.max_tokens,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy,
                build: Some(build),
                labels,
            };

            let admission = match promotion_cleanup.take_staged_capacity_admission() {
                Some(adm) => adm,
                None => self.service.reserve_create_session_admission().await?,
            };
            match crate::session_runtime::staged_promotion::materialize_session_actor_unattached_with_actor_slot(
                self.service,
                self.runtime_adapter,
                create_req,
                admission,
            )
            .await
            .map(|(result, actor_witness_slot)| {
                (self.actor_witness_capture)(result.session_id.clone(), actor_witness_slot);
                result
            }) {
                Ok(_) => {
                    promotion_cleanup.mark_materialized();
                    let _ = promotion_cleanup.finish_now().await;
                    promotion_cleanup.disarm();
                    Ok(())
                }
                Err(error) => {
                    if let Err(replenish_error) = promotion_cleanup
                        .replenish_staged_capacity_admission(self.service)
                        .await
                    {
                        promotion_cleanup.restore_now().await;
                        return Err(combine_staged_materialization_replenish_errors(
                            error,
                            replenish_error,
                        ));
                    }
                    promotion_cleanup.restore_now().await;
                    Err(error)
                }
            }
        }

        /// Refuse, on a [`LiveSessionAddressing::SessionScoped`] surface, to
        /// open a live channel on a mob member's session, live or not. A
        /// session-scoped open checks nothing of the member, while the mob's
        /// member live surface opens only an eligible member that is not
        /// retiring, in cleanup or revoke, or Broken. The read is the
        /// authoritative durable metadata view (no transcript rows); a
        /// session without durable metadata is no member's and is left to
        /// the open's own lookups.
        pub async fn refuse_mob_member_session_by_id(
            &self,
            session_id: &SessionId,
        ) -> Result<(), SessionError> {
            if self.session_addressing != LiveSessionAddressing::SessionScoped {
                return Ok(());
            }
            let Some(metadata) = self
                .service
                .load_authoritative_session_metadata(session_id)
                .await?
            else {
                return Ok(());
            };
            match metadata.mob_member_binding() {
                Some(binding) => Err(SessionError::mob_member_session_addressed_by_id(
                    session_id,
                    &binding.mob_id,
                    &binding.member,
                )),
                None => Ok(()),
            }
        }

        /// A live open that finds the session's create-time prompt still
        /// staged (a deferred session whose first interaction is this open)
        /// delivers it now: the `RunStarted` hooks a turn carrying it would
        /// run admit it, and it is committed as the session's newest user row
        /// before the realtime seed is read, so the realtime model receives
        /// it once. A hook that refuses it keeps it staged for the first text
        /// turn, and the open goes ahead without it: the answer is `true`,
        /// which the open result reports as the `staged_prompt_refused`
        /// advisory. An open that never waits behind a running turn only
        /// tries the turn boundary; a held one delivers nothing (a turn in
        /// flight has consumed the prompt already). Only the open projections
        /// call this; refresh never does.
        async fn deliver_staged_prompt_for_open(
            &self,
            session_id: &SessionId,
            wait: StagedPromptDeliveryWait,
        ) -> Result<bool, SessionError> {
            let delivery = match wait {
                StagedPromptDeliveryWait::BehindRunningTurn => {
                    self.service
                        .deliver_staged_prompt_for_live_open(session_id)
                        .await?
                }
                StagedPromptDeliveryWait::NeverBehindRunningTurn => {
                    self.service
                        .try_deliver_staged_prompt_for_live_open(session_id)
                        .await?
                }
            };
            if let meerkat_session::StagedPromptLiveOpenDelivery::Refused(refusal) = delivery {
                tracing::warn!(
                    %session_id,
                    %refusal,
                    "a run-start hook refused the staged create-time prompt at live open; it stays staged for the first text turn"
                );
                return Ok(true);
            }
            Ok(false)
        }

        /// Recover a persisted-only session into the live service map so
        /// realtime-open paths can resolve it. Materializes a deferred
        /// staged session in place; falls back to durable-snapshot
        /// rebuild for fully archived-but-resumable sessions.
        ///
        /// Presence is read without an actor command: a live member that is
        /// mid-turn answers none until the turn ends, and the channel mint
        /// only needs the registration to exist and the store's lifecycle
        /// authority to still be live.
        ///
        /// A [`LiveSessionAddressing::SessionScoped`] surface never restores
        /// a mob member's session from storage: that would register and
        /// materialize the member's session outside its mob's custody,
        /// whose restore may have deferred it. It refuses with
        /// [`SessionError::mob_member_session_addressed_by_id`] before
        /// anything is created. A member session that is live already is
        /// found above and is not restored here; opening a channel on it is
        /// refused at the open ([`Self::refuse_mob_member_session_by_id`]).
        pub async fn recover_live_session_for_realtime_open(
            &self,
            session_id: &SessionId,
        ) -> Result<(), SessionError> {
            if self
                .service
                .live_session_present_for_realtime_open(session_id)
                .await?
            {
                return Ok(());
            }

            // Member actors and their ingress are materialized together by
            // MobMachine. If release raced the wake, local recovery would
            // create an actor without the mob's ingress or runtime bindings.
            if self.session_addressing == LiveSessionAddressing::MobMember {
                return Err(SessionError::NotFound {
                    id: session_id.clone(),
                });
            }

            if self.staged_sessions.contains(session_id).await {
                Box::pin(self.materialize_staged_session_for_realtime_open(session_id)).await?;
                return Ok(());
            }

            let recovery_ctx = self.recovery_context();
            let session = recovery_ctx
                .load_persisted_session(session_id)
                .await?
                .ok_or_else(|| SessionError::NotFound {
                    id: session_id.clone(),
                })?;
            let metadata = session.restored_metadata()?.ok_or_else(|| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "session {session_id} is missing session metadata"
                )))
            })?;
            if self.session_addressing == LiveSessionAddressing::SessionScoped
                && let Some(binding) = metadata.mob_member_binding
            {
                return Err(SessionError::mob_member_session_addressed_by_id(
                    session_id,
                    &binding.mob_id,
                    &binding.member,
                ));
            }
            let keep_alive = metadata.keep_alive;
            let recovery_overrides = SurfaceSessionRecoveryOverrides {
                keep_alive: Some(keep_alive),
                ..Default::default()
            };
            let recovered = recovery_ctx
                .recovered_create_request_with_runtime_binding_mode(
                    session_id,
                    session,
                    recovery_overrides,
                    RecoveryRuntimeBindingMode::LocalResources,
                )
                .await
                .map_err(recovery_error_to_session_error)?;
            let runtime_was_registered = recovered.runtime_was_registered;
            let admission = self.service.reserve_create_session_admission().await?;
            if let Err(error) = self
                .service
                .create_session_with_reserved_admission(recovered.request, admission)
                .await
            {
                return match self
                    .cleanup_recovered_runtime_if_new(session_id, runtime_was_registered)
                    .await
                {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(combine_recovery_materialization_cleanup_errors(
                        error,
                        cleanup_error,
                    )),
                };
            }

            Ok(())
        }

        /// Project the owning live session into the provider-backed realtime
        /// open seam, optionally selecting a bounded canonical seed.
        pub async fn realtime_session_open_projection(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            seed_window: Option<LiveSeedWindow>,
        ) -> Result<RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError> {
            // Acquire process-wide custody before the persistent service can
            // hydrate blob-backed image history. The take-once slot carried on
            // the returned config transfers this same lease through provider
            // seed acknowledgement; no payload-bearing waiter is queued.
            let open_projection_lease = admit_open_projection(self.service)?;
            Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
            let staged_prompt_refused = Box::pin(self.deliver_staged_prompt_for_open(
                session_id,
                StagedPromptDeliveryWait::BehindRunningTurn,
            ))
            .await?;
            let (session, canonical_user_image_decoded_bytes) = match self
                .service
                .export_realtime_open_session_snapshot_with_image_usage(session_id)
                .await
            {
                Ok(snapshot) => snapshot,
                Err(SessionError::NotFound { .. }) => {
                    Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
                    self.service
                        .export_realtime_open_session_snapshot_with_image_usage(session_id)
                        .await?
                }
                Err(error) => return Err(error.into()),
            };
            let visible_tools = self.service.live_visible_tool_defs(session_id).await?;
            self.realtime_open_projection_from_snapshot(
                session_id,
                turning_mode,
                seed_window,
                open_projection_lease,
                session,
                canonical_user_image_decoded_bytes,
                visible_tools,
                staged_prompt_refused,
            )
            .await
        }

        /// [`Self::realtime_session_open_projection`] for a channel whose
        /// provider receives committed rows after its seed through the
        /// live-context mirror (experimental strict channels). It never waits
        /// behind a member's running turn: with no turn in flight it projects
        /// exactly what the ordinary open projects, a staged create-time
        /// prompt delivered first; with a turn in flight it delivers nothing,
        /// seeds from the committed boundary and the published tool
        /// definitions, and the turn's rows reach the channel through the
        /// mirror once its boundary commits.
        pub async fn realtime_session_open_projection_for_mirrored_channel(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            seed_window: Option<LiveSeedWindow>,
        ) -> Result<RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError> {
            self.realtime_open_projection_without_waiting_for_turn(
                session_id,
                turning_mode,
                seed_window,
            )
            .await
        }

        /// The open projection behind
        /// [`Self::realtime_session_open_projection_for_mirrored_channel`].
        async fn realtime_open_projection_without_waiting_for_turn(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            seed_window: Option<LiveSeedWindow>,
        ) -> Result<RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError> {
            let open_projection_lease = admit_open_projection(self.service)?;
            Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
            let staged_prompt_refused = Box::pin(self.deliver_staged_prompt_for_open(
                session_id,
                StagedPromptDeliveryWait::NeverBehindRunningTurn,
            ))
            .await?;
            let snapshot = match self
                .service
                .export_realtime_open_session_snapshot_without_waiting_for_turn(session_id)
                .await
            {
                Ok(snapshot) => snapshot,
                Err(SessionError::NotFound { .. }) => {
                    Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
                    self.service
                        .export_realtime_open_session_snapshot_without_waiting_for_turn(session_id)
                        .await?
                }
                Err(error) => return Err(error.into()),
            };
            let (session, canonical_user_image_decoded_bytes, visible_tools) = match snapshot {
                meerkat_session::RealtimeOpenSnapshot::Settled {
                    session,
                    canonical_user_image_decoded_bytes,
                } => {
                    let visible_tools = self.service.live_visible_tool_defs(session_id).await?;
                    (session, canonical_user_image_decoded_bytes, visible_tools)
                }
                meerkat_session::RealtimeOpenSnapshot::CommittedBoundary {
                    session,
                    canonical_user_image_decoded_bytes,
                } => {
                    let visible_tools = self
                        .service
                        .published_live_visible_tool_defs(session_id)
                        .await?;
                    (session, canonical_user_image_decoded_bytes, visible_tools)
                }
            };
            self.realtime_open_projection_from_snapshot(
                session_id,
                turning_mode,
                seed_window,
                open_projection_lease,
                session,
                canonical_user_image_decoded_bytes,
                visible_tools,
                staged_prompt_refused,
            )
            .await
        }

        /// The config-only refresh projection for one channel, never waiting
        /// behind the member's running turn. It reads the history-free refresh
        /// export: canonical System drift data, content identities and
        /// tombstones and the rewrite generation, but no Open reservation, no
        /// media hydration and no replay seed. With a turn in flight it is
        /// built from the committed boundary and the published tool
        /// definitions, and the durable resync is deferred to the turn
        /// boundary (`Self::release_live_resync_at_turn_boundary`).
        ///
        /// `llm_identity` is the identity the channel is bound to
        /// ([`MeerkatMachine::live_channel_binding`]); the session's text
        /// identity is never substituted for it.
        pub async fn live_refresh_config_for_channel(
            &self,
            session_id: &SessionId,
            channel_id: &LiveChannelId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            llm_identity: SessionLlmIdentity,
        ) -> Result<RealtimeSessionOpenConfig, RealtimeSessionOpenProjectionError> {
            Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
            let snapshot = match self
                .service
                .export_realtime_refresh_session_snapshot_without_waiting_for_turn(session_id)
                .await
            {
                Ok(snapshot) => snapshot,
                Err(SessionError::NotFound { .. }) => {
                    Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
                    self.service
                        .export_realtime_refresh_session_snapshot_without_waiting_for_turn(
                            session_id,
                        )
                        .await?
                }
                Err(error) => return Err(RealtimeSessionOpenProjectionError::Session(error)),
            };
            let (session, visible_tools) = match snapshot {
                meerkat_session::RealtimeRefreshSnapshot::Settled(session) => {
                    let visible_tools = self.service.live_visible_tool_defs(session_id).await?;
                    (session, visible_tools)
                }
                meerkat_session::RealtimeRefreshSnapshot::CommittedBoundary(session) => {
                    let visible_tools = self
                        .service
                        .published_live_visible_tool_defs(session_id)
                        .await?;
                    self.release_live_resync_at_turn_boundary(session_id, channel_id);
                    (session, visible_tools)
                }
            };
            Self::refresh_config_from_session(turning_mode, llm_identity, visible_tools, &session)
        }

        /// Release, at the member's turn boundary, the durable resync a
        /// refresh deferred because a turn was in flight. The release is a
        /// typed outcome of the boundary (or of the channel's close before
        /// it), never a timer.
        fn release_live_resync_at_turn_boundary(
            &self,
            session_id: &SessionId,
            channel_id: &LiveChannelId,
        ) {
            let pending = self
                .service
                .defer_live_resync_to_turn_boundary(session_id, channel_id);
            let service = Arc::clone(self.service);
            tokio::spawn(async move {
                let session_id = pending.session_id().clone();
                let channel_id = pending.channel_id().clone();
                match service.release_live_resync_at_turn_boundary(pending).await {
                    Ok(release) => tracing::debug!(
                        target: "meerkat::session_runtime::live_orchestration",
                        %session_id,
                        ?channel_id,
                        ?release,
                        "deferred live refresh resync released at the turn boundary"
                    ),
                    Err(error) => tracing::warn!(
                        target: "meerkat::session_runtime::live_orchestration",
                        %session_id,
                        ?channel_id,
                        %error,
                        "deferred live refresh resync failed at the turn boundary"
                    ),
                }
            });
        }

        fn refresh_config_from_session(
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            llm_identity: SessionLlmIdentity,
            visible_tools: Vec<meerkat_core::ToolDef>,
            session: &meerkat_core::Session,
        ) -> Result<RealtimeSessionOpenConfig, RealtimeSessionOpenProjectionError> {
            let transcript_rewrite_generation = session
                .transcript_rewrite_generation()
                .map_err(|err| SessionError::Agent(AgentError::InternalError(err.to_string())))?;
            Ok(RealtimeSessionOpenConfig::for_refresh_from_messages(
                turning_mode,
                llm_identity,
                visible_tools,
                session.messages(),
            )?
            .with_user_content_identities(session.realtime_user_content_identities())
            .with_user_content_tombstones(session.realtime_user_content_tombstones())
            .with_transcript_rewrite_generation(transcript_rewrite_generation))
        }

        #[allow(clippy::too_many_arguments)]
        async fn realtime_open_projection_from_snapshot(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            seed_window: Option<LiveSeedWindow>,
            open_projection_lease: meerkat_core::RealtimeOpenProjectionLease,
            session: meerkat_core::Session,
            canonical_user_image_decoded_bytes: usize,
            visible_tools: Vec<meerkat_core::ToolDef>,
            staged_prompt_refused: bool,
        ) -> Result<RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError> {
            let llm_identity = self.service.live_session_llm_identity(session_id).await?;
            let transcript_rewrite_generation = session
                .transcript_rewrite_generation()
                .map_err(|err| SessionError::Agent(AgentError::InternalError(err.to_string())))?;
            let seed_projection = match seed_window {
                Some(window) => realtime_projection_messages_with_window(&session, window)?,
                None => LiveSeedMessageProjection {
                    messages: realtime_projection_messages(&session)?,
                    status: LiveSeedProjectionStatus::Complete,
                },
            };
            let open_config = RealtimeSessionOpenConfig::for_open_from_messages(
                turning_mode,
                llm_identity,
                visible_tools,
                seed_projection.messages,
                session.messages(),
            )?
            .with_open_projection_lease(open_projection_lease)
            .with_user_content_identities(session.realtime_user_content_identities())
            .with_user_content_tombstones(session.realtime_user_content_tombstones())
            .with_canonical_user_image_decoded_bytes(canonical_user_image_decoded_bytes)
            .with_transcript_rewrite_generation(transcript_rewrite_generation);
            Ok(RealtimeSessionOpenProjection {
                open_config,
                seed_status: seed_projection.status,
                owner_session_id: session_id.clone(),
                staged_prompt_refused,
                #[cfg(feature = "openai-live")]
                summary: None,
                #[cfg(feature = "openai-live")]
                member_turn_reasoning: None,
            })
        }

        /// Project a factual summary of the entire current model window. Media
        /// references remain typed references: summary production does not
        /// replay or hydrate images into the audio-only provider.
        #[cfg(feature = "openai-live")]
        pub(crate) async fn live_open_summary_projection_for_session(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            policy: &super::live_summary::LiveContextSummaryPolicy,
        ) -> Result<RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError> {
            let lease = admit_open_projection(self.service)?;
            Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
            let staged_prompt_refused = Box::pin(self.deliver_staged_prompt_for_open(
                session_id,
                StagedPromptDeliveryWait::BehindRunningTurn,
            ))
            .await?;
            let session = self
                .service
                .export_realtime_refresh_session_snapshot(session_id)
                .await?;
            let identity = self.service.live_session_llm_identity(session_id).await?;
            let tools = self.service.live_visible_tool_defs(session_id).await?;
            let generation = session
                .transcript_rewrite_generation()
                .map_err(super::live_summary::LiveContextSummaryError::from)?;
            let config = RealtimeSessionOpenConfig::for_open_from_messages(
                turning_mode,
                identity,
                tools,
                session
                    .messages_for_model_boundary()
                    .map_err(|error| SessionError::Agent(error.into()))?,
                session.messages(),
            )?
            .with_open_projection_lease(lease)
            .with_user_content_identities(session.realtime_user_content_identities())
            .with_user_content_tombstones(session.realtime_user_content_tombstones())
            .with_transcript_rewrite_generation(generation);
            let summary = policy
                .summarize(
                    session,
                    &config,
                    Arc::new(super::live_summary::ServiceLiveSummarySource(Arc::clone(
                        self.service,
                    ))),
                )
                .await?;
            self.validate_live_summary_current(&summary).await?;
            self.retain_live_context_summary(policy, &summary);
            Ok(RealtimeSessionOpenProjection {
                open_config: config,
                seed_status: LiveSeedProjectionStatus::Summarized,
                owner_session_id: session_id.clone(),
                staged_prompt_refused,
                summary: Some(summary),
                member_turn_reasoning: None,
            })
        }

        /// Admit a concurrent (open-media-first) summary bootstrap.
        ///
        /// Only the live session recovery the channel mint needs (stale live
        /// discard, staged or durable rematerialization), the delivery of a
        /// staged create-time prompt when no turn holds the session's turn
        /// boundary (only tried, never waited for), and a body-free read of
        /// the committed boundary happen here. The transcript body is read,
        /// proved against that boundary, and summarized inside the preparation
        /// job after the pending channel has been handed back, so an open on a
        /// large or busy session never waits on session materialization.
        #[cfg(feature = "openai-live")]
        pub(crate) async fn live_open_concurrent_summary_projection_for_session(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            policy: &super::live_summary::LiveContextSummaryPolicy,
        ) -> Result<
            (
                RealtimeSessionOpenProjection,
                super::live_summary::LiveContextSummaryBoundary,
            ),
            RealtimeSessionOpenProjectionError,
        > {
            Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
            let staged_prompt_refused = Box::pin(self.deliver_staged_prompt_for_open(
                session_id,
                StagedPromptDeliveryWait::NeverBehindRunningTurn,
            ))
            .await?;
            let committed = self
                .service
                .observe_live_context_committed_boundary(session_id)
                .await?;
            let identity = self.service.live_session_llm_identity(session_id).await?;
            let boundary = policy.admit_committed_boundary(
                session_id,
                &committed,
                identity.clone(),
                Arc::new(super::live_summary::ConcurrentServiceLiveSummarySource(
                    Arc::clone(self.service),
                )),
            );
            let lease = admit_open_projection(self.service)?;
            let config =
                RealtimeSessionOpenConfig::new(turning_mode, identity, Vec::new(), Vec::new())?
                    .with_open_projection_lease(lease)
                    .with_transcript_rewrite_generation(committed.rewrite_generation());
            Ok((
                RealtimeSessionOpenProjection {
                    open_config: config,
                    seed_status: LiveSeedProjectionStatus::ContextPending,
                    owner_session_id: session_id.clone(),
                    staged_prompt_refused,
                    summary: None,
                    member_turn_reasoning: None,
                },
                boundary,
            ))
        }

        #[cfg(feature = "openai-live")]
        async fn validate_live_summary_current(
            &self,
            summary: &super::live_summary::LiveContextSummary,
        ) -> Result<(), RealtimeSessionOpenProjectionError> {
            let current = self
                .service
                .export_realtime_refresh_session_snapshot(summary.session_id())
                .await?;
            let identity = self
                .service
                .live_session_llm_identity(summary.session_id())
                .await?;
            summary.validate_current(&current, &identity)?;
            Ok(())
        }

        /// Compatibility wrapper retaining the pre-window full-history config.
        pub async fn realtime_session_open_config(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
        ) -> Result<RealtimeSessionOpenConfig, RealtimeSessionOpenProjectionError> {
            self.realtime_session_open_projection(session_id, turning_mode, None)
                .await
                .map(|projection| projection.open_config)
        }

        /// Build a live open config for a session that may be deferred
        /// (no turns yet).
        pub async fn live_open_config_for_session(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
        ) -> Result<RealtimeSessionOpenConfig, RealtimeSessionOpenProjectionError> {
            self.realtime_session_open_config(session_id, turning_mode)
                .await
        }

        /// Build a live-open projection with an optional per-open seed window.
        pub async fn live_open_projection_for_session(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
            seed_window: Option<LiveSeedWindow>,
        ) -> Result<RealtimeSessionOpenProjection, RealtimeSessionOpenProjectionError> {
            self.realtime_session_open_projection(session_id, turning_mode, seed_window)
                .await
        }

        /// Build an in-place refresh projection without hydrating or replaying
        /// canonical history. Provider refresh consumes identity, tools, and
        /// provider-owned config only. Canonical System-message drift forces
        /// close + reopen; open/reconnect remains the sole history hydration
        /// boundary.
        pub async fn live_refresh_config_for_session(
            &self,
            session_id: &SessionId,
            turning_mode: meerkat_contracts::RealtimeTurningMode,
        ) -> Result<RealtimeSessionOpenConfig, RealtimeSessionOpenProjectionError> {
            Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
            let session = match self
                .service
                .export_realtime_refresh_session_snapshot(session_id)
                .await
            {
                Ok(session) => session,
                Err(SessionError::NotFound { .. }) => {
                    Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
                    self.service
                        .export_realtime_refresh_session_snapshot(session_id)
                        .await?
                }
                Err(error) => return Err(RealtimeSessionOpenProjectionError::Session(error)),
            };
            let llm_identity = self.service.live_session_llm_identity(session_id).await?;
            let visible_tools = self.service.live_visible_tool_defs(session_id).await?;
            Self::refresh_config_from_session(turning_mode, llm_identity, visible_tools, &session)
        }

        /// Resolve the LLM identity that a new live channel will bind to
        /// before generated `live/open` admission records it.
        pub async fn live_llm_identity_for_session(
            &self,
            session_id: &SessionId,
        ) -> Result<SessionLlmIdentity, SessionError> {
            if let Some(info) = self
                .staged_sessions
                .try_info(session_id)
                .await
                .map_err(|err| SessionError::Agent(AgentError::InternalError(err.to_string())))?
            {
                return Ok(info.effective_llm_identity);
            }
            Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
            match self.service.live_session_llm_identity(session_id).await {
                Ok(identity) => Ok(identity),
                Err(SessionError::NotFound { .. }) => {
                    Box::pin(self.recover_live_session_for_realtime_open(session_id)).await?;
                    self.service.live_session_llm_identity(session_id).await
                }
                Err(error) => Err(error),
            }
        }

        /// Pre-flight checks for `live/open` before any infra is minted.
        pub async fn precheck_live_open(
            &self,
            session_id: &SessionId,
        ) -> Result<(), LiveOpenPrecheckError> {
            let map_lookup_err = |err: SessionError| LiveOpenPrecheckError::SessionLookup {
                session_id: session_id.clone(),
                source: err,
            };
            if let Some(info) = self
                .staged_sessions
                .try_info(session_id)
                .await
                .map_err(|err| {
                    map_lookup_err(SessionError::Agent(AgentError::InternalError(
                        err.to_string(),
                    )))
                })?
            {
                return precheck_identity(&info.effective_llm_identity);
            }
            Box::pin(self.recover_live_session_for_realtime_open(session_id))
                .await
                .map_err(map_lookup_err)?;
            let identity = match self.service.live_session_llm_identity(session_id).await {
                Ok(identity) => identity,
                Err(SessionError::NotFound { .. }) => {
                    Box::pin(self.recover_live_session_for_realtime_open(session_id))
                        .await
                        .map_err(map_lookup_err)?;
                    self.service
                        .live_session_llm_identity(session_id)
                        .await
                        .map_err(map_lookup_err)?
                }
                Err(other) => return Err(map_lookup_err(other)),
            };
            precheck_identity(&identity)
        }

        /// Close a live channel after a config rejection.
        ///
        /// Every sub-step fault propagates as a typed
        /// [`LiveChannelCloseFailure`] so the caller records it in the
        /// propagation report instead of laundering it into tracing while
        /// counting the channel as cleanly closed.
        async fn close_live_channel_for_config_rejection(
            &self,
            host: &meerkat_live::LiveAdapterHost,
            session_id: &SessionId,
            channel_id: &meerkat_live::LiveChannelId,
            reason: meerkat_core::live_adapter::LiveConfigRejectionReason,
            context: &'static str,
        ) -> Result<(), LiveChannelCloseFailure> {
            let observation = host
                .signal_terminal_error_observed(
                    channel_id,
                    meerkat_core::live_adapter::LiveAdapterErrorCode::ConfigRejected { reason },
                )
                .await
                .map_err(|err| {
                    tracing::warn!(
                        target: "meerkat::session_runtime::live_orchestration",
                        ?channel_id,
                        ?session_id,
                        ?err,
                        context,
                        "failed to signal terminal error on live channel after config rejection"
                    );
                    LiveChannelCloseFailure::SignalFailed(err.to_string())
                })?;
            host.prepare_channel_physical_close(&observation)
                .await
                .map_err(|err| {
                    tracing::warn!(
                        target: "meerkat::session_runtime::live_orchestration",
                        ?channel_id,
                        ?session_id,
                        ?err,
                        context,
                        "physical adapter close failed before config-rejection terminal authority"
                    );
                    LiveChannelCloseFailure::HostCommitFailed(err.to_string())
                })?;
            let authority = self
                .runtime_adapter
                .resolve_live_close_result(session_id, &observation)
                .await
                .map_err(|err| {
                    tracing::warn!(
                        target: "meerkat::session_runtime::live_orchestration",
                        ?channel_id,
                        ?session_id,
                        ?err,
                        context,
                        "live close authority rejected config-rejection terminal cleanup"
                    );
                    LiveChannelCloseFailure::CloseAuthorityRejected(err.to_string())
                })?;
            let Some(close_commit_authority) = authority.channel_close_commit_authority() else {
                tracing::warn!(
                    target: "meerkat::session_runtime::live_orchestration",
                    ?channel_id,
                    ?session_id,
                    context,
                    "live close authority omitted config-rejection host commit handoff"
                );
                return Err(LiveChannelCloseFailure::CommitHandoffMissing);
            };
            host.commit_channel_close_observation(&observation, close_commit_authority)
                .await
                .map_err(|err| {
                    tracing::warn!(
                        target: "meerkat::session_runtime::live_orchestration",
                        ?channel_id,
                        ?session_id,
                        ?err,
                        context,
                        "host close commit failed after config-rejection generated terminal cleanup"
                    );
                    LiveChannelCloseFailure::HostCommitFailed(err.to_string())
                })
        }

        /// Close active live channels for a session after its durable LLM
        /// identity changes in a way the provider session cannot refresh in
        /// place. This is the session-scoped sibling of
        /// `propagate_config_to_live_channels`: both paths compare the
        /// generated live-open bound identity of a session-following channel
        /// against the new session identity and close through generated
        /// live-close authority. A channel opened under an independently
        /// selected execution profile is governed by that profile, not by the
        /// session identity, and is left as it is.
        pub async fn close_live_channels_for_identity_change(
            &self,
            session_id: &SessionId,
            new_identity: &SessionLlmIdentity,
        ) -> LiveConfigPropagationReport {
            let mut report = LiveConfigPropagationReport::default();
            let Some(host) = self.host.as_ref() else {
                return report;
            };
            let channels = host.active_channels().await;
            for channel_id in channels {
                let Some(channel_session_id) = self
                    .runtime_adapter
                    .live_session_for_active_channel(&channel_id)
                    .await
                else {
                    continue;
                };
                if &channel_session_id != session_id {
                    continue;
                }
                let binding = match self
                    .runtime_adapter
                    .live_channel_binding(session_id, &channel_id)
                    .await
                {
                    Ok(Some(binding)) => binding,
                    Ok(None) => {
                        let reason = meerkat_core::live_adapter::LiveConfigRejectionReason::Other {
                            detail: "missing generated live-channel bound identity authority"
                                .to_string(),
                        };
                        match self
                            .close_live_channel_for_config_rejection(
                                host,
                                session_id,
                                &channel_id,
                                reason,
                                "missing_generated_identity",
                            )
                            .await
                        {
                            Ok(()) => report.closed.push(session_id.clone()),
                            Err(failure) => {
                                report.close_failed.push((session_id.clone(), failure));
                            }
                        }
                        continue;
                    }
                    Err(err) => {
                        let reason = meerkat_core::live_adapter::LiveConfigRejectionReason::Other {
                            detail: format!(
                                "generated live-channel bound identity authority lookup failed: {err}"
                            ),
                        };
                        match self
                            .close_live_channel_for_config_rejection(
                                host,
                                session_id,
                                &channel_id,
                                reason,
                                "generated_identity_lookup_failed",
                            )
                            .await
                        {
                            Ok(()) => report.closed.push(session_id.clone()),
                            Err(failure) => {
                                report.close_failed.push((session_id.clone(), failure));
                            }
                        }
                        continue;
                    }
                };
                if !binding.follows_session_identity() {
                    report
                        .skipped
                        .push((session_id.clone(), LiveHotSwapSkipReason::NoOpOrOverride));
                    continue;
                }
                let bound_identity = binding.identity();
                if !live_channel_requires_close_for_identity_change(bound_identity, new_identity) {
                    report
                        .skipped
                        .push((session_id.clone(), LiveHotSwapSkipReason::NoOpOrOverride));
                    continue;
                }
                let reason = live_channel_identity_swap_reason(bound_identity, new_identity);
                let context = live_channel_identity_swap_context(bound_identity, new_identity);
                match self
                    .close_live_channel_for_config_rejection(
                        host,
                        session_id,
                        &channel_id,
                        reason,
                        context,
                    )
                    .await
                {
                    Ok(()) => report.closed.push(session_id.clone()),
                    Err(failure) => report.close_failed.push((session_id.clone(), failure)),
                }
            }
            report
        }

        /// Fan out `Refresh` (or `Close` if the new resolved model is no
        /// longer realtime-capable, or if the model/provider was
        /// swapped) to every active live channel that follows its session's
        /// identity. A channel opened under an independently selected
        /// execution profile is skipped: its identity is governed by that
        /// profile, not by the session. Per-channel faults are
        /// recorded as typed entries in the returned
        /// [`LiveConfigPropagationReport`] (`swap_failed`, `refresh_failed`,
        /// `close_failed`) — never swallowed via tracing alone.
        ///
        /// G5 (P1) revisited: a `config/patch agent.model` is a global
        /// policy change. Every session whose current live identity
        /// differs from the new global is hot-swapped to the new global
        /// (see [`should_apply_global_model_hot_swap`]). This includes
        /// sessions that pinned a model at `session/create` time —
        /// without a typed override marker on `SessionMetadata` we
        /// cannot reliably distinguish "user pinned at create" from
        /// "user reconfigured mid-session", and treating the global as
        /// authoritative is the correct default for an explicit global
        /// policy change. Sessions that need a sticky override should
        /// issue a session-scoped reconfigure after the patch.
        pub async fn propagate_config_to_live_channels(&self) -> LiveConfigPropagationReport {
            let mut report = LiveConfigPropagationReport::default();
            let Some(host) = self.host.as_ref() else {
                return report;
            };
            let channels = host.active_channels().await;
            let mut unique_sessions: Vec<SessionId> = Vec::new();
            for channel_id in &channels {
                if let Some(session_id) = self
                    .runtime_adapter
                    .live_session_for_active_channel(channel_id)
                    .await
                    && !unique_sessions.iter().any(|sid| sid == &session_id)
                {
                    unique_sessions.push(session_id);
                }
            }
            if !unique_sessions.is_empty()
                && let Some(runtime) = self.config_runtime.as_ref()
                && let Ok(snapshot) = runtime.get().await
            {
                let new_global_model = snapshot.config.agent.model.clone();
                for session_id in &unique_sessions {
                    let current_model =
                        match self.service.live_session_llm_identity(session_id).await {
                            Ok(identity) => identity.model,
                            Err(err) => {
                                report.skipped.push((
                                    session_id.clone(),
                                    LiveHotSwapSkipReason::IdentityLookupFailed(err.to_string()),
                                ));
                                continue;
                            }
                        };
                    // G5 revisited: skip only when the swap would be a
                    // no-op (`current_model == new_global_model`). The
                    // pure helper encodes the rule so it can be
                    // unit-tested in isolation; see its doc-comment for
                    // the s72 regression rationale.
                    if !should_apply_global_model_hot_swap(&current_model, &new_global_model) {
                        report
                            .skipped
                            .push((session_id.clone(), LiveHotSwapSkipReason::NoOpOrOverride));
                        continue;
                    }
                    let request = SessionLlmReconfigureRequest {
                        model: Some(new_global_model.clone()),
                        provider: None,
                        self_hosted_server_id: None,
                        provider_params: None,
                        auth_binding: None,
                        reasoning_effort: None,
                    };
                    if let Err(err) = self
                        .runtime_adapter
                        .reconfigure_session_llm_identity(session_id, request)
                        .await
                    {
                        report
                            .swap_failed
                            .push((session_id.clone(), err.to_string()));
                    } else {
                        report.swapped.push(session_id.clone());
                    }
                }
            }
            for channel_id in channels {
                let session_id = match self
                    .runtime_adapter
                    .live_session_for_active_channel(&channel_id)
                    .await
                {
                    Some(id) => id,
                    None => {
                        tracing::debug!(
                            target: "meerkat::session_runtime::live_orchestration",
                            ?channel_id,
                            "skipping live channel absent from generated active-channel authority"
                        );
                        // No SessionId is resolvable for this channel, so the
                        // failure is recorded against the channel via tracing
                        // above; there is no session key to attribute it to.
                        continue;
                    }
                };
                // The generated binding classifies the channel. A channel
                // opened under an independently selected execution profile is
                // governed by that profile's own model, provider and binding:
                // a session text-model change neither retargets nor closes
                // it, and a change of its selected account, route or binding
                // goes through the existing close/reopen authority, never
                // through this refresh.
                let binding = match self
                    .runtime_adapter
                    .live_channel_binding(&session_id, &channel_id)
                    .await
                {
                    Ok(Some(binding)) => binding,
                    Ok(None) => {
                        tracing::warn!(
                            target: "meerkat::session_runtime::live_orchestration",
                            ?channel_id,
                            ?session_id,
                            "closing live channel: generated bound LLM identity authority is absent"
                        );
                        match self
                            .close_live_channel_for_config_rejection(
                                host,
                                &session_id,
                                &channel_id,
                                meerkat_core::live_adapter::LiveConfigRejectionReason::Other {
                                    detail:
                                        "missing generated live-channel bound identity authority"
                                            .to_string(),
                                },
                                "missing_generated_identity",
                            )
                            .await
                        {
                            Ok(()) => report.closed.push(session_id.clone()),
                            Err(failure) => {
                                report.close_failed.push((session_id.clone(), failure));
                            }
                        }
                        continue;
                    }
                    Err(err) => {
                        tracing::warn!(
                            target: "meerkat::session_runtime::live_orchestration",
                            ?channel_id,
                            ?session_id,
                            ?err,
                            "closing live channel: generated bound LLM identity authority lookup failed"
                        );
                        match self
                            .close_live_channel_for_config_rejection(
                                host,
                                &session_id,
                                &channel_id,
                                meerkat_core::live_adapter::LiveConfigRejectionReason::Other {
                                    detail: format!(
                                        "generated live-channel bound identity authority lookup failed: {err}"
                                    ),
                                },
                                "generated_identity_lookup_failed",
                            )
                            .await
                        {
                            Ok(()) => report.closed.push(session_id.clone()),
                            Err(failure) => {
                                report.close_failed.push((session_id.clone(), failure));
                            }
                        }
                        continue;
                    }
                };
                if !binding.follows_session_identity() {
                    tracing::debug!(
                        target: "meerkat::session_runtime::live_orchestration",
                        ?channel_id,
                        ?session_id,
                        execution_profile = ?binding.execution_profile_id(),
                        "live channel is governed by its selected execution profile; not propagated"
                    );
                    report
                        .skipped
                        .push((session_id.clone(), LiveHotSwapSkipReason::NoOpOrOverride));
                    continue;
                }
                if let Err(precheck_err) = Box::pin(self.precheck_live_open(&session_id)).await {
                    tracing::info!(
                        target: "meerkat::session_runtime::live_orchestration",
                        ?channel_id,
                        ?session_id,
                        ?precheck_err,
                        "closing live channel: new resolution not realtime-capable"
                    );
                    let reason = meerkat_core::live_adapter::LiveConfigRejectionReason::NonRealtimeResolution {
                        detail: format!("{precheck_err:?}"),
                    };
                    match self
                        .close_live_channel_for_config_rejection(
                            host,
                            &session_id,
                            &channel_id,
                            reason,
                            "non_realtime",
                        )
                        .await
                    {
                        Ok(()) => report.closed.push(session_id.clone()),
                        Err(failure) => report.close_failed.push((session_id.clone(), failure)),
                    }
                    continue;
                }
                // A session-following channel is compared with the session's
                // resolved identity, never with its own bound identity.
                let session_identity =
                    match self.service.live_session_llm_identity(&session_id).await {
                        Ok(identity) => identity,
                        Err(err) => {
                            tracing::warn!(
                                target: "meerkat::session_runtime::live_orchestration",
                                ?channel_id,
                                ?session_id,
                                ?err,
                                "failed to resolve the session identity for a live channel"
                            );
                            report.refresh_failed.push((
                                session_id.clone(),
                                LiveChannelRefreshFailure::OpenConfigBuildFailed(err.to_string()),
                            ));
                            continue;
                        }
                    };
                let bound_identity = binding.into_identity();
                if live_channel_requires_close_for_identity_change(
                    &bound_identity,
                    &session_identity,
                ) {
                    let context =
                        live_channel_identity_swap_context(&bound_identity, &session_identity);
                    tracing::info!(
                        target: "meerkat::session_runtime::live_orchestration",
                        %channel_id,
                        %session_id,
                        old_model_id = %bound_identity.model,
                        new_model_id = %session_identity.model,
                        old_provider_id = ?bound_identity.provider,
                        new_provider_id = ?session_identity.provider,
                        old_auth_binding = ?bound_identity.auth_binding,
                        new_auth_binding = ?session_identity.auth_binding,
                        reason = context,
                        "closing live channel: resolved live identity changed; \
                         SDK must reopen against new identity"
                    );
                    let reason =
                        live_channel_identity_swap_reason(&bound_identity, &session_identity);
                    match self
                        .close_live_channel_for_config_rejection(
                            host,
                            &session_id,
                            &channel_id,
                            reason,
                            context,
                        )
                        .await
                    {
                        Ok(()) => report.closed.push(session_id.clone()),
                        Err(failure) => report.close_failed.push((session_id.clone(), failure)),
                    }
                    continue;
                }
                let open_config = match Box::pin(self.live_refresh_config_for_channel(
                    &session_id,
                    &channel_id,
                    meerkat_contracts::RealtimeTurningMode::ProviderManaged,
                    bound_identity,
                ))
                .await
                {
                    Ok(config) => config,
                    Err(err) => {
                        tracing::warn!(
                            target: "meerkat::session_runtime::live_orchestration",
                            ?channel_id,
                            ?session_id,
                            ?err,
                            "failed to build refreshed open_config for live channel"
                        );
                        report.refresh_failed.push((
                            session_id.clone(),
                            LiveChannelRefreshFailure::OpenConfigBuildFailed(err.to_string()),
                        ));
                        continue;
                    }
                };
                let mut snapshot =
                    build_live_projection_snapshot_for_runtime(&session_id, &open_config);
                match host.next_snapshot_version(&channel_id).await {
                    Ok(v) => snapshot.snapshot_version = v,
                    Err(err) => {
                        tracing::debug!(
                            target: "meerkat::session_runtime::live_orchestration",
                            ?channel_id,
                            ?session_id,
                            ?err,
                            "skipping live channel: snapshot version stamp failed"
                        );
                        report.refresh_failed.push((
                            session_id.clone(),
                            LiveChannelRefreshFailure::SnapshotVersionFailed(err.to_string()),
                        ));
                        continue;
                    }
                }
                match host.enqueue_refresh(&channel_id, snapshot).await {
                    Ok(acceptance) => {
                        if let Err(err) = self
                            .runtime_adapter
                            .resolve_live_refresh_queued_result(&session_id, &acceptance)
                            .await
                        {
                            tracing::warn!(
                                target: "meerkat::session_runtime::live_orchestration",
                                ?channel_id,
                                ?session_id,
                                ?err,
                                "live refresh queue acceptance was rejected by generated authority"
                            );
                            report.refresh_failed.push((
                                session_id.clone(),
                                LiveChannelRefreshFailure::QueueAcceptanceRejected(err.to_string()),
                            ));
                        } else {
                            report.refreshed.push(session_id.clone());
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            target: "meerkat::session_runtime::live_orchestration",
                            ?channel_id,
                            ?session_id,
                            ?err,
                            "failed to enqueue Refresh command to live channel"
                        );
                        report.refresh_failed.push((
                            session_id.clone(),
                            LiveChannelRefreshFailure::EnqueueFailed(err.to_string()),
                        ));
                    }
                }
            }
            report
        }

        // -------------------------------------------------------------------
        // Phase 6b (DL4): the ONE open/close/control pipeline shared by the
        // RPC handlers and the member-host bridge responder. Extraction is
        // order- and behavior-preserving (S1-S12); every failure arm from S7
        // on routes through `close_live_channel_after_open_failure`.
        // -------------------------------------------------------------------

        /// S1 (B17): does the session exist on this host? Staged registry
        /// first, then the live service map. A store fault surfaces typed
        /// (row #98) — never collapsed into "not found".
        pub async fn live_session_present(
            &self,
            session_id: &SessionId,
        ) -> Result<bool, SessionError> {
            if self
                .staged_sessions
                .project_info(session_id)
                .await
                .is_some()
            {
                return Ok(true);
            }
            // The session's own summary instead of `read()` or a listing:
            // presence never blocks on an in-flight turn, and reads no other
            // session.
            if self.service.session_summary(session_id).await?.is_some() {
                return Ok(true);
            }
            Ok(self.staged_sessions.contains(session_id).await)
        }

        /// S10: peer-ingress reconciliation with the pipeline-owned
        /// mob-owned skip (DEC-P6B-L5). A mob-owned session's peer ingress
        /// is MobMachine-owned; a live open must never stamp session-owned
        /// drain state over it — the skip fact has ONE owner, here, shared
        /// by both surfaces. Session-owned reconciliation goes through the
        /// surface hook.
        #[cfg(feature = "comms")]
        pub async fn ensure_live_peer_ingress(
            &self,
            session_id: &SessionId,
        ) -> Result<(), LiveIngressError> {
            let owner = self.runtime_adapter.peer_ingress_owner(session_id).await;
            if owner.is_mob_owned() {
                tracing::debug!(
                    %session_id,
                    ?owner,
                    "live/open: mob-owned peer ingress already owns the session; skipping session-owned drain reconfigure"
                );
                return Ok(());
            }
            match self.ingress_reconciler {
                Some(reconciler) => {
                    reconciler
                        .ensure_session_owned_live_ingress(session_id)
                        .await
                }
                // Fail closed: a session-owned reconcile is required but no
                // hook is composed. Never silently skip (the member host
                // installs `MobOwnedOnlyIngress` instead of None precisely
                // so this arm stays a composition error, not a runtime
                // branch).
                None => Err(LiveIngressError::Internal(
                    "no live ingress reconciler composed for session-owned peer ingress"
                        .to_string(),
                )),
            }
        }

        #[cfg(not(feature = "comms"))]
        pub async fn ensure_live_peer_ingress(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), LiveIngressError> {
            Ok(())
        }

        /// Strict channel-scoped execution-identity open shared by every
        /// surface. Host authority runs before canonical projection or any
        /// machine/channel/provider effect. The admitted identity and one-use
        /// factory then travel through the ordinary S5-S12 pipeline, and the
        /// opaque transport is bound before the result may be published.
        #[cfg(feature = "openai-live")]
        #[allow(clippy::too_many_arguments)]
        pub async fn open_live_channel_with_execution_identity(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            session_id: &SessionId,
            execution_identity: &meerkat_contracts::WireLiveExecutionIdentityOverrideV1,
            turning_mode: Option<RealtimeTurningMode>,
            seed_window: Option<LiveSeedWindow>,
            requested_transport: Option<LiveOpenTransport>,
        ) -> Result<super::ExperimentalLivePendingChannel, super::ExperimentalLiveChannelOpenError>
        {
            self.open_live_channel_with_execution_identity_seed_policy(
                host,
                transport_ctx,
                authority,
                session_id,
                execution_identity,
                turning_mode,
                seed_window,
                None,
                requested_transport,
            )
            .await
        }

        #[cfg(feature = "openai-live")]
        #[allow(clippy::too_many_arguments)]
        pub async fn open_live_channel_with_execution_identity_and_summary(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            session_id: &SessionId,
            execution_identity: &meerkat_contracts::WireLiveExecutionIdentityOverrideV1,
            turning_mode: Option<RealtimeTurningMode>,
            summary: &super::live_summary::LiveContextSummaryPolicy,
            requested_transport: Option<LiveOpenTransport>,
        ) -> Result<super::ExperimentalLivePendingChannel, super::ExperimentalLiveChannelOpenError>
        {
            self.open_live_channel_with_execution_identity_seed_policy(
                host,
                transport_ctx,
                authority,
                session_id,
                execution_identity,
                turning_mode,
                None,
                Some(summary),
                requested_transport,
            )
            .await
        }

        #[cfg(feature = "openai-live")]
        #[allow(clippy::too_many_arguments)]
        async fn open_live_channel_with_execution_identity_seed_policy(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            session_id: &SessionId,
            execution_identity: &meerkat_contracts::WireLiveExecutionIdentityOverrideV1,
            turning_mode: Option<RealtimeTurningMode>,
            seed_window: Option<LiveSeedWindow>,
            summary: Option<&super::live_summary::LiveContextSummaryPolicy>,
            requested_transport: Option<LiveOpenTransport>,
        ) -> Result<super::ExperimentalLivePendingChannel, super::ExperimentalLiveChannelOpenError>
        {
            if requested_transport != Some(LiveOpenTransport::Webrtc) {
                return Err(super::ExperimentalLiveChannelOpenError::InvalidTransport);
            }
            self.refuse_mob_member_session_by_id(session_id)
                .await
                .map_err(|refusal| {
                    super::ExperimentalLiveChannelOpenError::Open(LiveOpenError::SessionStateFault(
                        refusal,
                    ))
                })?;
            let mut pending = authority
                .prepare_open(session_id, execution_identity)
                .await
                .map_err(super::ExperimentalLiveChannelOpenError::Authority)?;
            let turning_mode = turning_mode.unwrap_or(RealtimeTurningMode::ProviderManaged);
            let (mut projection, boundary) = match summary {
                Some(policy)
                    if policy.bootstrap_mode()
                        == super::live_summary::LiveContextBootstrapMode::Concurrent =>
                {
                    let (projection, boundary) = self
                        .live_open_concurrent_summary_projection_for_session(
                            session_id,
                            turning_mode,
                            policy,
                        )
                        .await?;
                    (projection, Some(boundary))
                }
                Some(policy) => (
                    self.live_open_summary_projection_for_session(session_id, turning_mode, policy)
                        .await?,
                    None,
                ),
                // The experimental channel's provider receives committed rows
                // after its seed, so a member's running turn need not delay
                // the open.
                None => (
                    self.realtime_session_open_projection_for_mirrored_channel(
                        session_id,
                        turning_mode,
                        seed_window,
                    )
                    .await?,
                    None,
                ),
            };
            // A concurrent boundary starts its summary before the provider
            // open and waits a bounded time: a ready, current summary rides
            // the startup input; otherwise the open proceeds without it.
            let boundary_cursor = boundary
                .as_ref()
                .map(|boundary| boundary.canonical_message_cursor());
            let pre_open = match (summary, boundary) {
                (Some(policy), Some(boundary)) => Some(
                    self.pre_open_concurrent_summary(
                        session_id,
                        turning_mode,
                        policy,
                        pending.as_mut(),
                        &mut projection,
                        boundary,
                        super::live_summary::RetainedSeedAdmission::Allowed,
                    )
                    .await?,
                ),
                _ => None,
            };
            if let Some(policy) = summary {
                pending.set_late_summary_lane(policy.late_summary_lane());
            }
            if let Some(summary) = projection.summary.as_ref()
                && !matches!(
                    pre_open,
                    Some(super::live_summary::LivePreOpenSummary::Seeded)
                )
            {
                pending.set_context_summary(summary.clone())?;
            }
            pending.apply_execution_identity(&mut projection);
            let canonical_seed_cursor = projection.open_config.canonical_message_cursor();
            let execution_profile = pending.execution_profile().clone();
            let result = self
                .open_live_channel_from_projection_with_execution_profile(
                    host,
                    transport_ctx,
                    pending.session_factory(),
                    session_id,
                    projection,
                    requested_transport,
                    &execution_profile,
                )
                .await
                .map_err(super::experimental_live_open_error)?;
            let channel_id = LiveChannelId::new(&result.channel_id);
            let staged = match (&pre_open, boundary_cursor) {
                // The summary missed the bound: the boundary stays a
                // preparation obligation delivered after the first user turn.
                (Some(super::live_summary::LivePreOpenSummary::Late(_)), Some(reserved_cursor)) => {
                    self.runtime_adapter
                        .stage_experimental_live_execution_with_preparation(
                            session_id,
                            &channel_id,
                            reserved_cursor,
                        )
                        .await
                        .map(|(stage, lease)| (stage, Some(lease)))
                }
                // Seeded at open: every row up to the seed's cursor is
                // covered by the startup input exactly like a before-open
                // summary. For a fresh summary that is the admitted boundary;
                // a retained seed covers the committed head it read, which a
                // row committed during the open may have moved past it.
                (Some(super::live_summary::LivePreOpenSummary::Seeded), Some(_)) => self
                    .runtime_adapter
                    .stage_experimental_live_execution(
                        session_id,
                        &channel_id,
                        canonical_seed_cursor,
                    )
                    .await
                    .map(|stage| (stage, None)),
                _ => self
                    .runtime_adapter
                    .stage_experimental_live_execution(
                        session_id,
                        &channel_id,
                        canonical_seed_cursor,
                    )
                    .await
                    .map(|stage| (stage, None)),
            };
            let (stage_authority, preparation_lease) = match staged {
                Ok(authority) => authority,
                Err(_) => {
                    let binding = crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError::ChannelBindingFailed;
                    authority.unbind_channel(&channel_id, session_id).await;
                    if let Err(cleanup) = self
                        .close_live_channel_for(
                            host,
                            &channel_id,
                            Some(session_id),
                            meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                        )
                        .await
                    {
                        return Err(super::ExperimentalLiveChannelOpenError::BindingCleanup {
                            binding,
                            cleanup: cleanup.to_string(),
                        });
                    }
                    return Err(super::ExperimentalLiveChannelOpenError::Authority(binding));
                }
            };
            if let (
                Some(super::live_summary::LivePreOpenSummary::Late(pregeneration)),
                Some(lease),
                Some(reserved_cursor),
            ) = (pre_open, preparation_lease, boundary_cursor)
                && let Err(error) = self
                    .start_live_context_preparation_from_pregeneration(
                        pending.as_mut(),
                        lease,
                        pregeneration,
                        reserved_cursor,
                    )
                    .await
            {
                authority.unbind_channel(&channel_id, session_id).await;
                if let Err(cleanup) = self
                    .close_live_channel_for(
                        host,
                        &channel_id,
                        Some(session_id),
                        meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                    )
                    .await
                {
                    return Err(super::ExperimentalLiveChannelOpenError::BindingCleanup {
                        binding: crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityError::ChannelBindingFailed,
                        cleanup: cleanup.to_string(),
                    });
                }
                return Err(error);
            }
            if let Err(binding) = pending.bind_opened(&result).await {
                authority.unbind_channel(&channel_id, session_id).await;
                if let Err(cleanup) = self
                    .close_live_channel_for(
                        host,
                        &channel_id,
                        Some(session_id),
                        meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                    )
                    .await
                {
                    return Err(super::ExperimentalLiveChannelOpenError::BindingCleanup {
                        binding,
                        cleanup: cleanup.to_string(),
                    });
                }
                return Err(super::ExperimentalLiveChannelOpenError::Authority(binding));
            }
            Ok(super::ExperimentalLivePendingChannel {
                open: result,
                session_id: session_id.clone(),
                channel_id,
                pending_receipt: stage_authority.pending_receipt().to_string(),
                execution_mode: execution_profile.mode(),
            })
        }

        /// Start the summary for an admitted concurrent boundary before the
        /// provider session exists and wait for it up to the policy's
        /// pre-open bound. A summary that is ready and still exactly current
        /// (no row committed after the boundary) is seeded into the projection
        /// so it rides the startup `session.input` as a developer item, the
        /// documented history carrier, and no append is sent at open. Any
        /// other outcome (bound elapsed, generation failed, rows committed
        /// meanwhile) opens without it; the generation keeps running and the
        /// preparation job adopts it, delivering the summary after the first
        /// user turn on the channel.
        ///
        /// A stale-retained reopen (its retained summary still matches, but
        /// the rows committed since exceed the startup bounds) waits for the
        /// generation's own outcome instead, whatever the bound, zero
        /// included; the policy's summarizer timeout ends that wait. A ready
        /// summary seeds at creation, directly or through the retained path
        /// with the rows after its prefix; one that still cannot seed fails
        /// the open with `StaleSnapshot`; a failed generation opens with
        /// nothing to deliver. Such a reopen never receives a late summary
        /// (#1784).
        #[cfg(feature = "openai-live")]
        #[allow(clippy::too_many_arguments)]
        pub(crate) async fn pre_open_concurrent_summary(
            &self,
            session_id: &SessionId,
            turning_mode: RealtimeTurningMode,
            policy: &super::live_summary::LiveContextSummaryPolicy,
            pending: &mut dyn crate::experimental_gpt_live::ExperimentalLivePendingOpen,
            projection: &mut RealtimeSessionOpenProjection,
            boundary: super::live_summary::LiveContextSummaryBoundary,
            retained_seed: super::live_summary::RetainedSeedAdmission,
        ) -> Result<super::live_summary::LivePreOpenSummary, super::ExperimentalLiveChannelOpenError>
        {
            use super::live_summary::{LiveContextSummaryPregeneration, LivePreOpenSummary};
            let boundary_cursor = boundary.canonical_message_cursor();
            // A summary an earlier channel of this session used still
            // summarizes the committed prefix it was generated from: seed it
            // with every row committed since, verbatim, and open at once. No
            // generation starts and nothing waits on one.
            // A reopen whose retained summary is followed by more rows than
            // the startup input holds seeds a fresh summary at creation and
            // waits for it (#1784): no summary is ever appended into an open
            // reopened channel.
            let mut reopen_overflow = None;
            if retained_seed == super::live_summary::RetainedSeedAdmission::Allowed {
                match self
                    .retained_opening_summary(
                        session_id,
                        turning_mode,
                        policy,
                        &mut *pending,
                        boundary_cursor,
                        &projection.open_config,
                    )
                    .await
                {
                    super::live_summary::RetainedOpening::Seed(summary, open_config) => {
                        tracing::info!(
                            %session_id,
                            following_history = summary.following_history().map_or(0, |rows| rows.len()),
                            "seeding the retained live context summary and the rows committed since as startup input"
                        );
                        pending.set_context_summary(summary.clone())?;
                        policy.retention().retain(&summary);
                        projection.open_config = open_config;
                        projection.seed_status = LiveSeedProjectionStatus::Summarized;
                        projection.summary = Some(summary);
                        return Ok(LivePreOpenSummary::Seeded);
                    }
                    super::live_summary::RetainedOpening::TailExceedsStartupBounds(overflow) => {
                        reopen_overflow = Some(overflow);
                    }
                    super::live_summary::RetainedOpening::Unavailable => {}
                }
            }
            // Started before the generation takes the boundary and read beside
            // the summary wait: if the summary is not ready at open, the newest
            // conversation turns of the prefix it will cover ride the startup
            // input verbatim, so a question about them (a fact typed while the
            // call was closed) is answered natively instead of racing the late
            // summary. A Seeded open drops the read unawaited.
            let recent_turns = boundary.spawn_recent_conversation_rows(
                crate::experimental_gpt_live::LIVE_STARTUP_RECENT_TURNS,
            );
            let pregeneration = LiveContextSummaryPregeneration::spawn(boundary);
            let bound = policy.pre_open_bound();
            let ready = if let Some(overflow) = reopen_overflow {
                // The generation's own typed outcome ends the wait, not the
                // pre-open bound: a reopen opens only seeded (or, if the
                // generation fails, without a summary to deliver at all).
                tracing::info!(
                    %session_id,
                    ?overflow,
                    "reopen: the rows since the retained live context summary exceed the startup bounds; seeding a fresh summary at creation"
                );
                Some(pregeneration.wait_ready().await)
            } else if bound.is_zero() {
                None
            } else {
                tokio::time::timeout(bound, pregeneration.wait_ready())
                    .await
                    .ok()
            };
            match ready {
                Some(Ok(summary)) => match self
                    .seeded_open_config(
                        session_id,
                        turning_mode,
                        &summary,
                        boundary_cursor,
                        &projection.open_config,
                    )
                    .await
                {
                    Ok(Some(open_config)) => {
                        tracing::info!(
                            %session_id,
                            bound_ms = u64::try_from(bound.as_millis()).unwrap_or(u64::MAX),
                            "live context summary ready before the provider open; seeding it as startup input"
                        );
                        pending.set_context_summary(summary.clone())?;
                        self.retain_live_context_summary(policy, &summary);
                        projection.open_config = open_config;
                        projection.seed_status = LiveSeedProjectionStatus::Summarized;
                        projection.summary = Some(summary);
                        return Ok(LivePreOpenSummary::Seeded);
                    }
                    unseedable if reopen_overflow.is_some() => {
                        // The reopen's fresh summary cannot seed the
                        // re-projected head as is: rows were committed while
                        // it was generated, or the head no longer projects
                        // exactly from its snapshot (ConflictingProjection).
                        // It is retained and seeds through the retained path,
                        // which proves the committed prefix by digest and
                        // carries the rows after it verbatim. A reopen that
                        // still cannot seed fails typed (retryable) instead
                        // of delivering a summary into the open channel.
                        tracing::info!(
                            %session_id,
                            reason = match &unseedable {
                                Ok(_) => "rows committed during the generation".to_owned(),
                                Err(error) => error.to_string(),
                            },
                            "reopen: the fresh summary seeds through the retained path"
                        );
                        self.retain_live_context_summary(policy, &summary);
                        if let super::live_summary::RetainedOpening::Seed(summary, open_config) =
                            self.retained_opening_summary(
                                session_id,
                                turning_mode,
                                policy,
                                &mut *pending,
                                boundary_cursor,
                                &projection.open_config,
                            )
                            .await
                        {
                            tracing::info!(
                                %session_id,
                                "reopen: the fresh summary seeds with the rows after its prefix"
                            );
                            pending.set_context_summary(summary.clone())?;
                            projection.open_config = open_config;
                            projection.seed_status = LiveSeedProjectionStatus::Summarized;
                            projection.summary = Some(summary);
                            return Ok(LivePreOpenSummary::Seeded);
                        }
                        tracing::warn!(
                            %session_id,
                            "reopen: the fresh summary went stale again during the open; refusing rather than appending it"
                        );
                        return Err(super::ExperimentalLiveChannelOpenError::Summary(
                            super::live_summary::LiveContextSummaryError::StaleSnapshot,
                        ));
                    }
                    Ok(None) => tracing::info!(
                        %session_id,
                        "live context summary ready but rows were committed after its boundary; delivering it after the first user turn"
                    ),
                    Err(error) => tracing::warn!(
                        %session_id,
                        %error,
                        "live context summary currency check failed; delivering it after the first user turn"
                    ),
                },
                Some(Err(failure)) => tracing::warn!(
                    %session_id,
                    ?failure,
                    "live context summary failed before the provider open; opening without it"
                ),
                None => tracing::info!(
                    %session_id,
                    bound_ms = u64::try_from(bound.as_millis()).unwrap_or(u64::MAX),
                    "live context summary not ready within the pre-open bound; opening without it"
                ),
            }
            pending.enable_concurrent_context()?;
            // The read ran beside the summary wait; whatever it still needs
            // past that wait is the only time it adds to this open.
            let read_wait = std::time::Instant::now();
            let recent_turns = recent_turns.rows().await;
            let read_wait_ms = u64::try_from(read_wait.elapsed().as_millis()).unwrap_or(u64::MAX);
            if !recent_turns.is_empty() {
                if meerkat_openai::public_live::recent_history_fits(&recent_turns) {
                    tracing::info!(
                        %session_id,
                        recent_rows = recent_turns.len(),
                        read_wait_ms,
                        "seeding the most recent conversation turns verbatim; the summary follows after the first user turn"
                    );
                    pending.set_concurrent_recent_context(recent_turns);
                } else {
                    tracing::info!(
                        %session_id,
                        recent_rows = recent_turns.len(),
                        "recent conversation turns exceed the startup input limits; opening without them"
                    );
                }
            }
            Ok(LivePreOpenSummary::Late(pregeneration))
        }

        /// The open config for seeding a ready summary, or `None` when the
        /// summary cannot be seeded: a row was committed after its boundary
        /// (the late path reasserts such rows quietly as the causal tail,
        /// while seeding would drain them as ordinary appends at open), or
        /// the source no longer validates. The body-free concurrent config
        /// carries no seed rows and a zero cursor, so the seeded open is
        /// re-projected from the current snapshot exactly like a before-open
        /// summary, taking over its projection lease, and the summary must
        /// validate against that projection before the open commits to it.
        #[cfg(feature = "openai-live")]
        async fn seeded_open_config(
            &self,
            session_id: &SessionId,
            turning_mode: RealtimeTurningMode,
            summary: &super::live_summary::LiveContextSummary,
            boundary_cursor: u64,
            body_free: &RealtimeSessionOpenConfig,
        ) -> Result<Option<RealtimeSessionOpenConfig>, RealtimeSessionOpenProjectionError> {
            #[cfg(test)]
            if super::FORCE_SEEDED_PROJECTION_CONFLICT
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(
                    super::live_summary::LiveContextSummaryError::ConflictingProjection.into(),
                );
            }
            let current = self
                .service
                .export_realtime_refresh_session_snapshot(session_id)
                .await?;
            let identity = self.service.live_session_llm_identity(session_id).await?;
            if current.messages().len() as u64 != boundary_cursor {
                return Ok(None);
            }
            summary.validate_current(&current, &identity)?;
            let tools = self.service.live_visible_tool_defs(session_id).await?;
            let generation = current
                .transcript_rewrite_generation()
                .map_err(super::live_summary::LiveContextSummaryError::from)?;
            let config = RealtimeSessionOpenConfig::for_open_from_messages(
                turning_mode,
                identity,
                tools,
                current
                    .messages_for_model_boundary()
                    .map_err(|error| SessionError::Agent(error.into()))?,
                current.messages(),
            )?
            .with_user_content_identities(current.realtime_user_content_identities())
            .with_user_content_tombstones(current.realtime_user_content_tombstones())
            .with_transcript_rewrite_generation(generation);
            // Only a projection the summary validates against takes over the
            // lease. Every fallible step above leaves it with the body-free
            // config, which the late path opens with; taken earlier, a failed
            // check fell back to a late open whose adapter then found the seed
            // custody consumed and refused the open.
            Ok(summary.adopt_seeded_projection(session_id, body_free, config)?)
        }

        /// The retained summary of `session_id` as an opening summary over
        /// the committed head, with the open config it seeds
        /// ([`RetainedOpening::Seed`](super::live_summary::RetainedOpening)).
        /// `Unavailable` when the open must take the fresh-summary path as a
        /// first open does: nothing retained, the session archived or gone
        /// (the entry is forgotten), a committed head that is not the
        /// retained prefix plus the rows read after it, or a changed rewrite
        /// generation or identity (the entry is forgotten).
        /// `TailExceedsStartupBounds` when the retained summary still matches
        /// but the rows since it exceed the recent-turns window or the
        /// startup input: the reopen seeds a fresh summary at creation
        /// (#1784).
        ///
        /// O(tail) and never behind the member's actor or a turn guard: only
        /// the committed head and the rows after the retained prefix are read,
        /// and the prefix is proved by the retained transcript digest
        /// midstate. The seed covers the committed head as read, where the
        /// Seeded arm stages; rows committed later are caught up by the
        /// live-context owner.
        #[cfg(feature = "openai-live")]
        async fn retained_opening_summary(
            &self,
            session_id: &SessionId,
            turning_mode: RealtimeTurningMode,
            policy: &super::live_summary::LiveContextSummaryPolicy,
            pending: &mut dyn crate::experimental_gpt_live::ExperimentalLivePendingOpen,
            admitted_cursor: u64,
            body_free: &RealtimeSessionOpenConfig,
        ) -> super::live_summary::RetainedOpening {
            use super::live_summary::{RetainedOpening, RetainedTailOverflow};
            let retention = policy.retention();
            let Some(retained) = retention.get(session_id) else {
                tracing::info!(%session_id, "no retained live context summary for the session; generating a fresh summary");
                return RetainedOpening::Unavailable;
            };
            match self.service.observe_live_durable_source(session_id).await {
                Ok(meerkat_session::LiveDurableSourceObservation::Committed { .. }) => {}
                Ok(
                    meerkat_session::LiveDurableSourceObservation::Archived
                    | meerkat_session::LiveDurableSourceObservation::Absent,
                ) => {
                    retention.forget(session_id);
                    return RetainedOpening::Unavailable;
                }
                Ok(observation) => {
                    tracing::info!(%session_id, ?observation, "retained live context summary: durable source not committed; generating a fresh summary");
                    return RetainedOpening::Unavailable;
                }
                Err(error) => {
                    tracing::warn!(%session_id, %error, "retained live context summary source unobservable; generating a fresh summary");
                    return RetainedOpening::Unavailable;
                }
            }
            use super::live_summary::LiveSummarySource as _;
            // O(tail): the committed head and only the rows after the
            // retained prefix, read without the member's actor or any turn
            // guard. Rows committed while the open runs join the tail when
            // they are committed by the time of the read.
            let tail = match super::live_summary::ConcurrentServiceLiveSummarySource(Arc::clone(
                self.service,
            ))
            .read_committed_tail(session_id, retained.cursor())
            .await
            {
                Ok(tail) => tail,
                Err(error) => {
                    tracing::warn!(%session_id, %error, "retained live context summary: committed tail unreadable; generating a fresh summary");
                    return RetainedOpening::Unavailable;
                }
            };
            let tail_rows = tail.rows.len();
            let summary = match retained.opening_from_committed_tail(
                session_id.clone(),
                tail,
                Arc::new(super::live_summary::ConcurrentServiceLiveSummarySource(
                    Arc::clone(self.service),
                )),
            ) {
                Ok(summary) => summary,
                Err(error) => {
                    tracing::info!(%session_id, %error, "retained live context summary no longer matches the session; generating a fresh summary");
                    retention.forget(session_id);
                    return RetainedOpening::Unavailable;
                }
            };
            // A retained seed carries at most the recent-turns window of
            // conversation turns since its summary (a coarse pre-check; the
            // provider-item bound `LIVE_STARTUP_VERBATIM_ITEMS_MAX` in the
            // startup fit check below is the binding limit). Longer verbatim startup
            // history correlated with the provider stopping input
            // transcription after a long answer (S106: 8/10 stalled against
            // 1/8 within a four-row window and 0/18 on main), with no error
            // event and not related to size; above the window the open
            // generates a fresh summary as before.
            if let Some(following) = summary.following_history()
                && super::live_summary::conversation_turns(&following)
                    > crate::experimental_gpt_live::LIVE_STARTUP_RECENT_TURNS
            {
                let following_turns = super::live_summary::conversation_turns(&following);
                tracing::info!(
                    %session_id,
                    following_turns,
                    "turns since the retained live context summary exceed the recent-turns window; generating a fresh summary"
                );
                return RetainedOpening::TailExceedsStartupBounds(
                    RetainedTailOverflow::RecentTurnsWindow { following_turns },
                );
            }
            if let Some(following) = summary.following_history()
                && !pending.accepts_preceding_history_summary(summary.text(), &following)
            {
                tracing::info!(
                    %session_id,
                    following_history = following.len(),
                    "rows committed since the retained live context summary do not fit the startup input; generating a fresh summary"
                );
                return RetainedOpening::TailExceedsStartupBounds(
                    RetainedTailOverflow::StartupInputFit {
                        following_rows: following.len(),
                    },
                );
            }
            // The rows after the retained prefix only, at the committed head's
            // cursor; the prefix is never read. The tools are the body-free
            // config's, as on every concurrent open: the voice channel is
            // tool-less, and reading the member's visible tools would wait on
            // its actor while a turn runs. Only a projection the summary
            // validates against takes over the body-free config's lease.
            let config = RealtimeSessionOpenConfig::for_open_after_covered_prefix(
                turning_mode,
                body_free.llm_identity.clone(),
                body_free.visible_tools.clone(),
                summary
                    .covered_following_rows()
                    .unwrap_or_default()
                    .to_vec(),
                summary.canonical_message_cursor(),
            )
            .map(|config| {
                config.with_transcript_rewrite_generation(body_free.transcript_rewrite_generation)
            });
            let adopted = match config {
                Ok(config) => summary.adopt_seeded_projection(session_id, body_free, config),
                Err(error) => {
                    tracing::warn!(%session_id, %error, "retained live context summary projection failed; generating a fresh summary");
                    return RetainedOpening::Unavailable;
                }
            };
            match adopted {
                Ok(Some(open_config)) => {
                    tracing::info!(
                        %session_id,
                        admitted_cursor,
                        seeded_cursor = summary.canonical_message_cursor(),
                        tail_rows,
                        "retained live context summary seeds the committed head; later rows are caught up by the live-context owner"
                    );
                    RetainedOpening::Seed(summary, open_config)
                }
                Ok(None) => RetainedOpening::Unavailable,
                Err(error) => {
                    tracing::warn!(%session_id, %error, "retained live context summary projection failed; generating a fresh summary");
                    RetainedOpening::Unavailable
                }
            }
        }

        /// Retain a summary a channel of its session is seeded with, then
        /// sweep the least recently retained other sessions for archived or
        /// gone ones on a spawned task: the sweep reads the store, so the
        /// open never waits on it, and it is bounded per retain.
        #[cfg(feature = "openai-live")]
        pub(crate) fn retain_live_context_summary(
            &self,
            policy: &super::live_summary::LiveContextSummaryPolicy,
            summary: &super::live_summary::LiveContextSummary,
        ) {
            const SWEEP_PER_RETAIN: usize = 8;
            let retention = policy.retention().clone();
            retention.retain(summary);
            let service = Arc::clone(self.service);
            let except = summary.session_id().clone();
            tokio::spawn(async move {
                sweep_retained_live_context_summaries(
                    &service,
                    &retention,
                    Some(&except),
                    SWEEP_PER_RETAIN,
                )
                .await;
            });
        }

        /// Forget the retained summaries of up to `limit` sessions other than
        /// `except`, least recently retained first, whose durable source is
        /// archived (archived, retired or destroyed) or absent. Returns how
        /// many were forgotten. An unobservable source keeps its entry: the
        /// open that would reuse it validates it again.
        #[cfg(feature = "openai-live")]
        pub(crate) async fn sweep_retained_live_context_summaries(
            &self,
            policy: &super::live_summary::LiveContextSummaryPolicy,
            except: Option<&SessionId>,
            limit: usize,
        ) -> usize {
            sweep_retained_live_context_summaries(self.service, policy.retention(), except, limit)
                .await
        }

        /// Hand an adopted pre-open generation to its preparation job once
        /// the channel and lease exist.
        #[cfg(feature = "openai-live")]
        pub(crate) async fn start_live_context_preparation_from_pregeneration(
            &self,
            pending: &mut dyn crate::experimental_gpt_live::ExperimentalLivePendingOpen,
            lease: meerkat_runtime::live_execution::LiveContextPreparationLease,
            pregeneration: super::live_summary::LiveContextSummaryPregeneration,
            reserved_cursor: u64,
        ) -> Result<(), super::ExperimentalLiveChannelOpenError> {
            if lease.reserved_cursor() != reserved_cursor {
                return Err(
                    super::live_summary::LiveContextSummaryError::ConflictingProjection.into(),
                );
            }
            pending.retain_context_preparation_job(
                super::live_summary::LiveContextSummaryJob::spawn_from_pregeneration(
                    pregeneration,
                    lease,
                    Arc::clone(self.runtime_adapter),
                ),
            )?;
            Ok(())
        }

        /// Retire a bound experimental channel that cannot be published by
        /// its surface. Provider registration is removed before the canonical
        /// semantic close, so no answer can race a failed response handoff.
        #[cfg(feature = "openai-live")]
        pub async fn cleanup_experimental_live_channel_after_publication_failure(
            &self,
            host: &LiveAdapterHost,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            session_id: &SessionId,
            channel_id: &LiveChannelId,
        ) -> Result<(), LiveChannelVerbError> {
            authority.unbind_channel(channel_id, session_id).await;
            self.close_live_channel_for(
                host,
                channel_id,
                Some(session_id),
                meerkat_core::LiveChannelCloseReason::Error,
            )
            .await
            .map(|_| ())
        }

        /// The full `live/open` pipeline, S1-S12 (order-preserving
        /// extraction of the RPC `handle_live_open` body). Returns the wire
        /// `LiveOpenResult`; surfaces serialize. This compatibility entry
        /// point preserves the pre-window full-history behavior for Rust and
        /// member-host callers.
        pub async fn open_live_channel(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            session_factory: Option<&dyn RealtimeSessionFactory>,
            session_id: &SessionId,
            turning_mode: Option<RealtimeTurningMode>,
            requested_transport: Option<LiveOpenTransport>,
        ) -> Result<LiveOpenResult, LiveOpenError> {
            self.open_live_channel_with_seed(
                host,
                transport_ctx,
                session_factory,
                session_id,
                turning_mode,
                None,
                requested_transport,
            )
            .await
        }

        /// Full `live/open` pipeline with an optional caller-selected
        /// canonical seed window. Seed selection and completeness projection
        /// happen before machine admission or channel minting.
        #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
        pub async fn open_live_channel_with_seed(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            session_factory: Option<&dyn RealtimeSessionFactory>,
            session_id: &SessionId,
            turning_mode: Option<RealtimeTurningMode>,
            seed_window: Option<LiveSeedWindow>,
            requested_transport: Option<LiveOpenTransport>,
        ) -> Result<LiveOpenResult, LiveOpenError> {
            // S1 — B17: validate the session exists before minting a
            // channel; a nonexistent-session open would leave stale infra
            // handles behind.
            match self.live_session_present(session_id).await {
                Ok(true) => {}
                Ok(false) => {
                    return Err(LiveOpenError::SessionNotFound {
                        session_id: session_id.clone(),
                    });
                }
                Err(error) => return Err(LiveOpenError::SessionStateFault(error)),
            }
            // A session-scoped surface opens no mob member's session; the
            // refusal comes before the projection takes the open admission.
            self.refuse_mob_member_session_by_id(session_id)
                .await
                .map_err(LiveOpenError::SessionStateFault)?;

            // S2 — #302: refuse up front when no realtime session factory
            // is wired, BEFORE any admission or host registration.
            let Some(session_factory) = session_factory else {
                return Err(LiveOpenError::RealtimeFactoryMissing);
            };

            // S3 — the pipeline owns the `turning_mode` default
            // (DEC-P6B-L15): absent = ProviderManaged.
            let turning_mode = turning_mode.unwrap_or(RealtimeTurningMode::ProviderManaged);

            // S4 — provider-neutral open projection. The optional seed
            // window is resolved before machine admission or channel minting,
            // and its completeness fact travels with the selected messages so
            // public continuity cannot claim a bounded replay was complete.
            let prepared_projection = self
                .live_open_projection_for_session(session_id, turning_mode, seed_window)
                .await
                .map_err(LiveOpenError::OpenConfig)?;
            self.open_live_channel_from_projection(
                host,
                transport_ctx,
                session_factory,
                session_id,
                prepared_projection,
                requested_transport,
            )
            .await
        }

        /// Continue the shared `live/open` pipeline from a typed projection.
        ///
        /// This seam exists for composed surfaces that must apply a legacy,
        /// provider-neutral projection transform before any effectful live
        /// admission. The projection remains bound to the exact session that
        /// minted it, and this method still owns the lifecycle lease plus every
        /// S5-S12 identity, admission, provider, cleanup, ingress, and transport
        /// fence. It accepts no provider/model strings and makes no admission
        /// inference.
        ///
        /// New strict execution-identity paths should mint their projection
        /// through the upstream model/auth resolver instead of mutating this
        /// compatibility projection.
        #[doc(hidden)]
        #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
        pub async fn open_live_channel_from_projection(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            session_factory: &dyn RealtimeSessionFactory,
            session_id: &SessionId,
            prepared_projection: RealtimeSessionOpenProjection,
            requested_transport: Option<LiveOpenTransport>,
        ) -> Result<LiveOpenResult, LiveOpenError> {
            self.open_live_channel_from_projection_with_candidate(
                host,
                transport_ctx,
                session_factory,
                session_id,
                prepared_projection,
                requested_transport,
                None,
                None,
            )
            .await
        }

        /// Strict variant for a channel opened under an independently selected
        /// execution profile. The sealed selection is admitted inside the
        /// open custody, after the generated open admission and before the
        /// host publishes the channel, so the published channel is never
        /// observable as session-following.
        #[cfg(feature = "openai-live")]
        #[allow(clippy::too_many_arguments)]
        pub(crate) async fn open_live_channel_from_projection_with_execution_profile(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            session_factory: &dyn RealtimeSessionFactory,
            session_id: &SessionId,
            prepared_projection: RealtimeSessionOpenProjection,
            requested_transport: Option<LiveOpenTransport>,
            execution_profile: &meerkat_runtime::live_execution::LiveExecutionProfileSelection,
        ) -> Result<LiveOpenResult, LiveOpenError> {
            self.open_live_channel_from_projection_with_candidate(
                host,
                transport_ctx,
                session_factory,
                session_id,
                prepared_projection,
                requested_transport,
                None,
                Some(execution_profile),
            )
            .await
        }

        /// Recovery-only variant whose channel identity is sealed by generated
        /// ambiguity authority rather than minted by the surface.
        #[cfg(feature = "openai-live")]
        #[allow(clippy::too_many_arguments)]
        pub(crate) async fn open_live_channel_from_projection_for_recovery(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            session_factory: &dyn RealtimeSessionFactory,
            session_id: &SessionId,
            prepared_projection: RealtimeSessionOpenProjection,
            requested_transport: Option<LiveOpenTransport>,
            recovery: &meerkat_runtime::live_execution::LiveContextAmbiguityRecoveryAuthority,
            execution_profile: &meerkat_runtime::live_execution::LiveExecutionProfileSelection,
        ) -> Result<LiveOpenResult, LiveOpenError> {
            if recovery.session_id() != session_id {
                return Err(LiveOpenError::SessionStateFault(SessionError::Unsupported(
                    "live-context recovery belongs to another session".to_string(),
                )));
            }
            self.open_live_channel_from_projection_with_candidate(
                host,
                transport_ctx,
                session_factory,
                session_id,
                prepared_projection,
                requested_transport,
                Some(recovery.replacement_channel_id().clone()),
                Some(execution_profile),
            )
            .await
        }

        /// Result-delivery recovery variant whose channel identity is sealed
        /// by distinct generated ambiguity authority. It intentionally does
        /// not reinterpret the result as a canonical context append.
        #[cfg(feature = "openai-live")]
        #[allow(clippy::too_many_arguments)]
        pub(crate) async fn open_live_channel_from_projection_for_result_recovery(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            session_factory: &dyn RealtimeSessionFactory,
            session_id: &SessionId,
            prepared_projection: RealtimeSessionOpenProjection,
            requested_transport: Option<LiveOpenTransport>,
            recovery: &meerkat_runtime::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
            execution_profile: &meerkat_runtime::live_execution::LiveExecutionProfileSelection,
        ) -> Result<LiveOpenResult, LiveOpenError> {
            if recovery.session_id() != session_id {
                return Err(LiveOpenError::SessionStateFault(SessionError::Unsupported(
                    "live-result recovery belongs to another session".to_string(),
                )));
            }
            self.open_live_channel_from_projection_with_candidate(
                host,
                transport_ctx,
                session_factory,
                session_id,
                prepared_projection,
                requested_transport,
                Some(recovery.replacement_channel_id().clone()),
                Some(execution_profile),
            )
            .await
        }

        #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
        async fn open_live_channel_from_projection_with_candidate(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            session_factory: &dyn RealtimeSessionFactory,
            session_id: &SessionId,
            prepared_projection: RealtimeSessionOpenProjection,
            requested_transport: Option<LiveOpenTransport>,
            sealed_candidate_channel_id: Option<LiveChannelId>,
            execution_profile: Option<
                &meerkat_runtime::live_execution::LiveExecutionProfileSelection,
            >,
        ) -> Result<LiveOpenResult, LiveOpenError> {
            if prepared_projection.owner_session_id != *session_id {
                return Err(LiveOpenError::OpenConfig(
                    RealtimeSessionOpenProjectionError::SessionMismatch {
                        requested_session_id: session_id.clone(),
                        projection_session_id: prepared_projection.owner_session_id,
                    },
                ));
            }
            // Every open from a projection, recovery reopens included, passes
            // here: a session-scoped surface opens no mob member's session.
            self.refuse_mob_member_session_by_id(session_id)
                .await
                .map_err(LiveOpenError::SessionStateFault)?;
            #[cfg(feature = "openai-live")]
            if let Some(summary) = prepared_projection.summary.as_ref() {
                summary
                    .validate_projection(session_id, &prepared_projection.open_config)
                    .map_err(RealtimeSessionOpenProjectionError::from)
                    .map_err(LiveOpenError::OpenConfig)?;
                if summary.summarizes_preceding_history() {
                    // A retained seed covers the committed boundary; rows past
                    // it (a turn still committing) are expected and caught up
                    // by the live-context owner. Its proof is append-only
                    // against the committed source, which never waits on the
                    // member's actor.
                    summary
                        .validate_provider_source()
                        .await
                        .map_err(RealtimeSessionOpenProjectionError::from)
                        .map_err(LiveOpenError::OpenConfig)?;
                } else {
                    self.validate_live_summary_current(summary)
                        .await
                        .map_err(LiveOpenError::OpenConfig)?;
                }
            }
            let seed_status = prepared_projection.seed_status;
            let staged_prompt_refused = prepared_projection.staged_prompt_refused;
            let member_turn_reasoning = prepared_projection.member_turn_reasoning();
            let prepared_open_config = prepared_projection.open_config;
            let live_open_identity = prepared_open_config.llm_identity.clone();

            // One machine-owned boundary spans every effectful step from
            // generated admission through provider/transport materialization.
            // S1-S4 may recover a cold durable session, so the lease is
            // acquired only after that recovery and before S5's first effect.
            let _live_lifecycle_lease = self
                .runtime_adapter
                .acquire_live_open_lifecycle_lease(session_id)
                .await
                .map_err(LiveOpenError::AdmissionAuthority)?;

            // S5 — generated machine open admission with a random candidate
            // channel id.
            let candidate_channel_id =
                sealed_candidate_channel_id.unwrap_or_else(LiveChannelId::random_uuid);
            let open_authority = self
                .runtime_adapter
                .resolve_live_open_admission_with_member_turn_reasoning(
                    session_id,
                    &candidate_channel_id,
                    &live_open_identity,
                    member_turn_reasoning,
                )
                .await
                .map_err(LiveOpenError::AdmissionAuthority)?;
            if !open_authority.admitted() {
                return Err(match open_authority.rejection() {
                    Some(LiveOpenAdmissionRejection::AlreadyBound) => {
                        LiveOpenError::AdmissionRejectedAlreadyBound {
                            session_id: session_id.clone(),
                        }
                    }
                    Some(LiveOpenAdmissionRejection::ChannelAlreadyBound) => {
                        LiveOpenError::AdmissionRejectedChannelCollision {
                            channel_id: candidate_channel_id.to_string(),
                        }
                    }
                    Some(LiveOpenAdmissionRejection::RevokedChannelId) => {
                        LiveOpenError::AdmissionRejectedRevokedChannel {
                            channel_id: candidate_channel_id.to_string(),
                        }
                    }
                    Some(LiveOpenAdmissionRejection::LifecycleClosed) => {
                        LiveOpenError::AdmissionRejectedLifecycleClosed
                    }
                    None => LiveOpenError::AdmissionRejectedNoReason,
                });
            }

            // S5b: a channel opened under an independently selected execution
            // profile records that selection inside this open custody, before
            // S6 publishes the channel, so no observer of the published
            // channel can classify it as session-following.
            if let Some(execution_profile) = execution_profile
                && let Err(refusal) = self
                    .runtime_adapter
                    .resolve_live_execution_profile_admission(
                        session_id,
                        &candidate_channel_id,
                        execution_profile,
                    )
                    .await
            {
                // Nothing was published, so abandoning the open admission is
                // the whole cleanup. If it fails, the generated binding may
                // remain, and that failure is reported with the refusal.
                let abandoned = self
                    .runtime_adapter
                    .abandon_live_open_admission(session_id, &candidate_channel_id)
                    .await;
                return Err(LiveOpenError::ExecutionProfileAdmission(match abandoned {
                    Ok(()) => LiveExecutionProfileAdmissionError::Refused(refusal),
                    Err(abandonment) => LiveExecutionProfileAdmissionError::AbandonmentFailed {
                        refusal,
                        abandonment,
                    },
                }));
            }

            // S6 — host channel open; failure evicts the generated
            // admission (NOT the graceful close — nothing is attached yet).
            let Some(channel_open_authority) = open_authority.channel_open_authority() else {
                self.abandon_live_open_admission(session_id, &candidate_channel_id)
                    .await;
                return Err(LiveOpenError::MissingHostHandoff);
            };
            let channel_id = match host
                .open_channel_with_authority(channel_open_authority)
                .await
            {
                Ok(channel_id) => channel_id,
                Err(LiveAdapterHostError::SessionAlreadyBound(sid)) => {
                    self.abandon_live_open_admission(session_id, &candidate_channel_id)
                        .await;
                    return Err(LiveOpenError::HostOpenSessionAlreadyBound { session_id: sid });
                }
                Err(error) => {
                    self.abandon_live_open_admission(session_id, &candidate_channel_id)
                        .await;
                    return Err(LiveOpenError::HostOpen(error));
                }
            };

            // A8/#176/P2#3: assigned exactly once on the success path of the
            // factory block; every failure arm early-returns through the
            // fail-closed cleanup.
            let continuity: LiveContinuityMode;
            let resolved_audio_config: Option<LiveAudioConfig>;
            let capabilities: meerkat_core::live_adapter::LiveChannelCapabilities;

            {
                let factory = session_factory;
                let open_config = &prepared_open_config;
                // S7 — B19: refuse models that lack realtime capability
                // before reaching the factory.
                // The typed projection is the identity MeerkatMachine records
                // for this channel. Ordinary opens project the durable
                // identity unchanged; an admitted execution-identity open
                // projects its sealed per-open identity here. Re-reading the
                // durable text model would reject a valid modality switch and
                // would make machine admission disagree with S7.
                if let Err(precheck_err) = precheck_identity(&open_config.llm_identity) {
                    self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                        .await;
                    return Err(LiveOpenError::Precheck(precheck_err));
                }
                // S8 — B18: the adapter-minting seam owns provider support.
                if !factory.supports_provider(open_config.llm_identity.provider) {
                    self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                        .await;
                    return Err(LiveOpenError::ProviderUnsupportedByFactory {
                        provider: open_config.llm_identity.provider.as_str(),
                    });
                }

                // S9 — resolve the typed audio policy, open the provider
                // adapter, attach it, and compute continuity from the
                // projection snapshot (factory-time seeding; no duplicate
                // `LiveAdapterCommand::Open` dispatch — R2).
                resolved_audio_config =
                    live_audio_config_from_capabilities(&factory.capabilities());
                match factory.open_live_adapter(open_config).await {
                    Ok(adapter) => {
                        capabilities = adapter.capabilities();
                        if let Err(error) = host.attach_adapter(&channel_id, adapter).await {
                            self.close_live_channel_after_open_failure(
                                host,
                                session_id,
                                &channel_id,
                            )
                            .await;
                            return Err(LiveOpenError::AdapterAttach(error));
                        }
                        let snapshot = build_live_projection_snapshot(
                            session_id,
                            open_config,
                            resolved_audio_config.clone(),
                        );
                        continuity = continuity_from_snapshot(&snapshot, seed_status);
                    }
                    Err(error) => {
                        self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                            .await;
                        return Err(LiveOpenError::AdapterOpen(error));
                    }
                }
            }

            // S10 — peer-ingress ensure incl. the mob-owned skip.
            if let Err(error) = self.ensure_live_peer_ingress(session_id).await {
                self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                    .await;
                return Err(LiveOpenError::Ingress(error));
            }

            // S11 — transport select + bootstrap mint.
            #[cfg(feature = "live-webrtc")]
            let webrtc_configured = transport_ctx.webrtc.is_some();
            #[cfg(not(feature = "live-webrtc"))]
            let webrtc_configured = false;

            let requested_transport = match requested_transport {
                Some(transport) => transport,
                None if transport_ctx.ws_state.is_some() => LiveOpenTransport::Websocket,
                None if webrtc_configured => LiveOpenTransport::Webrtc,
                None => {
                    self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                        .await;
                    return Err(LiveOpenError::NoTransportConfigured);
                }
            };

            let transport = match requested_transport {
                LiveOpenTransport::Websocket => {
                    // B16 updated: requesting websocket still requires the
                    // WS state/base URL pair.
                    let (ws_state, base_url) =
                        match (transport_ctx.ws_state, transport_ctx.base_url) {
                            (Some(ws_state), Some(base_url)) => (ws_state, base_url),
                            _ => {
                                self.close_live_channel_after_open_failure(
                                    host,
                                    session_id,
                                    &channel_id,
                                )
                                .await;
                                return Err(LiveOpenError::WebsocketNotConfigured);
                            }
                        };
                    let token = match ws_state.mint_token(session_id, channel_id.clone()).await {
                        Ok(token) => token,
                        Err(error) => {
                            self.close_live_channel_after_open_failure(
                                host,
                                session_id,
                                &channel_id,
                            )
                            .await;
                            return Err(LiveOpenError::TokenMint(error));
                        }
                    };
                    let token_str = token.to_string();
                    // #176: derive the WS `&format=` token from the resolved
                    // typed audio policy — fail closed when none resolved or
                    // it maps to no negotiable binary format.
                    let Some(audio_config) = resolved_audio_config.as_ref() else {
                        self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                            .await;
                        return Err(LiveOpenError::AudioPolicyMissing);
                    };
                    let Some(format_param) = live_ws_audio_format_param(audio_config) else {
                        self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                            .await;
                        return Err(LiveOpenError::AudioFormatUnmappable {
                            input_sample_rate_hz: audio_config.input_sample_rate_hz,
                            input_channels: audio_config.input_channels,
                        });
                    };
                    // G38: pin the bearer token to the channel via the
                    // `channel` query param; #176: `&format=` is the typed
                    // audio policy projected into the WS negotiation token.
                    LiveTransportBootstrap::Websocket {
                        url: format!(
                            "{base_url}{path}?token={token_str}&channel={channel_id}&format={format_param}",
                            path = meerkat_live::LIVE_WS_PATH,
                        ),
                        token: token_str,
                    }
                }
                LiveOpenTransport::Webrtc => {
                    #[cfg(feature = "live-webrtc")]
                    {
                        let Some(webrtc_state) = transport_ctx.webrtc else {
                            self.close_live_channel_after_open_failure(
                                host,
                                session_id,
                                &channel_id,
                            )
                            .await;
                            return Err(LiveOpenError::WebrtcNotConfigured);
                        };
                        let token = webrtc_state.mint_token(channel_id.clone()).await;
                        let token_str = token.to_string();
                        let issued_at_ms = match live_webrtc_now_ms() {
                            Ok(now) => now,
                            Err(error) => {
                                self.close_live_channel_after_open_failure(
                                    host,
                                    session_id,
                                    &channel_id,
                                )
                                .await;
                                return Err(LiveOpenError::WebrtcClock(error));
                            }
                        };
                        let ttl_ms = match live_webrtc_duration_ms(webrtc_state.token_ttl()) {
                            Ok(ttl) => ttl,
                            Err(error) => {
                                self.close_live_channel_after_open_failure(
                                    host,
                                    session_id,
                                    &channel_id,
                                )
                                .await;
                                return Err(LiveOpenError::WebrtcClock(error));
                            }
                        };
                        let token_authority = match self
                            .runtime_adapter
                            .record_live_webrtc_token_issued(
                                session_id,
                                &channel_id,
                                &token_str,
                                issued_at_ms,
                                ttl_ms,
                            )
                            .await
                        {
                            Ok(authority) => authority,
                            Err(error) => {
                                self.close_live_channel_after_open_failure(
                                    host,
                                    session_id,
                                    &channel_id,
                                )
                                .await;
                                return Err(LiveOpenError::WebrtcTokenMint(error.to_string()));
                            }
                        };
                        LiveTransportBootstrap::Webrtc {
                            token: token_authority.token,
                            answer_method: meerkat_live::LIVE_WEBRTC_ANSWER_METHOD.to_string(),
                            http_url: None,
                        }
                    }
                    #[cfg(not(feature = "live-webrtc"))]
                    {
                        self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                            .await;
                        return Err(LiveOpenError::WebrtcNotCompiled);
                    }
                }
                #[allow(unreachable_patterns)]
                _ => {
                    self.close_live_channel_after_open_failure(host, session_id, &channel_id)
                        .await;
                    return Err(LiveOpenError::UnsupportedTransport);
                }
            };

            // S12 — wire projection: core typed shapes project into the
            // wire mirrors at the boundary (byte-compatible `From` impls).
            let transport: meerkat_contracts::WireLiveTransportBootstrap = transport.into();
            // The open went ahead without a staged create-time prompt that a
            // run-start hook refused: an advisory, not a failure.
            let advisories = if staged_prompt_refused {
                vec![meerkat_contracts::WireLiveOpenAdvisory::StagedPromptRefused]
            } else {
                Vec::new()
            };
            Ok(LiveOpenResult {
                channel_id: channel_id.to_string(),
                transport,
                capabilities: capabilities.into(),
                continuity: continuity.into(),
                advisories,
            })
        }

        /// Generated eviction of a live-open admission (moved verbatim from
        /// the RPC handler; the harder fail-closed cleanup reserved for the
        /// failure arms and channels the host never registered).
        pub async fn abandon_live_open_admission(
            &self,
            session_id: &SessionId,
            channel_id: &LiveChannelId,
        ) {
            if let Err(err) = self
                .runtime_adapter
                .abandon_live_open_admission(session_id, channel_id)
                .await
            {
                tracing::warn!(
                    target: "meerkat::session_runtime::live_orchestration",
                    ?channel_id,
                    ?session_id,
                    ?err,
                    "generated live-open admission abandonment failed"
                );
            }
        }

        /// Open-failure cleanup is fail-closed, not best-effort. Physical
        /// adapter absence is established before generated close terminality.
        /// If physical close or the later authority commit fails, the active
        /// machine binding is deliberately retained as the retry anchor; it
        /// must never be abandoned while a provider adapter may still live.
        pub async fn close_live_channel_after_open_failure(
            &self,
            host: &LiveAdapterHost,
            session_id: &SessionId,
            channel_id: &LiveChannelId,
        ) {
            match host
                .reserve_channel_close_observation(
                    channel_id,
                    meerkat_core::LiveChannelCloseReason::OpenAbandoned,
                )
                .await
            {
                Ok(observation) => {
                    let committed = self
                        .commit_live_close_for_open_failure(
                            host,
                            session_id,
                            channel_id,
                            &observation,
                        )
                        .await;
                    if !committed {
                        tracing::warn!(
                            target: "meerkat::session_runtime::live_orchestration",
                            ?channel_id,
                            ?session_id,
                            "open-failure cleanup remains discoverable for exact retry"
                        );
                    }
                }
                Err(LiveAdapterHostError::ChannelNotFound(_)) => {
                    self.abandon_live_open_admission(session_id, channel_id)
                        .await;
                }
                Err(err) => {
                    tracing::warn!(
                        target: "meerkat::session_runtime::live_orchestration",
                        ?channel_id,
                        ?session_id,
                        ?err,
                        "failed to reserve open-failure close; retaining admission unless host proves the channel never materialized"
                    );
                }
            }
        }

        /// Attempt a generated graceful close for an open-failure cleanup.
        /// Returns `true` only when the host commit succeeded.
        async fn commit_live_close_for_open_failure(
            &self,
            host: &LiveAdapterHost,
            session_id: &SessionId,
            channel_id: &LiveChannelId,
            observation: &LiveChannelCloseObservation,
        ) -> bool {
            if let Err(err) = host.prepare_channel_physical_close(observation).await {
                tracing::warn!(
                    target: "meerkat::session_runtime::live_orchestration",
                    ?channel_id,
                    ?session_id,
                    ?err,
                    "physical adapter close failed during open-failure cleanup; retaining generated binding for retry"
                );
                return false;
            }
            let authority = match self
                .runtime_adapter
                .resolve_live_close_result(session_id, observation)
                .await
            {
                Ok(authority) => authority,
                Err(err) => {
                    tracing::warn!(
                        target: "meerkat::session_runtime::live_orchestration",
                        ?channel_id,
                        ?session_id,
                        ?err,
                        "generated live-close authority rejected open-failure cleanup; retaining admission for retry"
                    );
                    return false;
                }
            };
            let Some(close_commit_authority) = authority.channel_close_commit_authority() else {
                tracing::warn!(
                    target: "meerkat::session_runtime::live_orchestration",
                    ?channel_id,
                    ?session_id,
                    "generated live-close result omitted host commit authority; retaining admission for retry"
                );
                return false;
            };
            if let Err(err) = host
                .commit_channel_close_observation(observation, close_commit_authority)
                .await
            {
                tracing::warn!(
                    target: "meerkat::session_runtime::live_orchestration",
                    ?channel_id,
                    ?session_id,
                    ?err,
                    "host live-close commit failed after generated open-failure cleanup; retaining remaining cleanup state for retry"
                );
                return false;
            }
            true
        }

        // --- channel-verb helpers (unbound / rejection recording) ---------

        /// Machine-record an unbound CHANNEL-REQUEST (close/status/refresh)
        /// and produce the typed verb error.
        async fn record_unbound_channel_request(
            &self,
            channel_id: &LiveChannelId,
            request: LiveChannelRequestPublicKind,
        ) -> LiveChannelVerbError {
            match self
                .runtime_adapter
                .resolve_unbound_live_channel_request_rejection_result(channel_id, request)
                .await
            {
                Ok(authority) => LiveChannelVerbError::UnboundRequest {
                    channel_id: channel_id.to_string(),
                    authority,
                    expected: request,
                    detail: Some(
                        LiveAdapterHostError::ChannelNotFound(channel_id.clone()).to_string(),
                    ),
                },
                Err(error) => LiveChannelVerbError::RejectionAuthorityFailed {
                    message: format!(
                        "unbound live channel request rejection authority rejected result: {error}"
                    ),
                },
            }
        }

        /// Machine-record an unbound COMMAND (send_input/commit/interrupt/
        /// truncate) and produce the typed verb error.
        async fn record_unbound_command_request(
            &self,
            channel_id: &LiveChannelId,
            command: LiveCommandPublicKind,
        ) -> LiveChannelVerbError {
            match self
                .runtime_adapter
                .resolve_unbound_live_command_rejection_result(channel_id, command)
                .await
            {
                Ok(authority) => LiveChannelVerbError::UnboundCommand {
                    channel_id: channel_id.to_string(),
                    authority,
                    expected: command,
                },
                Err(error) => LiveChannelVerbError::RejectionAuthorityFailed {
                    message: format!(
                        "unbound live command rejection authority rejected result: {error}"
                    ),
                },
            }
        }

        async fn record_command_rejection(
            &self,
            session_id: &SessionId,
            channel_id: &LiveChannelId,
            command: LiveCommandPublicKind,
            host_error: &LiveAdapterHostError,
        ) -> LiveChannelVerbError {
            match self
                .runtime_adapter
                .resolve_live_command_rejection_result(session_id, channel_id, command, host_error)
                .await
            {
                Ok(authority) => LiveChannelVerbError::CommandRejected {
                    channel_id: channel_id.to_string(),
                    authority,
                    expected: command,
                    detail: host_error.to_string(),
                    host_error: Box::new(host_error.clone()),
                },
                Err(error) => LiveChannelVerbError::RejectionAuthorityFailed {
                    message: format!("live command rejection authority rejected result: {error}"),
                },
            }
        }

        async fn record_request_rejection(
            &self,
            session_id: &SessionId,
            channel_id: &LiveChannelId,
            request: LiveChannelRequestPublicKind,
            host_error: &LiveAdapterHostError,
        ) -> LiveChannelVerbError {
            match self
                .runtime_adapter
                .resolve_live_channel_request_rejection_result(
                    session_id, channel_id, request, host_error,
                )
                .await
            {
                Ok(authority) => LiveChannelVerbError::RequestRejected {
                    channel_id: channel_id.to_string(),
                    authority,
                    expected: request,
                    detail: Some(host_error.to_string()),
                },
                Err(error) => LiveChannelVerbError::RejectionAuthorityFailed {
                    message: format!(
                        "live channel request rejection authority rejected result: {error}"
                    ),
                },
            }
        }

        /// DEC-P6B-L6: fail closed BEFORE any side effect when the caller
        /// pinned an expected owning session and the machine-resolved owner
        /// differs. RPC passes `None` (channel-addressed, unchanged); the
        /// bridge arms pass the member session.
        fn check_session_pin(
            channel_id: &LiveChannelId,
            resolved: &SessionId,
            expected_session: Option<&SessionId>,
        ) -> Result<(), LiveChannelVerbError> {
            match expected_session {
                Some(expected) if expected != resolved => {
                    Err(LiveChannelVerbError::SessionPinMismatch {
                        channel_id: channel_id.to_string(),
                    })
                }
                _ => Ok(()),
            }
        }

        // --- channel verbs -------------------------------------------------

        /// Revoke generated append/recovery custody before retiring transport,
        /// then commit close and acknowledge retained terminal-fault publication.
        /// `None` leaves an ordinary transport to its existing coordinator.
        #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
        pub async fn close_experimental_live_channel(
            &self,
            host: &Arc<LiveAdapterHost>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            channel: &LiveChannelId,
        ) -> Result<Option<LiveCloseResult>, crate::surface::ExperimentalLiveChannelCloseError>
        {
            self.close_experimental_live_channel_for(
                host,
                authority,
                channel,
                meerkat_core::LiveChannelCloseReason::ClientRequested,
            )
            .await
        }

        /// [`Self::close_experimental_live_channel`] naming why the channel
        /// closes (carried to the committed close's
        /// `AgentEvent::LiveChannelClosed`).
        #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
        pub async fn close_experimental_live_channel_for(
            &self,
            host: &Arc<LiveAdapterHost>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            channel: &LiveChannelId,
            reason: meerkat_core::LiveChannelCloseReason,
        ) -> Result<Option<LiveCloseResult>, crate::surface::ExperimentalLiveChannelCloseError>
        {
            self.close_experimental_live_channel_inner(
                host,
                authority,
                channel,
                ExperimentalLiveClosePurpose::Explicit,
                reason,
            )
            .await
        }

        /// Judge the client's raw decoded-audio counters for the output the
        /// runtime requested media health for (the channel's first assistant
        /// output). A media fault closes the channel through the ordinary
        /// explicit close (retained summary custody is the normal path)
        /// before the verdict is returned, so a client that receives
        /// `media_fault` may reopen at once when `reopen_recommended`.
        #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
        pub async fn report_experimental_live_media_health(
            &self,
            host: &Arc<LiveAdapterHost>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            channel: &LiveChannelId,
            report: &meerkat_contracts::LiveMediaHealthParams,
        ) -> Result<
            meerkat_contracts::LiveMediaHealthResult,
            crate::surface::ExperimentalLiveMediaHealthError,
        > {
            use crate::surface::ExperimentalLiveMediaHealthError;
            let session_id = self
                .runtime_adapter
                .live_session_for_active_channel(channel)
                .await
                .ok_or_else(|| {
                    ExperimentalLiveMediaHealthError::Refused(
                        "the channel is not active".to_string(),
                    )
                })?;
            if report.channel_id != channel.as_str() {
                return Err(ExperimentalLiveMediaHealthError::Refused(
                    "the report names another channel".to_string(),
                ));
            }
            let max_rms_micros = crate::surface::live_media_health_rms_micros(report.max_rms);
            let judgement = self
                .runtime_adapter
                .observe_live_media_health(
                    &session_id,
                    channel,
                    &report.output_id,
                    report.decoded_frames,
                    report.audible_frames,
                    max_rms_micros,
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
                %channel,
                decoded_frames = report.decoded_frames,
                audible_frames = report.audible_frames,
                max_rms_micros,
                reopen_recommended = judgement.reopen_recommended(),
                "the channel's first assistant output decoded silent; closing it on a media fault"
            );
            self.close_experimental_live_channel(host, authority, channel)
                .await?;
            // The committed close reports `LiveChannelClosed` (reason
            // `media_fault`) on the session event stream through the
            // runtime's close publisher.
            Ok(meerkat_contracts::LiveMediaHealthResult {
                verdict: meerkat_contracts::LiveMediaHealthVerdict::MediaFault,
                reopen_recommended: judgement.reopen_recommended(),
            })
        }

        /// The sealed recovery proves its append already resolved ambiguous.
        /// Its drain worker is realizing this close and cannot join itself.
        #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
        pub async fn close_experimental_live_channel_for_context_recovery(
            &self,
            host: &Arc<LiveAdapterHost>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            recovery: &meerkat_runtime::live_execution::LiveContextAmbiguityRecoveryAuthority,
        ) -> Result<Option<LiveCloseResult>, crate::surface::ExperimentalLiveChannelCloseError>
        {
            let binding = self
                .runtime_adapter
                .live_delegation_runtime_binding(
                    recovery.session_id(),
                    recovery.closing_channel_id(),
                )
                .await
                .map_err(|error| {
                    crate::surface::ExperimentalLiveChannelCloseError::LifecycleAuthority(
                        error.to_string(),
                    )
                })?;
            if binding.runtime_id() != recovery.runtime_id()
                || binding.fence_token() != recovery.fence_token()
                || binding.generation() != recovery.generation()
            {
                return Err(crate::surface::ExperimentalLiveChannelCloseError::BindingMismatch);
            }
            self.close_experimental_live_channel_inner(
                host,
                authority,
                recovery.closing_channel_id(),
                ExperimentalLiveClosePurpose::ContextRecovery,
                meerkat_core::LiveChannelCloseReason::Replaced,
            )
            .await
        }

        #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
        pub async fn close_experimental_live_channel_for_result_recovery(
            &self,
            host: &Arc<LiveAdapterHost>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            recovery: &meerkat_runtime::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
        ) -> Result<Option<LiveCloseResult>, crate::surface::ExperimentalLiveChannelCloseError>
        {
            let binding = self
                .runtime_adapter
                .live_delegation_runtime_binding(
                    recovery.session_id(),
                    recovery.closing_channel_id(),
                )
                .await
                .map_err(|error| {
                    crate::surface::ExperimentalLiveChannelCloseError::LifecycleAuthority(
                        error.to_string(),
                    )
                })?;
            if binding.runtime_id() != recovery.runtime_id()
                || binding.fence_token() != recovery.fence_token()
                || binding.generation() != recovery.generation()
            {
                return Err(crate::surface::ExperimentalLiveChannelCloseError::BindingMismatch);
            }
            self.close_experimental_live_channel_inner(
                host,
                authority,
                recovery.closing_channel_id(),
                ExperimentalLiveClosePurpose::ResultRecovery,
                meerkat_core::LiveChannelCloseReason::Replaced,
            )
            .await
        }

        #[cfg(all(feature = "live-webrtc", feature = "openai-live"))]
        async fn close_experimental_live_channel_inner(
            &self,
            host: &Arc<LiveAdapterHost>,
            authority: &dyn crate::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider,
            channel: &LiveChannelId,
            purpose: ExperimentalLiveClosePurpose,
            reason: meerkat_core::LiveChannelCloseReason,
        ) -> Result<Option<LiveCloseResult>, crate::surface::ExperimentalLiveChannelCloseError>
        {
            use crate::experimental_gpt_live::ExperimentalLivePhysicalClose;
            use crate::surface::ExperimentalLiveChannelCloseError;

            // In flight from the first step to the last, committed or failed.
            let _close_in_flight = self.runtime_adapter.begin_live_channel_close(channel);
            let session = self
                .runtime_adapter
                .live_session_for_status_channel(channel)
                .await
                .ok_or(ExperimentalLiveChannelCloseError::BindingMismatch)?;
            let close_custody = if matches!(purpose, ExperimentalLiveClosePurpose::Explicit) {
                meerkat_live::traced_live_close_step(
                    Some(channel),
                    "revoke_bound_close_custody",
                    self.runtime_adapter
                        .revoke_bound_live_channel_close_custody(&session, channel),
                )
                .await
                .map_err(|error| {
                    ExperimentalLiveChannelCloseError::LifecycleAuthority(error.to_string())
                })?
            } else {
                None
            };
            if close_custody.is_some() {
                // The owner has revoked the channel's custody: its live
                // projections no longer wait behind the member's turn
                // boundary. A projection parked there returns Busy and the
                // experimental transport defers it to the boundary, so the
                // physical close below converges on provider confirmation
                // alone. The release precedes the physical close, so it keys
                // on the generated close custody rather than on the physical
                // close's answer. An ordinary channel holds no close custody
                // and is never released: its projections wait for the
                // boundary exactly as they do when no experimental authority
                // is installed, and the ordinary close the caller falls back
                // to defers its settlement to the boundary instead.
                self.service
                    .release_live_projection_turn_boundary_waiters(&session, channel);
                tracing::info!(
                    target: meerkat_live::LIVE_CLOSE_TRACE_TARGET,
                    channel = %channel,
                    step = "release_projection_waiters",
                    "live projections for the closing channel no longer wait behind the member turn boundary"
                );
            }
            if let Some(custody) = close_custody.as_ref() {
                for recovery_channel in custody.recovery_channel_ids() {
                    if self
                        .runtime_adapter
                        .live_session_for_active_channel(recovery_channel)
                        .await
                        .as_ref()
                        == Some(&session)
                    {
                        let closed = Box::pin(self.close_experimental_live_channel_inner(
                            host,
                            authority,
                            recovery_channel,
                            ExperimentalLiveClosePurpose::Explicit,
                            reason,
                        ))
                        .await?;
                        if closed.is_none() {
                            self.close_live_channel_for(
                                host,
                                recovery_channel,
                                Some(&session),
                                reason,
                            )
                            .await?;
                        }
                    }
                }
            }
            // An explicit owner close converges on its first request: it
            // settles when the provider confirms and otherwise retires the
            // transport locally at the confirmation bound. Recovery-driven
            // closes keep their single-slice observation and retry custody.
            let convergence = if matches!(purpose, ExperimentalLiveClosePurpose::Explicit) {
                crate::experimental_gpt_live::ExperimentalLiveCloseConvergence::WithinBound
            } else {
                crate::experimental_gpt_live::ExperimentalLiveCloseConvergence::SingleSlice
            };
            let physical = meerkat_live::traced_live_close_step(
                Some(channel),
                "physical_close",
                authority.close_physical_if_bound_with(channel, &session, convergence),
            )
            .await
            .map_err(ExperimentalLiveChannelCloseError::PhysicalAuthority)?;
            if matches!(physical, ExperimentalLivePhysicalClose::NotBound) {
                let already_closed = close_custody
                    .as_ref()
                    .is_some_and(|custody| custody.already_closed())
                    // No pending receipt remains for this channel and the
                    // transport holds no binding: the channel completed its
                    // close earlier and the machine retains only its close
                    // status. A repeated close is a no-op that succeeds, so
                    // callers retrying after a transport fault, a dropped
                    // response, or a dead remote converge instead of failing
                    // forever with a binding error.
                    || (matches!(purpose, ExperimentalLiveClosePurpose::Explicit)
                        && close_custody.is_none()
                        && self
                            .runtime_adapter
                            .live_session_for_active_channel(channel)
                            .await
                            .is_none());
                if already_closed {
                    self.runtime_adapter
                        .retire_live_assistant_output_handles(&session, channel);
                    authority.unbind_channel(channel, &session).await;
                    return Ok(Some(LiveCloseResult {
                        status: meerkat_contracts::LiveCloseStatus::Closed,
                    }));
                }
                return Ok(None);
            }
            if !matches!(purpose, ExperimentalLiveClosePurpose::ContextRecovery)
                && let meerkat_runtime::live_context_mirror::LiveContextDrainCompletion::Failed(
                    error,
                ) = meerkat_live::traced_live_close_step(
                    Some(channel),
                    "quiesce_context_outbox",
                    self.runtime_adapter
                        .quiesce_live_context_outbox_for_channel(&session, channel),
                )
                .await
            {
                tracing::warn!(%error, %channel, "closing with retained post-commit context delivery failure");
            }
            // Output publication drains before taking the terminal lease.
            let _lease = meerkat_live::traced_live_close_step(
                Some(channel),
                "lifecycle_lease",
                self.runtime_adapter
                    .acquire_live_open_lifecycle_lease(&session),
            )
            .await
            .map_err(|error| {
                ExperimentalLiveChannelCloseError::LifecycleAuthority(error.to_string())
            })?;
            let result = if self
                .runtime_adapter
                .live_session_for_active_channel(channel)
                .await
                .as_ref()
                == Some(&session)
            {
                meerkat_live::traced_live_close_step(
                    Some(channel),
                    "close_verb",
                    self.close_live_channel_for(host, channel, Some(&session), reason),
                )
                .await?
            } else {
                if !self
                    .live_channel_status(host, channel, Some(&session))
                    .await?
                    .is_closed()
                {
                    return Err(ExperimentalLiveChannelCloseError::BindingMismatch);
                }
                LiveCloseResult {
                    status: meerkat_contracts::LiveCloseStatus::Closed,
                }
            };
            meerkat_live::traced_live_close_step(
                Some(channel),
                "report_terminal",
                physical.report_terminal(host, &session, channel),
            )
            .await
            .map_err(ExperimentalLiveChannelCloseError::TerminalProjection)?;
            self.runtime_adapter
                .retire_live_assistant_output_handles(&session, channel);
            meerkat_live::traced_live_close_step(
                Some(channel),
                "unbind_channel",
                authority.unbind_channel(channel, &session),
            )
            .await;
            Ok(Some(result))
        }

        /// `live/close`: reserve → generated close authority → host commit.
        ///
        /// The physical close and the commit-target read are the only steps
        /// on the caller's future; from the commit target on, settlement, the
        /// generated commit, and the host realization run on one owned task,
        /// so a caller that stops observing (an RPC deadline, a dropped
        /// response) cannot leave the transport retired with the machine
        /// channel still active. Close-time assistant playback settlement
        /// never waits out a running member turn: when the turn boundary is
        /// held, the close records its result at once and the playback row
        /// settles on a deferred task once the boundary frees
        /// (`DeferLiveCloseSettlement`, `LIVE_CLOSE_DEFERRED_SETTLEMENT_BOUND`),
        /// so a close with a running executor returns like an idle close.
        pub async fn close_live_channel(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
        ) -> Result<LiveCloseResult, LiveChannelVerbError> {
            self.close_live_channel_for(
                host,
                channel_id,
                expected_session,
                meerkat_core::LiveChannelCloseReason::ClientRequested,
            )
            .await
        }

        /// [`Self::close_live_channel`] naming why the channel closes: the
        /// typed reason travels on the host's close observation to the
        /// committed close's `AgentEvent::LiveChannelClosed`.
        pub async fn close_live_channel_for(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
            reason: meerkat_core::LiveChannelCloseReason,
        ) -> Result<LiveCloseResult, LiveChannelVerbError> {
            // In flight from the first step to the last, committed or failed:
            // another owner waits on this close instead of colliding with it.
            #[cfg(feature = "live")]
            let _close_in_flight = self.runtime_adapter.begin_live_channel_close(channel_id);
            let request = LiveChannelRequestPublicKind::Close;
            let Some(session_id) = self
                .runtime_adapter
                .live_session_for_active_channel(channel_id)
                .await
            else {
                return Err(self
                    .record_unbound_channel_request(channel_id, request)
                    .await);
            };
            Self::check_session_pin(channel_id, &session_id, expected_session)?;

            let observation = match meerkat_live::traced_live_close_step(
                Some(channel_id),
                "reserve_close_observation",
                host.reserve_channel_close_observation(channel_id, reason),
            )
            .await
            {
                Ok(observation) => observation,
                Err(error) => {
                    return Err(self
                        .record_request_rejection(&session_id, channel_id, request, &error)
                        .await);
                }
            };
            meerkat_live::traced_live_close_step(
                Some(channel_id),
                "prepare_physical_close",
                host.prepare_channel_physical_close(&observation),
            )
            .await
            .map_err(|error| LiveChannelVerbError::HostCommit {
                message: format!(
                    "physical adapter close failed before generated terminal authority: {error}"
                ),
            })?;
            let target = meerkat_live::traced_live_close_step(
                Some(channel_id),
                "commit_target",
                host.channel_close_commit_target(&observation),
            )
            .await
            .map_err(|error| LiveChannelVerbError::HostCommit {
                message: error.to_string(),
            })?;
            // Projections the transport could not apply while this close was
            // in flight (the member's turn boundary was held) follow the
            // playback settlement to the boundary on the owned task below.
            // They are taken only once the close has committed: a close that
            // fails before that leaves them deferred on the channel for its
            // retry.
            //
            // A deferred provider-managed unmeasured release carries observed
            // speech. The close's own settlement would resolve its still
            // active target as Unmeasured with no text if the member turn
            // ended meanwhile, so such a close always takes the deferred
            // path, which applies the release first and then settles.
            let transcript_deferred = host
                .any_deferred_projection(channel_id, is_unmeasured_playback_release)
                .await;
            let deferred_host = host.owned_handle();
            let service = Arc::clone(self.service);
            let runtime = Arc::clone(self.runtime_adapter);
            let channel = channel_id.clone();
            // Settlement, the generated commit, and its host realization share
            // one owned task. Cancelling an RPC observer cannot drop the
            // accepted handoff.
            let commit = tokio::spawn(async move {
                // The replay this close may detach is recorded in the session
                // machine while the channel is still bound, before the close
                // is: no instant shows the channel closed with rows to come
                // and no record of them. Every way out of this task ends it.
                let mut replay = Some(runtime.begin_live_close_replay(&session_id, &channel).await);
                let mut close_recorded = false;
                let result = async {
                    // The provider transport has drained final output through
                    // canonical projection, so close-specific Unmeasured
                    // settlement may discard any still-unmeasured playback
                    // target. A member turn still running here (an
                    // existing-member delegation executing the spoken request,
                    // or a fork holding the boundary) is never waited for: the
                    // settlement is deferred to the turn boundary and the
                    // close proceeds.
                    let settlement_deferred = transcript_deferred
                        || match meerkat_live::traced_live_close_step(
                        Some(&channel),
                        "settlement",
                        service.resolve_live_assistant_playback_on_channel_close(
                            &session_id,
                            channel.clone(),
                        ),
                    )
                    .await
                    {
                        Ok(_) => false,
                        Err(SessionError::Busy { .. }) => true,
                        Err(error) => {
                            return Err(LiveChannelVerbError::HostCommit {
                                message: format!(
                                    "failed to resolve pending assistant playback before close: {error}"
                                ),
                            });
                        }
                    };
                    let authority = meerkat_live::traced_live_close_step(
                        Some(&channel),
                        "resolve_close_result",
                        runtime.resolve_live_close_result(&session_id, &observation),
                    )
                    .await
                    .map_err(|error| LiveChannelVerbError::ResultAuthority {
                        message: format!("live close authority rejected result: {error}"),
                    })?;
                    close_recorded = true;
                    let Some(close_commit_authority) = authority.channel_close_commit_authority()
                    else {
                        return Err(LiveChannelVerbError::CommitOmitted);
                    };
                    // Keeps the closed channel reachable from the commit to
                    // whoever applies the rows taken below.
                    let rows_retention = deferred_host
                        .retain_channel_close_projection(&session_id, &channel)
                        .await
                        .ok();
                    meerkat_live::traced_live_close_step(
                        Some(&channel),
                        "commit_close",
                        target.commit(close_commit_authority),
                    )
                    .await
                    .map_err(|error| LiveChannelVerbError::HostCommit {
                        message: error.to_string(),
                    })?;
                    let deferred_projections =
                        deferred_host.take_deferred_projections(&channel).await;
                    // A deferred settlement may replay an output start the
                    // member turn's boundary parked; the channel's generated
                    // outputs stay addressable until it is done, and their
                    // retirement runs then.
                    let settles_deferred = settlement_deferred || !deferred_projections.is_empty();
                    let output_hold = settles_deferred
                        .then(|| runtime.hold_live_assistant_output_handles(&session_id, &channel));
                    runtime.retire_live_assistant_output_handles(&session_id, &channel);
                    if settles_deferred {
                        match meerkat_live::traced_live_close_step(
                            Some(&channel),
                            "defer_settlement",
                            runtime.defer_live_close_settlement(&session_id, &channel),
                        )
                        .await
                        {
                            Ok(()) => {
                                let Some(replay) = replay.take() else {
                                    return Err(LiveChannelVerbError::HostCommit {
                                        message: "the close's replay custody was already ended"
                                            .to_string(),
                                    });
                                };
                                let settlement = settle_live_close_playback_deferred(
                                    Arc::clone(&service),
                                    Arc::clone(&runtime),
                                    deferred_host,
                                    deferred_projections,
                                    session_id.clone(),
                                    channel.clone(),
                                    output_hold,
                                    replay,
                                );
                                tokio::spawn(async move {
                                    let outcome = settlement.await;
                                    drop(rows_retention);
                                    outcome
                                });
                            }
                            Err(error) => {
                                service.restore_live_projection_turn_boundary_wait(
                                    &session_id,
                                    &channel,
                                );
                                tracing::warn!(
                                    %error,
                                    %channel,
                                    deferred_projections = deferred_projections.len(),
                                    "deferred live close settlement could not be recorded; its rows are applied at the boundary and the playback row settles at the next close"
                                );
                                replay_deferred_rows_after_give_up(
                                    Arc::clone(&service),
                                    deferred_host,
                                    DeferredRowsCustody {
                                        _retention: rows_retention,
                                        _output_hold: output_hold,
                                    },
                                    deferred_projections.into_iter().enumerate().collect(),
                                    session_id.clone(),
                                    channel.clone(),
                                    replay.take(),
                                );
                            }
                        }
                    } else {
                        service.restore_live_projection_turn_boundary_wait(&session_id, &channel);
                    }
                    Ok(live_close_result_from_machine_authority(&authority))
                }
                .await;
                // Still held here: the close detached nothing (it settled
                // inline, or it failed before it was recorded and the channel
                // stays open), or its realization failed after the close was
                // recorded and what it would have replayed stays behind.
                if let Some(replay) = replay.take() {
                    if result.is_ok() || !close_recorded {
                        replay.finish().await;
                    } else {
                        replay.finish_interrupted().await;
                    }
                }
                if let Err(error) = &result {
                    tracing::warn!(%error, %channel, "live close realization remains incomplete");
                }
                result
            });
            meerkat_live::traced_live_close_step(Some(channel_id), "owned_commit_task", commit)
                .await
                .map_err(|error| LiveChannelVerbError::HostCommit {
                    message: format!("live close realization task failed: {error}"),
                })?
        }

        /// `live/status`: read-only point read over generated status
        /// authority (active channels AND retained closed channels).
        pub async fn live_channel_status(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
        ) -> Result<WireLiveAdapterStatus, LiveChannelVerbError> {
            let request = LiveChannelRequestPublicKind::Status;
            let Some(session_id) = self
                .runtime_adapter
                .live_session_for_status_channel(channel_id)
                .await
            else {
                return Err(self
                    .record_unbound_channel_request(channel_id, request)
                    .await);
            };
            Self::check_session_pin(channel_id, &session_id, expected_session)?;

            let observation = match host.channel_status_observation(channel_id).await {
                Ok(observation) => observation,
                Err(error) => {
                    return Err(self
                        .record_request_rejection(&session_id, channel_id, request, &error)
                        .await);
                }
            };
            let authority = self
                .runtime_adapter
                .resolve_live_channel_status_result(&session_id, &observation)
                .await
                .map_err(|error| LiveChannelVerbError::ResultAuthority {
                    message: format!("live status authority rejected result: {error}"),
                })?;
            wire_live_status_from_machine_authority(&authority)
                .map_err(|message| LiveChannelVerbError::ResultProjection { message })
        }

        /// `live/refresh` (R7/R8): rebuild the channel's configuration from
        /// the history-free refresh export under the identity the channel is
        /// bound to, stamp the host's monotonic snapshot version, enqueue
        /// `Refresh`; the public `queued` status is generated-authority truth.
        pub async fn refresh_live_channel(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
        ) -> Result<LiveRefreshResult, LiveChannelVerbError> {
            let request = LiveChannelRequestPublicKind::Refresh;
            let Some(session_id) = self
                .runtime_adapter
                .live_session_for_active_channel(channel_id)
                .await
            else {
                return Err(self
                    .record_unbound_channel_request(channel_id, request)
                    .await);
            };
            Self::check_session_pin(channel_id, &session_id, expected_session)?;

            // The generated binding read is not a reservation: a channel that
            // retired since the owner lookup gets the same local unbound
            // refusal, never a refresh under the session's text identity.
            let binding = match self
                .runtime_adapter
                .live_channel_binding(&session_id, channel_id)
                .await
            {
                Ok(Some(binding)) => binding,
                Ok(None) => {
                    return Err(self
                        .record_unbound_channel_request(channel_id, request)
                        .await);
                }
                Err(error) => {
                    return Err(LiveChannelVerbError::ResultAuthority {
                        message: format!("live channel binding authority lookup failed: {error}"),
                    });
                }
            };
            let open_config = self
                .live_refresh_config_for_channel(
                    &session_id,
                    channel_id,
                    RealtimeTurningMode::ProviderManaged,
                    binding.into_identity(),
                )
                .await
                .map_err(LiveChannelVerbError::RefreshConfig)?;
            // #176: refresh does not rebuild the WS transport URL and has
            // no factory in scope; the format negotiated at open time stays
            // in force.
            let mut snapshot = build_live_projection_snapshot(&session_id, &open_config, None);
            match host.next_snapshot_version(channel_id).await {
                Ok(version) => snapshot.snapshot_version = version,
                Err(error) => {
                    return Err(self
                        .record_request_rejection(&session_id, channel_id, request, &error)
                        .await);
                }
            }
            match host.enqueue_refresh(channel_id, snapshot).await {
                Ok(acceptance) => {
                    let authority = self
                        .runtime_adapter
                        .resolve_live_refresh_queued_result(&session_id, &acceptance)
                        .await
                        .map_err(|error| LiveChannelVerbError::ResultAuthority {
                            message: format!(
                                "live refresh queued authority rejected result: {error}"
                            ),
                        })?;
                    Ok(live_refresh_result_from_machine_authority(&authority))
                }
                Err(error) => Err(self
                    .record_request_rejection(&session_id, channel_id, request, &error)
                    .await),
            }
        }

        /// Shared command lane: resolve owner → pin → host dispatch →
        /// generated command-result authority → typed mismatch check.
        async fn dispatch_live_command(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
            command_kind: LiveCommandPublicKind,
            command: LiveAdapterCommand,
            authority_context: &'static str,
        ) -> Result<(), LiveChannelVerbError> {
            let Some(session_id) = self
                .runtime_adapter
                .live_session_for_active_channel(channel_id)
                .await
            else {
                return Err(self
                    .record_unbound_command_request(channel_id, command_kind)
                    .await);
            };
            Self::check_session_pin(channel_id, &session_id, expected_session)?;

            match host.send_command_observed(channel_id, command).await {
                Ok(acceptance) => {
                    let authority = self
                        .runtime_adapter
                        .resolve_live_command_result(&session_id, &acceptance)
                        .await
                        .map_err(|error| LiveChannelVerbError::ResultAuthority {
                            message: format!("{authority_context}: {error}"),
                        })?;
                    if authority.command != command_kind {
                        return Err(LiveChannelVerbError::ResultProjection {
                            message: format!(
                                "LiveCommandResultResolved emitted command {:?} for expected {:?}",
                                authority.command, command_kind
                            ),
                        });
                    }
                    Ok(())
                }
                Err(error) => Err(self
                    .record_command_rejection(&session_id, channel_id, command_kind, &error)
                    .await),
            }
        }

        #[allow(
            clippy::too_many_arguments,
            reason = "this exact authority boundary carries command, reservation, and canonical live identity"
        )]
        async fn dispatch_playback_terminal(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            session_id: &SessionId,
            command_kind: LiveCommandPublicKind,
            command: LiveAdapterCommand,
            reservation: meerkat_runtime::meerkat_machine::LiveAssistantOutputTerminalReservation,
            authority_context: &'static str,
        ) -> Result<(), LiveChannelVerbError> {
            let (acceptance, settlement) = match host
                .send_playback_terminal_observed(channel_id, command)
                .await
            {
                Ok(accepted) => accepted,
                Err(error @ LiveAdapterHostError::PlaybackTerminalAcceptedButReceiptFailed(_)) => {
                    let burn = self
                        .runtime_adapter
                        .retain_live_assistant_output_terminal(reservation)
                        .map_err(|commit| commit.to_string());
                    host.fail_playback_waiters_for_channel(
                        channel_id,
                        "playback terminal receipt failed after adapter acceptance",
                    )
                    .await;
                    let close = self
                        .close_live_channel_for(
                            host,
                            channel_id,
                            Some(session_id),
                            meerkat_core::LiveChannelCloseReason::Error,
                        )
                        .await
                        .map(|_| ())
                        .map_err(|close| close.to_string());
                    return Err(LiveChannelVerbError::ResultProjection {
                        message: format!(
                            "{error}; ambiguous terminal cleanup burn={burn:?}, close={close:?}"
                        ),
                    });
                }
                Err(error) => {
                    return Err(self
                        .record_command_rejection(session_id, channel_id, command_kind, &error)
                        .await);
                }
            };
            let acceptance_result = self
                .runtime_adapter
                .resolve_live_command_result(session_id, &acceptance)
                .await
                .map_err(|error| LiveChannelVerbError::ResultAuthority {
                    message: format!("{authority_context}: {error}"),
                })
                .and_then(|authority| {
                    if authority.command == command_kind {
                        Ok(())
                    } else {
                        Err(LiveChannelVerbError::ResultProjection {
                            message: format!(
                                "LiveCommandResultResolved emitted command {:?} for expected {:?}",
                                authority.command, command_kind
                            ),
                        })
                    }
                });
            let settlement_result = match acceptance_result {
                Ok(()) => match tokio::time::timeout(
                    super::LIVE_PLAYBACK_TERMINAL_SETTLEMENT_BOUND,
                    settlement.settle(),
                )
                .await
                {
                    Ok(result) => result.map_err(|error| LiveChannelVerbError::ResultProjection {
                        message: error.to_string(),
                    }),
                    Err(_) => Err(LiveChannelVerbError::ResultProjection {
                        message: "playback terminal projection did not settle before timeout"
                            .to_string(),
                    }),
                },
                Err(error) => Err(error),
            };
            if let Err(primary) = settlement_result {
                // Spend caller permission but retain the exact target for
                // projection-owner retry of already accepted evidence.
                let burn = self
                    .runtime_adapter
                    .retain_live_assistant_output_terminal(reservation)
                    .map_err(|error| error.to_string());
                host.fail_playback_waiters_for_channel(
                    channel_id,
                    "playback terminal became ambiguous after command acceptance",
                )
                .await;
                let close = self
                    .close_live_channel_for(
                        host,
                        channel_id,
                        Some(session_id),
                        meerkat_core::LiveChannelCloseReason::Error,
                    )
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string());
                return Err(LiveChannelVerbError::ResultProjection {
                    message: format!(
                        "{primary}; ambiguous terminal cleanup burn={burn:?}, close={close:?}"
                    ),
                });
            }
            self.runtime_adapter
                .commit_live_assistant_output_terminal(reservation)
                .map_err(|error| LiveChannelVerbError::ResultAuthority {
                    message: error.to_string(),
                })?;
            Ok(())
        }

        /// `live/send_input`: frame-level input by session-id addressing —
        /// stays a LOCAL RPC verb (DL10); extracted for shim parity only,
        /// NO bridge verb consumes it.
        pub async fn send_live_input(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
            chunk: LiveInputChunk,
        ) -> Result<LiveSendInputResult, LiveChannelVerbError> {
            let command_kind = LiveCommandPublicKind::SendInput;
            let Some(session_id) = self
                .runtime_adapter
                .live_session_for_active_channel(channel_id)
                .await
            else {
                return Err(self
                    .record_unbound_command_request(channel_id, command_kind)
                    .await);
            };
            Self::check_session_pin(channel_id, &session_id, expected_session)?;

            match host.send_input_observed(channel_id, chunk).await {
                Ok(acceptance) => {
                    let authority = self
                        .runtime_adapter
                        .resolve_live_command_result(&session_id, &acceptance)
                        .await
                        .map_err(|error| LiveChannelVerbError::ResultAuthority {
                            message: format!("live send_input authority rejected result: {error}"),
                        })?;
                    if authority.command != command_kind {
                        return Err(LiveChannelVerbError::ResultProjection {
                            message: format!(
                                "LiveCommandResultResolved emitted command {:?} for expected {:?}",
                                authority.command, command_kind
                            ),
                        });
                    }
                    Ok(LiveSendInputResult::sent())
                }
                Err(error) => Err(self
                    .record_command_rejection(&session_id, channel_id, command_kind, &error)
                    .await),
            }
        }

        /// `live/commit_input` (I50/G9): flush buffered input; optional
        /// per-commit response modality.
        pub async fn commit_live_input(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
            response_modality: Option<LiveResponseModality>,
        ) -> Result<LiveCommitInputResult, LiveChannelVerbError> {
            self.dispatch_live_command(
                host,
                channel_id,
                expected_session,
                LiveCommandPublicKind::CommitInput,
                LiveAdapterCommand::CommitInput { response_modality },
                "live commit_input authority rejected result",
            )
            .await?;
            Ok(LiveCommitInputResult::committed())
        }

        /// `live/interrupt` (A7): media-plane barge-in via the adapter
        /// command path (never hard-interrupt authority). On success the
        /// webrtc output buffer (when composed) drops queued audio.
        pub async fn interrupt_live_channel(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
        ) -> Result<LiveInterruptResult, LiveChannelVerbError> {
            self.dispatch_live_command(
                host,
                channel_id,
                expected_session,
                LiveCommandPublicKind::Interrupt,
                LiveAdapterCommand::Interrupt,
                "live interrupt authority rejected result",
            )
            .await?;
            #[cfg(feature = "live-webrtc")]
            if let Some(state) = transport_ctx.webrtc {
                state.discard_output_audio(channel_id).await;
            }
            #[cfg(not(feature = "live-webrtc"))]
            let _ = transport_ctx;
            Ok(LiveInterruptResult::interrupted())
        }

        /// `live/truncate` (A7): truncate an assistant item at the caller's
        /// playback cursor.
        pub async fn truncate_live_output(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
            cursor: LiveTruncateCursor,
        ) -> Result<LiveTruncateResult, LiveChannelVerbError> {
            let session_id = self
                .runtime_adapter
                .live_session_for_status_channel(channel_id)
                .await
                .ok_or_else(|| LiveChannelVerbError::ResultAuthority {
                    message: "assistant output channel is not bound".to_string(),
                })?;
            Self::check_session_pin(channel_id, &session_id, expected_session)?;
            let (interaction_id, item_id, content_index, reservation) = if let Some(output_id) =
                cursor.output_id.as_deref()
            {
                let reservation = self
                    .runtime_adapter
                    .reserve_live_assistant_output_handle(&session_id, channel_id, output_id)
                    .await
                    .map_err(|error| LiveChannelVerbError::ResultAuthority {
                        message: error.to_string(),
                    })?;
                let handle = reservation.handle();
                let (response_id, item_id, content_index) =
                    handle
                        .__target()
                        .ok_or_else(|| LiveChannelVerbError::ResultAuthority {
                            message: "assistant output handle has no admitted target".to_string(),
                        })?;
                let _ = response_id;
                (
                    handle.interaction_id(),
                    item_id,
                    content_index,
                    Some(reservation),
                )
            } else {
                (
                    meerkat_core::InteractionId::new(),
                    cursor
                        .item_id
                        .ok_or_else(|| LiveChannelVerbError::ResultAuthority {
                            message: "legacy live truncate requires item_id".to_string(),
                        })?,
                    cursor.content_index.unwrap_or(0),
                    None,
                )
            };
            let command = LiveAdapterCommand::TruncateAssistantOutput {
                interaction_id,
                item_id,
                content_index,
                audio_played_ms: cursor.audio_played_ms,
                reported_playback_prefix: cursor.reported_playback_prefix,
            };
            if let Some(reservation) = reservation {
                self.dispatch_playback_terminal(
                    host,
                    channel_id,
                    &session_id,
                    LiveCommandPublicKind::TruncateAssistantOutput,
                    command,
                    reservation,
                    "live truncate authority rejected result",
                )
                .await?;
            } else {
                self.dispatch_live_command(
                    host,
                    channel_id,
                    expected_session,
                    LiveCommandPublicKind::TruncateAssistantOutput,
                    command,
                    "live truncate authority rejected result",
                )
                .await?;
            }
            #[cfg(feature = "live-webrtc")]
            if let Some(state) = transport_ctx.webrtc {
                state.discard_output_audio(channel_id).await;
            }
            #[cfg(not(feature = "live-webrtc"))]
            let _ = transport_ctx;
            Ok(LiveTruncateResult::truncated())
        }

        /// Resolve one opaque experimental assistant output and report exact
        /// playback completion. Provider response/item identities never cross
        /// the public command boundary.
        pub async fn complete_live_playback(
            &self,
            host: &LiveAdapterHost,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
            output_id: &str,
        ) -> Result<meerkat_contracts::LivePlaybackCompleteResult, LiveChannelVerbError> {
            let session_id = self
                .runtime_adapter
                .live_session_for_status_channel(channel_id)
                .await
                .ok_or_else(|| LiveChannelVerbError::ResultAuthority {
                    message: "assistant output channel is not bound".to_string(),
                })?;
            Self::check_session_pin(channel_id, &session_id, expected_session)?;
            let reservation = self
                .runtime_adapter
                .reserve_live_assistant_output_handle(&session_id, channel_id, output_id)
                .await
                .map_err(|error| LiveChannelVerbError::ResultAuthority {
                    message: error.to_string(),
                })?;
            let handle = reservation.handle();
            let (_response_id, item_id, content_index) =
                handle
                    .__target()
                    .ok_or_else(|| LiveChannelVerbError::ResultAuthority {
                        message: "assistant output handle has no admitted target".to_string(),
                    })?;
            self.dispatch_playback_terminal(
                host,
                channel_id,
                &session_id,
                LiveCommandPublicKind::CompleteAssistantPlayback,
                LiveAdapterCommand::CompleteAssistantPlayback {
                    interaction_id: handle.interaction_id(),
                    item_id,
                    content_index,
                },
                reservation,
                "live playback_complete authority rejected result",
            )
            .await?;
            Ok(meerkat_contracts::LivePlaybackCompleteResult::completed())
        }

        /// Bridge control-verb dispatch (DL10's closed verb set): one
        /// typed outcome per verb, session-pinned pre-effect.
        pub async fn control_live_channel(
            &self,
            host: &LiveAdapterHost,
            transport_ctx: LiveTransportContext<'_>,
            channel_id: &LiveChannelId,
            expected_session: Option<&SessionId>,
            verb: BridgeLiveControlVerb,
        ) -> Result<BridgeLiveControlOutcome, LiveChannelVerbError> {
            match verb {
                BridgeLiveControlVerb::CommitInput => self
                    .commit_live_input(host, channel_id, expected_session, None)
                    .await
                    .map(|result| BridgeLiveControlOutcome::CommitInput {
                        status: result.status,
                    }),
                BridgeLiveControlVerb::Interrupt => self
                    .interrupt_live_channel(host, transport_ctx, channel_id, expected_session)
                    .await
                    .map(|result| BridgeLiveControlOutcome::Interrupt {
                        status: result.status,
                    }),
                BridgeLiveControlVerb::Truncate {
                    item_id,
                    content_index,
                    audio_played_ms,
                } => self
                    .truncate_live_output(
                        host,
                        transport_ctx,
                        channel_id,
                        expected_session,
                        LiveTruncateCursor {
                            output_id: None,
                            item_id: Some(item_id),
                            content_index: Some(content_index),
                            audio_played_ms,
                            reported_playback_prefix: None,
                        },
                    )
                    .await
                    .map(|result| BridgeLiveControlOutcome::Truncate {
                        status: result.status,
                    }),
                BridgeLiveControlVerb::Refresh => self
                    .refresh_live_channel(host, channel_id, expected_session)
                    .await
                    .map(|result| BridgeLiveControlOutcome::Refresh {
                        status: result.status,
                    }),
            }
        }
    }

    #[cfg(feature = "live-webrtc")]
    fn live_webrtc_now_ms() -> Result<u64, String> {
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|err| format!("system time is before Unix epoch: {err}"))?;
        u64::try_from(elapsed.as_millis())
            .map_err(|_| "system time milliseconds overflow u64".to_string())
    }

    #[cfg(feature = "live-webrtc")]
    fn live_webrtc_duration_ms(duration: std::time::Duration) -> Result<u64, String> {
        u64::try_from(duration.as_millis())
            .map_err(|_| "WebRTC token TTL milliseconds overflow u64".to_string())
    }

    /// #176: project the provider's typed realtime audio policy into the
    /// typed [`LiveAudioConfig`] the snapshot carries. `None` when the
    /// factory declines to advertise both audio directions — the caller
    /// fails closed rather than inventing a sample rate.
    pub fn live_audio_config_from_capabilities(
        capabilities: &RealtimeCapabilities,
    ) -> Option<LiveAudioConfig> {
        let input = capabilities.audio_input_format.as_ref()?;
        let output = capabilities.audio_output_format.as_ref()?;
        Some(LiveAudioConfig {
            input_sample_rate_hz: input.sample_rate_hz,
            input_channels: u16::from(input.channels),
            output_sample_rate_hz: output.sample_rate_hz,
            output_channels: u16::from(output.channels),
        })
    }

    /// #176: derive the WS `&format=` query token from the typed audio
    /// policy; fail closed (`None`) when the resolved policy maps to no
    /// token the WS server can parse.
    pub fn live_ws_audio_format_param(audio: &LiveAudioConfig) -> Option<&'static str> {
        const PCM_24K_MONO_RATE_HZ: u32 = 24_000;
        const PCM_24K_MONO_CHANNELS: u16 = 1;
        if audio.input_sample_rate_hz == PCM_24K_MONO_RATE_HZ
            && audio.input_channels == PCM_24K_MONO_CHANNELS
        {
            Some("pcm_24k_mono")
        } else {
            None
        }
    }

    /// A8: build a `LiveProjectionSnapshot` from the resolved open config
    /// (open-path flavor carrying the resolved audio policy; the refresh
    /// path passes `None`).
    pub fn build_live_projection_snapshot(
        session_id: &SessionId,
        open_config: &RealtimeSessionOpenConfig,
        audio_config: Option<LiveAudioConfig>,
    ) -> LiveProjectionSnapshot {
        let mut snapshot = build_live_projection_snapshot_for_runtime(session_id, open_config);
        snapshot.audio_config = audio_config;
        snapshot
    }

    /// A8: derive `LiveContinuityMode` from the projection snapshot and the
    /// canonical seed-completeness fact. Any omitted history is degraded even
    /// when the selected suffix happens to be empty.
    pub fn continuity_from_snapshot(
        snapshot: &LiveProjectionSnapshot,
        seed_status: LiveSeedProjectionStatus,
    ) -> LiveContinuityMode {
        if seed_status.has_known_gaps() {
            LiveContinuityMode::Degraded
        } else if snapshot.seed_messages.is_empty() {
            LiveContinuityMode::Fresh
        } else {
            LiveContinuityMode::TranscriptOnly
        }
    }

    /// Exhaustive: generated authority emits only `Closed` today; a future
    /// variant forces a compile error here.
    pub fn live_close_result_from_machine_authority(
        authority: &meerkat_runtime::meerkat_machine::LiveCloseResultAuthority,
    ) -> LiveCloseResult {
        match authority.status {
            meerkat_runtime::meerkat_machine::dsl::LiveClosePublicStatus::Closed => {
                LiveCloseResult::closed()
            }
        }
    }

    /// Exhaustive: generated authority emits only `Queued` today.
    pub fn live_refresh_result_from_machine_authority(
        authority: &meerkat_runtime::meerkat_machine::LiveRefreshResultAuthority,
    ) -> LiveRefreshResult {
        match authority.status {
            meerkat_runtime::meerkat_machine::dsl::LiveRefreshPublicStatus::Queued => {
                LiveRefreshResult::queued()
            }
        }
    }

    pub fn wire_live_status_from_machine_authority(
        authority: &meerkat_runtime::meerkat_machine::LiveChannelStatusAuthority,
    ) -> Result<WireLiveAdapterStatus, String> {
        use meerkat_runtime::meerkat_machine::dsl::LiveChannelPublicStatus;

        match authority.status {
            LiveChannelPublicStatus::Idle => Ok(WireLiveAdapterStatus::Idle),
            LiveChannelPublicStatus::Opening => Ok(WireLiveAdapterStatus::Opening),
            LiveChannelPublicStatus::Ready => Ok(WireLiveAdapterStatus::Ready),
            LiveChannelPublicStatus::Closing => Ok(WireLiveAdapterStatus::Closing),
            LiveChannelPublicStatus::Closed => Ok(match authority.media_fault_reopen_recommended {
                Some(reopen_recommended) => WireLiveAdapterStatus::Closed {
                    reason: Some(meerkat_contracts::WireLiveCloseReason::MediaFault),
                    reopen_recommended,
                },
                None => WireLiveAdapterStatus::closed(),
            }),
            LiveChannelPublicStatus::Degraded => {
                let reason = authority.degradation_reason.ok_or_else(|| {
                    "LiveChannelStatusResolved emitted degraded status without reason".to_string()
                })?;
                Ok(WireLiveAdapterStatus::Degraded {
                    reason: wire_live_degradation_reason_from_machine_authority(
                        reason,
                        authority.degradation_detail.as_deref(),
                    ),
                })
            }
        }
    }

    fn wire_live_degradation_reason_from_machine_authority(
        reason: meerkat_runtime::meerkat_machine::dsl::LiveChannelDegradationReason,
        detail: Option<&str>,
    ) -> WireLiveDegradationReason {
        use meerkat_runtime::meerkat_machine::dsl::LiveChannelDegradationReason;

        match reason {
            LiveChannelDegradationReason::RateLimited => WireLiveDegradationReason::RateLimited,
            LiveChannelDegradationReason::ProviderThrottled => {
                WireLiveDegradationReason::ProviderThrottled
            }
            LiveChannelDegradationReason::NetworkUnstable => {
                WireLiveDegradationReason::NetworkUnstable
            }
            LiveChannelDegradationReason::Other => WireLiveDegradationReason::Other {
                detail: detail.unwrap_or_default().to_string(),
            },
            LiveChannelDegradationReason::Unknown => WireLiveDegradationReason::Unknown {
                debug: detail
                    .unwrap_or("unknown live channel degradation")
                    .to_string(),
            },
        }
    }

    /// Coerce a `RecoveryError` into a `SessionError` for the
    /// recovery-error-bearing entry points
    /// (`recover_live_session_for_realtime_open`). Each variant maps to
    /// the closest typed equivalent the surface-agnostic
    /// `SessionError` carries; surfaces that need richer translation
    /// can keep using `RecoveryContext` directly.
    fn recovery_error_to_session_error(
        error: crate::session_runtime::errors::RecoveryError,
    ) -> SessionError {
        use crate::session_runtime::errors::RecoveryError;
        match error {
            RecoveryError::Recovery(
                meerkat_core::SurfaceSessionRecoveryError::RestoreRejected(record),
            ) => SessionError::restore_rejected(record),
            RecoveryError::Recovery(error) => SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(error.to_string()),
            ),
            RecoveryError::BindingPreparation { .. } => SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(error.to_string()),
            ),
            RecoveryError::Session(session_error) => session_error,
        }
    }

    fn combine_recovery_materialization_cleanup_errors(
        primary_error: SessionError,
        cleanup_error: SessionError,
    ) -> SessionError {
        SessionError::Agent(AgentError::InternalError(format!(
            "{primary_error}; additionally failed to clean up newly recovered runtime: {cleanup_error}"
        )))
    }

    fn combine_staged_materialization_replenish_errors(
        primary_error: SessionError,
        replenish_error: SessionError,
    ) -> SessionError {
        SessionError::Agent(AgentError::InternalError(format!(
            "{primary_error}; additionally failed to replenish staged capacity before materialization rollback: {replenish_error}"
        )))
    }

    #[cfg(test)]
    mod tests {
        use super::{
            combine_recovery_materialization_cleanup_errors,
            combine_staged_materialization_replenish_errors,
        };
        use meerkat_core::error::AgentError;
        use meerkat_core::service::SessionError;

        #[test]
        fn recovery_materialization_error_retains_cleanup_failure() {
            let combined = combine_recovery_materialization_cleanup_errors(
                SessionError::Agent(AgentError::InternalError(
                    "synthetic materialization failure".to_string(),
                )),
                SessionError::Agent(AgentError::InternalError(
                    "synthetic unregister failure".to_string(),
                )),
            );
            let rendered = combined.to_string();
            assert!(rendered.contains("synthetic materialization failure"));
            assert!(rendered.contains("synthetic unregister failure"));
        }

        #[test]
        fn staged_materialization_error_retains_replenish_failure() {
            let combined = combine_staged_materialization_replenish_errors(
                SessionError::Agent(AgentError::InternalError(
                    "synthetic materialization failure".to_string(),
                )),
                SessionError::Agent(AgentError::InternalError(
                    "synthetic capacity replenish failure".to_string(),
                )),
            );
            let rendered = combined.to_string();
            assert!(rendered.contains("synthetic materialization failure"));
            assert!(rendered.contains("synthetic capacity replenish failure"));
        }
    }
}

#[cfg(test)]
mod prompt_truth_tests {
    use super::{
        LiveSeedProjectionError, LiveSeedProjectionStatus, LiveSeedWindow,
        build_live_projection_snapshot_for_runtime, realtime_projection_messages,
        realtime_projection_messages_with_window, serialized_message_chars,
    };
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, SessionId, StopReason, SystemMessage,
        SystemNoticeKind, SystemNoticeMessage, SystemPromptKey, SystemPromptVersion, UserMessage,
    };
    use meerkat_core::{
        Provider, Session, SessionLlmIdentity, SystemPromptUpdateRequest, SystemPromptUpdateStatus,
    };
    use meerkat_llm_core::realtime_session::RealtimeSessionOpenConfig;

    fn test_identity() -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: "gpt-realtime-2".to_string(),
            provider: Provider::OpenAI,
            provider_params: None,
            self_hosted_server_id: None,
            auth_binding: None,
        }
    }

    fn assistant_text(content: &str) -> Message {
        Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: content.to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
        ))
    }

    fn window_test_session() -> Session {
        let mut session = Session::new();
        session.push_batch(vec![
            Message::System(SystemMessage::new("current instruction")),
            Message::User(UserMessage::compaction_summary("prior history summary")),
            Message::User(UserMessage::injected_context("old injected context")),
            Message::User(UserMessage::text("old user turn")),
            assistant_text("old assistant turn"),
            Message::User(UserMessage::injected_context("new injected context")),
            Message::User(UserMessage::text("new user turn")),
            assistant_text("new assistant turn"),
        ]);
        session
    }

    #[test]
    fn live_projection_requires_no_build_state() {
        let mut session = Session::new();
        session.push(Message::System(SystemMessage::new("transcript fallback")));

        assert_eq!(
            realtime_projection_messages(&session).expect("full projection"),
            session.messages()
        );
        assert_eq!(
            RealtimeSessionOpenConfig::canonical_system_messages(session.messages()),
            vec!["transcript fallback"]
        );
    }

    #[test]
    fn live_projection_selects_latest_versioned_system_prompt() {
        let mut session = Session::new();
        session.append_system_message("ordinary prompt");
        session
            .update_system_prompt(SystemPromptUpdateRequest {
                key: SystemPromptKey::new("primary").expect("prompt key"),
                expected_version: None,
                target_message_index: Some(0),
                content: "version one".to_string(),
                actor: Some("host-test".to_string()),
                expected_parent_revision: None,
            })
            .expect("version one");
        session
            .update_system_prompt(SystemPromptUpdateRequest {
                key: SystemPromptKey::new("primary").expect("prompt key"),
                expected_version: Some(SystemPromptVersion::INITIAL),
                target_message_index: None,
                content: "version two".to_string(),
                actor: Some("host-test".to_string()),
                expected_parent_revision: None,
            })
            .expect("version two");

        let projected = realtime_projection_messages(&session).expect("full projection");
        assert_eq!(projected.len(), 1);
        assert!(matches!(
            &projected[0],
            Message::System(system) if system.content == "version two"
        ));
        let windowed = realtime_projection_messages_with_window(
            &session,
            LiveSeedWindow::new(10_000).expect("non-zero window"),
        )
        .expect("windowed projection");
        assert_eq!(windowed.messages, projected);
        assert_eq!(windowed.status, LiveSeedProjectionStatus::Complete);

        let retry = session
            .update_system_prompt(SystemPromptUpdateRequest {
                key: SystemPromptKey::new("primary").expect("prompt key"),
                expected_version: Some(SystemPromptVersion::INITIAL),
                target_message_index: None,
                content: "version two".to_string(),
                actor: Some("host-test".to_string()),
                expected_parent_revision: None,
            })
            .expect("exact retry");
        assert_eq!(retry.status, SystemPromptUpdateStatus::Duplicate);
    }

    #[test]
    fn system_message_subsequence_distinguishes_absence_from_authored_whitespace() {
        let empty_session = Session::new();
        assert!(
            RealtimeSessionOpenConfig::canonical_system_messages(empty_session.messages())
                .is_empty()
        );

        let mut session = Session::new();
        session.push_batch(vec![
            Message::System(SystemMessage::new("")),
            Message::System(SystemMessage::new(" \t ")),
            Message::User(UserMessage::text("work")),
        ]);
        assert_eq!(
            RealtimeSessionOpenConfig::canonical_system_messages(session.messages()),
            vec!["", " \t "]
        );
    }

    #[test]
    fn live_projection_collects_all_systems_without_rewriting_history() {
        let current = "current instruction";
        let mut session = Session::new();
        session.push_batch(vec![
            Message::User(UserMessage::text("old user")),
            Message::System(SystemMessage::new("initial instruction")),
            assistant_text("old assistant"),
            Message::System(SystemMessage::new(current)),
        ]);
        assert_eq!(
            realtime_projection_messages(&session).expect("full projection"),
            session.messages()
        );
        assert_eq!(
            RealtimeSessionOpenConfig::canonical_system_messages(session.messages()),
            vec!["initial instruction", "current instruction"]
        );
    }

    #[test]
    fn live_seed_window_rejects_zero() {
        assert!(matches!(
            LiveSeedWindow::new(0),
            Err(LiveSeedProjectionError::ZeroWindow)
        ));
    }

    #[test]
    fn live_seed_window_preserves_full_projection_when_it_fits() {
        let session = window_test_session();
        let full = realtime_projection_messages(&session).expect("full projection");
        let full_chars = full
            .iter()
            .map(serialized_message_chars)
            .collect::<Result<Vec<_>, _>>()
            .expect("serialized costs")
            .into_iter()
            .sum();

        let projection = realtime_projection_messages_with_window(
            &session,
            LiveSeedWindow::new(full_chars).expect("positive window"),
        )
        .expect("bounded projection");

        assert_eq!(projection.messages, full);
        assert_eq!(projection.status, LiveSeedProjectionStatus::Complete);
    }

    #[test]
    fn live_seed_window_is_deterministic_at_an_exact_boundary() {
        let session = window_test_session();
        let full = realtime_projection_messages(&session).expect("full projection");
        let full_chars = full
            .iter()
            .map(serialized_message_chars)
            .collect::<Result<Vec<_>, _>>()
            .expect("serialized costs")
            .into_iter()
            .sum::<usize>();
        let window = LiveSeedWindow::new(full_chars - 1).expect("positive boundary window");

        let first = realtime_projection_messages_with_window(&session, window)
            .expect("first bounded projection");
        let second = realtime_projection_messages_with_window(&session, window)
            .expect("second bounded projection");

        assert_eq!(first.messages, second.messages);
        assert_eq!(first.status, second.status);
        assert!(first.status.has_known_gaps());
    }

    #[test]
    fn live_seed_window_keeps_summary_and_newest_complete_turn() {
        let session = window_test_session();
        let full = realtime_projection_messages(&session).expect("full projection");
        let costs = full
            .iter()
            .map(serialized_message_chars)
            .collect::<Result<Vec<_>, _>>()
            .expect("serialized costs");
        let budget = costs[1] + costs[5..].iter().sum::<usize>();

        let projection = realtime_projection_messages_with_window(
            &session,
            LiveSeedWindow::new(budget).expect("positive window"),
        )
        .expect("bounded projection");

        let mut expected = full[1..2].to_vec();
        expected.extend_from_slice(&full[5..]);
        assert_eq!(projection.messages, expected);
        let selected_chars = projection
            .messages
            .iter()
            .map(serialized_message_chars)
            .collect::<Result<Vec<_>, _>>()
            .expect("selected serialized costs")
            .into_iter()
            .sum::<usize>();
        assert!(selected_chars <= budget);
        assert_eq!(
            projection.status,
            LiveSeedProjectionStatus::Windowed {
                dropped_messages: 4,
                included_compaction_summary: true,
            }
        );
    }

    #[test]
    fn live_seed_window_never_keeps_a_partial_newest_turn() {
        let session = window_test_session();
        let full = realtime_projection_messages(&session).expect("full projection");
        let costs = full
            .iter()
            .map(serialized_message_chars)
            .collect::<Result<Vec<_>, _>>()
            .expect("serialized costs");
        let latest_turn_chars = costs[5..].iter().sum::<usize>();
        let budget = costs[1] + latest_turn_chars - 1;

        let projection = realtime_projection_messages_with_window(
            &session,
            LiveSeedWindow::new(budget).expect("positive window"),
        )
        .expect("bounded projection");

        assert_eq!(projection.messages.len(), 1);
        assert!(matches!(
            &projection.messages[0],
            Message::User(user) if user.transcript_role.is_compaction_summary()
        ));
        assert_eq!(
            projection.status,
            LiveSeedProjectionStatus::Windowed {
                dropped_messages: 7,
                included_compaction_summary: true,
            }
        );
    }

    #[test]
    fn live_seed_window_keeps_the_complete_ordered_prefix_of_the_newest_turn() {
        let mut session = Session::new();
        session.push_batch(vec![
            Message::User(UserMessage::text("old user")),
            assistant_text("old assistant"),
            Message::System(SystemMessage::new("new rule")),
            Message::SystemNotice(SystemNoticeMessage::new(
                SystemNoticeKind::Generic,
                "boundary notice",
            )),
            Message::User(UserMessage::injected_context("ambient context")),
            Message::User(UserMessage::text("recent user")),
            assistant_text("recent assistant"),
        ]);
        let full = realtime_projection_messages(&session).expect("full projection");
        let budget = full[2..]
            .iter()
            .map(serialized_message_chars)
            .collect::<Result<Vec<_>, _>>()
            .expect("serialized costs")
            .into_iter()
            .sum::<usize>();

        let projection = realtime_projection_messages_with_window(
            &session,
            LiveSeedWindow::new(budget).expect("positive window"),
        )
        .expect("complete newest turn must fit");

        assert_eq!(projection.messages, full[2..].to_vec());
        assert_eq!(
            projection.status,
            LiveSeedProjectionStatus::Windowed {
                dropped_messages: 2,
                included_compaction_summary: false,
            }
        );
    }

    #[test]
    fn system_rows_follow_the_same_bounded_replay_policy_as_other_messages() {
        let huge = "x".repeat(100_000);
        let mut session = Session::new();
        session.push_batch(vec![
            Message::System(SystemMessage::new(huge)),
            Message::System(SystemMessage::new("")),
            Message::User(UserMessage::text("old user")),
            assistant_text("old assistant"),
            Message::User(UserMessage::text("recent user")),
            assistant_text("recent assistant"),
        ]);
        let full = realtime_projection_messages(&session).expect("full projection");
        let costs = full
            .iter()
            .map(serialized_message_chars)
            .collect::<Result<Vec<_>, _>>()
            .expect("serialized costs");
        let budget = costs[4] + costs[5];

        let projection = realtime_projection_messages_with_window(
            &session,
            LiveSeedWindow::new(budget).expect("positive window"),
        )
        .expect("ordinary ordered rows outside the replay window may be omitted");
        assert_eq!(projection.messages, full[4..]);
        assert_eq!(
            projection.status,
            LiveSeedProjectionStatus::Windowed {
                dropped_messages: 4,
                included_compaction_summary: false,
            }
        );
    }

    #[test]
    fn runtime_snapshot_carries_exact_system_drift_witness() {
        let open_config = RealtimeSessionOpenConfig::new(
            meerkat_contracts::RealtimeTurningMode::ProviderManaged,
            test_identity(),
            Vec::new(),
            vec![
                Message::System(SystemMessage::new("first")),
                Message::System(SystemMessage::new("second")),
                Message::User(UserMessage::text("hi")),
            ],
        )
        .expect("ordered System messages must be representable");
        let snapshot = build_live_projection_snapshot_for_runtime(&SessionId::new(), &open_config);
        assert_eq!(snapshot.canonical_system_messages, vec!["first", "second"]);
    }

    #[test]
    fn runtime_snapshot_system_drift_witness_is_empty_without_system_rows() {
        let open_config = RealtimeSessionOpenConfig::new(
            meerkat_contracts::RealtimeTurningMode::ProviderManaged,
            test_identity(),
            Vec::new(),
            vec![Message::User(UserMessage::text("ordinary dialogue"))],
        )
        .expect("ordinary dialogue must be representable");
        let snapshot = build_live_projection_snapshot_for_runtime(&SessionId::new(), &open_config);
        assert!(snapshot.canonical_system_messages.is_empty());
    }
}

#[cfg(all(test, feature = "openai-live"))]
mod experimental_live_open_error_tests {
    use super::{ExperimentalLiveChannelOpenError, experimental_live_open_error};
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
        let refused = experimental_live_open_error(LiveOpenError::ExecutionProfileAdmission(
            LiveExecutionProfileAdmissionError::Refused(synthetic("synthetic profile refusal")),
        ));
        assert!(
            matches!(
                &refused,
                ExperimentalLiveChannelOpenError::ExecutionProfile(detail)
                    if detail.contains("synthetic profile refusal")
            ),
            "an abandoned admission keeps the refusal: {refused:?}"
        );

        let unabandoned = experimental_live_open_error(LiveOpenError::ExecutionProfileAdmission(
            LiveExecutionProfileAdmissionError::AbandonmentFailed {
                refusal: synthetic("synthetic profile refusal"),
                abandonment: synthetic("synthetic abandonment failure"),
            },
        ));
        assert!(
            matches!(
                &unabandoned,
                ExperimentalLiveChannelOpenError::BindingCleanup {
                    binding: ExperimentalLiveOpenAuthorityError::ChannelBindingFailed,
                    cleanup,
                } if cleanup.contains("synthetic abandonment failure")
            ),
            "a failed abandonment is reported, never claimed done: {unabandoned:?}"
        );
    }
}
