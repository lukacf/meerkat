//! Meerkat runtime command/result and snapshot support types.
//!
//! The authority surface now lives in `meerkat_machine.rs`; this module holds
//! the supporting command/result enums and the durable diagnostic snapshots that
//! remain useful after cutover.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::meerkat_machine::{
    CommsDrainMode, CommsDrainPhase, DrainExitReason, RuntimeExecutorAttachmentWitness, dsl,
};
use indexmap::IndexSet;
use meerkat_core::RuntimeEpochId;
use meerkat_core::agent::CommsRuntime;
use meerkat_core::image_generation::{
    ImageOperationApprovalReason, ImageOperationDenialReason, ImageOperationId,
    ImageOperationPhase, ImageOperationTerminalClass, ImageProviderTerminalObservation,
    ProviderTextDisposition, SessionModelRoutingStatus, SwitchTurnApprovalReason,
    SwitchTurnControlResult, SwitchTurnIntent, SwitchTurnRequestId,
};
use meerkat_core::lifecycle::WaitRequestId;
use meerkat_core::lifecycle::core_executor::CoreExecutor;
use meerkat_core::lifecycle::run_primitive::{ModelId, TurnMetadataOverride};
use meerkat_core::lifecycle::{InputId, RunId};
use meerkat_core::lifecycle::{RunBoundaryReceipt, RunId as LifecycleRunId};
use meerkat_core::ops::OperationId;
use meerkat_core::ops_lifecycle::OperationLifecycleSnapshot;
use meerkat_core::types::HandlingMode;
use meerkat_core::types::SessionId;
use meerkat_machine_derive::CommandManifest;
use meerkat_machine_schema::catalog::dsl::meerkat_machine::MeerkatMachineInputVariant;
use serde::{Deserialize, Serialize};

use crate::AcceptOutcome;
use crate::identifiers::LogicalRuntimeId;
use crate::ingress_types::{ContentShape, RequestId, ReservationKey};
use crate::input::Input;
use crate::input_state::InputLifecycleState;
use crate::input_state::InputTerminalOutcome;
use crate::input_state::StoredInputState;
use crate::runtime_event::RuntimeEventEnvelope;
use crate::runtime_state::RuntimeState;
use crate::traits::{
    DestroyReport, RecoveryReport, RecycleReport, ResetReport, RetireReport,
    RuntimeControlPlaneError, RuntimeDriverError,
};

/// Per-turn LLM hot-swap reconfigure request.
///
/// `provider_params`, `reasoning_effort` and `auth_binding` carry the
/// canonical Inherit/Set/Clear tri-state via [`TurnMetadataOverride`]: `None`
/// preserves the durable value, `Some(Set)` overrides it, and `Some(Clear)`
/// removes it. The illegal "set and clear" fourth state is structurally
/// unrepresentable.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct SessionLlmReconfigureRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Exact configured server route for a self-hosted model. Provider/model
    /// alone cannot distinguish two local servers exposing the same model id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_hosted_server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<
        TurnMetadataOverride<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    >,
    /// The session's provider-neutral reasoning effort level, decided on its
    /// own beside `provider_params`: `Some(Set)` sets it, `Some(Clear)`
    /// removes it, `None` keeps it, across a `provider_params` change too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort:
        Option<TurnMetadataOverride<meerkat_core::model_profile::capabilities::EffortLevel>>,
    /// Optional realm-scoped connection override resolved through the tri-state:
    /// `Some(Set)` swaps the binding, `Some(Clear)` removes it, `None` preserves
    /// the session's existing `SessionLlmIdentity.auth_binding`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<TurnMetadataOverride<meerkat_core::AuthBindingRef>>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionLlmCapabilitySurfaceStatus {
    Resolved,
    #[default]
    Unresolved,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct SessionLlmCapabilitySurface {
    pub supports_temperature: bool,
    pub supports_thinking: bool,
    pub supports_reasoning: bool,
    pub inline_video: bool,
    pub vision: bool,
    #[serde(default)]
    pub image_input: bool,
    pub image_tool_results: bool,
    pub supports_web_search: bool,
    /// Whether this exact resolved session model can represent ordered System
    /// messages after conversational content.
    #[serde(default)]
    pub supports_mid_conversation_system_messages: bool,
    #[serde(default)]
    pub image_generation: bool,
    /// Whether the resolved model exposes a realtime bidirectional streaming
    /// transport. This is capability and model-routing evidence for explicit
    /// live-channel admission; it does not auto-attach a provider transport.
    #[serde(default)]
    pub realtime: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_timeout_secs: Option<u64>,
}

impl SessionLlmCapabilitySurface {
    /// The capability surface a session bound to `profile`'s model resolves
    /// to: the surface a session build hydrates from the same profile.
    #[must_use]
    pub fn from_model_profile(profile: &meerkat_core::model_profile::ModelProfile) -> Self {
        Self {
            supports_temperature: profile.supports_temperature,
            supports_thinking: profile.supports_thinking,
            supports_reasoning: profile.supports_reasoning,
            inline_video: profile.inline_video,
            vision: profile.vision,
            image_input: profile.image_input,
            image_tool_results: profile.image_tool_results,
            supports_web_search: profile.supports_web_search,
            supports_mid_conversation_system_messages: profile
                .supports_mid_conversation_system_messages,
            image_generation: profile.image_generation,
            realtime: profile.realtime,
            call_timeout_secs: profile.call_timeout_secs,
        }
    }

    #[must_use]
    pub fn to_wire_resolved(&self) -> meerkat_contracts::WireResolvedModelCapabilities {
        meerkat_contracts::WireResolvedModelCapabilities {
            vision: self.vision,
            image_input: self.image_input,
            image_tool_results: self.image_tool_results,
            inline_video: self.inline_video,
            realtime: self.realtime,
            web_search: self.supports_web_search,
            mid_conversation_system_messages: self.supports_mid_conversation_system_messages,
            image_generation: self.image_generation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLlmCapabilityDelta {
    pub previous: Option<SessionLlmCapabilitySurface>,
    pub current: Option<SessionLlmCapabilitySurface>,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionToolVisibilityDelta {
    pub previous_capability_base_filter: meerkat_core::ToolFilter,
    pub current_capability_base_filter: meerkat_core::ToolFilter,
    pub committed_visible_set_changed: bool,
    pub revision_bumped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionLlmReconfigureReport {
    pub previous_identity: meerkat_core::SessionLlmIdentity,
    pub new_identity: meerkat_core::SessionLlmIdentity,
    pub capability_delta: SessionLlmCapabilityDelta,
    pub tool_visibility_delta: SessionToolVisibilityDelta,
    pub rollback_occurred: bool,
}

#[derive(Debug, Clone)]
pub struct HydratedSessionLlmState {
    pub current_identity: meerkat_core::SessionLlmIdentity,
    pub current_visibility_state: meerkat_core::SessionToolVisibilityState,
    pub current_capability_surface: Option<SessionLlmCapabilitySurface>,
    pub capability_surface_status: SessionLlmCapabilitySurfaceStatus,
    pub base_tool_names: std::collections::BTreeSet<meerkat_core::ToolName>,
}

#[derive(Debug, Clone)]
pub struct ResolvedSessionLlmReconfigure {
    pub target_identity: meerkat_core::SessionLlmIdentity,
    pub target_capability_surface: SessionLlmCapabilitySurface,
}

/// What a host found when it looked at the resolved target of a model
/// switch, where the switch is decided
/// ([`SessionLlmReconfigureHost::inspect_target_session_llm_identity`]).
///
/// It is what the host reports to the runtime, which hands it to the routing
/// machine as evidence; the machine decides the switch. It is not stored and
/// has no wire form. A target that definitely refuses the level is not a
/// value here: the host reports it as the typed
/// [`RuntimeDriverError::ReasoningEffortRefused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetSessionLlmInspection {
    /// The target carries no reasoning effort level, and a client for it
    /// can be built.
    NoHeldEffort,
    /// The route of the client built for the target accepts the level the
    /// target carries.
    HeldEffortAccepted,
    /// The host's older hooks (its judge and its preflight) accepted a
    /// target that carries a level. That is the host's own acceptance, not
    /// the answer of the target's route.
    LegacyUnverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelRoutingApprovalDisposition {
    NotRequired,
    Approved,
    DeniedByUser,
    RequiredButUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelRoutingRealtimePolicy {
    pub target_realtime_capable: bool,
    pub allow_realtime_detach: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchTurnRequest {
    pub request_id: SwitchTurnRequestId,
    pub intent: SwitchTurnIntent,
    pub target_realtime: ModelRoutingRealtimePolicy,
    pub approval: ModelRoutingApprovalDisposition,
    pub approval_reason: Option<SwitchTurnApprovalReason>,
}

/// One committed cross-run routing request, as read back from the durable
/// append-only handoff log.
///
/// Carries the exact request identity, the exact originating run, and the full
/// typed intent, because every generated lifecycle arm is keyed on all three.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedModelRoutingHandoff {
    pub request_id: SwitchTurnRequestId,
    pub originating_run_id: meerkat_core::lifecycle::RunId,
    pub intent: SwitchTurnIntent,
}

/// Why a committed handoff could not be realized on this pass.
///
/// Every variant leaves the request pending in the durable log: a hold is not
/// a decision, and the next pass retries. Denial is a separate, terminal
/// outcome and is never reached through this type.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ModelRoutingHandoffHoldReason {
    /// The originating run has no committed boundary receipt yet, so the
    /// request is not actionable. Realizing here would let a run that never
    /// committed redirect the session.
    #[error("originating run {run_id} has no committed boundary receipt")]
    OriginatingBoundaryUncommitted {
        run_id: meerkat_core::lifecycle::RunId,
    },
    /// The target could not be resolved to a usable identity right now, most
    /// commonly because the model is unavailable to this session's
    /// credentials. The input stays unattempted rather than being served by
    /// the identity the request asked to leave.
    #[error("target model '{target_model}' is not resolvable for this session: {detail}")]
    TargetUnresolvable {
        target_model: meerkat_core::lifecycle::run_primitive::ModelId,
        detail: String,
    },
}

/// The outcome of one attempt to realize a committed handoff.
///
/// Deliberately NOT `#[non_exhaustive]`: realized, already-exact, held, and
/// denied is the complete space, and every caller must decide explicitly
/// whether the pending input may now be admitted. A wildcard arm would let a
/// future outcome inherit whichever branch happened to be the fallback, which
/// for this decision means admitting work under the wrong identity.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelRoutingHandoffRealization {
    /// The switch was applied and the durable `Realized` record was written
    /// before this returned.
    Realized {
        applied_identity: Box<meerkat_core::SessionLlmIdentity>,
    },
    /// Machine authority already holds this exact request as realized; the
    /// durable log already agrees. Nothing was rotated a second time.
    AlreadyExact,
    /// The request remains pending and the next input must not be admitted
    /// under the old identity assumption.
    Held {
        reason: ModelRoutingHandoffHoldReason,
    },
    /// The request was refused at its decision point and terminalized.
    Denied {
        reason: meerkat_core::image_generation::SwitchTurnDenialReason,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageOperationRoutingRequest {
    pub operation_id: ImageOperationId,
    pub target_model: ModelId,
    pub target_realtime: ModelRoutingRealtimePolicy,
    pub approval: ModelRoutingApprovalDisposition,
    pub approval_reason: Option<ImageOperationApprovalReason>,
    pub requires_scoped_override: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageOperationRoutingResult {
    Accepted {
        operation_id: ImageOperationId,
        phase: ImageOperationPhase,
    },
    Denied {
        operation_id: ImageOperationId,
        reason: ImageOperationDenialReason,
    },
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait SessionLlmReconfigureHost: Send + Sync {
    /// Acquire the stable session-service boundary that must enclose the
    /// complete hydrate -> generated-machine commit -> live mutation ->
    /// persistence transaction. Runtime-loop callers already hold the same
    /// boundary; direct control-plane callers acquire it through this hook.
    async fn acquire_turn_finalization_boundary(
        &self,
        _session_id: &SessionId,
    ) -> Result<
        Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>,
        RuntimeDriverError,
    > {
        Ok(Box::new(()))
    }

    async fn hydrate_session_llm_state(
        &self,
        session_id: &SessionId,
    ) -> Result<HydratedSessionLlmState, RuntimeDriverError>;

    async fn resolve_target_session_llm_identity(
        &self,
        request: &SessionLlmReconfigureRequest,
        current_identity: &meerkat_core::SessionLlmIdentity,
    ) -> Result<ResolvedSessionLlmReconfigure, RuntimeDriverError>;

    /// The one target a reconfiguration of `session_id` plans, admits and
    /// applies: [`Self::resolve_target_session_llm_identity`], where a host
    /// completes a target that names no binding with the binding the
    /// session's client resolution selects for it whenever that binding can
    /// narrow the target's capability surface, and resolves the surface
    /// through it. Capability planning and the capability admission then see
    /// the backend the applied identity names. The default resolves the
    /// target without the session.
    async fn resolve_target_session_llm_identity_for_session(
        &self,
        _session_id: &SessionId,
        request: &SessionLlmReconfigureRequest,
        current_identity: &meerkat_core::SessionLlmIdentity,
    ) -> Result<ResolvedSessionLlmReconfigure, RuntimeDriverError> {
        self.resolve_target_session_llm_identity(request, current_identity)
            .await
    }

    /// Prove that the resolved target can construct a usable turn client now.
    ///
    /// The provided [`Self::inspect_target_session_llm_identity`] calls this
    /// where a committed cross-run handoff is decided, before the persistent
    /// reconfigure transaction. A temporary credential or provider outage is
    /// a retriable hold at that boundary, not permission to consume the
    /// pending input on the old identity. A host that implements the
    /// inspection builds its client there, and this is not called for a
    /// handoff.
    async fn preflight_target_session_llm_identity(
        &self,
        _session_id: &SessionId,
        _target_identity: &meerkat_core::SessionLlmIdentity,
    ) -> Result<(), RuntimeDriverError> {
        Ok(())
    }

    /// Judge the target a caller asked `session_id` to be reconfigured to
    /// (`SessionServiceRuntimeExt::reconfigure_session_llm_identity` and its
    /// under-boundary form), after the target is resolved and before
    /// anything is staged.
    ///
    /// For a caller's request it is a pre-stage judgement and nothing more.
    /// An `Err` refuses the request with nothing staged, applied or
    /// persisted: the session keeps its identity, its client and its stored
    /// params. An `Ok` promises nothing about the apply that follows.
    ///
    /// It decides nothing about the lifecycle of a committed model-routing
    /// handoff or a switch-turn request, which the routing machine owns. The
    /// provided [`Self::inspect_target_session_llm_identity`] asks it, where
    /// such a switch is decided, about a target that carries a reasoning
    /// effort level, and reports its answer to the runtime as evidence: its
    /// typed refusal of the level denies the switch; its typed refusal that
    /// says the levels cannot be read now is handed on only once the
    /// preflight has passed, and a committed handoff is then carried out as
    /// it was before the level was judged; any other error of it holds a
    /// handoff. Each of these errors fails a direct switch request. A target
    /// that carries no level is not judged there.
    ///
    /// A host that builds real clients judges the target's
    /// `reasoning_effort` level against the route of the client it builds
    /// for the target, and refuses a level the route does not accept with
    /// [`RuntimeDriverError::ReasoningEffortRefused`]. The default accepts
    /// every target.
    async fn judge_requested_target_session_llm_identity(
        &self,
        _session_id: &SessionId,
        _target_identity: &meerkat_core::SessionLlmIdentity,
    ) -> Result<(), RuntimeDriverError> {
        Ok(())
    }

    /// Look once at the resolved target of a model switch, where the switch
    /// is decided: at the next input for a committed handoff, and before
    /// admission for a switch-turn request of a session that holds a
    /// reasoning effort level. The runtime hands the answer to the routing
    /// machine as evidence, and the machine decides.
    ///
    /// `Ok` says a client for the target can be built now, and how the level
    /// the target carries was accepted ([`TargetSessionLlmInspection`]). A
    /// level the target definitely refuses is the typed
    /// [`RuntimeDriverError::ReasoningEffortRefused`] whose reason is not
    /// transient: the switch ends Denied and the session keeps its model and
    /// its level.
    ///
    /// The typed refusal whose reason IS transient (the levels cannot be read
    /// now) says two things: a client for the target can be built, and what
    /// its route accepts is unreadable at this moment. A host returns it
    /// only after it built the target's client. A committed handoff is then
    /// carried out as it was before the level was judged: the session goes
    /// on serving, and each request is refused, as retryable, until the
    /// levels can be read. Holding it would stop the session's runtime for a
    /// condition that passes by itself. A direct request fails with nothing
    /// staged, and can be made again.
    ///
    /// Every other error decides nothing: a handoff is held, as a target
    /// that cannot be built is, and a direct request fails with nothing
    /// staged.
    ///
    /// A host that builds real clients implements this with one client
    /// build: it judges the level against the route of that client and
    /// answers [`TargetSessionLlmInspection::HeldEffortAccepted`]. The
    /// provided form keeps a host that implements only the older hooks as it
    /// was for a target without a level (the preflight, once), and for a
    /// target with a level asks [`Self::judge_requested_target_session_llm_identity`]
    /// first, then the preflight, and answers
    /// [`TargetSessionLlmInspection::LegacyUnverified`]; the runtime says so
    /// in a warning once per session registration. A judge's refusal that
    /// says the levels cannot be read now and may be read later (the
    /// refusal's own `is_retryable`) is handed back after the preflight has
    /// passed, never before: a target that cannot be built fails with the
    /// preflight's error. Such a host may build two clients for one look
    /// (one in its judge, one in its preflight).
    async fn inspect_target_session_llm_identity(
        &self,
        session_id: &SessionId,
        target_identity: &meerkat_core::SessionLlmIdentity,
    ) -> Result<TargetSessionLlmInspection, RuntimeDriverError> {
        let carries_level = target_identity
            .provider_params
            .as_ref()
            .is_some_and(|params| params.reasoning_effort.is_some());
        // The judge's refusal that says the levels cannot be read now, and
        // may be read later, waits for the preflight: handed back, it lets a
        // committed handoff be carried out, and that must be a handoff onto
        // a target whose client can be built. A refusal that cannot pass by
        // itself is handed back at once, as any definite refusal is.
        let levels_unreadable = if carries_level {
            match self
                .judge_requested_target_session_llm_identity(session_id, target_identity)
                .await
            {
                Ok(()) => None,
                Err(RuntimeDriverError::ReasoningEffortRefused(refusal))
                    if refusal.is_retryable() =>
                {
                    Some(refusal)
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        self.preflight_target_session_llm_identity(session_id, target_identity)
            .await?;
        if let Some(refusal) = levels_unreadable {
            return Err(RuntimeDriverError::ReasoningEffortRefused(refusal));
        }
        Ok(if carries_level {
            TargetSessionLlmInspection::LegacyUnverified
        } else {
            TargetSessionLlmInspection::NoHeldEffort
        })
    }

    /// Whether every request a switch onto `target_model` would serve can
    /// carry `session_id`'s transcript as it stands: the operator-instruction
    /// entry rows the session wrote itself, where they stand, and its ordered
    /// instruction activations. The routing machine denies a switch onto a
    /// target that cannot: the refusal is permanent, so a request held for it
    /// would never end. A host decides it before any client for the target
    /// is built.
    ///
    /// The default carries every target, which is right only for a host
    /// that never refuses a target permanently. A host that can (one whose
    /// own swap guard refuses a target for the session's transcript) must
    /// answer `false` for that target, or its committed routing requests
    /// fail at the apply instead of ending Denied.
    async fn switch_target_carries_session_transcript(
        &self,
        _session_id: &SessionId,
        _target_model: &str,
    ) -> Result<bool, RuntimeDriverError> {
        Ok(true)
    }

    /// Caller must hold the turn-finalization boundary.
    async fn apply_live_session_llm_identity(
        &self,
        session_id: &SessionId,
        identity: &meerkat_core::SessionLlmIdentity,
        capability_surface: Option<&SessionLlmCapabilitySurface>,
    ) -> Result<(), RuntimeDriverError>;

    /// [`Self::apply_live_session_llm_identity`], returning the identity the
    /// host actually applied. A host may complete the requested identity from
    /// the same resolution that built its client (a target naming no binding
    /// is applied with the binding that resolved); the default applies the
    /// request unchanged and returns it.
    ///
    /// Caller must hold the turn-finalization boundary.
    async fn apply_live_session_llm_identity_effective(
        &self,
        session_id: &SessionId,
        identity: &meerkat_core::SessionLlmIdentity,
        capability_surface: Option<&SessionLlmCapabilitySurface>,
    ) -> Result<meerkat_core::SessionLlmIdentity, RuntimeDriverError> {
        self.apply_live_session_llm_identity(session_id, identity, capability_surface)
            .await?;
        Ok(identity.clone())
    }

    /// Caller must hold the turn-finalization boundary.
    async fn apply_live_session_tool_visibility_state(
        &self,
        session_id: &SessionId,
        visibility_state: Option<meerkat_core::SessionToolVisibilityState>,
    ) -> Result<(), RuntimeDriverError>;

    /// Caller must hold the turn-finalization boundary.
    async fn persist_live_session(&self, session_id: &SessionId) -> Result<(), RuntimeDriverError>;

    /// Read the committed append-only model-routing handoff log.
    ///
    /// Runtime-backed hosts must implement this: without it a committed
    /// request is invisible to the realization seam, which is silently
    /// equivalent to dropping it. The default is a typed refusal rather than
    /// an empty history, so an unimplemented host holds instead of pretending
    /// nothing was ever requested.
    ///
    /// Caller must hold the turn-finalization boundary.
    async fn load_live_session_model_routing_control_history(
        &self,
        _session_id: &SessionId,
    ) -> Result<
        meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
        RuntimeDriverError,
    > {
        Err(RuntimeDriverError::Internal(
            "session llm reconfigure host does not expose the model-routing handoff log"
                .to_string(),
        ))
    }

    /// Append one record to the committed handoff log AND durably commit it as
    /// one operation.
    ///
    /// Separate from the append/persist pair because those interleave: a
    /// failure between them leaves the live session reporting a resolution the
    /// durable log never received, and that request silently stops being owed.
    /// Implementations must leave nothing settled in live state that is not on
    /// disk.
    ///
    /// Caller must hold the turn-finalization boundary.
    async fn commit_session_model_routing_control_record_durable_first(
        &self,
        _session_id: &SessionId,
        _record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
    ) -> Result<(), RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "session llm reconfigure host cannot durably commit model-routing handoff resolutions"
                .to_string(),
        ))
    }

    /// Caller must hold the turn-finalization boundary.
    async fn discard_live_session(&self, session_id: &SessionId) -> Result<(), RuntimeDriverError>;
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum MeerkatMachineCommandError {
    #[error(transparent)]
    Driver(#[from] RuntimeDriverError),
    #[error(transparent)]
    Control(#[from] RuntimeControlPlaneError),
}

/// Unified internal Meerkat machine command surface.
///
/// This replaces the old per-domain dispatch split (session, drain,
/// drain-local, control, ingress) while keeping the public helper
/// methods and external runtime/machine surface unchanged.
#[derive(CommandManifest)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum MeerkatMachineCommand {
    RegisterSession {
        session_id: SessionId,
    },
    // Retained for generated manifest/parity coverage; production call sites
    // prefer typed unregister helpers.
    #[cfg_attr(not(test), allow(dead_code))]
    UnregisterSession {
        session_id: SessionId,
    },
    EnsureSessionWithExecutor {
        session_id: SessionId,
        executor: Box<dyn CoreExecutor>,
    },
    SetSilentIntents {
        session_id: SessionId,
        intents: Vec<String>,
    },
    CancelAfterBoundary {
        session_id: SessionId,
    },
    StopRuntimeExecutor {
        session_id: SessionId,
        reason: String,
    },
    /// Explicit stop of one exact registration epoch that awaits the owned
    /// cleanup coordinator to terminal completion (no caller grace).
    StopRuntimeExecutorUntilTerminal {
        session_id: SessionId,
        epoch_id: meerkat_core::RuntimeEpochId,
        reason: String,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    ContainsSession {
        session_id: SessionId,
    },
    SessionHasExecutor {
        session_id: SessionId,
    },
    SessionHasComms {
        session_id: SessionId,
    },
    OpsLifecycleRegistry {
        session_id: SessionId,
    },
    // Retained for generated composition contracts; production binding requests
    // normally enter through typed composition helpers.
    #[cfg_attr(not(test), allow(dead_code))]
    PrepareBindings {
        session_id: SessionId,
    },
    // Local bootstrap is a shell mechanic, kept in the command catalog so the
    // generated classifier can spell that boundary explicitly.
    #[cfg_attr(not(test), allow(dead_code))]
    PrepareLocalSessionBindings {
        session_id: SessionId,
    },
    InputState {
        session_id: SessionId,
        input_id: InputId,
    },
    // Read-only reconciliation lookup: resolve the machine-owned
    // idempotency-key binding to its input and return that input's stored
    // state. Same authority read as `InputState`; the key resolution is a
    // mechanical mirror of the generated admission map (never a dedup
    // decision — `ResolveAdmissionIdempotency` on the accept path stays the
    // only mutator).
    InputStateByIdempotencyKey {
        session_id: SessionId,
        idempotency_key: String,
    },
    // Durable-only variant of the read above: it never consults the live
    // admission map, so `Some` is evidence that the admission is committed in
    // the store-owned input index and survives process restart. A store-less
    // (ephemeral) machine answers `None` because it retains nothing. This is
    // the read a bounded submit classifies its timeout with: a live-first
    // answer would let an in-memory-only admission be reported as durable.
    DurableInputStateByIdempotencyKey {
        session_id: SessionId,
        idempotency_key: String,
    },
    // Restart-first-class terminal-status read: same machine-owned authority
    // read as `InputState`, but when the session is not registered a
    // persistent machine answers from the durably committed input-state
    // witnesses in the RuntimeStore instead of failing NotReady.
    InteractionTerminalStatus {
        session_id: SessionId,
        selector: crate::terminal_status::InteractionSelector,
    },
    // Run-id-keyed terminal-status read over the same witnesses: the durable
    // run-terminal truth is the set of inputs whose `last_run_id` references
    // the run, evaluated by the canonical pure evaluator.
    RunTerminalStatus {
        session_id: SessionId,
        run_id: RunId,
    },
    ListActiveInputs {
        session_id: SessionId,
    },
    // The whole session's inputs as rows without content: the same witness
    // read as the terminal-status reads (live snapshot when registered,
    // durable rows otherwise), listed and counted. A runtime read riding the
    // `ListActiveInputs` catalog input; it adds no machine input.
    ListSessionInputs {
        session_id: SessionId,
        ended_tail: usize,
    },
    ReconfigureSessionLlmIdentity {
        session_id: SessionId,
        previous_identity: Box<meerkat_core::SessionLlmIdentity>,
        previous_visibility_state: Box<meerkat_core::SessionToolVisibilityState>,
        previous_capability_surface: Option<SessionLlmCapabilitySurface>,
        previous_capability_surface_status: SessionLlmCapabilitySurfaceStatus,
        view_image_tool_available: bool,
        previous_view_image_visible: bool,
        next_view_image_visible: bool,
        previous_active_visibility_revision: u64,
        previous_staged_visibility_revision: u64,
        target_identity: Box<meerkat_core::SessionLlmIdentity>,
        target_capability_surface: Box<SessionLlmCapabilitySurface>,
        next_visibility_state: Box<meerkat_core::SessionToolVisibilityState>,
        next_capability_base_filter: meerkat_core::ToolFilter,
        next_active_visibility_revision: u64,
        tool_visibility_delta: Box<SessionToolVisibilityDelta>,
    },
    StagePersistentFilter {
        session_id: SessionId,
        filter: meerkat_core::ToolFilter,
        witnesses:
            std::collections::BTreeMap<meerkat_core::ToolName, meerkat_core::ToolVisibilityWitness>,
    },
    RequestDeferredTools {
        session_id: SessionId,
        authorities: Vec<meerkat_core::DeferredToolLoadAuthority>,
    },
    /// Publish the committed visible tool set through the machine dispatch.
    ///
    /// TLA+ source: VisibleSurfacesMatchAppliedStateInvariant —
    /// the visible-set publication must route through the canonical command
    /// path and be gated on session existence and non-Destroyed state.
    PublishCommittedVisibleSet {
        session_id: SessionId,
        visibility_state: Box<meerkat_core::SessionToolVisibilityState>,
    },
    SetPeerIngressContext {
        session_id: SessionId,
        keep_alive: bool,
        comms_runtime: Option<Arc<dyn CommsRuntime>>,
        /// When present, the peer-ingress mutation is authorized only for
        /// this exact committed executor attachment. A delayed publisher for
        /// attachment A can therefore never configure replacement B.
        expected_attachment: Option<crate::RuntimeExecutorAttachmentWitness>,
        /// Mob-owned path sets this to the spawning mob's id so the DSL
        /// transitions to `PeerIngressOwnerKind::MobOwned` rather than
        /// `SessionOwned`. Session-owned and detach paths leave it `None`.
        mob_id: Option<crate::meerkat_machine::dsl::MobId>,
    },
    NotifyDrainExited {
        session_id: SessionId,
        reason: DrainExitReason,
    },
    AbortAll,
    Abort {
        session_id: SessionId,
    },
    Wait {
        session_id: SessionId,
    },
    Ingest {
        runtime_id: LogicalRuntimeId,
        input: Input,
    },
    PublishEvent {
        event: RuntimeEventEnvelope,
    },
    Retire {
        runtime_id: LogicalRuntimeId,
    },
    Recycle {
        runtime_id: LogicalRuntimeId,
    },
    Reset {
        runtime_id: LogicalRuntimeId,
    },
    Recover {
        runtime_id: LogicalRuntimeId,
    },
    Destroy {
        runtime_id: LogicalRuntimeId,
    },
    RuntimeState {
        runtime_id: LogicalRuntimeId,
    },
    ResolvedSessionLlmCapabilities {
        session_id: SessionId,
    },
    ConfigureModelRoutingBaseline {
        session_id: SessionId,
        baseline_model: ModelId,
        realtime_capable: bool,
    },
    SessionModelRoutingStatus {
        session_id: SessionId,
    },
    RequestSwitchTurn {
        session_id: SessionId,
        request: Box<SwitchTurnRequest>,
    },
    AdmitModelRoutingAssistantTurn {
        session_id: SessionId,
    },
    /// Realize one committed cross-run routing handoff while the caller
    /// already holds this session's turn-finalization boundary.
    ///
    /// This is one command rather than five because the sequence — verify the
    /// originating boundary receipt, import, claim, resolve, switch, record,
    /// terminalize — has no safe intermediate resting point. A caller able to
    /// stop halfway could leave the machine claiming a request the durable log
    /// never learned about.
    RealizeCommittedModelRoutingHandoff {
        session_id: SessionId,
        handoff: Box<CommittedModelRoutingHandoff>,
    },
    BeginImageOperation {
        session_id: SessionId,
        request: Box<ImageOperationRoutingRequest>,
    },
    DenyImageOperationPlan {
        session_id: SessionId,
        operation_id: ImageOperationId,
        reason: ImageOperationDenialReason,
    },
    ActivateImageOperationOverride {
        session_id: SessionId,
        operation_id: ImageOperationId,
    },
    ClassifyImageOperationTerminal {
        session_id: SessionId,
        operation_id: ImageOperationId,
        observation: ImageProviderTerminalObservation,
        provider_text: ProviderTextDisposition,
    },
    CompleteImageOperation {
        session_id: SessionId,
        operation_id: ImageOperationId,
        terminal: ImageOperationTerminalClass,
    },
    RestoreImageOperationOverride {
        session_id: SessionId,
        operation_id: ImageOperationId,
    },
    LoadBoundaryReceipt {
        runtime_id: LogicalRuntimeId,
        run_id: LifecycleRunId,
        sequence: u64,
    },
    AcceptWithCompletion {
        session_id: SessionId,
        input: Input,
        register_completion: bool,
        replay_policy: crate::accept::InputReplayPolicy,
        admission_requirement: crate::accept::AdmissionRequirement,
        member_residency: MemberResidencyExpectation,
        expected_attachment: Option<RuntimeExecutorAttachmentWitness>,
        /// The delivery marks the claim of a peer message held, kept on the
        /// accepted input's row. Empty for every other input.
        peer_message_marks: meerkat_core::comms::PeerMessageMarks,
        /// Set by the host's urgent operator notice entries only.
        operator_notice: Option<crate::input::OperatorNoticeMark>,
    },
    AcceptWithoutWake {
        session_id: SessionId,
        input: Input,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum MemberResidencyExpectation {
    Unfenced,
    PeerOnly,
    Placed(meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation),
}

#[derive(Debug, Clone)]
pub(crate) struct MeerkatMachineRunFailure {
    pub source: Option<dsl::RunFailureSourceKind>,
    pub machine_terminal_failure_observed: bool,
    pub machine_terminal_error: Option<meerkat_core::TurnErrorMetadata>,
    pub error: String,
}

impl MeerkatMachineRunFailure {
    pub(crate) fn from_machine_terminal_failure(error: meerkat_core::TurnErrorMetadata) -> Self {
        let detail = error
            .detail
            .clone()
            .unwrap_or_else(|| "machine terminal failure".to_string());
        Self {
            source: None,
            machine_terminal_failure_observed: true,
            machine_terminal_error: Some(error),
            error: detail,
        }
    }
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum MeerkatMachineCommandResult {
    AcceptOutcome(AcceptOutcome),
    AcceptWithCompletion {
        outcome: AcceptOutcome,
        handle: Option<crate::completion::CompletionHandle>,
        #[cfg_attr(not(test), allow(dead_code))]
        admission_signal: crate::driver::ephemeral::PostAdmissionSignal,
    },
    /// The accept command's input stands admitted and a later step of the
    /// command failed. Only the unflattened ingress dispatch answers it: the
    /// command door every other caller uses turns it into the error.
    AcceptAdmittedThenFailed(crate::meerkat_machine::AdmittedThenFailed),
    Unit,
    Bool(bool),
    Spawned(bool),
    OpsLifecycleRegistry(Option<Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>>),
    Bindings(meerkat_core::SessionRuntimeBindings),
    InputState(Option<StoredInputState>),
    InteractionTerminalStatus(
        Option<crate::terminal_status::Sourced<crate::terminal_status::InteractionTerminalReport>>,
    ),
    RunTerminalStatus(crate::terminal_status::Sourced<crate::terminal_status::RunTerminalReport>),
    ActiveInputs(Vec<InputId>),
    SessionInputs(crate::session_inputs::SessionInputsRead),
    LlmReconfigured(SessionLlmReconfigureReport),
    VisibilityRevision(meerkat_core::ToolScopeRevision),
    VisibilityPublished(meerkat_core::SessionToolVisibilityState),
    RetireReport(RetireReport),
    RecycleReport(RecycleReport),
    ResetReport(ResetReport),
    RecoveryReport(RecoveryReport),
    DestroyReport(DestroyReport),
    RuntimeState(RuntimeState),
    ResolvedSessionLlmCapabilities(Option<SessionLlmCapabilitySurface>),
    SessionModelRoutingStatus(SessionModelRoutingStatus),
    SwitchTurnControlResult(SwitchTurnControlResult),
    ModelRoutingHandoffRealization(Box<ModelRoutingHandoffRealization>),
    ImageOperationRoutingResult(ImageOperationRoutingResult),
    ImageOperationPhase(ImageOperationPhase),
    ImageOperationTerminalClass(ImageOperationTerminalClass),
    BoundaryReceipt(Option<RunBoundaryReceipt>),
}

#[doc(hidden)]
#[must_use]
pub fn canonical_meerkat_machine_command_manifest() -> IndexSet<&'static str> {
    canonical_meerkat_machine_command_input_variant_manifest()
        .into_iter()
        .map(|variant| variant.as_str())
        .collect()
}

#[doc(hidden)]
#[must_use]
pub fn canonical_meerkat_machine_command_input_variant_manifest()
-> IndexSet<MeerkatMachineInputVariant> {
    canonical_meerkat_machine_command_classifications()
        .into_iter()
        .flat_map(|record| record.classification.catalog_input_variants())
        .collect()
}

#[doc(hidden)]
#[must_use]
pub fn canonical_meerkat_machine_runtime_internal_manifest() -> IndexSet<&'static str> {
    canonical_meerkat_machine_runtime_internal_input_variant_manifest()
        .into_iter()
        .map(|variant| variant.as_str())
        .collect()
}

/// The manifest of the machine's runtime-internal inputs: the published
/// list ([`MeerkatMachineRuntimeInternalInput`]) and the inputs classified
/// after it ([`MeerkatMachineLaterRuntimeInternalInput`]), each from its
/// typed classification records.
#[doc(hidden)]
#[must_use]
pub fn canonical_meerkat_machine_runtime_internal_input_variant_manifest()
-> IndexSet<MeerkatMachineInputVariant> {
    canonical_meerkat_machine_runtime_internal_classifications()
        .into_iter()
        .map(|record| record.input.input_variant())
        .chain(
            canonical_meerkat_machine_later_runtime_internal_classifications()
                .into_iter()
                .map(|record| record.input.input_variant()),
        )
        .collect()
}

#[doc(hidden)]
#[must_use]
pub fn canonical_meerkat_machine_runtime_internal_fieldless_input_variant_manifest()
-> IndexSet<MeerkatMachineInputVariant> {
    MeerkatMachineFieldlessRuntimeInternalInput::ALL
        .iter()
        .copied()
        .map(MeerkatMachineFieldlessRuntimeInternalInput::input_variant)
        .collect()
}

macro_rules! meerkat_machine_runtime_internal_inputs {
    ($($reason:ident => [$($variant:ident),+ $(,)?]),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum MeerkatMachineRuntimeInternalInput {
            $($($variant),+),+
        }

        impl MeerkatMachineRuntimeInternalInput {
            pub const ALL: &'static [Self] = &[
                $($(Self::$variant),+),+
            ];

            pub const CLASSIFICATIONS: &'static [MeerkatMachineRuntimeInternalClassificationRecord] = &[
                $($(
                    MeerkatMachineRuntimeInternalClassificationRecord {
                        input: Self::$variant,
                        reason: MeerkatMachineRuntimeInternalReason::$reason,
                    },
                )+)+
            ];

            #[must_use]
            pub const fn input_variant(self) -> MeerkatMachineInputVariant {
                match self {
                    $($(Self::$variant => MeerkatMachineInputVariant::$variant,)+)+
                }
            }

            #[must_use]
            pub const fn reason(self) -> MeerkatMachineRuntimeInternalReason {
                match self {
                    $(
                        $(Self::$variant)|+ => MeerkatMachineRuntimeInternalReason::$reason,
                    )+
                }
            }
        }
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeerkatMachineRuntimeInternalReason {
    InputQueueLifecycle,
    OperationLifecycle,
    RunExecutionLifecycle,
    CancellationLifecycle,
    LiveTopologyReconfiguration,
    LiveExecutionLifecycle,
    InteractionStreamLifecycle,
    EventStreamLifecycle,
    CommsIngressLifecycle,
    SupervisorTrustLifecycle,
    MobOperatorAuthorityLifecycle,
    PeerRequestLifecycle,
    VisibilityAuthorityLifecycle,
    DeferredSessionLifecycle,
    ExtractionLifecycle,
    McpServerLifecycle,
    ModelRoutingLifecycle,
    ExternalSurfaceLifecycle,
    FailureRecoveryLifecycle,
    UserInterruptDispatch,
    SessionUnregisterDrainLifecycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeerkatMachineRuntimeInternalClassificationRecord {
    pub input: MeerkatMachineRuntimeInternalInput,
    pub reason: MeerkatMachineRuntimeInternalReason,
}

meerkat_machine_runtime_internal_inputs!(
    InputQueueLifecycle => [
        AbandonInput,
        AdvanceSessionContext,
        ArchiveTerminalInput,
        BindInputAuthority,
        BindInputContextTarget,
        RequireScopedContext,
        BindScopedContext,
        RetireScopedContext,
        BudgetExhausted,
        ChangeLane,
        CoalesceInput,
        ConsumeInput,
        ConsumeOnAccept,
        MarkApplied,
        MarkAppliedPendingConsumption,
        DeferInputBehindBacklog,
        PrioritizeInput,
        QueueAccepted,
        RecoverAdmittedInput,
        RecoverInputLifecycle,
        ResolveAdmissionIdempotency,
        ResolveAdmissionPlan,
        ResolveAdmissionValidation,
        ResolveInputPublicLifecycle,
        ResolveInputPublicTerminalOutcome,
        ResolveTranscriptEditAdmission,
        RegisterAcceptedIdempotency,
        ResolveStagedRollback,
        ResolveUnstageableQueuedInput,
        RetryRequested,
        RollbackStaged,
        StageForRun,
        StartConversationRun,
        StartImmediateAppend,
        SteerAccepted,
        SupersedeInput,
        AuthorizeStoredInputStateSeed,
        ClassifyInputTerminality,
        ClassifyRecoveredInputDurability,
        ClassifyRuntimeLoopQueueAdmission,
        NormalizeRecoveredInputLifecycle,
    ],
    OperationLifecycle => [
        AbortOp,
        CancelOp,
        CancelWaitAll,
        ClassifyOperationCompletionFeed,
        ClassifyOperationCompletionWake,
        ClassifyOperationDurability,
        ClassifyOperationPublicResult,
        ClassifyOperationTerminality,
        ClassifyOperationTransitionIdempotence,
        ClassifyRecoveredOperationRecord,
        CollectCompletedOp,
        CompleteOp,
        EvictCompletedOp,
        FailOp,
        IncrementAttemptCount,
        OpsBarrierSatisfied,
        PeerReadyOp,
        ProgressReportedOp,
        RecoverCompletionFeedEntry,
        RegisterOp,
        RegisterPendingOps,
        RecoverCompletionConsumerCursors,
        RecoverOpRecord,
        RecoverOpsCompletionCursor,
        ResolveOpLifecycleTransitionRejection,
        ResolveRuntimeOpsLifecycleDurability,
        ResolveWaitAllAdmission,
        RequestWaitAll,
        RetireCompletedOp,
        RetireRequestedOp,
        RollbackUnreturnedOp,
        SatisfyWaitAll,
        StartOp,
        TerminateOp,
    ],
    RunExecutionLifecycle => [
        AcknowledgeTerminal,
        CallbackPending,
        AdvanceAgentCompletionCursor,
        AdvanceRuntimeInjectedCompletionCursor,
        AdvanceRuntimeObservedCompletionCursor,
        BoundaryComplete,
        BoundaryContinue,
        ClassifyAssistantOutput,
        ClassifyCallTimeout,
        ClassifyTurnTerminalCauseClass,
        ClassifyTurnTerminality,
        ClearSessionLlmState,
        Commit,
        CommitTerminalBoundarySequence,
        Fail,
        HydrateSessionLlmState,
        LlmReturnedTerminal,
        LlmReturnedToolCalls,
        JoinLiveBoundaryDurableAppend,
        LiveBoundaryUnavailable,
        Prepare,
        PrimitiveApplied,
        RecordBoundarySeq,
        ResolveLiveBoundaryContextReceipt,
        ResolveLiveBoundaryOwnerContextReceipt,
        ResolveLiveBoundaryDurableAppendJoin,
        ResolveRuntimeCompletionCleanup,
        ResolveRuntimeCompletionResult,
        ResolveCheckpointCompletionResult,
        ResolveAbandonedCompletionResult,
        ResolveRuntimeCompletionWaitFailure,
        ResolveTurnSurfaceResult,
        RollbackRun,
        RunCompleted,
        RunFailed,
        RuntimeExecutorExited,
        CloseStandaloneTurn,
        ServiceTurnCommitted,
        TimeBudgetExceeded,
        ToolCallsResolved,
        TurnLimitReached,
    ],
    CancellationLifecycle => [
        AbortCancelAfterBoundaryDispatch,
        CancelAfterBoundaryForRun,
        // #1500: a mob Stop's run-start hold and its Resume release, applied
        // directly by `MeerkatMachine::hold_run_starts`/`release_run_starts`.
        HoldRunStarts,
        ReleaseRunStarts,
        CancelNow,
        CancelRun,
        CancellationObserved,
        ForceCancelNoRun,
        RequestCancelAfterBoundary,
        RunCancelled,
    ],
    LiveTopologyReconfiguration => [
        AbandonLiveOpenAdmission,
        CompleteUntilChangedSwitchTurnReconfigure,
        RecordLiveChannelRequestRejected,
        RecordLiveChannelStatus,
        RecordLiveCloseClosed,
        DeferLiveCloseSettlement,
        ResolveLiveCloseSettlement,
        RecordLiveCommandAccepted,
        RecordLiveCommandRejected,
        RecordLiveRefreshQueued,
        ResolveLiveOpenAdmission,
    ],
    LiveExecutionLifecycle => [
        BindLiveExecutionChannel,
        StageExperimentalLiveExecution,
        AdvanceLiveExperimentalStagedSeed,
        ResolveLiveExecutionModeAdmission,
        RegisterLivePlaybackOwner,
        AuthorizeLiveActiveChannelControl,
        ConsumeLiveActiveChannelControl,
        RevokeLivePlaybackOwner,
        RevokeLiveChannelCloseCustody,
        ObserveLiveProviderTurnStarted,
        ObserveLiveAssistantTurnStarted,
        AdvanceLiveAssistantPlaybackSegment,
        AdmitLiveInteraction,
        AdmitLiveDelegation,
        AdmitLiveInteractionDelegation,
        ReconcileLiveDelegationTranscript,
        AuthorizeLiveDelegationWorkerStart,
        ResolveLiveDelegationWorkerStart,
        AuthorizeLiveDelegationTranscriptTerminalCancellation,
        SupersedeLiveInteraction,
        RequeueLiveDelegation,
        CancelQueuedLiveDelegation,
        AuthorizeLiveDelegationNarration,
        AuthorizeLiveDelegationSteer,
        ReconcileLiveDelegationSteer,
        ResolveLiveDelegationSteerDelivery,
        RequestLiveMediaHealth,
        ObserveLiveChannelMediaHealth,
        ResolveLiveDelegationCancellation,
        RecordLiveDelegationWorkerTerminal,
        ReconcileRevokedLiveDelegationWorkerAfterRestart,
        AuthorizeLiveDelegationWorkerRetirement,
        ResolveLiveDelegationWorkerRetirement,
        AbandonLiveInteraction,
        CompleteLiveInteraction,
        AuthorizeLiveConsequentialEffect,
        AuthorizeLiveDelegationResultRelease,
        AuthorizeLiveDelegationResultDelivery,
        ResolveLiveDelegationResultDelivery,
        BindLiveDelegationResultRecoveryChannel,
        AdmitLiveBridgeOperation,
        ConfirmLiveBridgeFinalInput,
        AuthorizeLiveBridgeExecutionStart,
        AuthorizeLiveBridgeEffect,
        ConsumeLiveBridgeEffectAuthority,
        RecordLiveBridgeEffectOutcome,
        RecordLiveBridgeOutcomeReceipt,
        RetireSettledLiveBridgeOperation,
        CancelLiveBridgeOperation,
        RecordLiveBridgeExecutionTerminal,
        ReconcileRevokedLiveBridgeExecutionTerminal,
        FenceRestoredLiveBridgeOperationForRestart,
        AuthorizeLiveBridgeSubmission,
        ClaimLiveBridgeSubmissionAttempt,
        RecordLiveBridgeSubmissionLocalWrite,
        ResolveLiveBridgeSubmission,
        RecoverLiveBridgeSubmission,
        AuthorizeLiveContextAppend,
        AuthorizeLiveContextCausalTailBatch,
        EnqueueLiveContextRow,
        AdvanceLiveContextCanonicalCoverage,
        ResolveLiveContextAppend,
        BindLiveContextRecoveryChannel,
        CancelLiveRecoveryObligation,
        BeginLiveContextPreparation,
        RecordLiveContextObservation,
        RecordLiveContextBootstrapAckCut,
        ObserveLiveContextDeliveryReadiness,
        GenerateLiveContextPreparation,
        AuthorizeLiveContextBootstrapAppend,
        ResolveLiveContextBootstrapAppend,
        FailLiveContextPreparation,
        RecordLiveWebrtcAnswerAcceptedAndBindExecution,
    ],
    InteractionStreamLifecycle => [
        InteractionStreamAbandoned,
        InteractionStreamAttached,
        InteractionStreamClosedEarly,
        InteractionStreamCompleted,
        InteractionStreamExpired,
        InteractionStreamReserved,
    ],
    EventStreamLifecycle => [
        RecordMobEventStreamOpened,
        RecordMobEventStreamTerminated,
        RecordSessionEventStreamOpened,
        RecordSessionEventStreamTerminated,
        ResolveMobEventStreamClose,
        ResolveSessionEventStreamClose,
    ],
    CommsIngressLifecycle => [
        AddDirectPeerEndpoint,
        ApplyMobPeerOverlay,
        AttachMobIngress,
        AttachSessionIngress,
        AuthorizeSupervisorMobPeerOverlay,
        BindSupervisor,
        ClearLocalEndpoint,
        DetachIngress,
        PeerResponseRejected,
        PublishLocalEndpoint,
        RemoveDirectPeerEndpoint,
        ResolvePeerIngressDequeue,
        ResolvePeerIngressReceive,
        ResolveSupervisorAuthorizeAdmission,
        ResolveSupervisorBindAdmission,
        ResolveSupervisorBindMaterialAdmission,
        ResolveSupervisorBridgeCommandAdmission,
        SpawnDrain,
        StopDrain,
    ],
    SupervisorTrustLifecycle => [
        AuthorizeSupervisor,
        PrepareTerminalSupervisorCleanupBindings,
        RecoverRevokedSupervisorReceipt,
        RecoverSupervisorBinding,
        RecoverSupervisorRevocationPending,
        RecoverSupervisorRotationOperation,
        RecoverSupervisorRotationTerminalReceipt,
        RefreshSupervisorBindingRoute,
        RequestSupervisorTrustPublish,
        ResolveSupervisorCleanupCommandAdmission,
        ResumeSupervisorRotation,
        RevokeSupervisor,
        SubmitSupervisorRotation,
        SupervisorRotationNextPublished,
        SupervisorRotationPreviousRevoked,
        SupervisorTrustEdgePublishFailed,
        SupervisorTrustEdgePublished,
        SupervisorTrustEdgeRevokeFailed,
        SupervisorTrustEdgeRevoked,
        ObserveSupervisorRotation,
    ],
    MobOperatorAuthorityLifecycle => [
        GrantMobOperatorManageMob,
        ResolveMobOperatorCreateAuthority,
        RestoreMobOperatorAuthority,
        SetMobOperatorCreateAuthority,
        SetMobOperatorProfileMutation,
        SetMobOperatorSpawnProfilesInMob,
    ],
    PeerRequestLifecycle => [
        PeerRequestReceived,
        PeerRequestSendFailed,
        PeerRequestSent,
        PeerRequestTimedOut,
        PeerResponseProgressArrived,
        PeerResponseReplied,
        PeerResponseTerminalArrived,
    ],
    VisibilityAuthorityLifecycle => [
        CommitDeferredNames,
        CommitVisibilityFilter,
        ClearTurnToolOverlay,
        ReplaceDeferredToolAuthorityCatalog,
        ReplaceFilterToolAuthorityCatalog,
        SetTurnToolOverlay,
        StageDeferredNames,
        StageVisibilityFilter,
        SurfaceSetRemovalTimeout,
        ReplaceVisibilityState,
        // The scoped tool grant gate: each build's gate and each boundary's
        // adjudicated open set, applied by the visibility owner.
        ReplaceToolGrantGate,
        ApplyToolGrantOpenSet,
    ],
    DeferredSessionLifecycle => [
        AbandonDeferredSessionPromotion,
        AuthorizeDeferredSessionMachineArchivedResume,
        BeginDeferredSessionArchive,
        BeginDeferredSessionPromotion,
        DropDeferredSession,
        FinishDeferredSessionArchive,
        FinishDeferredSessionPromotion,
        RestoreDeferredSessionArchive,
        StageDeferredSession,
        UpdateDeferredSessionKeepAlive,
        UpdateDeferredSessionLlmIdentity,
    ],
    ExtractionLifecycle => [
        EnterExtraction,
        ExtractionFailed,
        ExtractionStart,
        ExtractionValidationFailed,
        ExtractionValidationPassed,
    ],
    McpServerLifecycle => [
        McpServerConnectPending,
        McpServerConnected,
        McpServerDisconnected,
        McpServerFailed,
        McpServerReload,
    ],
    ModelRoutingLifecycle => [
        // Not a caller command: the archive-lease choke invokes this only
        // after its durable Retired commit and inherits the exact durable-log
        // terminalization obligation.
        ArchiveUnresolvedModelRoutingHandoff,
        CommitStickyModelFallback,
        ModelRoutingStatus,
        RequestFiniteSwitchTurn,
        RequestUntilChangedSwitchTurn,
        SetModelRoutingBaseline,
    ],
    ExternalSurfaceLifecycle => [
        AdmitSurfaceRequest,
        CancelSurfaceRequest,
        ClassifySurfaceRequestTerminal,
        FinishSurfaceRequestUnpublished,
        PublishOrCancelSurfaceRequest,
        PublishSurfaceRequest,
        RecordLiveWebrtcAnswerAccepted,
        RecordLiveWebrtcTokenIssued,
        RecordLiveWebsocketTokenIssued,
        ResolveLiveWebrtcAnswerAdmission,
        ResolveLiveWebsocketTokenAdmission,
        SurfaceApplyBoundary,
        SurfaceCallFinished,
        SurfaceCallStarted,
        SurfaceFinalizeRemovalClean,
        SurfaceFinalizeRemovalForced,
        SurfaceMarkPendingFailed,
        SurfaceMarkPendingSucceeded,
        SurfaceRegister,
        SurfaceRelease,
        SurfaceShutdown,
        SurfaceSnapshotAligned,
        SurfaceStageAdd,
        SurfaceStageReload,
        SurfaceStageRemove,
    ],
    FailureRecoveryLifecycle => [
        AuthorizeDurableTailRecovery,
        AuthorizeInteractionTerminalOutboxAdoption,
        ClassifyLlmFailureRecovery,
        ClassifyRecoveredTerminalCompletionBatch,
        ClassifyTerminalCompletionCorrelation,
        RecoverInputCompletionBoundary,
        ClassifyRuntimeAuthorityReconciliation,
        ClassifyRuntimeLifecycleDurability,
        ClassifyRuntimeLifecycleState,
        DeclareRecoveredTerminalCompletionUnrecoverable,
        FatalFailure,
        RecoverableFailure,
        RecoverRuntimeCompletionResultCorrelation,
        ResolveVisibleRuntimePhase,
    ],
    UserInterruptDispatch => [
        InterruptCurrentRunForRun,
        StopCurrentRunForRun,
        InterruptCurrentRun,
        ResolveUserInterruptPublicResult,
    ],
    SessionUnregisterDrainLifecycle => [
        BeginUnregisterUnservedAttachment,
        BeginUnregisterSession,
        CommsDrainExitedForUnregister,
        CompletionWaitersResolvedForUnregister,
        RuntimeLoopStoppedForUnregister,
    ],
    // Inputs added after 0.9.4 go last, so the earlier variants keep their
    // positions.
    InputQueueLifecycle => [
        ClassifyStopInputDisposition,
    ],
    // Same-run resume after a restart.
    RunExecutionLifecycle => [
        MarkRunResumable,
        ResumeRun,
        ReleaseResumableRun,
        SettleResumableRun,
        SuspendRunForStop,
    ],
    // A replayed failure's, or a released resumable run's, applied
    // contributor returns to its lane.
    InputQueueLifecycle => [
        ReplayAppliedRunContributor,
    ],
    // The operator's held-tail repair (resolve-held-tail).
    FailureRecoveryLifecycle => [
        AuthorizeOperatorDurableTailRepair,
    ],
    // The empty-resume verdict: whether a resume batch that ended with no
    // pending boundary retires the registration.
    SessionUnregisterDrainLifecycle => [
        ResolveEmptyResumeRetirement,
        ClaimCompositionResidency,
    ],
    // A kept governed input held while its host cannot say yet whether it
    // supplies its controller client again, and released once it does.
    InputQueueLifecycle => [
        HoldInputController,
        ReleaseInputController,
    ],
    // The failure arm of the until-changed switch-turn reconfigure, beside
    // its completion arm: it withdraws the request the switch-turn staged.
    LiveTopologyReconfiguration => [
        AbortUntilChangedSwitchTurnReconfigure,
    ],
    // A host's settle of the run its session retained, applied directly by
    // `MeerkatMachine::settle_retained_run`.
    RunExecutionLifecycle => [
        SettleRetainedRun,
    ],
    // The run marked resumable whose resumed-run admission could not decide,
    // held until a later answer releases it.
    RunExecutionLifecycle => [
        HoldResumedRunForAdmission,
        ReleaseResumedRunAdmission,
    ],
    // The scoped tool grant gate's server gate: each model-request
    // boundary's extension of the gate by the names a gated MCP server
    // provides, applied by the visibility owner.
    VisibilityAuthorityLifecycle => [
        ExtendToolGrantGate,
    ],
    // A grant-time live attach's stage of an MCP server the build's grant
    // gate gates.
    ExternalSurfaceLifecycle => [
        SurfaceStageGatedAdd,
    ],
    // A channel's close sweep closes its delegation intake, so a delegation
    // the lifecycle seam carries past the close is refused admission.
    LiveExecutionLifecycle => [
        CloseLiveDelegationIntake,
    ],
    // A recovered ungoverned row's requester batch key, rehydrated as
    // BindInputAuthority rehydrates a governed row's binding.
    InputQueueLifecycle => [
        BindInputRequesterBatchKey,
    ],
    // A host's compaction request, applied directly by
    // `MeerkatMachine::request_compaction`, and its consumption by the
    // agent's compaction check through the session's turn-state handle.
    RunExecutionLifecycle => [
        RequestCompaction,
        ConsumeCompactionRequest,
    ],
    // The exact queued-input abandon, applied by the session's driver, which
    // reads the machine's answer (`MeerkatMachine::recall_queued_input` and
    // the internal queued-input cancel points).
    InputQueueLifecycle => [
        AbandonQueuedInput,
    ],
);

/// One runtime-internal input classified after the published list
/// ([`MeerkatMachineLaterRuntimeInternalInput`]), with its owner group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct MeerkatMachineLaterRuntimeInternalClassificationRecord {
    pub input: MeerkatMachineLaterRuntimeInternalInput,
    pub reason: MeerkatMachineRuntimeInternalReason,
}

macro_rules! meerkat_machine_later_runtime_internal_inputs {
    ($($reason:ident => [$($variant:ident),+ $(,)?]),+ $(,)?) => {
        /// The runtime-internal inputs the MeerkatMachine gained after
        /// 0.9.19.
        ///
        /// [`MeerkatMachineRuntimeInternalInput`] is a published,
        /// exhaustive enum: a consumer may match it with one arm for each
        /// member and no wildcard arm, so it holds the members it was
        /// published with and gains none. A runtime-internal input the
        /// machine gains is classified HERE, with the same typed record of
        /// its owner group. This list is `#[non_exhaustive]`: it grows
        /// without breaking a consumer's match. The two lists are
        /// disjoint, and together they are the manifest of the machine's
        /// runtime-internal inputs
        /// ([`canonical_meerkat_machine_runtime_internal_input_variant_manifest`]),
        /// which the parity rows hold against the machine's declaration
        /// member for member.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[non_exhaustive]
        pub enum MeerkatMachineLaterRuntimeInternalInput {
            $($($variant),+),+
        }

        impl MeerkatMachineLaterRuntimeInternalInput {
            pub const ALL: &'static [Self] = &[
                $($(Self::$variant),+),+
            ];

            pub const CLASSIFICATIONS: &'static [MeerkatMachineLaterRuntimeInternalClassificationRecord] = &[
                $($(
                    MeerkatMachineLaterRuntimeInternalClassificationRecord {
                        input: Self::$variant,
                        reason: MeerkatMachineRuntimeInternalReason::$reason,
                    },
                )+)+
            ];

            #[must_use]
            pub const fn input_variant(self) -> MeerkatMachineInputVariant {
                match self {
                    $($(Self::$variant => MeerkatMachineInputVariant::$variant,)+)+
                }
            }

            #[must_use]
            pub const fn reason(self) -> MeerkatMachineRuntimeInternalReason {
                match self {
                    $(
                        $(Self::$variant)|+ => MeerkatMachineRuntimeInternalReason::$reason,
                    )+
                }
            }
        }
    };
}

meerkat_machine_later_runtime_internal_inputs!(
    // The outcome of an accepted peer input that ended unfinished: the
    // session's peer interaction handle applies the sender's and the
    // receiver's records, the claim and the settlement; the session's
    // driver reports the end where it abandons the input.
    PeerRequestLifecycle => [
        PeerMessageSent,
        PeerMessageEndAnswerArrived,
        PeerMessageReceived,
        PeerInputEnded,
        PeerEndAnswerClaimed,
        PeerMessageInputSettled,
        PeerMarkedInputSessionEnded,
    ],
    // A failed live-context bootstrap forgoes its reserved history prefix:
    // the channel's context drain applies it before the rows queued during
    // the call.
    LiveExecutionLifecycle => [
        ForgoLiveContextBootstrap,
    ],
    // An agent's declaration that it takes no action: the session's
    // turn-state handle records it for the running turn, and takes a
    // resumed run that had declared to its boundary without a model
    // request.
    RunExecutionLifecycle => [
        DeclareNoAction,
        ResumeDeclaredNoAction,
    ],
    // The replay a live channel's close started: begun by the close's own
    // task before its first await (`MeerkatMachine::begin_live_close_replay`)
    // and ended by that replay's custody, on every way out.
    LiveTopologyReconfiguration => [
        BeginLiveCloseReplay,
        EndLiveCloseReplay,
    ],
    // The starter fact of a background operation and its classifier, applied
    // by the operations registry on its own instance: declared for the
    // agent's own fresh start, settled before every end (the machine keeps
    // the fact only for an end the job's own attempt observed), asked when a
    // completion is about to wake the session.
    OperationLifecycle => [
        ClassifyOperationStarterContinuation,
        DeclareOperationStarterJob,
        SettleOperationStarterJob,
    ],
    // The reset of the job-end turn chain: the session's driver hands every
    // admitted input's kind and origin, and the machine decides.
    InputQueueLifecycle => [
        ResetStarterContinuationChain,
    ],
    // Whether a job of the session's own agent is still owed its end's turn,
    // asked by the operations registry of its own instance.
    OperationLifecycle => [
        ClassifyOperationStarterOutstanding,
    ],
    // Whether an ended starter job's turn may be asked as a resume of the
    // starting run's retained work, asked by the operations registry of its
    // own instance.
    OperationLifecycle => [
        ClassifyOperationStarterResume,
    ],
    // The reservation of a job-end turn that the retained-work carrier
    // delivers, applied by the session's driver under the continuation
    // arm's bound, one per wake that hands an end over.
    InputQueueLifecycle => [
        ReserveStarterJobEndedTurn,
    ],
    // The settle of a job-end turn's open reservation, applied by the
    // session's driver: the place is kept when the wake committed a new
    // delivery and given back when it did not.
    InputQueueLifecycle => [
        SettleStarterJobEndedTurnReservation,
    ],
    // The delivery owner's refusal of an ended starter job's committed
    // delivery, applied by the operations registry on its own instance.
    OperationLifecycle => [
        ReleaseOperationStarterDelivery,
    ],
    // The admission plan of a job-end continuation, asked by the runtime's
    // admission in place of `ResolveAdmissionPlan`.
    InputQueueLifecycle => [
        ResolveStarterJobEndAdmissionPlan,
    ],
    // The empty-resume verdict while a job of the session's own agent is
    // still owed its end's turn: the registration keeps serving.
    SessionUnregisterDrainLifecycle => [
        KeepEmptyResumeForStarterJob,
    ],
    // The job ends a model boundary placed in a request and no completed run
    // has taken yet, applied by the operations registry on its own instance:
    // where a run's boundary lists from, the carry of what the boundary
    // placed in a request, and the take when the run that carried commits
    // as completed.
    OperationLifecycle => [
        ClassifyAgentCompletionToldThrough,
        CarryAgentCompletionCursor,
        CommitAgentCarriedCompletions,
        ClassifyAgentCompletionCarryOutstanding,
    ],
    // The empty-resume verdict while a job end that a run carried is
    // still taken by no completed run: the registration keeps serving.
    SessionUnregisterDrainLifecycle => [
        KeepEmptyResumeForCarriedJobEnd,
    ],
    // The urgent operator notice and the acknowledgement of an input,
    // applied by the session's driver: the notice's admission beside the
    // queue admission, the acknowledgement through
    // `MeerkatMachine::acknowledge_input`, and the two recovery inputs when
    // a stored row carries the facts.
    InputQueueLifecycle => [
        AdmitUrgentOperatorNotice,
        AcknowledgeInput,
        RecoverOperatorNotice,
        RecoverInputAcknowledgement,
    ],
    // Whether an end is still untold (a completion that wakes stands on the
    // feed above the agent's applied cursor), asked by the operations
    // registry of its own instance when its registration ends.
    OperationLifecycle => [
        ClassifyCompletionNoticeOwed,
    ],
    // The durability verdict of an unregister whose operations registry
    // answered that an end is untold: the operations snapshot is kept for
    // the next registration. Asked in place of
    // `ResolveRuntimeOpsLifecycleDurability`.
    OperationLifecycle => [
        ResolveRuntimeOpsLifecycleDurabilityForUntoldEnd,
    ],
    // A sender's record of its own peer sends and of what their addressees
    // reported, applied by the session's comms runtime through the
    // peer-interaction handle.
    PeerRequestLifecycle => [
        PeerSendRecorded,
        PeerSendStateObserved,
    ],
    // A registration's input recovery records, on its live authority, an
    // input of the stored run cursor that it discarded while the cursor's
    // run was marked resumable (`recover_inputs_after_runtime_authority`).
    RunExecutionLifecycle => [
        RecordRecoveryDiscardedCursorInput,
    ],
    // The reload of a registration records, on the operations registry of
    // the registration it replaces, each operation that has not ended there
    // and that the registration in its place does not hold
    // (`RuntimeOpsLifecycleRegistry::record_operations_left_at_owner_reload`).
    OperationLifecycle => [
        RecordOperationLeftAtOwnerReload,
    ],
    CancellationLifecycle => [
        ObserveBoundaryCancellation,
    ],
    RunExecutionLifecycle => [
        PlanBoundaryCompletion,
    ],
    InputQueueLifecycle => [
        ClassifyBuildReleaseIngress,
    ],
    FailureRecoveryLifecycle => [
        RouteOperatorTailRepair,
        ClassifyOperatorTailRow,
        AuthorizeArchiveTailRecovery,
        AuthorizeStrandedTailRepair,
    ],
    RunExecutionLifecycle => [
        CheckToolGrantRun,
    ],
);

macro_rules! meerkat_machine_fieldless_runtime_internal_inputs {
    ($($authority:ident => [$($variant:ident),+ $(,)?]),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum MeerkatMachineFieldlessRuntimeInternalInput {
            $($($variant),+),+
        }

        impl MeerkatMachineFieldlessRuntimeInternalInput {
            pub const ALL: &'static [Self] = &[
                $($(Self::$variant),+),+
            ];

            #[must_use]
            pub const fn runtime_internal_input(self) -> MeerkatMachineRuntimeInternalInput {
                match self {
                    $($(Self::$variant => MeerkatMachineRuntimeInternalInput::$variant,)+)+
                }
            }

            #[must_use]
            pub const fn input_variant(self) -> MeerkatMachineInputVariant {
                self.runtime_internal_input().input_variant()
            }

            #[must_use]
            pub const fn authority(self) -> MeerkatMachineFieldlessRuntimeInternalAuthority {
                match self {
                    $(
                        $(Self::$variant)|+ => MeerkatMachineFieldlessRuntimeInternalAuthority::$authority,
                    )+
                }
            }

            #[must_use]
            pub const fn requires_typed_runtime_internal_stager(self) -> bool {
                matches!(
                    self.authority(),
                    MeerkatMachineFieldlessRuntimeInternalAuthority::UserInterruptDispatch
                )
            }

            pub(crate) const fn dsl_input_variant(self) -> dsl::MeerkatMachineInputVariant {
                match self {
                    $($(Self::$variant => dsl::MeerkatMachineInputVariant::$variant,)+)+
                }
            }

            pub(crate) fn dsl_input(self) -> dsl::MeerkatMachineInput {
                match self {
                    $($(Self::$variant => dsl::MeerkatMachineInput::$variant,)+)+
                }
            }

            pub(crate) fn from_dsl_input_variant(
                variant: dsl::MeerkatMachineInputVariant,
            ) -> Option<Self> {
                Self::ALL
                    .iter()
                    .copied()
                    .find(|input| input.dsl_input_variant() == variant)
            }

            pub(crate) fn reject_raw_dsl_input(
                input: &dsl::MeerkatMachineInput,
            ) -> Result<(), String> {
                if let Some(fieldless) = Self::from_dsl_input_variant(input.variant())
                    && fieldless.requires_typed_runtime_internal_stager()
                {
                    let variant = fieldless.input_variant();
                    return Err(format!(
                        "fieldless runtime-internal input {variant:?} must use typed runtime-internal staging authority"
                    ));
                }
                Ok(())
            }
        }
    };
}

meerkat_machine_fieldless_runtime_internal_inputs!(
    RuntimeOwner => [
        RuntimeExecutorExited,
        ForceCancelNoRun,
        CancelWaitAll,
        StopDrain,
        SurfaceShutdown,
        DetachIngress,
        ClearLocalEndpoint,
    ],
    UserInterruptDispatch => [
        InterruptCurrentRun,
    ],
    // A host's compaction request, applied directly by
    // `MeerkatMachine::request_compaction` (appended last).
    RuntimeOwner => [
        RequestCompaction,
    ],
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeerkatMachineFieldlessRuntimeInternalAuthority {
    RuntimeOwner,
    UserInterruptDispatch,
}

#[doc(hidden)]
#[must_use]
pub fn canonical_meerkat_machine_runtime_internal_classifications()
-> Vec<MeerkatMachineRuntimeInternalClassificationRecord> {
    MeerkatMachineRuntimeInternalInput::CLASSIFICATIONS.to_vec()
}

/// The typed classification records of the runtime-internal inputs
/// classified after the published list.
#[doc(hidden)]
#[must_use]
pub fn canonical_meerkat_machine_later_runtime_internal_classifications()
-> Vec<MeerkatMachineLaterRuntimeInternalClassificationRecord> {
    MeerkatMachineLaterRuntimeInternalInput::CLASSIFICATIONS.to_vec()
}

/// Closed typed manifest of supervisor bridge wire command kinds
/// (`meerkat_contracts::wire::supervisor_bridge::BridgeCommand` variants).
///
/// The wire enum is `#[non_exhaustive]`, so no match over it outside
/// `meerkat-contracts` can be compiler-checked for completeness. This manifest
/// is the runtime's completeness authority instead:
/// `supervisor_bridge_command_manifest_matches_wire_enum` pins it against the
/// wire enum's variant list and
/// `supervisor_bridge_command_realization_matches_drain_dispatch` pins each
/// kind's realization posture against the `comms_drain` bridge dispatch match,
/// so a new wire command or dispatch arm cannot land without a typed
/// admission classification here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorBridgeCommandKind {
    BindMember,
    AuthorizeSupervisor,
    ObserveSupervisorRotation,
    RevokeSupervisor,
    DeliverMemberInput,
    ObserveMember,
    InterruptMember,
    HardCancelMember,
    CancelTrackedMemberInput,
    StopMemberRun,
    /// Mob Stop's run-start hold and its Resume release (#1500).
    HoldRunStarts,
    ReleaseRunStarts,
    RetireMember,
    DestroyMember,
    WireMember,
    UnwireMember,
    DeclareMemberOutboundTaint,
    // Multi-host (protocol V4) member-addressed family (plan §6.4/§16.4):
    // admission-classified ahead of realization; the comms drain stays
    // fail-closed until the execution arms land.
    ReadMemberHistory,
    PollMemberEvents,
    OpenMemberLiveChannel,
    CloseMemberLiveChannel,
    MemberLiveChannelStatus,
    ControlMemberLiveChannel,
    // Multi-host (protocol V4) host-addressed + member-originated families:
    // admitted by `MobHostBindingAuthority` on the host daemon / `MobMachine`
    // on the controlling host, never by MeerkatMachine on a member runtime.
    BindHost,
    RebindHost,
    RevokeHost,
    MaterializeMember,
    ReleaseMember,
    CreateForkedParticipant,
    RevokeForkedParticipant,
    InstallPeerTrust,
    RemovePeerTrust,
    HostStatus,
    IssueHostBindingDescriptor,
    MemberOperatorRequest,
    // Protocol V7 (prompt-context fork children): the host-addressed
    // feature probe is served and admitted by the host daemon; the
    // member-addressed visible-tools read rides the member drain through the
    // bound-supervisor ladder, as `ReadMemberHistory` does.
    HostFeatures,
    ReadMemberVisibleTools,
    // Protocol V7 (a placed member's operator instructions): the
    // host-addressed record and release of a member session's target,
    // admitted and served by the host daemon, as `ReleaseMember` is.
    RecordMemberInstructionTarget,
    ReleaseMemberInstructionTarget,
    // Protocol V7 (a placed member that is being retired): the
    // host-addressed quiesce of its session, admitted and served by the
    // host daemon, as `ReleaseMember` is.
    QuiesceMember,
}

impl SupervisorBridgeCommandKind {
    pub const ALL: &'static [Self] = &[
        Self::BindMember,
        Self::AuthorizeSupervisor,
        Self::ObserveSupervisorRotation,
        Self::RevokeSupervisor,
        Self::DeliverMemberInput,
        Self::ObserveMember,
        Self::InterruptMember,
        Self::HardCancelMember,
        Self::CancelTrackedMemberInput,
        Self::StopMemberRun,
        Self::HoldRunStarts,
        Self::ReleaseRunStarts,
        Self::RetireMember,
        Self::DestroyMember,
        Self::WireMember,
        Self::UnwireMember,
        Self::DeclareMemberOutboundTaint,
        Self::ReadMemberHistory,
        Self::PollMemberEvents,
        Self::OpenMemberLiveChannel,
        Self::CloseMemberLiveChannel,
        Self::MemberLiveChannelStatus,
        Self::ControlMemberLiveChannel,
        Self::BindHost,
        Self::RebindHost,
        Self::RevokeHost,
        Self::MaterializeMember,
        Self::ReleaseMember,
        Self::CreateForkedParticipant,
        Self::RevokeForkedParticipant,
        Self::InstallPeerTrust,
        Self::RemovePeerTrust,
        Self::HostStatus,
        Self::IssueHostBindingDescriptor,
        Self::MemberOperatorRequest,
        Self::HostFeatures,
        Self::ReadMemberVisibleTools,
        Self::RecordMemberInstructionTarget,
        Self::ReleaseMemberInstructionTarget,
        Self::QuiesceMember,
    ];

    /// Wire enum variant identifier this kind mirrors.
    #[must_use]
    pub const fn variant_name(self) -> &'static str {
        match self {
            Self::BindMember => "BindMember",
            Self::AuthorizeSupervisor => "AuthorizeSupervisor",
            Self::ObserveSupervisorRotation => "ObserveSupervisorRotation",
            Self::RevokeSupervisor => "RevokeSupervisor",
            Self::DeliverMemberInput => "DeliverMemberInput",
            Self::ObserveMember => "ObserveMember",
            Self::InterruptMember => "InterruptMember",
            Self::HardCancelMember => "HardCancelMember",
            Self::CancelTrackedMemberInput => "CancelTrackedMemberInput",
            Self::StopMemberRun => "StopMemberRun",
            Self::HoldRunStarts => "HoldRunStarts",
            Self::ReleaseRunStarts => "ReleaseRunStarts",
            Self::RetireMember => "RetireMember",
            Self::DestroyMember => "DestroyMember",
            Self::WireMember => "WireMember",
            Self::UnwireMember => "UnwireMember",
            Self::DeclareMemberOutboundTaint => "DeclareMemberOutboundTaint",
            Self::ReadMemberHistory => "ReadMemberHistory",
            Self::PollMemberEvents => "PollMemberEvents",
            Self::OpenMemberLiveChannel => "OpenMemberLiveChannel",
            Self::CloseMemberLiveChannel => "CloseMemberLiveChannel",
            Self::MemberLiveChannelStatus => "MemberLiveChannelStatus",
            Self::ControlMemberLiveChannel => "ControlMemberLiveChannel",
            Self::BindHost => "BindHost",
            Self::RebindHost => "RebindHost",
            Self::RevokeHost => "RevokeHost",
            Self::MaterializeMember => "MaterializeMember",
            Self::ReleaseMember => "ReleaseMember",
            Self::CreateForkedParticipant => "CreateForkedParticipant",
            Self::RevokeForkedParticipant => "RevokeForkedParticipant",
            Self::InstallPeerTrust => "InstallPeerTrust",
            Self::RemovePeerTrust => "RemovePeerTrust",
            Self::HostStatus => "HostStatus",
            Self::IssueHostBindingDescriptor => "IssueHostBindingDescriptor",
            Self::MemberOperatorRequest => "MemberOperatorRequest",
            Self::HostFeatures => "HostFeatures",
            Self::ReadMemberVisibleTools => "ReadMemberVisibleTools",
            Self::RecordMemberInstructionTarget => "RecordMemberInstructionTarget",
            Self::ReleaseMemberInstructionTarget => "ReleaseMemberInstructionTarget",
            Self::QuiesceMember => "QuiesceMember",
        }
    }

    /// MeerkatMachine admission route for this command on a member runtime.
    #[must_use]
    pub const fn admission_route(self) -> SupervisorBridgeCommandAdmissionRoute {
        match self {
            Self::BindMember => SupervisorBridgeCommandAdmissionRoute::SupervisorBind,
            Self::AuthorizeSupervisor => SupervisorBridgeCommandAdmissionRoute::SupervisorAuthorize,
            Self::ObserveSupervisorRotation => {
                SupervisorBridgeCommandAdmissionRoute::SupervisorRotationObservation
            }
            Self::RevokeSupervisor
            | Self::DeliverMemberInput
            | Self::ObserveMember
            | Self::InterruptMember
            | Self::HardCancelMember
            | Self::CancelTrackedMemberInput
            | Self::StopMemberRun
            | Self::HoldRunStarts
            | Self::ReleaseRunStarts
            | Self::RetireMember
            | Self::DestroyMember
            | Self::WireMember
            | Self::UnwireMember
            | Self::DeclareMemberOutboundTaint
            | Self::ReadMemberHistory
            | Self::PollMemberEvents
            | Self::OpenMemberLiveChannel
            | Self::CloseMemberLiveChannel
            | Self::MemberLiveChannelStatus
            | Self::ControlMemberLiveChannel
            | Self::ReadMemberVisibleTools => {
                SupervisorBridgeCommandAdmissionRoute::SupervisorBridgeCommand
            }
            Self::BindHost
            | Self::RebindHost
            | Self::RevokeHost
            | Self::MaterializeMember
            | Self::ReleaseMember
            | Self::CreateForkedParticipant
            | Self::RevokeForkedParticipant
            | Self::InstallPeerTrust
            | Self::RemovePeerTrust
            | Self::HostStatus
            | Self::IssueHostBindingDescriptor
            | Self::MemberOperatorRequest
            | Self::HostFeatures
            | Self::RecordMemberInstructionTarget
            | Self::ReleaseMemberInstructionTarget
            | Self::QuiesceMember => SupervisorBridgeCommandAdmissionRoute::NotMemberAddressed,
        }
    }

    /// Current realization posture: member-runtime comms drain arm,
    /// off-drain responder, or fail-closed unsupported.
    #[must_use]
    pub const fn realization(self) -> SupervisorBridgeCommandRealization {
        match self {
            Self::BindMember
            | Self::AuthorizeSupervisor
            | Self::ObserveSupervisorRotation
            | Self::RevokeSupervisor
            | Self::DeliverMemberInput
            | Self::ObserveMember
            | Self::InterruptMember
            | Self::RetireMember
            | Self::DestroyMember
            | Self::WireMember
            | Self::UnwireMember
            | Self::DeclareMemberOutboundTaint
            // Phase 6 (§7.4): member-input cancellation + the observation
            // pair gained member-drain arms (DEC-P6E-1/3/6/7).
            | Self::HardCancelMember
            | Self::CancelTrackedMemberInput
            | Self::StopMemberRun
            // #1500: the member drain serves the run-start hold pair.
            | Self::HoldRunStarts
            | Self::ReleaseRunStarts
            | Self::ReadMemberHistory
            | Self::PollMemberEvents
            // Phase 6b (§16): the live-channel family gained member-drain
            // arms served through the MemberLiveHost slot (ADJ-P6B-1); an
            // absent slot rejects typed LiveTransportUnavailable at the arm.
            | Self::OpenMemberLiveChannel
            | Self::CloseMemberLiveChannel
            | Self::MemberLiveChannelStatus
            | Self::ControlMemberLiveChannel
            // V7: a prompt-context fork's source tools, read on the member
            // drain the way `ReadMemberHistory` reads rows.
            | Self::ReadMemberVisibleTools => SupervisorBridgeCommandRealization::Realized,
            // Host-addressed bind/rebind (phase 2), materialize/release/
            // status (phase 3), and the peer-trust pair (phase 4) are served
            // by the mob host daemon's serving loop, never a member drain
            // arm (ADJ-13; admission is MobHostBindingAuthority-owned — the
            // trust mutation itself applies through the member session's
            // machine-gated direct-peer-endpoint seam).
            Self::BindHost
            | Self::RebindHost
            | Self::RevokeHost
            | Self::MaterializeMember
            | Self::ReleaseMember
            | Self::CreateForkedParticipant
            | Self::RevokeForkedParticipant
            | Self::InstallPeerTrust
            | Self::RemovePeerTrust
            | Self::HostStatus
            | Self::IssueHostBindingDescriptor
            // V7: the effect-free feature probe, answered by the host
            // daemon's serving loop like `HostStatus`, and a placed member's
            // operator-instruction record and release, served by it like
            // `ReleaseMember`. So is the quiesce of a placed member that is
            // being retired.
            | Self::HostFeatures
            | Self::RecordMemberInstructionTarget
            | Self::ReleaseMemberInstructionTarget
            | Self::QuiesceMember => {
                SupervisorBridgeCommandRealization::RealizedOffDrain {
                by: OffDrainResponder::HostDaemon,
                }
            }
            // Member-originated operator requests are served by the
            // controlling host's supervisor-inbox responder (ADJ-13;
            // admission is MobMachine's ResolveMemberOperatorAdmission).
            Self::MemberOperatorRequest => SupervisorBridgeCommandRealization::RealizedOffDrain {
                by: OffDrainResponder::ControllingSupervisorInbox,
            },
        }
    }
}

/// MeerkatMachine admission route for a supervisor bridge command arriving at
/// a member runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorBridgeCommandAdmissionRoute {
    /// Bind bootstrap ladder (`ResolveSupervisorBindAdmission` +
    /// `ResolveSupervisorBindMaterialAdmission`): establishes initial
    /// supervisor authority, so it cannot require a bound supervisor.
    SupervisorBind,
    /// Supervisor rotation ladder (`ResolveSupervisorAuthorizeAdmission`).
    SupervisorAuthorize,
    /// Typed observation of the machine-owned supervisor rotation operation.
    SupervisorRotationObservation,
    /// Bound-supervisor command ladder
    /// (`ResolveSupervisorBridgeCommandAdmission`).
    ///
    /// v1 posture (multi-host plan §6.4, deliberate and recorded): the ladder
    /// guards on bound supervisor identity + epoch + sender only. There is no
    /// member-side fence or topology-epoch validation on delivery — fences
    /// are validated supervisor-side on submit (`StaleFenceToken`).
    SupervisorBridgeCommand,
    /// Never admitted by MeerkatMachine: host-addressed commands are admitted
    /// by `MobHostBindingAuthority` on the host daemon; the member-originated
    /// operator request is admitted by `MobMachine` on the controlling host.
    NotMemberAddressed,
}

impl SupervisorBridgeCommandAdmissionRoute {
    /// Generated MeerkatMachine admission inputs staged for this route.
    #[must_use]
    pub const fn admission_inputs(self) -> &'static [MeerkatMachineRuntimeInternalInput] {
        match self {
            Self::SupervisorBind => &[
                MeerkatMachineRuntimeInternalInput::ResolveSupervisorBindAdmission,
                MeerkatMachineRuntimeInternalInput::ResolveSupervisorBindMaterialAdmission,
            ],
            Self::SupervisorAuthorize => {
                &[MeerkatMachineRuntimeInternalInput::ResolveSupervisorAuthorizeAdmission]
            }
            Self::SupervisorRotationObservation => {
                &[MeerkatMachineRuntimeInternalInput::ObserveSupervisorRotation]
            }
            Self::SupervisorBridgeCommand => {
                &[MeerkatMachineRuntimeInternalInput::ResolveSupervisorBridgeCommandAdmission]
            }
            Self::NotMemberAddressed => &[],
        }
    }
}

/// Realization posture of a supervisor bridge command in the member runtime's
/// comms drain (the `comms_drain.rs` bridge dispatch match) or an off-drain
/// responder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorBridgeCommandRealization {
    /// A dispatch arm stages admission and realizes the command today.
    Realized,
    /// Served OFF the member runtime's comms drain by a dedicated responder
    /// (ADJ-13): the drain keeps ZERO arms for these kinds — the drain-scan
    /// gate asserts `Realized` ⇔ drain arm, so an off-drain-served command
    /// is never recorded as a false `Realized` and never left as an
    /// under-describing `FailClosedUnsupported`.
    RealizedOffDrain { by: OffDrainResponder },
    /// No dispatch arm anywhere: the fail-closed `_ =>` arm replies
    /// `BridgeRejectionCause::Unsupported` (the `HardCancelMember` precedent).
    /// Admission classification is declared ahead of realization; when the
    /// execution arm lands it must flip this record to `Realized` (drain arm)
    /// or `RealizedOffDrain` (dedicated responder) in the same change-set
    /// (`supervisor_bridge_command_realization_matches_drain_dispatch`
    /// enforces the flip).
    FailClosedUnsupported,
}

/// Which off-drain responder realizes a `RealizedOffDrain` command (ADJ-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffDrainResponder {
    /// The mob host daemon's `MobHostActor` serving loop — host-addressed
    /// commands admitted by `MobHostBindingAuthority`.
    HostDaemon,
    /// The controlling host's supervisor-inbox responder — the
    /// member-originated operator family admitted by `MobMachine`
    /// (`ResolveMemberOperatorAdmission`).
    ControllingSupervisorInbox,
}

/// Per-wire-command admission classification record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupervisorBridgeCommandClassificationRecord {
    pub kind: SupervisorBridgeCommandKind,
    pub route: SupervisorBridgeCommandAdmissionRoute,
    pub realization: SupervisorBridgeCommandRealization,
}

#[doc(hidden)]
#[must_use]
pub fn canonical_supervisor_bridge_command_classifications()
-> Vec<SupervisorBridgeCommandClassificationRecord> {
    SupervisorBridgeCommandKind::ALL
        .iter()
        .copied()
        .map(|kind| SupervisorBridgeCommandClassificationRecord {
            kind,
            route: kind.admission_route(),
            realization: kind.realization(),
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeerkatMachineCommandClassification {
    CatalogInput(MeerkatMachineCatalogInput),
    CatalogInputs(&'static [MeerkatMachineCatalogInput]),
    ShellMechanic(MeerkatMachineShellMechanicReason),
}

impl MeerkatMachineCommandClassification {
    #[must_use]
    pub fn catalog_inputs(self) -> Vec<MeerkatMachineCatalogInput> {
        match self {
            Self::CatalogInput(input) => vec![input],
            Self::CatalogInputs(inputs) => inputs.to_vec(),
            Self::ShellMechanic(_) => Vec::new(),
        }
    }

    #[must_use]
    pub fn catalog_input_variants(self) -> Vec<MeerkatMachineInputVariant> {
        self.catalog_inputs()
            .into_iter()
            .map(MeerkatMachineCatalogInput::input_variant)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeerkatMachineCatalogInput {
    RegisterSession,
    UnregisterSession,
    EnsureSessionWithExecutor,
    SetSilentIntents,
    CancelAfterBoundary,
    StopRuntimeExecutor,
    ContainsSession,
    SessionHasExecutor,
    SessionHasComms,
    OpsLifecycleRegistry,
    PrepareBindings,
    InputState,
    ListActiveInputs,
    ReconfigureSessionLlmIdentity,
    StagePersistentFilter,
    RequestDeferredTools,
    PublishCommittedVisibleSet,
    SetPeerIngressContext,
    NotifyDrainExited,
    AbortAll,
    Abort,
    Wait,
    Ingest,
    PublishEvent,
    Retire,
    Recycle,
    Reset,
    Recover,
    Destroy,
    RuntimeState,
    ModelRoutingStatus,
    SetModelRoutingBaseline,
    RequestFiniteSwitchTurn,
    RequestUntilChangedSwitchTurn,
    AdmitModelRoutingAssistantTurn,
    ImportCommittedModelRoutingHandoff,
    ClaimModelRoutingHandoff,
    RealizeModelRoutingHandoff,
    DenyModelRoutingHandoff,
    BeginImageOperation,
    DenyImageOperationPlan,
    ActivateImageOperationOverride,
    ClassifyImageOperationTerminal,
    CompleteImageOperation,
    RestoreImageOperationOverride,
    LoadBoundaryReceipt,
    AcceptWithCompletion,
    AcceptWithoutWake,
}

impl MeerkatMachineCatalogInput {
    pub const ALL: &'static [Self] = &[
        Self::RegisterSession,
        Self::UnregisterSession,
        Self::EnsureSessionWithExecutor,
        Self::SetSilentIntents,
        Self::CancelAfterBoundary,
        Self::StopRuntimeExecutor,
        Self::ContainsSession,
        Self::SessionHasExecutor,
        Self::SessionHasComms,
        Self::OpsLifecycleRegistry,
        Self::PrepareBindings,
        Self::InputState,
        Self::ListActiveInputs,
        Self::ReconfigureSessionLlmIdentity,
        Self::StagePersistentFilter,
        Self::RequestDeferredTools,
        Self::PublishCommittedVisibleSet,
        Self::SetPeerIngressContext,
        Self::NotifyDrainExited,
        Self::AbortAll,
        Self::Abort,
        Self::Wait,
        Self::Ingest,
        Self::PublishEvent,
        Self::Retire,
        Self::Recycle,
        Self::Reset,
        Self::Recover,
        Self::Destroy,
        Self::RuntimeState,
        Self::ModelRoutingStatus,
        Self::SetModelRoutingBaseline,
        Self::RequestFiniteSwitchTurn,
        Self::RequestUntilChangedSwitchTurn,
        Self::AdmitModelRoutingAssistantTurn,
        Self::ImportCommittedModelRoutingHandoff,
        Self::ClaimModelRoutingHandoff,
        Self::RealizeModelRoutingHandoff,
        Self::DenyModelRoutingHandoff,
        Self::BeginImageOperation,
        Self::DenyImageOperationPlan,
        Self::ActivateImageOperationOverride,
        Self::ClassifyImageOperationTerminal,
        Self::CompleteImageOperation,
        Self::RestoreImageOperationOverride,
        Self::LoadBoundaryReceipt,
        Self::AcceptWithCompletion,
        Self::AcceptWithoutWake,
    ];

    #[must_use]
    pub const fn input_variant(self) -> MeerkatMachineInputVariant {
        match self {
            Self::RegisterSession => MeerkatMachineInputVariant::RegisterSession,
            Self::UnregisterSession => MeerkatMachineInputVariant::UnregisterSession,
            Self::EnsureSessionWithExecutor => {
                MeerkatMachineInputVariant::EnsureSessionWithExecutor
            }
            Self::SetSilentIntents => MeerkatMachineInputVariant::SetSilentIntents,
            Self::CancelAfterBoundary => MeerkatMachineInputVariant::CancelAfterBoundary,
            Self::StopRuntimeExecutor => MeerkatMachineInputVariant::StopRuntimeExecutor,
            Self::ContainsSession => MeerkatMachineInputVariant::ContainsSession,
            Self::SessionHasExecutor => MeerkatMachineInputVariant::SessionHasExecutor,
            Self::SessionHasComms => MeerkatMachineInputVariant::SessionHasComms,
            Self::OpsLifecycleRegistry => MeerkatMachineInputVariant::OpsLifecycleRegistry,
            Self::PrepareBindings => MeerkatMachineInputVariant::PrepareBindings,
            Self::InputState => MeerkatMachineInputVariant::InputState,
            Self::ListActiveInputs => MeerkatMachineInputVariant::ListActiveInputs,
            Self::ReconfigureSessionLlmIdentity => {
                MeerkatMachineInputVariant::ReconfigureSessionLlmIdentity
            }
            Self::StagePersistentFilter => MeerkatMachineInputVariant::StagePersistentFilter,
            Self::RequestDeferredTools => MeerkatMachineInputVariant::RequestDeferredTools,
            Self::PublishCommittedVisibleSet => {
                MeerkatMachineInputVariant::PublishCommittedVisibleSet
            }
            Self::SetPeerIngressContext => MeerkatMachineInputVariant::SetPeerIngressContext,
            Self::NotifyDrainExited => MeerkatMachineInputVariant::NotifyDrainExited,
            Self::AbortAll => MeerkatMachineInputVariant::AbortAll,
            Self::Abort => MeerkatMachineInputVariant::Abort,
            Self::Wait => MeerkatMachineInputVariant::Wait,
            Self::Ingest => MeerkatMachineInputVariant::Ingest,
            Self::PublishEvent => MeerkatMachineInputVariant::PublishEvent,
            Self::Retire => MeerkatMachineInputVariant::Retire,
            Self::Recycle => MeerkatMachineInputVariant::Recycle,
            Self::Reset => MeerkatMachineInputVariant::Reset,
            Self::Recover => MeerkatMachineInputVariant::Recover,
            Self::Destroy => MeerkatMachineInputVariant::Destroy,
            Self::RuntimeState => MeerkatMachineInputVariant::RuntimeState,
            Self::ModelRoutingStatus => MeerkatMachineInputVariant::ModelRoutingStatus,
            Self::SetModelRoutingBaseline => MeerkatMachineInputVariant::SetModelRoutingBaseline,
            Self::RequestFiniteSwitchTurn => MeerkatMachineInputVariant::RequestFiniteSwitchTurn,
            Self::RequestUntilChangedSwitchTurn => {
                MeerkatMachineInputVariant::RequestUntilChangedSwitchTurn
            }
            Self::AdmitModelRoutingAssistantTurn => {
                MeerkatMachineInputVariant::AdmitModelRoutingAssistantTurn
            }
            Self::ImportCommittedModelRoutingHandoff => {
                MeerkatMachineInputVariant::ImportCommittedModelRoutingHandoff
            }
            Self::ClaimModelRoutingHandoff => MeerkatMachineInputVariant::ClaimModelRoutingHandoff,
            Self::RealizeModelRoutingHandoff => {
                MeerkatMachineInputVariant::RealizeModelRoutingHandoff
            }
            Self::DenyModelRoutingHandoff => MeerkatMachineInputVariant::DenyModelRoutingHandoff,
            Self::BeginImageOperation => MeerkatMachineInputVariant::BeginImageOperation,
            Self::DenyImageOperationPlan => MeerkatMachineInputVariant::DenyImageOperationPlan,
            Self::ActivateImageOperationOverride => {
                MeerkatMachineInputVariant::ActivateImageOperationOverride
            }
            Self::ClassifyImageOperationTerminal => {
                MeerkatMachineInputVariant::ClassifyImageOperationTerminal
            }
            Self::CompleteImageOperation => MeerkatMachineInputVariant::CompleteImageOperation,
            Self::RestoreImageOperationOverride => {
                MeerkatMachineInputVariant::RestoreImageOperationOverride
            }
            Self::LoadBoundaryReceipt => MeerkatMachineInputVariant::LoadBoundaryReceipt,
            Self::AcceptWithCompletion => MeerkatMachineInputVariant::AcceptWithCompletion,
            Self::AcceptWithoutWake => MeerkatMachineInputVariant::AcceptWithoutWake,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RegisterSession => "RegisterSession",
            Self::UnregisterSession => "UnregisterSession",
            Self::EnsureSessionWithExecutor => "EnsureSessionWithExecutor",
            Self::SetSilentIntents => "SetSilentIntents",
            Self::CancelAfterBoundary => "CancelAfterBoundary",
            Self::StopRuntimeExecutor => "StopRuntimeExecutor",
            Self::ContainsSession => "ContainsSession",
            Self::SessionHasExecutor => "SessionHasExecutor",
            Self::SessionHasComms => "SessionHasComms",
            Self::OpsLifecycleRegistry => "OpsLifecycleRegistry",
            Self::PrepareBindings => "PrepareBindings",
            Self::InputState => "InputState",
            Self::ListActiveInputs => "ListActiveInputs",
            Self::ReconfigureSessionLlmIdentity => "ReconfigureSessionLlmIdentity",
            Self::StagePersistentFilter => "StagePersistentFilter",
            Self::RequestDeferredTools => "RequestDeferredTools",
            Self::PublishCommittedVisibleSet => "PublishCommittedVisibleSet",
            Self::SetPeerIngressContext => "SetPeerIngressContext",
            Self::NotifyDrainExited => "NotifyDrainExited",
            Self::AbortAll => "AbortAll",
            Self::Abort => "Abort",
            Self::Wait => "Wait",
            Self::Ingest => "Ingest",
            Self::PublishEvent => "PublishEvent",
            Self::Retire => "Retire",
            Self::Recycle => "Recycle",
            Self::Reset => "Reset",
            Self::Recover => "Recover",
            Self::Destroy => "Destroy",
            Self::RuntimeState => "RuntimeState",
            Self::ModelRoutingStatus => "ModelRoutingStatus",
            Self::SetModelRoutingBaseline => "SetModelRoutingBaseline",
            Self::RequestFiniteSwitchTurn => "RequestFiniteSwitchTurn",
            Self::RequestUntilChangedSwitchTurn => "RequestUntilChangedSwitchTurn",
            Self::AdmitModelRoutingAssistantTurn => "AdmitModelRoutingAssistantTurn",
            Self::ImportCommittedModelRoutingHandoff => "ImportCommittedModelRoutingHandoff",
            Self::ClaimModelRoutingHandoff => "ClaimModelRoutingHandoff",
            Self::RealizeModelRoutingHandoff => "RealizeModelRoutingHandoff",
            Self::DenyModelRoutingHandoff => "DenyModelRoutingHandoff",
            Self::BeginImageOperation => "BeginImageOperation",
            Self::DenyImageOperationPlan => "DenyImageOperationPlan",
            Self::ActivateImageOperationOverride => "ActivateImageOperationOverride",
            Self::ClassifyImageOperationTerminal => "ClassifyImageOperationTerminal",
            Self::CompleteImageOperation => "CompleteImageOperation",
            Self::RestoreImageOperationOverride => "RestoreImageOperationOverride",
            Self::LoadBoundaryReceipt => "LoadBoundaryReceipt",
            Self::AcceptWithCompletion => "AcceptWithCompletion",
            Self::AcceptWithoutWake => "AcceptWithoutWake",
        }
    }
}

impl MeerkatMachineCommandVariant {
    #[must_use]
    pub const fn catalog_input(self) -> Option<MeerkatMachineCatalogInput> {
        match self {
            Self::ConfigureModelRoutingBaseline
            | Self::RequestSwitchTurn
            | Self::ResolvedSessionLlmCapabilities
            | Self::SessionModelRoutingStatus
            | Self::PrepareLocalSessionBindings => None,
            Self::RegisterSession => Some(MeerkatMachineCatalogInput::RegisterSession),
            Self::UnregisterSession => Some(MeerkatMachineCatalogInput::UnregisterSession),
            Self::EnsureSessionWithExecutor => {
                Some(MeerkatMachineCatalogInput::EnsureSessionWithExecutor)
            }
            Self::SetSilentIntents => Some(MeerkatMachineCatalogInput::SetSilentIntents),
            Self::CancelAfterBoundary => Some(MeerkatMachineCatalogInput::CancelAfterBoundary),
            Self::StopRuntimeExecutor => Some(MeerkatMachineCatalogInput::StopRuntimeExecutor),
            Self::StopRuntimeExecutorUntilTerminal => {
                Some(MeerkatMachineCatalogInput::StopRuntimeExecutor)
            }
            Self::ContainsSession => Some(MeerkatMachineCatalogInput::ContainsSession),
            Self::SessionHasExecutor => Some(MeerkatMachineCatalogInput::SessionHasExecutor),
            Self::SessionHasComms => Some(MeerkatMachineCatalogInput::SessionHasComms),
            Self::OpsLifecycleRegistry => Some(MeerkatMachineCatalogInput::OpsLifecycleRegistry),
            Self::PrepareBindings => Some(MeerkatMachineCatalogInput::PrepareBindings),
            Self::InputState => Some(MeerkatMachineCatalogInput::InputState),
            // Same machine-owned read route as `InputState` (the key
            // resolves through the generated admission map first).
            Self::InputStateByIdempotencyKey => Some(MeerkatMachineCatalogInput::InputState),
            // Durable-only key resolution reads the same machine-owned input
            // witness; it just refuses the live map as a source.
            Self::DurableInputStateByIdempotencyKey => Some(MeerkatMachineCatalogInput::InputState),
            // Terminal-status queries are the same machine-owned read route
            // as `InputState`: they evaluate the identical DSL-owned seed
            // facts (live snapshot or their durable store witnesses).
            Self::InteractionTerminalStatus => Some(MeerkatMachineCatalogInput::InputState),
            Self::RunTerminalStatus => Some(MeerkatMachineCatalogInput::InputState),
            Self::ListActiveInputs => Some(MeerkatMachineCatalogInput::ListActiveInputs),
            Self::ListSessionInputs => Some(MeerkatMachineCatalogInput::ListActiveInputs),
            Self::ReconfigureSessionLlmIdentity => {
                Some(MeerkatMachineCatalogInput::ReconfigureSessionLlmIdentity)
            }
            Self::StagePersistentFilter => Some(MeerkatMachineCatalogInput::StagePersistentFilter),
            Self::RequestDeferredTools => Some(MeerkatMachineCatalogInput::RequestDeferredTools),
            Self::PublishCommittedVisibleSet => {
                Some(MeerkatMachineCatalogInput::PublishCommittedVisibleSet)
            }
            Self::SetPeerIngressContext => Some(MeerkatMachineCatalogInput::SetPeerIngressContext),
            Self::NotifyDrainExited => Some(MeerkatMachineCatalogInput::NotifyDrainExited),
            Self::AbortAll => Some(MeerkatMachineCatalogInput::AbortAll),
            Self::Abort => Some(MeerkatMachineCatalogInput::Abort),
            Self::Wait => Some(MeerkatMachineCatalogInput::Wait),
            Self::Ingest => Some(MeerkatMachineCatalogInput::Ingest),
            Self::PublishEvent => Some(MeerkatMachineCatalogInput::PublishEvent),
            Self::Retire => Some(MeerkatMachineCatalogInput::Retire),
            Self::Recycle => Some(MeerkatMachineCatalogInput::Recycle),
            Self::Reset => Some(MeerkatMachineCatalogInput::Reset),
            Self::Recover => Some(MeerkatMachineCatalogInput::Recover),
            Self::Destroy => Some(MeerkatMachineCatalogInput::Destroy),
            Self::RuntimeState => Some(MeerkatMachineCatalogInput::RuntimeState),
            Self::AdmitModelRoutingAssistantTurn => {
                Some(MeerkatMachineCatalogInput::AdmitModelRoutingAssistantTurn)
            }
            // Handoff realization drives several catalog inputs as one
            // sequence, so it is not itself a single catalog input.
            Self::RealizeCommittedModelRoutingHandoff => None,
            Self::BeginImageOperation => Some(MeerkatMachineCatalogInput::BeginImageOperation),
            Self::DenyImageOperationPlan => {
                Some(MeerkatMachineCatalogInput::DenyImageOperationPlan)
            }
            Self::ActivateImageOperationOverride => {
                Some(MeerkatMachineCatalogInput::ActivateImageOperationOverride)
            }
            Self::ClassifyImageOperationTerminal => {
                Some(MeerkatMachineCatalogInput::ClassifyImageOperationTerminal)
            }
            Self::CompleteImageOperation => {
                Some(MeerkatMachineCatalogInput::CompleteImageOperation)
            }
            Self::RestoreImageOperationOverride => {
                Some(MeerkatMachineCatalogInput::RestoreImageOperationOverride)
            }
            Self::LoadBoundaryReceipt => Some(MeerkatMachineCatalogInput::LoadBoundaryReceipt),
            Self::AcceptWithCompletion => Some(MeerkatMachineCatalogInput::AcceptWithCompletion),
            Self::AcceptWithoutWake => Some(MeerkatMachineCatalogInput::AcceptWithoutWake),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeerkatMachineShellMechanicReason {
    ModelRoutingShellConfiguration,
    TurnControlOverlayRequest,
    RealtimeTransportObservation,
    SessionModelRoutingObservation,
    LocalSessionBindingBootstrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeerkatMachineCommandClassificationRecord {
    pub command: MeerkatMachineCommandVariant,
    pub classification: MeerkatMachineCommandClassification,
}

#[doc(hidden)]
#[must_use]
pub fn canonical_meerkat_machine_command_classifications()
-> Vec<MeerkatMachineCommandClassificationRecord> {
    MeerkatMachineCommand::command_variant_manifest()
        .iter()
        .copied()
        .map(|variant| MeerkatMachineCommandClassificationRecord {
            command: variant,
            classification: meerkat_machine_command_classification(variant),
        })
        .collect()
}

const fn meerkat_machine_command_classification(
    variant: MeerkatMachineCommandVariant,
) -> MeerkatMachineCommandClassification {
    match variant {
        MeerkatMachineCommandVariant::ConfigureModelRoutingBaseline => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::SetModelRoutingBaseline,
            )
        }
        MeerkatMachineCommandVariant::RequestSwitchTurn => {
            MeerkatMachineCommandClassification::CatalogInputs(&[
                MeerkatMachineCatalogInput::RequestFiniteSwitchTurn,
                MeerkatMachineCatalogInput::RequestUntilChangedSwitchTurn,
            ])
        }
        MeerkatMachineCommandVariant::ResolvedSessionLlmCapabilities => {
            MeerkatMachineCommandClassification::ShellMechanic(
                MeerkatMachineShellMechanicReason::SessionModelRoutingObservation,
            )
        }
        MeerkatMachineCommandVariant::SessionModelRoutingStatus => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::ModelRoutingStatus,
            )
        }
        MeerkatMachineCommandVariant::PrepareLocalSessionBindings => {
            MeerkatMachineCommandClassification::ShellMechanic(
                MeerkatMachineShellMechanicReason::LocalSessionBindingBootstrap,
            )
        }
        MeerkatMachineCommandVariant::RegisterSession => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::RegisterSession,
            )
        }
        MeerkatMachineCommandVariant::UnregisterSession => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::UnregisterSession,
            )
        }
        MeerkatMachineCommandVariant::EnsureSessionWithExecutor => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::EnsureSessionWithExecutor,
            )
        }
        MeerkatMachineCommandVariant::SetSilentIntents => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::SetSilentIntents,
            )
        }
        MeerkatMachineCommandVariant::CancelAfterBoundary => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::CancelAfterBoundary,
            )
        }
        MeerkatMachineCommandVariant::StopRuntimeExecutor => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::StopRuntimeExecutor,
            )
        }
        MeerkatMachineCommandVariant::StopRuntimeExecutorUntilTerminal => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::StopRuntimeExecutor,
            )
        }
        MeerkatMachineCommandVariant::ContainsSession => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::ContainsSession,
            )
        }
        MeerkatMachineCommandVariant::SessionHasExecutor => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::SessionHasExecutor,
            )
        }
        MeerkatMachineCommandVariant::SessionHasComms => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::SessionHasComms,
            )
        }
        MeerkatMachineCommandVariant::OpsLifecycleRegistry => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::OpsLifecycleRegistry,
            )
        }
        MeerkatMachineCommandVariant::PrepareBindings => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::PrepareBindings,
            )
        }
        MeerkatMachineCommandVariant::InputState => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::InputState,
            )
        }
        // Same machine-owned read route as `InputState`: the idempotency
        // key resolves through the generated admission map, then the stored
        // input state is read identically.
        MeerkatMachineCommandVariant::InputStateByIdempotencyKey
        | MeerkatMachineCommandVariant::DurableInputStateByIdempotencyKey => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::InputState,
            )
        }
        // Terminal-status reads evaluate the same DSL-owned seed facts as
        // `InputState` (live snapshot for registered sessions, durable store
        // witnesses otherwise) — same machine-owned read route.
        MeerkatMachineCommandVariant::InteractionTerminalStatus
        | MeerkatMachineCommandVariant::RunTerminalStatus => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::InputState,
            )
        }
        MeerkatMachineCommandVariant::ListActiveInputs
        | MeerkatMachineCommandVariant::ListSessionInputs => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::ListActiveInputs,
            )
        }
        MeerkatMachineCommandVariant::ReconfigureSessionLlmIdentity => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::ReconfigureSessionLlmIdentity,
            )
        }
        MeerkatMachineCommandVariant::StagePersistentFilter => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::StagePersistentFilter,
            )
        }
        MeerkatMachineCommandVariant::RequestDeferredTools => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::RequestDeferredTools,
            )
        }
        MeerkatMachineCommandVariant::PublishCommittedVisibleSet => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::PublishCommittedVisibleSet,
            )
        }
        MeerkatMachineCommandVariant::SetPeerIngressContext => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::SetPeerIngressContext,
            )
        }
        MeerkatMachineCommandVariant::NotifyDrainExited => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::NotifyDrainExited,
            )
        }
        MeerkatMachineCommandVariant::AbortAll => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::AbortAll)
        }
        MeerkatMachineCommandVariant::Abort => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::Abort)
        }
        MeerkatMachineCommandVariant::Wait => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::Wait)
        }
        MeerkatMachineCommandVariant::Ingest => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::Ingest)
        }
        MeerkatMachineCommandVariant::PublishEvent => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::PublishEvent,
            )
        }
        MeerkatMachineCommandVariant::Retire => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::Retire)
        }
        MeerkatMachineCommandVariant::Recycle => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::Recycle)
        }
        MeerkatMachineCommandVariant::Reset => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::Reset)
        }
        MeerkatMachineCommandVariant::Recover => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::Recover)
        }
        MeerkatMachineCommandVariant::Destroy => {
            MeerkatMachineCommandClassification::CatalogInput(MeerkatMachineCatalogInput::Destroy)
        }
        MeerkatMachineCommandVariant::RuntimeState => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::RuntimeState,
            )
        }
        MeerkatMachineCommandVariant::AdmitModelRoutingAssistantTurn => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::AdmitModelRoutingAssistantTurn,
            )
        }
        // Realization drives the whole committed-handoff lifecycle plus the
        // until-changed switch chain it applies, so it classifies to every
        // catalog input it can reach — including the denial arm, which is the
        // terminal outcome when the switch itself is refused.
        MeerkatMachineCommandVariant::RealizeCommittedModelRoutingHandoff => {
            MeerkatMachineCommandClassification::CatalogInputs(&[
                MeerkatMachineCatalogInput::ImportCommittedModelRoutingHandoff,
                MeerkatMachineCatalogInput::ClaimModelRoutingHandoff,
                MeerkatMachineCatalogInput::RealizeModelRoutingHandoff,
                MeerkatMachineCatalogInput::DenyModelRoutingHandoff,
                MeerkatMachineCatalogInput::RequestUntilChangedSwitchTurn,
                MeerkatMachineCatalogInput::SetModelRoutingBaseline,
            ])
        }
        MeerkatMachineCommandVariant::BeginImageOperation => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::BeginImageOperation,
            )
        }
        MeerkatMachineCommandVariant::DenyImageOperationPlan => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::DenyImageOperationPlan,
            )
        }
        MeerkatMachineCommandVariant::ActivateImageOperationOverride => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::ActivateImageOperationOverride,
            )
        }
        MeerkatMachineCommandVariant::ClassifyImageOperationTerminal => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::ClassifyImageOperationTerminal,
            )
        }
        MeerkatMachineCommandVariant::CompleteImageOperation => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::CompleteImageOperation,
            )
        }
        MeerkatMachineCommandVariant::RestoreImageOperationOverride => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::RestoreImageOperationOverride,
            )
        }
        MeerkatMachineCommandVariant::LoadBoundaryReceipt => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::LoadBoundaryReceipt,
            )
        }
        MeerkatMachineCommandVariant::AcceptWithCompletion => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::AcceptWithCompletion,
            )
        }
        MeerkatMachineCommandVariant::AcceptWithoutWake => {
            MeerkatMachineCommandClassification::CatalogInput(
                MeerkatMachineCatalogInput::AcceptWithoutWake,
            )
        }
    }
}

/// Snapshot of completion waiters registered for one input.
///
/// This is a supporting-carrier view, not canonical semantic truth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeerkatCompletionWaiterSnapshot {
    pub input_id: InputId,
    pub waiter_count: usize,
}

/// Snapshot of the runtime completion waiter carrier.
///
/// Completion waiters are supporting carrier state rather than primary
/// authority, but they remain useful for diagnostics and recovery inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeerkatCompletionWaitersSnapshot {
    pub input_count: usize,
    pub waiter_count: usize,
    pub waiting_inputs: Vec<MeerkatCompletionWaiterSnapshot>,
}

/// Runtime driver flavor for a registered Meerkat session entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeerkatDriverKind {
    Ephemeral,
    Persistent,
}

/// Snapshot of the hidden runtime epoch cursor state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeerkatCursorSnapshot {
    pub agent_applied_cursor: u64,
    pub runtime_observed_seq: u64,
    pub runtime_last_injected_seq: u64,
}

/// Snapshot of the hidden runtime binding for one Meerkat session.
#[derive(Debug, Clone)]
pub struct MeerkatBindingSnapshot {
    pub session_id: SessionId,
    pub runtime_id: LogicalRuntimeId,
    pub driver_kind: MeerkatDriverKind,
    pub driver_present: bool,
    pub completions_present: bool,
    pub ops_registry_present: bool,
    pub epoch_id: RuntimeEpochId,
    pub cursor_state: MeerkatCursorSnapshot,
}

/// Snapshot of runtime control-plane truth for one session.
#[derive(Debug, Clone)]
pub struct MeerkatControlSnapshot {
    pub phase: RuntimeState,
    pub current_run_id: Option<RunId>,
    pub pre_run_phase: Option<RuntimeState>,
}

/// Snapshot of one admitted runtime input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeerkatAdmittedInputSnapshot {
    pub input_id: InputId,
    pub content_shape: Option<ContentShape>,
    pub request_id: Option<RequestId>,
    pub reservation_key: Option<ReservationKey>,
    pub handling_mode: Option<HandlingMode>,
    /// #338: machine-owned per-input live-interrupt verdict, carried from the
    /// admission `RuntimeInputSemantics`. The live-projection consumer reads
    /// this typed fact instead of re-scanning `handling_mode == Steer`.
    pub live_interrupt_required: bool,
    pub lifecycle: Option<InputLifecycleState>,
    pub terminal_outcome: Option<InputTerminalOutcome>,
    pub last_run_id: Option<RunId>,
    pub last_boundary_sequence: Option<u64>,
    pub is_prompt: bool,
}

/// Snapshot of runtime ingress truth for one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeerkatInputsSnapshot {
    pub admission_order: Vec<MeerkatAdmittedInputSnapshot>,
    pub queue: Vec<InputId>,
    pub steer_queue: Vec<InputId>,
    pub current_run_id: Option<RunId>,
    pub current_run_contributors: Vec<InputId>,
    pub post_admission_signal: String,
    pub silent_intent_overrides: Vec<String>,
}

/// Lightweight lifecycle snapshot used by archive/retire cleanup.
///
/// This intentionally avoids the heavier diagnostic regions that are not
/// needed for archive decisions. Control and input fields still come from the
/// generated runtime authority/driver projections.
#[derive(Debug, Clone)]
pub struct MeerkatArchiveSnapshot {
    pub control: MeerkatControlSnapshot,
    pub queue: Vec<InputId>,
    pub steer_queue: Vec<InputId>,
    pub completion_waiters: MeerkatCompletionWaitersSnapshot,
}

/// Snapshot of the canonical input-ledger carrier for one session.
///
/// These counts sit below the top-level Meerkat phase machine, but they drive
/// the exact values returned by control-plane reports such as
/// `DestroyReport.inputs_abandoned`.
#[derive(Debug, Clone)]
pub struct MeerkatLedgerSnapshot {
    pub input_count: usize,
    pub non_terminal_count: usize,
    pub accepted_count: usize,
    pub queued_count: usize,
    pub staged_count: usize,
    pub applied_count: usize,
    pub applied_pending_consumption_count: usize,
    pub consumed_count: usize,
    pub superseded_count: usize,
    pub coalesced_count: usize,
    pub abandoned_count: usize,
}

/// Snapshot of runtime-owned async operation truth for one session.
#[derive(Debug, Clone)]
pub struct MeerkatOpsSnapshot {
    pub operation_count: usize,
    pub active_count: usize,
    pub wait_request_id: Option<WaitRequestId>,
    pub pending_wait_present: bool,
    pub pending_wait_request_id: Option<WaitRequestId>,
    pub wait_operation_ids: Vec<OperationId>,
    pub operations: Vec<OperationLifecycleSnapshot>,
}

/// Diagnostic comms-drain projection for one session.
///
/// `phase` and `mode` are read from generated MeerkatMachine authority; the
/// handle flag is shell task mechanics only.
#[derive(Debug, Clone)]
pub struct MeerkatDrainSnapshot {
    pub slot_present: bool,
    pub phase: Option<CommsDrainPhase>,
    pub mode: Option<CommsDrainMode>,
    pub handle_present: bool,
}

/// Schema-aligned projection of the Meerkat formal state derived from the
/// live runtime.
///
/// This stays diagnostic and intentionally stringifies field values so the
/// parity harness can compare full field vectors even where the runtime does
/// not expose a first-class Rust type for every formal field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeerkatFormalStateProjection {
    /// Formal fields that have a live runtime-backed projection today.
    pub available_fields: BTreeMap<String, String>,
    /// Formal fields that still have no canonical runtime source.
    pub unavailable_fields: Vec<String>,
}

/// Diagnostic snapshot of the current Meerkat runtime spine.
///
/// This is an observational scaffold over the existing runtime-owned Meerkat
/// regions. It is intentionally not the final MeerkatMachine reducer.
#[derive(Debug, Clone)]
pub struct MeerkatMachineSpineSnapshot {
    pub binding: MeerkatBindingSnapshot,
    pub control: MeerkatControlSnapshot,
    pub inputs: MeerkatInputsSnapshot,
    pub ledger: MeerkatLedgerSnapshot,
    pub completion_waiters: MeerkatCompletionWaitersSnapshot,
    pub ops: MeerkatOpsSnapshot,
    pub drain: MeerkatDrainSnapshot,
    pub formal_state: MeerkatFormalStateProjection,
}

impl MeerkatMachineSpineSnapshot {
    /// Validate TLA+ structural invariants against the current spine snapshot.
    ///
    /// Returns `Ok(())` if all invariants hold, or `Err(violations)` with a
    /// list of human-readable violation descriptions. This is release-mode
    /// validation — not `debug_assert`.
    pub fn validate_spine_invariants(&self) -> Result<(), Vec<String>> {
        let mut violations = Vec::new();

        // --- Control/binding invariants ---

        // RunningHasActiveRunInvariant: Running => HasActiveRun
        if self.control.phase == RuntimeState::Running && self.control.current_run_id.is_none() {
            violations
                .push("RunningHasActiveRunInvariant: phase is Running but no active run_id".into());
        }

        // ActiveRunPhaseInvariant: HasActiveRun => phase in {Running, Retired}
        if self.control.current_run_id.is_some()
            && !matches!(
                self.control.phase,
                RuntimeState::Running | RuntimeState::Retired
            )
        {
            violations.push(format!(
                "ActiveRunPhaseInvariant: active run_id present but phase is {:?}",
                self.control.phase
            ));
        }

        // DestroyedShapeInvariant: Destroyed => empty queues, no waiting inputs
        if self.control.phase == RuntimeState::Destroyed {
            if !self.inputs.queue.is_empty() {
                violations.push("DestroyedShapeInvariant: Destroyed but queue is non-empty".into());
            }
            if !self.inputs.steer_queue.is_empty() {
                violations
                    .push("DestroyedShapeInvariant: Destroyed but steer_queue is non-empty".into());
            }
            if self.completion_waiters.input_count > 0 {
                violations.push(
                    "DestroyedShapeInvariant: Destroyed but completion waiters remain".into(),
                );
            }
        }

        // --- Input invariants ---

        // QueueSteerDisjointInvariant
        let queue_set: std::collections::HashSet<_> = self.inputs.queue.iter().collect();
        let steer_set: std::collections::HashSet<_> = self.inputs.steer_queue.iter().collect();
        if !queue_set.is_disjoint(&steer_set) {
            violations
                .push("QueueSteerDisjointInvariant: queue and steer_queue share entries".into());
        }

        // QueueHandlingInvariant: all queue entries must have handling_mode=Queue, lifecycle=Queued
        for qid in &self.inputs.queue {
            if let Some(snap) = self
                .inputs
                .admission_order
                .iter()
                .find(|a| &a.input_id == qid)
            {
                if snap.handling_mode != Some(HandlingMode::Queue) {
                    violations.push(format!(
                        "QueueHandlingInvariant: queue entry {qid} has handling_mode {:?}",
                        snap.handling_mode
                    ));
                }
                if snap.lifecycle != Some(InputLifecycleState::Queued) {
                    violations.push(format!(
                        "QueueHandlingInvariant: queue entry {qid} has lifecycle {:?}",
                        snap.lifecycle
                    ));
                }
            }
        }

        // SteerHandlingInvariant: all steer_queue entries must have handling_mode=Steer, lifecycle=Queued
        for sid in &self.inputs.steer_queue {
            if let Some(snap) = self
                .inputs
                .admission_order
                .iter()
                .find(|a| &a.input_id == sid)
            {
                if snap.handling_mode != Some(HandlingMode::Steer) {
                    violations.push(format!(
                        "SteerHandlingInvariant: steer_queue entry {sid} has handling_mode {:?}",
                        snap.handling_mode
                    ));
                }
                if snap.lifecycle != Some(InputLifecycleState::Queued) {
                    violations.push(format!(
                        "SteerHandlingInvariant: steer_queue entry {sid} has lifecycle {:?}",
                        snap.lifecycle
                    ));
                }
            }
        }

        // ContributorLifecycleInvariant: all current_run_contributors must
        // still belong to the active run lifecycle slice.
        for cid in &self.inputs.current_run_contributors {
            if let Some(snap) = self
                .inputs
                .admission_order
                .iter()
                .find(|a| &a.input_id == cid)
                && !matches!(
                    snap.lifecycle,
                    Some(
                        InputLifecycleState::Staged
                            | InputLifecycleState::Applied
                            | InputLifecycleState::AppliedPendingConsumption
                    )
                )
            {
                violations.push(format!(
                    "ContributorLifecycleInvariant: contributor {cid} has lifecycle {:?}",
                    snap.lifecycle
                ));
            }
        }

        // TerminalInputsNotQueuedInvariant: terminal inputs must not be in queue or steer_queue
        for snap in &self.inputs.admission_order {
            if snap.terminal_outcome.is_some() {
                if queue_set.contains(&snap.input_id) {
                    violations.push(format!(
                        "TerminalInputsNotQueuedInvariant: terminal input {} in queue",
                        snap.input_id
                    ));
                }
                if steer_set.contains(&snap.input_id) {
                    violations.push(format!(
                        "TerminalInputsNotQueuedInvariant: terminal input {} in steer_queue",
                        snap.input_id
                    ));
                }
            }
        }

        // CurrentRunContributorsInvariant: HasActiveRun => contributors non-empty
        if self.control.current_run_id.is_some() && self.inputs.current_run_contributors.is_empty()
        {
            violations
                .push("CurrentRunContributorsInvariant: active run but no contributors".into());
        }

        // ContributorRunIdentityInvariant: when control owns an active run,
        // every current contributor must point at that same run in the
        // ingress bookkeeping.
        if let Some(control_run_id) = &self.control.current_run_id {
            for cid in &self.inputs.current_run_contributors {
                if let Some(snap) = self
                    .inputs
                    .admission_order
                    .iter()
                    .find(|a| &a.input_id == cid)
                    && snap.last_run_id.as_ref() != Some(control_run_id)
                {
                    violations.push(format!(
                        "ContributorRunIdentityInvariant: contributor {cid} has last_run_id {:?}, expected {:?}",
                        snap.last_run_id, control_run_id
                    ));
                }
            }
        }

        // --- Ops invariants ---

        // WaitAllAlignmentInvariant
        let wait_active = self.ops.wait_request_id.is_some();
        if wait_active && self.ops.wait_operation_ids.is_empty() {
            violations
                .push("WaitAllAlignmentInvariant: wait_active but no wait_operation_ids".into());
        }
        if !wait_active && !self.ops.wait_operation_ids.is_empty() {
            violations.push(
                "WaitAllAlignmentInvariant: wait_operation_ids present but no wait_request_id"
                    .into(),
            );
        }

        // --- Drain invariants ---

        // DrainModeInvariant: drain.phase != Inactive => mode is set and not Disabled
        if let Some(phase) = self.drain.phase
            && phase != CommsDrainPhase::Inactive
            && self.drain.mode.is_none()
        {
            violations.push("DrainModeInvariant: drain.phase is active but mode is None".into());
        }

        if violations.is_empty() {
            Ok(())
        } else {
            Err(violations)
        }
    }
}
