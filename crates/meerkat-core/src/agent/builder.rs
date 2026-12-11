//! Agent builder.

use crate::budget::{Budget, BudgetLimits};
use crate::config::{AgentConfig, CallTimeoutOverride, HookRunOverrides, ToolsConfig};
use crate::hooks::HookEngine;
use crate::model_defaults::ModelOperationalDefaultsResolver;
use crate::ops::ConcurrencyLimits;
use crate::prompt::SystemPromptConfig;
use crate::retry::RetryPolicy;
#[cfg(test)]
use crate::session::AuthorizedSessionToolVisibilityState;
use crate::session::{
    InheritedToolVisibilityAuthority, SESSION_TOOL_VISIBILITY_STATE_KEY, Session,
    SessionToolVisibilityState,
};
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::tool_catalog::{ToolCatalogDeferredEligibility, ToolCatalogMode, ToolPlaneClass};
use crate::tool_scope::{
    EXTERNAL_TOOL_FILTER_METADATA_KEY, GeneratedToolVisibilityOwner,
    INHERITED_TOOL_FILTER_METADATA_KEY, ToolFilter, ToolScope, validate_inherited_filter_witnesses,
};
#[cfg(test)]
use crate::types::Message;
use crate::types::OutputSchema;
#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
use std::any::Any;
#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
use std::future::Future;
#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::mpsc;

use super::{
    Agent, AgentLlmClient, AgentSessionStore, AgentToolDispatcher, CommsRuntime,
    select_tool_catalog_mode,
};

/// Policy governing whether core construction composes the built-in default
/// system prompt for a new session that carries no explicit prompt.
///
/// Default-prompt composition is a facade/runtime-composition concern, not a
/// core-builder concern: the canonical composition seam owns prompt assembly
/// and always hands core either an explicit prompt (`system_prompt`) or none.
/// Standalone core construction therefore suppresses the default unless a
/// caller explicitly opts in, so core never silently owns prompt policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DefaultSystemPromptPolicy {
    /// Leave a new session without an explicit prompt unprompted. The caller
    /// (composition seam) owns supplying any default it wants.
    #[default]
    Suppress,
    /// Compose the built-in default prompt for a new session that has no
    /// explicit prompt. Reserved for callers that have no upstream composition
    /// seam (standalone tooling, examples).
    ComposeDefault,
}

/// Builder for creating an Agent
#[derive(Default)]
pub struct AgentBuilder {
    pub(super) config: AgentConfig,
    pub(super) system_prompt: Option<String>,
    pub(super) default_system_prompt_policy: DefaultSystemPromptPolicy,
    pub(super) budget_limits: Option<BudgetLimits>,
    pub(super) retry_policy: RetryPolicy,
    pub(super) session: Option<Session>,
    pub(super) concurrency_limits: ConcurrencyLimits,
    pub(super) depth: u32,
    pub(super) comms_runtime: Option<Arc<dyn CommsRuntime>>,
    pub(super) hook_engine: Option<Arc<dyn HookEngine>>,
    pub(super) hook_run_overrides: HookRunOverrides,
    pub(super) post_commit_hooks: Option<Arc<crate::hooks::PostCommitHookDispatcher>>,
    pub(super) compactor: Option<Arc<dyn crate::compact::Compactor>>,
    /// The host's stated choice of whether the model is told that a
    /// compaction is near. `None` states nothing, and the model is told.
    pub(super) compaction_near_notice: Option<bool>,
    pub(super) compaction_curator: Option<Arc<dyn crate::compact::CompactionCurator>>,
    pub(super) memory_store: Option<Arc<dyn crate::memory::MemoryStore>>,
    pub(super) compaction_commit_coordinator:
        Option<Arc<dyn crate::memory::CompactionCommitCoordinator>>,
    pub(super) skill_engine: Option<Arc<crate::skills::SkillRuntime>>,
    pub(super) product_guidance: Vec<crate::ProductGuidance>,
    pub(super) product_guidance_road: crate::GuidanceBuildRoad,
    pub(super) checkpointer: Option<Arc<dyn crate::SessionCheckpointer>>,
    pub(super) model_routing_handoff_staging:
        Option<Arc<crate::session::model_routing_handoff_staging::ModelRoutingHandoffStagingSlot>>,
    pub(super) blob_store: Option<Arc<dyn crate::BlobStore>>,
    pub(super) silent_comms_intents: Vec<String>,
    pub(super) ops_lifecycle: Option<Arc<dyn crate::ops_lifecycle::OpsLifecycleRegistry>>,
    pub(super) completion_feed: Option<Arc<dyn crate::completion_feed::CompletionFeed>>,
    pub(super) completion_enrichment:
        Option<Arc<dyn crate::completion_feed::CompletionEnrichmentProvider>>,
    pub(super) max_inline_peer_notifications: Option<i32>,
    pub(super) event_tap: Option<crate::event_tap::EventTap>,
    pub(super) default_event_tx: Option<mpsc::Sender<crate::event::AgentEvent>>,
    pub(super) model_defaults_resolver: Option<Arc<dyn ModelOperationalDefaultsResolver>>,
    pub(super) call_timeout_override: CallTimeoutOverride,
    pub(super) stream_inactivity_timeout_override: CallTimeoutOverride,
    pub(super) operation_review: Option<Arc<crate::approval::review::BoundOperationReview>>,
    pub(super) refusal_observer: Option<Arc<dyn crate::authorization::OperationRefusalObserver>>,
    pub(super) tools_config: ToolsConfig,
    pub(super) epoch_cursor_state: Option<Arc<crate::runtime_epoch::EpochCursorState>>,
    pub(super) tool_visibility_owner: Option<GeneratedToolVisibilityOwner>,
    pub(super) capability_base_filter_override: Option<ToolFilter>,
    pub(super) policy_base_filter: ToolFilter,
    pub(super) tool_grant_gate: Option<crate::tool_grant::ToolGrantGate>,
    pub(super) initial_visibility_authority: Option<InheritedToolVisibilityAuthority>,
    pub(super) turn_state_handle: Option<Arc<dyn crate::TurnStateHandle>>,
    pub(super) model_routing_handle: Option<Arc<dyn crate::handles::ModelRoutingHandle>>,
    pub(super) sticky_model_fallback_commit_coordinator:
        Option<Arc<dyn crate::handles::StickyModelFallbackCommitCoordinator>>,
    pub(super) effective_model_registry: Option<Arc<crate::ModelRegistry>>,
    pub(super) runtime_execution_kind_required: bool,
    #[allow(dead_code)]
    pub(super) runtime_execution_kind: Option<crate::lifecycle::RuntimeExecutionKind>,
    pub(super) external_tool_surface_handle: Option<Arc<dyn crate::ExternalToolSurfaceHandle>>,
    pub(super) auth_lease_handle: Option<crate::handles::GeneratedAuthLeaseHandle>,
    pub(super) auth_credential_identity: Option<crate::AuthCredentialIdentity>,
    pub(super) mcp_server_lifecycle_handle:
        Option<Arc<dyn crate::handles::McpServerLifecycleHandle>>,
    pub(super) tool_call_outer_bound: Option<Arc<crate::ToolCallOuterBoundSlot>>,
    pub(super) operator_instruction_lowering: Option<crate::InstructionLowering>,
}

/// Error returned when the canonical factory has not composed the policy state
/// required before crossing into core agent construction.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentBuildPolicyError {
    #[error("factory policy build requires an explicit session")]
    MissingSession,
    #[error("failed to install hook configuration: {message}")]
    HookConfiguration { message: String },
    #[error("factory policy build requires session metadata")]
    MissingSessionMetadata,
    #[error("factory policy build requires session build state metadata")]
    MissingSessionBuildState,
    #[error("factory policy build requires a runtime turn-state handle")]
    MissingTurnStateHandle,
    #[error("runtime-backed agent build requires the canonical model-routing handle")]
    MissingModelRoutingHandle,
    #[error("factory policy build requires the captured effective model registry")]
    MissingEffectiveModelRegistry,
    #[error("runtime-backed agent build requires a canonical tool visibility owner")]
    MissingToolVisibilityOwner,
    #[error("runtime-backed agent build received legacy inherited tool visibility metadata")]
    LegacyInheritedToolFilterMetadata,
    #[error("runtime-backed agent build received inherited tool visibility without witnesses")]
    MissingInheritedToolVisibilityWitnesses,
    #[error("factory policy build requires the canonical factory bridge token")]
    InvalidFactoryBridgeToken,
    #[error("failed to restore canonical tool visibility state: {message}")]
    ToolVisibilityRestore { message: String },
    #[error("failed to install tool visibility authority catalog: {message}")]
    ToolVisibilityCatalog { message: String },
    #[error("failed to persist canonical tool visibility state during restore: {message}")]
    ToolVisibilityPersist { message: String },
    #[error("failed to seed agent completion cursor from generated ops authority: {message}")]
    OpsCursorSeed { message: String },
    #[error("failed to establish session compaction cadence: {message}")]
    CompactionCadence { message: String },
    #[error("failed to reconcile durable compaction-memory stages: {message}")]
    CompactionMemoryReconcile { message: String },
    #[error("durable compaction-memory stages require a resultful runtime commit coordinator")]
    MissingCompactionCommitCoordinator,
    /// The agent carries a scoped tool grant gate, but its dispatcher does
    /// not adjudicate tool grants, so a closed gated call would reach its tool.
    #[error(
        "an agent with a scoped tool grant gate requires a dispatcher that adjudicates tool grants"
    )]
    ToolGrantGateWithoutAdjudication,
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
type AgentFactoryBuildFuture = Pin<
    Box<
        dyn Future<
                Output = Result<
                    Agent<dyn AgentLlmClient, dyn AgentToolDispatcher, dyn AgentSessionStore>,
                    AgentBuildPolicyError,
                >,
            > + Send,
    >,
>;

#[cfg(target_arch = "wasm32")]
#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
type AgentFactoryBuildFuture = Pin<
    Box<
        dyn Future<
            Output = Result<
                Agent<dyn AgentLlmClient, dyn AgentToolDispatcher, dyn AgentSessionStore>,
                AgentBuildPolicyError,
            >,
        >,
    >,
>;

#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
#[allow(improper_ctypes, unsafe_code)]
unsafe extern "Rust" {
    #[link_name = concat!(
        "__meerkat_agent_factory_policy_bridge_token_is_valid_v1_",
        env!("MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn facade_agent_factory_policy_bridge_token_is_valid(
        factory_bridge_token: &(dyn Any + Send + Sync),
    ) -> bool;
}

#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
#[allow(improper_ctypes_definitions, unsafe_code)]
#[unsafe(export_name = concat!(
    "__meerkat_agent_factory_policy_build_v3_",
    env!("MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX")
))]
pub(crate) unsafe extern "Rust" fn exported_agent_factory_policy_build(
    factory_bridge_token: &'static (dyn Any + Send + Sync),
    builder: AgentBuilder,
    client: Arc<dyn AgentLlmClient>,
    tools: Arc<dyn AgentToolDispatcher>,
    store: Arc<dyn AgentSessionStore>,
) -> AgentFactoryBuildFuture {
    Box::pin(async move {
        validate_factory_bridge_token(factory_bridge_token)?;
        builder.validate_factory_policy()?;
        builder.build_inner(client, tools, store).await
    })
}

#[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
fn validate_factory_bridge_token(
    token: &(dyn Any + Send + Sync),
) -> Result<(), AgentBuildPolicyError> {
    // The only authority core accepts is a positive check from the linked
    // facade crate. Public inventory/source metadata is intentionally not part
    // of this proof because downstream crates can spoof package names, source
    // paths, and fingerprints.
    #[allow(unsafe_code)]
    let is_valid = unsafe { facade_agent_factory_policy_bridge_token_is_valid(token) };
    if is_valid {
        Ok(())
    } else {
        Err(AgentBuildPolicyError::InvalidFactoryBridgeToken)
    }
}

impl AgentBuilder {
    /// Create a new agent builder with default config
    pub fn new() -> Self {
        Self {
            config: AgentConfig::default(),
            system_prompt: None,
            default_system_prompt_policy: DefaultSystemPromptPolicy::default(),
            budget_limits: None,
            retry_policy: RetryPolicy::default(),
            session: None,
            concurrency_limits: ConcurrencyLimits::default(),
            depth: 0,
            comms_runtime: None,
            hook_engine: None,
            hook_run_overrides: HookRunOverrides::default(),
            post_commit_hooks: None,
            compactor: None,
            compaction_near_notice: None,
            compaction_curator: None,
            memory_store: None,
            compaction_commit_coordinator: None,
            skill_engine: None,
            product_guidance: Vec::new(),
            // No guidance, so no road is asked; the closed one is the
            // fail-closed value.
            product_guidance_road: crate::GuidanceBuildRoad::SkillsUnavailable,
            checkpointer: None,
            model_routing_handoff_staging: None,
            blob_store: None,
            silent_comms_intents: Vec::new(),
            ops_lifecycle: None,
            completion_feed: None,
            completion_enrichment: None,
            max_inline_peer_notifications: None,
            event_tap: None,
            default_event_tx: None,
            model_defaults_resolver: None,
            call_timeout_override: CallTimeoutOverride::default(),
            stream_inactivity_timeout_override: CallTimeoutOverride::default(),
            operation_review: None,
            refusal_observer: None,
            tools_config: ToolsConfig::default(),
            epoch_cursor_state: None,
            tool_visibility_owner: None,
            capability_base_filter_override: None,
            policy_base_filter: ToolFilter::All,
            tool_grant_gate: None,
            initial_visibility_authority: None,
            turn_state_handle: None,
            model_routing_handle: None,
            sticky_model_fallback_commit_coordinator: None,
            effective_model_registry: None,
            runtime_execution_kind_required: false,
            runtime_execution_kind: None,
            external_tool_surface_handle: None,
            auth_lease_handle: None,
            auth_credential_identity: None,
            mcp_server_lifecycle_handle: None,
            tool_call_outer_bound: None,
            operator_instruction_lowering: None,
        }
    }

    /// Set concurrency limits for delegated branches
    pub fn concurrency_limits(mut self, limits: ConcurrencyLimits) -> Self {
        self.concurrency_limits = limits;
        self
    }

    /// Set the nesting depth for delegated branches
    pub fn depth(mut self, depth: u32) -> Self {
        self.depth = depth;
        self
    }

    /// Set the model to use
    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.config.model = model.into();
        self
    }

    /// Append an ordinary ordered System event while building the agent.
    ///
    /// On a resumed transcript this is a new instruction boundary, not a
    /// replacement for any earlier System event. Provider projection cannot
    /// suppress or reposition the authored row. A resume whose prompt is
    /// exactly the newest System row the model reads as a prompt (no append
    /// identity, instruction activation or operator-instruction entry, and
    /// not a superseded prompt version) appends nothing.
    pub fn system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Set the default-system-prompt policy for new sessions that carry no
    /// explicit prompt. Defaults to [`DefaultSystemPromptPolicy::Suppress`], so
    /// callers without an upstream composition seam must opt in explicitly.
    pub fn default_system_prompt_policy(mut self, policy: DefaultSystemPromptPolicy) -> Self {
        self.default_system_prompt_policy = policy;
        self
    }

    /// Set max tokens per turn
    pub fn max_tokens_per_turn(mut self, tokens: u32) -> Self {
        self.config.max_tokens_per_turn = Some(tokens);
        self
    }

    /// Set the maximum number of agent-loop turns in each run.
    pub fn max_turns(mut self, turns: u32) -> Self {
        self.config.max_turns = Some(turns);
        self
    }

    /// Set temperature
    pub fn temperature(mut self, temp: f32) -> Self {
        self.config.temperature = Some(temp);
        self
    }

    /// Set budget limits
    pub fn budget(mut self, limits: BudgetLimits) -> Self {
        self.budget_limits = Some(limits);
        self
    }

    /// Set typed provider-specific parameter overrides.
    pub fn provider_params(
        mut self,
        params: crate::lifecycle::run_primitive::ProviderParamsOverride,
    ) -> Self {
        self.config.provider_params.params = params;
        self
    }

    /// Set typed provider-native request defaults (resolved at build time, not persisted).
    pub fn provider_tool_defaults(
        mut self,
        defaults: crate::lifecycle::run_primitive::ProviderTag,
    ) -> Self {
        self.config.provider_params.tool_defaults = Some(defaults);
        self
    }

    pub fn provider_native_tool_policy(mut self, policy: crate::ProviderNativeToolPolicy) -> Self {
        self.config.provider_native_tools = policy;
        self
    }

    /// Set retry policy for LLM calls
    pub fn retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = policy;
        self
    }

    /// Set output schema for structured output extraction
    pub fn output_schema(mut self, schema: OutputSchema) -> Self {
        self.config.output_schema = Some(schema);
        self
    }

    /// Set the prompt of the structured-output extraction turn, replacing the
    /// built-in one.
    pub fn extraction_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.config.extraction_prompt = Some(prompt.into());
        self
    }

    /// Set the fraction of each budget limit at which the agent emits one
    /// early `BudgetWarning` before the limit is reached. A value outside
    /// `(0, 1)` keeps only the warning at the limit itself.
    pub fn budget_warning_threshold(mut self, threshold: f32) -> Self {
        self.config.budget_warning_threshold = threshold;
        self
    }

    /// Set the memory store for indexing compaction discards.
    pub fn memory_store(mut self, store: Arc<dyn crate::memory::MemoryStore>) -> Self {
        self.memory_store = Some(store);
        self
    }

    /// Bind the runtime-owned resultful commit handoff for durable compaction
    /// transcript+memory pairs.
    #[doc(hidden)]
    pub fn with_compaction_commit_coordinator(
        mut self,
        coordinator: Arc<dyn crate::memory::CompactionCommitCoordinator>,
    ) -> Self {
        self.compaction_commit_coordinator = Some(coordinator);
        self
    }

    /// Set maximum retries for structured output validation
    pub fn structured_output_retries(mut self, retries: u32) -> Self {
        self.config.structured_output_retries = retries;
        self
    }

    /// Resume from an existing session
    pub fn resume_session(mut self, session: Session) -> Self {
        self.session = Some(session);
        self
    }

    /// Set the comms runtime.
    pub fn with_comms_runtime(mut self, runtime: Arc<dyn CommsRuntime>) -> Self {
        self.comms_runtime = Some(runtime);
        self
    }

    /// Set the hook engine.
    pub fn with_hook_engine(mut self, hook_engine: Arc<dyn HookEngine>) -> Self {
        self.hook_engine = Some(hook_engine);
        self
    }

    /// Set run-scoped hook overrides.
    pub fn with_hook_run_overrides(mut self, overrides: HookRunOverrides) -> Self {
        self.hook_run_overrides = overrides;
        self
    }

    /// Use the runtime-owned dispatcher for observe-only committed facts.
    pub fn with_post_commit_hooks(
        mut self,
        dispatcher: Arc<crate::hooks::PostCommitHookDispatcher>,
    ) -> Self {
        self.post_commit_hooks = Some(dispatcher);
        self
    }

    /// Set the context compactor.
    pub fn compactor(mut self, compactor: Arc<dyn crate::compact::Compactor>) -> Self {
        self.compactor = Some(compactor);
        self
    }

    /// State whether the model is told that a compaction is near (a host's
    /// `[compaction] near_notice`). A builder that is told nothing here
    /// tells the model, as an agent with a compactor always has.
    ///
    /// `false` withholds the built-in notice and nothing else: the
    /// handover tool stays in the session's surface, what the model
    /// records with it is carried through the next compaction, and the
    /// compactor's own trigger is not touched.
    pub fn compaction_near_notice(mut self, tell: bool) -> Self {
        self.compaction_near_notice = Some(tell);
        self
    }

    /// Set the host-supplied compaction summary curator.
    pub fn compaction_curator(
        mut self,
        curator: Arc<dyn crate::compact::CompactionCurator>,
    ) -> Self {
        self.compaction_curator = Some(curator);
        self
    }

    /// Build a standalone low-level agent without facade/factory policy.
    ///
    /// This is an explicit escape hatch for core tests that own every loop
    /// primitive themselves. Production-facing Meerkat surfaces route through
    /// `AgentFactory::build_agent`.
    #[cfg(test)]
    #[allow(clippy::panic)]
    pub async fn build_standalone<C, T, S>(
        self,
        client: Arc<C>,
        tools: Arc<T>,
        store: Arc<S>,
    ) -> Agent<C, T, S>
    where
        C: AgentLlmClient + ?Sized,
        T: AgentToolDispatcher + ?Sized,
        S: AgentSessionStore + ?Sized,
    {
        match self.try_build_standalone(client, tools, store).await {
            Ok(agent) => agent,
            Err(err) => panic!("standalone agent build failed: {err}"),
        }
    }

    /// Build a standalone low-level agent and surface core build failures.
    #[cfg(test)]
    pub async fn try_build_standalone<C, T, S>(
        self,
        client: Arc<C>,
        tools: Arc<T>,
        store: Arc<S>,
    ) -> Result<Agent<C, T, S>, AgentBuildPolicyError>
    where
        C: AgentLlmClient + ?Sized,
        T: AgentToolDispatcher + ?Sized,
        S: AgentSessionStore + ?Sized,
    {
        self.build_inner(client, tools, store).await
    }

    #[cfg(all(meerkat_internal_agent_factory_build, not(test)))]
    fn validate_factory_policy(&self) -> Result<(), AgentBuildPolicyError> {
        let session = self
            .session
            .as_ref()
            .ok_or(AgentBuildPolicyError::MissingSession)?;
        if session.session_metadata().is_none() {
            return Err(AgentBuildPolicyError::MissingSessionMetadata);
        }
        if session.build_state().is_none() {
            return Err(AgentBuildPolicyError::MissingSessionBuildState);
        }
        if self.turn_state_handle.is_none() {
            return Err(AgentBuildPolicyError::MissingTurnStateHandle);
        }
        if self.effective_model_registry.is_none() {
            return Err(AgentBuildPolicyError::MissingEffectiveModelRegistry);
        }
        if self.requires_explicit_runtime_tool_visibility_owner()
            && self.model_routing_handle.is_none()
        {
            return Err(AgentBuildPolicyError::MissingModelRoutingHandle);
        }
        if self.requires_explicit_runtime_tool_visibility_owner()
            && self.tool_visibility_owner.is_none()
        {
            return Err(AgentBuildPolicyError::MissingToolVisibilityOwner);
        }
        Ok(())
    }

    fn requires_explicit_runtime_tool_visibility_owner(&self) -> bool {
        // Session-owned runtime builds always carry one of these markers. The
        // standalone test seam may still use local visibility, but a
        // runtime-backed build must pass its machine-owned visibility owner
        // explicitly instead of receiving a hidden local fallback.
        self.runtime_execution_kind_required || self.epoch_cursor_state.is_some()
    }

    #[allow(dead_code)]
    async fn build_inner<C, T, S>(
        self,
        client: Arc<C>,
        tools: Arc<T>,
        store: Arc<S>,
    ) -> Result<Agent<C, T, S>, AgentBuildPolicyError>
    where
        C: AgentLlmClient + ?Sized,
        T: AgentToolDispatcher + ?Sized,
        S: AgentSessionStore + ?Sized,
    {
        let runtime_tool_visibility_owner_required =
            self.requires_explicit_runtime_tool_visibility_owner();
        let capability_base_filter_override = self.capability_base_filter_override.clone();
        let policy_base_filter = self.policy_base_filter.clone();
        let tool_grant_gate = self.tool_grant_gate.clone();
        // A grant gate's closed names pass the agent's visibility precheck to
        // the dispatcher, which must refuse them: only a dispatcher that
        // adjudicates tool grants may carry one.
        if tool_grant_gate.is_some() && !tools.adjudicates_tool_grants() {
            return Err(AgentBuildPolicyError::ToolGrantGateWithoutAdjudication);
        }
        let tool_grant_install = tool_grant_gate
            .as_ref()
            .map(|gate| gate.install().clone())
            .unwrap_or_default();
        let initial_visibility_authority = self.initial_visibility_authority.clone();
        let tool_visibility_owner = self.tool_visibility_owner.clone();
        if runtime_tool_visibility_owner_required && tool_visibility_owner.is_none() {
            return Err(AgentBuildPolicyError::MissingToolVisibilityOwner);
        }
        if runtime_tool_visibility_owner_required && self.model_routing_handle.is_none() {
            return Err(AgentBuildPolicyError::MissingModelRoutingHandle);
        }
        let mut session = self.session.unwrap_or_default();
        let transient_turn_context_state = crate::session::TransientTurnContextStateHandle::new();
        if let Some(admissions) = self
            .turn_state_handle
            .as_ref()
            .and_then(|handle| handle.pending_boundary_admissions())
        {
            transient_turn_context_state.bind_pending_boundary_admissions(admissions);
        }

        // An explicitly supplied prompt is an ordinary ordered System append,
        // including on resume, unless it is exactly the newest prompt row the
        // model reads: then the resume changes nothing, and appends nothing.
        // Only implicit default composition is limited to a fresh transcript.
        let system_prompt = if let Some(prompt) = self.system_prompt {
            Some(prompt)
        } else if session.messages().is_empty()
            && matches!(
                self.default_system_prompt_policy,
                DefaultSystemPromptPolicy::ComposeDefault
            )
        {
            // Default-prompt composition only runs when a caller explicitly
            // opts in. The canonical composition seam (facade/runtime) always
            // hands core an explicit prompt or none, so it never reaches here;
            // standalone core construction stays unprompted unless asked.
            Some(SystemPromptConfig::new().compose().await)
        } else {
            None
        };
        if let Some(prompt) = system_prompt
            && !session.newest_prompt_row_is(&prompt)
        {
            session.append_system_message(prompt);
        }

        let budget = Budget::new(self.budget_limits.unwrap_or_default());
        let catalog_mode = select_tool_catalog_mode(tools.as_ref());
        let catalog_capabilities = tools.tool_catalog_capabilities();
        let (control_tool_names, deferred_tool_names) = if catalog_capabilities.exact_catalog {
            let catalog = tools.tool_catalog();
            let control_names = catalog
                .iter()
                .filter(|entry| entry.plane == ToolPlaneClass::Control)
                .map(|entry| entry.tool.name.clone())
                .collect::<std::collections::HashSet<_>>();
            let deferred_names = if (!control_names.is_empty()
                || catalog_capabilities.may_require_catalog_control_plane)
                && matches!(catalog_mode, ToolCatalogMode::Deferred)
            {
                catalog
                    .iter()
                    .filter(|entry| entry.plane == ToolPlaneClass::Session)
                    .filter(|entry| {
                        matches!(
                            entry.deferred_eligibility,
                            ToolCatalogDeferredEligibility::DeferredEligible { .. }
                        )
                    })
                    .map(|entry| entry.tool.name.clone())
                    .collect()
            } else {
                std::collections::HashSet::new()
            };
            (control_names, deferred_names)
        } else {
            (
                std::collections::HashSet::new(),
                std::collections::HashSet::new(),
            )
        };
        let tool_scope = match tool_visibility_owner {
            Some(owner) => ToolScope::new_with_visibility_owner(
                tools.tools(),
                control_tool_names,
                deferred_tool_names,
                owner,
            )
            .map_err(|err| AgentBuildPolicyError::ToolVisibilityCatalog {
                message: err.to_string(),
            })?,
            None => ToolScope::new_with_projection_names(
                tools.tools(),
                control_tool_names,
                deferred_tool_names,
            ),
        };
        // Cadence metadata is the single typed owner; ingress fails closed on
        // corrupt metadata and persists the one-time migration immediately.
        let compaction_cadence = crate::agent::compact::load_compaction_cadence(&mut session)
            .map_err(|err| AgentBuildPolicyError::CompactionCadence {
                message: err.to_string(),
            })?;

        // Seed only from generated cursor authority. A completion feed without
        // ops-lifecycle authority is read-only storage, not cursor truth for
        // async completion delivery. A poisoned/corrupt cursor authority must
        // fail the build loud rather than launder into a silent zero seed.
        let applied_cursor = match self.ops_lifecycle.as_ref() {
            Some(registry) => registry
                .completion_cursor(crate::ops_lifecycle::CompletionCursorConsumer::AgentApplied)
                .map_err(|err| AgentBuildPolicyError::OpsCursorSeed {
                    message: err.to_string(),
                })?
                .unwrap_or(0),
            None => 0,
        };

        // Resolve the turn-cap default at the build/composition seam so the run
        // loop reads an already-resolved value and never privately invents the
        // default mid-loop. `DEFAULT_MAX_TURNS` (config.rs) remains the single
        // named owner of the default; `config.max_turns` stays `Option<u32>`
        // for surfaces, but the agent the loop drives always carries a resolved
        // `Some(_)`.
        let mut resolved_config = self.config;
        if resolved_config.max_turns.is_none() {
            resolved_config.max_turns = Some(crate::config::DEFAULT_MAX_TURNS);
        }

        // Seed active model limits only from the captured effective registry
        // and the durable session identity. The LLM client is an execution
        // adapter, not capability or token-limit authority. This catalog
        // witness names no binding: the operator-instruction lowering it
        // states is the model row's, not the one the binding's backend
        // serves, which the factory passes on its own
        // (`with_operator_instruction_lowering`).
        let active_model_profile = self.effective_model_registry.as_ref().and_then(|registry| {
            session.session_metadata().and_then(|metadata| {
                let identity = metadata.llm_identity();
                registry.profile_witness_for_provider(identity.provider, &identity.model)
            })
        });

        // A standalone durable store has no runtime outbox authority: abort
        // every invisible stage and keep durable compaction disabled. A
        // runtime-backed build deliberately does NOT reconcile from Session
        // metadata here—the compatibility SessionStore can be ahead of
        // RuntimeStore. Runtime-loop startup supplies the exact atomic outbox
        // identities instead.
        if let Some(memory_store) = self.memory_store.as_ref()
            && memory_store.compaction_projection_persistence()
                == crate::memory::CompactionProjectionPersistence::DurableStaged
            && self.compaction_commit_coordinator.is_none()
        {
            memory_store
                .reconcile_compaction_stages(
                    &crate::memory::MemoryOwner::canonical_session(session.id().clone()),
                    &[],
                )
                .await
                .map_err(|error| AgentBuildPolicyError::CompactionMemoryReconcile {
                    message: error.to_string(),
                })?;
        }

        // Typed cancel-after-boundary command channel. The agent retains both
        // ends: the receiver is drained at turn boundaries, the sender is
        // cloned for the requesting surface via `cancel_after_boundary_handle`.
        let (cancel_after_boundary_tx, cancel_after_boundary_rx) = mpsc::unbounded_channel();
        let post_commit_hooks = self.post_commit_hooks.unwrap_or_else(|| {
            Arc::new(crate::hooks::PostCommitHookDispatcher::new(
                session.id().clone(),
            ))
        });
        let durable_row_floor = session.messages().len();
        let mut agent = Agent {
            config: resolved_config,
            client,
            tools,
            tool_scope,
            tool_grant_gate,
            dropped_run_tool_grants_owed: None,
            store,
            session,
            budget,
            retry_policy: self.retry_policy,
            depth: self.depth,
            comms_runtime: self.comms_runtime,
            hook_engine: self.hook_engine,
            hook_run_overrides: self.hook_run_overrides,
            admitted_hook_topology: crate::hooks::HookMandatoryTopology::none(),
            post_commit_hooks,
            compactor: self.compactor,
            tells_compaction_is_near: self.compaction_near_notice.unwrap_or(true),
            model_request_answered: false,
            compaction_curator: self.compaction_curator,
            last_input_tokens: 0,
            run_usage_baseline: crate::types::Usage::default(),
            run_request_usage: Vec::new(),
            run_model_request_counter: None,
            run_reasoning_effort: None,
            run_usage_suspended_run: None,
            compaction_cadence,
            pending_compaction_boundary_index: None,
            pending_compaction_request_pressure: None,
            pending_compaction_request_budget: None,
            composed_boundary_measures: None,
            post_compaction_pressure_check: None,
            memory_store: self.memory_store,
            compaction_commit_coordinator: self.compaction_commit_coordinator,
            compaction_transaction: None,
            in_flight_compaction_stage: None,
            skill_engine: self.skill_engine,
            pending_skill_references: None,
            product_guidance: self.product_guidance,
            product_guidance_road: self.product_guidance_road,
            terminal_error_detail: None,
            terminal_error_metadata: None,
            fallback_resume_sign_in: None,
            run_completed_hooks_applied: false,
            run_completed_event_emitted: false,
            run_lifecycle_publication: crate::agent::RunLifecyclePublication::default(),
            run_result_assistant_message: None,
            silent_comms_intents: self.silent_comms_intents,
            checkpointer: self.checkpointer,
            model_routing_handoff_staging: self.model_routing_handoff_staging,
            latest_run_checkpoint_receipt: None,
            round_commits: Default::default(),
            run_start_input_ids: Vec::new(),
            pending_resumed_round: None,
            pending_resumed_no_action: None,
            tool_application_observations: Default::default(),
            durable_row_floor,
            blob_store: self.blob_store,
            event_tap: self
                .event_tap
                .unwrap_or_else(crate::event_tap::new_event_tap),
            #[cfg(any(test, feature = "test-support"))]
            model_preparation_observer: None,
            #[cfg(any(test, feature = "test-support"))]
            round_commit_observer: None,
            transient_turn_context_state,
            default_event_tx: self.default_event_tx,
            applied_cursor,
            ops_lifecycle: self.ops_lifecycle,
            completion_feed: self.completion_feed,
            epoch_cursor_state: self.epoch_cursor_state,
            completion_enrichment: self.completion_enrichment,
            mob_authority_handle: None,
            runtime_execution_kind_required: self.runtime_execution_kind_required,
            runtime_execution_kind: self.runtime_execution_kind,
            runtime_started_run_id: None,
            run_started_fresh: false,
            run_start_reserved_run_id: None,
            unconcluded_run_start_instructions: None,
            runtime_terminal_failure_witness: None,
            active_transcript_identity: None,
            active_turn_request_contexts: Vec::new(),
            active_turn_request_reasoning: None,
            turn_state_handle: self.turn_state_handle,
            model_routing_handle: self.model_routing_handle,
            sticky_model_fallback_commit_coordinator: self.sticky_model_fallback_commit_coordinator,
            pending_sticky_model_fallback_activation: None,
            pending_callback_async_ops: None,
            effective_model_registry: self.effective_model_registry,
            active_model_profile,
            operator_instruction_lowering: self.operator_instruction_lowering,
            external_tool_surface_handle: self.external_tool_surface_handle,
            live_mcp_attachment: None,
            auth_lease_handle: self.auth_lease_handle,
            auth_credential_identity: self.auth_credential_identity,
            mcp_server_lifecycle_handle: self.mcp_server_lifecycle_handle,
            tool_call_outer_bound: self.tool_call_outer_bound,
            cancel_after_boundary_tx,
            cancel_after_boundary_rx,
            model_defaults_resolver: self.model_defaults_resolver,
            call_timeout_override: self.call_timeout_override,
            stream_inactivity_timeout_override: self.stream_inactivity_timeout_override,
            extraction_state: super::extraction::ExtractionState::default(),
            last_hidden_deferred_catalog_names: Default::default(),
            last_pending_catalog_sources: Default::default(),
            tool_dispatch_context: Default::default(),
            operation_review: self.operation_review,
            refusal_observer: self.refusal_observer,
            run_consent_attempts: Default::default(),
            live_bridge_dispatch_admission: None,
            live_bridge_tool_defs: None,
            noncommitting_live_bridge_run: false,
            turn_tool_dispatch_metadata: Default::default(),
            turn_tool_choice_plan: Vec::new(),
            turn_output_form_required: false,
            turn_answers_operator_prompt: false,
            tools_config: self.tools_config,
            owned_releases: Vec::new(),
        };

        let has_canonical_visibility_state = agent
            .session
            .metadata()
            .contains_key(SESSION_TOOL_VISIBILITY_STATE_KEY);
        let mut visibility_state = match agent.session.tool_visibility_state() {
            Ok(Some(state)) => state,
            Ok(None) => SessionToolVisibilityState::default(),
            Err(err) => {
                return Err(AgentBuildPolicyError::ToolVisibilityRestore {
                    message: format!(
                        "failed to decode canonical session metadata `{SESSION_TOOL_VISIBILITY_STATE_KEY}`: {err}"
                    ),
                });
            }
        };
        if runtime_tool_visibility_owner_required
            && agent
                .session
                .metadata()
                .contains_key(INHERITED_TOOL_FILTER_METADATA_KEY)
        {
            tracing::error!(
                metadata_key = INHERITED_TOOL_FILTER_METADATA_KEY,
                "runtime-backed agent build rejected legacy inherited tool visibility metadata"
            );
            return Err(AgentBuildPolicyError::LegacyInheritedToolFilterMetadata);
        }
        if !has_canonical_visibility_state && !runtime_tool_visibility_owner_required {
            if let Some(raw_filter) = agent
                .session
                .metadata()
                .get(EXTERNAL_TOOL_FILTER_METADATA_KEY)
                .cloned()
            {
                match serde_json::from_value::<ToolFilter>(raw_filter) {
                    Ok(filter) => {
                        visibility_state.active_filter = filter.clone();
                        visibility_state.staged_filter = filter;
                    }
                    Err(err) => {
                        return Err(AgentBuildPolicyError::ToolVisibilityRestore {
                            message: format!(
                                "failed to decode legacy session metadata `{EXTERNAL_TOOL_FILTER_METADATA_KEY}`: {err}"
                            ),
                        });
                    }
                }
            }

            if let Some(raw_filter) = agent
                .session
                .metadata()
                .get(INHERITED_TOOL_FILTER_METADATA_KEY)
                .cloned()
            {
                match serde_json::from_value::<ToolFilter>(raw_filter) {
                    Ok(filter) => {
                        visibility_state.inherited_base_filter = filter;
                    }
                    Err(err) => {
                        return Err(AgentBuildPolicyError::ToolVisibilityRestore {
                            message: format!(
                                "failed to decode legacy session metadata `{INHERITED_TOOL_FILTER_METADATA_KEY}`: {err}"
                            ),
                        });
                    }
                }
            }
        }

        // The retained ceiling must prove its own identities before any
        // handoff is composed with it: an incoming witness proves the new
        // parent's tool, never the lost identity of a same-named retained one.
        if runtime_tool_visibility_owner_required
            && let Err(err) = validate_inherited_filter_witnesses(
                &visibility_state.inherited_base_filter,
                &visibility_state.filter_witnesses,
            )
        {
            tracing::error!(
                error = %err,
                "runtime-backed agent build rejected a retained inherited tool ceiling without witnesses"
            );
            return Err(AgentBuildPolicyError::MissingInheritedToolVisibilityWitnesses);
        }

        let has_initial_visibility_state = initial_visibility_authority.is_some();
        if let Some(incoming) = initial_visibility_authority {
            // An inherited ceiling is not a claim that the tool is mounted
            // now. Keep its source witness even while that source connects.
            incoming
                .apply_to_retained(
                    &mut visibility_state.inherited_base_filter,
                    &mut visibility_state.filter_witnesses,
                )
                .map_err(|error| AgentBuildPolicyError::ToolVisibilityRestore {
                    message: format!(
                        "inherited tool visibility handoff conflicts with the retained identity of {:?}",
                        error.names
                    ),
                })?;
        }

        if runtime_tool_visibility_owner_required
            && let Err(err) = validate_inherited_filter_witnesses(
                &visibility_state.inherited_base_filter,
                &visibility_state.filter_witnesses,
            )
        {
            tracing::error!(
                error = %err,
                "runtime-backed agent build rejected inherited tool visibility without witnesses"
            );
            return Err(AgentBuildPolicyError::MissingInheritedToolVisibilityWitnesses);
        }

        let capability_base_filter_changed =
            if let Some(capability_base_filter) = capability_base_filter_override {
                let changed = visibility_state.capability_base_filter != capability_base_filter;
                visibility_state.capability_base_filter = capability_base_filter;
                changed
            } else {
                false
            };

        // The policy filter is this build's, never a restored one: a resumed
        // session recomputes it from the policy it is rebuilt with.
        let policy_base_filter_changed = visibility_state.policy_base_filter != policy_base_filter;
        visibility_state.policy_base_filter = policy_base_filter;
        // The grant gate is this build's too, and the generated owner holds
        // it: a restored projection's gate fields are the previous build's.
        // The gate is installed below, every gated name closed.
        visibility_state.tool_grant_gated_names.clear();
        visibility_state.tool_grant_open_names.clear();

        let visibility_state_requires_restore = visibility_state
            != SessionToolVisibilityState::default()
            || has_canonical_visibility_state
            || has_initial_visibility_state
            || capability_base_filter_changed
            || policy_base_filter_changed;
        if visibility_state_requires_restore
            && let Err(err) = agent.tool_scope.set_visibility_state(visibility_state)
        {
            return Err(AgentBuildPolicyError::ToolVisibilityRestore {
                message: err.to_string(),
            });
        }
        // Install this build's grant gate: every gated name and every tool
        // of a gated server starts closed until a boundary admits a live
        // grant. A runtime-backed build always replaces the gate, so a
        // rebuild without one clears the last build's. An owner without gate
        // authority refuses a gate that records anything.
        if (runtime_tool_visibility_owner_required || !tool_grant_install.is_empty())
            && let Err(err) = agent.tool_scope.replace_tool_grant_gate(tool_grant_install)
        {
            return Err(AgentBuildPolicyError::ToolVisibilityRestore {
                message: format!("failed to install the tool grant gate: {err}"),
            });
        }
        // Runtime-backed persistence must always materialize the generated
        // owner's exact projection, including its all-default state. The
        // control-only sticky-fallback CAS then has a typed parent in the
        // pre-turn RuntimeStore snapshot rather than depending on whether a
        // capability filter happened to be non-default during construction.
        if runtime_tool_visibility_owner_required || visibility_state_requires_restore {
            let authorized_visibility_state = agent
                .tool_scope
                .authorized_visibility_state()
                .map_err(|err| AgentBuildPolicyError::ToolVisibilityPersist {
                    message: err.to_string(),
                })?;
            if let Err(err) = agent
                .session
                .set_tool_visibility_state(authorized_visibility_state)
            {
                return Err(AgentBuildPolicyError::ToolVisibilityPersist {
                    message: err.to_string(),
                });
            }
            agent
                .session
                .remove_metadata(EXTERNAL_TOOL_FILTER_METADATA_KEY);
            agent
                .session
                .remove_metadata(INHERITED_TOOL_FILTER_METADATA_KEY);
        }

        agent
            .post_commit_hooks
            .configure(agent.hook_engine.clone(), agent.hook_run_overrides.clone())
            .map_err(|error| AgentBuildPolicyError::HookConfiguration {
                message: error.to_string(),
            })?;
        Ok(agent)
    }

    /// Set the session checkpointer for keep-alive persistence.
    pub fn with_checkpointer(mut self, cp: Arc<dyn crate::SessionCheckpointer>) -> Self {
        self.checkpointer = Some(cp);
        self
    }

    /// Share the run-local staging slot a permanent-routing tool writes into.
    ///
    /// The agent is the only promoter: it clears the slot at each run boundary
    /// and commits its contents exclusively on a clean terminal run.
    pub fn with_model_routing_handoff_staging(
        mut self,
        staging: Arc<crate::session::model_routing_handoff_staging::ModelRoutingHandoffStagingSlot>,
    ) -> Self {
        self.model_routing_handoff_staging = Some(staging);
        self
    }

    /// Set the blob store used to hydrate image refs before execution.
    pub fn with_blob_store(mut self, blob_store: Arc<dyn crate::BlobStore>) -> Self {
        self.blob_store = Some(blob_store);
        self
    }

    /// Set comms intents that should be silently injected into the session
    /// without triggering an LLM turn.
    pub fn with_silent_comms_intents(mut self, intents: Vec<String>) -> Self {
        self.silent_comms_intents = intents;
        self
    }

    /// Set max peer-count threshold for inline peer lifecycle notification injection.
    pub fn with_max_inline_peer_notifications(mut self, threshold: Option<i32>) -> Self {
        self.max_inline_peer_notifications = threshold;
        self
    }

    /// Set the ops lifecycle registry for async operation tracking.
    pub fn with_ops_lifecycle(
        mut self,
        registry: Arc<dyn crate::ops_lifecycle::OpsLifecycleRegistry>,
    ) -> Self {
        self.ops_lifecycle = Some(registry);
        self
    }

    /// Set the completion feed for cursor-based completion delivery.
    pub fn with_completion_feed(
        mut self,
        feed: Arc<dyn crate::completion_feed::CompletionFeed>,
    ) -> Self {
        self.completion_feed = Some(feed);
        self
    }

    /// Set the enrichment provider for completion display details.
    pub fn with_completion_enrichment(
        mut self,
        enrichment: Arc<dyn crate::completion_feed::CompletionEnrichmentProvider>,
    ) -> Self {
        self.completion_enrichment = Some(enrichment);
        self
    }

    /// Set the skill engine for per-turn `/skill-ref` activation.
    pub fn with_skill_engine(mut self, engine: Arc<crate::skills::SkillRuntime>) -> Self {
        self.skill_engine = Some(engine);
        self
    }

    /// The product guidance the build matched to this agent's session. A
    /// fresh run start gives the session each one
    /// that the session's guidance state holds as due, as one typed
    /// skill-context block at the head of the run's input. `road` is what
    /// the build says of the run-start road: the agent states it to the
    /// session's document authority at every run start, which decides what
    /// that road closes and gives.
    pub fn with_product_guidance(
        mut self,
        guidance: Vec<crate::ProductGuidance>,
        road: crate::GuidanceBuildRoad,
    ) -> Self {
        self.product_guidance = guidance;
        self.product_guidance_road = road;
        self
    }

    /// Set the event tap for interaction-scoped streaming.
    pub fn with_event_tap(mut self, tap: crate::event_tap::EventTap) -> Self {
        self.event_tap = Some(tap);
        self
    }

    /// Set a default event channel used when run methods are called without
    /// per-call event channels.
    pub fn with_default_event_tx(
        mut self,
        event_tx: mpsc::Sender<crate::event::AgentEvent>,
    ) -> Self {
        self.default_event_tx = Some(event_tx);
        self
    }

    /// Set the model operational defaults resolver for profile-derived call timeouts.
    ///
    /// The resolver is consulted at each LLM call to look up model-specific
    /// operational defaults (e.g., call timeout) for the current effective
    /// model/provider. This enables hot-swap-aware default resolution.
    pub fn with_model_defaults_resolver(
        mut self,
        resolver: Arc<dyn ModelOperationalDefaultsResolver>,
    ) -> Self {
        self.model_defaults_resolver = Some(resolver);
        self
    }

    /// Set the shared epoch cursor state for runtime-backed cursor writeback.
    pub fn with_epoch_cursor_state(
        mut self,
        state: Arc<crate::runtime_epoch::EpochCursorState>,
    ) -> Self {
        self.epoch_cursor_state = Some(state);
        self
    }

    /// Set the canonical durable tool-visibility owner for this build.
    pub fn with_tool_visibility_owner(mut self, owner: GeneratedToolVisibilityOwner) -> Self {
        self.tool_visibility_owner = Some(owner);
        self
    }

    /// Set the model capability base filter through the build's visibility owner.
    pub fn with_capability_base_filter(mut self, filter: ToolFilter) -> Self {
        self.capability_base_filter_override = Some(filter);
        self
    }

    /// Hide the tools this build's execution policy makes unreachable by name
    /// (see [`crate::ToolExecutionPolicy::static_visibility_filter`]). Applied
    /// on every build, a resume included; the execution gate still refuses
    /// every denied call.
    pub fn with_policy_base_filter(mut self, filter: ToolFilter) -> Self {
        self.policy_base_filter = filter;
        self
    }

    /// Install the build's scoped tool grant gate.
    ///
    /// The gated names start closed: the generated visibility owner hides
    /// them until a model-request boundary finds a live grant that opens
    /// them. Like the policy filter, the gate is this build's, recomputed on
    /// every build, a resume included. The factory installs the same gate on
    /// the outermost dispatch gate, which adjudicates every gated call.
    pub fn with_tool_grant_gate(mut self, gate: crate::tool_grant::ToolGrantGate) -> Self {
        self.tool_grant_gate = Some(gate);
        self
    }

    /// Carry initial inherited visibility into the generated visibility owner.
    ///
    /// The value is validated and merged during build after the tool catalogs
    /// are installed, then persisted only from the owner-approved projection.
    pub fn with_initial_tool_visibility_state(
        mut self,
        authority: InheritedToolVisibilityAuthority,
    ) -> Self {
        self.initial_visibility_authority = Some(authority);
        self
    }

    /// Carry resumed inherited visibility into the generated visibility owner.
    ///
    /// Retained for callers still using the older resumed-only name; the
    /// authority path is the same typed initial visibility handoff.
    pub fn with_resumed_initial_tool_visibility_state(
        mut self,
        authority: InheritedToolVisibilityAuthority,
    ) -> Self {
        self.initial_visibility_authority = Some(authority);
        self
    }

    /// Set the runtime-backed turn-state diagnostic handle for this build.
    pub fn with_turn_state_handle(mut self, handle: Arc<dyn crate::TurnStateHandle>) -> Self {
        self.turn_state_handle = Some(handle);
        self
    }

    /// Set the runtime-backed model-routing authority handle for this build.
    pub fn with_model_routing_handle(
        mut self,
        handle: Arc<dyn crate::handles::ModelRoutingHandle>,
    ) -> Self {
        self.model_routing_handle = Some(handle);
        self
    }

    /// Set the runtime-owned durable sticky-fallback commit coordinator.
    pub fn with_sticky_model_fallback_commit_coordinator(
        mut self,
        coordinator: Arc<dyn crate::handles::StickyModelFallbackCommitCoordinator>,
    ) -> Self {
        self.sticky_model_fallback_commit_coordinator = Some(coordinator);
        self
    }

    /// Bind fallback profile and limit validation to the exact effective
    /// registry captured by the construction pipeline.
    pub fn with_effective_model_registry(mut self, registry: Arc<crate::ModelRegistry>) -> Self {
        self.effective_model_registry = Some(registry);
        self
    }

    /// How the model this agent runs carries an operator-instruction entry,
    /// as its backend serves it: the factory resolves it from
    /// `ModelRegistry::instruction_lowering_for_identity`. Without it the
    /// agent derives the lowering from its active model profile.
    pub fn with_operator_instruction_lowering(
        mut self,
        lowering: crate::InstructionLowering,
    ) -> Self {
        self.operator_instruction_lowering = Some(lowering);
        self
    }

    /// Require runtime-stamped execution kind metadata before executing turns.
    pub fn require_runtime_execution_kind_stamp(mut self) -> Self {
        self.runtime_execution_kind_required = true;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_runtime_execution_kind_for_test(
        mut self,
        execution_kind: crate::lifecycle::RuntimeExecutionKind,
    ) -> Self {
        self.runtime_execution_kind = Some(execution_kind);
        self
    }

    /// Set the runtime-backed external tool-surface diagnostic handle for this build.
    pub fn with_external_tool_surface_handle(
        mut self,
        handle: Arc<dyn crate::ExternalToolSurfaceHandle>,
    ) -> Self {
        self.external_tool_surface_handle = Some(handle);
        self
    }

    /// Set the runtime-backed auth lease handle for this build (Phase 1.5-rev).
    pub fn with_auth_lease_handle(
        mut self,
        handle: crate::handles::GeneratedAuthLeaseHandle,
    ) -> Self {
        self.auth_lease_handle = Some(handle);
        self
    }

    /// Set the credential authority paired with the initially resolved LLM route.
    pub fn with_auth_credential_identity(
        mut self,
        identity: Option<crate::AuthCredentialIdentity>,
    ) -> Self {
        self.auth_credential_identity = identity;
        self
    }

    /// Set the runtime-backed MCP server lifecycle handle for this build
    /// (Phase 5G / T5g).
    ///
    /// When set, the agent loop reads `pending_server_ids()` from this handle
    /// to decide whether to emit the `[MCP_PENDING]` system notice at each
    /// CallingLlm boundary — authoritative DSL state replaces the shell-level
    /// `ext.pending` check.
    pub fn with_mcp_server_lifecycle_handle(
        mut self,
        handle: Arc<dyn crate::handles::McpServerLifecycleHandle>,
    ) -> Self {
        self.mcp_server_lifecycle_handle = Some(handle);
        self
    }

    /// Set the slot of the session's outer bound on its tool calls
    /// ([`crate::ToolCallOuterBoundSlot`]), from the session's runtime
    /// bindings.
    ///
    /// When a host that runs the session for a bounded caller has set a
    /// bound in the slot, the agent loop bounds every tool call it
    /// dispatches by what that bound allows, as one more contributor to the
    /// call's deadline chain: the narrowest deadline wins, so a shorter
    /// configured deadline stays. Without a slot, or with an empty one,
    /// nothing changes.
    pub fn with_tool_call_outer_bound(mut self, slot: Arc<crate::ToolCallOuterBoundSlot>) -> Self {
        self.tool_call_outer_bound = Some(slot);
        self
    }

    /// Set the explicit call-timeout override from the build/config composition seam.
    ///
    /// - `Inherit`: defer to profile-derived default via the resolver
    /// - `Disabled`: explicitly suppress call timeout
    /// - `Value(d)`: explicitly set call timeout to `d`
    pub fn with_call_timeout_override(mut self, override_value: CallTimeoutOverride) -> Self {
        self.call_timeout_override = override_value;
        self
    }

    /// Set the explicit stream-inactivity watchdog override from the config
    /// composition seam (`[retry] stream_inactivity_timeout`).
    ///
    /// - `Inherit`: the current model's own window via the model defaults
    ///   resolver, else the retry policy's window
    /// - `Disabled`: no watchdog, whatever the model declares
    /// - `Value(d)`: the window is `d` for every model
    pub fn with_stream_inactivity_timeout_override(
        mut self,
        override_value: CallTimeoutOverride,
    ) -> Self {
        self.stream_inactivity_timeout_override = override_value;
        self
    }

    /// Attach trusted host operation review composition. It enables review
    /// only; the required tier is resolved by native authorization, and an
    /// agent without review settles required R2 review as local unavailable.
    #[must_use]
    pub fn with_operation_review(
        mut self,
        review: Arc<crate::approval::review::BoundOperationReview>,
    ) -> Self {
        self.operation_review = Some(review);
        self
    }

    /// Install the host's operation refusal observer: it receives each
    /// refusal disposition this agent decides for a governed operation (its
    /// model requests, tool calls and their delegate operations, and
    /// compaction summaries), with the typed refusal and what was done with
    /// it. Host-only: an observation never enters the event stream, a wire
    /// type or any model context. See
    /// [`crate::authorization::OperationRefusalObserver`].
    #[must_use]
    pub fn with_operation_refusal_observer(
        mut self,
        observer: Arc<dyn crate::authorization::OperationRefusalObserver>,
    ) -> Self {
        self.refusal_observer = Some(observer);
        self
    }

    /// Set the typed tool-execution policy applied to the normal LLM-driven
    /// tool dispatch loop: per-call timeouts (`tool_timeouts[name]` else
    /// `default_timeout`) and a concurrency bound (`max_concurrent`).
    ///
    /// The composition seam owns this policy; standalone/test construction
    /// keeps `ToolsConfig::default()`.
    pub fn with_tools_config(mut self, tools_config: ToolsConfig) -> Self {
        self.tools_config = tools_config;
        self
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::LlmStreamResult;
    use crate::error::{AgentError, ToolError};
    use crate::event::AgentEvent;
    use crate::event_tap::EventTapState;
    use crate::tool_scope::ToolVisibilityOwner;
    use crate::types::{
        AssistantBlock, StopReason, ToolCallView, ToolDef, ToolProvenance, ToolSourceKind,
        UserMessage,
    };
    use async_trait::async_trait;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::mpsc;

    fn normalized_test_usage(
        client: &dyn AgentLlmClient,
        usage: crate::types::Usage,
    ) -> crate::types::Usage {
        crate::TurnUsage::host_declared(client.provider(), client.model(), usage).into_inner()
    }

    struct MockClient;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for MockClient {
        async fn stream_response(
            &self,
            _messages: &[Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
        ) -> Result<LlmStreamResult, AgentError> {
            Ok(LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "Done".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                normalized_test_usage(self, crate::types::Usage::default()),
            ))
        }

        fn provider(&self) -> crate::provider::Provider {
            crate::provider::Provider::Other
        }

        fn model(&self) -> &'static str {
            "mock-model"
        }
    }

    struct MockTools;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for MockTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::new([])
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Err(ToolError::NotFound {
                name: call.name.to_string(),
            })
        }
    }

    struct StaticTools {
        tools: Arc<[Arc<ToolDef>]>,
    }

    impl StaticTools {
        fn new(tools: Arc<[Arc<ToolDef>]>) -> Self {
            Self { tools }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for StaticTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Err(ToolError::NotFound {
                name: call.name.to_string(),
            })
        }
    }

    fn test_tool_with_provenance(name: &str, source_id: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef {
            audience: Default::default(),
            name: name.into(),
            description: format!("{name} tool"),
            input_schema: serde_json::json!({ "type": "object" }),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Callback,
                source_id: source_id.into(),
                artifact: None,
            }),
        })
    }

    struct MockStore;

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentSessionStore for MockStore {
        async fn save(&self, _session: &Session) -> Result<(), AgentError> {
            Ok(())
        }
        async fn load(&self, _id: &str) -> Result<Option<Session>, AgentError> {
            Ok(None)
        }
    }

    fn generated_visibility_owner_from<T>(owner: Arc<T>) -> GeneratedToolVisibilityOwner
    where
        T: ToolVisibilityOwner + 'static,
    {
        let owner: Arc<dyn ToolVisibilityOwner> = owner;
        crate::tool_scope::generated_test_tool_visibility_owner_from(owner)
    }

    #[cfg(feature = "workspace-tests")]
    fn explicit_test_visibility_owner() -> GeneratedToolVisibilityOwner {
        generated_visibility_owner_from(Arc::new(
            crate::tool_scope::GeneratedTestToolVisibilityOwner::new(),
        ))
    }

    struct BuilderTestModelRoutingHandle {
        visibility_owner: Arc<dyn ToolVisibilityOwner>,
    }

    struct BuilderTestStickyModelFallbackCommit {
        visibility_owner: Arc<dyn ToolVisibilityOwner>,
        next_state: crate::SessionToolVisibilityState,
    }

    impl crate::handles::StickyModelFallbackMachineCommit for BuilderTestStickyModelFallbackCommit {
        fn commit(self: Box<Self>) -> Result<(), crate::handles::DslTransitionError> {
            self.visibility_owner
                .replace_visibility_state(self.next_state)
                .map_err(|error| {
                    crate::handles::DslTransitionError::no_matching(
                        "BuilderTestModelRoutingHandle::stage_sticky_model_fallback/commit",
                        error.to_string(),
                    )
                })
        }
    }

    impl crate::handles::ModelRoutingHandle for BuilderTestModelRoutingHandle {
        fn set_baseline(
            &self,
            _baseline_model: crate::lifecycle::run_primitive::ModelId,
            _realtime_capable: bool,
        ) -> Result<(), crate::handles::DslTransitionError> {
            Ok(())
        }

        fn hydrate_llm_capability_surface(
            &self,
            _identity: &crate::SessionLlmIdentity,
            _profile: Option<&crate::model_profile::ModelProfile>,
            _capability_base_filter: &ToolFilter,
        ) -> Result<(), crate::handles::DslTransitionError> {
            Ok(())
        }

        fn stage_sticky_model_fallback(
            &self,
            activation: crate::StickyModelFallbackActivationProof,
            visibility_plan: &crate::handles::StickyModelFallbackVisibilityPlan,
        ) -> Result<
            Box<dyn crate::handles::StickyModelFallbackMachineCommit>,
            crate::handles::DslTransitionError,
        > {
            if !activation
                .target_profile()
                .matches_identity(activation.target_identity())
            {
                return Err(crate::handles::DslTransitionError::guard_rejected(
                    "BuilderTestModelRoutingHandle::stage_sticky_model_fallback",
                    "test fallback profile witness does not match the target identity",
                ));
            }
            Ok(Box::new(BuilderTestStickyModelFallbackCommit {
                visibility_owner: Arc::clone(&self.visibility_owner),
                next_state: visibility_plan.next_state.clone(),
            }))
        }
    }

    trait RuntimeBackedTestBuilderExt {
        fn with_runtime_test_visibility_owner(self, owner: GeneratedToolVisibilityOwner) -> Self;
    }

    impl RuntimeBackedTestBuilderExt for AgentBuilder {
        fn with_runtime_test_visibility_owner(self, owner: GeneratedToolVisibilityOwner) -> Self {
            let model_routing_handle = Arc::new(BuilderTestModelRoutingHandle {
                visibility_owner: owner.owner(),
            });
            self.with_tool_visibility_owner(owner)
                .with_model_routing_handle(model_routing_handle)
        }
    }

    fn session_with_raw_metadata(session: Session, key: &str, value: serde_json::Value) -> Session {
        let mut raw = serde_json::to_value(&session).expect("session should serialize");
        raw.get_mut("metadata")
            .and_then(serde_json::Value::as_object_mut)
            .expect("serialized session should contain metadata")
            .insert(key.to_string(), value);
        serde_json::from_value(raw).expect("session should deserialize with raw metadata")
    }

    #[cfg(feature = "workspace-tests")]
    struct RestoreFailingVisibilityOwner {
        fallback_state: crate::tool_scope::GeneratedTestToolVisibilityOwner,
        replace_calls: AtomicUsize,
    }

    #[cfg(feature = "workspace-tests")]
    impl RestoreFailingVisibilityOwner {
        fn new() -> Self {
            Self {
                fallback_state: crate::tool_scope::GeneratedTestToolVisibilityOwner::new(),
                replace_calls: AtomicUsize::new(0),
            }
        }

        fn replace_calls(&self) -> usize {
            self.replace_calls.load(Ordering::SeqCst)
        }
    }

    #[cfg(feature = "workspace-tests")]
    impl ToolVisibilityOwner for RestoreFailingVisibilityOwner {
        fn visibility_state(
            &self,
        ) -> Result<SessionToolVisibilityState, crate::ToolScopeApplyError> {
            self.fallback_state.visibility_state()
        }

        fn replace_visibility_state(
            &self,
            _visibility_state: SessionToolVisibilityState,
        ) -> Result<(), crate::ToolScopeApplyError> {
            self.replace_calls.fetch_add(1, Ordering::SeqCst);
            Err(crate::ToolScopeApplyError::Owner {
                message: "restore fixture rejected canonical visibility state".to_string(),
            })
        }

        fn stage_persistent_filter(
            &self,
            filter: ToolFilter,
            witnesses: BTreeMap<crate::ToolName, crate::ToolVisibilityWitness>,
        ) -> Result<crate::ToolScopeRevision, crate::ToolScopeStageError> {
            self.fallback_state
                .stage_persistent_filter(filter, witnesses)
        }

        fn stage_requested_deferred_names(
            &self,
            names: BTreeSet<crate::ToolName>,
        ) -> Result<crate::ToolScopeRevision, crate::ToolScopeStageError> {
            self.fallback_state.stage_requested_deferred_names(names)
        }

        fn request_deferred_tools(
            &self,
            authorities: Vec<crate::DeferredToolLoadAuthority>,
        ) -> Result<crate::ToolScopeRevision, crate::ToolScopeStageError> {
            self.fallback_state.request_deferred_tools(authorities)
        }

        fn replace_deferred_tool_authority_catalog(
            &self,
            catalog: BTreeMap<crate::ToolName, crate::ToolVisibilityWitness>,
        ) -> Result<(), crate::ToolScopeApplyError> {
            self.fallback_state
                .replace_deferred_tool_authority_catalog(catalog)
        }

        fn boundary_applied(
            &self,
        ) -> Result<SessionToolVisibilityState, crate::ToolScopeApplyError> {
            self.fallback_state.boundary_applied()
        }
    }

    struct RestoreFailureCatalogDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
        catalog: Arc<[crate::ToolCatalogEntry]>,
    }

    impl RestoreFailureCatalogDispatcher {
        fn new() -> Self {
            let visible = Arc::new(ToolDef::new(
                "visible",
                "visible session tool",
                serde_json::json!({ "type": "object" }),
            ));
            let secret = Arc::new(ToolDef::new(
                "secret",
                "policy-hidden session tool",
                serde_json::json!({ "type": "object" }),
            ));
            let deferred_a = Arc::new(
                ToolDef::new(
                    "deferred_a",
                    "deferred session tool",
                    serde_json::json!({ "type": "object" }),
                )
                .with_provenance(crate::ToolProvenance {
                    kind: crate::ToolSourceKind::Callback,
                    source_id: "restore-fixture".into(),
                    artifact: None,
                }),
            );
            let deferred_b = Arc::new(
                ToolDef::new(
                    "deferred_b",
                    "second deferred session tool",
                    serde_json::json!({ "type": "object" }),
                )
                .with_provenance(crate::ToolProvenance {
                    kind: crate::ToolSourceKind::Callback,
                    source_id: "restore-fixture".into(),
                    artifact: None,
                }),
            );
            let control = Arc::new(ToolDef::new(
                "tool_catalog_load",
                "deferred catalog control tool",
                serde_json::json!({ "type": "object" }),
            ));

            Self {
                tools: vec![
                    Arc::clone(&visible),
                    Arc::clone(&secret),
                    Arc::clone(&deferred_a),
                    Arc::clone(&deferred_b),
                    Arc::clone(&control),
                ]
                .into(),
                catalog: vec![
                    crate::ToolCatalogEntry::session_inline(visible, true),
                    crate::ToolCatalogEntry::session_inline(secret, true),
                    crate::ToolCatalogEntry::session_deferred(
                        deferred_a,
                        true,
                        crate::ToolProvenance {
                            kind: crate::ToolSourceKind::Callback,
                            source_id: "restore-fixture".into(),
                            artifact: None,
                        },
                    ),
                    crate::ToolCatalogEntry::session_deferred(
                        deferred_b,
                        true,
                        crate::ToolProvenance {
                            kind: crate::ToolSourceKind::Callback,
                            source_id: "restore-fixture".into(),
                            artifact: None,
                        },
                    ),
                    crate::ToolCatalogEntry::control_inline(control, true),
                ]
                .into(),
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for RestoreFailureCatalogDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        fn tool_catalog_capabilities(&self) -> crate::ToolCatalogCapabilities {
            crate::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Err(ToolError::access_denied(call.name))
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn builder_fails_closed_when_canonical_visibility_restore_fails() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(RestoreFailureCatalogDispatcher::new());
        let store = Arc::new(MockStore);
        let visibility_owner = Arc::new(RestoreFailingVisibilityOwner::new());
        let mut session = Session::new();
        let hidden_filter = match serde_json::to_value(ToolFilter::Deny(
            ["secret".to_string()].into_iter().collect(),
        )) {
            Ok(value) => value,
            Err(err) => panic!("filter should serialize: {err}"),
        };
        session.set_metadata(EXTERNAL_TOOL_FILTER_METADATA_KEY, hidden_filter);

        let result = AgentBuilder::new()
            .resume_session(session)
            .with_tool_visibility_owner(generated_visibility_owner_from(visibility_owner.clone()))
            .try_build_standalone(client, tools, store)
            .await;

        match result {
            Err(AgentBuildPolicyError::ToolVisibilityRestore { message }) => {
                assert!(
                    message.contains("restore fixture rejected"),
                    "restore error should preserve owner failure details: {message}"
                );
            }
            Ok(agent) => {
                let visible_names = agent
                    .tool_scope()
                    .visible_tool_names()
                    .unwrap_or_else(|_| Default::default());
                panic!(
                    "builder must not complete after canonical restore failure; visible names from stale/default authority: {visible_names:?}"
                );
            }
            Err(err) => panic!("unexpected build error: {err}"),
        }
        assert_eq!(
            visibility_owner.replace_calls(),
            1,
            "builder should attempt the canonical restore once, then fail closed"
        );
    }

    #[tokio::test]
    async fn builder_fails_closed_when_canonical_visibility_metadata_is_malformed() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(RestoreFailureCatalogDispatcher::new());
        let store = Arc::new(MockStore);
        let session = session_with_raw_metadata(
            Session::new(),
            SESSION_TOOL_VISIBILITY_STATE_KEY,
            serde_json::json!({
                "active_filter": {
                    "unexpected_filter_kind": ["secret"]
                }
            }),
        );

        let result = AgentBuilder::new()
            .resume_session(session)
            .try_build_standalone(client, tools, store)
            .await;

        match result {
            Err(AgentBuildPolicyError::ToolVisibilityRestore { message }) => {
                assert!(
                    message.contains("failed to decode canonical session metadata"),
                    "restore error should identify malformed canonical metadata: {message}"
                );
            }
            Ok(agent) => {
                let visible_names = agent
                    .tool_scope()
                    .visible_tool_names()
                    .unwrap_or_else(|_| Default::default());
                panic!(
                    "builder must not complete with default visibility after malformed canonical metadata; visible names: {visible_names:?}"
                );
            }
            Err(err) => panic!("unexpected build error: {err}"),
        }
    }

    #[tokio::test]
    async fn builder_fails_closed_when_legacy_visibility_filter_metadata_is_malformed() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(RestoreFailureCatalogDispatcher::new());
        let store = Arc::new(MockStore);
        let mut session = Session::new();
        session.set_metadata(
            EXTERNAL_TOOL_FILTER_METADATA_KEY,
            serde_json::json!({
                "unexpected_filter_kind": ["secret"]
            }),
        );

        let result = AgentBuilder::new()
            .resume_session(session)
            .try_build_standalone(client, tools, store)
            .await;

        match result {
            Err(AgentBuildPolicyError::ToolVisibilityRestore { message }) => {
                assert!(
                    message.contains("failed to decode legacy session metadata"),
                    "restore error should identify malformed legacy visibility metadata: {message}"
                );
            }
            Ok(agent) => {
                let visible_names = agent
                    .tool_scope()
                    .visible_tool_names()
                    .unwrap_or_else(|_| Default::default());
                panic!(
                    "builder must not complete with default visibility after malformed legacy visibility metadata; visible names: {visible_names:?}"
                );
            }
            Err(err) => panic!("unexpected build error: {err}"),
        }
    }

    /// Regression test: AgentBuilder should apply system_prompt to new sessions
    #[tokio::test]
    async fn test_regression_builder_applies_system_prompt_to_new_session() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let agent = AgentBuilder::new()
            .system_prompt("Custom system prompt")
            .build_standalone(client, tools, store)
            .await;

        // Check that the system prompt was applied
        let messages = agent.session().messages();
        assert!(!messages.is_empty(), "Session should have messages");

        match &messages[0] {
            Message::System(sys) => {
                assert_eq!(sys.content, "Custom system prompt");
            }
            other => panic!("First message should be System, got: {other:?}"),
        }
    }

    /// An explicit prompt on resume is a new ordered System message at that
    /// exact boundary; it never replaces or moves the earlier prompt.
    #[tokio::test]
    async fn test_builder_resume_appends_explicit_system_message_in_order() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        // Create a session with an existing system prompt
        let mut existing_session = Session::new();
        existing_session.append_system_message("Original system prompt".to_string());
        existing_session.push(Message::User(UserMessage::text("Hello".to_string())));

        let agent = AgentBuilder::new()
            .resume_session(existing_session)
            .system_prompt("Updated system prompt")
            .build_standalone(client, tools, store)
            .await;

        assert_eq!(agent.session().messages().len(), 3);
        assert!(matches!(
            &agent.session().messages()[0],
            Message::System(message) if message.content == "Original system prompt"
        ));
        assert!(matches!(&agent.session().messages()[1], Message::User(_)));
        assert!(matches!(
            &agent.session().messages()[2],
            Message::System(message) if message.content == "Updated system prompt"
        ));
    }

    /// The builder's own default for the near-compaction notice. A builder
    /// that is told nothing tells the model, `compaction_near_notice(true)`
    /// states the same, and `compaction_near_notice(false)` withholds the
    /// notice. The factory always states the choice, so this is the row for
    /// a host that composes an agent with the builder itself.
    #[tokio::test]
    async fn test_builder_tells_near_compaction_unless_told_not_to() {
        let mut built = Vec::new();
        for stated in [None, Some(true), Some(false)] {
            let builder = AgentBuilder::new();
            let builder = match stated {
                Some(tell) => builder.compaction_near_notice(tell),
                None => builder,
            };
            let agent = builder
                .build_standalone(
                    Arc::new(MockClient),
                    Arc::new(MockTools),
                    Arc::new(MockStore),
                )
                .await;
            built.push(agent.tells_compaction_is_near);
        }
        assert_eq!(
            built,
            vec![true, true, false],
            "nothing stated, stated on, stated off"
        );
    }

    /// A resume whose explicit prompt is exactly the newest prompt row the
    /// model reads appends nothing: the transcript stays as it was.
    #[tokio::test]
    async fn test_builder_resume_with_the_same_explicit_prompt_appends_nothing() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let mut existing_session = Session::new();
        existing_session.append_system_message("Original system prompt".to_string());
        existing_session.push(Message::User(UserMessage::text("Hello".to_string())));
        let before = existing_session.messages().to_vec();

        let agent = AgentBuilder::new()
            .resume_session(existing_session)
            .system_prompt("Original system prompt")
            .build_standalone(client, tools, store)
            .await;

        assert_eq!(
            agent.session().messages(),
            before.as_slice(),
            "a resume with the newest prompt appends nothing"
        );
    }

    /// An earlier prompt sent again after a change is a change again: it is
    /// appended after the prompt that replaced it.
    #[tokio::test]
    async fn a_resume_with_an_earlier_prompt_after_a_change_appends_it() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let mut existing_session = Session::new();
        existing_session.append_system_message("First system prompt".to_string());
        existing_session.push(Message::User(UserMessage::text("Hello".to_string())));
        existing_session.append_system_message("Second system prompt".to_string());
        existing_session.push(Message::User(UserMessage::text("Again".to_string())));

        let agent = AgentBuilder::new()
            .resume_session(existing_session)
            .system_prompt("First system prompt")
            .build_standalone(client, tools, store)
            .await;

        let messages = agent.session().messages();
        assert_eq!(messages.len(), 5, "the earlier prompt is appended again");
        assert!(matches!(
            &messages[4],
            Message::System(message) if message.content == "First system prompt"
        ));
    }

    /// The comparison reads only the newest row the model reads as a prompt:
    /// a later System row with an append identity is context, not a prompt,
    /// so a resume with the prompt before it appends nothing.
    #[tokio::test]
    async fn a_resume_compares_with_the_newest_prompt_row_only() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let mut existing_session = Session::new();
        existing_session.append_system_message("Original system prompt".to_string());
        existing_session.push(Message::User(UserMessage::text("Hello".to_string())));
        existing_session
            .append_system_message_idempotent(
                "Appended context",
                Some("example".to_string()),
                Some("context-1".to_string()),
                crate::types::message_timestamp_now(),
            )
            .unwrap();
        let before = existing_session.messages().to_vec();

        let agent = AgentBuilder::new()
            .resume_session(existing_session)
            .system_prompt("Original system prompt")
            .build_standalone(client, tools, store)
            .await;

        assert_eq!(
            agent.session().messages(),
            before.as_slice(),
            "the appended context row is not a prompt row"
        );
    }

    /// A keyed system-prompt slot's current version is a prompt row: a resume
    /// whose explicit prompt is exactly that version appends nothing. The
    /// slot's superseded version is not the newest prompt row, so a resume
    /// with it appends it.
    #[tokio::test]
    async fn explicit_resume_prompt_equal_to_the_current_keyed_version_appends_nothing() {
        let update = |expected_version: Option<u64>,
                      target_message_index: Option<usize>,
                      content: &str| crate::SystemPromptUpdateRequest {
            key: crate::types::SystemPromptKey::new("primary").unwrap(),
            expected_version: expected_version
                .map(|version| crate::types::SystemPromptVersion::new(version).unwrap()),
            target_message_index,
            content: content.to_string(),
            actor: Some("host-test".to_string()),
            expected_parent_revision: None,
        };
        let mut existing_session = Session::new();
        existing_session.append_system_message("Original system prompt".to_string());
        existing_session
            .update_system_prompt(update(None, Some(0), "Prompt version one"))
            .expect("the head prompt is adopted in place");
        existing_session.push(Message::User(UserMessage::text("Hello".to_string())));
        existing_session
            .update_system_prompt(update(Some(1), None, "Prompt version two"))
            .expect("a later version commits");
        let before = existing_session.messages().to_vec();

        for (prompt, appends) in [("Prompt version two", false), ("Prompt version one", true)] {
            let agent = AgentBuilder::new()
                .resume_session(existing_session.clone())
                .system_prompt(prompt)
                .build_standalone(
                    Arc::new(MockClient),
                    Arc::new(MockTools),
                    Arc::new(MockStore),
                )
                .await;
            let messages = agent.session().messages();
            if appends {
                assert_eq!(
                    messages.len(),
                    before.len() + 1,
                    "a superseded version is not the newest prompt row: it is appended"
                );
                assert!(matches!(
                    messages.last(),
                    Some(Message::System(system)) if system.content == prompt
                ));
            } else {
                assert_eq!(
                    messages,
                    before.as_slice(),
                    "the current keyed version appends nothing"
                );
            }
        }
    }

    /// Regression test: Resumed sessions without explicit system_prompt should keep their original
    #[tokio::test]
    async fn test_builder_preserves_existing_system_prompt_on_resume() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        // Create a session with an existing system prompt
        let mut existing_session = Session::new();
        existing_session.append_system_message("Original system prompt".to_string());

        // Resume WITHOUT specifying a new system prompt
        let agent = AgentBuilder::new()
            .resume_session(existing_session)
            // Note: no .system_prompt() call
            .build_standalone(client, tools, store)
            .await;

        // Original system prompt should be preserved
        let messages = agent.session().messages();
        assert_eq!(
            messages.len(),
            1,
            "a bare resume must not append any transcript row"
        );
        match &messages[0] {
            Message::System(sys) => {
                assert_eq!(
                    sys.content, "Original system prompt",
                    "Original system prompt should be preserved when not overridden"
                );
            }
            other => panic!("First message should be System, got: {other:?}"),
        }
    }

    /// Dogma gate (#308): standalone core construction with no explicit prompt
    /// and the default `Suppress` policy must NOT silently inject a default
    /// system prompt. Default-prompt policy is owned by the composition seam.
    #[tokio::test]
    async fn standalone_builder_suppresses_default_system_prompt_by_default() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let agent = AgentBuilder::new()
            // Note: no .system_prompt(), no .default_system_prompt_policy()
            .build_standalone(client, tools, store)
            .await;

        let has_system_prompt = agent
            .session()
            .messages()
            .iter()
            .any(|message| matches!(message, Message::System(_)));
        assert!(
            !has_system_prompt,
            "standalone build without an explicit prompt or opt-in policy must leave the session unprompted"
        );
    }

    /// Dogma gate (#308): a caller without an upstream composition seam can opt
    /// in to target-neutral default-prompt composition explicitly.
    #[tokio::test]
    async fn standalone_builder_composes_default_prompt_when_policy_opts_in() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let agent = AgentBuilder::new()
            .default_system_prompt_policy(DefaultSystemPromptPolicy::ComposeDefault)
            .build_standalone(client, tools, store)
            .await;

        let messages = agent.session().messages();
        match messages.first() {
            Some(Message::System(sys)) => {
                assert!(
                    !sys.content.is_empty(),
                    "ComposeDefault must compose a non-empty default system prompt"
                );
            }
            other => panic!("ComposeDefault should inject a System message, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn runtime_backed_builder_requires_explicit_visibility_owner() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let result = AgentBuilder::new()
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .build_inner(client, tools, store)
            .await;

        assert!(matches!(
            result,
            Err(AgentBuildPolicyError::MissingToolVisibilityOwner)
        ));
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_builder_restore_failure_returns_error_and_keeps_owner_state() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);
        let mut session = Session::new();
        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(
                    SessionToolVisibilityState {
                        active_filter: ToolFilter::Deny(
                            ["secret".to_string()].into_iter().collect(),
                        ),
                        staged_filter: ToolFilter::Deny(
                            ["secret".to_string()].into_iter().collect(),
                        ),
                        active_revision: 7,
                        staged_revision: 7,
                        ..Default::default()
                    },
                ),
            )
            .expect("visibility state should serialize");
        let owner = Arc::new(RestoreFailingVisibilityOwner::new());
        let result = AgentBuilder::new()
            .resume_session(session)
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .build_inner(client, tools, store)
            .await;

        match result {
            Err(AgentBuildPolicyError::ToolVisibilityRestore { message }) => {
                assert!(
                    message.contains("restore fixture rejected"),
                    "restore error should preserve owner failure details: {message}"
                );
            }
            Ok(_) => panic!("runtime-backed builder must fail when visibility restore fails"),
            Err(err) => panic!("unexpected build error: {err}"),
        }
        assert_eq!(
            owner.visibility_state().unwrap(),
            SessionToolVisibilityState::default(),
            "failed runtime restore must leave the owner state unchanged"
        );
        assert_eq!(
            owner.replace_calls(),
            1,
            "builder should attempt the runtime restore once, then fail closed"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_builder_rejects_malformed_canonical_visibility_state() {
        let client = Arc::new(MockClient);
        let secret_tool = test_tool_with_provenance("secret", "secret");
        let tools = Arc::new(StaticTools::new(vec![Arc::clone(&secret_tool)].into()));
        let store = Arc::new(MockStore);
        let session = session_with_raw_metadata(
            Session::new(),
            SESSION_TOOL_VISIBILITY_STATE_KEY,
            serde_json::json!("not-a-visibility-state"),
        );
        let secret_witness = crate::ToolVisibilityWitness {
            last_seen_provenance: secret_tool.provenance.clone(),
        };
        let original_state = SessionToolVisibilityState {
            active_filter: ToolFilter::Deny(["secret".to_string()].into_iter().collect()),
            staged_filter: ToolFilter::Deny(["secret".to_string()].into_iter().collect()),
            active_revision: 3,
            staged_revision: 3,
            filter_witnesses: [(crate::ToolName::from("secret"), secret_witness.clone())]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
        owner
            .replace_filter_tool_authority_catalog(
                [(crate::ToolName::from("secret"), secret_witness)]
                    .into_iter()
                    .collect(),
            )
            .expect("test owner should accept initial filter authority catalog");
        owner
            .replace_visibility_state(original_state.clone())
            .expect("test owner should accept initial state");
        let result = AgentBuilder::new()
            .resume_session(session)
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .build_inner(client, tools, store)
            .await;

        match result {
            Err(AgentBuildPolicyError::ToolVisibilityRestore { message }) => {
                assert!(
                    message.contains("failed to decode canonical session metadata"),
                    "restore error should identify malformed canonical metadata: {message}"
                );
            }
            Ok(_) => panic!("runtime-backed builder must reject malformed canonical visibility"),
            Err(err) => panic!("unexpected build error: {err}"),
        }
        assert_eq!(
            owner.visibility_state().unwrap(),
            original_state,
            "failed malformed restore must not install default visibility"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_builder_ignores_legacy_local_visibility_metadata() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);
        let mut session = Session::new();
        session.set_metadata(
            EXTERNAL_TOOL_FILTER_METADATA_KEY,
            serde_json::to_value(ToolFilter::Deny(
                ["secret".to_string()].into_iter().collect(),
            ))
            .expect("legacy filter should serialize"),
        );
        let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
        let result = AgentBuilder::new()
            .resume_session(session)
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .build_inner(client, tools, store)
            .await;

        assert!(result.is_ok());
        let state = owner.visibility_state().unwrap();
        assert_eq!(state.active_filter, ToolFilter::All);
        assert_eq!(state.staged_filter, ToolFilter::All);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_builder_rejects_legacy_inherited_visibility_metadata() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);
        let mut session = Session::new();
        session.set_metadata(
            INHERITED_TOOL_FILTER_METADATA_KEY,
            serde_json::to_value(ToolFilter::Deny(
                ["secret".to_string()].into_iter().collect(),
            ))
            .expect("legacy inherited filter should serialize"),
        );
        let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
        let result = AgentBuilder::new()
            .resume_session(session)
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .build_inner(client, tools, store)
            .await;

        assert!(matches!(
            result,
            Err(AgentBuildPolicyError::LegacyInheritedToolFilterMetadata)
        ));
        assert_eq!(
            owner.visibility_state().unwrap(),
            SessionToolVisibilityState::default(),
            "failed legacy inherited metadata restore must leave owner visibility unchanged"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_builder_rejects_name_only_canonical_inherited_visibility_state() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);
        let mut session = Session::new();
        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(
                    SessionToolVisibilityState {
                        inherited_base_filter: ToolFilter::Allow(
                            ["secret".to_string()].into_iter().collect(),
                        ),
                        ..Default::default()
                    },
                ),
            )
            .expect("visibility state should serialize");
        let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
        let result = AgentBuilder::new()
            .resume_session(session)
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .build_inner(client, tools, store)
            .await;

        assert!(matches!(
            result,
            Err(AgentBuildPolicyError::MissingInheritedToolVisibilityWitnesses)
        ));
        assert_eq!(
            owner.visibility_state().unwrap(),
            SessionToolVisibilityState::default(),
            "failed name-only inherited restore must leave owner visibility unchanged"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_builder_restores_canonical_inherited_visibility_state() {
        let client = Arc::new(MockClient);
        let secret_tool = test_tool_with_provenance("secret", "secret");
        let tools = Arc::new(StaticTools::new(vec![Arc::clone(&secret_tool)].into()));
        let store = Arc::new(MockStore);
        let inherited_filter = ToolFilter::Deny(["secret".to_string()].into_iter().collect());
        let secret_witness = crate::ToolVisibilityWitness {
            last_seen_provenance: secret_tool.provenance.clone(),
        };
        let mut session = Session::new();
        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(
                    SessionToolVisibilityState {
                        inherited_base_filter: inherited_filter.clone(),
                        filter_witnesses: [(crate::ToolName::from("secret"), secret_witness)]
                            .into_iter()
                            .collect(),
                        ..Default::default()
                    },
                ),
            )
            .expect("visibility state should serialize");
        let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
        let result = AgentBuilder::new()
            .resume_session(session)
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .build_inner(client, tools, store)
            .await;

        assert!(result.is_ok());
        assert_eq!(
            owner.visibility_state().unwrap().inherited_base_filter,
            inherited_filter,
            "canonical inherited metadata should restore through the visibility owner"
        );
    }

    /// A ceiling handed to a resumed session narrows its durable inherited
    /// ceiling: a broader new parent snapshot never replaces it.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn resumed_builder_narrows_the_durable_inherited_ceiling_with_a_handoff() {
        let client = Arc::new(MockClient);
        let kept = test_tool_with_provenance("kept", "kept");
        let extra = test_tool_with_provenance("extra", "extra");
        let tools = Arc::new(StaticTools::new(
            vec![Arc::clone(&kept), Arc::clone(&extra)].into(),
        ));
        let store = Arc::new(MockStore);
        let witness = |tool: &Arc<ToolDef>| {
            (
                tool.name.clone(),
                crate::ToolVisibilityWitness {
                    last_seen_provenance: tool.provenance.clone(),
                },
            )
        };
        let durable = ToolFilter::Allow(["kept".to_string()].into_iter().collect());
        let mut session = Session::new();
        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(
                    SessionToolVisibilityState {
                        inherited_base_filter: durable.clone(),
                        filter_witnesses: [witness(&kept)].into_iter().collect(),
                        ..Default::default()
                    },
                ),
            )
            .expect("visibility state should serialize");
        let broader = InheritedToolVisibilityAuthority::from_generated_composition_authority(
            ToolFilter::Allow(
                ["kept".to_string(), "extra".to_string()]
                    .into_iter()
                    .collect(),
            ),
            [witness(&kept), witness(&extra)].into_iter().collect(),
        );
        let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
        let result = AgentBuilder::new()
            .resume_session(session)
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .with_initial_tool_visibility_state(broader)
            .build_inner(client, tools, store)
            .await;

        assert!(result.is_ok());
        assert_eq!(
            owner.visibility_state().unwrap().inherited_base_filter,
            durable,
            "the durable ceiling holds against a broader handoff"
        );
    }

    /// A conflicting handoff cannot reinterpret a retained identity or
    /// discard unrelated inherited tools that are still permitted.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn resumed_builder_keeps_a_retained_witness_against_a_conflicting_handoff() {
        for include_sibling in [false, true] {
            let client = Arc::new(MockClient);
            let retained = test_tool_with_provenance("kept", "original-source");
            let sibling = test_tool_with_provenance("sibling", "sibling-source");
            let witness = |tool: &Arc<ToolDef>| crate::ToolVisibilityWitness {
                last_seen_provenance: tool.provenance.clone(),
            };
            let retained_witness = witness(&retained);
            let mut mounted = vec![Arc::clone(&retained)];
            let mut names: crate::types::ToolNameSet = ["kept".to_string()].into_iter().collect();
            let mut retained_witnesses = std::collections::BTreeMap::from([(
                retained.name.clone(),
                retained_witness.clone(),
            )]);
            if include_sibling {
                mounted.push(Arc::clone(&sibling));
                names.insert("sibling".to_string());
                retained_witnesses.insert(sibling.name.clone(), witness(&sibling));
            }
            let tools = Arc::new(StaticTools::new(mounted.into()));
            let store = Arc::new(MockStore);
            let mut incoming_witnesses = retained_witnesses.clone();
            let mut session = Session::new();
            session
                .set_tool_visibility_state(
                    AuthorizedSessionToolVisibilityState::from_generated_authority(
                        SessionToolVisibilityState {
                            inherited_base_filter: ToolFilter::Allow(names.clone()),
                            filter_witnesses: retained_witnesses,
                            ..Default::default()
                        },
                    ),
                )
                .expect("visibility state should serialize");
            let other_identity = test_tool_with_provenance("kept", "another-source");
            incoming_witnesses.insert(other_identity.name.clone(), witness(&other_identity));
            let conflicting =
                InheritedToolVisibilityAuthority::from_generated_composition_authority(
                    ToolFilter::Allow(names),
                    incoming_witnesses,
                );
            let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
            let result = AgentBuilder::new()
                .resume_session(session)
                .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
                .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
                .with_initial_tool_visibility_state(conflicting)
                .build_inner(client, tools, store)
                .await;

            let agent = match result {
                Ok(agent) => agent,
                Err(error) => {
                    panic!("the resume builds (include_sibling={include_sibling}): {error:?}");
                }
            };
            let state = owner.visibility_state().unwrap();
            assert_eq!(
                state.filter_witnesses.get("kept"),
                Some(&retained_witness),
                "the retained identity is never overwritten"
            );
            let expected_names: crate::types::ToolNameSet = if include_sibling {
                ["sibling".to_string()].into_iter().collect()
            } else {
                crate::types::ToolNameSet::new()
            };
            assert_eq!(
                state.inherited_base_filter,
                ToolFilter::Allow(expected_names.clone()),
                "only the conflicting name is removed from the inherited ceiling"
            );
            let visible = agent
                .tool_scope
                .visible_tools_result()
                .expect("restored visibility should be readable");
            let visible_names: crate::types::ToolNameSet =
                visible.iter().map(|tool| tool.name.clone()).collect();
            assert_eq!(
                visible_names, expected_names,
                "a conflicting handoff leaves a permitted sibling visible"
            );
        }
    }

    /// A ceiling name whose source is still connecting keeps the parent's
    /// witnessed identity. A same-name tool of another source that arrives
    /// first stays hidden at every later boundary while the rest of the
    /// ceiling stays usable, and the witnessed tool lists once a projection
    /// from its own source arrives.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_pending_ceiling_name_stays_hidden_from_a_same_name_tool_of_another_source() {
        let client = Arc::new(MockClient);
        let kept = test_tool_with_provenance("kept", "kept-source");
        let witnessed = test_tool_with_provenance("echo", "parent-source");
        let other_source = test_tool_with_provenance("echo", "other-source");
        // The child mounts `kept`; the source of `echo` is still connecting.
        let tools = Arc::new(StaticTools::new(vec![Arc::clone(&kept)].into()));
        let store = Arc::new(MockStore);
        let witness = |tool: &Arc<ToolDef>| crate::ToolVisibilityWitness {
            last_seen_provenance: tool.provenance.clone(),
        };
        let ceiling = InheritedToolVisibilityAuthority::from_generated_composition_authority(
            ToolFilter::Allow(
                ["kept".to_string(), "echo".to_string()]
                    .into_iter()
                    .collect(),
            ),
            [
                (kept.name.clone(), witness(&kept)),
                (witnessed.name.clone(), witness(&witnessed)),
            ]
            .into_iter()
            .collect(),
        );
        let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
        let agent = AgentBuilder::new()
            .resume_session(Session::new())
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .with_initial_tool_visibility_state(ceiling)
            .build_inner(client, tools, store)
            .await
            .expect("the child builds while a ceiling source is pending");
        let names = |list: &[&str]| -> BTreeSet<crate::types::ToolName> {
            list.iter()
                .map(|name| crate::types::ToolName::from(*name))
                .collect()
        };

        assert_eq!(
            owner
                .visibility_state()
                .unwrap()
                .filter_witnesses
                .get("echo"),
            Some(&witness(&witnessed)),
            "the ceiling keeps the parent's witnessed identity while its source is pending"
        );
        assert_eq!(
            agent.tool_scope.visible_tool_names().unwrap(),
            names(&["kept"])
        );

        for boundary in 1..=2 {
            agent
                .tool_scope
                .apply_staged(vec![Arc::clone(&kept), Arc::clone(&other_source)].into())
                .unwrap_or_else(|err| {
                    panic!(
                        "boundary {boundary} with a same-name tool of another source applies: {err}"
                    )
                });
            assert_eq!(
                agent.tool_scope.visible_tool_names().unwrap(),
                names(&["kept"]),
                "boundary {boundary}: the other source's tool stays hidden and the rest of \
                 the ceiling stays usable"
            );
        }

        agent
            .tool_scope
            .apply_staged(vec![Arc::clone(&kept), Arc::clone(&witnessed)].into())
            .expect("the witnessed source's projection arrives at a boundary");
        assert_eq!(
            agent.tool_scope.visible_tool_names().unwrap(),
            names(&["echo", "kept"]),
            "the witnessed tool lists once a projection from its own source arrives"
        );
    }

    /// A build on a generated owner that an earlier build of the session
    /// left in place, as a runtime registration that outlived its session's
    /// task holds it, is not refused for a tool the session loaded from the
    /// catalog. The earlier build loaded `echo` while it waited behind the
    /// catalog; this build mounts no tool of that name. The owner keeps the
    /// load, and the tool is offered again once a boundary mounts it.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_build_on_a_kept_owner_is_not_refused_for_a_tool_the_session_loaded() {
        let kept = test_tool_with_provenance("kept", "kept-source");
        let loaded = test_tool_with_provenance("echo", "echo-source");
        let owner = Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
        let names = |list: &[&str]| -> BTreeSet<crate::types::ToolName> {
            list.iter()
                .map(|name| crate::types::ToolName::from(*name))
                .collect()
        };
        {
            let earlier: Arc<[Arc<ToolDef>]> = vec![Arc::clone(&kept), Arc::clone(&loaded)].into();
            let scope = crate::tool_scope::ToolScope::new_with_visibility_owner(
                Arc::clone(&earlier),
                std::collections::HashSet::new(),
                [loaded.name.clone()].into_iter().collect(),
                generated_visibility_owner_from(owner.clone()),
            )
            .expect("the earlier build installs its catalogs");
            scope
                .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                    "echo",
                    crate::ToolVisibilityWitness {
                        last_seen_provenance: loaded.provenance.clone(),
                    },
                )])
                .expect("the load is accepted");
            scope
                .apply_staged(earlier)
                .expect("the boundary applies the load");
        }
        assert_eq!(
            owner
                .visibility_state()
                .unwrap()
                .active_requested_deferred_names,
            names(&["echo"]),
            "the kept owner holds the load"
        );
        // The session stored what its owner holds, as a persisted session
        // does, so this build runs its first step and then the restore of
        // that state.
        let mut session = Session::new();
        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(
                    owner.visibility_state().unwrap(),
                ),
            )
            .expect("visibility state should serialize");

        let agent = AgentBuilder::new()
            .resume_session(session)
            .with_epoch_cursor_state(Arc::new(crate::runtime_epoch::EpochCursorState::new()))
            .with_runtime_test_visibility_owner(generated_visibility_owner_from(owner.clone()))
            .build_inner(
                Arc::new(MockClient),
                Arc::new(StaticTools::new(vec![Arc::clone(&kept)].into())),
                Arc::new(MockStore),
            )
            .await
            .expect("the build on the kept owner is not refused for the loaded name");

        assert_eq!(
            agent.tool_scope.visible_tool_names().unwrap(),
            names(&["kept"]),
            "a name no tool of the build carries is not offered"
        );
        assert_eq!(
            owner
                .visibility_state()
                .unwrap()
                .active_requested_deferred_names,
            names(&["echo"]),
            "the owner still holds the load"
        );

        let current = agent.tool_scope.visibility_state().unwrap();
        agent
            .tool_scope
            .apply_staged_projection(
                vec![Arc::clone(&kept), Arc::clone(&loaded)].into(),
                std::collections::HashSet::new(),
                [loaded.name.clone()].into_iter().collect(),
                &current,
            )
            .expect("the boundary that mounts the tool applies");
        assert_eq!(
            agent.tool_scope.visible_tool_names().unwrap(),
            names(&["echo", "kept"]),
            "the load still stands once the tool is mounted again"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_builder_does_not_seed_execution_kind() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let agent = AgentBuilder::new()
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .require_runtime_execution_kind_stamp()
            .build_standalone(client, tools, store)
            .await;

        assert_eq!(agent.runtime_execution_kind, None);
        assert!(agent.runtime_execution_kind_required);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_run_rejects_missing_execution_kind() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let mut agent = AgentBuilder::new()
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .require_runtime_execution_kind_stamp()
            .build_standalone(client, tools, store)
            .await;

        let err = agent
            .run("hello".to_string().into())
            .await
            .expect_err("runtime-backed runs must be stamped before execution");

        assert!(
            err.to_string().contains("runtime_execution_kind not set"),
            "unexpected error: {err}"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_run_pending_rejects_missing_execution_kind() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("resume me".to_string())));

        let mut agent = AgentBuilder::new()
            .resume_session(session)
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .require_runtime_execution_kind_stamp()
            .build_standalone(client, tools, store)
            .await;

        let err = agent
            .run_pending()
            .await
            .expect_err("runtime-backed pending runs must be stamped before execution");

        assert!(
            err.to_string().contains("runtime_execution_kind not set"),
            "unexpected error: {err}"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_run_consumes_execution_kind_stamp() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let mut agent = AgentBuilder::new()
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .require_runtime_execution_kind_stamp()
            .build_standalone(client, tools, store)
            .await;
        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));

        agent
            .run("hello".to_string().into())
            .await
            .expect("stamped runtime-backed run should succeed");

        let err = agent
            .run("raw follow-up".to_string().into())
            .await
            .expect_err("runtime-backed follow-up run must require a fresh stamp");

        assert!(
            err.to_string().contains("runtime_execution_kind not set"),
            "unexpected error: {err}"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn dropped_run_cancel_observes_generated_terminal_without_erasing_identity() {
        use crate::TurnStateHandle;
        use crate::turn_execution_authority::{
            ContentShape, TurnPhase, TurnPrimitiveKind, TurnTerminalOutcome,
        };

        let handle = Arc::new(crate::agent::test_turn_state_handle::TestTurnStateHandle::new());
        let mut agent = AgentBuilder::new()
            .with_turn_state_handle(handle.clone())
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .build_standalone(
                Arc::new(MockClient),
                Arc::new(MockTools),
                Arc::new(MockStore),
            )
            .await;
        let run_id = crate::lifecycle::RunId::new();
        handle
            .start_conversation_run(
                run_id.clone(),
                TurnPrimitiveKind::ConversationTurn,
                ContentShape::Conversation,
                false,
                false,
                0,
            )
            .unwrap();
        handle.primitive_applied(run_id.clone()).unwrap();

        agent.cancel();

        let terminal = handle.snapshot();
        assert_eq!(terminal.turn_phase, TurnPhase::Cancelled);
        assert_eq!(terminal.terminal_run_id, Some(run_id));
        assert_eq!(
            terminal.terminal_outcome,
            Some(TurnTerminalOutcome::Cancelled)
        );
        assert!(terminal.active_run_id.is_none());
        agent.cancel();
        assert_eq!(handle.snapshot(), terminal);

        let resumed = agent
            .run("continue after direct cancellation".to_string().into())
            .await
            .expect("the direct core builder can run again after cancellation");
        assert_eq!(resumed.text, "Done");
        let completed = handle.snapshot();
        assert_eq!(completed.turn_phase, TurnPhase::Completed);
        assert_eq!(
            completed.terminal_outcome,
            Some(TurnTerminalOutcome::Completed)
        );
        assert_ne!(completed.terminal_run_id, terminal.terminal_run_id);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn stamped_dropped_run_cancel_observes_generated_terminal_and_returns_run_failed() {
        use crate::TurnStateHandle;
        use crate::event::{AgentErrorClass, AgentEvent};
        use crate::turn_execution_authority::{
            ContentShape, TurnPhase, TurnPrimitiveKind, TurnTerminalOutcome,
        };

        // Every SessionOwned runtime build requires the execution-kind stamp.
        // The dropped-run cancel must apply its generated cancel inputs while
        // the dropped run's stamp is still in place, then consume it.
        let handle = Arc::new(crate::agent::test_turn_state_handle::TestTurnStateHandle::new());
        let mut agent = AgentBuilder::new()
            .with_turn_state_handle(handle.clone())
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .require_runtime_execution_kind_stamp()
            .build_standalone(
                Arc::new(MockClient),
                Arc::new(MockTools),
                Arc::new(MockStore),
            )
            .await;
        let run_id = crate::lifecycle::RunId::new();
        handle
            .start_conversation_run(
                run_id.clone(),
                TurnPrimitiveKind::ConversationTurn,
                ContentShape::Conversation,
                false,
                false,
                0,
            )
            .unwrap();
        handle.primitive_applied(run_id.clone()).unwrap();
        // The state a hard interrupt leaves behind: the run was stamped and
        // started, then its future was dropped mid-flight.
        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));
        agent.runtime_started_run_id = Some(run_id.clone());

        let terminal_event = agent.cancel_dropped_run();

        let terminal = handle.snapshot();
        assert_eq!(terminal.turn_phase, TurnPhase::Cancelled);
        assert_eq!(terminal.terminal_run_id, Some(run_id.clone()));
        assert_eq!(
            terminal.terminal_outcome,
            Some(TurnTerminalOutcome::Cancelled)
        );
        assert!(terminal.active_run_id.is_none());
        match terminal_event {
            Some(AgentEvent::RunFailed {
                identity,
                error_report,
                ..
            }) => {
                assert_eq!(error_report.class, AgentErrorClass::Cancelled);
                assert_eq!(identity.run_id, Some(run_id));
            }
            other => panic!("expected the dropped run's RunFailed terminal, got {other:?}"),
        }

        // The stamp and run identity are consumed: a second cancel has no run
        // to terminate and publishes nothing, and a raw follow-up run needs a
        // fresh stamp.
        assert!(agent.cancel_dropped_run().is_none());
        assert_eq!(handle.snapshot(), terminal);
        let error = agent
            .run("unstamped follow-up".to_string().into())
            .await
            .expect_err("dropped-run cancellation must consume the execution stamp");
        assert!(error.to_string().contains("runtime_execution_kind not set"));
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn dropped_run_cancel_without_started_run_publishes_no_terminal() {
        let handle = Arc::new(crate::agent::test_turn_state_handle::TestTurnStateHandle::new());
        let mut agent = AgentBuilder::new()
            .with_turn_state_handle(handle)
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .build_standalone(
                Arc::new(MockClient),
                Arc::new(MockTools),
                Arc::new(MockStore),
            )
            .await;
        assert!(agent.cancel_dropped_run().is_none());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn direct_test_builder_without_turn_authority_keeps_best_effort_cancel_contract() {
        let mut agent = AgentBuilder::new()
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .require_runtime_execution_kind_stamp()
            .build_standalone(
                Arc::new(MockClient),
                Arc::new(MockTools),
                Arc::new(MockStore),
            )
            .await;
        assert!(agent.turn_state_handle().is_none());

        // This construction escape hatch is test-only; no fallback machine
        // should be invented when the fixture deliberately omits authority.
        agent
            .execute_turn_terminal_effect(
                &crate::turn_execution_authority::TurnExecutionEffect::RunCompleted {
                    run_id: crate::lifecycle::RunId::new(),
                },
            )
            .expect("the absent-handle terminal callback remains a no-op");
        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));
        agent.cancel();
        assert!(agent.turn_state_handle().is_none());
        let error = agent
            .run("unstamped follow-up".to_string().into())
            .await
            .expect_err("best-effort cancellation must still consume the execution stamp");
        assert!(error.to_string().contains("runtime_execution_kind not set"));
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn runtime_backed_cancel_consumes_execution_kind_stamp() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let mut agent = AgentBuilder::new()
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .with_runtime_test_visibility_owner(explicit_test_visibility_owner())
            .require_runtime_execution_kind_stamp()
            .build_standalone(client, tools, store)
            .await;
        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));

        agent.cancel();

        let err = agent
            .run("raw follow-up".to_string().into())
            .await
            .expect_err("runtime-backed follow-up run must require a fresh stamp after cancel");

        assert!(
            err.to_string().contains("runtime_execution_kind not set"),
            "unexpected error: {err}"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_builder_event_tap_receives_turn_started_without_primary_event_tx() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let tap = crate::event_tap::new_event_tap();
        let (tap_tx, mut tap_rx) = mpsc::channel(128);
        {
            let mut guard = tap.lock();
            *guard = Some(EventTapState {
                tx: tap_tx,
                truncated: AtomicBool::new(false),
            });
        }

        let mut agent = AgentBuilder::new()
            .with_turn_state_handle(Arc::new(
                crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
            ))
            .with_event_tap(tap)
            .build_standalone(client, tools, store)
            .await;
        agent.set_runtime_execution_kind(Some(crate::lifecycle::RuntimeExecutionKind::ContentTurn));

        let result = agent.run("hello".to_string().into()).await;
        assert!(result.is_ok());

        let mut saw_turn_started = false;
        while let Ok(event) = tap_rx.try_recv() {
            if matches!(event, AgentEvent::TurnStarted { .. }) {
                saw_turn_started = true;
                break;
            }
        }
        assert!(
            saw_turn_started,
            "tap should receive TurnStarted even without primary event channel"
        );
    }

    /// Regression: agent builder must not treat the feed watermark as cursor
    /// authority when generated ops-lifecycle authority is absent.
    #[tokio::test]
    async fn test_builder_does_not_seed_applied_cursor_from_feed_without_ops_authority() {
        use crate::completion_feed::tests::MockCompletionFeed;

        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        // Feed already has activity at watermark 42.
        let feed = Arc::new(MockCompletionFeed::with_watermark(42));

        let agent = AgentBuilder::new()
            .with_completion_feed(feed)
            .build_standalone(client, tools, store)
            .await;

        assert_eq!(
            agent.applied_cursor, 0,
            "feed watermark must not seed cursor truth without generated ops authority"
        );
    }

    /// Regression: without a feed, applied_cursor must be 0.
    #[tokio::test]
    async fn test_builder_applied_cursor_zero_without_feed() {
        let client = Arc::new(MockClient);
        let tools = Arc::new(MockTools);
        let store = Arc::new(MockStore);

        let agent = AgentBuilder::new()
            .build_standalone(client, tools, store)
            .await;

        assert_eq!(agent.applied_cursor, 0);
    }
}
