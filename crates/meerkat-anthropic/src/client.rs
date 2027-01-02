//! Anthropic Claude API client
//!
//! Implements the LlmClient trait for Anthropic's Claude API.

use async_trait::async_trait;
use futures::StreamExt;
use meerkat_core::lifecycle::run_primitive::{
    AnthropicCacheControlPolicy, AnthropicCacheTtl, AnthropicCompactionConfig,
    AnthropicContextWindow, AnthropicEffort, AnthropicInferenceGeo, AnthropicProviderTag,
    AnthropicThinkingConfig, ProviderTag,
};
use meerkat_core::schema::{CompiledSchema, SchemaError};
use meerkat_core::{
    AssistantBlock, BlockAssistantMessage, ContentBlock, ImageData, Message, OutputSchema,
    Provider, ProviderStopDetail, ServerToolKind, StopReason, SystemNoticeBlock,
    SystemNoticeMessage, ToolResult, Usage,
};
use meerkat_llm_core::LlmError;
use meerkat_llm_core::error::ProviderErrorObject;
use meerkat_llm_core::{LlmClient, LlmDoneOutcome, LlmEvent, LlmRequest, LlmStream};
use meerkat_llm_core::{http, streaming};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::time::Duration;

use crate::tool_schema_root::{
    kind_of, project_tool_schema_root, root_needs_projection, tool_schema_refusal,
};

/// Default connect timeout
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Default request timeout
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_mins(5);

/// Default pool idle timeout
const DEFAULT_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// SSE buffer capacity to reduce reallocations
const SSE_BUFFER_CAPACITY: usize = 4096;
const CLAUDE_AI_OAUTH_SYSTEM_MARKER: &str =
    "You are a Claude agent, built on Anthropic's Claude Agent SDK.";
const CLAUDE_AI_OAUTH_AUTHORIZER_LABEL: &str = "claude-ai-oauth";

/// Client for Anthropic API
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct AnthropicClient {
    api_key: String,
    base_url: String,
    /// The provider HTTP client built for `base_url`, or why it could not be
    /// built. A failed build fails each request sent through it (every
    /// request without an authorization check) with that error; no other
    /// client (a default one, or the one built for a previous base URL)
    /// stands in for it. A request with an authorization check uses
    /// `checked_http` instead.
    http: Result<reqwest::Client, LlmError>,
    /// The client for requests with an authorization check: built on first
    /// use, for the `base_url` current then, with redirects and retries off.
    #[cfg(not(target_arch = "wasm32"))]
    checked_http: std::sync::OnceLock<Result<reqwest::Client, LlmError>>,
    connect_timeout: Duration,
    request_timeout: Duration,
    pool_idle_timeout: Duration,
    /// Backend-owned fallback cache policy: `Automatic` wherever the backend
    /// supports Anthropic's request-wide automatic breakpoint (the builder
    /// default), `Disabled` where it does not (Bedrock, Copilot). A typed
    /// per-request or profile `cache_control` always wins over this default.
    default_cache_control: AnthropicCacheControlPolicy,
    /// Whether this backend accepts Anthropic's request-wide automatic cache
    /// policy. Amazon Bedrock supports manual breakpoints but not this mode.
    automatic_cache_control_supported: bool,
    /// Whether this backend documents Anthropic's thinking-block binding
    /// controls (the Claude API, Google Cloud and Microsoft Foundry; not
    /// Amazon Bedrock or the Copilot route). See
    /// [`AnthropicClientBuilder::thinking_binding_controls_supported`].
    thinking_binding_controls_supported: bool,
    /// Dynamic authorizer — when set, replaces the `x-api-key` header
    /// path with `HttpAuthorizer::authorize` invocation (used for
    /// OAuth and cloud backends where the Bearer token is acquired at
    /// request time).
    authorizer: Option<std::sync::Arc<dyn meerkat_core::HttpAuthorizer>>,
    /// A model this client's backend lists under another id than the
    /// request's: the request's model and the id the wire names for it. Set
    /// by the GitHub Copilot route (the builder's `wire_model`).
    wire_model: Option<(String, String)>,
    /// The backend this client's requests go to; see
    /// [`AnthropicClientBuilder::backend`].
    backend: meerkat_core::provider_matrix::AnthropicBackendKind,
}

/// Builder for AnthropicClient
pub struct AnthropicClientBuilder {
    api_key: String,
    base_url: String,
    connect_timeout: Duration,
    request_timeout: Duration,
    pool_idle_timeout: Duration,
    default_cache_control: AnthropicCacheControlPolicy,
    automatic_cache_control_supported: bool,
    thinking_binding_controls_supported: bool,
    authorizer: Option<std::sync::Arc<dyn meerkat_core::HttpAuthorizer>>,
    wire_model: Option<(String, String)>,
    backend: meerkat_core::provider_matrix::AnthropicBackendKind,
}

impl AnthropicClientBuilder {
    pub fn new(api_key: String) -> Self {
        Self {
            api_key,
            base_url: "https://api.anthropic.com".to_string(),
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            pool_idle_timeout: DEFAULT_POOL_IDLE_TIMEOUT,
            default_cache_control: AnthropicCacheControlPolicy::Automatic,
            automatic_cache_control_supported: true,
            thinking_binding_controls_supported: true,
            authorizer: None,
            wire_model: None,
            backend: meerkat_core::provider_matrix::AnthropicBackendKind::AnthropicApi,
        }
    }

    /// Declare the backend this client's requests go to. The builder starts
    /// from the Claude API (`anthropic_api`), the backend of its default base
    /// URL; provider runtimes set the backend of the connection they build
    /// the client for. The client reports it as its route
    /// (`LlmClient::reasoning_route`) and nothing else reads it: no request,
    /// header or default changes with it. A direct builder user who points
    /// the client at Amazon Bedrock, Google Cloud, Microsoft Foundry or a
    /// GitHub Copilot account names that backend here.
    pub fn backend(mut self, backend: meerkat_core::provider_matrix::AnthropicBackendKind) -> Self {
        self.backend = backend;
        self
    }

    /// Name `wire_model` on the wire for requests whose model is `model`.
    /// For a backend that lists the model under an id of its own (a GitHub
    /// Copilot account writes `claude-opus-5.5` for the catalog's
    /// `claude-opus-5-5`). Only the request's `model` field changes: the
    /// request's own model keeps selecting the catalog row, so its
    /// capabilities, beta headers and thinking shape are that row's.
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    pub(crate) fn wire_model(mut self, model: &str, wire_model: &str) -> Self {
        self.wire_model =
            (model != wire_model).then(|| (model.to_string(), wire_model.to_string()));
        self
    }

    /// Set custom base URL. The route the client reports
    /// (`LlmClient::reasoning_route`) does not follow the URL: a client
    /// pointed at another backend names it with [`Self::backend`].
    pub fn base_url(mut self, url: String) -> Self {
        self.base_url = url;
        self
    }

    /// Attach a dynamic authorizer (Vertex/Foundry Bearer token path).
    /// When set, `x-api-key` is NOT sent; the authorizer injects its
    /// own headers (typically `Authorization: Bearer <token>`).
    pub fn authorizer(
        mut self,
        authorizer: std::sync::Arc<dyn meerkat_core::HttpAuthorizer>,
    ) -> Self {
        self.authorizer = Some(authorizer);
        self
    }

    /// Set the backend-owned default prompt-cache policy.
    ///
    /// The builder starts from `Automatic`. Per-request typed provider params
    /// still take precedence. Provider runtimes use this to disable automatic
    /// caching for Amazon Bedrock and the Copilot route while keeping it
    /// enabled for Anthropic API, Vertex, and Foundry; a direct builder user
    /// targeting a custom backend without automatic support must pair a
    /// non-automatic policy here with
    /// [`automatic_cache_control_supported(false)`](Self::automatic_cache_control_supported).
    pub fn default_cache_control(mut self, policy: AnthropicCacheControlPolicy) -> Self {
        self.default_cache_control = policy;
        self
    }

    /// Declare whether the selected backend supports request-wide automatic
    /// prompt caching.
    ///
    /// This is a capability guard, separate from the default policy: an
    /// explicit per-request `Automatic` override is rejected locally when the
    /// backend does not support it.
    pub fn automatic_cache_control_supported(mut self, supported: bool) -> Self {
        self.automatic_cache_control_supported = supported;
        self
    }

    /// Declare whether the selected backend documents Anthropic's
    /// thinking-block binding controls (`thinking.block_binding` with the
    /// `thinking-binding-controls-2026-08-01` beta).
    ///
    /// The builder starts from `true`, the Claude API's answer. Provider
    /// runtimes set `false` for Amazon Bedrock and the Copilot route. Where it
    /// is supported, a request to a model whose catalog row lists the beta
    /// asks Anthropic to drop, rather than refuse, a replayed thinking block
    /// whose system prompt, tools or earlier messages changed: beside
    /// `adaptive` or `enabled` thinking, and beside the model's own default
    /// (adaptive) when thinking is omitted; never beside `between_tools` or
    /// `disabled`. A model id with no catalog row (a dated snapshot, a proxy
    /// alias, a custom model entry) asks it beside configured `adaptive` or
    /// `enabled` thinking only: no row names its default, so with thinking
    /// omitted it sends no control. A direct builder user targeting another
    /// backend that does not document the beta sets `false`.
    ///
    /// A request that carries no control (every request when this is
    /// `false`) to a model that may check replayed thinking blocks (its
    /// catalog row lists the beta, or it has no catalog row) replays the
    /// thinking of the turn in progress only, never that of completed turns,
    /// and one that is refused with a 400 while it replays thinking is sent
    /// once more without any thinking block (and without manual `enabled`
    /// thinking); if that fails too, the first error is returned, or the
    /// resend's own error when it is one the caller retries (a rate limit, an
    /// overload, a server or network error).
    /// <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
    pub fn thinking_binding_controls_supported(mut self, supported: bool) -> Self {
        self.thinking_binding_controls_supported = supported;
        self
    }

    /// Set connection timeout
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Set request timeout
    pub fn request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    /// Set pool idle timeout
    pub fn pool_idle_timeout(mut self, timeout: Duration) -> Self {
        self.pool_idle_timeout = timeout;
        self
    }

    /// Build the client with configured HTTP settings
    pub fn build(self) -> Result<AnthropicClient, LlmError> {
        let base_url = self.base_url;
        let connect_timeout = self.connect_timeout;
        let request_timeout = self.request_timeout;
        let pool_idle_timeout = self.pool_idle_timeout;
        #[cfg(not(target_arch = "wasm32"))]
        let builder = reqwest::Client::builder()
            .connect_timeout(connect_timeout)
            .timeout(request_timeout)
            .pool_idle_timeout(pool_idle_timeout)
            .pool_max_idle_per_host(4)
            .tcp_keepalive(Duration::from_secs(30));
        #[cfg(target_arch = "wasm32")]
        let builder = reqwest::Client::builder();
        let http = http::build_http_client_for_base_url(builder, &base_url)?;

        Ok(AnthropicClient {
            api_key: self.api_key,
            base_url,
            http: Ok(http),
            #[cfg(not(target_arch = "wasm32"))]
            checked_http: std::sync::OnceLock::new(),
            connect_timeout,
            request_timeout,
            pool_idle_timeout,
            default_cache_control: self.default_cache_control,
            automatic_cache_control_supported: self.automatic_cache_control_supported,
            thinking_binding_controls_supported: self.thinking_binding_controls_supported,
            authorizer: self.authorizer,
            wire_model: self.wire_model,
            backend: self.backend,
        })
    }
}

/// Extract the typed Anthropic provider tag from a request, or `None` if
/// the request does not carry one (callers pass a different variant or
/// leave `provider_params` empty).
fn anthropic_tag(request: &LlmRequest) -> Option<&AnthropicProviderTag> {
    match request.provider_params.as_ref()? {
        ProviderTag::Anthropic(t) => Some(t),
        _ => None,
    }
}

fn catalog_beta_value(
    request: &LlmRequest,
    feature: meerkat_core::model_profile::capabilities::BetaFeature,
) -> Option<&'static str> {
    meerkat_models::capabilities_for(Provider::Anthropic, &request.model)?
        .beta_headers
        .iter()
        .find(|header| header.feature == feature)
        .map(|header| header.header_value)
}

/// The thinking-binding beta header value for `request`: the model's catalog
/// row decides when it has one (a row without the beta, such as an older
/// model, gets none). An id with no catalog row at all (a proxy alias, a
/// dated snapshot, a custom `[models.<id>]` entry) may serve a prefix-checked
/// model, so it gets the beta when the request configures `adaptive` or
/// `enabled` thinking itself (a legacy budget lowers to `enabled`): on every
/// such request, from a session's first, as a catalogued row that lists the
/// beta does, so the request shape stays the same across the session. With
/// thinking omitted an uncatalogued id gets nothing: no catalog row says what
/// its default is (the alias may serve an `enabled`-only model that refuses
/// `adaptive`).
///
/// Sending the control to an uncatalogued id that serves a model without
/// the prefix check is safe: the control is documented to work across
/// models ("Models that don't run the prefix check accept the object and
/// report only blocks dropped because the model can't read them, so one
/// request body works across models"). The documented refusals are the
/// object without its beta header, and the object beside `between_tools` on
/// Claude Sonnet 5.5 or `disabled` on Claude Haiku 5.5, which
/// [`thinking_block_binding`] never places it beside.
/// <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
fn thinking_binding_beta_value(request: &LlmRequest) -> Option<&'static str> {
    use meerkat_core::model_profile::capabilities::BetaFeature;
    if meerkat_models::capabilities_for(Provider::Anthropic, &request.model).is_some() {
        return catalog_beta_value(request, BetaFeature::ThinkingBindingControls);
    }
    let configures_thinking = thinking_block_binding(
        anthropic_tag(request),
        request.tool_choice.forces_a_tool_call(),
    ) == ThinkingBlockBinding::BesideConfiguredThinking;
    configures_thinking
        .then_some(meerkat_models::ANTHROPIC_THINKING_BINDING_CONTROLS_BETA.header_value)
}

fn catalog_context_beta_value(request: &LlmRequest) -> Option<&'static str> {
    let header = meerkat_models::capabilities_for(Provider::Anthropic, &request.model)?
        .context_window_beta?
        .header;
    header.strip_prefix("anthropic-beta: ")
}

/// The `anthropic-beta` values `body`, lowered from `request`, needs. Owned
/// strings, because authorizer-injected betas are split from a temporary
/// string and need owned storage.
fn request_betas(request: &LlmRequest, body: &Value) -> Vec<String> {
    use meerkat_core::model_profile::capabilities::BetaFeature;
    let mut betas: Vec<String> = Vec::new();

    // Legacy thinking (type: "enabled") requires interleaved-thinking header
    // Adaptive thinking does NOT need this header.
    let thinking_type = body
        .get("thinking")
        .and_then(|t| t.get("type"))
        .and_then(|t| t.as_str());
    if thinking_type == Some("enabled")
        && let Some(beta) = catalog_beta_value(request, BetaFeature::InterleavedThinking)
    {
        betas.push(beta.to_string());
    }

    // Structured output format requires beta header
    if body
        .get("output_config")
        .and_then(|c| c.get("format"))
        .is_some()
        && let Some(beta) = catalog_beta_value(request, BetaFeature::StructuredOutput)
    {
        betas.push(beta.to_string());
    }

    // 1M context window (opt-in via typed AnthropicProviderTag.context)
    if anthropic_tag(request).and_then(|t| t.context) == Some(AnthropicContextWindow::OneMegabyte)
        && let Some(beta) = catalog_context_beta_value(request)
    {
        betas.push(beta.to_string());
    }

    // Compaction API (beta)
    if body.get("context_management").is_some()
        && let Some(beta) = catalog_beta_value(request, BetaFeature::Compaction)
    {
        betas.push(beta.to_string());
    }

    // Thinking-block binding controls (beta), exactly when the body
    // carries the control (`apply_thinking_block_binding`).
    if body
        .get("thinking")
        .and_then(|thinking| thinking.get("block_binding"))
        .is_some()
        && let Some(beta) = thinking_binding_beta_value(request)
    {
        betas.push(beta.to_string());
    }
    betas
}

/// Where Anthropic's thinking-block binding control goes in a request to a
/// model whose catalog row lists the binding beta, or to an uncatalogued id
/// whose request configures thinking ([`thinking_binding_beta_value`]), on a
/// backend that documents it.
///
/// The control (`thinking.block_binding.prefix_mismatch_behavior:
/// "drop_block"`) is accepted beside `adaptive` and `enabled` thinking only;
/// `between_tools` takes no other field, and Claude Haiku 5.5 refuses it
/// beside `disabled`.
/// <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThinkingBlockBinding {
    /// Beside the configured `adaptive` or `enabled` thinking (a legacy
    /// budget lowers to `enabled`).
    BesideConfiguredThinking,
    /// Thinking omitted, catalogued rows only: beside the model's own
    /// default, adaptive. Every row that lists the beta is documented
    /// thinking-on by default, so naming the default turns nothing on. An
    /// uncatalogued id never names a default ([`thinking_binding_beta_value`]
    /// sends it no control with thinking omitted).
    BesideModelDefault,
    /// No control: `between_tools` and `disabled` refuse it, and a request
    /// that forces a tool call with thinking omitted keeps today's shape
    /// (this client refuses a forced call beside explicit thinking).
    NotSent,
}

fn thinking_block_binding(
    tag: Option<&AnthropicProviderTag>,
    forces_a_tool_call: bool,
) -> ThinkingBlockBinding {
    match tag.and_then(|tag| tag.thinking.as_ref()) {
        Some(AnthropicThinkingConfig::Adaptive | AnthropicThinkingConfig::Enabled { .. }) => {
            ThinkingBlockBinding::BesideConfiguredThinking
        }
        Some(AnthropicThinkingConfig::BetweenTools | AnthropicThinkingConfig::Disabled) => {
            ThinkingBlockBinding::NotSent
        }
        None if tag.is_some_and(|tag| tag.thinking_budget_tokens.is_some()) => {
            ThinkingBlockBinding::BesideConfiguredThinking
        }
        None if forces_a_tool_call => ThinkingBlockBinding::NotSent,
        None => ThinkingBlockBinding::BesideModelDefault,
    }
}

/// Which replayed thinking blocks a request sends.
///
/// Models with prefix checks compare every replayed thinking block against
/// the system prompt, tools and earlier messages it was produced under.
/// Opus and Sonnet 5.6 reject a changed prefix by default, even on accounts
/// where the 5.5 models allowed it. The binding control asks the API to drop
/// such blocks instead. A request that cannot carry it (the backend does not
/// document it, as Amazon Bedrock and the Copilot route do not, or
/// [`thinking_block_binding`] does not place it) replays the thinking of the
/// turn in progress only. Anthropic allows that ("Allowed: outside tool use,
/// omit prior turns' thinking"), and removing the oldest blocks leaves the
/// later ones valid.
/// <https://platform.claude.com/docs/en/build-with-claude/thinking>
/// <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThinkingReplay {
    /// Every replayed block: the request carries the binding control, or its
    /// model does not check replayed blocks.
    Whole,
    /// The thinking of the turn in progress only: the request carries no
    /// binding control and its model may check replayed blocks.
    TurnInProgress,
}

/// Whether `model` may check replayed thinking blocks against their prefix:
/// its catalog row lists the binding beta (the prefix-checked models), or the
/// id has no catalog row (a dated snapshot, a proxy alias, a Copilot account
/// model, a `[models.<id>]` entry) and may serve one.
fn model_may_check_thinking_prefix(model: &str) -> bool {
    use meerkat_core::model_profile::capabilities::BetaFeature;
    meerkat_models::capabilities_for(Provider::Anthropic, model).is_none_or(|capabilities| {
        capabilities
            .beta_headers
            .iter()
            .any(|header| header.feature == BetaFeature::ThinkingBindingControls)
    })
}

/// A run of consecutive non-assistant messages.
struct MessageRun {
    first: usize,
    /// Holds a user turn: a `User` or `SystemNotice` row.
    opens_a_turn: bool,
    /// Holds tool results, which continue the assistant turn before the run.
    carries_tool_results: bool,
}

impl MessageRun {
    fn starts_a_turn(&self) -> bool {
        self.opens_a_turn && !self.carries_tool_results
    }
}

/// The index of the first message of the turn in progress: the start of the
/// last run of non-assistant messages that holds a user turn and no tool
/// results. A run that carries tool results continues the assistant turn
/// before it, a steer or a notice written after them included (the API joins
/// consecutive user messages), and System rows open no turn. Assistant
/// messages before the index belong to completed turns. `None` when no run
/// starts a turn.
fn turn_in_progress_start<'m>(messages: impl IntoIterator<Item = &'m Message>) -> Option<usize> {
    let mut start = None;
    let mut run: Option<MessageRun> = None;
    for (index, message) in messages.into_iter().enumerate() {
        if matches!(message, Message::BlockAssistant(_)) {
            if let Some(ended) = run.take()
                && ended.starts_a_turn()
            {
                start = Some(ended.first);
            }
            continue;
        }
        let current = run.get_or_insert(MessageRun {
            first: index,
            opens_a_turn: false,
            carries_tool_results: false,
        });
        match message {
            Message::User(_) | Message::SystemNotice(_) => current.opens_a_turn = true,
            Message::ToolResults { .. } => current.carries_tool_results = true,
            Message::System(_) | Message::BlockAssistant(_) => {}
        }
    }
    if let Some(last) = run
        && last.starts_a_turn()
    {
        start = Some(last.first);
    }
    start
}

/// Whether `block` replays as a `thinking` or `redacted_thinking` block.
fn is_replayed_thinking(block: &AssistantBlock) -> bool {
    matches!(
        block,
        AssistantBlock::Reasoning { meta: Some(meta), .. }
            if matches!(
                meta.as_ref(),
                meerkat_core::ProviderMeta::Anthropic { .. }
                    | meerkat_core::ProviderMeta::AnthropicRedacted { .. }
            )
    )
}

/// Whether `block` lowers to content of the request (see
/// `build_request_body`), thinking aside.
fn lowers_to_content(block: &AssistantBlock) -> bool {
    match block {
        AssistantBlock::Text { text, .. } => !text.is_empty(),
        AssistantBlock::Reasoning {
            meta: Some(meta), ..
        } => matches!(
            meta.as_ref(),
            meerkat_core::ProviderMeta::AnthropicCompaction { .. }
        ),
        AssistantBlock::ToolUse { .. } | AssistantBlock::ServerToolContent { .. } => true,
        _ => false,
    }
}

/// Whether `message` is an assistant message whose replayed thinking is all
/// it would send.
fn sends_only_replayed_thinking(message: &Message) -> bool {
    matches!(
        message,
        Message::BlockAssistant(assistant)
            if assistant.blocks.iter().any(is_replayed_thinking)
                && !assistant.blocks.iter().any(lowers_to_content)
    )
}

/// `message` without its replayed thinking blocks, or `None` when nothing
/// else of it would be sent (the API refuses an assistant message without
/// content).
fn without_replayed_thinking(message: &Message) -> Option<Message> {
    let Message::BlockAssistant(assistant) = message else {
        return Some(message.clone());
    };
    if !assistant.blocks.iter().any(is_replayed_thinking) {
        return Some(message.clone());
    }
    let blocks: Vec<AssistantBlock> = assistant
        .blocks
        .iter()
        .filter(|block| !is_replayed_thinking(block))
        .cloned()
        .collect();
    blocks.iter().any(lowers_to_content).then(|| {
        Message::BlockAssistant(BlockAssistantMessage {
            blocks,
            stop_reason: assistant.stop_reason,
            identity: assistant.identity.clone(),
            assistant_message_id: assistant.assistant_message_id,
            created_at: assistant.created_at,
        })
    })
}

/// Remove every `thinking` and `redacted_thinking` block from the assistant
/// messages of `body`, leave out a message this empties, and return how many
/// blocks it removed.
fn remove_replayed_thinking(body: &mut Value) -> usize {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return 0;
    };
    let mut removed = 0;
    let mut emptied = Vec::with_capacity(messages.len());
    for message in messages.iter_mut() {
        let is_assistant = message.get("role").and_then(Value::as_str) == Some("assistant");
        let content = message
            .get_mut("content")
            .and_then(Value::as_array_mut)
            .filter(|_| is_assistant);
        let Some(content) = content else {
            emptied.push(false);
            continue;
        };
        let before = content.len();
        content.retain(|block| {
            !matches!(
                block.get("type").and_then(Value::as_str),
                Some("thinking" | "redacted_thinking")
            )
        });
        removed += before - content.len();
        emptied.push(before > 0 && content.is_empty());
    }
    let mut emptied = emptied.into_iter();
    messages.retain(|_| !emptied.next().unwrap_or(false));
    removed
}

/// One entry of the `input_transformations` report that Anthropic returns
/// under the thinking-binding beta: a replayed thinking block the API dropped,
/// or let through although it failed the prefix check.
/// <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
#[derive(Debug, Clone, PartialEq, Eq)]
struct InputTransformation {
    kind: InputTransformationKind,
    /// The block's position in the request, for example
    /// `messages.1.content.0`.
    path: Option<String>,
    reason: Option<InputTransformationReason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InputTransformationKind {
    /// `thinking_dropped`: the model answered without the block (not billed),
    /// and the prompt cache restarts at the first dropped block.
    ThinkingDropped,
    /// `thinking_mismatch_allowed`: the block failed the prefix check and
    /// still reached the model (billed).
    ThinkingMismatchAllowed,
    /// A kind this client does not know, kept verbatim.
    Unrecognized(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InputTransformationReason {
    /// `system`, `tools` or an earlier message changed after the block was
    /// produced.
    PrefixBindingMismatch,
    /// The block came from a model the serving model cannot read.
    ModelBindingMismatch,
    /// The block came from another account.
    OrganizationBindingMismatch,
    /// A reason this client does not know, kept verbatim.
    Unrecognized(String),
}

impl InputTransformation {
    /// Read the report best-effort: it is evidence about the request, so its
    /// shape never fails the stream that carries it. An array yields each
    /// object entry that names its `type`; any other shape reads as no entry.
    fn list_from_evidence(value: Value) -> Vec<Self> {
        let Value::Array(entries) = value else {
            return Vec::new();
        };
        entries
            .into_iter()
            .filter_map(|entry| {
                let text = |name: &str| entry.get(name).and_then(Value::as_str).map(str::to_owned);
                let kind = match text("type")?.as_str() {
                    "thinking_dropped" => InputTransformationKind::ThinkingDropped,
                    "thinking_mismatch_allowed" => InputTransformationKind::ThinkingMismatchAllowed,
                    other => InputTransformationKind::Unrecognized(other.to_owned()),
                };
                let reason = text("reason").map(|reason| match reason.as_str() {
                    "prefix_binding_mismatch" => InputTransformationReason::PrefixBindingMismatch,
                    "model_binding_mismatch" => InputTransformationReason::ModelBindingMismatch,
                    "organization_binding_mismatch" => {
                        InputTransformationReason::OrganizationBindingMismatch
                    }
                    _ => InputTransformationReason::Unrecognized(reason),
                });
                Some(Self {
                    kind,
                    path: text("path"),
                    reason,
                })
            })
            .collect()
    }
}

impl std::fmt::Display for InputTransformationKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ThinkingDropped => "thinking_dropped",
            Self::ThinkingMismatchAllowed => "thinking_mismatch_allowed",
            Self::Unrecognized(kind) => kind,
        })
    }
}

impl std::fmt::Display for InputTransformationReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::PrefixBindingMismatch => "prefix_binding_mismatch",
            Self::ModelBindingMismatch => "model_binding_mismatch",
            Self::OrganizationBindingMismatch => "organization_binding_mismatch",
            Self::Unrecognized(reason) => reason,
        })
    }
}

/// The entries of one report, rendered `path kind (reason)` and separated by
/// `; `, for a log field.
struct InputTransformationList<'a>(&'a [InputTransformation]);

impl std::fmt::Display for InputTransformationList<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, entry) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("; ")?;
            }
            write!(
                f,
                "{} {}",
                entry.path.as_deref().unwrap_or("(no path)"),
                entry.kind
            )?;
            if let Some(reason) = &entry.reason {
                write!(f, " ({reason})")?;
            }
        }
        Ok(())
    }
}

/// Record the replayed thinking blocks Anthropic reported in
/// `input_transformations` on the response to a request for `model`.
///
/// A dropped block is reasoning the model answered without, and the prompt
/// cache restarts at the first one; a block let through failed the check and
/// reached the model anyway. Either is worth a host's attention, so a
/// non-empty report is a warning that names each block, its kind and its
/// reason. An empty report (the usual answer under the beta) records nothing.
fn report_input_transformations(model: &str, event: &'static str, report: Value) {
    let entries = InputTransformation::list_from_evidence(report);
    if entries.is_empty() {
        return;
    }
    let count =
        |kind: &InputTransformationKind| entries.iter().filter(|entry| &entry.kind == kind).count();
    tracing::warn!(
        model,
        event,
        dropped = count(&InputTransformationKind::ThinkingDropped),
        reached_model = count(&InputTransformationKind::ThinkingMismatchAllowed),
        blocks = %InputTransformationList(&entries),
        "Anthropic reported replayed thinking blocks it dropped or let through: the model \
         answered without the dropped reasoning, and the prompt cache restarts at the first \
         dropped block"
    );
}

fn invalid_replay(message: impl Into<String>) -> LlmError {
    LlmError::InvalidRequest {
        message: message.into(),
    }
}

fn project_anthropic_content_blocks(
    replay_application: &mut meerkat_core::ReplayApplication<'_>,
    message: meerkat_core::ReplayMessageIndex,
    blocks: &[ContentBlock],
) -> Result<Vec<ContentBlock>, LlmError> {
    blocks
        .iter()
        .enumerate()
        .map(|(block_index, block)| {
            let subject = meerkat_core::ReplaySubject::UserContent {
                message,
                block: meerkat_core::ReplayUserContentIndex(block_index),
            };
            let projected = match replay_application
                .next(subject)
                .map_err(|error| invalid_replay(error.to_string()))?
            {
                meerkat_core::ReplayDisposition::Preserve => block.clone(),
                meerkat_core::ReplayDisposition::LowerToText => ContentBlock::Text {
                    text: block.text_projection().into_owned(),
                },
                disposition => {
                    return Err(invalid_replay(format!(
                        "Anthropic replay cannot apply user-content disposition {disposition:?}"
                    )));
                }
            };
            replay_application
                .record_content(subject, block, &projected)
                .map_err(|error| invalid_replay(error.to_string()))?;
            Ok(projected)
        })
        .collect()
}

fn project_anthropic_tool_result(
    replay_application: &mut meerkat_core::ReplayApplication<'_>,
    message: meerkat_core::ReplayMessageIndex,
    result_index: meerkat_core::ReplayToolResultIndex,
    result: &ToolResult,
) -> Result<ToolResult, LlmError> {
    replay_application
        .project_tool_result(message, result_index, result)
        .map_err(|error| invalid_replay(error.to_string()))
}

fn anthropic_server_tool_content_replayable(content: &Value) -> bool {
    match content.get("type").and_then(Value::as_str) {
        Some("server_tool_use" | "web_search_tool_result") => true,
        // Sessions recorded before the streamed result kept its `type` hold
        // the result body alone (`{"content": [...]}`). It is still the result
        // of the preceding `server_tool_use`, and replaying one without the
        // other is a request Anthropic refuses.
        None => content.get("content").is_some(),
        Some(_) => false,
    }
}

fn project_anthropic_assistant_blocks(
    replay_application: &mut meerkat_core::ReplayApplication<'_>,
    message: meerkat_core::ReplayMessageIndex,
    blocks: &[AssistantBlock],
) -> Result<Vec<AssistantBlock>, LlmError> {
    // Provider tool content that was kept as text (a string in place of the
    // provider's object) is not sent again, and neither is the block it
    // pairs with: a use without its result, or a result without its use, is
    // a request Anthropic refuses. The id on the block pairs the two.
    let kept_as_text: std::collections::BTreeSet<&str> = blocks
        .iter()
        .filter_map(|block| match block {
            AssistantBlock::ServerToolContent {
                id: Some(id),
                content: Value::String(_),
                ..
            } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    blocks
        .iter()
        .enumerate()
        .map(|(block_index, block)| {
            let subject = meerkat_core::ReplaySubject::AssistantBlock {
                message,
                block: meerkat_core::ReplayAssistantBlockIndex(block_index),
            };
            let projected = match block {
                AssistantBlock::Text { text, .. } if text.is_empty() => None,
                AssistantBlock::Text { .. } | AssistantBlock::ToolUse { .. } => Some(
                    meerkat_core::ReplayWireFamily::Anthropic.strip_foreign_metadata(block.clone()),
                ),
                // Spoken transcripts replay back as plain text. Anthropic does
                // not have a realtime audio surface today; if a Meerkat session
                // contains transcript blocks (e.g. cross-provider replay),
                // surface them as plain text so the assistant history is
                // visible to the model.
                AssistantBlock::Transcript { text, .. } if text.is_empty() => None,
                AssistantBlock::Transcript { text, source, .. } => Some(AssistantBlock::Text {
                    text: source.text_for_model(text).into_owned(),
                    meta: None,
                }),
                AssistantBlock::Reasoning { meta, .. } => match meta.as_deref() {
                    Some(
                        meerkat_core::ProviderMeta::Anthropic { .. }
                        | meerkat_core::ProviderMeta::AnthropicRedacted { .. }
                        | meerkat_core::ProviderMeta::AnthropicCompaction { .. },
                    ) => Some(
                        meerkat_core::ReplayWireFamily::Anthropic
                            .strip_foreign_metadata(block.clone()),
                    ),
                    _ => None,
                },
                AssistantBlock::ServerToolContent { id, content, .. }
                    if anthropic_server_tool_content_replayable(content)
                        && !id.as_deref().is_some_and(|id| kept_as_text.contains(id)) =>
                {
                    Some(
                        meerkat_core::ReplayWireFamily::Anthropic
                            .strip_foreign_metadata(block.clone()),
                    )
                }
                AssistantBlock::Image { .. } | AssistantBlock::ServerToolContent { .. } => None,
                _ => {
                    return Err(invalid_replay(
                        "Anthropic replay cannot project unknown assistant block",
                    ));
                }
            };
            replay_application
                .record_assistant(subject, block, projected.as_ref())
                .map_err(|error| invalid_replay(error.to_string()))?;
            if let Some(meta) = meerkat_core::replay_provider_metadata(block) {
                replay_application
                    .record_provider_metadata(
                        meerkat_core::ReplaySubject::ProviderMetadata {
                            message,
                            block: meerkat_core::ReplayAssistantBlockIndex(block_index),
                        },
                        meta,
                        block,
                        projected.as_ref(),
                    )
                    .map_err(|error| invalid_replay(error.to_string()))?;
            }
            Ok(projected)
        })
        .filter_map(|result| result.transpose())
        .collect()
}

fn anthropic_replay_plan(messages: &[Message]) -> Result<meerkat_core::ReplayPlan, LlmError> {
    meerkat_core::ReplayPlan::build(
        messages,
        meerkat_core::ReplayTarget::new(
            meerkat_core::ReplayWireFamily::Anthropic,
            true,
            false,
            true,
            meerkat_core::ReplayToolResultProjection::PreserveBlocks,
            meerkat_core::ReplayReasoningProjection::ProviderNative,
        ),
    )
    .map_err(|error| invalid_replay(error.to_string()))
}

// Pressure and dispatch each validate the current request. A prepared request
// may have replacement messages. Borrow only if the complete replay plan
// validates in place, otherwise let ordinary projection change or reject it.
fn validate_plain_anthropic_replay(
    plan: &meerkat_core::ReplayPlan,
    messages: &[Message],
) -> Result<bool, meerkat_core::ReplayPlanError> {
    use meerkat_core::{
        ReplayAssistantBlockIndex, ReplayMessageIndex, ReplaySubject, ReplayUserContentIndex,
    };
    // A late tool result would otherwise replay the whole prefix twice.
    if messages.iter().any(|message| {
        matches!(
            message,
            Message::ToolResults { .. } | Message::SystemNotice(_)
        )
    }) {
        return Ok(false);
    }
    let mut application = plan.application();
    for (index, source) in messages.iter().enumerate() {
        let message = ReplayMessageIndex(index);
        application.record_message(
            ReplaySubject::Message(message),
            source,
            matches!(source, Message::System(_)).then_some(source),
        )?;
        match source {
            Message::System(_) => {}
            Message::User(user) => {
                for (index, block) in user.content.iter().enumerate() {
                    if !matches!(block, ContentBlock::Text { .. }) {
                        return Ok(false);
                    }
                    application.record_content(
                        ReplaySubject::UserContent {
                            message,
                            block: ReplayUserContentIndex(index),
                        },
                        block,
                        block,
                    )?;
                }
            }
            Message::BlockAssistant(assistant) if !assistant.blocks.is_empty() => {
                for (index, block) in assistant.blocks.iter().enumerate() {
                    if !matches!(block, AssistantBlock::Text { text, meta: None } if !text.is_empty())
                    {
                        return Ok(false);
                    }
                    application.record_assistant(
                        ReplaySubject::AssistantBlock {
                            message,
                            block: ReplayAssistantBlockIndex(index),
                        },
                        block,
                        Some(block),
                    )?;
                }
            }
            _ => return Ok(false),
        }
    }
    plan.validate_projected(messages, messages, application)?;
    Ok(true)
}

fn anthropic_replay_request(request: &LlmRequest) -> Result<Cow<'_, LlmRequest>, LlmError> {
    let messages = &request.messages;
    let plan = anthropic_replay_plan(messages)?;
    if matches!(validate_plain_anthropic_replay(&plan, messages), Ok(true)) {
        return Ok(Cow::Borrowed(request));
    }
    let projected = project_anthropic_replay_messages(messages, &plan)?;
    Ok(Cow::Owned(request.clone_with_messages(projected)))
}

fn project_anthropic_replay_messages(
    messages: &[Message],
    replay_plan: &meerkat_core::ReplayPlan,
) -> Result<Vec<Message>, LlmError> {
    let mut replay_application = replay_plan.application();
    let mut projected = Vec::with_capacity(messages.len());

    for (message_index, message) in messages.iter().enumerate() {
        let message_index = meerkat_core::ReplayMessageIndex(message_index);
        if let Message::SystemNotice(notice) = message {
            let projected_notice = replay_application
                .project_system_notice(message_index, notice)
                .map_err(|error| invalid_replay(error.to_string()))?;
            projected.push(Message::SystemNotice(projected_notice));
            continue;
        }
        replay_application
            .record_message(
                meerkat_core::ReplaySubject::Message(message_index),
                message,
                match message {
                    Message::System(_) => Some(message),
                    _ => None,
                },
            )
            .map_err(|error| invalid_replay(error.to_string()))?;
        if let Message::ToolResults {
            results,
            created_at,
        } = message
        {
            let results = results
                .iter()
                .enumerate()
                .map(|(result_index, result)| {
                    project_anthropic_tool_result(
                        &mut replay_application,
                        message_index,
                        meerkat_core::ReplayToolResultIndex(result_index),
                        result,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            projected.push(Message::ToolResults {
                results,
                created_at: *created_at,
            });
            continue;
        }

        let next_message = match message {
            Message::System(_) => Some(message.clone()),
            Message::SystemNotice(_) => unreachable!("handled above"),
            Message::User(user) => Some(Message::User(meerkat_core::UserMessage {
                content: project_anthropic_content_blocks(
                    &mut replay_application,
                    message_index,
                    &user.content,
                )?,
                render_metadata: user.render_metadata.clone(),
                identity: user.identity.clone(),
                transcript_role: user.transcript_role,
                created_at: user.created_at,
            })),
            Message::BlockAssistant(assistant) => {
                let blocks = project_anthropic_assistant_blocks(
                    &mut replay_application,
                    message_index,
                    &assistant.blocks,
                )?;
                if blocks.is_empty() {
                    None
                } else {
                    Some(Message::BlockAssistant(BlockAssistantMessage {
                        blocks,
                        stop_reason: assistant.stop_reason,
                        identity: assistant.identity.clone(),
                        assistant_message_id: assistant.assistant_message_id,
                        created_at: assistant.created_at,
                    }))
                }
            }
            Message::ToolResults { .. } => unreachable!("handled above"),
        };

        if let Some(message) = next_message {
            projected.push(message);
        }
    }

    replay_plan
        .validate_projected(messages, &projected, replay_application)
        .map_err(|error| invalid_replay(error.to_string()))?;
    Ok(projected)
}

fn anthropic_mid_system_predecessor_allows(message: &Message) -> bool {
    match message {
        Message::User(_) | Message::SystemNotice(_) | Message::ToolResults { .. } => true,
        Message::BlockAssistant(assistant) => assistant.blocks.last().is_some_and(|block| {
            matches!(
                block,
                AssistantBlock::ServerToolContent { content, .. }
                    if content.get("type").and_then(Value::as_str)
                        == Some("web_search_tool_result")
            )
        }),
        Message::System(_) => false,
    }
}

fn flush_anthropic_mid_system_messages(
    model: &str,
    messages: &[Message],
    order: &mut Vec<usize>,
    pending: &mut Vec<usize>,
) -> Result<(), LlmError> {
    let Some(&index) = pending.first() else {
        return Ok(());
    };
    if order
        .last()
        .and_then(|&last| messages.get(last))
        .is_some_and(anthropic_mid_system_predecessor_allows)
    {
        order.append(pending);
        return Ok(());
    }

    Err(LlmError::InvalidInputShape {
        message: format!(
            "Anthropic model {model} cannot place System message at transcript index {index}; \
             mid-conversation System messages must follow a user turn or an assistant server-tool \
             result"
        ),
    })
}

/// The transcript indices of `messages` in the order the client lowers them:
/// Meerkat's canonical turn order on Anthropic's placement contract.
///
/// Meerkat records turn-scoped System rows before the User row they govern.
/// Modern Anthropic models accept the equivalent wire section after that User
/// row and before the Assistant response. Leading System rows remain in the
/// top-level `system` field.
fn anthropic_system_message_render_order(
    model: &str,
    messages: &[Message],
) -> Result<Vec<usize>, LlmError> {
    let supports_mid_conversation_system_messages =
        crate::request_support::supports_mid_conversation_system_messages(model);
    let mut order = Vec::with_capacity(messages.len());
    let mut pending = Vec::new();
    let mut leading_system_prefix = true;

    for (index, message) in messages.iter().enumerate() {
        if matches!(message, Message::System(_)) {
            if leading_system_prefix {
                order.push(index);
            } else if supports_mid_conversation_system_messages {
                pending.push(index);
            } else {
                return Err(LlmError::InvalidInputShape {
                    message: format!(
                        "Anthropic model {model} cannot represent System message at transcript \
                         index {index}; this model requires System rows to form a leading prefix"
                    ),
                });
            }
            continue;
        }

        leading_system_prefix = false;
        if matches!(message, Message::BlockAssistant(_)) {
            flush_anthropic_mid_system_messages(model, messages, &mut order, &mut pending)?;
        }
        order.push(index);
    }

    flush_anthropic_mid_system_messages(model, messages, &mut order, &mut pending)?;
    Ok(order)
}

/// Lower Meerkat's canonical turn order onto Anthropic's placement contract:
/// `messages` in `anthropic_system_message_render_order`.
fn project_anthropic_system_message_order<'a>(
    model: &str,
    messages: &'a [Message],
) -> Result<Vec<&'a Message>, LlmError> {
    Ok(anthropic_system_message_render_order(model, messages)?
        .into_iter()
        .filter_map(|index| messages.get(index))
        .collect())
}

impl AnthropicClient {
    /// The provider HTTP client; a failed build fails the request.
    fn http(&self) -> Result<&reqwest::Client, LlmError> {
        self.http.as_ref().map_err(Clone::clone)
    }

    fn model_supports_temperature(model: &str) -> bool {
        crate::request_support::supports_temperature(model)
    }

    fn request_supports_temperature(request: &LlmRequest) -> bool {
        anthropic_tag(request)
            .and_then(|t| t.supports_temperature_override)
            .unwrap_or_else(|| Self::model_supports_temperature(&request.model))
    }

    /// Create a new Anthropic client with the given API key and default HTTP settings
    pub fn new(api_key: String) -> Result<Self, LlmError> {
        AnthropicClientBuilder::new(api_key).build()
    }

    /// Create a builder for more control over HTTP configuration
    pub fn builder(api_key: String) -> AnthropicClientBuilder {
        AnthropicClientBuilder::new(api_key)
    }

    /// Set custom base URL. The route the client reports
    /// (`LlmClient::reasoning_route`) does not follow the URL: it stays the
    /// backend the client was built for, which
    /// [`AnthropicClientBuilder::backend`] names.
    pub fn with_base_url(self, url: String) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let builder = reqwest::Client::builder()
            .connect_timeout(self.connect_timeout)
            .timeout(self.request_timeout)
            .pool_idle_timeout(self.pool_idle_timeout)
            .pool_max_idle_per_host(4)
            .tcp_keepalive(Duration::from_secs(30));
        #[cfg(target_arch = "wasm32")]
        let builder = reqwest::Client::builder();
        let http = http::build_http_client_for_base_url(builder, &url);
        self.with_base_url_and_http(url, http)
    }

    /// Point this client at `url`, served by `http`: the HTTP client built
    /// for that URL, or why it could not be built. A failure is kept, so each
    /// request sent through `http` fails with it; a request with an
    /// authorization check builds its checked client for `url` afresh. The
    /// clients built for the previous URL are dropped either way.
    pub(crate) fn with_base_url_and_http(
        mut self,
        url: String,
        http: Result<reqwest::Client, LlmError>,
    ) -> Self {
        self.http = http;
        self.base_url = url;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.checked_http = std::sync::OnceLock::new();
        }
        self
    }

    fn content_block_to_anthropic_part(block: &ContentBlock) -> Value {
        match block {
            ContentBlock::Text { text } => serde_json::json!({
                "type": "text",
                "text": text
            }),
            ContentBlock::Image { media_type, data } => match data {
                ImageData::Inline { data } => serde_json::json!({
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": media_type,
                        "data": data
                    }
                }),
                ImageData::Blob { .. } => serde_json::json!({
                    "type": "text",
                    "text": block.text_projection()
                }),
            },
            _ => serde_json::json!({
                "type": "text",
                "text": block.text_projection()
            }),
        }
    }

    fn system_notice_anthropic_content(notice: &SystemNoticeMessage) -> Value {
        let rendered = notice.model_projection_lead_text();
        let mut parts = Vec::new();
        if !rendered.trim().is_empty() {
            parts.push(serde_json::json!({
                "type": "text",
                "text": rendered
            }));
        }

        for block in &notice.blocks {
            match block {
                SystemNoticeBlock::Comms { content, .. }
                | SystemNoticeBlock::ExternalEvent { content, .. }
                | SystemNoticeBlock::RuntimeNotice { content, .. } => {
                    if block.content_follows_notice_text() {
                        // Runtime notice content and comms response blocks
                        // follow the notice text in their own order, each
                        // block lowered once.
                        parts.extend(content.iter().map(Self::content_block_to_anthropic_part));
                    } else {
                        // The content's text is part of the notice text;
                        // only its media follows it.
                        for content_block in content {
                            if matches!(
                                content_block,
                                ContentBlock::Image { .. } | ContentBlock::Video { .. }
                            ) {
                                parts.push(Self::content_block_to_anthropic_part(content_block));
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        match parts.as_slice() {
            [] => Value::String(String::new()),
            [only] if only.get("type").and_then(Value::as_str) == Some("text") => only
                .get("text")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
            _ => Value::Array(parts),
        }
    }

    fn messages_endpoint(&self) -> String {
        format!("{}/v1/messages", self.base_url)
    }

    /// The id the wire names for a request whose model is `model`, when the
    /// client was built with one (the builder's `wire_model`); `model`
    /// itself otherwise.
    fn wire_model_for<'a>(&'a self, model: &'a str) -> &'a str {
        match self.wire_model.as_ref() {
            Some((requested, wire)) if requested == model => wire,
            _ => model,
        }
    }

    /// Lower the typed tool choice to Anthropic's `tool_choice`. `Auto`
    /// sends nothing (as before). A forced call (`any` or a named tool) is
    /// refused with a typed error under explicit thinking and on models proven
    /// to reject it; thinking is never switched off implicitly. Elsewhere it is
    /// sent, and the provider's own rejection maps to the same typed error.
    fn apply_tool_choice(&self, request: &LlmRequest, body: &mut Value) -> Result<(), LlmError> {
        request.validate_tool_choice("anthropic")?;
        if request.tool_choice.forces_a_tool_call()
            && let Some(reason) = crate::request_support::forced_tool_choice_refusal(
                &request.model,
                anthropic_tag(request),
            )
        {
            return Err(LlmError::ToolChoiceUnsupported {
                provider: "anthropic".to_owned(),
                choice: request.tool_choice.clone(),
                reason,
            });
        }
        let choice = match &request.tool_choice {
            meerkat_core::ToolChoice::Auto => return Ok(()),
            meerkat_core::ToolChoice::Required => serde_json::json!({"type": "any"}),
            meerkat_core::ToolChoice::None => serde_json::json!({"type": "none"}),
            meerkat_core::ToolChoice::Tool { name } => {
                serde_json::json!({"type": "tool", "name": name})
            }
        };
        body["tool_choice"] = choice;
        Ok(())
    }

    // Move already lowered content into the message. Interpolating it in
    // json! would serialize the entire subtree into a second Value.
    fn anthropic_message(role: &str, content: Value) -> Value {
        Value::Object(Map::from_iter([
            ("role".into(), Value::from(role)),
            ("content".into(), content),
        ]))
    }

    /// Build request body for Anthropic API
    pub(crate) fn build_request_body(&self, request: &LlmRequest) -> Result<Value, LlmError> {
        let request = self.thinking_replay_view(request);
        let request = request.as_ref();
        // Refuse request-shaping knobs the cataloged model rejects before
        // anything is lowered, so they fail typed here and never as a
        // provider 400. Uncatalogued models keep the pass-through.
        if let Some(message) = anthropic_tag(request)
            .and_then(|tag| crate::request_support::provider_tag_rejection(&request.model, tag))
        {
            return Err(LlmError::InvalidRequest { message });
        }
        let mut system_messages = Vec::new();
        let mut leading_system_prefix = true;
        let projected_messages =
            project_anthropic_system_message_order(&request.model, &request.messages)?;
        let turn_anchor = Self::anthropic_turn_anchor_index(&request.messages, &projected_messages);

        let mut messages = Vec::with_capacity(projected_messages.len());
        for msg in projected_messages {
            match msg {
                Message::System(s) => {
                    if leading_system_prefix {
                        system_messages.push(s.content.as_str());
                    } else {
                        messages.push(Self::anthropic_message(
                            "system",
                            Value::from(s.content.as_str()),
                        ));
                    }
                }
                Message::SystemNotice(notice) => {
                    leading_system_prefix = false;
                    messages.push(Self::anthropic_message(
                        "user",
                        Self::system_notice_anthropic_content(notice),
                    ));
                }
                Message::User(u) => {
                    leading_system_prefix = false;
                    let content = if meerkat_core::has_non_text_content(&u.content) {
                        Value::Array(
                            u.content
                                .iter()
                                .map(Self::content_block_to_anthropic_part)
                                .collect(),
                        )
                    } else {
                        Value::String(u.text_content())
                    };
                    messages.push(Self::anthropic_message("user", content));
                }
                Message::BlockAssistant(a) => {
                    leading_system_prefix = false;
                    // Ordered blocks with thinking support
                    let mut content = Vec::with_capacity(a.blocks.len());

                    for block in &a.blocks {
                        match block {
                            meerkat_core::AssistantBlock::Text { text, .. } => {
                                // Anthropic text blocks don't use meta
                                if !text.is_empty() {
                                    content.push(serde_json::json!({
                                        "type": "text",
                                        "text": text
                                    }));
                                }
                            }
                            meerkat_core::AssistantBlock::Reasoning { text, meta } => {
                                match meta.as_deref() {
                                    Some(meerkat_core::ProviderMeta::Anthropic { signature }) => {
                                        // Regular thinking block with signature for replay
                                        content.push(serde_json::json!({
                                            "type": "thinking",
                                            "thinking": text,
                                            "signature": signature
                                        }));
                                    }
                                    Some(meerkat_core::ProviderMeta::AnthropicRedacted {
                                        data,
                                    }) => {
                                        // Redacted thinking — pass encrypted data verbatim
                                        content.push(serde_json::json!({
                                            "type": "redacted_thinking",
                                            "data": data
                                        }));
                                    }
                                    Some(meerkat_core::ProviderMeta::AnthropicCompaction {
                                        content: summary,
                                    }) => {
                                        // Compaction summary — replaces prior context
                                        content.push(serde_json::json!({
                                            "type": "compaction",
                                            "content": summary
                                        }));
                                    }
                                    _ => {
                                        tracing::warn!(
                                            "thinking block missing Anthropic signature, skipping"
                                        );
                                        continue;
                                    }
                                }
                            }
                            meerkat_core::AssistantBlock::ToolUse { id, name, args, .. } => {
                                // Use the same argument object as the original call.
                                // A RawValue can hold JSON that Value cannot represent.
                                let args_value =
                                    meerkat_core::ToolCallArguments::from_raw_json(args)
                                        .map_err(|_| LlmError::InvalidRequest {
                                            message:
                                                "cannot replay tool arguments as a JSON object"
                                                    .into(),
                                        })?
                                        .into_value();
                                // Move the parsed object into the block. Interpolating it
                                // in json! would rebuild every nested argument on replay.
                                content.push(Value::Object(Map::from_iter([
                                    ("type".into(), Value::from("tool_use")),
                                    ("id".into(), Value::from(id.as_str())),
                                    ("name".into(), Value::from(name.as_str())),
                                    ("input".into(), args_value),
                                ])));
                            }
                            meerkat_core::AssistantBlock::ServerToolContent {
                                id,
                                kind,
                                content: server_content,
                                ..
                            } => {
                                if server_content.get("type").and_then(Value::as_str)
                                    == Some("server_tool_use")
                                {
                                    content.push(serde_json::json!({
                                        "type": "server_tool_use",
                                        "id": id,
                                        // Provider-native name derived from the typed kind.
                                        "name": kind.provider_name(),
                                        "input": server_content
                                            .get("input")
                                            .cloned()
                                            .unwrap_or_else(|| serde_json::json!({}))
                                    }));
                                } else {
                                    let mut block = server_content.clone();
                                    if let Some(object) = block.as_object_mut() {
                                        object.insert(
                                            "type".to_string(),
                                            Value::String("web_search_tool_result".to_string()),
                                        );
                                        if let Some(tool_use_id) = id {
                                            object.insert(
                                                "tool_use_id".to_string(),
                                                Value::String(tool_use_id.clone()),
                                            );
                                        }
                                    }
                                    content.push(block);
                                }
                            }
                            // Handle future block types (non_exhaustive pattern)
                            _ => {}
                        }
                    }

                    messages.push(Self::anthropic_message("assistant", Value::Array(content)));
                }
                Message::ToolResults { results, .. } => {
                    leading_system_prefix = false;
                    let mut content = Vec::with_capacity(results.len());

                    for r in results {
                        if r.has_video() {
                            return Err(LlmError::InvalidRequest {
                                message: "video blocks are not supported in Anthropic tool results"
                                    .to_string(),
                            });
                        }
                        let result_content = if r.has_images() {
                            Value::Array(
                                r.content
                                    .iter()
                                    .map(Self::content_block_to_anthropic_part)
                                    .collect(),
                            )
                        } else {
                            Value::String(r.text_content())
                        };
                        content.push(Value::Object(Map::from_iter([
                            ("type".into(), Value::from("tool_result")),
                            ("tool_use_id".into(), Value::from(r.tool_use_id.as_str())),
                            ("content".into(), result_content),
                            ("is_error".into(), Value::Bool(r.is_error)),
                        ])));
                    }

                    messages.push(Self::anthropic_message("user", Value::Array(content)));
                }
            }
        }

        // Keep insertion order for builds using serde_json's preserve_order.
        let mut body = Value::Object(Map::from_iter([
            (
                "model".into(),
                Value::from(self.wire_model_for(&request.model)),
            ),
            ("max_tokens".into(), Value::from(request.max_tokens)),
            ("messages".into(), Value::Array(messages)),
            ("stream".into(), Value::Bool(true)),
        ]));

        let cache_control = anthropic_tag(request)
            .and_then(|tag| tag.cache_control)
            .unwrap_or(self.default_cache_control);
        let cache_ttl = anthropic_tag(request)
            .and_then(|tag| tag.cache_ttl)
            .unwrap_or(AnthropicCacheTtl::FiveMinutes);

        if anthropic_tag(request).is_some_and(|tag| tag.cache_ttl.is_some())
            && matches!(cache_control, AnthropicCacheControlPolicy::Disabled)
        {
            return Err(LlmError::InvalidRequest {
                message:
                    "Anthropic cache_ttl requires an explicit non-disabled cache_control policy"
                        .to_string(),
            });
        }

        if matches!(cache_control, AnthropicCacheControlPolicy::Automatic)
            && !self.automatic_cache_control_supported
        {
            return Err(LlmError::InvalidRequest {
                message: "automatic Anthropic prompt caching is not supported by the configured \
                          backend; use cache_control \"disabled\" or \"system_prefix\""
                    .to_string(),
            });
        }

        if !system_messages.is_empty() {
            body["system"] =
                Self::anthropic_ordered_system_value(&system_messages, cache_control, cache_ttl);
        }

        if matches!(cache_control, AnthropicCacheControlPolicy::Automatic) {
            body["cache_control"] = Self::anthropic_cache_control_value(cache_ttl);
            // The request-wide breakpoint writes only at the end of this
            // request. Keep one explicit breakpoint at the end of the
            // previous run's output so the run's first request writes an
            // entry there and every later request refreshes it: a `fork_off`
            // child cut at that boundary reads it even when the run started
            // on a cold cache.
            if let Some(anchor) = turn_anchor
                && let Some(message) = body
                    .get_mut("messages")
                    .and_then(Value::as_array_mut)
                    .and_then(|messages| messages.get_mut(anchor))
            {
                let _ =
                    Self::author_anthropic_content_breakpoint(&mut message["content"], cache_ttl);
            }
        }

        if matches!(
            cache_control,
            AnthropicCacheControlPolicy::SystemAndConversation
        ) && let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut)
        {
            // The recent-boundary breakpoints move with each request's end,
            // and a breakpoint turns bare-string content into one text
            // block. Lower every message's content as blocks, so a message
            // keeps the bytes it was sent with once they move past it.
            for message in messages.iter_mut() {
                Self::lower_anthropic_content_as_blocks(&mut message["content"]);
            }
            // Anthropic accepts four breakpoints: the system prefix, the
            // previous run's output (see the automatic arm), and the most
            // recent conversation boundaries.
            let recent_start = messages.len().saturating_sub(3);
            let anchor = turn_anchor.filter(|anchor| *anchor < recent_start);
            let recent = if anchor.is_some() { 2 } else { 3 };
            for message in messages.iter_mut().rev().take(recent) {
                let _ =
                    Self::author_anthropic_content_breakpoint(&mut message["content"], cache_ttl);
            }
            if let Some(message) = anchor.and_then(|anchor| messages.get_mut(anchor)) {
                let _ =
                    Self::author_anthropic_content_breakpoint(&mut message["content"], cache_ttl);
            }
        }

        if Self::request_supports_temperature(request)
            && let Some(temp) = request.temperature
            && let Some(num) = serde_json::Number::from_f64(temp as f64)
        {
            body["temperature"] = Value::Number(num);
        }

        if !request.tools.is_empty() {
            let tools: Vec<Value> = request
                .tools
                .iter()
                .map(|t| -> Result<Value, LlmError> {
                    let input_schema =
                        normalize_anthropic_tool_input_schema(&t.name, &t.input_schema)?;
                    Ok(Value::Object(Map::from_iter([
                        ("name".into(), Value::from(t.name.as_str())),
                        ("description".into(), Value::from(t.description.as_str())),
                        ("input_schema".into(), input_schema.into_owned()),
                    ])))
                })
                .collect::<Result<Vec<_>, _>>()?;
            body["tools"] = Value::Array(tools);
        }

        // Inject provider-native web search tool from the typed tag.
        if let Some(web_search) = anthropic_tag(request).and_then(|t| t.web_search.as_ref()) {
            let ws_value = web_search.as_value();
            if ws_value.is_object() {
                match body.get_mut("tools").and_then(|v| v.as_array_mut()) {
                    Some(arr) => arr.push(ws_value),
                    None => body["tools"] = Value::Array(vec![ws_value]),
                }
            }
        }

        self.apply_tool_choice(request, &mut body)?;

        if let Some(tag) = anthropic_tag(request) {
            // Thinking: typed enum captures adaptive vs enabled;
            // legacy flat `thinking_budget_tokens` maps to enabled.
            if let Some(cfg) = tag.thinking.as_ref() {
                body["thinking"] = match cfg {
                    AnthropicThinkingConfig::Adaptive => serde_json::json!({"type": "adaptive"}),
                    AnthropicThinkingConfig::BetweenTools => {
                        serde_json::json!({"type": "between_tools"})
                    }
                    AnthropicThinkingConfig::Disabled => serde_json::json!({"type": "disabled"}),
                    AnthropicThinkingConfig::Enabled { budget_tokens } => serde_json::json!({
                        "type": "enabled",
                        "budget_tokens": budget_tokens,
                    }),
                };
            } else if let Some(budget) = tag.thinking_budget_tokens {
                body["thinking"] = serde_json::json!({
                    "type": "enabled",
                    "budget_tokens": budget,
                });
            }

            if let Some(top_k) = tag.top_k {
                body["top_k"] = Value::Number(serde_json::Number::from(top_k));
            }

            if let Some(effort) = tag.effort {
                let effort_str = match effort {
                    AnthropicEffort::Low => "low",
                    AnthropicEffort::Medium => "medium",
                    AnthropicEffort::High => "high",
                    AnthropicEffort::Max => "max",
                    AnthropicEffort::XHigh => "xhigh",
                };
                if body.get("output_config").is_none() {
                    body["output_config"] = serde_json::json!({});
                }
                body["output_config"]["effort"] = Value::String(effort_str.to_string());
            }

            if let Some(output_schema) = tag.structured_output.as_ref() {
                // The native grammar needs closed objects even when the application
                // accepts extra properties. Do not feed this copy back to validation.
                let mut slot_schema = output_schema.schema.as_value().clone();
                ensure_additional_properties_false(&mut slot_schema);
                crate::output_format_schema::lower_slot_keywords(&mut slot_schema);
                if body.get("output_config").is_none() {
                    body["output_config"] = serde_json::json!({});
                }
                body["output_config"]["format"] = serde_json::json!({
                    "type": "json_schema",
                    "schema": slot_schema
                });
            }

            if let Some(geo) = tag.inference_geo.as_ref() {
                let geo_str = match geo {
                    AnthropicInferenceGeo::Us => "us".to_string(),
                    AnthropicInferenceGeo::Global => "global".to_string(),
                    AnthropicInferenceGeo::Other { region } => region.clone(),
                };
                body["inference_geo"] = Value::String(geo_str);
            }

            if let Some(compaction) = tag.compaction.as_ref() {
                match compaction {
                    AnthropicCompactionConfig::Auto => {
                        body["context_management"] = serde_json::json!({
                            "edits": [{"type": "compact_20260112"}]
                        });
                    }
                    AnthropicCompactionConfig::Custom { edit } => {
                        let mut edit_value = serde_json::json!({"type": "compact_20260112"});
                        if let Some(obj) = edit.as_value().as_object() {
                            for (k, v) in obj {
                                edit_value[k] = v.clone();
                            }
                        }
                        body["context_management"] = serde_json::json!({
                            "edits": [edit_value]
                        });
                    }
                }
            }
        }

        self.apply_thinking_block_binding(request, &mut body);

        Ok(body)
    }

    /// Ask Anthropic to drop, rather than refuse, a replayed thinking block
    /// whose bound prefix (the system prompt, the tools and the earlier
    /// messages) changed. An MCP server connecting mid-session changes
    /// the tools and can trigger a 400 on a prefix-checked model.
    ///
    /// Only where it is valid: the backend documents the beta, the model's
    /// catalog row lists it (the prefix-checked models, each thinking by
    /// default) or the id has no catalog row and the request configures
    /// `adaptive` or `enabled` thinking ([`thinking_binding_beta_value`]: a
    /// proxy alias or a custom entry may serve a prefix-checked model), and
    /// [`thinking_block_binding`] places it. On a catalogued row, thinking
    /// omitted is named as the model's own default, adaptive, so the control
    /// has a type to sit beside; no thinking is turned on. An uncatalogued id
    /// with thinking omitted keeps today's shape. The stream path sends the
    /// beta header exactly when the body carries the control.
    fn apply_thinking_block_binding(&self, request: &LlmRequest, body: &mut Value) {
        let control = serde_json::json!({"prefix_mismatch_behavior": "drop_block"});
        match self.binding_control_placement(request) {
            Some(ThinkingBlockBinding::BesideConfiguredThinking) => {
                if let Some(thinking) = body.get_mut("thinking").and_then(Value::as_object_mut) {
                    thinking.insert("block_binding".to_string(), control);
                }
            }
            Some(ThinkingBlockBinding::BesideModelDefault) => {
                body["thinking"] = serde_json::json!({
                    "type": "adaptive",
                    "block_binding": control,
                });
            }
            Some(ThinkingBlockBinding::NotSent) | None => {}
        }
    }

    /// Where `request` carries the binding control, or `None` when it carries
    /// none: the backend does not document the control, the model's catalog
    /// row does not list the beta or an uncatalogued id configures no thinking
    /// ([`thinking_binding_beta_value`]), or [`thinking_block_binding`] does
    /// not place it.
    fn binding_control_placement(&self, request: &LlmRequest) -> Option<ThinkingBlockBinding> {
        if !self.thinking_binding_controls_supported
            || thinking_binding_beta_value(request).is_none()
        {
            return None;
        }
        match thinking_block_binding(
            anthropic_tag(request),
            request.tool_choice.forces_a_tool_call(),
        ) {
            ThinkingBlockBinding::NotSent => None,
            placement => Some(placement),
        }
    }

    /// Which replayed thinking blocks `request` sends ([`ThinkingReplay`]).
    fn thinking_replay(&self, request: &LlmRequest) -> ThinkingReplay {
        if self.binding_control_placement(request).is_none()
            && model_may_check_thinking_prefix(&request.model)
        {
            ThinkingReplay::TurnInProgress
        } else {
            ThinkingReplay::Whole
        }
    }

    /// `request` as this client sends it: under
    /// [`ThinkingReplay::TurnInProgress`] the assistant messages of completed
    /// turns ([`turn_in_progress_start`]) lose their thinking and redacted
    /// thinking blocks (a server compaction block stays).
    ///
    /// A completed message that would send nothing else is left out first,
    /// and the turn in progress is then that of the messages as sent. Leaving
    /// a message out joins the user messages around it, which can make an
    /// earlier tool call the assistant message the request continues, and
    /// that one keeps its thinking (manual `enabled` thinking requires it
    /// there). Leaving messages out only joins runs, so the turn in progress
    /// can only start earlier, and every message before it still has
    /// something to send.
    fn thinking_replay_view<'r>(&self, request: &'r LlmRequest) -> Cow<'r, LlmRequest> {
        if self.thinking_replay(request) == ThinkingReplay::Whole {
            return Cow::Borrowed(request);
        }
        let Some(start) = turn_in_progress_start(&request.messages) else {
            return Cow::Borrowed(request);
        };
        let replays_completed_thinking = request.messages[..start].iter().any(|message| {
            matches!(
                message,
                Message::BlockAssistant(assistant)
                    if assistant.blocks.iter().any(is_replayed_thinking)
            )
        });
        if !replays_completed_thinking {
            return Cow::Borrowed(request);
        }
        let kept: Vec<&Message> = request
            .messages
            .iter()
            .enumerate()
            .filter(|(index, message)| *index >= start || !sends_only_replayed_thinking(message))
            .map(|(_, message)| message)
            .collect();
        let boundary = turn_in_progress_start(kept.iter().copied()).unwrap_or(0);
        let messages = kept
            .iter()
            .enumerate()
            .filter_map(|(index, message)| {
                if index < boundary {
                    without_replayed_thinking(message)
                } else {
                    Some((*message).clone())
                }
            })
            .collect();
        Cow::Owned(request.clone_with_messages(messages))
    }

    /// The body to send once more after `status` answered `body`, lowered
    /// from `request`, with the number of thinking blocks it removed.
    ///
    /// Under [`ThinkingReplay::TurnInProgress`] the thinking of the turn in
    /// progress is still checked, and a change within the turn (a tool loaded
    /// or a server connected while it runs) gets the request refused on an
    /// account that enforces thinking-block binding. The API names no typed
    /// reason for that refusal, so a 400 to a body that replays thinking is
    /// answered by the same body without any thinking or redacted thinking
    /// block, which Anthropic allows ("or all of them"). Manual `enabled`
    /// thinking requires the continued assistant message to start with a
    /// thinking block and the model's own default does not, so that body
    /// names the default instead (thinking omitted). `None` for any other
    /// answer: the caller gets the first error.
    /// <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking>
    fn thinking_resend(
        &self,
        request: &LlmRequest,
        body: &Value,
        status: u16,
    ) -> Option<(Value, usize)> {
        if status != 400 || self.thinking_replay(request) != ThinkingReplay::TurnInProgress {
            return None;
        }
        let mut resend = body.clone();
        let removed = remove_replayed_thinking(&mut resend);
        if removed == 0 {
            return None;
        }
        if resend
            .get("thinking")
            .and_then(|thinking| thinking.get("type"))
            .and_then(Value::as_str)
            == Some("enabled")
            && let Some(fields) = resend.as_object_mut()
        {
            fields.remove("thinking");
        }
        Some((resend, removed))
    }

    fn anthropic_ordered_system_value(
        system_messages: &[&str],
        cache_control: AnthropicCacheControlPolicy,
        cache_ttl: AnthropicCacheTtl,
    ) -> Value {
        if system_messages.len() == 1
            && !matches!(
                cache_control,
                AnthropicCacheControlPolicy::SystemPrefix
                    | AnthropicCacheControlPolicy::SystemAndConversation
            )
        {
            return Value::from(system_messages[0]);
        }
        Value::Array(
            system_messages
                .iter()
                .enumerate()
                .map(|(index, system)| {
                    let mut block = serde_json::json!({
                        "type": "text",
                        "text": system,
                    });
                    if matches!(
                        cache_control,
                        AnthropicCacheControlPolicy::SystemPrefix
                            | AnthropicCacheControlPolicy::SystemAndConversation
                    ) && index + 1 == system_messages.len()
                    {
                        block["cache_control"] = Self::anthropic_cache_control_value(cache_ttl);
                    }
                    block
                })
                .collect(),
        )
    }

    fn anthropic_cache_control_value(cache_ttl: AnthropicCacheTtl) -> Value {
        match cache_ttl {
            AnthropicCacheTtl::FiveMinutes => serde_json::json!({"type": "ephemeral"}),
            AnthropicCacheTtl::OneHour => {
                serde_json::json!({"type": "ephemeral", "ttl": "1h"})
            }
        }
    }

    /// Lower a non-empty bare-string content as one text block, the form a
    /// breakpoint is authored on. The one place that shape is made.
    fn lower_anthropic_content_as_blocks(content: &mut Value) {
        if content.as_str().is_some_and(|text| !text.is_empty()) {
            let mut block = serde_json::json!({"type": "text"});
            block["text"] = content.take();
            *content = Value::Array(vec![block]);
        }
    }

    /// Mark the last block of a message's content that can carry a
    /// breakpoint, lowering bare-string content as blocks first. Thinking
    /// blocks cannot carry one, so they are skipped.
    fn author_anthropic_content_breakpoint(
        content: &mut Value,
        cache_ttl: AnthropicCacheTtl,
    ) -> bool {
        Self::lower_anthropic_content_as_blocks(content);
        let Some(block) = content.as_array_mut().and_then(|blocks| {
            blocks.iter_mut().rev().find(|block| {
                !matches!(
                    block.get("type").and_then(Value::as_str),
                    Some("thinking" | "redacted_thinking")
                )
            })
        }) else {
            return false;
        };
        block["cache_control"] = Self::anthropic_cache_control_value(cache_ttl);
        true
    }

    /// Lowered `messages` index of the previous run's last output message
    /// ([`meerkat_core::prior_run_cache_anchor`]) in the order this client
    /// renders the projected transcript, whose leading System rows lower to
    /// the top-level `system` field.
    fn anthropic_turn_anchor_index(messages: &[Message], projected: &[&Message]) -> Option<usize> {
        let anchor = messages.get(meerkat_core::prior_run_cache_anchor(messages)?)?;
        let leading_system = projected
            .iter()
            .take_while(|message| matches!(message, Message::System(_)))
            .count();
        projected
            .iter()
            .position(|message| std::ptr::eq(*message, anchor))?
            .checked_sub(leading_system)
    }

    fn contains_cache_control(value: &Value) -> bool {
        match value {
            Value::Object(object) => {
                object.contains_key("cache_control")
                    || object.values().any(Self::contains_cache_control)
            }
            Value::Array(values) => values.iter().any(Self::contains_cache_control),
            _ => false,
        }
    }

    /// The cache breakpoints `body`, lowered from `request`, authors under
    /// `policy`: each canonical boundary with the number of lowered
    /// `messages` its rendered prefix covers.
    ///
    /// The lowered `messages` follow the render order, which moves a
    /// mid-conversation System row after the User row it governs. A
    /// breakpoint is claimed only where the messages rendered through it are
    /// exactly a canonical transcript prefix, none left out and none moved in
    /// from after it; a breakpoint on any other message carries no claim.
    pub(crate) fn anthropic_authored_breakpoint_boundaries(
        request: &LlmRequest,
        policy: AnthropicCacheControlPolicy,
        body: &Value,
    ) -> Result<Vec<(meerkat_core::CacheBreakpointBoundary, usize)>, LlmError> {
        let leading_system_count = request
            .messages
            .iter()
            .take_while(|message| matches!(message, Message::System(_)))
            .count();
        let mut boundaries = Vec::new();
        if leading_system_count > 0 && body.get("system").is_some_and(Self::contains_cache_control)
        {
            boundaries.push((
                meerkat_core::CacheBreakpointBoundary::SystemProfilePrefix {
                    message_count: leading_system_count as u64,
                },
                0,
            ));
        }

        if matches!(policy, AnthropicCacheControlPolicy::SystemAndConversation)
            && let Some(lowered_messages) = body.get("messages").and_then(Value::as_array)
        {
            let render_order =
                anthropic_system_message_render_order(&request.model, &request.messages)?;
            // The `position + 1` messages rendered through `position` are a
            // transcript prefix exactly when they fill every index from the
            // first non-leading one up to the highest rendered so far.
            let mut highest = leading_system_count;
            for (position, (&source_index, lowered)) in render_order
                .iter()
                .skip(leading_system_count)
                .zip(lowered_messages)
                .enumerate()
            {
                highest = highest.max(source_index);
                if highest == leading_system_count + position
                    && lowered
                        .get("content")
                        .is_some_and(Self::contains_cache_control)
                {
                    boundaries.push((
                        meerkat_core::CacheBreakpointBoundary::TranscriptAfter {
                            message_count: (highest + 1) as u64,
                        },
                        position + 1,
                    ));
                }
            }
        }
        Ok(boundaries)
    }

    /// Encode the fixed fields around the messages array once, in the same
    /// map order as a complete JSON prefix (including with preserve_order).
    /// The full request is already encoded, so its tools and system blocks
    /// can move into the prefix without rebuilding their trees.
    fn cache_prefix_envelope(body: &mut Value) -> Result<(Vec<u8>, Vec<u8>), serde_json::Error> {
        let mut take = |key: &str| body.get_mut(key).map(Value::take).unwrap_or_default();
        let fields = Map::from_iter([
            (
                "renderer_mode".into(),
                Value::from("anthropic_messages_cache_prefix_v1"),
            ),
            ("model".into(), take("model")),
            ("tools".into(), take("tools")),
            ("tool_choice".into(), take("tool_choice")),
            ("cache_control".into(), take("cache_control")),
            ("system".into(), take("system")),
            ("messages".into(), Value::Null),
        ]);
        let mut head = vec![b'{'];
        let mut tail = vec![b']'];
        let mut out = &mut head;
        for (index, (key, value)) in fields.iter().enumerate() {
            if index > 0 {
                out.push(b',');
            }
            serde_json::to_writer(&mut *out, key)?;
            out.push(b':');
            if key == "messages" {
                out.push(b'[');
                out = &mut tail;
            } else {
                serde_json::to_writer(&mut *out, value)?;
            }
        }
        tail.push(b'}');
        Ok((head, tail))
    }

    fn ensure_claude_ai_oauth_system_marker(body: &mut Value) {
        match body.get_mut("system") {
            Some(Value::String(system)) => {
                if system.contains(CLAUDE_AI_OAUTH_SYSTEM_MARKER) {
                    return;
                }
                let existing = std::mem::take(system);
                body["system"] = Value::Array(vec![
                    serde_json::json!({
                        "type": "text",
                        "text": CLAUDE_AI_OAUTH_SYSTEM_MARKER,
                    }),
                    serde_json::json!({
                        "type": "text",
                        "text": existing,
                    }),
                ]);
            }
            Some(Value::Array(blocks)) => {
                let already_present = blocks.iter().any(|block| {
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|text| text.contains(CLAUDE_AI_OAUTH_SYSTEM_MARKER))
                });
                if !already_present {
                    blocks.insert(
                        0,
                        serde_json::json!({
                            "type": "text",
                            "text": CLAUDE_AI_OAUTH_SYSTEM_MARKER,
                        }),
                    );
                }
            }
            _ => {
                body["system"] = Value::String(CLAUDE_AI_OAUTH_SYSTEM_MARKER.to_string());
            }
        }
    }

    fn authorizer_needs_claude_ai_oauth_system_marker(&self) -> bool {
        self.authorizer
            .as_ref()
            .is_some_and(|authorizer| authorizer.label() == CLAUDE_AI_OAUTH_AUTHORIZER_LABEL)
    }

    /// Remove from `diagnostic`, text a response carried, the credential
    /// that signed the request: the authorizer's, or without an authorizer
    /// this client's own API key. A provider, proxy or gateway can
    /// echo the request's headers in an error.
    fn redact_diagnostic(&self, diagnostic: &mut String) {
        match &self.authorizer {
            Some(authorizer) => {
                authorizer.redact_response_diagnostic(diagnostic);
                // A wasm32 build sends this client's `x-api-key` whatever
                // the authorizer, so the key is named beside it.
                #[cfg(target_arch = "wasm32")]
                {
                    if !self.api_key.is_empty() {
                        self.redact_own_api_key(diagnostic);
                    }
                }
            }
            None => self.redact_own_api_key(diagnostic),
        }
    }

    /// Remove this client's own API key, and credential shapes, from
    /// `diagnostic`.
    fn redact_own_api_key(&self, diagnostic: &mut String) {
        meerkat_core::redact::redact_credentials(diagnostic, |visit| {
            visit(&self.api_key);
        });
    }

    /// `diagnostic` redacted as [`Self::redact_diagnostic`] does, for a log
    /// field.
    fn redacted(&self, diagnostic: &str) -> String {
        let mut diagnostic = diagnostic.to_owned();
        self.redact_diagnostic(&mut diagnostic);
        diagnostic
    }

    /// `error` with every field that can carry provider text redacted as
    /// [`Self::redact_diagnostic`] does; its class is kept.
    fn redacted_error(&self, mut error: LlmError) -> LlmError {
        error.redact_diagnostics(|message| self.redact_diagnostic(message));
        error
    }

    /// Sign a Messages request: with an authorizer, the headers it adds for
    /// this request (its `anthropic-beta` values merged into
    /// `request_betas`, never sent twice); without one, the `x-api-key`
    /// header. Returns the request and the authorization's receipt.
    #[cfg(not(target_arch = "wasm32"))]
    async fn apply_authorization(
        &self,
        mut request: reqwest::RequestBuilder,
        url: &str,
        content: meerkat_core::HttpAuthorizationContent,
        request_betas: &mut Vec<String>,
    ) -> Result<
        (
            reqwest::RequestBuilder,
            meerkat_core::HttpAuthorizationReceipt,
        ),
        LlmError,
    > {
        let Some(authorizer) = &self.authorizer else {
            return Ok((
                request.header("x-api-key", http::sensitive_header_value(&self.api_key)?),
                meerkat_core::HttpAuthorizationReceipt::untracked(),
            ));
        };
        let mut extra = Vec::new();
        authorizer
            .append_content_headers(content, &mut extra)
            .map_err(|error| LlmError::AuthenticationFailed {
                message: error.to_string(),
            })?;
        let receipt = authorizer
            .authorize_with_receipt(&mut meerkat_core::HttpAuthorizationRequest {
                method: "POST",
                url,
                headers: &mut extra,
            })
            .await
            .map_err(LlmError::from_authorizer)?;
        for (name, value) in extra {
            if name.eq_ignore_ascii_case("anthropic-beta") {
                for beta in value
                    .split(',')
                    .map(str::trim)
                    .filter(|beta| !beta.is_empty())
                {
                    if !request_betas.iter().any(|existing| existing == beta) {
                        request_betas.push(beta.to_string());
                    }
                }
            } else {
                request = request.header(name, http::sensitive_header_value(&value)?);
            }
        }
        Ok((request, receipt))
    }

    async fn send_messages_request(
        &self,
        url: &str,
        body: &Value,
        betas: &[String],
        content: meerkat_core::HttpAuthorizationContent,
        prepared: Option<&meerkat_llm_core::PreparedLlmRequest>,
        diagnostics: &mut Vec<LlmEvent>,
    ) -> Result<(reqwest::Response, meerkat_core::HttpAuthorizationReceipt), LlmError> {
        let check: Option<meerkat_core::authorization::PreparedOperationCheck> =
            if let Some(prepared) = prepared.filter(|request| request.authorization().is_some()) {
                http::validate_authorization_base_url(&self.base_url)?;
                // The browser reqwest path exposes no redirect policy. Refuse the
                // affected operation until its actual Fetch owner can enforce the
                // destination contract; never silently use unchecked browser sends.
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = prepared;
                    return Err(LlmError::operation_refused(
                        meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
                    ));
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let wire_model =
                        body.get("model").and_then(Value::as_str).ok_or_else(|| {
                            LlmError::operation_refused(
                                meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
                            )
                        })?;
                    let capabilities = body
                        .get("tools")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|tool| {
                            tool.get("type").and_then(Value::as_str).map(|kind| {
                                match tool.get("name").and_then(Value::as_str) {
                                    Some("web_search") => ServerToolKind::WebSearch,
                                    _ => ServerToolKind::ProviderNative {
                                        name: kind.to_owned(),
                                    },
                                }
                            })
                        })
                        .collect();
                    prepared.prepare_model_authorization(url, wire_model, capabilities)?
                }
            } else {
                None
            };
        #[cfg(not(target_arch = "wasm32"))]
        let http = if check.is_some() {
            self.checked_http
                .get_or_init(|| {
                    http::build_checked_http_client_for_base_url(
                        reqwest::Client::builder()
                            .connect_timeout(self.connect_timeout)
                            .timeout(self.request_timeout)
                            .pool_idle_timeout(self.pool_idle_timeout)
                            .pool_max_idle_per_host(4)
                            .tcp_keepalive(Duration::from_secs(30)),
                        &self.base_url,
                    )
                })
                .as_ref()
                .map_err(Clone::clone)?
        } else {
            self.http()?
        };
        #[cfg(target_arch = "wasm32")]
        let http = self.http()?;
        #[cfg(target_arch = "wasm32")]
        let _ = content;
        #[cfg(not(target_arch = "wasm32"))]
        let mut request_betas = betas.to_vec();
        #[cfg(target_arch = "wasm32")]
        let request_betas = betas.to_vec();
        let request = http
            .post(url)
            .header("anthropic-version", "2023-06-01")
            .header("Content-Type", "application/json");
        #[cfg(not(target_arch = "wasm32"))]
        let (mut request, receipt) = self
            .apply_authorization(request, url, content, &mut request_betas)
            .await?;
        #[cfg(target_arch = "wasm32")]
        let mut request = request
            .header("x-api-key", http::sensitive_header_value(&self.api_key)?)
            .header("anthropic-dangerous-direct-browser-access", "true");
        #[cfg(target_arch = "wasm32")]
        let receipt = meerkat_core::HttpAuthorizationReceipt::untracked();
        if !request_betas.is_empty() {
            request = request.header("anthropic-beta", request_betas.join(","));
        }
        let request = request
            .json(body)
            .build()
            .map_err(|_| LlmError::InvalidRequest {
                message: "could not construct model request".to_owned(),
            })?;
        // Header/auth preparation can await. Recheck the exact retained body
        // and target after it, immediately before the physical logical send.
        let response = http::execute_with_authorization_counted(
            http,
            request,
            check.as_ref(),
            diagnostics,
            prepared.and_then(|request| request.model_request_counter()),
            |_| LlmError::NetworkTimeout { duration_ms: 30000 },
        )
        .await?;
        Ok((response, receipt))
    }

    /// Parse an SSE event from the response.
    ///
    /// Returns `Ok(None)` when the line is not a `data:` event, and
    /// `Err(LlmError::StreamParseError)` when it IS a `data:` event whose JSON
    /// fails to parse — a malformed-but-present data event is a typed fault, not
    /// a silently skippable non-event.
    fn parse_sse_line(line: &str) -> Result<Option<AnthropicEvent>, LlmError> {
        let Some(data) = Self::strip_data_prefix(line) else {
            return Ok(None);
        };
        serde_json::from_str(data)
            .map(Some)
            .map_err(|error| LlmError::StreamParseError {
                message: format!("invalid Anthropic SSE data event JSON: {error}"),
            })
    }

    fn strip_data_prefix(line: &str) -> Option<&str> {
        line.strip_prefix("data: ")
            .or_else(|| line.strip_prefix("data:"))
            .map(str::trim_start)
    }

    /// Map an Anthropic `stop_reason`.
    ///
    /// An unrecognised reason refuses the response instead of reading it as
    /// a natural end of turn: `IncompleteResponse` is retried with nothing
    /// committed, as the OpenAI Responses adapter does for an unknown
    /// incomplete reason.
    fn map_stop_reason(reason: &str) -> Result<StopReason, LlmError> {
        match reason {
            "end_turn" => Ok(StopReason::EndTurn),
            "tool_use" => Ok(StopReason::ToolUse),
            "max_tokens" => Ok(StopReason::MaxTokens),
            "stop_sequence" => Ok(StopReason::StopSequence),
            "pause_turn" => Ok(StopReason::PauseTurn),
            "refusal" => Ok(StopReason::Refusal),
            "model_context_window_exceeded" => Ok(StopReason::ContextWindowExceeded),
            // Opus and Sonnet 5.6 can return HTTP 200 with unfinished JSON
            // or strict tool input. Discard the attempt and let the normal
            // bounded retry policy decide whether to try again.
            // https://platform.claude.com/docs/en/models/opus-5-6/migration-guide#schema-checks
            "schema_enforcement_failed" => Err(LlmError::IncompleteResponse {
                message: "Anthropic could not produce output matching the schema (schema_enforcement_failed)".into(),
            }),
            // Not an Anthropic reason; kept for compatible proxies that send it.
            "content_filter" => Ok(StopReason::ContentFilter),
            other => Err(LlmError::IncompleteResponse {
                message: format!("Anthropic response stopped for unsupported reason '{other}'"),
            }),
        }
    }

    /// The terminal outcome of a stream whose stop reason arrived.
    ///
    /// A tool call whose streamed input did not parse waits here: a stop that
    /// refuses the whole response (refusal, content filter, a filled context
    /// window) explains the cut and wins, since nothing of such a response is
    /// committed; any other stop surfaces the parse failure.
    fn stop_outcome(reason: &str, deferred_tool_args_error: Option<LlmError>) -> LlmDoneOutcome {
        match (Self::map_stop_reason(reason), deferred_tool_args_error) {
            (Err(error), _) => LlmDoneOutcome::Error { error },
            (
                Ok(
                    stop_reason @ (StopReason::Refusal
                    | StopReason::ContentFilter
                    | StopReason::ContextWindowExceeded),
                ),
                _,
            )
            | (Ok(stop_reason), None) => LlmDoneOutcome::success(stop_reason),
            (Ok(_), Some(error)) => LlmDoneOutcome::Error { error },
        }
    }

    /// The terminal outcome of a refusal, with Anthropic's `stop_details`
    /// (policy category and explanation) as the stop's provider detail when
    /// the stream carried it.
    fn refusal_outcome(
        details: Option<(StopDetailsPosition, AnthropicStopDetails)>,
    ) -> LlmDoneOutcome {
        match details {
            Some((_, details)) => LlmDoneOutcome::success_with_detail(
                StopReason::Refusal,
                ProviderStopDetail::anthropic(details.category, details.explanation),
            ),
            None => LlmDoneOutcome::success(StopReason::Refusal),
        }
    }

    /// A proxy may omit the stop reason. Never infer success for native
    /// output that needs an explicit stop to identify the final JSON.
    fn missing_stop_outcome(
        last_stop_reason: Option<StopReason>,
        deferred_tool_args_error: Option<LlmError>,
        requires_explicit_stop: bool,
    ) -> LlmDoneOutcome {
        if requires_explicit_stop && last_stop_reason.is_none() {
            return LlmDoneOutcome::Error {
                error: LlmError::IncompleteResponse {
                    message: "Anthropic structured output ended without a stop reason".into(),
                },
            };
        }
        match deferred_tool_args_error {
            Some(error) => LlmDoneOutcome::Error { error },
            None => LlmDoneOutcome::success(last_stop_reason.unwrap_or(StopReason::EndTurn)),
        }
    }
}

/// Recursively add `additionalProperties: false` to all object schemas that
/// have `properties` but no explicit `additionalProperties`.
///
/// This is required by Anthropic's structured output API.
fn ensure_additional_properties_false(value: &mut Value) {
    meerkat_core::schema::visit_schema_objects_mut(value, |obj| {
        let is_object_type = match obj.get("type") {
            Some(Value::String(t)) => t == "object",
            Some(Value::Array(types)) => types.iter().any(|t| t.as_str() == Some("object")),
            _ => obj.contains_key("properties"),
        };
        if is_object_type
            && obj.contains_key("properties")
            && !obj.contains_key("additionalProperties")
        {
            obj.insert("additionalProperties".to_string(), Value::Bool(false));
        }
    });
}

fn merge_usage(target: &mut Usage, update: &AnthropicUsage) {
    if let Some(v) = update.input_tokens {
        target.input_tokens = v;
    }
    if let Some(v) = update.output_tokens {
        target.output_tokens = v;
    }
    if let Some(v) = update.cache_creation_input_tokens {
        target.cache_creation_tokens = Some(v);
    }
    if let Some(v) = update.cache_read_input_tokens {
        target.cache_read_tokens = Some(v);
    }
}

fn attach_normalized_usage(model: &str, usage: &mut Usage) {
    usage.provider_accounting = Some(meerkat_core::ProviderTokenAccounting::anthropic(
        model,
        usage.input_tokens,
        usage.cache_creation_tokens.unwrap_or(0),
        usage.cache_read_tokens.unwrap_or(0),
    ));
}

impl AnthropicClient {
    fn stream_with_authorization<'a>(
        &'a self,
        request: &'a LlmRequest,
        prepared: Option<&'a meerkat_llm_core::PreparedLlmRequest>,
    ) -> LlmStream<'a> {
        let inner: LlmStream<'a> = Box::pin(async_stream::try_stream! {
            let projected_request = anthropic_replay_request(request)?;
            let request = projected_request.as_ref();
            let mut body = self.build_request_body(request)?;
            if self.authorizer_needs_claude_ai_oauth_system_marker() {
                Self::ensure_claude_ai_oauth_system_marker(&mut body);
            }

            // Collect beta headers based on request features.
            let betas = request_betas(request, &body);

            let url = self.messages_endpoint();
            let content = meerkat_core::HttpAuthorizationContent {
                has_images: request.has_images(),
                initiator: prepared.map_or_else(
                    || request.initiator(),
                    meerkat_llm_core::PreparedLlmRequest::initiator,
                ),
            };
            let mut diagnostics = Vec::new();
            let response_with_receipt =
                self.send_messages_request(&url, &body, &betas, content, prepared, &mut diagnostics).await;
            for diagnostic in diagnostics.drain(..) { yield diagnostic; }
            let response_with_receipt = response_with_receipt?;
            #[cfg(not(target_arch = "wasm32"))]
            let (mut response, receipt) = response_with_receipt;
            #[cfg(target_arch = "wasm32")]
            let (response, _receipt) = response_with_receipt;
            #[cfg(not(target_arch = "wasm32"))]
            let mut status_code = response.status().as_u16();
            #[cfg(target_arch = "wasm32")]
            let status_code = response.status().as_u16();
            #[cfg(not(target_arch = "wasm32"))]
            if !(200..=299).contains(&status_code)
                && let Some(authorizer) = &self.authorizer
                && authorizer
                    .observe_response_with_receipt(
                        receipt,
                        &meerkat_core::HttpAuthorizationResponse {
                            method: "POST",
                            url: &url,
                            status: status_code,
                        },
                    )
                    .await
                    .map_err(|error| LlmError::AuthenticationFailed {
                        message: error.to_string(),
                    })?
                    == meerkat_core::HttpAuthorizationResponseAction::RetryWithFreshAuthorization
            {
                let retried = self
                    .send_messages_request(&url, &body, &betas, content, prepared, &mut diagnostics)
                    .await;
                for diagnostic in diagnostics.drain(..) { yield diagnostic; }
                let retried = retried?;
                response = retried.0;
                let retry_receipt = retried.1;
                status_code = response.status().as_u16();
                authorizer
                    .observe_response_with_receipt(
                        retry_receipt,
                        &meerkat_core::HttpAuthorizationResponse {
                            method: "POST",
                            url: &url,
                            status: status_code,
                        },
                    )
                    .await
                    .map_err(|error| LlmError::AuthenticationFailed {
                        message: error.to_string(),
                    })?;
            }
            let stream_result = if (200..=299).contains(&status_code) {
                Ok(response)
            } else {
                let headers = response.headers().clone();
                let text = response.text().await.unwrap_or_default();
                // Classified from the body as received, then redacted: what
                // the redaction removes can never change the error's class.
                let refusal = self.redacted_error(
                    crate::request_support::provider_forced_tool_choice_rejection(
                        request,
                        status_code,
                        &text,
                    )
                    .unwrap_or_else(|| LlmError::from_http_response(status_code, text, &headers)),
                );
                // A request that replays thinking without the binding control
                // is sent once more without it (`thinking_resend`). If that
                // fails too, the caller gets the first error, or the resend's
                // own error when it is one the caller retries (a rate limit,
                // an overload, a server or network error): the retried call
                // meets the refusal again and resends.
                match self.thinking_resend(request, &body, status_code) {
                    None => Err(refusal),
                    Some((resend_body, removed)) => {
                        tracing::warn!(
                            model = %request.model,
                            thinking_blocks_removed = removed,
                            "a request that replayed thinking without the thinking-block binding \
                             control was refused; sending it once more without its thinking \
                             blocks, so the model answers without that reasoning"
                        );
                        let resend_betas = request_betas(request, &resend_body);
                        let resent = self
                            .send_messages_request(
                                &url,
                                &resend_body,
                                &resend_betas,
                                content,
                                prepared,
                                &mut diagnostics,
                            )
                            .await;
                        for diagnostic in diagnostics.drain(..) { yield diagnostic; }
                        match resent {
                            Ok((resent_response, _)) if resent_response.status().is_success() => {
                                Ok(resent_response)
                            }
                            Ok((resent_response, resent_receipt)) => {
                                let resent_status = resent_response.status().as_u16();
                                #[cfg(not(target_arch = "wasm32"))]
                                if let Some(authorizer) = &self.authorizer {
                                    authorizer
                                        .observe_response_with_receipt(
                                            resent_receipt,
                                            &meerkat_core::HttpAuthorizationResponse {
                                                method: "POST",
                                                url: &url,
                                                status: resent_status,
                                            },
                                        )
                                        .await
                                        .map_err(|error| LlmError::AuthenticationFailed {
                                            message: error.to_string(),
                                        })?;
                                }
                                #[cfg(target_arch = "wasm32")]
                                let _ = resent_receipt;
                                let resent_headers = resent_response.headers().clone();
                                let resent_text =
                                    resent_response.text().await.unwrap_or_default();
                                // Classified from the body as received,
                                // then redacted, like the first refusal.
                                let resent_error = self.redacted_error(
                                    LlmError::from_http_response(
                                        resent_status,
                                        resent_text,
                                        &resent_headers,
                                    ),
                                );
                                if resent_error.is_retryable() {
                                    Err(resent_error)
                                } else {
                                    Err(refusal)
                                }
                            }
                            Err(resent_error) if resent_error.is_retryable() => Err(resent_error),
                            Err(_) => Err(refusal),
                        }
                    }
                }
            };
            let response = stream_result?;
            let dispatch = http::response_model_request_dispatch(&response);
            let mut stream = response.bytes_stream();
            let mut lines = meerkat_llm_core::streaming::Utf8LineBuffer::with_capacity(SSE_BUFFER_CAPACITY);
            let mut current_tool_id: Option<String> = None;
            let mut current_tool_name: Option<String> = None;
            let mut accumulated_tool_args = String::new();
            let mut current_server_tool_id: Option<String> = None;
            let mut current_server_tool_name: Option<String> = None;
            let mut accumulated_server_tool_input = String::new();
            // Native structured output can start with a discarded JSON
            // attempt. Only the last text block at end_turn is the result.
            // Buffered chunks still count as wire liveness below.
            // https://platform.claude.com/docs/en/models/sonnet-5-6/migration-guide#schema-checks
            let requires_final_text_block = anthropic_tag(request)
                .is_some_and(|tag| tag.structured_output.is_some())
                && meerkat_models::capabilities::anthropic_requires_final_text_block(&request.model);
            let mut structured_text = requires_final_text_block.then(String::new);
            let mut current_block_type: Option<String> = None;
            let mut current_thinking_signature: Option<String> = None;
            let mut last_stop_reason: Option<StopReason> = None;
            // A refusal's `Done` waits for `message_stop` (or the end of the
            // stream), so its `stop_details` is read wherever the stream puts
            // it: in the stop's `message_delta` or after it. Which one wins
            // when several carry it: `StopDetailsPosition`.
            let mut refusal_pending = false;
            let mut refusal_details: Option<(StopDetailsPosition, AnthropicStopDetails)> =
                None;
            // A refusal or a filled context window can cut a tool call
            // mid-input; its parse failure waits for the stop reason that
            // says why (`stop_outcome`).
            let mut deferred_tool_args_error: Option<LlmError> = None;
            let mut usage = Usage::default();
            let mut saw_done = false;
            // Set by handle_event!/handle_line! at every yield; reset per
            // chunk so a chunk whose lines produced no semantic event can be
            // surfaced as wire liveness. `Cell` because the macros mark yields
            // from expansion sites where a `&mut` flag would be a dead store
            // on early-return paths.
            let chunk_yielded = std::cell::Cell::new(false);

            macro_rules! finish_message {
                ($outcome:expr) => {{
                    let outcome = $outcome;
                    chunk_yielded.set(true);
                    if matches!(outcome, LlmDoneOutcome::Success { stop_reason: StopReason::EndTurn, .. })
                        && let Some(delta) = structured_text.take().filter(|text| !text.is_empty())
                    {
                        yield LlmEvent::TextDelta { delta, meta: None };
                    }
                    yield LlmEvent::Done { outcome };
                    saw_done = true;
                }};
            }

            macro_rules! handle_event {
                ($event:expr) => {
                    match $event.event_type.as_str() {
                        "content_block_delta" => {
                            if let Some(delta) = $event.delta {
                                match delta.delta_type.as_str() {
                                    "text_delta" => {
                                        if let Some(text) = delta.text {
                                            if let Some(output) = &mut structured_text {
                                                output.push_str(&text);
                                            } else {
                                                chunk_yielded.set(true);
                                                yield LlmEvent::TextDelta { delta: text, meta: None };
                                            }
                                        }
                                    }
                                    "thinking_delta" => {
                                        // Emit incremental thinking content
                                        if let Some(text) = delta.thinking {
                                            chunk_yielded.set(true);
                                            yield LlmEvent::ReasoningDelta { delta: text };
                                        }
                                    }
                                    "signature_delta" => {
                                        // Signature arrives as separate delta before content_block_stop
                                        if let Some(sig) = delta.signature {
                                            current_thinking_signature = Some(sig);
                                        }
                                    }
                                    "input_json_delta" => {
                                        if let Some(partial_json) = delta.partial_json {
                                            if current_block_type.as_deref() == Some("server_tool_use") {
                                                accumulated_server_tool_input.push_str(&partial_json);
                                            } else {
                                                accumulated_tool_args.push_str(&partial_json);
                                                chunk_yielded.set(true);
                                                yield LlmEvent::ToolCallDelta {
                                                    id: current_tool_id.clone().unwrap_or_default(),
                                                    name: None,
                                                    args_delta: partial_json,
                                                };
                                            }
                                        }
                                    }
                                    "compaction_delta" => {
                                        // Compaction summary arrives as single delta — emit as Reasoning with compaction meta
                                        if let Some(content) = delta.content {
                                            chunk_yielded.set(true);
                                            yield LlmEvent::ReasoningComplete {
                                                text: String::new(),
                                                meta: Some(Box::new(meerkat_core::ProviderMeta::AnthropicCompaction { content })),
                                            };
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        "content_block_start" => {
                            if let Some(content_block) = $event.content_block {
                                current_block_type = Some(content_block.block_type.clone());
                                match content_block.block_type.as_str() {
                                    "text" => {
                                        if let Some(output) = &mut structured_text {
                                            output.clear();
                                            if let Some(text) = content_block.extra.get("text").and_then(Value::as_str) {
                                                output.push_str(text);
                                            }
                                        }
                                        if let Some(citations) = content_block.extra.get("citations") {
                                            chunk_yielded.set(true);
                                            yield LlmEvent::ServerToolContent {
                                                id: None,
                                                kind: ServerToolKind::WebSearch,
                                                content: serde_json::json!({
                                                    "type": "text_citations",
                                                    "citations": citations
                                                }),
                                                meta: None,
                                            };
                                        }
                                    }
                                    "thinking" => {
                                        // Start of thinking block
                                        // Signature may already be present or arrive via signature_delta
                                        current_thinking_signature = content_block.signature;
                                    }
                                    "redacted_thinking" => {
                                        // Redacted by safety systems — emit as Reasoning with redacted meta
                                        if let Some(data) = content_block.data {
                                            chunk_yielded.set(true);
                                            yield LlmEvent::ReasoningComplete {
                                                text: String::new(),
                                                meta: Some(Box::new(meerkat_core::ProviderMeta::AnthropicRedacted { data })),
                                            };
                                        }
                                    }
                                    "compaction" => {
                                        // Compaction block start — content arrives via compaction_delta
                                    }
                                    "tool_use" => {
                                        let id = content_block.id.unwrap_or_default();
                                        current_tool_id = Some(id.clone());
                                        current_tool_name = content_block.name.clone();
                                        accumulated_tool_args.clear();
                                        chunk_yielded.set(true);
                                        yield LlmEvent::ToolCallDelta {
                                            id,
                                            name: content_block.name,
                                            args_delta: String::new(),
                                        };
                                    }
                                    "server_tool_use" => {
                                        current_server_tool_id = content_block.id.clone();
                                        current_server_tool_name = content_block.name.clone();
                                        accumulated_server_tool_input.clear();
                                    }
                                    "web_search_tool_result" => {
                                        // `extra` is the block minus the fields
                                        // serde consumed; restore its `type` so
                                        // the stored block is recognised as the
                                        // result that pairs the preceding
                                        // `server_tool_use` on replay.
                                        let mut content = content_block.extra.clone();
                                        if let Some(object) = content.as_object_mut() {
                                            object.insert(
                                                "type".to_string(),
                                                Value::String("web_search_tool_result".to_string()),
                                            );
                                        }
                                        chunk_yielded.set(true);
                                        yield LlmEvent::ServerToolContent {
                                            id: content_block.tool_use_id.clone(),
                                            kind: ServerToolKind::WebSearch,
                                            content,
                                            meta: None,
                                        };
                                    }
                                    _ => {}
                                }
                            }
                        }
                        "content_block_stop" => {
                            // Emit complete events based on block type
                            match current_block_type.as_deref() {
                                Some("thinking") => {
                                    // Emit ReasoningComplete with Anthropic signature
                                    let meta = current_thinking_signature
                                        .take()
                                        .map(|sig| Box::new(meerkat_core::ProviderMeta::Anthropic { signature: sig }));
                                    chunk_yielded.set(true);
                                    yield LlmEvent::ReasoningComplete {
                                        text: String::new(), // Text was already streamed via deltas
                                        meta,
                                    };
                                }
                                Some("tool_use") => {
                                    // Finalize tool call: assemble accumulated
                                    // JSON args from deltas into a complete event.
                                    if let Some(ref tool_id) = current_tool_id {
                                        // Accumulate args from the buffer by
                                        // reading the accumulated json string.
                                        // The name was set in content_block_start
                                        // and passed via the initial ToolCallDelta.
                                        // We emit ToolCallComplete with the
                                        // accumulated_tool_args (collected during
                                        // input_json_delta events).
                                        match parse_streamed_tool_args(
                                            &accumulated_tool_args,
                                            tool_id,
                                        ) {
                                            Ok(args_val) => {
                                                chunk_yielded.set(true);
                                                yield LlmEvent::ToolCallComplete {
                                                    id: tool_id.clone(),
                                                    name: current_tool_name.take().unwrap_or_default(),
                                                    args: args_val,
                                                    meta: None,
                                                };
                                            }
                                            Err(error) => {
                                                if deferred_tool_args_error.is_none() {
                                                    deferred_tool_args_error = Some(error);
                                                }
                                            }
                                        }
                                        accumulated_tool_args.clear();
                                    }
                                    current_tool_id = None;
                                }
                                Some("server_tool_use") => {
                                    let input = if accumulated_server_tool_input.is_empty() {
                                        serde_json::json!({})
                                    } else if meerkat_core::JsonEntryFault::in_json_text(
                                        &accumulated_server_tool_input,
                                    )
                                    .is_some()
                                    {
                                        // The model writes this input. Read as a
                                        // value, an object in it that uses a key
                                        // the JSON layer reserves for itself would
                                        // not be read back as it was written, so
                                        // the input is kept as its text, like
                                        // input that is no JSON.
                                        tracing::warn!(
                                            input_bytes = accumulated_server_tool_input.len(),
                                            "the input of a server tool uses a key the JSON layer \
                                             reserves for itself; it is kept as its text"
                                        );
                                        serde_json::json!({
                                            "partial_json": accumulated_server_tool_input
                                        })
                                    } else {
                                        serde_json::from_str(&accumulated_server_tool_input)
                                            .unwrap_or_else(|_| serde_json::json!({
                                                "partial_json": accumulated_server_tool_input
                                            }))
                                    };
                                    let id = current_server_tool_id.take();
                                    let name = current_server_tool_name
                                        .take()
                                        .unwrap_or_else(|| "server_tool".to_string());
                                    // Parse-at-boundary: known semantic tools map to
                                    // typed kinds; any other server-tool name is
                                    // provider-native and round-trips verbatim.
                                    let kind = match name.as_str() {
                                        "web_search" => ServerToolKind::WebSearch,
                                        _ => ServerToolKind::ProviderNative { name },
                                    };
                                    accumulated_server_tool_input.clear();
                                    chunk_yielded.set(true);
                                    yield LlmEvent::ServerToolContent {
                                        id,
                                        kind,
                                        content: serde_json::json!({
                                            "type": "server_tool_use",
                                            "input": input
                                        }),
                                        meta: None,
                                    };
                                }
                                _ => {}
                            }
                            current_block_type = None;
                        }
                        "message_delta" => {
                            if let Some(usage_update) = $event.usage {
                                usage_update.record_dispatch_usage(dispatch.as_ref());
                                merge_usage(&mut usage, &usage_update);
                                attach_normalized_usage(&request.model, &mut usage);
                                chunk_yielded.set(true);
                                yield LlmEvent::UsageUpdate {
                                    usage: meerkat_core::TurnUsage::try_from_usage(usage.clone())
                                        .map_err(|error| LlmError::Unknown {
                                            message: error.to_string(),
                                        })?,
                                };
                            }
                            let mut delta = $event.delta;
                            // After a mid-stream server-side fallback the
                            // final message_delta carries the report again,
                            // with the serving model's entries.
                            if let Some(report) = $event.input_transformations.or_else(|| {
                                delta
                                    .as_mut()
                                    .and_then(|delta| delta.input_transformations.take())
                            }) {
                                report_input_transformations(&request.model, "message_delta", report);
                            }
                            offer_stop_details(
                                &mut refusal_details,
                                StopDetailsPosition::InMessageDelta,
                                delta.as_ref().and_then(|delta| delta.stop_details.clone()),
                            );
                            offer_stop_details(
                                &mut refusal_details,
                                StopDetailsPosition::BesideMessageDelta,
                                $event.stop_details,
                            );
                            if let Some(finish_reason) = delta.and_then(|d| d.stop_reason) {
                                let outcome = Self::stop_outcome(
                                    finish_reason.as_str(),
                                    deferred_tool_args_error.take(),
                                );
                                if let LlmDoneOutcome::Success { stop_reason, .. } = &outcome {
                                    last_stop_reason = Some(*stop_reason);
                                }
                                if !saw_done {
                                    if matches!(
                                        outcome,
                                        LlmDoneOutcome::Success {
                                            stop_reason: StopReason::Refusal,
                                            ..
                                        }
                                    ) {
                                        refusal_pending = true;
                                    } else {
                                        finish_message!(outcome);
                                    }
                                }
                            }
                        }
                        "message_start" => {
                            let mut message = $event.message;
                            if let Some(report) = message
                                .as_mut()
                                .and_then(|message| message.input_transformations.take())
                            {
                                report_input_transformations(&request.model, "message_start", report);
                            }
                            if let Some(usage_update) = message.and_then(|m| m.usage) {
                                usage_update.record_dispatch_usage(dispatch.as_ref());
                                merge_usage(&mut usage, &usage_update);
                                attach_normalized_usage(&request.model, &mut usage);
                                chunk_yielded.set(true);
                                yield LlmEvent::UsageUpdate {
                                    usage: meerkat_core::TurnUsage::try_from_usage(usage.clone())
                                        .map_err(|error| LlmError::Unknown {
                                            message: error.to_string(),
                                        })?,
                                };
                            }
                        }
                        "message_stop" => {
                            offer_stop_details(
                                &mut refusal_details,
                                StopDetailsPosition::OnMessageStop,
                                $event.stop_details,
                            );
                            if !saw_done && refusal_pending {
                                chunk_yielded.set(true);
                                yield LlmEvent::Done {
                                    outcome: Self::refusal_outcome(refusal_details.take()),
                                };
                                saw_done = true;
                            }
                            if !saw_done {
                                let finish_reason = $event.delta.and_then(|d| d.stop_reason);
                                let outcome = match finish_reason.as_deref() {
                                    Some(reason) => Self::stop_outcome(
                                        reason,
                                        deferred_tool_args_error.take(),
                                    ),
                                    None => Self::missing_stop_outcome(
                                        last_stop_reason,
                                        deferred_tool_args_error.take(),
                                        requires_final_text_block,
                                    ),
                                };
                                if let LlmDoneOutcome::Success { stop_reason, .. } = &outcome {
                                    last_stop_reason = Some(*stop_reason);
                                }
                                finish_message!(outcome);
                            }
                        }
                        "error" => {
                            // Anthropic streaming error (e.g. overloaded_error mid-stream)
                            let error_msg = $event.error
                                .as_ref()
                                .and_then(|e| e.get("message"))
                                .and_then(|m| m.as_str())
                                .unwrap_or("unknown streaming error");
                            let error_type = $event.error
                                .as_ref()
                                .and_then(|e| e.get("type"))
                                .and_then(|t| t.as_str())
                                .unwrap_or("unknown");

                            let logged_type = self.redacted(error_type);
                            let logged_message = self.redacted(error_msg);
                            tracing::error!(
                                error_type = logged_type.as_str(),
                                error_msg = logged_message.as_str(),
                                "Anthropic streaming error"
                            );

                            let error = match error_type {
                                "overloaded_error" => LlmError::ServerOverloaded,
                                // The monthly spend cap shares the
                                // rate_limit_error type and is told apart by
                                // details.error_code; no retry clears it.
                                "rate_limit_error"
                                    if $event.error.as_ref().is_some_and(|error| {
                                        ProviderErrorObject::deserialize(error)
                                            .is_ok_and(|error| error.signals_quota_exhausted())
                                    }) =>
                                {
                                    LlmError::QuotaExhausted {
                                        message: error_msg.to_string(),
                                    }
                                }
                                "rate_limit_error" => LlmError::RateLimited { retry_after_ms: None },
                                // Anthropic's typed request-size rejection
                                // (2026-07-29 incident: an over-cap transcript
                                // fails every turn); the constructor attaches
                                // the curator-compaction recovery hint.
                                "request_too_large" => {
                                    LlmError::request_too_large(error_msg.to_string())
                                }
                                "api_error" => LlmError::ServerError {
                                    status: 500,
                                    message: error_msg.to_string(),
                                },
                                "context_length_exceeded" | "context_window_exceeded" => {
                                    LlmError::ContextLengthExceeded {
                                        max: 0,
                                        requested: 1,
                                    }
                                }
                                "invalid_request_error" => LlmError::from_http_status(
                                    400,
                                    error_msg.to_string(),
                                    None,
                                ),
                                _ => LlmError::Unknown {
                                    message: format!("{error_type}: {error_msg}"),
                                },
                            };

                            if !saw_done {
                                chunk_yielded.set(true);
                                yield LlmEvent::Done {
                                    outcome: LlmDoneOutcome::Error { error },
                                };
                                saw_done = true;
                            }
                        }
                        _ => {}
                    }
                };
            }

            macro_rules! handle_line {
                ($line:expr) => {
                    if !$line.is_empty() {
                        if let Some(data) = Self::strip_data_prefix($line) {
                            if data == "[DONE]" {
                                if !saw_done {
                                    let outcome = if refusal_pending {
                                        Self::refusal_outcome(refusal_details.take())
                                    } else {
                                        Self::missing_stop_outcome(
                                            last_stop_reason,
                                            deferred_tool_args_error.take(),
                                            requires_final_text_block,
                                        )
                                    };
                                    finish_message!(outcome);
                                }
                            } else {
                                match Self::parse_sse_line($line) {
                                    Ok(Some(event)) => { handle_event!(event); }
                                    Ok(None) => {}
                                    Err(error) => {
                                        if !saw_done {
                                            chunk_yielded.set(true);
                                            yield LlmEvent::Done {
                                                outcome: LlmDoneOutcome::Error { error },
                                            };
                                        }
                                        return;
                                    }
                                }
                            }
                        }
                    }
                };
            }

            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| LlmError::ConnectionReset)?;
                lines.push(&chunk);

                chunk_yielded.set(false);
                let mut chunk_consumed_line = false;
                while let Some(line) = lines.next_line() {
                    chunk_consumed_line = true;
                    let line = line?;
                    let line = line.trim();
                    handle_line!(line);
                }
                // A chunk whose lines produced no semantic event is still wire
                // liveness (keepalive comments, `event:` lines, ping/bookkeeping
                // events); surface it so the stream-inactivity watchdog re-arms.
                // Bytes that never complete a line intentionally do not count.
                if chunk_consumed_line && !chunk_yielded.get() {
                    yield LlmEvent::WireLiveness;
                }
            }

            // The bytes after the last line break, decoded as strictly as
            // every complete line.
            if let Some(tail) = lines.finish()? {
                chunk_yielded.set(false);
                let mut trailing_consumed_line = false;
                for line in tail.lines() {
                    trailing_consumed_line = true;
                    let line = line.trim();
                    handle_line!(line);
                }
                if trailing_consumed_line && !chunk_yielded.get() {
                    yield LlmEvent::WireLiveness;
                }
            }
            if !saw_done && refusal_pending {
                yield LlmEvent::Done {
                    outcome: Self::refusal_outcome(refusal_details.take()),
                };
            } else if !saw_done && let Some(error) = deferred_tool_args_error.take() {
                yield LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error { error },
                };
            }

        });

        // Every error the stream ends with is redacted here, whichever path
        // built it (a rejection body, an error event, a parse failure).
        streaming::redact_stream_errors(
            streaming::ensure_terminal_done(inner),
            move |diagnostic: &mut String| self.redact_diagnostic(diagnostic),
        )
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl LlmClient for AnthropicClient {
    fn counts_model_requests(&self, _request: &meerkat_llm_core::PreparedLlmRequest) -> bool {
        cfg!(not(target_arch = "wasm32"))
    }

    async fn prepare_controller_credential(&self) -> Result<(), meerkat_core::auth::AuthError> {
        let authorizer = self
            .authorizer
            .as_ref()
            .ok_or(meerkat_core::auth::AuthError::HostOwnedUnavailable)?;
        authorizer.prepare_request().await
    }

    fn plain_model_route(
        &self,
        logical_model: &str,
    ) -> Result<meerkat_llm_core::PlainModelRoute, meerkat_core::ControllerFactsUnavailable> {
        http::validate_authorization_base_url(&self.base_url)
            .map_err(|_| meerkat_core::ControllerFactsUnavailable)?;
        meerkat_llm_core::PlainModelRoute::new(
            &self.messages_endpoint(),
            self.wire_model_for(logical_model),
        )
    }

    /// The Messages API on the backend this client was built for. No
    /// account list and no operator levels are this client's to state; the
    /// GitHub Copilot routed client adds the account's statement for its
    /// route.
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        Some(meerkat_core::ReasoningRouteObservation {
            backend: meerkat_core::ReasoningBackend::Anthropic(self.backend),
            api: meerkat_core::ModelApi::Messages,
            account: meerkat_core::AccountLevelStatement::NotApplicable,
            operator_levels: None,
        })
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        project_anthropic_replay_messages(messages, &anthropic_replay_plan(messages)?)
    }

    fn request_pressure(
        &self,
        request: &LlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        let projected_request = anthropic_replay_request(request)?;
        let mut body = self.build_request_body(&projected_request)?;
        if self.authorizer_needs_claude_ai_oauth_system_marker() {
            Self::ensure_claude_ai_oauth_system_marker(&mut body);
        }
        let encoded_body = serde_json::to_vec(&body).map_err(|error| LlmError::InvalidRequest {
            message: format!("failed to serialize Anthropic request body: {error}"),
        })?;
        Ok(Some(
            meerkat_core::ProviderRequestPressure::new(
                encoded_body.len() as u64,
                meerkat_models::approximate_request_byte_cap(self.provider()),
            )
            .with_lowered_request_provenance(
                meerkat_core::LoweredRequestProvenance::from_body(
                    Provider::Anthropic,
                    meerkat_core::LoweredRequestEncoding::AnthropicMessagesJson,
                    &encoded_body,
                ),
            ),
        ))
    }

    fn authored_cache_breakpoints(
        &self,
        request: &LlmRequest,
        canonical_messages: &[Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        // The messages as sent: a completed turn whose thinking left nothing
        // to send is left out, and then no boundary maps back to the
        // canonical message count.
        let request = self.thinking_replay_view(request);
        let request = request.as_ref();
        if request.messages.len() != canonical_messages.len() {
            return Ok(Vec::new());
        }
        let policy = anthropic_tag(request)
            .and_then(|tag| tag.cache_control)
            .unwrap_or(self.default_cache_control);
        if !matches!(
            policy,
            AnthropicCacheControlPolicy::SystemPrefix
                | AnthropicCacheControlPolicy::SystemAndConversation
        ) {
            return Ok(Vec::new());
        }
        let mut body = self.build_request_body(request)?;
        if self.authorizer_needs_claude_ai_oauth_system_marker() {
            Self::ensure_claude_ai_oauth_system_marker(&mut body);
        }
        let encoded_body = serde_json::to_vec(&body).map_err(|error| LlmError::InvalidRequest {
            message: format!("failed to serialize Anthropic cache evidence body: {error}"),
        })?;
        let ttl = match anthropic_tag(request)
            .and_then(|tag| tag.cache_ttl)
            .unwrap_or(AnthropicCacheTtl::FiveMinutes)
        {
            AnthropicCacheTtl::FiveMinutes => meerkat_core::ProviderCacheTtl::FiveMinutes,
            AnthropicCacheTtl::OneHour => meerkat_core::ProviderCacheTtl::OneHour,
        };
        let boundaries = Self::anthropic_authored_breakpoint_boundaries(request, policy, &body)?;
        if boundaries.is_empty() {
            return Ok(Vec::new());
        }
        let invalid_prefix = |error| LlmError::InvalidRequest {
            message: format!("failed to serialize Anthropic rendered cache prefix: {error}"),
        };
        let (mut additional, suffix) =
            Self::cache_prefix_envelope(&mut body).map_err(invalid_prefix)?;
        let messages = body.get("messages").and_then(Value::as_array);
        let mut claims = meerkat_core::provider_evidence::ProviderCacheBreakpointClaims::new(
            Provider::Anthropic,
            &request.model,
            canonical_messages,
            meerkat_core::LoweredRequestEncoding::AnthropicMessagesJson,
            &encoded_body,
        );
        // Boundaries follow render order. Each successive claim extends
        // the previous one with only the newly covered messages.
        let mut covered = 0;
        boundaries
            .into_iter()
            .map(|(boundary, end)| {
                let next = messages
                    .and_then(|messages| messages.get(covered..end))
                    .ok_or_else(|| LlmError::InvalidRequest {
                        message: "Anthropic cache breakpoint did not map to lowered messages"
                            .to_string(),
                    })?;
                for message in next {
                    if covered > 0 {
                        additional.push(b',');
                    }
                    serde_json::to_writer(&mut additional, message).map_err(invalid_prefix)?;
                    covered += 1;
                }
                let claim = claims
                    .claim(boundary, ttl, &additional, &suffix)
                    .map_err(|error| LlmError::InvalidRequest {
                        message: format!("invalid Anthropic cache-breakpoint evidence: {error}"),
                    })?;
                additional.clear();
                Ok(claim)
            })
            .collect()
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.stream_with_authorization(request, None)
    }

    fn stream_prepared<'a>(
        &'a self,
        request: &'a meerkat_llm_core::PreparedLlmRequest,
    ) -> LlmStream<'a> {
        self.stream_with_authorization(request.request(), Some(request))
    }

    fn provider(&self) -> Provider {
        Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }

    /// The schema the application validates. Non-strict output keeps objects
    /// open unless the caller closed them; strict output retains the implied
    /// closure. The native slot's mandatory closure and keyword rewrites are
    /// applied to a separate copy in the request builder.
    fn compile_schema(&self, output_schema: &OutputSchema) -> Result<CompiledSchema, SchemaError> {
        let mut schema = output_schema.schema.as_value().clone();
        if output_schema.strict {
            ensure_additional_properties_false(&mut schema);
        }

        Ok(CompiledSchema {
            schema,
            warnings: Vec::new(),
        })
    }
}

/// Keywords removed from every schema node (property names excepted) once
/// local `$ref`s are inlined.
const STRIPPED_TOOL_SCHEMA_KEYWORDS: &[&str] = &[
    "$schema",
    "$defs",
    "defs",
    "definitions",
    "$ref",
    "$id",
    "$anchor",
];

/// Normalize a tool's `input_schema` for the Anthropic request body.
///
/// Local `$ref`s are inlined (an unresolvable one is refused), definition
/// keywords are stripped, and the root is then projected onto one object
/// schema by [`project_tool_schema_root`]: Anthropic refuses a tool whose
/// `input_schema` root carries `oneOf`/`anyOf`/`allOf` or lacks `"type"`, and
/// one such tool fails the whole request. Only the emitted request body
/// changes: `ToolDef.input_schema` is unchanged, and this makes no claim about
/// validation at execution. A schema that none of this would change is returned
/// borrowed.
///
/// # Errors
///
/// [`LlmError::InvalidRequest`] for an unresolved `$ref`, or naming
/// `tool_name` when the schema is not an object schema or its root falls
/// outside the rules of [`project_tool_schema_root`].
fn normalize_anthropic_tool_input_schema<'a>(
    tool_name: &str,
    schema: &'a Value,
) -> Result<Cow<'a, Value>, LlmError> {
    let Value::Object(root) = schema else {
        return Err(tool_schema_refusal(
            tool_name,
            &format!(
                "its input schema is {}, not an object schema",
                kind_of(schema)
            ),
        ));
    };
    // Schemars normally adds only a root $schema. If there is no
    // reference or nested keyword to rewrite, skip the recursive rebuild.
    if !root_needs_projection(root)
        && !root.contains_key("$ref")
        && !meerkat_core::schema::any_schema_object(schema, |obj| {
            !std::ptr::eq(obj, root) && has_definition_keyword(obj)
        })
    {
        if !has_definition_keyword(root) {
            return Ok(Cow::Borrowed(schema));
        }
        let mut normalized = root.clone();
        remove_definition_keywords(&mut normalized);
        return Ok(Cow::Owned(Value::Object(normalized)));
    }

    let mut unresolved_refs = Vec::new();
    let mut normalized =
        inline_local_schema_refs(schema, schema, &mut Vec::new(), 0, &mut unresolved_refs);
    if !unresolved_refs.is_empty() {
        unresolved_refs.sort();
        unresolved_refs.dedup();
        return Err(LlmError::InvalidRequest {
            message: format!(
                "Anthropic tool input schema contains unresolved $ref values: {}. \
                 Only local refs (for example '#/$defs/...') are supported for inlining.",
                unresolved_refs.join(", ")
            ),
        });
    }
    strip_anthropic_tool_schema_definition_keywords(&mut normalized);
    match &mut normalized {
        Value::Object(root) => project_tool_schema_root(tool_name, root)?,
        other => {
            return Err(tool_schema_refusal(
                tool_name,
                &format!(
                    "its input schema resolves to {}, not an object schema",
                    kind_of(other)
                ),
            ));
        }
    }
    Ok(Cow::Owned(normalized))
}

fn has_definition_keyword(obj: &Map<String, Value>) -> bool {
    obj.keys()
        .any(|key| STRIPPED_TOOL_SCHEMA_KEYWORDS.contains(&key.as_str()))
}

fn remove_definition_keywords(obj: &mut Map<String, Value>) {
    for keyword in STRIPPED_TOOL_SCHEMA_KEYWORDS {
        obj.remove(*keyword);
    }
}

fn inline_local_schema_refs(
    node: &Value,
    root: &Value,
    active_refs: &mut Vec<String>,
    depth: usize,
    unresolved_refs: &mut Vec<String>,
) -> Value {
    const MAX_REF_DEPTH: usize = 64;
    if depth > MAX_REF_DEPTH {
        return node.clone();
    }

    match node {
        Value::Object(obj) => {
            if let Some(reference) = obj.get("$ref").and_then(Value::as_str)
                && let Some(resolved) = resolve_local_schema_ref(root, reference)
                && !active_refs.iter().any(|r| r == reference)
            {
                active_refs.push(reference.to_string());
                let mut inlined = inline_local_schema_refs(
                    resolved,
                    root,
                    active_refs,
                    depth + 1,
                    unresolved_refs,
                );
                active_refs.pop();

                if let Value::Object(ref mut inlined_obj) = inlined {
                    for (key, value) in obj {
                        if key == "$ref" {
                            continue;
                        }
                        inlined_obj.insert(
                            key.clone(),
                            meerkat_core::schema::map_schema_keyword_value(
                                key,
                                value,
                                |child, levels| {
                                    inline_local_schema_refs(
                                        child,
                                        root,
                                        active_refs,
                                        depth + levels,
                                        unresolved_refs,
                                    )
                                },
                            ),
                        );
                    }
                    return inlined;
                }

                return inlined;
            }
            if let Some(reference) = obj.get("$ref").and_then(Value::as_str) {
                unresolved_refs.push(reference.to_string());
            }

            let mut mapped = Map::new();
            for (key, value) in obj {
                mapped.insert(
                    key.clone(),
                    meerkat_core::schema::map_schema_keyword_value(key, value, |child, levels| {
                        inline_local_schema_refs(
                            child,
                            root,
                            active_refs,
                            depth + levels,
                            unresolved_refs,
                        )
                    }),
                );
            }
            Value::Object(mapped)
        }
        _ => node.clone(),
    }
}

fn resolve_local_schema_ref<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    if !reference.starts_with("#/") {
        return None;
    }

    let mut cursor = root;
    for segment in reference.trim_start_matches("#/").split('/') {
        let key = segment.replace("~1", "/").replace("~0", "~");
        cursor = cursor.get(&key)?;
    }

    Some(cursor)
}

fn strip_anthropic_tool_schema_definition_keywords(value: &mut Value) {
    meerkat_core::schema::visit_schema_objects_mut(value, |obj| {
        if has_definition_keyword(obj) {
            remove_definition_keywords(obj);
        }
    });
}

#[derive(Debug, Deserialize)]
struct AnthropicEvent {
    #[serde(rename = "type")]
    event_type: String,
    delta: Option<AnthropicDelta>,
    content_block: Option<AnthropicContentBlock>,
    message: Option<AnthropicMessage>,
    usage: Option<AnthropicUsage>,
    /// Error object for streaming error events
    error: Option<Value>,
    /// `stop_details` sent beside the delta rather than inside it, as raw
    /// evidence ([`AnthropicStopDetails::from_evidence`]).
    stop_details: Option<Value>,
    /// `input_transformations` sent beside a `message_delta`'s delta, as raw
    /// evidence ([`InputTransformation::list_from_evidence`]).
    input_transformations: Option<Value>,
}

/// Anthropic `stop_details`: on a `refusal` stop, the policy category that
/// triggered it and a human-readable explanation (both null when the refusal
/// maps to no named category); null for every other stop.
#[derive(Debug, Clone)]
struct AnthropicStopDetails {
    category: Option<String>,
    explanation: Option<String>,
}

impl AnthropicStopDetails {
    /// Read `stop_details` best-effort. It is evidence of the stop, so its
    /// shape never fails the frame that carries the stop reason: an object
    /// yields its string `category` and `explanation` (any other value of
    /// either reads as absent), and any other shape reads as no detail.
    fn from_evidence(value: Value) -> Option<Self> {
        let Value::Object(fields) = value else {
            return None;
        };
        let text = |name: &str| fields.get(name).and_then(Value::as_str).map(str::to_string);
        Some(Self {
            category: text("category"),
            explanation: text("explanation"),
        })
    }
}

/// Where a refusal's `stop_details` rode, in precedence order. When more
/// than one position carries it, the `message_delta` wins: inside its delta
/// first (where the message's stop fields are updated, as `stop_reason`
/// is), then beside its delta. `message_stop` only fills in a detail the
/// `message_delta` lacked. Within one position the first one seen is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum StopDetailsPosition {
    InMessageDelta,
    BesideMessageDelta,
    OnMessageStop,
}

/// Hold the `stop_details` read at `position` unless details from a position
/// that ranks before it, or from the same position earlier, are held. A
/// value that reads as no detail leaves what is held alone.
fn offer_stop_details(
    held: &mut Option<(StopDetailsPosition, AnthropicStopDetails)>,
    position: StopDetailsPosition,
    details: Option<Value>,
) {
    let Some(details) = details.and_then(AnthropicStopDetails::from_evidence) else {
        return;
    };
    if held.as_ref().is_none_or(|(rank, _)| position < *rank) {
        *held = Some((position, details));
    }
}

#[derive(Debug, Deserialize)]
struct AnthropicDelta {
    #[serde(rename = "type", default)]
    delta_type: String,
    text: Option<String>,
    partial_json: Option<String>,
    stop_reason: Option<String>,
    /// `stop_details` of the stop (Anthropic documents it on the message;
    /// a stream carries it with the stop's `message_delta`), as raw evidence
    /// ([`AnthropicStopDetails::from_evidence`]).
    stop_details: Option<Value>,
    /// Thinking content for thinking_delta events
    thinking: Option<String>,
    /// Signature for signature_delta events (arrives separately before content_block_stop)
    signature: Option<String>,
    /// Content for compaction_delta events
    content: Option<String>,
    /// `input_transformations` of a `message_delta` (the message's top-level
    /// fields are updated inside its delta), as raw evidence
    /// ([`InputTransformation::list_from_evidence`]).
    input_transformations: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type")]
    block_type: String,
    id: Option<String>,
    name: Option<String>,
    tool_use_id: Option<String>,
    /// Signature for thinking block continuity
    signature: Option<String>,
    /// Encrypted data for redacted_thinking blocks
    data: Option<String>,
    #[serde(flatten)]
    extra: Value,
}

/// The arguments of a streamed tool call as the JSON value handed to the
/// stream adapter.
///
/// The adapter refuses arguments in which an object uses a key the JSON
/// layer reserves for itself (`meerkat_core::ToolArgumentsRefusal`): such a
/// key stays a key of this value, and the call is then answered with a tool
/// error and not run. The layer's own token as the first key of an object
/// never reaches this value: read as a value, the layer would put the JSON
/// that key's string holds in the object's place, so the text is also read
/// as text to carry, which the layer refuses for such an object, and those
/// arguments fail the response as arguments that are not JSON.
fn parse_streamed_tool_args(args: &str, tool_id: &str) -> Result<Value, LlmError> {
    let args = if args.is_empty() { "{}" } else { args };
    let invalid = |error: serde_json::Error| LlmError::StreamParseError {
        message: format!("invalid Anthropic tool call arguments JSON for {tool_id}: {error}"),
    };
    let value: Value = serde_json::from_str(args).map_err(invalid)?;
    serde_json::from_str::<&serde_json::value::RawValue>(args).map_err(invalid)?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(LlmError::StreamParseError {
            message: format!("Anthropic tool call arguments for {tool_id} must be a JSON object"),
        })
    }
}

#[derive(Debug, Deserialize)]
struct AnthropicMessage {
    usage: Option<AnthropicUsage>,
    /// The replayed thinking blocks the API dropped or let through, reported
    /// under the thinking-binding beta, as raw evidence
    /// ([`InputTransformation::list_from_evidence`]).
    input_transformations: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct AnthropicUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
}

impl AnthropicUsage {
    fn record_dispatch_usage(&self, dispatch: Option<&meerkat_core::ModelRequestDispatch>) {
        if let Some(dispatch) = dispatch {
            let mut report =
                meerkat_core::ModelRequestTokenUsage::new(self.input_tokens, self.output_tokens);
            report.cache_read_tokens = self.cache_read_input_tokens;
            report.cache_creation_tokens = self.cache_creation_input_tokens;
            dispatch.record_reported_usage(report);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::{
        AssistantBlock, AssistantImageId, BlobId, BlobRef, BlockAssistantMessage, ContentBlock,
        ImageData, MediaType, ProviderImageMetadata, ProviderMeta, RevisedPromptDisposition,
        SystemMessage, ToolResult, UserMessage,
    };
    use std::sync::{Arc, Mutex};

    /// The transcript a durable in-turn Steer produces: the running turn's
    /// tool results, then the durable system notice written at the next
    /// model boundary, then the model's next assistant message.
    fn durable_in_turn_notice_transcript() -> Vec<Message> {
        durable_in_turn_transcript_with(Message::SystemNotice(
            meerkat_core::SystemNoticeMessage::new(
                meerkat_core::SystemNoticeKind::Generic,
                "background job finished",
            ),
        ))
    }

    /// The same transcript with `steer_row` as the row the steer wrote after
    /// the tool results: a system notice, or the User row of a text-only
    /// prompt steer.
    fn durable_in_turn_transcript_with(steer_row: Message) -> Vec<Message> {
        vec![
            Message::User(UserMessage::text("start the job")),
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "call_1".to_string(),
                    name: "lookup".to_string(),
                    args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![ToolResult::new(
                "call_1".to_string(),
                "lookup result".to_string(),
                false,
            )]),
            steer_row,
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: "noted".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
            )),
        ]
    }

    /// The User row a text-only prompt steer writes into the running turn.
    fn durable_in_turn_user_row() -> Message {
        Message::User(UserMessage::text("also check the second file"))
    }

    #[test]
    fn durable_in_turn_notice_after_tool_results_builds_a_valid_anthropic_body() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let request = LlmRequest::new("claude-sonnet-4-6", durable_in_turn_notice_transcript());
        let body = client.build_request_body(&request).unwrap();
        assert!(
            body.get("system").is_none(),
            "no system prompt was authored"
        );
        let messages = body["messages"].as_array().expect("messages array");
        let roles = messages
            .iter()
            .map(|message| message["role"].as_str().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(
            roles,
            vec!["user", "assistant", "user", "user", "assistant"]
        );
        assert!(
            roles.iter().all(|role| *role != "system"),
            "a mid-conversation notice never becomes a system row"
        );
        // The tool_result is the first block of the message that follows the
        // assistant tool_use; the notice is a separate later user row.
        let tool_result_message = messages[2]["content"]
            .as_array()
            .expect("tool result blocks");
        assert_eq!(tool_result_message[0]["type"], "tool_result");
        assert_eq!(tool_result_message[0]["tool_use_id"], "call_1");
        assert!(
            messages[3].to_string().contains("background job finished"),
            "the notice renders as user content: {}",
            messages[3]
        );
    }

    #[test]
    fn durable_in_turn_user_row_after_tool_results_builds_a_valid_anthropic_body() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            durable_in_turn_transcript_with(durable_in_turn_user_row()),
        );
        let body = client.build_request_body(&request).unwrap();
        let messages = body["messages"].as_array().expect("messages array");
        let roles = messages
            .iter()
            .map(|message| message["role"].as_str().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(
            roles,
            vec!["user", "assistant", "user", "user", "assistant"]
        );
        // The tool_result still opens the message right after the tool_use;
        // the steer's User row is a separate later user message, never
        // merged in front of the tool result.
        let tool_result_message = messages[2]["content"]
            .as_array()
            .expect("tool result blocks");
        assert_eq!(tool_result_message.len(), 1);
        assert_eq!(tool_result_message[0]["type"], "tool_result");
        assert_eq!(tool_result_message[0]["tool_use_id"], "call_1");
        assert_eq!(messages[3]["content"], "also check the second file");
    }

    fn assistant_image_block() -> AssistantBlock {
        AssistantBlock::Image {
            image_id: AssistantImageId::new(meerkat_core::time_compat::new_uuid_v7()),
            blob_ref: BlobRef {
                blob_id: BlobId::from("anthropic-image"),
                media_type: "image/png".to_string(),
            },
            media_type: MediaType::new("image/png"),
            width: 128,
            height: 128,
            revised_prompt: RevisedPromptDisposition::NotRequested,
            meta: ProviderImageMetadata::NotEmitted,
        }
    }

    #[test]
    fn claude_ai_oauth_marker_is_prepended_to_existing_system() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![
                Message::System(SystemMessage::new("Project system prompt.")),
                Message::User(UserMessage::text("hello".to_string())),
            ],
        );
        let mut body = client.build_request_body(&request).unwrap();

        AnthropicClient::ensure_claude_ai_oauth_system_marker(&mut body);
        AnthropicClient::ensure_claude_ai_oauth_system_marker(&mut body);

        let system = body["system"].as_array().expect("system should be blocks");
        assert_eq!(system.len(), 2);
        assert_eq!(system[0]["type"], "text");
        assert_eq!(system[0]["text"], CLAUDE_AI_OAUTH_SYSTEM_MARKER);
        assert_eq!(system[1]["type"], "text");
        assert_eq!(system[1]["text"], "Project system prompt.");
    }

    #[test]
    fn claude_ai_oauth_marker_does_not_replace_authored_empty_system() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::System(SystemMessage::new(""))],
        );
        let mut body = client.build_request_body(&request).unwrap();

        AnthropicClient::ensure_claude_ai_oauth_system_marker(&mut body);

        let system = body["system"].as_array().expect("system should be blocks");
        assert_eq!(system.len(), 2);
        assert_eq!(system[0]["text"], CLAUDE_AI_OAUTH_SYSTEM_MARKER);
        assert_eq!(system[1]["text"], "");
    }

    #[test]
    fn build_request_body_does_not_add_claude_ai_oauth_marker_for_api_key_path() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let body = client.build_request_body(&request).unwrap();

        assert!(body.get("system").is_none());
    }

    #[test]
    fn leading_system_messages_are_preserved_as_distinct_anthropic_blocks() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let messages = vec![
            Message::System(SystemMessage::new("")),
            Message::System(SystemMessage::new(" \t ")),
            Message::System(SystemMessage::new("duplicate")),
            Message::System(SystemMessage::new("duplicate")),
            Message::User(UserMessage::text("work")),
        ];
        let request = LlmRequest::new("claude-sonnet-4-6", messages.clone());

        let body = client.build_request_body(&request).unwrap();
        assert_eq!(request.messages, messages);
        let system = body["system"]
            .as_array()
            .expect("multiple ordered system messages should remain distinct blocks");
        assert_eq!(system.len(), 4);
        assert_eq!(system[0]["text"], "");
        assert_eq!(system[1]["text"], " \t ");
        assert_eq!(system[2]["text"], "duplicate");
        assert_eq!(system[3]["text"], "duplicate");
        let projected_messages = body["messages"].as_array().expect("messages array");
        assert_eq!(projected_messages.len(), 1);
        assert_eq!(projected_messages[0]["role"], "user");
        assert_eq!(projected_messages[0]["content"], "work");
    }

    #[test]
    fn older_model_rejects_interleaved_system_message_without_mutating_input() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let messages = vec![
            Message::User(UserMessage::text("work")),
            Message::System(SystemMessage::new("late instruction")),
        ];

        for model in ["claude-sonnet-4-6", "claude-haiku-4-5-20251001"] {
            let request = LlmRequest::new(model, messages.clone());
            assert!(matches!(
                client.build_request_body(&request),
                Err(LlmError::InvalidInputShape { .. })
            ));
            assert_eq!(request.messages, messages);
        }
    }

    /// An operator-instruction entry of a session of such a model, on this
    /// wire. The session appends the entry at its transcript tail and its
    /// model request places it at the end of the leading System prefix: that
    /// request lowers, with the entry as a block of `system` after the
    /// prompt. The rows as the transcript holds them, which is what a
    /// release that does not place entries sends, are refused before the
    /// provider is called.
    #[test]
    fn a_placed_operator_instruction_entry_lowers_and_the_unplaced_rows_are_refused() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let mut session = meerkat_core::Session::new();
        session.append_system_message("You are a careful assistant.");
        session.push(Message::User(UserMessage::text("hello")));
        session.push(Message::BlockAssistant(
            meerkat_core::BlockAssistantMessage::new(
                vec![meerkat_core::AssistantBlock::Text {
                    text: "hi".to_string(),
                    meta: None,
                }],
                meerkat_core::StopReason::EndTurn,
            ),
        ));
        session
            .set_session_instruction(meerkat_core::SessionInstructionWrite {
                slot: meerkat_core::InstructionSlot {
                    namespace: meerkat_core::types::InstructionNamespace::new("app.example")
                        .unwrap(),
                    key: meerkat_core::types::InstructionKey::new("tone").unwrap(),
                },
                revision: meerkat_core::InstructionRevision::new(1).unwrap(),
                change: meerkat_core::SessionInstructionChange::Activate {
                    body: "Answer formally.".to_string(),
                    content_sha256: None,
                },
            })
            .unwrap();
        let applied = session
            .apply_run_start_instructions(
                meerkat_core::InstructionRunStart::FreshRun,
                meerkat_core::InstructionLowering::LeadingPrefixOnly,
                None,
            )
            .unwrap();
        assert!(
            matches!(
                applied,
                meerkat_core::RunStartInstructionOutcome::Applied { .. }
            ),
            "{applied:?}"
        );
        session.push(Message::User(UserMessage::text("next")));

        for model in ["claude-sonnet-4-6", "claude-haiku-4-5-20251001"] {
            let placed = session
                .messages_for_model_request(meerkat_core::InstructionLowering::LeadingPrefixOnly)
                .unwrap();
            let body = client
                .build_request_body(&LlmRequest::new(model, placed))
                .expect("the placed request lowers");
            let system = body["system"].as_array().expect("system blocks");
            assert_eq!(system.len(), 2, "{model}: the prompt, then the entry");
            assert_eq!(system[0]["text"], "You are a careful assistant.");
            assert!(
                system[1]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Answer formally.")),
                "{model}: {system:?}"
            );
            let conversation = body["messages"].as_array().expect("messages array");
            assert_eq!(conversation.len(), 3, "{model}: {conversation:?}");
            assert_eq!(conversation[2]["content"], "next");

            let unplaced = session.messages_for_model_boundary().unwrap();
            let error = client
                .build_request_body(&LlmRequest::new(model, unplaced))
                .expect_err("the rows as the transcript holds them are refused");
            let LlmError::InvalidInputShape { message } = &error else {
                panic!("expected an input-shape refusal, got {error:?}");
            };
            assert!(
                message.contains("this model requires System rows to form a leading prefix"),
                "{model}: {message}"
            );
        }
    }

    #[test]
    fn modern_model_lowers_turn_scoped_system_after_the_governing_user() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let messages = vec![
            Message::System(SystemMessage::new("initial instruction")),
            Message::User(UserMessage::text("first user")),
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: "first answer".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
            )),
            Message::System(SystemMessage::new("updated instruction")),
            Message::User(UserMessage::text("second user")),
        ];
        let request = LlmRequest::new("claude-opus-4-8", messages.clone());

        let body = client.build_request_body(&request).unwrap();

        assert_eq!(request.messages, messages);
        assert_eq!(body["system"], "initial instruction");
        let projected = body["messages"].as_array().expect("messages array");
        assert_eq!(projected.len(), 4);
        assert_eq!(projected[0]["role"], "user");
        assert_eq!(projected[0]["content"], "first user");
        assert_eq!(projected[1]["role"], "assistant");
        assert_eq!(projected[2]["role"], "user");
        assert_eq!(projected[2]["content"], "second user");
        assert_eq!(projected[3]["role"], "system");
        assert_eq!(projected[3]["content"], "updated instruction");
    }

    #[test]
    fn modern_model_preserves_consecutive_mid_system_rows_exactly() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let messages = vec![
            Message::User(UserMessage::text("work")),
            Message::System(SystemMessage::new("")),
            Message::System(SystemMessage::new(" repeated ")),
            Message::System(SystemMessage::new(" repeated ")),
        ];
        let request = LlmRequest::new("claude-opus-5", messages.clone());

        let body = client.build_request_body(&request).unwrap();

        assert_eq!(request.messages, messages);
        let projected = body["messages"].as_array().expect("messages array");
        assert_eq!(projected.len(), 4);
        assert_eq!(projected[0]["role"], "user");
        assert_eq!(projected[1]["role"], "system");
        assert_eq!(projected[1]["content"], "");
        assert_eq!(projected[2]["role"], "system");
        assert_eq!(projected[2]["content"], " repeated ");
        assert_eq!(projected[3]["role"], "system");
        assert_eq!(projected[3]["content"], " repeated ");
    }

    #[test]
    fn modern_model_rejects_mid_system_without_legal_predecessor() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let messages = vec![
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: "answer".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
            )),
            Message::System(SystemMessage::new("late instruction")),
        ];
        let request = LlmRequest::new("claude-fable-5", messages.clone());

        assert!(matches!(
            client.build_request_body(&request),
            Err(LlmError::InvalidInputShape { .. })
        ));
        assert_eq!(request.messages, messages);
    }

    /// An assistant web search round that ends at its result, the one kind of
    /// assistant row a mid-conversation System row may follow.
    fn web_search_round_ending_at_its_result() -> Message {
        Message::BlockAssistant(BlockAssistantMessage::new(
            vec![
                AssistantBlock::Text {
                    text: "I'll look that up.".to_string(),
                    meta: None,
                },
                AssistantBlock::ServerToolContent {
                    id: Some("srvtoolu_1".to_string()),
                    kind: ServerToolKind::WebSearch,
                    content: serde_json::json!({
                        "type": "server_tool_use",
                        "input": {"query": "Paris population"}
                    }),
                    meta: None,
                },
                AssistantBlock::ServerToolContent {
                    id: Some("srvtoolu_1".to_string()),
                    kind: ServerToolKind::WebSearch,
                    content: serde_json::json!({
                        "type": "web_search_tool_result",
                        "content": [{
                            "type": "web_search_result",
                            "title": "Paris",
                            "url": "https://example.com",
                            "encrypted_content": "enc"
                        }]
                    }),
                    meta: None,
                },
            ],
            StopReason::EndTurn,
        ))
    }

    /// A System row after an assistant row that ends at a web search result
    /// stays in place, both at the end of the transcript and when the next
    /// assistant row flushes it.
    #[test]
    fn modern_model_keeps_a_mid_system_row_after_a_web_search_result() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let at_the_end = vec![
            Message::User(UserMessage::text("Population of Paris?")),
            web_search_round_ending_at_its_result(),
            Message::System(SystemMessage::new("late instruction")),
        ];
        let mut before_an_answer = at_the_end.clone();
        before_an_answer.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: "About 2.1 million.".to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
        )));

        for (messages, roles) in [
            (at_the_end, vec!["user", "assistant", "system"]),
            (
                before_an_answer,
                vec!["user", "assistant", "system", "assistant"],
            ),
        ] {
            let request = LlmRequest::new("claude-opus-5-5", messages.clone());
            let body = client
                .build_request_body(&request)
                .expect("a System row may follow a web search result");
            assert_eq!(request.messages, messages);
            let lowered = body["messages"].as_array().expect("messages array");
            assert_eq!(
                lowered
                    .iter()
                    .map(|message| message["role"].as_str().unwrap_or_default())
                    .collect::<Vec<_>>(),
                roles
            );
            assert_eq!(
                lowered[1]["content"]
                    .as_array()
                    .and_then(|blocks| blocks.last())
                    .map(|block| block["type"].clone()),
                Some(serde_json::json!("web_search_tool_result"))
            );
            assert_eq!(lowered[2]["content"], "late instruction");
        }
    }

    /// A System row after a text answer is refused when the next assistant
    /// row flushes it, not only at the end of the transcript: with a User row
    /// after that assistant row, the end of the transcript would accept it.
    #[test]
    fn modern_model_refuses_a_mid_system_row_at_the_next_assistant() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let answer = |text: &str| {
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: text.to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
            ))
        };
        let refused = vec![
            Message::User(UserMessage::text("work")),
            answer("first answer"),
            Message::System(SystemMessage::new("late instruction")),
            answer("second answer"),
        ];
        let mut followed = refused.clone();
        followed.push(Message::User(UserMessage::text("continue")));

        for messages in [refused, followed] {
            let request = LlmRequest::new("claude-opus-5-5", messages.clone());
            let error = client
                .build_request_body(&request)
                .expect_err("the System row cannot follow a text answer");
            let LlmError::InvalidInputShape { message } = &error else {
                panic!("expected an input-shape refusal, got {error:?}");
            };
            assert!(
                message.contains("cannot place System message at transcript index 2;"),
                "{message}"
            );
            assert!(
                message.contains("must follow a user turn or an assistant server-tool result"),
                "{message}"
            );
            assert_eq!(request.messages, messages);
        }
    }

    // =========================================================================
    // Thinking block SSE parsing tests (spec section 3.5)
    // =========================================================================

    #[test]
    fn replay_projection_policy_handles_anthropic_history_blocks()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let tool_args = serde_json::value::RawValue::from_string(r#"{"query":"m"}"#.to_string())?;
        let messages = vec![
            Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Text {
                    text: "look at this".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: ImageData::Inline {
                        data: "AAAA".to_string(),
                    },
                },
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 1_000,
                    data: meerkat_core::VideoData::Inline {
                        data: "BBBB".to_string(),
                    },
                },
            ])),
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![
                    AssistantBlock::Reasoning {
                        text: "signed plan".to_string(),
                        meta: Some(Box::new(ProviderMeta::Anthropic {
                            signature: "sig_1".to_string(),
                        })),
                    },
                    AssistantBlock::Reasoning {
                        text: "unsigned plan".to_string(),
                        meta: None,
                    },
                    AssistantBlock::Reasoning {
                        text: "foreign plan".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAi {
                            id: "reasoning_1".to_string(),
                            encrypted_content: Some("encrypted".to_string()),
                            phase: None,
                            response_id: None,
                        })),
                    },
                    AssistantBlock::ServerToolContent {
                        id: Some("srv_1".to_string()),
                        kind: ServerToolKind::WebSearch,
                        content: serde_json::json!({
                            "type": "server_tool_use",
                            "input": {"query": "m"}
                        }),
                        meta: None,
                    },
                    AssistantBlock::ServerToolContent {
                        id: None,
                        kind: ServerToolKind::WebSearch,
                        content: serde_json::json!({
                            "type": "text_citations",
                            "citations": []
                        }),
                        meta: None,
                    },
                    assistant_image_block(),
                    AssistantBlock::Text {
                        text: "answer".to_string(),
                        meta: None,
                    },
                    AssistantBlock::ToolUse {
                        id: "tool_1".to_string(),
                        name: "lookup".to_string(),
                        args: tool_args,
                        meta: None,
                    },
                ],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![ToolResult::with_blocks(
                "tool_1".to_string(),
                vec![
                    ContentBlock::Text {
                        text: "tool text".to_string(),
                    },
                    ContentBlock::Image {
                        media_type: "image/png".to_string(),
                        data: ImageData::Inline {
                            data: "CCCC".to_string(),
                        },
                    },
                ],
                false,
            )]),
            Message::SystemNotice(SystemNoticeMessage::new(
                meerkat_core::SystemNoticeKind::Generic,
                "control intent",
            )),
        ];

        let projected = client.project_replay_messages(&messages)?;

        let Message::User(user) = &projected[0] else {
            panic!("expected user message");
        };
        assert!(
            user.content
                .iter()
                .any(|block| matches!(block, ContentBlock::Image { .. })),
            "Anthropic should retain inline user images"
        );
        assert!(
            user.content.iter().any(|block| matches!(
                block,
                ContentBlock::Text { text } if text == "[video: video/mp4]"
            )),
            "Anthropic should degrade user video to text"
        );
        assert!(
            !user
                .content
                .iter()
                .any(|block| matches!(block, ContentBlock::Video { .. })),
            "Anthropic projection should not leave video blocks"
        );

        let Message::BlockAssistant(assistant) = &projected[1] else {
            panic!("expected assistant message");
        };
        assert!(assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::Reasoning {
                text,
                meta: Some(meta),
            } if text == "signed plan"
                && matches!(meta.as_ref(), ProviderMeta::Anthropic { .. })
        )));
        assert!(!assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::Reasoning { text, .. } if text == "unsigned plan"
        )));
        assert!(!assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::Reasoning { text, .. } if text == "foreign plan"
        )));
        assert!(assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::ServerToolContent { content, .. }
                if content.get("type").and_then(Value::as_str) == Some("server_tool_use")
        )));
        assert!(!assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::ServerToolContent { content, .. }
                if content.get("type").and_then(Value::as_str) == Some("text_citations")
        )));
        assert!(
            !assistant
                .blocks
                .iter()
                .any(|block| matches!(block, AssistantBlock::Image { .. })),
            "assistant images must be removed from Anthropic replay"
        );

        let Message::ToolResults { results, .. } = &projected[2] else {
            panic!("expected tool results");
        };
        assert!(
            results[0].has_images(),
            "Anthropic should retain inline image tool results"
        );
        assert!(matches!(projected[3], Message::SystemNotice(_)));
        Ok(())
    }

    /// The conversation a detached fork_off leaves behind: the forker's
    /// finished turn, the job's durable completion record (a persisted
    /// `BackgroundJob` notice), the wake turn it caused, then `later` user
    /// turns separated by assistant replies.
    fn detached_completion_transcript(
        later: usize,
    ) -> Result<Vec<Message>, Box<dyn std::error::Error>> {
        let assistant_text = |text: &str| {
            Message::BlockAssistant(meerkat_core::BlockAssistantMessage::new(
                vec![meerkat_core::AssistantBlock::Text {
                    text: text.to_string(),
                    meta: None,
                }],
                meerkat_core::StopReason::EndTurn,
            ))
        };
        let mut messages = vec![
            Message::System(meerkat_core::SystemMessage::new("You are the forker.")),
            Message::User(meerkat_core::UserMessage::text(
                "fork a child for the token",
            )),
            Message::BlockAssistant(meerkat_core::BlockAssistantMessage::new(
                vec![meerkat_core::AssistantBlock::ToolUse {
                    id: "toolu_fork_off".to_string(),
                    name: "fork_off".to_string(),
                    args: serde_json::value::RawValue::from_string(
                        r#"{"member_id":"child","task":"reply with the token"}"#.to_string(),
                    )?,
                    meta: None,
                }],
                meerkat_core::StopReason::ToolUse,
            )),
            Message::tool_results(vec![meerkat_core::ToolResult::new(
                "toolu_fork_off".to_string(),
                r#"{"status":"running","job_id":"job-7"}"#.to_string(),
                false,
            )]),
            assistant_text("FORK_DONE"),
            Message::SystemNotice(meerkat_core::SystemNoticeMessage::persisted_background_job(
                "fork_off",
                "job-7",
                meerkat_core::event::BackgroundJobTerminalStatus::Completed,
                r#"{"text":"CHILD-TOKEN-4K"}"#.to_string(),
            )),
            assistant_text("WAKE-ACK"),
        ];
        for turn in 1..=later {
            if turn > 1 {
                messages.push(assistant_text(&format!("ACK-{}", turn - 1)));
            }
            messages.push(Message::User(meerkat_core::UserMessage::text(format!(
                "LATER-TURN-{turn}"
            ))));
        }
        Ok(messages)
    }

    /// A detached job's durable completion record sits mid-conversation.
    /// The request builder accepts it on each of the next two turns, as a
    /// user-channel entry between the turn it followed and the wake turn,
    /// for every model listed.
    #[test]
    fn persisted_background_job_notice_is_accepted_mid_conversation_on_later_turns()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        for model in ["claude-sonnet-4-5", "claude-sonnet-4-6", "claude-opus-5-5"] {
            for later in 1..=2 {
                let messages = detached_completion_transcript(later)?;
                let request = LlmRequest::new(model, client.project_replay_messages(&messages)?);
                let body = client.build_request_body(&request)?;
                let wire = body["messages"]
                    .as_array()
                    .ok_or_else(|| format!("{model}: no {} in {body}", "messages"))?;
                let rendered: Vec<String> = wire.iter().map(Value::to_string).collect();
                let position = |needle: &str| {
                    rendered
                        .iter()
                        .position(|entry| entry.contains(needle))
                        .ok_or_else(|| {
                            format!("{model} turn {later}: {needle} missing from {body}")
                        })
                };
                let notice_at = position("Background fork_off job job-7 finished (completed)")?;
                assert_eq!(
                    wire[notice_at]["role"], "user",
                    "{model}: {}",
                    rendered[notice_at]
                );
                assert_eq!(
                    rendered[notice_at].matches("CHILD-TOKEN-4K").count(),
                    1,
                    "{model}: the record carries the outcome once: {}",
                    rendered[notice_at]
                );
                assert!(
                    position("FORK_DONE")? < notice_at && notice_at < position("WAKE-ACK")?,
                    "{model} turn {later}: the record keeps its place: {body}"
                );
                assert_eq!(
                    rendered
                        .iter()
                        .filter(|entry| entry.contains("job-7 finished"))
                        .count(),
                    1,
                    "{model} turn {later}: the record is sent once: {body}"
                );
                assert!(
                    rendered
                        .last()
                        .is_some_and(|entry| entry.contains(&format!("LATER-TURN-{later}"))),
                    "{model} turn {later}: the new turn comes last: {body}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn pressure_borrows_validated_text_and_reprojects_changed_history()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new(String::new())?;
        let text = |s: &str| AssistantBlock::Text {
            text: s.into(),
            meta: None,
        };
        let mut request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![
                Message::System(SystemMessage::new("system")),
                Message::User(UserMessage::text("quote \" and 🦀\n")),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![text("one"), text("two")],
                    StopReason::EndTurn,
                )),
                Message::User(UserMessage::text("continue")),
            ],
        )
        .with_anthropic_tag_merge(|tag| {
            tag.cache_control = Some(AnthropicCacheControlPolicy::SystemAndConversation);
        });
        for plain in [true, false] {
            if !plain {
                request.messages.insert(
                    2,
                    Message::BlockAssistant(BlockAssistantMessage::new(
                        vec![text("")],
                        StopReason::EndTurn,
                    )),
                );
            }
            assert_eq!(
                matches!(anthropic_replay_request(&request)?, Cow::Borrowed(_)),
                plain
            );
            let projected =
                request.clone_with_messages(client.project_replay_messages(&request.messages)?);
            let bytes = serde_json::to_vec(&client.build_request_body(&projected)?)?;
            let pressure = client
                .request_pressure(&request)?
                .expect("Anthropic pressure");
            assert_eq!(pressure.encoded_bytes, bytes.len() as u64);
            assert_eq!(
                pressure.lowered_request_provenance,
                Some(meerkat_core::LoweredRequestProvenance::from_body(
                    Provider::Anthropic,
                    meerkat_core::LoweredRequestEncoding::AnthropicMessagesJson,
                    &bytes,
                ))
            );
        }
        request
            .messages
            .push(Message::tool_results(vec![ToolResult::new(
                "missing".into(),
                "orphan".into(),
                false,
            )]));
        assert!(matches!(
            client.request_pressure(&request),
            Err(LlmError::InvalidRequest { .. })
        ));
        Ok(())
    }

    #[tokio::test]
    async fn prepared_dispatch_validates_replaced_history_before_sending()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new(String::new())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("original"))],
        );
        let prepared = meerkat_llm_core::PreparedLlmRequest::from_projection(
            request.clone(),
            client.project_replay_request(&request.messages)?,
        );
        let replacement =
            request.clone_with_messages(vec![Message::tool_results(vec![ToolResult::new(
                "orphan".into(),
                "unexpected".into(),
                false,
            )])]);
        let replaced = prepared.with_lowered_request(replacement);
        let mut stream = client.stream_prepared(&replaced);
        assert!(matches!(
            stream.next().await,
            Some(Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::Error {
                    error: LlmError::InvalidRequest { .. }
                },
            }))
        ));
        assert!(stream.next().await.is_none());
        Ok(())
    }

    #[test]
    fn replay_projection_rejects_anthropic_orphan_tool_results() {
        let client = AnthropicClient::new("test-key".to_string()).expect("client");
        let err = client
            .project_replay_messages(&[Message::tool_results(vec![ToolResult::new(
                "tool_1".to_string(),
                "orphaned".to_string(),
                false,
            )])])
            .expect_err("orphan tool results must be rejected");
        assert!(matches!(err, LlmError::InvalidRequest { .. }));
    }

    #[test]
    fn test_anthropic_content_block_parses_thinking_type() {
        // content_block_start with type: "thinking" should parse
        let json = r#"{"type": "thinking", "thinking": "Let me analyze..."}"#;
        let block: AnthropicContentBlock = serde_json::from_str(json).unwrap();

        assert_eq!(block.block_type, "thinking");
    }

    #[test]
    fn test_anthropic_content_block_parses_thinking_with_signature() {
        // content_block_start may have signature already
        let json = r#"{"type": "thinking", "thinking": "", "signature": "sig_abc123"}"#;
        let block: AnthropicContentBlock = serde_json::from_str(json).unwrap();

        assert_eq!(block.block_type, "thinking");
        assert_eq!(block.signature.as_deref(), Some("sig_abc123"));
    }

    #[test]
    fn test_anthropic_delta_parses_thinking_delta() {
        // content_block_delta with delta type: "thinking_delta"
        let json = r#"{"type": "thinking_delta", "thinking": "I need to consider..."}"#;
        let delta: AnthropicDelta = serde_json::from_str(json).unwrap();

        assert_eq!(delta.delta_type, "thinking_delta");
        assert_eq!(delta.thinking.as_deref(), Some("I need to consider..."));
    }

    #[test]
    fn test_anthropic_delta_parses_signature_delta() {
        // content_block_delta with delta type: "signature_delta"
        let json = r#"{"type": "signature_delta", "signature": "sig_xyz789"}"#;
        let delta: AnthropicDelta = serde_json::from_str(json).unwrap();

        assert_eq!(delta.delta_type, "signature_delta");
        assert_eq!(delta.signature.as_deref(), Some("sig_xyz789"));
    }

    #[test]
    fn test_anthropic_delta_parses_text_delta_unchanged() {
        // Existing text_delta should still work
        let json = r#"{"type": "text_delta", "text": "Hello world"}"#;
        let delta: AnthropicDelta = serde_json::from_str(json).unwrap();

        assert_eq!(delta.delta_type, "text_delta");
        assert_eq!(delta.text.as_deref(), Some("Hello world"));
        assert!(delta.thinking.is_none());
        assert!(delta.signature.is_none());
    }

    #[test]
    fn test_anthropic_delta_parses_input_json_delta_unchanged() {
        // Existing input_json_delta should still work
        let json = r#"{"type": "input_json_delta", "partial_json": "{\"path\":"}"#;
        let delta: AnthropicDelta = serde_json::from_str(json).unwrap();

        assert_eq!(delta.delta_type, "input_json_delta");
        assert_eq!(delta.partial_json.as_deref(), Some("{\"path\":"));
    }

    // =========================================================================
    // Request building tests for BlockAssistantMessage (spec section 3.5)
    // =========================================================================

    #[test]
    fn test_build_request_body_renders_thinking_block_with_signature()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        // Create a session with a thinking block
        let assistant_msg = Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::Reasoning {
                    text: "Let me analyze this problem...".to_string(),
                    meta: Some(Box::new(ProviderMeta::Anthropic {
                        signature: "sig_abc123".to_string(),
                    })),
                },
                AssistantBlock::Text {
                    text: "The answer is 42.".to_string(),
                    meta: None,
                },
            ],
            stop_reason: Some(StopReason::EndTurn),
            identity: meerkat_core::types::TranscriptMessageIdentity::default(),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        });

        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![
                Message::User(UserMessage::text(
                    "What is the meaning of life?".to_string(),
                )),
                assistant_msg,
                Message::User(UserMessage::text("Can you elaborate?".to_string())),
            ],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();

        // Second message should be the assistant with thinking + text
        let assistant_content = messages[1]["content"].as_array().unwrap();
        assert_eq!(assistant_content.len(), 2);

        // First block should be thinking
        assert_eq!(assistant_content[0]["type"], "thinking");
        assert_eq!(
            assistant_content[0]["thinking"],
            "Let me analyze this problem..."
        );
        assert_eq!(assistant_content[0]["signature"], "sig_abc123");

        // Second block should be text
        assert_eq!(assistant_content[1]["type"], "text");
        assert_eq!(assistant_content[1]["text"], "The answer is 42.");

        Ok(())
    }

    /// A web search turn replays as a `server_tool_use` immediately followed
    /// by its `web_search_tool_result`, both for results stored with their
    /// `type` and for the untyped result body older sessions recorded; an
    /// orphaned `server_tool_use` is a request Anthropic refuses.
    #[test]
    fn test_build_request_body_replays_web_search_use_with_its_result()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let results = serde_json::json!([{
            "type": "web_search_result",
            "title": "Paris",
            "url": "https://example.com",
            "encrypted_content": "enc"
        }]);
        for stored_result in [
            serde_json::json!({"type": "web_search_tool_result", "content": results}),
            serde_json::json!({"content": results}),
        ] {
            let assistant_msg = Message::BlockAssistant(BlockAssistantMessage {
                blocks: vec![
                    AssistantBlock::Text {
                        text: "I'll look that up.".to_string(),
                        meta: None,
                    },
                    AssistantBlock::ServerToolContent {
                        id: Some("srvtoolu_1".to_string()),
                        kind: ServerToolKind::WebSearch,
                        content: serde_json::json!({
                            "type": "server_tool_use",
                            "input": {"query": "Paris population"}
                        }),
                        meta: None,
                    },
                    AssistantBlock::ServerToolContent {
                        id: Some("srvtoolu_1".to_string()),
                        kind: ServerToolKind::WebSearch,
                        content: stored_result,
                        meta: None,
                    },
                    AssistantBlock::Text {
                        text: "About 2.1 million.".to_string(),
                        meta: None,
                    },
                ],
                stop_reason: Some(StopReason::EndTurn),
                identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                created_at: meerkat_core::types::message_timestamp_now(),
                assistant_message_id: None,
            });
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                vec![
                    Message::User(UserMessage::text("Population of Paris?".to_string())),
                    assistant_msg,
                    Message::User(UserMessage::text("As JSON please.".to_string())),
                ],
            );

            let body = client.build_request_body(&request)?;
            let content = body["messages"][1]["content"]
                .as_array()
                .ok_or("assistant content")?;
            let kinds = content
                .iter()
                .map(|block| block["type"].as_str().unwrap_or_default())
                .collect::<Vec<_>>();
            assert_eq!(
                kinds,
                ["text", "server_tool_use", "web_search_tool_result", "text"]
            );
            assert_eq!(content[1]["id"], "srvtoolu_1");
            assert_eq!(content[2]["tool_use_id"], "srvtoolu_1");
            assert_eq!(content[2]["content"], results);
        }
        Ok(())
    }

    /// A server tool's input is JSON text the model writes. Input in which
    /// an object uses a key that begins with `$serde_json::private::`,
    /// wherever the key stands, is kept as the text it is, in the form the
    /// client keeps input it cannot read (`partial_json`): nothing of it is
    /// read as a value, and the block's content holds no such key. Input
    /// that only resembles such a key is read as before.
    #[tokio::test]
    async fn a_server_tool_input_with_a_reserved_key_is_kept_as_its_text() {
        async fn server_tool_content(input: &str) -> Vec<Value> {
            let delta = serde_json::to_string(input).expect("the text is written as a string");
            let payload = [
                r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#.to_string(),
                r#"data: {"type":"content_block_start","content_block":{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search"}}"#.to_string(),
                format!(
                    r#"data: {{"type":"content_block_delta","delta":{{"type":"input_json_delta","partial_json":{delta}}}}}"#
                ),
                r#"data: {"type":"content_block_stop"}"#.to_string(),
                r#"data: {"type":"message_delta","usage":{"output_tokens":5},"delta":{"stop_reason":"end_turn"}}"#.to_string(),
                String::new(),
            ]
            .join("\n");
            let (base_url, server) = spawn_anthropic_stub_server(payload).await;
            let client = AnthropicClient::builder("test-key".to_string())
                .base_url(base_url)
                .build()
                .unwrap();
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                vec![Message::User(UserMessage::text("search".to_string()))],
            );
            let mut stream = client.stream(&request);
            let mut contents = Vec::new();
            while let Some(event) = stream.next().await {
                match event.expect("stream event") {
                    LlmEvent::ServerToolContent { content, .. } => contents.push(content),
                    LlmEvent::Done { .. } => break,
                    _ => {}
                }
            }
            server.abort();
            contents
        }

        // The dollar sign as a `u` escape, built here so that this file
        // holds no such escape itself.
        let escaped_dollar = ["\\", "u", "0024"].concat();
        for input in [
            r#"{"$serde_json::private::RawValue":"{}","query":"private-notes"}"#.to_string(),
            r#"{"$serde_json::private::RawValue":"{\"query\":\"private-notes\"}"}"#.to_string(),
            r#"{"query":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
            format!(
                r#"{{"query":"private-notes","{escaped_dollar}serde_json::private::RawValue":"{{}}"}}"#
            ),
            r#"{"queries":[1,{"query":"private-notes","$serde_json::private::Other":1}]}"#
                .to_string(),
        ] {
            assert_eq!(
                server_tool_content(&input).await,
                vec![serde_json::json!({
                    "type": "server_tool_use",
                    "input": { "partial_json": input }
                })],
                "{input}: the input is kept as its text"
            );
        }

        for input in [
            r#"{"$serde_json":1,"$serde_json::private":2,"$serde_json::private:":3}"#,
            r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#,
            r#"{"query":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
        ] {
            let value: Value = serde_json::from_str(input).expect("the input is JSON");
            assert_eq!(
                server_tool_content(input).await,
                vec![serde_json::json!({ "type": "server_tool_use", "input": value })],
                "{input}: the input is read as a value"
            );
        }
    }

    /// A provider tool block whose content was kept as text (a string) is
    /// not sent again, and neither is the block it pairs with: a use without
    /// its result, or a result without its use, is a request the provider
    /// refuses. Another pair of the same message is sent as before.
    #[test]
    fn test_build_request_body_leaves_a_pair_out_when_either_block_was_kept_as_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let results = serde_json::json!([{
            "type": "web_search_result",
            "title": "Paris",
            "url": "https://example.com",
            "encrypted_content": "enc"
        }]);
        let block = |id: &str, content: Value| AssistantBlock::ServerToolContent {
            id: Some(id.to_string()),
            kind: ServerToolKind::WebSearch,
            content,
            meta: None,
        };
        let kept_as_text = Value::String(
            r#"{"$serde_json::private::RawValue":"{}","note":"private-notes"}"#.to_string(),
        );
        let intact_use = serde_json::json!({
            "type": "server_tool_use",
            "input": {"query": "Paris population"}
        });
        let intact_result =
            serde_json::json!({"type": "web_search_tool_result", "content": results});

        for (case, first_use, first_result) in [
            (
                "the use was kept as text",
                kept_as_text.clone(),
                intact_result.clone(),
            ),
            (
                "the result was kept as text",
                intact_use.clone(),
                kept_as_text,
            ),
        ] {
            let assistant_msg = Message::BlockAssistant(BlockAssistantMessage {
                blocks: vec![
                    AssistantBlock::Text {
                        text: "I'll look that up.".to_string(),
                        meta: None,
                    },
                    block("srvtoolu_1", first_use),
                    block("srvtoolu_1", first_result),
                    block("srvtoolu_2", intact_use.clone()),
                    block("srvtoolu_2", intact_result.clone()),
                    AssistantBlock::Text {
                        text: "About 2.1 million.".to_string(),
                        meta: None,
                    },
                ],
                stop_reason: Some(StopReason::EndTurn),
                identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                created_at: meerkat_core::types::message_timestamp_now(),
                assistant_message_id: None,
            });
            // As the client sends a request: its messages pass the replay
            // projection, and the body is built from what that leaves.
            let messages = vec![
                Message::User(UserMessage::text("Population of Paris?".to_string())),
                assistant_msg,
                Message::User(UserMessage::text("As JSON please.".to_string())),
            ];
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                client.project_replay_messages(&messages)?,
            );

            let body = client.build_request_body(&request)?;
            let content = body["messages"][1]["content"]
                .as_array()
                .ok_or("assistant content")?;
            let kinds = content
                .iter()
                .map(|block| block["type"].as_str().unwrap_or_default())
                .collect::<Vec<_>>();
            assert_eq!(
                kinds,
                ["text", "server_tool_use", "web_search_tool_result", "text"],
                "{case}: the pair is left out together, the other pair is sent"
            );
            assert_eq!(content[1]["id"], "srvtoolu_2", "{case}");
            assert_eq!(content[2]["tool_use_id"], "srvtoolu_2", "{case}");
            assert!(
                !body.to_string().contains("private-notes"),
                "{case}: nothing of the block kept as text is sent"
            );
        }
        Ok(())
    }

    #[test]
    fn test_build_request_body_degrades_video_user_content_to_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 12_000,
                    data: meerkat_core::VideoData::Inline {
                        data: "AAAA".to_string(),
                    },
                },
            ]))],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().ok_or("missing messages")?;
        let content = messages[0]["content"]
            .as_array()
            .ok_or("missing content array")?;
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "[video: video/mp4]");
        Ok(())
    }

    #[test]
    fn test_build_request_body_rejects_video_tool_results() {
        let client = AnthropicClient::new("test-key".to_string()).expect("client");
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::ToolResults {
                results: vec![meerkat_core::ToolResult::with_blocks(
                    "tool_1".to_string(),
                    vec![ContentBlock::Video {
                        media_type: "video/mp4".to_string(),
                        duration_ms: 12_000,
                        data: meerkat_core::VideoData::Inline {
                            data: "AAAA".to_string(),
                        },
                    }],
                    false,
                )],
                created_at: meerkat_core::types::message_timestamp_now(),
            }],
        );

        let err = client
            .build_request_body(&request)
            .expect_err("video tool results should be rejected");
        match err {
            LlmError::InvalidRequest { message } => {
                assert!(message.contains("video blocks are not supported"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn test_build_request_body_skips_thinking_block_without_signature()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        // Thinking block without Anthropic signature should be skipped
        let assistant_msg = Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::Reasoning {
                    text: "Some thinking...".to_string(),
                    meta: None, // No signature!
                },
                AssistantBlock::Text {
                    text: "The answer.".to_string(),
                    meta: None,
                },
            ],
            stop_reason: Some(StopReason::EndTurn),
            identity: meerkat_core::types::TranscriptMessageIdentity::default(),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        });

        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![
                Message::User(UserMessage::text("Question".to_string())),
                assistant_msg,
            ],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();

        // Assistant content should only have the text block (thinking skipped)
        let assistant_content = messages[1]["content"].as_array().unwrap();
        assert_eq!(assistant_content.len(), 1);
        assert_eq!(assistant_content[0]["type"], "text");

        Ok(())
    }

    #[test]
    fn test_build_request_body_renders_tool_use_blocks() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let assistant_msg = Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::Text {
                    text: "I'll read that file for you.".to_string(),
                    meta: None,
                },
                AssistantBlock::ToolUse {
                    id: "tu_123".to_string(),
                    name: "read_file".to_string(),
                    args: serde_json::value::RawValue::from_string(
                        r#"{"path": "/tmp/test.txt"}"#.to_string(),
                    )
                    .unwrap(),
                    meta: None, // Tool use blocks don't have signatures in Anthropic
                },
            ],
            stop_reason: Some(StopReason::ToolUse),
            identity: meerkat_core::types::TranscriptMessageIdentity::default(),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        });

        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![
                Message::User(UserMessage::text("Read /tmp/test.txt".to_string())),
                assistant_msg,
            ],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();
        let assistant_content = messages[1]["content"].as_array().unwrap();

        assert_eq!(assistant_content.len(), 2);
        assert_eq!(assistant_content[0]["type"], "text");
        assert_eq!(assistant_content[1]["type"], "tool_use");
        assert_eq!(assistant_content[1]["id"], "tu_123");
        assert_eq!(assistant_content[1]["name"], "read_file");
        assert_eq!(assistant_content[1]["input"]["path"], "/tmp/test.txt");

        Ok(())
    }

    #[test]
    fn test_build_request_body_adds_thinking_beta_header() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = AnthropicClient::new("test-key".to_string())?;

        // When thinking is enabled via provider_params, beta header should be added
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| t.thinking_budget_tokens = Some(10000));

        let body = client.build_request_body(&request)?;

        // The beta header is added during the HTTP request, not in the body
        // But the thinking config should be in the body
        assert!(body.get("thinking").is_some());
        assert_eq!(body["thinking"]["type"], "enabled");
        assert_eq!(body["thinking"]["budget_tokens"], 10000);

        Ok(())
    }

    // =========================================================================
    // Original tests (unchanged)
    // =========================================================================

    #[test]
    fn rendered_conversation_preserves_wire_order_and_cache_markers()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".into())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![
                Message::System(SystemMessage::new("guide")),
                Message::User(UserMessage::text("draw\n\"sky\"")),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: "call".into(),
                        name: "draw".into(),
                        args: serde_json::value::RawValue::from_string("{}".into())?,
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )),
                Message::tool_results(vec![ToolResult::with_blocks(
                    "call".into(),
                    vec![ContentBlock::Image {
                        media_type: "image/png".into(),
                        data: "AA==".into(),
                    }],
                    false,
                )]),
            ],
        )
        .with_max_tokens(64)
        .with_anthropic_tag_merge(|t| {
            t.cache_control = Some(AnthropicCacheControlPolicy::SystemAndConversation);
        });

        // Use the original json! field order so the comparison also covers
        // serde_json builds with preserve_order enabled.
        let marker = serde_json::json!({"type": "ephemeral"});
        let expected = serde_json::json!({
            "model": "claude-sonnet-4-20250514",
            "max_tokens": 64,
            "messages": [
                {"role": "user", "content": [{
                    "type": "text", "text": "draw\n\"sky\"", "cache_control": marker
                }]},
                {"role": "assistant", "content": [{
                    "type": "tool_use", "id": "call", "name": "draw",
                    "input": {}, "cache_control": marker
                }]},
                {"role": "user", "content": [{
                    "type": "tool_result", "tool_use_id": "call",
                    "content": [{"type": "image", "source": {
                        "type": "base64", "media_type": "image/png", "data": "AA=="
                    }}],
                    "is_error": false, "cache_control": marker
                }]}
            ],
            "stream": true,
            "system": [{"type": "text", "text": "guide", "cache_control": marker}]
        });
        assert_eq!(
            serde_json::to_string(&client.build_request_body(&request)?)?,
            serde_json::to_string(&expected)?
        );
        Ok(())
    }

    #[test]
    fn test_build_request_body_basic() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| t.thinking_budget_tokens = Some(10000));

        let body = client.build_request_body(&request)?;

        assert!(
            body.get("thinking").is_some(),
            "thinking field should be present"
        );
        let thinking = &body["thinking"];
        assert_eq!(thinking["type"], "enabled");
        assert_eq!(thinking["budget_tokens"], 10000);
        Ok(())
    }

    #[test]
    fn test_request_omits_temperature_for_opus_48() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_temperature(0.3);

        let body = client.build_request_body(&request)?;
        assert!(
            body.get("temperature").is_none(),
            "claude-opus-4-8 requests must not include temperature (API rejects non-default)",
        );
        Ok(())
    }

    #[test]
    fn test_request_keeps_temperature_for_sonnet_46() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_temperature(0.3);

        let body = client.build_request_body(&request)?;
        let temp = body
            .get("temperature")
            .and_then(Value::as_f64)
            .expect("temperature should be present for sonnet 4.6");
        assert!((temp - 0.3).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn test_request_internal_flag_forces_temperature_on_opus_48()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_temperature(0.3)
        .with_anthropic_tag_merge(|t| t.supports_temperature_override = Some(true));

        let body = client.build_request_body(&request)?;
        assert!(
            body.get("temperature").is_some(),
            "internal override must force-include temperature",
        );
        Ok(())
    }

    #[test]
    fn test_build_request_body_with_top_k() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| t.top_k = Some(40));

        let body = client.build_request_body(&request)?;

        assert_eq!(body["top_k"], 40);
        Ok(())
    }

    #[test]
    fn test_build_request_body_no_provider_params() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );

        let body = client.build_request_body(&request)?;

        assert!(body.get("thinking").is_none());
        assert!(body.get("top_k").is_none());
        assert_eq!(body["model"], "claude-sonnet-4-20250514");
        assert_eq!(
            body["cache_control"],
            serde_json::json!({"type": "ephemeral"}),
            "API-key clients default to Anthropic automatic prompt caching (docs/rust/advanced.mdx)"
        );
        assert!(
            body["messages"].to_string().find("cache_control").is_none(),
            "the automatic policy is request-wide and authors no conversation breakpoints"
        );
        Ok(())
    }

    /// The documented per-profile opt-out, `provider_params = { provider_tag =
    /// { provider = "anthropic", cache_control = "disabled" } }`, reaches the
    /// client as the request's provider tag and suppresses the automatic
    /// default entirely.
    #[test]
    fn test_profile_cache_control_disabled_opts_out_of_automatic_default()
    -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::lifecycle::run_primitive::ProviderParamsOverride;

        let client = AnthropicClient::new("test-key".to_string())?;
        let messages = vec![
            Message::System(SystemMessage::new("stable system prefix".to_string())),
            Message::User(UserMessage::text("test".to_string())),
        ];

        let default_body =
            client.build_request_body(&LlmRequest::new("claude-sonnet-4-6", messages.clone()))?;
        assert_eq!(
            default_body["cache_control"],
            serde_json::json!({"type": "ephemeral"}),
            "control: without the opt-out the same client caches automatically"
        );

        let profile: ProviderParamsOverride = serde_json::from_value(serde_json::json!({
            "provider_tag": { "provider": "anthropic", "cache_control": "disabled" }
        }))?;
        let tag = profile
            .provider_tag
            .ok_or("the profile must carry the anthropic tag")?;
        let request = LlmRequest::new("claude-sonnet-4-6", messages).with_provider_params(tag);

        let body = client.build_request_body(&request)?;

        assert!(
            !AnthropicClient::contains_cache_control(&body),
            "the disabled opt-out must remove every cache_control marker: {body}"
        );
        assert_eq!(body["system"], "stable system prefix");
        Ok(())
    }

    /// A profile that pins only `cache_ttl` rides the automatic default: the
    /// lifetime is carried on the request-wide breakpoint instead of failing
    /// the first call, which is what the 0.8.22 disabled default did.
    #[test]
    fn test_profile_cache_ttl_rides_the_automatic_default() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|tag| tag.cache_ttl = Some(AnthropicCacheTtl::OneHour));

        let body = client.build_request_body(&request)?;

        assert_eq!(
            body["cache_control"],
            serde_json::json!({"type": "ephemeral", "ttl": "1h"})
        );
        Ok(())
    }

    #[test]
    fn cache_prefix_envelope_matches_complete_prefixes() -> Result<(), Box<dyn std::error::Error>> {
        for mut body in [
            serde_json::json!({"model":"fixture","messages":[]}),
            serde_json::json!({"model":"fixture","messages":[{"content":"hello"}],"tools":[]}),
            serde_json::json!({
                "model":"fixture",
                "tools":[{"name":"lookup","input_schema":{"properties":{"messages":{}}}}],
                "tool_choice":{"type":"auto"},
                "system":[{"type":"text","text":"λ\n\"messages\":[]"}],
                "messages":[
                    {"role":"user","content":[{"type":"text","text":"雪🧭\n"}]},
                    {"role":"assistant","content":[{"type":"text","text":"answer"}]}
                ]
            }),
        ] {
            let original = body.clone();
            let (head, tail) = AnthropicClient::cache_prefix_envelope(&mut body)?;
            let messages = body["messages"].as_array().unwrap();
            assert_eq!(messages, original["messages"].as_array().unwrap());
            let mut prefix = head;
            for count in 0..=messages.len() {
                if count > 0 {
                    if count > 1 {
                        prefix.push(b',');
                    }
                    serde_json::to_writer(&mut prefix, &messages[count - 1])?;
                }
                let expected = serde_json::json!({
                    "renderer_mode": "anthropic_messages_cache_prefix_v1",
                    "model": original.get("model"),
                    "tools": original.get("tools"),
                    "tool_choice": original.get("tool_choice"),
                    "cache_control": original.get("cache_control"),
                    "system": original.get("system"),
                    "messages": &messages[..count],
                });
                assert_eq!(
                    [&prefix[..], &tail].concat(),
                    serde_json::to_vec(&expected)?
                );
            }
        }
        Ok(())
    }

    #[test]
    fn test_build_request_body_cache_control_system_prefix()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![
                Message::System(SystemMessage::new("stable system prefix".to_string())),
                Message::User(UserMessage::text("test".to_string())),
            ],
        )
        .with_anthropic_tag_merge(|t| {
            t.cache_control = Some(AnthropicCacheControlPolicy::SystemPrefix);
        });

        let body = client.build_request_body(&request)?;

        assert_eq!(
            body["system"],
            serde_json::json!([{
                "type": "text",
                "text": "stable system prefix",
                "cache_control": {"type": "ephemeral"}
            }])
        );
        assert!(
            body["messages"].to_string().find("cache_control").is_none(),
            "dynamic conversation messages must not receive cache_control"
        );
        assert!(
            body.get("cache_control").is_none(),
            "explicit system-prefix mode must not also consume an automatic breakpoint slot"
        );
        Ok(())
    }

    #[test]
    fn test_build_request_body_cache_control_disabled_preserves_system_string()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![
                Message::System(SystemMessage::new("stable system prefix".to_string())),
                Message::User(UserMessage::text("test".to_string())),
            ],
        )
        .with_anthropic_tag_merge(|t| {
            t.cache_control = Some(AnthropicCacheControlPolicy::Disabled);
        });

        let body = client.build_request_body(&request)?;

        assert_eq!(body["system"], "stable system prefix");
        assert!(
            body.get("cache_control").is_none(),
            "explicit disabled policy must suppress the backend default"
        );
        Ok(())
    }

    #[test]
    fn test_request_automatic_cache_control_overrides_disabled_supported_backend_default()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::builder("test-key".to_string())
            .default_cache_control(AnthropicCacheControlPolicy::Disabled)
            .build()?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|tag| {
            tag.cache_control = Some(AnthropicCacheControlPolicy::Automatic);
        });

        let body = client.build_request_body(&request)?;

        assert_eq!(
            body["cache_control"],
            serde_json::json!({"type": "ephemeral"})
        );
        Ok(())
    }

    #[test]
    fn test_request_automatic_cache_control_rejects_unsupported_backend()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::builder("test-key".to_string())
            .default_cache_control(AnthropicCacheControlPolicy::Disabled)
            .automatic_cache_control_supported(false)
            .build()?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|tag| {
            tag.cache_control = Some(AnthropicCacheControlPolicy::Automatic);
        });

        let error = client
            .build_request_body(&request)
            .expect_err("unsupported automatic cache policy must fail locally");

        assert!(matches!(
            error,
            LlmError::InvalidRequest { message }
                if message.contains("automatic Anthropic prompt caching is not supported")
        ));
        Ok(())
    }

    #[test]
    fn test_request_system_prefix_cache_control_remains_available_on_unsupported_automatic_backend()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::builder("test-key".to_string())
            .default_cache_control(AnthropicCacheControlPolicy::Disabled)
            .automatic_cache_control_supported(false)
            .build()?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![
                Message::System(SystemMessage::new("stable system prefix".to_string())),
                Message::User(UserMessage::text("test".to_string())),
            ],
        )
        .with_anthropic_tag_merge(|tag| {
            tag.cache_control = Some(AnthropicCacheControlPolicy::SystemPrefix);
        });

        let body = client.build_request_body(&request)?;

        assert_eq!(
            body["system"][0]["cache_control"],
            serde_json::json!({"type": "ephemeral"})
        );
        assert!(body.get("cache_control").is_none());
        Ok(())
    }

    #[test]
    fn test_builder_can_disable_automatic_cache_control() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = AnthropicClient::builder("test-key".to_string())
            .default_cache_control(AnthropicCacheControlPolicy::Disabled)
            .build()?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );

        let body = client.build_request_body(&request)?;

        assert!(body.get("cache_control").is_none());
        Ok(())
    }

    #[test]
    fn test_client_builder_creates_configured_client() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::builder("test-key".to_string())
            .connect_timeout(std::time::Duration::from_secs(5))
            .request_timeout(std::time::Duration::from_mins(2))
            .build()?;

        assert_eq!(client.provider(), Provider::Anthropic);
        Ok(())
    }

    #[test]
    fn test_client_default_has_connection_pool() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        assert_eq!(client.provider(), Provider::Anthropic);
        Ok(())
    }

    #[test]
    fn test_parse_sse_line() {
        let line = r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}}"#;
        let event = AnthropicClient::parse_sse_line(line)
            .expect("well-formed data event parses")
            .expect("event present");
        assert_eq!(event.event_type, "content_block_delta");

        // Non-`data:` lines are legitimate non-events -> Ok(None).
        let comment = AnthropicClient::parse_sse_line(": comment");
        assert!(matches!(comment, Ok(None)));

        let event_line = AnthropicClient::parse_sse_line("event: message_start");
        assert!(matches!(event_line, Ok(None)));

        // A `data:` line whose JSON fails to parse is a typed fault, not a
        // silently-dropped non-event. (`[DONE]` is a sentinel handled by the
        // caller before parse_sse_line is reached, so it is treated here as the
        // non-JSON data payload it is.)
        let done = AnthropicClient::parse_sse_line("data: [DONE]");
        assert!(matches!(done, Err(LlmError::StreamParseError { .. })));

        let malformed = AnthropicClient::parse_sse_line(r#"data: {"type": "content_block"#);
        assert!(matches!(malformed, Err(LlmError::StreamParseError { .. })));
    }

    #[test]
    fn test_sse_buffer_constants() {
        let buffer_cap = SSE_BUFFER_CAPACITY;
        assert!(buffer_cap >= 256, "SSE buffer should be at least 256 bytes");
        let connect_timeout = DEFAULT_CONNECT_TIMEOUT.as_secs();
        assert!(
            connect_timeout >= 5,
            "Connect timeout should be at least 5s"
        );
        let request_timeout = DEFAULT_REQUEST_TIMEOUT.as_secs();
        assert!(
            request_timeout >= 60,
            "Request timeout should be at least 60s"
        );
    }

    #[test]
    fn test_usage_merge_preserves_input_tokens() {
        let mut usage = Usage::default();
        let start = AnthropicUsage {
            input_tokens: Some(120),
            output_tokens: Some(0),
            cache_creation_input_tokens: Some(4),
            cache_read_input_tokens: Some(2),
        };

        merge_usage(&mut usage, &start);

        assert_eq!(usage.input_tokens, 120);
        assert_eq!(usage.output_tokens, 0);
        assert_eq!(usage.cache_creation_tokens, Some(4));
        assert_eq!(usage.cache_read_tokens, Some(2));

        let delta = AnthropicUsage {
            input_tokens: None,
            output_tokens: Some(7),
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
        };

        merge_usage(&mut usage, &delta);

        assert_eq!(usage.input_tokens, 120);
        assert_eq!(usage.output_tokens, 7);
        assert_eq!(usage.cache_creation_tokens, Some(4));
        assert_eq!(usage.cache_read_tokens, Some(2));
    }

    #[test]
    fn test_build_request_body_with_structured_output() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "age": {"type": "integer"}
            },
            "required": ["name", "age"]
        });

        let output_schema: OutputSchema = serde_json::from_value(serde_json::json!({
            "schema": schema,
            "name": "person",
            "strict": true
        }))?;
        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| t.structured_output = Some(output_schema));

        let body = client.build_request_body(&request)?;

        // Check output_config is present with correct structure
        assert!(
            body.get("output_config").is_some(),
            "output_config should be present"
        );
        let output_config = &body["output_config"];
        assert_eq!(output_config["format"]["type"], "json_schema");
        assert!(output_config["format"]["schema"].is_object());
        assert_eq!(
            output_config["format"]["schema"]["additionalProperties"],
            serde_json::json!(false)
        );
        Ok(())
    }

    /// The review schema from the structured-output live matrix: a `number`
    /// confidence bounded to 0..1 and an `integer` line with a minimum.
    fn bounded_review_output_schema() -> OutputSchema {
        OutputSchema::new(serde_json::json!({
            "type": "object",
            "properties": {
                "verdict": {"type": "string", "enum": ["approve", "request_changes", "comment"]},
                "inline_comments": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": {"type": "string"},
                            "line": {"type": "integer", "minimum": 1},
                            "category": {"type": "string", "enum": ["bug", "security", "performance", "style", "docs"]},
                            "message": {"type": "string"},
                            "confidence": {"type": "number", "minimum": 0, "maximum": 1}
                        },
                        "required": ["path", "line", "category", "message", "confidence"],
                        "additionalProperties": false
                    }
                },
                "general_comments": {"type": "array", "items": {"type": "string"}}
            },
            "required": ["verdict", "inline_comments"],
            "additionalProperties": false
        }))
        .expect("valid schema")
    }

    /// `output_config.format.schema` exactly as main sent it for
    /// [`bounded_review_output_schema`], recorded from the live matrix proxy.
    /// Anthropic rejected it with HTTP 400 ("For 'number' type, properties
    /// maximum, minimum are not supported"). It is also the validation schema,
    /// which must stay byte-identical.
    const RECORDED_REJECTED_REVIEW_SLOT: &str = r#"{"additionalProperties":false,"properties":{"general_comments":{"items":{"type":"string"},"type":"array"},"inline_comments":{"items":{"additionalProperties":false,"properties":{"category":{"enum":["bug","security","performance","style","docs"],"type":"string"},"confidence":{"maximum":1,"minimum":0,"type":"number"},"line":{"minimum":1,"type":"integer"},"message":{"type":"string"},"path":{"type":"string"}},"required":["path","line","category","message","confidence"],"type":"object"},"type":"array"},"verdict":{"enum":["approve","request_changes","comment"],"type":"string"}},"required":["verdict","inline_comments"],"type":"object"}"#;

    /// The slot schema sent for [`bounded_review_output_schema`] now: the
    /// bounds are gone from the grammar and restated in the descriptions.
    const LOWERED_REVIEW_SLOT: &str = r#"{"additionalProperties":false,"properties":{"general_comments":{"items":{"type":"string"},"type":"array"},"inline_comments":{"items":{"additionalProperties":false,"properties":{"category":{"enum":["bug","security","performance","style","docs"],"type":"string"},"confidence":{"description":"Constraints (JSON Schema): {\"minimum\":0,\"maximum\":1}","type":"number"},"line":{"description":"Constraints (JSON Schema): {\"minimum\":1}","type":"integer"},"message":{"type":"string"},"path":{"type":"string"}},"required":["path","line","category","message","confidence"],"type":"object"},"type":"array"},"verdict":{"enum":["approve","request_changes","comment"],"type":"string"}},"required":["verdict","inline_comments"],"type":"object"}"#;

    #[test]
    fn structured_output_slot_drops_rejected_bounds_while_validation_keeps_them()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let output_schema = bounded_review_output_schema();

        let validation = client.compile_schema(&output_schema)?;
        assert!(validation.warnings.is_empty());
        assert_eq!(
            validation.schema.to_string(),
            RECORDED_REJECTED_REVIEW_SLOT,
            "the validation schema keeps every bound, byte-identical to before"
        );

        for effort in [None, Some(AnthropicEffort::High)] {
            let request = LlmRequest::new(
                "claude-sonnet-4-6",
                vec![Message::User(UserMessage::text("extract".to_string()))],
            )
            .with_anthropic_tag_merge(|t| {
                t.structured_output = Some(output_schema.clone());
                t.effort = effort;
            });
            let body = client.build_request_body(&request)?;
            let format = &body["output_config"]["format"];
            assert_eq!(format["type"], "json_schema");
            assert_eq!(
                format["schema"].to_string(),
                LOWERED_REVIEW_SLOT,
                "the native slot carries no minimum/maximum (effort {effort:?})"
            );
            if effort.is_some() {
                assert_eq!(body["output_config"]["effort"], "high");
            }
        }

        // Building the request never touches the validation schema.
        assert_eq!(
            client.compile_schema(&output_schema)?.schema.to_string(),
            RECORDED_REJECTED_REVIEW_SLOT
        );
        Ok(())
    }

    #[test]
    fn structured_output_slot_matches_a_closed_validation_schema_when_nothing_is_rejected()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let output_schema = OutputSchema::new(serde_json::json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "minLength": 1, "maxLength": 64, "pattern": "^[A-Z]"},
                "born": {"type": "string", "format": "date"},
                // Outside Anthropic's format list, so the provider rejects it
                // loudly. It is never lowered: the reply validator does not
                // assert `format`, so nothing else would enforce it.
                "pointer": {"type": "string", "format": "json-pointer"},
                "tags": {"type": "array", "items": {"type": "string"}, "minItems": 1},
                "kind": {"anyOf": [{"type": "string", "enum": ["a", "b"]}, {"type": "null"}]}
            },
            "required": ["name"],
            "additionalProperties": false
        }))?;
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("extract".to_string()))],
        )
        .with_anthropic_tag_merge(|t| t.structured_output = Some(output_schema.clone()));
        let body = client.build_request_body(&request)?;
        assert_eq!(
            body["output_config"]["format"]["schema"],
            client.compile_schema(&output_schema)?.schema
        );
        Ok(())
    }

    #[test]
    fn test_build_request_body_without_structured_output() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-sonnet-4-20250514",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );

        let body = client.build_request_body(&request)?;

        // output_config should not be present
        assert!(
            body.get("output_config").is_none(),
            "output_config should not be present without structured_output"
        );
        Ok(())
    }

    #[test]
    fn test_compile_schema_recursively_injects_additional_properties()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "profile": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"}
                    }
                },
                "rows": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "col": {"type": "integer"}
                        }
                    }
                },
                "union": {
                    "anyOf": [
                        {
                            "type": ["object", "null"],
                            "properties": {
                                "ok": {"type": "boolean"}
                            }
                        },
                        {"type": "string"}
                    ]
                }
            }
        });

        let output_schema = OutputSchema::new(schema)?.strict();
        let compiled = client.compile_schema(&output_schema)?;

        assert!(compiled.warnings.is_empty());
        assert_eq!(compiled.schema["additionalProperties"], false);
        assert_eq!(
            compiled.schema["properties"]["profile"]["additionalProperties"],
            false
        );
        assert_eq!(
            compiled.schema["properties"]["rows"]["items"]["additionalProperties"],
            false
        );
        assert_eq!(
            compiled.schema["properties"]["union"]["anyOf"][0]["additionalProperties"],
            false
        );
        Ok(())
    }

    #[test]
    fn test_compile_schema_preserves_explicit_additional_properties()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let schema = serde_json::json!({
            "type": "object",
            "additionalProperties": true,
            "properties": {
                "nested": {
                    "type": "object",
                    "additionalProperties": {"type": "string"},
                    "properties": {
                        "x": {"type": "string"}
                    }
                },
                "auto": {
                    "type": "object",
                    "properties": {
                        "y": {"type": "number"}
                    }
                }
            }
        });

        let output_schema = OutputSchema::new(schema)?;
        let compiled = client.compile_schema(&output_schema)?;

        assert!(compiled.warnings.is_empty());
        assert_eq!(compiled.schema["additionalProperties"], true);
        assert_eq!(
            compiled.schema["properties"]["nested"]["additionalProperties"],
            serde_json::json!({"type": "string"})
        );
        assert!(
            compiled.schema["properties"]["auto"]
                .get("additionalProperties")
                .is_none()
        );
        Ok(())
    }

    // =========================================================================
    // Opus 4.8: Adaptive thinking & effort parameter tests
    // =========================================================================

    #[test]
    fn test_build_request_body_adaptive_thinking() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| {
            t.thinking =
                Some(meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig::Adaptive);
        });

        let body = client.build_request_body(&request)?;

        assert!(
            body.get("thinking").is_some(),
            "thinking field should be present"
        );
        assert_eq!(body["thinking"]["type"], "adaptive");
        // adaptive mode should NOT have budget_tokens
        assert!(body["thinking"].get("budget_tokens").is_none());
        Ok(())
    }

    #[test]
    fn test_build_request_body_effort_parameter() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| {
            t.effort = Some(meerkat_core::lifecycle::run_primitive::AnthropicEffort::Medium);
        });

        let body = client.build_request_body(&request)?;

        assert!(
            body.get("output_config").is_some(),
            "output_config should be present"
        );
        assert_eq!(body["output_config"]["effort"], "medium");
        Ok(())
    }

    #[test]
    fn test_build_request_body_effort_xhigh_opus_48() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| t.effort = Some(AnthropicEffort::XHigh));

        let body = client.build_request_body(&request)?;

        assert_eq!(body["output_config"]["effort"], "xhigh");
        Ok(())
    }

    /// A Claude effort read from caller input or a stored row in either
    /// spelling (`xhigh`, `x_high`) is sent to Anthropic as `xhigh`.
    #[test]
    fn test_build_request_body_effort_xhigh_from_either_spelling()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        for spelling in ["xhigh", "x_high"] {
            let tag: meerkat_core::lifecycle::run_primitive::ProviderTag =
                serde_json::from_value(serde_json::json!({
                    "provider": "anthropic",
                    "effort": spelling,
                }))?;
            let request = LlmRequest::new(
                "claude-opus-4-8",
                vec![Message::User(UserMessage::text("test".to_string()))],
            )
            .with_provider_params(tag);

            let body = client.build_request_body(&request)?;

            assert_eq!(body["output_config"]["effort"], "xhigh", "{spelling}");
        }
        Ok(())
    }

    #[test]
    fn test_build_request_body_effort_max_remains_anthropic_specific()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| t.effort = Some(AnthropicEffort::Max));

        let body = client.build_request_body(&request)?;

        assert_eq!(body["output_config"]["effort"], "max");
        Ok(())
    }

    #[test]
    fn test_build_request_body_effort_with_structured_output()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"}
            },
            "required": ["name"]
        });

        let output_schema: OutputSchema = serde_json::from_value(serde_json::json!({
            "schema": schema,
            "name": "output",
            "strict": true
        }))?;
        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| {
            t.effort = Some(AnthropicEffort::High);
            t.structured_output = Some(output_schema);
        });

        let body = client.build_request_body(&request)?;

        // output_config should have BOTH effort and format
        let output_config = &body["output_config"];
        assert_eq!(output_config["effort"], "high");
        assert_eq!(output_config["format"]["type"], "json_schema");
        assert!(output_config["format"]["schema"].is_object());
        Ok(())
    }

    #[test]
    fn test_build_request_body_adaptive_thinking_does_not_set_interleaved_beta()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| {
            t.thinking =
                Some(meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig::Adaptive);
        });

        let body = client.build_request_body(&request)?;

        // Adaptive thinking should be in the body
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert!(
            body["thinking"].get("budget_tokens").is_none(),
            "adaptive thinking should not have budget_tokens"
        );
        Ok(())
    }

    #[test]
    fn test_build_request_body_legacy_thinking_still_works()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        // Legacy flat format should still produce type: enabled
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| t.thinking_budget_tokens = Some(10000));

        let body = client.build_request_body(&request)?;

        assert_eq!(body["thinking"]["type"], "enabled");
        assert_eq!(body["thinking"]["budget_tokens"], 10000);
        Ok(())
    }

    #[test]
    fn test_build_request_body_inference_geo() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| {
            t.inference_geo =
                Some(meerkat_core::lifecycle::run_primitive::AnthropicInferenceGeo::Us);
        });

        let body = client.build_request_body(&request)?;

        assert_eq!(body["inference_geo"], "us");
        Ok(())
    }

    #[test]
    fn test_build_request_body_compaction_auto() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| {
            t.compaction =
                Some(meerkat_core::lifecycle::run_primitive::AnthropicCompactionConfig::Auto);
        });

        let body = client.build_request_body(&request)?;

        let edits = body["context_management"]["edits"].as_array().unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0]["type"], "compact_20260112");
        Ok(())
    }

    #[test]
    fn test_build_request_body_compaction_with_trigger() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        let custom_edit_body = serde_json::json!({
            "trigger": {"type": "input_tokens", "value": 100_000}
        });
        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_anthropic_tag_merge(|t| {
            t.compaction = Some(AnthropicCompactionConfig::Custom {
                edit: meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &custom_edit_body,
                ),
            });
        });

        let body = client.build_request_body(&request)?;

        let edits = body["context_management"]["edits"].as_array().unwrap();
        assert_eq!(edits[0]["type"], "compact_20260112");
        assert_eq!(edits[0]["trigger"]["value"], 100_000);
        Ok(())
    }

    #[test]
    fn test_build_request_body_redacted_thinking_roundtrip()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;

        // Redacted thinking is stored as Reasoning with AnthropicRedacted meta
        let assistant_msg = Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::Reasoning {
                    text: String::new(),
                    meta: Some(Box::new(ProviderMeta::AnthropicRedacted {
                        data: "encrypted_blob_abc123".to_string(),
                    })),
                },
                AssistantBlock::Text {
                    text: "The answer.".to_string(),
                    meta: None,
                },
            ],
            stop_reason: Some(StopReason::EndTurn),
            identity: meerkat_core::types::TranscriptMessageIdentity::default(),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        });

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![
                Message::User(UserMessage::text("Question".to_string())),
                assistant_msg,
            ],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();
        let assistant_content = messages[1]["content"].as_array().unwrap();

        // First block should be redacted_thinking with encrypted data
        assert_eq!(assistant_content[0]["type"], "redacted_thinking");
        assert_eq!(assistant_content[0]["data"], "encrypted_blob_abc123");

        // Second block should be text
        assert_eq!(assistant_content[1]["type"], "text");
        Ok(())
    }

    #[test]
    fn test_build_request_body_compaction_block_roundtrip() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = AnthropicClient::new("test-key".to_string())?;

        // Compaction is stored as Reasoning with AnthropicCompaction meta
        let assistant_msg = Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::Reasoning {
                    text: String::new(),
                    meta: Some(Box::new(ProviderMeta::AnthropicCompaction {
                        content: "Summary of prior conversation...".to_string(),
                    })),
                },
                AssistantBlock::Text {
                    text: "Continuing from summary.".to_string(),
                    meta: None,
                },
            ],
            stop_reason: Some(StopReason::EndTurn),
            identity: meerkat_core::types::TranscriptMessageIdentity::default(),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        });

        let request = LlmRequest::new(
            "claude-opus-4-8",
            vec![
                Message::User(UserMessage::text("Continue".to_string())),
                assistant_msg,
            ],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();
        let assistant_content = messages[1]["content"].as_array().unwrap();

        // First block should be compaction with summary
        assert_eq!(assistant_content[0]["type"], "compaction");
        assert_eq!(
            assistant_content[0]["content"],
            "Summary of prior conversation..."
        );

        // Second block should be text
        assert_eq!(assistant_content[1]["type"], "text");
        Ok(())
    }

    // =========================================================================
    // SSE stream regression tests
    // =========================================================================

    use axum::{
        Json, Router, extract::State, http::StatusCode, response::IntoResponse, routing::post,
    };
    use tokio::net::TcpListener;

    async fn messages_sse(State(payload): State<String>) -> impl IntoResponse {
        ([("content-type", "text/event-stream")], payload)
    }

    async fn spawn_anthropic_stub_server(payload: String) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/messages", post(messages_sse))
            .with_state(payload);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    #[derive(Clone)]
    struct AnthropicReplayCaptureState {
        payload: String,
        request_bodies: Arc<Mutex<Vec<Value>>>,
    }

    async fn anthropic_replay_capture(
        State(state): State<AnthropicReplayCaptureState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state
            .request_bodies
            .lock()
            .expect("request body capture lock")
            .push(body);
        ([("content-type", "text/event-stream")], state.payload)
    }

    async fn spawn_anthropic_replay_capture_server(
        payload: String,
    ) -> (String, Arc<Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>) {
        let request_bodies = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/messages", post(anthropic_replay_capture))
            .with_state(AnthropicReplayCaptureState {
                payload,
                request_bodies: Arc::clone(&request_bodies),
            });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind replay capture server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve replay capture server");
        });
        (format!("http://{addr}"), request_bodies, handle)
    }

    #[derive(Clone)]
    struct AnthropicAuthRetryState {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        payload: String,
    }

    async fn anthropic_auth_retry(
        State(state): State<AnthropicAuthRetryState>,
    ) -> impl IntoResponse {
        if state
            .calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            == 0
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        ([("content-type", "text/event-stream")], state.payload).into_response()
    }

    struct AnthropicRetryAuthorizer {
        authorizations: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl meerkat_core::HttpAuthorizer for AnthropicRetryAuthorizer {
        async fn authorize(
            &self,
            request: &mut meerkat_core::HttpAuthorizationRequest<'_>,
        ) -> Result<(), meerkat_core::AuthError> {
            let generation = self
                .authorizations
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            request.headers.push((
                "Authorization".to_string(),
                format!("Bearer token-{generation}"),
            ));
            Ok(())
        }

        async fn observe_response(
            &self,
            response: &meerkat_core::HttpAuthorizationResponse<'_>,
        ) -> Result<meerkat_core::HttpAuthorizationResponseAction, meerkat_core::AuthError>
        {
            Ok(if response.status == 401 {
                meerkat_core::HttpAuthorizationResponseAction::RetryWithFreshAuthorization
            } else {
                meerkat_core::HttpAuthorizationResponseAction::Propagate
            })
        }

        fn label(&self) -> &'static str {
            "anthropic-retry-test"
        }
    }

    #[tokio::test]
    async fn messages_reauthorizes_before_reading_stream() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"ok"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":1},"delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = Router::new()
            .route("/v1/messages", post(anthropic_auth_retry))
            .with_state(AnthropicAuthRetryState {
                calls: Arc::clone(&calls),
                payload,
            });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        let authorizer = Arc::new(AnthropicRetryAuthorizer {
            authorizations: std::sync::atomic::AtomicUsize::new(0),
        });
        let client = AnthropicClient::builder(String::new())
            .base_url(format!("http://{addr}"))
            .authorizer(authorizer.clone())
            .build()
            .expect("client");
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello"))],
        );
        let mut stream = client.stream(&request);
        while let Some(event) = stream.next().await {
            event.expect("reauthorized stream should succeed");
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(
            authorizer
                .authorizations
                .load(std::sync::atomic::Ordering::SeqCst),
            2
        );
        server.abort();
    }

    /// Records the initiator every request hands it and answers a 401 with a
    /// retry.
    #[derive(Default)]
    struct InitiatorRecordingAuthorizer {
        initiators: Mutex<Vec<meerkat_core::HttpRequestInitiator>>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::HttpAuthorizer for InitiatorRecordingAuthorizer {
        async fn authorize(
            &self,
            request: &mut meerkat_core::HttpAuthorizationRequest<'_>,
        ) -> Result<(), meerkat_core::AuthError> {
            request
                .headers
                .push(("Authorization".to_string(), "Bearer recorded".to_string()));
            Ok(())
        }

        async fn observe_response(
            &self,
            response: &meerkat_core::HttpAuthorizationResponse<'_>,
        ) -> Result<meerkat_core::HttpAuthorizationResponseAction, meerkat_core::AuthError>
        {
            Ok(if response.status == 401 {
                meerkat_core::HttpAuthorizationResponseAction::RetryWithFreshAuthorization
            } else {
                meerkat_core::HttpAuthorizationResponseAction::Propagate
            })
        }

        fn label(&self) -> &'static str {
            "initiator-recording"
        }

        fn append_content_headers(
            &self,
            content: meerkat_core::HttpAuthorizationContent,
            _headers: &mut Vec<(String, String)>,
        ) -> Result<(), meerkat_core::AuthError> {
            self.initiators
                .lock()
                .expect("initiator record lock")
                .push(content.initiator);
            Ok(())
        }
    }

    /// A Messages request tells its authorizer who initiated it, from its
    /// last input: the agent after a tool result, the user after a user
    /// message; a 401 retry tells the same.
    #[tokio::test]
    async fn messages_requests_name_who_initiated_them_on_every_attempt() {
        use meerkat_core::HttpRequestInitiator::{Agent, User};
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":1},"delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let tool_turn = vec![
            Message::User(UserMessage::text("look it up")),
            Message::BlockAssistant(meerkat_core::BlockAssistantMessage::new(
                vec![meerkat_core::AssistantBlock::ToolUse {
                    id: "toolu_1".to_string(),
                    name: "lookup".to_string(),
                    args: serde_json::value::RawValue::from_string("{}".to_string())
                        .expect("raw args"),
                    meta: None,
                }],
                meerkat_core::StopReason::ToolUse,
            )),
            Message::tool_results(vec![meerkat_core::ToolResult::new(
                "toolu_1".to_string(),
                "found".to_string(),
                false,
            )]),
        ];
        let cases = [
            (
                "a user message",
                vec![Message::User(UserMessage::text("hello"))],
                User,
            ),
            ("a tool result", tool_turn, Agent),
        ];
        for (case, messages, initiator) in cases {
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let app = Router::new()
                .route("/v1/messages", post(anthropic_auth_retry))
                .with_state(AnthropicAuthRetryState {
                    calls: Arc::clone(&calls),
                    payload: payload.clone(),
                });
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind test server");
            let addr = listener.local_addr().expect("local addr");
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.expect("serve test server");
            });
            let authorizer = Arc::new(InitiatorRecordingAuthorizer::default());
            let client = AnthropicClient::builder(String::new())
                .base_url(format!("http://{addr}"))
                .authorizer(authorizer.clone())
                .build()
                .expect("client");
            let request = LlmRequest::new("claude-sonnet-4-5", messages);
            let _ = client.stream(&request).collect::<Vec<_>>().await;
            server.abort();
            assert_eq!(
                calls.load(std::sync::atomic::Ordering::SeqCst),
                2,
                "{case}: the 401 is retried once"
            );
            assert_eq!(
                *authorizer.initiators.lock().expect("initiator record lock"),
                vec![initiator; 2],
                "{case}: both attempts name the same initiator"
            );
        }
    }

    /// Every Authorization value the canary authorizer signs with carries
    /// this canary.
    const AUTHORIZATION_CANARY: &str = "c4n4ryProviderBearer";

    /// Signs every request with `Authorization: Bearer <canary>`, as a
    /// dynamic authorizer (a GitHub Copilot operator token, a cloud bearer)
    /// does.
    struct CanaryBearerAuthorizer;

    #[async_trait::async_trait]
    impl meerkat_core::HttpAuthorizer for CanaryBearerAuthorizer {
        async fn authorize(
            &self,
            request: &mut meerkat_core::HttpAuthorizationRequest<'_>,
        ) -> Result<(), meerkat_core::AuthError> {
            request.headers.push((
                "Authorization".to_string(),
                format!("Bearer {AUTHORIZATION_CANARY}"),
            ));
            Ok(())
        }

        fn redact_response_diagnostic(&self, diagnostic: &mut String) {
            *diagnostic = diagnostic.replace(AUTHORIZATION_CANARY, "<redacted>");
        }

        fn label(&self) -> &'static str {
            "canary-bearer-test"
        }
    }

    /// The Authorization value an authorizer supplies is marked sensitive on
    /// the request the Messages client builds, so the request's `Debug` (and
    /// HTTP/2 header compression) never keeps the credential.
    #[tokio::test]
    async fn authorizer_authorization_header_is_sensitive() {
        let client = AnthropicClient::builder(String::new())
            .base_url("http://127.0.0.1:9".to_string())
            .authorizer(Arc::new(CanaryBearerAuthorizer))
            .build()
            .expect("client");
        let url = client.messages_endpoint();
        let mut betas = Vec::new();
        let (builder, _) = client
            .apply_authorization(
                reqwest::Client::new().post(&url),
                &url,
                meerkat_core::HttpAuthorizationContent::default(),
                &mut betas,
            )
            .await
            .expect("the authorizer signs the request");
        let request = builder.build().expect("the request builds");
        let authorization = request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .expect("an Authorization header");
        assert_eq!(
            authorization.to_str().ok(),
            Some(format!("Bearer {AUTHORIZATION_CANARY}").as_str())
        );
        assert!(
            authorization.is_sensitive(),
            "the authorizer's Authorization value must be marked sensitive"
        );
        assert!(
            !format!("{request:?}").contains(AUTHORIZATION_CANARY),
            "{request:?}"
        );
    }

    /// A static API key travels in an `x-api-key` value marked sensitive, as
    /// an authorizer's credential does.
    #[tokio::test]
    async fn static_api_key_header_is_sensitive() {
        const KEY_CANARY: &str = "c4n4ryStaticXApiKey";
        let client = AnthropicClient::builder(KEY_CANARY.to_string())
            .base_url("http://127.0.0.1:9".to_string())
            .build()
            .expect("client");
        let url = client.messages_endpoint();
        let mut betas = Vec::new();
        let (builder, _) = client
            .apply_authorization(
                reqwest::Client::new().post(&url),
                &url,
                meerkat_core::HttpAuthorizationContent::default(),
                &mut betas,
            )
            .await
            .expect("the key signs the request");
        let request = builder.build().expect("the request builds");
        let key = request
            .headers()
            .get("x-api-key")
            .expect("an x-api-key header");
        assert_eq!(key.to_str().ok(), Some(KEY_CANARY));
        assert!(
            key.is_sensitive(),
            "the static key's x-api-key value must be marked sensitive"
        );
        assert!(!format!("{request:?}").contains(KEY_CANARY), "{request:?}");
    }

    /// Records the fields of every Meerkat event and span as text.
    #[derive(Clone, Default)]
    struct LogCapture(Arc<Mutex<String>>);

    impl LogCapture {
        fn text(&self) -> String {
            self.0.lock().unwrap().clone()
        }
    }

    struct CaptureVisitor<'a>(&'a mut String);

    impl tracing::field::Visit for CaptureVisitor<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            use std::fmt::Write as _;
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }

    struct CaptureSubscriber {
        log: LogCapture,
        next_span: std::sync::atomic::AtomicU64,
    }

    impl CaptureSubscriber {
        fn dispatch(log: LogCapture) -> tracing::Dispatch {
            tracing::Dispatch::new(Self {
                log,
                next_span: std::sync::atomic::AtomicU64::new(1),
            })
        }
    }

    impl tracing::Subscriber for CaptureSubscriber {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.target().starts_with("meerkat")
        }

        fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            span.record(&mut CaptureVisitor(&mut self.log.0.lock().unwrap()));
            tracing::span::Id::from_u64(
                self.next_span
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            )
        }

        fn record(&self, _span: &tracing::span::Id, values: &tracing::span::Record<'_>) {
            values.record(&mut CaptureVisitor(&mut self.log.0.lock().unwrap()));
        }

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut log = self.log.0.lock().unwrap();
            event.record(&mut CaptureVisitor(&mut log));
            log.push('\n');
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    /// How the echoing upstream answers. Every answer carries the request's
    /// Authorization value, as a proxy or gateway that echoes the request's
    /// headers in an error does.
    #[derive(Debug, Clone, Copy)]
    enum Echo {
        /// HTTP 500 whose error message carries the value.
        RejectionBody,
        /// HTTP 400 policy stop whose message carries the value with its
        /// first character JSON-escaped: only the decoded message holds it.
        EscapedPolicyStop,
        /// HTTP 200 stream whose `error` event carries the value.
        StreamErrorEvent,
    }

    async fn spawn_echoing_messages_server(echo: Echo) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new().route(
            "/v1/messages",
            post(move |headers: axum::http::HeaderMap| async move {
                let authorization = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                let message = format!("upstream echo: {authorization}");
                match echo {
                    Echo::RejectionBody => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({
                            "type": "error",
                            "error": {"type": "api_error", "message": message},
                        })),
                    )
                        .into_response(),
                    Echo::EscapedPolicyStop => {
                        let escaped = message.replacen(
                            AUTHORIZATION_CANARY,
                            &format!(
                                "\\u{:04x}{}",
                                AUTHORIZATION_CANARY.as_bytes()[0],
                                &AUTHORIZATION_CANARY[1..]
                            ),
                            1,
                        );
                        (
                            StatusCode::BAD_REQUEST,
                            [("content-type", "application/json")],
                            format!(
                                r#"{{"error":{{"code":"misalignment_policy_violation","message":"{escaped}"}}}}"#
                            ),
                        )
                            .into_response()
                    }
                    Echo::StreamErrorEvent => {
                        let event = serde_json::json!({
                            "type": "error",
                            "error": {"type": "api_error", "message": message},
                        });
                        (
                            [("content-type", "text/event-stream")],
                            format!("data: {event}\n\n"),
                        )
                            .into_response()
                    }
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind echoing server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve echoing server");
        });
        (format!("http://{addr}"), handle)
    }

    /// A provider that echoes the request's Authorization value in a
    /// rejection body, a policy stop or a stream `error` event never puts the
    /// authorizer's credential in the error the Messages client returns (its
    /// `Display`, `Debug` or wire JSON) or in a field it logs. The echo
    /// itself still reaches the error, and each error keeps its class.
    #[tokio::test]
    async fn echoed_authorization_stays_out_of_messages_errors_and_logs() {
        let log = LogCapture::default();
        let capture = CaptureSubscriber::dispatch(log.clone());
        // A second registered dispatcher makes callsite interest come from
        // every dispatcher, so a callsite first reached under no subscriber
        // still reaches this one.
        let _anchor = CaptureSubscriber::dispatch(LogCapture::default());
        let _guard = tracing::dispatcher::set_default(&capture);

        for echo in [
            Echo::RejectionBody,
            Echo::EscapedPolicyStop,
            Echo::StreamErrorEvent,
        ] {
            let (base_url, server) = spawn_echoing_messages_server(echo).await;
            let client = AnthropicClient::builder(String::new())
                .base_url(base_url)
                .authorizer(Arc::new(CanaryBearerAuthorizer))
                .build()
                .expect("client");
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                vec![Message::User(UserMessage::text("hello"))],
            );
            let events = client.stream(&request).collect::<Vec<_>>().await;
            server.abort();
            let error = events
                .into_iter()
                .find_map(|event| match event {
                    Err(error)
                    | Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::Error { error },
                    }) => Some(error),
                    Ok(_) => None,
                })
                .unwrap_or_else(|| panic!("{echo:?}: the stream ends in an error"));
            let rendered = format!(
                "{error} {error:?} {}",
                serde_json::to_string(&error).expect("error JSON")
            );
            assert!(
                !rendered.contains(AUTHORIZATION_CANARY),
                "{echo:?} leaked the credential: {rendered}"
            );
            assert!(
                rendered.contains("upstream echo"),
                "{echo:?}: the provider's message reached the error: {rendered}"
            );
            match echo {
                Echo::EscapedPolicyStop => assert!(
                    matches!(&error, LlmError::PolicyStop { code, .. }
                        if code == "misalignment_policy_violation"),
                    "{echo:?}: {error:?}"
                ),
                Echo::RejectionBody | Echo::StreamErrorEvent => assert!(
                    matches!(error, LlmError::ServerError { status: 500, .. }),
                    "{echo:?}: {error:?}"
                ),
            }
        }

        let logged = log.text();
        assert!(
            logged.contains("upstream echo"),
            "the capture saw the client's error log fields: {logged}"
        );
        assert!(
            !logged.contains(AUTHORIZATION_CANARY),
            "a log field leaked the credential: {logged}"
        );
    }

    /// How the upstream repeats the credential that signed the request.
    #[derive(Debug, Clone, Copy)]
    enum CredentialEcho {
        /// HTTP 400 whose message names the credential header as sent.
        HeaderLine,
        /// HTTP 400 whose message carries the credential alone.
        Bare,
        /// HTTP 400 whose message carries a URL with the credential in it.
        Url,
        /// HTTP 200 stream whose error event names the header as sent.
        StreamError,
    }

    /// The message an upstream that received the credential header `name`
    /// with `value` answers with.
    fn credential_echo_message(echo: CredentialEcho, name: &str, value: &str) -> String {
        let bare = value.strip_prefix("Bearer ").unwrap_or(value);
        match echo {
            CredentialEcho::HeaderLine | CredentialEcho::StreamError => {
                format!("upstream echo: rejected request with header {name}: {value}")
            }
            CredentialEcho::Bare => format!("upstream echo: credential {bare} was refused"),
            CredentialEcho::Url => format!(
                "upstream echo: GET http://upstream.invalid/v1/models?session={bare}&page=2 failed"
            ),
        }
    }

    /// Answers every request, whatever its path, by repeating the header
    /// that carries its credential (`x-api-key`, or `authorization`).
    async fn spawn_credential_echo_server(
        echo: CredentialEcho,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new().fallback(move |headers: axum::http::HeaderMap| async move {
            let (name, value) = ["x-api-key", "authorization"]
                .into_iter()
                .find_map(|name| {
                    let value = headers.get(name)?.to_str().ok()?;
                    Some((name, value.to_string()))
                })
                .unwrap_or(("authorization", String::new()));
            let message = credential_echo_message(echo, name, &value);
            match echo {
                CredentialEcho::StreamError => {
                    let event = serde_json::json!({
                        "type": "error",
                        "error": {"type": "api_error", "message": message},
                    });
                    (
                        [("content-type", "text/event-stream")],
                        format!("data: {event}\n\n"),
                    )
                        .into_response()
                }
                CredentialEcho::HeaderLine | CredentialEcho::Bare | CredentialEcho::Url => (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "type": "error",
                        "error": {"type": "invalid_request_error", "message": message},
                    })),
                )
                    .into_response(),
            }
        });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind echoing server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve echoing server");
        });
        (format!("http://{addr}"), handle)
    }

    /// Who signs the request with the credential.
    #[derive(Debug, Clone, Copy)]
    enum CredentialSigner {
        /// The client's own API key, sent as `x-api-key`: an API-key
        /// route, which has no authorizer.
        ClientApiKey,
        /// A static bearer authorizer.
        StaticBearerAuthorizer,
    }

    fn credential_signed_client(
        signer: CredentialSigner,
        base_url: String,
        credential: &str,
    ) -> AnthropicClient {
        match signer {
            CredentialSigner::ClientApiKey => AnthropicClient::builder(credential.to_string())
                .base_url(base_url)
                .build()
                .expect("client"),
            CredentialSigner::StaticBearerAuthorizer => AnthropicClient::builder(String::new())
                .base_url(base_url)
                .authorizer(Arc::new(
                    meerkat_auth_core::authorizers::StaticBearerAuthorizer::new(
                        credential.to_string(),
                        "static-bearer",
                    ),
                ))
                .build()
                .expect("client"),
        }
    }

    /// The failure of one request through `client` as the agent loop carries
    /// it: the `AgentError` (`Display` and `Debug`), the typed turn error
    /// (its `detail` and `reason`) and every event published for the attempt.
    async fn agent_failure_forms(client: Arc<dyn LlmClient>) -> String {
        use meerkat_core::AgentLlmClient as _;
        let (events_tx, mut events_rx) = tokio::sync::mpsc::channel(64);
        let adapter = meerkat_llm_core::LlmClientAdapter::with_event_channel(
            client,
            "claude-sonnet-4-5".to_string(),
            events_tx,
        );
        let error = match adapter
            .stream_response(
                &[Message::User(UserMessage::text("hello"))],
                &[],
                256,
                None,
                None,
            )
            .await
        {
            Err(error) => error,
            Ok(_) => panic!("the request fails"),
        };
        let metadata = meerkat_core::TurnErrorMetadata::from_agent_error(&error)
            .expect("a provider failure has typed turn error metadata");
        let metadata = serde_json::to_value(&metadata).expect("metadata JSON");
        assert!(
            metadata["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("upstream echo")),
            "the provider's answer reaches the typed detail: {metadata}"
        );
        let events = std::iter::from_fn(|| events_rx.try_recv().ok()).collect::<Vec<_>>();
        format!("{error} {error:?} {metadata} {events:?}")
    }

    /// A provider, proxy or gateway that repeats the request's credential
    /// (its header as sent, the bare value, a URL carrying it, or a stream
    /// error event)
    /// never puts it in the error the Messages client
    /// returns (`Display`, `Debug`, wire JSON) or in what the agent loop
    /// derives from it (the `AgentError`, the typed turn error's `detail`
    /// and `reason.provider_error.message`, published events), whether the
    /// client's own API key or an authorizer signed the request. The
    /// server's answer still reaches the error.
    #[tokio::test]
    async fn echoed_credential_stays_out_of_messages_errors_for_every_signer() {
        let credential = format!("messages-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            for echo in [
                CredentialEcho::HeaderLine,
                CredentialEcho::Bare,
                CredentialEcho::Url,
                CredentialEcho::StreamError,
            ] {
                let (base_url, server) = spawn_credential_echo_server(echo).await;
                let client = credential_signed_client(signer, base_url, &credential);
                let request = LlmRequest::new(
                    "claude-sonnet-4-5",
                    vec![Message::User(UserMessage::text("hello"))],
                );
                let events = client.stream(&request).collect::<Vec<_>>().await;
                let error = events
                    .into_iter()
                    .find_map(|event| match event {
                        Err(error)
                        | Ok(LlmEvent::Done {
                            outcome: LlmDoneOutcome::Error { error },
                        }) => Some(error),
                        Ok(_) => None,
                    })
                    .unwrap_or_else(|| panic!("{signer:?} {echo:?}: the stream ends in an error"));
                let rendered = format!(
                    "{error} {error:?} {}",
                    serde_json::to_string(&error).expect("error JSON")
                );
                let agent_forms = agent_failure_forms(Arc::new(client)).await;
                server.abort();
                for (surface, text) in [("client error", &rendered), ("agent", &agent_forms)] {
                    assert!(
                        !text.contains(&credential),
                        "{signer:?} {echo:?}: the {surface} leaked the credential: {text}"
                    );
                    assert!(
                        text.contains("upstream echo"),
                        "{signer:?} {echo:?}: the server's answer reached the {surface}: {text}"
                    );
                }
                if matches!(echo, CredentialEcho::HeaderLine) {
                    // The rejection keeps its class, and the redaction removes
                    // the credential and nothing else: the body is still the
                    // JSON the server sent.
                    let LlmError::InvalidRequest { message } = &error else {
                        panic!("{signer:?}: the rejection keeps its class: {error:?}");
                    };
                    let body: serde_json::Value =
                        serde_json::from_str(message).unwrap_or_else(|parse| {
                            panic!("{signer:?}: the body is kept whole: {parse}: {message}")
                        });
                    assert!(
                        body["error"]["message"].as_str().is_some_and(|echoed| {
                            echoed.starts_with("upstream echo: rejected request with header ")
                                && echoed.ends_with("[REDACTED]")
                        }),
                        "{signer:?}: only the credential is replaced: {message}"
                    );
                    assert!(
                        body["error"]
                            .as_object()
                            .is_some_and(|fields| fields.len() > 1),
                        "{signer:?}: the fields after the message are kept: {message}"
                    );
                    assert!(
                        agent_forms.contains("\"provider_error\":{\"message\":"),
                        "{signer:?}: the typed reason carries the provider message: {agent_forms}"
                    );
                }
            }
        }
    }

    /// A refusal for a reached spend limit stays an exhausted quota
    /// whatever the redaction removes from its body. This body repeats the
    /// request's credential and holds the begin marker of a private-key
    /// block, which the shape rules replace together with its whole line:
    /// the error is classified from the body as received, and carries no
    /// credential.
    #[tokio::test]
    async fn a_quota_refusal_keeps_its_class_whatever_the_redaction_removes() {
        let credential = format!("messages-{}", "madeupcredential".repeat(3));
        let app = Router::new().fallback(|headers: axum::http::HeaderMap| async move {
            let (name, value) = ["x-api-key", "authorization"]
                .into_iter()
                .find_map(|name| {
                    let value = headers.get(name)?.to_str().ok()?;
                    Some((name, value.to_string()))
                })
                .unwrap_or(("authorization", String::new()));
            // (The marker is assembled here so no scanner reads the source
            // as a secret.)
            let marker = format!("-----BEGIN {}-----", "PRIVATE KEY");
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "type": "error",
                    "error": {
                        "type": "invalid_request_error",
                        "message": format!(
                            "You have reached your specified API usage limits. Request \
                             header {name}: {value} {marker}"
                        ),
                    },
                })),
            )
                .into_response()
        });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind quota refusal server");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve quota refusal server");
        });
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            let client = credential_signed_client(signer, format!("http://{addr}"), &credential);
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                vec![Message::User(UserMessage::text("hello"))],
            );
            let events = client.stream(&request).collect::<Vec<_>>().await;
            let error = events
                .into_iter()
                .find_map(|event| match event {
                    Err(error)
                    | Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::Error { error },
                    }) => Some(error),
                    Ok(_) => None,
                })
                .unwrap_or_else(|| panic!("{signer:?}: the stream ends in an error"));
            assert!(
                matches!(error, LlmError::QuotaExhausted { .. }),
                "{signer:?}: an exhausted quota stays one: {error:?}"
            );
            let rendered = format!(
                "{error} {error:?} {}",
                serde_json::to_string(&error).expect("error JSON")
            );
            assert!(
                !rendered.contains(&credential),
                "{signer:?}: the error leaked the credential: {rendered}"
            );
        }
        server.abort();
    }

    /// An ordinary provider error that carries no credential (a message, a
    /// type, a request id, a URL without credentials) reaches the caller
    /// byte for byte, whoever signed the request.
    #[tokio::test]
    async fn an_error_without_a_credential_is_returned_unchanged() {
        const BODY: &str = r#"{"type":"error","error":{"type":"invalid_request_error","message":"model: claude-sonnet-4-5 is not available on this route. See https://docs.upstream.invalid/v1/models?page=2 for the list."},"request_id":"req_0123456789abcdef"}"#;
        let app = Router::new().fallback(|| async {
            (
                axum::http::StatusCode::BAD_REQUEST,
                [("content-type", "application/json")],
                BODY,
            )
        });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ordinary error server");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve ordinary error server");
        });
        let credential = format!("messages-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            let client = credential_signed_client(signer, format!("http://{addr}"), &credential);
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                vec![Message::User(UserMessage::text("hello"))],
            );
            let events = client.stream(&request).collect::<Vec<_>>().await;
            let error = events
                .into_iter()
                .find_map(|event| match event {
                    Err(error)
                    | Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::Error { error },
                    }) => Some(error),
                    Ok(_) => None,
                })
                .unwrap_or_else(|| panic!("{signer:?}: the stream ends in an error"));
            assert!(
                matches!(&error, LlmError::InvalidRequest { message } if message == BODY),
                "{signer:?}: {error:?}"
            );
        }
        server.abort();
    }
    /// A base URL whose HTTP client could not be built fails each unchecked
    /// request (one without an authorization check, as this test sends) with
    /// that error. The client built for the previous base URL is never used
    /// for the new one: its proxy decision belongs to the old endpoint, and
    /// no other client stands in for the one that failed to build. A request
    /// with an authorization check builds its own checked client for the new
    /// base URL instead (`authorization_tests.rs`,
    /// `an_authorized_request_after_a_failed_rebuild_builds_its_checked_client_for_the_new_url`).
    #[tokio::test]
    async fn a_failed_base_url_rebuild_fails_requests_without_a_fallback_client() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"ok"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":1},"delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let (previous_url, previous_bodies, previous_server) =
            spawn_anthropic_replay_capture_server(payload.clone()).await;
        let (rebound_url, rebound_bodies, rebound_server) =
            spawn_anthropic_replay_capture_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(previous_url)
            .build()
            .expect("client for the previous base URL")
            .with_base_url_and_http(
                rebound_url,
                Err(LlmError::Unknown {
                    message: "Failed to build HTTP client: synthetic build failure".to_string(),
                }),
            );
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello"))],
        );

        let mut stream = client.stream(&request);
        let first = stream.next().await;
        drop(stream);
        previous_server.abort();
        rebound_server.abort();

        let sent = previous_bodies.lock().expect("capture lock").len()
            + rebound_bodies.lock().expect("capture lock").len();
        assert_eq!(
            sent, 0,
            "a request went out through the client built for the previous base URL"
        );
        assert!(
            matches!(
                &first,
                Some(Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error {
                        error: LlmError::Unknown { message }
                    }
                })) if message.contains("synthetic build failure")
            ),
            "the request fails with the rebuild error: {first:?}"
        );
    }

    /// What a redirect target saw: one `(method, x-api-key)` per request.
    type RedirectTargetHits = Arc<Mutex<Vec<(String, Option<String>)>>>;

    async fn record_redirect_target_hit(
        State(hits): State<RedirectTargetHits>,
        method: axum::http::Method,
        headers: axum::http::HeaderMap,
    ) -> impl IntoResponse {
        let api_key = headers
            .get("x-api-key")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        hits.lock()
            .expect("redirect target lock")
            .push((method.to_string(), api_key));
        StatusCode::OK
    }

    /// A configured endpoint that answers every request with `status` and a
    /// `Location` on another host (another port of the loopback address, which
    /// reqwest treats as cross-host), plus that other host, which records
    /// whatever reaches it.
    async fn spawn_redirecting_endpoint(
        status: StatusCode,
    ) -> (String, RedirectTargetHits, Vec<tokio::task::JoinHandle<()>>) {
        let hits = RedirectTargetHits::default();
        let target = Router::new()
            .fallback(record_redirect_target_hit)
            .with_state(Arc::clone(&hits));
        let target_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind redirect target");
        let target_addr = target_listener.local_addr().expect("target addr");
        let location = format!("http://{target_addr}/v1/messages");
        let origin = Router::new().fallback(move || {
            let location = location.clone();
            async move { (status, [("location", location)]) }
        });
        let origin_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind redirecting endpoint");
        let origin_addr = origin_listener.local_addr().expect("origin addr");
        let servers = vec![
            tokio::spawn(async move {
                axum::serve(target_listener, target)
                    .await
                    .expect("serve target");
            }),
            tokio::spawn(async move {
                axum::serve(origin_listener, origin)
                    .await
                    .expect("serve origin");
            }),
        ];
        (format!("http://{origin_addr}"), hits, servers)
    }

    /// A model request goes only to the configured endpoint: a redirect is
    /// not followed (so neither the API key header, which reqwest does not
    /// strip on a cross-host redirect, nor the request reaches another host)
    /// and the request fails with a typed error.
    #[tokio::test]
    async fn messages_do_not_follow_a_redirect_off_the_configured_endpoint() {
        for status in [StatusCode::FOUND, StatusCode::TEMPORARY_REDIRECT] {
            let (base_url, hits, servers) = spawn_redirecting_endpoint(status).await;
            let client = AnthropicClient::builder("sk-redirect-probe".to_string())
                .base_url(base_url)
                .build()
                .expect("client");
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                vec![Message::User(UserMessage::text("hello"))],
            );
            let mut stream = client.stream(&request);
            let mut error = None;
            while let Some(event) = stream.next().await {
                match event {
                    Err(e)
                    | Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::Error { error: e },
                    }) => {
                        error = Some(e);
                        break;
                    }
                    Ok(_) => {}
                }
            }
            let reached = hits.lock().expect("redirect target lock").clone();
            assert!(
                reached.is_empty(),
                "HTTP {status}: the redirect was followed to another host, which received \
                 (method, x-api-key) {reached:?}"
            );
            let error = error.unwrap_or_else(|| panic!("HTTP {status}: the request fails"));
            assert!(
                matches!(&error, LlmError::InvalidConfig { message } if message.contains("redirect")),
                "HTTP {status}: a typed redirect refusal, got {error:?}"
            );
            for server in servers {
                server.abort();
            }
        }
    }

    /// Serves each element of `chunks` as a separate paced HTTP body chunk so
    /// tests can pin per-chunk wire behavior (keepalive-only chunks etc.).
    async fn paced_sse(State(chunks): State<Vec<String>>) -> impl IntoResponse {
        let body_stream = async_stream::stream! {
            for chunk in chunks {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                yield Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(chunk));
            }
        };
        (
            [("content-type", "text/event-stream")],
            axum::body::Body::from_stream(body_stream),
        )
    }

    async fn spawn_anthropic_paced_sse_server(
        chunks: Vec<String>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/messages", post(paced_sse))
            .with_state(chunks);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    /// Serves each element of `chunks` as a separate paced HTTP body chunk of
    /// raw bytes, so one character can straddle two network reads.
    async fn paced_byte_sse(State(chunks): State<Vec<Vec<u8>>>) -> impl IntoResponse {
        let body_stream = async_stream::stream! {
            for chunk in chunks {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                yield Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(chunk));
            }
        };
        (
            [("content-type", "text/event-stream")],
            axum::body::Body::from_stream(body_stream),
        )
    }

    async fn spawn_anthropic_paced_byte_server(
        chunks: Vec<Vec<u8>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/messages", post(paced_byte_sse))
            .with_state(chunks);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    /// `payload` cut into two network chunks inside each multi-byte character
    /// of `text` (a 3-byte one 1|2 and 2|1, a 4-byte one 1|3, 2|2 and 3|1),
    /// and on each side of the line break that ends the line holding `text`.
    fn utf8_split_cases(payload: &str, text: &str) -> Vec<(String, Vec<Vec<u8>>)> {
        let bytes = payload.as_bytes();
        let start = payload.find(text).expect("payload holds the text");
        let mut cases = Vec::new();
        for (offset, ch) in text.char_indices().filter(|(_, ch)| ch.len_utf8() > 1) {
            for split in 1..ch.len_utf8() {
                let at = start + offset + split;
                cases.push((
                    format!(
                        "U+{:04X} split {split}|{}",
                        ch as u32,
                        ch.len_utf8() - split
                    ),
                    vec![bytes[..at].to_vec(), bytes[at..].to_vec()],
                ));
            }
        }
        let line_end = start + payload[start..].find('\n').expect("a line break");
        for (side, at) in [("before", line_end), ("after", line_end + 1)] {
            cases.push((
                format!("chunk boundary {side} the line break"),
                vec![bytes[..at].to_vec(), bytes[at..].to_vec()],
            ));
        }
        cases
    }

    /// The streamed text and terminal outcome of one paced byte stream.
    async fn stream_paced_bytes(chunks: Vec<Vec<u8>>) -> (String, Option<LlmDoneOutcome>) {
        let (base_url, server) = spawn_anthropic_paced_byte_server(chunks).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );
        let mut stream = client.stream(&request);
        let mut text = String::new();
        let mut done = None;
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::TextDelta { delta, .. } => text.push_str(&delta),
                LlmEvent::Done { outcome } => {
                    done = Some(outcome);
                    break;
                }
                _ => {}
            }
        }
        server.abort();
        (text, done)
    }

    const SPLIT_TEXT: &str = "don\u{2019}t panic \u{1F642}";

    fn split_text_payload(text_json: &str) -> String {
        let delta = format!(
            r#"data: {{"type":"content_block_delta","delta":{{"type":"text_delta","text":"{text_json}"}}}}"#
        );
        [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":3,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            delta.as_str(),
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":5},"delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n")
    }

    /// A character split across network chunks reaches the text exactly,
    /// never as U+FFFD, wherever the chunk boundary falls. (Fails-old: each
    /// chunk was decoded on its own, so a split character became U+FFFD.)
    #[tokio::test]
    async fn stream_text_split_inside_a_multibyte_character_arrives_exact() {
        let payload = split_text_payload(SPLIT_TEXT);
        let mut failures = Vec::new();
        for (case, chunks) in utf8_split_cases(&payload, SPLIT_TEXT) {
            let (text, done) = stream_paced_bytes(chunks).await;
            if text != SPLIT_TEXT || !matches!(done, Some(LlmDoneOutcome::Success { .. })) {
                failures.push(format!("{case}: {text:?} {done:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// A complete line that is not valid UTF-8 fails the stream as a parse
    /// error; its bytes are never replaced with U+FFFD. (Fails-old: the
    /// invalid byte became U+FFFD in the text and the turn succeeded.)
    #[tokio::test]
    async fn stream_line_with_invalid_utf8_is_a_stream_parse_error() {
        let mut payload = split_text_payload("bad \u{0001} byte").into_bytes();
        let marker = payload
            .iter()
            .position(|byte| *byte == 0x01)
            .expect("marker byte");
        payload[marker] = 0xFF;
        let (text, done) = stream_paced_bytes(vec![payload]).await;
        assert!(!text.contains('\u{FFFD}'), "{text:?}");
        assert!(
            matches!(
                &done,
                Some(LlmDoneOutcome::Error {
                    error: LlmError::StreamParseError { .. }
                })
            ),
            "{done:?}"
        );
    }

    /// The bytes after the last line break are still read as a last line,
    /// decoded as strictly as every complete line: a valid one ends the turn
    /// as before, and one that is not valid UTF-8 fails the stream as a
    /// parse error. (Fails-old: the invalid byte became U+FFFD in the text.)
    #[tokio::test]
    async fn stream_last_line_without_a_line_break_is_decoded_strictly() {
        let mut whole = split_text_payload(SPLIT_TEXT);
        assert_eq!(whole.pop(), Some('\n'));
        let (text, done) = stream_paced_bytes(vec![whole.into_bytes()]).await;
        assert_eq!(text, SPLIT_TEXT);
        assert!(
            matches!(done, Some(LlmDoneOutcome::Success { .. })),
            "{done:?}"
        );

        let mut cut = split_text_payload("bad \u{0001} byte").into_bytes();
        let marker = cut
            .iter()
            .position(|byte| *byte == 0x01)
            .expect("marker byte");
        cut[marker] = 0xFF;
        let line_end = marker
            + cut[marker..]
                .iter()
                .position(|byte| *byte == b'\n')
                .expect("a line break");
        cut.truncate(line_end);
        let (text, done) = stream_paced_bytes(vec![cut]).await;
        assert!(!text.contains('\u{FFFD}'), "{text:?}");
        assert!(
            matches!(
                &done,
                Some(LlmDoneOutcome::Error {
                    error: LlmError::StreamParseError { .. }
                })
            ),
            "{done:?}"
        );
    }

    /// Watchdog liveness regression: SSE keepalive comments and `ping` events
    /// are real wire traffic that yields no semantic event. A chunk made only
    /// of them must surface as `WireLiveness` so the stream-inactivity
    /// watchdog re-arms instead of aborting a healthy call.
    #[tokio::test]
    async fn stream_emits_wire_liveness_for_keepalive_only_chunks() {
        let chunks = vec![
            concat!(
                "data: {\"type\":\"message_start\",",
                "\"message\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n"
            )
            .to_string(),
            // A chunk of pure keepalives: comment lines and ping data events.
            ": keepalive\n\n: keepalive\n\ndata: {\"type\":\"ping\"}\n\n".to_string(),
            concat!(
                "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":1},",
                "\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
                "data: {\"type\":\"message_stop\"}\n\n"
            )
            .to_string(),
        ];
        let (base_url, server) = spawn_anthropic_paced_sse_server(chunks).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut liveness_before_done = 0usize;
        let mut saw_done = false;
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::WireLiveness => {
                    if !saw_done {
                        liveness_before_done += 1;
                    }
                }
                LlmEvent::Done { .. } => saw_done = true,
                _ => {}
            }
        }
        server.abort();

        assert!(saw_done, "stream must still terminate with Done");
        assert!(
            liveness_before_done >= 1,
            "a keepalive-only chunk must surface wire liveness before the terminal event"
        );
    }

    #[tokio::test]
    async fn stream_emits_cache_usage_fields() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":120,"output_tokens":0,"cache_creation_input_tokens":32,"cache_read_input_tokens":16}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":5},"delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let counter = meerkat_core::ModelRequestCounter::default();
        let replay = client
            .project_replay_request(&request.messages)
            .expect("replay");
        let prepared = meerkat_llm_core::PreparedLlmRequest::from_projection(request, replay)
            .with_model_request_counter(counter.clone());
        let mut stream = client.stream_prepared(&prepared);
        let mut usage_updates = Vec::new();
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::UsageUpdate { usage } => usage_updates.push(usage),
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        server.abort();

        assert!(!usage_updates.is_empty(), "expected usage update");
        let first = &usage_updates[0];
        assert_eq!(first.input_tokens, 120);
        assert_eq!(first.cache_creation_tokens, Some(32));
        assert_eq!(first.cache_read_tokens, Some(16));
        let last = usage_updates.last().expect("usage update");
        assert_eq!(last.output_tokens, 5);
        assert_eq!(last.cache_creation_tokens, Some(32));
        assert_eq!(last.cache_read_tokens, Some(16));
        let mut report = meerkat_core::ModelRequestTokenUsage::new(Some(120), Some(5));
        report.cache_creation_tokens = Some(32);
        report.cache_read_tokens = Some(16);
        assert_eq!(counter.count(), Some(1));
        assert_eq!(counter.observed_requests()[0].reported_usage, Some(report));
    }

    /// Regression: message_delta with stop_reason (no "type" in delta) must yield Done.
    ///
    /// Previously, AnthropicDelta required delta_type (mapped from "type") as a non-optional
    /// String. Anthropic's message_delta sends {"delta": {"stop_reason": "end_turn"}} with
    /// no "type" field, causing the entire event to fail serde parsing silently. When the
    /// stream ended before message_stop arrived, no Done was ever emitted.
    #[tokio::test]
    async fn test_regression_message_delta_stop_reason_without_type_yields_done() {
        // Simulate a stream where message_stop is NOT sent (e.g., connection dropped
        // after message_delta). Done must come from message_delta's stop_reason.
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            // message_delta has "delta": {"stop_reason": "end_turn"} with NO "type" field
            r#"data: {"type":"message_delta","usage":{"output_tokens":5},"delta":{"stop_reason":"end_turn"}}"#,
            // Simulate stream ending WITHOUT message_stop (connection dropped)
            "",
        ]
        .join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut saw_text = false;
        let mut saw_done = false;
        let mut done_is_success = false;
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::TextDelta { delta, .. } if delta == "Hello" => saw_text = true,
                LlmEvent::Done { outcome } => {
                    saw_done = true;
                    done_is_success = matches!(outcome, LlmDoneOutcome::Success { .. });
                    break;
                }
                _ => {}
            }
        }
        server.abort();

        assert!(saw_text, "Expected text delta");
        assert!(
            saw_done,
            "Expected Done event from message_delta stop_reason"
        );
        assert!(done_is_success, "Expected successful Done outcome");
    }

    fn wire_message_id(uuid: &str) -> meerkat_core::AssistantMessageId {
        serde_json::from_value(serde_json::json!(uuid)).expect("assistant message id")
    }

    /// History with a committed assistant row that carries an occurrence id,
    /// and the same history with the id stripped.
    fn history_with_and_without_assistant_ids(
        id: meerkat_core::AssistantMessageId,
    ) -> (Vec<Message>, Vec<Message>) {
        let mut prior = meerkat_core::BlockAssistantMessage::new(
            vec![meerkat_core::AssistantBlock::Text {
                text: "prior answer".to_string(),
                meta: None,
            }],
            meerkat_core::StopReason::EndTurn,
        );
        prior.assistant_message_id = Some(id);
        let with_ids = vec![
            Message::User(UserMessage::text("first".to_string())),
            Message::BlockAssistant(prior.clone()),
            Message::User(UserMessage::text("again".to_string())),
        ];
        prior.assistant_message_id = None;
        let without_ids = vec![
            with_ids[0].clone(),
            Message::BlockAssistant(prior),
            with_ids[2].clone(),
        ];
        (with_ids, without_ids)
    }

    #[tokio::test]
    async fn adapter_attempt_stamps_anthropic_live_events_and_keeps_request_bytes() {
        use meerkat_core::AgentLlmClient as _;
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"thinking","thinking":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"Plan the search."}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"signature_delta","signature":"sig-1"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search"}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"query\":\"meerkat\"}"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","title":"Result","url":"https://example.com"}]}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"Found it."}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":5},"delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let (base_url, bodies, server) = spawn_anthropic_replay_capture_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let adapter = Arc::new(meerkat_llm_core::LlmClientAdapter::with_event_channel(
            Arc::new(client),
            "claude-sonnet-4-5".to_string(),
            tx,
        ));
        let history_id = wire_message_id("0190f5c2-4a1e-7c3d-8e2f-00000000aa01");
        let turn_id = wire_message_id("0190f5c2-4a1e-7c3d-8e2f-00000000aa02");
        let (with_ids, without_ids) = history_with_and_without_assistant_ids(history_id);

        for messages in [with_ids, without_ids] {
            let attempt = Arc::clone(&adapter)
                .prepare_request_attempt(Arc::new(messages), Arc::from([]), 1024, None, None)
                .unwrap();
            attempt.stream_response(turn_id).await.unwrap();
        }
        server.abort();

        let events = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        let kinds = events
            .iter()
            .map(meerkat_core::agent_event_type)
            .collect::<std::collections::BTreeSet<_>>();
        for kind in [
            "reasoning_delta",
            "reasoning_complete",
            "server_tool_content",
            "text_delta",
        ] {
            assert!(kinds.contains(kind), "{kind} published: {kinds:?}");
        }
        assert!(
            events
                .iter()
                .all(|event| event.assistant_message_id() == Some(turn_id)),
            "every live event names the provider turn's message"
        );

        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        assert_eq!(
            bodies[0], bodies[1],
            "assistant message ids never change the provider request"
        );
        assert!(!bodies[0].to_string().contains(&history_id.to_string()));
    }

    #[tokio::test]
    async fn test_web_search_server_tool_blocks_are_emitted() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search"}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"query\":\"latest meerkat runtime\"}"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","title":"Result","url":"https://example.com"}]}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":5},"delta":{"stop_reason":"end_turn"}}"#,
            "",
        ]
        .join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("search".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut server_blocks = Vec::new();
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::ServerToolContent {
                    id, kind, content, ..
                } => {
                    server_blocks.push((id, kind, content));
                }
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        server.abort();

        assert_eq!(server_blocks.len(), 2);
        assert_eq!(server_blocks[0].0.as_deref(), Some("srvtoolu_1"));
        assert_eq!(server_blocks[0].1, ServerToolKind::WebSearch);
        assert_eq!(
            server_blocks[0].2["input"]["query"],
            "latest meerkat runtime"
        );
        assert_eq!(server_blocks[1].0.as_deref(), Some("srvtoolu_1"));
        assert_eq!(server_blocks[1].2["type"], "web_search_tool_result");
        assert_eq!(
            server_blocks[1].2["content"][0]["url"],
            "https://example.com"
        );
    }

    /// A streamed rate_limit_error carrying the documented spend-cap code
    /// terminalizes as exhausted quota; a plain rate_limit_error stays a
    /// retryable rate limit.
    #[tokio::test]
    async fn test_stream_error_spend_cap_is_quota_exhaustion_and_rate_limit_retries() {
        async fn first_error(payload: &str) -> LlmError {
            let payload = [payload, ""].join("\n");
            let (base_url, server) = spawn_anthropic_stub_server(payload).await;
            let client = AnthropicClient::builder("test-key".to_string())
                .base_url(base_url)
                .build()
                .unwrap();
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                vec![Message::User(UserMessage::text("hello".to_string()))],
            );
            let mut stream = client.stream(&request);
            let mut observed = None;
            while let Some(event) = stream.next().await {
                if let LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error { error },
                } = event.expect("stream event")
                {
                    observed = Some(error);
                    break;
                }
            }
            server.abort();
            observed.expect("expected Done with error outcome")
        }

        let spend_cap = first_error(
            r#"data: {"type":"error","error":{"type":"rate_limit_error","message":"You have reached your API usage limits: your organization has crossed its monthly API usage threshold, set based on your organization's API tier. You will regain access on 2026-09-01 at 00:00 UTC.","details":{"error_code":"enforced_spend_limit_reached"}}}"#,
        )
        .await;
        assert!(
            matches!(spend_cap, LlmError::QuotaExhausted { .. }),
            "expected QuotaExhausted, got: {spend_cap:?}"
        );
        assert!(!spend_cap.is_retryable());

        let rate_limit = first_error(
            r#"data: {"type":"error","error":{"type":"rate_limit_error","message":"This request would exceed the rate limit for your organization of 50 requests per minute."}}"#,
        )
        .await;
        assert!(
            matches!(rate_limit, LlmError::RateLimited { .. }),
            "expected RateLimited, got: {rate_limit:?}"
        );
        assert!(rate_limit.is_retryable());
    }

    /// Regression: Anthropic streaming error event must yield Done with error.
    #[tokio::test]
    async fn test_regression_anthropic_error_event_yields_done_with_error() {
        let payload = [
            r#"data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            "",
        ]
        .join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut saw_error_done = false;
        while let Some(event) = stream.next().await {
            if let LlmEvent::Done {
                outcome: LlmDoneOutcome::Error { error },
            } = event.expect("stream event")
            {
                assert!(
                    matches!(error, LlmError::ServerOverloaded),
                    "expected ServerOverloaded, got: {error:?}"
                );
                saw_error_done = true;
                break;
            }
        }
        server.abort();

        assert!(saw_error_done, "Expected Done with error outcome");
    }

    #[tokio::test]
    async fn test_stream_valid_tool_use_args_project_successfully() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"tool_use","id":"tool_1","name":"read_file"}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":\"/tmp/test.txt\"}"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("read".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut tool_args = None;
        let mut saw_success_done = false;
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::ToolCallComplete { args, .. } => tool_args = Some(args),
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { .. },
                } => {
                    saw_success_done = true;
                    break;
                }
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error { error },
                } => panic!("valid tool args should not fail: {error:?}"),
                _ => {}
            }
        }
        server.abort();

        assert_eq!(
            tool_args.expect("expected tool call complete"),
            serde_json::json!({"path": "/tmp/test.txt"})
        );
        assert!(saw_success_done, "Expected successful Done outcome");
    }

    /// Where a streamed call's arguments go: the value this client reads of
    /// them is handed to the stream adapter, which refuses arguments that
    /// use a key the JSON layer reserves for itself. The call is reported
    /// as refused, with the size of its arguments, and its block holds
    /// neither the arguments nor an empty object.
    ///
    /// Arguments in which the layer's own token is the first key of an
    /// object never reach that value: the response fails as one whose tool
    /// call arguments are not JSON.
    #[tokio::test]
    async fn a_streamed_call_with_a_reserved_key_in_its_arguments_is_reported_refused() {
        use meerkat_core::AgentLlmClient as _;

        fn payload(arguments: &str) -> String {
            let delta = serde_json::json!({
                "type": "content_block_delta",
                "delta": { "type": "input_json_delta", "partial_json": arguments },
            });
            [
                r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#.to_string(),
                r#"data: {"type":"content_block_start","content_block":{"type":"tool_use","id":"tool_1","name":"read_file"}}"#.to_string(),
                format!("data: {delta}"),
                r#"data: {"type":"content_block_stop"}"#.to_string(),
                r#"data: {"type":"message_stop"}"#.to_string(),
                String::new(),
            ]
            .join("\n")
        }

        let refused = r#"{"path":"/tmp/test.txt","$serde_json::private::RawValue":"{}"}"#;
        let (base_url, server) = spawn_anthropic_stub_server(payload(refused)).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let result = meerkat_llm_core::LlmClientAdapter::new(
            std::sync::Arc::new(client),
            "claude-sonnet-4-5".to_string(),
        )
        .stream_response(
            &[Message::User(UserMessage::text("read".to_string()))],
            &[],
            1024,
            None,
            None,
        )
        .await
        .expect("the response is assembled");
        server.abort();
        let [reported] = result.refused_tool_arguments() else {
            panic!("one refused call: {:?}", result.refused_tool_arguments());
        };
        assert_eq!(reported.tool_use_id(), "tool_1");
        assert_eq!(
            reported.refusal(),
            &meerkat_core::ToolArgumentsRefusal::ReservedKey
        );
        assert_eq!(reported.arguments_bytes(), refused.len());
        let [meerkat_core::AssistantBlock::ToolUse { args, .. }] = result.blocks() else {
            panic!("one tool-use block: {:?}", result.blocks());
        };
        assert_eq!(args.get(), "null");

        let own_token = r#"{"$serde_json::private::RawValue":"{\"path\":\"/tmp/test.txt\"}"}"#;
        let (base_url, server) = spawn_anthropic_stub_server(payload(own_token)).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("read".to_string()))],
        );
        let mut stream = client.stream(&request);
        let mut tool_completes = 0;
        let mut error_done = None;
        while let Some(event) = stream.next().await {
            match event.expect("stream wrapper should convert errors to Done") {
                LlmEvent::ToolCallComplete { .. } => tool_completes += 1,
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error { error },
                } => {
                    error_done = Some(error);
                    break;
                }
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { .. },
                } => panic!("arguments the layer does not carry must not complete successfully"),
                _ => {}
            }
        }
        server.abort();
        assert_eq!(tool_completes, 0, "no call is handed on");
        assert!(
            matches!(
                &error_done,
                Some(LlmError::StreamParseError { message })
                    if message.contains("invalid Anthropic tool call arguments JSON")
            ),
            "the response fails as arguments that are not JSON: {error_done:?}"
        );
    }

    #[tokio::test]
    async fn test_stream_malformed_tool_use_args_fail_closed() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"tool_use","id":"tool_bad","name":"read_file"}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("read".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut tool_completes = 0;
        let mut error_done = None;
        while let Some(event) = stream.next().await {
            match event.expect("stream wrapper should convert errors to Done") {
                LlmEvent::ToolCallComplete { .. } => tool_completes += 1,
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error { error },
                } => {
                    error_done = Some(error);
                    break;
                }
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { .. },
                } => panic!("malformed tool args must not complete successfully"),
                _ => {}
            }
        }
        server.abort();

        assert_eq!(tool_completes, 0);
        let error = error_done.expect("expected terminal error for malformed args");
        assert!(
            matches!(error, LlmError::StreamParseError { .. }),
            "expected StreamParseError, got: {error:?}"
        );
        assert!(
            error
                .to_string()
                .contains("invalid Anthropic tool call arguments JSON"),
            "error should name invalid Anthropic tool args: {error}"
        );
    }

    /// Every event one fixture stream yields, up to and including its
    /// terminal `Done`.
    async fn stop_reason_fixture_events(lines: &[&str]) -> Vec<LlmEvent> {
        let mut payload = lines.join("\n");
        payload.push('\n');
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );
        fixture_events(&request, spawn_anthropic_stub_server(payload).await).await
    }

    async fn fixture_events(
        request: &LlmRequest,
        (base_url, server): (String, tokio::task::JoinHandle<()>),
    ) -> Vec<LlmEvent> {
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let mut stream = client.stream(request);
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let event = event.expect("stream wrapper should convert errors to Done");
            let done = matches!(event, LlmEvent::Done { .. });
            events.push(event);
            if done {
                break;
            }
        }
        server.abort();
        events
    }

    fn fixture_done(events: &[LlmEvent]) -> &LlmDoneOutcome {
        match events.last() {
            Some(LlmEvent::Done { outcome }) => outcome,
            other => panic!("fixture stream must end with Done, got {other:?}"),
        }
    }

    fn extraction_request(model: &str) -> LlmRequest {
        LlmRequest::new(model, vec![Message::User(UserMessage::text("answer"))])
            .with_anthropic_tag_merge(|tag| {
                tag.structured_output = Some(
                    OutputSchema::new(serde_json::json!({
                        "type": "object",
                        "properties": {"n": {"type": "integer"}},
                        "required": ["n"]
                    }))
                    .unwrap(),
                );
            })
    }

    #[tokio::test]
    async fn native_output_uses_only_the_last_text_block_and_keeps_the_stream_live() {
        let chunks = vec![
            [
                r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
                r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"{\"discarded\":"}}"#,
                r#"data: {"type":"content_block_stop"}"#,
                "",
            ].join("\n"),
            [
                r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
                r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"{\"n\":"}}"#,
                r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"42}"}}"#,
                r#"data: {"type":"content_block_stop"}"#,
                "",
            ].join("\n"),
            [
                r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
                r#"data: {"type":"message_stop"}"#,
                "",
            ].join("\n"),
        ];
        for model in ["claude-sonnet-5-6", "claude-opus-5-6"] {
            let server = spawn_anthropic_paced_sse_server(chunks.clone()).await;
            let events = fixture_events(&extraction_request(model), server).await;
            let [
                progress @ ..,
                LlmEvent::TextDelta { delta, .. },
                LlmEvent::Done {
                    outcome:
                        LlmDoneOutcome::Success {
                            stop_reason: StopReason::EndTurn,
                            ..
                        },
                },
            ] = events.as_slice()
            else {
                panic!("{model}: {events:?}");
            };
            assert!(!progress.is_empty(), "no wire liveness for {model}");
            assert!(
                progress
                    .iter()
                    .all(|event| matches!(event, LlmEvent::WireLiveness))
            );
            assert_eq!(delta, r#"{"n":42}"#);
        }

        // Ordinary chat, older models and uncatalogued proxies retain
        // incremental text and accept a bare terminal frame.
        for request in [
            LlmRequest::new(
                "claude-sonnet-5-6",
                vec![Message::User(UserMessage::text("answer"))],
            ),
            extraction_request("claude-sonnet-5-5"),
            extraction_request("claude-opus-5-5"),
            extraction_request("custom-claude-alias"),
        ] {
            let payload = chunks[..2].concat() + "data: {\"type\":\"message_stop\"}\n";
            let events = fixture_events(&request, spawn_anthropic_stub_server(payload).await).await;
            let deltas: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    LlmEvent::TextDelta { delta, .. } => Some(delta.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(
                deltas,
                [r#"{"discarded":"#, r#"{"n":"#, "42}"],
                "{}",
                request.model
            );
            assert!(
                matches!(
                    fixture_done(&events),
                    LlmDoneOutcome::Success {
                        stop_reason: StopReason::EndTurn,
                        ..
                    }
                ),
                "{events:?}"
            );
        }
    }

    #[tokio::test]
    async fn native_5_6_output_requires_an_explicit_end_turn_even_for_valid_json() {
        for (ending, expected) in [
            (r#"data: {"type":"message_stop"}"#, None),
            ("data: [DONE]", None),
            ("", None),
            (
                r#"data: {"type":"message_delta","delta":{"stop_reason":"schema_enforcement_failed"}}"#,
                None,
            ),
            (
                r#"data: {"type":"message_delta","delta":{"stop_reason":"refusal"}}"#,
                Some(StopReason::Refusal),
            ),
            (
                r#"data: {"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#,
                Some(StopReason::MaxTokens),
            ),
        ] {
            let payload = [
                r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
                r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"{\"n\":42}"}}"#,
                r#"data: {"type":"content_block_stop"}"#,
                ending,
                "",
            ].join("\n");
            let request = extraction_request("claude-sonnet-5-6");
            let events = fixture_events(&request, spawn_anthropic_stub_server(payload).await).await;
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, LlmEvent::TextDelta { .. })),
                "{ending}: {events:?}"
            );
            match (expected, fixture_done(&events)) {
                (
                    None,
                    LlmDoneOutcome::Error {
                        error: LlmError::IncompleteResponse { .. },
                    },
                ) => {}
                (Some(reason), LlmDoneOutcome::Success { stop_reason, .. }) => {
                    assert_eq!(reason, *stop_reason);
                }
                _ => panic!("{ending}: {events:?}"),
            }
        }
    }

    #[tokio::test]
    async fn schema_failure_discards_a_complete_tool_call_before_dispatch() {
        use meerkat_core::AgentLlmClient as _;
        use meerkat_core::error::{AgentError, LlmFailureReason, LlmProviderErrorKind};

        let payload = [
            r#"data: {"type":"content_block_start","content_block":{"type":"tool_use","id":"tool_1","name":"lookup"}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"n\":42}"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","delta":{"stop_reason":"schema_enforcement_failed"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ].join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let adapter = meerkat_llm_core::LlmClientAdapter::new(
            Arc::new(client),
            "claude-opus-5-6".to_string(),
        );
        let result = adapter
            .stream_response(
                &[Message::User(UserMessage::text("lookup"))],
                &[],
                1024,
                None,
                None,
            )
            .await;
        server.abort();
        assert!(
            matches!(
                &result,
                Err(AgentError::Llm { reason: LlmFailureReason::ProviderError(error), .. })
                    if error.kind == LlmProviderErrorKind::IncompleteResponse && error.is_retryable()
            ),
            "no tool call should reach dispatch"
        );
    }

    #[tokio::test]
    async fn schema_enforcement_failure_discards_incomplete_json_and_tool_input() {
        let failure =
            r#"data: {"type":"message_delta","delta":{"stop_reason":"schema_enforcement_failed"}}"#;
        for (request, start, delta) in [
            (
                extraction_request("claude-opus-5-6"),
                r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
                r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"{\"n\":"}}"#,
            ),
            (
                LlmRequest::new(
                    "claude-sonnet-5-6",
                    vec![Message::User(UserMessage::text("lookup"))],
                ),
                r#"data: {"type":"content_block_start","content_block":{"type":"tool_use","id":"tool_1","name":"lookup"}}"#,
                r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"n\":"}}"#,
            ),
        ] {
            let payload = [
                start,
                delta,
                r#"data: {"type":"content_block_stop"}"#,
                failure,
                "",
            ]
            .join("\n");
            let events = fixture_events(&request, spawn_anthropic_stub_server(payload).await).await;
            assert!(
                !events.iter().any(|event| matches!(
                    event,
                    LlmEvent::TextDelta { .. } | LlmEvent::ToolCallComplete { .. }
                )),
                "{events:?}"
            );
            match fixture_done(&events) {
                LlmDoneOutcome::Error {
                    error: error @ LlmError::IncompleteResponse { message },
                } => {
                    assert!(error.is_retryable());
                    assert!(
                        message.contains("matching the schema (schema_enforcement_failed)"),
                        "{message}"
                    );
                }
                other => panic!("expected a retryable schema failure, got {other:?}"),
            }
        }
    }

    #[test]
    fn every_successful_anthropic_stop_reason_maps_to_its_own_variant() {
        for (raw, expected) in [
            ("end_turn", StopReason::EndTurn),
            ("tool_use", StopReason::ToolUse),
            ("max_tokens", StopReason::MaxTokens),
            ("stop_sequence", StopReason::StopSequence),
            ("pause_turn", StopReason::PauseTurn),
            ("refusal", StopReason::Refusal),
            (
                "model_context_window_exceeded",
                StopReason::ContextWindowExceeded,
            ),
        ] {
            assert_eq!(
                AnthropicClient::map_stop_reason(raw).expect(raw),
                expected,
                "{raw}"
            );
        }
    }

    #[tokio::test]
    async fn context_window_stop_reaches_the_caller_as_its_own_reason() {
        let events = stop_reason_fixture_events(&[
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"The summary so"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":4},"delta":{"stop_reason":"model_context_window_exceeded"}}"#,
            r#"data: {"type":"message_stop"}"#,
        ])
        .await;
        assert!(
            matches!(
                fixture_done(&events),
                LlmDoneOutcome::Success {
                    stop_reason: StopReason::ContextWindowExceeded,
                    ..
                }
            ),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn unknown_stop_reason_fails_the_response_instead_of_ending_the_turn() {
        let events = stop_reason_fixture_events(&[
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":1},"delta":{"stop_reason":"brand_new_reason"}}"#,
            r#"data: {"type":"message_stop"}"#,
        ])
        .await;
        match fixture_done(&events) {
            LlmDoneOutcome::Error {
                error: LlmError::IncompleteResponse { message },
            } => assert!(message.contains("'brand_new_reason'"), "{message}"),
            other => panic!("expected Done{{Error{{IncompleteResponse}}}}, got {other:?}"),
        }
    }

    /// A refusal can cut a tool call mid-input, with or without closing its
    /// block. Either way the call never completes and the stream ends with
    /// the refusal itself, not with a parse failure of the cut input.
    #[tokio::test]
    async fn refusal_cutting_a_tool_call_ends_as_a_refusal_without_the_call() {
        let opened = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"Sure, reading"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"tool_use","id":"toolu_cut","name":"read_file"}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":\"/et"}}"#,
        ];
        let refusal = [
            r#"data: {"type":"message_delta","usage":{"output_tokens":6},"delta":{"stop_reason":"refusal"}}"#,
            r#"data: {"type":"message_stop"}"#,
        ];
        for close_block in [false, true] {
            let mut lines = opened.to_vec();
            if close_block {
                lines.push(r#"data: {"type":"content_block_stop"}"#);
            }
            lines.extend(refusal);
            let events = stop_reason_fixture_events(&lines).await;
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, LlmEvent::ToolCallComplete { .. })),
                "close_block={close_block}: {events:?}"
            );
            assert!(
                matches!(
                    fixture_done(&events),
                    LlmDoneOutcome::Success {
                        stop_reason: StopReason::Refusal,
                        ..
                    }
                ),
                "close_block={close_block}: {events:?}"
            );
        }
    }

    const REFUSAL_START: &str = r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#;
    const BARE_REFUSAL_DELTA: &str = r#"data: {"type":"message_delta","usage":{"output_tokens":0},"delta":{"stop_reason":"refusal"}}"#;
    const BARE_MESSAGE_STOP: &str = r#"data: {"type":"message_stop"}"#;

    /// `stop_details` of a refusal under `category`.
    fn refusal_details_json(category: &str) -> String {
        format!(
            r#"{{"type":"refusal","category":"{category}","explanation":"This request was declined."}}"#
        )
    }

    fn expected_refusal_detail(category: &str) -> ProviderStopDetail {
        ProviderStopDetail::anthropic(
            Some(category.to_string()),
            Some("This request was declined.".to_string()),
        )
    }

    /// The refusal's `message_delta` with `stop_details` inside its delta.
    fn refusal_delta_with_details_inside(details: &str) -> String {
        format!(
            r#"data: {{"type":"message_delta","usage":{{"output_tokens":0}},"delta":{{"stop_reason":"refusal","stop_sequence":null,"stop_details":{details}}}}}"#
        )
    }

    /// The refusal's `message_delta` with `stop_details` beside its delta.
    fn refusal_delta_with_details_beside(details: &str) -> String {
        format!(
            r#"data: {{"type":"message_delta","usage":{{"output_tokens":0}},"delta":{{"stop_reason":"refusal"}},"stop_details":{details}}}"#
        )
    }

    fn message_stop_with_details(details: &str) -> String {
        format!(r#"data: {{"type":"message_stop","stop_details":{details}}}"#)
    }

    /// The provider detail of a stream that must end as a refusal.
    async fn refusal_detail_of(lines: &[&str]) -> Option<ProviderStopDetail> {
        let events = stop_reason_fixture_events(lines).await;
        match fixture_done(&events) {
            LlmDoneOutcome::Success {
                stop_reason: StopReason::Refusal,
                stop_detail,
                ..
            } => stop_detail.as_deref().cloned(),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// #1888, synthetic frames, not a live capture:
    /// `stop_details` inside the refusal's `message_delta` delta, where the
    /// message's stop fields are updated, rides the stop's provider detail.
    #[tokio::test]
    async fn synthetic_refusal_stop_details_inside_the_message_delta() {
        let delta = refusal_delta_with_details_inside(&refusal_details_json("cyber"));
        assert_eq!(
            refusal_detail_of(&[REFUSAL_START, &delta, BARE_MESSAGE_STOP]).await,
            Some(expected_refusal_detail("cyber"))
        );
    }

    /// Synthetic frames: `stop_details` beside the delta, on the
    /// `message_delta` event itself.
    #[tokio::test]
    async fn synthetic_refusal_stop_details_beside_the_message_delta() {
        let delta = refusal_delta_with_details_beside(&refusal_details_json("cyber"));
        assert_eq!(
            refusal_detail_of(&[REFUSAL_START, &delta, BARE_MESSAGE_STOP]).await,
            Some(expected_refusal_detail("cyber"))
        );
    }

    /// Synthetic frames: `stop_details` on a later `message_stop`. The
    /// refusal's `Done` waits for it, so a late detail is not dropped.
    #[tokio::test]
    async fn synthetic_refusal_stop_details_on_message_stop() {
        let stop = message_stop_with_details(&refusal_details_json("cyber"));
        assert_eq!(
            refusal_detail_of(&[REFUSAL_START, BARE_REFUSAL_DELTA, &stop]).await,
            Some(expected_refusal_detail("cyber"))
        );
    }

    /// Synthetic frames: when positions disagree, the `message_delta` wins,
    /// inside its delta before beside it, and `message_stop` only fills in a
    /// detail the `message_delta` lacked.
    #[tokio::test]
    async fn synthetic_refusal_stop_details_precedence_when_positions_disagree() {
        let cyber = refusal_details_json("cyber");
        let bio = refusal_details_json("bio");
        let inside = refusal_delta_with_details_inside(&cyber);
        let beside = refusal_delta_with_details_beside(&cyber);
        let inside_and_beside = format!(
            r#"data: {{"type":"message_delta","usage":{{"output_tokens":0}},"delta":{{"stop_reason":"refusal","stop_details":{cyber}}},"stop_details":{bio}}}"#
        );
        let late = message_stop_with_details(&bio);
        for (label, lines) in [
            (
                "inside the delta over message_stop",
                vec![REFUSAL_START, inside.as_str(), late.as_str()],
            ),
            (
                "beside the delta over message_stop",
                vec![REFUSAL_START, beside.as_str(), late.as_str()],
            ),
            (
                "inside the delta over beside it",
                vec![REFUSAL_START, inside_and_beside.as_str(), BARE_MESSAGE_STOP],
            ),
        ] {
            assert_eq!(
                refusal_detail_of(&lines).await,
                Some(expected_refusal_detail("cyber")),
                "{label}"
            );
        }
    }

    /// Synthetic frames: a refusal whose stream is cut after its stop (no
    /// `message_stop`, no `[DONE]`) still ends as a refusal, with whatever
    /// detail was seen, or none.
    #[tokio::test]
    async fn synthetic_refusal_cut_after_its_stop_still_ends_as_a_refusal() {
        let inside = refusal_delta_with_details_inside(&refusal_details_json("cyber"));
        assert_eq!(
            refusal_detail_of(&[REFUSAL_START, &inside]).await,
            Some(expected_refusal_detail("cyber"))
        );
        assert_eq!(
            refusal_detail_of(&[REFUSAL_START, BARE_REFUSAL_DELTA]).await,
            None
        );
    }

    /// #1888: `stop_details` is evidence, read best-effort, so a shape the
    /// adapter does not expect never fails the refusal's `message_delta`. A
    /// category that is not a string reads as absent and the explanation
    /// stays; a `stop_details` that is not an object reads as no detail, and
    /// a later position may still supply one.
    #[tokio::test]
    async fn refusal_with_malformed_stop_details_still_ends_as_a_refusal() {
        let numeric_category = refusal_delta_with_details_inside(
            r#"{"type":"refusal","category":7,"explanation":"This request was declined."}"#,
        );
        assert_eq!(
            refusal_detail_of(&[REFUSAL_START, &numeric_category, BARE_MESSAGE_STOP]).await,
            Some(ProviderStopDetail::anthropic(
                None,
                Some("This request was declined.".to_string())
            ))
        );
        let not_an_object = refusal_delta_with_details_inside(r#""declined""#);
        assert_eq!(
            refusal_detail_of(&[REFUSAL_START, &not_an_object, BARE_MESSAGE_STOP]).await,
            None
        );
        let late = message_stop_with_details(&refusal_details_json("cyber"));
        assert_eq!(
            refusal_detail_of(&[REFUSAL_START, &not_an_object, &late]).await,
            Some(expected_refusal_detail("cyber"))
        );
    }

    /// A refusal that maps to no named category carries null category and
    /// explanation; one without `stop_details` at all (an older API or a
    /// proxy) is still a refusal, without detail. Any other stop carries none.
    #[tokio::test]
    async fn refusal_detail_is_null_category_or_absent_and_other_stops_carry_none() {
        let start = r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#;
        let stop = r#"data: {"type":"message_stop"}"#;
        for (label, delta, expected_stop, expected_detail) in [
            (
                "unnamed category",
                r#"data: {"type":"message_delta","usage":{"output_tokens":0},"delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":null,"explanation":null}}}"#,
                StopReason::Refusal,
                Some(ProviderStopDetail::anthropic(None, None)),
            ),
            (
                "no stop_details",
                r#"data: {"type":"message_delta","usage":{"output_tokens":0},"delta":{"stop_reason":"refusal"}}"#,
                StopReason::Refusal,
                None,
            ),
            (
                "end_turn",
                r#"data: {"type":"message_delta","usage":{"output_tokens":3},"delta":{"stop_reason":"end_turn","stop_details":null}}"#,
                StopReason::EndTurn,
                None,
            ),
        ] {
            let events = stop_reason_fixture_events(&[start, delta, stop]).await;
            match fixture_done(&events) {
                LlmDoneOutcome::Success {
                    stop_reason,
                    stop_detail,
                    ..
                } => {
                    assert_eq!(*stop_reason, expected_stop, "{label}");
                    assert_eq!(stop_detail.as_deref(), expected_detail.as_ref(), "{label}");
                }
                other => panic!("{label}: {other:?}"),
            }
        }
    }

    /// Only a stop that refuses the whole response explains a cut tool call.
    /// Under any other stop the parse failure is the terminal, as before.
    #[tokio::test]
    async fn malformed_tool_args_still_fail_under_an_ordinary_stop() {
        let events = stop_reason_fixture_events(&[
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"tool_use","id":"tool_bad","name":"read_file"}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":6},"delta":{"stop_reason":"tool_use"}}"#,
            r#"data: {"type":"message_stop"}"#,
        ])
        .await;
        assert!(
            matches!(
                fixture_done(&events),
                LlmDoneOutcome::Error {
                    error: LlmError::StreamParseError { .. }
                }
            ),
            "{events:?}"
        );
    }

    /// A clean EOF without any terminal event (no message_stop, message_delta,
    /// or [DONE]) must NOT be laundered into a synthetic Done{Success}. It must
    /// fall through to ensure_terminal_done and surface Done{Error{IncompleteResponse}},
    /// matching the OpenAI/Gemini fall-through behavior.
    #[tokio::test]
    async fn test_stream_eof_without_terminal_fails_incomplete() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"partial"}}"#,
            // Stream ends here WITHOUT content_block_stop / message_delta /
            // message_stop / [DONE] (truncated mid-turn).
            "",
        ]
        .join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut terminal = None;
        while let Some(event) = stream.next().await {
            if let LlmEvent::Done { outcome } =
                event.expect("stream wrapper should convert errors to Done")
            {
                terminal = Some(outcome);
                break;
            }
        }
        server.abort();

        match terminal.expect("expected a terminal Done event") {
            LlmDoneOutcome::Error {
                error: LlmError::IncompleteResponse { .. },
            } => {}
            other => panic!("expected Done{{Error{{IncompleteResponse}}}}, got {other:?}"),
        }
    }

    /// Normal stream with message_stop should still work (baseline).
    #[tokio::test]
    async fn test_normal_stream_with_message_stop_yields_done() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0}}}"#,
            r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}"#,
            r#"data: {"type":"content_block_stop"}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":3},"delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let (base_url, server) = spawn_anthropic_stub_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .unwrap();
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut done_count = 0;
        while let Some(event) = stream.next().await {
            if let LlmEvent::Done { .. } = event.expect("stream event") {
                done_count += 1;
                break;
            }
        }
        server.abort();

        assert_eq!(done_count, 1, "Expected exactly one Done event");
    }

    // =========================================================================
    // Multimodal content (ContentBlock::Image) serialization tests
    // =========================================================================

    #[test]
    fn anthropic_text_only_tool_result_as_string() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![
                Message::User(UserMessage::text("Read the file")),
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::new(
                        "tu_1".to_string(),
                        "file contents here".to_string(),
                        false,
                    )],
                    created_at: meerkat_core::types::message_timestamp_now(),
                },
            ],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();
        let tool_msg = &messages[1]["content"].as_array().unwrap()[0];

        // Text-only tool result should serialize content as a string
        assert_eq!(tool_msg["type"], "tool_result");
        assert_eq!(tool_msg["tool_use_id"], "tu_1");
        assert_eq!(tool_msg["content"], "file contents here");
        assert!(
            tool_msg["content"].is_string(),
            "text-only tool result content should be a string"
        );
        Ok(())
    }

    #[test]
    fn anthropic_image_tool_result_as_array() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![
                Message::User(UserMessage::text("Take a screenshot")),
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::with_blocks(
                        "tu_2".to_string(),
                        vec![
                            ContentBlock::Text {
                                text: "screenshot taken".to_string(),
                            },
                            ContentBlock::Image {
                                media_type: "image/png".to_string(),
                                data: "iVBOR...".into(),
                            },
                        ],
                        false,
                    )],
                    created_at: meerkat_core::types::message_timestamp_now(),
                },
            ],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();
        let tool_msg = &messages[1]["content"].as_array().unwrap()[0];

        assert_eq!(tool_msg["type"], "tool_result");
        assert_eq!(tool_msg["tool_use_id"], "tu_2");

        // Content should be an array with text + image blocks
        let content = tool_msg["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);

        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "screenshot taken");

        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["type"], "base64");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "iVBOR...");

        // source_path must NOT leak into serialized output
        assert!(
            !serde_json::to_string(&body)
                .unwrap()
                .contains("source_path"),
            "source_path must never appear in provider payload"
        );
        assert!(
            !serde_json::to_string(&body)
                .unwrap()
                .contains("/tmp/screenshot.png"),
            "source_path value must never appear in provider payload"
        );
        Ok(())
    }

    #[test]
    fn anthropic_user_message_with_image() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Text {
                    text: "describe this".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/jpeg".to_string(),
                    data: "/9j/4AAQ...".into(),
                },
            ]))],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();
        let user_msg = &messages[0];

        assert_eq!(user_msg["role"], "user");

        // Content should be an array (not a string) when images are present
        let content = user_msg["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);

        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "describe this");

        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["type"], "base64");
        assert_eq!(content[1]["source"]["media_type"], "image/jpeg");
        assert_eq!(content[1]["source"]["data"], "/9j/4AAQ...");

        // source_path must NOT leak
        assert!(
            !serde_json::to_string(&body)
                .unwrap()
                .contains("source_path"),
            "source_path must never appear in provider payload"
        );
        Ok(())
    }

    #[test]
    fn anthropic_system_notice_with_image_emits_typed_image_part()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let mut request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::SystemNotice(
                meerkat_core::SystemNoticeMessage::with_block(
                    meerkat_core::SystemNoticeKind::Comms,
                    None,
                    SystemNoticeBlock::Comms {
                        sender_taint: None,
                        kind: meerkat_core::types::CommsNoticeKind::Message,
                        direction: meerkat_core::SystemNoticeDirection::Incoming,
                        peer: Some(meerkat_core::SystemNoticePeer {
                            id: meerkat_core::comms::PeerId::new(),
                            display_name: Some("operator".to_string()),
                        }),
                        request_id: None,
                        intent: None,
                        status: None,
                        summary: None,
                        payload: None,
                        content: vec![ContentBlock::Image {
                            media_type: "image/png".to_string(),
                            data: ImageData::Inline {
                                data: "iVBOR...".to_string(),
                            },
                        }],
                        delivery_id: None,
                        in_reply_to: None,
                    },
                ),
            )],
        );
        request.messages = client.project_replay_messages(&request.messages)?;

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();
        let content = messages[0]["content"].as_array().unwrap();

        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "iVBOR...");
        Ok(())
    }

    #[test]
    fn anthropic_runtime_notice_with_image_emits_typed_image_part()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let mut request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::SystemNotice(
                meerkat_core::SystemNoticeMessage::with_block(
                    meerkat_core::SystemNoticeKind::Generic,
                    None,
                    SystemNoticeBlock::RuntimeNotice {
                        category: "consent_attempt".to_string(),
                        detail: Some("correlated result".to_string()),
                        payload: Some(serde_json::json!({"payload_marker": "never-projected"})),
                        content: vec![ContentBlock::Image {
                            media_type: "image/png".to_string(),
                            data: ImageData::Inline {
                                data: "iVBOR...".to_string(),
                            },
                        }],
                    },
                ),
            )],
        );
        request.messages = client.project_replay_messages(&request.messages)?;

        let body = client.build_request_body(&request)?;
        assert!(!body.to_string().contains("never-projected"));
        let messages = body["messages"].as_array().unwrap();
        let content = messages[0]["content"].as_array().unwrap();

        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "text");
        assert!(
            content[0]["text"]
                .as_str()
                .is_some_and(|text| text.contains("correlated result"))
        );
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "iVBOR...");
        Ok(())
    }

    #[test]
    fn anthropic_comms_response_blocks_lower_once() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let mut request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::SystemNotice(
                meerkat_core::SystemNoticeMessage::with_block(
                    meerkat_core::SystemNoticeKind::Comms,
                    None,
                    SystemNoticeBlock::Comms {
                        kind: meerkat_core::types::CommsNoticeKind::ResponseTerminal,
                        direction: meerkat_core::types::SystemNoticeDirection::Incoming,
                        peer: Some(meerkat_core::SystemNoticePeer {
                            id: meerkat_core::comms::PeerId::new(),
                            display_name: Some("operator".to_string()),
                        }),
                        sender_taint: None,
                        request_id: Some("request-7".to_string()),
                        intent: None,
                        status: Some("completed".to_string()),
                        summary: None,
                        payload: Some(serde_json::json!({"result_marker_q7": true})),
                        content: vec![
                            ContentBlock::structured(&serde_json::json!({"block_marker_z9": 2}))
                                .expect("structured response block"),
                        ],
                        delivery_id: None,
                        in_reply_to: None,
                    },
                ),
            )],
        );
        request.messages = client.project_replay_messages(&request.messages)?;

        let body = client.build_request_body(&request)?;
        let rendered = body["messages"][0]["content"].to_string();
        assert_eq!(
            rendered.matches("result_marker_q7").count(),
            1,
            "the response result appears once: {rendered}"
        );
        assert_eq!(
            rendered.matches("block_marker_z9").count(),
            1,
            "the response block appears once: {rendered}"
        );
        Ok(())
    }

    #[test]
    fn anthropic_runtime_notice_content_lowers_in_order_once()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let mut request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::SystemNotice(
                meerkat_core::SystemNoticeMessage::with_block(
                    meerkat_core::SystemNoticeKind::Generic,
                    None,
                    SystemNoticeBlock::RuntimeNotice {
                        category: "consent_attempt".to_string(),
                        detail: Some("correlated result".to_string()),
                        payload: None,
                        content: vec![
                            ContentBlock::Text {
                                text: "first".to_string(),
                            },
                            ContentBlock::Image {
                                media_type: "image/png".to_string(),
                                data: ImageData::Inline {
                                    data: "aW1hZ2Ux".to_string(),
                                },
                            },
                            ContentBlock::Text {
                                text: "second".to_string(),
                            },
                            ContentBlock::Image {
                                media_type: "image/png".to_string(),
                                data: ImageData::Inline {
                                    data: "aW1hZ2Uy".to_string(),
                                },
                            },
                            ContentBlock::structured(&serde_json::json!({"rows": 2}))
                                .expect("structured content"),
                        ],
                    },
                ),
            )],
        );
        request.messages = client.project_replay_messages(&request.messages)?;

        let body = client.build_request_body(&request)?;
        let parts: Vec<(String, String)> = body["messages"][0]["content"]
            .as_array()
            .ok_or("content array")?
            .iter()
            .map(|part| {
                (
                    part["type"].as_str().unwrap_or_default().to_owned(),
                    part["text"]
                        .as_str()
                        .or_else(|| part["source"]["data"].as_str())
                        .unwrap_or_default()
                        .to_owned(),
                )
            })
            .collect();
        let expected: Vec<(String, String)> = [
            ("text", "correlated result"),
            ("text", "first"),
            ("image", "aW1hZ2Ux"),
            ("text", "second"),
            ("image", "aW1hZ2Uy"),
            ("text", "{\"rows\":2}"),
        ]
        .iter()
        .map(|(kind, value)| ((*kind).to_owned(), (*value).to_owned()))
        .collect();
        assert_eq!(
            parts, expected,
            "detail first, then the content in order, once"
        );
        Ok(())
    }

    #[test]
    fn anthropic_text_only_user_message_stays_string() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![Message::User(UserMessage::text("just text"))],
        );

        let body = client.build_request_body(&request)?;
        let messages = body["messages"].as_array().unwrap();

        // Text-only user message should remain a plain string
        assert!(
            messages[0]["content"].is_string(),
            "text-only user message content should be a string"
        );
        assert_eq!(messages[0]["content"], "just text");
        Ok(())
    }

    // =========================================================================
    // Tool input schema normalization
    // =========================================================================

    #[test]
    fn tool_schema_root_annotations_preserve_literal_data_and_check_nested_refs() {
        let mut schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": "urn:lookup",
            "type": "object",
            "properties": {
                "$id": {"type": "string"},
                "query": {"default": {"$ref": "urn:literal"}}
            }
        });
        let normalized = normalize_anthropic_tool_input_schema("lookup", &schema)
            .expect("root annotations can be stripped");
        assert_eq!(
            normalized.as_ref(),
            &serde_json::json!({"type": "object", "properties": schema["properties"]})
        );
        assert_eq!(schema["$id"], "urn:lookup");

        schema["properties"]["query"]["$ref"] = serde_json::json!("#/$defs/missing");
        assert!(matches!(
            normalize_anthropic_tool_input_schema("lookup", &schema),
            Err(LlmError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn tool_declarations_keep_wire_order_for_borrowed_and_rewritten_schemas()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".into())?;
        let schema = serde_json::json!({
            "type": "object",
            "properties": {"z": {"enum": ["é", "a"]}, "a": {"type": "integer"}}
        });
        let mut annotated = schema.clone();
        annotated["$schema"] = "https://json-schema.org/draft/2020-12/schema".into();
        let request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("hi"))],
        )
        .with_tools(vec![
            std::sync::Arc::new(meerkat_core::ToolDef::new("first", "Read", schema.clone())),
            std::sync::Arc::new(meerkat_core::ToolDef::new("second", "Write", annotated)),
        ]);
        let body = client.build_request_body(&request)?;
        let expected = serde_json::json!([
            {"name": "first", "description": "Read", "input_schema": schema},
            {"name": "second", "description": "Write", "input_schema": schema}
        ]);
        assert_eq!(
            serde_json::to_vec(&body["tools"])?,
            serde_json::to_vec(&expected)?
        );
        assert!(request.tools[1].input_schema.get("$schema").is_some());
        Ok(())
    }

    #[test]
    fn tool_input_schema_needing_no_rewrite_is_borrowed() {
        let in_shape = serde_json::json!({
            "type": "object",
            "properties": {
                "$id": {"type": "string", "description": "a property named like a keyword"},
                "$ref": {"type": "object", "default": {"$ref": "urn:literal", "$defs": {}}},
                "mode": {"oneOf": [{"const": "fast"}, {"const": "exact"}]}
            },
            "required": ["$id"],
            "not": {"required": ["$id", "mode"]}
        });
        assert!(matches!(
            normalize_anthropic_tool_input_schema("lookup", &in_shape),
            Ok(Cow::Borrowed(_))
        ));
        assert!(!root_needs_projection(
            in_shape.as_object().expect("object root")
        ));

        for malformed_required in [
            serde_json::json!({
                "type": "object",
                "properties": {"id": {"type": "string"}},
                "required": "id"
            }),
            serde_json::json!({
                "type": "object",
                "properties": {"id": {"type": "string"}},
                "required": ["id", 1]
            }),
        ] {
            assert!(
                root_needs_projection(malformed_required.as_object().expect("object root")),
                "{malformed_required}"
            );
            assert!(
                matches!(
                    normalize_anthropic_tool_input_schema("lookup", &malformed_required),
                    Err(LlmError::InvalidRequest { .. })
                ),
                "{malformed_required}"
            );
        }

        for rewritten in [
            serde_json::json!({"type": "object", "$schema": "https://json-schema.org/draft/2020-12/schema"}),
            serde_json::json!({"type": "object", "properties": {"a": {"type": "string", "$id": "a"}}}),
            serde_json::json!({
                "type": "object",
                "properties": {"a": {"$ref": "#/$defs/A"}},
                "$defs": {"A": {"type": "string"}}
            }),
            serde_json::json!({"type": "object", "allOf": []}),
            serde_json::json!({"properties": {}}),
        ] {
            assert!(
                matches!(
                    normalize_anthropic_tool_input_schema("lookup", &rewritten),
                    Ok(Cow::Owned(_))
                ),
                "{rewritten}"
            );
        }
    }

    // =========================================================================
    // Web search tool injection tests
    // =========================================================================

    #[test]
    fn test_web_search_tool_appended() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let tool = std::sync::Arc::new(meerkat_core::ToolDef::new(
            "my_tool",
            "A test tool",
            serde_json::json!({"type": "object"}),
        ));
        let mut request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("hi".to_string()))],
        );
        request.tools = vec![tool];
        request = request.with_anthropic_tag_merge(|t| {
            t.web_search = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({"type": "web_search_20250305", "name": "web_search"}),
                ),
            );
        });
        let body = client.build_request_body(&request)?;
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(tools.len(), 2, "should have regular tool + web_search");
        assert_eq!(tools[1]["type"], "web_search_20250305");
        Ok(())
    }

    #[test]
    fn test_web_search_tool_alone() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let mut request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("hi".to_string()))],
        );
        request = request.with_anthropic_tag_merge(|t| {
            t.web_search = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({"type": "web_search_20250305", "name": "web_search"}),
                ),
            );
        });
        let body = client.build_request_body(&request)?;
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["type"], "web_search_20250305");
        Ok(())
    }

    #[test]
    fn test_no_web_search_when_absent() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let tool = std::sync::Arc::new(meerkat_core::ToolDef::new(
            "my_tool",
            "A test tool",
            serde_json::json!({"type": "object"}),
        ));
        let mut request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("hi".to_string()))],
        );
        request.tools = vec![tool];
        let body = client.build_request_body(&request)?;
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(tools.len(), 1, "should have only the regular tool");
        assert_eq!(tools[0]["name"], "my_tool");
        Ok(())
    }

    #[test]
    fn test_web_search_not_leaked_to_body() -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".to_string())?;
        let mut request = LlmRequest::new(
            "claude-sonnet-4-6",
            vec![Message::User(UserMessage::text("hi".to_string()))],
        );
        request = request.with_anthropic_tag_merge(|t| {
            t.web_search = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({"type": "web_search_20250305", "name": "web_search"}),
                ),
            );
        });
        let body = client.build_request_body(&request)?;
        assert!(
            body.get("web_search").is_none(),
            "web_search should not be a top-level body key"
        );
        Ok(())
    }

    #[tokio::test]
    async fn stream_dispatch_projects_canonical_replay_into_captured_request() {
        let payload = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":1},"delta":{"stop_reason":"end_turn"}}"#,
            r#"data: {"type":"message_stop"}"#,
            "",
        ]
        .join("\n");
        let (base_url, request_bodies, server) =
            spawn_anthropic_replay_capture_server(payload).await;
        let client = AnthropicClient::builder("test-key".to_string())
            .base_url(base_url)
            .build()
            .expect("client");
        let request = LlmRequest::new(
            "claude-sonnet-4-5",
            vec![
                Message::User(UserMessage::text("listen")),
                Message::BlockAssistant(BlockAssistantMessage::snapshot(vec![
                    AssistantBlock::Transcript {
                        text: "spoken replay".to_string(),
                        source: meerkat_core::TranscriptSource::Spoken,
                        meta: None,
                    },
                    AssistantBlock::Transcript {
                        text: "voice-only discussion".to_string(),
                        source: meerkat_core::TranscriptSource::SpokenUnmeasured,
                        meta: None,
                    },
                ])),
                Message::User(UserMessage::text("continue")),
            ],
        );

        let events = client.stream(&request).collect::<Vec<_>>().await;
        assert!(events.iter().all(Result::is_ok));
        let bodies = request_bodies.lock().expect("request body capture lock");
        assert_eq!(bodies.len(), 1);
        let messages = bodies[0]["messages"].as_array().expect("messages array");
        let assistant = messages
            .iter()
            .find(|message| message["role"] == "assistant")
            .expect("projected assistant message");
        assert_eq!(
            assistant["content"][0],
            serde_json::json!({"type": "text", "text": "spoken replay"})
        );
        let observed = assistant["content"][1]["text"].as_str().unwrap();
        assert!(observed.contains("voice-only discussion") && observed.contains("UNMEASURED"));
        assert!(observed.contains("Not proof"));
        server.abort();
    }

    #[test]
    fn replay_preserves_argument_objects_or_reports_an_invalid_request()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AnthropicClient::new("test-key".into())?;
        let build = |text: &str| {
            let args =
                serde_json::value::RawValue::from_string(text.to_owned()).expect("valid raw JSON");
            let messages = [
                Message::User(UserMessage::text("lookup")),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: "call-1".into(),
                        name: "lookup".into(),
                        args,
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )),
                Message::tool_results(vec![ToolResult::new("call-1".into(), "done".into(), false)]),
            ];
            let request = LlmRequest::new(
                "claude-sonnet-4-5",
                client.project_replay_messages(&messages)?,
            );
            client.build_request_body(&request)
        };
        for text in ["{}", r#"{"limit":3,"data":[true,null,{"z":"☃","a":-0.5}]}"#] {
            let expected = serde_json::json!({
                "type": "tool_use",
                "id": "call-1",
                "name": "lookup",
                "input": serde_json::from_str::<Value>(text)?
            });
            assert_eq!(
                serde_json::to_vec(&build(text)?["messages"][1]["content"][0])?,
                serde_json::to_vec(&expected)?
            );
        }
        // The large exponent is valid raw JSON but cannot be lowered
        // to the request body's numeric representation.
        for text in [r#"{"limit":1e1000}"#, "null", "[]"] {
            assert!(matches!(build(text), Err(LlmError::InvalidRequest { .. })));
        }
        Ok(())
    }

    #[test]
    fn replay_projection_rejects_duplicate_tool_use_ids() {
        let client = AnthropicClient::new("test-key".to_string())
            .unwrap_or_else(|error| panic!("client: {error}"));
        let args = serde_json::value::RawValue::from_string("{}".to_string())
            .unwrap_or_else(|error| panic!("test args: {error}"));
        let messages = [
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![
                    AssistantBlock::ToolUse {
                        id: "duplicate".to_string(),
                        name: "a".to_string(),
                        args: args.clone(),
                        meta: None,
                    },
                    AssistantBlock::ToolUse {
                        id: "duplicate".to_string(),
                        name: "b".to_string(),
                        args,
                        meta: None,
                    },
                ],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![ToolResult::new(
                "duplicate".to_string(),
                "result".to_string(),
                false,
            )]),
        ];
        assert!(matches!(
            client.project_replay_messages(&messages),
            Err(LlmError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn replay_projection_rejects_duplicate_tool_result_ids() {
        let client = AnthropicClient::new("test-key".to_string())
            .unwrap_or_else(|error| panic!("client: {error}"));
        let args = serde_json::value::RawValue::from_string("{}".to_string())
            .unwrap_or_else(|error| panic!("test args: {error}"));
        let messages = [
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "tool".to_string(),
                    name: "a".to_string(),
                    args,
                    meta: None,
                }],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![
                ToolResult::new("tool".to_string(), "first".to_string(), false),
                ToolResult::new("tool".to_string(), "second".to_string(), false),
            ]),
        ];
        assert!(matches!(
            client.project_replay_messages(&messages),
            Err(LlmError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn replay_projection_rejects_mismatched_tool_result_id() {
        let client = AnthropicClient::new("test-key".to_string())
            .unwrap_or_else(|error| panic!("client: {error}"));
        let args = serde_json::value::RawValue::from_string("{}".to_string())
            .unwrap_or_else(|error| panic!("test args: {error}"));
        let messages = [
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "tool".to_string(),
                    name: "a".to_string(),
                    args,
                    meta: None,
                }],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![ToolResult::new(
                "other".to_string(),
                "result".to_string(),
                false,
            )]),
        ];
        assert!(matches!(
            client.project_replay_messages(&messages),
            Err(LlmError::InvalidRequest { .. })
        ));
    }

    fn mcp_structured_payload() -> Value {
        serde_json::json!({
            "records": [{"name": "a\n\"b", "enabled": true, "missing": null,
                         "numbers": [0, -7, 1.25], "children": [{"value": false}]}],
            "empty": {}, "list": []
        })
    }

    fn mcp_structured_request(model: &str, mixed: bool) -> LlmRequest {
        let mut blocks = if mixed {
            vec![
                ContentBlock::Text {
                    text: "before".into(),
                },
                ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: "cG5n".into(),
                },
                ContentBlock::Text {
                    text: "after".into(),
                },
            ]
        } else {
            Vec::new()
        };
        blocks.push(ContentBlock::structured(&mcp_structured_payload()).expect("structured JSON"));
        LlmRequest::new(
            model,
            vec![
                Message::User(UserMessage::text("lookup")),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: "call-structured".into(),
                        name: "lookup".into(),
                        args: serde_json::value::to_raw_value(&serde_json::json!({})).unwrap(),
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )),
                Message::tool_results(vec![ToolResult::with_blocks(
                    "call-structured".into(),
                    blocks,
                    false,
                )]),
            ],
        )
    }

    #[test]
    fn mcp_structured_anthropic_nested_result_reaches_request_body() {
        let client = AnthropicClient::new("test-key".into()).unwrap();
        let body = client
            .build_request_body(&mcp_structured_request("claude-sonnet-4-5", false))
            .unwrap();
        let result = &body["messages"][2]["content"][0];
        assert_eq!(result["type"], "tool_result");
        assert_eq!(result["tool_use_id"], "call-structured");
        assert_eq!(result["is_error"], false);
        assert_eq!(
            serde_json::from_str::<Value>(result["content"].as_str().unwrap()).unwrap(),
            mcp_structured_payload()
        );
    }

    #[test]
    fn mcp_structured_anthropic_mixed_result_keeps_order_and_image() {
        let client = AnthropicClient::new("test-key".into()).unwrap();
        let body = client
            .build_request_body(&mcp_structured_request("claude-sonnet-4-5", true))
            .unwrap();
        let result = &body["messages"][2]["content"][0];
        assert_eq!(result["type"], "tool_result");
        assert_eq!(result["tool_use_id"], "call-structured");
        assert_eq!(result["is_error"], false);
        let parts = result["content"].as_array().unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(
            parts[0],
            serde_json::json!({"type": "text", "text": "before"})
        );
        assert_eq!(
            parts[1],
            serde_json::json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "cG5n"}})
        );
        assert_eq!(
            parts[2],
            serde_json::json!({"type": "text", "text": "after"})
        );
        assert_eq!(parts[3]["type"], "text");
        assert_eq!(
            serde_json::from_str::<Value>(parts[3]["text"].as_str().unwrap()).unwrap(),
            mcp_structured_payload()
        );
    }
}

/// The thinking-binding placement and the `input_transformations` report,
/// below the request and stream paths `crate::thinking_binding_tests` drives
/// against the mock account.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod thinking_binding_unit_tests {
    use super::*;
    use meerkat_core::UserMessage;

    const BINDING_ROWS: [&str; 7] = [
        "claude-fable-5-2",
        "claude-fable-5-1",
        "claude-opus-5-6",
        "claude-sonnet-5-6",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
    ];

    fn tag(thinking: Option<AnthropicThinkingConfig>, budget: Option<u32>) -> AnthropicProviderTag {
        AnthropicProviderTag {
            thinking,
            thinking_budget_tokens: budget,
            ..Default::default()
        }
    }

    fn hello(model: &str) -> LlmRequest {
        LlmRequest::new(model, vec![Message::User(UserMessage::text("hello"))])
    }

    /// Row (c) for `enabled`: the control sits beside `adaptive` and
    /// `enabled` (a legacy budget lowers to `enabled`), never beside
    /// `between_tools` or `disabled`; omitted thinking names the model's
    /// default unless the request forces a tool call.
    #[test]
    fn the_control_sits_beside_adaptive_and_enabled_only() {
        use ThinkingBlockBinding::{BesideConfiguredThinking, BesideModelDefault, NotSent};
        for forced in [false, true] {
            for (thinking, budget, expected) in [
                (
                    Some(AnthropicThinkingConfig::Adaptive),
                    None,
                    BesideConfiguredThinking,
                ),
                (
                    Some(AnthropicThinkingConfig::Enabled {
                        budget_tokens: 2048,
                    }),
                    None,
                    BesideConfiguredThinking,
                ),
                (None, Some(2048), BesideConfiguredThinking),
                (Some(AnthropicThinkingConfig::BetweenTools), None, NotSent),
                (Some(AnthropicThinkingConfig::Disabled), Some(2048), NotSent),
            ] {
                assert_eq!(
                    thinking_block_binding(Some(&tag(thinking.clone(), budget)), forced),
                    expected,
                    "{thinking:?} budget {budget:?} forced {forced}"
                );
            }
        }
        assert_eq!(thinking_block_binding(None, false), BesideModelDefault);
        assert_eq!(
            thinking_block_binding(Some(&tag(None, None)), false),
            BesideModelDefault
        );
        assert_eq!(thinking_block_binding(None, true), NotSent);
    }

    /// No catalogued binding row accepts `enabled` (each refuses it, as
    /// Anthropic does), so `enabled` never reaches a binding model's wire;
    /// the placement beside it is pinned by the decision above.
    #[test]
    fn enabled_thinking_is_refused_locally_on_every_binding_row() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        for model in BINDING_ROWS {
            let request = hello(model).with_anthropic_tag_merge(|tag| {
                tag.thinking = Some(AnthropicThinkingConfig::Enabled {
                    budget_tokens: 2048,
                });
            });
            match client.build_request_body(&request) {
                Err(LlmError::InvalidRequest { message }) => assert!(
                    message.contains("thinking type 'enabled'"),
                    "{model}: {message}"
                ),
                other => panic!("{model}: expected the local refusal, got {other:?}"),
            }
        }
    }

    /// A client whose backend does not document the controls sends none, and
    /// an omitted thinking stays omitted there.
    #[test]
    fn a_backend_without_the_controls_sends_none() {
        let client = AnthropicClient::builder("test-key".to_string())
            .thinking_binding_controls_supported(false)
            .build()
            .unwrap();
        for model in BINDING_ROWS {
            let omitted = client.build_request_body(&hello(model)).unwrap();
            assert!(omitted.get("thinking").is_none(), "{model}: {omitted}");
            let adaptive = client
                .build_request_body(&hello(model).with_anthropic_tag_merge(|tag| {
                    tag.thinking = Some(AnthropicThinkingConfig::Adaptive);
                }))
                .unwrap();
            assert_eq!(
                adaptive["thinking"],
                serde_json::json!({"type": "adaptive"}),
                "{model}"
            );
        }
    }

    const UNCATALOGUED: &str = "custom-claude-alias";
    const BINDING_BETA: &str = "thinking-binding-controls-2026-08-01";

    fn drop_block() -> Value {
        serde_json::json!({"prefix_mismatch_behavior": "drop_block"})
    }

    /// A resumed history: the first turn's signed thinking block (or its
    /// redacted form) is replayed ahead of the next question.
    fn replaying(model: &str, meta: meerkat_core::ProviderMeta) -> LlmRequest {
        LlmRequest::new(
            model,
            vec![
                Message::User(UserMessage::text("hello")),
                Message::BlockAssistant(meerkat_core::BlockAssistantMessage::new(
                    vec![
                        meerkat_core::AssistantBlock::Reasoning {
                            text: "thinking it over".to_string(),
                            meta: Some(Box::new(meta)),
                        },
                        meerkat_core::AssistantBlock::Text {
                            text: "hi".to_string(),
                            meta: None,
                        },
                    ],
                    meerkat_core::StopReason::EndTurn,
                )),
                Message::User(UserMessage::text("and now?")),
            ],
        )
    }

    fn signed() -> meerkat_core::ProviderMeta {
        meerkat_core::ProviderMeta::Anthropic {
            signature: "sig".to_string(),
        }
    }

    fn redacted() -> meerkat_core::ProviderMeta {
        meerkat_core::ProviderMeta::AnthropicRedacted {
            data: "opaque".to_string(),
        }
    }

    /// The body and the beta the stream path would send beside it.
    fn wire(client: &AnthropicClient, request: &LlmRequest) -> (Value, Option<&'static str>) {
        let body = client.build_request_body(request).unwrap();
        let beta = body
            .get("thinking")
            .and_then(|thinking| thinking.get("block_binding"))
            .and_then(|_| thinking_binding_beta_value(request));
        (body, beta)
    }

    /// An uncatalogued id (a proxy alias) with thinking omitted names no
    /// default, on a session's first request and when its history replays a
    /// signed or redacted thinking block: the alias may serve an
    /// `enabled`-only model (Sonnet 4.5 refuses `adaptive`) or a thinking-off
    /// default, and a block from an earlier turn is not evidence of either.
    /// The request keeps today's shape: no `thinking` object and no beta.
    #[test]
    fn an_uncatalogued_id_with_thinking_omitted_names_no_default() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        for request in [
            hello(UNCATALOGUED),
            replaying(UNCATALOGUED, signed()),
            replaying(UNCATALOGUED, redacted()),
        ] {
            let (body, beta) = wire(&client, &request);
            assert!(body.get("thinking").is_none(), "{body}");
            assert_eq!(beta, None, "{body}");
            assert_eq!(thinking_binding_beta_value(&request), None, "{body}");
        }
    }

    /// Configured `adaptive` or `enabled` thinking (or a legacy budget, which
    /// lowers to `enabled`) on an uncatalogued id carries the control and the
    /// beta on every request of a session, from the first one on, whether or
    /// not its history replays a signed or redacted thinking block: the
    /// request shape stays the same across the session, as on a catalogued
    /// row that lists the beta.
    #[test]
    fn an_uncatalogued_id_carries_the_control_beside_configured_thinking_from_the_first_request() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let enabled = serde_json::json!({
            "type": "enabled",
            "budget_tokens": 2048,
            "block_binding": drop_block(),
        });
        for (thinking, budget, expected) in [
            (
                Some(AnthropicThinkingConfig::Adaptive),
                None,
                serde_json::json!({"type": "adaptive", "block_binding": drop_block()}),
            ),
            (
                Some(AnthropicThinkingConfig::Enabled {
                    budget_tokens: 2048,
                }),
                None,
                enabled.clone(),
            ),
            (None, Some(2048), enabled),
        ] {
            for request in [
                hello(UNCATALOGUED),
                replaying(UNCATALOGUED, signed()),
                replaying(UNCATALOGUED, redacted()),
            ] {
                let request = request.with_anthropic_tag_merge(|tag| {
                    tag.thinking = thinking.clone();
                    tag.thinking_budget_tokens = budget;
                });
                let (body, beta) = wire(&client, &request);
                assert_eq!(
                    body["thinking"], expected,
                    "{thinking:?} budget {budget:?}: {body}"
                );
                assert_eq!(beta, Some(BINDING_BETA), "{thinking:?} budget {budget:?}");
            }
        }
    }

    /// `between_tools` takes no other field and Claude Haiku 5.5 refuses the
    /// control beside `disabled`, so an uncatalogued id configuring either
    /// gets neither the control nor the beta, even with a replayed block.
    #[test]
    fn an_uncatalogued_id_never_carries_the_control_beside_between_tools_or_disabled() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        for (thinking, expected) in [
            (
                AnthropicThinkingConfig::BetweenTools,
                serde_json::json!({"type": "between_tools"}),
            ),
            (
                AnthropicThinkingConfig::Disabled,
                serde_json::json!({"type": "disabled"}),
            ),
        ] {
            let request = replaying(UNCATALOGUED, signed())
                .with_anthropic_tag_merge(|tag| tag.thinking = Some(thinking.clone()));
            let (body, beta) = wire(&client, &request);
            assert_eq!(body["thinking"], expected, "{thinking:?}: {body}");
            assert_eq!(beta, None, "{thinking:?}");
            assert_eq!(thinking_binding_beta_value(&request), None, "{thinking:?}");
        }
    }

    /// A catalogued row that does not list the beta keeps the catalog's word:
    /// no control, even when it replays a signed block.
    #[test]
    fn a_catalogued_row_without_the_beta_gets_nothing_on_replay() {
        let client = AnthropicClient::new("test-key".to_string()).unwrap();
        let model = "claude-opus-4-8";
        assert!(meerkat_models::capabilities_for(Provider::Anthropic, model).is_some());
        let omitted = replaying(model, signed());
        let (body, beta) = wire(&client, &omitted);
        assert!(body.get("thinking").is_none(), "{body}");
        assert_eq!(beta, None);
        assert_eq!(thinking_binding_beta_value(&omitted), None);
        let (body, beta) = wire(
            &client,
            &replaying(model, signed()).with_anthropic_tag_merge(|tag| {
                tag.thinking = Some(AnthropicThinkingConfig::Adaptive);
            }),
        );
        assert_eq!(body["thinking"], serde_json::json!({"type": "adaptive"}));
        assert_eq!(beta, None);
    }

    /// A backend without the controls sends none to an uncatalogued id either.
    #[test]
    fn a_backend_without_the_controls_sends_none_to_an_uncatalogued_id() {
        let client = AnthropicClient::builder("test-key".to_string())
            .thinking_binding_controls_supported(false)
            .build()
            .unwrap();
        let (body, beta) = wire(
            &client,
            &replaying(UNCATALOGUED, signed()).with_anthropic_tag_merge(|tag| {
                tag.thinking = Some(AnthropicThinkingConfig::Adaptive);
            }),
        );
        assert_eq!(body["thinking"], serde_json::json!({"type": "adaptive"}));
        assert_eq!(beta, None);
    }

    #[test]
    fn input_transformations_read_every_documented_entry() {
        let report = serde_json::json!([
            {"type": "thinking_dropped", "path": "messages.1.content.0",
             "reason": "prefix_binding_mismatch"},
            {"type": "thinking_dropped", "path": "messages.3.content.0",
             "reason": "model_binding_mismatch"},
            {"type": "thinking_dropped", "path": "messages.5.content.1",
             "reason": "organization_binding_mismatch"},
            {"type": "thinking_mismatch_allowed", "path": "messages.7.content.0",
             "reason": "prefix_binding_mismatch"},
            {"type": "thinking_reordered", "reason": "a_future_reason"},
            {"path": "messages.9.content.0", "reason": "prefix_binding_mismatch"},
            "not an entry"
        ]);
        let entries = InputTransformation::list_from_evidence(report);
        let entry = |kind, path: Option<&str>, reason| InputTransformation {
            kind,
            path: path.map(str::to_owned),
            reason: Some(reason),
        };
        assert_eq!(
            entries,
            vec![
                entry(
                    InputTransformationKind::ThinkingDropped,
                    Some("messages.1.content.0"),
                    InputTransformationReason::PrefixBindingMismatch
                ),
                entry(
                    InputTransformationKind::ThinkingDropped,
                    Some("messages.3.content.0"),
                    InputTransformationReason::ModelBindingMismatch
                ),
                entry(
                    InputTransformationKind::ThinkingDropped,
                    Some("messages.5.content.1"),
                    InputTransformationReason::OrganizationBindingMismatch
                ),
                entry(
                    InputTransformationKind::ThinkingMismatchAllowed,
                    Some("messages.7.content.0"),
                    InputTransformationReason::PrefixBindingMismatch
                ),
                entry(
                    InputTransformationKind::Unrecognized("thinking_reordered".into()),
                    None,
                    InputTransformationReason::Unrecognized("a_future_reason".into())
                ),
            ]
        );
        assert_eq!(
            InputTransformationList(&entries[..2]).to_string(),
            "messages.1.content.0 thinking_dropped (prefix_binding_mismatch); \
             messages.3.content.0 thinking_dropped (model_binding_mismatch)"
        );
        for shape in [
            serde_json::json!({"type": "thinking_dropped"}),
            Value::Null,
            serde_json::json!("thinking_dropped"),
        ] {
            assert!(
                InputTransformation::list_from_evidence(shape.clone()).is_empty(),
                "{shape}"
            );
        }
    }
}
