//! Adapter from LlmClient to AgentLlmClient.

#[cfg(target_arch = "wasm32")]
use crate::tokio;
use async_trait::async_trait;
use futures::StreamExt;
use meerkat_core::lifecycle::run_primitive::{ProviderParamsOverride, ProviderTag};
use meerkat_core::schema::{CompiledSchema, SchemaError};
use meerkat_core::{
    AgentError, AgentEvent, AgentLlmClient, AgentLlmRequestAttempt, AssistantBlock,
    AssistantMessageId, LlmStreamResult, Message, OutputSchema, Provider, RefusedToolArguments,
    RequestAttemptAuthority, StopReason, ToolDef, Usage,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::sync::mpsc;

use crate::block_assembler::BlockAssembler;
use crate::error::LlmError;
use crate::types::{LlmClient, LlmDoneOutcome, LlmEvent, LlmRequest, PreparedLlmRequest};

/// A run event channel bound once, after the adapter was built.
///
/// A controller prepared before its session exists keeps its exact adapters;
/// the session's own channel reaches them through this slot when the prepared
/// controller is consumed. Clones share the slot. The first bind wins and a
/// later bind is refused, so the bound channel never changes.
#[derive(Clone, Default)]
pub struct LateEventChannel(Arc<std::sync::OnceLock<mpsc::Sender<AgentEvent>>>);

impl LateEventChannel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind `event_tx` once. `false` when a channel was already bound; the
    /// first one stays.
    pub fn bind(&self, event_tx: mpsc::Sender<AgentEvent>) -> bool {
        self.0.set(event_tx).is_ok()
    }

    /// Whether a channel has been bound.
    pub fn is_bound(&self) -> bool {
        self.0.get().is_some()
    }

    fn get(&self) -> Option<&mpsc::Sender<AgentEvent>> {
        self.0.get()
    }
}

impl std::fmt::Debug for LateEventChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LateEventChannel")
            .field("bound", &self.is_bound())
            .finish()
    }
}

/// Shared adapter for streaming LLM clients.
#[derive(Clone)]
pub struct LlmClientAdapter {
    client: Arc<dyn LlmClient>,
    model: String,
    /// Canonical provider identity selected by the owning factory/session.
    ///
    /// Raw clients are replaceable transport mechanics (including deterministic
    /// test doubles); they must not fork the durable provider identity that
    /// owns request policy and capability projection.
    provider: Provider,
    /// Optional channel to emit streaming text deltas.
    event_tx: Option<mpsc::Sender<AgentEvent>>,
    /// The run channel bound after construction, used only when `event_tx`
    /// is absent.
    late_event_tx: Option<LateEventChannel>,
    /// Default typed per-request provider-specific knobs. Overridden on
    /// a per-call basis when [`AgentLlmClient::stream_response`] is
    /// invoked with `Some(provider_params)`.
    provider_params: Option<ProviderTag>,
    /// Per-interaction event tap for streaming events to subscribers.
    event_tap: meerkat_core::EventTap,
    /// Helper streams expose diagnostics without projecting their content as
    /// the parent assistant's streaming output.
    operation_observation_events_only: bool,
    /// True after this adapter emitted user-visible streaming output for the
    /// current call. The agent retry loop reads this to avoid cross-model
    /// fallback after partial output has escaped.
    stream_output_observed: Arc<AtomicBool>,
    /// Monotonic count of raw provider stream events (visible or not),
    /// bumped on every yielded item. The agent loop's stream-inactivity
    /// watchdog compares snapshots of this count to detect a hung stream.
    stream_activity: Arc<AtomicU64>,
}

impl LlmClientAdapter {
    pub fn new(client: Arc<dyn LlmClient>, model: String) -> Self {
        let provider = client.provider();
        Self::new_bound(client, model, provider, None)
    }

    /// Bind a raw transport client to the canonical provider identity selected
    /// by the owning factory/session.
    pub fn try_for_provider_identity(
        client: Arc<dyn LlmClient>,
        model: String,
        provider: Provider,
    ) -> Result<Self, LlmError> {
        Self::validate_provider_binding(client.provider(), provider, &model)?;
        Ok(Self::new_bound(client, model, provider, None))
    }

    fn validate_provider_binding(
        client_provider: Provider,
        provider: Provider,
        model: &str,
    ) -> Result<(), LlmError> {
        if matches!(client_provider, Provider::Other) || client_provider == provider {
            return Ok(());
        }
        Err(LlmError::InvalidRequest {
            message: format!(
                "raw LLM client provider '{}' cannot back canonical identity '{}:{model}'",
                client_provider.as_str(),
                provider.as_str(),
            ),
        })
    }

    /// Project host-declared usage from a provider-agnostic raw client onto
    /// the canonical identity that owns this adapter.
    ///
    /// `Provider::Other` is the explicit wildcard accepted by
    /// [`Self::validate_provider_binding`]. A wildcard client cannot author a
    /// concrete provider identity, so its host-declared accounting inherits
    /// the canonical provider selected by the owning factory/session. Concrete
    /// provider evidence, provider-authored conventions, and model mismatches
    /// remain untouched so the core identity validator can reject them.
    fn project_wildcard_host_declared_usage(
        &self,
        usage: meerkat_core::TurnUsage,
    ) -> meerkat_core::TurnUsage {
        let accounting = usage.accounting();
        let should_project = self.client.provider() == Provider::Other
            && self.provider != Provider::Other
            && accounting.provider == Provider::Other
            && accounting.model == self.model
            && accounting.convention
                == meerkat_core::PresentedTokenConvention::HostDeclaredInclusiveInputTotal;
        if !should_project {
            return usage;
        }

        let raw_usage = usage.as_usage().clone();
        let mut accounting = accounting.clone();
        accounting.provider = self.provider;
        accounting.model.clone_from(&self.model);
        meerkat_core::TurnUsage::new(raw_usage, accounting)
    }

    fn new_bound(
        client: Arc<dyn LlmClient>,
        model: String,
        provider: Provider,
        event_tx: Option<mpsc::Sender<AgentEvent>>,
    ) -> Self {
        Self {
            client,
            model,
            provider,
            event_tx,
            late_event_tx: None,
            provider_params: None,
            event_tap: meerkat_core::new_event_tap(),
            operation_observation_events_only: false,
            stream_output_observed: Arc::new(AtomicBool::new(false)),
            stream_activity: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Create an adapter with streaming event support.
    pub fn with_event_channel(
        client: Arc<dyn LlmClient>,
        model: String,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Self {
        let provider = client.provider();
        Self::new_bound(client, model, provider, Some(event_tx))
    }

    /// Create an identity-bound adapter with streaming event support.
    pub fn try_with_event_channel_for_provider_identity(
        client: Arc<dyn LlmClient>,
        model: String,
        provider: Provider,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<Self, LlmError> {
        Self::validate_provider_binding(client.provider(), provider, &model)?;
        Ok(Self::new_bound(client, model, provider, Some(event_tx)))
    }

    /// Create an identity-bound adapter whose run channel is bound later,
    /// once, through `late_event_tx` (see [`LateEventChannel`]).
    pub fn try_with_late_event_channel_for_provider_identity(
        client: Arc<dyn LlmClient>,
        model: String,
        provider: Provider,
        late_event_tx: LateEventChannel,
    ) -> Result<Self, LlmError> {
        Self::validate_provider_binding(client.provider(), provider, &model)?;
        let mut adapter = Self::new_bound(client, model, provider, None);
        adapter.late_event_tx = Some(late_event_tx);
        Ok(adapter)
    }

    /// Publish one live event to the interaction tap (best effort) and then
    /// to the run's event channel, in that order, like the agent loop does.
    async fn publish(&self, event: AgentEvent) {
        if self.operation_observation_events_only
            && !matches!(event, AgentEvent::OperationObservationFailed { .. })
        {
            return;
        }
        meerkat_core::tap_try_send(&self.event_tap, &event);
        let event_tx = self
            .event_tx
            .as_ref()
            .or_else(|| self.late_event_tx.as_ref().and_then(LateEventChannel::get));
        if let Some(tx) = event_tx {
            let _ = tx.send(event).await;
        }
    }

    fn mark_visible_stream_output(&self, text: &str) {
        if !text.trim().is_empty() {
            self.stream_output_observed.store(true, Ordering::SeqCst);
        }
    }

    /// Set default typed provider-specific parameters to apply on every
    /// request. Per-call typed overrides from
    /// [`AgentLlmClient::stream_response`] take precedence when present.
    pub fn with_provider_params(mut self, params: Option<ProviderTag>) -> Self {
        self.provider_params = params;
        self
    }

    /// Set the event tap for interaction-scoped streaming.
    pub fn with_event_tap(mut self, tap: meerkat_core::EventTap) -> Self {
        self.event_tap = tap;
        self
    }

    /// Share the parent's current interaction tap and optional channel for
    /// operation-observation diagnostics only. Helper content stays in the
    /// helper result instead of appearing as parent assistant output.
    pub fn with_operation_observation_events(
        mut self,
        tap: meerkat_core::EventTap,
        event_tx: Option<mpsc::Sender<AgentEvent>>,
    ) -> Self {
        self.event_tap = tap;
        self.event_tx = event_tx;
        self.operation_observation_events_only = true;
        self
    }

    fn strip_non_object_provider_tool_overrides(tag: ProviderTag) -> ProviderTag {
        match tag {
            ProviderTag::Anthropic(mut tag) => {
                if tag
                    .web_search
                    .as_ref()
                    .is_some_and(|body| !body.as_value().is_object())
                {
                    tag.web_search = None;
                }
                ProviderTag::Anthropic(tag)
            }
            ProviderTag::OpenAi(mut tag) => {
                if tag
                    .web_search
                    .as_ref()
                    .is_some_and(|body| !body.as_value().is_object())
                {
                    tag.web_search = None;
                }
                ProviderTag::OpenAi(tag)
            }
            ProviderTag::Gemini(mut tag) => {
                if tag
                    .google_search
                    .as_ref()
                    .is_some_and(|body| !body.as_value().is_object())
                {
                    tag.google_search = None;
                }
                ProviderTag::Gemini(tag)
            }
            other => other,
        }
    }

    fn apply_generic_provider_overrides(
        &self,
        tag: Option<ProviderTag>,
        params: Option<&ProviderParamsOverride>,
    ) -> Option<ProviderTag> {
        let Some(params) = params else {
            return tag;
        };

        match self.provider {
            Provider::Anthropic if params.thinking_budget_tokens.is_some() => match tag {
                Some(ProviderTag::Anthropic(mut tag)) => {
                    tag.thinking_budget_tokens = params.thinking_budget_tokens;
                    Some(ProviderTag::Anthropic(tag))
                }
                None => Some(ProviderTag::Anthropic(
                    meerkat_core::lifecycle::run_primitive::AnthropicProviderTag {
                        thinking_budget_tokens: params.thinking_budget_tokens,
                        ..Default::default()
                    },
                )),
                other => other,
            },
            Provider::Gemini
                if params.top_p.is_some() || params.thinking_budget_tokens.is_some() =>
            {
                match tag {
                    Some(ProviderTag::Gemini(mut tag)) => {
                        if let Some(top_p) = params.top_p {
                            tag.top_p = Some(top_p);
                        }
                        if let Some(budget) = params.thinking_budget_tokens {
                            tag.thinking_budget = Some(budget);
                        }
                        Some(ProviderTag::Gemini(tag))
                    }
                    None => Some(ProviderTag::Gemini(
                        meerkat_core::lifecycle::run_primitive::GeminiProviderTag {
                            top_p: params.top_p,
                            thinking_budget: params.thinking_budget_tokens,
                            ..Default::default()
                        },
                    )),
                    other => other,
                }
            }
            // Explicit no-op arms: these providers (and the unmatched-guard
            // Anthropic/Gemini cases) carry no generic override here.
            Provider::Anthropic
            | Provider::Gemini
            | Provider::OpenAI
            | Provider::SelfHosted
            | Provider::Other => tag,
        }
    }

    /// Build the exact raw-provider request used by both pressure observation
    /// and streaming. Keeping this projection in one helper prevents the
    /// compaction witness from drifting from the eventual provider call.
    fn build_request(
        &self,
        messages: &[Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<PreparedLlmRequest, AgentError> {
        // A request that still carries the provider-neutral reasoning effort
        // level was never resolved for the route this client serves. Every
        // provider request is built here, so a path that forgets to resolve
        // the level fails loudly instead of sending a request without it.
        if provider_params.is_some_and(|params| params.reasoning_effort.is_some()) {
            return Err(AgentError::InternalError(
                "reasoning_effort reached the provider adapter unresolved".to_string(),
            ));
        }
        let effective_params = provider_params
            .and_then(|params| params.provider_tag.clone())
            .or_else(|| self.provider_params.clone());
        let effective_params =
            self.apply_generic_provider_overrides(effective_params, provider_params);
        let effective_params = effective_params.map(Self::strip_non_object_provider_tool_overrides);
        // The per-call host override intentionally wins. Hosts use this
        // escape hatch to raise Fable 5's output allowance while older config
        // surfaces are being migrated.
        let effective_max_tokens = provider_params
            .and_then(|params| params.max_output_tokens)
            .unwrap_or(max_tokens);
        let effective_temperature = provider_params
            .and_then(|params| params.temperature)
            .or(temperature);
        let projection = self
            .client
            .project_replay_request(messages)
            .map_err(|error| error.into_agent_error(self.provider.as_str()))?;
        // A reasoning effort level that was resolved for a route is sent on
        // that route only. The request carries what the client observed
        // about its route when the level was resolved; the route this
        // projection is bound to must be the same one. A difference means
        // the route changed in between: the request is refused as a route
        // change, so the agent prepares it again and resolves the level for
        // the route as it is now.
        if let Some(witness) =
            provider_params.and_then(|params| params.reasoning_route_witness.as_deref())
            && self.client.reasoning_route_of(&projection).as_ref() != Some(witness)
        {
            return Err(LlmError::AuthorizationRouteChanged {
                message: "the route changed after the reasoning effort level was resolved for it"
                    .to_string(),
            }
            .into_agent_error(self.provider.as_str()));
        }

        Ok(PreparedLlmRequest::from_projection(
            LlmRequest {
                model: self.model.clone(),
                messages: Vec::new(),
                tools: tools.to_vec(),
                max_tokens: effective_max_tokens,
                temperature: effective_temperature,
                stop_sequences: None,
                provider_params: effective_params,
                tool_choice: provider_params
                    .and_then(|params| params.tool_choice.clone())
                    .unwrap_or_default(),
            },
            projection,
        ))
    }

    /// Stream one prepared request, publishing its live events.
    ///
    /// `assistant_message_id` is the core-minted identity of the assistant
    /// message this provider turn commits; every message-scoped live event
    /// (`TextDelta`, `ReasoningDelta`, `ReasoningComplete`,
    /// `ServerToolContent`) carries it on both the event channel and the tap.
    /// `None` marks output that is not a transcript assistant message (the
    /// legacy [`AgentLlmClient::stream_response`] path, used by the compaction
    /// summary call). The id is event metadata only and never reaches the
    /// provider request.
    async fn stream_prepared_response(
        &self,
        request: &PreparedLlmRequest,
        canonical_messages: &[Message],
        assistant_message_id: Option<AssistantMessageId>,
    ) -> Result<LlmStreamResult, AgentError> {
        let cache_breakpoint_claims = self
            .client
            .prepared_cache_breakpoints(request, canonical_messages)
            .map_err(|error| error.into_agent_error(self.provider.as_str()))?;
        if let Some(counter) = request.model_request_counter()
            && !self.client.counts_model_requests(request)
        {
            counter.mark_unobserved();
        }
        let mut stream = self.client.stream_prepared(request);
        let mut assembler = BlockAssembler::new();
        // Completed tool calls whose arguments could not be carried into
        // their blocks. The caller answers each in place of dispatching it.
        let mut refused_tool_arguments = Vec::new();
        // The ids of the blocks whose provider tool content was kept as its
        // JSON text when its event arrived. Final blocks that carry such
        // content again are settled without a second warning.
        let mut content_kept_as_text: Vec<Option<String>> = Vec::new();
        let mut reasoning_started = false;
        let mut stop_reason = StopReason::EndTurn;
        let mut stop_detail = None;
        let mut usage = Usage::default();
        let mut saw_done = false;

        while let Some(result) = stream.next().await {
            self.stream_activity.fetch_add(1, Ordering::SeqCst);
            match result {
                Ok(event) => match event {
                    LlmEvent::AssistantOutput { mut blocks } => {
                        keep_final_provider_tool_content_as_text(
                            &mut blocks,
                            &mut content_kept_as_text,
                        )
                        .map_err(provider_tool_content_not_kept)?;
                        assembler = BlockAssembler::from_final_blocks(blocks);
                        reasoning_started = false;
                        // The final blocks replace what was assembled so
                        // far, and the refusals recorded for it with it.
                        refused_tool_arguments.clear();
                    }
                    LlmEvent::TextDelta { delta, meta } => {
                        assembler.on_text_delta(&delta, meta);
                        self.mark_visible_stream_output(&delta);
                        self.publish(AgentEvent::TextDelta {
                            delta,
                            assistant_message_id,
                        })
                        .await;
                    }
                    LlmEvent::ReasoningDelta { delta } => {
                        if !reasoning_started {
                            reasoning_started = true;
                            assembler.on_reasoning_start();
                        }
                        self.mark_visible_stream_output(&delta);
                        if let Err(error) = assembler.on_reasoning_delta(&delta) {
                            tracing::warn!(?error, "orphaned reasoning delta");
                        }
                        self.publish(AgentEvent::ReasoningDelta {
                            delta,
                            assistant_message_id,
                        })
                        .await;
                    }
                    LlmEvent::ReasoningComplete { text, meta } => {
                        self.mark_visible_stream_output(&text);
                        if !reasoning_started {
                            assembler.on_reasoning_start();
                            let _ = assembler.on_reasoning_delta(&text);
                        }
                        let reasoning_text = assembler.current_reasoning_text();
                        assembler.on_reasoning_complete(meta);
                        reasoning_started = false;
                        self.mark_visible_stream_output(&reasoning_text);
                        self.publish(AgentEvent::ReasoningComplete {
                            content: reasoning_text,
                            assistant_message_id,
                        })
                        .await;
                    }
                    LlmEvent::ToolCallDelta {
                        id,
                        name,
                        args_delta,
                    } => {
                        if let Err(error) =
                            assembler.on_tool_call_delta(&id, name.as_deref(), &args_delta)
                        {
                            if matches!(
                                error,
                                crate::block_assembler::StreamAssemblyError::OrphanedToolDelta(_)
                            ) {
                                let _ = assembler.on_tool_call_start(id.clone());
                                if let Err(error) =
                                    assembler.on_tool_call_delta(&id, name.as_deref(), &args_delta)
                                {
                                    tracing::warn!(?error, "orphaned tool delta");
                                }
                            } else {
                                tracing::warn!(?error, "tool delta error");
                            }
                        }
                    }
                    LlmEvent::ToolCallComplete {
                        id,
                        name,
                        args,
                        meta,
                    } => {
                        let args_raw = match carried_tool_arguments(&id, &args) {
                            Ok(raw) => raw,
                            Err(refused) => {
                                // The call's block gets `null`, never an
                                // empty object: nothing that reads the block
                                // without the refusal takes it for a call
                                // without arguments. The refused arguments
                                // are dropped here; the report holds their
                                // size only.
                                refused_tool_arguments.push(refused);
                                Box::<serde_json::value::RawValue>::default()
                            }
                        };
                        let _ = assembler.on_tool_call_complete(id, name, args_raw, meta);
                    }
                    LlmEvent::ServerToolContent {
                        id,
                        kind,
                        mut content,
                        meta,
                    } => {
                        // Content that uses a key the JSON layer reserves
                        // for itself is kept as its JSON text before
                        // anything carries it: the block and the published
                        // event hold the same string.
                        if let Some(content_bytes) =
                            meerkat_core::ReservedJsonKey::keep_provider_tool_content_as_text(
                                &mut content,
                            )
                            .map_err(provider_tool_content_not_kept)?
                        {
                            meerkat_core::ReservedJsonKey::warn_provider_tool_content_kept_as_text(
                                &kind,
                                content_bytes,
                            );
                            content_kept_as_text.push(id.clone());
                        }
                        let event_id = id.clone();
                        assembler.on_server_tool_content(id, kind.clone(), content.clone(), meta);
                        self.publish(AgentEvent::ServerToolContent {
                            id: event_id,
                            kind,
                            content,
                            assistant_message_id,
                        })
                        .await;
                    }
                    LlmEvent::UsageUpdate { usage: update } => {
                        usage = self
                            .project_wildcard_host_declared_usage(update)
                            .into_inner();
                    }
                    LlmEvent::OperationObservationFailed {
                        operation_id,
                        phase,
                    } => {
                        self.publish(AgentEvent::OperationObservationFailed {
                            operation_id,
                            phase,
                        })
                        .await;
                    }
                    LlmEvent::WireLiveness => {}
                    LlmEvent::Done { outcome } => match outcome {
                        LlmDoneOutcome::Success {
                            stop_reason: completed_reason,
                            stop_detail: completed_detail,
                        } => {
                            saw_done = true;
                            stop_reason = completed_reason;
                            stop_detail = completed_detail;
                        }
                        LlmDoneOutcome::Error { error } => {
                            return Err(error.into_agent_error(self.provider.as_str()));
                        }
                    },
                },
                Err(error) => {
                    return Err(error.into_agent_error(self.provider.as_str()));
                }
            }
        }
        // A stream that ends without its terminal event is truncated, whatever
        // the client: its partial blocks are never assembled into a result,
        // so nothing of the attempt reaches the transcript and the retry
        // replays the turn (provider clients already wrap their streams in
        // `ensure_terminal_done`; this keeps the guarantee at the one point
        // every provider passes through).
        if !saw_done {
            let error = LlmError::IncompleteResponse {
                message: "Stream ended without Done event".to_string(),
            };
            return Err(AgentError::llm(
                self.provider.as_str(),
                error.failure_reason(),
                error.to_string(),
            ));
        }
        if reasoning_started {
            let reasoning_text = assembler.current_reasoning_text();
            assembler.on_reasoning_complete(None);
            self.mark_visible_stream_output(&reasoning_text);
            self.publish(AgentEvent::ReasoningComplete {
                content: reasoning_text,
                assistant_message_id,
            })
            .await;
        }
        Ok(
            LlmStreamResult::new(assembler.finalize(), stop_reason, usage)
                .with_cache_breakpoint_claims(cache_breakpoint_claims)
                .with_stop_detail(stop_detail)
                .with_refused_tool_arguments(refused_tool_arguments),
        )
    }
}

/// The arguments of the completed tool call `tool_use_id` as the JSON text
/// its block carries, or the call as refused: an object in the arguments
/// uses a key the JSON layer reserves for itself
/// ([`meerkat_core::ToolArgumentsRefusal`]), or they cannot be written as
/// JSON text.
fn carried_tool_arguments(
    tool_use_id: &str,
    args: &serde_json::Value,
) -> Result<Box<serde_json::value::RawValue>, RefusedToolArguments> {
    if let Some(refused) = RefusedToolArguments::of_value(tool_use_id, args) {
        return Err(refused);
    }
    serde_json::value::to_raw_value(args)
        .map_err(|_| RefusedToolArguments::not_json(tool_use_id, args))
}

/// Keep the provider tool content of a response's final blocks as its JSON
/// text where it uses a key the JSON layer reserves for itself
/// ([`meerkat_core::ReservedJsonKey::keep_provider_tool_content_as_text`]).
///
/// `already_warned` holds the ids of the blocks whose content was kept as
/// text when its event arrived. A final block that carries such content
/// again takes its id from there and is settled without a second warning;
/// any other block kept as text here is logged once.
fn keep_final_provider_tool_content_as_text(
    blocks: &mut [AssistantBlock],
    already_warned: &mut Vec<Option<String>>,
) -> Result<(), serde_json::Error> {
    for block in blocks {
        let AssistantBlock::ServerToolContent {
            id, kind, content, ..
        } = block
        else {
            continue;
        };
        let Some(content_bytes) =
            meerkat_core::ReservedJsonKey::keep_provider_tool_content_as_text(content)?
        else {
            continue;
        };
        match already_warned.iter().position(|warned| warned == id) {
            Some(position) => {
                already_warned.swap_remove(position);
            }
            None => meerkat_core::ReservedJsonKey::warn_provider_tool_content_kept_as_text(
                kind,
                content_bytes,
            ),
        }
    }
    Ok(())
}

/// Provider tool content could not be written as the JSON text it is kept
/// as. A JSON value is always written, so this is a fault of the process,
/// and nothing of the response is carried on.
fn provider_tool_content_not_kept(error: serde_json::Error) -> AgentError {
    AgentError::InternalError(format!(
        "failed to keep provider tool content as its JSON text: {error}"
    ))
}

struct LlmClientAdapterAttempt {
    adapter: Arc<LlmClientAdapter>,
    request: PreparedLlmRequest,
    canonical_messages: Arc<Vec<Message>>,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentLlmRequestAttempt for LlmClientAdapterAttempt {
    fn request_pressure(
        &self,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, AgentError> {
        self.adapter
            .client
            .prepared_request_pressure(&self.request)
            .map_err(|error| error.into_agent_error(self.adapter.provider.as_str()))
    }

    async fn stream_response(
        &self,
        assistant_message_id: AssistantMessageId,
    ) -> Result<LlmStreamResult, AgentError> {
        self.adapter
            .stream_prepared_response(
                &self.request,
                &self.canonical_messages,
                Some(assistant_message_id),
            )
            .await
    }

    async fn stream_response_counted(
        &self,
        assistant_message_id: AssistantMessageId,
        counter: &meerkat_core::ModelRequestCounter,
    ) -> Result<LlmStreamResult, AgentError> {
        let request = self
            .request
            .clone()
            .with_model_request_counter(counter.clone());
        self.adapter
            .stream_prepared_response(
                &request,
                &self.canonical_messages,
                Some(assistant_message_id),
            )
            .await
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentLlmClient for LlmClientAdapter {
    async fn prepare_controller_credential(&self) -> Result<(), meerkat_core::auth::AuthError> {
        let selected = self
            .controller_model_selection()
            .ok_or(meerkat_core::auth::AuthError::StaleCredential)?;
        self.client.prepare_controller_credential().await?;
        if self.controller_model_selection().as_ref() != Some(&selected) {
            return Err(meerkat_core::auth::AuthError::StaleCredential);
        }
        Ok(())
    }

    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        let selection = self.client.controller_model_selection()?;
        (selection.model() == self.model && selection.provider() == self.provider)
            .then_some(selection)
    }

    fn controller_model_facts(
        &self,
    ) -> Result<meerkat_core::ControllerModelFacts, meerkat_core::ControllerFactsUnavailable> {
        let selection = self
            .controller_model_selection()
            .ok_or(meerkat_core::ControllerFactsUnavailable)?;
        let route = self.client.plain_model_route(&self.model)?;
        Ok(meerkat_core::ControllerModelFacts::new(
            selection,
            Arc::from(route.endpoint()),
            Arc::from(route.wire_model()),
        ))
    }

    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        self.client.reasoning_route()
    }

    fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
        self.client.on_reasoning_effort_unavailable()
    }

    async fn refresh_reasoning_effort_source(&self) {
        self.client.refresh_reasoning_effort_source().await;
    }

    /// The tag this adapter was configured with: it is applied to every
    /// request that carries no tag of its own.
    fn default_provider_tag(&self) -> Option<ProviderTag> {
        self.provider_params.clone()
    }

    fn pin_controller(self: Arc<Self>) -> Option<meerkat_core::ControllerModelClient> {
        let selection = self.controller_model_selection()?;
        Some(meerkat_core::ControllerModelClient::new(selection, self))
    }

    async fn stream_response_authorized(
        &self,
        messages: &[Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
        authorization: Option<meerkat_core::LlmRequestAuthorization>,
    ) -> Result<LlmStreamResult, AgentError> {
        // A request-local call commits no transcript message: it is the
        // agent's own work whatever its last input is.
        let request = self
            .build_request(messages, tools, max_tokens, temperature, provider_params)?
            .with_authorization(authorization)
            .agent_initiated();
        self.stream_prepared_response(&request, messages, None)
            .await
    }

    async fn stream_response_authorized_counted(
        &self,
        messages: &[Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
        authorization: Option<meerkat_core::LlmRequestAuthorization>,
        counter: &meerkat_core::ModelRequestCounter,
    ) -> Result<LlmStreamResult, AgentError> {
        let request = self
            .build_request(messages, tools, max_tokens, temperature, provider_params)?
            .with_authorization(authorization)
            .with_model_request_counter(counter.clone())
            .agent_initiated();
        self.stream_prepared_response(&request, messages, None)
            .await
    }

    fn prepare_request_attempt_authorized(
        self: Arc<Self>,
        messages: Arc<Vec<Message>>,
        tools: Arc<[Arc<ToolDef>]>,
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<ProviderParamsOverride>,
        authorization: Option<meerkat_core::LlmRequestAuthorization>,
    ) -> Result<Arc<dyn AgentLlmRequestAttempt>, AgentError> {
        let request = self
            .build_request(
                messages.as_slice(),
                tools.as_ref(),
                max_tokens,
                temperature,
                provider_params.as_ref(),
            )?
            .with_authorization(authorization);
        Ok(Arc::new(LlmClientAdapterAttempt {
            adapter: self,
            request,
            canonical_messages: messages,
        }))
    }

    fn prepare_request_attempt(
        self: Arc<Self>,
        messages: Arc<Vec<Message>>,
        tools: Arc<[Arc<ToolDef>]>,
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<ProviderParamsOverride>,
    ) -> Result<Arc<dyn AgentLlmRequestAttempt>, AgentError> {
        let request = self.build_request(
            messages.as_slice(),
            tools.as_ref(),
            max_tokens,
            temperature,
            provider_params.as_ref(),
        )?;
        Ok(Arc::new(LlmClientAdapterAttempt {
            adapter: self,
            request,
            canonical_messages: messages,
        }))
    }

    fn request_attempt_authority(&self) -> RequestAttemptAuthority {
        RequestAttemptAuthority::Unified
    }

    async fn stream_response(
        &self,
        messages: &[Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        let request =
            self.build_request(messages, tools, max_tokens, temperature, provider_params)?;
        // The legacy split path has no assistant message identity: it serves
        // non-transcript calls such as the compaction summary.
        self.stream_prepared_response(&request, messages, None)
            .await
    }

    fn request_pressure(
        &self,
        messages: &[Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, AgentError> {
        let request =
            self.build_request(messages, tools, max_tokens, temperature, provider_params)?;
        self.client
            .prepared_request_pressure(&request)
            .map_err(|error| error.into_agent_error(self.provider.as_str()))
    }

    fn target_cache_lowering_capabilities(
        &self,
        issuer: &meerkat_core::TargetCacheLoweringIssuer,
        messages: &[Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<Vec<meerkat_core::TargetCacheLoweringCapability>, AgentError> {
        let request =
            self.build_request(messages, tools, max_tokens, temperature, provider_params)?;
        self.client
            .prepared_cache_breakpoints(&request, messages)
            .map_err(|error| error.into_agent_error(self.provider.as_str()))?
            .into_iter()
            .map(|evidence| {
                issuer.mint(evidence).map_err(|error| {
                    AgentError::InternalError(format!(
                        "target cache lowering produced invalid evidence: {error}"
                    ))
                })
            })
            .collect()
    }

    fn provider(&self) -> meerkat_core::Provider {
        self.provider
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn fork_noncommitting_live_bridge(&self) -> Result<Arc<dyn AgentLlmClient>, AgentError> {
        let mut fork = Self::new_bound(
            Arc::clone(&self.client),
            self.model.clone(),
            self.provider,
            None,
        );
        fork.provider_params = self.provider_params.clone();
        Ok(Arc::new(fork))
    }

    fn begin_stream_output_observation(&self) {
        self.stream_output_observed.store(false, Ordering::SeqCst);
    }

    fn stream_output_observed(&self) -> bool {
        self.stream_output_observed.load(Ordering::SeqCst)
    }

    fn stream_activity_count(&self) -> Option<u64> {
        Some(self.stream_activity.load(Ordering::SeqCst))
    }

    fn compile_schema(&self, output_schema: &OutputSchema) -> Result<CompiledSchema, SchemaError> {
        self.client.compile_schema(output_schema)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LlmError, LlmStream};
    use futures::stream;
    use meerkat_core::{
        AssistantBlock, AssistantImageId, BlobId, BlobRef, MediaType, ProviderImageMetadata,
        RevisedPromptDisposition, UserMessage,
    };
    use std::sync::Mutex;

    struct ProjectionClient {
        seen: Arc<Mutex<Option<Vec<Message>>>>,
    }

    struct ScriptedClient {
        events: Vec<Result<LlmEvent, LlmError>>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    impl LlmClient for ProjectionClient {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages
                .iter()
                .filter(|message| {
                    !matches!(
                        message,
                        Message::BlockAssistant(assistant)
                            if assistant
                                .blocks
                                .iter()
                                .any(|block| matches!(block, AssistantBlock::Image { .. }))
                    )
                })
                .cloned()
                .collect())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let mut seen = match self.seen.lock() {
                Ok(seen) => seen,
                Err(err) => {
                    return Box::pin(stream::iter([Err(LlmError::Unknown {
                        message: format!("seen lock poisoned: {err}"),
                    })]));
                }
            };
            *seen = Some(request.messages.clone());
            Box::pin(stream::iter([
                Ok(LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                }),
            ]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    impl LlmClient for ScriptedClient {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, _request: &'a LlmRequest) -> LlmStream<'a> {
            Box::pin(stream::iter(self.events.clone()))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn counted_transport_adapter_tracks_sends_without_a_usage_event() -> Result<(), String> {
        // A cached answer needs no dispatch; a fresh answer needs one. Both
        // have identical stream events, and neither has a usage update.
        struct ObservedReply {
            reply: ScriptedClient,
            cached: bool,
        }

        #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
        impl LlmClient for ObservedReply {
            fn project_replay_messages(
                &self,
                messages: &[Message],
            ) -> Result<Vec<Message>, LlmError> {
                self.reply.project_replay_messages(messages)
            }

            fn counts_model_requests(&self, _: &PreparedLlmRequest) -> bool {
                true
            }

            fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
                assert!(request.authorization().is_none());
                if !self.cached
                    && let Some(counter) = request.model_request_counter()
                {
                    counter.record_dispatch();
                }
                self.stream(request.request())
            }

            fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
                self.reply.stream(request)
            }

            fn provider(&self) -> Provider {
                self.reply.provider()
            }

            async fn health_check(&self) -> Result<(), LlmError> {
                Ok(())
            }
        }

        let reply = || ScriptedClient {
            events: vec![
                Ok(LlmEvent::TextDelta {
                    delta: "answer".into(),
                    meta: None,
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                }),
            ],
        };
        let cases: [(Arc<dyn LlmClient>, Option<u64>); 3] = [
            (
                Arc::new(ObservedReply {
                    reply: reply(),
                    cached: true,
                }),
                Some(0),
            ),
            (
                Arc::new(ObservedReply {
                    reply: reply(),
                    cached: false,
                }),
                Some(1),
            ),
            (Arc::new(reply()), None),
        ];
        for (client, expected) in cases {
            let adapter = Arc::new(LlmClientAdapter::new(client, "test-model".into()));
            let counter = meerkat_core::ModelRequestCounter::default();
            let messages = Arc::new(vec![Message::User(UserMessage::text("hello"))]);
            let attempt = adapter
                .clone()
                .prepare_request_attempt(messages.clone(), Arc::from([]), 32, None, None)
                .map_err(|error| error.to_string())?;
            let ordinary = attempt
                .stream_response_counted(scripted_message_id()?, &counter)
                .await
                .map_err(|error| error.to_string())?;
            assert!(ordinary.usage().provider_accounting.is_none());
            assert_eq!(counter.count(), expected);
            let summary = adapter
                .stream_response_authorized_counted(&messages, &[], 32, None, None, None, &counter)
                .await
                .map_err(|error| error.to_string())?;
            assert!(summary.usage().provider_accounting.is_none());
            assert_eq!(counter.count(), expected.map(|sends| sends * 2));
        }
        Ok(())
    }

    fn assistant_image_block() -> AssistantBlock {
        AssistantBlock::Image {
            image_id: AssistantImageId::new(meerkat_core::time_compat::new_uuid_v7()),
            blob_ref: BlobRef {
                blob_id: BlobId::from("blob-1"),
                media_type: "image/png".to_string(),
            },
            media_type: MediaType::new("image/png"),
            width: 64,
            height: 64,
            revised_prompt: RevisedPromptDisposition::NotRequested,
            meta: ProviderImageMetadata::NotEmitted,
        }
    }

    #[test]
    fn identity_bound_adapter_projects_canonical_provider() -> Result<(), String> {
        let adapter = LlmClientAdapter::try_for_provider_identity(
            Arc::new(ScriptedClient { events: Vec::new() }),
            "claude-sonnet-4-5".to_string(),
            Provider::Anthropic,
        )
        .map_err(|error| error.to_string())?;

        assert_eq!(adapter.provider(), Provider::Anthropic);
        assert_eq!(adapter.model(), "claude-sonnet-4-5");
        Ok(())
    }

    #[test]
    fn openai_generic_top_p_preserves_existing_omission() -> Result<(), String> {
        for model in ["gpt-6-astra", "gpt-5.5"] {
            let adapter = LlmClientAdapter::try_for_provider_identity(
                Arc::new(crate::TestClient::for_provider(Provider::OpenAI)),
                model.to_string(),
                Provider::OpenAI,
            )
            .map_err(|error| error.to_string())?;
            let params = ProviderParamsOverride {
                top_p: Some(0.8),
                ..Default::default()
            };
            let prepared = adapter
                .build_request(&[], &[], 1024, None, Some(&params))
                .map_err(|error| error.to_string())?;
            assert!(prepared.request().provider_params.is_none());
            assert_eq!(params.top_p, Some(0.8));
        }
        Ok(())
    }

    #[test]
    fn identity_bound_adapter_rejects_conflicting_fixed_provider() -> Result<(), String> {
        let error = match LlmClientAdapter::try_for_provider_identity(
            Arc::new(crate::TestClient::for_provider(Provider::OpenAI)),
            "claude-sonnet-4-5".to_string(),
            Provider::Anthropic,
        ) {
            Err(error) => error,
            Ok(_) => return Err("fixed OpenAI client must not bind as Anthropic".to_string()),
        };

        assert!(error.to_string().contains("cannot back canonical identity"));
        Ok(())
    }

    /// A client that does not implement the route accessor reports no route,
    /// and the adapter reports none for it.
    #[test]
    fn clients_report_no_route_by_default() {
        let client = Arc::new(ScriptedClient { events: Vec::new() });
        assert!(LlmClient::reasoning_route(client.as_ref()).is_none());

        let adapter = LlmClientAdapter::new(client, "test-model".to_string());
        assert!(AgentLlmClient::reasoning_route(&adapter).is_none());
    }

    /// The adapter reports exactly the route its client reports.
    #[test]
    fn adapter_forwards_the_route_its_client_reports() -> Result<(), chrono::ParseError> {
        use meerkat_core::model_profile::capabilities::EffortLevel;
        use meerkat_core::provider_matrix::OpenAiBackendKind;
        use meerkat_core::{
            AccountLevelStatement, ModelApi, ReasoningBackend, ReasoningRouteObservation,
        };

        struct RoutedClient {
            observation: ReasoningRouteObservation,
            calls: Arc<std::sync::atomic::AtomicUsize>,
            refreshes: Arc<std::sync::atomic::AtomicUsize>,
            not_before: chrono::DateTime<chrono::Utc>,
        }

        #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
        impl LlmClient for RoutedClient {
            fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
                self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut facts = meerkat_core::ReasoningEffortUnavailable::default();
                facts.cause = Some(meerkat_core::ReasoningEffortCause::from_name(
                    "fixture_unavailable",
                ));
                facts.not_before = Some(self.not_before);
                facts
            }

            async fn refresh_reasoning_effort_source(&self) {
                self.refreshes
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }

            fn reasoning_route(&self) -> Option<ReasoningRouteObservation> {
                Some(self.observation.clone())
            }

            fn stream<'a>(&'a self, _request: &'a LlmRequest) -> LlmStream<'a> {
                Box::pin(stream::iter(Vec::new()))
            }

            fn provider(&self) -> meerkat_core::Provider {
                meerkat_core::Provider::Other
            }

            async fn health_check(&self) -> Result<(), LlmError> {
                Ok(())
            }
        }

        let observation = ReasoningRouteObservation {
            backend: ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot),
            api: ModelApi::Responses,
            account: AccountLevelStatement::Stated(vec![EffortLevel::Low, EffortLevel::High]),
            operator_levels: None,
        };
        let not_before = "2020-01-02T03:04:05Z".parse::<chrono::DateTime<chrono::Utc>>()?;
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let refreshes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let adapter = LlmClientAdapter::new(
            Arc::new(RoutedClient {
                observation: observation.clone(),
                calls: Arc::clone(&calls),
                refreshes: Arc::clone(&refreshes),
                not_before,
            }),
            "test-model".to_string(),
        );
        assert_eq!(AgentLlmClient::reasoning_route(&adapter), Some(observation));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        for expected in 1..=2 {
            let facts = AgentLlmClient::on_reasoning_effort_unavailable(&adapter);
            assert_eq!(
                facts
                    .cause
                    .as_ref()
                    .map(meerkat_core::ReasoningEffortCause::as_str),
                Some("fixture_unavailable")
            );
            assert_eq!(facts.not_before, Some(not_before));
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), expected);
        }
        // Asked to bring the level source up to date, the adapter asks the
        // client it wraps, once each time, and nobody why.
        for expected in 1..=2 {
            futures::executor::block_on(AgentLlmClient::refresh_reasoning_effort_source(&adapter));
            assert_eq!(
                refreshes.load(std::sync::atomic::Ordering::SeqCst),
                expected
            );
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        Ok(())
    }

    /// The adapter's default tag is the tag it was configured with, which it
    /// applies to a request that carries none; an adapter configured with
    /// none reports none.
    #[test]
    fn the_adapter_reports_the_tag_it_was_configured_with_as_its_default() {
        use meerkat_core::lifecycle::run_primitive::{OpenAiProviderTag, ProviderTag};

        let plain = LlmClientAdapter::new(
            Arc::new(ScriptedClient { events: Vec::new() }),
            "test-model".to_string(),
        );
        assert_eq!(AgentLlmClient::default_provider_tag(&plain), None);

        let tag = ProviderTag::OpenAi(OpenAiProviderTag {
            seed: Some(7),
            ..Default::default()
        });
        let configured = LlmClientAdapter::new(
            Arc::new(ScriptedClient { events: Vec::new() }),
            "test-model".to_string(),
        )
        .with_provider_params(Some(tag.clone()));
        assert_eq!(AgentLlmClient::default_provider_tag(&configured), Some(tag));
    }

    #[tokio::test]
    async fn identity_bound_adapter_projects_wildcard_host_declared_usage() -> Result<(), String> {
        let adapter = LlmClientAdapter::try_for_provider_identity(
            Arc::new(crate::TestClient::default()),
            "gpt-5.5".to_string(),
            Provider::OpenAI,
        )
        .map_err(|error| error.to_string())?;

        let result = adapter
            .stream_response(
                &[Message::User(UserMessage::text("hello"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|error| error.to_string())?;
        let accounting = result
            .usage()
            .provider_accounting
            .as_ref()
            .ok_or_else(|| "projected usage must retain accounting".to_string())?;

        assert_eq!(accounting.provider, Provider::OpenAI);
        assert_eq!(accounting.model, "gpt-5.5");
        assert_eq!(accounting.presented_tokens, 0);
        assert_eq!(
            accounting.convention,
            meerkat_core::PresentedTokenConvention::HostDeclaredInclusiveInputTotal
        );
        Ok(())
    }

    #[tokio::test]
    async fn identity_bound_adapter_does_not_rewrite_concrete_provider_usage() -> Result<(), String>
    {
        let adapter = LlmClientAdapter::try_for_provider_identity(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::UsageUpdate {
                        usage: meerkat_core::TurnUsage::host_declared(
                            Provider::Anthropic,
                            "gpt-5.5",
                            Usage::default(),
                        ),
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "gpt-5.5".to_string(),
            Provider::OpenAI,
        )
        .map_err(|error| error.to_string())?;

        let result = adapter
            .stream_response(
                &[Message::User(UserMessage::text("hello"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|error| error.to_string())?;
        let accounting = result
            .usage()
            .provider_accounting
            .as_ref()
            .ok_or_else(|| "usage must retain accounting".to_string())?;

        assert_eq!(accounting.provider, Provider::Anthropic);
        assert_eq!(accounting.model, "gpt-5.5");
        Ok(())
    }

    #[tokio::test]
    async fn identity_bound_adapter_does_not_rewrite_wildcard_model_mismatch() -> Result<(), String>
    {
        let adapter = LlmClientAdapter::try_for_provider_identity(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::UsageUpdate {
                        usage: meerkat_core::TurnUsage::host_declared(
                            Provider::Other,
                            "different-model",
                            Usage::default(),
                        ),
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "gpt-5.5".to_string(),
            Provider::OpenAI,
        )
        .map_err(|error| error.to_string())?;

        let result = adapter
            .stream_response(
                &[Message::User(UserMessage::text("hello"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|error| error.to_string())?;
        let accounting = result
            .usage()
            .provider_accounting
            .as_ref()
            .ok_or_else(|| "usage must retain accounting".to_string())?;

        assert_eq!(accounting.provider, Provider::Other);
        assert_eq!(accounting.model, "different-model");
        Ok(())
    }

    #[tokio::test]
    async fn identity_bound_adapter_does_not_rewrite_provider_authored_wildcard_usage()
    -> Result<(), String> {
        let adapter = LlmClientAdapter::try_for_provider_identity(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::UsageUpdate {
                        usage: meerkat_core::TurnUsage::new(
                            Usage {
                                input_tokens: 5,
                                ..Usage::default()
                            },
                            meerkat_core::ProviderTokenAccounting {
                                provider: Provider::Other,
                                model: "gpt-5.5".to_string(),
                                presented_tokens: 5,
                                convention: meerkat_core::PresentedTokenConvention::OpenAiInputIncludesCachedSubset,
                                aggregation: meerkat_core::TokenAggregationProvenance::ProviderInclusiveInputTotal,
                            },
                        ),
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "gpt-5.5".to_string(),
            Provider::OpenAI,
        )
        .map_err(|error| error.to_string())?;

        let result = adapter
            .stream_response(
                &[Message::User(UserMessage::text("hello"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|error| error.to_string())?;
        let accounting = result
            .usage()
            .provider_accounting
            .as_ref()
            .ok_or_else(|| "usage must retain accounting".to_string())?;

        assert_eq!(accounting.provider, Provider::Other);
        assert_eq!(
            accounting.convention,
            meerkat_core::PresentedTokenConvention::OpenAiInputIncludesCachedSubset
        );
        Ok(())
    }

    #[tokio::test]
    async fn adapter_invokes_provider_replay_projection_before_streaming() -> Result<(), String> {
        let seen = Arc::new(Mutex::new(None));
        let client = ProjectionClient {
            seen: Arc::clone(&seen),
        };
        let adapter = LlmClientAdapter::new(Arc::new(client), "test-model".to_string());

        let raw_messages = vec![
            Message::User(UserMessage::text("continue")),
            Message::BlockAssistant(meerkat_core::BlockAssistantMessage::new(
                vec![assistant_image_block()],
                StopReason::EndTurn,
            )),
        ];

        adapter
            .stream_response(&raw_messages, &[], 1024, None, None)
            .await
            .map_err(|err| format!("stream response failed: {err}"))?;

        let projected = seen
            .lock()
            .map_err(|err| format!("seen lock poisoned: {err}"))?
            .clone()
            .ok_or_else(|| "request was not captured".to_string())?;
        assert_eq!(projected.len(), 1);
        assert!(matches!(projected[0], Message::User(_)));
        Ok(())
    }

    #[tokio::test]
    async fn adapter_commits_reasoning_delta_when_done_lacks_reasoning_complete()
    -> Result<(), String> {
        let adapter = LlmClientAdapter::new(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::ReasoningDelta {
                        delta: "thinking before silence".to_string(),
                    }),
                    Ok(LlmEvent::UsageUpdate {
                        usage: meerkat_core::TurnUsage::host_declared(
                            Provider::Other,
                            "scripted-model",
                            Usage {
                                input_tokens: 3,
                                output_tokens: 5,
                                ..Usage::default()
                            },
                        ),
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "scripted-model".to_string(),
        );

        let result = adapter
            .stream_response(
                &[Message::User(UserMessage::text("ack silently"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|err| {
                format!("pending reasoning should be finalized on successful done: {err}")
            })?;

        assert_eq!(result.usage().output_tokens, 5);
        assert!(matches!(
            result.blocks(),
            [AssistantBlock::Reasoning { text, meta }]
                if text == "thinking before silence" && meta.is_none()
        ));
        assert!(
            meerkat_core::assistant_blocks_have_visible_or_actionable_output(result.blocks()),
            "non-empty reasoning delta should survive to the core commit predicate"
        );
        Ok(())
    }

    /// Arguments the adapter cannot carry into a tool-use block (here: an
    /// object that uses a key the JSON layer reserves for itself) are never
    /// replaced by an empty argument object, which a tool would accept as a
    /// call without arguments.
    #[tokio::test]
    async fn arguments_the_adapter_cannot_carry_are_not_replaced_by_an_empty_object()
    -> Result<(), String> {
        let adapter = LlmClientAdapter::new(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::ToolCallComplete {
                        id: "call-1".to_string(),
                        name: "probe".to_string(),
                        args: serde_json::json!({
                            "path": "notes.txt",
                            "$serde_json::private::RawValue": "{}"
                        }),
                        meta: None,
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::ToolUse),
                    }),
                ],
            }),
            "scripted-model".to_string(),
        );

        let result = adapter
            .stream_response(
                &[Message::User(UserMessage::text("call the tool"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|err| format!("the response is assembled: {err}"))?;

        let [AssistantBlock::ToolUse { id, args, .. }] = result.blocks() else {
            return Err(format!(
                "one tool-use block is assembled: {:?}",
                result.blocks()
            ));
        };
        assert_eq!(id, "call-1");
        assert_ne!(
            args.get(),
            "{}",
            "the call does not carry an empty argument object in place of its arguments"
        );
        Ok(())
    }

    /// What the adapter does with such arguments: the call's block carries
    /// `null`, and the response reports the call as refused, with the size
    /// of its arguments and nothing of them. A call beside it keeps its
    /// arguments and is not reported. A response the provider finalizes as
    /// blocks replaces what was assembled, and the refusals with it: the
    /// agent loop checks the arguments of the final blocks itself.
    #[tokio::test]
    async fn the_adapter_reports_the_calls_whose_arguments_it_cannot_carry() -> Result<(), String> {
        let reserved = "$serde_json::private::RawValue";
        let refused_call = Ok(LlmEvent::ToolCallComplete {
            id: "call-1".to_string(),
            name: "probe".to_string(),
            args: serde_json::json!({ "path": "notes.txt", reserved: "{}" }),
            meta: None,
        });
        let carried_call = Ok(LlmEvent::ToolCallComplete {
            id: "call-2".to_string(),
            name: "probe".to_string(),
            args: serde_json::json!({ "path": "notes.txt" }),
            meta: None,
        });
        let done = Ok(LlmEvent::Done {
            outcome: LlmDoneOutcome::success(StopReason::ToolUse),
        });
        let respond = |events: Vec<Result<LlmEvent, LlmError>>| async move {
            LlmClientAdapter::new(
                Arc::new(ScriptedClient { events }),
                "scripted-model".to_string(),
            )
            .stream_response(
                &[Message::User(UserMessage::text("call the tools"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|err| format!("the response is assembled: {err}"))
        };

        let result = respond(vec![
            refused_call.clone(),
            carried_call.clone(),
            done.clone(),
        ])
        .await?;
        let [
            AssistantBlock::ToolUse { args: refused, .. },
            AssistantBlock::ToolUse { args: carried, .. },
        ] = result.blocks()
        else {
            return Err(format!("two tool-use blocks: {:?}", result.blocks()));
        };
        assert_eq!(refused.get(), "null");
        assert_eq!(carried.get(), r#"{"path":"notes.txt"}"#);
        let [reported] = result.refused_tool_arguments() else {
            return Err(format!(
                "one refused call: {:?}",
                result.refused_tool_arguments()
            ));
        };
        assert_eq!(reported.tool_use_id(), "call-1");
        assert_eq!(
            reported.refusal(),
            &meerkat_core::ToolArgumentsRefusal::ReservedKey
        );
        assert_eq!(
            reported.arguments_bytes(),
            format!("{{\"{reserved}\":\"{{}}\",\"path\":\"notes.txt\"}}").len(),
            "the report holds the size of the refused arguments as JSON text"
        );
        let said = format!("{reported:?} {}", reported.refusal());
        assert!(
            !said.contains("notes.txt") && !said.contains("RawValue"),
            "the report holds nothing of the refused arguments: {said}"
        );

        let finalized = respond(vec![
            refused_call,
            Ok(LlmEvent::AssistantOutput {
                blocks: vec![AssistantBlock::Text {
                    text: "final".to_string(),
                    meta: None,
                }],
            }),
            done,
        ])
        .await?;
        assert!(matches!(finalized.blocks(), [AssistantBlock::Text { .. }]));
        assert!(finalized.refused_tool_arguments().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn adapter_counts_every_raw_stream_event_as_activity() -> Result<(), String> {
        let adapter = LlmClientAdapter::new(
            Arc::new(ScriptedClient {
                events: vec![
                    // Non-visible events must still count as stream liveness.
                    Ok(LlmEvent::UsageUpdate {
                        usage: meerkat_core::TurnUsage::host_declared(
                            Provider::Other,
                            "scripted-model",
                            Usage::default(),
                        ),
                    }),
                    Ok(LlmEvent::TextDelta {
                        delta: "hello".to_string(),
                        meta: None,
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "scripted-model".to_string(),
        );

        let before = adapter
            .stream_activity_count()
            .ok_or_else(|| "adapter must report stream liveness".to_string())?;
        adapter
            .stream_response(
                &[Message::User(UserMessage::text("count events"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|err| format!("stream response failed: {err}"))?;
        let after = adapter
            .stream_activity_count()
            .ok_or_else(|| "adapter must report stream liveness".to_string())?;

        assert_eq!(after - before, 3, "each raw event bumps the counter once");
        Ok(())
    }

    /// Wire liveness is a watchdog signal only: it must bump the activity
    /// counter (the agent loop re-arms the stall window from it) while
    /// producing no blocks and no visible stream output.
    #[tokio::test]
    async fn adapter_counts_wire_liveness_as_activity_without_output() -> Result<(), String> {
        let adapter = LlmClientAdapter::new(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::WireLiveness),
                    Ok(LlmEvent::WireLiveness),
                    Ok(LlmEvent::WireLiveness),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "scripted-model".to_string(),
        );

        let before = adapter
            .stream_activity_count()
            .ok_or_else(|| "adapter must report stream liveness".to_string())?;
        adapter.begin_stream_output_observation();
        let result = adapter
            .stream_response(
                &[Message::User(UserMessage::text("keepalives only"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|err| format!("stream response failed: {err}"))?;
        let after = adapter
            .stream_activity_count()
            .ok_or_else(|| "adapter must report stream liveness".to_string())?;

        assert_eq!(
            after - before,
            4,
            "every WireLiveness item re-arms the watchdog counter"
        );
        assert!(result.blocks().is_empty(), "liveness is not output");
        assert!(
            !adapter.stream_output_observed(),
            "liveness must not count as visible stream output"
        );
        Ok(())
    }

    /// Provider-executed tool content in which an object uses a key that
    /// begins with `$serde_json::private::` is carried as its JSON text in a
    /// string: the block of the response holds that string, and the event
    /// published for the content carries the same string. A response the
    /// provider finalizes as blocks is settled the same way. Content that
    /// only resembles such a key is carried as the value it is.
    #[tokio::test]
    async fn provider_tool_content_with_a_reserved_key_is_carried_as_its_json_text()
    -> Result<(), String> {
        fn contents(blocks: &[AssistantBlock]) -> Vec<serde_json::Value> {
            blocks
                .iter()
                .filter_map(|block| match block {
                    AssistantBlock::ServerToolContent { content, .. } => Some(content.clone()),
                    _ => None,
                })
                .collect()
        }

        let content = serde_json::json!({
            "query": "private-notes",
            "$serde_json::private::RawValue": "{}"
        });
        let as_text = serde_json::to_string(&content).map_err(|error| error.to_string())?;
        let resembling = serde_json::json!({
            "$serde_json": 1,
            "$SERDE_JSON::PRIVATE::RawValue": 2,
            "text": "$serde_json::private::RawValue"
        });
        let request = [Message::User(UserMessage::text("search"))];

        let (tx, mut rx) = mpsc::channel(64);
        let adapter = LlmClientAdapter::with_event_channel(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::ServerToolContent {
                        id: Some("srv-1".to_string()),
                        kind: meerkat_core::ServerToolKind::WebSearch,
                        content: content.clone(),
                        meta: None,
                    }),
                    Ok(LlmEvent::ServerToolContent {
                        id: Some("srv-2".to_string()),
                        kind: meerkat_core::ServerToolKind::WebSearch,
                        content: resembling.clone(),
                        meta: None,
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "scripted-model".to_string(),
            tx,
        );
        let result = adapter
            .stream_response(&request, &[], 1024, None, None)
            .await
            .map_err(|err| format!("the response is assembled: {err}"))?;
        assert_eq!(
            contents(result.blocks()),
            vec![
                serde_json::Value::String(as_text.clone()),
                resembling.clone()
            ],
            "the block holds the content as its JSON text; content that only resembles the key \
             is the value it was"
        );
        let mut published = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let AgentEvent::ServerToolContent { content, .. } = event {
                published.push(content);
            }
        }
        assert_eq!(
            published,
            vec![serde_json::Value::String(as_text.clone()), resembling],
            "the published event carries what the block holds"
        );

        let adapter = LlmClientAdapter::new(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::AssistantOutput {
                        blocks: vec![
                            AssistantBlock::ServerToolContent {
                                id: Some("srv-1".to_string()),
                                kind: meerkat_core::ServerToolKind::WebSearch,
                                content,
                                meta: None,
                            },
                            AssistantBlock::Text {
                                text: "done".to_string(),
                                meta: None,
                            },
                        ],
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "scripted-model".to_string(),
        );
        let result = adapter
            .stream_response(&request, &[], 1024, None, None)
            .await
            .map_err(|err| format!("the final blocks are taken: {err}"))?;
        assert_eq!(
            contents(result.blocks()),
            vec![serde_json::Value::String(as_text)],
            "a final block holds the content as its JSON text too"
        );
        Ok(())
    }

    /// The warnings one module logs on the thread that installed this
    /// capture, each as its fields.
    #[derive(Clone)]
    struct CapturedWarnings {
        logged: Arc<std::sync::Mutex<Vec<String>>>,
        target: &'static str,
    }

    impl CapturedWarnings {
        /// Capture the warnings of the module `target` on this thread until
        /// the returned guards are dropped.
        fn install(
            target: &'static str,
        ) -> (
            Self,
            (
                tracing::dispatcher::DefaultGuard,
                tracing::Dispatch,
                tracing::Dispatch,
            ),
        ) {
            let of = |target| Self {
                logged: Arc::default(),
                target,
            };
            let warnings = of(target);
            let capture = tracing::Dispatch::new(warnings.clone());
            // A second registered dispatcher makes callsite interest come
            // from every dispatcher, so a callsite another thread reached
            // first under no subscriber still reaches this one.
            let anchor = tracing::Dispatch::new(of(target));
            let guard = tracing::dispatcher::set_default(&capture);
            (warnings, (guard, capture, anchor))
        }

        fn logged(&self) -> Vec<String> {
            self.logged
                .lock()
                .map(|logged| logged.clone())
                .unwrap_or_default()
        }
    }

    struct WrittenFields(String);

    impl tracing::field::Visit for WrittenFields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            use std::fmt::Write as _;
            let _ = write!(self.0, "{}={value:?} ", field.name());
        }
    }

    impl tracing::Subscriber for CapturedWarnings {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.target() == self.target && *metadata.level() == tracing::Level::WARN
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = WrittenFields(String::new());
            event.record(&mut fields);
            if let Ok(mut logged) = self.logged.lock() {
                logged.push(fields.0);
            }
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    /// One warning is logged for a block whose content is kept as text, also
    /// when a provider sends the content twice: as an event while the
    /// response streams, and again in the response's final blocks. A block
    /// that arrives only in the final blocks has a warning of its own. The
    /// warning names the kind of tool and the size of the text, and nothing
    /// that the provider wrote: neither the content nor the block's id.
    #[tokio::test]
    async fn one_warning_is_logged_for_a_block_a_provider_sends_twice() -> Result<(), String> {
        let content = |note: &str| {
            serde_json::json!({
                "query": note,
                "$serde_json::private::RawValue": "{}"
            })
        };
        let block = |id: &str, note: &str| AssistantBlock::ServerToolContent {
            id: Some(id.to_string()),
            kind: meerkat_core::ServerToolKind::WebSearch,
            content: content(note),
            meta: None,
        };
        let request = [Message::User(UserMessage::text("search"))];

        let (warnings, _installed) = CapturedWarnings::install("meerkat_core::reserved_json_key");
        let adapter = LlmClientAdapter::new(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::ServerToolContent {
                        id: Some("srv-1".to_string()),
                        kind: meerkat_core::ServerToolKind::WebSearch,
                        content: content("private-notes"),
                        meta: None,
                    }),
                    Ok(LlmEvent::AssistantOutput {
                        blocks: vec![
                            block("srv-1", "private-notes"),
                            block("srv-2", "private-notes-2"),
                            AssistantBlock::Text {
                                text: "done".to_string(),
                                meta: None,
                            },
                        ],
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            }),
            "scripted-model".to_string(),
        );
        let result = adapter
            .stream_response(&request, &[], 1024, None, None)
            .await
            .map_err(|err| format!("the response is assembled: {err}"))?;
        let kept: Vec<bool> = result
            .blocks()
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::ServerToolContent { content, .. } => Some(content.is_string()),
                _ => None,
            })
            .collect();
        assert_eq!(kept, vec![true, true], "both blocks are kept as text");

        let logged = warnings.logged();
        assert_eq!(
            logged.len(),
            2,
            "one warning for the block sent twice and one for the block sent once: {logged:?}"
        );
        for warning in &logged {
            assert!(
                warning.contains("tool=\"web_search\" ") && warning.contains("content_bytes="),
                "the warning names the kind of tool and the size: {warning}"
            );
            assert!(
                !warning.contains("private-notes") && !warning.contains("srv-"),
                "the warning holds nothing that the provider wrote: {warning}"
            );
        }
        Ok(())
    }

    fn scripted_message_id() -> Result<AssistantMessageId, String> {
        // Only core mints ids; other crates obtain one the way every consumer
        // does, from its serialized form.
        serde_json::from_value(serde_json::json!("0190f5c2-4a1e-7c3d-8e2f-000000000001"))
            .map_err(|error| error.to_string())
    }

    fn message_scoped_script() -> Vec<Result<LlmEvent, LlmError>> {
        vec![
            Ok(LlmEvent::ReasoningDelta {
                delta: "think".to_string(),
            }),
            Ok(LlmEvent::ReasoningComplete {
                text: "think".to_string(),
                meta: None,
            }),
            Ok(LlmEvent::TextDelta {
                delta: "before ".to_string(),
                meta: None,
            }),
            Ok(LlmEvent::ServerToolContent {
                id: Some("srv-1".to_string()),
                kind: meerkat_core::ServerToolKind::WebSearch,
                content: serde_json::json!({"query": "rust"}),
                meta: None,
            }),
            Ok(LlmEvent::TextDelta {
                delta: "after".to_string(),
                meta: None,
            }),
            // Reasoning left open at the end is flushed as a trailing
            // ReasoningComplete after the stream ends.
            Ok(LlmEvent::ReasoningDelta {
                delta: "trailing".to_string(),
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            }),
        ]
    }

    fn event_kinds_and_ids(
        events: &[AgentEvent],
    ) -> Vec<(&'static str, Option<AssistantMessageId>)> {
        events
            .iter()
            .map(|event| {
                (
                    meerkat_core::agent_event_type(event),
                    event.assistant_message_id(),
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn request_attempt_stamps_every_live_event_on_channel_and_tap() -> Result<(), String> {
        let (tx, mut rx) = mpsc::channel(64);
        let (tap_tx, mut tap_rx) = mpsc::channel(64);
        let tap = meerkat_core::new_event_tap();
        *tap.lock() = Some(meerkat_core::EventTapState {
            tx: tap_tx,
            truncated: AtomicBool::new(false),
        });
        let adapter = Arc::new(
            LlmClientAdapter::with_event_channel(
                Arc::new(ScriptedClient {
                    events: message_scoped_script(),
                }),
                "scripted-model".to_string(),
                tx,
            )
            .with_event_tap(tap),
        );
        let id = scripted_message_id()?;

        let attempt = Arc::clone(&adapter)
            .prepare_request_attempt(
                Arc::new(vec![Message::User(UserMessage::text("hello"))]),
                Arc::from([]),
                1024,
                None,
                None,
            )
            .map_err(|error| error.to_string())?;
        attempt
            .stream_response(id)
            .await
            .map_err(|error| error.to_string())?;

        let expected = vec![
            ("reasoning_delta", Some(id)),
            ("reasoning_complete", Some(id)),
            ("text_delta", Some(id)),
            ("server_tool_content", Some(id)),
            ("text_delta", Some(id)),
            ("reasoning_delta", Some(id)),
            ("reasoning_complete", Some(id)),
        ];
        let channel = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        let tapped = std::iter::from_fn(|| tap_rx.try_recv().ok()).collect::<Vec<_>>();
        assert_eq!(event_kinds_and_ids(&channel), expected);
        assert_eq!(
            event_kinds_and_ids(&tapped),
            expected,
            "interaction taps see the same stamped live events, server tool content included"
        );
        Ok(())
    }

    /// A run channel bound after the adapter was built: before it is bound
    /// the adapter's live events reach only the interaction tap; it binds
    /// once, every clone of the adapter then publishes to it, and a second
    /// bind is refused without replacing it.
    #[tokio::test]
    async fn late_event_channel_binds_once_for_every_clone() -> Result<(), String> {
        let (tap_tx, mut tap_rx) = mpsc::channel(64);
        let tap = meerkat_core::new_event_tap();
        *tap.lock() = Some(meerkat_core::EventTapState {
            tx: tap_tx,
            truncated: AtomicBool::new(false),
        });
        let late = LateEventChannel::new();
        let adapter = LlmClientAdapter::try_with_late_event_channel_for_provider_identity(
            Arc::new(ScriptedClient {
                events: message_scoped_script(),
            }),
            "claude-sonnet-4-5".to_string(),
            Provider::Anthropic,
            late.clone(),
        )
        .map_err(|error| error.to_string())?
        .with_event_tap(tap);
        let id = scripted_message_id()?;
        let run = |adapter: LlmClientAdapter| async move {
            Arc::new(adapter)
                .prepare_request_attempt(
                    Arc::new(vec![Message::User(UserMessage::text("hello"))]),
                    Arc::from([]),
                    1024,
                    None,
                    None,
                )
                .map_err(|error| error.to_string())?
                .stream_response(id)
                .await
                .map(drop)
                .map_err(|error| error.to_string())
        };

        run(adapter.clone()).await?;
        let unbound = std::iter::from_fn(|| tap_rx.try_recv().ok()).count();
        assert_eq!(unbound, 7, "an unbound adapter still feeds the tap");
        assert!(!late.is_bound());

        let (tx, mut rx) = mpsc::channel(64);
        assert!(late.bind(tx), "the first bind wins");
        let (other_tx, mut other_rx) = mpsc::channel(64);
        assert!(!late.bind(other_tx), "a second bind is refused");

        run(adapter).await?;
        let channel = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        let tapped = std::iter::from_fn(|| tap_rx.try_recv().ok()).collect::<Vec<_>>();
        assert_eq!(
            channel.len(),
            7,
            "the bound channel receives every live event"
        );
        assert_eq!(event_kinds_and_ids(&channel), event_kinds_and_ids(&tapped));
        assert!(
            other_rx.try_recv().is_err(),
            "the refused channel never receives"
        );
        Ok(())
    }

    #[tokio::test]
    async fn legacy_stream_response_publishes_no_message_identity() -> Result<(), String> {
        let (tx, mut rx) = mpsc::channel(64);
        let adapter = LlmClientAdapter::with_event_channel(
            Arc::new(ScriptedClient {
                events: message_scoped_script(),
            }),
            "scripted-model".to_string(),
            tx,
        );

        adapter
            .stream_response(
                &[Message::User(UserMessage::text("summarize"))],
                &[],
                1024,
                None,
                None,
            )
            .await
            .map_err(|error| error.to_string())?;

        let channel = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        assert_eq!(channel.len(), 7);
        assert!(
            channel
                .iter()
                .all(|event| event.assistant_message_id().is_none()),
            "output outside the request-attempt path is not a transcript assistant message"
        );
        Ok(())
    }

    /// A provider stream truncated mid-answer (text, reasoning and a tool
    /// call started, then no terminal event) fails the attempt with a
    /// retryable `IncompleteResponse`. Only the live deltas were published:
    /// no reasoning completion, no tool call, and no result to commit. The
    /// same holds whether the client wraps its stream in
    /// `ensure_terminal_done` or not.
    #[tokio::test]
    async fn a_truncated_stream_fails_retryably_and_publishes_only_live_deltas()
    -> Result<(), String> {
        let truncated = || {
            vec![
                Ok(LlmEvent::ReasoningDelta {
                    delta: "weighing".to_string(),
                }),
                Ok(LlmEvent::TextDelta {
                    delta: "partial answer".to_string(),
                    meta: None,
                }),
                Ok(LlmEvent::ToolCallDelta {
                    id: "call-1".to_string(),
                    name: Some("lookup".to_string()),
                    args_delta: "{\"q\":".to_string(),
                }),
            ]
        };
        for wrapped in [false, true] {
            let events = if wrapped {
                crate::streaming::ensure_terminal_done(Box::pin(stream::iter(truncated())))
                    .collect::<Vec<_>>()
                    .await
            } else {
                truncated()
            };
            let (tx, mut rx) = tokio::sync::mpsc::channel(32);
            let adapter = LlmClientAdapter::with_event_channel(
                Arc::new(ScriptedClient { events }),
                "scripted-model".to_string(),
                tx,
            );
            let Err(error) = adapter
                .stream_response(
                    &[Message::User(UserMessage::text("answer"))],
                    &[],
                    1024,
                    None,
                    None,
                )
                .await
            else {
                return Err(format!("a truncated stream must fail (wrapped: {wrapped})"));
            };
            let AgentError::Llm {
                reason: meerkat_core::error::LlmFailureReason::ProviderError(provider_error),
                ..
            } = error
            else {
                return Err(format!("expected a provider error, got {error:?}"));
            };
            assert_eq!(
                provider_error.kind,
                meerkat_core::error::LlmProviderErrorKind::IncompleteResponse
            );
            assert!(provider_error.is_retryable(), "wrapped: {wrapped}");
            assert_eq!(
                provider_error.cause(),
                None,
                "EOF is not a completed response"
            );
            assert!(provider_error.details.get("cause").is_none());
            let published = std::iter::from_fn(|| rx.try_recv().ok())
                .map(|event| match event {
                    AgentEvent::ReasoningDelta { .. } => "reasoning_delta",
                    AgentEvent::TextDelta { .. } => "text_delta",
                    AgentEvent::ReasoningComplete { .. } => "reasoning_complete",
                    _ => "other",
                })
                .collect::<Vec<_>>();
            assert_eq!(
                published,
                vec!["reasoning_delta", "text_delta"],
                "only live deltas (wrapped: {wrapped})"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn adapter_marks_visible_stream_output_before_done_error() -> Result<(), String> {
        let adapter = LlmClientAdapter::new(
            Arc::new(ScriptedClient {
                events: vec![
                    Ok(LlmEvent::TextDelta {
                        delta: "partial answer".to_string(),
                        meta: None,
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::Error {
                            error: LlmError::ServerOverloaded,
                        },
                    }),
                ],
            }),
            "scripted-model".to_string(),
        );

        adapter.begin_stream_output_observation();
        let err = match adapter
            .stream_response(
                &[Message::User(UserMessage::text("stream then fail"))],
                &[],
                1024,
                None,
                None,
            )
            .await
        {
            Ok(_) => return Err("late done error should surface".to_string()),
            Err(err) => err,
        };

        assert!(matches!(err, AgentError::Llm { .. }));
        assert!(
            adapter.stream_output_observed(),
            "partial text delta should suppress cross-model fallback on the failed call"
        );
        Ok(())
    }

    #[tokio::test]
    async fn helper_observation_events_reach_parent_without_helper_content() -> Result<(), String> {
        for with_channel in [false, true] {
            for fail in [false, true] {
                let operation_id = meerkat_core::OperationId::new();
                let mut events = message_scoped_script();
                events.insert(
                    2,
                    Ok(LlmEvent::OperationObservationFailed {
                        operation_id: operation_id.clone(),
                        phase: meerkat_core::authorization::OperationObservationPhase::Outcome,
                    }),
                );
                if fail {
                    *events
                        .last_mut()
                        .ok_or("script must have a terminal event")? = Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::Error {
                            error: LlmError::ConnectionReset,
                        },
                    });
                }
                let control = LlmClientAdapter::new(
                    Arc::new(ScriptedClient {
                        events: events.clone(),
                    }),
                    "scripted-helper".into(),
                );
                let (tx, mut rx) = mpsc::channel(64);
                let (tap_tx, mut tap_rx) = mpsc::channel(64);
                let tap = meerkat_core::new_event_tap();
                let adapter = LlmClientAdapter::new(
                    Arc::new(ScriptedClient { events }),
                    "scripted-helper".into(),
                )
                .with_operation_observation_events(tap.clone(), with_channel.then_some(tx));
                // The host installs the current interaction after factory build.
                *tap.lock() = Some(meerkat_core::EventTapState {
                    tx: tap_tx,
                    truncated: AtomicBool::new(false),
                });
                let messages = [Message::User(UserMessage::text("search"))];
                let expected = control
                    .stream_response(&messages, &[], 1024, None, None)
                    .await;
                let actual = adapter
                    .stream_response(&messages, &[], 1024, None, None)
                    .await;
                if fail {
                    assert!(matches!(expected, Err(AgentError::Llm { .. })));
                    assert!(matches!(actual, Err(AgentError::Llm { .. })));
                } else {
                    let expected = expected.map_err(|error| error.to_string())?;
                    let actual = actual.map_err(|error| error.to_string())?;
                    assert!(!actual.blocks().is_empty());
                    assert_eq!(actual.blocks(), expected.blocks());
                    assert_eq!(actual.stop_reason(), expected.stop_reason());
                }
                let tapped = std::iter::from_fn(|| tap_rx.try_recv().ok()).collect::<Vec<_>>();
                let channel = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
                assert_eq!(
                    tapped.len(),
                    1,
                    "tap must receive only the exact diagnostic"
                );
                assert_eq!(channel.len(), usize::from(with_channel));
                for event in tapped.iter().chain(channel.iter()) {
                    assert!(matches!(event,
                        AgentEvent::OperationObservationFailed {
                            operation_id: actual,
                            phase: meerkat_core::authorization::OperationObservationPhase::Outcome,
                        } if actual == &operation_id
                    ));
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn operation_observation_diagnostic_is_published_without_changing_success_or_error() {
        for fail in [false, true] {
            let operation_id = meerkat_core::OperationId::new();
            let (tx, mut rx) = mpsc::channel(16);
            let mut events = vec![Ok(LlmEvent::OperationObservationFailed {
                operation_id: operation_id.clone(),
                phase: meerkat_core::authorization::OperationObservationPhase::Outcome,
            })];
            if !fail {
                events.push(Ok(LlmEvent::TextDelta {
                    delta: "actual response".into(),
                    meta: None,
                }));
            }
            events.push(Ok(LlmEvent::Done {
                outcome: if fail {
                    LlmDoneOutcome::Error {
                        error: LlmError::ConnectionReset,
                    }
                } else {
                    LlmDoneOutcome::success(StopReason::EndTurn)
                },
            }));
            let adapter = LlmClientAdapter::with_event_channel(
                Arc::new(ScriptedClient { events }),
                "scripted-model".into(),
                tx,
            );
            adapter.begin_stream_output_observation();
            let result = adapter
                .stream_response(
                    &[Message::User(UserMessage::text("observe"))],
                    &[],
                    1024,
                    None,
                    None,
                )
                .await;
            if fail {
                assert!(matches!(result, Err(AgentError::Llm { .. })));
                assert!(
                    !adapter.stream_output_observed(),
                    "diagnostic is not model output"
                );
            } else {
                let result = result.expect("success remains success");
                assert_eq!(result.stop_reason(), StopReason::EndTurn);
                assert!(
                    matches!(result.blocks(), [AssistantBlock::Text { text, .. }] if text == "actual response")
                );
            }
            let published = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
            assert_eq!(published.iter().filter(|event| matches!(event,
                AgentEvent::OperationObservationFailed { operation_id: actual, phase: meerkat_core::authorization::OperationObservationPhase::Outcome }
                if actual == &operation_id)).count(), 1);
            assert!(!published.iter().any(|event| matches!(
                event,
                AgentEvent::Retrying { .. } | AgentEvent::RunFailed { .. }
            )));
        }
    }

    /// A request whose params carry the route witness of a resolved
    /// reasoning effort level is built only while the route its projection
    /// is bound to is the witnessed one. A different route is a route
    /// change: the request is refused before anything is streamed, so the
    /// agent prepares it again. The comparison is with the projection's own
    /// route, not with the route the client reports request-free.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn adapter_refuses_a_request_whose_route_changed_since_its_level_was_resolved() {
        use meerkat_core::error::{LlmFailureReason, LlmProviderErrorKind};
        use meerkat_core::model_profile::capabilities::EffortLevel;
        use meerkat_core::provider_matrix::OpenAiBackendKind;
        use meerkat_core::{
            AccountLevelStatement, ModelApi, ReasoningBackend, ReasoningRouteObservation,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// Reports no route request-free; its projections are bound to
        /// `bound`.
        struct BoundRouteClient {
            bound: ReasoningRouteObservation,
            streams: Arc<AtomicUsize>,
        }

        #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
        impl LlmClient for BoundRouteClient {
            fn reasoning_route_of(
                &self,
                _projection: &crate::types::LlmReplayProjection,
            ) -> Option<ReasoningRouteObservation> {
                Some(self.bound.clone())
            }

            fn project_replay_messages(
                &self,
                messages: &[Message],
            ) -> Result<Vec<Message>, LlmError> {
                Ok(messages.to_vec())
            }

            fn stream<'a>(&'a self, _request: &'a LlmRequest) -> LlmStream<'a> {
                self.streams.fetch_add(1, Ordering::SeqCst);
                Box::pin(stream::iter([Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                })]))
            }

            fn provider(&self) -> meerkat_core::Provider {
                meerkat_core::Provider::Other
            }

            async fn health_check(&self) -> Result<(), LlmError> {
                Ok(())
            }
        }

        let observation = |api| ReasoningRouteObservation {
            backend: ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot),
            api,
            account: AccountLevelStatement::Stated(vec![EffortLevel::High]),
            operator_levels: None,
        };
        let bound = observation(ModelApi::ChatCompletions);
        let streams = Arc::new(AtomicUsize::new(0));
        let adapter = Arc::new(LlmClientAdapter::new(
            Arc::new(BoundRouteClient {
                bound: bound.clone(),
                streams: Arc::clone(&streams),
            }),
            "scripted-model".into(),
        ));
        let params = |witness: Option<ReasoningRouteObservation>| ProviderParamsOverride {
            reasoning_route_witness: witness.map(Box::new),
            ..Default::default()
        };
        let messages = vec![Message::User(UserMessage::text("hello"))];
        let route_changed = |error: AgentError| {
            assert!(
                matches!(
                    &error,
                    AgentError::Llm {
                        reason: LlmFailureReason::ProviderError(provider_error),
                        ..
                    } if provider_error.kind == LlmProviderErrorKind::AuthorizationRouteChanged
                ),
                "a stale route witness is a route change: {error:?}"
            );
        };

        // The level was resolved for the Responses route; the projection is
        // bound to the Chat Completions route.
        let stale = params(Some(observation(ModelApi::Responses)));
        route_changed(
            adapter
                .build_request(&messages, &[], 1024, None, Some(&stale))
                .map(|_| ())
                .expect_err("build_request refuses the stale witness"),
        );
        route_changed(
            adapter
                .stream_response(&messages, &[], 1024, None, Some(&stale))
                .await
                .map(|_| ())
                .expect_err("stream_response refuses the stale witness"),
        );
        route_changed(
            Arc::clone(&adapter)
                .prepare_request_attempt_authorized(
                    Arc::new(messages.clone()),
                    Arc::from(Vec::new()),
                    1024,
                    None,
                    Some(stale),
                    None,
                )
                .map(|_| ())
                .expect_err("prepare_request_attempt_authorized refuses the stale witness"),
        );
        assert_eq!(streams.load(Ordering::SeqCst), 0, "nothing is streamed");

        // The witnessed route is the projection's route: the request is sent.
        adapter
            .stream_response(&messages, &[], 1024, None, Some(&params(Some(bound))))
            .await
            .expect("a request on the witnessed route is served");
        assert_eq!(streams.load(Ordering::SeqCst), 1);

        // A request without a witness carries no resolved level: no comparison.
        adapter
            .stream_response(&messages, &[], 1024, None, Some(&params(None)))
            .await
            .expect("a request without a witness is served");
        assert_eq!(streams.load(Ordering::SeqCst), 2);
    }

    /// Counts what reaches the wire client: replay projections and streams.
    struct CountingClient {
        projections: Arc<std::sync::atomic::AtomicUsize>,
        streams: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    impl LlmClient for CountingClient {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            self.projections
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, _request: &'a LlmRequest) -> LlmStream<'a> {
            self.streams
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(stream::iter([Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            })]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// A request whose params still carry the provider-neutral level was
    /// never resolved for a route. The adapter refuses it before it builds
    /// anything, on every entry that makes a provider request, and the wire
    /// client sees neither a projection nor a stream.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn adapter_refuses_an_untranslated_neutral_effort() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let projections = Arc::new(AtomicUsize::new(0));
        let streams = Arc::new(AtomicUsize::new(0));
        let adapter = Arc::new(LlmClientAdapter::new(
            Arc::new(CountingClient {
                projections: Arc::clone(&projections),
                streams: Arc::clone(&streams),
            }),
            "scripted-model".into(),
        ));
        let params = ProviderParamsOverride {
            reasoning_effort: Some(meerkat_core::model_profile::capabilities::EffortLevel::High),
            ..Default::default()
        };
        let messages = vec![Message::User(UserMessage::text("hello"))];
        let unresolved = |error: AgentError| {
            assert!(
                matches!(
                    &error,
                    AgentError::InternalError(message)
                        if message == "reasoning_effort reached the provider adapter unresolved"
                ),
                "unexpected refusal: {error:?}"
            );
        };

        unresolved(
            adapter
                .build_request(&messages, &[], 1024, None, Some(&params))
                .map(|_| ())
                .expect_err("build_request refuses the level"),
        );
        unresolved(
            adapter
                .stream_response(&messages, &[], 1024, None, Some(&params))
                .await
                .map(|_| ())
                .expect_err("stream_response refuses the level"),
        );
        unresolved(
            adapter
                .stream_response_authorized(&messages, &[], 1024, None, Some(&params), None)
                .await
                .map(|_| ())
                .expect_err("stream_response_authorized refuses the level"),
        );
        unresolved(
            Arc::clone(&adapter)
                .prepare_request_attempt(
                    Arc::new(messages.clone()),
                    Arc::from(Vec::new()),
                    1024,
                    None,
                    Some(params.clone()),
                )
                .map(|_| ())
                .expect_err("prepare_request_attempt refuses the level"),
        );
        unresolved(
            Arc::clone(&adapter)
                .prepare_request_attempt_authorized(
                    Arc::new(messages.clone()),
                    Arc::from(Vec::new()),
                    1024,
                    None,
                    Some(params),
                    None,
                )
                .map(|_| ())
                .expect_err("prepare_request_attempt_authorized refuses the level"),
        );
        assert_eq!(projections.load(Ordering::SeqCst), 0);
        assert_eq!(streams.load(Ordering::SeqCst), 0);

        // The same request without the level is built and streamed.
        adapter
            .stream_response(&messages, &[], 1024, None, None)
            .await
            .expect("a request without the level is served");
        assert_eq!(projections.load(Ordering::SeqCst), 1);
        assert_eq!(streams.load(Ordering::SeqCst), 1);
    }
}
