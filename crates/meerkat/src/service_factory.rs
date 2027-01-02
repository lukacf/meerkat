//! Factory-backed SessionAgent and SessionAgentBuilder implementations.
//!
//! Bridges `AgentFactory::build_agent()` into the `SessionAgent`/`SessionAgentBuilder`
//! traits so any surface can create a `SessionService` backed by the standard factory.

use async_trait::async_trait;
use meerkat_core::Config;
#[cfg(not(target_arch = "wasm32"))]
use meerkat_core::ConfigStore;
use meerkat_core::Session;
use meerkat_core::comms::{CommsCommand, PeerDirectoryEntry, SendError, SendReceipt};
use meerkat_core::event::AgentEvent;
use meerkat_core::service::{CreateSessionRequest, SessionError, TurnToolOverlay};
use meerkat_core::types::{
    AssistantBlock, HandlingMode, Message, RunResult, SessionId, StopReason, Usage,
};
use meerkat_session::EphemeralSessionService;
use meerkat_session::ephemeral::{
    HeadCanonicalRuntimeBoundaryAcknowledgeOutcome, HeadCanonicalRuntimeBoundaryAuthority,
    HeadCanonicalRuntimeBoundaryPrepareRequest, ObservedSessionTailKind,
    PreparedHeadCanonicalRuntimeBoundary, SessionAgent, SessionAgentBuilder,
    SessionAgentResumeInput, SessionAgentTurnInput, SessionSnapshot,
    SessionTranscriptAuthoritySnapshot,
};
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::{mpsc, watch};
#[cfg(target_arch = "wasm32")]
use tokio_with_wasm::alias::sync::{mpsc, watch};

#[cfg(feature = "session-store")]
use crate::PersistenceBundle;
use crate::{AgentBuildConfig, AgentFactory, BuildAgentError, DynAgent};
use meerkat_client::LlmClient;

/// Wrapper around [`DynAgent`] implementing [`SessionAgent`].
pub struct FactoryAgent {
    agent: DynAgent,
    /// Session-context DSL handle, carried through from `SessionRuntimeBindings`
    /// when the factory runs in `SessionOwned` mode. The session task uses it
    /// to fire `AdvanceSessionContext` on every canonical session-truth
    /// mutation (W2-E / issue #264). `None` on `StandaloneEphemeral` builds.
    session_context: Option<Arc<dyn meerkat_core::handles::SessionContextHandle>>,
    /// Small actor-local acknowledgement carrier for the exact prepared
    /// head-canonical successor. No Session clone or full document is parked.
    pending_head_canonical_boundary: Option<PendingFactoryHeadCanonicalBoundary>,
    /// Bounded exact receipt retained only until the next successor is
    /// prepared, allowing component roots to retry a lost acknowledgement.
    acknowledged_head_canonical_boundary: Option<PendingFactoryHeadCanonicalBoundary>,
}

#[derive(Clone)]
struct PendingFactoryHeadCanonicalBoundary {
    authority: HeadCanonicalRuntimeBoundaryAuthority,
    observed_head_token: Option<String>,
    request_projection_token: String,
    /// Shared head-only carrier plus small receipt facts. Cloning it is one
    /// Arc bump for the mutation; it neither clones nor retains a
    /// Session/whole document.
    prepared: PreparedHeadCanonicalRuntimeBoundary,
}

/// What the account behind a build's route stated about the build's model,
/// as the session error's typed refusal: a model it does not offer, lists
/// with a policy that is not enabled, lists with no endpoints, or offers
/// only on endpoints Meerkat does not speak. `None` for a model list that
/// is not loaded (the account states nothing about the model) and for a
/// statement this build does not know.
fn session_account_model_refusal(
    refusal: &meerkat_llm_core::provider_runtime::AccountModelRefusal,
    provider: Option<meerkat_core::Provider>,
    auth_binding: Option<&meerkat_core::AuthBindingRef>,
) -> Option<meerkat_core::service::SessionAccountModelRefusal> {
    use meerkat_core::service::{
        SessionAccountModelRefusal as Typed, SessionAccountModelRefusalReason as Reason,
    };
    use meerkat_llm_core::provider_runtime::AccountModelRefusal as Stated;

    let mut typed = match refusal {
        Stated::NotOffered {
            model, available, ..
        } => Typed::new(Reason::NotOffered, model.clone()).with_available(available.clone()),
        Stated::PolicyNotEnabled { model, state, .. } => {
            Typed::new(Reason::PolicyNotEnabled, model.clone()).with_policy_state(state.clone())
        }
        Stated::NoEndpoints { model, .. } => Typed::new(Reason::NoEndpoints, model.clone()),
        Stated::UnsupportedEndpoints { model, .. } => {
            Typed::new(Reason::UnsupportedEndpoints, model.clone())
        }
        _ => return None,
    };
    if let Some(provider) = provider {
        typed = typed.with_provider(provider);
    }
    if let Some(binding) = auth_binding {
        typed = typed.with_binding(binding.realm.clone(), binding.binding.clone());
    }
    Some(typed)
}

/// How a sentence names the account behind a build's route: by the binding
/// the request named, never by the credential's identity.
fn account_behind(
    realm: Option<&meerkat_core::RealmId>,
    binding: Option<&meerkat_core::BindingId>,
) -> String {
    match (realm, binding) {
        (Some(realm), Some(binding)) => {
            format!("the account behind {}/{}", realm.as_str(), binding.as_str())
        }
        _ => "the account behind the route".to_string(),
    }
}

/// The sentence of a typed account refusal, as the session error's text:
/// what the account stated about the model, with the ids it offers. The
/// account is named by the binding the request named ([`account_behind`]).
/// People read it; a caller reads the typed data.
fn account_model_refusal_sentence(
    typed: &meerkat_core::service::SessionAccountModelRefusal,
) -> String {
    use meerkat_core::service::SessionAccountModelRefusalReason as Reason;

    let account = account_behind(typed.realm_id.as_ref(), typed.binding_id.as_ref());
    let model = typed.model.as_str();
    let stated = match typed.reason {
        Reason::NotOffered if typed.available.is_empty() => {
            format!("does not offer model '{model}'")
        }
        Reason::NotOffered => format!(
            "does not offer model '{model}'; it offers: {}",
            typed.available.join(", ")
        ),
        Reason::PolicyNotEnabled => match typed.policy_state.as_deref() {
            Some(state) => {
                format!("lists model '{model}' with policy state '{state}', not 'enabled'")
            }
            None => format!("lists model '{model}' with a policy that is not enabled"),
        },
        Reason::NoEndpoints => format!("lists model '{model}' with no endpoints"),
        Reason::UnsupportedEndpoints => {
            format!("offers model '{model}' on no endpoint Meerkat speaks")
        }
        _ => format!("does not serve model '{model}'"),
    };
    format!("account model refused: {account} {stated}")
}

/// The sentence of an account statement that refuses nothing about the
/// caller's choice of model: its model list is not loaded, so it cannot
/// define the model. Written from the statement's typed members, with the
/// account named by the binding the request named ([`account_behind`]). A
/// statement this build does not know says only that the account cannot
/// serve the model.
fn account_model_statement_sentence(
    stated: &meerkat_llm_core::provider_runtime::AccountModelRefusal,
    auth_binding: Option<&meerkat_core::AuthBindingRef>,
) -> String {
    use meerkat_llm_core::provider_runtime::AccountModelRefusal as Stated;

    let account = account_behind(
        auth_binding.map(|binding| &binding.realm),
        auth_binding.map(|binding| &binding.binding),
    );
    match stated {
        Stated::ModelsUnavailable { model, .. } => format!(
            "account model refused: the model list of {account} is not available, so it cannot \
             define model '{model}'; retry once the list loads"
        ),
        _ => format!("account model refused: {account} cannot serve the requested model"),
    }
}

/// `auth_failure_detail` is what the provider runtime stated for the
/// build's provider-auth failure, taken from the build's slot
/// ([`AgentFactory::with_auth_failure_detail_slot`]); it is used only for
/// such a failure.
fn build_agent_error_to_session_error(
    error: BuildAgentError,
    provider: Option<meerkat_core::Provider>,
    auth_binding: Option<&meerkat_core::AuthBindingRef>,
    auth_failure_detail: Option<meerkat_core::AuthFailureDetail>,
) -> SessionError {
    match error {
        BuildAgentError::SessionRestore(record) => SessionError::restore_rejected(record),
        BuildAgentError::RuntimeProfile(refusal) => SessionError::CapabilityUnavailable(refusal),
        #[cfg(feature = "comms")]
        BuildAgentError::SessionIdentityInUse(session_id) => SessionError::Agent(
            meerkat_core::error::AgentError::SessionIdentityInUse(session_id),
        ),
        BuildAgentError::LlmClient(meerkat_client::FactoryError::ProviderAuth(
            meerkat_llm_core::provider_runtime::ProviderAuthError::Auth(auth_error),
        )) => match provider {
            Some(provider) => {
                let kind = auth_error.kind();
                tracing::warn!(
                    provider = %provider.as_str(),
                    auth_kind = %kind.as_str(),
                    "provider authentication prevented session materialization"
                );
                SessionError::provider_auth_failure_with_detail(
                    meerkat_core::service::SessionProviderAuthFailure {
                        kind,
                        provider,
                        realm_id: auth_binding.map(|binding| binding.realm.clone()),
                        binding_id: auth_binding.map(|binding| binding.binding.clone()),
                    },
                    auth_failure_detail,
                )
            }
            None => SessionError::build_llm_identity_unresolvable(format!(
                "provider authentication failed: {}",
                auth_error.kind().as_str()
            )),
        },
        BuildAgentError::LlmClient(meerkat_client::FactoryError::ConnectionTarget(
            meerkat_core::ConnectionTargetError::NoCredentialAccountRoute { provider, account },
        )) => SessionError::credential_account_route_failure(
            meerkat_core::service::SessionCredentialAccountRouteFailure {
                provider,
                realm_id: account.realm,
                account: account.account,
            },
        ),
        BuildAgentError::LlmClient(meerkat_client::FactoryError::AccountModel(refusal)) => {
            // The account's own statement, typed: a model it does not serve
            // is the caller's choice of model. A statement that refuses
            // nothing about that choice (its model list is not loaded)
            // keeps the answer of any other client build failure. Either
            // sentence is written from typed members and names the
            // request's binding, not the credential's identity. Nothing is
            // read from the text.
            match session_account_model_refusal(&refusal, provider, auth_binding) {
                Some(typed) => {
                    let message = account_model_refusal_sentence(&typed);
                    SessionError::account_model_refused(typed, message)
                }
                None => SessionError::build_llm_identity_unresolvable(
                    account_model_statement_sentence(&refusal, auth_binding),
                ),
            }
        }
        BuildAgentError::LlmClient(error) => {
            SessionError::build_llm_identity_unresolvable(error.to_string())
        }
        BuildAgentError::DeclaredToolUnknown(unknown) => SessionError::Agent(
            meerkat_core::error::AgentError::DeclaredToolUnknown(unknown),
        ),
        BuildAgentError::GrantGate(refusal) => SessionError::Agent(
            meerkat_core::error::AgentError::ToolGrantGateRefused(Box::new(refusal)),
        ),
        BuildAgentError::ReasoningEffortRefused(refusal) => SessionError::Agent(
            meerkat_core::error::AgentError::ReasoningEffortRefused(refusal),
        ),
        other => SessionError::Agent(meerkat_core::error::AgentError::BuildError(
            other.to_string(),
        )),
    }
}

impl FactoryAgent {
    fn account_realtime_transcript(&self, outcome: &meerkat_core::RealtimeTranscriptApplyOutcome) {
        for materialized in &outcome.materialized_messages {
            if let meerkat_core::RealtimeTranscriptMaterializedMessage::Assistant {
                usage: Some(usage),
                ..
            } = materialized
            {
                self.agent.budget().record_turn_usage(usage);
            }
        }
    }

    /// Access the underlying agent.
    pub fn agent(&self) -> &DynAgent {
        &self.agent
    }

    /// Access the underlying agent mutably.
    pub fn agent_mut(&mut self) -> &mut DynAgent {
        &mut self.agent
    }

    /// Access the current session for inspection.
    pub fn session(&self) -> &Session {
        self.agent.session()
    }

    /// Send a canonical comms command through the wrapped agent runtime.
    pub async fn send(&self, cmd: CommsCommand) -> Result<SendReceipt, SendError> {
        self.agent.send_comms(cmd).await
    }

    /// List peers discoverable to this agent runtime.
    pub async fn peers(&self) -> Vec<PeerDirectoryEntry> {
        match self.agent.comms() {
            Some(runtime) => runtime.peers().await,
            None => Vec::new(),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl SessionAgent for FactoryAgent {
    async fn release_owned_resources(&mut self) {
        self.agent.release_owned_resources().await;
    }

    fn tool_application_executor(&self) -> Option<meerkat_core::ToolApplicationExecutor> {
        Some(self.agent.tool_application_executor())
    }

    fn settle_tool_application(
        &mut self,
        outcome: meerkat_core::ToolApplicationExecutionOutcome,
    ) -> meerkat_session::ephemeral::ToolApplicationSessionSettlement {
        let failures = outcome.settlement_failures();
        let (result, dirty) = self.agent.settle_tool_application(outcome).into_parts();
        (result, dirty, failures)
    }

    fn publish_idle_tool_application_observations(&self) {
        self.agent.publish_idle_tool_application_observations();
    }

    fn tool_application_observation_reader(
        &self,
    ) -> Option<meerkat_core::tool_application::ToolApplicationObservationReader> {
        Some(self.agent.tool_application_observation_reader())
    }

    fn validate_live_bridge_member_eligibility(
        &self,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.validate_noncommitting_live_bridge_eligibility()
    }

    fn validate_live_bridge_operation(
        &self,
        request: &meerkat_session::LiveBridgeSessionOperationRequest,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.validate_noncommitting_live_bridge_policy()?;
        if request.operation_id.as_ref() != request.dispatch_admission.operation_id() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "live bridge operation id does not match its sealed dispatch admission".to_string(),
            ));
        }
        if request.snapshot.id() != self.agent.session().id() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "live bridge snapshot does not belong to this durable member session".to_string(),
            ));
        }
        let admitted_revision = request
            .snapshot
            .canonical_context_revision()
            .map_err(|error| meerkat_core::error::AgentError::ConfigError(error.to_string()))?;
        request.run_permit.validate_binding(
            request.operation_id.as_ref(),
            request.snapshot.id(),
            &admitted_revision,
        )?;
        let current_revision = self
            .agent
            .session()
            .canonical_context_revision()
            .map_err(|error| meerkat_core::error::AgentError::ConfigError(error.to_string()))?;
        if admitted_revision != current_revision {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "live bridge snapshot revision is no longer the durable member head".to_string(),
            ));
        }
        Ok(())
    }

    fn prepare_live_bridge_operation(
        &self,
        request: meerkat_session::LiveBridgeSessionOperationRequest,
        cancellation: watch::Receiver<bool>,
    ) -> Result<meerkat_session::LiveBridgePreparedSessionOperation, meerkat_core::error::AgentError>
    {
        self.agent.prepare_live_bridge_noncommitting(
            request.snapshot,
            request.semantic_request,
            request.dispatch_admission,
            request.run_permit,
            cancellation,
        )
    }

    async fn run_with_events(
        &mut self,
        prompt: meerkat_core::types::ContentInput,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        self.agent.run_with_events(prompt, event_tx).await
    }

    async fn reconcile_runtime_compaction_projections(
        &mut self,
        intents: &[meerkat_core::CompactionProjectionIntent],
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent
            .reconcile_runtime_compaction_projections(intents)
            .await
    }

    async fn settle_inflight_sticky_model_fallback(
        &mut self,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.settle_inflight_sticky_model_fallback().await
    }

    async fn abort_uncommitted_compaction_projections(
        &mut self,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.abort_uncommitted_compaction_projections().await
    }

    fn take_runtime_terminal_failure_witness(
        &mut self,
    ) -> Result<Option<meerkat_core::TurnErrorMetadata>, meerkat_core::error::AgentError> {
        self.agent.take_runtime_terminal_failure_witness()
    }

    async fn run_turn_with_events(
        &mut self,
        input: SessionAgentTurnInput,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        // handling_mode and render_metadata are runtime-owned semantics.
        // The runtime routes Queue/Steer BEFORE calling the executor, so by
        // the time this method runs the routing decision is already made.
        // Reject if a non-runtime caller attempts to use these — they cannot
        // be honored on the direct path and silent flattening violates §5.
        if input.handling_mode != HandlingMode::Queue {
            return Err(meerkat_core::error::AgentError::ConfigError(format!(
                "handling_mode {:?} requires a runtime-backed surface; direct session-service path supports Queue only",
                input.handling_mode,
            )));
        }
        if input.render_metadata.is_some() {
            return Err(meerkat_core::error::AgentError::ConfigError(
                "render_metadata requires a runtime-backed surface; direct session-service path does not support it".to_string(),
            ));
        }
        self.agent.set_runtime_execution_kind(input.execution_kind);
        self.agent
            .set_active_turn_request_contexts(input.request_contexts);
        self.agent
            .run_with_events_and_work_authorization(
                input.prompt,
                input.typed_turn_appends,
                input.injected_context,
                input.transcript_identity,
                event_tx,
                input.work_authorization,
            )
            .await
    }

    async fn run_pending_with_events(
        &mut self,
        transcript_identity: Option<meerkat_core::types::TranscriptMessageIdentity>,
        execution_kind: Option<meerkat_core::lifecycle::RuntimeExecutionKind>,
        request_contexts: Vec<meerkat_core::lifecycle::TurnRequestContext>,
        work_authorization: Option<meerkat_core::WorkAuthorizationContext>,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        self.agent.set_runtime_execution_kind(execution_kind);
        self.agent
            .set_active_transcript_identity(transcript_identity);
        self.agent
            .set_active_turn_request_contexts(request_contexts);
        self.agent
            .run_pending_with_events_and_work_authorization(event_tx, work_authorization)
            .await
    }

    async fn resume_run_with_events(
        &mut self,
        input: SessionAgentResumeInput,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        // The runtime resumes the run its registration found open; the
        // session it seeded the actor from must carry that run's cursor.
        let cursor = self
            .agent
            .session()
            .try_run_cursor()
            .map_err(|error| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "the session's run cursor is unreadable: {error}"
                ))
            })?
            .ok_or_else(|| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "run {} was dispatched to resume, but the session carries no run cursor",
                    input.run_id
                ))
            })?;
        if cursor.run_id != input.run_id {
            return Err(meerkat_core::error::AgentError::InternalError(format!(
                "run {} was dispatched to resume, but the session's run cursor names run {}",
                input.run_id, cursor.run_id
            )));
        }
        self.agent.set_runtime_execution_kind(Some(
            meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun,
        ));
        self.agent
            .set_active_transcript_identity(input.transcript_identity);
        self.agent
            .set_active_turn_request_contexts(input.request_contexts);
        self.agent
            .resume_run(
                cursor,
                input.receipt,
                Some(event_tx),
                input.work_authorization,
                input.interrupted_calls,
            )
            .await
    }

    fn set_run_start_input_ids(&mut self, input_ids: Vec<meerkat_core::lifecycle::InputId>) {
        self.agent.set_run_start_input_ids(input_ids);
    }

    fn set_run_start_interrupted_calls(
        &mut self,
        calls: Option<&[meerkat_core::tool_process::InterruptedToolCall]>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.set_run_start_interrupted_calls(calls);
        Ok(())
    }

    fn clear_work_authorization(&mut self) {
        self.agent.clear_work_authorization();
    }

    fn set_skill_references(&mut self, refs: Option<Vec<meerkat_core::skills::SkillKey>>) {
        self.agent.pending_skill_references = refs;
    }

    fn set_turn_tool_overlay(
        &mut self,
        overlay: Option<TurnToolOverlay>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        // A WorkGraph attention overlay is taken as this agent's own tools
        // allow (`workgraph_attention_overlay_for_session_tools`).
        let overlay = overlay.map(|overlay| match self.agent.tool_scope_snapshot() {
            Some(scope) => crate::surface::workgraph_attention_overlay_for_session_tools(
                overlay,
                &scope.known_base_names,
            ),
            None => overlay,
        });
        self.agent
            .set_turn_tool_overlay(overlay)
            .map_err(|error| meerkat_core::error::AgentError::ConfigError(error.to_string()))
    }

    fn set_turn_request_reasoning(
        &mut self,
        disposition: Option<meerkat_core::lifecycle::run_primitive::ReasoningBatchDisposition>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.set_active_turn_request_reasoning(disposition);
        Ok(())
    }

    fn apply_pending_tool_results(
        &mut self,
        results: Vec<meerkat_core::ToolResult>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        if self
            .agent
            .apply_pending_callback_tool_results(results.clone())?
        {
            return Ok(());
        }
        if results.is_empty() {
            return Ok(());
        }
        self.agent
            .session_mut()
            .push(Message::tool_results(results));
        Ok(())
    }

    async fn retire_mcp_server(
        &mut self,
        attempt: &meerkat_core::mcp_attachment::McpAttachmentAttempt,
    ) -> Result<(), meerkat_core::mcp_attachment::LiveMcpAttachError> {
        self.agent.retire_mcp_server(attempt).await
    }

    async fn attach_mcp_server(
        &mut self,
        attachment: meerkat_core::mcp_attachment::LiveMcpAttachment,
    ) -> Result<
        meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
        meerkat_core::mcp_attachment::LiveMcpAttachError,
    > {
        match self.agent.live_mcp_attachment() {
            Some(surface) => Arc::clone(surface).attach(attachment).await,
            None => Err(meerkat_core::mcp_attachment::LiveMcpAttachError::Unsupported),
        }
    }

    fn pin_controller_client(&self) -> Option<meerkat_core::ControllerModelClient> {
        let controller = self.agent.pin_controller_client()?;
        let identity = self.agent.session().session_metadata()?.llm_identity();
        let selection = controller.selection();
        (selection.model() == identity.model
            && selection.provider() == identity.provider
            && selection.self_hosted_server_id() == identity.self_hosted_server_id.as_deref()
            && selection.auth_binding() == identity.auth_binding.as_ref())
        .then_some(controller)
    }

    fn replace_client(
        &mut self,
        client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.replace_client(client)
    }

    fn hot_swap_llm_identity(
        &mut self,
        client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
        identity: meerkat_core::SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent
            .hot_swap_llm_identity(client, identity, request_policy)
    }

    fn update_keep_alive(&mut self, keep_alive: bool) {
        if let Some(mut metadata) = self.agent.session().session_metadata() {
            metadata.keep_alive = keep_alive;
            if let Err(e) = self.agent.session_mut().set_session_metadata(metadata) {
                tracing::warn!(error = %e, "failed to update keep_alive in session metadata");
            }
        }
    }

    fn apply_mcp_attachment_intent(
        &mut self,
        mutation: meerkat_core::McpAttachmentIntentMutation,
    ) -> Result<meerkat_core::McpAttachmentIntentRecorded, meerkat_core::error::AgentError> {
        self.agent
            .session_mut()
            .apply_mcp_attachment_intent_mutation(mutation)
            .map_err(|err| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to record MCP attachment intent in session build state: {err}"
                ))
            })
    }

    fn update_mob_tool_authority_context(
        &mut self,
        authority_context: Option<meerkat_core::service::MobToolAuthorityContext>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent
            .session_mut()
            .set_mob_tool_authority_context(authority_context)
            .map_err(|err| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to update mob tool authority context in session metadata: {err}"
                ))
            })
    }

    fn append_system_messages(
        &mut self,
        contents: Vec<String>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        for content in contents {
            self.agent.session_mut().append_system_message(content);
        }
        Ok(())
    }

    fn append_system_message_control(
        &mut self,
        req: meerkat_core::AppendSystemContextRequest,
    ) -> Result<meerkat_core::service::AppendSystemContextStatus, meerkat_core::error::AgentError>
    {
        self.agent
            .session_mut()
            .append_system_message_control_idempotent(
                req.content.render_text(),
                req.source,
                req.idempotency_key,
                meerkat_core::types::message_timestamp_now(),
            )
            .map_err(|error| match error {
                meerkat_core::session::SystemMessageAppendError::CallbackBatchPending => {
                    meerkat_core::error::AgentError::ControlAppendBlockedByCallbackBatch
                }
                other => meerkat_core::error::AgentError::ConfigError(other.to_string()),
            })
    }

    fn append_governed_system_context(
        &mut self,
        control: meerkat_core::service::SystemContextAppendControl,
    ) -> Result<meerkat_core::AppendSystemContextResult, meerkat_core::SessionControlError> {
        control.apply(self.agent.session_mut())
    }

    fn append_system_notice_control(
        &mut self,
        record: meerkat_core::types::SystemNoticeRecord,
    ) -> Result<meerkat_core::service::AppendSystemContextStatus, meerkat_core::error::AgentError>
    {
        Ok(self.agent.session_mut().append_system_notice_once(record))
    }

    fn activate_instruction_control(
        &mut self,
        request: meerkat_core::InstructionActivationRequest,
    ) -> Result<meerkat_core::InstructionActivationMutation, meerkat_core::InstructionActivationError>
    {
        self.agent.session_mut().activate_instruction(request)
    }

    fn set_session_instruction_control(
        &mut self,
        write: meerkat_core::SessionInstructionWrite,
    ) -> Result<
        meerkat_core::SessionInstructionReceipt,
        meerkat_core::service::SessionInstructionError,
    > {
        self.agent
            .session_mut()
            .set_session_instruction(write)
            .map_err(meerkat_core::service::SessionInstructionError::from)
    }

    fn record_instruction_target_control(
        &mut self,
        record: meerkat_core::InstructionTargetRecord,
    ) -> Result<
        meerkat_core::InstructionRecordReceipt,
        meerkat_core::service::SessionInstructionError,
    > {
        // A mob's delivery: a target the session's own host wrote before
        // the mob seated it (an attach) is the mob's from its first delivery.
        self.agent
            .session_mut()
            .record_instruction_target(record)
            .map_err(meerkat_core::service::SessionInstructionError::from)
    }

    fn release_instruction_target_control(
        &mut self,
        mob_id: &str,
    ) -> Result<
        meerkat_core::InstructionReleaseDisposition,
        meerkat_core::service::SessionInstructionError,
    > {
        self.agent
            .session_mut()
            .release_instruction_target(mob_id)
            .map_err(meerkat_core::service::SessionInstructionError::from)
    }

    fn apply_run_start_operator_instructions(
        &mut self,
        run_start: meerkat_core::InstructionRunStart,
        run_id: Option<meerkat_core::lifecycle::RunId>,
    ) -> Result<meerkat_core::RunStartInstructionOutcome, meerkat_core::error::AgentError> {
        self.agent
            .apply_run_start_operator_instructions(run_start, run_id)
    }

    fn conclude_run_start_operator_instructions(
        &mut self,
    ) -> Result<bool, meerkat_core::error::AgentError> {
        self.agent.conclude_run_start_operator_instructions()
    }

    fn stage_external_tool_filter(
        &mut self,
        filter: meerkat_core::ToolFilter,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent
            .stage_external_tool_filter(filter)
            .map(|_| ())
            .map_err(|error| meerkat_core::error::AgentError::ConfigError(error.to_string()))
    }

    fn set_tool_visibility_state(
        &mut self,
        state: Option<meerkat_core::SessionToolVisibilityState>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        let visibility_state = state.clone().unwrap_or_default();
        self.agent
            .tool_scope()
            .set_visibility_state(visibility_state)
            .map_err(|err| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to replace tool visibility state on live scope: {err}"
                ))
            })?;
        if let Some(state) = state {
            let authorized_state = self
                .agent
                .tool_scope()
                .authorized_visibility_state()
                .map_err(|err| {
                    meerkat_core::error::AgentError::InternalError(format!(
                        "failed to authorize tool visibility state for persistence: {err}"
                    ))
                })?;
            debug_assert_eq!(authorized_state.as_state(), &state);
            self.agent
                .session_mut()
                .set_tool_visibility_state(authorized_state)
                .map_err(|err| {
                    meerkat_core::error::AgentError::InternalError(format!(
                        "failed to persist tool visibility state into session metadata: {err}"
                    ))
                })
        } else {
            let authorized_state = self
                .agent
                .tool_scope()
                .authorized_visibility_state()
                .map_err(|err| {
                    meerkat_core::error::AgentError::InternalError(format!(
                        "failed to authorize default tool visibility state for persistence: {err}"
                    ))
                })?;
            debug_assert_eq!(
                authorized_state.as_state(),
                &meerkat_core::SessionToolVisibilityState::default()
            );
            self.agent
                .session_mut()
                .set_tool_visibility_state(authorized_state)
                .map_err(|err| {
                    meerkat_core::error::AgentError::InternalError(format!(
                        "failed to persist default tool visibility state into session metadata: {err}"
                    ))
                })
        }
    }

    async fn tool_application(
        &mut self,
        request: meerkat_core::ToolApplicationRequest,
        context: meerkat_core::ToolDispatchContext,
    ) -> Result<serde_json::Value, meerkat_core::error::AgentError> {
        self.agent.tool_application(request, context).await
    }

    async fn dispatch_external_tool_call(
        &mut self,
        call: meerkat_core::ToolCall,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_core::error::AgentError> {
        self.agent.dispatch_external_tool_call(call).await
    }

    async fn dispatch_external_tool_call_with_timeout_policy(
        &mut self,
        call: meerkat_core::ToolCall,
        timeout_policy: meerkat_core::ToolDispatchTimeoutPolicy,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_core::error::AgentError> {
        self.agent
            .dispatch_external_tool_call_with_timeout_policy(call, timeout_policy)
            .await
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    fn sync_session_from_durable_snapshot(
        &mut self,
        mut session: Session,
    ) -> Result<(), meerkat_core::error::AgentError> {
        if session.id() != self.agent.session().id() {
            return Err(meerkat_core::error::AgentError::InternalError(format!(
                "durable snapshot session id {} does not match live session {}",
                session.id(),
                self.agent.session().id()
            )));
        }

        let deferred_turn_state = session.try_deferred_turn_state().map_err(|err| {
            meerkat_core::error::AgentError::InternalError(format!(
                "failed to restore durable deferred-turn state during live session sync: {err}"
            ))
        })?;
        if let Some(state) = deferred_turn_state {
            session.set_deferred_turn_state(state).map_err(|err| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to serialize restored durable deferred-turn state during live session sync: {err}"
                ))
            })?;
        }
        let visibility_state = session
            .tool_visibility_state()
            .map_err(|err| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to decode durable tool visibility state during live session sync: {err}"
                ))
            })?
            .unwrap_or_default();
        self.agent
            .tool_scope()
            .set_visibility_state(visibility_state)
            .map_err(|err| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to synchronize live tool visibility state from durable session: {err}"
                ))
            })?;
        *self.agent.session_mut() = session;
        // The live cadence follows the synced transcript: an input anchor or
        // a context refusal the agent held belongs to the transcript the
        // snapshot replaced.
        self.agent.reload_compaction_cadence().map_err(|err| {
            meerkat_core::error::AgentError::InternalError(format!(
                "failed to reload the compaction cadence during live session sync: {err}"
            ))
        })?;

        Ok(())
    }

    fn cancel(&mut self) {
        self.agent.cancel();
    }

    fn cancel_dropped_run(&mut self) -> Option<AgentEvent> {
        self.agent.cancel_dropped_run()
    }

    async fn end_dropped_run_tool_grants(&mut self) {
        self.agent.end_dropped_run_tool_grants().await;
    }

    fn suspend_dropped_run(&mut self) -> Option<meerkat_core::DroppedRunSuspension> {
        self.agent.suspend_dropped_run()
    }

    fn cancel_after_boundary_handle(&self) -> Option<meerkat_core::CancelAfterBoundarySender> {
        Some(self.agent.cancel_after_boundary_handle())
    }

    fn turn_state_handle(&self) -> Option<Arc<dyn meerkat_core::TurnStateHandle>> {
        self.agent.turn_state_handle()
    }

    fn session_context_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::handles::SessionContextHandle>> {
        self.session_context.as_ref().map(Arc::clone)
    }

    fn session_id(&self) -> SessionId {
        self.agent.session().id().clone()
    }

    fn snapshot(&self) -> SessionSnapshot {
        let s = self.agent.session();
        SessionSnapshot {
            created_at: s.created_at(),
            updated_at: s.updated_at(),
            message_count: s.messages().len(),
            total_tokens: s.total_tokens(),
            usage: s.reported_total_usage(),
            last_assistant_text: s.last_assistant_text(),
        }
    }

    fn execution_snapshot(
        &self,
    ) -> Result<Option<meerkat_core::AgentExecutionSnapshot>, meerkat_core::SnapshotProjectionError>
    {
        self.agent.execution_snapshot()
    }

    fn tool_scope_snapshot(&self) -> Option<meerkat_core::ToolScopeSnapshot> {
        self.agent.tool_scope_snapshot()
    }

    fn tool_catalog_view(&self) -> Option<meerkat_core::ToolCatalogView> {
        self.agent.tool_catalog_view()
    }

    fn visible_tool_defs(&self) -> Vec<meerkat_core::ToolDef> {
        self.agent.visible_tool_defs()
    }

    fn visible_tool_defs_shared(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
        self.agent.visible_tool_defs_shared()
    }

    fn external_tool_surface_snapshot(&self) -> Option<meerkat_core::ExternalToolSurfaceSnapshot> {
        self.agent.external_tool_surface_snapshot()
    }

    fn session_clone(&self) -> Result<Session, meerkat_core::error::AgentError> {
        Ok(self.agent.session().clone())
    }

    fn session_transcript_authority(
        &self,
    ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::error::AgentError> {
        SessionTranscriptAuthoritySnapshot::from_session(self.agent.session())
    }

    async fn prepare_head_canonical_runtime_boundary(
        &mut self,
        request: HeadCanonicalRuntimeBoundaryPrepareRequest,
    ) -> Result<PreparedHeadCanonicalRuntimeBoundary, meerkat_core::error::AgentError> {
        let (authority, observed_head, deferred_turn_state, request_projection_token, blob_store) =
            request.into_parts();
        let observed_head_token = observed_head
            .as_ref()
            .map(meerkat_core::session_store::session_head_cas_token)
            .transpose()
            .map_err(|error| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to bind observed head for head-canonical preparation: {error}"
                ))
            })?;
        if let Some(pending) = self.pending_head_canonical_boundary.as_ref() {
            if pending.authority == authority
                && pending.observed_head_token == observed_head_token
                && pending.request_projection_token == request_projection_token
            {
                return Ok(pending.prepared.clone());
            }
            return Err(meerkat_core::error::AgentError::InternalError(
                "head-canonical re-prepare does not match the unacknowledged exact request projection"
                    .to_string(),
            ));
        }
        let suffix_start_u64 = observed_head.as_ref().map_or(0, |head| head.message_count);
        let suffix_start = usize::try_from(suffix_start_u64).map_err(|_| {
            meerkat_core::error::AgentError::InternalError(
                "head-canonical predecessor message count exceeds the host index range".to_string(),
            )
        })?;

        // Normalize only the uncommitted suffix. Rewriting the retained
        // prefix would invalidate the physical head proof and turn ordinary
        // persistence back into O(document) work.
        self.agent
            .session_mut()
            .externalize_media(blob_store.as_ref(), suffix_start)
            .await
            .map_err(|error| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to externalize head-canonical session suffix: {error}"
                ))
            })?;
        self.agent
            .session_mut()
            .set_deferred_turn_state(deferred_turn_state)
            .map_err(|error| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to project deferred-turn state into head-canonical successor: {error}"
                ))
            })?;
        let mutation = match &authority {
            HeadCanonicalRuntimeBoundaryAuthority::Root => {
                if observed_head.is_some() {
                    return Err(meerkat_core::error::AgentError::InternalError(
                        "head-canonical root preparation observed an existing physical head"
                            .to_string(),
                    ));
                }
                meerkat_core::session_store::PreparedHeadCanonicalMutation::prepare_root(
                    self.agent.session(),
                )
                .map(
                    meerkat_core::lifecycle::core_executor::PreparedHeadCanonicalPhysicalMutation::from,
                )
            }
            HeadCanonicalRuntimeBoundaryAuthority::Successor {
                boundary_head, ..
            } => {
                let observed_head = observed_head.ok_or_else(|| {
                    meerkat_core::error::AgentError::InternalError(
                        "head-canonical successor preparation is missing its physical predecessor head"
                            .to_string(),
                        )
                    })?;
                let rewrite_required =
                    meerkat_core::session_store::PreparedHeadCanonicalRewriteMutation::is_required(
                        self.agent.session(),
                        &observed_head,
                    )
                    .map_err(|error| {
                        meerkat_core::error::AgentError::InternalError(format!(
                            "failed to classify head-canonical physical mutation: {error}"
                        ))
                    })?;
                if rewrite_required {
                    meerkat_core::session_store::PreparedHeadCanonicalRewriteMutation::prepare_successor(
                        self.agent.session(),
                        boundary_head,
                        observed_head,
                    )
                    .map(
                        meerkat_core::lifecycle::core_executor::PreparedHeadCanonicalPhysicalMutation::from,
                    )
                } else {
                    meerkat_core::session_store::PreparedHeadCanonicalMutation::prepare(
                        self.agent.session(),
                        Some(observed_head),
                    )
                    .map(
                        meerkat_core::lifecycle::core_executor::PreparedHeadCanonicalPhysicalMutation::from,
                    )
                }
            }
        }
        .map_err(|error| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to prepare head-canonical boundary: {error}"
                ))
            })?;
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::head_canonical_physical_from_session(
                self.agent.session(),
                mutation,
            )
            .map_err(|error| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to seal head-canonical successor boundary: {error}"
                ))
            })?;
        let prepared = PreparedHeadCanonicalRuntimeBoundary::new(committed).map_err(|error| {
            meerkat_core::error::AgentError::InternalError(format!(
                "failed to bind actor-prepared head-canonical boundary: {error}"
            ))
        })?;
        self.pending_head_canonical_boundary = Some(PendingFactoryHeadCanonicalBoundary {
            authority,
            observed_head_token,
            request_projection_token,
            prepared: prepared.clone(),
        });
        self.acknowledged_head_canonical_boundary = None;
        Ok(prepared)
    }

    fn acknowledge_head_canonical_compaction_finalization(
        &mut self,
        committed: &meerkat_core::SessionHeadMetadataIdentity,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent
            .session_mut()
            .acknowledge_head_canonical_compaction_finalization(committed)
            .map_err(|error| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "the live session could not adopt its HeadCanonical compaction finalization: {error}"
                ))
            })
    }

    fn acknowledge_head_canonical_runtime_boundary(
        &mut self,
        successor_head_token: &str,
    ) -> Result<HeadCanonicalRuntimeBoundaryAcknowledgeOutcome, meerkat_core::error::AgentError>
    {
        let (carrier, outcome) = if let Some(pending) =
            self.pending_head_canonical_boundary.as_ref()
        {
            (
                pending,
                HeadCanonicalRuntimeBoundaryAcknowledgeOutcome::Applied,
            )
        } else if let Some(acknowledged) = self.acknowledged_head_canonical_boundary.as_ref() {
            (
                acknowledged,
                HeadCanonicalRuntimeBoundaryAcknowledgeOutcome::AlreadyAcknowledgedExact,
            )
        } else {
            return Err(meerkat_core::error::AgentError::InternalError(
                "factory agent has no prepared or acknowledged head-canonical boundary".to_string(),
            ));
        };
        let committed = carrier.prepared.committed().clone();
        let boundary = committed.head_canonical().ok_or_else(|| {
            meerkat_core::error::AgentError::InternalError(
                "factory agent pending boundary is not head-canonical".to_string(),
            )
        })?;
        if boundary.mutation().successor_head_token() != successor_head_token {
            return Err(meerkat_core::error::AgentError::InternalError(
                "head-canonical acknowledgement head token does not match the factory actor's successor"
                    .to_string(),
            ));
        }
        if outcome == HeadCanonicalRuntimeBoundaryAcknowledgeOutcome::AlreadyAcknowledgedExact {
            return Ok(outcome);
        }
        boundary
            .mutation()
            .acknowledge_session(self.agent.session_mut(), successor_head_token)
            .map_err(|error| {
                meerkat_core::error::AgentError::InternalError(format!(
                    "failed to acknowledge committed head-canonical successor: {error}"
                ))
            })?;
        self.acknowledged_head_canonical_boundary = self.pending_head_canonical_boundary.take();
        Ok(outcome)
    }

    fn durable_llm_identity(&self) -> Option<meerkat_core::SessionLlmIdentity> {
        self.agent
            .session()
            .session_metadata()
            .map(|metadata| metadata.llm_identity())
    }

    fn observed_session_tail(&self) -> ObservedSessionTailKind {
        meerkat_core::pending_continuation::observe_session_tail(self.agent.session().messages())
    }

    async fn admit_staged_prompt_for_live_open(
        &mut self,
        prompt: &meerkat_core::types::ContentInput,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.admit_staged_prompt_for_live_open(prompt).await
    }

    fn append_external_user_content(
        &mut self,
        content: meerkat_core::types::ContentInput,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent
            .session_mut()
            .append_external_user_content(content);
        Ok(())
    }

    fn append_external_assistant_output(
        &mut self,
        blocks: Vec<AssistantBlock>,
        stop_reason: StopReason,
        usage: Usage,
    ) -> Result<Option<meerkat_core::types::AssistantMessageId>, meerkat_core::error::AgentError>
    {
        let usage = meerkat_core::TurnUsage::try_from_usage(usage).map_err(|error| {
            meerkat_core::error::AgentError::ConfigError(format!(
                "external assistant usage requires normalized provider accounting: {error}"
            ))
        })?;
        let assistant_message_id = self.agent.session_mut().append_external_assistant_blocks(
            blocks,
            stop_reason,
            usage.clone(),
        );
        self.agent.budget().record_turn_usage(&usage);
        Ok(assistant_message_id)
    }

    fn record_external_turn_usage(
        &mut self,
        usage: meerkat_core::TurnUsage,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent.session_mut().record_turn_usage(&usage);
        self.agent.budget().record_turn_usage(&usage);
        Ok(())
    }

    fn append_realtime_transcript_event(
        &mut self,
        event: meerkat_core::RealtimeTranscriptEvent,
    ) -> Result<meerkat_core::RealtimeTranscriptApplyOutcome, meerkat_core::error::AgentError> {
        let outcome = self
            .agent
            .session_mut()
            .try_append_realtime_transcript_event(event)?;
        self.account_realtime_transcript(&outcome);
        Ok(outcome)
    }

    fn append_realtime_transcript_event_for_channel(
        &mut self,
        event: meerkat_core::RealtimeTranscriptEvent,
        channel_id: meerkat_core::LiveChannelId,
    ) -> Result<meerkat_core::RealtimeTranscriptApplyOutcome, meerkat_core::error::AgentError> {
        let outcome = self
            .agent
            .session_mut()
            .try_append_realtime_transcript_event_for_channel(event, channel_id)?;
        self.account_realtime_transcript(&outcome);
        Ok(outcome)
    }

    fn staged_realtime_assistant_segment_text(
        &self,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Option<String> {
        self.agent.session().staged_realtime_assistant_segment_text(
            response_id,
            item_id,
            content_index,
        )
    }

    fn staged_realtime_assistant_segment_is_final(
        &self,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> bool {
        self.agent
            .session()
            .staged_realtime_assistant_segment_is_final(response_id, item_id, content_index)
    }

    fn admit_live_assistant_playback_target(
        &mut self,
        channel_id: &meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Result<meerkat_core::LiveAssistantPlaybackTarget, meerkat_core::error::AgentError> {
        self.agent
            .session_mut()
            .admit_live_assistant_playback_target(
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
            )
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
        self.agent
            .session_mut()
            .admit_live_assistant_playback_target_with_context_observation(
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
                observation_id,
            )
    }

    fn live_assistant_playback_target(
        &self,
        channel_id: &meerkat_core::LiveChannelId,
        item_id: &str,
        content_index: u32,
    ) -> Option<meerkat_core::LiveAssistantPlaybackTarget> {
        self.agent
            .session()
            .live_assistant_playback_target(channel_id, item_id, content_index)
    }

    fn live_assistant_playback_target_for_channel(
        &self,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Option<meerkat_core::LiveAssistantPlaybackTarget> {
        self.agent
            .session()
            .live_assistant_playback_target_for_channel(channel_id)
    }

    /// Check before retiring another target. Receipts are keyed by provider item.
    fn has_live_assistant_playback_settlement(&self, item_id: &str) -> bool {
        self.agent
            .session()
            .has_live_assistant_playback_settlement(item_id)
    }

    fn live_assistant_playback_settlement(
        &self,
        channel_id: &meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Option<meerkat_core::LiveAssistantPlaybackSettlement> {
        self.agent.session().live_assistant_playback_settlement(
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
        )
    }

    fn resolve_live_assistant_playback_target(
        &mut self,
        channel_id: &meerkat_core::LiveChannelId,
        interaction_id: meerkat_core::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.agent
            .session_mut()
            .resolve_live_assistant_playback_target(
                channel_id,
                interaction_id,
                response_id,
                item_id,
                content_index,
            )
    }

    fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
        self.agent.transient_turn_context_state()
    }

    fn event_injector(&self) -> Option<Arc<dyn meerkat_core::EventInjector>> {
        self.agent.comms_arc()?.event_injector()
    }

    #[doc(hidden)]
    fn interaction_event_injector(
        &self,
    ) -> Option<Arc<dyn meerkat_core::event_injector::SubscribableInjector>> {
        self.agent.comms_arc()?.interaction_event_injector()
    }

    fn comms_runtime(&self) -> Option<Arc<dyn meerkat_core::agent::CommsRuntime>> {
        self.agent.comms_arc()
    }

    fn observed_comms_sender(&self) -> Option<Arc<meerkat_core::ObservedCommsSender>> {
        self.agent.observed_comms_sender()
    }
}

/// Implements [`SessionAgentBuilder`] by delegating to [`AgentFactory::build_agent()`].
/// Parent-chain inheritance inputs for [`FactoryAgentBuilder`].
///
/// Holds the realm config source (ancestors) and the head realm whose durable
/// document the surface owns. Kept as one value so the builder cannot be left
/// with a source but no head (or vice versa). Surfaces that learn their realm
/// source after the builder is consumed (e.g. the RPC `SessionRuntime`) set it
/// through the shared slot on [`FactoryAgentBuilder::realm_inheritance`].
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct RealmInheritance {
    source: Arc<dyn meerkat_core::RealmConfigSource>,
    head: meerkat_core::connection::RealmId,
    host_layer: Option<Arc<dyn HostConfigLayer>>,
}

/// A host's own final layer over a realm's composed effective config.
///
/// The settings a host process owns rather than any realm document: for
/// example the flags of `rkat mob deploy` and a mobpack's deploy defaults.
/// [`RealmInheritance::compose_over`] applies it after folding the realm
/// chain, so every read of the effective config through that inheritance
/// sees it: agent builds, model resolution and model hot-swap. Nothing writes
/// the layered config back: config writes stay on the raw head document, so
/// the layer never reaches a realm document.
#[cfg(not(target_arch = "wasm32"))]
pub trait HostConfigLayer: Send + Sync {
    /// Apply this layer to a realm's composed config.
    fn apply(&self, config: &mut Config);
}

/// Why a builder's effective config could not be read.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, thiserror::Error)]
pub(crate) enum EffectiveConfigReadError {
    #[error("failed to read latest config from store: {0}")]
    Store(meerkat_core::ConfigError),
    #[error("failed to compose effective config for realm '{realm}': {error}")]
    Compose {
        realm: meerkat_core::connection::RealmId,
        error: meerkat_core::ConfigError,
    },
}

/// See [`FactoryAgentBuilder::effective_config_view`].
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct EffectiveConfigView {
    store: Option<Arc<dyn ConfigStore>>,
    snapshot: Config,
    inheritance: Arc<std::sync::RwLock<Option<RealmInheritance>>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl EffectiveConfigView {
    /// The effective config, and the head realm when realm inheritance is
    /// configured.
    ///
    /// The head config is the surface's authoritative document: the live
    /// store when one is configured (a read failure is propagated, never
    /// masked behind a stale snapshot), otherwise the in-memory snapshot.
    /// When realm inheritance is configured, the head realm's config is
    /// folded with its ancestor chain so top-level fields (models, mcp, hooks,
    /// skills, limits) inherit on every build, and the inheritance's host
    /// layer is applied over the fold. Inheritance only ADDS ancestor docs, so
    /// an inherited entry is never durably flattened into the child realm's
    /// document.
    pub(crate) async fn read(
        &self,
    ) -> Result<(Config, Option<meerkat_core::connection::RealmId>), EffectiveConfigReadError> {
        let head_config = match &self.store {
            Some(store) => store.get().await.map_err(EffectiveConfigReadError::Store)?,
            None => self.snapshot.clone(),
        };
        let inheritance = self
            .inheritance
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(inheritance) = inheritance else {
            return Ok((head_config, None));
        };
        let config = inheritance
            .compose_over(head_config)
            .await
            .map_err(|error| EffectiveConfigReadError::Compose {
                realm: inheritance.head.clone(),
                error,
            })?;
        Ok((config, Some(inheritance.head)))
    }

    /// The realm whose OWN document defines the MCP server `name` in this
    /// effective configuration, with that definition: the nearest document
    /// on the chain [`Self::read`] composes, from the same head document and
    /// realm-inheritance slot. `None` when no realm document defines it,
    /// including without a configured head store (an in-memory snapshot is
    /// not a realm's document) or without realm inheritance.
    #[cfg(feature = "mcp")]
    pub(crate) async fn mcp_server_owner(
        &self,
        name: &str,
    ) -> Result<
        Option<(
            meerkat_core::connection::RealmId,
            meerkat_core::McpServerConfig,
        )>,
        EffectiveConfigReadError,
    > {
        let Some(store) = &self.store else {
            return Ok(None);
        };
        let inheritance = self
            .inheritance
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(inheritance) = inheritance else {
            return Ok(None);
        };
        let head_config = store.get().await.map_err(EffectiveConfigReadError::Store)?;
        meerkat_core::EffectiveConfigReader::new(inheritance.source.clone())
            .mcp_server_owner_over_head(&inheritance.head, head_config, name)
            .await
            .map_err(|error| EffectiveConfigReadError::Compose {
                realm: inheritance.head.clone(),
                error,
            })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl RealmInheritance {
    /// Build the inheritance inputs from a realm config `source` (supplies the
    /// ancestor chain + the implicit `global` tail) and the `head` realm whose
    /// durable config the surface owns.
    pub fn new(
        source: Arc<dyn meerkat_core::RealmConfigSource>,
        head: meerkat_core::connection::RealmId,
    ) -> Self {
        Self {
            source,
            head,
            host_layer: None,
        }
    }

    /// Apply `layer` over every composition of this chain
    /// ([`Self::compose_over`]), after the chain is folded.
    pub fn with_host_layer(mut self, layer: Arc<dyn HostConfigLayer>) -> Self {
        self.host_layer = Some(layer);
        self
    }

    /// Head realm whose durable document this inheritance chain composes.
    pub fn head(&self) -> &meerkat_core::connection::RealmId {
        &self.head
    }

    /// Compose the parent chain + `global` tail over `head_config` (the surface's
    /// authoritative head config), then apply the host layer, if any, producing
    /// the effective config the agent build AND the model hot-swap / reconfigure
    /// path consume.
    ///
    /// Fail-closed: a compose error is returned, never masked behind the raw head.
    pub async fn compose_over(
        &self,
        head_config: Config,
    ) -> Result<Config, meerkat_core::ConfigError> {
        let mut config = meerkat_core::EffectiveConfigReader::new(self.source.clone())
            .effective_config_over_head(&self.head, head_config)
            .await?;
        if let Some(layer) = &self.host_layer {
            layer.apply(&mut config);
        }
        Ok(config)
    }
}

#[derive(Clone)]
pub struct FactoryAgentBuilder {
    factory: AgentFactory,
    config_snapshot: Config,
    #[cfg(not(target_arch = "wasm32"))]
    config_store: Option<Arc<dyn ConfigStore>>,
    /// Realm parent-chain inheritance slot.
    ///
    /// When populated, `Self::resolve_config` folds the head realm's durable
    /// config (the live `config_store`, or the `config_snapshot` when no store is
    /// configured) with its ancestor chain so top-level fields (models, mcp,
    /// hooks, skills, limits) inherit from parent realms on every agent build —
    /// not just the auth-binding path.
    ///
    /// A shared slot (rather than a plain field) so surfaces that learn their
    /// realm source after the builder is consumed into a session service — the
    /// RPC `SessionRuntime` sets it from `set_realm_config_source` — can populate
    /// it through the same `Arc` the live builder reads.
    #[cfg(not(target_arch = "wasm32"))]
    pub realm_inheritance: Arc<std::sync::RwLock<Option<RealmInheritance>>>,
    /// Optional default LLM client injected into all builds (for testing).
    pub default_llm_client: Option<Arc<dyn LlmClient>>,
    /// Optional default wrapper applied to every final agent-facing LLM client.
    pub default_agent_llm_client_decorator:
        Arc<std::sync::RwLock<Option<meerkat_core::AgentLlmClientDecorator>>>,
    /// Optional default tool dispatcher injected when no override is provided.
    /// Used on wasm32 where filesystem-based tool resolution is unavailable.
    pub default_tool_dispatcher: Option<Arc<dyn meerkat_core::AgentToolDispatcher>>,
    /// Optional default session store injected when no override is provided.
    /// Used on wasm32 where filesystem-based stores are unavailable.
    pub default_session_store: Option<Arc<dyn meerkat_core::AgentSessionStore>>,
    /// Default mob tools factory injected into all builds.
    /// Wrapped in `Arc<StdRwLock<...>>` so surfaces can set it after the builder
    /// is consumed into a session service (breaking the circular dependency between
    /// session service construction and mob state creation).
    pub default_mob_tools:
        Arc<std::sync::RwLock<Option<Arc<dyn meerkat_core::service::MobToolsFactory>>>>,
    /// Default scheduler tools injected into all builds.
    ///
    /// Wrapped in `Arc<StdRwLock<...>>` so surfaces can attach scheduler tool
    /// visibility after the builder is consumed into a session service, while
    /// keeping runtime/service ownership in the surface.
    ///
    /// The tools hold their `ScheduleService`, which holds a spawned schedule
    /// host's session and mob hosts only weakly, so this slot keeps neither
    /// the session service that owns this builder nor any mob state alive
    /// after that host stops; teardown needs no clear here. See
    /// [`crate::surface::spawn_schedule_host`].
    pub default_schedule_tools:
        Arc<std::sync::RwLock<Option<Arc<dyn meerkat_core::AgentToolDispatcher>>>>,
    /// Default WorkGraph tools injected into all builds.
    pub default_workgraph_tools:
        Arc<std::sync::RwLock<Option<Arc<dyn meerkat_core::AgentToolDispatcher>>>>,
    /// Namespace grant paired with `default_workgraph_tools`.
    pub default_workgraph_namespace_grant:
        Arc<std::sync::RwLock<Option<meerkat_core::service::WorkGraphNamespaceGrant>>>,
    /// Default blob store injected into all builds.
    pub default_blob_store: Option<Arc<dyn meerkat_core::BlobStore>>,
    /// Persistence-owned realm used when a session request does not carry an
    /// explicit realm override.
    pub default_realm_id: Option<meerkat_core::RealmId>,
    /// Every agent this builder makes waits for its pending MCP server
    /// connections to settle before its first turn
    /// (`AgentBuildConfig::wait_for_mcp`). Off by default.
    pub wait_for_mcp: bool,
    /// Persistent detached-job store injected into shell-capable builds.
    #[cfg(not(target_arch = "wasm32"))]
    pub default_detached_job_store: Option<Arc<dyn meerkat_jobs::DetachedJobStore>>,
    /// Mechanical terminal-delivery projector injected into shell-capable
    /// builds. Held unbound (concrete) so `build_agent` can bind it to each
    /// session's resolved build realm; a service-lifetime realm binding would
    /// strand terminal delivery for sessions built under another realm (mob
    /// members build under `mob.<mob_id>`).
    #[cfg(not(target_arch = "wasm32"))]
    pub default_shell_job_delivery_projector: Option<crate::JobOutboxProjector>,
    /// Default image-generation executor injected into all builds.
    pub default_image_generation_executor:
        Option<Arc<dyn meerkat_llm_core::ImageGenerationExecutor>>,
}

impl FactoryAgentBuilder {
    /// The configuration this builder was created with: what a host reads
    /// for a setting it applies once, when it composes its services over
    /// the builder. A build reads the live configuration instead.
    pub fn initial_config(&self) -> &Config {
        &self.config_snapshot
    }

    /// Create a new builder backed by the given factory and config.
    pub fn new(factory: AgentFactory, config: Config) -> Self {
        Self {
            factory,
            config_snapshot: config,
            #[cfg(not(target_arch = "wasm32"))]
            config_store: None,
            #[cfg(not(target_arch = "wasm32"))]
            realm_inheritance: Arc::new(std::sync::RwLock::new(None)),
            default_llm_client: None,
            default_agent_llm_client_decorator: Arc::new(std::sync::RwLock::new(None)),
            default_tool_dispatcher: None,
            default_session_store: None,
            default_mob_tools: Arc::new(std::sync::RwLock::new(None)),
            default_schedule_tools: Arc::new(std::sync::RwLock::new(None)),
            default_workgraph_tools: Arc::new(std::sync::RwLock::new(None)),
            default_workgraph_namespace_grant: Arc::new(std::sync::RwLock::new(None)),
            default_blob_store: None,
            default_realm_id: None,
            wait_for_mcp: false,
            #[cfg(not(target_arch = "wasm32"))]
            default_detached_job_store: None,
            #[cfg(not(target_arch = "wasm32"))]
            default_shell_job_delivery_projector: None,
            default_image_generation_executor: None,
        }
    }

    /// Create a new builder that resolves config from a store on each build.
    ///
    /// A store read failure is propagated as a typed error on build; the
    /// builder never serves the stale `initial_config` behind a store failure.
    /// `initial_config` is the snapshot returned by [`Self::config`] and is used
    /// only when no config store is configured.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_with_config_store(
        factory: AgentFactory,
        initial_config: Config,
        config_store: Arc<dyn ConfigStore>,
    ) -> Self {
        Self {
            factory,
            config_snapshot: initial_config,
            config_store: Some(config_store),
            realm_inheritance: Arc::new(std::sync::RwLock::new(None)),
            default_llm_client: None,
            default_agent_llm_client_decorator: Arc::new(std::sync::RwLock::new(None)),
            default_tool_dispatcher: None,
            default_session_store: None,
            default_mob_tools: Arc::new(std::sync::RwLock::new(None)),
            default_schedule_tools: Arc::new(std::sync::RwLock::new(None)),
            default_workgraph_tools: Arc::new(std::sync::RwLock::new(None)),
            default_workgraph_namespace_grant: Arc::new(std::sync::RwLock::new(None)),
            default_blob_store: None,
            default_realm_id: None,
            wait_for_mcp: false,
            #[cfg(not(target_arch = "wasm32"))]
            default_detached_job_store: None,
            #[cfg(not(target_arch = "wasm32"))]
            default_shell_job_delivery_projector: None,
            default_image_generation_executor: None,
        }
    }

    /// Attach realm parent-chain inheritance to this builder.
    ///
    /// `source` supplies ancestor realm documents (parent chain + the implicit
    /// `global` tail); `head` is the realm whose durable config is owned by the
    /// `config_store` passed to [`Self::new_with_config_store`]. Has no effect
    /// unless a config store is also configured: with no store, builds serve the
    /// in-memory `config_snapshot` unchanged.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_realm_inheritance(
        self,
        source: Arc<dyn meerkat_core::RealmConfigSource>,
        head: meerkat_core::connection::RealmId,
    ) -> Self {
        *self
            .realm_inheritance
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(RealmInheritance::new(source, head));
        self
    }

    /// Install the factory's default MCP credential source
    /// (see [`AgentFactory::mcp_auth_resolver`]).
    #[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
    pub fn with_mcp_auth_resolver(
        mut self,
        resolver: Arc<dyn meerkat_mcp::McpAuthResolver>,
    ) -> Self {
        self.factory = self.factory.mcp_auth_resolver(resolver);
        self
    }

    /// Install the connector credential owner on the factory
    /// ([`AgentFactory::connector_oauth_authority`]).
    #[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
    pub fn with_connector_oauth_authority(
        mut self,
        authority: meerkat_providers::connector_login::ConnectorOAuthAuthority,
    ) -> Self {
        self.factory = self.factory.connector_oauth_authority(authority);
        self
    }

    pub fn with_image_generation_machine(
        mut self,
        machine: Arc<dyn meerkat_tools::builtin::image_generation::ImageGenerationMachine>,
    ) -> Self {
        self.factory = self.factory.with_image_generation_machine(machine);
        self
    }

    /// Resolve the effective config for this build.
    ///
    /// When a config store is configured, the latest durable config is read
    /// from it and a read failure is propagated as a typed error — the builder
    /// never serves a stale `config_snapshot` behind a store failure. The
    /// in-memory `config_snapshot` is returned only when no store is configured.
    async fn resolve_config(&self) -> Result<Config, SessionError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.effective_config_view()
                .read()
                .await
                .map(|(config, _head)| config)
                .map_err(|err| {
                    SessionError::Agent(meerkat_core::error::AgentError::ConfigError(
                        err.to_string(),
                    ))
                })
        }
        #[cfg(target_arch = "wasm32")]
        Ok(self.config_snapshot.clone())
    }

    /// A detached reader of this builder's effective config: the same head
    /// document and realm-inheritance slot [`Self::resolve_config`] reads, for
    /// consumers that outlive the builder.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn effective_config_view(&self) -> EffectiveConfigView {
        EffectiveConfigView {
            store: self.config_store.clone(),
            snapshot: self.config_snapshot.clone(),
            inheritance: Arc::clone(&self.realm_inheritance),
        }
    }

    /// Get a reference to the factory.
    pub fn factory(&self) -> &AgentFactory {
        &self.factory
    }

    /// Clone the canonical head-config source used by runtime-owned consumers.
    ///
    /// Store-backed builders share the exact store that [`Self::resolve_config`]
    /// reads on every build. Snapshot-only builders lower their immutable
    /// snapshot into a private memory store so downstream runtime components can
    /// consume one uniform [`ConfigStore`] seam without inventing a second live
    /// source of truth.
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    pub(crate) fn runtime_config_store(&self) -> Arc<dyn ConfigStore> {
        self.config_store.clone().unwrap_or_else(|| {
            Arc::new(meerkat_core::MemoryConfigStore::new(
                self.config_snapshot.clone(),
                meerkat_models::canonical(),
            ))
        })
    }

    /// Get a reference to the config.
    pub fn config(&self) -> &Config {
        &self.config_snapshot
    }

    /// Prepare the controller of the session `req` will create, for its
    /// pre-assigned `session_id`, under the realm machine's actual auth
    /// lifecycle owner `auth_lease` (see `crate::prepared_controller`).
    ///
    /// The request is completed with this builder's controller defaults as
    /// [`SessionAgentBuilder::build_agent`] completes it (final-client
    /// decorator, realm, image-generation executor), and the effective config
    /// is read once, as a build reads it. A default LLM client is an injected
    /// client and is refused. Like a build, it runs on its own task, aborted
    /// when the caller stops waiting.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(
        not(all(
            feature = "session-store",
            feature = "local-authorization",
            not(target_arch = "wasm32")
        )),
        allow(dead_code)
    )]
    pub(crate) async fn prepare_controller_graph(
        &self,
        req: &CreateSessionRequest,
        auth_lease: meerkat_core::handles::GeneratedAuthLeaseHandle,
        session_id: &meerkat_core::SessionId,
    ) -> Result<crate::prepared_controller::PreparedControllerGraph, crate::BuildAgentError> {
        if self.default_llm_client.is_some() {
            return Err(
                crate::prepared_controller::PreparedControllerRefusal::InjectedClient.into(),
            );
        }
        let (event_tx, _event_rx) = mpsc::channel(1);
        let mut build_config = AgentBuildConfig::from_create_session_request(req, event_tx);
        // The consuming build binds its own run channel.
        build_config.event_tx = None;
        if build_config.agent_llm_client_decorator.is_none()
            && let Some(decorator) = self
                .default_agent_llm_client_decorator
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        {
            build_config.agent_llm_client_decorator = Some(decorator);
        }
        if build_config.realm_id.is_none()
            && let Some(realm_id) = self.default_realm_id.clone()
        {
            build_config.realm_id = Some(realm_id);
        }
        if build_config.image_generation_executor_override.is_none()
            && let Some(executor) = self.default_image_generation_executor.clone()
        {
            build_config.image_generation_executor_override = Some(executor);
        }
        let config = self
            .resolve_config()
            .await
            .map_err(|error| crate::BuildAgentError::Config(error.to_string()))?;
        let factory = self.factory.clone();
        let session_id = session_id.clone();
        meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
            factory
                .prepare_controller_graph(build_config, &config, auth_lease, &session_id)
                .await
        })
        .await
    }
}

/// The factory's MCP attempt guards ([`AgentFactory::mcp_attempt_guards`]),
/// for the session routers a surface builds around this builder's service.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
impl meerkat_session::McpAttemptGuardSource for FactoryAgentBuilder {
    type Guards = meerkat_mcp::McpAttemptGuards;

    fn mcp_attempt_guards(&self) -> Option<&Self::Guards> {
        self.factory.mcp_attempt_guards()
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl SessionAgentBuilder for FactoryAgentBuilder {
    type Agent = FactoryAgent;

    /// The factory's root ([`AgentFactory::session_comms_identity_root`]).
    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        self.factory.session_comms_identity_root()
    }

    /// A build resolves an explicit binding on its realm's chain and records
    /// it stamped with the realm that declares it; this is that resolution,
    /// on the config a build would read.
    async fn recorded_auth_binding(
        &self,
        auth_binding: &meerkat_core::AuthBindingRef,
    ) -> Result<Option<meerkat_core::AuthBindingRef>, SessionError> {
        let config = self.resolve_config().await?;
        meerkat_core::resolve_explicit_auth_binding_target(&config, auth_binding)
            .map(|target| Some(target.auth_binding))
            .map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::ConfigError(format!(
                    "auth binding '{}' in realm '{}' does not resolve: {error}",
                    auth_binding.binding.as_str(),
                    auth_binding.realm.as_str()
                )))
            })
    }

    async fn abort_absent_session_compaction_stages(
        &self,
        session_id: &meerkat_core::SessionId,
    ) -> Result<(), SessionError> {
        #[cfg(all(feature = "memory-store-session", not(target_arch = "wasm32")))]
        {
            use meerkat_core::memory::{MemoryOwner, MemoryStore};

            let memory_dir = self.factory.store_path.join("memory");
            let memory_store_exists = memory_dir.try_exists().map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "failed to inspect canonical memory store at {} before session materialization: {error}",
                    memory_dir.display()
                )))
            })?;
            if !memory_store_exists {
                // No durable backend exists, so an empty runtime outbox has no
                // stage owner to reconcile. Avoid creating a memory database
                // for sessions whose memory capability is disabled.
                return Ok(());
            }

            let store = meerkat_memory::HnswMemoryStore::open(&memory_dir).map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "failed to open canonical memory store at {} before session materialization: {error}",
                    memory_dir.display()
                )))
            })?;
            let receipt = store
                .reconcile_compaction_stages(
                    &MemoryOwner::canonical_session(session_id.clone()),
                    &[],
                )
                .await
                .map_err(|error| {
                    SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                        "failed to reconcile empty runtime compaction authority for absent session {session_id}: {error}"
                    )))
                })?;
            tracing::debug!(
                %session_id,
                aborted_orphans = receipt.aborted_orphans,
                retained_committed = receipt.retained_committed,
                "reconciled durable compaction stages before SessionTask materialization"
            );
            return Ok(());
        }

        #[cfg(not(all(feature = "memory-store-session", not(target_arch = "wasm32"))))]
        {
            let _ = session_id;
            // This concrete builder has no durable staged-memory backend in
            // this build, so the empty outbox is already fully reconciled.
            Ok(())
        }
    }

    async fn finalize_absent_session_compaction_stages(
        &self,
        session_id: &meerkat_core::SessionId,
        projections: &[meerkat_core::memory::CompactionProjectionId],
    ) -> Result<Vec<Vec<meerkat_core::memory::MemoryRecord>>, SessionError> {
        if projections.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(foreign) = projections
            .iter()
            .find(|projection| projection.session_id() != session_id)
        {
            return Err(SessionError::Agent(
                meerkat_core::error::AgentError::InternalError(format!(
                    "finalizing the compaction stages of session {session_id} was asked for a projection of session {}",
                    foreign.session_id()
                )),
            ));
        }
        #[cfg(all(feature = "memory-store-session", not(target_arch = "wasm32")))]
        {
            use meerkat_core::memory::MemoryStore;

            // The canonical memory store the session's builds open: an owed
            // projection's stage lives there, so a store that does not exist
            // cannot hold it, and none is created for the read.
            let memory_dir = self.factory.store_path.join("memory");
            let memory_store_exists = memory_dir.try_exists().map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "failed to inspect canonical memory store at {} before finalizing session {session_id}'s compaction stages: {error}",
                    memory_dir.display()
                )))
            })?;
            if !memory_store_exists {
                return Err(SessionError::Agent(
                    meerkat_core::error::AgentError::InternalError(format!(
                        "session {session_id} owes {} compaction projections but no canonical memory store exists at {}",
                        projections.len(),
                        memory_dir.display()
                    )),
                ));
            }
            let store = meerkat_memory::HnswMemoryStore::open(&memory_dir).map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "failed to open canonical memory store at {} to finalize session {session_id}'s compaction stages: {error}",
                    memory_dir.display()
                )))
            })?;
            let mut published = Vec::with_capacity(projections.len());
            for projection in projections {
                published.push(
                    store
                        .finalize_compaction_batch_reporting(projection)
                        .await
                        .map_err(|error| {
                            SessionError::Agent(meerkat_core::error::AgentError::InternalError(
                                format!(
                                    "failed to finalize compaction memory projection {} of session {session_id}: {error}",
                                    projection.revision()
                                ),
                            ))
                        })?,
                );
            }
            return Ok(published);
        }

        #[cfg(not(all(feature = "memory-store-session", not(target_arch = "wasm32"))))]
        {
            // This concrete builder has no durable staged-memory backend in
            // this build, so no stage can be owed to it.
            Err(SessionError::Unsupported(format!(
                "session {session_id} owes compaction projections, but this build has no durable staged memory store to finalize them"
            )))
        }
    }

    async fn model_supports_inline_video(
        &self,
        identity: &meerkat_core::SessionLlmIdentity,
    ) -> Option<bool> {
        // A config-store read failure yields `None` (capability unknown) rather
        // than a stale-snapshot assertion: we never claim inline-video support
        // from a config we could not freshly read.
        self.resolve_config()
            .await
            .ok()?
            .model_registry(meerkat_models::canonical())
            .ok()
            .and_then(|registry| registry.profile_for_provider(identity.provider, &identity.model))
            .map(|profile| profile.inline_video)
    }

    async fn instruction_lowering_for_identity(
        &self,
        identity: &meerkat_core::SessionLlmIdentity,
    ) -> Option<meerkat_core::InstructionLowering> {
        // As for inline video: a config that cannot be read freshly answers
        // "unknown", never a lowering from a stale snapshot.
        let config = self.resolve_config().await.ok()?;
        let registry = config.model_registry(meerkat_models::canonical()).ok()?;
        Some(registry.instruction_lowering_for_identity(&config, identity))
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<FactoryAgent, SessionError> {
        let external_tools = req
            .build
            .as_ref()
            .and_then(|build| build.external_tools.clone());
        // Built in its own frame: at opt-level 0 the awaited build reserved
        // twice its size in this poll frame, beneath the session's create.
        meerkat_runtime::stack_relief::box_in_own_frame(|| {
            self.build_agent_with_external_tools(req, external_tools, event_tx)
        })
        .await
    }

    async fn build_agent_taking_tools(
        &self,
        req: &mut CreateSessionRequest,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<FactoryAgent, SessionError> {
        let external_tools = req
            .build
            .as_mut()
            .and_then(|build| build.external_tools.take());
        // Built in its own frame, as in `build_agent`.
        meerkat_runtime::stack_relief::box_in_own_frame(|| {
            self.build_agent_with_external_tools(req, external_tools, event_tx)
        })
        .await
    }

    async fn end_archived_session_background_work(
        &self,
        session: &Session,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<(), SessionError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // A shell-capable build records its background jobs in the job
            // store of this builder's sessions, under the realm the build
            // resolved, which the session's metadata keeps. Where either is
            // absent, no build of the session recorded a job to end.
            let Some(job_store) = self.session_detached_job_store() else {
                return Ok(());
            };
            let Some(realm_id) = session
                .restored_metadata()?
                .and_then(|metadata| metadata.realm_id)
            else {
                return Ok(());
            };
            let session_id = session.id();
            let end = meerkat_tools::builtin::shell::end_session_shell_jobs(
                job_store,
                realm_id.as_str(),
                session_id,
                Some(deadline),
            )
            .await
            .map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "the background shell jobs of archived session {session_id} could not be listed: {error}"
                )))
            })?;
            if !end.cancelled.is_empty() || !end.cancel_requested.is_empty() {
                tracing::info!(
                    session_id = %session_id,
                    cancelled = end.cancelled.len(),
                    cancel_requested = end.cancel_requested.len(),
                    "the background shell jobs an archived session left running were asked to end"
                );
            }
            if !end.unanswered.is_empty() || !end.not_reached.is_empty() {
                // Job ids and the store's error only: never a job's command
                // or environment.
                let refused = end
                    .unanswered
                    .iter()
                    .map(|(job_id, error)| format!("{job_id}: {error}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                let not_reached = end
                    .not_reached
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(SessionError::Agent(
                    meerkat_core::error::AgentError::InternalError(format!(
                        "background shell jobs of archived session {session_id} were left running: \
                         {} could not be asked to end ({refused}); {} were not asked before the \
                         archive's deadline ({not_reached})",
                        end.unanswered.len(),
                        end.not_reached.len()
                    )),
                ));
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (session, deadline);
        Ok(())
    }

    async fn archived_session_background_work_not_ended(
        &self,
        session: &Session,
    ) -> Result<Option<Vec<String>>, SessionError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // The same store and the same realm tag the end of the session's
            // jobs reads. Without a job store this builder cannot look, and
            // without a realm tag on the session it has no tag to look
            // under. Neither is knowledge that no job exists (another
            // composition over the same stores may have recorded one), so
            // both answer "not known". Only a listing that was made answers
            // a list, an empty one included.
            let Some(job_store) = self.session_detached_job_store() else {
                return Ok(None);
            };
            let Some(realm_id) = session
                .restored_metadata()?
                .and_then(|metadata| metadata.realm_id)
            else {
                return Ok(None);
            };
            let session_id = session.id();
            let jobs = meerkat_tools::builtin::shell::session_shell_jobs_not_ended(
                job_store,
                realm_id.as_str(),
                session_id,
            )
            .await
            .map_err(|error| {
                SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
                    "the background shell jobs of archived session {session_id} could not be listed: {error}"
                )))
            })?;
            Ok(Some(jobs.iter().map(ToString::to_string).collect()))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = session;
            Ok(None)
        }
    }
}

impl FactoryAgentBuilder {
    /// The detached-job store the sessions of this builder record their
    /// background jobs in. A session request names no job store of its own
    /// (its build options carry none), so every build of this builder
    /// records in this one; the end of an archived session's jobs reads the
    /// same store through this one place.
    #[cfg(not(target_arch = "wasm32"))]
    fn session_detached_job_store(&self) -> Option<Arc<dyn meerkat_jobs::DetachedJobStore>> {
        self.default_detached_job_store.clone()
    }

    /// The pass over the running waits on detached jobs of the session a
    /// session-owned build is of, as a future that runs it on a task of its
    /// own. `None` for a build that is not session-owned, or that has no job
    /// store or no realm.
    ///
    /// It runs on a task of its own for the reason the agent's construction
    /// does: this seam is reached from inside a parent agent's tool-dispatch
    /// poll as well, and a job store's read must not stack onto that chain.
    /// Made here, the pass leaves one pointer in the build's poll frame. A
    /// pass that goes on after its build was dropped tells a wait the end a
    /// delivery of its job's end tells it, in a registry that is still the
    /// session's, and nothing in any other.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    fn recovered_waits_pass(
        req: &CreateSessionRequest,
        build_config: &AgentBuildConfig,
    ) -> Option<meerkat_runtime::stack_relief::OwnFrameFuture<'static, ()>> {
        let meerkat_core::RuntimeBuildMode::SessionOwned(bindings) =
            &req.build.as_ref()?.runtime_build_mode
        else {
            return None;
        };
        let waits = crate::JobAwaitCoordinator::new(
            build_config.realm_id.as_ref()?.as_str(),
            meerkat_jobs::DetachedJobService::new(Arc::clone(
                build_config.detached_job_store_override.as_ref()?,
            )),
            Arc::clone(bindings.ops_lifecycle()),
        );
        let session_id = bindings.session_id().clone();
        Some(meerkat_runtime::stack_relief::box_in_own_frame(move || {
            meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
                waits.ask_running_waits(&session_id).await;
            })
        }))
    }

    /// Build the agent for `req`, with `external_tools` as the request's
    /// external tool dispatcher.
    ///
    /// The caller decides how the dispatcher is held. When it was moved out
    /// of an owned request, the composed tool surface owns it exclusively and
    /// session-time binding (owner session, ops registry) reaches it.
    async fn build_agent_with_external_tools(
        &self,
        req: &CreateSessionRequest,
        external_tools: Option<Arc<dyn meerkat_core::AgentToolDispatcher>>,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<FactoryAgent, SessionError> {
        let mut build_config = AgentBuildConfig::from_create_session_request(req, event_tx);
        build_config.external_tools = external_tools;
        // Validate the carrier before selecting a member's blob store or recovering waits.
        if let Some(session) = build_config.resume_session.as_ref() {
            session.validate_for_resume()?;
        }
        // A session seeded from an open run's provisional tail carries the
        // run's cursor, and its first turn re-dispatches the round's staged
        // tool calls: its tool surface is connected first. Committed bodies
        // never carry a cursor.
        let resumes_open_run = req
            .build
            .as_ref()
            .and_then(|build| build.resume_session.as_ref())
            .is_some_and(|session| matches!(session.try_run_cursor(), Ok(Some(_))));
        if self.wait_for_mcp || resumes_open_run {
            build_config.wait_for_mcp = true;
        }

        // Inject default LLM client if none provided.
        if build_config.llm_client_override.is_none()
            && let Some(ref client) = self.default_llm_client
        {
            build_config.llm_client_override = Some(client.clone());
        }

        if build_config.agent_llm_client_decorator.is_none()
            && let Some(decorator) = self
                .default_agent_llm_client_decorator
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        {
            build_config.agent_llm_client_decorator = Some(decorator);
        }

        // Inject default tool dispatcher if none provided.
        if build_config.tool_dispatcher_override.is_none()
            && let Some(ref dispatcher) = self.default_tool_dispatcher
        {
            build_config.tool_dispatcher_override = Some(dispatcher.clone());
        }

        // Inject default session store if none provided.
        if build_config.session_store_override.is_none()
            && let Some(ref store) = self.default_session_store
        {
            build_config.session_store_override = Some(store.clone());
        }

        // Inject default mob tools factory if none provided.
        if build_config.mob_tools.is_none()
            && let Some(mob_factory) = self
                .default_mob_tools
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        {
            build_config.mob_tools = Some(mob_factory);
        }

        // Inject default scheduler tools if none provided.
        if build_config.schedule_tools.is_none()
            && let Some(schedule_dispatcher) = self
                .default_schedule_tools
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        {
            build_config.schedule_tools = Some(schedule_dispatcher);
        }

        if build_config.workgraph_tools.is_none()
            && let Some(workgraph_dispatcher) = self
                .default_workgraph_tools
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        {
            build_config.workgraph_tools = Some(workgraph_dispatcher);
            let default_grant = self
                .default_workgraph_namespace_grant
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let (Some(requested), Some(default)) =
                (&build_config.workgraph_namespace_grant, &default_grant)
                && requested != default
            {
                return Err(SessionError::Agent(
                    meerkat_core::error::AgentError::ConfigError(format!(
                        "requested WorkGraph namespace grant {}/{} does not match the injected dispatcher grant {}/{}",
                        requested.realm_id,
                        requested.namespace,
                        default.realm_id,
                        default.namespace
                    )),
                ));
            }
            build_config.workgraph_namespace_grant = default_grant;
        }

        if build_config.blob_store_override.is_none()
            && let Some(blob_store) = self.default_blob_store.clone()
        {
            // A build that names no store takes the builder's, resolved for
            // the member the build is of: a store that keeps a mob's blobs
            // apart answers that mob's own (a session service that resolves
            // the store itself names it on the build, and this is skipped).
            let blob_store = meerkat_core::blob_store_of_member(
                &blob_store,
                build_config.mob_member_binding.as_ref(),
            )
            .map_err(|error| SessionError::Store(Box::new(error)))?;
            build_config.blob_store_override = Some(blob_store);
        }
        if build_config.realm_id.is_none()
            && let Some(realm_id) = self.default_realm_id.clone()
        {
            build_config.realm_id = Some(realm_id);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if build_config.detached_job_store_override.is_none()
            && let Some(job_store) = self.session_detached_job_store()
        {
            build_config.detached_job_store_override = Some(job_store);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if build_config.shell_job_delivery_projector_override.is_none()
            && let Some(projector) = self.default_shell_job_delivery_projector.clone()
        {
            // Bind delivery authority to the session's resolved build realm so
            // it is definitionally the realm handed to DurableShellJobRuntime.
            let projector = match build_config.realm_id.as_ref() {
                Some(realm_id) => projector.bound_to_realm(realm_id.to_string()),
                None => projector,
            };
            build_config.shell_job_delivery_projector_override = Some(Arc::new(projector));
        }
        // A session-owned build is of a registration of the session, and
        // that registration's operations registry may have recovered a wait
        // on a detached job whose job ended while the session had no
        // registration: the end was told to no registry, and no delivery
        // tells it a second time. Every running wait of the session is asked
        // for its job here, in the job store this build's session records
        // its jobs in, before the agent exists. A wait the pass cannot
        // decide is left running with a warning and asked again at the
        // session's next build; it never fails this one.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(pass) = Self::recovered_waits_pass(req, &build_config) {
            pass.await;
        }
        if build_config.image_generation_executor_override.is_none()
            && let Some(executor) = self.default_image_generation_executor.clone()
        {
            build_config.image_generation_executor_override = Some(executor);
        }

        // Built in its own frame, like the build below: at opt-level 0 each
        // awaited future reserved twice its size in this poll frame.
        let config =
            meerkat_runtime::stack_relief::box_in_own_frame(|| self.resolve_config()).await?;

        // Capture the session_context handle before build_agent consumes the
        // RuntimeBuildMode. Needed so the session task can fire
        // `AdvanceSessionContext` on every session-truth mutation (W2-E).
        let session_context = match req.build.as_ref().map(|opts| &opts.runtime_build_mode) {
            Some(meerkat_core::RuntimeBuildMode::SessionOwned(bindings)) => {
                Some(Arc::clone(bindings.session_context()))
            }
            _ => None,
        };
        // The registration's trusted host decides the agent's prepared
        // surface before it is finished, when it installed a gate.
        let surface_gate = match req.build.as_ref().map(|opts| &opts.runtime_build_mode) {
            Some(meerkat_core::RuntimeBuildMode::SessionOwned(bindings)) => {
                bindings.tool_surface_gate()
            }
            _ => None,
        };

        // Keep the original request identity for diagnostics. Looking up an
        // implicit provider builds the full model registry, and resolving
        // the binding walks the realm chain. Only a failed build needs this
        // second resolution, against the same immutable configuration.
        let provider = build_config.provider;
        let model = build_config.model.clone();
        let auth_binding = build_config.auth_binding.clone();
        let realm_id = build_config.realm_id.clone();

        // Agent construction descends through provider resolution, tool
        // composition, and session-runtime registration; at opt-level=0
        // those poll frames are large, and this seam is reached both from
        // surface create_session calls and from inside a parent agent's
        // tool-dispatch poll (mob spawn/delegate). Build on a fresh task so
        // child-agent construction never stacks onto the caller's poll
        // chain (2 MiB production worker-stack budget).
        //
        // The relieved build and both constructions inside it are built in
        // their own frames: at opt-level 0 each awaited future reserved
        // twice its size in the poll frame awaiting it.
        // What the provider runtime adds to the kind of a provider-auth
        // failure of this build: the errors a build fails with carry none,
        // so this build's clone of the factory hands its resolutions a slot.
        let auth_failure_detail = meerkat_core::AuthFailureDetailSlot::new();
        let factory = self
            .factory
            .clone()
            .with_auth_failure_detail_slot(auth_failure_detail.clone());
        let agent = meerkat_runtime::stack_relief::box_in_own_frame(move || {
            meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
                let result = match surface_gate {
                    Some(gate) => {
                        meerkat_runtime::stack_relief::box_in_own_frame(|| {
                            factory.build_agent_through_surface_gate(
                                build_config,
                                &config,
                                gate.as_ref(),
                            )
                        })
                        .await
                    }
                    None => {
                        meerkat_runtime::stack_relief::box_in_own_frame(|| {
                            factory.build_agent(build_config, &config)
                        })
                        .await
                    }
                };
                result.map_err(|error| {
                    let provider_error_context = provider.or_else(|| {
                        config
                            .model_registry(meerkat_models::canonical())
                            .ok()
                            .and_then(|registry| registry.entry(&model).map(|entry| entry.provider))
                    });
                    let auth_binding_error_context = provider_error_context.and_then(|provider| {
                        meerkat_core::resolve_auth_binding_candidates_for_provider(
                            &config,
                            provider,
                            auth_binding.as_ref(),
                            realm_id.as_ref(),
                            true,
                        )
                        .ok()
                        .and_then(|candidates| candidates.into_iter().next())
                        .filter(|target| !target.auth_binding.is_env_default())
                        .map(|target| target.auth_binding)
                    });

                    (error, provider_error_context, auth_binding_error_context)
                })
            })
        })
        .await
        .map_err(
            |(error, provider_error_context, auth_binding_error_context)| {
                build_agent_error_to_session_error(
                    error,
                    provider_error_context,
                    auth_binding_error_context.as_ref(),
                    auth_failure_detail.take(),
                )
            },
        )?;
        Ok(FactoryAgent {
            agent,
            session_context,
            pending_head_canonical_boundary: None,
            acknowledged_head_canonical_boundary: None,
        })
    }
}

/// Convenience: build an `EphemeralSessionService` backed by `AgentFactory`.
pub fn build_ephemeral_service(
    factory: AgentFactory,
    config: Config,
    max_sessions: usize,
) -> EphemeralSessionService<FactoryAgentBuilder> {
    let builder = FactoryAgentBuilder::new(factory, config);
    crate::surface::build_embedded_service_from_builder(builder, max_sessions)
}

/// Convenience: build a `PersistentSessionService` backed by `AgentFactory`.
#[cfg(feature = "session-store")]
fn set_default_workgraph_tools_from_persistence(
    builder: &FactoryAgentBuilder,
    persistence: &PersistenceBundle,
) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(manifest) = persistence.manifest() {
        let service = crate::WorkGraphService::with_scope(
            persistence.workgraph_store(),
            manifest.realm.as_str().to_owned(),
            crate::WorkNamespace::default(),
        );
        crate::surface::set_default_workgraph_namespace_grant(
            builder,
            Some(service.namespace_grant().clone()),
        );
        crate::surface::set_default_workgraph_tools(
            builder,
            Some(crate::surface::session_workgraph_tools(service)),
        );
    }
}

#[cfg(feature = "session-store")]
pub fn build_persistent_service_with_runtime_adapter(
    factory: AgentFactory,
    config: Config,
    max_sessions: usize,
    persistence: PersistenceBundle,
) -> Result<
    (
        meerkat_session::PersistentSessionService<FactoryAgentBuilder>,
        Arc<meerkat_runtime::MeerkatMachine>,
    ),
    crate::surface::RuntimeBackedCompositionError,
> {
    let builder = FactoryAgentBuilder::new(factory, config);
    set_default_workgraph_tools_from_persistence(&builder, &persistence);
    crate::surface::build_runtime_backed_service(builder, max_sessions, persistence)
}

/// Convenience: build a `PersistentSessionService` backed by `AgentFactory`.
#[cfg(feature = "session-store")]
pub fn build_persistent_service(
    factory: AgentFactory,
    config: Config,
    max_sessions: usize,
    persistence: PersistenceBundle,
) -> Result<
    meerkat_session::PersistentSessionService<FactoryAgentBuilder>,
    crate::surface::RuntimeBackedCompositionError,
> {
    build_persistent_service_with_runtime_adapter(factory, config, max_sessions, persistence)
        .map(|(service, _runtime_adapter)| service)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use futures::stream;
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmEvent, LlmRequest};
    use meerkat_core::Config;
    use meerkat_core::comms::InputSource;
    use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;
    use meerkat_core::service::{SessionBuildOptions, SessionService};
    use meerkat_core::{
        Provider, ToolCallView, ToolDef, ToolDispatchOutcome, ToolError, ToolResult,
    };
    use meerkat_llm_core::{
        ImageGenerationExecutor, ProviderImageGenerationOutput, ProviderImageGenerationRequest,
    };
    use meerkat_runtime::MeerkatMachine;
    use meerkat_schedule::{MemoryScheduleStore, ScheduleService, ScheduleToolDispatcher};
    use meerkat_session::ephemeral::SessionAgent;
    use meerkat_store::MemoryBlobStore;
    use std::pin::Pin;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tempfile::TempDir;

    #[cfg(feature = "openai-live")]
    struct AllowLiveBridgeModelOnly;

    #[cfg(feature = "openai-live")]
    #[async_trait]
    impl meerkat_core::ToolDispatchAdmission for AllowLiveBridgeModelOnly {
        async fn await_dispatch_admission(
            &self,
            _call: ToolCallView<'_>,
            _context: Option<&meerkat_core::ToolDispatchContext>,
            _effect_kind: meerkat_core::LiveBridgeEffectKind,
        ) -> Result<(), ToolError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn browser_factory_builder_preserves_typed_capability_refusal() {
        use meerkat_capabilities::{BrowserRuntimeProfile, RuntimeProfileCapability};
        let expected = BrowserRuntimeProfile
            .require(RuntimeProfileCapability::Shell)
            .unwrap_err();
        let builder = FactoryAgentBuilder::new(
            AgentFactory::minimal().with_browser_runtime_profile(),
            Config::default(),
        );
        let request = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "excluded-before-provider".into(),
            prompt: "".into(),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(meerkat_core::service::SessionBuildOptions {
                override_shell: meerkat_core::ToolCategoryOverride::Enable,
                ..Default::default()
            }),
            labels: None,
        };
        let (tx, _rx) = mpsc::channel(1);
        let error = match builder.build_agent(&request, tx).await {
            Ok(_) => panic!("excluded shell unexpectedly built"),
            Err(error) => error,
        };
        assert_eq!(error.code(), "CAPABILITY_UNAVAILABLE");
        let SessionError::CapabilityUnavailable(actual) = error else {
            panic!("factory lost typed profile refusal");
        };
        assert_eq!(expected, actual);
    }

    #[test]
    fn restore_rejected_keeps_core_details_through_the_factory() {
        let refusal =
            SessionError::restore_rejected(meerkat_core::service::SessionRestoreRecord::Metadata);
        let expected = refusal.structured_data();
        let message = refusal.to_string();
        let error = build_agent_error_to_session_error(
            BuildAgentError::SessionRestore(meerkat_core::service::SessionRestoreRecord::Metadata),
            None,
            None,
            None,
        );

        assert!(error.is_restore_rejected());
        assert_eq!(error.structured_data(), expected);
        assert_eq!(error.to_string(), message);
    }

    #[test]
    fn llm_client_build_failure_keeps_typed_session_cause() {
        let error = build_agent_error_to_session_error(
            BuildAgentError::LlmClient(meerkat_client::FactoryError::ClientCreationFailed(
                "backend diagnostic that callers must not classify by text".to_string(),
            )),
            Some(Provider::OpenAI),
            None,
            None,
        );

        assert!(error.is_build_llm_identity_unresolvable());
    }

    /// A refused grant gate stays typed on the session error path: the agent
    /// error carries the refusal, and the error's structured data names it.
    #[test]
    fn grant_gate_build_failure_keeps_its_typed_refusal() {
        let error = build_agent_error_to_session_error(
            BuildAgentError::GrantGate(crate::GrantGateBuildError::FamilyNotMounted {
                family: "comms".to_string(),
            }),
            Some(Provider::OpenAI),
            None,
            None,
        );

        assert!(
            matches!(
                &error,
                SessionError::Agent(meerkat_core::error::AgentError::ToolGrantGateRefused(refusal))
                    if matches!(
                        refusal.as_ref(),
                        meerkat_core::tool_grant::GrantGateRefusal::FamilyNotMounted { family }
                            if family == "comms"
                    )
            ),
            "got: {error:?}"
        );
        assert_eq!(
            error.structured_data(),
            Some(serde_json::json!({
                "kind": "tool_grant_gate_refused",
                "tool_grant_gate_refusal": {"kind": "family_not_mounted", "family": "comms"},
            }))
        );
    }

    /// A refused `reasoning_effort` level stays typed on the session error
    /// path: the agent error carries the refusal the build raised, and the
    /// error's structured data is the documented object. A refusal that
    /// names no route keeps `"route": null`.
    #[test]
    fn reasoning_effort_build_failure_keeps_its_typed_refusal() {
        for (route, retryable, reason) in [
            (
                serde_json::json!({"backend": "anthropic_api", "api": "messages"}),
                false,
                "unsupported_level",
            ),
            (serde_json::Value::Null, false, "supported_levels_unknown"),
            (
                serde_json::json!({"backend": "copilot", "api": "responses"}),
                true,
                "supported_levels_unavailable",
            ),
        ] {
            let document = serde_json::json!({
                "requested": "max", "provider": "anthropic", "model": "claude-opus-4-5",
                "route": route, "reason": reason, "supported": null, "facts": null,
            });
            let refusal: meerkat_core::ReasoningEffortRefusal =
                serde_json::from_value(document.clone()).expect("a refusal document reads");
            let error = build_agent_error_to_session_error(
                BuildAgentError::ReasoningEffortRefused(Box::new(refusal.clone())),
                Some(Provider::Anthropic),
                None,
                None,
            );
            assert!(
                matches!(
                    &error,
                    SessionError::Agent(
                        meerkat_core::error::AgentError::ReasoningEffortRefused(carried)
                    ) if **carried == refusal
                ),
                "got: {error:?}"
            );
            assert_eq!(error.to_string(), format!("agent error: {refusal}"));
            assert_eq!(
                error.structured_data(),
                Some(serde_json::json!({
                    "kind": "reasoning_effort_refused",
                    "retryable": retryable,
                    "reasoning_effort_refusal": document,
                }))
            );
        }
    }

    #[test]
    fn provider_auth_build_failure_keeps_typed_session_payload() {
        let binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("global").unwrap(),
            binding: meerkat_core::BindingId::parse("openai").unwrap(),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let error = build_agent_error_to_session_error(
            BuildAgentError::LlmClient(meerkat_client::FactoryError::ProviderAuth(
                meerkat_llm_core::provider_runtime::ProviderAuthError::Auth(
                    meerkat_core::AuthError::InteractiveLoginRequired,
                ),
            )),
            Some(Provider::OpenAI),
            Some(&binding),
            None,
        );

        assert!(error.is_build_llm_identity_unresolvable());
        assert_eq!(
            error.provider_auth_failure_data(),
            Some(meerkat_core::service::SessionProviderAuthFailure {
                kind: meerkat_core::AuthErrorKind::InteractiveLoginRequired,
                provider: Provider::OpenAI,
                realm_id: Some(meerkat_core::RealmId::parse("global").unwrap()),
                binding_id: Some(meerkat_core::BindingId::parse("openai").unwrap()),
            })
        );
        let data = error.structured_data().expect("structured auth failure");
        assert_eq!(data["cause"], "provider_auth");
        assert_eq!(data["kind"], "interactive_login_required");
        assert_eq!(data["provider"], "openai");
        assert_eq!(data["realm_id"], "global");
        assert_eq!(data["binding_id"], "openai");
    }

    fn copilot_account() -> meerkat_core::AuthCredentialIdentity {
        meerkat_core::AuthCredentialIdentity::Account(meerkat_core::CredentialAccountRef {
            realm: meerkat_core::RealmId::parse("global").unwrap(),
            account: meerkat_core::CredentialAccountId::parse("github_copilot").unwrap(),
        })
    }

    fn copilot_openai_binding() -> meerkat_core::AuthBindingRef {
        meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("global").unwrap(),
            binding: meerkat_core::BindingId::parse("copilot_openai").unwrap(),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        }
    }

    /// A build refused because the account behind its route does not serve
    /// the model the caller named is the caller's input: the session error
    /// carries the typed kind `account_model_refused` with `retryable` false
    /// and the account's statement, built from the typed refusal. It stays a
    /// build failure of the model identity. Its sentence is written from
    /// the typed refusal: it keeps the ids the account offers and names the
    /// request's binding, not the credential's identity.
    #[test]
    fn a_model_the_account_does_not_serve_is_a_typed_refusal_of_the_callers_input() {
        use meerkat_llm_core::provider_runtime::AccountModelRefusal;

        let binding = copilot_openai_binding();
        let model = "gpt-5.4-mini".to_string();
        let cases = [
            (
                AccountModelRefusal::NotOffered {
                    credential: copilot_account(),
                    model: model.clone(),
                    available: vec!["gpt-5.5".to_string(), "gpt-5.6-luna".to_string()],
                },
                serde_json::json!({
                    "reason": "not_offered",
                    "provider": "openai",
                    "model": "gpt-5.4-mini",
                    "available": ["gpt-5.5", "gpt-5.6-luna"],
                    "realm_id": "global",
                    "binding_id": "copilot_openai",
                }),
                "account model refused: the account behind global/copilot_openai does not offer \
                 model 'gpt-5.4-mini'; it offers: gpt-5.5, gpt-5.6-luna",
            ),
            (
                AccountModelRefusal::PolicyNotEnabled {
                    credential: copilot_account(),
                    model: model.clone(),
                    state: "disabled".to_string(),
                },
                serde_json::json!({
                    "reason": "policy_not_enabled",
                    "provider": "openai",
                    "model": "gpt-5.4-mini",
                    "policy_state": "disabled",
                    "realm_id": "global",
                    "binding_id": "copilot_openai",
                }),
                "account model refused: the account behind global/copilot_openai lists model \
                 'gpt-5.4-mini' with policy state 'disabled', not 'enabled'",
            ),
            (
                AccountModelRefusal::NoEndpoints {
                    credential: copilot_account(),
                    model: model.clone(),
                },
                serde_json::json!({
                    "reason": "no_endpoints",
                    "provider": "openai",
                    "model": "gpt-5.4-mini",
                    "realm_id": "global",
                    "binding_id": "copilot_openai",
                }),
                "account model refused: the account behind global/copilot_openai lists model \
                 'gpt-5.4-mini' with no endpoints",
            ),
            (
                AccountModelRefusal::UnsupportedEndpoints {
                    credential: copilot_account(),
                    model,
                },
                serde_json::json!({
                    "reason": "unsupported_endpoints",
                    "provider": "openai",
                    "model": "gpt-5.4-mini",
                    "realm_id": "global",
                    "binding_id": "copilot_openai",
                }),
                "account model refused: the account behind global/copilot_openai offers model \
                 'gpt-5.4-mini' on no endpoint Meerkat speaks",
            ),
        ];
        let credential = copilot_account().to_string();
        for (refusal, document, sentence) in cases {
            let said = refusal.to_string();
            assert!(
                said.contains(&credential),
                "the account's own statement names its credential: {said}"
            );
            let error = build_agent_error_to_session_error(
                BuildAgentError::LlmClient(meerkat_client::FactoryError::AccountModel(Box::new(
                    refusal,
                ))),
                Some(Provider::OpenAI),
                Some(&binding),
                None,
            );
            assert_eq!(
                error.structured_data(),
                Some(serde_json::json!({
                    "kind": "account_model_refused",
                    "retryable": false,
                    "account_model_refusal": document,
                    "agent_build_failure_cause": "LlmIdentityUnresolvable",
                })),
                "{said}"
            );
            assert!(error.is_build_llm_identity_unresolvable(), "{said}");
            assert_eq!(
                meerkat_contracts::error::session_transport_error_code(&error),
                meerkat_contracts::ErrorCode::InvalidParams,
                "{said}"
            );
            assert_eq!(
                error.to_string(),
                sentence,
                "the sentence says what the account stated and names the binding"
            );
            assert!(
                !error.to_string().contains(&credential),
                "the sentence does not name the credential's identity: {error}"
            );
        }
    }

    /// A build without a named binding names none, and one whose provider
    /// is not resolved names none: the refusal is still typed.
    #[test]
    fn an_account_model_refusal_without_a_binding_names_none() {
        use meerkat_llm_core::provider_runtime::AccountModelRefusal;

        let error = build_agent_error_to_session_error(
            BuildAgentError::LlmClient(meerkat_client::FactoryError::AccountModel(Box::new(
                AccountModelRefusal::NotOffered {
                    credential: copilot_account(),
                    model: "gpt-5.4-mini".to_string(),
                    available: Vec::new(),
                },
            ))),
            None,
            None,
            None,
        );
        assert_eq!(
            error.structured_data(),
            Some(serde_json::json!({
                "kind": "account_model_refused",
                "retryable": false,
                "account_model_refusal": {
                    "reason": "not_offered",
                    "model": "gpt-5.4-mini",
                },
                "agent_build_failure_cause": "LlmIdentityUnresolvable",
            }))
        );
        assert_eq!(
            error.to_string(),
            "account model refused: the account behind the route does not offer model \
             'gpt-5.4-mini'"
        );
    }

    /// An account whose model list is not loaded says nothing about the
    /// model: that build failure keeps the class it had, with no kind, and
    /// so does a client build that failed for another reason. The sentence
    /// of the list that is not loaded names the request's binding, with
    /// and without one, and not the credential's identity; the other
    /// failure keeps its own text.
    #[test]
    fn a_model_list_that_is_not_loaded_keeps_the_released_build_failure() {
        use meerkat_llm_core::provider_runtime::{AccountModelRefusal, ProviderClientError};

        let binding = copilot_openai_binding();
        let credential = copilot_account().to_string();
        let list_not_loaded = || {
            meerkat_client::FactoryError::AccountModel(Box::new(
                AccountModelRefusal::ModelsUnavailable {
                    credential: copilot_account(),
                    model: "gpt-5.4-mini".to_string(),
                },
            ))
        };
        let route_text = "the route could not build its client";
        for (failure, named_binding, sentence) in [
            (
                list_not_loaded(),
                Some(&binding),
                "account model refused: the model list of the account behind \
                 global/copilot_openai is not available, so it cannot define model \
                 'gpt-5.4-mini'; retry once the list loads"
                    .to_string(),
            ),
            (
                list_not_loaded(),
                None,
                "account model refused: the model list of the account behind the route is not \
                 available, so it cannot define model 'gpt-5.4-mini'; retry once the list loads"
                    .to_string(),
            ),
            (
                meerkat_client::FactoryError::ClientBuild(ProviderClientError::ClientInit(
                    route_text.to_string(),
                )),
                Some(&binding),
                meerkat_client::FactoryError::ClientBuild(ProviderClientError::ClientInit(
                    route_text.to_string(),
                ))
                .to_string(),
            ),
        ] {
            let said = failure.to_string();
            let error = build_agent_error_to_session_error(
                BuildAgentError::LlmClient(failure),
                Some(Provider::OpenAI),
                named_binding,
                None,
            );
            assert_eq!(
                error.structured_data(),
                Some(serde_json::json!({
                    "agent_build_failure_cause": "LlmIdentityUnresolvable",
                })),
                "{said}"
            );
            assert_eq!(
                meerkat_contracts::error::session_transport_error_code(&error),
                meerkat_contracts::ErrorCode::InternalError,
                "{said}"
            );
            assert_eq!(error.to_string(), sentence, "{said}");
            assert!(
                !error.to_string().contains(&credential),
                "the sentence does not name the credential's identity: {error}"
            );
        }
    }

    /// A build whose provider resolution needs a new sign-in (a Copilot mint
    /// whose model listing refused the token twice returns exactly this
    /// error) is the typed provider-auth session error of kind
    /// `user_reauth_required`. It is not a refused `reasoning_effort` level:
    /// its data names no refusal and no `retryable`, and its kind does not
    /// clear on its own.
    #[test]
    fn a_build_that_needs_a_new_sign_in_is_a_typed_sign_in_failure() {
        let binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("global").unwrap(),
            binding: meerkat_core::BindingId::parse("copilot_openai").unwrap(),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let error = build_agent_error_to_session_error(
            BuildAgentError::LlmClient(meerkat_client::FactoryError::ProviderAuth(
                meerkat_llm_core::provider_runtime::ProviderAuthError::Auth(
                    meerkat_core::AuthError::UserReauthRequired,
                ),
            )),
            Some(Provider::OpenAI),
            Some(&binding),
            None,
        );
        println!("build that needs a new sign-in: session error Display = {error}");
        println!(
            "build that needs a new sign-in: session error code = {}",
            error.code()
        );

        assert!(
            !matches!(
                &error,
                SessionError::Agent(meerkat_core::error::AgentError::ReasoningEffortRefused(_))
            ),
            "a sign-in failure is not a refused reasoning effort level: {error:?}"
        );
        assert!(error.is_build_llm_identity_unresolvable());
        let failure = error
            .provider_auth_failure_data()
            .expect("a typed provider-auth failure");
        assert_eq!(
            failure,
            meerkat_core::service::SessionProviderAuthFailure {
                kind: meerkat_core::AuthErrorKind::UserReauthRequired,
                provider: Provider::OpenAI,
                realm_id: Some(meerkat_core::RealmId::parse("global").unwrap()),
                binding_id: Some(meerkat_core::BindingId::parse("copilot_openai").unwrap()),
            }
        );
        assert!(!failure.kind.clears_on_its_own());
        assert_eq!(
            error.to_string(),
            "provider authentication failed: provider=openai kind=user_reauth_required \
             binding=global/copilot_openai"
        );
        let data = error.structured_data().expect("structured auth failure");
        println!("build that needs a new sign-in: session error data = {data}");
        assert_eq!(data["cause"], "provider_auth");
        assert_eq!(data["kind"], "user_reauth_required");
        assert_eq!(data["provider"], "openai");
        assert_eq!(data["realm_id"], "global");
        assert_eq!(data["binding_id"], "copilot_openai");
        assert!(data.get("retryable").is_none(), "{data}");
        assert!(data.get("reasoning_effort_refusal").is_none(), "{data}");
    }

    #[test]
    fn provider_auth_public_message_redacts_provider_diagnostics() {
        let error = build_agent_error_to_session_error(
            BuildAgentError::LlmClient(meerkat_client::FactoryError::ProviderAuth(
                meerkat_llm_core::provider_runtime::ProviderAuthError::Auth(
                    meerkat_core::AuthError::RefreshFailed(
                        "sentinel-token-endpoint-body".to_string(),
                    ),
                ),
            )),
            Some(Provider::OpenAI),
            None,
            None,
        );

        assert!(!error.to_string().contains("sentinel-token-endpoint-body"));
        assert_eq!(
            error
                .provider_auth_failure_data()
                .map(|failure| failure.kind),
            Some(meerkat_core::AuthErrorKind::RefreshFailed)
        );
    }

    /// A credential source that cannot answer now (a token exchange outage)
    /// keeps its typed kind on the session error, and its reason stays out
    /// of the public message: a caller reads `source_unavailable`, a kind
    /// that clears on its own, and can build again later.
    #[test]
    fn a_source_outage_build_failure_keeps_its_kind() {
        let error = build_agent_error_to_session_error(
            BuildAgentError::LlmClient(meerkat_client::FactoryError::ProviderAuth(
                meerkat_llm_core::provider_runtime::ProviderAuthError::Auth(
                    meerkat_core::AuthError::SourceUnavailable {
                        reason: "sentinel-exchange-answer".to_string(),
                    },
                ),
            )),
            Some(Provider::OpenAI),
            None,
            None,
        );

        assert!(!error.to_string().contains("sentinel-exchange-answer"));
        let failure = error
            .provider_auth_failure_data()
            .expect("a typed provider-auth failure");
        assert_eq!(failure.kind, meerkat_core::AuthErrorKind::SourceUnavailable);
        assert!(failure.kind.clears_on_its_own());
        let data = error.structured_data().expect("structured auth failure");
        assert_eq!(data["kind"], "source_unavailable");
        assert_eq!(error.provider_auth_failure_detail(), None);
        assert!(data.get("detail").is_none(), "no detail is no member");
    }

    /// A source failure for which the provider runtime stated a typed
    /// detail into the build's slot (a token exchange the provider refused
    /// without naming a reason) keeps its kind and carries the detail on the
    /// session error: by name in the typed data, and as the advice in the
    /// public message. The error itself is the released one and holds no
    /// detail. The source's own reason still stays out of both.
    #[test]
    fn a_refused_exchange_build_failure_carries_its_detail() {
        let error = build_agent_error_to_session_error(
            BuildAgentError::LlmClient(meerkat_client::FactoryError::ProviderAuth(
                meerkat_llm_core::provider_runtime::ProviderAuthError::Auth(
                    meerkat_core::AuthError::SourceUnavailable {
                        reason: "sentinel-exchange-answer".to_string(),
                    },
                ),
            )),
            Some(Provider::OpenAI),
            None,
            Some(meerkat_core::AuthFailureDetail::TokenExchangeRefused),
        );

        let message = error.to_string();
        assert!(!message.contains("sentinel-exchange-answer"), "{message}");
        assert!(
            message.ends_with(
                "provider authentication failed: provider=openai kind=source_unavailable \
                 detail=token_exchange_refused. The provider refused the account's token \
                 exchange and named neither a rate limit nor an action on the account: try \
                 again, and if it is refused again, sign in again or check the account's access."
            ),
            "{message}"
        );
        let failure = error
            .provider_auth_failure_data()
            .expect("a typed provider-auth failure");
        assert_eq!(failure.kind, meerkat_core::AuthErrorKind::SourceUnavailable);
        assert!(failure.kind.clears_on_its_own(), "the kind does not move");
        assert_eq!(
            error.provider_auth_failure_detail(),
            Some(meerkat_core::AuthFailureDetail::TokenExchangeRefused)
        );
        let data = error.structured_data().expect("structured auth failure");
        assert_eq!(data["kind"], "source_unavailable");
        assert_eq!(data["detail"], "token_exchange_refused");
        assert!(!data.to_string().contains("sentinel-exchange-answer"));
    }

    struct MockLlmClient {
        delta: &'static str,
    }

    #[cfg(feature = "openai-live")]
    struct MidRunCancellationClient {
        calls: AtomicUsize,
        saw_member_tool: AtomicBool,
        seen_tools: Mutex<Vec<String>>,
    }

    #[cfg(feature = "openai-live")]
    struct BlockingMemberToolDispatcher {
        started: Arc<tokio::sync::Notify>,
        dispatches: AtomicUsize,
        tools: Arc<[Arc<ToolDef>]>,
    }

    #[cfg(feature = "openai-live")]
    struct CountingAgentSessionStore {
        saves: AtomicUsize,
    }

    #[cfg(feature = "openai-live")]
    struct CountingSessionCheckpointer {
        checkpoints: AtomicUsize,
    }

    #[cfg(feature = "openai-live")]
    struct CountingHookEngine {
        calls: AtomicUsize,
    }

    #[cfg(feature = "openai-live")]
    struct PolicyProbeDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
        catalog: Arc<[meerkat_core::ToolCatalogEntry]>,
        exact_catalog: bool,
        dispatches: AtomicUsize,
    }

    fn provider_for_successful_test_model(model: &str) -> Provider {
        if model.starts_with("claude-") {
            Provider::Anthropic
        } else if model.starts_with("gpt-") || model.starts_with("o1-") {
            Provider::OpenAI
        } else if model.starts_with("gemini-") {
            Provider::Gemini
        } else {
            Provider::Other
        }
    }

    impl Default for MockLlmClient {
        fn default() -> Self {
            Self { delta: "ok" }
        }
    }

    #[cfg(feature = "openai-live")]
    #[async_trait]
    impl LlmClient for MidRunCancellationClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<
            Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>,
        > {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 1 {
                *self.seen_tools.lock().expect("seen tools lock") = request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect();
                self.saw_member_tool.store(
                    request
                        .tools
                        .iter()
                        .any(|tool| tool.name == "member_lookup"),
                    Ordering::SeqCst,
                );
                return Box::pin(stream::iter(vec![
                    Ok(LlmEvent::ToolCallComplete {
                        id: "live-bridge-member-call".to_string(),
                        name: "member_lookup".to_string(),
                        args: serde_json::json!({}),
                        meta: None,
                    }),
                    Ok(LlmEvent::UsageUpdate {
                        usage: meerkat_core::TurnUsage::host_declared(
                            provider_for_successful_test_model(&request.model),
                            &request.model,
                            meerkat_core::Usage {
                                input_tokens: 7,
                                ..meerkat_core::Usage::default()
                            },
                        ),
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    }),
                ]));
            }
            Box::pin(stream::iter(vec![
                Ok(LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        provider_for_successful_test_model(&request.model),
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                }),
            ]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Anthropic
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            Ok(())
        }
    }

    #[cfg(feature = "openai-live")]
    #[async_trait]
    impl meerkat_core::AgentToolDispatcher for BlockingMemberToolDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        async fn dispatch(
            &self,
            _call: ToolCallView<'_>,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            self.dispatches.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            futures::future::pending().await
        }

        fn live_bridge_effect_kind(&self, _tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
            meerkat_core::LiveBridgeEffectKind::ToolDispatch
        }
    }

    #[cfg(feature = "openai-live")]
    #[async_trait]
    impl meerkat_core::HookEngine for CountingHookEngine {
        fn mandatory_topology(
            &self,
            _overrides: Option<&meerkat_core::HookRunOverrides>,
        ) -> Result<meerkat_core::HookMandatoryTopology, meerkat_core::HookEngineError> {
            Ok(meerkat_core::HookMandatoryTopology::none())
        }

        async fn execute(
            &self,
            _invocation: meerkat_core::HookInvocation,
            _overrides: Option<&meerkat_core::config::HookRunOverrides>,
        ) -> Result<meerkat_core::HookExecutionReport, meerkat_core::HookEngineError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(meerkat_core::HookExecutionReport::empty())
        }
    }

    #[cfg(feature = "openai-live")]
    #[async_trait]
    impl meerkat_core::AgentToolDispatcher for PolicyProbeDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
            meerkat_core::ToolCatalogCapabilities {
                exact_catalog: self.exact_catalog,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        async fn dispatch(
            &self,
            _call: ToolCallView<'_>,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            self.dispatches.fetch_add(1, Ordering::SeqCst);
            Err(ToolError::execution_failed(
                "policy probe dispatcher must never run",
            ))
        }
    }

    #[cfg(feature = "openai-live")]
    #[async_trait]
    impl meerkat_core::AgentSessionStore for CountingAgentSessionStore {
        async fn save(
            &self,
            _session: &meerkat_core::Session,
        ) -> Result<(), meerkat_core::AgentError> {
            self.saves.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn load(
            &self,
            _id: &str,
        ) -> Result<Option<meerkat_core::Session>, meerkat_core::AgentError> {
            Ok(None)
        }
    }

    #[cfg(feature = "openai-live")]
    #[async_trait]
    impl meerkat_core::SessionCheckpointer for CountingSessionCheckpointer {
        async fn checkpoint_run(
            &self,
            _session: &mut meerkat_core::Session,
            _run_id: &meerkat_core::RunId,
            _previous: Option<&meerkat_core::RunCheckpointReceipt>,
        ) -> Result<Option<meerkat_core::RunCheckpointReceipt>, meerkat_core::AgentError> {
            self.checkpoints.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
    }

    struct CaptureToolClient {
        inner: meerkat_client::TestClient,
        seen_tools: Mutex<Vec<String>>,
    }

    impl Default for CaptureToolClient {
        fn default() -> Self {
            Self {
                inner: meerkat_client::TestClient::for_provider(Provider::Anthropic),
                seen_tools: Mutex::new(Vec::new()),
            }
        }
    }

    impl CaptureToolClient {
        fn tool_names(&self) -> Vec<String> {
            self.seen_tools.lock().expect("capture lock").clone()
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl LlmClient for CaptureToolClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<
            Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>,
        > {
            *self.seen_tools.lock().expect("capture lock") = request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            self.inner.stream(request)
        }

        fn provider(&self) -> meerkat_core::Provider {
            self.inner.provider()
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            self.inner.health_check().await
        }
    }

    struct FakeImageGenerationExecutor;

    #[cfg(not(target_arch = "wasm32"))]
    fn self_hosted_inline_video_config(inline_video: bool) -> Config {
        let mut config = Config::default();
        config.self_hosted.servers.insert(
            "local".to_string(),
            meerkat_core::SelfHostedServerConfig {
                transport: meerkat_core::SelfHostedTransport::OpenAiCompatible,
                base_url: "http://127.0.0.1:11434".to_string(),
                api_style: meerkat_core::SelfHostedApiStyle::Responses,
            },
        );
        config.self_hosted.models.insert(
            "video-alias".to_string(),
            meerkat_core::SelfHostedModelConfig {
                server: "local".to_string(),
                remote_model: "video-model".to_string(),
                display_name: "Video Alias".to_string(),
                family: "video-family".to_string(),
                tier: meerkat_core::model_profile::catalog::ModelTier::Supported,
                context_window: None,
                max_input_tokens: None,
                max_output_tokens: None,
                vision: true,
                image_tool_results: true,
                inline_video,
                supports_temperature: true,
                supports_thinking: false,
                supports_reasoning: false,
                supports_web_search: false,
                call_timeout_secs: None,
                stream_inactivity_timeout_secs: None,
                reasoning_effort_levels: None,
            },
        );
        config
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn inline_video_capability_reads_current_config_store() {
        let initial_config = self_hosted_inline_video_config(false);
        let current_config = self_hosted_inline_video_config(true);
        let store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(
            meerkat_core::MemoryConfigStore::new(current_config, meerkat_models::canonical()),
        );
        let builder = FactoryAgentBuilder::new_with_config_store(
            AgentFactory::minimal(),
            initial_config,
            store,
        );
        let identity = meerkat_core::SessionLlmIdentity {
            model: "video-alias".to_string(),
            provider: Provider::SelfHosted,
            self_hosted_server_id: Some("local".to_string()),
            provider_params: None,
            auth_binding: None,
        };

        assert_eq!(
            builder.model_supports_inline_video(&identity).await,
            Some(true)
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    struct FailingConfigStore;

    #[cfg(not(target_arch = "wasm32"))]
    #[async_trait]
    impl meerkat_core::ConfigStore for FailingConfigStore {
        async fn get(&self) -> Result<Config, meerkat_core::config::ConfigError> {
            Err(meerkat_core::config::ConfigError::InternalError(
                "store unavailable".to_string(),
            ))
        }
        async fn set(&self, _config: Config) -> Result<(), meerkat_core::config::ConfigError> {
            Ok(())
        }
        async fn patch(
            &self,
            _delta: meerkat_core::config::ConfigDelta,
        ) -> Result<Config, meerkat_core::config::ConfigError> {
            Err(meerkat_core::config::ConfigError::InternalError(
                "store unavailable".to_string(),
            ))
        }
        async fn set_held(
            &self,
            _guard: &meerkat_core::AdmissionGuard,
            _config: Config,
        ) -> Result<(), meerkat_core::config::ConfigError> {
            Ok(())
        }
        async fn patch_held(
            &self,
            _guard: &meerkat_core::AdmissionGuard,
            _delta: meerkat_core::config::ConfigDelta,
        ) -> Result<Config, meerkat_core::config::ConfigError> {
            Err(meerkat_core::config::ConfigError::InternalError(
                "store unavailable".to_string(),
            ))
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn build_agent_fails_closed_on_config_store_read_error() {
        let initial_config = self_hosted_inline_video_config(false);
        let store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(FailingConfigStore);
        let mut builder = FactoryAgentBuilder::new_with_config_store(
            AgentFactory::minimal(),
            initial_config,
            store,
        );
        builder.default_llm_client = Some(Arc::new(MockLlmClient::default()));
        let (event_tx, _event_rx) = mpsc::channel(8);
        let req = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "video-alias".to_string(),
            prompt: "fail closed on stale config".to_string().into(),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions::default()),
            labels: None,
        };

        let result = builder.build_agent(&req, event_tx).await;
        // `FactoryAgent` is not `Debug`, so match the error out rather than
        // `expect_err` (which would require the `Ok` type to be `Debug`).
        let Err(err) = result else {
            panic!("build must fail closed on config-store read error");
        };
        assert!(
            err.to_string()
                .contains("failed to read latest config from store"),
            "expected a typed config-store error, got: {err}"
        );
    }

    /// In-memory realm documents for inheritance tests.
    #[cfg(not(target_arch = "wasm32"))]
    struct RealmDocs(std::collections::BTreeMap<String, Config>);

    #[cfg(not(target_arch = "wasm32"))]
    #[async_trait]
    impl meerkat_core::RealmConfigSource for RealmDocs {
        async fn config_for_realm(
            &self,
            realm: &meerkat_core::connection::RealmId,
        ) -> Result<Option<Config>, meerkat_core::ConfigError> {
            Ok(self.0.get(realm.as_str()).cloned())
        }
    }

    /// A host layer shaped like a deploy's: it sets the default model, and
    /// fills token and tool-call budgets only where the composed config left
    /// them unset.
    #[cfg(not(target_arch = "wasm32"))]
    struct DeployLikeLayer;

    #[cfg(not(target_arch = "wasm32"))]
    impl HostConfigLayer for DeployLikeLayer {
        fn apply(&self, config: &mut Config) {
            config.agent.model = "layer-model".to_string();
            if config.limits.budget.is_none() {
                config.limits.budget = Some(9);
            }
            if config.limits.max_tool_calls.is_none() {
                config.limits.max_tool_calls = Some(7);
            }
        }
    }

    /// The `child` realm's head document under a `global` document that sets
    /// the chain's default model and token budget.
    #[cfg(not(target_arch = "wasm32"))]
    fn child_realm_under_global() -> (RealmInheritance, Config) {
        use meerkat_core::connection::{RealmConfigSection, RealmId};

        let mut global = Config::default();
        global.agent.model = "chain-model".to_string();
        global.limits.budget = Some(1000);
        global
            .realm
            .insert("global".to_string(), RealmConfigSection::default());
        let mut head = Config::default();
        head.realm.insert(
            "child".to_string(),
            RealmConfigSection {
                parent: Some(RealmId::global()),
                ..Default::default()
            },
        );
        let inheritance = RealmInheritance::new(
            Arc::new(RealmDocs(std::collections::BTreeMap::from([(
                "global".to_string(),
                global,
            )]))),
            RealmId::parse("child").expect("valid realm"),
        );
        (inheritance, head)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn realm_inheritance_applies_its_host_layer_after_the_chain_fold() {
        let (inheritance, head) = child_realm_under_global();
        let plain = inheritance
            .compose_over(head.clone())
            .await
            .expect("compose the chain");
        assert_eq!(
            (
                plain.agent.model.as_str(),
                plain.limits.budget,
                plain.limits.max_tool_calls
            ),
            ("chain-model", Some(1000), None)
        );

        let layered = inheritance
            .with_host_layer(Arc::new(DeployLikeLayer))
            .compose_over(head)
            .await
            .expect("compose the chain, then the layer");
        assert_eq!(
            (
                layered.agent.model.as_str(),
                layered.limits.budget,
                layered.limits.max_tool_calls
            ),
            ("layer-model", Some(1000), Some(7)),
            "the layer overrides what it sets, sees the folded chain, and fills only what the \
             chain left unset"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn builder_config_reads_apply_the_host_layer_and_never_write_it() {
        let (inheritance, head) = child_realm_under_global();
        let store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(
            meerkat_core::MemoryConfigStore::new(head, meerkat_models::canonical()),
        );
        let builder = FactoryAgentBuilder::new_with_config_store(
            AgentFactory::minimal(),
            Config::default(),
            Arc::clone(&store),
        );
        *builder
            .realm_inheritance
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(inheritance.with_host_layer(Arc::new(DeployLikeLayer)));

        let built = builder
            .resolve_config()
            .await
            .expect("the config an agent build reads");
        assert_eq!(
            (
                built.agent.model.as_str(),
                built.limits.budget,
                built.limits.max_tool_calls
            ),
            ("layer-model", Some(1000), Some(7))
        );
        let raw = store.get().await.expect("the raw head document");
        assert_eq!(
            (
                raw.agent.model.as_str(),
                raw.limits.budget,
                raw.limits.max_tool_calls
            ),
            (Config::default().agent.model.as_str(), None, None),
            "the layer is never written to the head document"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn session_service_live_identity_matches_factory_resolved_metadata() -> Result<(), String>
    {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, self_hosted_inline_video_config(true));
        builder.default_llm_client = Some(Arc::new(MockLlmClient::default()));
        let service = EphemeralSessionService::new(builder, 10);

        let result = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "video-alias".to_string(),
                prompt: "defer identity parity".to_string().into(),
                system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions::default()),
                labels: None,
            })
            .await
            .map_err(|err| err.to_string())?;

        let live_identity = service
            .live_session_llm_identity(&result.session_id)
            .await
            .map_err(|err| err.to_string())?;
        assert_eq!(live_identity.model, "video-alias");
        assert_eq!(live_identity.provider, Provider::SelfHosted);
        assert_eq!(
            live_identity.self_hosted_server_id.as_deref(),
            Some("local")
        );

        let exported = service
            .export_session(&result.session_id)
            .await
            .map_err(|err| err.to_string())?;
        let metadata = exported
            .session_metadata()
            .ok_or_else(|| "missing session metadata".to_string())?;
        assert_eq!(metadata.llm_identity(), live_identity);

        Ok(())
    }

    /// A session built without the WorkGraph tools can be the target of an
    /// attention binding. Its turn then carries the binding's overlay, whose
    /// allow-list names only WorkGraph tools. The session takes that turn,
    /// as an ordinary turn with its own tools.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_bound_session_built_without_workgraph_tools_takes_its_turn() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, self_hosted_inline_video_config(true));
        builder.default_llm_client = Some(Arc::new(MockLlmClient::default()));
        let service = EphemeralSessionService::new(builder, 10);
        let created = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "video-alias".to_string(),
                prompt: "defer the first turn".to_string().into(),
                system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions::default()),
                labels: None,
            })
            .await
            .map_err(|err| err.to_string())?;

        let workgraph = crate::WorkGraphService::with_scope(
            Arc::new(crate::MemoryWorkGraphStore::new()),
            "host-realm",
            crate::WorkNamespace::default(),
        );
        let goal: crate::GoalCreateRequest = serde_json::from_value(serde_json::json!({
            "title": "bound work",
            "target": { "kind": "session", "session_id": created.session_id.to_string() },
        }))
        .map_err(|err| format!("goal request: {err}"))?;
        workgraph
            .create_goal(goal)
            .await
            .map_err(|err| format!("create goal: {err}"))?;

        let mut request = meerkat_core::StartTurnRequest {
            injected_context: Vec::new(),
            prompt: meerkat_core::ContentInput::Text("take the turn".to_string()),
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                meerkat_core::types::HandlingMode::Queue,
                None,
                None,
            ),
        };
        let _turn_end = crate::surface::prepare_workgraph_attention_turn(
            &service,
            Some(&workgraph),
            &created.session_id,
            &mut request,
        )
        .await
        .map_err(|err| format!("inject the attention overlay: {err}"))?;
        assert!(
            request.runtime.turn_tool_overlay.is_some(),
            "the bound session's turn carries the attention overlay"
        );

        service
            .start_turn(&created.session_id, request)
            .await
            .map_err(|err| {
                format!("a bound session built without the WorkGraph tools takes its turn: {err}")
            })?;
        Ok(())
    }

    /// The ephemeral service's live client replacement reaches the agent's
    /// refusal: a client for another model is refused with the typed hot-swap
    /// error and leaves the live identity alone, and a client for the
    /// session's own model is accepted.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn session_service_client_replacement_keeps_the_session_model() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, self_hosted_inline_video_config(true));
        builder.default_llm_client = Some(Arc::new(MockLlmClient::default()));
        let service = EphemeralSessionService::new(builder, 10);
        let result = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "video-alias".to_string(),
                prompt: "defer client replacement".to_string().into(),
                system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions::default()),
                labels: None,
            })
            .await
            .map_err(|err| err.to_string())?;
        let durable = service
            .live_session_llm_identity(&result.session_id)
            .await
            .map_err(|err| err.to_string())?;
        let client_for = |model: &str| {
            meerkat_client::LlmClientAdapter::try_for_provider_identity(
                Arc::new(MockLlmClient::default()),
                model.to_string(),
                durable.provider,
            )
            .map_err(|err| err.to_string())
        };

        let refused = service
            .set_session_client(&result.session_id, Arc::new(client_for("another-model")?))
            .await;
        match refused {
            Err(SessionError::Agent(
                meerkat_core::error::AgentError::ClientModelChangeRequiresHotSwap {
                    durable_model,
                    requested_model,
                    ..
                },
            )) => {
                assert_eq!(durable_model, "video-alias");
                assert_eq!(requested_model, "another-model");
            }
            other => {
                return Err(format!(
                    "expected the typed hot-swap refusal, got {other:?}"
                ));
            }
        }
        assert_eq!(
            service
                .live_session_llm_identity(&result.session_id)
                .await
                .map_err(|err| err.to_string())?,
            durable
        );

        service
            .set_session_client(&result.session_id, Arc::new(client_for("video-alias")?))
            .await
            .map_err(|err| err.to_string())?;
        assert_eq!(
            service
                .live_session_llm_identity(&result.session_id)
                .await
                .map_err(|err| err.to_string())?,
            durable
        );

        Ok(())
    }

    /// WHAT A LATER BUILD OF A STORED SESSION CARRIES. A session keeps the
    /// peer metadata it was built with: the build that Core's recovery lowers
    /// from the stored session carries that peer metadata again, labels
    /// included, and carries no labels of a request. A host's agent builder
    /// is therefore handed the first build's peer-metadata labels at every
    /// later build of the session, and its request labels at none. The
    /// recovered build names no mob member for a session that is no
    /// member's.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_recovered_build_carries_the_sessions_peer_metadata_and_no_request_labels()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let mut builder = FactoryAgentBuilder::new(
            AgentFactory::new(temp.path().join("sessions")),
            Config::default(),
        );
        builder.default_llm_client = Some(Arc::new(MockLlmClient::default()));
        let peer_meta = meerkat_core::PeerMeta::default()
            .with_description("Reports.")
            .with_label("lang", "rust");
        let first = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.5".to_string(),
            prompt: String::new().into(),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                peer_meta: Some(peer_meta.clone()),
                ..Default::default()
            }),
            labels: Some(std::collections::BTreeMap::from([(
                "team".to_string(),
                "infra".to_string(),
            )])),
        };
        let (event_tx, _event_rx) = mpsc::channel(8);
        let built = builder
            .build_agent(&first, event_tx)
            .await
            .map_err(|err| format!("the first build: {err}"))?;
        let stored = built
            .session_clone()
            .map_err(|err| format!("the built session: {err}"))?;
        let stored_id = stored.id().clone();

        let recovered = meerkat_core::build_recovered_session(
            stored,
            &meerkat_core::SurfaceSessionRecoveryOverrides::default(),
            meerkat_core::SurfaceSessionRecoveryContext::default(),
        )
        .map_err(|err| format!("recovery: {err}"))?
        .into_deferred_create_request();

        assert_eq!(
            recovered.labels, None,
            "a recovered build carries no labels of a request"
        );
        let recovered_build = recovered
            .build
            .as_ref()
            .ok_or("a recovered request carries its build")?;
        assert_eq!(
            recovered_build.peer_meta,
            Some(peer_meta),
            "a recovered build carries the peer metadata the session was built with"
        );
        assert_eq!(
            recovered_build.mob_member_binding, None,
            "a session that is no member's recovers as no member's"
        );
        assert_eq!(
            recovered_build
                .resume_session
                .as_ref()
                .map(|session| session.id()),
            Some(&stored_id),
            "a recovered build carries the stored session"
        );
        assert_eq!(
            recovered_build.session_build_intent(),
            meerkat_core::service::SessionBuildIntent::Resume,
            "a recovered build resumes its session"
        );

        let (event_tx, _event_rx) = mpsc::channel(8);
        builder
            .build_agent(&recovered, event_tx)
            .await
            .map_err(|err| format!("the later build: {err}"))?;
        Ok(())
    }

    /// The session service's own hot swap, the path every live model change
    /// passes (a direct `SessionService` caller included), refuses a target
    /// that cannot carry the operator-instruction entry rows the session
    /// wrote itself where they stand. The session's entry stands after a
    /// conversation row: a target that lowers System rows only in the
    /// leading prefix cannot carry it, nor can a wire that carries one
    /// leading System row. The refusal is typed and changes nothing; a
    /// target that lowers entries anywhere is admitted.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_direct_hot_swap_is_refused_where_the_target_cannot_carry_the_sessions_own_entries()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let mut builder = FactoryAgentBuilder::new(
            AgentFactory::new(temp.path().join("sessions")),
            Config::default(),
        );
        builder.default_llm_client = Some(Arc::new(MockLlmClient::default()));
        let service = EphemeralSessionService::new(builder, 10);
        // A session the factory built and persisted on `gpt-5.5`: its durable
        // session metadata names that identity, so the resumed build accepts
        // it.
        let mut durable_session = Session::new();
        durable_session
            .set_session_metadata(meerkat_core::SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: "gpt-5.5".to_string(),
                max_tokens: 8_192,
                structured_output_retries: 2,
                provider: Provider::OpenAI,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: meerkat_core::SessionTooling::default(),
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: None,
            })
            .map_err(|err| format!("durable session metadata: {err}"))?;
        durable_session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("Hello"),
        ));
        durable_session.append_operator_instruction_activation_for_test(
            "app.example",
            "tone",
            1,
            "Answer formally.",
        )?;
        let created = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "gpt-5.5".to_string(),
                prompt: "defer the next turn".to_string().into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    resume_session: Some(durable_session),
                    ..SessionBuildOptions::default()
                }),
                labels: None,
            })
            .await
            .map_err(|err| err.to_string())?;
        let durable = service
            .live_session_llm_identity(&created.session_id)
            .await
            .map_err(|err| err.to_string())?;
        let swap = |lowering: meerkat_core::InstructionLowering| {
            let client = meerkat_client::LlmClientAdapter::try_for_provider_identity(
                Arc::new(MockLlmClient::default()),
                durable.model.clone(),
                durable.provider,
            )
            .map_err(|err| err.to_string())?;
            let policy = meerkat_core::SessionLlmRequestPolicy {
                model: durable.model.clone(),
                credential_identity: None,
                provider_params: durable.provider_params.clone(),
                provider_tool_defaults: None,
                provider_native_tools: meerkat_core::ProviderNativeToolPolicy::Inherit,
                operator_instruction_lowering: lowering,
            };
            Ok::<_, String>((
                Arc::new(client) as Arc<dyn meerkat_core::AgentLlmClient>,
                policy,
            ))
        };

        // A wire that carries one leading System row takes no entry.
        let lowering = meerkat_core::InstructionLowering::Unavailable;
        let (client, policy) = swap(lowering)?;
        match service
            .hot_swap_session_llm_identity(&created.session_id, client, durable.clone(), policy)
            .await
        {
            Err(SessionError::Agent(meerkat_core::error::AgentError::ConfigError(message)))
                if message.contains("cannot represent the operator-instruction entries") => {}
            other => {
                return Err(format!(
                    "a {lowering:?} target must be refused typed, got {other:?}"
                ));
            }
        }
        assert_eq!(
            service
                .live_session_llm_identity(&created.session_id)
                .await
                .map_err(|err| err.to_string())?,
            durable,
            "a refused swap changes nothing"
        );

        // A target that lowers System rows only inside the leading prefix
        // carries the session's own entry: its request places it there. A
        // target that lowers them anywhere carries it where it stands.
        for lowering in [
            meerkat_core::InstructionLowering::LeadingPrefixOnly,
            meerkat_core::InstructionLowering::MidConversation,
        ] {
            let (client, policy) = swap(lowering)?;
            service
                .hot_swap_session_llm_identity(&created.session_id, client, durable.clone(), policy)
                .await
                .map_err(|err| format!("a {lowering:?} target is admitted: {err}"))?;
        }
        Ok(())
    }

    #[async_trait]
    impl ImageGenerationExecutor for FakeImageGenerationExecutor {
        async fn execute_image_generation(
            &self,
            request: ProviderImageGenerationRequest,
        ) -> Result<ProviderImageGenerationOutput, meerkat_llm_core::LlmError> {
            Ok(ProviderImageGenerationOutput {
                operation_id: request.operation_id,
                terminal_observation:
                    meerkat_core::ImageProviderTerminalObservation::ExecutionFailed,
                images: Vec::new(),
                provider_text: None,
                revised_prompt: meerkat_core::RevisedPromptDisposition::NotRequested,
                native_metadata: meerkat_core::ProviderImageMetadata::NotEmitted,
                warnings: Vec::new(),
            })
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl LlmClient for MockLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<
            Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>,
        > {
            Box::pin(stream::iter(vec![
                Ok(LlmEvent::TextDelta {
                    delta: self.delta.to_string(),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        provider_for_successful_test_model(&request.model),
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                }),
            ]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            Ok(())
        }
    }

    struct CountingAgentLlmClient {
        inner: Arc<dyn meerkat_core::AgentLlmClient>,
        stream_calls: Arc<AtomicUsize>,
    }

    struct CountingAgentLlmRequestAttempt {
        inner: Arc<dyn meerkat_core::AgentLlmRequestAttempt>,
        stream_calls: Arc<AtomicUsize>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl meerkat_core::AgentLlmRequestAttempt for CountingAgentLlmRequestAttempt {
        fn request_pressure(
            &self,
        ) -> Result<Option<meerkat_core::ProviderRequestPressure>, meerkat_core::AgentError>
        {
            self.inner.request_pressure()
        }

        async fn stream_response(
            &self,
            assistant_message_id: meerkat_core::AssistantMessageId,
        ) -> Result<meerkat_core::LlmStreamResult, meerkat_core::AgentError> {
            self.stream_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.stream_response(assistant_message_id).await
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl meerkat_core::AgentLlmClient for CountingAgentLlmClient {
        fn prepare_request_attempt(
            self: Arc<Self>,
            messages: Arc<Vec<meerkat_core::Message>>,
            tools: Arc<[Arc<meerkat_core::ToolDef>]>,
            max_tokens: u32,
            temperature: Option<f32>,
            provider_params: Option<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<Arc<dyn meerkat_core::AgentLlmRequestAttempt>, meerkat_core::AgentError>
        {
            let attempt = Arc::clone(&self.inner).prepare_request_attempt(
                messages,
                tools,
                max_tokens,
                temperature,
                provider_params,
            )?;
            Ok(Arc::new(CountingAgentLlmRequestAttempt {
                inner: attempt,
                stream_calls: Arc::clone(&self.stream_calls),
            }))
        }

        fn request_attempt_authority(&self) -> meerkat_core::RequestAttemptAuthority {
            self.inner.request_attempt_authority()
        }

        async fn stream_response(
            &self,
            messages: &[meerkat_core::Message],
            tools: &[Arc<meerkat_core::ToolDef>],
            max_tokens: u32,
            temperature: Option<f32>,
            provider_params: Option<
                &meerkat_core::lifecycle::run_primitive::ProviderParamsOverride,
            >,
        ) -> Result<meerkat_core::LlmStreamResult, meerkat_core::AgentError> {
            self.stream_calls.fetch_add(1, Ordering::SeqCst);
            self.inner
                .stream_response(messages, tools, max_tokens, temperature, provider_params)
                .await
        }

        fn provider(&self) -> meerkat_core::Provider {
            self.inner.provider()
        }

        fn model(&self) -> &str {
            self.inner.model()
        }

        fn compile_schema(
            &self,
            output_schema: &meerkat_core::OutputSchema,
        ) -> Result<meerkat_core::CompiledSchema, meerkat_core::SchemaError> {
            self.inner.compile_schema(output_schema)
        }
    }

    fn counting_agent_llm_client_decorator(
        constructions: Arc<AtomicUsize>,
        stream_calls: Arc<AtomicUsize>,
    ) -> meerkat_core::AgentLlmClientDecorator {
        Arc::new(move |client| {
            constructions.fetch_add(1, Ordering::SeqCst);
            Arc::new(CountingAgentLlmClient {
                inner: client,
                stream_calls: Arc::clone(&stream_calls),
            })
        })
    }

    #[derive(Default)]
    struct RegistryBindingProbe {
        bound: AtomicBool,
        seen_registry: Mutex<Option<Arc<dyn OpsLifecycleRegistry>>>,
        seen_session_id: Mutex<Option<SessionId>>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl meerkat_core::AgentToolDispatcher for RegistryBindingProbe {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([])
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "noop".to_string(), false).into())
        }

        fn capabilities(&self) -> meerkat_core::agent::DispatcherCapabilities {
            meerkat_core::agent::DispatcherCapabilities {
                ops_lifecycle: true,
            }
        }

        fn bind_ops_lifecycle(
            self: Arc<Self>,
            registry: Arc<dyn OpsLifecycleRegistry>,
            owner_bridge_session_id: SessionId,
        ) -> Result<meerkat_core::agent::BindOutcome, meerkat_core::agent::OpsLifecycleBindError>
        {
            self.bound.store(true, Ordering::SeqCst);
            *self.seen_registry.lock().expect("probe lock") = Some(registry);
            *self.seen_session_id.lock().expect("probe lock") = Some(owner_bridge_session_id);
            Ok(meerkat_core::agent::BindOutcome::Bound(self))
        }
    }

    async fn build_factory_agent_with_mock(
        temp: &TempDir,
        mut build_config: AgentBuildConfig,
    ) -> Result<FactoryAgent, String> {
        let factory = AgentFactory::new(temp.path().join("sessions"));
        build_config.llm_client_override = Some(Arc::new(MockLlmClient::default()));
        let agent = factory
            .build_agent(build_config, &Config::default())
            .await
            .map_err(|err| format!("{err}"))?;
        Ok(FactoryAgent {
            agent,
            session_context: None,
            pending_head_canonical_boundary: None,
            acknowledged_head_canonical_boundary: None,
        })
    }

    #[cfg(feature = "openai-live")]
    async fn build_policy_probe_factory_agent(
        temp: &TempDir,
        client: Arc<MidRunCancellationClient>,
        dispatcher: Arc<PolicyProbeDispatcher>,
        store: Arc<CountingAgentSessionStore>,
        checkpointer: Arc<CountingSessionCheckpointer>,
        hook_engine: Option<Arc<dyn meerkat_core::HookEngine>>,
    ) -> Result<FactoryAgent, String> {
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let runtime = MeerkatMachine::ephemeral();
        let durable_session = Session::new();
        let bindings = runtime
            .prepare_bindings(durable_session.id().clone())
            .await
            .map_err(|error| error.to_string())?;
        let agent = factory
            .build_agent(
                AgentBuildConfig {
                    llm_client_override: Some(client),
                    tool_dispatcher_override: Some(dispatcher),
                    session_store_override: Some(store),
                    checkpointer: Some(checkpointer),
                    hook_engine_override: hook_engine,
                    resume_session: Some(durable_session),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &Config::default(),
            )
            .await
            .map_err(|error| error.to_string())?;
        Ok(FactoryAgent {
            agent,
            session_context: None,
            pending_head_canonical_boundary: None,
            acknowledged_head_canonical_boundary: None,
        })
    }

    #[cfg(feature = "openai-live")]
    async fn warm_policy_probe_member(agent: &mut FactoryAgent) -> Result<(), String> {
        let (event_tx, _event_rx) = mpsc::channel(8);
        SessionAgent::run_turn_with_events(
            agent,
            meerkat_session::ephemeral::SessionAgentTurnInput {
                work_authorization: None,
                prompt: "initialize policy probe tool visibility".to_string().into(),
                injected_context: Vec::new(),
                handling_mode: meerkat_core::HandlingMode::Queue,
                render_metadata: None,
                typed_turn_appends: Vec::new(),
                request_contexts: Vec::new(),
                transcript_identity: None,
                execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn),
            },
            event_tx,
        )
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    #[cfg(feature = "openai-live")]
    fn policy_probe_bridge_request(
        agent: &FactoryAgent,
        operation_id: &str,
    ) -> Result<meerkat_session::LiveBridgeSessionOperationRequest, String> {
        let snapshot = agent.session().clone();
        let revision = snapshot
            .canonical_context_revision()
            .map_err(|error| error.to_string())?;
        Ok(meerkat_session::LiveBridgeSessionOperationRequest {
            operation_id: Arc::from(operation_id),
            snapshot: snapshot.clone(),
            semantic_request: "policy probe live request".to_string().into(),
            dispatch_admission: meerkat_core::LiveBridgeToolDispatchAdmission::__test_new(
                operation_id,
                Arc::new(AllowLiveBridgeModelOnly),
            ),
            run_permit: meerkat_core::LiveBridgeNoncommittingRunPermit::__test_new(
                operation_id,
                snapshot.id().clone(),
                revision,
            ),
        })
    }

    #[cfg(feature = "openai-live")]
    async fn assert_live_bridge_policy_rejected_without_effects(
        agent: FactoryAgent,
        request: meerkat_session::LiveBridgeSessionOperationRequest,
        expected_reason: &str,
        client: &MidRunCancellationClient,
        dispatcher: &PolicyProbeDispatcher,
        store: &CountingAgentSessionStore,
        checkpointer: &CountingSessionCheckpointer,
        hook_engine: Option<&CountingHookEngine>,
    ) -> Result<(), String> {
        let canonical = serde_json::to_value(agent.session()).map_err(|error| error.to_string())?;
        let revision = agent
            .session()
            .canonical_context_revision()
            .map_err(|error| error.to_string())?;
        let client_calls = client.calls.load(Ordering::SeqCst);
        let dispatches = dispatcher.dispatches.load(Ordering::SeqCst);
        let saves = store.saves.load(Ordering::SeqCst);
        let checkpoints = checkpointer.checkpoints.load(Ordering::SeqCst);
        let hook_calls = hook_engine.map_or(0, |engine| engine.calls.load(Ordering::SeqCst));

        let eligibility = SessionAgent::validate_live_bridge_member_eligibility(&agent)
            .expect_err("unsupported member policy must fail bridge eligibility preflight");
        assert!(eligibility.to_string().contains(expected_reason));
        let validation = SessionAgent::validate_live_bridge_operation(&agent, &request)
            .expect_err("unsupported member policy must fail before actor acceptance");
        assert!(validation.to_string().contains(expected_reason));
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let execution =
            match SessionAgent::prepare_live_bridge_operation(&agent, request, cancel_rx) {
                Ok(_) => panic!("unsupported member policy must fail before provider execution"),
                Err(error) => error,
            };
        assert!(execution.to_string().contains(expected_reason));

        assert_eq!(client.calls.load(Ordering::SeqCst), client_calls);
        assert_eq!(dispatcher.dispatches.load(Ordering::SeqCst), dispatches);
        assert_eq!(store.saves.load(Ordering::SeqCst), saves);
        assert_eq!(checkpointer.checkpoints.load(Ordering::SeqCst), checkpoints);
        if let Some(engine) = hook_engine {
            assert_eq!(engine.calls.load(Ordering::SeqCst), hook_calls);
        }
        assert_eq!(
            serde_json::to_value(agent.session()).map_err(|error| error.to_string())?,
            canonical,
            "policy rejection must preserve the exact durable Session"
        );
        assert_eq!(
            agent
                .session()
                .canonical_context_revision()
                .map_err(|error| error.to_string())?,
            revision,
            "policy rejection must preserve the exact canonical revision"
        );
        Ok(())
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn factory_agent_live_bridge_restores_canonical_session_after_cancellation()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|error| format!("tempdir: {error}"))?;
        let started = Arc::new(tokio::sync::Notify::new());
        let client = Arc::new(MidRunCancellationClient {
            calls: AtomicUsize::new(0),
            saw_member_tool: AtomicBool::new(false),
            seen_tools: Mutex::new(Vec::new()),
        });
        let dispatcher = Arc::new(BlockingMemberToolDispatcher {
            started: Arc::clone(&started),
            dispatches: AtomicUsize::new(0),
            tools: Arc::from([Arc::new(ToolDef::new(
                "member_lookup",
                "member-local read-only tool",
                serde_json::json!({ "type": "object" }),
            ))]),
        });
        let store = Arc::new(CountingAgentSessionStore {
            saves: AtomicUsize::new(0),
        });
        let checkpointer = Arc::new(CountingSessionCheckpointer {
            checkpoints: AtomicUsize::new(0),
        });
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let runtime = MeerkatMachine::ephemeral();
        let durable_session = Session::new();
        let bindings = runtime
            .prepare_bindings(durable_session.id().clone())
            .await
            .map_err(|error| error.to_string())?;
        let agent = factory
            .build_agent(
                AgentBuildConfig {
                    llm_client_override: Some(client.clone()),
                    tool_dispatcher_override: Some(dispatcher.clone()),
                    session_store_override: Some(store.clone()),
                    checkpointer: Some(checkpointer.clone()),
                    resume_session: Some(durable_session),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    budget_limits: Some(
                        meerkat_core::BudgetLimits::unlimited()
                            .with_max_tokens(1_000)
                            .with_max_tool_calls(1_000),
                    ),
                    ..AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &Config::default(),
            )
            .await
            .map_err(|error| error.to_string())?;
        let mut agent = FactoryAgent {
            agent,
            session_context: None,
            pending_head_canonical_boundary: None,
            acknowledged_head_canonical_boundary: None,
        };
        let (warmup_tx, _warmup_rx) = mpsc::channel(8);
        SessionAgent::run_turn_with_events(
            &mut agent,
            meerkat_session::ephemeral::SessionAgentTurnInput {
                work_authorization: None,
                prompt: "initialize durable member tool visibility"
                    .to_string()
                    .into(),
                injected_context: Vec::new(),
                handling_mode: meerkat_core::HandlingMode::Queue,
                render_metadata: None,
                typed_turn_appends: Vec::new(),
                request_contexts: Vec::new(),
                transcript_identity: None,
                execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn),
            },
            warmup_tx,
        )
        .await
        .map_err(|error| format!("durable member warmup turn: {error}"))?;
        let (tap_tx, mut tap_rx) = mpsc::channel(32);
        *agent.agent().event_tap().lock() = Some(meerkat_core::EventTapState {
            tx: tap_tx,
            truncated: AtomicBool::new(false),
        });
        let tool_scope = SessionAgent::tool_scope_snapshot(&agent)
            .ok_or_else(|| "factory agent exposes no tool scope".to_string())?;
        assert!(
            tool_scope
                .visible_names
                .iter()
                .any(|name| name.as_str() == "member_lookup"),
            "member-local tool must be visible on the durable FactoryAgent"
        );
        let visible_defs = SessionAgent::visible_tool_defs(&agent);
        assert!(
            visible_defs.iter().any(|tool| tool.name == "member_lookup"),
            "member-local tool definition must be available before bridge execution: {:?}",
            visible_defs
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>()
        );
        let canonical = agent.session().clone();
        let ordinary_turn_state = agent
            .agent()
            .turn_state_handle()
            .ok_or_else(|| "SessionOwned agent has no ordinary turn-state authority".to_string())?;
        let ordinary_turn_state_before_bridge = ordinary_turn_state.snapshot();
        let ordinary_transient_context_before_bridge =
            format!("{:?}", agent.agent().transient_turn_context_state());
        let ordinary_boundary_cancel_before_bridge = agent.agent().cancel_after_boundary_handle();
        ordinary_boundary_cancel_before_bridge
            .send(meerkat_core::agent::CancelAfterBoundaryCommand::for_run(
                meerkat_core::RunId::new(),
            ))
            .map_err(|error| format!("queue ordinary boundary-cancel command: {error}"))?;
        assert_eq!(agent.agent().pending_cancel_after_boundary_commands(), 1);
        let budget_tokens_before_bridge = agent
            .agent()
            .budget()
            .token_usage()
            .ok_or_else(|| "test member has no token budget".to_string())?
            .0;
        let canonical_revision = canonical
            .canonical_context_revision()
            .map_err(|error| error.to_string())?;
        let request = meerkat_session::LiveBridgeSessionOperationRequest {
            operation_id: Arc::from("test-live-bridge-operation"),
            snapshot: canonical.clone(),
            semantic_request: "temporary live request".to_string().into(),
            dispatch_admission: meerkat_core::LiveBridgeToolDispatchAdmission::__test_new(
                "test-live-bridge-operation",
                Arc::new(AllowLiveBridgeModelOnly),
            ),
            run_permit: meerkat_core::LiveBridgeNoncommittingRunPermit::__test_new(
                "test-live-bridge-operation",
                canonical.id().clone(),
                canonical_revision.clone(),
            ),
        };
        SessionAgent::validate_live_bridge_operation(&agent, &request)
            .map_err(|error| error.to_string())?;
        let saves_before_bridge = store.saves.load(Ordering::SeqCst);
        let checkpoints_before_bridge = checkpointer.checkpoints.load(Ordering::SeqCst);
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let execution = SessionAgent::prepare_live_bridge_operation(&agent, request, cancel_rx)
            .map_err(|error| error.to_string())?;
        let operation = tokio::spawn(execution);
        if tokio::time::timeout(std::time::Duration::from_secs(3), started.notified())
            .await
            .is_err()
        {
            let terminal = if operation.is_finished() {
                let result = operation.await.map_err(|error| error.to_string())?;
                format!("{result:?}")
            } else {
                "still running".to_string()
            };
            return Err(format!(
                "member tool dispatch did not start: visible={}, dispatches={}, client_calls={}, request_tools={:?}, terminal={terminal}",
                client.saw_member_tool.load(Ordering::SeqCst),
                dispatcher.dispatches.load(Ordering::SeqCst),
                client.calls.load(Ordering::SeqCst),
                client.seen_tools.lock().expect("seen tools lock").clone(),
            ));
        }
        assert_eq!(
            agent.agent().pending_cancel_after_boundary_commands(),
            1,
            "in-flight bridge execution must not consume ordinary boundary commands"
        );
        assert_eq!(
            ordinary_turn_state.snapshot(),
            ordinary_turn_state_before_bridge,
            "in-flight bridge execution must not mutate the ordinary member machine"
        );
        assert_eq!(store.saves.load(Ordering::SeqCst), saves_before_bridge);
        assert_eq!(
            checkpointer.checkpoints.load(Ordering::SeqCst),
            checkpoints_before_bridge
        );

        let (overlap_event_tx, _overlap_event_rx) = mpsc::channel(8);
        let overlap_result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            SessionAgent::run_turn_with_events(
                &mut agent,
                meerkat_session::ephemeral::SessionAgentTurnInput {
                    work_authorization: None,
                    prompt: "ordinary turn overlapping live bridge".to_string().into(),
                    injected_context: Vec::new(),
                    handling_mode: meerkat_core::HandlingMode::Queue,
                    render_metadata: None,
                    typed_turn_appends: Vec::new(),
                    request_contexts: Vec::new(),
                    transcript_identity: None,
                    execution_kind: Some(
                        meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    ),
                },
                overlap_event_tx,
            ),
        )
        .await
        .map_err(|_| "ordinary member turn was serialized behind live bridge".to_string())?
        .map_err(|error| error.to_string())?;
        assert_eq!(overlap_result.text, "ok");
        assert_eq!(overlap_result.session_id, canonical.id().clone());
        assert_eq!(
            client.calls.load(Ordering::SeqCst),
            3,
            "warmup, bridge, and overlapping ordinary turn must use the same raw member client"
        );
        assert!(
            !operation.is_finished(),
            "bridge tool execution must remain in flight when ordinary turn completes"
        );
        assert_eq!(
            agent.agent().pending_cancel_after_boundary_commands(),
            0,
            "overlapping ordinary turn must drain its own queued boundary command"
        );
        let canonical_after_overlap = agent.session().clone();
        let canonical_revision_after_overlap = canonical_after_overlap
            .canonical_context_revision()
            .map_err(|error| error.to_string())?;
        let ordinary_turn_state_after_overlap = ordinary_turn_state.snapshot();
        let saves_after_overlap = store.saves.load(Ordering::SeqCst);
        let checkpoints_after_overlap = checkpointer.checkpoints.load(Ordering::SeqCst);
        while tap_rx.try_recv().is_ok() {}

        cancel_tx
            .send(true)
            .map_err(|error| format!("cancel signal: {error}"))?;
        let cancelled = operation.await.map_err(|error| error.to_string())?;
        let cancelled = cancelled.expect_err("in-flight bridge operation must cancel locally");
        assert!(matches!(cancelled, meerkat_core::AgentError::Cancelled));
        assert!(client.saw_member_tool.load(Ordering::SeqCst));
        assert_eq!(dispatcher.dispatches.load(Ordering::SeqCst), 1);
        assert_eq!(
            ordinary_turn_state.snapshot(),
            ordinary_turn_state_after_overlap,
            "bridge cancellation must not mutate the ordinary member machine after the overlapping turn"
        );
        assert_eq!(
            format!("{:?}", agent.agent().transient_turn_context_state()),
            ordinary_transient_context_before_bridge,
            "bridge cancellation must restore the exact ordinary transient-context coordinator"
        );
        assert!(
            ordinary_boundary_cancel_before_bridge
                .same_channel(&agent.agent().cancel_after_boundary_handle()),
            "bridge cancellation must restore the exact ordinary boundary-cancel channel"
        );
        assert_eq!(
            agent.agent().pending_cancel_after_boundary_commands(),
            0,
            "bridge cancellation must not recreate or consume ordinary boundary commands"
        );
        assert_eq!(
            agent
                .agent()
                .budget()
                .token_usage()
                .ok_or_else(|| "test member lost its token budget".to_string())?
                .0,
            budget_tokens_before_bridge + 7,
            "bridge provider usage must count against the durable member budget"
        );
        assert_eq!(
            store.saves.load(Ordering::SeqCst),
            saves_after_overlap,
            "noncommitting bridge execution must not write the member session store"
        );
        assert_eq!(
            checkpointer.checkpoints.load(Ordering::SeqCst),
            checkpoints_after_overlap,
            "noncommitting bridge execution must not checkpoint the member session"
        );
        assert!(
            matches!(
                tap_rx.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
            ),
            "bridge execution must not leak events to the ordinary member tap"
        );
        assert_eq!(
            serde_json::to_value(agent.session()).map_err(|error| error.to_string())?,
            serde_json::to_value(&canonical_after_overlap).map_err(|error| error.to_string())?,
            "bridge cancellation must preserve the overlapping ordinary turn's canonical document"
        );
        assert_eq!(
            agent
                .session()
                .canonical_context_revision()
                .map_err(|error| error.to_string())?,
            canonical_revision_after_overlap
        );

        let (event_tx, _event_rx) = mpsc::channel(8);
        let result = SessionAgent::run_turn_with_events(
            &mut agent,
            meerkat_session::ephemeral::SessionAgentTurnInput {
                work_authorization: None,
                prompt: "ordinary durable turn".to_string().into(),
                injected_context: Vec::new(),
                handling_mode: meerkat_core::HandlingMode::Queue,
                render_metadata: None,
                typed_turn_appends: Vec::new(),
                request_contexts: Vec::new(),
                transcript_identity: None,
                execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn),
            },
            event_tx,
        )
        .await
        .map_err(|error| error.to_string())?;
        assert_eq!(result.text, "ok");
        assert_eq!(
            agent.agent().pending_cancel_after_boundary_commands(),
            0,
            "the successor ordinary turn must drain the stale exact-run command without cancelling itself"
        );
        tokio::time::timeout(std::time::Duration::from_secs(1), tap_rx.recv())
            .await
            .map_err(|_| "ordinary member tap received no event after restoration".to_string())?
            .ok_or_else(|| "ordinary member tap closed after bridge restoration".to_string())?;
        assert_ne!(
            agent
                .session()
                .canonical_context_revision()
                .map_err(|error| error.to_string())?,
            canonical_revision,
            "ordinary member work continues from the restored canonical head"
        );
        assert!(
            checkpointer.checkpoints.load(Ordering::SeqCst) > checkpoints_before_bridge,
            "the ordinary durable turn still uses the restored checkpointer"
        );
        Ok(())
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn session_actor_runs_ordinary_turn_while_live_bridge_tool_is_in_flight()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let started = Arc::new(tokio::sync::Notify::new());
        let client = Arc::new(MidRunCancellationClient {
            calls: AtomicUsize::new(0),
            saw_member_tool: AtomicBool::new(false),
            seen_tools: Mutex::new(Vec::new()),
        });
        let dispatcher = Arc::new(BlockingMemberToolDispatcher {
            started: Arc::clone(&started),
            dispatches: AtomicUsize::new(0),
            tools: Arc::from([Arc::new(ToolDef::new(
                "member_lookup",
                "member-local read-only tool",
                serde_json::json!({ "type": "object" }),
            ))]),
        });
        let runtime = MeerkatMachine::ephemeral();
        let durable_session = Session::new();
        let session_id = durable_session.id().clone();
        let bindings = runtime
            .prepare_bindings(session_id.clone())
            .await
            .map_err(|error| error.to_string())?;

        let mut builder = FactoryAgentBuilder::new(
            AgentFactory::new(temp.path().join("sessions")),
            Config::default(),
        );
        builder.default_llm_client = Some(client.clone());
        builder.default_tool_dispatcher = Some(dispatcher.clone());
        let service = EphemeralSessionService::new(builder, 1);
        let created = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "claude-sonnet-4-5".to_string(),
                prompt: "initialize durable member".to_string().into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::RunImmediately,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    resume_session: Some(durable_session),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    initial_turn_metadata: Some(
                        meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                            execution_kind: Some(
                                meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                            ),
                            ..Default::default()
                        },
                    ),
                    ..SessionBuildOptions::default()
                }),
                labels: None,
            })
            .await
            .map_err(|error| error.to_string())?;
        assert_eq!(created.session_id, session_id);
        let actor_before = service
            .live_session_actor_witness(&session_id)
            .await
            .ok_or_else(|| "missing live actor witness".to_string())?;
        let snapshot = service
            .export_session(&session_id)
            .await
            .map_err(|error| error.to_string())?;
        let revision = snapshot
            .canonical_context_revision()
            .map_err(|error| error.to_string())?;
        let operation_id = "actor-overlap-live-bridge";
        let request = meerkat_session::LiveBridgeSessionOperationRequest {
            operation_id: Arc::from(operation_id),
            snapshot: snapshot.clone(),
            semantic_request: "temporary live request".to_string().into(),
            dispatch_admission: meerkat_core::LiveBridgeToolDispatchAdmission::__test_new(
                operation_id,
                Arc::new(AllowLiveBridgeModelOnly),
            ),
            run_permit: meerkat_core::LiveBridgeNoncommittingRunPermit::__test_new(
                operation_id,
                session_id.clone(),
                revision,
            ),
        };
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let terminal = service
            .start_live_bridge_operation(&session_id, request, cancel_rx)
            .await
            .map_err(|error| error.to_string())?;
        tokio::time::timeout(std::time::Duration::from_secs(3), started.notified())
            .await
            .map_err(|_| "bridge tool dispatch did not enter".to_string())?;

        let ordinary = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            service.start_turn(
                &session_id,
                meerkat_core::service::StartTurnRequest {
                    prompt: "ordinary actor turn during bridge".to_string().into(),
                    injected_context: Vec::new(),
                    system_prompt: None,
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics {
                        turn_metadata: Some(
                            meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                                execution_kind: Some(
                                    meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                                ),
                                ..Default::default()
                            },
                        ),
                        ..Default::default()
                    },
                },
            ),
        )
        .await
        .map_err(|_| "ordinary actor turn was serialized behind bridge execution".to_string())?
        .map_err(|error| error.to_string())?;
        assert_eq!(ordinary.text, "ok");
        assert_eq!(ordinary.session_id, session_id);
        assert_eq!(client.calls.load(Ordering::SeqCst), 3);
        assert_eq!(dispatcher.dispatches.load(Ordering::SeqCst), 1);
        assert_eq!(
            service
                .live_session_actor_witness(&session_id)
                .await
                .ok_or_else(|| "actor disappeared during overlap".to_string())?,
            actor_before,
            "ordinary and bridge execution must use one exact actor incarnation"
        );

        cancel_tx.send(true).map_err(|error| error.to_string())?;
        let terminal = terminal.await.map_err(|error| error.to_string())?;
        assert!(matches!(terminal, Err(meerkat_core::AgentError::Cancelled)));
        let after = service
            .export_session(&session_id)
            .await
            .map_err(|error| error.to_string())?;
        assert!(after.messages().iter().any(|message| matches!(
            message,
            Message::User(user)
                if user.text_content() == "ordinary actor turn during bridge"
        )));
        Ok(())
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn unsupported_llm_decorator_rejects_bridge_before_acceptance_without_effects()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let constructions = Arc::new(AtomicUsize::new(0));
        let stream_calls = Arc::new(AtomicUsize::new(0));
        let dispatcher = Arc::new(PolicyProbeDispatcher {
            tools: Arc::from([]),
            catalog: Arc::from([]),
            exact_catalog: true,
            dispatches: AtomicUsize::new(0),
        });
        let store = Arc::new(CountingAgentSessionStore {
            saves: AtomicUsize::new(0),
        });
        let runtime = MeerkatMachine::ephemeral();
        let durable_session = Session::new();
        let session_id = durable_session.id().clone();
        let bindings = runtime
            .prepare_bindings(session_id.clone())
            .await
            .map_err(|error| error.to_string())?;
        let mut builder = FactoryAgentBuilder::new(
            AgentFactory::new(temp.path().join("sessions")),
            Config::default(),
        );
        builder.default_llm_client = Some(Arc::new(MockLlmClient::default()));
        *builder
            .default_agent_llm_client_decorator
            .write()
            .map_err(|_| "decorator lock poisoned".to_string())? =
            Some(counting_agent_llm_client_decorator(
                Arc::clone(&constructions),
                Arc::clone(&stream_calls),
            ));
        builder.default_tool_dispatcher = Some(dispatcher.clone());
        builder.default_session_store = Some(store.clone());
        let service = EphemeralSessionService::new(builder, 1);
        service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "claude-sonnet-4-5".to_string(),
                prompt: "initialize decorated member".to_string().into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::RunImmediately,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    resume_session: Some(durable_session),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    initial_turn_metadata: Some(
                        meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                            execution_kind: Some(
                                meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                            ),
                            ..Default::default()
                        },
                    ),
                    ..SessionBuildOptions::default()
                }),
                labels: None,
            })
            .await
            .map_err(|error| error.to_string())?;
        assert!(constructions.load(Ordering::SeqCst) > 0);
        let snapshot = service
            .export_session(&session_id)
            .await
            .map_err(|error| error.to_string())?;
        let transcript_authority_before = service
            .observe_session_transcript_authority(&session_id)
            .await
            .map_err(|error| error.to_string())?;
        let mut canonical_before =
            serde_json::to_value(&snapshot).map_err(|error| error.to_string())?;
        canonical_before
            .as_object_mut()
            .expect("serialized Session must be an object")
            .remove("updated_at");
        let revision = snapshot
            .canonical_context_revision()
            .map_err(|error| error.to_string())?;
        let operation_id = "unsupported-decorator-live-bridge";
        let request = meerkat_session::LiveBridgeSessionOperationRequest {
            operation_id: Arc::from(operation_id),
            snapshot,
            semantic_request: "must not execute".to_string().into(),
            dispatch_admission: meerkat_core::LiveBridgeToolDispatchAdmission::__test_new(
                operation_id,
                Arc::new(AllowLiveBridgeModelOnly),
            ),
            run_permit: meerkat_core::LiveBridgeNoncommittingRunPermit::__test_new(
                operation_id,
                session_id.clone(),
                revision,
            ),
        };
        let stream_calls_before = stream_calls.load(Ordering::SeqCst);
        let dispatches_before = dispatcher.dispatches.load(Ordering::SeqCst);
        let saves_before = store.saves.load(Ordering::SeqCst);
        let preflight_error = service
            .validate_live_bridge_member_eligibility(&session_id)
            .await
            .expect_err("unsupported decorator must fail before live open");
        assert!(preflight_error.to_string().contains("event-isolated"));
        assert_eq!(stream_calls.load(Ordering::SeqCst), stream_calls_before);
        assert_eq!(
            dispatcher.dispatches.load(Ordering::SeqCst),
            dispatches_before
        );
        assert_eq!(store.saves.load(Ordering::SeqCst), saves_before);
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let error = match service
            .start_live_bridge_operation(&session_id, request, cancel_rx)
            .await
        {
            Ok(_) => return Err("unsupported decorator bridge was accepted".to_string()),
            Err(error) => error,
        };
        assert!(error.to_string().contains("event-isolated"));
        assert_eq!(stream_calls.load(Ordering::SeqCst), stream_calls_before);
        assert_eq!(
            dispatcher.dispatches.load(Ordering::SeqCst),
            dispatches_before
        );
        assert_eq!(store.saves.load(Ordering::SeqCst), saves_before);
        let transcript_authority_after = service
            .observe_session_transcript_authority(&session_id)
            .await
            .map_err(|error| error.to_string())?;
        assert!(
            transcript_authority_after == transcript_authority_before,
            "pre-acceptance rejection must preserve exact actor transcript authority"
        );
        let mut canonical_after = serde_json::to_value(
            service
                .export_session(&session_id)
                .await
                .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        canonical_after
            .as_object_mut()
            .expect("serialized Session must be an object")
            .remove("updated_at");
        assert_eq!(
            canonical_after, canonical_before,
            "pre-acceptance rejection must preserve the full Session document; updated_at is excluded because export_session stamps only its returned deferred-state projection clone"
        );
        Ok(())
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn hooked_session_owned_member_rejects_live_bridge_before_all_effects()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let client = Arc::new(MidRunCancellationClient {
            calls: AtomicUsize::new(0),
            saw_member_tool: AtomicBool::new(false),
            seen_tools: Mutex::new(Vec::new()),
        });
        let dispatcher = Arc::new(PolicyProbeDispatcher {
            tools: Arc::from(Vec::<Arc<ToolDef>>::new()),
            catalog: Arc::from(Vec::<meerkat_core::ToolCatalogEntry>::new()),
            exact_catalog: false,
            dispatches: AtomicUsize::new(0),
        });
        let store = Arc::new(CountingAgentSessionStore {
            saves: AtomicUsize::new(0),
        });
        let checkpointer = Arc::new(CountingSessionCheckpointer {
            checkpoints: AtomicUsize::new(0),
        });
        let hooks = Arc::new(CountingHookEngine {
            calls: AtomicUsize::new(0),
        });
        let agent = build_policy_probe_factory_agent(
            &temp,
            Arc::clone(&client),
            Arc::clone(&dispatcher),
            Arc::clone(&store),
            Arc::clone(&checkpointer),
            Some(Arc::clone(&hooks) as Arc<dyn meerkat_core::HookEngine>),
        )
        .await?;
        let request = policy_probe_bridge_request(&agent, "hooked-live-bridge")?;
        assert_live_bridge_policy_rejected_without_effects(
            agent,
            request,
            "ordinary-turn hooks",
            client.as_ref(),
            dispatcher.as_ref(),
            store.as_ref(),
            checkpointer.as_ref(),
            Some(hooks.as_ref()),
        )
        .await
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn callback_provenance_member_rejects_live_bridge_before_provider_or_dispatch()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let client = Arc::new(MidRunCancellationClient {
            calls: AtomicUsize::new(0),
            saw_member_tool: AtomicBool::new(false),
            seen_tools: Mutex::new(Vec::new()),
        });
        let tool = Arc::new(
            ToolDef::new(
                "callback_tool",
                "callback-only member tool",
                serde_json::json!({ "type": "object" }),
            )
            .with_provenance(meerkat_core::ToolProvenance {
                kind: meerkat_core::ToolSourceKind::Callback,
                source_id: "callback-owner".into(),
                artifact: None,
            }),
        );
        let dispatcher = Arc::new(PolicyProbeDispatcher {
            tools: Arc::from([Arc::clone(&tool)]),
            catalog: Arc::from([meerkat_core::ToolCatalogEntry::session_inline(tool, true)]),
            exact_catalog: false,
            dispatches: AtomicUsize::new(0),
        });
        let store = Arc::new(CountingAgentSessionStore {
            saves: AtomicUsize::new(0),
        });
        let checkpointer = Arc::new(CountingSessionCheckpointer {
            checkpoints: AtomicUsize::new(0),
        });
        let mut agent = build_policy_probe_factory_agent(
            &temp,
            Arc::clone(&client),
            Arc::clone(&dispatcher),
            Arc::clone(&store),
            Arc::clone(&checkpointer),
            None,
        )
        .await?;
        warm_policy_probe_member(&mut agent).await?;
        assert!(
            SessionAgent::visible_tool_defs(&agent)
                .iter()
                .any(|tool| tool.name == "callback_tool")
        );
        let request = policy_probe_bridge_request(&agent, "callback-live-bridge")?;
        assert_live_bridge_policy_rejected_without_effects(
            agent,
            request,
            "callback-provenance",
            client.as_ref(),
            dispatcher.as_ref(),
            store.as_ref(),
            checkpointer.as_ref(),
            None,
        )
        .await
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn exact_non_fast_catalog_member_rejects_live_bridge_before_provider_or_dispatch()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let client = Arc::new(MidRunCancellationClient {
            calls: AtomicUsize::new(0),
            saw_member_tool: AtomicBool::new(false),
            seen_tools: Mutex::new(Vec::new()),
        });
        let tool = Arc::new(ToolDef::new(
            "streaming_tool",
            "streaming-only member tool",
            serde_json::json!({ "type": "object" }),
        ));
        let streaming = meerkat_core::StreamingToolExecutionPolicy::new(
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(5),
        )
        .map_err(|error| error.to_string())?;
        let contract = meerkat_core::ToolExecutionContract::new(
            std::collections::BTreeSet::from([meerkat_core::ToolExecutionMode::Streaming]),
            meerkat_core::ToolExecutionMode::Streaming,
            Some(streaming),
            None,
        )
        .map_err(|error| error.to_string())?;
        let dispatcher = Arc::new(PolicyProbeDispatcher {
            tools: Arc::from([Arc::clone(&tool)]),
            catalog: Arc::from([meerkat_core::ToolCatalogEntry::session_inline(tool, true)
                .with_execution_contract(contract)]),
            exact_catalog: true,
            dispatches: AtomicUsize::new(0),
        });
        let store = Arc::new(CountingAgentSessionStore {
            saves: AtomicUsize::new(0),
        });
        let checkpointer = Arc::new(CountingSessionCheckpointer {
            checkpoints: AtomicUsize::new(0),
        });
        let mut agent = build_policy_probe_factory_agent(
            &temp,
            Arc::clone(&client),
            Arc::clone(&dispatcher),
            Arc::clone(&store),
            Arc::clone(&checkpointer),
            None,
        )
        .await?;
        warm_policy_probe_member(&mut agent).await?;
        assert!(
            SessionAgent::visible_tool_defs(&agent)
                .iter()
                .any(|tool| tool.name == "streaming_tool")
        );
        let request = policy_probe_bridge_request(&agent, "streaming-live-bridge")?;
        assert_live_bridge_policy_rejected_without_effects(
            agent,
            request,
            "Fast-only",
            client.as_ref(),
            dispatcher.as_ref(),
            store.as_ref(),
            checkpointer.as_ref(),
            None,
        )
        .await
    }

    fn session_with_raw_metadata(
        session: Session,
        key: &'static str,
        value: serde_json::Value,
    ) -> Session {
        let mut raw = serde_json::to_value(session).expect("session should serialize");
        raw.get_mut("metadata")
            .and_then(serde_json::Value::as_object_mut)
            .expect("session metadata should be an object")
            .insert(key.to_string(), value);
        serde_json::from_value(raw).expect("session should deserialize with raw metadata")
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn factory_agent_sync_rejects_malformed_deferred_turn_state() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let mut agent = build_factory_agent_with_mock(
            &temp,
            AgentBuildConfig {
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
        )
        .await?;
        let durable = session_with_raw_metadata(
            agent.session().clone(),
            meerkat_core::SESSION_DEFERRED_TURN_STATE_KEY,
            serde_json::json!("not-a-deferred-turn-state"),
        );

        let err = SessionAgent::sync_session_from_durable_snapshot(&mut agent, durable)
            .expect_err("malformed deferred-turn state must fail closed");

        assert!(
            err.to_string().contains("deferred-turn state"),
            "unexpected error: {err}"
        );
        assert!(
            agent.session().try_deferred_turn_state().unwrap().is_none(),
            "failed sync must not install raw deferred-turn metadata into the live session"
        );
        Ok(())
    }

    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn factory_head_canonical_prepare_is_exactly_retryable_after_dropped_reply()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let mut agent = build_factory_agent_with_mock(
            &temp,
            AgentBuildConfig {
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
        )
        .await?;
        let blob_store: Arc<dyn meerkat_core::BlobStore> = Arc::new(MemoryBlobStore::default());
        let request = || {
            HeadCanonicalRuntimeBoundaryPrepareRequest::try_new(
                HeadCanonicalRuntimeBoundaryAuthority::root(),
                None,
                meerkat_core::SessionDeferredTurnState::default(),
                meerkat_session::ephemeral::HeadCanonicalDeferredProjectionSource::LiveActorState,
                None,
                "factory-root-retry-test",
                Arc::clone(&blob_store),
            )
        };

        let first = SessionAgent::prepare_head_canonical_runtime_boundary(
            &mut agent,
            request().map_err(|error| error.to_string())?,
        )
        .await
        .map_err(|error| error.to_string())?;
        let expected_token = first.successor_head_token().to_string();
        // Simulate cancellation after the actor produced the reply: the
        // caller drops its carrier while the actor retains the prepared
        // mutation awaiting exact retry or durable acknowledgement.
        drop(first);

        let retried = SessionAgent::prepare_head_canonical_runtime_boundary(
            &mut agent,
            request().map_err(|error| error.to_string())?,
        )
        .await
        .map_err(|error| error.to_string())?;
        assert_eq!(retried.successor_head_token(), expected_token.as_str());

        let mismatched = HeadCanonicalRuntimeBoundaryPrepareRequest::try_new(
            HeadCanonicalRuntimeBoundaryAuthority::root(),
            None,
            meerkat_core::SessionDeferredTurnState::default(),
            meerkat_session::ephemeral::HeadCanonicalDeferredProjectionSource::LiveActorState,
            None,
            "factory-root-retry-test-changed-role",
            blob_store,
        )
        .map_err(|error| error.to_string())?;
        let error =
            match SessionAgent::prepare_head_canonical_runtime_boundary(&mut agent, mismatched)
                .await
            {
                Ok(_) => {
                    return Err(
                        "a changed request projection replaced the pending head-canonical boundary"
                            .to_string(),
                    );
                }
                Err(error) => error,
            };
        assert!(
            error.to_string().contains("does not match"),
            "unexpected mismatch error: {error}"
        );

        let applied =
            SessionAgent::acknowledge_head_canonical_runtime_boundary(&mut agent, &expected_token)
                .map_err(|error| error.to_string())?;
        assert_eq!(
            applied,
            HeadCanonicalRuntimeBoundaryAcknowledgeOutcome::Applied
        );
        let retried_ack =
            SessionAgent::acknowledge_head_canonical_runtime_boundary(&mut agent, &expected_token)
                .map_err(|error| error.to_string())?;
        assert_eq!(
            retried_ack,
            HeadCanonicalRuntimeBoundaryAcknowledgeOutcome::AlreadyAcknowledgedExact
        );
        Ok(())
    }

    #[tokio::test]
    async fn factory_builder_uses_runtime_session_registry_override() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(Arc::new(MockLlmClient { delta: "ok" }));

        let probe = Arc::new(RegistryBindingProbe::default());
        let probe_dispatcher: Arc<dyn meerkat_core::AgentToolDispatcher> = probe.clone();
        builder.default_tool_dispatcher = Some(probe_dispatcher);

        let runtime_adapter = MeerkatMachine::ephemeral();
        let session = Session::new();
        let session_id = session.id().clone();
        let bindings = runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .map_err(|err| format!("prepare bindings: {err}"))?;
        let expected_registry = Arc::clone(bindings.ops_lifecycle());

        let req = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "claude-sonnet-4-5".to_string(),
            prompt: "hello".to_string().into(),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,

            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                resume_session: Some(session),
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                ..SessionBuildOptions::default()
            }),
            labels: None,
        };

        let (event_tx, _event_rx) = mpsc::channel(8);
        let agent = builder
            .build_agent(&req, event_tx)
            .await
            .map_err(|err| err.to_string())?;
        drop(agent);

        assert!(
            probe.bound.load(Ordering::SeqCst),
            "dispatcher should receive ops lifecycle binding"
        );
        let seen_registry = probe
            .seen_registry
            .lock()
            .expect("probe lock")
            .clone()
            .ok_or_else(|| "dispatcher did not record registry".to_string())?;
        let seen_session_id = probe
            .seen_session_id
            .lock()
            .expect("probe lock")
            .clone()
            .ok_or_else(|| "dispatcher did not record session id".to_string())?;

        assert!(
            Arc::ptr_eq(&seen_registry, &expected_registry),
            "factory should use runtime adapter's canonical registry, not a fresh fallback"
        );
        assert_eq!(seen_session_id, session_id);

        Ok(())
    }

    /// Ops-capable external dispatcher whose observations live outside it, so
    /// the test holds no handle to the dispatcher itself.
    struct ObservedOpsProbe {
        seen: Arc<Mutex<Option<(Arc<dyn OpsLifecycleRegistry>, SessionId)>>>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl meerkat_core::AgentToolDispatcher for ObservedOpsProbe {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([])
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "noop".to_string(), false).into())
        }

        fn capabilities(&self) -> meerkat_core::agent::DispatcherCapabilities {
            meerkat_core::agent::DispatcherCapabilities {
                ops_lifecycle: true,
            }
        }

        fn bind_ops_lifecycle(
            self: Arc<Self>,
            registry: Arc<dyn OpsLifecycleRegistry>,
            owner_bridge_session_id: SessionId,
        ) -> Result<meerkat_core::agent::BindOutcome, meerkat_core::agent::OpsLifecycleBindError>
        {
            let this = Arc::try_unwrap(self)
                .map_err(|_| meerkat_core::agent::OpsLifecycleBindError::SharedOwnership)?;
            *this.seen.lock().expect("probe lock") = Some((registry, owner_bridge_session_id));
            Ok(meerkat_core::agent::BindOutcome::Bound(Arc::new(this)))
        }
    }

    struct OwnedRequestFixture {
        _temp: TempDir,
        builder: FactoryAgentBuilder,
        request: CreateSessionRequest,
        session_id: SessionId,
        registry: Arc<dyn OpsLifecycleRegistry>,
    }

    async fn owned_request_fixture(
        external: Arc<dyn meerkat_core::AgentToolDispatcher>,
    ) -> Result<OwnedRequestFixture, String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(Arc::new(MockLlmClient { delta: "ok" }));
        let runtime_adapter = MeerkatMachine::ephemeral();
        let session = Session::new();
        let session_id = session.id().clone();
        let bindings = runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .map_err(|err| format!("prepare bindings: {err}"))?;
        let registry = Arc::clone(bindings.ops_lifecycle());
        let request = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "claude-sonnet-4-5".to_string(),
            prompt: "hello".to_string().into(),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                resume_session: Some(session),
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                external_tools: Some(external),
                ..SessionBuildOptions::default()
            }),
            labels: None,
        };
        Ok(OwnedRequestFixture {
            _temp: temp,
            builder,
            request,
            session_id,
            registry,
        })
    }

    /// The owned-request build moves the request's external dispatcher into
    /// the agent, so an ops-capable one is genuinely bound: to the session's
    /// own registry and the session as owner. The request keeps every other
    /// field.
    #[tokio::test]
    async fn owned_request_binds_an_external_ops_dispatcher_to_owner_and_registry()
    -> Result<(), String> {
        let seen = Arc::new(Mutex::new(None));
        let external: Arc<dyn meerkat_core::AgentToolDispatcher> = Arc::new(ObservedOpsProbe {
            seen: Arc::clone(&seen),
        });
        let mut fixture = owned_request_fixture(external).await?;
        let (event_tx, _event_rx) = mpsc::channel(8);
        let agent = fixture
            .builder
            .build_agent_taking_tools(&mut fixture.request, event_tx)
            .await
            .map_err(|err| err.to_string())?;
        drop(agent);

        let build = fixture.request.build.as_ref().expect("build options stay");
        assert!(
            build.external_tools.is_none(),
            "the external dispatcher moved into the agent"
        );
        assert!(
            matches!(
                build.runtime_build_mode,
                meerkat_core::RuntimeBuildMode::SessionOwned(_)
            ),
            "the rest of the request stays readable"
        );
        let (registry, owner) = seen
            .lock()
            .expect("probe lock")
            .clone()
            .ok_or_else(|| "the external dispatcher was not bound".to_string())?;
        assert!(Arc::ptr_eq(&registry, &fixture.registry));
        assert_eq!(owner, fixture.session_id);
        Ok(())
    }

    /// A host that still holds a second handle to an ops-capable external
    /// dispatcher cannot have it rebound. The build fails with the typed
    /// shared-ownership refusal instead of running with it silently unbound.
    #[tokio::test]
    async fn retained_external_ops_dispatcher_fails_the_build_with_shared_ownership()
    -> Result<(), String> {
        let seen = Arc::new(Mutex::new(None));
        let external: Arc<dyn meerkat_core::AgentToolDispatcher> = Arc::new(ObservedOpsProbe {
            seen: Arc::clone(&seen),
        });
        let retained = Arc::clone(&external);
        let mut fixture = owned_request_fixture(external).await?;
        let (event_tx, _event_rx) = mpsc::channel(8);
        let error = match fixture
            .builder
            .build_agent_taking_tools(&mut fixture.request, event_tx)
            .await
        {
            Ok(_) => return Err("a shared ops-capable dispatcher must not build".to_string()),
            Err(error) => error.to_string(),
        };
        assert!(
            error.contains("shared ownership"),
            "the refusal names shared ownership: {error}"
        );
        assert!(seen.lock().expect("probe lock").is_none());
        drop(retained);
        Ok(())
    }

    /// The borrowed build leaves the request holding its handle, so the same
    /// dispatcher is refused there too rather than silently left unbound.
    #[tokio::test]
    async fn borrowed_request_build_refuses_an_ops_dispatcher_it_cannot_own() -> Result<(), String>
    {
        let seen = Arc::new(Mutex::new(None));
        let external: Arc<dyn meerkat_core::AgentToolDispatcher> = Arc::new(ObservedOpsProbe {
            seen: Arc::clone(&seen),
        });
        let fixture = owned_request_fixture(external).await?;
        let (event_tx, _event_rx) = mpsc::channel(8);
        let error = match fixture
            .builder
            .build_agent(&fixture.request, event_tx)
            .await
        {
            Ok(_) => return Err("a borrowed shared dispatcher must not build".to_string()),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("shared ownership"), "{error}");
        assert!(seen.lock().expect("probe lock").is_none());
        Ok(())
    }

    /// The ephemeral create path moves only the external dispatcher out of the
    /// request: the eager initial turn still applies the request's initial
    /// turn metadata after the owned build, and the moved ops-capable
    /// dispatcher is bound.
    #[tokio::test]
    async fn eager_initial_turn_metadata_survives_the_owned_request_build() -> Result<(), String> {
        const MARKER: &str = "EAGER-INITIAL-SYSTEM-MARKER";
        let seen = Arc::new(Mutex::new(None));
        let external: Arc<dyn meerkat_core::AgentToolDispatcher> = Arc::new(ObservedOpsProbe {
            seen: Arc::clone(&seen),
        });
        let fixture = owned_request_fixture(external).await?;
        let mut request = fixture.request;
        request.initial_turn = meerkat_core::service::InitialTurnPolicy::RunImmediately;
        if let Some(build) = request.build.as_mut() {
            build.initial_turn_metadata = Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    execution_kind: Some(
                        meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    ),
                    handling_mode: Some(meerkat_core::types::HandlingMode::Queue),
                    system_prompts: vec![MARKER.to_string()],
                    ..Default::default()
                },
            );
        }
        let service = EphemeralSessionService::new(fixture.builder, 1);
        let created = service
            .create_session(request)
            .await
            .map_err(|error| error.to_string())?;
        assert_eq!(created.session_id, fixture.session_id);
        let snapshot = service
            .export_session(&fixture.session_id)
            .await
            .map_err(|error| error.to_string())?;
        assert!(
            snapshot.messages().iter().any(|message| match message {
                meerkat_core::Message::System(system) => system.content.contains(MARKER),
                _ => false,
            }),
            "the eager turn applied the initial turn metadata's system prompt"
        );
        let (_, owner) = seen
            .lock()
            .expect("probe lock")
            .clone()
            .ok_or_else(|| "the moved external dispatcher was not bound".to_string())?;
        assert_eq!(owner, fixture.session_id);
        Ok(())
    }

    fn mock_input_cmd(session_id: &SessionId) -> CommsCommand {
        CommsCommand::Input {
            session_id: session_id.clone(),
            body: "hello".to_string(),
            blocks: None,
            source: InputSource::Rpc,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            stream: meerkat_core::comms::InputStreamMode::None,
            allow_self_session: true,
        }
    }

    #[tokio::test]
    async fn test_factory_agent_send_without_comms_runtime_is_unsupported() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let agent = build_factory_agent_with_mock(
            &temp,
            AgentBuildConfig {
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
        )
        .await?;
        let session_id = agent.session().id().clone();
        let result = agent.send(mock_input_cmd(&session_id)).await;
        assert!(matches!(result, Err(SendError::Unsupported(_))));

        Ok(())
    }

    #[tokio::test]
    async fn test_session_llm_override_is_applied_end_to_end() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(Arc::new(MockLlmClient { delta: "default" }));

        let build = SessionBuildOptions {
            llm_client_override: Some(crate::encode_llm_client_override_for_service(Arc::new(
                MockLlmClient { delta: "override" },
            ))),
            ..SessionBuildOptions::default()
        };
        let req = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "claude-sonnet-4-5".to_string(),
            prompt: "ignored".to_string().into(),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,

            initial_turn: meerkat_core::service::InitialTurnPolicy::RunImmediately,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(build),
            labels: None,
        };

        let (build_event_tx, _build_event_rx) = mpsc::channel(8);
        let mut agent = builder
            .build_agent(&req, build_event_tx)
            .await
            .map_err(|err| format!("{err}"))?;

        let (run_event_tx, _run_event_rx) = mpsc::channel(8);
        let result =
            SessionAgent::run_with_events(&mut agent, "hello".to_string().into(), run_event_tx)
                .await
                .map_err(|err| format!("{err}"))?;
        assert_eq!(result.text, "override");
        Ok(())
    }

    #[tokio::test]
    async fn test_default_llm_override_allows_unknown_model_names() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(Arc::new(MockLlmClient { delta: "override" }));

        let (event_tx, _event_rx) = mpsc::channel(8);
        let agent = builder
            .build_agent(&make_session_request("mock-model"), event_tx)
            .await
            .map_err(|err| format!("{err}"))?;

        let metadata = agent
            .session()
            .session_metadata()
            .ok_or_else(|| "missing session metadata".to_string())?;
        assert_eq!(metadata.provider, Provider::Other);
        Ok(())
    }

    #[tokio::test]
    async fn factory_builder_applies_persistence_realm_when_request_has_none() -> Result<(), String>
    {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(Arc::new(MockLlmClient { delta: "override" }));
        builder.default_realm_id =
            Some(meerkat_core::RealmId::parse("durable-shell-realm").map_err(|e| e.to_string())?);

        let (event_tx, _event_rx) = mpsc::channel(8);
        let agent = builder
            .build_agent(&make_session_request("mock-model"), event_tx)
            .await
            .map_err(|err| format!("{err}"))?;
        let metadata = agent
            .session()
            .session_metadata()
            .ok_or_else(|| "missing session metadata".to_string())?;

        assert_eq!(
            metadata
                .realm_id
                .as_ref()
                .map(meerkat_core::RealmId::as_str),
            Some("durable-shell-realm")
        );
        Ok(())
    }

    #[tokio::test]
    async fn factory_builder_default_agent_llm_client_decorator_wraps_default_llm_client()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(Arc::new(MockLlmClient { delta: "default" }));
        let constructions = Arc::new(AtomicUsize::new(0));
        let stream_calls = Arc::new(AtomicUsize::new(0));
        *builder
            .default_agent_llm_client_decorator
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(counting_agent_llm_client_decorator(
                Arc::clone(&constructions),
                Arc::clone(&stream_calls),
            ));

        let (event_tx, _event_rx) = mpsc::channel(8);
        let mut agent = builder
            .build_agent(&make_session_request("mock-model"), event_tx)
            .await
            .map_err(|err| format!("{err}"))?;
        let (run_tx, _run_rx) = mpsc::channel(8);
        let result = SessionAgent::run_with_events(&mut agent, "hello".to_string().into(), run_tx)
            .await
            .map_err(|err| format!("{err}"))?;

        assert_eq!(result.text, "default");
        assert_eq!(constructions.load(Ordering::SeqCst), 1);
        assert_eq!(stream_calls.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[tokio::test]
    async fn factory_builder_uses_default_schedule_tools_on_runtime_backed_resume()
    -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions")).schedule(true);
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        let capture: Arc<CaptureToolClient> = Arc::new(CaptureToolClient::default());
        builder.default_llm_client = Some(capture.clone());
        *builder
            .default_schedule_tools
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(Arc::new(ScheduleToolDispatcher::new(ScheduleService::new(
                Arc::new(MemoryScheduleStore::default()),
            ))));

        let runtime_adapter = MeerkatMachine::ephemeral();
        let session = Session::new();
        let session_id = session.id().clone();
        let bindings = runtime_adapter
            .prepare_bindings(session_id)
            .await
            .map_err(|err| format!("prepare bindings: {err}"))?;

        let req = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "claude-sonnet-4-5".to_string(),
            prompt: "hello".to_string().into(),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::RunImmediately,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                resume_session: Some(session),
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                ..SessionBuildOptions::default()
            }),
            labels: None,
        };

        let (event_tx, _event_rx) = mpsc::channel(8);
        let mut agent = builder
            .build_agent(&req, event_tx)
            .await
            .map_err(|err| format!("{err}"))?;
        let (run_tx, _run_rx) = mpsc::channel(8);
        SessionAgent::run_turn_with_events(
            &mut agent,
            SessionAgentTurnInput {
                work_authorization: None,
                prompt: "inspect".to_string().into(),
                injected_context: Vec::new(),
                handling_mode: HandlingMode::Queue,
                render_metadata: None,
                typed_turn_appends: Vec::new(),
                request_contexts: Vec::new(),
                transcript_identity: None,
                execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn),
            },
            run_tx,
        )
        .await
        .map_err(|err| format!("{err}"))?;

        let tool_names = capture.tool_names();
        assert!(
            tool_names
                .iter()
                .any(|name| name == "meerkat_schedule_create")
        );
        assert!(
            tool_names
                .iter()
                .any(|name| name == "meerkat_schedule_list")
        );
        Ok(())
    }

    #[tokio::test]
    async fn factory_builder_wires_generate_image_on_runtime_backed_path() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let runtime_adapter = Arc::new(MeerkatMachine::ephemeral());
        let factory = AgentFactory::new(temp.path().join("sessions"))
            .builtins(true)
            .with_image_generation_machine(runtime_adapter.clone());
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        let capture: Arc<CaptureToolClient> = Arc::new(CaptureToolClient::default());
        builder.default_llm_client = Some(capture.clone());
        builder.default_blob_store = Some(Arc::new(MemoryBlobStore::default()));
        builder.default_image_generation_executor = Some(Arc::new(FakeImageGenerationExecutor));

        let session = Session::new();
        let session_id = session.id().clone();
        let bindings = runtime_adapter
            .prepare_bindings(session_id)
            .await
            .map_err(|err| format!("prepare bindings: {err}"))?;
        let req = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "claude-sonnet-4-5".to_string(),
            prompt: "hello".to_string().into(),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::RunImmediately,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                resume_session: Some(session),
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                ..SessionBuildOptions::default()
            }),
            labels: None,
        };

        let (event_tx, _event_rx) = mpsc::channel(8);
        let mut agent = builder
            .build_agent(&req, event_tx)
            .await
            .map_err(|err| format!("{err}"))?;
        let (run_tx, _run_rx) = mpsc::channel(8);
        SessionAgent::run_turn_with_events(
            &mut agent,
            SessionAgentTurnInput {
                work_authorization: None,
                prompt: "inspect".to_string().into(),
                injected_context: Vec::new(),
                handling_mode: HandlingMode::Queue,
                render_metadata: None,
                typed_turn_appends: Vec::new(),
                request_contexts: Vec::new(),
                transcript_identity: None,
                execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn),
            },
            run_tx,
        )
        .await
        .map_err(|err| format!("{err}"))?;

        let tool_names = capture.tool_names();
        assert!(tool_names.iter().any(|name| name == "generate_image"));
        Ok(())
    }

    #[tokio::test]
    async fn factory_agent_execution_snapshot_forwards_core_state() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let agent = build_factory_agent_with_mock(
            &temp,
            AgentBuildConfig {
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
        )
        .await?;

        let snapshot = SessionAgent::execution_snapshot(&agent)
            .map_err(|err| format!("snapshot should project: {err}"))?
            .ok_or_else(|| "factory agent should expose execution snapshot".to_string())?;

        assert_eq!(
            snapshot.loop_state,
            meerkat_core::state::LoopState::CallingLlm
        );
        assert_eq!(
            snapshot.turn_phase,
            meerkat_core::turn_execution_authority::TurnPhase::Ready
        );
        assert_eq!(snapshot.active_run_id, None);
        assert_eq!(snapshot.applied_cursor, 0);

        Ok(())
    }

    #[tokio::test]
    async fn factory_agent_tool_scope_snapshot_forwards_core_state() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let agent = build_factory_agent_with_mock(
            &temp,
            AgentBuildConfig {
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
        )
        .await?;

        let snapshot = SessionAgent::tool_scope_snapshot(&agent)
            .ok_or_else(|| "factory agent should expose tool-scope snapshot".to_string())?;

        assert_eq!(snapshot.base_filter, meerkat_core::ToolFilter::All);
        assert_eq!(
            snapshot.active_external_filter,
            meerkat_core::ToolFilter::All
        );
        assert_eq!(
            snapshot.staged_external_filter,
            meerkat_core::ToolFilter::All
        );
        assert_eq!(snapshot.active_revision, meerkat_core::ToolScopeRevision(0));
        assert_eq!(snapshot.staged_revision, meerkat_core::ToolScopeRevision(0));
        assert_eq!(snapshot.known_base_names, snapshot.visible_names);

        Ok(())
    }

    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn factory_agent_external_tool_surface_snapshot_forwards_core_state() -> Result<(), String>
    {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let runtime_adapter = MeerkatMachine::ephemeral();
        let session = Session::new();
        let bindings = runtime_adapter
            .prepare_bindings(session.id().clone())
            .await
            .map_err(|err| format!("prepare bindings: {err}"))?;
        let mut router = meerkat_mcp::McpRouter::new_with_surface_handle_and_stdio_profile(
            Arc::clone(bindings.external_tool_surface()),
            meerkat_mcp::McpStdioLaunchProfile::trusted_host(),
        );
        router
            .stage_add(meerkat_core::McpServerConfig::stdio(
                "planner",
                "/bin/echo",
                Vec::<String>::new(),
                std::collections::HashMap::new(),
            ))
            .map_err(|error| error.to_string())?;
        let dispatcher = Arc::new(meerkat_mcp::McpRouterAdapter::new(router))
            as Arc<dyn meerkat_core::AgentToolDispatcher>;
        let agent = build_factory_agent_with_mock(
            &temp,
            AgentBuildConfig {
                tool_dispatcher_override: Some(dispatcher),
                resume_session: Some(session),
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
        )
        .await?;

        let snapshot = SessionAgent::external_tool_surface_snapshot(&agent).ok_or_else(|| {
            "factory agent should expose external-tool surface snapshot".to_string()
        })?;

        assert_eq!(
            snapshot.phase,
            meerkat_core::ExternalToolSurfaceGlobalPhase::Operating
        );
        assert_eq!(snapshot.snapshot_epoch, 0);
        assert_eq!(snapshot.snapshot_aligned_epoch, 0);
        assert_eq!(snapshot.entries.len(), 1);

        let entry = &snapshot.entries[0];
        assert_eq!(entry.surface_id, "planner");
        assert!(!entry.visible);
        assert_eq!(
            entry.base_state,
            meerkat_core::ExternalToolSurfaceBaseState::Absent
        );
        assert_eq!(
            entry.pending_op,
            meerkat_core::ExternalToolSurfacePendingOp::None
        );
        assert_eq!(
            entry.staged_op,
            meerkat_core::ExternalToolSurfaceStagedOp::Add
        );
        assert_eq!(entry.staged_intent_sequence, 1);
        assert_eq!(entry.pending_task_sequence, 0);
        assert_eq!(entry.pending_lineage_sequence, 0);
        assert_eq!(entry.inflight_call_count, 0);
        assert_eq!(
            entry.last_delta_operation,
            meerkat_core::ExternalToolSurfaceDeltaOperation::None
        );
        assert_eq!(
            entry.last_delta_phase,
            meerkat_core::ExternalToolSurfaceDeltaPhase::None
        );

        Ok(())
    }

    /// M2 acceptance: an embedder attaches an MCP stdio server to a
    /// factory-built agent DECLARATIVELY (`mcp_servers` build option) — no
    /// hand-wired router, no ephemeral-handle incantation — and the built
    /// agent exposes the MCP surface through the composed dispatcher chain.
    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn factory_builds_declarative_mcp_servers_into_the_dispatcher() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
        let agent = build_factory_agent_with_mock(
            &temp,
            AgentBuildConfig {
                mcp_servers: vec![meerkat_core::McpServerConfig::stdio(
                    "planner",
                    "/bin/echo",
                    Vec::<String>::new(),
                    std::collections::HashMap::new(),
                )],
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
        )
        .await?;

        let snapshot = SessionAgent::external_tool_surface_snapshot(&agent).ok_or_else(|| {
            "declarative mcp_servers must surface through the composed dispatcher".to_string()
        })?;
        assert!(
            snapshot
                .entries
                .iter()
                .any(|entry| entry.surface_id == "planner"),
            "the declared MCP server must be staged on the session surface: {snapshot:?}"
        );

        Ok(())
    }

    #[test]
    fn test_session_build_options_preserve_keep_alive_flag() {
        let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
        build.apply_session_build_options(&SessionBuildOptions {
            keep_alive: true,
            ..SessionBuildOptions::default()
        });
        assert!(build.keep_alive);
    }

    // ── Per-agent provider resolution via realm config ──
    //
    // These tests verify the architectural invariant that per-agent provider
    // agnosticity works via Config — the same code path used by WASM when
    // default_llm_client is NOT set.

    /// Helper: build a request with the given model (deferred — no initial turn).
    fn make_session_request(model: &str) -> CreateSessionRequest {
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: model.to_string(),
            prompt: "test".to_string().into(),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,

            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: None,
            labels: None,
        }
    }

    fn make_session_request_with_connection(model: &str, binding: &str) -> CreateSessionRequest {
        let mut req = make_session_request(model);
        let build = meerkat_core::service::SessionBuildOptions {
            auth_binding: Some(meerkat_core::AuthBindingRef {
                realm: meerkat_core::RealmId::parse("default").expect("valid test realm"),
                binding: meerkat_core::BindingId::parse(binding).expect("valid test binding"),
                profile: None,
                origin: meerkat_core::BindingOrigin::Configured,
            }),
            ..Default::default()
        };
        req.build = Some(build);
        req
    }

    #[tokio::test]
    async fn system_message_append_is_only_an_ordered_transcript_event() -> Result<(), String> {
        let mut builder = FactoryAgentBuilder::new(AgentFactory::minimal(), Config::default());
        builder.default_llm_client = Some(Arc::new(MockLlmClient::default()));
        let mut request = make_session_request("claude-sonnet-4-5");
        request.system_prompt =
            meerkat_core::SystemPromptOverride::Set("create-time prompt".to_string());
        let (event_tx, _event_rx) = mpsc::channel(8);
        let mut agent = builder
            .build_agent(&request, event_tx)
            .await
            .map_err(|error| format!("build failed: {error}"))?;

        SessionAgent::append_system_messages(&mut agent, vec!["turn instruction".to_string()])
            .map_err(|error| format!("System append failed: {error}"))?;

        let systems = agent
            .session()
            .messages()
            .iter()
            .filter_map(|message| match message {
                Message::System(system) => Some(system.content.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(systems, ["create-time prompt", "turn instruction"]);
        Ok(())
    }

    /// When realm config is populated and default_llm_client is None,
    /// build_agent() resolves the correct provider per-model from the Config map.
    /// This is the WASM code path after the default_llm_client fix.
    #[tokio::test]
    async fn test_config_api_keys_resolve_different_providers_per_model() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|e| format!("tempdir: {e}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut config = Config::default();
        let mut section = meerkat_core::RealmConfigSection::from_inline_api_keys(&[
            ("anthropic", "test-anthropic-key"),
            ("openai", "test-openai-key"),
            ("gemini", "test-gemini-key"),
        ]);
        // First-entry default_binding = anthropic by the helper's
        // sorted order. All three bindings are resolvable by provider.
        // The test asserts multi-provider dispatch, so we need a
        // binding per provider.
        let _ = &mut section;
        config.realm.insert("default".to_string(), section);
        let builder = FactoryAgentBuilder::new(factory, config);

        let (tx1, _rx1) = mpsc::channel(8);
        builder
            .build_agent(
                &make_session_request_with_connection("claude-sonnet-4-5", "default_anthropic"),
                tx1,
            )
            .await
            .map_err(|e| format!("anthropic model should build: {e}"))?;

        let (tx2, _rx2) = mpsc::channel(8);
        builder
            .build_agent(
                &make_session_request_with_connection("gpt-5.4", "default_openai"),
                tx2,
            )
            .await
            .map_err(|e| format!("openai model should build: {e}"))?;

        let (tx3, _rx3) = mpsc::channel(8);
        builder
            .build_agent(
                &make_session_request_with_connection("gemini-3.5-flash", "default_gemini"),
                tx3,
            )
            .await
            .map_err(|e| format!("gemini model should build: {e}"))?;

        Ok(())
    }

    #[tokio::test]
    async fn test_default_llm_client_takes_precedence_over_config_keys() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|e| format!("tempdir: {e}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let config = Config::default();
        let mut builder = FactoryAgentBuilder::new(factory, config);
        builder.default_llm_client = Some(Arc::new(MockLlmClient {
            delta: "from-default",
        }));

        let (tx, _rx) = mpsc::channel(8);
        let mut agent = builder
            .build_agent(&make_session_request("claude-sonnet-4-5"), tx)
            .await
            .map_err(|e| format!("build failed: {e}"))?;

        let (run_tx, _run_rx) = mpsc::channel(8);
        let result = SessionAgent::run_with_events(&mut agent, "hello".into(), run_tx)
            .await
            .map_err(|e| format!("run failed: {e}"))?;
        assert_eq!(result.text, "from-default");
        Ok(())
    }

    #[tokio::test]
    async fn test_unknown_model_prefix_fails_even_with_config_keys() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|e| format!("tempdir: {e}"))?;
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let mut config = Config::default();
        let section =
            meerkat_core::RealmConfigSection::from_inline_api_keys(&[("anthropic", "test-key")]);
        config.realm.insert("default".to_string(), section);
        let builder = FactoryAgentBuilder::new(factory, config);

        let (tx, _rx) = mpsc::channel(8);
        let result = builder
            .build_agent(&make_session_request("llama-3.1-70b"), tx)
            .await;
        assert!(result.is_err(), "unknown model prefix should fail");
        Ok(())
    }
}

#[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used)]
mod attention_continuation_tests;
#[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used)]
mod tool_application_tests;

#[cfg(all(
    test,
    feature = "session-store",
    feature = "comms",
    not(target_arch = "wasm32")
))]
#[allow(clippy::expect_used, clippy::panic)]
mod arrival_acknowledgement_tests;
#[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used)]
mod host_store_fence_tests;
#[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::panic)]
mod interrupt_tail_tests;
#[cfg(all(test, feature = "mcp", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used)]
mod mcp_auth_override_tests;
#[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::panic)]
mod run_tail_host_tests;
#[cfg(all(test, feature = "session-store", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used)]
mod staged_prompt_tests;
