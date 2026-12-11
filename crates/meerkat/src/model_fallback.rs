use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use meerkat_core::config::ModelFallbackPolicy;
use meerkat_core::error::{AgentError, LlmFailureReason};
use meerkat_core::lifecycle::run_primitive::ProviderParamsOverride;
use meerkat_core::model_fallback::{
    ModelFallbackRequest, ModelFallbackSkipReason, admit_model_fallback, model_fallback_trigger,
};
use meerkat_core::schema::{CompiledSchema, SchemaError};
use meerkat_core::{
    AgentLlmClient, AgentLlmFallbackSkippedTarget, AgentLlmFallbackSwitch, LlmStreamResult,
    Provider, SessionLlmIdentity, SessionLlmRequestPolicy, ToolDef,
};

pub struct ModelFallbackCandidate {
    pub identity: SessionLlmIdentity,
    pub request_policy: SessionLlmRequestPolicy,
    pub client: Arc<dyn AgentLlmClient>,
    pub target_profile: meerkat_core::ModelProfileWitness,
}

pub struct ModelFallbackClient {
    candidates: Vec<ModelFallbackCandidate>,
    active: AtomicUsize,
    policy: ModelFallbackPolicy,
    unavailable: Vec<AgentLlmFallbackSkippedTarget>,
    auth_lease: Option<meerkat_core::handles::GeneratedAuthLeaseHandle>,
}

/// The provider-tag knobs a caller explicitly asked for: `params`' tag with
/// the build-derived request defaults of each tag in `defaults`
/// (prompt-cache policy, native tool bodies), web search and structured
/// output cleared. Web search is judged by tool parity and structured output
/// by schema compilation, so neither is a tag requirement here. `None` when
/// nothing is left.
fn provider_tag_requirements(
    params: &ProviderParamsOverride,
    defaults: &[Option<&meerkat_core::lifecycle::run_primitive::ProviderTag>],
) -> Option<meerkat_core::lifecycle::run_primitive::ProviderTag> {
    use meerkat_core::lifecycle::run_primitive::ProviderTag;
    let mut remaining = params.clone();
    remaining.clear_web_search();
    let mut tag = remaining.provider_tag?;
    for defaults in defaults.iter().flatten() {
        tag.clear_matching_defaults(defaults);
    }
    let has_requirements = match &mut tag {
        ProviderTag::Anthropic(tag) => {
            tag.structured_output = None;
            *tag != Default::default()
        }
        ProviderTag::OpenAi(tag) => {
            tag.structured_output = None;
            *tag != Default::default()
        }
        ProviderTag::Gemini(tag) => {
            tag.structured_output = None;
            *tag != Default::default()
        }
        ProviderTag::Unknown { .. } => true,
    };
    has_requirements.then_some(tag)
}

/// Whether a projected provider error is the typed tool-choice refusal
/// (`LlmError::ToolChoiceUnsupported`, projected with its details class).
fn is_tool_choice_refusal(error: &meerkat_core::error::LlmProviderError) -> bool {
    error
        .details
        .get("class")
        .and_then(serde_json::Value::as_str)
        == Some(meerkat_llm_core::TOOL_CHOICE_UNSUPPORTED_DETAILS_CLASS)
}

/// Whether `target` keeps every requirement the caller placed on the failed
/// request.
///
/// `request.provider_params` is the effective per-request value: explicit
/// params with build-derived request defaults merged in, and `target`
/// likewise carries the target's own. Those defaults describe how each
/// provider lowers a request, not what the caller asked for (the OpenAI
/// prompt-cache key even names the model), so they are cleared before the
/// provider tags are compared.
///
/// The request's defaults are the source candidate's on the failed request,
/// and the target's own on the request the agent loop rebuilds for the
/// target and has judged once more before the commit. A field of the request
/// that equals either is therefore no requirement of the caller: the
/// source's default is not the caller's, and a default of the target that
/// the target's request still carries is a value the target sends in any
/// case. A default the target's own params override is not such a value: a
/// field of the request that equals it stays a requirement, which the
/// target does not keep.
fn preserves_request_requirements(
    request: &ModelFallbackRequest<'_>,
    source_defaults: Option<&meerkat_core::lifecycle::run_primitive::ProviderTag>,
    target: &ProviderParamsOverride,
    target_defaults: Option<&meerkat_core::lifecycle::run_primitive::ProviderTag>,
) -> bool {
    let Some(source) = request.provider_params else {
        return true;
    };
    if source
        .temperature
        .is_some_and(|value| Some(value) != target.temperature.or(request.temperature))
        || source
            .top_p
            .is_some_and(|value| Some(value) != target.top_p)
        || source.max_output_tokens.unwrap_or(request.max_tokens)
            != target.max_output_tokens.unwrap_or(request.max_tokens)
        || source
            .reasoning
            .is_some_and(|value| Some(value) != target.reasoning)
        || source
            .thinking_budget_tokens
            .is_some_and(|value| Some(value) != target.thinking_budget_tokens)
    {
        return false;
    }
    if request.output_schema.is_none()
        && let Some(schema) = meerkat_core::model_fallback::structured_output(source)
        && Some(schema) != meerkat_core::model_fallback::structured_output(target)
    {
        return false;
    }
    // The target's defaults that its request still carries: its defaults
    // without the ones its own params override (`target` is what it sends,
    // its params with its defaults merged in).
    let carried_target_defaults = target_defaults.map(|defaults| {
        let mut overridden = defaults.clone();
        if let Some(sent) = target.provider_tag.as_ref() {
            overridden.clear_matching_defaults(sent);
        }
        let mut carried = defaults.clone();
        carried.clear_matching_defaults(&overridden);
        carried
    });
    match provider_tag_requirements(source, &[source_defaults, carried_target_defaults.as_ref()]) {
        None => true,
        Some(required) => {
            provider_tag_requirements(target, &[target_defaults]).as_ref() == Some(&required)
        }
    }
}

/// `params`, a fallback target's effective params, as the target's client
/// is handed them for a request: the session's reasoning effort level they
/// carry, resolved strictly for the route that client observes now and the
/// model's catalog row. A copy that carries no provider tag takes the tag
/// the target's client applies by default first, so the level is judged,
/// and the probe built, on what that client sends. `Ok(None)` when the
/// params carry no level (nothing is judged); `Err` when the route refuses
/// the level (unsupported, unknown, unavailable, or in conflict with the
/// target's own params or its client's default tag).
fn resolved_for_target(
    target: &ModelFallbackCandidate,
    params: &ProviderParamsOverride,
) -> Result<Option<ProviderParamsOverride>, Box<meerkat_core::ReasoningEffortRefusal>> {
    let Some(level) = params.reasoning_effort else {
        return Ok(None);
    };
    let mut resolved = params.clone();
    resolved.reasoning_effort = None;
    if resolved.provider_tag.is_none() {
        resolved.provider_tag = target.client.default_provider_tag();
    }
    let mut resolved = Some(resolved);
    let observation = target.client.reasoning_route();
    meerkat_core::resolve_reasoning_effort(
        meerkat_core::ReasoningResolveInput::new(
            level,
            target.identity.provider,
            &target.identity.model,
            observation.as_ref(),
            target.target_profile.catalog_capabilities(),
            meerkat_core::ReasoningEffortDecidedBy::Request,
        ),
        &mut resolved,
        meerkat_core::ReasoningResolveMode::Strict,
    )
    .map_err(Box::new)?;
    Ok(resolved)
}

impl ModelFallbackClient {
    pub fn new(
        candidates: Vec<ModelFallbackCandidate>,
        policy: ModelFallbackPolicy,
        unavailable: Vec<AgentLlmFallbackSkippedTarget>,
        auth_lease: Option<meerkat_core::handles::GeneratedAuthLeaseHandle>,
    ) -> Option<Self> {
        (!candidates.is_empty() && (candidates.len() > 1 || !unavailable.is_empty())).then_some(
            Self {
                candidates,
                active: AtomicUsize::new(0),
                policy,
                unavailable,
                auth_lease,
            },
        )
    }

    fn active_index(&self) -> usize {
        self.active
            .load(Ordering::SeqCst)
            .min(self.candidates.len().saturating_sub(1))
    }

    fn candidate_index(&self, identity: &SessionLlmIdentity) -> Option<usize> {
        self.candidates.iter().position(|candidate| {
            candidate.identity.model == identity.model
                && candidate.identity.provider == identity.provider
                && candidate.identity.self_hosted_server_id == identity.self_hosted_server_id
                && candidate.identity.provider_params == identity.provider_params
                && candidate.identity.auth_binding == identity.auth_binding
        })
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentLlmClient for ModelFallbackClient {
    fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
        // Sample once; a concurrent switch does not retarget this call.
        let client = Arc::clone(&self.candidates[self.active_index()].client);
        client.on_reasoning_effort_unavailable()
    }

    async fn refresh_reasoning_effort_source(&self) {
        // Sample once; a concurrent switch does not retarget this call.
        let client = Arc::clone(&self.candidates[self.active_index()].client);
        client.refresh_reasoning_effort_source().await;
    }

    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        self.candidates[self.active_index()]
            .client
            .controller_model_selection()
    }

    /// The route of the candidate this client is serving: a fallback moves
    /// the answer to the target's route with it.
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        self.candidates[self.active_index()]
            .client
            .reasoning_route()
    }

    /// The default tag of the candidate this client is serving: a fallback
    /// moves the answer to the target's client with it.
    fn default_provider_tag(&self) -> Option<meerkat_core::lifecycle::run_primitive::ProviderTag> {
        self.candidates[self.active_index()]
            .client
            .default_provider_tag()
    }

    fn pin_controller(self: Arc<Self>) -> Option<meerkat_core::ControllerModelClient> {
        // Read the existing selector exactly once and retain the selected
        // child. Later fallback changes cannot retarget the admitted pin.
        Arc::clone(&self.candidates[self.active_index()].client).pin_controller()
    }

    async fn stream_response_authorized(
        &self,
        messages: &[meerkat_core::Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
        authorization: Option<meerkat_core::LlmRequestAuthorization>,
    ) -> Result<LlmStreamResult, AgentError> {
        self.candidates[self.active_index()]
            .client
            .stream_response_authorized(
                messages,
                tools,
                max_tokens,
                temperature,
                provider_params,
                authorization,
            )
            .await
    }

    async fn stream_response_authorized_counted(
        &self,
        messages: &[meerkat_core::Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
        authorization: Option<meerkat_core::LlmRequestAuthorization>,
        counter: &meerkat_core::ModelRequestCounter,
    ) -> Result<LlmStreamResult, AgentError> {
        self.candidates[self.active_index()]
            .client
            .stream_response_authorized_counted(
                messages,
                tools,
                max_tokens,
                temperature,
                provider_params,
                authorization,
                counter,
            )
            .await
    }

    fn prepare_request_attempt_authorized(
        self: Arc<Self>,
        messages: Arc<Vec<meerkat_core::Message>>,
        tools: Arc<[Arc<ToolDef>]>,
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<ProviderParamsOverride>,
        authorization: Option<meerkat_core::LlmRequestAuthorization>,
    ) -> Result<Arc<dyn meerkat_core::AgentLlmRequestAttempt>, AgentError> {
        // Authorization refusal never advances the failure fallback policy.
        // The admitted controller/alternative owner selects any other route.
        let client = Arc::clone(&self.candidates[self.active_index()].client);
        client.prepare_request_attempt_authorized(
            messages,
            tools,
            max_tokens,
            temperature,
            provider_params,
            authorization,
        )
    }

    fn prepare_request_attempt(
        self: Arc<Self>,
        messages: Arc<Vec<meerkat_core::Message>>,
        tools: Arc<[Arc<ToolDef>]>,
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<ProviderParamsOverride>,
    ) -> Result<Arc<dyn meerkat_core::AgentLlmRequestAttempt>, AgentError> {
        let client = Arc::clone(&self.candidates[self.active_index()].client);
        client.prepare_request_attempt(messages, tools, max_tokens, temperature, provider_params)
    }

    async fn stream_response(
        &self,
        messages: &[meerkat_core::Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        let candidate = &self.candidates[self.active_index()];
        candidate
            .client
            .stream_response(messages, tools, max_tokens, temperature, provider_params)
            .await
    }

    fn request_pressure(
        &self,
        messages: &[meerkat_core::Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, AgentError> {
        self.candidates[self.active_index()]
            .client
            .request_pressure(messages, tools, max_tokens, temperature, provider_params)
    }

    fn target_cache_lowering_capabilities(
        &self,
        issuer: &meerkat_core::TargetCacheLoweringIssuer,
        messages: &[meerkat_core::Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<Vec<meerkat_core::TargetCacheLoweringCapability>, AgentError> {
        self.candidates[self.active_index()]
            .client
            .target_cache_lowering_capabilities(
                issuer,
                messages,
                tools,
                max_tokens,
                temperature,
                provider_params,
            )
    }

    fn request_attempt_authority(&self) -> meerkat_core::RequestAttemptAuthority {
        self.candidates[self.active_index()]
            .client
            .request_attempt_authority()
    }

    fn provider(&self) -> Provider {
        self.candidates[self.active_index()].identity.provider
    }

    fn model(&self) -> &str {
        &self.candidates[self.active_index()].identity.model
    }

    fn fork_noncommitting_live_bridge(&self) -> Result<Arc<dyn AgentLlmClient>, AgentError> {
        // The bridge is bound to the member's exact currently active model.
        // It receives no model-routing authority, so carrying inactive
        // fallback candidates would only create a second mutable selection
        // plane beside the ordinary member.
        self.candidates[self.active_index()]
            .client
            .fork_noncommitting_live_bridge()
    }

    fn prepare_model_fallback(
        &self,
        failure: &AgentError,
        request: &ModelFallbackRequest<'_>,
    ) -> Result<AgentLlmFallbackSwitch, Vec<AgentLlmFallbackSkippedTarget>> {
        if request.attempt < self.policy.trigger_after_attempts
            || !model_fallback_trigger(failure)
                .is_some_and(|trigger| self.policy.triggers.contains(&trigger))
        {
            return Err(Vec::new());
        }
        let current_idx = self.active_index();
        let current = &self.candidates[current_idx];
        let mut skipped_targets = self.unavailable.clone();

        for next_idx in current_idx + 1..self.candidates.len() {
            let next = &self.candidates[next_idx];
            match meerkat_core::model_fallback::fallback_credential_authorized(
                self.auth_lease.as_ref(),
                next.request_policy.credential_identity.as_ref(),
            ) {
                Ok(true) => {}
                result => {
                    let reason = match result {
                        Ok(false) => ModelFallbackSkipReason::AuthUnavailable,
                        _ => ModelFallbackSkipReason::AdmissionUnavailable,
                    };
                    skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                        next.identity.clone(),
                        reason,
                    ));
                    continue;
                }
            }
            // Forecast the actual request before target lowering: an obviously
            // unsafe migration must not even consult the target adapter.
            if let Err(skipped) = admit_model_fallback(
                &current.identity,
                &next.identity,
                &next.target_profile,
                &self.policy,
                request,
                None,
            ) {
                skipped_targets.push(*skipped);
                continue;
            }
            let params = meerkat_core::ProviderParamsCarrier {
                params: next
                    .request_policy
                    .provider_params
                    .clone()
                    .unwrap_or_default(),
                tool_defaults: next.request_policy.provider_tool_defaults.clone(),
            }
            .effective_params();
            let Ok(mut params) = params else {
                skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                    next.identity.clone(),
                    ModelFallbackSkipReason::RequestUnsupported,
                ));
                continue;
            };
            if !preserves_request_requirements(
                request,
                current.request_policy.provider_tool_defaults.as_ref(),
                &params,
                next.request_policy.provider_tool_defaults.as_ref(),
            ) {
                skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                    next.identity.clone(),
                    ModelFallbackSkipReason::RequestUnsupported,
                ));
                continue;
            }
            if let Some(schema) = request.output_schema.or_else(|| {
                request
                    .provider_params
                    .and_then(meerkat_core::model_fallback::structured_output)
            }) {
                let Ok(compiled) = next.client.compile_schema(schema) else {
                    skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                        next.identity.clone(),
                        ModelFallbackSkipReason::ToolParity,
                    ));
                    continue;
                };
                let Ok(schema_value) = meerkat_core::MeerkatSchema::new(compiled.schema) else {
                    skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                        next.identity.clone(),
                        ModelFallbackSkipReason::ToolParity,
                    ));
                    continue;
                };
                let mut schema = schema.clone();
                schema.schema = schema_value;
                params.clear_web_search();
                if !matches!(
                    params.set_structured_output(next.identity.provider, schema),
                    Ok(meerkat_core::lifecycle::run_primitive::StructuredOutputInjection::Injected)
                ) {
                    skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                        next.identity.clone(),
                        ModelFallbackSkipReason::ToolParity,
                    ));
                    continue;
                }
            }
            if self.policy.require_tool_parity
                && request
                    .provider_params
                    .is_some_and(meerkat_core::model_fallback::has_native_search)
                && !meerkat_core::model_fallback::has_native_search(&params)
            {
                skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                    next.identity.clone(),
                    ModelFallbackSkipReason::ToolParity,
                ));
                continue;
            }
            // Probe the target with the failed request's own tool choice, so
            // the target adapter's lowering (the one owner of what each
            // provider and model can honour) refuses a forced choice it
            // cannot serve before any provider call. Stripped again below.
            params.tool_choice = request
                .provider_params
                .and_then(|source| source.tool_choice.clone());
            // A target carries the session's reasoning effort level in its
            // own params. A target whose route refuses it is skipped before
            // any probe or switch: a fallback never changes the effort
            // silently. The probe below is handed the resolved copy, as a
            // request on the target would be; the switch keeps the neutral
            // level, which the attempt and every later turn resolve again on
            // the target's route.
            let Ok(resolved) = resolved_for_target(next, &params) else {
                skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                    next.identity.clone(),
                    ModelFallbackSkipReason::ReasoningEffortUnsupported,
                ));
                continue;
            };
            let probe_params = resolved.as_ref().unwrap_or(&params);
            let pressure = match next.client.request_pressure(
                request.messages,
                request.tools,
                request.max_tokens,
                request.temperature,
                Some(probe_params),
            ) {
                Ok(Some(pressure)) => pressure,
                result => {
                    let reason = match result {
                        Err(AgentError::Llm {
                            reason: LlmFailureReason::AuthError,
                            ..
                        }) => ModelFallbackSkipReason::AuthUnavailable,
                        Err(AgentError::Llm {
                            reason: LlmFailureReason::ProviderError(error),
                            ..
                        }) if is_tool_choice_refusal(&error) => {
                            ModelFallbackSkipReason::ToolChoiceUnsupported
                        }
                        Ok(None) => ModelFallbackSkipReason::AdmissionUnavailable,
                        _ => ModelFallbackSkipReason::RequestUnsupported,
                    };
                    skipped_targets.push(AgentLlmFallbackSkippedTarget::new(
                        next.identity.clone(),
                        reason,
                    ));
                    continue;
                }
            };
            if let Err(skipped) = admit_model_fallback(
                &current.identity,
                &next.identity,
                &next.target_profile,
                &self.policy,
                &ModelFallbackRequest {
                    provider_params: Some(&params),
                    ..*request
                },
                Some(pressure),
            ) {
                skipped_targets.push(*skipped);
                continue;
            }
            // A tool choice is request-local (the agent loop sets it per call
            // from the turn plan); the sticky policy the switch hands on must
            // never carry one into later requests.
            params.tool_choice = None;
            let mut request_policy = next.request_policy.clone();
            request_policy.provider_params = (!params.is_empty()).then_some(params);
            request_policy.provider_tool_defaults = None;
            return Ok(AgentLlmFallbackSwitch {
                policy: self.policy.clone(),
                previous_identity: current.identity.clone(),
                new_identity: next.identity.clone(),
                request_policy,
                target_profile: next.target_profile.clone(),
                skipped_targets,
            });
        }

        Err(skipped_targets)
    }

    fn commit_model_fallback(
        &self,
        previous_identity: &SessionLlmIdentity,
        target_identity: &SessionLlmIdentity,
    ) -> Result<(), AgentError> {
        let current_idx = self.active_index();
        if self.candidates[current_idx].identity != *previous_identity {
            return Err(AgentError::ConfigError(format!(
                "fallback client expected active identity '{}:{}' but found '{}:{}'",
                previous_identity.provider.as_str(),
                previous_identity.model,
                self.candidates[current_idx].identity.provider.as_str(),
                self.candidates[current_idx].identity.model
            )));
        }
        let target_idx = self.candidate_index(target_identity).ok_or_else(|| {
            AgentError::ConfigError(format!(
                "fallback target '{}:{}' is not an exact prebuilt candidate",
                target_identity.provider.as_str(),
                target_identity.model
            ))
        })?;
        self.active
            .compare_exchange(current_idx, target_idx, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|observed| {
                let observed = observed.min(self.candidates.len().saturating_sub(1));
                AgentError::ConfigError(format!(
                    "fallback client active candidate changed concurrently to '{}:{}'",
                    self.candidates[observed].identity.provider.as_str(),
                    self.candidates[observed].identity.model
                ))
            })?;
        Ok(())
    }

    fn active_model_fallback_identity(&self) -> Option<SessionLlmIdentity> {
        Some(self.candidates[self.active_index()].identity.clone())
    }

    fn compile_model_fallback_schema(
        &self,
        target_identity: &SessionLlmIdentity,
        output_schema: &meerkat_core::OutputSchema,
    ) -> Result<CompiledSchema, AgentError> {
        let target_idx = self.candidate_index(target_identity).ok_or_else(|| {
            AgentError::ConfigError(format!(
                "fallback target '{}:{}' is not an exact prebuilt candidate",
                target_identity.provider.as_str(),
                target_identity.model
            ))
        })?;
        self.candidates[target_idx]
            .client
            .compile_schema(output_schema)
            .map_err(|error| {
                AgentError::ConfigError(format!(
                    "fallback target '{}:{}' rejected structured output schema: {error}",
                    target_identity.provider.as_str(),
                    target_identity.model
                ))
            })
    }

    fn begin_stream_output_observation(&self) {
        self.candidates[self.active_index()]
            .client
            .begin_stream_output_observation();
    }

    fn stream_output_observed(&self) -> bool {
        self.candidates[self.active_index()]
            .client
            .stream_output_observed()
    }

    fn stream_activity_count(&self) -> Option<u64> {
        // Without this forwarder the stall watchdog silently disengages on
        // every factory-built agent (fallback wraps the adapter by default).
        self.candidates[self.active_index()]
            .client
            .stream_activity_count()
    }

    fn compile_schema(
        &self,
        output_schema: &meerkat_core::OutputSchema,
    ) -> Result<CompiledSchema, SchemaError> {
        self.candidates[self.active_index()]
            .client
            .compile_schema(output_schema)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::error::{LlmProviderError, LlmProviderErrorKind};
    use meerkat_core::{AssistantBlock, ModelCatalog, StopReason, Usage};
    use tokio::sync::Mutex;

    struct ScriptedClient {
        provider: Provider,
        model: String,
        seen_tools: Arc<Mutex<Vec<Vec<String>>>>,
        pressure_available: bool,
        diagnostic_calls: Arc<std::sync::atomic::AtomicUsize>,
        source_refreshes: Arc<std::sync::atomic::AtomicUsize>,
    }

    /// The route a scripted candidate of `provider` reports: its family's
    /// direct backend, and none for a provider without one.
    fn scripted_route(provider: Provider) -> Option<meerkat_core::ReasoningRouteObservation> {
        use meerkat_core::provider_matrix::{
            AnthropicBackendKind, GoogleBackendKind, OpenAiBackendKind,
        };
        use meerkat_core::{ModelApi, ReasoningBackend};
        let (backend, api) = match provider {
            Provider::OpenAI => (
                ReasoningBackend::OpenAi(OpenAiBackendKind::OpenAiApi),
                ModelApi::Responses,
            ),
            Provider::Anthropic => (
                ReasoningBackend::Anthropic(AnthropicBackendKind::AnthropicApi),
                ModelApi::Messages,
            ),
            Provider::Gemini => (
                ReasoningBackend::Google(GoogleBackendKind::GoogleGenAi),
                ModelApi::GenerateContent,
            ),
            _ => return None,
        };
        Some(meerkat_core::ReasoningRouteObservation {
            backend,
            api,
            account: meerkat_core::AccountLevelStatement::NotApplicable,
            operator_levels: None,
        })
    }

    /// The default tag a scripted candidate of `provider` reports: one that
    /// differs per provider, and none for a provider the rows do not use.
    fn scripted_default_tag(
        provider: Provider,
    ) -> Option<meerkat_core::lifecycle::run_primitive::ProviderTag> {
        use meerkat_core::lifecycle::run_primitive::{OpenAiProviderTag, ProviderTag};
        let seed = match provider {
            Provider::OpenAI => 1,
            Provider::Anthropic => 2,
            _ => return None,
        };
        Some(ProviderTag::OpenAi(OpenAiProviderTag {
            seed: Some(seed),
            ..Default::default()
        }))
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for ScriptedClient {
        fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
            self.diagnostic_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut facts = meerkat_core::ReasoningEffortUnavailable::default();
            facts.cause = Some(meerkat_core::ReasoningEffortCause::from_name(format!(
                "fixture_{}",
                self.model
            )));
            facts.not_before = Some(
                "2020-01-02T03:04:05Z"
                    .parse()
                    .expect("absolute fixture time"),
            );
            facts
        }

        async fn refresh_reasoning_effort_source(&self) {
            self.source_refreshes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }

        fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
            let binding = meerkat_core::AuthBindingRef {
                realm: meerkat_core::RealmId::parse("fixture-realm").unwrap(),
                binding: meerkat_core::BindingId::parse("fixture-binding").unwrap(),
                profile: None,
                origin: meerkat_core::BindingOrigin::Configured,
            };
            Some(meerkat_core::ControllerModelSelection::new(
                SessionLlmIdentity {
                    model: self.model.clone(),
                    provider: self.provider,
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: Some(binding.clone()),
                },
                meerkat_core::AuthCredentialIdentity::Binding(binding),
                "fixture-profile".to_owned(),
                self.provider.as_str().to_owned(),
            ))
        }

        fn pin_controller(self: Arc<Self>) -> Option<meerkat_core::ControllerModelClient> {
            Some(meerkat_core::ControllerModelClient::new(
                self.controller_model_selection()?,
                self,
            ))
        }

        fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
            scripted_route(self.provider)
        }

        fn default_provider_tag(
            &self,
        ) -> Option<meerkat_core::lifecycle::run_primitive::ProviderTag> {
            scripted_default_tag(self.provider)
        }

        fn request_pressure(
            &self,
            _messages: &[meerkat_core::Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&ProviderParamsOverride>,
        ) -> Result<Option<meerkat_core::ProviderRequestPressure>, AgentError> {
            Ok(self.pressure_available.then(|| {
                meerkat_core::ProviderRequestPressure::new(
                    123,
                    meerkat_models::approximate_request_byte_cap(self.provider),
                )
            }))
        }

        async fn stream_response(
            &self,
            _messages: &[meerkat_core::Message],
            tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&ProviderParamsOverride>,
        ) -> Result<LlmStreamResult, AgentError> {
            self.seen_tools.lock().await.push(
                tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect::<Vec<_>>(),
            );
            Ok(LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "ok".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                Usage::default(),
            ))
        }

        fn provider(&self) -> Provider {
            self.provider
        }

        fn model(&self) -> &str {
            &self.model
        }
    }

    fn candidate(
        provider: Provider,
        model: &str,
        context_window: Option<u32>,
        max_output_tokens: Option<u32>,
        seen_tools: Arc<Mutex<Vec<Vec<String>>>>,
    ) -> ModelFallbackCandidate {
        let mut config = meerkat_core::Config::default();
        config.models.custom.insert(
            model.to_string(),
            meerkat_core::config::CustomModelConfig {
                provider,
                display_name: None,
                context_window,
                max_input_tokens: None,
                max_output_tokens,
                vision: Some(false),
                web_search: Some(false),
                call_timeout_secs: None,
            },
        );
        let empty_catalog = ModelCatalog {
            entries: &[],
            capabilities: &[],
            provider_defaults: &[],
            image_generation_models: &[],
            providers: &[],
            default_models: &[],
            image_generation_defaults: &[],
            global_default_model: "",
            provider_priority: &[],
        };
        let target_profile = meerkat_core::ModelRegistry::from_config(&config, empty_catalog)
            .expect("fallback test registry")
            .profile_witness_for_provider(provider, model)
            .expect("registered fallback test profile");
        let identity = SessionLlmIdentity {
            model: model.to_string(),
            provider,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        ModelFallbackCandidate {
            request_policy: SessionLlmRequestPolicy {
                model: model.to_string(),
                credential_identity: None,
                provider_params: None,
                provider_tool_defaults: None,
                provider_native_tools: meerkat_core::ProviderNativeToolPolicy::Inherit,
                operator_instruction_lowering: meerkat_core::InstructionLowering::LeadingPrefixOnly,
            },
            identity,
            client: Arc::new(ScriptedClient {
                provider,
                model: model.to_string(),
                seen_tools,
                pressure_available: true,
                diagnostic_calls: Arc::default(),
                source_refreshes: Arc::default(),
            }),
            target_profile,
        }
    }

    fn retryable_error(provider: Provider) -> AgentError {
        AgentError::llm(
            provider.as_str(),
            LlmFailureReason::ProviderError(LlmProviderError::retryable(
                LlmProviderErrorKind::ServerOverloaded,
                serde_json::json!({"message": "busy"}),
            )),
            "busy",
        )
    }

    fn request(messages: &[meerkat_core::Message]) -> ModelFallbackRequest<'_> {
        ModelFallbackRequest {
            messages,
            tools: &[],
            max_tokens: 1024,
            temperature: None,
            provider_params: None,
            output_schema: None,
            attempt: 3,
        }
    }

    #[tokio::test]
    async fn controller_pin_keeps_original_runnable_child_after_fallback_commit() {
        let primary_seen = Arc::default();
        let target_seen = Arc::default();
        let primary = candidate(
            Provider::OpenAI,
            "primary",
            Some(1_000_000),
            Some(8192),
            Arc::clone(&primary_seen),
        );
        let target = candidate(
            Provider::OpenAI,
            "target",
            Some(1_000_000),
            Some(8192),
            Arc::clone(&target_seen),
        );
        let previous = primary.identity.clone();
        let next = target.identity.clone();
        let client = Arc::new(
            ModelFallbackClient::new(vec![primary, target], Default::default(), Vec::new(), None)
                .unwrap(),
        );
        let pinned = Arc::clone(&client).pin_controller().unwrap();
        assert_eq!(pinned.selection().model(), "primary");
        client.commit_model_fallback(&previous, &next).unwrap();
        assert_eq!(
            client.controller_model_selection().unwrap().model(),
            "target"
        );
        assert_eq!(pinned.client().model(), "primary");
        pinned
            .client()
            .stream_response(&[], &[], 64, None, None)
            .await
            .unwrap();
        assert_eq!(primary_seen.lock().await.len(), 1);
        assert!(target_seen.lock().await.is_empty());
    }

    /// The fallback client reports the route of its active candidate,
    /// before and after a fallback moves it to another target. It answers
    /// with the candidate's own observation and adds nothing to it.
    #[test]
    fn every_adapter_reports_its_route() {
        let mut primary = candidate(
            Provider::OpenAI,
            "primary",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        let mut target = candidate(
            Provider::Anthropic,
            "target",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        let primary_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let target_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let primary_refreshes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let target_refreshes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let refreshes = || {
            (
                primary_refreshes.load(std::sync::atomic::Ordering::SeqCst),
                target_refreshes.load(std::sync::atomic::Ordering::SeqCst),
            )
        };
        primary.client = Arc::new(ScriptedClient {
            provider: Provider::OpenAI,
            model: "primary".to_string(),
            seen_tools: Arc::default(),
            pressure_available: true,
            diagnostic_calls: Arc::clone(&primary_calls),
            source_refreshes: Arc::clone(&primary_refreshes),
        });
        target.client = Arc::new(ScriptedClient {
            provider: Provider::Anthropic,
            model: "target".to_string(),
            seen_tools: Arc::default(),
            pressure_available: true,
            diagnostic_calls: Arc::clone(&target_calls),
            source_refreshes: Arc::clone(&target_refreshes),
        });
        let previous = primary.identity.clone();
        let next = target.identity.clone();
        let client =
            ModelFallbackClient::new(vec![primary, target], Default::default(), Vec::new(), None)
                .unwrap();

        let primary_route = scripted_route(Provider::OpenAI);
        let target_route = scripted_route(Provider::Anthropic);
        assert!(primary_route.is_some() && primary_route != target_route);
        assert_eq!(client.reasoning_route(), primary_route);
        assert_eq!(primary_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(target_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        let facts = client.on_reasoning_effort_unavailable();
        assert_eq!(
            facts
                .cause
                .as_ref()
                .map(meerkat_core::ReasoningEffortCause::as_str),
            Some("fixture_primary")
        );
        assert_eq!(
            facts.not_before,
            Some(
                "2020-01-02T03:04:05Z"
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .unwrap()
            )
        );
        assert_eq!(primary_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(target_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        // Asked to bring the level source up to date, the fallback client
        // asks its active candidate, and no other.
        futures::executor::block_on(client.refresh_reasoning_effort_source());
        assert_eq!(refreshes(), (1, 0));
        client.commit_model_fallback(&previous, &next).unwrap();
        futures::executor::block_on(client.refresh_reasoning_effort_source());
        assert_eq!(refreshes(), (1, 1));
        assert_eq!(client.reasoning_route(), target_route);
        let facts = client.on_reasoning_effort_unavailable();
        assert_eq!(
            facts
                .cause
                .as_ref()
                .map(meerkat_core::ReasoningEffortCause::as_str),
            Some("fixture_target")
        );
        assert_eq!(
            facts.not_before,
            Some(
                "2020-01-02T03:04:05Z"
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .unwrap()
            )
        );
        assert_eq!(primary_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(target_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// The fallback client reports the default tag of its active candidate,
    /// before and after a fallback moves it to another target: a level
    /// resolved for a request is written into the tag of the client that
    /// will serve it.
    #[test]
    fn the_fallback_client_reports_its_active_candidates_default_tag() {
        let primary = candidate(
            Provider::OpenAI,
            "primary",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        let target = candidate(
            Provider::Anthropic,
            "target",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        let previous = primary.identity.clone();
        let next = target.identity.clone();
        let client =
            ModelFallbackClient::new(vec![primary, target], Default::default(), Vec::new(), None)
                .unwrap();

        let primary_tag = scripted_default_tag(Provider::OpenAI);
        let target_tag = scripted_default_tag(Provider::Anthropic);
        assert!(primary_tag.is_some() && primary_tag != target_tag);
        assert_eq!(client.default_provider_tag(), primary_tag);
        client.commit_model_fallback(&previous, &next).unwrap();
        assert_eq!(client.default_provider_tag(), target_tag);
    }

    #[test]
    fn work_context_requires_pin_to_match_admitted_selection_and_actual_client() {
        struct Admitted(meerkat_core::ControllerModelSelection);
        impl meerkat_core::authorization::WorkAuthorization for Admitted {
            fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
                Some(self.0.clone())
            }
            fn prepare(
                &self,
                _: &meerkat_core::authorization::PreparedAuthorizationBinding,
            ) -> Result<
                Arc<dyn meerkat_core::authorization::PreparedOperationAuthorization>,
                meerkat_core::OperationAuthorizationError,
            > {
                Err(meerkat_core::authorization::OperationRefused::new(
                    meerkat_core::authorization::OperationRefusalKind::Denied,
                )
                .into())
            }
        }
        let primary = candidate(
            Provider::OpenAI,
            "primary",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        let target = candidate(
            Provider::OpenAI,
            "target",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        let pin = Arc::clone(&primary.client).pin_controller().unwrap();
        let work = meerkat_core::authorization::WorkAuthorizationContext::new(
            Arc::new(Admitted(pin.selection().clone())),
            meerkat_core::exact_operation::OperationExecutionScope::Domain,
        );
        assert!(work.controller_client().is_none());
        let attached = work.clone().with_controller_client(pin.clone()).unwrap();
        assert!(Arc::ptr_eq(
            attached.controller_client().unwrap().client(),
            pin.client()
        ));
        assert!(!attached.same_context(&work));
        let wrong = Arc::clone(&target.client).pin_controller().unwrap();
        assert!(work.clone().with_controller_client(wrong.clone()).is_err());
        // Even a manually paired DTO and a different actual client cannot
        // satisfy the supported attachment path.
        let forged = meerkat_core::ControllerModelClient::new(
            pin.selection().clone(),
            Arc::clone(wrong.client()),
        );
        assert!(work.with_controller_client(forged).is_err());
    }

    #[test]
    fn model_fallback_missing_request_pressure_fails_closed() {
        let primary = candidate(
            Provider::OpenAI,
            "primary",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        let mut target = candidate(
            Provider::OpenAI,
            "target",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        target.client = Arc::new(ScriptedClient {
            provider: Provider::OpenAI,
            model: "target".into(),
            seen_tools: Arc::default(),
            pressure_available: false,
            diagnostic_calls: Arc::default(),
            source_refreshes: Arc::default(),
        });
        let client =
            ModelFallbackClient::new(vec![primary, target], Default::default(), Vec::new(), None)
                .unwrap();
        let skipped = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&[]))
            .unwrap_err();
        assert_eq!(
            skipped[0].reason,
            ModelFallbackSkipReason::AdmissionUnavailable
        );
        assert_eq!(client.model(), "primary");
    }

    fn cross_provider_policy() -> ModelFallbackPolicy {
        ModelFallbackPolicy {
            cross_provider: true,
            ..Default::default()
        }
    }

    #[test]
    fn model_fallback_preserves_tools_modalities_and_admitted_extraction_params() {
        let client = ModelFallbackClient::new(
            vec![
                candidate(
                    Provider::OpenAI,
                    "primary",
                    Some(1_000_000),
                    Some(8192),
                    Arc::default(),
                ),
                candidate(
                    Provider::Anthropic,
                    "target",
                    Some(200_000),
                    Some(8192),
                    Arc::default(),
                ),
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .unwrap();
        let failure = retryable_error(Provider::OpenAI);
        let tools = [Arc::new(ToolDef::new(
            meerkat_core::VIEW_IMAGE_TOOL_NAME,
            "read an image",
            serde_json::json!({"type":"object"}),
        ))];
        let rejected = client
            .prepare_model_fallback(
                &failure,
                &ModelFallbackRequest {
                    tools: &tools,
                    ..request(&[])
                },
            )
            .unwrap_err();
        assert_eq!(rejected[0].reason, ModelFallbackSkipReason::ToolParity);
        let content = vec![meerkat_core::ContentBlock::Image {
            media_type: "image/png".into(),
            data: "aW1hZ2U=".into(),
        }];
        let messages = [meerkat_core::Message::SystemNotice(
            meerkat_core::SystemNoticeMessage::with_block(
                meerkat_core::SystemNoticeKind::Generic,
                None,
                meerkat_core::SystemNoticeBlock::ExternalEvent {
                    source: "fixture".into(),
                    event_type: "image".into(),
                    summary: None,
                    body: None,
                    payload: None,
                    content,
                },
            ),
        )];
        let rejected = client
            .prepare_model_fallback(&failure, &request(&messages))
            .unwrap_err();
        assert_eq!(rejected[0].reason, ModelFallbackSkipReason::ModalityParity);
        let schema = meerkat_core::OutputSchema::new(serde_json::json!({
            "type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"],
        }))
        .unwrap();
        let switch = client
            .prepare_model_fallback(
                &failure,
                &ModelFallbackRequest {
                    output_schema: Some(&schema),
                    ..request(&[])
                },
            )
            .unwrap();
        let admitted = switch.request_policy.provider_params.as_ref().unwrap();
        assert_eq!(
            meerkat_core::model_fallback::structured_output(admitted),
            Some(&schema)
        );
        assert!(!meerkat_core::model_fallback::has_native_search(admitted));
        assert!(switch.request_policy.provider_tool_defaults.is_none());
    }

    /// The switch's sticky request policy never carries a tool choice, even
    /// when the failed request and the target's in-process policy did: the
    /// choice is request-local and set per call by the agent loop.
    #[test]
    fn model_fallback_switch_policy_never_carries_a_tool_choice() {
        let mut target = candidate(
            Provider::Anthropic,
            "target",
            Some(200_000),
            Some(8192),
            Arc::default(),
        );
        target.request_policy.provider_params = Some(ProviderParamsOverride {
            temperature: Some(0.3),
            tool_choice: Some(meerkat_core::ToolChoice::Required),
            ..Default::default()
        });
        let client = ModelFallbackClient::new(
            vec![
                candidate(
                    Provider::OpenAI,
                    "primary",
                    Some(1_000_000),
                    Some(8192),
                    Arc::default(),
                ),
                target,
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .unwrap();
        let forced = ProviderParamsOverride {
            tool_choice: Some(meerkat_core::ToolChoice::Tool {
                name: "deny_probe".into(),
            }),
            ..Default::default()
        };
        let switch = client
            .prepare_model_fallback(
                &retryable_error(Provider::OpenAI),
                &ModelFallbackRequest {
                    provider_params: Some(&forced),
                    ..request(&[])
                },
            )
            .unwrap();
        let sticky = switch
            .request_policy
            .provider_params
            .as_ref()
            .expect("the target's own params survive");
        assert_eq!(sticky.temperature, Some(0.3));
        assert_eq!(
            sticky.tool_choice, None,
            "no tool choice sticks into fallback"
        );
    }

    /// A fallback target backed by the real Anthropic adapter, so admission
    /// consults the adapter's own tool-choice lowering.
    #[cfg(feature = "anthropic")]
    fn anthropic_adapter_candidate(model: &str) -> ModelFallbackCandidate {
        let mut target = candidate(
            Provider::Anthropic,
            model,
            Some(200_000),
            Some(8192),
            Arc::default(),
        );
        target.client = Arc::new(
            meerkat_llm_core::LlmClientAdapter::try_for_provider_identity(
                Arc::new(meerkat_anthropic::AnthropicClient::new("test-key".to_string()).unwrap()),
                model.to_string(),
                Provider::Anthropic,
            )
            .unwrap(),
        );
        target
    }

    /// Admission asks the target adapter whether it can honour the failed
    /// request's forced tool choice. A target that refuses it (Claude Opus
    /// 5.5) is skipped with the typed reason before any provider call; the
    /// same target is admitted for an unforced request, and a target that
    /// accepts the choice is admitted without carrying it into its policy.
    #[cfg(feature = "anthropic")]
    #[test]
    fn model_fallback_skips_targets_that_cannot_honour_a_forced_tool_choice() {
        let primary = || {
            candidate(
                Provider::OpenAI,
                "primary",
                Some(1_000_000),
                Some(8192),
                Arc::default(),
            )
        };
        let tools = [Arc::new(ToolDef::new(
            "deny_probe",
            "probe",
            serde_json::json!({"type": "object", "properties": {}}),
        ))];
        let forced = ProviderParamsOverride {
            tool_choice: Some(meerkat_core::ToolChoice::Tool {
                name: "deny_probe".into(),
            }),
            ..Default::default()
        };
        let forced_request = ModelFallbackRequest {
            tools: &tools,
            provider_params: Some(&forced),
            ..request(&[])
        };
        let failure = retryable_error(Provider::OpenAI);

        let refusing = ModelFallbackClient::new(
            vec![primary(), anthropic_adapter_candidate("claude-opus-5-5")],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .unwrap();
        let skipped = refusing
            .prepare_model_fallback(&failure, &forced_request)
            .unwrap_err();
        assert_eq!(skipped.len(), 1);
        assert_eq!(
            skipped[0].reason,
            ModelFallbackSkipReason::ToolChoiceUnsupported
        );
        // The same target is admitted when the request forces nothing.
        refusing
            .prepare_model_fallback(
                &failure,
                &ModelFallbackRequest {
                    tools: &tools,
                    ..request(&[])
                },
            )
            .expect("an unforced request may fall back to Opus 5.5");

        let accepting = ModelFallbackClient::new(
            vec![primary(), anthropic_adapter_candidate("claude-sonnet-4-6")],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .unwrap();
        let switch = accepting
            .prepare_model_fallback(&failure, &forced_request)
            .expect("a target that honours the forced choice is admitted");
        assert!(
            switch
                .request_policy
                .provider_params
                .as_ref()
                .is_none_or(|params| params.tool_choice.is_none()),
            "the admitted policy never carries the request's tool choice"
        );
    }

    #[test]
    fn model_fallback_default_trigger_threshold_and_provider_boundary() {
        let clients = || {
            vec![
                candidate(
                    Provider::OpenAI,
                    "primary",
                    Some(1_000_000),
                    Some(8192),
                    Arc::default(),
                ),
                candidate(
                    Provider::Anthropic,
                    "target",
                    Some(200_000),
                    Some(8192),
                    Arc::default(),
                ),
            ]
        };
        let client =
            ModelFallbackClient::new(clients(), Default::default(), Vec::new(), None).unwrap();
        let capacity = retryable_error(Provider::OpenAI);
        assert!(
            client
                .prepare_model_fallback(
                    &capacity,
                    &ModelFallbackRequest {
                        attempt: 2,
                        ..request(&[])
                    }
                )
                .unwrap_err()
                .is_empty()
        );
        let rejected = client
            .prepare_model_fallback(&capacity, &request(&[]))
            .unwrap_err();
        assert_eq!(
            rejected[0].reason,
            ModelFallbackSkipReason::ProviderBoundary
        );
        for kind in [
            LlmProviderErrorKind::ConnectionReset,
            LlmProviderErrorKind::IncompleteResponse,
        ] {
            let error = AgentError::llm(
                "openai",
                LlmFailureReason::ProviderError(LlmProviderError::retryable(
                    kind,
                    serde_json::json!({"message":"test"}),
                )),
                "test",
            );
            assert!(
                client
                    .prepare_model_fallback(&error, &request(&[]))
                    .unwrap_err()
                    .is_empty()
            );
        }
        let enabled =
            ModelFallbackClient::new(clients(), cross_provider_policy(), Vec::new(), None).unwrap();
        assert!(
            enabled
                .prepare_model_fallback(&capacity, &request(&[]))
                .is_ok()
        );
    }

    #[test]
    fn model_fallback_does_not_drop_output_or_reasoning_requirements() {
        let client = ModelFallbackClient::new(
            vec![
                candidate(
                    Provider::OpenAI,
                    "primary",
                    Some(1_000_000),
                    Some(8192),
                    Arc::default(),
                ),
                candidate(
                    Provider::Anthropic,
                    "target",
                    Some(200_000),
                    Some(2048),
                    Arc::default(),
                ),
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .unwrap();
        let rejected = client
            .prepare_model_fallback(
                &retryable_error(Provider::OpenAI),
                &ModelFallbackRequest {
                    max_tokens: 4096,
                    ..request(&[])
                },
            )
            .unwrap_err();
        assert_eq!(rejected[0].reason, ModelFallbackSkipReason::OutputBudget);
        let params = ProviderParamsOverride {
            thinking_budget_tokens: Some(1024),
            ..Default::default()
        };
        let rejected = client
            .prepare_model_fallback(
                &retryable_error(Provider::OpenAI),
                &ModelFallbackRequest {
                    provider_params: Some(&params),
                    ..request(&[])
                },
            )
            .unwrap_err();
        assert_eq!(
            rejected[0].reason,
            ModelFallbackSkipReason::RequestUnsupported
        );
    }

    /// The source candidate's build-derived request defaults (the GPT-6
    /// prompt-cache policy and its model-named cache key) are merged into the
    /// effective request params, but they are not caller requirements: a
    /// cross-provider target stays admissible, same-provider targets with
    /// their own defaults stay admissible, and an explicit caller knob still
    /// blocks a target that cannot carry it.
    #[test]
    fn model_fallback_ignores_source_request_defaults_but_keeps_caller_requirements() {
        use meerkat_core::lifecycle::run_primitive::{
            OpenAiPromptCacheOptions, OpenAiProviderTag, ProviderParamsCarrier, ProviderTag,
        };
        use meerkat_core::model_profile::capabilities::{
            OpenAiPromptCacheMode, OpenAiPromptCacheTtl,
        };
        let cache_defaults = |model: &str| {
            ProviderTag::OpenAi(OpenAiProviderTag {
                prompt_cache_enabled: Some(true),
                prompt_cache_key: Some(format!("meerkat:profile:openai:{model}")),
                prompt_cache_options: Some(OpenAiPromptCacheOptions {
                    mode: Some(OpenAiPromptCacheMode::Implicit),
                    ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
                }),
                ..Default::default()
            })
        };
        let with_defaults = |mut candidate: ModelFallbackCandidate| {
            candidate.request_policy.provider_tool_defaults =
                Some(cache_defaults(&candidate.identity.model));
            candidate
        };
        let effective = |explicit: ProviderParamsOverride| {
            ProviderParamsCarrier {
                params: explicit,
                tool_defaults: Some(cache_defaults("primary")),
            }
            .effective_params()
            .expect("same-family defaults merge")
        };
        let primary = || {
            with_defaults(candidate(
                Provider::OpenAI,
                "primary",
                Some(200_000),
                Some(4096),
                Arc::default(),
            ))
        };

        let cross = ModelFallbackClient::new(
            vec![
                primary(),
                candidate(
                    Provider::Anthropic,
                    "target",
                    Some(200_000),
                    Some(4096),
                    Arc::default(),
                ),
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .unwrap();
        let defaults_only = effective(ProviderParamsOverride::default());
        let switch = cross
            .prepare_model_fallback(
                &retryable_error(Provider::OpenAI),
                &ModelFallbackRequest {
                    provider_params: Some(&defaults_only),
                    ..request(&[])
                },
            )
            .expect("source cache defaults do not block a cross-provider target");
        assert_eq!(switch.new_identity.provider, Provider::Anthropic);

        let seeded = effective(ProviderParamsOverride {
            provider_tag: Some(ProviderTag::OpenAi(OpenAiProviderTag {
                seed: Some(7),
                ..Default::default()
            })),
            ..Default::default()
        });
        let rejected = cross
            .prepare_model_fallback(
                &retryable_error(Provider::OpenAI),
                &ModelFallbackRequest {
                    provider_params: Some(&seeded),
                    ..request(&[])
                },
            )
            .unwrap_err();
        assert_eq!(
            rejected[0].reason,
            ModelFallbackSkipReason::RequestUnsupported,
            "an explicit caller knob the target cannot carry still blocks"
        );

        let same = ModelFallbackClient::new(
            vec![
                primary(),
                with_defaults(candidate(
                    Provider::OpenAI,
                    "target",
                    Some(200_000),
                    Some(4096),
                    Arc::default(),
                )),
            ],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let switch = same
            .prepare_model_fallback(
                &retryable_error(Provider::OpenAI),
                &ModelFallbackRequest {
                    provider_params: Some(&defaults_only),
                    ..request(&[])
                },
            )
            .expect("a same-provider target brings its own cache defaults");
        assert_eq!(switch.new_identity.model, "target");
    }

    /// The agent loop asks the fallback client twice: with the failed
    /// request, and before the commit with the request rebuilt for the
    /// target, whose provider tag then holds the target's own build-derived
    /// defaults. Those are no requirement of the caller: the second answer
    /// is the same switch, for a target of the same provider family and for
    /// a target of another one. A knob that is no default of either
    /// candidate stays a requirement on the rebuilt request. On the failed
    /// request, a knob the target's own default already carries is kept by
    /// the target, and the same knob with another value is not. Where the
    /// target's own params override that default, the two answers change
    /// places: the target sends the other value.
    #[test]
    fn the_request_rebuilt_for_the_target_is_admitted_with_the_targets_own_defaults() {
        use meerkat_core::lifecycle::run_primitive::{
            OpenAiPromptCacheOptions, OpenAiProviderTag, ProviderParamsCarrier, ProviderTag,
        };
        use meerkat_core::model_profile::capabilities::{
            OpenAiPromptCacheMode, OpenAiPromptCacheTtl,
        };
        let cache_defaults = |model: &str| {
            ProviderTag::OpenAi(OpenAiProviderTag {
                prompt_cache_enabled: Some(true),
                prompt_cache_key: Some(format!("meerkat:profile:openai:{model}")),
                prompt_cache_options: Some(OpenAiPromptCacheOptions {
                    mode: Some(OpenAiPromptCacheMode::Implicit),
                    ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
                }),
                ..Default::default()
            })
        };
        let with_defaults = |mut candidate: ModelFallbackCandidate| {
            candidate.request_policy.provider_tool_defaults =
                Some(cache_defaults(&candidate.identity.model));
            candidate
        };
        let plain = |provider: Provider, model: &str| {
            candidate(provider, model, Some(200_000), Some(4096), Arc::default())
        };
        // A request as a candidate's own build sends it: its params with its
        // build-derived defaults.
        let effective = |policy: &SessionLlmRequestPolicy| {
            ProviderParamsCarrier {
                params: policy.provider_params.clone().unwrap_or_default(),
                tool_defaults: policy.provider_tool_defaults.clone(),
            }
            .effective_params()
            .expect("defaults of the params' own family merge")
        };
        // What the client answers: the switch it names, or the reasons of
        // the targets it skipped.
        let answer = |client: &ModelFallbackClient,
                      failure: &AgentError,
                      params: &ProviderParamsOverride| {
            client
                .prepare_model_fallback(
                    failure,
                    &ModelFallbackRequest {
                        provider_params: Some(params).filter(|params| !params.is_empty()),
                        ..request(&[])
                    },
                )
                .map(|switch| (switch.previous_identity.model, switch.new_identity.model))
                .map_err(|skipped| {
                    skipped
                        .iter()
                        .map(|target| target.reason)
                        .collect::<Vec<_>>()
                })
        };
        let the_switch = Ok(("primary".to_string(), "target".to_string()));

        for (label, primary, target, policy) in [
            (
                "a target of the same family",
                with_defaults(plain(Provider::OpenAI, "primary")),
                with_defaults(plain(Provider::OpenAI, "target")),
                ModelFallbackPolicy::default(),
            ),
            (
                "a target of another family",
                plain(Provider::Anthropic, "primary"),
                with_defaults(plain(Provider::OpenAI, "target")),
                cross_provider_policy(),
            ),
        ] {
            let failed = effective(&primary.request_policy);
            let failure = retryable_error(primary.identity.provider);
            let client =
                ModelFallbackClient::new(vec![primary, target], policy, Vec::new(), None).unwrap();
            let switch = client
                .prepare_model_fallback(
                    &failure,
                    &ModelFallbackRequest {
                        provider_params: Some(&failed).filter(|params| !params.is_empty()),
                        ..request(&[])
                    },
                )
                .expect("the failed request is admitted");

            // What the loop builds for the commit: the switch's own params.
            let rebuilt = effective(&switch.request_policy);
            assert!(
                matches!(
                    &rebuilt.provider_tag,
                    Some(ProviderTag::OpenAi(tag))
                        if tag.prompt_cache_key.as_deref()
                            == Some("meerkat:profile:openai:target")
                ),
                "{label}: the rebuilt request carries the target's own defaults"
            );
            assert_eq!(
                answer(&client, &failure, &rebuilt),
                the_switch,
                "{label}: the request rebuilt for the target is admitted as the same switch"
            );

            let mut seeded = rebuilt.clone();
            if let Some(ProviderTag::OpenAi(tag)) = seeded.provider_tag.as_mut() {
                tag.seed = Some(7);
            }
            assert_eq!(
                answer(&client, &failure, &seeded),
                Err(vec![ModelFallbackSkipReason::RequestUnsupported]),
                "{label}: a knob that is no default of either candidate still skips the target"
            );
        }

        let client = ModelFallbackClient::new(
            vec![
                plain(Provider::OpenAI, "primary"),
                with_defaults(plain(Provider::OpenAI, "target")),
            ],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let failure = retryable_error(Provider::OpenAI);
        let cache_enabled = |enabled: bool| ProviderParamsOverride {
            provider_tag: Some(ProviderTag::OpenAi(OpenAiProviderTag {
                prompt_cache_enabled: Some(enabled),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(
            answer(&client, &failure, &cache_enabled(true)),
            the_switch,
            "a knob of the failed request that the target's own default carries is kept"
        );
        assert_eq!(
            answer(&client, &failure, &cache_enabled(false)),
            Err(vec![ModelFallbackSkipReason::RequestUnsupported]),
            "the same knob with another value than the target's default skips the target"
        );

        // A target whose own params override that default sends the other
        // value. The default is then no value the target's request carries:
        // a knob of the failed request that equals it is a requirement the
        // target does not keep, and the value the target sends is one it
        // keeps, also on the request rebuilt for it.
        let mut overriding = with_defaults(plain(Provider::OpenAI, "target"));
        overriding.request_policy.provider_params = Some(cache_enabled(false));
        let sent = effective(&overriding.request_policy);
        assert!(
            matches!(
                &sent.provider_tag,
                Some(ProviderTag::OpenAi(tag)) if tag.prompt_cache_enabled == Some(false)
            ),
            "the overriding target's request carries its own value, not its default"
        );
        let client = ModelFallbackClient::new(
            vec![plain(Provider::OpenAI, "primary"), overriding],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        assert_eq!(
            answer(&client, &failure, &cache_enabled(true)),
            Err(vec![ModelFallbackSkipReason::RequestUnsupported]),
            "a knob that equals a default the target's own params override skips the target"
        );
        assert_eq!(
            answer(&client, &failure, &cache_enabled(false)),
            the_switch,
            "a knob with the value the overriding target sends is kept"
        );
        assert_eq!(
            answer(&client, &failure, &sent),
            the_switch,
            "the request rebuilt for the overriding target is admitted as the same switch"
        );
    }

    #[test]
    fn prepare_model_fallback_moves_to_next_candidate_after_commit() {
        let seen_tools = Arc::new(Mutex::new(Vec::new()));
        let client = ModelFallbackClient::new(
            vec![
                candidate(
                    Provider::OpenAI,
                    "primary",
                    Some(200_000),
                    Some(4096),
                    Arc::clone(&seen_tools),
                ),
                candidate(
                    Provider::Anthropic,
                    "backup",
                    Some(200_000),
                    Some(2048),
                    Arc::clone(&seen_tools),
                ),
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .expect("chain with backup");

        let switch = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&[]))
            .expect("backup switch");

        assert_eq!(switch.previous_identity.model, "primary");
        assert_eq!(switch.new_identity.model, "backup");
        assert_eq!(switch.target_profile.max_output_tokens(), Some(2048));
        assert_eq!(client.provider(), Provider::OpenAI);
        assert_eq!(client.model(), "primary");
        assert_eq!(
            client
                .request_pressure(&[], &[], 1, None, None)
                .expect("primary pressure")
                .expect("primary witness")
                .max_bytes,
            meerkat_models::approximate_request_byte_cap(Provider::OpenAI)
        );
        client
            .commit_model_fallback(&switch.previous_identity, &switch.new_identity)
            .expect("exact fallback candidate activation");
        assert_eq!(client.provider(), Provider::Anthropic);
        assert_eq!(client.model(), "backup");
        assert_eq!(
            client
                .request_pressure(&[], &[], 1, None, None)
                .expect("fallback pressure")
                .expect("fallback witness")
                .max_bytes,
            meerkat_models::approximate_request_byte_cap(Provider::Anthropic),
            "request pressure must follow the active fallback candidate"
        );
    }

    #[test]
    fn prepare_model_fallback_skips_actual_large_context_on_capacity() {
        let seen_tools = Arc::new(Mutex::new(Vec::new()));
        let client = ModelFallbackClient::new(
            vec![
                candidate(
                    Provider::OpenAI,
                    "large",
                    Some(1_000_000),
                    Some(4096),
                    Arc::clone(&seen_tools),
                ),
                candidate(
                    Provider::Gemini,
                    "small",
                    Some(128_000),
                    Some(4096),
                    Arc::clone(&seen_tools),
                ),
                candidate(
                    Provider::Anthropic,
                    "large-backup",
                    Some(1_200_000),
                    Some(4096),
                    Arc::clone(&seen_tools),
                ),
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .expect("chain with backups");

        let messages = [meerkat_core::Message::User(
            meerkat_core::UserMessage::text("word".repeat(650_000)),
        )];
        let switch = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&messages))
            .expect("larger viable backup");

        assert_eq!(switch.new_identity.model, "large-backup");
        assert_eq!(switch.skipped_targets.len(), 1);
        assert_eq!(switch.skipped_targets[0].identity.model, "small");
        assert_eq!(
            switch.skipped_targets[0].reason,
            ModelFallbackSkipReason::ContextFit
        );
        assert!(
            switch.skipped_targets[0]
                .context
                .as_ref()
                .unwrap()
                .effective_input_tokens()
                >= 650_000
        );
    }

    #[test]
    fn observation_infrastructure_never_selects_fallback_but_capacity_still_can() {
        let client = ModelFallbackClient::new(
            vec![
                candidate(
                    Provider::OpenAI,
                    "primary",
                    Some(200_000),
                    Some(4096),
                    Arc::default(),
                ),
                candidate(
                    Provider::OpenAI,
                    "backup",
                    Some(200_000),
                    Some(4096),
                    Arc::default(),
                ),
            ],
            Default::default(),
            Vec::new(),
            None,
        )
        .expect("real two-candidate fallback owner");
        let original = client.active_model_fallback_identity().unwrap();
        for retryability in [
            meerkat_core::error::LlmProviderErrorRetryability::NonRetryable,
            meerkat_core::error::LlmProviderErrorRetryability::Retryable,
        ] {
            let error = AgentError::llm(
                "openai",
                LlmFailureReason::ProviderError(LlmProviderError::new(
                    LlmProviderErrorKind::OperationObservationUnavailable,
                    retryability,
                    serde_json::json!({"message": "capacity"}),
                )),
                "safe observation failure",
            );
            let rejected = client
                .prepare_model_fallback(&error, &request(&[]))
                .expect_err("infrastructure failure must not select any candidate");
            assert!(
                rejected.is_empty(),
                "no candidate probing is required for this class"
            );
            assert_eq!(
                client.active_model_fallback_identity().as_ref(),
                Some(&original)
            );
        }

        // Same configuration, threshold and candidates can admit and commit an
        // ordinary capacity fallback. The negative is not a broken fixture.
        let switch = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&[]))
            .expect("ordinary capacity fallback remains supported");
        assert_eq!(switch.previous_identity.model, "primary");
        assert_eq!(switch.new_identity.model, "backup");
        client
            .commit_model_fallback(&switch.previous_identity, &switch.new_identity)
            .expect("positive-control owner transition");
        assert_eq!(
            client.active_model_fallback_identity().unwrap().model,
            "backup"
        );
    }

    /// A fallback target whose model cannot carry the request's
    /// operator-instruction entry rows where they stand is skipped, typed,
    /// as a request it cannot lower: the entry stands after a conversation
    /// row, so only a model that lowers System rows anywhere can carry it.
    /// The next candidate that can is taken; with none left the fallback
    /// refuses, naming the skipped target and its reason. A request without
    /// an entry row is the control.
    #[test]
    fn model_fallback_skips_a_target_that_cannot_carry_the_requests_operator_instruction_entries() {
        let seen_tools = Arc::new(Mutex::new(Vec::new()));
        let mut session = meerkat_core::Session::new();
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("Hello"),
        ));
        let without_entries = session.messages().to_vec();
        session
            .append_operator_instruction_activation_for_test(
                "app.example",
                "tone",
                1,
                "Answer formally.",
            )
            .expect("an entry after the conversation row");
        let with_an_entry = session.messages().to_vec();
        let prefix_only = |model: &str| {
            candidate(
                Provider::OpenAI,
                model,
                Some(200_000),
                Some(4096),
                Arc::clone(&seen_tools),
            )
        };
        let anywhere = || {
            let mut capable = candidate(
                Provider::OpenAI,
                "gpt-5.5",
                Some(200_000),
                Some(4096),
                Arc::clone(&seen_tools),
            );
            capable.target_profile = meerkat_core::ModelRegistry::from_config(
                &meerkat_core::Config::default(),
                meerkat_models::canonical(),
            )
            .expect("canonical registry")
            .profile_witness_for_provider(Provider::OpenAI, "gpt-5.5")
            .expect("the catalog row");
            capable
        };
        let skipped_as_unsupported = |skipped: &[meerkat_core::AgentLlmFallbackSkippedTarget]| {
            skipped.iter().any(|target| {
                target.identity.model == "prefix-backup"
                    && target.reason == ModelFallbackSkipReason::RequestUnsupported
            })
        };

        let client = ModelFallbackClient::new(
            vec![
                prefix_only("primary"),
                prefix_only("prefix-backup"),
                anywhere(),
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .expect("chain with two backups");
        let switch = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&with_an_entry))
            .expect("the backup that carries the entry");
        assert_eq!(switch.new_identity.model, "gpt-5.5");
        assert!(
            skipped_as_unsupported(&switch.skipped_targets),
            "the leading-prefix-only backup is skipped typed: {:?}",
            switch.skipped_targets
        );

        let client = ModelFallbackClient::new(
            vec![prefix_only("primary"), prefix_only("prefix-backup")],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .expect("chain with one backup");
        let skipped = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&with_an_entry))
            .expect_err("no backup can carry the entry");
        assert!(
            skipped_as_unsupported(&skipped),
            "the refusal names the skipped backup: {skipped:?}"
        );

        let switch = client
            .prepare_model_fallback(
                &retryable_error(Provider::OpenAI),
                &request(&without_entries),
            )
            .expect("a request without an entry row takes the backup");
        assert_eq!(switch.new_identity.model, "prefix-backup");
    }

    // ---- the session's reasoning effort level at a fallback ----

    use meerkat_core::model_profile::capabilities::EffortLevel;

    /// A fallback target whose client reports a scripted route and a
    /// scripted default tag, and records the params its pressure probe is
    /// handed.
    struct RouteClient {
        model: String,
        route: Option<meerkat_core::ReasoningRouteObservation>,
        default_tag: Option<meerkat_core::lifecycle::run_primitive::ProviderTag>,
        probed: Arc<std::sync::Mutex<Vec<Option<ProviderParamsOverride>>>>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentLlmClient for RouteClient {
        fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
            self.route.clone()
        }

        fn default_provider_tag(
            &self,
        ) -> Option<meerkat_core::lifecycle::run_primitive::ProviderTag> {
            self.default_tag.clone()
        }

        fn request_pressure(
            &self,
            _messages: &[meerkat_core::Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            provider_params: Option<&ProviderParamsOverride>,
        ) -> Result<Option<meerkat_core::ProviderRequestPressure>, AgentError> {
            self.probed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(provider_params.cloned());
            Ok(Some(meerkat_core::ProviderRequestPressure::new(
                123,
                meerkat_models::approximate_request_byte_cap(Provider::OpenAI),
            )))
        }

        async fn stream_response(
            &self,
            _messages: &[meerkat_core::Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&ProviderParamsOverride>,
        ) -> Result<LlmStreamResult, AgentError> {
            Ok(LlmStreamResult::new(
                Vec::new(),
                StopReason::EndTurn,
                Usage::default(),
            ))
        }

        fn provider(&self) -> Provider {
            Provider::OpenAI
        }

        fn model(&self) -> &str {
            &self.model
        }
    }

    /// The route of an account whose list states `levels` for the model.
    fn account_route(levels: &[EffortLevel]) -> meerkat_core::ReasoningRouteObservation {
        meerkat_core::ReasoningRouteObservation {
            backend: meerkat_core::ReasoningBackend::OpenAi(
                meerkat_core::provider_matrix::OpenAiBackendKind::Copilot,
            ),
            api: meerkat_core::ModelApi::Responses,
            account: meerkat_core::AccountLevelStatement::Stated(levels.to_vec()),
            operator_levels: None,
        }
    }

    /// The params of a chain target of a session whose level is `level`: the
    /// neutral level and nothing else.
    fn level_only(level: EffortLevel) -> ProviderParamsOverride {
        ProviderParamsOverride {
            reasoning_effort: Some(level),
            ..Default::default()
        }
    }

    type Probed = Arc<std::sync::Mutex<Vec<Option<ProviderParamsOverride>>>>;

    /// A chain target as a session with `level` builds it: its identity and
    /// its request policy carry the neutral level. `route` is what its
    /// client observes.
    fn leveled_target(
        model: &str,
        level: EffortLevel,
        route: Option<meerkat_core::ReasoningRouteObservation>,
    ) -> (ModelFallbackCandidate, Probed) {
        leveled_target_with_default_tag(model, level, route, None)
    }

    /// [`leveled_target`] whose client applies `default_tag` to a request
    /// that carries no tag of its own.
    fn leveled_target_with_default_tag(
        model: &str,
        level: EffortLevel,
        route: Option<meerkat_core::ReasoningRouteObservation>,
        default_tag: Option<meerkat_core::lifecycle::run_primitive::OpenAiProviderTag>,
    ) -> (ModelFallbackCandidate, Probed) {
        let probed = Probed::default();
        let mut target = candidate(
            Provider::OpenAI,
            model,
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        target.identity.provider_params = Some(level_only(level));
        target.request_policy.provider_params = Some(level_only(level));
        target.client = Arc::new(RouteClient {
            model: model.to_string(),
            route,
            default_tag: default_tag
                .map(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi),
            probed: Arc::clone(&probed),
        });
        (target, probed)
    }

    /// The primary of a session whose level is `level`.
    fn leveled_primary(level: EffortLevel) -> ModelFallbackCandidate {
        let mut primary = candidate(
            Provider::OpenAI,
            "primary",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        primary.identity.provider_params = Some(level_only(level));
        primary.request_policy.provider_params = Some(level_only(level));
        primary
    }

    fn reason_name(reason: ModelFallbackSkipReason) -> String {
        serde_json::to_value(reason)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// A target whose route does not accept the session's level is skipped
    /// with `reasoning_effort_unsupported` before any switch, and the next
    /// target that accepts the level is taken. The skipped target's client
    /// is never probed.
    #[test]
    fn a_fallback_target_that_does_not_accept_the_level_is_skipped() {
        let (refusing, refusing_probed) = leveled_target(
            "refusing",
            EffortLevel::High,
            Some(account_route(&[EffortLevel::Low, EffortLevel::Medium])),
        );
        let (accepting, _) = leveled_target(
            "accepting",
            EffortLevel::High,
            Some(account_route(&[EffortLevel::Low, EffortLevel::High])),
        );
        let client = ModelFallbackClient::new(
            vec![leveled_primary(EffortLevel::High), refusing, accepting],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let request_params = level_only(EffortLevel::High);
        let switch = client
            .prepare_model_fallback(
                &retryable_error(Provider::OpenAI),
                &ModelFallbackRequest {
                    provider_params: Some(&request_params),
                    ..request(&[])
                },
            )
            .expect("the target that accepts the level is taken");
        assert_eq!(switch.new_identity.model, "accepting");
        let skipped = switch
            .skipped_targets
            .iter()
            .map(|target| (target.identity.model.as_str(), reason_name(target.reason)))
            .collect::<Vec<_>>();
        assert_eq!(
            skipped,
            vec![("refusing", "reasoning_effort_unsupported".to_string())],
            "the target that refuses the level is skipped with the typed reason"
        );
        assert!(
            refusing_probed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "a target skipped for the level is not probed"
        );
    }

    /// Unknown and unavailable support are refusals too: a target whose
    /// client reports no route, and a target whose account list is not
    /// loaded, are skipped with the same reason. With every target skipped
    /// the original failure stands (no switch), with the skipped list.
    #[test]
    fn a_target_with_unknown_or_unavailable_support_is_skipped() {
        let (unobserved, _) = leveled_target("unobserved", EffortLevel::High, None);
        let mut list_not_loaded = account_route(&[]);
        list_not_loaded.account = meerkat_core::AccountLevelStatement::ListUnavailable;
        let (unavailable, _) =
            leveled_target("unavailable", EffortLevel::High, Some(list_not_loaded));
        let client = ModelFallbackClient::new(
            vec![leveled_primary(EffortLevel::High), unobserved, unavailable],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let skipped = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&[]))
            .expect_err("no target accepts the level: the original failure stands");
        let skipped = skipped
            .iter()
            .map(|target| (target.identity.model.as_str(), reason_name(target.reason)))
            .collect::<Vec<_>>();
        assert_eq!(
            skipped,
            vec![
                ("unobserved", "reasoning_effort_unsupported".to_string()),
                ("unavailable", "reasoning_effort_unsupported".to_string()),
            ]
        );
        assert_eq!(client.model(), "primary", "nothing was switched");
    }

    /// An accepted target keeps the NEUTRAL level in the switch: its
    /// identity and its sticky request policy carry `reasoning_effort` and
    /// no provider-specific effort field, marker or route witness, so the
    /// attempt and every later turn resolve the level again on the target's
    /// own route. The target's pressure probe is handed the resolved copy:
    /// the route's typed field and no neutral level.
    #[test]
    fn the_switch_carries_the_neutral_level_and_the_probe_the_resolved_one() {
        let (target, probed) = leveled_target(
            "target",
            EffortLevel::High,
            Some(account_route(&[EffortLevel::Low, EffortLevel::High])),
        );
        let client = ModelFallbackClient::new(
            vec![leveled_primary(EffortLevel::High), target],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let switch = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&[]))
            .expect("the target accepts the level");

        assert_eq!(
            switch.new_identity.provider_params,
            Some(level_only(EffortLevel::High)),
            "the identity the sticky commit writes carries the level"
        );
        assert_eq!(
            switch.request_policy.provider_params,
            Some(level_only(EffortLevel::High)),
            "the sticky policy carries the neutral level and nothing resolved"
        );
        // The candidate is still found exactly: the switch can be committed.
        client
            .commit_model_fallback(&switch.previous_identity, &switch.new_identity)
            .expect("the switch's identities are the client's own candidates");
        assert_eq!(
            client.active_model_fallback_identity().as_ref(),
            Some(&switch.new_identity)
        );

        let probed = probed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(probed.len(), 1, "one probe of the accepted target");
        let probe = probed[0].as_ref().expect("the probe carries params");
        assert_eq!(
            probe.reasoning_effort, None,
            "the probe is not handed the unresolved level"
        );
        let Some(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi(tag)) =
            probe.provider_tag.as_ref()
        else {
            panic!("the probe carries the route's typed field: {probe:?}");
        };
        assert_eq!(
            serde_json::to_value(tag.reasoning_effort).ok(),
            Some(serde_json::json!("high")),
            "the probe carries the level as the route's own field"
        );
    }

    /// The session's level on a Gemini 4 Hydrogen target. `xhigh` is the one
    /// level of the model's catalog row that the provider documents for some
    /// backends only. A target served on the Gemini API or on Vertex AI
    /// accepts it: the switch keeps the neutral level, and the probe is
    /// handed the Gemini tag's request-local level and no neutral one. A
    /// target served on Code Assist, or on the Copilot Chat Completions
    /// route (even where the account's entry states the level), is skipped
    /// with `reasoning_effort_unsupported` and never probed: a fallback
    /// cannot carry the level there.
    #[test]
    fn xhigh_follows_a_hydrogen_target_only_where_the_provider_documents_it() {
        use meerkat_core::lifecycle::run_primitive::{
            GeminiProviderTag, GeminiResolvedThinkingLevel, ProviderTag,
        };
        use meerkat_core::provider_matrix::GoogleBackendKind;
        use meerkat_core::{
            AccountLevelStatement, ModelApi, ReasoningBackend, ReasoningRouteObservation,
        };

        const MODEL: &str = "gemini-4-hydrogen";
        let hydrogen =
            |backend: GoogleBackendKind, api: ModelApi, account: AccountLevelStatement| {
                let probed = Probed::default();
                let mut target = candidate(
                    Provider::Gemini,
                    MODEL,
                    Some(1_048_576),
                    Some(65_536),
                    Arc::default(),
                );
                // The model's own catalog row, as a session on it holds.
                target.target_profile = meerkat_core::ModelRegistry::from_config(
                    &meerkat_core::Config::default(),
                    meerkat_models::canonical(),
                )
                .expect("the catalog registry")
                .profile_witness_for_provider(Provider::Gemini, MODEL)
                .expect("the catalog profile of the model");
                target.identity.provider_params = Some(level_only(EffortLevel::Xhigh));
                target.request_policy.provider_params = Some(level_only(EffortLevel::Xhigh));
                target.client = Arc::new(RouteClient {
                    model: MODEL.to_string(),
                    route: Some(ReasoningRouteObservation {
                        backend: ReasoningBackend::Google(backend),
                        api,
                        account,
                        operator_levels: None,
                    }),
                    default_tag: None,
                    probed: Arc::clone(&probed),
                });
                (target, probed)
            };
        let chain = |target: ModelFallbackCandidate| {
            let mut primary = candidate(
                Provider::Gemini,
                "primary",
                Some(1_000_000),
                Some(8192),
                Arc::default(),
            );
            primary.identity.provider_params = Some(level_only(EffortLevel::Xhigh));
            primary.request_policy.provider_params = Some(level_only(EffortLevel::Xhigh));
            ModelFallbackClient::new(vec![primary, target], Default::default(), Vec::new(), None)
                .unwrap()
        };

        for backend in [GoogleBackendKind::GoogleGenAi, GoogleBackendKind::VertexAi] {
            let (target, probed) = hydrogen(
                backend,
                ModelApi::GenerateContent,
                AccountLevelStatement::NotApplicable,
            );
            let switch = chain(target)
                .prepare_model_fallback(&retryable_error(Provider::Gemini), &request(&[]))
                .unwrap_or_else(|skipped| {
                    panic!(
                        "{backend:?}: the target accepts xhigh, skipped for {:?}",
                        skipped
                            .iter()
                            .map(|target| reason_name(target.reason))
                            .collect::<Vec<_>>()
                    )
                });
            assert_eq!(switch.new_identity.model, MODEL, "{backend:?}");
            assert_eq!(
                switch.request_policy.provider_params,
                Some(level_only(EffortLevel::Xhigh)),
                "{backend:?}: the switch keeps the neutral level"
            );
            let probed = probed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            assert_eq!(probed.len(), 1, "{backend:?}: one probe of the target");
            let probe = probed[0].as_ref().expect("the probe carries params");
            assert_eq!(
                probe.reasoning_effort, None,
                "{backend:?}: the probe is not handed the unresolved level"
            );
            assert_eq!(
                probe.provider_tag,
                Some(ProviderTag::Gemini(GeminiProviderTag {
                    resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
                    ..Default::default()
                })),
                "{backend:?}: the probe carries the level as the request-local level"
            );
        }

        for (label, backend, api, account) in [
            (
                "code assist",
                GoogleBackendKind::GoogleCodeAssist,
                ModelApi::GenerateContent,
                AccountLevelStatement::NotApplicable,
            ),
            (
                "copilot chat completions",
                GoogleBackendKind::Copilot,
                ModelApi::ChatCompletions,
                AccountLevelStatement::Stated(vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                ]),
            ),
        ] {
            let (target, probed) = hydrogen(backend, api, account);
            let skipped = chain(target)
                .prepare_model_fallback(&retryable_error(Provider::Gemini), &request(&[]))
                .expect_err("the route does not take xhigh for the model");
            assert_eq!(
                skipped
                    .iter()
                    .map(|target| (target.identity.model.as_str(), reason_name(target.reason)))
                    .collect::<Vec<_>>(),
                vec![(MODEL, "reasoning_effort_unsupported".to_string())],
                "{label}"
            );
            assert!(
                probed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_empty(),
                "{label}: a target skipped for the level is not probed"
            );
        }
    }

    /// A session without a level is untouched: no judgement (a target whose
    /// client reports no route is taken as before), and the switch's
    /// identity, policy and probe carry no level and no effort field.
    #[test]
    fn a_session_without_a_level_falls_back_as_before() {
        let probed = Probed::default();
        let mut target = candidate(
            Provider::OpenAI,
            "target",
            Some(1_000_000),
            Some(8192),
            Arc::default(),
        );
        target.client = Arc::new(RouteClient {
            model: "target".to_string(),
            route: None,
            default_tag: None,
            probed: Arc::clone(&probed),
        });
        let expected_identity = target.identity.clone();
        let client = ModelFallbackClient::new(
            vec![
                candidate(
                    Provider::OpenAI,
                    "primary",
                    Some(1_000_000),
                    Some(8192),
                    Arc::default(),
                ),
                target,
            ],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let switch = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&[]))
            .expect("a session without a level falls back as before");
        assert_eq!(switch.new_identity, expected_identity);
        assert_eq!(switch.request_policy.provider_params, None);
        assert!(switch.skipped_targets.is_empty());
        assert_eq!(
            *probed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![Some(ProviderParamsOverride::default())],
            "the probe carries the target's own params, with no effort field"
        );
    }

    /// A target is judged on what its client sends: a client that applies a
    /// default tag to a request without one is judged with that tag. A
    /// default tag that sets another provider-specific effort than the
    /// session's level is a conflict on that target, so it is skipped with
    /// the typed reason and never probed; the next target, whose client has
    /// no such default, is taken.
    #[test]
    fn a_target_whose_default_tag_conflicts_with_the_level_is_skipped() {
        use meerkat_core::lifecycle::run_primitive::{OpenAiProviderTag, ReasoningEffort};

        let route = || Some(account_route(&[EffortLevel::Low, EffortLevel::High]));
        let (conflicting, conflicting_probed) = leveled_target_with_default_tag(
            "conflicting",
            EffortLevel::High,
            route(),
            Some(OpenAiProviderTag {
                reasoning_effort: Some(ReasoningEffort::Low),
                ..Default::default()
            }),
        );
        let (accepting, _) = leveled_target("accepting", EffortLevel::High, route());
        let client = ModelFallbackClient::new(
            vec![leveled_primary(EffortLevel::High), conflicting, accepting],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let switch = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&[]))
            .expect("the target without a conflicting default is taken");
        assert_eq!(switch.new_identity.model, "accepting");
        let skipped = switch
            .skipped_targets
            .iter()
            .map(|target| (target.identity.model.as_str(), reason_name(target.reason)))
            .collect::<Vec<_>>();
        assert_eq!(
            skipped,
            vec![("conflicting", "reasoning_effort_unsupported".to_string())],
            "a default tag that sets another effort is a conflict on that target"
        );
        assert!(
            conflicting_probed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "a target skipped for the level is not probed"
        );
    }

    /// A default tag that does not touch the effort travels with the probe:
    /// the probe copy carries the client's own field beside the level, as a
    /// request on the target would. The switch still carries the neutral
    /// level and nothing of the default tag, which stays the client's.
    #[test]
    fn the_probe_carries_the_targets_default_tag_beside_the_level() {
        use meerkat_core::lifecycle::run_primitive::{OpenAiProviderTag, ProviderTag};
        use meerkat_core::model_profile::capabilities::OpenAiTextVerbosity;

        let (target, probed) = leveled_target_with_default_tag(
            "target",
            EffortLevel::High,
            Some(account_route(&[EffortLevel::Low, EffortLevel::High])),
            Some(OpenAiProviderTag {
                text_verbosity: Some(OpenAiTextVerbosity::Low),
                ..Default::default()
            }),
        );
        let client = ModelFallbackClient::new(
            vec![leveled_primary(EffortLevel::High), target],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let switch = client
            .prepare_model_fallback(&retryable_error(Provider::OpenAI), &request(&[]))
            .expect("an orthogonal default tag is no conflict");
        assert_eq!(
            switch.request_policy.provider_params,
            Some(level_only(EffortLevel::High)),
            "the sticky policy carries the neutral level alone"
        );

        let probed = probed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(probed.len(), 1, "one probe of the accepted target");
        let probe = probed[0].as_ref().expect("the probe carries params");
        assert_eq!(probe.reasoning_effort, None);
        let Some(ProviderTag::OpenAi(tag)) = probe.provider_tag.as_ref() else {
            panic!("the probe carries an OpenAI tag: {probe:?}");
        };
        assert_eq!(
            tag.text_verbosity,
            Some(OpenAiTextVerbosity::Low),
            "the probe carries the client's default field"
        );
        assert_eq!(
            serde_json::to_value(tag.reasoning_effort).ok(),
            Some(serde_json::json!("high")),
            "beside the level as the route's own field"
        );
    }

    /// A target served by a real provider adapter is judged by its model's
    /// catalog row on the adapter's own route, and probed with the resolved
    /// copy (the adapter refuses a request that still carries the neutral
    /// level): a level the row lists is taken and stays neutral in the
    /// switch; a level the row does not list is skipped with the typed
    /// reason.
    #[cfg(feature = "anthropic")]
    #[test]
    fn a_real_adapter_target_is_judged_by_its_catalog_row() {
        let catalog_target = |level: EffortLevel| {
            let model = "claude-sonnet-4-6";
            let mut target = anthropic_adapter_candidate(model);
            target.target_profile = meerkat_core::ModelRegistry::from_config(
                &meerkat_core::Config::default(),
                meerkat_models::canonical(),
            )
            .expect("the canonical registry")
            .profile_witness_for_provider(Provider::Anthropic, model)
            .expect("a catalog model");
            target.identity.provider_params = Some(level_only(level));
            target.request_policy.provider_params = Some(level_only(level));
            target
        };
        let failure = retryable_error(Provider::OpenAI);

        let listed = ModelFallbackClient::new(
            vec![
                leveled_primary(EffortLevel::High),
                catalog_target(EffortLevel::High),
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .unwrap();
        let switch = listed
            .prepare_model_fallback(&failure, &request(&[]))
            .expect("the row lists the level: the adapter target is taken");
        assert_eq!(
            switch.request_policy.provider_params,
            Some(level_only(EffortLevel::High))
        );

        let unlisted = ModelFallbackClient::new(
            vec![
                leveled_primary(EffortLevel::Xhigh),
                catalog_target(EffortLevel::Xhigh),
            ],
            cross_provider_policy(),
            Vec::new(),
            None,
        )
        .unwrap();
        let skipped = unlisted
            .prepare_model_fallback(&failure, &request(&[]))
            .expect_err("the row does not list the level");
        assert_eq!(skipped.len(), 1);
        assert_eq!(
            reason_name(skipped[0].reason),
            "reasoning_effort_unsupported"
        );
    }

    /// A refused level never starts a fallback: the refusal is no trigger,
    /// so the client proposes nothing and skips nothing, although a target
    /// that accepts the level is configured.
    #[test]
    fn a_refused_level_never_starts_a_fallback() {
        // Read from the wire form: the type is built only by the resolver.
        let refused: meerkat_core::ReasoningEffortRefusal =
            serde_json::from_value(serde_json::json!({
                "requested": "high", "provider": "openai", "model": "primary",
                "route": null, "reason": "unsupported_level",
                "supported": ["low"], "facts": "account",
            }))
            .expect("a refusal reads from its wire form");
        let refusal = AgentError::ReasoningEffortRefused(Box::new(refused));
        assert_eq!(model_fallback_trigger(&refusal), None);
        let (accepting, probed) = leveled_target(
            "accepting",
            EffortLevel::High,
            Some(account_route(&[EffortLevel::High])),
        );
        let client = ModelFallbackClient::new(
            vec![leveled_primary(EffortLevel::High), accepting],
            Default::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let skipped = client
            .prepare_model_fallback(&refusal, &request(&[]))
            .expect_err("a refusal proposes no switch");
        assert!(skipped.is_empty(), "and skips nothing: {skipped:?}");
        assert!(
            probed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
        );
    }
}
