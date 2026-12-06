//! Surface-agnostic LLM hot-swap support.
//!
//! Hosts the [`SessionRuntimeLlmReconfigureHost`] struct + its
//! [`SessionLlmReconfigureHost`] implementation. The generated runtime
//! adapter owns the hot-swap transition for idle, attached, and running
//! sessions. The cross-surface
//! `meerkat-rpc::SessionRuntime::hot_swap_llm_client` thin wrapper stays
//! in `meerkat-rpc` because it adapts the RPC `TurnOverrides` struct onto
//! [`SessionLlmReconfigureRequest`] and translates the `RuntimeDriverError`
//! into `RpcError`; this module is the surface-agnostic core it
//! delegates to.

#![cfg(all(feature = "session-store", not(target_arch = "wasm32")))]

use std::sync::Arc;

use crate::LlmClient;
use meerkat_core::error::AgentError;
use meerkat_core::handles::GeneratedAuthLeaseHandle;
use meerkat_core::lifecycle::run_primitive::TurnMetadataOverride;
use meerkat_core::service::SessionError;
use meerkat_core::types::SessionId;
use meerkat_core::{
    AgentLlmClient, AgentLlmClientDecorator, Config, ConfigRuntime, ModelRegistry,
    SessionLlmIdentity, SessionToolVisibilityState,
};
use meerkat_runtime::{
    HydratedSessionLlmState, ResolvedSessionLlmReconfigure, RuntimeDriverError,
    SessionLlmCapabilitySurface, SessionLlmCapabilitySurfaceStatus, SessionLlmReconfigureHost,
    SessionLlmReconfigureRequest, TargetSessionLlmInspection,
};
use meerkat_session::{EphemeralSessionService, PersistentSessionService};

use crate::StagedSessionRegistry;
use crate::factory::{AgentFactory, LlmCredentialSelection};
use crate::service_factory::FactoryAgentBuilder;
use crate::session_runtime::recovery::parse_provider_override;

/// Convert a session-service error into the runtime-driver error shape
/// expected by [`SessionLlmReconfigureHost`] callers.
pub fn session_error_to_runtime_driver(err: SessionError) -> RuntimeDriverError {
    match err {
        SessionError::NotFound { .. } => RuntimeDriverError::NotReady {
            state: meerkat_runtime::RuntimeState::Destroyed,
        },
        other => RuntimeDriverError::Internal(other.to_string()),
    }
}

/// Convert an error from READING a session's live state for reconfiguration.
///
/// The read runs after the live session was synchronized from durable
/// authority, on a session whose runtime is registered, so `NotFound` here
/// means the session has no live actor to reconfigure (for example a stale
/// actor that could not be synchronized was discarded). It is not a destroyed
/// runtime, which the generic mapping would report.
fn live_session_read_error_to_runtime_driver(
    session_id: &SessionId,
    err: SessionError,
) -> RuntimeDriverError {
    match err {
        SessionError::NotFound { .. } => RuntimeDriverError::Internal(format!(
            "session {session_id} has no live session actor to reconfigure"
        )),
        other => session_error_to_runtime_driver(other),
    }
}

/// Convert a runtime-driver error back into a session-service error. A
/// reconfiguration refused for its `reasoning_effort` level keeps its typed
/// refusal (the session error a refused build has), and one whose client
/// build provider authentication prevented keeps its typed failure.
pub fn runtime_driver_error_to_session_error(err: RuntimeDriverError) -> SessionError {
    if let Some(refused) = err.reasoning_effort_refused_session_error() {
        return refused;
    }
    if let Some(auth) = err.provider_auth_session_error() {
        return auth;
    }
    SessionError::Agent(AgentError::InternalError(err.to_string()))
}

/// Resolve a model profile into the typed capability surface a session
/// LLM identity carries through reconfigurations.
pub fn profile_to_capability_surface(
    profile: &meerkat_core::model_profile::ModelProfile,
) -> SessionLlmCapabilitySurface {
    SessionLlmCapabilitySurface {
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

/// Validate that the registered model entry for `(provider, model)` is
/// consistent with the request override; returns a human-readable
/// rejection reason on mismatch.
pub fn registered_model_provider_mismatch_reason(
    registry: &ModelRegistry,
    provider: meerkat_core::Provider,
    model: &str,
) -> Option<String> {
    registry.provider_override_mismatch_reason(provider, model)
}

/// Adapt the runtime request's wire-facing provider string onto the core-owned
/// session identity resolver. Model/provider ownership, self-hosted alias
/// resolution, metadata tri-state, and stale-auth clearing remain singular in
/// `meerkat_core::resolve_session_llm_identity_override`.
fn resolve_reconfigure_target_llm_identity(
    registry: &ModelRegistry,
    current: &SessionLlmIdentity,
    request: &SessionLlmReconfigureRequest,
) -> Result<SessionLlmIdentity, RuntimeDriverError> {
    let provider = request
        .provider
        .as_deref()
        .map(parse_provider_override)
        .transpose()
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

    meerkat_core::resolve_session_llm_identity_override(
        current,
        registry,
        meerkat_core::SessionLlmIdentityOverride {
            model: request.model.as_deref(),
            provider,
            self_hosted_server_id: request.self_hosted_server_id.as_deref(),
            provider_params: request
                .provider_params
                .as_ref()
                .map(TurnMetadataOverride::as_ref),
            reasoning_effort: request.reasoning_effort.clone(),
            auth_binding: request
                .auth_binding
                .as_ref()
                .map(TurnMetadataOverride::as_ref),
        },
    )
    .map_err(|error| RuntimeDriverError::ValidationFailed {
        reason: error.to_string(),
    })
}

fn preserve_credential_account_affinity(
    config: &Config,
    current: &SessionLlmIdentity,
    request: &SessionLlmReconfigureRequest,
    target: &mut SessionLlmIdentity,
) -> Result<(), RuntimeDriverError> {
    if request.auth_binding.is_some()
        || target.auth_binding.is_some()
        || target.provider == current.provider
    {
        return Ok(());
    }
    // The one account-affinity rule a resumed build and the member-host
    // preflight apply too.
    if let Some(route) =
        AgentFactory::credential_account_route_for_provider_switch(config, current, target.provider)
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: match error {
                    crate::FactoryError::ConnectionTarget(source) => source.to_string(),
                    other => other.to_string(),
                },
            })?
    {
        target.auth_binding = Some(route);
    }
    Ok(())
}

/// Resolve a model-only switch target through the canonical seams.
///
/// Model-only is the whole point: provider, provider parameters, and
/// credentials come from the session's current identity plus the existing
/// account-affinity rule, never from the caller. That is what makes it safe to
/// let a model name a target — it can move within what the session was already
/// entitled to, and nowhere else.
pub(crate) fn resolve_model_only_reconfigure_target_identity(
    config: &Config,
    registry: &ModelRegistry,
    current: &SessionLlmIdentity,
    target_model: &str,
) -> Result<SessionLlmIdentity, RuntimeDriverError> {
    let request = SessionLlmReconfigureRequest {
        model: Some(target_model.to_string()),
        provider: None,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: None,
        reasoning_effort: None,
    };
    let mut target = resolve_reconfigure_target_llm_identity(registry, current, &request)?;
    preserve_credential_account_affinity(config, current, &request, &mut target)?;
    Ok(target)
}

/// Live-session operations required by the runtime-owned LLM reconfigure
/// transaction.
///
/// Keeping this as a surface-agnostic service capability lets embedded hosts
/// install the same canonical reconfigure host for persistent and ephemeral
/// session services. Persistence remains owned by the concrete service:
/// persistent sessions checkpoint the new identity, while ephemeral sessions
/// intentionally complete that phase as a no-op.
#[async_trait::async_trait]
pub trait SessionRuntimeLlmReconfigureService: Send + Sync {
    /// Acquire the stable outer boundary that serializes live identity changes
    /// with runtime-turn finalization for this exact session.
    async fn acquire_runtime_turn_finalization_guard(
        &self,
        session_id: &SessionId,
    ) -> Result<Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>, SessionError>;

    /// Bring the live session to durable authority before its live state is
    /// read for a reconfiguration, exactly as a runtime turn does on entry.
    /// After a stopped or errored turn the live actor trails durable authority
    /// (no boundary was committed) until resynced; reading it first would see
    /// no authoritative live session. Required: a forwarding service that
    /// skipped it would fail every identity change that follows such a turn.
    /// Services with no durable authority implement it as a no-op.
    async fn synchronize_live_session_from_durable_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError>;

    async fn live_llm_identity(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionLlmIdentity, SessionError>;

    /// Whether the live ordered transcript contains typed instruction
    /// activation rows whose placement the target model must preserve.
    async fn live_session_has_instruction_activations(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError>;

    /// Where the live ordered transcript holds the operator-instruction entry
    /// rows the session wrote itself
    /// ([`meerkat_core::Session::own_operator_instruction_entry_placement`]):
    /// every request carries them there, so a target must carry them there
    /// ([`meerkat_core::InstructionEntryPlacement::refusal`]).
    async fn live_session_own_operator_instruction_entry_placement(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::InstructionEntryPlacement, SessionError>;

    /// Return the exact realm that owned the live session's initial build.
    ///
    /// Hot-swap credential resolution must begin from this per-session realm,
    /// not from the service-wide config head, because one runtime can host
    /// sessions (notably mob members) from several child realms.
    async fn live_realm_id(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::RealmId>, SessionError>;

    /// The same realm, read from the session's committed document without
    /// asking the live session: `Some(realm)` is what that document records
    /// (a session's realm is fixed by its first build), and `None` says
    /// there is no committed document to read. The read neither waits for a
    /// running turn nor depends on what that turn has not committed yet, so
    /// a request can be judged while a turn runs. A service that keeps no
    /// committed document answers `None`.
    async fn committed_realm_id(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<Option<meerkat_core::RealmId>>, SessionError> {
        Ok(None)
    }

    async fn live_tool_visibility_state(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<SessionToolVisibilityState>, SessionError>;

    async fn live_web_search_override(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::ToolCategoryOverride, SessionError>;

    async fn live_tool_scope_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::ToolScopeSnapshot>, SessionError>;

    async fn apply_live_llm_identity_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
        client: Arc<dyn AgentLlmClient>,
        identity: SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), SessionError>;

    async fn apply_live_tool_visibility_state_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
        state: Option<SessionToolVisibilityState>,
    ) -> Result<(), SessionError>;

    async fn persist_live_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError>;

    async fn discard_live_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError>;

    /// Read the committed model-routing handoff log from the live session.
    async fn live_model_routing_control_history(
        &self,
        session_id: &SessionId,
    ) -> Result<
        meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
        SessionError,
    >;

    /// Append one resolution to that log and durably commit it as ONE guarded
    /// operation.
    ///
    /// Deliberately not `append` + `persist`: those interleave, and a failure
    /// between them leaves the live session reporting a resolution the durable
    /// log never received. Implementations must leave nothing settled in live
    /// state that is not on disk.
    ///
    /// Takes `Arc<Self>` so an implementation can move the transaction into a
    /// task it owns. Cancelling the caller must not be able to tear the pair in
    /// half, and an implementation cannot offer that if the only handle it has
    /// is borrowed from the caller's frame.
    async fn commit_model_routing_control_record_durable_first(
        self: Arc<Self>,
        session_id: &SessionId,
        record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
    ) -> Result<(), SessionError>;
}

async fn preferred_hot_swap_realm(
    service: &dyn SessionRuntimeLlmReconfigureService,
    session_id: &SessionId,
    fallback_realm: Option<meerkat_core::RealmId>,
) -> Result<Option<meerkat_core::RealmId>, RuntimeDriverError> {
    Ok(service
        .live_realm_id(session_id)
        .await
        .map_err(session_error_to_runtime_driver)?
        .or(fallback_realm))
}

/// The realm a request is judged in before it is admitted: the session's
/// own, read from its committed document, so the judgement neither waits for
/// a running turn nor fails on what that turn has not committed. A session
/// with no committed document is read live, as a reconfiguration reads it.
/// `None` says neither read has the session's realm (no committed document,
/// and no live session that answers for itself): such a request is not
/// judged before its admission, and the turn's own start judges it.
async fn preferred_judge_realm(
    service: &dyn SessionRuntimeLlmReconfigureService,
    session_id: &SessionId,
    fallback_realm: Option<meerkat_core::RealmId>,
) -> Result<Option<Option<meerkat_core::RealmId>>, RuntimeDriverError> {
    if let Some(realm) = service
        .committed_realm_id(session_id)
        .await
        .map_err(session_error_to_runtime_driver)?
    {
        return Ok(Some(realm.or(fallback_realm)));
    }
    match service.live_realm_id(session_id).await {
        Ok(realm) => Ok(Some(realm.or(fallback_realm))),
        Err(SessionError::NotFound { .. }) => Ok(None),
        Err(error) => Err(session_error_to_runtime_driver(error)),
    }
}

#[async_trait::async_trait]
impl SessionRuntimeLlmReconfigureService for PersistentSessionService<FactoryAgentBuilder> {
    async fn synchronize_live_session_from_durable_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        PersistentSessionService::<FactoryAgentBuilder>::synchronize_live_session_for_runtime_turn(
            self, session_id,
        )
        .await
        .map(|_discarded| ())
    }

    async fn acquire_runtime_turn_finalization_guard(
        &self,
        session_id: &SessionId,
    ) -> Result<Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>, SessionError>
    {
        Ok(Box::new(
            PersistentSessionService::<FactoryAgentBuilder>::acquire_runtime_turn_finalization_guard(
                self,
                session_id,
            )
            .await,
        ))
    }

    async fn live_llm_identity(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionLlmIdentity, SessionError> {
        self.live_session_llm_identity(session_id).await
    }

    async fn live_session_has_instruction_activations(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        Ok(self
            .export_live_session(session_id)
            .await?
            .messages()
            .iter()
            .any(|message| {
                matches!(
                    message,
                    meerkat_core::Message::System(system)
                        if system.instruction_activation.is_some()
                )
            }))
    }

    async fn live_session_own_operator_instruction_entry_placement(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::InstructionEntryPlacement, SessionError> {
        self.export_live_session(session_id)
            .await?
            .own_operator_instruction_entry_placement()
            .map_err(|error| SessionError::Agent(error.into()))
    }

    async fn live_realm_id(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::RealmId>, SessionError> {
        Ok(self
            .export_live_session(session_id)
            .await?
            .session_metadata()
            .and_then(|metadata| metadata.realm_id))
    }

    async fn committed_realm_id(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Option<meerkat_core::RealmId>>, SessionError> {
        Ok(self
            .load_authoritative_session_metadata(session_id)
            .await?
            .map(|view| view.session_metadata.and_then(|metadata| metadata.realm_id)))
    }

    async fn live_tool_visibility_state(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<SessionToolVisibilityState>, SessionError> {
        self.export_live_session(session_id)
            .await?
            .try_tool_visibility_state()
            .map_err(|error| {
                SessionError::Agent(AgentError::InternalError(format!(
                    "invalid canonical tool visibility state: {error}"
                )))
            })
    }

    async fn live_web_search_override(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::ToolCategoryOverride, SessionError> {
        Ok(self
            .export_live_session(session_id)
            .await?
            .session_metadata()
            .map(|metadata| metadata.tooling.web_search)
            .unwrap_or(meerkat_core::ToolCategoryOverride::Inherit))
    }

    async fn live_tool_scope_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::ToolScopeSnapshot>, SessionError> {
        self.tool_scope_snapshot(session_id).await
    }

    async fn apply_live_llm_identity_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
        client: Arc<dyn AgentLlmClient>,
        identity: SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), SessionError> {
        self.apply_runtime_session_llm_identity_under_runtime_turn_boundary(
            session_id,
            client,
            identity,
            request_policy,
        )
        .await
    }

    async fn apply_live_tool_visibility_state_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
        state: Option<SessionToolVisibilityState>,
    ) -> Result<(), SessionError> {
        self.apply_runtime_session_tool_visibility_state_under_runtime_turn_boundary(
            session_id, state,
        )
        .await
    }

    async fn persist_live_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.persist_live_session_now_under_runtime_turn_boundary(session_id)
            .await
            .map(|_| ())
    }

    async fn discard_live_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.discard_live_session_under_runtime_turn_boundary(session_id)
            .await
    }

    /// Read the committed handoff log, preferring the live actor and falling
    /// back to committed authority when no actor is materialized.
    ///
    /// `export_live_session` reports `SessionError::NotFound` for BOTH "this
    /// session does not exist" and "this session has no live actor right now"
    /// (its `NoLive` / `DurableAuthoritative` arms). Between turns — which is
    /// exactly when the pre-dequeue seam runs — having no live actor is an
    /// ordinary shape: the session may be staged, mid-materialization, or
    /// simply idle with its actor discarded.
    ///
    /// Treating that as a read failure stops the runtime loop; treating it as
    /// an empty log would be worse, because it would silently drop a committed
    /// handoff. So absence of a LIVE actor falls through to the COMMITTED
    /// authority, which is where committed records actually live. Only a
    /// session with no durable body at all yields an empty log, and such a
    /// session has by construction committed nothing.
    ///
    /// The classification matches the structured `NotFound` variant, never
    /// message text, and every other error propagates unchanged.
    async fn live_model_routing_control_history(
        &self,
        session_id: &SessionId,
    ) -> Result<
        meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
        SessionError,
    > {
        // COMMITTED authority first, live only as a fallback.
        //
        // Every caller of this read is a pre-dequeue or realization decision,
        // and those must be made against what is actually on disk. Preferring
        // the live projection would let a terminal that exists live but never
        // committed answer "this request is settled" — and the request would
        // stop being owed with nothing durable behind it. Reading committed
        // authority makes a live-only terminal unobservable to the decision,
        // which is what keeps the debt visible until the commit truly lands.
        //
        // Safe precisely here: this runs between turns, under the held
        // turn-finalization boundary, so no run is mid-flight and committed
        // authority is complete rather than trailing a live session.
        //
        // A run's provisional tail can still stand ahead of the committed
        // snapshot between turns (a session restarted over a round commit, or
        // a run whose tail recovery holds). The committed records are the
        // committed snapshot then, so the read-only observation serves that
        // snapshot instead of refusing with a transcript revision conflict,
        // which would make the runtime loop leave without serving the queued
        // input. It writes nothing and decides nothing about the tail.
        //
        // The live fallback covers the session that has no durable row yet
        // (created, never persisted): committed authority reports nothing, and
        // the live actor is then the only carrier there is.
        let committed = self
            .observe_authoritative_session_body_tolerating_tail(session_id)
            .await?
            .map(|session| session.model_routing_control().clone());
        if let Some(committed) = committed {
            return Ok(committed);
        }
        match self.export_live_session(session_id).await {
            Ok(session) => Ok(session.model_routing_control().clone()),
            Err(SessionError::NotFound { .. }) => Ok(Default::default()),
            Err(error) => Err(error),
        }
    }

    async fn commit_model_routing_control_record_durable_first(
        self: Arc<Self>,
        session_id: &SessionId,
        record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
    ) -> Result<(), SessionError> {
        PersistentSessionService::<FactoryAgentBuilder>::commit_model_routing_control_record_durable_first(
            self, session_id, record,
        )
        .await
    }
}

#[async_trait::async_trait]
impl SessionRuntimeLlmReconfigureService for EphemeralSessionService<FactoryAgentBuilder> {
    async fn synchronize_live_session_from_durable_authority(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), SessionError> {
        // An ephemeral session has no durable authority for its live actor to
        // trail.
        Ok(())
    }

    async fn acquire_runtime_turn_finalization_guard(
        &self,
        session_id: &SessionId,
    ) -> Result<Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>, SessionError>
    {
        Ok(Box::new(
            EphemeralSessionService::<FactoryAgentBuilder>::acquire_runtime_turn_finalization_guard(
                self,
                session_id,
            )
            .await,
        ))
    }

    async fn live_llm_identity(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionLlmIdentity, SessionError> {
        self.live_session_llm_identity(session_id).await
    }

    async fn live_session_has_instruction_activations(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, SessionError> {
        Ok(self
            .export_session(session_id)
            .await?
            .messages()
            .iter()
            .any(|message| {
                matches!(
                    message,
                    meerkat_core::Message::System(system)
                        if system.instruction_activation.is_some()
                )
            }))
    }

    async fn live_session_own_operator_instruction_entry_placement(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::InstructionEntryPlacement, SessionError> {
        self.export_session(session_id)
            .await?
            .own_operator_instruction_entry_placement()
            .map_err(|error| SessionError::Agent(error.into()))
    }

    async fn live_realm_id(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::RealmId>, SessionError> {
        Ok(self
            .export_session(session_id)
            .await?
            .session_metadata()
            .and_then(|metadata| metadata.realm_id))
    }

    async fn live_tool_visibility_state(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<SessionToolVisibilityState>, SessionError> {
        self.export_session(session_id)
            .await?
            .try_tool_visibility_state()
            .map_err(|error| {
                SessionError::Agent(AgentError::InternalError(format!(
                    "invalid canonical tool visibility state: {error}"
                )))
            })
    }

    async fn live_web_search_override(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::ToolCategoryOverride, SessionError> {
        Ok(self
            .export_session(session_id)
            .await?
            .session_metadata()
            .map(|metadata| metadata.tooling.web_search)
            .unwrap_or(meerkat_core::ToolCategoryOverride::Inherit))
    }

    async fn live_tool_scope_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::ToolScopeSnapshot>, SessionError> {
        self.tool_scope_snapshot(session_id).await
    }

    async fn apply_live_llm_identity_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
        client: Arc<dyn AgentLlmClient>,
        identity: SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), SessionError> {
        self.apply_runtime_session_llm_identity_under_runtime_turn_boundary(
            session_id,
            client,
            identity,
            request_policy,
        )
        .await
    }

    async fn apply_live_tool_visibility_state_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
        state: Option<SessionToolVisibilityState>,
    ) -> Result<(), SessionError> {
        self.apply_runtime_session_tool_visibility_state_under_runtime_turn_boundary(
            session_id, state,
        )
        .await
    }

    async fn persist_live_under_runtime_turn_boundary(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), SessionError> {
        Ok(())
    }

    async fn discard_live_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.discard_live_session(session_id).await
    }

    /// Ephemeral sessions have no durable boundary, so no committed cross-run
    /// handoff can exist for them. A structurally absent session therefore owes
    /// nothing, and reporting that as an empty log cannot lose a committed
    /// record — there is no durable carrier one could have been written to.
    /// Every other error still propagates.
    async fn live_model_routing_control_history(
        &self,
        session_id: &SessionId,
    ) -> Result<
        meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
        SessionError,
    > {
        match self.export_session(session_id).await {
            Ok(session) => Ok(session.model_routing_control().clone()),
            Err(SessionError::NotFound { .. }) => Ok(Default::default()),
            Err(error) => Err(error),
        }
    }

    // Ephemeral sessions have no durable boundary, so a committed cross-run
    // handoff can never exist for them and this can never legitimately be
    // reached. Refusing keeps that impossibility loud instead of recording a
    // resolution into state that is about to disappear.
    async fn commit_model_routing_control_record_durable_first(
        self: Arc<Self>,
        _session_id: &SessionId,
        _record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
    ) -> Result<(), SessionError> {
        Err(SessionError::Agent(AgentError::ConfigError(
            "ephemeral sessions cannot durably commit model-routing handoff resolutions"
                .to_string(),
        )))
    }
}

/// Captured construction inputs for installing the canonical runtime LLM
/// reconfigure host after a concrete session service has taken ownership of
/// its [`FactoryAgentBuilder`].
///
/// Embedded hosts create this blueprint immediately before moving the builder
/// into a persistent or ephemeral service, then call [`Self::install`] with
/// that concrete service. This keeps adapter/config/auth wiring in Meerkat
/// instead of duplicating it across Meta and desktop surfaces.
pub struct SessionRuntimeLlmReconfigureHostBlueprint {
    factory: AgentFactory,
    config_store: Arc<dyn meerkat_core::ConfigStore>,
    config_state_path: std::path::PathBuf,
    default_llm_client: Arc<std::sync::RwLock<Option<Arc<dyn LlmClient>>>>,
    agent_llm_client_decorator: Arc<std::sync::RwLock<Option<AgentLlmClientDecorator>>>,
    realm_inheritance: Arc<std::sync::RwLock<Option<crate::RealmInheritance>>>,
}

impl SessionRuntimeLlmReconfigureHostBlueprint {
    pub fn new(
        builder: &FactoryAgentBuilder,
        config_state_path: std::path::PathBuf,
        default_llm_client: Arc<std::sync::RwLock<Option<Arc<dyn LlmClient>>>>,
    ) -> Self {
        Self {
            factory: builder.factory().clone(),
            config_store: builder.runtime_config_store(),
            config_state_path,
            default_llm_client,
            agent_llm_client_decorator: Arc::clone(&builder.default_agent_llm_client_decorator),
            realm_inheritance: Arc::clone(&builder.realm_inheritance),
        }
    }

    fn config_runtime(&self) -> Arc<ConfigRuntime> {
        Arc::new(ConfigRuntime::new(
            Arc::clone(&self.config_store),
            self.config_state_path.clone(),
        ))
    }

    /// Install the canonical reconfigure host of `service` on
    /// `runtime_adapter`.
    ///
    /// The machine holds one host. When one already stands there (a host
    /// process that composes a second service over the bundle of its first),
    /// the hosts of both are kept: each service holds its own live session
    /// actors, and a session's reconfiguration is carried out by the host
    /// whose service holds the session. A host these installs add is kept
    /// only while its service lives; the host that stood on the machine
    /// first leaves when a call finds its service gone. The services
    /// composed over one machine must stand on one persistence bundle, and
    /// a session is taken to be live in one of them at a time.
    ///
    /// These installs wait for one another, so two on one machine lose
    /// neither host. A host set on the machine directly
    /// (`MeerkatMachine::set_session_llm_reconfigure_host`) replaces
    /// whatever stands.
    pub fn install(
        self,
        runtime_adapter: &Arc<meerkat_runtime::MeerkatMachine>,
        service: Arc<dyn SessionRuntimeLlmReconfigureService>,
    ) {
        let config_runtime = self.config_runtime();
        let own = SessionRuntimeLlmReconfigureHost {
            service: Arc::downgrade(&service),
            staged_sessions: Arc::new(StagedSessionRegistry::new()),
            factory: self.factory,
            auth_lease: runtime_adapter.generated_auth_lease_handle(),
            default_llm_client: self.default_llm_client,
            agent_llm_client_decorator: self.agent_llm_client_decorator,
            config_runtime: Arc::new(std::sync::RwLock::new(Some(config_runtime))),
            realm_inheritance: self.realm_inheritance,
        };
        SessionRoutedLlmReconfigureHost::install(runtime_adapter, own);
    }
}

/// Surface-agnostic implementation of [`SessionLlmReconfigureHost`].
///
/// Surfaces construct one of these per-call (RPC, REST, MCP, …) so the
/// generated runtime-adapter reconfigure path can hydrate the live session, resolve target
/// identities, build adapters, and apply the swap without depending on
/// any RPC-specific wire shape.
pub struct SessionRuntimeLlmReconfigureHost {
    /// Live session service. Both persistent and ephemeral embedded runtimes
    /// implement the same reconfigure transaction contract.
    ///
    /// Held weakly: the service owns the runtime machine this host is
    /// installed on, so a strong reference here would keep both alive forever.
    /// A host whose service is gone answers every call with a typed
    /// [`RuntimeDriverError::Destroyed`].
    pub service: std::sync::Weak<dyn SessionRuntimeLlmReconfigureService>,
    /// Staged session registry; consulted when the live session is
    /// missing but a staged identity is available.
    pub staged_sessions: Arc<StagedSessionRegistry>,
    /// Agent factory used to build LLM clients/adapters.
    pub factory: AgentFactory,
    /// Auth lease handle threaded into freshly-built clients.
    pub auth_lease: GeneratedAuthLeaseHandle,
    /// Override LLM client (test injection slot).
    pub default_llm_client: Arc<std::sync::RwLock<Option<Arc<dyn LlmClient>>>>,
    /// Default decorator applied to every freshly-built client.
    pub agent_llm_client_decorator: Arc<std::sync::RwLock<Option<AgentLlmClientDecorator>>>,
    /// Optional config runtime for resolving the model registry.
    pub config_runtime: Arc<std::sync::RwLock<Option<Arc<ConfigRuntime>>>>,
    /// Realm parent-chain inheritance (the same shared slot the builder reads).
    /// When populated, the hot-swap / reconfigure path composes the active realm
    /// chain over the raw head config so an inherited (global-owned) credential
    /// binding and self-hosted/provider capabilities resolve on a model swap —
    /// matching the initial agent build. Empty slot => no composition.
    pub realm_inheritance: Arc<std::sync::RwLock<Option<crate::RealmInheritance>>>,
}

impl SessionRuntimeLlmReconfigureHost {
    /// The live session service, or a typed `Destroyed` once the service (and
    /// with it the surface that owns this runtime) has been dropped.
    fn service(&self) -> Result<Arc<dyn SessionRuntimeLlmReconfigureService>, RuntimeDriverError> {
        self.service.upgrade().ok_or(RuntimeDriverError::Destroyed)
    }

    async fn capability_surface_for_identity(
        &self,
        identity: &SessionLlmIdentity,
    ) -> Result<
        (
            Option<SessionLlmCapabilitySurface>,
            SessionLlmCapabilitySurfaceStatus,
        ),
        RuntimeDriverError,
    > {
        Ok(match self.profile_for_identity(identity).await? {
            Some(profile) => (
                Some(profile_to_capability_surface(&profile)),
                SessionLlmCapabilitySurfaceStatus::Resolved,
            ),
            None => (None, SessionLlmCapabilitySurfaceStatus::Unresolved),
        })
    }

    /// The capability profile of `identity` as its backend serves it
    /// ([`ModelRegistry::profile_for_identity`]).
    async fn profile_for_identity(
        &self,
        identity: &SessionLlmIdentity,
    ) -> Result<Option<meerkat_core::model_profile::ModelProfile>, RuntimeDriverError> {
        let config = self.load_config_for_hot_swap().await?;
        let registry = config
            .model_registry(meerkat_models::canonical())
            .map_err(|e| {
                RuntimeDriverError::Internal(format!("Failed to resolve model registry: {e}"))
            })?;
        Ok(registry.profile_for_identity(&config, identity))
    }

    /// `target_identity` with the capability surface its backend serves.
    async fn resolved_reconfigure_target(
        &self,
        target_identity: SessionLlmIdentity,
    ) -> Result<ResolvedSessionLlmReconfigure, RuntimeDriverError> {
        let profile = self
            .profile_for_identity(&target_identity)
            .await?
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "no capability profile is registered for provider '{}' and model '{}'",
                    target_identity.provider.as_str(),
                    target_identity.model
                ),
            })?;
        Ok(ResolvedSessionLlmReconfigure {
            target_identity,
            target_capability_surface: profile_to_capability_surface(&profile),
        })
    }

    async fn hydrate_staged_session_llm_state(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<HydratedSessionLlmState>, RuntimeDriverError> {
        let Some(current_identity) = self
            .staged_sessions
            .effective_llm_identity(session_id)
            .await
            .map_err(|err| RuntimeDriverError::Internal(err.to_string()))?
        else {
            return Ok(None);
        };
        let (current_capability_surface, capability_surface_status) = self
            .capability_surface_for_identity(&current_identity)
            .await?;
        Ok(Some(HydratedSessionLlmState {
            current_identity,
            current_visibility_state: Default::default(),
            current_capability_surface,
            capability_surface_status,
            base_tool_names: std::collections::BTreeSet::new(),
        }))
    }

    async fn model_registry(&self) -> Result<ModelRegistry, RuntimeDriverError> {
        // Compose the realm chain so an inherited self-hosted/custom model entry
        // (e.g. defined in `global`) is visible to capability resolution on a
        // hot-swap, matching the agent build path.
        let config = self.load_config_for_hot_swap().await?;

        config
            .model_registry(meerkat_models::canonical())
            .map_err(|e| {
                RuntimeDriverError::Internal(format!("Failed to resolve model registry: {e}"))
            })
    }

    /// Build the per-identity LLM adapter used by the hot-swap and live
    /// orchestration flows. Public so surfaces (RPC, REST, …) can call
    /// it directly when they need to materialize an adapter outside the
    /// `SessionLlmReconfigureHost` trait surface.
    pub async fn build_adapter_for_llm_identity(
        &self,
        identity: &SessionLlmIdentity,
    ) -> Result<Arc<dyn AgentLlmClient>, RuntimeDriverError> {
        let preferred_realm = self.inheritance_head_realm();
        self.build_adapter_for_llm_identity_in_realm(identity, preferred_realm.as_ref())
            .await
            .map(|(adapter, _selection)| adapter)
    }

    async fn build_adapter_for_session_llm_identity(
        &self,
        session_id: &SessionId,
        identity: &SessionLlmIdentity,
    ) -> Result<(Arc<dyn AgentLlmClient>, Option<LlmCredentialSelection>), RuntimeDriverError> {
        let preferred_realm = preferred_hot_swap_realm(
            self.service()?.as_ref(),
            session_id,
            self.inheritance_head_realm(),
        )
        .await?;
        self.build_adapter_for_llm_identity_in_realm(identity, preferred_realm.as_ref())
            .await
    }

    fn inheritance_head_realm(&self) -> Option<meerkat_core::RealmId> {
        self.realm_inheritance
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|inheritance| inheritance.head().clone())
    }

    async fn build_adapter_for_llm_identity_in_realm(
        &self,
        identity: &SessionLlmIdentity,
        preferred_realm: Option<&meerkat_core::RealmId>,
    ) -> Result<(Arc<dyn AgentLlmClient>, Option<LlmCredentialSelection>), RuntimeDriverError> {
        self.build_adapter_for_llm_identity_in_realm_with(identity, preferred_realm, None)
            .await
    }

    /// [`Self::build_adapter_for_llm_identity_in_realm`] on a configuration
    /// the caller already read. A caller that also judges the built client
    /// against that configuration's catalog passes it, so the client and the
    /// catalog row come from one read. `None` reads the configuration here,
    /// and only when no client is injected.
    async fn build_adapter_for_llm_identity_in_realm_with(
        &self,
        identity: &SessionLlmIdentity,
        preferred_realm: Option<&meerkat_core::RealmId>,
        config: Option<&Config>,
    ) -> Result<(Arc<dyn AgentLlmClient>, Option<LlmCredentialSelection>), RuntimeDriverError> {
        let default_llm_client = self
            .default_llm_client
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let (raw_client, selection) = if let Some(default) = default_llm_client {
            (default, None)
        } else {
            let read_here;
            let config = match config {
                Some(config) => config,
                None => {
                    read_here = self.load_config_for_hot_swap().await?;
                    &read_here
                }
            };
            // What the provider runtime adds to the kind of a provider-auth
            // failure of this build: the errors it fails with carry none.
            let auth_failure_detail = meerkat_core::AuthFailureDetailSlot::new();
            let built = self
                .factory
                .clone()
                .with_auth_failure_detail_slot(auth_failure_detail.clone())
                .build_llm_client_with_selection_for_identity_in_realm(
                    config,
                    identity,
                    Some(self.auth_lease.clone()),
                    preferred_realm,
                )
                .await
                .map_err(|e| match e {
                    // Provider authentication (a sign-in that requires a new
                    // sign-in, for one) keeps its type, as a session build's
                    // does: the caller is told what to do about the account.
                    meerkat_client::FactoryError::ProviderAuth(
                        meerkat_llm_core::provider_runtime::ProviderAuthError::Auth(auth_error),
                    ) => RuntimeDriverError::ProviderAuthFailed(Box::new(
                        meerkat_core::service::DetailedProviderAuthFailure::new(
                            meerkat_core::service::SessionProviderAuthFailure {
                                kind: auth_error.kind(),
                                provider: identity.provider,
                                realm_id: identity
                                    .auth_binding
                                    .as_ref()
                                    .map(|binding| binding.realm.clone()),
                                binding_id: identity
                                    .auth_binding
                                    .as_ref()
                                    .map(|binding| binding.binding.clone()),
                            },
                            auth_failure_detail.take(),
                        ),
                    )),
                    e => RuntimeDriverError::Internal(format!(
                        "Failed to build LLM client for session identity hot-swap: {e}"
                    )),
                })?;
            (built.client, built.selection)
        };

        let adapter = self
            .factory
            .build_llm_adapter_for_identity(raw_client, identity)
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "Failed to bind LLM client to session identity hot-swap: {error}"
                ))
            })?;
        let adapter = Arc::new(adapter) as Arc<dyn AgentLlmClient>;
        let decorator = self
            .agent_llm_client_decorator
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let adapter = AgentFactory::decorate_agent_llm_client(adapter, decorator.as_ref())
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "Failed to preserve request-attempt authority during LLM hot-swap: {error}"
                ))
            })?;
        Ok((adapter, selection))
    }

    /// Judge the reasoning effort level `target_identity` carries against
    /// the route of the client built for it and the catalog row of the
    /// target's model in `config`, as a build judges it. A level the route
    /// does not accept is the typed refusal. A refusal whose reason is
    /// transient (the levels cannot be read now) carries what the built
    /// client reports when it is asked why: its cause and the time before
    /// which a retry cannot succeed, as a build's refusal does. Before such
    /// a refusal the client is asked once to bring its level source up to
    /// date, and the level is judged again, as a build and a run's start do.
    async fn judge_level_on_built_client(
        target_identity: &SessionLlmIdentity,
        adapter: &dyn AgentLlmClient,
        selection: Option<LlmCredentialSelection>,
        config: &Config,
    ) -> Result<(), RuntimeDriverError> {
        // The catalog row is read through the binding the client resolved
        // with, as the apply names it.
        let mut identity = target_identity.clone();
        LlmCredentialSelection::bind_unselected(selection, &mut identity);
        let registry = config
            .model_registry(meerkat_models::canonical())
            .map_err(|e| {
                RuntimeDriverError::Internal(format!("Failed to resolve model registry: {e}"))
            })?;
        let judge = || {
            crate::factory::validate_reasoning_effort_for_route(
                identity.provider,
                &identity.model,
                identity.provider_params.as_ref(),
                adapter.reasoning_route().as_ref(),
                registry
                    .profile_witness_for_identity(config, &identity)
                    .and_then(|witness| witness.catalog_capabilities()),
            )
        };
        let judged = match judge() {
            Err(refusal) if refusal.reason.is_transient() => {
                adapter.refresh_reasoning_effort_source().await;
                judge()
            }
            judged => judged,
        };
        judged.map_err(|mut refusal| {
            if refusal.reason.is_transient() {
                let diagnostics = adapter.on_reasoning_effort_unavailable();
                refusal.cause = diagnostics.cause;
                refusal.not_before = diagnostics.not_before;
            }
            RuntimeDriverError::ReasoningEffortRefused(refusal)
        })
    }

    async fn load_config_for_hot_swap(&self) -> Result<Config, RuntimeDriverError> {
        let config_runtime = self
            .config_runtime
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let head_config = if let Some(runtime) = config_runtime {
            runtime
                .get()
                .await
                .map(|snapshot| snapshot.config)
                .map_err(|e| {
                    RuntimeDriverError::Internal(format!("Failed to load config for hot-swap: {e}"))
                })?
        } else {
            Config::default()
        };

        // Compose the active realm chain over the head snapshot so a model
        // hot-swap resolves the same inherited (e.g. global-owned) credential
        // binding and self-hosted/provider capabilities as the initial agent
        // build. Without this the swap rebuilds the LLM client from the RAW head
        // config and an inherited binding yields no candidate. Fail-closed: a
        // compose error propagates rather than silently using the raw head.
        let inheritance = self
            .realm_inheritance
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(inheritance) = inheritance {
            return inheritance.compose_over(head_config).await.map_err(|e| {
                RuntimeDriverError::Internal(format!(
                    "Failed to compose realm config chain for hot-swap: {e}"
                ))
            });
        }
        Ok(head_config)
    }

    async fn build_request_policy_for_llm_identity(
        &self,
        session_id: &SessionId,
        identity: &SessionLlmIdentity,
    ) -> Result<meerkat_core::SessionLlmRequestPolicy, RuntimeDriverError> {
        let config = self.load_config_for_hot_swap().await?;
        // The session's persisted web-search disable intent
        // (`SessionMetadata.tooling.web_search`) must survive a model hot-swap —
        // otherwise reconfigure would silently re-enable the provider-native
        // web-search body that `--no-web-search` suppressed. Read it from the
        // live session metadata; fail closed to `Inherit` only when the metadata
        // is genuinely unavailable.
        let web_search = match self.service()?.live_web_search_override(session_id).await {
            Ok(web_search) => web_search,
            Err(_) => meerkat_core::ToolCategoryOverride::Inherit,
        };
        self.factory
            .request_policy_for_session_llm_identity(&config, identity, web_search, session_id)
            .map_err(|e| {
                RuntimeDriverError::Internal(format!(
                    "Failed to build LLM request policy for session {session_id} identity hot-swap: {e}"
                ))
            })
    }

    /// Resolve the target [`SessionLlmIdentity`] for a hot-swap request,
    /// validating provider/model overrides against the model registry.
    /// Public so surfaces that need to peek the resolved identity
    /// (e.g. live orchestration in W2-A) can call into it directly.
    pub async fn resolve_target_llm_identity(
        &self,
        current: &SessionLlmIdentity,
        request: &SessionLlmReconfigureRequest,
    ) -> Result<SessionLlmIdentity, RuntimeDriverError> {
        let registry = self.model_registry().await?;
        let mut target = resolve_reconfigure_target_llm_identity(&registry, current, request)?;
        let config = self.load_config_for_hot_swap().await?;
        preserve_credential_account_affinity(&config, current, request, &mut target)?;
        Ok(target)
    }

    /// Where the operator-instruction entry rows `session_id` wrote itself
    /// stand: in the live session, or, for a session staged before its first
    /// build (no live actor), in the session that build resumes
    /// ([`StagedSessionRegistry::own_operator_instruction_entry_placement`]).
    /// A session neither live nor staged holds none here.
    async fn own_instruction_entry_placement(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::InstructionEntryPlacement, RuntimeDriverError> {
        match self
            .service()?
            .live_session_own_operator_instruction_entry_placement(session_id)
            .await
        {
            Ok(placement) => Ok(placement),
            Err(SessionError::NotFound { .. }) => self
                .staged_sessions
                .own_operator_instruction_entry_placement(session_id)
                .await
                .map(Option::unwrap_or_default)
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "session {session_id}'s staged build cannot be projected for a model request: {error}"
                    ))
                }),
            Err(err) => Err(live_session_read_error_to_runtime_driver(session_id, err)),
        }
    }

    /// The weakest operator-instruction lowering `identity` may be served
    /// with for `session_id`, before any client for it is built
    /// ([`ModelRegistry::weakest_instruction_lowering_for_target`], from the
    /// session's own realm).
    async fn weakest_target_lowering(
        &self,
        session_id: &SessionId,
        identity: &SessionLlmIdentity,
    ) -> Result<meerkat_core::InstructionLowering, RuntimeDriverError> {
        let config = self.load_config_for_hot_swap().await?;
        let registry = config
            .model_registry(meerkat_models::canonical())
            .map_err(|e| {
                RuntimeDriverError::Internal(format!("Failed to resolve model registry: {e}"))
            })?;
        let preferred_realm = preferred_hot_swap_realm(
            self.service()?.as_ref(),
            session_id,
            self.inheritance_head_realm(),
        )
        .await?;
        Ok(registry.weakest_instruction_lowering_for_target(
            &config,
            identity,
            preferred_realm.as_ref(),
        ))
    }

    /// Refuse a live model change onto `identity` that cannot carry the
    /// operator-instruction entry rows the session wrote itself where they
    /// stand, before any client for it is built (a build resolves the
    /// target's credential and publishes its lease). The target is judged by
    /// the weakest lowering it may be served with
    /// ([`Self::weakest_target_lowering`]); the refusal is typed as for
    /// instruction activation rows. The session service's own hot swap
    /// refuses the same placement for the lowering its request policy
    /// carries (`Agent::hot_swap_llm_identity`), so no caller bypasses the
    /// guard.
    async fn refuse_target_that_cannot_carry_own_instruction_entries(
        &self,
        session_id: &SessionId,
        identity: &SessionLlmIdentity,
    ) -> Result<(), RuntimeDriverError> {
        let placement = self.own_instruction_entry_placement(session_id).await?;
        if placement.is_empty() {
            return Ok(());
        }
        let lowering = self.weakest_target_lowering(session_id, identity).await?;
        match placement.refusal(lowering) {
            None => Ok(()),
            Some(refusal) => Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "model '{}' cannot represent the operator-instruction entries already applied in session {session_id}: {refusal}",
                    identity.model
                ),
            }),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SessionLlmReconfigureHost for SessionRuntimeLlmReconfigureHost {
    async fn acquire_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<
        Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>,
        RuntimeDriverError,
    > {
        // The host holds the service weakly, and the boundary encloses the
        // whole hydrate -> commit -> live -> persist transaction, whose later
        // steps reach the service through this host. The boundary therefore
        // retains the service; tuple fields drop in order, so the boundary is
        // released before the service it encloses.
        let service = self.service()?;
        let guard = service
            .acquire_runtime_turn_finalization_guard(session_id)
            .await
            .map_err(session_error_to_runtime_driver)?;
        Ok(Box::new((guard, service)))
    }

    async fn hydrate_session_llm_state(
        &self,
        session_id: &SessionId,
    ) -> Result<HydratedSessionLlmState, RuntimeDriverError> {
        // A stopped or errored turn leaves the live actor trailing durable
        // authority until the next turn resyncs it. This reconfiguration runs
        // before that turn, so it performs the turn-entry resync itself.
        self.service()?
            .synchronize_live_session_from_durable_authority(session_id)
            .await
            .map_err(session_error_to_runtime_driver)?;
        let current_identity = match self.service()?.live_llm_identity(session_id).await {
            Ok(identity) => identity,
            Err(err) => {
                if let Some(hydrated) = self.hydrate_staged_session_llm_state(session_id).await? {
                    return Ok(hydrated);
                }
                return Err(live_session_read_error_to_runtime_driver(session_id, err));
            }
        };
        let current_visibility_state =
            match self.service()?.live_tool_visibility_state(session_id).await {
                Ok(state) => state.unwrap_or_default(),
                Err(err) => {
                    if let Some(hydrated) =
                        self.hydrate_staged_session_llm_state(session_id).await?
                    {
                        return Ok(hydrated);
                    }
                    return Err(live_session_read_error_to_runtime_driver(session_id, err));
                }
            };
        let base_tool_names = self
            .service()?
            .live_tool_scope_snapshot(session_id)
            .await
            .map_err(|err| live_session_read_error_to_runtime_driver(session_id, err))?
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "session {session_id} missing live tool scope snapshot during llm reconfiguration"
                ))
            })?
            .known_base_names
            .into_iter()
            .collect();

        let (current_capability_surface, capability_surface_status) = self
            .capability_surface_for_identity(&current_identity)
            .await?;

        Ok(HydratedSessionLlmState {
            current_identity,
            current_visibility_state,
            current_capability_surface,
            capability_surface_status,
            base_tool_names,
        })
    }

    async fn resolve_target_session_llm_identity(
        &self,
        request: &SessionLlmReconfigureRequest,
        current_identity: &SessionLlmIdentity,
    ) -> Result<ResolvedSessionLlmReconfigure, RuntimeDriverError> {
        let target_identity = self
            .resolve_target_llm_identity(current_identity, request)
            .await?;
        self.resolved_reconfigure_target(target_identity).await
    }

    async fn resolve_target_session_llm_identity_for_session(
        &self,
        session_id: &SessionId,
        request: &SessionLlmReconfigureRequest,
        current_identity: &SessionLlmIdentity,
    ) -> Result<ResolvedSessionLlmReconfigure, RuntimeDriverError> {
        let mut target_identity = self
            .resolve_target_llm_identity(current_identity, request)
            .await?;
        self.refuse_target_that_cannot_carry_own_instruction_entries(session_id, &target_identity)
            .await?;
        // A target that names no binding is served by the candidate the
        // session's client resolution selects: the resolution the apply runs.
        // That backend can only narrow the model's row, and only its
        // `supports_mid_conversation_system_messages`
        // (`ModelRegistry::profile_for_identity`). When the row admits it,
        // name the selected binding here, as the apply would, so the
        // capability planned and admitted is that backend's (the ChatGPT
        // backend refuses the later System row a public binding carried).
        // When the row refuses it, every binding plans the same surface and
        // the apply names the binding as before.
        if target_identity.auth_binding.is_none()
            && self
                .profile_for_identity(&target_identity)
                .await?
                .is_some_and(|profile| profile.supports_mid_conversation_system_messages)
        {
            let (_adapter, selection) = self
                .build_adapter_for_session_llm_identity(session_id, &target_identity)
                .await?;
            LlmCredentialSelection::bind_unselected(selection, &mut target_identity);
        }
        self.resolved_reconfigure_target(target_identity).await
    }

    /// Proves the target buildable now. The routing realization does not
    /// call it on this host: it asks `switch_target_carries_session_transcript`
    /// first and then looks once at a target that can carry the session's
    /// transcript (`inspect_target_session_llm_identity`), which proves the
    /// same for a target without a level by the same build. A target that
    /// cannot carry the transcript is a permanent refusal, which generated
    /// authority denies, and a failure here is a retriable hold.
    async fn preflight_target_session_llm_identity(
        &self,
        session_id: &SessionId,
        target_identity: &SessionLlmIdentity,
    ) -> Result<(), RuntimeDriverError> {
        self.build_adapter_for_session_llm_identity(session_id, target_identity)
            .await
            .map(|_| ())
    }

    /// A caller's target is judged for its `reasoning_effort` level as a
    /// build judges it: against the route of the client this host builds for
    /// the target and the catalog row of the target's model. A level the
    /// route does not accept refuses the request typed, before anything is
    /// staged or applied. A target that carries no level builds no client
    /// here.
    async fn judge_requested_target_session_llm_identity(
        &self,
        session_id: &SessionId,
        target_identity: &SessionLlmIdentity,
    ) -> Result<(), RuntimeDriverError> {
        if target_identity
            .provider_params
            .as_ref()
            .is_none_or(|params| params.reasoning_effort.is_none())
        {
            return Ok(());
        }
        // The judge reads the session's realm from its committed document:
        // it runs before the request is admitted, possibly while a turn of
        // the session runs, and the live session's own answer is ordered
        // behind that turn. A session whose realm neither read has is not
        // judged here: the turn's own start judges it.
        let Some(preferred_realm) = preferred_judge_realm(
            self.service()?.as_ref(),
            session_id,
            self.inheritance_head_realm(),
        )
        .await?
        else {
            return Ok(());
        };
        let (adapter, selection) = self
            .build_adapter_for_llm_identity_in_realm(target_identity, preferred_realm.as_ref())
            .await?;
        let config = self.load_config_for_hot_swap().await?;
        Self::judge_level_on_built_client(target_identity, adapter.as_ref(), selection, &config)
            .await
    }

    /// One look at the target of a switch, where the switch is decided: the
    /// client the apply would build for the session is built once, and the
    /// level the target carries is judged against that client's route and
    /// the catalog row of the configuration the client was built from. A
    /// target without a level is proven buildable exactly as the preflight
    /// proves it, and reads no configuration when a client is injected.
    async fn inspect_target_session_llm_identity(
        &self,
        session_id: &SessionId,
        target_identity: &SessionLlmIdentity,
    ) -> Result<TargetSessionLlmInspection, RuntimeDriverError> {
        if target_identity
            .provider_params
            .as_ref()
            .is_none_or(|params| params.reasoning_effort.is_none())
        {
            self.build_adapter_for_session_llm_identity(session_id, target_identity)
                .await?;
            return Ok(TargetSessionLlmInspection::NoHeldEffort);
        }
        // The session's realm is read live, as the preflight and the apply
        // read it. A committed switch is decided under the session's turn
        // boundary. A direct finite request of a session whose identity the
        // runtime already holds is not: there this read is ordered behind a
        // running turn, as the transcript check's reads on that road are.
        let preferred_realm = preferred_hot_swap_realm(
            self.service()?.as_ref(),
            session_id,
            self.inheritance_head_realm(),
        )
        .await?;
        let config = self.load_config_for_hot_swap().await?;
        let (adapter, selection) = self
            .build_adapter_for_llm_identity_in_realm_with(
                target_identity,
                preferred_realm.as_ref(),
                Some(&config),
            )
            .await?;
        Self::judge_level_on_built_client(target_identity, adapter.as_ref(), selection, &config)
            .await?;
        Ok(TargetSessionLlmInspection::HeldEffortAccepted)
    }

    async fn switch_target_carries_session_transcript(
        &self,
        session_id: &SessionId,
        target_model: &str,
    ) -> Result<bool, RuntimeDriverError> {
        // The turn-entry resync, as the plan step performs it, so the live
        // transcript read below is the session's own.
        let hydrated = self.hydrate_session_llm_state(session_id).await?;
        let placement = self.own_instruction_entry_placement(session_id).await?;
        // Ordered instruction activations are mid-conversation System rows;
        // a session with no live actor has none to carry yet.
        let activations = match self
            .service()?
            .live_session_has_instruction_activations(session_id)
            .await
        {
            Ok(activations) => activations,
            Err(SessionError::NotFound { .. }) => false,
            Err(err) => return Err(live_session_read_error_to_runtime_driver(session_id, err)),
        };
        if placement.is_empty() && !activations {
            return Ok(true);
        }
        // The target as a model-only change resolves it from the current
        // identity. Nothing is built for it.
        let request = SessionLlmReconfigureRequest {
            model: Some(target_model.to_string()),
            provider: None,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
            reasoning_effort: None,
        };
        let target = self
            .resolve_target_llm_identity(&hydrated.current_identity, &request)
            .await?;
        let lowering = self.weakest_target_lowering(session_id, &target).await?;
        Ok(placement.refusal(lowering).is_none()
            && (!activations || lowering == meerkat_core::InstructionLowering::MidConversation))
    }

    async fn apply_live_session_llm_identity(
        &self,
        session_id: &SessionId,
        identity: &SessionLlmIdentity,
        capability_surface: Option<&SessionLlmCapabilitySurface>,
    ) -> Result<(), RuntimeDriverError> {
        self.apply_live_session_llm_identity_effective(session_id, identity, capability_surface)
            .await
            .map(|_applied| ())
    }

    async fn apply_live_session_llm_identity_effective(
        &self,
        session_id: &SessionId,
        identity: &SessionLlmIdentity,
        capability_surface: Option<&SessionLlmCapabilitySurface>,
    ) -> Result<SessionLlmIdentity, RuntimeDriverError> {
        if self
            .service()?
            .live_session_has_instruction_activations(session_id)
            .await
            .map_err(|err| live_session_read_error_to_runtime_driver(session_id, err))?
        {
            let supports_mid_conversation_system_messages = capability_surface
                .is_some_and(|surface| surface.supports_mid_conversation_system_messages);
            if !supports_mid_conversation_system_messages {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "model '{}' cannot represent the ordered instruction activations already recorded for session {session_id}",
                        identity.model
                    ),
                });
            }
        }
        self.refuse_target_that_cannot_carry_own_instruction_entries(session_id, identity)
            .await?;
        let (adapter, selection) = self
            .build_adapter_for_session_llm_identity(session_id, identity)
            .await?;
        // An identity without a binding (`Clear`, or none ever chosen) is
        // served by whichever candidate resolved. When that candidate carries
        // lifecycle authority, the applied and persisted identity names it and
        // the request policy names its credential, exactly as initial
        // construction does; otherwise the lease rotation would see "previous
        // credential -> none" and release a credential the new client uses.
        let mut identity = identity.clone();
        let selected_credential = LlmCredentialSelection::bind_unselected(selection, &mut identity);
        let mut request_policy = self
            .build_request_policy_for_llm_identity(session_id, &identity)
            .await?;
        if let Some(credential_identity) = selected_credential {
            request_policy.credential_identity = Some(credential_identity);
        }
        // The policy states how the backend of the binding the swap names (or
        // just selected) lowers operator-instruction entries; the session
        // service's hot swap refuses it where it cannot carry the session's
        // own entry rows where they stand, which the guard above already
        // decided for the weakest binding the target may be served with.
        self.service()?
            .apply_live_llm_identity_under_runtime_turn_boundary(
                session_id,
                adapter,
                identity.clone(),
                request_policy,
            )
            .await
            .map_err(session_error_to_runtime_driver)?;
        Ok(identity)
    }

    async fn apply_live_session_tool_visibility_state(
        &self,
        session_id: &SessionId,
        visibility_state: Option<SessionToolVisibilityState>,
    ) -> Result<(), RuntimeDriverError> {
        self.service()?
            .apply_live_tool_visibility_state_under_runtime_turn_boundary(
                session_id,
                visibility_state,
            )
            .await
            .map_err(session_error_to_runtime_driver)
    }

    async fn persist_live_session(&self, session_id: &SessionId) -> Result<(), RuntimeDriverError> {
        self.service()?
            .persist_live_under_runtime_turn_boundary(session_id)
            .await
            .map_err(session_error_to_runtime_driver)
    }

    async fn discard_live_session(&self, session_id: &SessionId) -> Result<(), RuntimeDriverError> {
        self.service()?
            .discard_live_under_runtime_turn_boundary(session_id)
            .await
            .map_err(session_error_to_runtime_driver)
    }

    async fn commit_session_model_routing_control_record_durable_first(
        &self,
        session_id: &SessionId,
        record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
    ) -> Result<(), RuntimeDriverError> {
        self.service()?
            .commit_model_routing_control_record_durable_first(session_id, record)
            .await
            .map_err(session_error_to_runtime_driver)
    }

    async fn load_live_session_model_routing_control_history(
        &self,
        session_id: &SessionId,
    ) -> Result<
        meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
        RuntimeDriverError,
    > {
        self.service()?
            .live_model_routing_control_history(session_id)
            .await
            .map_err(session_error_to_runtime_driver)
    }
}

/// The host a later [`SessionRuntimeLlmReconfigureHostBlueprint::install`]
/// puts in a machine's one host slot when a host already stands there: the
/// hosts of the services composed over that machine, newest first.
///
/// Each service holds its own live session actors, so what the machine asks
/// about a session is answered by the host whose service holds it:
///
/// - the newest kept host whose service holds a live actor for the session,
///   or stages it;
/// - when none holds it, the oldest kept host;
/// - when that host answers the typed [`RuntimeDriverError::Destroyed`], it
///   is dropped and the choice is made again; the last host left answers
///   for itself, as a host that stands alone does.
///
/// A host is kept only while its service lives. Every install and every
/// call drops the canonical hosts whose service is gone, so a process that
/// composes a service for each piece of work, and drops it after, keeps the
/// hosts of the services that live. When no service is left, one host stays
/// and answers `Destroyed`.
///
/// The host that stood on the machine before the first of these installs is
/// kept as the oldest. This module cannot read its type (it is the first
/// install's own canonical host, or a host another crate set), so it is
/// never asked whether it holds a session, and it is dropped only by its own
/// `Destroyed`.
///
/// The one call that names no session,
/// [`SessionLlmReconfigureHost::resolve_target_session_llm_identity`], is
/// answered by the newest kept host.
///
/// Two limits. The kept hosts must stand on one persistence bundle: a
/// session no live service holds is answered by the oldest kept host, and
/// a host over another store would answer the read of the committed
/// model-routing log from that store. The facade's own surface compositions
/// build only so. And a session is taken to be live in
/// one service of the machine at a time. The session hosting claim does not
/// refuse a second service of the same machine a live copy (it is scoped to
/// the machine), and a session made live in a second service while a
/// reconfiguration of the first runs can have that transaction's calls
/// answered by two hosts.
///
/// Every method of the trait is forwarded, the provided ones too: a provided
/// method left to its default here would pass by what the host it is handed
/// to implements for it.
struct SessionRoutedLlmReconfigureHost {
    /// Newest first. It holds a host for as long as this one is installed.
    kept: std::sync::RwLock<Vec<Arc<KeptHost>>>,
}

/// One host a [`SessionRoutedLlmReconfigureHost`] keeps.
enum KeptHost {
    /// The host of one of the installs: its service is read here.
    Canonical(SessionRuntimeLlmReconfigureHost),
    /// The host that stood on the machine before the first of them.
    Standing(Arc<dyn SessionLlmReconfigureHost>),
}

impl KeptHost {
    fn host(&self) -> &dyn SessionLlmReconfigureHost {
        match self {
            Self::Canonical(host) => host,
            Self::Standing(host) => host.as_ref(),
        }
    }

    /// Whether the host's service is not known to be gone.
    fn may_be_alive(&self) -> bool {
        match self {
            Self::Canonical(host) => host.service.strong_count() > 0,
            Self::Standing(_) => true,
        }
    }

    /// Whether the host's service holds `session_id`: a live actor, or a
    /// session the host stages. A service that is gone holds nothing. A
    /// read that fails with anything but the typed not-found is this host's
    /// to answer, as it is for a host that stands alone.
    async fn holds(&self, session_id: &SessionId) -> bool {
        let Self::Canonical(host) = self else {
            return false;
        };
        let Ok(service) = host.service() else {
            return false;
        };
        if !matches!(
            service.live_llm_identity(session_id).await,
            Err(SessionError::NotFound { .. })
        ) {
            return true;
        }
        host.staged_sessions.contains(session_id).await
    }
}

/// Every routed host of this process that is still installed, held weakly.
///
/// [`SessionLlmReconfigureHost`] has no downcast, so an install finds out
/// here, by address, whether the host that stands on its machine is a routed
/// host, and then adds its own host to that one's list in place of a second
/// routed host around it. The list holds weak pointers only: it keeps no
/// host, service, factory or configuration reader alive, and every install
/// drops the entries whose host is gone. Its lock also makes the installs of
/// this module wait for one another, so two of them on one machine lose
/// neither host.
static ROUTED_HOSTS: std::sync::Mutex<Vec<std::sync::Weak<SessionRoutedLlmReconfigureHost>>> =
    std::sync::Mutex::new(Vec::new());

impl SessionRoutedLlmReconfigureHost {
    /// Put `own` on `machine`: alone when no host stands there, as the
    /// newest host of the routed host that stands there, or in a new routed
    /// host in front of the host that does.
    fn install(
        machine: &Arc<meerkat_runtime::MeerkatMachine>,
        own: SessionRuntimeLlmReconfigureHost,
    ) {
        let mut routed_hosts = ROUTED_HOSTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        routed_hosts.retain(|routed| routed.strong_count() > 0);
        let Some(standing) = machine.session_llm_reconfigure_host() else {
            machine.set_session_llm_reconfigure_host(Arc::new(own));
            return;
        };
        let known = routed_hosts
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .find(|routed| std::ptr::addr_eq(Arc::as_ptr(routed), Arc::as_ptr(&standing)));
        if let Some(routed) = known {
            routed.keep_newest(own);
            return;
        }
        let routed = Arc::new(Self {
            kept: std::sync::RwLock::new(vec![
                Arc::new(KeptHost::Canonical(own)),
                Arc::new(KeptHost::Standing(standing)),
            ]),
        });
        routed_hosts.push(Arc::downgrade(&routed));
        machine.set_session_llm_reconfigure_host(routed);
    }

    /// Keep `own` as the newest host and drop the hosts whose service is
    /// gone.
    fn keep_newest(&self, own: SessionRuntimeLlmReconfigureHost) {
        let mut kept = self
            .kept
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        kept.insert(0, Arc::new(KeptHost::Canonical(own)));
        Self::drop_the_gone(&mut kept);
    }

    /// Drop the hosts whose service is gone. When none would be left, the
    /// newest stays to answer that its service is gone.
    fn drop_the_gone(kept: &mut Vec<Arc<KeptHost>>) {
        let newest = kept.first().cloned();
        kept.retain(|host| host.may_be_alive());
        if kept.is_empty()
            && let Some(newest) = newest
        {
            kept.push(newest);
        }
    }

    /// The kept hosts, newest first, after dropping those whose service is
    /// gone.
    fn kept(&self) -> Vec<Arc<KeptHost>> {
        {
            let kept = self
                .kept
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if kept.iter().all(|host| host.may_be_alive()) {
                return kept.clone();
            }
        }
        let mut kept = self
            .kept
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::drop_the_gone(&mut kept);
        kept.clone()
    }

    /// The host that answers for `session_id`, and whether it is the last
    /// one left: the newest that holds the session, else the oldest.
    async fn holder(&self, session_id: &SessionId) -> Option<(Arc<KeptHost>, bool)> {
        let kept = self.kept();
        let last = kept.len() <= 1;
        for host in &kept {
            if host.holds(session_id).await {
                return Some((Arc::clone(host), last));
            }
        }
        kept.last().map(|oldest| (Arc::clone(oldest), last))
    }

    /// Drop `gone`, which answered that its service is gone, unless it is
    /// the last host left.
    fn forget(&self, gone: &Arc<KeptHost>) {
        let mut kept = self
            .kept
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept.len() > 1 {
            kept.retain(|host| !Arc::ptr_eq(host, gone));
        }
    }
}

/// Make `$call` on the host that holds `$session_id`
/// ([`SessionRoutedLlmReconfigureHost`]); `$host` names that host in `$call`.
/// A host that answers that its service is gone is dropped, and the call is
/// made again on the host chosen then.
macro_rules! ask_holder {
    ($routed:expr, $session_id:expr, |$host:ident| $call:expr) => {
        loop {
            let Some((kept, last)) = $routed.holder($session_id).await else {
                break Err(RuntimeDriverError::Destroyed);
            };
            let $host = kept.host();
            match $call.await {
                Err(RuntimeDriverError::Destroyed) if !last => $routed.forget(&kept),
                answer => break answer,
            }
        }
    };
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SessionLlmReconfigureHost for SessionRoutedLlmReconfigureHost {
    async fn acquire_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<
        Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>,
        RuntimeDriverError,
    > {
        ask_holder!(self, session_id, |host| host
            .acquire_turn_finalization_boundary(session_id))
    }

    async fn hydrate_session_llm_state(
        &self,
        session_id: &SessionId,
    ) -> Result<HydratedSessionLlmState, RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .hydrate_session_llm_state(session_id))
    }

    /// Names no session, so it cannot be handed to a holder: the newest
    /// kept host resolves it.
    async fn resolve_target_session_llm_identity(
        &self,
        request: &SessionLlmReconfigureRequest,
        current_identity: &SessionLlmIdentity,
    ) -> Result<ResolvedSessionLlmReconfigure, RuntimeDriverError> {
        let Some(newest) = self.kept().into_iter().next() else {
            return Err(RuntimeDriverError::Destroyed);
        };
        newest
            .host()
            .resolve_target_session_llm_identity(request, current_identity)
            .await
    }

    async fn resolve_target_session_llm_identity_for_session(
        &self,
        session_id: &SessionId,
        request: &SessionLlmReconfigureRequest,
        current_identity: &SessionLlmIdentity,
    ) -> Result<ResolvedSessionLlmReconfigure, RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .resolve_target_session_llm_identity_for_session(
                session_id,
                request,
                current_identity
            ))
    }

    async fn preflight_target_session_llm_identity(
        &self,
        session_id: &SessionId,
        target_identity: &SessionLlmIdentity,
    ) -> Result<(), RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .preflight_target_session_llm_identity(session_id, target_identity))
    }

    async fn judge_requested_target_session_llm_identity(
        &self,
        session_id: &SessionId,
        target_identity: &SessionLlmIdentity,
    ) -> Result<(), RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .judge_requested_target_session_llm_identity(
                session_id,
                target_identity
            ))
    }

    async fn inspect_target_session_llm_identity(
        &self,
        session_id: &SessionId,
        target_identity: &SessionLlmIdentity,
    ) -> Result<TargetSessionLlmInspection, RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .inspect_target_session_llm_identity(session_id, target_identity))
    }

    async fn switch_target_carries_session_transcript(
        &self,
        session_id: &SessionId,
        target_model: &str,
    ) -> Result<bool, RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .switch_target_carries_session_transcript(session_id, target_model))
    }

    async fn apply_live_session_llm_identity(
        &self,
        session_id: &SessionId,
        identity: &SessionLlmIdentity,
        capability_surface: Option<&SessionLlmCapabilitySurface>,
    ) -> Result<(), RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .apply_live_session_llm_identity(
                session_id,
                identity,
                capability_surface
            ))
    }

    async fn apply_live_session_llm_identity_effective(
        &self,
        session_id: &SessionId,
        identity: &SessionLlmIdentity,
        capability_surface: Option<&SessionLlmCapabilitySurface>,
    ) -> Result<SessionLlmIdentity, RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .apply_live_session_llm_identity_effective(
                session_id,
                identity,
                capability_surface
            ))
    }

    async fn apply_live_session_tool_visibility_state(
        &self,
        session_id: &SessionId,
        visibility_state: Option<SessionToolVisibilityState>,
    ) -> Result<(), RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .apply_live_session_tool_visibility_state(
                session_id,
                visibility_state.clone()
            ))
    }

    async fn persist_live_session(&self, session_id: &SessionId) -> Result<(), RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .persist_live_session(session_id))
    }

    async fn load_live_session_model_routing_control_history(
        &self,
        session_id: &SessionId,
    ) -> Result<
        meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
        RuntimeDriverError,
    > {
        ask_holder!(self, session_id, |host| host
            .load_live_session_model_routing_control_history(session_id))
    }

    async fn commit_session_model_routing_control_record_durable_first(
        &self,
        session_id: &SessionId,
        record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
    ) -> Result<(), RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .commit_session_model_routing_control_record_durable_first(
                session_id,
                record.clone()
            ))
    }

    async fn discard_live_session(&self, session_id: &SessionId) -> Result<(), RuntimeDriverError> {
        ask_holder!(self, session_id, |host| host
            .discard_live_session(session_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::{
        AuthBindingRef, BindingId, BindingOrigin, ConfigStore as _, Provider, RealmId,
    };

    fn stock_service_with_installed_reconfigure_host() -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<meerkat_runtime::MeerkatMachine>,
        tempfile::TempDir,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let builder = FactoryAgentBuilder::new(AgentFactory::minimal(), Config::default());
        let bundle = crate::PersistenceBundle::new(
            Arc::new(crate::MemoryStore::new()),
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            Arc::new(crate::MemoryBlobStore::new()),
        )
        .unwrap();
        let (service, machine) =
            crate::surface::build_runtime_backed_service_with_default_reconfigure_host(
                builder,
                2,
                bundle,
                directory.path().join("reconfigure.json"),
            )
            .expect("compose the runtime-backed service");
        (service, machine, directory)
    }

    #[tokio::test]
    async fn embedded_installed_host_releases_dropped_stock_service() {
        let (service, _machine, _directory) = stock_service_with_installed_reconfigure_host();
        let weak = Arc::downgrade(&service);
        drop(service);
        assert!(
            weak.upgrade().is_none(),
            "machine-owned installed host must not keep its stock service alive"
        );
    }

    #[tokio::test]
    async fn weak_host_finalization_guard_retains_exact_stock_service_until_drop() {
        let (service, machine, _directory) = stock_service_with_installed_reconfigure_host();
        let weak = Arc::downgrade(&service);
        let service_owner: Arc<dyn SessionRuntimeLlmReconfigureService> = service.clone();
        let host = SessionRuntimeLlmReconfigureHost {
            service: Arc::downgrade(&service_owner),
            staged_sessions: Arc::new(StagedSessionRegistry::new()),
            factory: AgentFactory::minimal(),
            auth_lease: machine.generated_auth_lease_handle(),
            default_llm_client: Arc::new(std::sync::RwLock::new(None)),
            agent_llm_client_decorator: Arc::new(std::sync::RwLock::new(None)),
            config_runtime: Arc::new(std::sync::RwLock::new(None)),
            realm_inheritance: Arc::new(std::sync::RwLock::new(None)),
        };
        drop(service_owner);
        let session_id = SessionId::new();
        let guard = host
            .acquire_turn_finalization_boundary(&session_id)
            .await
            .unwrap();
        drop(service);
        assert!(
            weak.upgrade().is_some(),
            "returned transaction guard must retain the exact stock service"
        );
        assert!(host.service().is_ok());
        drop(guard);
        assert!(
            weak.upgrade().is_none(),
            "dropping the returned boundary must release its final service owner"
        );
        assert!(matches!(host.service(), Err(RuntimeDriverError::Destroyed)));
    }

    /// A client that reports one account route and must never be sent a
    /// request: looking at a target sends nothing to its provider.
    struct RouteOnlyClient(meerkat_core::AccountLevelStatement);

    #[async_trait::async_trait]
    impl LlmClient for RouteOnlyClient {
        fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
            Some(meerkat_core::ReasoningRouteObservation {
                backend: meerkat_core::ReasoningBackend::OpenAi(
                    meerkat_core::provider_matrix::OpenAiBackendKind::Copilot,
                ),
                api: meerkat_core::ModelApi::Responses,
                account: self.0.clone(),
                operator_levels: None,
            })
        }

        fn stream<'a>(
            &'a self,
            _request: &'a meerkat_client::LlmRequest,
        ) -> std::pin::Pin<
            Box<
                dyn futures::Stream<
                        Item = Result<meerkat_client::LlmEvent, meerkat_client::LlmError>,
                    > + Send
                    + 'a,
            >,
        > {
            panic!("looking at a target sends no provider request")
        }

        fn provider(&self) -> Provider {
            Provider::OpenAI
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            panic!("looking at a target does not probe the provider")
        }
    }

    /// The stock host's one look at a switch target. Without a level it
    /// proves the target buildable and reads no configuration when a client
    /// is injected, so a configuration that is missing or cannot be read
    /// changes nothing for it. With a level it answers from the route of the
    /// one client it builds: accepted, or the typed refusal a caller's own
    /// set of that level on that target gets: definite for a level the
    /// route does not state, for a route that states no levels and for a
    /// level beside another reasoning setting; transient only for a list
    /// that cannot be read now. It never answers with the host's own trust.
    #[tokio::test]
    async fn the_stock_inspection_answers_from_the_route_of_the_client_it_builds() {
        use meerkat_core::lifecycle::run_primitive::ProviderParamsOverride;
        use meerkat_core::model_profile::capabilities::EffortLevel;
        use meerkat_core::{AccountLevelStatement, ReasoningEffortRefusalReason};

        // A session with no realm of its own is still a session the host
        // answers for.
        let service: Arc<dyn SessionRuntimeLlmReconfigureService> =
            Arc::new(RealmOnlyService { realm_id: None });
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let injected: Arc<std::sync::RwLock<Option<Arc<dyn LlmClient>>>> =
            Arc::new(std::sync::RwLock::new(None));
        let inject = |account: AccountLevelStatement| {
            let client: Arc<dyn LlmClient> = Arc::new(RouteOnlyClient(account));
            *injected
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(client);
        };
        let host = SessionRuntimeLlmReconfigureHost {
            service: Arc::downgrade(&service),
            staged_sessions: Arc::new(StagedSessionRegistry::new()),
            factory: AgentFactory::minimal(),
            auth_lease: machine.generated_auth_lease_handle(),
            default_llm_client: Arc::clone(&injected),
            agent_llm_client_decorator: Arc::new(std::sync::RwLock::new(None)),
            config_runtime: Arc::new(std::sync::RwLock::new(None)),
            realm_inheritance: Arc::new(std::sync::RwLock::new(None)),
        };
        let session_id = SessionId::new();
        let without_level = SessionLlmIdentity {
            model: "gpt-5.5".to_string(),
            provider: Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        let with_level = SessionLlmIdentity {
            provider_params: Some(ProviderParamsOverride {
                reasoning_effort: Some(EffortLevel::High),
                ..Default::default()
            }),
            ..without_level.clone()
        };

        // No level: buildable, whatever the route states, and with no
        // configuration read: a configuration file that is missing, and one
        // that cannot be parsed, change nothing.
        inject(AccountLevelStatement::Stated(vec![EffortLevel::Low]));
        assert_eq!(
            host.inspect_target_session_llm_identity(&session_id, &without_level)
                .await
                .expect("a target without a level is buildable"),
            TargetSessionLlmInspection::NoHeldEffort
        );
        let directory = tempfile::tempdir().expect("tempdir");
        let config_path = directory.path().join("config.toml");
        let unreadable = Arc::new(meerkat_core::ConfigRuntime::new(
            Arc::new(meerkat_core::FileConfigStore::new(
                config_path.clone(),
                meerkat_models::canonical(),
            )),
            directory.path().join("config_state.json"),
        ));
        *host
            .config_runtime
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&unreadable));
        std::fs::write(&config_path, "this is = [not a configuration").expect("write the file");
        assert!(
            unreadable.get().await.is_err(),
            "the fixture's configuration cannot be read"
        );
        assert_eq!(
            host.inspect_target_session_llm_identity(&session_id, &without_level)
                .await
                .expect("no configuration is read for a target without a level"),
            TargetSessionLlmInspection::NoHeldEffort
        );
        // With a level the configuration is read: one that cannot be read
        // fails the look, which decides nothing.
        inject(AccountLevelStatement::Stated(vec![EffortLevel::High]));
        let unread = host
            .inspect_target_session_llm_identity(&session_id, &with_level)
            .await
            .expect_err("a level is judged with the configuration's catalog");
        assert!(
            !matches!(unread, RuntimeDriverError::ReasoningEffortRefused(_)),
            "a configuration that cannot be read is not a refusal of the level: {unread:?}"
        );
        *host
            .config_runtime
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;

        // A level the route states.
        assert_eq!(
            host.inspect_target_session_llm_identity(&session_id, &with_level)
                .await
                .expect("a level the route states is accepted"),
            TargetSessionLlmInspection::HeldEffortAccepted
        );

        // The typed refusals, by reason.
        let with_level_and_budget = SessionLlmIdentity {
            provider_params: Some(ProviderParamsOverride {
                reasoning_effort: Some(EffortLevel::High),
                thinking_budget_tokens: Some(1024),
                ..Default::default()
            }),
            ..without_level.clone()
        };
        for (account, target, reason, transient) in [
            (
                AccountLevelStatement::Stated(vec![EffortLevel::Low]),
                &with_level,
                ReasoningEffortRefusalReason::UnsupportedLevel,
                false,
            ),
            (
                AccountLevelStatement::NotStated,
                &with_level,
                ReasoningEffortRefusalReason::SupportedLevelsUnknown,
                false,
            ),
            (
                AccountLevelStatement::Stated(vec![EffortLevel::High]),
                &with_level_and_budget,
                ReasoningEffortRefusalReason::ConflictingThinkingBudget,
                false,
            ),
            (
                AccountLevelStatement::ListUnavailable,
                &with_level,
                ReasoningEffortRefusalReason::SupportedLevelsUnavailable,
                true,
            ),
        ] {
            inject(account);
            let error = host
                .inspect_target_session_llm_identity(&session_id, target)
                .await
                .expect_err("the route does not take the level");
            let RuntimeDriverError::ReasoningEffortRefused(refusal) = &error else {
                panic!("expected the typed refusal for {reason:?}, got: {error:?}");
            };
            assert_eq!(refusal.reason, reason);
            assert_eq!(
                refusal.reason.is_transient(),
                transient,
                "{reason:?}: only a list that cannot be read now is not a definite refusal"
            );
        }
    }

    struct RealmOnlyService {
        realm_id: Option<RealmId>,
    }

    #[async_trait::async_trait]
    impl SessionRuntimeLlmReconfigureService for RealmOnlyService {
        async fn synchronize_live_session_from_durable_authority(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), SessionError> {
            unreachable!("realm selection does not reconfigure a live session")
        }

        async fn acquire_runtime_turn_finalization_guard(
            &self,
            _session_id: &SessionId,
        ) -> Result<Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>, SessionError>
        {
            unreachable!("realm selection does not acquire the turn boundary")
        }

        async fn live_llm_identity(
            &self,
            _session_id: &SessionId,
        ) -> Result<SessionLlmIdentity, SessionError> {
            unreachable!("realm selection does not read the LLM identity")
        }

        async fn live_session_has_instruction_activations(
            &self,
            _session_id: &SessionId,
        ) -> Result<bool, SessionError> {
            unreachable!("realm selection does not inspect the transcript")
        }

        /// This service holds no live session actor.
        async fn live_session_own_operator_instruction_entry_placement(
            &self,
            session_id: &SessionId,
        ) -> Result<meerkat_core::InstructionEntryPlacement, SessionError> {
            Err(SessionError::NotFound {
                id: session_id.clone(),
            })
        }

        async fn live_realm_id(
            &self,
            _session_id: &SessionId,
        ) -> Result<Option<RealmId>, SessionError> {
            Ok(self.realm_id.clone())
        }

        async fn live_tool_visibility_state(
            &self,
            _session_id: &SessionId,
        ) -> Result<Option<SessionToolVisibilityState>, SessionError> {
            unreachable!("realm selection does not read tool visibility")
        }

        async fn live_web_search_override(
            &self,
            _session_id: &SessionId,
        ) -> Result<meerkat_core::ToolCategoryOverride, SessionError> {
            unreachable!("realm selection does not read web-search policy")
        }

        async fn live_tool_scope_snapshot(
            &self,
            _session_id: &SessionId,
        ) -> Result<Option<meerkat_core::ToolScopeSnapshot>, SessionError> {
            unreachable!("realm selection does not read the tool scope")
        }

        async fn apply_live_llm_identity_under_runtime_turn_boundary(
            &self,
            _session_id: &SessionId,
            _client: Arc<dyn AgentLlmClient>,
            _identity: SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), SessionError> {
            unreachable!("realm selection does not mutate the LLM identity")
        }

        async fn apply_live_tool_visibility_state_under_runtime_turn_boundary(
            &self,
            _session_id: &SessionId,
            _state: Option<SessionToolVisibilityState>,
        ) -> Result<(), SessionError> {
            unreachable!("realm selection does not mutate tool visibility")
        }

        async fn persist_live_under_runtime_turn_boundary(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), SessionError> {
            unreachable!("realm selection does not persist")
        }

        async fn discard_live_under_runtime_turn_boundary(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), SessionError> {
            unreachable!("realm selection does not discard")
        }

        async fn live_model_routing_control_history(
            &self,
            _session_id: &SessionId,
        ) -> Result<
            meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
            SessionError,
        > {
            unreachable!("realm selection does not read the handoff log")
        }

        async fn commit_model_routing_control_record_durable_first(
            self: Arc<Self>,
            _session_id: &SessionId,
            _record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
        ) -> Result<(), SessionError> {
            unreachable!("realm selection does not commit handoff resolutions")
        }
    }

    fn anthropic_binding() -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse("tenant_a").unwrap(),
            binding: BindingId::parse("anthropic_default").unwrap(),
            profile: None,
            origin: BindingOrigin::Configured,
        }
    }

    fn anthropic_identity() -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: "claude-sonnet-4-5".to_string(),
            provider: Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: Some(anthropic_binding()),
        }
    }

    fn model_registry() -> ModelRegistry {
        ModelRegistry::from_config(&Config::default(), meerkat_models::canonical())
            .expect("canonical model registry")
    }

    fn reconfigure_request(
        model: Option<&str>,
        provider: Option<&str>,
        auth_binding: Option<TurnMetadataOverride<AuthBindingRef>>,
    ) -> SessionLlmReconfigureRequest {
        SessionLlmReconfigureRequest {
            model: model.map(str::to_string),
            provider: provider.map(str::to_string),
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding,
            reasoning_effort: None,
        }
    }

    #[tokio::test]
    async fn live_session_realm_overrides_runtime_head_for_hot_swap() {
        let session_realm = RealmId::parse("mob.project.member").unwrap();
        let runtime_head = RealmId::parse("project").unwrap();
        let service = RealmOnlyService {
            realm_id: Some(session_realm.clone()),
        };
        let selected =
            preferred_hot_swap_realm(&service, &SessionId::new(), Some(runtime_head.clone()))
                .await
                .expect("select preferred realm");
        assert_eq!(selected, Some(session_realm));

        let service = RealmOnlyService { realm_id: None };
        let selected =
            preferred_hot_swap_realm(&service, &SessionId::new(), Some(runtime_head.clone()))
                .await
                .expect("fall back to runtime head");
        assert_eq!(selected, Some(runtime_head));
    }

    /// A turn-finalization boundary acquired through the host keeps its
    /// service alive: the host holds the service weakly, so a caller that
    /// drops its last service handle while it holds the boundary must still
    /// reach that exact service for the hydrate, live and persist steps of
    /// the same transaction. The boundary drops before the service.
    #[tokio::test]
    async fn a_turn_finalization_boundary_retains_its_service_until_it_drops() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct OrderedGuard {
            service: std::sync::Weak<dyn SessionRuntimeLlmReconfigureService>,
            service_alive_at_drop: Arc<AtomicBool>,
        }
        impl Drop for OrderedGuard {
            fn drop(&mut self) {
                self.service_alive_at_drop
                    .store(self.service.upgrade().is_some(), Ordering::SeqCst);
            }
        }

        struct BoundaryService {
            me: std::sync::Weak<BoundaryService>,
            service_alive_at_drop: Arc<AtomicBool>,
        }

        #[async_trait::async_trait]
        impl SessionRuntimeLlmReconfigureService for BoundaryService {
            async fn acquire_runtime_turn_finalization_guard(
                &self,
                _session_id: &SessionId,
            ) -> Result<
                Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>,
                SessionError,
            > {
                let service: std::sync::Weak<dyn SessionRuntimeLlmReconfigureService> =
                    self.me.clone();
                Ok(Box::new(OrderedGuard {
                    service,
                    service_alive_at_drop: Arc::clone(&self.service_alive_at_drop),
                }))
            }

            async fn synchronize_live_session_from_durable_authority(
                &self,
                _session_id: &SessionId,
            ) -> Result<(), SessionError> {
                unreachable!("realm selection does not reconfigure a live session")
            }
            async fn live_llm_identity(
                &self,
                _session_id: &SessionId,
            ) -> Result<SessionLlmIdentity, SessionError> {
                unreachable!("realm selection does not read the LLM identity")
            }
            async fn live_session_has_instruction_activations(
                &self,
                _session_id: &SessionId,
            ) -> Result<bool, SessionError> {
                unreachable!("realm selection does not inspect the transcript")
            }
            async fn live_session_own_operator_instruction_entry_placement(
                &self,
                _session_id: &SessionId,
            ) -> Result<meerkat_core::InstructionEntryPlacement, SessionError> {
                unreachable!("realm selection does not inspect the transcript")
            }
            async fn live_realm_id(
                &self,
                _session_id: &SessionId,
            ) -> Result<Option<RealmId>, SessionError> {
                Ok(None)
            }
            async fn live_tool_visibility_state(
                &self,
                _session_id: &SessionId,
            ) -> Result<Option<SessionToolVisibilityState>, SessionError> {
                unreachable!("realm selection does not read tool visibility")
            }
            async fn live_web_search_override(
                &self,
                _session_id: &SessionId,
            ) -> Result<meerkat_core::ToolCategoryOverride, SessionError> {
                unreachable!("realm selection does not read web-search policy")
            }
            async fn live_tool_scope_snapshot(
                &self,
                _session_id: &SessionId,
            ) -> Result<Option<meerkat_core::ToolScopeSnapshot>, SessionError> {
                unreachable!("realm selection does not read the tool scope")
            }
            async fn apply_live_llm_identity_under_runtime_turn_boundary(
                &self,
                _session_id: &SessionId,
                _client: Arc<dyn AgentLlmClient>,
                _identity: SessionLlmIdentity,
                _request_policy: meerkat_core::SessionLlmRequestPolicy,
            ) -> Result<(), SessionError> {
                unreachable!("realm selection does not mutate the LLM identity")
            }
            async fn apply_live_tool_visibility_state_under_runtime_turn_boundary(
                &self,
                _session_id: &SessionId,
                _state: Option<SessionToolVisibilityState>,
            ) -> Result<(), SessionError> {
                unreachable!("realm selection does not mutate tool visibility")
            }
            async fn persist_live_under_runtime_turn_boundary(
                &self,
                _session_id: &SessionId,
            ) -> Result<(), SessionError> {
                unreachable!("realm selection does not persist")
            }
            async fn discard_live_under_runtime_turn_boundary(
                &self,
                _session_id: &SessionId,
            ) -> Result<(), SessionError> {
                unreachable!("realm selection does not discard")
            }
            async fn live_model_routing_control_history(
                &self,
                _session_id: &SessionId,
            ) -> Result<
                meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
                SessionError,
            > {
                unreachable!("realm selection does not read the handoff log")
            }
            async fn commit_model_routing_control_record_durable_first(
                self: Arc<Self>,
                _session_id: &SessionId,
                _record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
            ) -> Result<(), SessionError> {
                unreachable!("realm selection does not commit handoff resolutions")
            }
        }

        let service_alive_at_drop = Arc::new(AtomicBool::new(false));
        let concrete = Arc::new_cyclic(|me| BoundaryService {
            me: me.clone(),
            service_alive_at_drop: Arc::clone(&service_alive_at_drop),
        });
        let service: Arc<dyn SessionRuntimeLlmReconfigureService> = concrete;
        let service_address = Arc::as_ptr(&service).cast::<()>();
        let weak = Arc::downgrade(&service);
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let host = SessionRuntimeLlmReconfigureHost {
            service: weak.clone(),
            staged_sessions: Arc::new(StagedSessionRegistry::new()),
            factory: AgentFactory::minimal(),
            auth_lease: machine.generated_auth_lease_handle(),
            default_llm_client: Arc::new(std::sync::RwLock::new(None)),
            agent_llm_client_decorator: Arc::new(std::sync::RwLock::new(None)),
            config_runtime: Arc::new(std::sync::RwLock::new(None)),
            realm_inheritance: Arc::new(std::sync::RwLock::new(None)),
        };

        let boundary = host
            .acquire_turn_finalization_boundary(&SessionId::new())
            .await
            .expect("the boundary is acquired while the service is alive");
        drop(service);

        let retained = host
            .service()
            .expect("the held boundary keeps the service reachable through the host");
        assert_eq!(
            Arc::as_ptr(&retained).cast::<()>(),
            service_address,
            "the boundary retains the exact service it was acquired from"
        );
        drop(retained);

        drop(boundary);
        assert!(
            service_alive_at_drop.load(Ordering::SeqCst),
            "the boundary drops before the service it retains"
        );
        assert!(
            weak.upgrade().is_none(),
            "nothing but the boundary kept the service alive"
        );
    }

    /// The host holds its service weakly (the service owns the machine the
    /// host is installed on). Once the service is gone, every host entry point
    /// answers with a typed `Destroyed`; none panics.
    /// A session staged before its first build has no live actor; its staged
    /// build carries the session it resumes, so a model change is judged on
    /// that session's own operator-instruction entries. A target whose wire
    /// carries no entry is refused at the plan step, typed, rather than by
    /// the build that would resume it; a target that lowers System rows only
    /// inside the leading prefix carries the entry, which the session's
    /// request places there.
    #[tokio::test]
    async fn a_staged_session_is_judged_on_the_session_its_build_resumes() {
        let service: Arc<dyn SessionRuntimeLlmReconfigureService> =
            Arc::new(RealmOnlyService { realm_id: None });
        let mut resumed = meerkat_core::Session::new();
        let session_id = resumed.id().clone();
        resumed.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("Hello"),
        ));
        resumed
            .append_operator_instruction_activation_for_test(
                "app.example",
                "tone",
                1,
                "Answer formally.",
            )
            .expect("an entry after the conversation row");
        let current = SessionLlmIdentity {
            model: "gpt-5.5".to_string(),
            provider: Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        let mut build_config = crate::AgentBuildConfig::new("gpt-5.5");
        build_config.resume_session = Some(resumed);
        let staged = Arc::new(StagedSessionRegistry::new());
        staged
            .stage(
                session_id.clone(),
                crate::StagedSlot::new_staged(
                    &session_id,
                    build_config,
                    current.clone(),
                    None,
                    None,
                    Vec::new(),
                    0,
                    0,
                    false,
                )
                .expect("a staged slot"),
            )
            .await
            .expect("stage the session");
        let temp = tempfile::tempdir().expect("tempdir");
        let mut config = Config::default();
        let mut chatgpt_realm =
            meerkat_core::RealmConfigSection::from_inline_api_keys(&[("openai", "test-key")]);
        chatgpt_realm
            .backend
            .get_mut("default_openai")
            .expect("OpenAI backend")
            .backend_kind = "chatgpt_backend".to_string();
        chatgpt_realm
            .auth
            .get_mut("default_openai")
            .expect("OpenAI auth")
            .auth_method = "managed_chatgpt_oauth".to_string();
        config
            .realm
            .insert("chatgpt_realm".to_string(), chatgpt_realm);
        config.models.custom.insert(
            "custom-prefix-model".to_string(),
            meerkat_core::config::CustomModelConfig {
                provider: Provider::OpenAI,
                display_name: None,
                context_window: Some(128_000),
                max_input_tokens: None,
                max_output_tokens: Some(16_000),
                vision: Some(false),
                web_search: Some(false),
                call_timeout_secs: None,
            },
        );
        let config_runtime = Arc::new(meerkat_core::ConfigRuntime::new(
            Arc::new(meerkat_core::MemoryConfigStore::new(
                config,
                meerkat_models::canonical(),
            )),
            temp.path().join("config_state.json"),
        ));
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let host = SessionRuntimeLlmReconfigureHost {
            service: Arc::downgrade(&service),
            staged_sessions: staged,
            factory: AgentFactory::minimal(),
            auth_lease: machine.generated_auth_lease_handle(),
            default_llm_client: Arc::new(std::sync::RwLock::new(None)),
            agent_llm_client_decorator: Arc::new(std::sync::RwLock::new(None)),
            config_runtime: Arc::new(std::sync::RwLock::new(Some(config_runtime))),
            realm_inheritance: Arc::new(std::sync::RwLock::new(None)),
        };

        // A wire that carries one leading System row takes no entry: the
        // target is refused on the session the staged build resumes.
        let chatgpt_binding = AuthBindingRef {
            realm: RealmId::parse("chatgpt_realm").expect("realm"),
            binding: meerkat_core::BindingId::parse("default_openai").expect("binding"),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let error = host
            .resolve_target_session_llm_identity_for_session(
                &session_id,
                &reconfigure_request(None, None, Some(TurnMetadataOverride::Set(chatgpt_binding))),
                &current,
            )
            .await
            .expect_err("a target that cannot carry the staged session's own entry is refused");
        assert!(
            matches!(
                &error,
                RuntimeDriverError::ValidationFailed { reason }
                    if reason.contains("cannot represent the operator-instruction entries")
            ),
            "unexpected refusal: {error:?}"
        );

        // A model that lowers System rows only inside the leading prefix
        // carries the entry: the session's request places it there.
        let target = host
            .resolve_target_session_llm_identity_for_session(
                &session_id,
                &reconfigure_request(Some("custom-prefix-model"), None, None),
                &current,
            )
            .await
            .expect("a leading-prefix-only target carries the staged session's own entry");
        assert_eq!(target.target_identity.model, "custom-prefix-model");
    }

    #[tokio::test]
    async fn a_host_whose_service_was_dropped_answers_destroyed_on_every_call() {
        let service: Arc<dyn SessionRuntimeLlmReconfigureService> =
            Arc::new(RealmOnlyService { realm_id: None });
        let weak = Arc::downgrade(&service);
        drop(service);
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let host = SessionRuntimeLlmReconfigureHost {
            service: weak,
            staged_sessions: Arc::new(StagedSessionRegistry::new()),
            factory: AgentFactory::minimal(),
            auth_lease: machine.generated_auth_lease_handle(),
            default_llm_client: Arc::new(std::sync::RwLock::new(None)),
            agent_llm_client_decorator: Arc::new(std::sync::RwLock::new(None)),
            config_runtime: Arc::new(std::sync::RwLock::new(None)),
            realm_inheritance: Arc::new(std::sync::RwLock::new(None)),
        };
        let session_id = SessionId::new();
        let destroyed = |error: RuntimeDriverError| matches!(error, RuntimeDriverError::Destroyed);
        assert!(
            host.acquire_turn_finalization_boundary(&session_id)
                .await
                .err()
                .is_some_and(destroyed)
        );
        assert!(
            host.hydrate_session_llm_state(&session_id)
                .await
                .err()
                .is_some_and(destroyed)
        );
        assert!(
            host.inspect_target_session_llm_identity(&session_id, &anthropic_identity())
                .await
                .err()
                .is_some_and(destroyed)
        );
        assert!(
            host.apply_live_session_llm_identity(&session_id, &anthropic_identity(), None)
                .await
                .err()
                .is_some_and(destroyed)
        );
        assert!(
            host.apply_live_session_tool_visibility_state(&session_id, None)
                .await
                .err()
                .is_some_and(destroyed)
        );
        assert!(
            host.persist_live_session(&session_id)
                .await
                .err()
                .is_some_and(destroyed)
        );
        assert!(
            host.discard_live_session(&session_id)
                .await
                .err()
                .is_some_and(destroyed)
        );
        assert!(
            host.load_live_session_model_routing_control_history(&session_id)
                .await
                .err()
                .is_some_and(destroyed)
        );
    }

    /// The calls services made for a host, in order: the service's name and
    /// the call.
    type AskedCalls = Arc<std::sync::Mutex<Vec<(&'static str, &'static str)>>>;

    /// A reconfigure service that holds the live session actors of `held`
    /// and writes its `name` into `asked` at every call a host makes to it
    /// for a session, except the read that says whether it holds the session.
    /// It keeps the values a host handed it.
    struct RoutingRowService {
        name: &'static str,
        held: Vec<SessionId>,
        asked: AskedCalls,
        visibility_states: std::sync::Mutex<Vec<Option<SessionToolVisibilityState>>>,
        routing_records: std::sync::Mutex<
            Vec<meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord>,
        >,
    }

    impl RoutingRowService {
        fn note(&self, call: &'static str) {
            self.asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((self.name, call));
        }
    }

    #[async_trait::async_trait]
    impl SessionRuntimeLlmReconfigureService for RoutingRowService {
        async fn acquire_runtime_turn_finalization_guard(
            &self,
            _session_id: &SessionId,
        ) -> Result<Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>, SessionError>
        {
            self.note("boundary");
            Ok(Box::new(()))
        }

        async fn synchronize_live_session_from_durable_authority(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), SessionError> {
            unreachable!("the routing rows do not hydrate a session")
        }

        async fn live_llm_identity(
            &self,
            session_id: &SessionId,
        ) -> Result<SessionLlmIdentity, SessionError> {
            if self.held.contains(session_id) {
                Ok(anthropic_identity())
            } else {
                Err(SessionError::NotFound {
                    id: session_id.clone(),
                })
            }
        }

        async fn live_session_has_instruction_activations(
            &self,
            _session_id: &SessionId,
        ) -> Result<bool, SessionError> {
            unreachable!("the routing rows do not inspect the transcript")
        }

        async fn live_session_own_operator_instruction_entry_placement(
            &self,
            _session_id: &SessionId,
        ) -> Result<meerkat_core::InstructionEntryPlacement, SessionError> {
            unreachable!("the routing rows do not inspect the transcript")
        }

        async fn live_realm_id(
            &self,
            _session_id: &SessionId,
        ) -> Result<Option<RealmId>, SessionError> {
            unreachable!("the routing rows do not select a realm")
        }

        async fn live_tool_visibility_state(
            &self,
            _session_id: &SessionId,
        ) -> Result<Option<SessionToolVisibilityState>, SessionError> {
            unreachable!("the routing rows do not read tool visibility")
        }

        async fn live_web_search_override(
            &self,
            _session_id: &SessionId,
        ) -> Result<meerkat_core::ToolCategoryOverride, SessionError> {
            unreachable!("the routing rows do not read web-search policy")
        }

        async fn live_tool_scope_snapshot(
            &self,
            _session_id: &SessionId,
        ) -> Result<Option<meerkat_core::ToolScopeSnapshot>, SessionError> {
            unreachable!("the routing rows do not read the tool scope")
        }

        async fn apply_live_llm_identity_under_runtime_turn_boundary(
            &self,
            _session_id: &SessionId,
            _client: Arc<dyn AgentLlmClient>,
            _identity: SessionLlmIdentity,
            _request_policy: meerkat_core::SessionLlmRequestPolicy,
        ) -> Result<(), SessionError> {
            unreachable!("the routing rows do not apply an identity")
        }

        async fn apply_live_tool_visibility_state_under_runtime_turn_boundary(
            &self,
            _session_id: &SessionId,
            state: Option<SessionToolVisibilityState>,
        ) -> Result<(), SessionError> {
            self.note("visibility");
            self.visibility_states
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(state);
            Ok(())
        }

        async fn persist_live_under_runtime_turn_boundary(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), SessionError> {
            self.note("persist");
            Ok(())
        }

        async fn discard_live_under_runtime_turn_boundary(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), SessionError> {
            self.note("discard");
            Ok(())
        }

        async fn live_model_routing_control_history(
            &self,
            _session_id: &SessionId,
        ) -> Result<
            meerkat_core::session::model_routing_control::SessionModelRoutingControlHistory,
            SessionError,
        > {
            self.note("history");
            Ok(Default::default())
        }

        async fn commit_model_routing_control_record_durable_first(
            self: Arc<Self>,
            _session_id: &SessionId,
            record: meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord,
        ) -> Result<(), SessionError> {
            self.note("commit");
            self.routing_records
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(record);
            Ok(())
        }
    }

    /// The default client slot a blueprint is made with, which the host it
    /// installs holds.
    type ClientSlot = Arc<std::sync::RwLock<Option<Arc<dyn LlmClient>>>>;

    /// One machine, the canonical hosts installed on it one after another,
    /// and the calls their services were asked.
    struct RoutingRows {
        machine: Arc<meerkat_runtime::MeerkatMachine>,
        asked: AskedCalls,
        /// The client slot of every install, in order.
        slots: std::sync::Mutex<Vec<ClientSlot>>,
        directory: tempfile::TempDir,
    }

    impl RoutingRows {
        fn new() -> Self {
            Self {
                machine: Arc::new(meerkat_runtime::MeerkatMachine::ephemeral()),
                asked: Arc::default(),
                slots: std::sync::Mutex::default(),
                directory: tempfile::tempdir().expect("temporary config-runtime state root"),
            }
        }

        /// Install, as a composition does, the canonical host of a new
        /// service named `name` that holds the live actors of `held`. The
        /// returned service is its only owner.
        fn install(&self, name: &'static str, held: &[&SessionId]) -> Arc<RoutingRowService> {
            let service = Arc::new(RoutingRowService {
                name,
                held: held
                    .iter()
                    .map(|session_id| (*session_id).clone())
                    .collect(),
                asked: Arc::clone(&self.asked),
                visibility_states: std::sync::Mutex::default(),
                routing_records: std::sync::Mutex::default(),
            });
            let slot = ClientSlot::default();
            self.slots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(Arc::clone(&slot));
            let builder = FactoryAgentBuilder::new(AgentFactory::minimal(), Config::default());
            SessionRuntimeLlmReconfigureHostBlueprint::new(
                &builder,
                self.directory.path().join(format!("{name}.json")),
                slot,
            )
            .install(
                &self.machine,
                Arc::clone(&service) as Arc<dyn SessionRuntimeLlmReconfigureService>,
            );
            service
        }

        /// How many of the installed hosts the machine still keeps: each
        /// host holds the client slot of its install, and these rows hold
        /// the only other reference to it.
        fn kept_hosts(&self) -> usize {
            self.slots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .filter(|slot| Arc::strong_count(slot) > 1)
                .count()
        }

        /// The host the machine asks.
        fn host(&self) -> Arc<dyn SessionLlmReconfigureHost> {
            self.machine
                .session_llm_reconfigure_host()
                .expect("a host is installed")
        }

        /// The calls made since the last read.
        fn take_asked(&self) -> Vec<(&'static str, &'static str)> {
            std::mem::take(
                &mut *self
                    .asked
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
        }
    }

    /// The machine holds one host and every composition over it installs
    /// one. Each service holds its own live session actors, so the session's
    /// reconfiguration is carried out by the host whose service holds it,
    /// whichever was installed last.
    #[tokio::test]
    async fn every_session_is_handed_to_the_host_whose_service_holds_it() {
        let rows = RoutingRows::new();
        let (one, two, three) = (SessionId::new(), SessionId::new(), SessionId::new());
        let _first = rows.install("first", &[&one]);
        let _second = rows.install("second", &[&two]);
        let _third = rows.install("third", &[&three]);
        let host = rows.host();
        for (session_id, holder) in [(&one, "first"), (&two, "second"), (&three, "third")] {
            let boundary = host
                .acquire_turn_finalization_boundary(session_id)
                .await
                .expect("the holder's boundary");
            host.load_live_session_model_routing_control_history(session_id)
                .await
                .expect("the holder reads the handoff log");
            host.persist_live_session(session_id)
                .await
                .expect("the holder persists");
            host.discard_live_session(session_id)
                .await
                .expect("the holder discards");
            drop(boundary);
            assert_eq!(
                rows.take_asked(),
                vec![
                    (holder, "boundary"),
                    (holder, "history"),
                    (holder, "persist"),
                    (holder, "discard"),
                ],
                "the session {holder}'s service holds is that service's to reconfigure"
            );
        }
    }

    /// A later host answers itself when the earlier service is gone: the
    /// earlier host then answers the typed `Destroyed` to every call, also
    /// to the read of the handoff log, which the runtime loop makes on every
    /// lap and which needs no live actor.
    #[tokio::test]
    async fn a_later_host_answers_itself_when_the_earlier_service_is_gone() {
        let rows = RoutingRows::new();
        let unheld = SessionId::new();
        let first = rows.install("first", &[]);
        let _second = rows.install("second", &[]);
        drop(first);
        let host = rows.host();
        host.load_live_session_model_routing_control_history(&unheld)
            .await
            .expect("the later host reads the handoff log itself");
        host.persist_live_session(&unheld)
            .await
            .expect("the later host answers itself");
        assert_eq!(
            rows.take_asked(),
            vec![("second", "history"), ("second", "persist")]
        );
    }

    /// A host whose own service is gone holds nothing and hands every
    /// session to the earlier host; when no service is left, the answer is
    /// the typed `Destroyed`.
    #[tokio::test]
    async fn a_host_whose_own_service_is_gone_hands_every_session_to_the_earlier_host() {
        let rows = RoutingRows::new();
        let (held, unheld) = (SessionId::new(), SessionId::new());
        let first = rows.install("first", &[&held]);
        let second = rows.install("second", &[]);
        drop(second);
        let host = rows.host();
        host.persist_live_session(&held)
            .await
            .expect("the earlier host persists the session its service holds");
        host.load_live_session_model_routing_control_history(&unheld)
            .await
            .expect("the earlier host reads the handoff log");
        assert_eq!(
            rows.take_asked(),
            vec![("first", "persist"), ("first", "history")]
        );

        drop(first);
        assert!(matches!(
            host.load_live_session_model_routing_control_history(&unheld)
                .await,
            Err(RuntimeDriverError::Destroyed)
        ));
        assert_eq!(rows.take_asked(), Vec::new());
    }

    /// A session that no live service holds is answered by the oldest host
    /// whose service is alive, not by the one installed last.
    #[tokio::test]
    async fn a_session_no_live_service_holds_is_answered_by_the_oldest_live_host() {
        let rows = RoutingRows::new();
        let unheld = SessionId::new();
        let first = rows.install("first", &[]);
        let _second = rows.install("second", &[]);
        let _third = rows.install("third", &[]);
        let host = rows.host();
        host.load_live_session_model_routing_control_history(&unheld)
            .await
            .expect("the oldest host reads the handoff log");
        assert_eq!(rows.take_asked(), vec![("first", "history")]);

        drop(first);
        host.load_live_session_model_routing_control_history(&unheld)
            .await
            .expect("the oldest live host reads the handoff log");
        assert_eq!(rows.take_asked(), vec![("second", "history")]);
    }

    /// A call that hands its value over reaches the later host's service
    /// with that value when the earlier service is gone: the earlier host
    /// was asked first and took nothing.
    #[tokio::test]
    async fn a_call_with_a_value_reaches_the_later_service_whole_when_the_earlier_is_gone() {
        use meerkat_core::image_generation::{
            SwitchTurnDuration, SwitchTurnIntent, SwitchTurnOrigin,
            SwitchTurnReasonTextDisposition, SwitchTurnRequestId,
        };
        use meerkat_core::session::model_routing_control::SessionModelRoutingControlRecord;

        let rows = RoutingRows::new();
        let unheld = SessionId::new();
        let first = rows.install("first", &[]);
        let second = rows.install("second", &[]);
        drop(first);
        let host = rows.host();

        let visibility = SessionToolVisibilityState {
            active_revision: 7,
            ..Default::default()
        };
        let record = SessionModelRoutingControlRecord::request(
            SwitchTurnRequestId::new(uuid::Uuid::from_u128(7)),
            meerkat_core::lifecycle::RunId::new(),
            SwitchTurnIntent {
                target_model: meerkat_core::lifecycle::run_primitive::ModelId::new("gpt-5.5"),
                duration: SwitchTurnDuration::UntilChanged,
                origin: SwitchTurnOrigin::Model {
                    reason: SwitchTurnReasonTextDisposition::NotProvided,
                },
            },
        )
        .expect("the request record of a committed model change");

        host.apply_live_session_tool_visibility_state(&unheld, Some(visibility.clone()))
            .await
            .expect("the later host applies the visibility state itself");
        host.commit_session_model_routing_control_record_durable_first(&unheld, record.clone())
            .await
            .expect("the later host commits the record itself");

        assert_eq!(
            rows.take_asked(),
            vec![("second", "visibility"), ("second", "commit")]
        );
        assert_eq!(
            *second
                .visibility_states
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![Some(visibility)]
        );
        assert_eq!(
            *second
                .routing_records
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![record]
        );
    }

    /// A host is kept only while its service lives. A process that composes
    /// a service for each piece of work over the machine of a longer-lived
    /// one, and drops it when the work ends, keeps the base service's host
    /// and the hosts of the work still running, however many came and went:
    /// the next call finds the session's holder among those. When no service
    /// is left, one host stays to answer that its service is gone.
    #[tokio::test]
    async fn a_host_is_kept_only_while_its_service_lives() {
        let rows = RoutingRows::new();
        let held = SessionId::new();
        let base = rows.install("base", &[&held]);
        for _ in 0..8 {
            drop(rows.install("ended work", &[]));
        }
        let running = rows.install("running work", &[]);
        let host = rows.host();

        host.persist_live_session(&held)
            .await
            .expect("the base service persists its session");
        assert_eq!(rows.take_asked(), vec![("base", "persist")]);
        assert_eq!(
            rows.kept_hosts(),
            2,
            "the hosts of the eight ended services are not kept"
        );

        drop(running);
        host.persist_live_session(&held)
            .await
            .expect("the base service persists its session");
        assert_eq!(rows.take_asked(), vec![("base", "persist")]);
        assert_eq!(rows.kept_hosts(), 1, "only the base service's host is kept");

        drop(base);
        assert!(matches!(
            host.persist_live_session(&held).await,
            Err(RuntimeDriverError::Destroyed)
        ));
        assert_eq!(
            rows.kept_hosts(),
            1,
            "one host stays to answer that its service is gone"
        );
    }

    #[tokio::test]
    async fn embedded_blueprint_reads_store_updates_after_construction() {
        let initial_snapshot = Config {
            max_tokens: Some(11),
            ..Config::default()
        };
        let config_at_construction = Config {
            max_tokens: Some(22),
            ..Config::default()
        };
        let live_store = Arc::new(meerkat_core::MemoryConfigStore::new(
            config_at_construction,
            meerkat_models::canonical(),
        ));
        let builder = FactoryAgentBuilder::new_with_config_store(
            AgentFactory::minimal(),
            initial_snapshot,
            live_store.clone(),
        );
        let temp = tempfile::tempdir().expect("temporary config-runtime state root");
        let blueprint = SessionRuntimeLlmReconfigureHostBlueprint::new(
            &builder,
            temp.path().join("config_state.json"),
            Arc::new(std::sync::RwLock::new(None)),
        );

        let updated = Config {
            max_tokens: Some(33),
            ..Config::default()
        };
        live_store
            .set(updated)
            .await
            .expect("update canonical config store after blueprint construction");

        let snapshot = blueprint
            .config_runtime()
            .get()
            .await
            .expect("blueprint config runtime reads canonical store");
        assert_eq!(snapshot.config.max_tokens, Some(33));
    }

    #[tokio::test]
    async fn embedded_blueprint_lowers_snapshot_only_builder_to_memory_store() {
        let snapshot = Config {
            max_tokens: Some(44),
            ..Config::default()
        };
        let builder = FactoryAgentBuilder::new(AgentFactory::minimal(), snapshot);
        let temp = tempfile::tempdir().expect("temporary config-runtime state root");
        let blueprint = SessionRuntimeLlmReconfigureHostBlueprint::new(
            &builder,
            temp.path().join("config_state.json"),
            Arc::new(std::sync::RwLock::new(None)),
        );

        let snapshot = blueprint
            .config_runtime()
            .get()
            .await
            .expect("snapshot-only blueprint config runtime");
        assert_eq!(snapshot.config.max_tokens, Some(44));
    }

    #[test]
    fn model_only_reconfigure_uses_catalog_provider_and_clears_stale_binding() {
        let current = anthropic_identity();
        let request = reconfigure_request(Some("gpt-5.5"), None, None);

        let resolved =
            resolve_reconfigure_target_llm_identity(&model_registry(), &current, &request)
                .expect("catalog-owned model-only switch");

        assert_eq!(resolved.model, "gpt-5.5");
        assert_eq!(resolved.provider, Provider::OpenAI);
        assert!(
            resolved.auth_binding.is_none(),
            "provider switches must not inherit a binding from the previous provider"
        );
    }

    #[test]
    fn provider_switch_preserves_shared_credential_account_route() {
        let account =
            meerkat_core::CredentialAccountId::parse("github_copilot").expect("valid account");
        let mut section = meerkat_core::RealmConfigSection::default();
        for (route, provider, backend_kind, auth_method) in [
            (
                "copilot_anthropic",
                Provider::Anthropic,
                "copilot",
                "github_copilot_oauth",
            ),
            (
                "copilot_openai",
                Provider::OpenAI,
                "copilot",
                "github_copilot_oauth",
            ),
        ] {
            section.backend.insert(
                route.to_string(),
                meerkat_core::BackendProfileConfig {
                    provider: provider.as_str().to_string(),
                    backend_kind: backend_kind.to_string(),
                    base_url: None,
                    options: serde_json::Value::Null,
                    server: None,
                },
            );
            section.auth.insert(
                route.to_string(),
                meerkat_core::AuthProfileConfig {
                    provider: provider.as_str().to_string(),
                    auth_method: auth_method.to_string(),
                    source: meerkat_core::CredentialSourceSpec::ManagedStore,
                    constraints: meerkat_core::AuthConstraints {
                        allow_interactive_login: true,
                        ..Default::default()
                    },
                    metadata_defaults: Default::default(),
                },
            );
            section.binding.insert(
                route.to_string(),
                meerkat_core::ProviderBindingConfig {
                    backend_profile: route.to_string(),
                    auth_profile: route.to_string(),
                    credential_account: Some(account.clone()),
                    default_model: None,
                    policy: Default::default(),
                    provider_default: false,
                },
            );
        }
        let mut config = Config::default();
        config.realm.insert("global".to_string(), section);
        let current = SessionLlmIdentity {
            model: "claude-sonnet-4-5".to_string(),
            provider: Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: Some(AuthBindingRef {
                realm: RealmId::global(),
                binding: BindingId::parse("copilot_anthropic").unwrap(),
                profile: None,
                origin: BindingOrigin::Configured,
            }),
        };
        let request = reconfigure_request(Some("gpt-5.5"), None, None);
        let mut target =
            resolve_reconfigure_target_llm_identity(&model_registry(), &current, &request)
                .expect("catalog provider switch");

        preserve_credential_account_affinity(&config, &current, &request, &mut target)
            .expect("shared account route");

        assert_eq!(
            target
                .auth_binding
                .as_ref()
                .map(|binding| binding.binding.as_str()),
            Some("copilot_openai")
        );
    }

    #[test]
    fn same_provider_without_explicit_binding_inherits_durable_binding() {
        let current = anthropic_identity();
        let request = reconfigure_request(Some("claude-opus-4-8"), None, None);

        let resolved =
            resolve_reconfigure_target_llm_identity(&model_registry(), &current, &request)
                .expect("same-provider model-only switch");

        assert_eq!(resolved.provider, Provider::Anthropic);
        assert_eq!(resolved.auth_binding, Some(anthropic_binding()));
    }

    #[test]
    fn explicit_clear_drops_binding_even_without_provider_change() {
        let current = anthropic_identity();
        let request = reconfigure_request(None, None, Some(TurnMetadataOverride::Clear));

        let resolved =
            resolve_reconfigure_target_llm_identity(&model_registry(), &current, &request)
                .expect("explicit auth clear");

        assert!(resolved.auth_binding.is_none());
    }

    #[test]
    fn explicit_set_overrides_binding_across_provider_change() {
        let current = anthropic_identity();
        let target = AuthBindingRef {
            realm: RealmId::parse("tenant_b").unwrap(),
            binding: BindingId::parse("openai_default").unwrap(),
            profile: None,
            origin: BindingOrigin::Configured,
        };
        let request = reconfigure_request(
            Some("gpt-5.5"),
            None,
            Some(TurnMetadataOverride::Set(target.clone())),
        );

        let resolved =
            resolve_reconfigure_target_llm_identity(&model_registry(), &current, &request)
                .expect("explicit auth binding on catalog-owned switch");

        assert_eq!(resolved.provider, Provider::OpenAI);
        assert_eq!(resolved.auth_binding, Some(target));
    }
}
