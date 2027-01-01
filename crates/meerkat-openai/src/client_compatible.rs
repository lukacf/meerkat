//! OpenAI-compatible client for self-hosted endpoints.

// The bounded post-finish read below is compiled for wasm32 too, and the wasm
// shared glue behind `crate::tokio` provides cancellable `time::timeout`
// there. Native builds use the real tokio crate.
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use async_trait::async_trait;
use futures::StreamExt;
use meerkat_core::schema::{CompiledSchema, SchemaError};
use meerkat_core::{
    AssistantBlock, ContentBlock, HttpAuthorizationRequest, HttpAuthorizer, ImageData, Message,
    OutputSchema, Provider, ProviderStopDetail, StopReason, SystemNoticeBlock, SystemNoticeMessage,
    Usage,
};
use meerkat_llm_core::LlmError;
use meerkat_llm_core::{
    LlmClient, LlmDoneOutcome, LlmEvent, LlmRequest, LlmStream, PreparedLlmRequest, ToolCallBuffer,
};
use meerkat_llm_core::{http, streaming};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use crate::client::{
    OpenAiReplayProjectionMode, ensure_additional_properties_false,
    project_openai_replay_messages_for_capabilities,
};

/// How long the chat-completions stream keeps reading after a finish reason has
/// been latched, before it calls the end of the trailer.
///
/// Latching the stop reason (rather than spending it at `finish_reason`) is what
/// lets a usage-only SSE event that follows the finish event still be read. It
/// also extended the read window past the point where the turn is semantically
/// complete, and nothing else bounds that window: `meerkat-llm-core`'s HTTP
/// client carries no timeout, and the agent loop's stream-inactivity watchdog
/// re-arms on every yielded item - including the `WireLiveness` this adapter
/// emits for an SSE keepalive comment - so a server that comments forever after
/// the finish event is, to that watchdog, a healthy stream.
///
/// The window is measured from the latch instant and nothing re-arms it. That is
/// deliberate: post-latch there is exactly one thing left to wait for (the
/// accounting trailer and/or `[DONE]`), and keepalive bytes are not progress
/// toward it.
///
/// The value is bounded from BOTH sides, which is why it is 30s and not
/// something rounder:
///
/// - It must be long enough that no legitimate trailer is ever cut off. A
///   compliant server computes usage as bookkeeping and flushes it immediately
///   behind the finish event, so the only real cost is transport latency. If the
///   window did cut a trailer off, the turn would reach the commit with no
///   normalized accounting and fail there - the mirror of the P0 the latch
///   fixed. 30s is one to two orders of magnitude above any plausible trailer
///   latency.
/// - It must be strictly SHORTER than
///   [`meerkat_core::DEFAULT_STREAM_INACTIVITY_TIMEOUT`], and by a wide margin,
///   and no longer than half of any per-model window (config validation keeps
///   those at or above [`meerkat_core::MIN_MODEL_STREAM_INACTIVITY_TIMEOUT`]).
///   That watchdog re-arms on the finish-event chunk, so its window and this one
///   start at ~the same instant; if the two were equal, finish-then-silence
///   would be a coin flip between this adapter's non-destructive end-of-stream
///   and the agent loop's RETRYABLE `StreamStalled` - a retryable failure after
///   the answer already reached the caller, which is the exact user-visible
///   shape of the original P0. `post_finish_trailer_window_is_well_inside_the_stall_window`
///   guards the ordering.
///
/// Per-client override: [`OpenAiCompatibleClient::with_post_finish_trailer_window`].
pub const DEFAULT_POST_FINISH_TRAILER_WINDOW: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiCompatibleMode {
    Responses,
    ChatCompletions,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OpenAiCompatibleClientOptions {
    pub supports_temperature: bool,
    pub supports_thinking: bool,
    pub supports_reasoning: bool,
    pub supports_image_tool_results: bool,
}

/// OpenAI-compatible client for self-hosted servers.
pub struct OpenAiCompatibleClient {
    mode: OpenAiCompatibleMode,
    remote_model: String,
    bearer_token: Option<String>,
    authorizer: Option<Arc<dyn HttpAuthorizer>>,
    provider: Provider,
    base_url: String,
    /// The provider HTTP client, or why it could not be built. A failed
    /// build fails each request with that error instead of substituting a
    /// default client, whose redirect policy would follow redirects.
    http: Result<reqwest::Client, LlmError>,
    #[cfg(not(target_arch = "wasm32"))]
    checked_http: std::sync::OnceLock<Result<reqwest::Client, LlmError>>,
    responses_delegate: Option<crate::OpenAiClient>,
    supports_temperature: bool,
    supports_thinking: bool,
    supports_reasoning: bool,
    supports_image_input: bool,
    supports_image_tool_results: bool,
    post_finish_trailer_window: Duration,
    /// The credential was fixed when this client was built: a resolved
    /// static secret, or none for an authless server. There is then nothing
    /// to prepare before a controller request.
    static_credential: bool,
    /// The OpenAI backend this client speaks to, when it is one (a GitHub
    /// Copilot route); `None` for a self-hosted or other OpenAI-compatible
    /// server. Prompt-cache fields reach the wire only through a backend that
    /// has admitted them
    /// ([`meerkat_core::provider_matrix::OpenAiBackendKind::admits_prompt_cache_fields`]),
    /// so a server outside the OpenAI backend matrix receives none.
    openai_backend: Option<meerkat_core::provider_matrix::OpenAiBackendKind>,
    /// The self-hosted backend kind this client was built for; see
    /// [`Self::with_self_hosted_backend`].
    self_hosted_backend: Option<meerkat_core::provider_matrix::SelfHostedBackendKind>,
    /// The reasoning effort levels the operator declared for the model; see
    /// [`Self::with_operator_reasoning_effort_levels`].
    operator_reasoning_effort_levels:
        Option<Vec<meerkat_core::model_profile::capabilities::EffortLevel>>,
    /// GitHub Copilot's Chat Completions stream discipline; see
    /// [`Self::with_copilot_chat_stream`].
    copilot_chat_stream: bool,
}

impl OpenAiCompatibleClient {
    /// The provider HTTP client; a failed build fails the request.
    fn http(&self) -> Result<&reqwest::Client, LlmError> {
        self.http.as_ref().map_err(Clone::clone)
    }

    pub fn new(
        mode: OpenAiCompatibleMode,
        remote_model: String,
        base_url: String,
        bearer_token: Option<String>,
        supports_temperature: bool,
        supports_thinking: bool,
        supports_reasoning: bool,
    ) -> Self {
        Self::new_with_options(
            mode,
            remote_model,
            base_url,
            bearer_token,
            OpenAiCompatibleClientOptions {
                supports_temperature,
                supports_thinking,
                supports_reasoning,
                supports_image_tool_results: false,
            },
        )
    }

    pub fn new_with_options(
        mode: OpenAiCompatibleMode,
        remote_model: String,
        base_url: String,
        bearer_token: Option<String>,
        options: OpenAiCompatibleClientOptions,
    ) -> Self {
        let http = http::build_http_client_for_base_url(reqwest::Client::builder(), &base_url);
        let responses_delegate = matches!(mode, OpenAiCompatibleMode::Responses).then(|| {
            // The delegate speaks the public API's wire to this client's
            // server; it is not the public API. As an issuer of continuity
            // material it is a self-hosted server: the configured one this
            // client declares, or the one at this base URL.
            crate::OpenAiClient::new_with_optional_api_key_and_base_url(
                bearer_token.clone(),
                trim_v1_suffix(&base_url),
            )
            .into_self_hosted_delegate(None)
        });
        Self {
            mode,
            remote_model,
            bearer_token,
            authorizer: None,
            provider: Provider::SelfHosted,
            base_url,
            http,
            #[cfg(not(target_arch = "wasm32"))]
            checked_http: std::sync::OnceLock::new(),
            responses_delegate,
            supports_temperature: options.supports_temperature,
            supports_thinking: options.supports_thinking,
            supports_reasoning: options.supports_reasoning,
            supports_image_input: true,
            supports_image_tool_results: options.supports_image_tool_results,
            post_finish_trailer_window: DEFAULT_POST_FINISH_TRAILER_WINDOW,
            static_credential: false,
            openai_backend: None,
            self_hosted_backend: None,
            operator_reasoning_effort_levels: None,
            copilot_chat_stream: false,
        }
    }

    /// Declare which configured self-hosted server
    /// (`[self_hosted.servers.<id>]`) this client speaks to. Responses
    /// continuity material (encrypted reasoning, item and response ids) is
    /// replayed only to the issuer the process received it from; a declared
    /// server is that issuer by its id, whatever its base URL, and a client
    /// that declares none is the self-hosted server at its base URL.
    #[must_use]
    pub fn with_self_hosted_server(mut self, server: impl Into<String>) -> Self {
        let server = server.into();
        self.responses_delegate = self
            .responses_delegate
            .take()
            .map(|delegate| delegate.into_self_hosted_delegate(Some(server)));
        self
    }

    /// The issuer of this client's Responses continuity material; `None`
    /// for a Chat Completions client, whose wire carries none.
    pub fn continuity_issuer(&self) -> Option<meerkat_core::OpenAiContinuityIssuer> {
        self.responses_delegate
            .as_ref()
            .map(crate::OpenAiClient::continuity_issuer)
    }

    /// Give this client its own record of what it received from which
    /// issuer, in place of the one every client of the process shares (see
    /// [`crate::OpenAiClient::with_continuity_ledger`]).
    #[must_use]
    pub fn with_continuity_ledger(
        mut self,
        ledger: Arc<meerkat_core::OpenAiContinuityLedger>,
    ) -> Self {
        self.responses_delegate = self
            .responses_delegate
            .take()
            .map(|delegate| delegate.with_continuity_ledger(ledger));
        self
    }

    /// For GitHub Copilot's Chat Completions routes only. A stream counts
    /// as a completed turn only once a choice names a finish reason: one
    /// that ends without it, at the end of the body or at `[DONE]`, fails
    /// with the retryable [`LlmError::IncompleteResponse`] and commits
    /// nothing. Only the first choice is read: a stream that carries another
    /// choice index fails the same way, instead of having it merged into the
    /// answer or dropped from it. Other routes are unchanged.
    #[must_use]
    pub fn with_copilot_chat_stream(mut self) -> Self {
        self.copilot_chat_stream = true;
        self
    }

    /// Declare the OpenAI backend this client speaks to (a GitHub Copilot
    /// route). Whether its requests carry prompt-cache fields is that
    /// backend's admission.
    #[must_use]
    pub fn with_openai_backend(
        mut self,
        backend: meerkat_core::provider_matrix::OpenAiBackendKind,
    ) -> Self {
        self.openai_backend = Some(backend);
        self
    }

    /// Declare the self-hosted backend kind this client was built for: the
    /// backend of the connection that resolved its server (`self_hosted` or
    /// `openai_compatible`). The client reports it as its route
    /// (`LlmClient::reasoning_route`) and nothing else reads it: no request
    /// changes with it. A client declared for an OpenAI backend
    /// ([`Self::with_openai_backend`]) reports that backend instead.
    #[must_use]
    pub fn with_self_hosted_backend(
        mut self,
        backend: meerkat_core::provider_matrix::SelfHostedBackendKind,
    ) -> Self {
        self.self_hosted_backend = Some(backend);
        self
    }

    /// The reasoning effort levels the operator declared for this client's
    /// model (`[self_hosted.models.<id>] reasoning_effort_levels`, as the
    /// model registry holds them), or `None` when the operator declared
    /// none. The client reports them with its route, as it was given them,
    /// and nothing else reads them: no request changes with them.
    #[must_use]
    pub fn with_operator_reasoning_effort_levels(
        mut self,
        levels: Option<Vec<meerkat_core::model_profile::capabilities::EffortLevel>>,
    ) -> Self {
        self.operator_reasoning_effort_levels = levels;
        self
    }

    fn admits_prompt_cache_fields(&self) -> bool {
        self.openai_backend.is_some_and(
            meerkat_core::provider_matrix::OpenAiBackendKind::admits_prompt_cache_fields,
        )
    }

    /// Declare that this client's credential was fixed when it was built (a
    /// resolved static secret, or none for an authless server) and that no
    /// authorizer will refresh it: controller credential preparation then
    /// has nothing to do. A client with an authorizer still prepares
    /// through it.
    #[must_use]
    pub fn with_static_credential(mut self) -> Self {
        self.static_credential = true;
        self
    }

    pub fn with_authorizer(mut self, authorizer: Arc<dyn HttpAuthorizer>) -> Self {
        self.responses_delegate = self
            .responses_delegate
            .take()
            .map(|delegate| delegate.with_authorizer(authorizer.clone()));
        self.authorizer = Some(authorizer);
        self
    }

    pub fn with_provider(mut self, provider: Provider) -> Self {
        self.provider = provider;
        self
    }

    #[must_use]
    pub fn with_image_input_support(mut self, supports_image_input: bool) -> Self {
        self.supports_image_input = supports_image_input;
        self
    }

    /// Override how long the chat-completions stream is read after a finish
    /// reason has been latched.
    ///
    /// See [`DEFAULT_POST_FINISH_TRAILER_WINDOW`] for what the window bounds and
    /// why its default sits where it does. Shortening it trades trailer patience
    /// for a tighter bound on a completed-but-unclosed stream; a value that is
    /// too short surfaces as turns that complete with no accounting evidence,
    /// which the commit path rejects.
    #[must_use]
    pub fn with_post_finish_trailer_window(mut self, window: Duration) -> Self {
        self.post_finish_trailer_window = window;
        self
    }

    /// Remove from `diagnostic`, text a response carried, the credentials
    /// that signed the request: the authorizer's, and this client's own
    /// static bearer, which is sent with or without an authorizer. A
    /// provider, proxy or gateway can echo the request's headers in an
    /// error.
    fn redact_diagnostic(&self, diagnostic: &mut String) {
        if let Some(authorizer) = &self.authorizer {
            authorizer.redact_response_diagnostic(diagnostic);
            if self.bearer_token.is_none() {
                return;
            }
        }
        meerkat_core::redact::redact_credentials(diagnostic, |visit| {
            if let Some(bearer_token) = &self.bearer_token {
                visit(bearer_token);
            }
        });
    }

    /// `error` with every field that can carry provider text redacted as
    /// [`Self::redact_diagnostic`] does; its class is kept.
    fn redacted_error(&self, mut error: LlmError) -> LlmError {
        error.redact_diagnostics(|message| self.redact_diagnostic(message));
        error
    }

    fn chat_completions_endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    fn request_with_remote_model(&self, mut request: LlmRequest) -> LlmRequest {
        use meerkat_core::lifecycle::run_primitive::{OpenAiProviderTag, ProviderTag};
        request.model.clone_from(&self.remote_model);
        let mut tag = match request.provider_params.take() {
            Some(ProviderTag::OpenAi(t)) => t,
            Some(_) => OpenAiProviderTag::default(),
            None => OpenAiProviderTag::default(),
        };
        tag.supports_temperature_override = Some(self.supports_temperature);
        tag.supports_reasoning_override = Some(self.supports_reasoning);
        // The Responses delegate speaks the public API's wire to this
        // client's server, which admits the fields only as this client's
        // backend does.
        if !self.admits_prompt_cache_fields() {
            crate::client::clear_prompt_cache_fields(&mut tag);
        }
        request.provider_params = Some(ProviderTag::OpenAi(tag));
        request
    }

    fn map_send_error(error: reqwest::Error) -> LlmError {
        if error.is_timeout() {
            LlmError::NetworkTimeout { duration_ms: 30000 }
        } else if Self::is_connection_error(&error) {
            LlmError::ConnectionReset
        } else {
            LlmError::Unknown {
                message: error.to_string(),
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn is_connection_error(error: &reqwest::Error) -> bool {
        error.is_connect() || crate::client::connection_broke(error)
    }

    #[cfg(target_arch = "wasm32")]
    fn is_connection_error(_error: &reqwest::Error) -> bool {
        false
    }

    fn content_block_to_chat_part(block: &ContentBlock) -> Value {
        match block {
            ContentBlock::Text { text } => serde_json::json!({
                "type": "text",
                "text": text
            }),
            ContentBlock::Image { media_type, data } => match data {
                ImageData::Inline { data } => serde_json::json!({
                    "type": "image_url",
                    "image_url": {
                        "url": format!("data:{media_type};base64,{data}")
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

    fn system_notice_chat_content(notice: &SystemNoticeMessage) -> Value {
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
                        parts.extend(content.iter().map(Self::content_block_to_chat_part));
                    } else {
                        // The content's text is part of the notice text;
                        // only its media follows it.
                        for content_block in content {
                            if matches!(
                                content_block,
                                ContentBlock::Image { .. } | ContentBlock::Video { .. }
                            ) {
                                parts.push(Self::content_block_to_chat_part(content_block));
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

    /// Build the Chat Completions request body.
    ///
    /// Public but hidden: the integration matrix in `meerkat-integration-tests`
    /// runs every built-in tool definition through this exact builder (the
    /// `openai_compatible` transport path). It is not a supported host API.
    #[doc(hidden)]
    pub fn build_chat_completions_body(&self, request: &LlmRequest) -> Result<Value, LlmError> {
        let wire_tag =
            crate::client::admitted_openai_tag(request, self.admits_prompt_cache_fields());
        let tag = wire_tag.as_deref();
        let author_explicit_breakpoints = tag.is_some_and(|tag| {
            tag.prompt_cache_enabled != Some(false)
                && tag.prompt_cache_options.is_some_and(|options| {
                    options.mode
                        == Some(
                            meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode::Explicit,
                        )
                })
        });
        let messages = Self::convert_to_chat_messages_with_cache(
            &request.messages,
            author_explicit_breakpoints,
        )?;
        let mut body = serde_json::json!({
            "model": self.remote_model,
            "messages": null,
            "stream": true,
            "stream_options": { "include_usage": true },
            "max_completion_tokens": request.max_tokens,
        });
        // Move the already rendered transcript without serializing every
        // message into a second tree of JSON values.
        body["messages"] = Value::Array(messages);

        if self.supports_temperature
            && let Some(temp) = request.temperature
            && let Some(num) = serde_json::Number::from_f64(temp as f64)
        {
            body["temperature"] = Value::Number(num);
        }

        if !request.tools.is_empty() {
            let tools = request
                .tools
                .iter()
                .map(|tool| -> Result<Value, LlmError> {
                    let parameters = crate::tool_schema::openai_tool_parameters(
                        tool,
                        self.provider == Provider::SelfHosted,
                    )?;
                    let mut function_tool = serde_json::json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": null
                        }
                    });
                    // Move rewritten schemas and clone borrowed ones directly. Keep
                    // the field in its original position for ordered JSON maps.
                    function_tool["function"]["parameters"] = parameters.into_owned();
                    Ok(function_tool)
                })
                .collect::<Result<Vec<Value>, LlmError>>()?;
            body["tools"] = Value::Array(tools);
        }

        // Chat Completions `tool_choice`; `Auto` sends nothing (as before).
        request.validate_tool_choice(self.provider.as_str())?;
        match &request.tool_choice {
            meerkat_core::ToolChoice::Auto => {}
            meerkat_core::ToolChoice::Required => {
                body["tool_choice"] = Value::String("required".to_owned());
            }
            meerkat_core::ToolChoice::None => {
                body["tool_choice"] = Value::String("none".to_owned());
            }
            meerkat_core::ToolChoice::Tool { name } => {
                body["tool_choice"] =
                    serde_json::json!({"type": "function", "function": {"name": name}});
            }
        }

        if let Some(tag) = tag {
            if tag.prompt_cache_enabled == Some(false) {
                // Stable Meerkat opt-out. This remains authoritative over
                // compatible Chat Completions breakpoint authoring.
                body["prompt_cache_options"] = serde_json::json!({"mode": "explicit"});
            } else {
                if let Some(key) = tag.prompt_cache_key.as_ref() {
                    body["prompt_cache_key"] = Value::String(key.clone());
                }
                if let Some(retention) = tag.prompt_cache_retention {
                    body["prompt_cache_retention"] = Value::String(
                        match retention {
                            meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheRetention::InMemory => "in_memory",
                            meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheRetention::TwentyFourHours => "24h",
                        }
                        .to_string(),
                    );
                }
                if let Some(options) = tag.prompt_cache_options {
                    body["prompt_cache_options"] =
                        serde_json::to_value(options).map_err(|error| {
                            LlmError::InvalidRequest {
                                message: format!("invalid prompt_cache_options: {error}"),
                            }
                        })?;
                } else if tag.prompt_cache_enabled == Some(true) {
                    body["prompt_cache_options"] = serde_json::json!({"mode": "implicit"});
                }
            }
            if self.supports_reasoning {
                if let Some(reasoning) = tag.reasoning.as_ref() {
                    let v = reasoning.as_value();
                    if v.is_object() {
                        body["reasoning"] = v;
                    }
                }
                if let Some(effort) = tag.reasoning_effort {
                    let s = effort.as_legacy_str();
                    if !body["reasoning"].is_object() {
                        body["reasoning"] = serde_json::json!({});
                    }
                    body["reasoning"]["effort"] = Value::String(s.to_string());
                    body["reasoning_effort"] = Value::String(s.to_string());
                }
                if self.supports_thinking
                    && let Some(chat_template_kwargs) = tag.chat_template_kwargs.as_ref()
                {
                    body["chat_template_kwargs"] = chat_template_kwargs.as_value();
                }
                if self.supports_thinking
                    && let Some(thinking) = tag.thinking.as_ref()
                {
                    body["thinking"] = thinking.as_value();
                }
            } else if tag.reasoning_effort_resolved
                && let Some(effort) = tag.reasoning_effort
            {
                // A level that was resolved for this request's route is sent
                // or refused, never dropped. This client was built for a
                // model without reasoning support, so its body has no place
                // for the level. A level without the marker (a caller's raw
                // param, or the level a reasoning preference lowered for
                // this wire) is still dropped here, as it always was.
                return Err(LlmError::InvalidRequest {
                    message: format!(
                        "reasoning effort '{}' was resolved for this request, but this client \
                         was built for a model without reasoning support and cannot send it",
                        effort.as_legacy_str()
                    ),
                });
            }
            if let Some(output_schema) = tag.structured_output.as_ref() {
                let compiled =
                    self.compile_schema(output_schema)
                        .map_err(|e| LlmError::InvalidRequest {
                            message: e.to_string(),
                        })?;
                body["response_format"] = serde_json::json!({
                    "type": "json_schema",
                    "json_schema": {
                        "name": output_schema.name.as_deref().unwrap_or("output"),
                        "schema": compiled.schema,
                        "strict": output_schema.strict
                    }
                });
            }
        }

        Ok(body)
    }

    fn author_chat_content_breakpoint(content: &mut Value) -> bool {
        if let Some(parts) = content.as_array_mut() {
            for part in parts.iter_mut().rev() {
                if matches!(
                    part.get("type").and_then(Value::as_str),
                    Some("text" | "image_url" | "input_audio" | "file" | "refusal")
                ) {
                    part["prompt_cache_breakpoint"] = serde_json::json!({"mode": "explicit"});
                    return true;
                }
            }
            return false;
        }
        if let Some(text) = content
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
        {
            *content = serde_json::json!([{
                "type": "text",
                "text": text,
                "prompt_cache_breakpoint": {"mode": "explicit"}
            }]);
            return true;
        }
        false
    }

    #[cfg(test)]
    fn convert_to_chat_messages(messages: &[Message]) -> Result<Vec<Value>, LlmError> {
        Self::convert_to_chat_messages_with_cache(messages, false)
    }

    fn convert_to_chat_messages_with_cache(
        messages: &[Message],
        author_explicit_breakpoints: bool,
    ) -> Result<Vec<Value>, LlmError> {
        let mut out = Vec::new();
        for message in messages {
            match message {
                Message::System(system) => {
                    out.push(serde_json::json!({
                        "role": "system",
                        "content": system.content
                    }));
                }
                Message::SystemNotice(notice) => {
                    out.push(serde_json::json!({
                        "role": "user",
                        "content": Self::system_notice_chat_content(notice)
                    }));
                    if author_explicit_breakpoints && let Some(message) = out.last_mut() {
                        Self::author_chat_content_breakpoint(&mut message["content"]);
                    }
                }
                Message::User(user) => {
                    if meerkat_core::has_non_text_content(&user.content) {
                        let content: Vec<Value> = user
                            .content
                            .iter()
                            .map(Self::content_block_to_chat_part)
                            .collect();
                        out.push(serde_json::json!({
                            "role": "user",
                            "content": content
                        }));
                    } else {
                        out.push(serde_json::json!({
                            "role": "user",
                            "content": user.text_content()
                        }));
                    }
                    if author_explicit_breakpoints && let Some(message) = out.last_mut() {
                        Self::author_chat_content_breakpoint(&mut message["content"]);
                    }
                }
                Message::BlockAssistant(assistant) => {
                    let mut text_parts = Vec::new();
                    let mut tool_calls = Vec::new();
                    for block in &assistant.blocks {
                        match block {
                            AssistantBlock::Text { text, .. } => {
                                // Display text and spoken transcripts both
                                // replay as plain assistant text on the
                                // Chat Completions–compatible surface.
                                if !text.is_empty() {
                                    text_parts.push(text.clone());
                                }
                            }
                            AssistantBlock::Transcript { text, source, .. } => {
                                if !text.is_empty() {
                                    text_parts.push(source.text_for_model(text).into_owned());
                                }
                            }
                            AssistantBlock::ToolUse { id, name, args, .. } => {
                                tool_calls.push(serde_json::json!({
                                    "id": id,
                                    "type": "function",
                                    "function": {
                                        "name": name,
                                        "arguments": args.get(),
                                    }
                                }));
                            }
                            _ => {}
                        }
                    }
                    out.push(serde_json::json!({
                        "role": "assistant",
                        "content": if text_parts.is_empty() {
                            Value::Null
                        } else {
                            Value::String(text_parts.join("\n"))
                        },
                        "tool_calls": tool_calls
                    }));
                }
                Message::ToolResults { results, .. } => {
                    let first_result_message = out.len();
                    for result in results {
                        out.push(serde_json::json!({
                            "role": "tool",
                            "tool_call_id": result.tool_use_id,
                            "content": result.text_content()
                        }));
                    }
                    if author_explicit_breakpoints {
                        for message in out[first_result_message..].iter_mut().rev() {
                            if Self::author_chat_content_breakpoint(&mut message["content"]) {
                                break;
                            }
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn apply_auth(
        &self,
        request: reqwest::RequestBuilder,
        content_type: &'static str,
    ) -> Result<reqwest::RequestBuilder, LlmError> {
        let request = request.header("Content-Type", content_type);
        match &self.bearer_token {
            Some(token) => Ok(request.header(
                "Authorization",
                http::sensitive_header_value(&format!("Bearer {token}"))?,
            )),
            None => Ok(request),
        }
    }

    async fn apply_dynamic_auth_with_receipt(
        &self,
        request: reqwest::RequestBuilder,
        method: &'static str,
        url: &str,
        content_type: &'static str,
        content: meerkat_core::HttpAuthorizationContent,
    ) -> Result<
        (
            reqwest::RequestBuilder,
            meerkat_core::HttpAuthorizationReceipt,
        ),
        LlmError,
    > {
        let mut request = self.apply_auth(request, content_type)?;
        let receipt = if let Some(authorizer) = &self.authorizer {
            let mut headers = Vec::new();
            authorizer
                .append_content_headers(content, &mut headers)
                .map_err(|error| LlmError::AuthenticationFailed {
                    message: error.to_string(),
                })?;
            let receipt = authorizer
                .authorize_with_receipt(&mut HttpAuthorizationRequest {
                    method,
                    url,
                    headers: &mut headers,
                })
                .await
                .map_err(LlmError::from_authorizer)?;
            for (name, value) in headers {
                request = request.header(name, http::sensitive_header_value(&value)?);
            }
            receipt
        } else {
            meerkat_core::HttpAuthorizationReceipt::untracked()
        };
        Ok((request, receipt))
    }

    async fn apply_dynamic_auth(
        &self,
        request: reqwest::RequestBuilder,
        method: &'static str,
        url: &str,
        content_type: &'static str,
    ) -> Result<reqwest::RequestBuilder, LlmError> {
        self.apply_dynamic_auth_with_receipt(
            request,
            method,
            url,
            content_type,
            meerkat_core::HttpAuthorizationContent::default(),
        )
        .await
        .map(|(request, _)| request)
    }

    fn parse_chat_completions_line(line: &str) -> Result<ChatCompletionsLine, LlmError> {
        if let Some(data) = line
            .strip_prefix("data: ")
            .or_else(|| line.strip_prefix("data:"))
        {
            if data == "[DONE]" {
                return Ok(ChatCompletionsLine::Done);
            }
            // Check for an error envelope BEFORE decoding as a chunk. With
            // `choices` defaulted, an error envelope decodes as a perfectly
            // valid empty chunk and would be ignored - turning a dead server
            // into a successful turn with truncated output.
            if let Ok(envelope) = serde_json::from_str::<ChatCompletionsErrorEnvelope>(data)
                && let Some(message) = envelope.into_message()
            {
                return Ok(ChatCompletionsLine::ServerError { message });
            }
            serde_json::from_str(data)
                .map(ChatCompletionsLine::Chunk)
                .map_err(|err| LlmError::StreamParseError {
                    message: format!("failed to parse chat completions chunk: {err}; line={data}"),
                })
        } else {
            Ok(ChatCompletionsLine::Ignored)
        }
    }
}

fn trim_v1_suffix(base_url: &str) -> String {
    base_url
        .trim_end_matches('/')
        .trim_end_matches("/v1")
        .to_string()
}

impl OpenAiCompatibleClient {
    async fn send_chat_request(
        &self,
        url: &str,
        body: &Value,
        content: meerkat_core::HttpAuthorizationContent,
        prepared: Option<&PreparedLlmRequest>,
        diagnostics: &mut Vec<LlmEvent>,
    ) -> Result<(reqwest::Response, meerkat_core::HttpAuthorizationReceipt), LlmError> {
        if prepared.is_some_and(|request| request.authorization().is_some()) {
            http::validate_authorization_base_url(&self.base_url)?;
        }
        let check = crate::client::prepare_wire_authorization(prepared, url, body)?;
        #[cfg(not(target_arch = "wasm32"))]
        let http = if check.is_some() {
            self.checked_http
                .get_or_init(|| {
                    http::build_checked_http_client_for_base_url(
                        reqwest::Client::builder(),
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
        let (request_builder, receipt) = self
            .apply_dynamic_auth_with_receipt(
                http.post(url),
                "POST",
                url,
                "application/json",
                content,
            )
            .await?;
        let request = request_builder
            .json(body)
            .build()
            .map_err(Self::map_send_error)?;
        let response = http::execute_with_authorization_counted(
            http,
            request,
            check.as_ref(),
            diagnostics,
            prepared.and_then(PreparedLlmRequest::model_request_counter),
            Self::map_send_error,
        )
        .await?;
        Ok((response, receipt))
    }

    fn stream_request<'a>(
        &'a self,
        request: &'a LlmRequest,
        prepared: Option<&'a PreparedLlmRequest>,
    ) -> LlmStream<'a> {
        match self.mode {
            OpenAiCompatibleMode::Responses => {
                let Some(delegate) = self.responses_delegate.as_ref() else {
                    let inner: LlmStream<'a> = Box::pin(futures::stream::once(async {
                        Err(LlmError::InvalidRequest {
                            message: "responses mode requires a configured delegate client"
                                .to_string(),
                        })
                    }));
                    return inner;
                };
                let inner: LlmStream<'a> = Box::pin(async_stream::try_stream! {
                    let messages = self.project_replay_messages_for(
                        &request.messages,
                        self.decided_continuity(prepared).as_ref(),
                    )?;
                    let translated =
                        self.request_with_remote_model(request.clone_with_messages(messages));
                    let lowered;
                    let mut stream = if let Some(prepared) = prepared {
                        lowered = prepared.with_lowered_request(translated);
                        delegate.stream_prepared(&lowered)
                    } else {
                        delegate.stream(&translated)
                    };
                    while let Some(event) = stream.next().await {
                        match event? {
                            LlmEvent::UsageUpdate { usage } => {
                                let raw = usage.as_usage().clone();
                                let accounting =
                                    meerkat_core::ProviderTokenAccounting::openai_compatible_for(
                                        self.provider,
                                        &request.model,
                                        raw.input_tokens,
                                    );
                                yield LlmEvent::UsageUpdate {
                                    usage: meerkat_core::TurnUsage::new(raw, accounting),
                                };
                            }
                            other => yield other,
                        }
                    }
                });
                streaming::redact_stream_errors(
                    streaming::ensure_terminal_done(inner),
                    move |diagnostic: &mut String| self.redact_diagnostic(diagnostic),
                )
            }
            OpenAiCompatibleMode::ChatCompletions => {
                let inner: LlmStream<'a> = Box::pin(async_stream::try_stream! {
                    let projected_request = request.clone_with_messages(
                        self.project_replay_messages(&request.messages)?,
                    );
                    let body = self.build_chat_completions_body(&projected_request)?;
                    let content = meerkat_core::HttpAuthorizationContent {
                        has_images: projected_request.has_images(),
                        initiator: prepared.map_or_else(
                            || projected_request.initiator(),
                            PreparedLlmRequest::initiator,
                        ),
                    };
                    let url = self.chat_completions_endpoint();
                    let mut diagnostics = Vec::new();
                    let response = self
                        .send_chat_request(&url, &body, content, prepared, &mut diagnostics)
                        .await;
                    for diagnostic in diagnostics.drain(..) { yield diagnostic; }
                    let (mut response, receipt) = response?;

                    let mut status_code = response.status().as_u16();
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
                            .send_chat_request(&url, &body, content, prepared, &mut diagnostics)
                            .await;
                        for diagnostic in diagnostics.drain(..) { yield diagnostic; }
                        let (retry_response, retry_receipt) = retried?;
                        response = retry_response;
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
                    let dispatch = http::response_model_request_dispatch(&response);
                    let stream_result = if (200..=299).contains(&status_code) {
                        Ok(response.bytes_stream())
                    } else {
                        let headers = response.headers().clone();
                        let text = response.text().await.unwrap_or_default();
                        // Classified from the body as received, then
                        // redacted: what the redaction removes can never
                        // change the error's class.
                        Err(self.redacted_error(LlmError::from_http_response(
                            status_code,
                            text,
                            &headers,
                        )))
                    };
                    let mut stream = stream_result?;
                    let mut lines = meerkat_llm_core::streaming::Utf8LineBuffer::with_capacity(512);
                    let mut tool_buffers = ChatToolBuffers::default();
                    let mut reasoning_text = String::new();
                    // `finish_reason` and the `stream_options.include_usage`
                    // accounting are not required to share one SSE event. vLLM
                    // emits the finish event, then a usage-only event with an
                    // empty `choices`, then `[DONE]`; other OpenAI-compatible
                    // servers co-locate usage with the finish event. Both
                    // chunkings are legal, so the derived stop reason is latched
                    // here rather than spent immediately: the terminal `Done`
                    // stops the consuming wrapper, and emitting it at
                    // `finish_reason` would discard the very accounting this
                    // request asked for. The latch is spent exactly once, by
                    // the terminal emission below.
                    let mut latched_stop: Option<LatchedChatStop> = None;
                    // A refusal the model streams in `delta.refusal`: never
                    // answer text, it ends the response as a refusal.
                    let mut refusal_text = String::new();
                    let mut saw_done_sentinel = false;
                    let trailer_window = self.post_finish_trailer_window;

                    'consume: loop {
                        // POST-LATCH, THE WAIT FOR THE NEXT CHUNK IS BOUNDED.
                        //
                        // Pre-latch it is not, and must not be: the model may
                        // legitimately think for a long time before emitting
                        // anything, and a bound there is a different policy with
                        // a different owner (the agent loop's call timeout and
                        // stream-inactivity watchdog). Post-latch the turn is
                        // already semantically complete and exactly one thing is
                        // outstanding - the accounting trailer and/or `[DONE]` -
                        // so an unbounded wait here is an unbounded wait for a
                        // finished turn. Nothing else closes it: the shared HTTP
                        // client carries no timeout, and a server emitting SSE
                        // keepalive comments forever re-arms the agent loop's
                        // watchdog through the `WireLiveness` below, so the
                        // liveness signal meant to prove the stream is healthy is
                        // what would keep it hanging.
                        //
                        // ONE budget measured from the latch, not a per-chunk
                        // idle window: keepalive bytes are not progress toward
                        // the trailer, so they must not buy more time.
                        let next = match &latched_stop {
                            None => stream.next().await,
                            Some(finished) => {
                                let remaining =
                                    trailer_window.saturating_sub(finished.at.elapsed());
                                match tokio::time::timeout(remaining, stream.next()).await {
                                    Ok(next) => next,
                                    // EXPIRY IS END OF STREAM, NOT TURN FAILURE
                                    // - the same rule the post-latch read and
                                    // parse faults follow. The model finished and
                                    // its answer already reached the caller, so
                                    // there is nothing here to invalidate;
                                    // failing would turn a delivered turn into a
                                    // retryable one. Nothing is laundered
                                    // either: no accounting is minted or
                                    // substituted, so a trailer that never
                                    // arrived is still absent when the commit
                                    // path looks for it.
                                    Err(_) => break 'consume,
                                }
                            }
                        };
                        let Some(chunk) = next else {
                            break 'consume;
                        };
                        // Latching the stop reason extended the read window past
                        // the finish event, so bytes this adapter never used to
                        // read are now load-bearing. Post-latch, a transport
                        // fault is END OF STREAM, not turn failure: the model
                        // already finished and its answer already reached the
                        // caller, so failing here would convert a complete turn
                        // into a RETRYABLE `ConnectionReset` - answer streams,
                        // turn fails, retry answers again. That is the exact
                        // shape of the P0 this latch was added to fix, on a new
                        // trigger (truncated body, proxy drop, ingress idle
                        // close). Nothing is laundered: if usage never arrived,
                        // the absent-accounting path downstream still owns that
                        // verdict.
                        let chunk = match chunk {
                            Ok(chunk) => chunk,
                            Err(_) if latched_stop.is_some() => break 'consume,
                            Err(_) => Err(LlmError::ConnectionReset)?,
                        };
                        lines.push(&chunk);

                        let chunk_yielded = std::cell::Cell::new(false);
                        let mut chunk_consumed_line = false;
                        while let Some(line) = lines.next_line() {
                            chunk_consumed_line = true;
                            // A line that is not valid UTF-8 is undecodable
                            // like any other: it fails the turn before the
                            // stop is latched and ends the stream after it.
                            let line = match line {
                                Ok(line) => line,
                                Err(_) if latched_stop.is_some() => break 'consume,
                                Err(err) => Err(err)?,
                            };
                            let line = line.trim();
                            let should_process = !line.is_empty() && !line.starts_with(':');
                            let parsed = if should_process {
                                Self::parse_chat_completions_line(line)
                            } else {
                                Ok(ChatCompletionsLine::Ignored)
                            };

                            // Post-latch, an undecodable line is also end of
                            // stream rather than turn failure. The original
                            // rationale here was that the undecodable line is
                            // probably the usage event, so failing preserves a
                            // diagnosis - but a server is free to emit keepalive
                            // text or `{"choices":null,...}` after the finish
                            // event, and both are ordinary. Failing a completed,
                            // already-delivered turn to preserve a diagnosis
                            // trades a real outage for a log line. If usage
                            // genuinely never arrived, that fact is owned
                            // downstream where it can be reported without
                            // destroying the turn.
                            let parsed = match parsed {
                                Ok(parsed) => parsed,
                                Err(_) if latched_stop.is_some() => break 'consume,
                                Err(err) => Err(err)?,
                            };
                            let event = match parsed {
                                ChatCompletionsLine::Ignored => continue,
                                // A provider error BEFORE the stop reason is
                                // latched invalidates the turn: the model had
                                // not finished, so whatever text reached the
                                // caller is truncated and must not be presented
                                // as a complete answer. AFTER the latch the
                                // model already finished and its answer already
                                // landed, so a late server error - an engine
                                // tearing down after completing the request -
                                // invalidates nothing and ends the stream.
                                ChatCompletionsLine::ServerError { message } => {
                                    if latched_stop.is_some() {
                                        break 'consume;
                                    }
                                    Err(LlmError::StreamParseError {
                                        message: format!("provider error event: {message}"),
                                    })?
                                }
                                ChatCompletionsLine::Done => {
                                    // The protocol's terminal sentinel closes
                                    // the turn without waiting for the server
                                    // to drop the connection.
                                    saw_done_sentinel = true;
                                    break 'consume;
                                }
                                ChatCompletionsLine::Chunk(event) => event,
                            };

                            if let Some(event_usage) = event.usage {
                                let (output_tokens, reasoning_tokens) =
                                    chat_output_and_reasoning(&event_usage);
                                let usage = Usage {
                                    input_tokens: event_usage.prompt_tokens.unwrap_or(0),
                                    output_tokens,
                                    cache_creation_tokens: event_usage
                                        .prompt_tokens_details
                                        .as_ref()
                                        .and_then(|details| details.cache_write_tokens),
                                    cache_read_tokens: event_usage
                                        .prompt_tokens_details
                                        .as_ref()
                                        .and_then(|details| details.cached_tokens),
                                    reasoning_tokens,
                                    provider_accounting: Some(
                                        meerkat_core::ProviderTokenAccounting::openai_compatible_for(
                                            self.provider,
                                            &request.model,
                                            event_usage.prompt_tokens.unwrap_or(0),
                                        ),
                                    ),
                                };
                                if let Some(dispatch) = &dispatch {
                                    let mut report = meerkat_core::ModelRequestTokenUsage::new(event_usage.prompt_tokens, event_usage.completion_tokens);
                                    report.total_tokens = event_usage.total_tokens;
                                    report.cache_read_tokens = usage.cache_read_tokens;
                                    report.cache_creation_tokens = usage.cache_creation_tokens;
                                    report.reasoning_tokens = reasoning_tokens;
                                    dispatch.record_reported_usage(report);
                                }
                                chunk_yielded.set(true);
                                yield LlmEvent::UsageUpdate {
                                    usage: meerkat_core::TurnUsage::try_from_usage(usage)
                                        .map_err(|error| LlmError::Unknown {
                                            message: error.to_string(),
                                        })?,
                                };
                            }

                            // We ask for one completion. Tool indices have
                            // meaning only within that choice. Never combine
                            // the name from one alternative with another's
                            // arguments, even if both omit their index.
                            if latched_stop.is_none() && event.choices.len() > 1 {
                                Err::<(), _>(LlmError::IncompleteResponse {
                                    message: "chat stream carried multiple choices for a single completion".into(),
                                })?;
                            }
                            for choice in event.choices {
                                // Copilot also checks indices after finish.
                                if self.copilot_chat_stream
                                    && let Some(index) = choice.index.filter(|index| *index != 0)
                                {
                                    Err::<(), _>(LlmError::IncompleteResponse {
                                        message: format!(
                                            "GitHub Copilot chat stream carried choice {index}; only choice 0 is read"
                                        ),
                                    })?;
                                }
                                // The turn is terminal once a finish
                                // reason has been latched. A compliant
                                // server sends only usage and `[DONE]`
                                // after it, and choice content past the
                                // finish event was never part of the
                                // observable turn: the terminal-done
                                // wrapper truncated it. Deferring `Done`
                                // must not start admitting it.
                                if latched_stop.is_some() {
                                    continue;
                                }
                                if choice.index.is_some_and(|index| index != 0) {
                                    Err::<(), _>(LlmError::IncompleteResponse {
                                        message: "chat stream carried a choice other than choice 0".into(),
                                    })?;
                                }
                                if let Some(delta) = choice.delta {
                                    // REASONING BEFORE CONTENT, and the order is load-bearing.
                                    //
                                    // A single delta may carry BOTH fields - what an
                                    // OpenAI-compatible server emits on the reasoning-to-content
                                    // transition, and vLLM does. The reasoning in such a chunk was
                                    // produced BEFORE the content beside it, so emitting content
                                    // first reverses them and the operator sees the two channels
                                    // shuffled together. Nothing downstream can repair it: by then
                                    // the interleaving IS the stream.
                                    let reasoning_delta = delta
                                        .reasoning_content
                                        .as_ref()
                                        .or(delta.reasoning.as_ref())
                                        .or(delta.thinking.as_ref());
                                    if let Some(reasoning) = reasoning_delta
                                        && !reasoning.is_empty()
                                    {
                                        reasoning_text.push_str(reasoning);
                                        chunk_yielded.set(true);
                                        yield LlmEvent::ReasoningDelta {
                                            delta: reasoning.clone(),
                                        };
                                    }
                                    if let Some(content) = delta.content
                                        && !content.is_empty()
                                    {
                                        chunk_yielded.set(true);
                                        yield LlmEvent::TextDelta {
                                            delta: content,
                                            meta: None,
                                        };
                                    }
                                    if let Some(Value::String(refusal)) = delta.refusal {
                                        refusal_text.push_str(&refusal);
                                    }
                                    if let Some(tool_calls) = delta.tool_calls {
                                        if tool_calls.len() > 1 && tool_calls.iter().any(|call| call.index.is_none()) {
                                            Err::<(), _>(LlmError::StreamParseError {
                                                message: "chat stream omitted an index among parallel tool calls".into(),
                                            })?;
                                        }
                                        for tool_call in tool_calls {
                                            if let Some(delta) = tool_buffers.push(tool_call)? {
                                                chunk_yielded.set(true);
                                                yield delta;
                                            }
                                        }
                                    }
                                }

                                if let Some(finish_reason) = choice.finish_reason {
                                    let (mut stop_reason, stop_detail) = chat_finish_stop(
                                        finish_reason.as_str(),
                                        std::mem::take(&mut refusal_text),
                                    )?;
                                    let calls = std::mem::take(&mut tool_buffers).finish(stop_reason)?;
                                    let completed_a_call = !calls.is_empty();
                                    for CompletedChatToolCall { tool_call, deferred_delta } in calls {
                                        chunk_yielded.set(true);
                                        if let Some(delta) = deferred_delta {
                                            yield delta;
                                        }
                                        yield LlmEvent::ToolCallComplete {
                                            id: tool_call.id,
                                            name: tool_call.name,
                                            args: tool_call.args,
                                            meta: None,
                                        };
                                    }
                                    // A natural stop beside a call it
                                    // completed is a tool round, as the same
                                    // response is under `tool_calls`.
                                    if completed_a_call && matches!(stop_reason, StopReason::EndTurn)
                                    {
                                        stop_reason = StopReason::ToolUse;
                                    }
                                    if !reasoning_text.is_empty() {
                                        chunk_yielded.set(true);
                                        yield LlmEvent::ReasoningComplete {
                                            text: std::mem::take(&mut reasoning_text),
                                            meta: None,
                                        };
                                    }
                                    // Latched, not emitted: the terminal
                                    // `Done` is owed to `[DONE]` or to the
                                    // end of the stream, whichever comes
                                    // first, so a usage-only event that
                                    // follows this finish event is still
                                    // read. The trailer window starts here.
                                    latched_stop = Some(LatchedChatStop {
                                        reason: stop_reason,
                                        detail: stop_detail,
                                        at: meerkat_core::time_compat::Instant::now(),
                                    });
                                }
                            }
                        }
                        // A chunk whose lines produced no semantic event is
                        // still wire liveness (keepalive comments, unhandled
                        // bookkeeping); surface it so the stream-inactivity
                        // watchdog re-arms. Bytes that never complete a line
                        // intentionally do not count.
                        if chunk_consumed_line && !chunk_yielded.get() {
                            yield LlmEvent::WireLiveness;
                        }
                    }

                    // A trailing partial line only falsifies the turn when the
                    // turn never reached a terminal event of its own. Once a
                    // finish reason is latched or `[DONE]` has been seen, the
                    // turn is complete and trailing bytes are not a fault -
                    // exactly the reachability this branch had when `Done` was
                    // emitted at `finish_reason`. A partial line cut inside a
                    // character is as incomplete as any other; the error keeps
                    // its text up to the cut and says where decoding stops,
                    // instead of replacing the bytes.
                    if latched_stop.is_none() && !saw_done_sentinel {
                        let partial = match String::from_utf8(lines.take_partial_line()) {
                            Ok(text) => text.trim().to_owned(),
                            Err(error) => {
                                let valid = error.utf8_error().valid_up_to();
                                let mut bytes = error.into_bytes();
                                bytes.truncate(valid);
                                let text = String::from_utf8(bytes).unwrap_or_default();
                                format!("{} (not valid UTF-8 from byte {valid})", text.trim_start())
                            }
                        };
                        if !partial.is_empty() {
                            Err::<(), _>(LlmError::IncompleteResponse {
                                message: format!(
                                    "chat completions stream ended with an incomplete SSE buffer: {partial}"
                                ),
                            })?;
                        }
                    }
                    // A clean HTTP close, even at an SSE boundary or after
                    // accounting, says nothing about whether a choice finished.
                    // Plain compatible routes also support a bare [DONE] for
                    // text. Only a choice finish settles buffered tool calls.
                    let (stop_reason, detail) = if let Some(finish) = latched_stop {
                        (finish.reason, finish.detail)
                    } else if !refusal_text.is_empty() {
                        (
                            StopReason::Refusal,
                            Some(ProviderStopDetail::openai("refusal", Some(refusal_text))),
                        )
                    } else if self.copilot_chat_stream {
                        Err(LlmError::IncompleteResponse {
                            message: "GitHub Copilot chat stream ended without a finish reason"
                                .to_string(),
                        })?
                    } else if !saw_done_sentinel {
                        Err(LlmError::IncompleteResponse {
                            message: "chat completions stream ended before a finish reason or [DONE]"
                                .to_string(),
                        })?
                    } else if !tool_buffers.is_empty() {
                        Err(LlmError::IncompleteResponse {
                            message: "chat completions stream ended before a tool call finish reason"
                                .to_string(),
                        })?
                    } else {
                        (StopReason::EndTurn, None)
                    };
                    if !reasoning_text.is_empty() {
                        yield LlmEvent::ReasoningComplete {
                            text: reasoning_text,
                            meta: None,
                        };
                    }
                    yield LlmEvent::Done {
                        outcome: match detail {
                            Some(detail) => LlmDoneOutcome::success_with_detail(stop_reason, detail),
                            None => LlmDoneOutcome::success(stop_reason),
                        },
                    };
                });

                // Every error the stream ends with is redacted here, whichever
                // path built it (a rejection body, an error envelope, a data
                // line that does not parse, an incomplete buffer).
                streaming::redact_stream_errors(
                    streaming::ensure_terminal_done(inner),
                    move |diagnostic: &mut String| self.redact_diagnostic(diagnostic),
                )
            }
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl LlmClient for OpenAiCompatibleClient {
    fn counts_model_requests(&self, _request: &PreparedLlmRequest) -> bool {
        cfg!(not(target_arch = "wasm32"))
    }

    async fn prepare_controller_credential(&self) -> Result<(), meerkat_core::auth::AuthError> {
        match &self.authorizer {
            Some(authorizer) => authorizer.prepare_request().await,
            // A credential fixed at construction (or none): nothing to
            // refresh or acquire.
            None if self.static_credential => Ok(()),
            None => Err(meerkat_core::auth::AuthError::HostOwnedUnavailable),
        }
    }

    fn plain_model_route(
        &self,
        _logical_model: &str,
    ) -> Result<meerkat_llm_core::PlainModelRoute, meerkat_core::ControllerFactsUnavailable> {
        http::validate_authorization_base_url(&self.base_url)
            .map_err(|_| meerkat_core::ControllerFactsUnavailable)?;
        match self.mode {
            OpenAiCompatibleMode::Responses => self
                .responses_delegate
                .as_ref()
                .ok_or(meerkat_core::ControllerFactsUnavailable)?
                .plain_model_route(&self.remote_model),
            OpenAiCompatibleMode::ChatCompletions => meerkat_llm_core::PlainModelRoute::new(
                &self.chat_completions_endpoint(),
                &self.remote_model,
            ),
        }
    }

    /// The API of this client's mode on the backend it was declared for: an
    /// OpenAI backend ([`Self::with_openai_backend`]), else a self-hosted
    /// backend kind ([`Self::with_self_hosted_backend`]), with the levels
    /// the operator declared for the model
    /// ([`Self::with_operator_reasoning_effort_levels`]). A client that was
    /// not told which backend it speaks to reports no route: nothing infers
    /// one from a base URL.
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        let backend = match (self.openai_backend, self.self_hosted_backend) {
            (Some(backend), _) => meerkat_core::ReasoningBackend::OpenAi(backend),
            (None, Some(backend)) => meerkat_core::ReasoningBackend::SelfHosted(backend),
            (None, None) => return None,
        };
        Some(meerkat_core::ReasoningRouteObservation {
            backend,
            api: match self.mode {
                OpenAiCompatibleMode::Responses => meerkat_core::ModelApi::Responses,
                OpenAiCompatibleMode::ChatCompletions => meerkat_core::ModelApi::ChatCompletions,
            },
            account: meerkat_core::AccountLevelStatement::NotApplicable,
            operator_levels: self.operator_reasoning_effort_levels.clone(),
        })
    }

    /// Project for this client's server and, on the Responses wire, freeze
    /// the decision into the projection's replay witness (see
    /// `OpenAiClient::project_replay_request`).
    fn project_replay_request(
        &self,
        messages: &[Message],
    ) -> Result<meerkat_llm_core::LlmReplayProjection, LlmError> {
        let continuity = self.live_continuity();
        let projected = self.project_replay_messages_for(messages, continuity.as_ref())?;
        let projection = match &continuity {
            Some(continuity) => {
                let decision =
                    crate::client::OpenAiReplayDecision::freeze(continuity, messages, &projected);
                meerkat_llm_core::LlmReplayProjection::new(projected)
                    .with_replay_witness(decision.witness())
            }
            None => meerkat_llm_core::LlmReplayProjection::new(projected),
        };
        Ok(projection)
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        self.project_replay_messages_for(messages, self.live_continuity().as_ref())
    }

    fn request_pressure(
        &self,
        request: &LlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.request_pressure_for(request, None)
    }

    fn prepared_request_pressure(
        &self,
        request: &PreparedLlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.request_pressure_for(request.request(), Some(request))
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.stream_request(request, None)
    }

    fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
        self.stream_request(request.request(), Some(request))
    }

    fn provider(&self) -> meerkat_core::Provider {
        self.provider
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        let url = format!("{}/models", self.base_url);
        let response = self
            .apply_dynamic_auth(self.http()?.get(&url), "GET", &url, "application/json")
            .await?
            .send()
            .await
            .map_err(|e| LlmError::Unknown {
                message: e.to_string(),
            })?;
        let status = response.status().as_u16();
        if (200..=299).contains(&status) {
            Ok(())
        } else {
            let headers = response.headers().clone();
            let text = response.text().await.unwrap_or_default();
            // Classified from the body as received, then redacted, as a
            // refused model request is.
            Err(self.redacted_error(LlmError::from_http_response(status, text, &headers)))
        }
    }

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

impl OpenAiCompatibleClient {
    /// What the process knows now, for this client's server: its
    /// delegate's continuity target. `None` on the Chat Completions wire,
    /// which carries no continuity material.
    fn live_continuity(&self) -> Option<meerkat_core::OpenAiContinuityTarget> {
        self.responses_delegate
            .as_ref()
            .map(crate::OpenAiClient::continuity_target)
    }

    /// The continuity target a request is lowered against: the decision its
    /// projection froze, when it carries one, and otherwise what the process
    /// knows now.
    fn decided_continuity(
        &self,
        prepared: Option<&PreparedLlmRequest>,
    ) -> Option<meerkat_core::OpenAiContinuityTarget> {
        self.responses_delegate
            .as_ref()
            .map(|delegate| delegate.decided_continuity(prepared))
    }

    fn project_replay_messages_for(
        &self,
        messages: &[Message],
        continuity: Option<&meerkat_core::OpenAiContinuityTarget>,
    ) -> Result<Vec<Message>, LlmError> {
        let mode = match self.mode {
            OpenAiCompatibleMode::Responses => OpenAiReplayProjectionMode::Responses,
            OpenAiCompatibleMode::ChatCompletions => OpenAiReplayProjectionMode::ChatCompletions,
        };
        project_openai_replay_messages_for_capabilities(
            messages,
            mode,
            self.supports_image_input,
            self.supports_image_tool_results,
            continuity,
        )
    }

    fn request_pressure_for(
        &self,
        request: &LlmRequest,
        prepared: Option<&PreparedLlmRequest>,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        let projected_request = request.clone_with_messages(self.project_replay_messages_for(
            &request.messages,
            self.decided_continuity(prepared).as_ref(),
        )?);
        match self.mode {
            OpenAiCompatibleMode::Responses => {
                let Some(delegate) = self.responses_delegate.as_ref() else {
                    return Ok(None);
                };
                let translated = self.request_with_remote_model(projected_request);
                let pressure = match prepared {
                    Some(prepared) => delegate
                        .prepared_request_pressure(&prepared.with_lowered_request(translated))?,
                    None => delegate.request_pressure(&translated)?,
                };
                let Some(mut pressure) = pressure else {
                    return Ok(None);
                };
                pressure.max_bytes = meerkat_models::approximate_request_byte_cap(self.provider);
                if let Some(provenance) = pressure.lowered_request_provenance.as_mut() {
                    provenance.provider = self.provider;
                }
                Ok(Some(pressure))
            }
            OpenAiCompatibleMode::ChatCompletions => {
                let body = self.build_chat_completions_body(&projected_request)?;
                let encoded_body =
                    serde_json::to_vec(&body).map_err(|error| LlmError::InvalidRequest {
                        message: format!(
                            "failed to serialize OpenAI-compatible request body: {error}"
                        ),
                    })?;
                Ok(Some(
                    meerkat_core::ProviderRequestPressure::new(
                        encoded_body.len() as u64,
                        meerkat_models::approximate_request_byte_cap(self.provider),
                    )
                    .with_lowered_request_provenance(
                        meerkat_core::LoweredRequestProvenance::from_body(
                            self.provider,
                            meerkat_core::LoweredRequestEncoding::OpenAiChatCompletionsJson,
                            &encoded_body,
                        ),
                    ),
                ))
            }
        }
    }
}

/// One decoded line of an OpenAI-compatible Chat Completions SSE body.
///
/// The `[DONE]` sentinel and a line this adapter has no reason to interpret are
/// different facts: the first closes the turn, the second is only wire
/// liveness. Collapsing both into `Option::None` is what made the terminal
/// event unrepresentable at its true position and forced the adapter to emit
/// `Done` at `finish_reason`, discarding any usage event that followed.
#[derive(Debug)]
enum ChatCompletionsLine {
    Chunk(ChatCompletionsChunk),
    Done,
    Ignored,
    /// A provider error envelope, e.g. `{"object":"error","message":"engine
    /// core proc died"}` or `{"error":{"message":...}}`.
    ///
    /// This variant exists because `choices` is `#[serde(default)]` - which a
    /// usage-only event genuinely needs - and without an error arm an error
    /// envelope decodes as an EMPTY CHUNK and is silently ignored. A server
    /// that dies mid-stream then presents as a SUCCESSFUL turn carrying
    /// truncated text, which is worse than the failure it replaced. The
    /// sibling adapter already models this (`text_adapter.rs`,
    /// `ServerEvent::Error => Err(map_server_error(error))?`).
    ServerError {
        message: String,
    },
}

/// Provider error envelope. Both shapes are seen in the wild: a top-level
/// `{"object":"error","message":...}` and a nested `{"error":{"message":...}}`.
#[derive(Debug, Deserialize)]
struct ChatCompletionsErrorEnvelope {
    #[serde(default)]
    object: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error: Option<ChatCompletionsNestedError>,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionsNestedError {
    #[serde(default)]
    message: Option<String>,
}

impl ChatCompletionsErrorEnvelope {
    /// `Some(message)` only when this really is an error envelope. A normal
    /// chunk deserializes into this struct too (every field is optional), so
    /// presence of an error marker - not successful decoding - is the test.
    fn into_message(self) -> Option<String> {
        if let Some(nested) = self.error.and_then(|nested| nested.message) {
            return Some(nested);
        }
        if self.object.as_deref() == Some("error") {
            return Some(self.message.unwrap_or_else(|| "provider error".to_string()));
        }
        None
    }
}

/// A choice that reached its provider-defined finish. Its reason,
/// optional detail and trailer deadline always originate in one event.
struct LatchedChatStop {
    reason: StopReason,
    detail: Option<ProviderStopDetail>,
    at: meerkat_core::time_compat::Instant,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionsChunk {
    // A usage-only or metadata-only event may omit `choices` entirely rather
    // than send it empty. That is a chunking difference, not a fault, and must
    // not fail the turn.
    #[serde(default)]
    choices: Vec<ChatChoice>,
    #[serde(default)]
    usage: Option<ChatUsage>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    /// The choice's position among the completions a request asked for;
    /// absent on endpoints that send a single choice without one.
    #[serde(default)]
    index: Option<u64>,
    #[serde(default)]
    delta: Option<ChatDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChatDelta {
    #[serde(default)]
    content: Option<String>,
    /// The model's refusal, streamed instead of content, as raw evidence: a
    /// value that is not a string reads as no text.
    #[serde(default)]
    refusal: Option<Value>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ChatToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct ChatToolCallDelta {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<ChatFunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct ChatFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

/// Chat Completions addresses fragments by index. The endpoint may
/// supply a call id late or omit it altogether. Keep that absence
/// explicit until completion. A real id can have any prefix.
#[derive(Default)]
struct ChatToolBuffer {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

#[derive(Default)]
struct ChatToolBuffers {
    calls: BTreeMap<usize, ChatToolBuffer>,
    ids: HashSet<String>,
    used_implicit_index: bool,
}

struct CompletedChatToolCall {
    tool_call: meerkat_core::ToolCall,
    deferred_delta: Option<LlmEvent>,
}

impl ChatToolBuffers {
    fn is_empty(&self) -> bool {
        self.calls.is_empty()
    }

    fn push(&mut self, delta: ChatToolCallDelta) -> Result<Option<LlmEvent>, LlmError> {
        let invalid = |message: &str| LlmError::StreamParseError {
            message: message.to_owned(),
        };
        // A missing index identifies the single call on endpoints
        // without parallel calls. It cannot disambiguate parallel ones.
        let index = match delta.index {
            Some(index) if index == 0 || !self.used_implicit_index => index,
            None if self.is_empty() || (self.calls.len() == 1 && self.calls.contains_key(&0)) => {
                self.used_implicit_index = true;
                0
            }
            _ => {
                return Err(invalid(
                    "chat stream omitted an index among parallel tool calls",
                ));
            }
        };
        let call = self.calls.entry(index).or_default();
        let previously_identified = call.id.is_some();
        if let Some(id) = delta.id {
            if id.trim().is_empty() || call.id.as_ref().is_some_and(|prior| prior != &id) {
                return Err(invalid(
                    "chat stream supplied an empty or conflicting tool call id",
                ));
            }
            if !previously_identified {
                if !self.ids.insert(id.clone()) {
                    return Err(invalid(
                        "chat stream assigned one tool call id to multiple indices",
                    ));
                }
                call.id = Some(id);
            }
        }
        let mut arguments = String::new();
        if let Some(function) = delta.function {
            if let Some(name) = function.name {
                if name.trim().is_empty() || call.name.as_ref().is_some_and(|prior| prior != &name)
                {
                    return Err(invalid(
                        "chat stream supplied an empty or conflicting tool name",
                    ));
                }
                call.name = Some(name);
            }
            arguments = function.arguments.unwrap_or_default();
            call.arguments.push_str(&arguments);
        }
        let Some(id) = &call.id else {
            return Ok(None);
        };
        // Flush the buffered prefix once, under the first observed id.
        // Thereafter forward each fragment as received.
        if !previously_identified && call.arguments.len() > arguments.len() {
            arguments.clone_from(&call.arguments);
        }
        Ok((!arguments.is_empty()).then(|| LlmEvent::ToolCallDelta {
            id: id.clone(),
            name: call.name.clone(),
            args_delta: arguments,
        }))
    }

    /// Validate every synthesized identity before publishing any complete
    /// call. Emit calls in the provider's index order, even when interleaved.
    fn finish(self, reason: StopReason) -> Result<Vec<CompletedChatToolCall>, LlmError> {
        let expected = self.calls.len();
        let mut completed = Vec::with_capacity(expected);
        for (index, call) in self.calls {
            let deferred = call.id.is_none();
            let id = call.id.unwrap_or_else(|| format!("tool_call_{index}"));
            if deferred && self.ids.contains(&id) {
                return Err(LlmError::StreamParseError {
                    message: "chat stream omitted a tool call id whose fallback is already in use"
                        .into(),
                });
            }
            let buffer = ToolCallBuffer {
                id,
                name: call.name,
                args_json: call.arguments,
            };
            if let Some(tool) = chat_finish_completed_call(reason, &buffer)? {
                let delta =
                    (deferred && !buffer.args_json.is_empty()).then_some(LlmEvent::ToolCallDelta {
                        id: buffer.id,
                        name: buffer.name,
                        args_delta: buffer.args_json,
                    });
                completed.push(CompletedChatToolCall {
                    tool_call: tool,
                    deferred_delta: delta,
                });
            }
        }
        // An explicit tool finish promises at least one call. A buffer
        // without a name yields None, so check the whole batch before
        // publishing even the calls that did complete.
        if reason == StopReason::ToolUse && (expected == 0 || completed.len() != expected) {
            return Err(LlmError::IncompleteResponse {
                message: "chat stream finished with an empty or incomplete tool call batch".into(),
            });
        }
        Ok(completed)
    }
}

#[derive(Debug, Deserialize)]
struct ChatUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens_details: Option<ChatPromptTokensDetails>,
    #[serde(default)]
    completion_tokens_details: Option<ChatCompletionTokensDetails>,
}

/// The stop of one Chat Completions response and the provider's account of
/// it. A refusal the model streamed in `delta.refusal` wins over the finish
/// reason, as an Anthropic refusal does: nothing of a refused response is
/// committed, and the refusal text travels as the stop's provider detail. A
/// `content_filter` finish carries its raw reason.
fn chat_finish_stop(
    finish_reason: &str,
    refusal_text: String,
) -> Result<(StopReason, Option<ProviderStopDetail>), LlmError> {
    let stop_reason = chat_finish_reason_stop(finish_reason)?;
    if !refusal_text.is_empty() {
        return Ok((
            StopReason::Refusal,
            Some(ProviderStopDetail::openai("refusal", Some(refusal_text))),
        ));
    }
    Ok(match stop_reason {
        StopReason::ContentFilter => (
            StopReason::ContentFilter,
            Some(ProviderStopDetail::openai(finish_reason, None)),
        ),
        stop_reason => (stop_reason, None),
    })
}

/// Map one Chat Completions `finish_reason`.
///
/// An unrecognised reason refuses the response instead of reading it as a
/// natural end of turn: `IncompleteResponse` is retried with nothing
/// committed, as the Responses adapter does for an unknown incomplete reason.
/// `eos`/`eos_token` and `stop_sequence` are the natural-stop names some
/// self-hosted servers (text-generation-inference among them) send.
fn chat_finish_reason_stop(finish_reason: &str) -> Result<StopReason, LlmError> {
    match finish_reason {
        "stop" | "eos" | "eos_token" => Ok(StopReason::EndTurn),
        "stop_sequence" => Ok(StopReason::StopSequence),
        "length" => Ok(StopReason::MaxTokens),
        // `function_call` is the legacy single-function form.
        "tool_calls" | "function_call" => Ok(StopReason::ToolUse),
        "content_filter" => Ok(StopReason::ContentFilter),
        other => Err(LlmError::IncompleteResponse {
            message: format!("chat completions response finished for unsupported reason '{other}'"),
        }),
    }
}

/// The tool call one buffer holds once the response has finished with
/// `stop_reason`, if that finish completes it.
///
/// An explicit `tool_calls` finish requires every buffered call to complete.
/// Malformed arguments fail here. The batch check rejects missing names.
///
/// A natural stop completes exactly the calls `tool_calls` would complete: a
/// call with a name whose arguments parse, and a call with a name and no
/// argument byte, whose arguments are the empty object as there (the
/// response is whole, so that is a call of a tool without parameters). A
/// call with no name or malformed arguments is left out on a natural stop.
///
/// Every other finish completes nothing, as before. A response cut by
/// `length` or a stop sequence hands on no call, whole or not, and a
/// refusing stop commits nothing of the response at all.
fn chat_finish_completed_call(
    stop_reason: StopReason,
    buffer: &ToolCallBuffer,
) -> Result<Option<meerkat_core::ToolCall>, LlmError> {
    match stop_reason {
        StopReason::ToolUse => buffer.try_complete(),
        StopReason::EndTurn => Ok(buffer.try_complete().ok().flatten()),
        _ => Ok(None),
    }
}

/// Output and reasoning for one Chat Completions usage row, with reasoning a
/// subset of output.
///
/// Backends differ on where reasoning sits. OpenAI counts
/// `completion_tokens_details.reasoning_tokens` inside `completion_tokens`;
/// others (xAI) count it beside them. The row's own arithmetic says which:
/// when `total_tokens == prompt_tokens + completion_tokens + reasoning_tokens`
/// exactly and reasoning is non-zero, reasoning was outside completion and is
/// added to output. Every other row keeps `completion_tokens` as output.
fn chat_output_and_reasoning(usage: &ChatUsage) -> (u64, Option<u64>) {
    let completion = usage.completion_tokens.unwrap_or(0);
    let reasoning = usage
        .completion_tokens_details
        .as_ref()
        .and_then(|details| details.reasoning_tokens);
    let reasoning_outside_completion = match (reasoning, usage.total_tokens) {
        (Some(reasoning), Some(total)) if reasoning > 0 => {
            usage
                .prompt_tokens
                .unwrap_or(0)
                .checked_add(completion)
                .and_then(|sum| sum.checked_add(reasoning))
                == Some(total)
        }
        _ => false,
    };
    if reasoning_outside_completion {
        (completion.saturating_add(reasoning.unwrap_or(0)), reasoning)
    } else {
        (completion, reasoning)
    }
}

#[derive(Debug, Deserialize)]
struct ChatCompletionTokensDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ChatPromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
    #[serde(default)]
    cache_write_tokens: Option<u64>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn chat_usage(value: serde_json::Value) -> ChatUsage {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn chat_usage_adds_reasoning_reported_outside_completion() {
        // Recorded from a live xAI grok-3-mini streaming call.
        let usage = chat_usage(serde_json::json!({
            "prompt_tokens": 205,
            "completion_tokens": 1,
            "total_tokens": 324,
            "prompt_tokens_details": {"cached_tokens": 192},
            "completion_tokens_details": {"reasoning_tokens": 118}
        }));
        assert_eq!(chat_output_and_reasoning(&usage), (119, Some(118)));
    }

    #[test]
    fn chat_usage_keeps_reasoning_counted_inside_completion() {
        // OpenAI: total = prompt + completion, reasoning inside completion.
        let usage = chat_usage(serde_json::json!({
            "prompt_tokens": 10,
            "completion_tokens": 50,
            "total_tokens": 60,
            "completion_tokens_details": {"reasoning_tokens": 40}
        }));
        assert_eq!(chat_output_and_reasoning(&usage), (50, Some(40)));
        let without_total = chat_usage(serde_json::json!({
            "prompt_tokens": 10,
            "completion_tokens": 50,
            "completion_tokens_details": {"reasoning_tokens": 40}
        }));
        assert_eq!(chat_output_and_reasoning(&without_total), (50, Some(40)));
        let none = chat_usage(serde_json::json!({"prompt_tokens": 3, "completion_tokens": 2}));
        assert_eq!(chat_output_and_reasoning(&none), (2, None));
    }
    use axum::body::to_bytes;
    use axum::{
        Json, Router,
        extract::{Request, State},
        response::IntoResponse,
        routing::post,
    };
    use meerkat_core::{
        BlockAssistantMessage, ContentBlock, ImageData, StopReason, ToolResult, UserMessage,
    };
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    fn options(
        supports_temperature: bool,
        supports_thinking: bool,
        supports_reasoning: bool,
        supports_image_tool_results: bool,
    ) -> OpenAiCompatibleClientOptions {
        OpenAiCompatibleClientOptions {
            supports_temperature,
            supports_thinking,
            supports_reasoning,
            supports_image_tool_results,
        }
    }

    #[test]
    fn text_followup_keeps_unmeasured_voice_provenance_in_provider_request() {
        let messages = vec![
            Message::BlockAssistant(BlockAssistantMessage::snapshot(vec![
                AssistantBlock::Transcript {
                    text: "ordinary speech".into(),
                    source: meerkat_core::TranscriptSource::Spoken,
                    meta: None,
                },
                AssistantBlock::Transcript {
                    text: "voice-only discussion".into(),
                    source: meerkat_core::TranscriptSource::SpokenUnmeasured,
                    meta: None,
                },
            ])),
            Message::User(UserMessage::text("follow up on what we discussed")),
        ];
        let wire = OpenAiCompatibleClient::convert_to_chat_messages(&messages).unwrap();
        let text = wire[0]["content"].as_str().unwrap();
        assert!(text.starts_with("ordinary speech"));
        assert!(text.contains("voice-only discussion") && text.contains("UNMEASURED"));
        assert!(text.contains("Not proof"));
        assert_eq!(wire[1]["content"], "follow up on what we discussed");
    }

    /// Regression (A2): the Chat Completions path (the self-hosted
    /// `openai_compatible` transport) is where a root-level `not` produced
    /// `invalid_function_parameters`. The tools array must carry the
    /// normalized `workgraph_claim` schema.
    #[test]
    fn chat_completions_drops_root_level_not_from_pre_fix_workgraph_claim_shape() {
        use meerkat_core::ToolDef;

        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "https://example.test".to_string(),
            None,
            options(true, true, true, true),
        );
        let request = LlmRequest::new(
            "catalog-model",
            vec![meerkat_core::Message::User(UserMessage::text(
                "test".to_string(),
            ))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "workgraph_claim".into(),
            description: "Claim a ready WorkGraph item with CAS revision checking.".to_string(),
            input_schema: crate::tool_schema::test_fixtures::pre_fix_workgraph_claim_schema(),
            provenance: None,
        })]);

        let body = client
            .build_chat_completions_body(&request)
            .expect("Chat Completions body");
        let function = &body["tools"][0]["function"];
        let parameters = &function["parameters"];

        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(function["name"], "workgraph_claim");
        assert!(
            parameters.get("not").is_none(),
            "root-level not must be dropped: {parameters}"
        );
        assert_eq!(parameters["type"], "object");
        assert_eq!(
            parameters["required"],
            serde_json::json!(["id", "expected_revision", "owner"])
        );
        assert_eq!(
            parameters["properties"]["lease_expires_at"]["format"],
            "date-time"
        );
    }

    /// The request bodies built for the stock `task_list` tool, compared as
    /// whole `parameters` objects. A self-hosted client, on either API style,
    /// writes the optional `status` choice as a plain typed `enum` outside
    /// `required`, in place of the untyped `anyOf` of constants and `null`
    /// that schemars writes for it. A client of an OpenAI backend writes that
    /// authored form unchanged, and so does every client for a tool the
    /// engine did not author: the same schema from an MCP server, or from a
    /// tool of no stated source, is written as its author wrote it. Nothing
    /// is sent: no row says what any server accepts.
    #[test]
    fn optional_choice_parameter_reaches_a_self_hosted_server_as_a_typed_enum() {
        use meerkat_core::ToolDef;
        use meerkat_core::provider_matrix::OpenAiBackendKind;
        use meerkat_core::types::{ToolProvenance, ToolSourceKind};
        use serde_json::json;

        let request_from = |source: Option<ToolSourceKind>| {
            let tool = ToolDef {
                audience: Default::default(),
                name: "task_list".into(),
                description: "List tasks in the project, optionally filtered by status or labels"
                    .to_string(),
                input_schema: crate::tool_schema::test_fixtures::stock_task_list_schema(),
                provenance: source.map(|kind| ToolProvenance {
                    kind,
                    source_id: "source".into(),
                    artifact: None,
                }),
            };
            LlmRequest::new(
                "gpt-5.5",
                vec![meerkat_core::Message::User(UserMessage::text(
                    "test".to_string(),
                ))],
            )
            .with_tools(vec![Arc::new(tool)])
        };
        let stock = request_from(Some(ToolSourceKind::Builtin));
        let from_mcp_server = request_from(Some(ToolSourceKind::Mcp));
        let of_no_stated_source = request_from(None);

        let status_description = "Filter by status: \"pending\", \"in_progress\", \"completed\"";
        let authored_status = json!({
            "anyOf": [
                {
                    "description": "Status of a task in its lifecycle",
                    "oneOf": [
                        {
                            "const": "pending",
                            "description": "Task is waiting to be started",
                            "type": "string"
                        },
                        {
                            "const": "in_progress",
                            "description": "Task is actively being worked on",
                            "type": "string"
                        },
                        {
                            "const": "completed",
                            "description": "Task has been finished",
                            "type": "string"
                        }
                    ]
                },
                { "type": "null" }
            ],
            "default": null,
            "description": status_description
        });
        let typed_status = json!({
            "type": "string",
            "enum": ["pending", "in_progress", "completed"],
            "description": status_description
        });
        let parameters_with = |status: &Value| {
            json!({
                "description": "Parameters for the task_list tool",
                "type": "object",
                "properties": {
                    "labels": {
                        "default": null,
                        "description": "Filter by labels (any match)",
                        "items": { "type": "string" },
                        "type": ["array", "null"]
                    },
                    "status": status
                },
                "required": []
            })
        };

        let compatible = |mode| {
            OpenAiCompatibleClient::new_with_options(
                mode,
                "remote-model".to_string(),
                "https://example.test".to_string(),
                None,
                options(true, true, true, true),
            )
        };
        let chat_parameters = |client: &OpenAiCompatibleClient, request: &LlmRequest| {
            client
                .build_chat_completions_body(request)
                .expect("Chat Completions body")["tools"][0]["function"]["parameters"]
                .clone()
        };
        let responses_parameters = |client: &crate::OpenAiClient, request: &LlmRequest| {
            client.build_request_body(request).expect("Responses body")["tools"][0]["parameters"]
                .clone()
        };
        let openai_chat = compatible(OpenAiCompatibleMode::ChatCompletions)
            .with_provider(Provider::OpenAI)
            .with_openai_backend(OpenAiBackendKind::Copilot);
        let openai_responses = crate::OpenAiClient::new_with_optional_api_key_and_base_url(
            None,
            "https://example.test".to_string(),
        );
        let self_hosted_chat = compatible(OpenAiCompatibleMode::ChatCompletions);
        let self_hosted_responses = compatible(OpenAiCompatibleMode::Responses);
        let self_hosted_responses = self_hosted_responses
            .responses_delegate
            .as_ref()
            .expect("a Responses client has its delegate");

        // Every row is judged, so that one row's failure never hides another's.
        let mut differing = Vec::new();
        for (row, emitted, status) in [
            (
                "the stock tool to an OpenAI backend, Chat Completions",
                chat_parameters(&openai_chat, &stock),
                &authored_status,
            ),
            (
                "the stock tool to an OpenAI backend, Responses",
                responses_parameters(&openai_responses, &stock),
                &authored_status,
            ),
            (
                "the stock tool to a self-hosted server, Chat Completions",
                chat_parameters(&self_hosted_chat, &stock),
                &typed_status,
            ),
            (
                "the stock tool to a self-hosted server, Responses",
                responses_parameters(self_hosted_responses, &stock),
                &typed_status,
            ),
            (
                "an MCP server's tool to a self-hosted server, Chat Completions",
                chat_parameters(&self_hosted_chat, &from_mcp_server),
                &authored_status,
            ),
            (
                "a tool of no stated source to a self-hosted server, Responses",
                responses_parameters(self_hosted_responses, &of_no_stated_source),
                &authored_status,
            ),
        ] {
            if emitted != parameters_with(status) {
                differing.push(format!("{row}: sent {emitted}"));
            }
        }
        assert!(
            differing.is_empty(),
            "task_list parameters differ in {} of 6 rows:\n{}",
            differing.len(),
            differing.join("\n")
        );
    }

    // =========================================================================
    // Structured-output schema pins
    //
    // Anthropic lowers the schema it sends in its native structured-output
    // slot. These pins hold this adapter's compiled schema and request slot
    // byte-identical for schemas that carry keywords Anthropic's slot
    // rejects (numeric bounds, array and object constraints, `oneOf`, `not`,
    // unsupported string formats), so that lowering can never leak here.
    // =========================================================================

    /// The live-matrix review schema (numeric bounds on `number` and `integer`).
    fn pinned_review_schema() -> serde_json::Value {
        serde_json::json!({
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
        })
    }

    /// Every keyword family Anthropic's slot lowering touches.
    fn pinned_constraint_schema() -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "score": {"type": "number", "minimum": 0, "maximum": 1, "multipleOf": 0.01, "description": "Score."},
                "count": {"type": ["integer", "null"], "format": "uint32", "minimum": 0, "exclusiveMaximum": 100},
                "ids": {"type": "array", "items": {"type": "string", "format": "uuid"}, "minItems": 2, "maxItems": 5, "uniqueItems": true},
                "choice": {"oneOf": [{"type": "string", "format": "int64"}, {"type": "integer", "minimum": 1}]},
                "meta": {"type": "object", "properties": {"a": {"type": "string", "minLength": 1, "pattern": "^a"}}, "minProperties": 1, "propertyNames": {"pattern": "^a$"}},
                "not_x": {"type": "string", "not": {"const": "x"}}
            },
            "required": ["score", "count", "ids", "choice", "meta", "not_x"]
        })
    }

    const PINNED_CHAT_COMPLETIONS: [(&str, bool, &str); 4] = [
        (
            "review",
            false,
            r#"{"json_schema":{"name":"output","schema":{"additionalProperties":false,"properties":{"general_comments":{"items":{"type":"string"},"type":"array"},"inline_comments":{"items":{"additionalProperties":false,"properties":{"category":{"enum":["bug","security","performance","style","docs"],"type":"string"},"confidence":{"maximum":1,"minimum":0,"type":"number"},"line":{"minimum":1,"type":"integer"},"message":{"type":"string"},"path":{"type":"string"}},"required":["path","line","category","message","confidence"],"type":"object"},"type":"array"},"verdict":{"enum":["approve","request_changes","comment"],"type":"string"}},"required":["verdict","inline_comments"],"type":"object"},"strict":false},"type":"json_schema"}"#,
        ),
        (
            "review",
            true,
            r#"{"json_schema":{"name":"output","schema":{"additionalProperties":false,"properties":{"general_comments":{"items":{"type":"string"},"type":"array"},"inline_comments":{"items":{"additionalProperties":false,"properties":{"category":{"enum":["bug","security","performance","style","docs"],"type":"string"},"confidence":{"maximum":1,"minimum":0,"type":"number"},"line":{"minimum":1,"type":"integer"},"message":{"type":"string"},"path":{"type":"string"}},"required":["path","line","category","message","confidence"],"type":"object"},"type":"array"},"verdict":{"enum":["approve","request_changes","comment"],"type":"string"}},"required":["verdict","inline_comments"],"type":"object"},"strict":true},"type":"json_schema"}"#,
        ),
        (
            "constraints",
            false,
            r#"{"json_schema":{"name":"output","schema":{"properties":{"choice":{"oneOf":[{"format":"int64","type":"string"},{"minimum":1,"type":"integer"}]},"count":{"exclusiveMaximum":100,"format":"uint32","minimum":0,"type":["integer","null"]},"ids":{"items":{"format":"uuid","type":"string"},"maxItems":5,"minItems":2,"type":"array","uniqueItems":true},"meta":{"minProperties":1,"properties":{"a":{"minLength":1,"pattern":"^a","type":"string"}},"propertyNames":{"pattern":"^a$"},"required":[],"type":"object"},"not_x":{"not":{"const":"x"},"type":"string"},"score":{"description":"Score.","maximum":1,"minimum":0,"multipleOf":0.01,"type":"number"}},"required":["score","count","ids","choice","meta","not_x"],"type":"object"},"strict":false},"type":"json_schema"}"#,
        ),
        (
            "constraints",
            true,
            r#"{"json_schema":{"name":"output","schema":{"additionalProperties":false,"properties":{"choice":{"oneOf":[{"format":"int64","type":"string"},{"minimum":1,"type":"integer"}]},"count":{"exclusiveMaximum":100,"format":"uint32","minimum":0,"type":["integer","null"]},"ids":{"items":{"format":"uuid","type":"string"},"maxItems":5,"minItems":2,"type":"array","uniqueItems":true},"meta":{"additionalProperties":false,"minProperties":1,"properties":{"a":{"minLength":1,"pattern":"^a","type":"string"}},"propertyNames":{"pattern":"^a$"},"required":[],"type":"object"},"not_x":{"not":{"const":"x"},"type":"string"},"score":{"description":"Score.","maximum":1,"minimum":0,"multipleOf":0.01,"type":"number"}},"required":["score","count","ids","choice","meta","not_x"],"type":"object"},"strict":true},"type":"json_schema"}"#,
        ),
    ];

    #[test]
    fn structured_output_schema_pins_are_byte_identical() {
        use meerkat_core::lifecycle::run_primitive::{OpenAiProviderTag, ProviderTag};

        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "https://example.test".to_string(),
            None,
            options(true, true, true, true),
        );
        for (name, strict, expected) in PINNED_CHAT_COMPLETIONS {
            let raw = match name {
                "review" => pinned_review_schema(),
                _ => pinned_constraint_schema(),
            };
            let mut output_schema = OutputSchema::new(raw).expect("valid schema");
            output_schema.strict = strict;
            let compiled = client.compile_schema(&output_schema).expect("compile");
            assert!(compiled.warnings.is_empty());
            let mut request = LlmRequest::new("catalog-model", Vec::new());
            request.provider_params = Some(ProviderTag::OpenAi(OpenAiProviderTag {
                structured_output: Some(output_schema),
                ..Default::default()
            }));
            let body = client
                .build_chat_completions_body(&request)
                .expect("Chat Completions body");
            let format = &body["response_format"];
            assert_eq!(
                format["json_schema"]["schema"], compiled.schema,
                "{name} strict={strict}"
            );
            assert_eq!(format.to_string(), expected, "{name} strict={strict}");
        }
    }

    #[test]
    fn chat_completions_serializes_typed_structured_output_as_response_format() {
        use meerkat_core::lifecycle::run_primitive::{OpenAiProviderTag, ProviderTag};

        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "https://example.test".to_string(),
            None,
            options(true, true, true, true),
        );
        let output_schema = OutputSchema::new(serde_json::json!({
            "type": "object",
            "properties": {"answer": {"type": "string"}},
            "required": ["answer"]
        }))
        .expect("valid output schema");
        let mut request = LlmRequest::new("catalog-model", Vec::new());
        request.provider_params = Some(ProviderTag::OpenAi(OpenAiProviderTag {
            structured_output: Some(output_schema),
            ..Default::default()
        }));

        let body = client
            .build_chat_completions_body(&request)
            .expect("Chat Completions body");

        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(
            body["response_format"]["json_schema"]["schema"]["properties"]["answer"]["type"],
            "string"
        );
    }

    async fn chat_sse(State(payload): State<String>) -> impl IntoResponse {
        ([("content-type", "text/event-stream")], payload)
    }

    #[derive(Clone)]
    struct ResponsesStubState {
        payload: String,
        auth_headers: Arc<Mutex<Vec<Option<String>>>>,
        request_bodies: Arc<Mutex<Vec<Value>>>,
    }

    async fn responses_sse(
        State(state): State<ResponsesStubState>,
        request: Request,
    ) -> impl IntoResponse {
        let auth = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(std::string::ToString::to_string);
        state
            .auth_headers
            .lock()
            .expect("auth header capture lock")
            .push(auth);
        if let Ok(bytes) = to_bytes(request.into_body(), usize::MAX).await
            && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
        {
            state
                .request_bodies
                .lock()
                .expect("request body capture lock")
                .push(value);
        }
        ([("content-type", "text/event-stream")], state.payload)
    }

    async fn models() -> impl IntoResponse {
        Json(serde_json::json!({"data": []}))
    }

    async fn spawn_chat_stub_server(payload: String) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/chat/completions", post(chat_sse))
            .route("/v1/models", axum::routing::get(models))
            .with_state(payload);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}/v1"), handle)
    }

    async fn spawn_compatible_replay_capture_server(
        mode: OpenAiCompatibleMode,
        payload: String,
    ) -> (String, Arc<Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>) {
        let request_bodies = Arc::new(Mutex::new(Vec::new()));
        let route = match mode {
            OpenAiCompatibleMode::Responses => "/v1/responses",
            OpenAiCompatibleMode::ChatCompletions => "/v1/chat/completions",
        };
        let app = Router::new()
            .route(route, post(responses_sse))
            .with_state(ResponsesStubState {
                payload,
                auth_headers: Arc::new(Mutex::new(Vec::new())),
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
        (format!("http://{addr}/v1"), request_bodies, handle)
    }

    #[derive(Clone)]
    struct ChatAuthRetryState {
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    async fn chat_auth_retry(State(state): State<ChatAuthRetryState>) -> impl IntoResponse {
        if state
            .calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            == 0
        {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        ([("content-type", "text/event-stream")], "data: [DONE]\n\n").into_response()
    }

    struct ChatRetryAuthorizer {
        authorizations: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl HttpAuthorizer for ChatRetryAuthorizer {
        async fn authorize(
            &self,
            request: &mut HttpAuthorizationRequest<'_>,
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
            "chat-retry-test"
        }
    }

    async fn chat_send_error(base_url: String) -> Result<(), LlmError> {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url.clone(),
            None,
            options(true, true, true, true),
        );
        client
            .send_chat_request(
                &format!("{base_url}/v1/chat/completions"),
                &serde_json::json!({"stream": true}),
                meerkat_core::HttpAuthorizationContent::default(),
                None,
                &mut Vec::new(),
            )
            .await
            .map(|_| ())
    }

    /// A chat request whose connection the peer resets after it was
    /// established fails as a connection failure, as a refused one does; a
    /// request that passes its bound stays a timeout.
    #[tokio::test]
    async fn chat_request_reset_after_the_connect_is_a_connection_reset() {
        // An endpoint that accepts the connection and resets it once the
        // request has begun to arrive: a socket closed with unread data is
        // reset.
        let resetting = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind resetting endpoint");
        let addr = resetting.local_addr().expect("local addr");
        let peer = tokio::spawn(async move {
            let (stream, _) = resetting.accept().await.expect("accept the connection");
            let mut first = [0_u8; 1];
            let arrived = stream.peek(&mut first).await.expect("the request arrives");
            assert_eq!(arrived, 1);
            drop(stream);
        });
        let reset = chat_send_error(format!("http://{addr}")).await;
        peer.await.expect("resetting endpoint");
        assert!(
            matches!(reset, Err(LlmError::ConnectionReset)),
            "a connection reset after the connect: {reset:?}"
        );

        // Control: a refused connection. The port is bound, never listens
        // and stays bound until the answer is in.
        let unlistened = tokio::net::TcpSocket::new_v4().expect("loopback socket");
        unlistened
            .bind("127.0.0.1:0".parse().expect("loopback address"))
            .expect("bind without listening");
        let addr = unlistened.local_addr().expect("local addr");
        let refused = chat_send_error(format!("http://{addr}")).await;
        drop(unlistened);
        assert!(
            matches!(refused, Err(LlmError::ConnectionReset)),
            "a refused connection: {refused:?}"
        );

        // Control: a request that passes its bound.
        let silent = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind silent endpoint");
        let addr = silent.local_addr().expect("local addr");
        let timed_out = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(50))
            .build()
            .expect("client")
            .get(format!("http://{addr}/v1/chat/completions"))
            .send()
            .await
            .expect_err("a silent endpoint times out");
        let class = OpenAiCompatibleClient::map_send_error(timed_out);
        assert!(
            matches!(class, LlmError::NetworkTimeout { .. }),
            "a timeout: {class:?}"
        );
    }

    #[tokio::test]
    async fn chat_completions_reauthorizes_before_reading_stream() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = Router::new()
            .route("/chat/completions", post(chat_auth_retry))
            .with_state(ChatAuthRetryState {
                calls: Arc::clone(&calls),
            });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        let authorizer = Arc::new(ChatRetryAuthorizer {
            authorizations: std::sync::atomic::AtomicUsize::new(0),
        });
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            format!("http://{addr}"),
            None,
            options(true, true, true, true),
        )
        .with_authorizer(authorizer.clone());
        let request = LlmRequest::new(
            "catalog-model",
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
        initiators: std::sync::Mutex<Vec<meerkat_core::HttpRequestInitiator>>,
    }

    #[async_trait::async_trait]
    impl HttpAuthorizer for InitiatorRecordingAuthorizer {
        async fn authorize(
            &self,
            request: &mut HttpAuthorizationRequest<'_>,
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
            self.initiators.lock().unwrap().push(content.initiator);
            Ok(())
        }
    }

    /// A Chat Completions request tells its authorizer who initiated it, from
    /// its last input: the agent after a tool result, the user after a user
    /// message; a 401 retry tells the same.
    #[tokio::test]
    async fn chat_requests_name_who_initiated_them_on_every_attempt() {
        use meerkat_core::HttpRequestInitiator::{Agent, User};
        let tool_turn = vec![
            Message::User(UserMessage::text("look it up")),
            Message::BlockAssistant(meerkat_core::BlockAssistantMessage::new(
                vec![meerkat_core::AssistantBlock::ToolUse {
                    id: "call_1".to_string(),
                    name: "lookup".to_string(),
                    args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
                    meta: None,
                }],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![meerkat_core::ToolResult::new(
                "call_1".to_string(),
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
                .route("/chat/completions", post(chat_auth_retry))
                .with_state(ChatAuthRetryState {
                    calls: Arc::clone(&calls),
                });
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind test server");
            let addr = listener.local_addr().expect("local addr");
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.expect("serve test server");
            });
            let authorizer = Arc::new(InitiatorRecordingAuthorizer::default());
            let client = OpenAiCompatibleClient::new_with_options(
                OpenAiCompatibleMode::ChatCompletions,
                "remote-model".to_string(),
                format!("http://{addr}"),
                None,
                options(true, true, true, true),
            )
            .with_authorizer(authorizer.clone());
            let request = LlmRequest::new("catalog-model", messages);
            let _ = client.stream(&request).collect::<Vec<_>>().await;
            server.abort();
            assert_eq!(
                calls.load(std::sync::atomic::Ordering::SeqCst),
                2,
                "{case}: the 401 is retried once"
            );
            assert_eq!(
                *authorizer.initiators.lock().unwrap(),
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
    impl HttpAuthorizer for CanaryBearerAuthorizer {
        async fn authorize(
            &self,
            request: &mut HttpAuthorizationRequest<'_>,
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
    /// the request the Chat Completions client builds, so the request's
    /// `Debug` (and HTTP/2 header compression) never keeps the credential.
    #[tokio::test]
    async fn authorizer_authorization_header_is_sensitive() {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "http://127.0.0.1:9".to_string(),
            None,
            options(true, true, true, true),
        )
        .with_authorizer(Arc::new(CanaryBearerAuthorizer));
        let url = client.chat_completions_endpoint();
        let (builder, _) = client
            .apply_dynamic_auth_with_receipt(
                reqwest::Client::new().post(&url),
                "POST",
                &url,
                "application/json",
                meerkat_core::HttpAuthorizationContent::default(),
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

    /// A static bearer token travels in an `Authorization` value marked
    /// sensitive, as an authorizer's credential does.
    #[tokio::test]
    async fn static_bearer_header_is_sensitive() {
        const KEY_CANARY: &str = "c4n4ryStaticBearer";
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "http://127.0.0.1:9".to_string(),
            Some(KEY_CANARY.to_string()),
            options(true, true, true, true),
        );
        let url = client.chat_completions_endpoint();
        let (builder, _) = client
            .apply_dynamic_auth_with_receipt(
                reqwest::Client::new().post(&url),
                "POST",
                &url,
                "application/json",
                meerkat_core::HttpAuthorizationContent::default(),
            )
            .await
            .expect("the bearer signs the request");
        let request = builder.build().expect("the request builds");
        let authorization = request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .expect("an Authorization header");
        assert_eq!(
            authorization.to_str().ok(),
            Some(format!("Bearer {KEY_CANARY}").as_str())
        );
        assert!(
            authorization.is_sensitive(),
            "the static bearer's Authorization value must be marked sensitive"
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
        /// HTTP 200 stream whose error envelope carries the value.
        StreamErrorEvent,
        /// HTTP 200 stream whose data line carries the value in JSON that
        /// does not parse.
        MalformedStreamLine,
    }

    async fn spawn_echoing_chat_server(echo: Echo) -> (String, tokio::task::JoinHandle<()>) {
        fn echoed(headers: &axum::http::HeaderMap) -> String {
            let authorization = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            format!("upstream echo: {authorization}")
        }
        let app = Router::new()
            .route(
                "/chat/completions",
                post(move |headers: axum::http::HeaderMap| async move {
                    let message = echoed(&headers);
                    match echo {
                        Echo::RejectionBody => (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            Json(serde_json::json!({"error": {"message": message}})),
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
                                axum::http::StatusCode::BAD_REQUEST,
                                [("content-type", "application/json")],
                                format!(
                                    r#"{{"error":{{"code":"misalignment_policy_violation","message":"{escaped}"}}}}"#
                                ),
                            )
                                .into_response()
                        }
                        Echo::StreamErrorEvent => {
                            let event = serde_json::json!({"error": {"message": message}});
                            (
                                [("content-type", "text/event-stream")],
                                format!("data: {event}\n\n"),
                            )
                                .into_response()
                        }
                        Echo::MalformedStreamLine => (
                            [("content-type", "text/event-stream")],
                            format!("data: {{\"unterminated\": \"{message}\n\n"),
                        )
                            .into_response(),
                    }
                }),
            )
            .route(
                "/models",
                axum::routing::get(|headers: axum::http::HeaderMap| async move {
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({"error": {"message": echoed(&headers)}})),
                    )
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

    /// The rendered forms of `error` a caller can see: `Display`, `Debug`
    /// and the wire JSON.
    fn rendered_forms(error: &LlmError) -> String {
        format!(
            "{error} {error:?} {}",
            serde_json::to_string(error).expect("error JSON")
        )
    }

    /// A provider that echoes the request's Authorization value in a
    /// rejection body, a policy stop, a stream error envelope, a data line
    /// that does not parse or a health check rejection never puts the
    /// authorizer's credential in the error the Chat Completions client
    /// returns (its `Display`, `Debug` or wire JSON) or in a field it logs.
    /// The echo itself still reaches the error, and each error keeps its
    /// class.
    #[tokio::test]
    async fn echoed_authorization_stays_out_of_chat_errors_and_logs() {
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
            Echo::MalformedStreamLine,
        ] {
            let (base_url, server) = spawn_echoing_chat_server(echo).await;
            let client = OpenAiCompatibleClient::new_with_options(
                OpenAiCompatibleMode::ChatCompletions,
                "remote-model".to_string(),
                base_url,
                None,
                options(true, true, true, true),
            )
            .with_authorizer(Arc::new(CanaryBearerAuthorizer));
            let request = LlmRequest::new(
                "catalog-model",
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
            let rendered = rendered_forms(&error);
            assert!(
                !rendered.contains(AUTHORIZATION_CANARY),
                "{echo:?} leaked the credential: {rendered}"
            );
            assert!(
                rendered.contains("upstream echo"),
                "{echo:?}: the provider's message reached the error: {rendered}"
            );
            match echo {
                Echo::RejectionBody => assert!(
                    matches!(error, LlmError::ServerError { status: 500, .. }),
                    "{echo:?}: {error:?}"
                ),
                Echo::EscapedPolicyStop => assert!(
                    matches!(&error, LlmError::PolicyStop { code, .. }
                        if code == "misalignment_policy_violation"),
                    "{echo:?}: {error:?}"
                ),
                Echo::StreamErrorEvent | Echo::MalformedStreamLine => assert!(
                    matches!(error, LlmError::StreamParseError { .. }),
                    "{echo:?}: {error:?}"
                ),
            }
        }

        let (base_url, server) = spawn_echoing_chat_server(Echo::RejectionBody).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, true, true, true),
        )
        .with_authorizer(Arc::new(CanaryBearerAuthorizer));
        let health = client.health_check().await;
        server.abort();
        let error = health.expect_err("the health check is rejected");
        let rendered = rendered_forms(&error);
        assert!(
            !rendered.contains(AUTHORIZATION_CANARY),
            "the health check leaked the credential: {rendered}"
        );
        assert!(
            rendered.contains("upstream echo"),
            "the health check rejection reached the error: {rendered}"
        );
        assert!(
            matches!(error, LlmError::ServerError { status: 500, .. }),
            "{error:?}"
        );

        let logged = log.text();
        assert!(
            !logged.contains(AUTHORIZATION_CANARY),
            "a log field leaked the credential: {logged}"
        );
    }

    /// How the upstream repeats the credential that signed the request.
    #[derive(Debug, Clone, Copy)]
    enum CredentialEcho {
        /// HTTP 400 whose message names the `authorization` header as sent.
        HeaderLine,
        /// HTTP 400 whose message carries the credential alone.
        Bare,
        /// HTTP 400 whose message carries a URL with the credential in it.
        Url,
        /// HTTP 200 stream whose error envelope names the header as sent.
        StreamError,
    }

    /// The message an upstream that received `authorization` answers with.
    fn credential_echo_message(echo: CredentialEcho, authorization: &str) -> String {
        let bare = authorization
            .strip_prefix("Bearer ")
            .unwrap_or(authorization);
        match echo {
            CredentialEcho::HeaderLine | CredentialEcho::StreamError => format!(
                "upstream echo: rejected request with header authorization: {authorization}"
            ),
            CredentialEcho::Bare => format!("upstream echo: credential {bare} was refused"),
            CredentialEcho::Url => format!(
                "upstream echo: GET http://upstream.invalid/v1/models?session={bare}&page=2 failed"
            ),
        }
    }

    async fn spawn_credential_echo_chat_server(
        echo: CredentialEcho,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new().route(
            "/chat/completions",
            post(move |headers: axum::http::HeaderMap| async move {
                let authorization = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                let message = credential_echo_message(echo, authorization);
                let body = serde_json::json!({
                    "error": {"message": message, "type": "invalid_request_error"},
                });
                match echo {
                    CredentialEcho::StreamError => (
                        [("content-type", "text/event-stream")],
                        format!("data: {body}\n\n"),
                    )
                        .into_response(),
                    CredentialEcho::HeaderLine | CredentialEcho::Bare | CredentialEcho::Url => {
                        (axum::http::StatusCode::BAD_REQUEST, Json(body)).into_response()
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

    /// Who signs the request with the credential.
    #[derive(Debug, Clone, Copy)]
    enum CredentialSigner {
        /// The client's own static bearer: an API-key or static-bearer route
        /// (a self-hosted server), which has no authorizer.
        ClientBearer,
        /// A static bearer authorizer.
        StaticBearerAuthorizer,
    }

    fn credential_signed_chat_client(
        signer: CredentialSigner,
        base_url: String,
        credential: &str,
    ) -> OpenAiCompatibleClient {
        let bearer =
            matches!(signer, CredentialSigner::ClientBearer).then(|| credential.to_string());
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            bearer,
            options(true, true, true, true),
        );
        match signer {
            CredentialSigner::ClientBearer => client,
            CredentialSigner::StaticBearerAuthorizer => client.with_authorizer(Arc::new(
                meerkat_auth_core::authorizers::StaticBearerAuthorizer::new(
                    credential.to_string(),
                    "static-bearer",
                ),
            )),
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
            "catalog-model".to_string(),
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

    /// A self-hosted or other OpenAI-compatible server that repeats the
    /// request's credential (its `authorization` header as sent, the bare
    /// value, a URL carrying it, or a stream error envelope) never puts it
    /// in the error the Chat Completions client returns (`Display`, `Debug`,
    /// wire JSON) or in what the agent loop derives from it (the
    /// `AgentError`, the typed turn error's `detail` and
    /// `reason.provider_error.message`, published events), whether the
    /// client's own static bearer or an authorizer signed the request. The
    /// server's answer still reaches the error.
    #[tokio::test]
    async fn echoed_credential_stays_out_of_chat_errors_for_every_signer() {
        let credential = format!("selfhosted-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientBearer,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            for echo in [
                CredentialEcho::HeaderLine,
                CredentialEcho::Bare,
                CredentialEcho::Url,
                CredentialEcho::StreamError,
            ] {
                let (base_url, server) = spawn_credential_echo_chat_server(echo).await;
                let client = credential_signed_chat_client(signer, base_url, &credential);
                let request = LlmRequest::new(
                    "catalog-model",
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
                let rendered = rendered_forms(&error);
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

    /// A client built with a static bearer and an authorizer sends both.
    /// The bearer is the client's own: a server that repeats it (alone, or
    /// in a URL) never puts it in the error, like the values the authorizer
    /// names.
    #[tokio::test]
    async fn echoed_client_bearer_is_removed_when_an_authorizer_signs_too() {
        let bearer = format!("selfhosted-{}", "madeupcredential".repeat(3));
        let header_key = format!("resolver-{}", "madeupkey".repeat(3));
        for echo in [CredentialEcho::Bare, CredentialEcho::Url] {
            let (base_url, server) = spawn_credential_echo_chat_server(echo).await;
            let client =
                credential_signed_chat_client(CredentialSigner::ClientBearer, base_url, &bearer)
                    .with_authorizer(Arc::new(
                        meerkat_auth_core::resolver::StaticHeadersAuthorizer::new(
                            vec![("x-api-key".to_string(), header_key.clone())],
                            "external:static_headers",
                        ),
                    ));
            let request = LlmRequest::new(
                "catalog-model",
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
                .unwrap_or_else(|| panic!("{echo:?}: the stream ends in an error"));
            let rendered = rendered_forms(&error);
            let agent_forms = agent_failure_forms(Arc::new(client)).await;
            server.abort();
            for (surface, text) in [("client error", &rendered), ("agent", &agent_forms)] {
                assert!(
                    !text.contains(&bearer),
                    "{echo:?}: the {surface} leaked the client's bearer: {text}"
                );
                assert!(
                    text.contains("upstream echo"),
                    "{echo:?}: the server's answer reached the {surface}: {text}"
                );
            }
        }
    }

    /// A refusal for exhausted quota stays one whatever the redaction
    /// removes from its body. This body repeats the request's credential
    /// and holds the begin marker of a private-key block, which the shape
    /// rules replace together with its whole line: the error is classified
    /// from the body as received, and carries no credential.
    #[tokio::test]
    async fn a_quota_refusal_keeps_its_class_whatever_the_redaction_removes() {
        let credential = format!("selfhosted-{}", "madeupcredential".repeat(3));
        let app = Router::new().route(
            "/chat/completions",
            post(|headers: axum::http::HeaderMap| async move {
                let authorization = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                // (The marker is assembled here so no scanner reads the
                // source as a secret.)
                let marker = format!("-----BEGIN {}-----", "PRIVATE KEY");
                (
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    Json(serde_json::json!({
                        "error": {
                            "message": format!(
                                "You exceeded your current quota. Request header \
                                 authorization: {authorization} {marker}"
                            ),
                            "type": "insufficient_quota",
                            "code": "insufficient_quota",
                        },
                    })),
                )
                    .into_response()
            }),
        );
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
            CredentialSigner::ClientBearer,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            let client =
                credential_signed_chat_client(signer, format!("http://{addr}"), &credential);
            let request = LlmRequest::new(
                "catalog-model",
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
            let rendered = rendered_forms(&error);
            assert!(
                !rendered.contains(&credential),
                "{signer:?}: the error leaked the credential: {rendered}"
            );
        }
        server.abort();
    }

    /// A refused health check is classified from the body as received, like
    /// a refused model request: an exhausted-quota body that repeats the
    /// request's credential and holds the begin marker of a private-key
    /// block stays an exhausted quota, and carries no credential.
    #[tokio::test]
    async fn a_refused_health_check_keeps_its_class_whatever_the_redaction_removes() {
        let credential = format!("selfhosted-{}", "madeupcredential".repeat(3));
        let app = Router::new().route(
            "/models",
            axum::routing::get(|headers: axum::http::HeaderMap| async move {
                let authorization = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                // (The marker is assembled here so no scanner reads the
                // source as a secret.)
                let marker = format!("-----BEGIN {}-----", "PRIVATE KEY");
                (
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    Json(serde_json::json!({
                        "error": {
                            "message": format!(
                                "You exceeded your current quota. Request header \
                                 authorization: {authorization} {marker}"
                            ),
                            "type": "insufficient_quota",
                            "code": "insufficient_quota",
                        },
                    })),
                )
                    .into_response()
            }),
        );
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
            CredentialSigner::ClientBearer,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            let client =
                credential_signed_chat_client(signer, format!("http://{addr}"), &credential);
            let error = client
                .health_check()
                .await
                .expect_err("the health check is refused");
            assert!(
                matches!(error, LlmError::QuotaExhausted { .. }),
                "{signer:?}: an exhausted quota stays one: {error:?}"
            );
            let rendered = rendered_forms(&error);
            assert!(
                !rendered.contains(&credential),
                "{signer:?}: the error leaked the credential: {rendered}"
            );
        }
        server.abort();
    }

    /// An ordinary provider error that carries no credential (a message, a
    /// type, a code, a request id, a URL without credentials) reaches the
    /// caller byte for byte, whoever signed the request.
    #[tokio::test]
    async fn an_error_without_a_credential_is_returned_unchanged() {
        const BODY: &str = r#"{"error":{"message":"The model `remote-model` does not exist or you do not have access to it. See https://docs.upstream.invalid/v1/models?page=2 for the list.","type":"invalid_request_error","param":"model","code":"model_not_found"},"request_id":"req_0123456789abcdef"}"#;
        let app = Router::new().route(
            "/chat/completions",
            post(|| async {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    [("content-type", "application/json")],
                    BODY,
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ordinary error server");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve ordinary error server");
        });
        let credential = format!("selfhosted-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientBearer,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            let client =
                credential_signed_chat_client(signer, format!("http://{addr}"), &credential);
            let request = LlmRequest::new(
                "catalog-model",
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
    /// What the raw stub does after the scripted head bytes are on the wire.
    #[derive(Debug, Clone, Copy)]
    enum RawStubTail {
        /// Hold the connection open and write nothing more, ever.
        Silence,
        /// Write SSE keepalive comment lines forever.
        KeepaliveComments,
    }

    /// A raw HTTP/1.1 stub that can leave a response body OPEN after the finish
    /// event.
    ///
    /// The axum stub above cannot express this shape at all: `axum::serve`
    /// always completes the body it is handed, so every stream it serves ends by
    /// itself and the post-finish read window is closed for it by the server. A
    /// test written against that stub therefore cannot construct the hang and
    /// cannot witness the bound.
    ///
    /// The response deliberately carries NEITHER `content-length` NOR
    /// `transfer-encoding`, which per RFC 7230 3.3.3 makes the body end at
    /// connection close. "Hold open" is then just "stop writing", with no chunk
    /// framing to get wrong - and a framing bug here would show up as an early
    /// transport error, which the post-latch read-fault path already turns into
    /// the SAME observable outcome as the bound firing. The elapsed-time
    /// assertions in the tests below exist to tell those two apart.
    async fn spawn_raw_chat_stub(
        head: String,
        tail: RawStubTail,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind raw chat stub");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            let Ok((mut socket, _peer)) = listener.accept().await else {
                return;
            };
            // Read to the end of the request head. The POST body is small
            // enough to sit in the socket buffer, so it never needs draining.
            let mut request = Vec::new();
            let mut read_buffer = [0u8; 1024];
            loop {
                match socket.read(&mut read_buffer).await {
                    Ok(0) | Err(_) => return,
                    Ok(read) => {
                        request.extend_from_slice(&read_buffer[..read]);
                        if request.windows(4).any(|window| window == b"\r\n\r\n") {
                            break;
                        }
                    }
                }
            }
            let response =
                format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n{head}");
            if socket.write_all(response.as_bytes()).await.is_err() {
                return;
            }
            if socket.flush().await.is_err() {
                return;
            }
            match tail {
                // Park forever holding the connection open, so only the
                // client's own bound can end this stream.
                RawStubTail::Silence => std::future::pending::<()>().await,
                RawStubTail::KeepaliveComments => loop {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    if socket.write_all(b": keep-alive\n\n").await.is_err() {
                        return;
                    }
                    if socket.flush().await.is_err() {
                        return;
                    }
                },
            }
        });
        (format!("http://{addr}/v1"), handle)
    }

    struct RawStreamObservation {
        events: Vec<LlmEvent>,
        elapsed: Duration,
    }

    /// Streams one raw-stub body and reports both the events and how long the
    /// stream took to terminate.
    ///
    /// The elapsed time is part of every assertion below. Without it a stub that
    /// failed to hold the connection open would produce a transport error, the
    /// post-latch read-fault path would break out with the same
    /// `Done{Success}` + preserved usage, and the test would pass while proving
    /// nothing at all.
    async fn collect_raw_chat_stream(
        head: &str,
        tail: RawStubTail,
        trailer_window: Duration,
    ) -> RawStreamObservation {
        let (base_url, handle) = spawn_raw_chat_stub(head.to_string(), tail).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, false, false, false),
        )
        .with_post_finish_trailer_window(trailer_window);
        let request = LlmRequest::new(
            "qwen3.8-27b",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        );
        let started = std::time::Instant::now();
        let events: Vec<LlmEvent> = tokio::time::timeout(
            Duration::from_secs(10),
            client.stream(&request).collect::<Vec<_>>(),
        )
        .await
        .expect(
            "the post-finish trailer window must end a stream the server never closes; \
             without it this read is unbounded",
        )
        .into_iter()
        .map(|event| event.expect("stream event"))
        .collect();
        let elapsed = started.elapsed();
        handle.abort();
        RawStreamObservation { events, elapsed }
    }

    async fn spawn_responses_stub_server(
        payload: String,
    ) -> (
        String,
        Arc<Mutex<Vec<Option<String>>>>,
        Arc<Mutex<Vec<Value>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let auth_headers = Arc::new(Mutex::new(Vec::new()));
        let request_bodies = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/responses", post(responses_sse))
            .route("/v1/models", axum::routing::get(models))
            .with_state(ResponsesStubState {
                payload,
                auth_headers: Arc::clone(&auth_headers),
                request_bodies: Arc::clone(&request_bodies),
            });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (
            format!("http://{addr}/v1"),
            auth_headers,
            request_bodies,
            handle,
        )
    }

    #[test]
    fn chat_completions_preserves_ordered_system_messages_exactly_in_place() {
        let messages = vec![
            Message::User(UserMessage::text("work")),
            Message::System(meerkat_core::SystemMessage::new("")),
            Message::User(UserMessage::text("continue")),
            Message::System(meerkat_core::SystemMessage::new(" \t ")),
            Message::System(meerkat_core::SystemMessage::new("duplicate")),
            Message::System(meerkat_core::SystemMessage::new("duplicate")),
        ];
        let original = messages.clone();

        let projected = OpenAiCompatibleClient::convert_to_chat_messages(&messages)
            .expect("convert chat messages");

        assert_eq!(messages, original);
        assert_eq!(projected.len(), 6);
        assert_eq!(projected[0]["role"], "user");
        assert_eq!(projected[0]["content"], "work");
        assert_eq!(projected[1]["role"], "system");
        assert_eq!(projected[1]["content"], "");
        assert_eq!(projected[2]["role"], "user");
        assert_eq!(projected[2]["content"], "continue");
        assert_eq!(projected[3]["role"], "system");
        assert_eq!(projected[3]["content"], " \t ");
        assert_eq!(projected[4]["role"], "system");
        assert_eq!(projected[4]["content"], "duplicate");
        assert_eq!(projected[5]["role"], "system");
        assert_eq!(projected[5]["content"], "duplicate");
    }

    #[test]
    fn chat_completions_system_notice_with_image_emits_typed_image_part() {
        use meerkat_core::{ContentBlock, ImageData, SystemNoticeKind, SystemNoticeMessage};

        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "https://example.test".to_string(),
            None,
            options(true, true, true, true),
        )
        .with_image_input_support(true);
        let projected = client
            .project_replay_messages(&[Message::SystemNotice(SystemNoticeMessage::with_block(
                SystemNoticeKind::ExternalEvent,
                None,
                SystemNoticeBlock::ExternalEvent {
                    source: "console".to_string(),
                    event_type: "operator_message".to_string(),
                    summary: None,
                    body: Some("inspect this".to_string()),
                    payload: None,
                    content: vec![ContentBlock::Image {
                        media_type: "image/png".to_string(),
                        data: ImageData::Inline {
                            data: "iVBOR...".to_string(),
                        },
                    }],
                },
            ))])
            .expect("project chat messages");
        let messages =
            OpenAiCompatibleClient::convert_to_chat_messages(&projected).expect("convert chat");

        assert_eq!(messages[0]["role"], "user");
        let content = messages[0]["content"].as_array().expect("content array");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(
            content[1]["image_url"]["url"],
            "data:image/png;base64,iVBOR..."
        );
    }

    #[test]
    fn chat_completions_comms_response_blocks_lower_once() {
        use meerkat_core::{
            ContentBlock, SystemNoticeDirection, SystemNoticeKind, SystemNoticeMessage,
            SystemNoticePeer,
        };

        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "https://example.test".to_string(),
            None,
            options(true, true, true, true),
        )
        .with_image_input_support(true);
        let projected = client
            .project_replay_messages(&[Message::SystemNotice(SystemNoticeMessage::with_block(
                SystemNoticeKind::Comms,
                None,
                SystemNoticeBlock::Comms {
                    kind: meerkat_core::types::CommsNoticeKind::ResponseTerminal,
                    direction: SystemNoticeDirection::Incoming,
                    peer: Some(SystemNoticePeer {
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
            ))])
            .expect("project chat messages");
        let messages =
            OpenAiCompatibleClient::convert_to_chat_messages(&projected).expect("convert chat");
        let rendered = messages[0]["content"].to_string();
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
    }

    #[test]
    fn chat_completions_runtime_notice_content_lowers_in_order_once() {
        use meerkat_core::{ContentBlock, ImageData, SystemNoticeKind, SystemNoticeMessage};

        let notice = Message::SystemNotice(SystemNoticeMessage::with_block(
            SystemNoticeKind::Generic,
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
        ));
        let client = |image_input| {
            OpenAiCompatibleClient::new_with_options(
                OpenAiCompatibleMode::ChatCompletions,
                "remote-model".to_string(),
                "https://example.test".to_string(),
                None,
                options(true, true, true, true),
            )
            .with_image_input_support(image_input)
        };
        let parts = |image_input| -> Vec<(String, String)> {
            let projected = client(image_input)
                .project_replay_messages(std::slice::from_ref(&notice))
                .expect("project chat messages");
            let messages =
                OpenAiCompatibleClient::convert_to_chat_messages(&projected).expect("convert chat");
            assert_eq!(messages[0]["role"], "user");
            messages[0]["content"]
                .as_array()
                .expect("content array")
                .iter()
                .map(|part| {
                    (
                        part["type"].as_str().unwrap_or_default().to_owned(),
                        part["text"]
                            .as_str()
                            .or_else(|| part["image_url"]["url"].as_str())
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
                .collect()
        };
        let expected = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(kind, value)| ((*kind).to_owned(), (*value).to_owned()))
                .collect()
        };
        assert_eq!(
            parts(true),
            expected(&[
                ("text", "correlated result"),
                ("text", "first"),
                ("image_url", "data:image/png;base64,aW1hZ2Ux"),
                ("text", "second"),
                ("image_url", "data:image/png;base64,aW1hZ2Uy"),
                ("text", "{\"rows\":2}"),
            ]),
            "detail first, then the content in order, once"
        );
        // A target without image input receives each image's text projection
        // in its place, through the same replay capability lowering.
        assert_eq!(
            parts(false),
            expected(&[
                ("text", "correlated result"),
                ("text", "first"),
                ("text", "[image: image/png]"),
                ("text", "second"),
                ("text", "[image: image/png]"),
                ("text", "{\"rows\":2}"),
            ]),
            "a text-only target keeps the same order"
        );
    }

    /// Streams one stub chat-completions body and returns the observed events.
    ///
    /// The timeout is part of the contract under test: the adapter defers its
    /// terminal `Done` until `[DONE]` or the end of the stream, so a stream
    /// carrying no usage event at all must still terminate rather than wait for
    /// accounting that never arrives.
    async fn collect_chat_stream_events(payload: &str) -> Vec<LlmEvent> {
        let (base_url, handle) = spawn_chat_stub_server(payload.to_string()).await;
        // The remote model name deliberately differs from the request model so
        // the accounting assertion below shows which one the adapter attributes
        // to: `validate_provider_turn_usage_identity` compares the accounting
        // model against the active (request) model, not the remote name.
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, false, false, false),
        );
        let request = LlmRequest::new(
            "qwen3.8-27b",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        );
        let events: Vec<LlmEvent> = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            client.stream(&request).collect::<Vec<_>>(),
        )
        .await
        .expect("chat completions stream must terminate")
        .into_iter()
        .map(|event| event.expect("stream event"))
        .collect();
        handle.abort();
        events
    }

    fn usage_update_index(events: &[LlmEvent]) -> Option<usize> {
        events
            .iter()
            .position(|event| matches!(event, LlmEvent::UsageUpdate { .. }))
    }

    fn done_index(events: &[LlmEvent]) -> Option<usize> {
        events
            .iter()
            .position(|event| matches!(event, LlmEvent::Done { .. }))
    }

    fn done_count(events: &[LlmEvent]) -> usize {
        events
            .iter()
            .filter(|event| matches!(event, LlmEvent::Done { .. }))
            .count()
    }

    fn observed_usage(events: &[LlmEvent]) -> Option<&meerkat_core::TurnUsage> {
        events.iter().find_map(|event| match event {
            LlmEvent::UsageUpdate { usage } => Some(usage),
            _ => None,
        })
    }

    fn observed_done_outcome(events: &[LlmEvent]) -> Option<&LlmDoneOutcome> {
        events.iter().find_map(|event| match event {
            LlmEvent::Done { outcome } => Some(outcome),
            _ => None,
        })
    }

    /// Serves each element of `chunks` as a separate paced HTTP body chunk of
    /// raw bytes, so one character can straddle two network reads.
    async fn paced_byte_chat_sse(State(chunks): State<Vec<Vec<u8>>>) -> impl IntoResponse {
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

    /// The text and every event of one paced chat-completions byte stream.
    async fn collect_paced_chat_bytes(chunks: Vec<Vec<u8>>) -> (String, Vec<LlmEvent>) {
        let app = Router::new()
            .route("/v1/chat/completions", post(paced_byte_chat_sse))
            .route("/v1/models", axum::routing::get(models))
            .with_state(chunks);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            format!("http://{addr}/v1"),
            None,
            options(true, false, false, false),
        );
        let request = LlmRequest::new(
            "qwen3.8-27b",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        );
        let events: Vec<LlmEvent> = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            client.stream(&request).collect::<Vec<_>>(),
        )
        .await
        .expect("chat completions stream must terminate")
        .into_iter()
        .map(|event| event.expect("stream event"))
        .collect();
        handle.abort();
        let text = events
            .iter()
            .filter_map(|event| match event {
                LlmEvent::TextDelta { delta, .. } => Some(delta.as_str()),
                _ => None,
            })
            .collect();
        (text, events)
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

    const SPLIT_TEXT: &str = "don\u{2019}t panic \u{1F642}";

    fn split_chat_payload(text_json: &str) -> String {
        format!(
            concat!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{}\"}}}}]}}\n\n",
                "data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\n",
                "data: {{\"choices\":[],\"usage\":{{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}}}\n\n",
                "data: [DONE]\n\n"
            ),
            text_json
        )
    }

    /// A character split across network chunks reaches the chat-completions
    /// text exactly, never as U+FFFD, wherever the chunk boundary falls.
    /// (Fails-old: each chunk was decoded on its own, so a split character
    /// became U+FFFD.)
    #[tokio::test]
    async fn chat_completions_text_split_inside_a_multibyte_character_arrives_exact() {
        let payload = split_chat_payload(SPLIT_TEXT);
        let mut failures = Vec::new();
        for (case, chunks) in utf8_split_cases(&payload, SPLIT_TEXT) {
            let (text, events) = collect_paced_chat_bytes(chunks).await;
            if text != SPLIT_TEXT
                || !matches!(
                    observed_done_outcome(&events),
                    Some(LlmDoneOutcome::Success { .. })
                )
            {
                failures.push(format!("{case}: {text:?} {events:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// A complete line that is not valid UTF-8 before the finish fails the
    /// turn as a stream parse error, never replaced with U+FFFD; after the
    /// finish it ends the stream like any other undecodable line there.
    /// (Fails-old: the invalid byte became U+FFFD in the text and the turn
    /// succeeded.)
    #[tokio::test]
    async fn chat_completions_line_with_invalid_utf8_is_a_stream_parse_error() {
        let mut before = split_chat_payload("bad \u{0001} byte").into_bytes();
        let marker = before
            .iter()
            .position(|byte| *byte == 0x01)
            .expect("marker byte");
        before[marker] = 0xFF;
        let (text, events) = collect_paced_chat_bytes(vec![before]).await;
        assert!(!text.contains('\u{FFFD}'), "{text:?}");
        assert!(
            matches!(
                observed_done_outcome(&events),
                Some(LlmDoneOutcome::Error {
                    error: LlmError::StreamParseError { .. }
                })
            ),
            "{events:?}"
        );

        let mut after = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"usage\":{\"prompt_tokens\":56,\"completion_tokens\":16,\"total_tokens\":72}}\n\n",
            "data: keep-\u{0001}-alive\n\n"
        )
        .as_bytes()
        .to_vec();
        let marker = after
            .iter()
            .position(|byte| *byte == 0x01)
            .expect("marker byte");
        after[marker] = 0xFF;
        let (text, events) = collect_paced_chat_bytes(vec![after]).await;
        assert_eq!(text, "ok");
        assert!(
            matches!(
                observed_done_outcome(&events),
                Some(LlmDoneOutcome::Success { .. })
            ),
            "an invalid line after the finish ends a delivered turn: {events:?}"
        );
    }

    /// A stream that ends inside a line before the finish is an incomplete
    /// response, retried like any other cut stream, also when it ends inside a
    /// character: the error keeps the line's text up to the cut and says where
    /// decoding stops, instead of carrying U+FFFD. After the finish the cut
    /// bytes are trailing bytes of a complete turn. (Fails-old on the message
    /// only: it carried U+FFFD.)
    #[tokio::test]
    async fn chat_completions_stream_cut_inside_a_character_is_an_incomplete_response() {
        let cut = |payload: &str| {
            let at = payload.find('\u{2019}').expect("a 3-byte character") + 2;
            payload.as_bytes()[..at].to_vec()
        };
        let before = cut(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"don\u{2019}t\"}}]}\n\n"
        ));
        let (text, events) = collect_paced_chat_bytes(vec![before]).await;
        assert_eq!(text, "ok ");
        match observed_done_outcome(&events) {
            Some(LlmDoneOutcome::Error { error }) => {
                assert!(error.is_retryable(), "{error:?}");
                let LlmError::IncompleteResponse { message } = error else {
                    panic!("expected IncompleteResponse, got {error:?}");
                };
                assert!(
                    !message.contains('\u{FFFD}')
                        && message.contains(r#""content":"don (not valid UTF-8 from byte "#),
                    "{message}"
                );
            }
            other => panic!("expected Done{{Error}}, got {other:?}"),
        }

        let after = cut(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"don\u{2019}t\"}}]}\n\n"
        ));
        let (text, events) = collect_paced_chat_bytes(vec![after]).await;
        assert_eq!(text, "ok");
        assert!(
            matches!(
                observed_done_outcome(&events),
                Some(LlmDoneOutcome::Success { .. })
            ),
            "{events:?}"
        );
    }

    /// A provider error envelope BEFORE the finish event must fail the turn.
    ///
    /// Regression guard for the second-order defect introduced by making
    /// `choices` `#[serde(default)]`: with that default and no error arm, this
    /// envelope decodes as a valid EMPTY CHUNK and is silently ignored, so a
    /// server that dies mid-stream presents as a SUCCESSFUL turn carrying
    /// truncated text. Silent truncation reported as success is strictly worse
    /// than the parse failure it replaced.
    #[tokio::test]
    async fn chat_completions_provider_error_before_finish_fails_the_turn() {
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"object\":\"error\",\"message\":\"engine core proc died\"}\n\n",
            "data: [DONE]\n\n"
        ))
        .await;

        let outcome = observed_done_outcome(&events).expect("terminal done");
        // Rendered rather than matched, so a wrongly-successful turn fails this
        // assertion with the outcome in the message instead of needing a
        // `panic!` arm (which `-D clippy::panic` rejects).
        let rendered = match outcome {
            LlmDoneOutcome::Error { error } => error.to_string(),
            LlmDoneOutcome::Success { stop_reason, .. } => {
                format!("SUCCESS({stop_reason:?}) - the turn was not failed at all")
            }
        };
        assert!(
            rendered.contains("engine core proc died"),
            "a provider error before the finish event must fail the turn carrying the \
             provider's own message, not present as a success with truncated text; \
             got {rendered}; events {events:?}"
        );
    }

    /// The nested `{"error":{...}}` envelope shape, same rule.
    #[tokio::test]
    async fn chat_completions_nested_provider_error_before_finish_fails_the_turn() {
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"error\":{\"message\":\"upstream exploded\"}}\n\n"
        ))
        .await;

        let outcome = observed_done_outcome(&events).expect("terminal done");
        assert!(
            matches!(outcome, LlmDoneOutcome::Error { .. }),
            "nested provider error envelope must fail the turn, got {events:?}"
        );
    }

    /// An undecodable line AFTER the stop reason is latched must NOT fail a
    /// turn whose answer already reached the caller.
    ///
    /// Regression guard for the read-window defect: latching the stop reason
    /// extended the read past the finish event, so bytes the adapter never used
    /// to read became load-bearing. A keepalive or any other undecodable line
    /// there previously turned a complete, delivered turn into a RETRYABLE
    /// failure - answer streams, turn fails, retry answers again, which is the
    /// exact shape of the P0 the latch was added to fix.
    #[tokio::test]
    async fn chat_completions_undecodable_line_after_finish_does_not_fail_the_turn() {
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"usage\":{\"prompt_tokens\":56,\"completion_tokens\":16,\"total_tokens\":72}}\n\n",
            "data: keep-alive\n\n"
        ))
        .await;

        let outcome = observed_done_outcome(&events).expect("terminal done");
        assert!(
            matches!(outcome, LlmDoneOutcome::Success { .. }),
            "an undecodable line after the latch must end the stream, not fail a \
             delivered turn; got {events:?}"
        );
        let usage = observed_usage(&events).expect("usage captured before the undecodable line");
        assert_eq!(usage.as_usage().input_tokens, 56);
        assert_eq!(done_count(&events), 1, "exactly one terminal Done");
    }

    #[tokio::test]
    async fn chat_completions_usage_only_event_after_finish_is_not_discarded() {
        // The finish event and the `stream_options.include_usage` accounting are
        // separate SSE events here, which is how vLLM streams. Every fixture in
        // this file used to co-locate them in one chunk, so the corpus encoded
        // one provider's chunking as if it were the protocol and could not
        // express this stream at all.
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":56,\"completion_tokens\":16,\"total_tokens\":72}}\n\n",
            "data: [DONE]\n\n"
        ))
        .await;

        let usage_index = usage_update_index(&events).expect(
            "a usage-only event after the finish event must still reach the consumer; \
             discarding it is what left the turn with no normalized accounting evidence",
        );
        let terminal_index = done_index(&events).expect("terminal done");
        assert!(
            usage_index < terminal_index,
            "UsageUpdate must be emitted before the terminal Done, got {events:?}"
        );
        assert_eq!(done_count(&events), 1, "exactly one terminal Done");

        let usage = observed_usage(&events).expect("usage update");
        assert_eq!(usage.input_tokens, 56);
        assert_eq!(usage.output_tokens, 16);
        // A `TurnUsage` exists at all only because the adapter minted normalized
        // accounting for it, which is precisely the evidence the turn commit
        // requires.
        assert_eq!(usage.accounting().model, "qwen3.8-27b");
        assert!(matches!(
            observed_done_outcome(&events),
            Some(LlmDoneOutcome::Success {
                stop_reason: StopReason::EndTurn,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn chat_completions_separate_usage_event_preserves_length_finish_reason() {
        // The reported production stream: metadata, deltas, `finish:length`,
        // then a usage-only event, then `[DONE]`. `length` (not `stop`)
        // distinguishes a remembered finish reason from a defaulted one:
        // `stop` and "nothing latched" both project to `EndTurn`.
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"!\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":56,\"completion_tokens\":16,\"total_tokens\":72}}\n\n",
            "data: [DONE]\n\n"
        ))
        .await;

        let usage_index = usage_update_index(&events).expect("usage-only event after finish");
        let terminal_index = done_index(&events).expect("terminal done");
        assert!(
            usage_index < terminal_index,
            "UsageUpdate must be emitted before the terminal Done, got {events:?}"
        );
        assert_eq!(done_count(&events), 1, "exactly one terminal Done");
        assert!(
            matches!(
                observed_done_outcome(&events),
                Some(LlmDoneOutcome::Success {
                    stop_reason: StopReason::MaxTokens,
                    ..
                })
            ),
            "the deferred Done must carry the remembered finish reason, got {events:?}"
        );
    }

    #[test]
    fn chat_finish_reasons_map_to_typed_stops() {
        for (raw, expected) in [
            ("stop", StopReason::EndTurn),
            ("eos", StopReason::EndTurn),
            ("eos_token", StopReason::EndTurn),
            ("stop_sequence", StopReason::StopSequence),
            ("length", StopReason::MaxTokens),
            ("tool_calls", StopReason::ToolUse),
            ("function_call", StopReason::ToolUse),
            ("content_filter", StopReason::ContentFilter),
        ] {
            assert_eq!(chat_finish_reason_stop(raw).expect(raw), expected, "{raw}");
        }
    }

    /// An unknown finish reason is not a natural end of turn: the response
    /// fails as incomplete (retried, nothing committed) and names the reason.
    #[tokio::test]
    async fn chat_completions_unknown_finish_reason_fails_the_response() {
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"abort\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":1}}\n\n",
            "data: [DONE]\n\n"
        ))
        .await;

        assert_eq!(done_count(&events), 1, "{events:?}");
        match observed_done_outcome(&events) {
            Some(LlmDoneOutcome::Error {
                error: LlmError::IncompleteResponse { message },
            }) => assert!(message.contains("'abort'"), "{message}"),
            other => panic!("expected Done{{Error{{IncompleteResponse}}}}, got {other:?}"),
        }
    }

    /// A refusal the model streams in `delta.refusal` is never
    /// answer text. It wins over the finish reason and ends the response as a
    /// refusal, its text the stop's provider detail.
    #[tokio::test]
    async fn chat_completions_refusal_ends_as_a_refusal_with_its_text() {
        for (label, stream) in [
            (
                "finish stop",
                concat!(
                    "data: {\"choices\":[{\"delta\":{\"refusal\":\"I can't \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"refusal\":\"help with that.\"},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                ),
            ),
            (
                "no finish reason",
                concat!(
                    "data: {\"choices\":[{\"delta\":{\"refusal\":\"I can't help with that.\"}}]}\n\n",
                    "data: [DONE]\n\n"
                ),
            ),
        ] {
            let events = collect_chat_stream_events(stream).await;
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, LlmEvent::TextDelta { .. })),
                "{label}: a refusal is never answer text: {events:?}"
            );
            assert_eq!(done_count(&events), 1, "{label}: {events:?}");
            match observed_done_outcome(&events) {
                Some(LlmDoneOutcome::Success {
                    stop_reason: StopReason::Refusal,
                    stop_detail,
                    ..
                }) => assert_eq!(
                    stop_detail.as_deref(),
                    Some(&ProviderStopDetail::openai(
                        "refusal",
                        Some("I can't help with that.".to_string())
                    )),
                    "{label}"
                ),
                other => panic!("{label}: expected a refusal, got {other:?}"),
            }
        }
    }

    /// #1888: a `delta.refusal` that is not a string never fails the chunk
    /// that carries it: it reads as no text, and the rest of the refusal
    /// still ends the response as a refusal.
    #[tokio::test]
    async fn chat_completions_malformed_refusal_piece_never_fails_the_stream() {
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"refusal\":7}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"refusal\":\"I can't help with that.\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        ))
        .await;
        assert_eq!(done_count(&events), 1, "{events:?}");
        match observed_done_outcome(&events) {
            Some(LlmDoneOutcome::Success {
                stop_reason: StopReason::Refusal,
                stop_detail,
                ..
            }) => assert_eq!(
                stop_detail.as_deref(),
                Some(&ProviderStopDetail::openai(
                    "refusal",
                    Some("I can't help with that.".to_string())
                ))
            ),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// A `content_filter` finish carries its raw reason as provider detail; a
    /// natural stop carries none.
    #[tokio::test]
    async fn chat_completions_content_filter_carries_its_reason() {
        for (finish_reason, expected_stop, expected_detail) in [
            (
                "content_filter",
                StopReason::ContentFilter,
                Some(ProviderStopDetail::openai("content_filter", None)),
            ),
            ("stop", StopReason::EndTurn, None),
        ] {
            let stream = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"partial\"}},\"finish_reason\":\"{finish_reason}\"}}]}}\n\ndata: [DONE]\n\n"
            );
            let events = collect_chat_stream_events(&stream).await;
            match observed_done_outcome(&events) {
                Some(LlmDoneOutcome::Success {
                    stop_reason,
                    stop_detail,
                    ..
                }) => {
                    assert_eq!(*stop_reason, expected_stop, "{finish_reason}");
                    assert_eq!(
                        stop_detail.as_deref(),
                        expected_detail.as_ref(),
                        "{finish_reason}"
                    );
                }
                other => panic!("{finish_reason}: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn chat_completions_separate_usage_event_terminates_without_done_sentinel() {
        // Same split chunking, but the server closes the body instead of
        // sending `[DONE]`. End of stream must close the turn too.
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":56,\"completion_tokens\":16,\"total_tokens\":72}}\n\n"
        ))
        .await;

        let usage_index = usage_update_index(&events).expect("usage-only event after finish");
        let terminal_index = done_index(&events).expect("terminal done at end of stream");
        assert!(usage_index < terminal_index, "got {events:?}");
        assert_eq!(done_count(&events), 1, "exactly one terminal Done");
    }

    #[tokio::test]
    async fn chat_completions_stream_without_any_usage_event_still_terminates() {
        // Deferring the terminal Done must not introduce a wait for accounting
        // a server never sends. This stream terminates with the same successful
        // Done it produced before the fix, carrying no usage event.
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        ))
        .await;

        assert!(
            usage_update_index(&events).is_none(),
            "this stream carries no usage event, got {events:?}"
        );
        assert_eq!(done_count(&events), 1, "exactly one terminal Done");
        assert!(matches!(
            observed_done_outcome(&events),
            Some(LlmDoneOutcome::Success {
                stop_reason: StopReason::EndTurn,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn chat_close_on_a_line_boundary_needs_terminal_evidence() {
        for stream in [
            "",
            ": keepalive\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking\"}}]}\n\n",
        ] {
            let events = collect_chat_stream_events(stream).await;
            assert_eq!(done_count(&events), 1);
            let Some(LlmDoneOutcome::Error { error }) = observed_done_outcome(&events) else {
                panic!("body ended before any finish: {events:?}");
            };
            assert!(matches!(error, LlmError::IncompleteResponse { .. }));
            assert!(error.is_retryable());
        }
    }

    #[tokio::test]
    async fn chat_close_with_only_usage_after_text_keeps_accounting_and_fails_the_turn() {
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":4,\"total_tokens\":16}}\n\n"
        )).await;
        assert_eq!(done_count(&events), 1);
        assert!(usage_update_index(&events).expect("usage") < done_index(&events).expect("done"));
        assert!(matches!(
            observed_done_outcome(&events),
            Some(LlmDoneOutcome::Error {
                error: LlmError::IncompleteResponse { .. }
            })
        ));
    }

    #[tokio::test]
    async fn chat_close_with_pending_calls_cannot_silently_discard_them() {
        // A syntactically complete argument object is still a delta.
        for arguments in ["{", "{}"] {
            let chunk = serde_json::json!({"choices":[{"delta":{"tool_calls":[{
                "index":0, "id":"a", "function":{"name":"list", "arguments":arguments}
            }]}}]});
            for end in ["", "data: [DONE]\n\n"] {
                let events = collect_chat_stream_events(&format!("data: {chunk}\n\n{end}")).await;
                assert_eq!(done_count(&events), 1);
                assert!(
                    !events
                        .iter()
                        .any(|e| matches!(e, LlmEvent::ToolCallComplete { .. }))
                );
                assert!(
                    matches!(
                        observed_done_outcome(&events),
                        Some(LlmDoneOutcome::Error {
                            error: LlmError::IncompleteResponse { .. }
                        })
                    ),
                    "{events:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn chat_close_with_an_explicit_sentinel_still_completes_plain_text() {
        let events = collect_chat_stream_events(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
            "data: [DONE]\n\n"
        ))
        .await;
        assert_eq!(done_count(&events), 1);
        assert!(matches!(
            observed_done_outcome(&events),
            Some(LlmDoneOutcome::Success {
                stop_reason: StopReason::EndTurn,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn chat_completions_stream_without_usage_or_sentinel_still_terminates() {
        // Neither usage nor `[DONE]`: only the end of the body closes this turn.
        let events = collect_chat_stream_events(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
        )
        .await;

        assert!(usage_update_index(&events).is_none());
        assert_eq!(done_count(&events), 1, "exactly one terminal Done");
        assert!(matches!(
            observed_done_outcome(&events),
            Some(LlmDoneOutcome::Success {
                stop_reason: StopReason::EndTurn,
                ..
            })
        ));
    }

    /// The post-finish window must sit well inside the agent loop's
    /// stream-inactivity watchdog.
    ///
    /// Both windows start at ~the finish-event chunk (the watchdog re-arms on
    /// it), so if this one were equal or longer, finish-then-silence would race
    /// the adapter's non-destructive end-of-stream against the loop's RETRYABLE
    /// `StreamStalled` - a retryable failure after the answer already reached
    /// the caller, which is the original P0's user-visible shape.
    #[test]
    fn post_finish_trailer_window_is_well_inside_the_stall_window() {
        let stall = meerkat_core::DEFAULT_STREAM_INACTIVITY_TIMEOUT;
        assert!(
            DEFAULT_POST_FINISH_TRAILER_WINDOW * 2 < stall,
            "the post-finish trailer window ({DEFAULT_POST_FINISH_TRAILER_WINDOW:?}) must be \
             well inside the stream-inactivity window ({stall:?}), or the adapter's \
             end-of-stream races the agent loop's retryable stall verdict"
        );
        // A model can declare its own window: config validation refuses a
        // self-hosted one below the minimum, and every catalog row's window
        // must clear it too, so no per-model window comes within twice this
        // trailer wait.
        let minimum = meerkat_core::MIN_MODEL_STREAM_INACTIVITY_TIMEOUT;
        assert!(
            DEFAULT_POST_FINISH_TRAILER_WINDOW * 2 <= minimum,
            "the shortest per-model stream-inactivity window ({minimum:?}) must be at least \
             twice the post-finish trailer window ({DEFAULT_POST_FINISH_TRAILER_WINDOW:?})"
        );
        for caps in meerkat_models::all_capabilities() {
            if let Some(window) = caps.stream_inactivity_timeout_secs {
                assert!(
                    Duration::from_secs(window) >= minimum,
                    "catalog row {} declares a {window} s stream-inactivity window, under the \
                     {minimum:?} minimum",
                    caps.id
                );
            }
        }
    }

    #[tokio::test]
    async fn chat_completions_finish_then_held_open_connection_terminates_with_usage() {
        // The shape the latch introduced and nothing bounded: the server sends
        // the finish event and the accounting trailer, then holds the connection
        // open without closing the body. Before the bound, this read never
        // returned - the HTTP client has no timeout, so the only remaining
        // authority was the agent loop's stall watchdog, whose expiry is a
        // RETRYABLE failure of an already-delivered turn.
        let window = Duration::from_millis(300);
        let observation = collect_raw_chat_stream(
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":56,\"completion_tokens\":16,\"total_tokens\":72}}\n\n",
            ),
            RawStubTail::Silence,
            window,
        )
        .await;

        let events = &observation.events;
        assert!(
            matches!(
                observed_done_outcome(events),
                Some(LlmDoneOutcome::Success {
                    stop_reason: StopReason::EndTurn,
                    ..
                })
            ),
            "an unclosed body after the latch is END OF STREAM carrying the latched stop \
             reason, not a turn failure and not a retryable one; got {events:?}"
        );
        assert_eq!(
            done_count(events),
            1,
            "exactly one terminal Done: {events:?}"
        );
        let usage = observed_usage(events)
            .expect("the accounting that arrived before the silence must be preserved");
        assert_eq!(usage.as_usage().input_tokens, 56);
        assert_eq!(usage.as_usage().output_tokens, 16);
        assert_eq!(usage.accounting().model, "qwen3.8-27b");
        assert!(
            observation.elapsed >= window,
            "the stream must have ended because the trailer window expired, not because the \
             stub closed early and tripped the post-latch read-fault path: elapsed \
             {:?} < window {window:?}",
            observation.elapsed
        );
    }

    #[tokio::test]
    async fn chat_completions_keepalive_comments_after_finish_do_not_extend_the_window() {
        // Keepalive comments are the case the agent loop's watchdog cannot see:
        // each comment-only chunk yields `WireLiveness`, every yielded item
        // re-arms that watchdog, so a server commenting forever after the finish
        // event is a permanently healthy stream to it. The trailer window is
        // therefore measured from the latch and re-armed by nothing - including
        // these comments.
        let window = Duration::from_millis(300);
        let observation = collect_raw_chat_stream(
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":56,\"completion_tokens\":16,\"total_tokens\":72}}\n\n",
            ),
            RawStubTail::KeepaliveComments,
            window,
        )
        .await;

        let events = &observation.events;
        assert!(
            matches!(
                observed_done_outcome(events),
                Some(LlmDoneOutcome::Success {
                    stop_reason: StopReason::EndTurn,
                    ..
                })
            ),
            "endless keepalive comments after the latch must end the stream successfully; \
             got {events:?}"
        );
        assert_eq!(
            done_count(events),
            1,
            "exactly one terminal Done: {events:?}"
        );
        let usage = observed_usage(events)
            .expect("the accounting that arrived before the keepalives must be preserved");
        assert_eq!(usage.as_usage().input_tokens, 56);
        assert!(
            observation.elapsed >= window,
            "elapsed {:?} < window {window:?}: the stub closed early instead of commenting",
            observation.elapsed
        );
        // A window re-armed by wire liveness never expires against a stub that
        // comments every 20ms, so a finite elapsed at all is the assertion. The
        // ceiling is deliberately many multiples of the window so that a loaded
        // build host cannot fail it.
        assert!(
            observation.elapsed < window * 16,
            "keepalive comments must not buy more trailer time: elapsed {:?} against a \
             {window:?} window",
            observation.elapsed
        );
    }

    #[tokio::test]
    async fn chat_completions_finish_then_silence_without_usage_mints_no_accounting() {
        // Finish, then silence, and the server never sent accounting at all. The
        // bound must still end the stream - and must NOT invent usage to make
        // the turn look accounted for. Absent accounting is owned downstream, by
        // the commit path, which is the only place that can report it honestly.
        let window = Duration::from_millis(300);
        let observation = collect_raw_chat_stream(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            RawStubTail::Silence,
            window,
        )
        .await;

        let events = &observation.events;
        assert!(
            matches!(
                observed_done_outcome(events),
                Some(LlmDoneOutcome::Success {
                    stop_reason: StopReason::EndTurn,
                    ..
                })
            ),
            "an unclosed body with no trailer at all is still END OF STREAM; got {events:?}"
        );
        assert_eq!(
            done_count(events),
            1,
            "exactly one terminal Done: {events:?}"
        );
        assert!(
            usage_update_index(events).is_none(),
            "no accounting arrived, so none may be minted or substituted here: {events:?}"
        );
        assert!(
            observation.elapsed >= window,
            "elapsed {:?} < window {window:?}: the stub closed early instead of holding open",
            observation.elapsed
        );
    }

    #[tokio::test]
    async fn chat_completions_stream_accumulates_tool_calls() {
        let payload = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"/tmp/a\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":4}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();
        let (base_url, handle) = spawn_chat_stub_server(payload).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, false, false, false),
        );
        let request = LlmRequest::new(
            "gemma-4-31b",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let events: Vec<_> = client.stream(&request).collect().await;
        let mut saw_complete = false;
        let mut saw_done = false;
        for event in events {
            let event = event.expect("event");
            match event {
                LlmEvent::ToolCallComplete { id, name, args, .. } => {
                    saw_complete = true;
                    assert_eq!(id, "call_1");
                    assert_eq!(name, "read_file");
                    assert_eq!(args["path"], "/tmp/a");
                }
                LlmEvent::Done { outcome } => {
                    saw_done = true;
                    assert!(matches!(
                        outcome,
                        LlmDoneOutcome::Success {
                            stop_reason: StopReason::ToolUse,
                            ..
                        }
                    ));
                }
                _ => {}
            }
        }
        assert!(saw_complete);
        assert!(saw_done);
        handle.abort();
    }

    /// Where a chat tool call's arguments go: the value read of the buffered
    /// text keeps a key the JSON layer reserves for itself, and the stream
    /// adapter this value is handed to refuses it. Arguments in which the
    /// layer's own token is the first key of an object never reach that
    /// value: the response fails as one whose tool call arguments are not
    /// JSON.
    #[tokio::test]
    async fn a_chat_tool_call_with_a_reserved_key_in_its_arguments_is_handed_to_the_adapters_check()
    {
        async fn events(arguments: &str) -> Vec<LlmEvent> {
            let call = serde_json::json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "call_1",
                            "function": { "name": "read_file", "arguments": arguments },
                        }],
                    },
                }],
            });
            let payload = format!(
                "data: {call}\n\ndata: {{\"choices\":[{{\"finish_reason\":\"tool_calls\"}}],\"usage\":{{\"prompt_tokens\":10,\"completion_tokens\":4}}}}\n\ndata: [DONE]\n\n"
            );
            let (base_url, handle) = spawn_chat_stub_server(payload).await;
            let client = OpenAiCompatibleClient::new_with_options(
                OpenAiCompatibleMode::ChatCompletions,
                "remote-model".to_string(),
                base_url,
                None,
                options(true, false, false, false),
            );
            let request = LlmRequest::new(
                "gemma-4-31b",
                vec![Message::User(UserMessage::text("hello".to_string()))],
            );
            let events: Vec<_> = client.stream(&request).collect().await;
            handle.abort();
            events
                .into_iter()
                .map(|event| event.expect("stream wrapper should convert errors to Done"))
                .collect()
        }

        let refused = r#"{"path":"/tmp/a","$serde_json::private::RawValue":"{}"}"#;
        let seen = events(refused).await;
        let completed: Vec<&Value> = seen
            .iter()
            .filter_map(|event| match event {
                LlmEvent::ToolCallComplete { args, .. } => Some(args),
                _ => None,
            })
            .collect();
        let [args] = completed.as_slice() else {
            panic!("one completed call: {seen:?}");
        };
        assert_eq!(
            meerkat_core::ToolArgumentsRefusal::of_value(args),
            Some(meerkat_core::ToolArgumentsRefusal::ReservedKey)
        );

        let own_token = r#"{"$serde_json::private::RawValue":"{\"path\":\"/tmp/a\"}"}"#;
        let seen = events(own_token).await;
        assert!(
            !seen
                .iter()
                .any(|event| matches!(event, LlmEvent::ToolCallComplete { .. })),
            "no call is handed on: {seen:?}"
        );
        assert!(
            matches!(
                seen.last(),
                Some(LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error {
                        error: LlmError::StreamParseError { message },
                    },
                }) if message.contains("invalid tool call arguments JSON")
            ),
            "the response fails as arguments that are not JSON: {:?}",
            seen.last()
        );
    }

    #[tokio::test]
    async fn chat_completions_stream_malformed_tool_args_fail_closed() {
        // A tool call whose accumulated argument JSON is truncated must NOT be
        // silently dropped and laundered into Done{Success}. It must surface as
        // a terminal Done{Error{StreamParseError}}.
        let payload = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":4}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();
        let (base_url, handle) = spawn_chat_stub_server(payload).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, false, false, false),
        );
        let request = LlmRequest::new(
            "gemma-4-31b",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let events: Vec<_> = client.stream(&request).collect().await;
        let mut saw_complete = false;
        let mut saw_success_done = false;
        let mut terminal_error = None;
        for event in events {
            match event {
                Ok(LlmEvent::ToolCallComplete { .. }) => saw_complete = true,
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error { error },
                }) => terminal_error = Some(error),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { .. },
                }) => saw_success_done = true,
                Err(error) => terminal_error = Some(error),
                _ => {}
            }
        }
        assert!(
            !saw_complete,
            "malformed tool args must not produce a ToolCallComplete"
        );
        assert!(
            !saw_success_done,
            "malformed tool args must not be laundered into a successful Done"
        );
        assert!(
            matches!(terminal_error, Some(LlmError::StreamParseError { .. })),
            "expected terminal StreamParseError, got {terminal_error:?}"
        );
        handle.abort();
    }

    fn chat_tool_frames(frames: &[Value]) -> String {
        let mut payload = String::new();
        for calls in frames {
            let frame = serde_json::json!({"choices":[{"delta":{"tool_calls": calls}}]});
            payload.push_str(&format!("data: {frame}\n\n"));
        }
        payload + &chat_finish_chunk("tool_calls")
    }

    #[tokio::test]
    async fn chat_tool_fragments_have_one_identity_through_completion() {
        use serde_json::json;
        // A genuine provider id can look like the id we generate. The
        // other call's id arrives after the first argument fragment.
        let payload = chat_tool_frames(&[
            json!([{"index":1, "id":"tool_call_real", "function":{"name":"second", "arguments":"{}"}}]),
            json!([{"index":0, "function":{"name":"first", "arguments":"{"}}]),
            json!([{"index":1, "id":"tool_call_real", "function":{"name":"second"}}]),
            json!([{"index":0, "id":"late", "function":{"arguments":"}"}}]),
        ]);
        let events = collect_chat_stream_events(&payload).await;
        let deltas: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                LlmEvent::ToolCallDelta { id, args_delta, .. } => {
                    Some((id.as_str(), args_delta.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(deltas, [("tool_call_real", "{}"), ("late", "{}")]);
        // The adapter publishes completions in provider index order.
        let completed: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                LlmEvent::ToolCallComplete { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(completed, ["late", "tool_call_real"]);
        // The shared BlockAssembler preserves the order in which the
        // identified deltas started, even if they complete in reverse.
        assert_eq!(
            handed_tool_calls(&chat_stream_adapter_result(&payload).await),
            [
                ("tool_call_real".into(), "second".into(), json!({})),
                ("late".into(), "first".into(), json!({})),
            ]
        );
        // A single call from an endpoint with neither field keeps its
        // deterministic local id across the delta and the completed call.
        let implicit = chat_tool_frames(&[
            json!([{"function":{"name":"list","arguments":"{"}}]),
            json!([{"function":{"arguments":"}"}}]),
        ]);
        let events = collect_chat_stream_events(&implicit).await;
        assert!(events.iter().any(|e| matches!(e, LlmEvent::ToolCallDelta { id, args_delta, .. } if id == "tool_call_0" && args_delta == "{}")));
        assert_eq!(
            handed_tool_calls(&chat_stream_adapter_result(&implicit).await),
            [("tool_call_0".into(), "list".into(), json!({})),]
        );
    }

    #[tokio::test]
    async fn chat_tool_calls_finish_rejects_an_empty_or_incomplete_batch() {
        use serde_json::json;
        for payload in [
            chat_tool_frames(&[]),
            chat_tool_frames(&[json!([{"index":0,"id":"a","function":{"arguments":"{}"}}])]),
            chat_tool_frames(&[
                json!([{"index":0,"id":"a","function":{"name":"list","arguments":"{}"}}]),
                json!([{"index":1,"id":"b","function":{"arguments":"{}"}}]),
            ]),
            chat_tool_frames(&[
                json!([{"index":0,"id":"a","function":{"arguments":"{}"}}]),
                json!([{"index":1,"id":"b","function":{"name":"list","arguments":"{}"}}]),
            ]),
        ] {
            let events = collect_chat_stream_events(&payload).await;
            assert_eq!(done_count(&events), 1);
            assert!(matches!(
                observed_done_outcome(&events),
                Some(LlmDoneOutcome::Error {
                    error: LlmError::IncompleteResponse { .. }
                })
            ));
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, LlmEvent::ToolCallComplete { .. })),
                "{events:?}"
            );
        }
    }

    #[tokio::test]
    async fn chat_conflicting_tool_fragments_never_complete_a_call() {
        use serde_json::json;
        for (initial, other) in [
            ("tool_call_real", json!({"index":0,"id":"replacement"})),
            ("real", json!({"index":0,"id":"replacement"})),
            ("real", json!({"index":0,"id":""})),
            ("real", json!({"index":0,"function":{"name":"different"}})),
            (
                "real",
                json!({"index":1,"id":"real","function":{"name":"second"}}),
            ),
            (
                "tool_call_1",
                json!({"index":1,"function":{"name":"second"}}),
            ),
        ] {
            let payload = chat_tool_frames(&[
                json!([{"index":0,"id":initial,"function":{"name":"first","arguments":"{\"value\":\"fragment_body\"}"}}]),
                json!([other]),
            ]);
            let events = collect_chat_stream_events(&payload).await;
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, LlmEvent::ToolCallComplete { .. }))
            );
            assert!(
                matches!(events.last(), Some(LlmEvent::Done { outcome: LlmDoneOutcome::Error {
                error: LlmError::StreamParseError { message },
            }}) if !message.contains("fragment_body")),
                "{events:?}"
            );
        }
    }

    #[tokio::test]
    async fn chat_never_merges_fragments_from_distinct_choices_or_ambiguous_indices() {
        use serde_json::json;
        let fragment = json!({"tool_calls":[{"index":0,"id":"real","function":{"name":"first"}}]});
        for choices in [
            json!([{"index":1,"delta":fragment}]),
            json!([{"delta":fragment},{"delta":fragment}]),
            json!([{"delta":{"tool_calls":[{"index":1,"id":"other"},{"function":{"arguments":"{}"}}]}}]),
            json!([{"delta":{"tool_calls":[{"function":{"name":"first"}},{"function":{"name":"first"}}]}}]),
        ] {
            let payload = format!(
                "data: {}\n\n{}",
                json!({"choices":choices}),
                chat_finish_chunk("tool_calls")
            );
            let events = collect_chat_stream_events(&payload).await;
            assert!(matches!(
                events.last(),
                Some(LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error { .. }
                })
            ));
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, LlmEvent::ToolCallComplete { .. }))
            );
        }
    }

    /// One `read_file` call streamed in two argument deltas, whole once both
    /// have arrived.
    const READ_FILE_CALL_DELTAS: &str = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"notes/a.txt\\\"}\"}}]}}]}\n\n",
    );

    fn chat_finish_chunk(finish_reason: &str) -> String {
        format!(
            "data: {{\"choices\":[{{\"finish_reason\":\"{finish_reason}\"}}]}}\n\ndata: [DONE]\n\n"
        )
    }

    /// One Chat Completions stream read through the client and the stream
    /// adapter: the response as the agent loop is handed it.
    async fn chat_stream_adapter_result(payload: &str) -> meerkat_core::LlmStreamResult {
        use meerkat_core::AgentLlmClient as _;
        let (base_url, handle) = spawn_chat_stub_server(payload.to_string()).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, false, false, false),
        );
        let (tx, _rx) = tokio::sync::mpsc::channel(64);
        let adapter = Arc::new(meerkat_llm_core::LlmClientAdapter::with_event_channel(
            Arc::new(client),
            "remote-model".to_string(),
            tx,
        ));
        let turn_id: meerkat_core::AssistantMessageId =
            serde_json::from_value(serde_json::json!("0190f5c2-4a1e-7c3d-8e2f-00000000cc03"))
                .unwrap();
        let attempt = adapter
            .prepare_request_attempt(
                Arc::new(vec![Message::User(UserMessage::text("hello".to_string()))]),
                Arc::from([]),
                1024,
                None,
                None,
            )
            .expect("attempt");
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            attempt.stream_response(turn_id),
        )
        .await
        .expect("chat completions stream must terminate")
        .expect("stream");
        handle.abort();
        result
    }

    fn handed_tool_calls(result: &meerkat_core::LlmStreamResult) -> Vec<(String, String, Value)> {
        result
            .blocks()
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::ToolUse { id, name, args, .. } => Some((
                    id.clone(),
                    name.clone(),
                    serde_json::from_str(args.get()).expect("tool call arguments"),
                )),
                _ => None,
            })
            .collect()
    }

    fn read_file_call() -> (String, String, Value) {
        (
            "call_1".to_string(),
            "read_file".to_string(),
            serde_json::json!({"path": "notes/a.txt"}),
        )
    }

    #[tokio::test]
    async fn chat_natural_stop_finish_beside_a_whole_tool_call_hands_the_loop_the_call() {
        // The response finishes with a natural-stop reason instead of
        // `tool_calls`, and its tool call arrived whole: the loop must be
        // handed the call, and the response stops as a tool round.
        for finish_reason in ["stop", "eos", "eos_token"] {
            let payload = format!(
                "{READ_FILE_CALL_DELTAS}{}",
                chat_finish_chunk(finish_reason)
            );
            let result = chat_stream_adapter_result(&payload).await;
            assert_eq!(
                handed_tool_calls(&result),
                vec![read_file_call()],
                "finish_reason {finish_reason}: the whole call is handed on"
            );
            assert_eq!(
                result.stop_reason(),
                StopReason::ToolUse,
                "finish_reason {finish_reason}: a response with a call stops as a tool round"
            );
        }
    }

    #[tokio::test]
    async fn chat_tool_calls_finish_hands_the_loop_the_call() {
        // Control: the same deltas under the documented `tool_calls` finish.
        let payload = format!("{READ_FILE_CALL_DELTAS}{}", chat_finish_chunk("tool_calls"));
        let result = chat_stream_adapter_result(&payload).await;
        assert_eq!(handed_tool_calls(&result), vec![read_file_call()]);
        assert_eq!(result.stop_reason(), StopReason::ToolUse);
    }

    #[tokio::test]
    async fn chat_stop_finish_with_text_only_hands_the_loop_an_end_of_turn() {
        // Control: a `stop` finish with no tool call stays an end of turn.
        let result = chat_stream_adapter_result(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        ))
        .await;
        assert!(handed_tool_calls(&result).is_empty());
        assert!(
            matches!(result.blocks(), [AssistantBlock::Text { text, .. }] if text == "ok"),
            "the text is the whole response"
        );
        assert_eq!(result.stop_reason(), StopReason::EndTurn);
    }

    /// A second call, `write_file`, whose arguments stop in the middle.
    const CUT_WRITE_FILE_CALL_DELTA: &str = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_2\",\"function\":{\"name\":\"write_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n";

    #[tokio::test]
    async fn chat_cut_finish_beside_a_whole_tool_call_hands_the_loop_no_call() {
        // A response cut by `length` or a stop sequence completes no call,
        // neither the one that arrived whole nor the one cut in its
        // arguments: the loop is handed the text alone and the response ends
        // at its own stop, as before.
        for (finish_reason, stop_reason) in [
            ("length", StopReason::MaxTokens),
            ("stop_sequence", StopReason::StopSequence),
        ] {
            let payload = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"partial\"}}}}]}}\n\n{READ_FILE_CALL_DELTAS}{CUT_WRITE_FILE_CALL_DELTA}{}",
                chat_finish_chunk(finish_reason)
            );
            let result = chat_stream_adapter_result(&payload).await;
            assert!(
                handed_tool_calls(&result).is_empty(),
                "finish_reason {finish_reason}: no call is handed on"
            );
            assert!(
                matches!(result.blocks(), [AssistantBlock::Text { text, .. }] if text == "partial"),
                "finish_reason {finish_reason}: the text is kept"
            );
            assert_eq!(
                result.stop_reason(),
                stop_reason,
                "finish_reason {finish_reason}"
            );
        }
    }

    #[tokio::test]
    async fn chat_stop_finish_hands_the_loop_a_call_without_arguments_as_tool_calls_does() {
        // A named call with no argument byte in a whole response is a call of
        // a tool without parameters: under a natural stop it is handed on
        // with the empty object, exactly as under `tool_calls`.
        for finish_reason in ["tool_calls", "stop"] {
            let payload = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"call_1\",\"function\":{{\"name\":\"list_files\",\"arguments\":\"\"}}}}]}}}}]}}\n\n{}",
                chat_finish_chunk(finish_reason)
            );
            let result = chat_stream_adapter_result(&payload).await;
            assert_eq!(
                handed_tool_calls(&result),
                vec![(
                    "call_1".to_string(),
                    "list_files".to_string(),
                    serde_json::json!({})
                )],
                "finish_reason {finish_reason}: the call is handed on with an empty object"
            );
            assert_eq!(
                result.stop_reason(),
                StopReason::ToolUse,
                "finish_reason {finish_reason}"
            );
        }
    }

    #[tokio::test]
    async fn chat_content_filter_finish_beside_a_whole_tool_call_completes_nothing() {
        // A refusing stop completes no call and stays the refusing stop.
        let payload = format!(
            "{READ_FILE_CALL_DELTAS}{}",
            chat_finish_chunk("content_filter")
        );
        let events = collect_chat_stream_events(&payload).await;
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, LlmEvent::ToolCallComplete { .. })),
            "got {events:?}"
        );
        assert!(matches!(
            observed_done_outcome(&events),
            Some(LlmDoneOutcome::Success {
                stop_reason: StopReason::ContentFilter,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn chat_stop_finish_leaves_out_a_malformed_tool_call_and_ends_the_turn() {
        // Arguments that do not parse beside a natural stop are malformed
        // stream data, not a whole call: the call is left out and the
        // response ends as it did before, a successful end of turn with its
        // text.
        let payload = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"ok\"}}}}]}}\n\n{CUT_WRITE_FILE_CALL_DELTA}{}",
            chat_finish_chunk("stop")
        );
        let result = chat_stream_adapter_result(&payload).await;
        assert!(handed_tool_calls(&result).is_empty());
        assert!(
            matches!(result.blocks(), [AssistantBlock::Text { text, .. }] if text == "ok"),
            "the text is kept"
        );
        assert_eq!(result.stop_reason(), StopReason::EndTurn);
    }

    #[tokio::test]
    async fn chat_stop_finish_hands_the_loop_the_whole_call_and_leaves_out_the_malformed_one() {
        // A whole call beside a malformed one under a natural stop: the whole
        // call is handed on and makes the response a tool round; the
        // malformed one is left out and fails nothing.
        let payload = format!(
            "{READ_FILE_CALL_DELTAS}{CUT_WRITE_FILE_CALL_DELTA}{}",
            chat_finish_chunk("stop")
        );
        let result = chat_stream_adapter_result(&payload).await;
        assert_eq!(handed_tool_calls(&result), vec![read_file_call()]);
        assert_eq!(result.stop_reason(), StopReason::ToolUse);
    }

    #[tokio::test]
    async fn adapter_attempt_stamps_chat_completions_live_events_and_keeps_request_bytes() {
        use meerkat_core::AgentLlmClient as _;
        let payload = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Let me think. \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Final answer\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();
        let (base_url, bodies, handle) =
            spawn_compatible_replay_capture_server(OpenAiCompatibleMode::ChatCompletions, payload)
                .await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, true, true, false),
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let adapter = Arc::new(meerkat_llm_core::LlmClientAdapter::with_event_channel(
            Arc::new(client),
            "remote-model".to_string(),
            tx,
        ));
        let history_id: meerkat_core::AssistantMessageId =
            serde_json::from_value(serde_json::json!("0190f5c2-4a1e-7c3d-8e2f-00000000cc01"))
                .unwrap();
        let turn_id: meerkat_core::AssistantMessageId =
            serde_json::from_value(serde_json::json!("0190f5c2-4a1e-7c3d-8e2f-00000000cc02"))
                .unwrap();
        let mut prior = meerkat_core::BlockAssistantMessage::new(
            vec![meerkat_core::AssistantBlock::Text {
                text: "prior answer".to_string(),
                meta: None,
            }],
            meerkat_core::StopReason::EndTurn,
        );
        prior.assistant_message_id = Some(history_id);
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

        for messages in [with_ids, without_ids] {
            let attempt = Arc::clone(&adapter)
                .prepare_request_attempt(Arc::new(messages), Arc::from([]), 1024, None, None)
                .expect("attempt");
            attempt.stream_response(turn_id).await.expect("stream");
        }
        handle.abort();

        let published = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        let kinds = published
            .iter()
            .map(meerkat_core::agent_event_type)
            .collect::<std::collections::BTreeSet<_>>();
        for kind in ["reasoning_delta", "reasoning_complete", "text_delta"] {
            assert!(kinds.contains(kind), "{kind} published: {kinds:?}");
        }
        assert!(
            published
                .iter()
                .all(|event| event.assistant_message_id() == Some(turn_id))
        );
        let bodies = bodies.lock().expect("bodies");
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0], bodies[1]);
        assert!(!bodies[0].to_string().contains(&history_id.to_string()));
    }

    #[tokio::test]
    async fn chat_completions_stream_emits_reasoning_events() {
        let payload = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Let me think. \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Need one more step.\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Final answer\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();
        let (base_url, handle) = spawn_chat_stub_server(payload).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, true, true, false),
        );
        let request = LlmRequest::new(
            "gemma-4-31b",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let events: Vec<_> = client.stream(&request).collect().await;
        let mut reasoning_deltas = Vec::new();
        let mut reasoning_complete = None;
        for event in events {
            match event.expect("event") {
                LlmEvent::ReasoningDelta { delta } => reasoning_deltas.push(delta),
                LlmEvent::ReasoningComplete { text, .. } => reasoning_complete = Some(text),
                _ => {}
            }
        }

        assert_eq!(
            reasoning_deltas,
            vec![
                "Let me think. ".to_string(),
                "Need one more step.".to_string()
            ]
        );
        assert_eq!(
            reasoning_complete,
            Some("Let me think. Need one more step.".to_string())
        );
        handle.abort();
    }

    /// A single delta may carry BOTH `reasoning` and `content`. An
    /// OpenAI-compatible server emits exactly that on the reasoning-to-content
    /// transition, and vLLM does. The reasoning was produced BEFORE the content
    /// beside it, so the events must leave in that order.
    ///
    /// The reasoning test above cannot catch a reversal: every one of its
    /// chunks carries reasoning OR content, never both, so no ordering
    /// question ever arises in the fixture.
    #[tokio::test]
    async fn combined_reasoning_and_content_delta_emits_reasoning_first() {
        let payload = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning\":\"No tool\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning\":\" needed.\",\"content\":\"I am an\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\" AI assistant.\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();
        let (base_url, handle) = spawn_chat_stub_server(payload).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, true, true, false),
        );
        let request = LlmRequest::new(
            "gemma-4-31b",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let events: Vec<_> = client.stream(&request).collect().await;
        // Record the ORDER the two channels arrive in, not just their contents.
        let mut order = Vec::new();
        for event in events {
            match event.expect("event") {
                LlmEvent::ReasoningDelta { delta } => order.push(("reasoning", delta)),
                LlmEvent::TextDelta { delta, .. } => order.push(("text", delta)),
                _ => {}
            }
        }

        assert_eq!(
            order,
            vec![
                ("reasoning", "No tool".to_string()),
                ("reasoning", " needed.".to_string()),
                ("text", "I am an".to_string()),
                ("text", " AI assistant.".to_string()),
            ],
            "a combined delta must emit its reasoning before its content"
        );
        handle.abort();
    }

    /// The transcript a durable in-turn steer leaves when it joins a running
    /// turn at the boundary after a tool call: the call, its result, the row
    /// the steer wrote, then the model's next answer.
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

    /// Encodes `steer_row` after the tool results: the assistant tool call,
    /// then its tool message with nothing between them, then the steer as
    /// a user message of its own, never merged into the tool output.
    fn assert_durable_in_turn_chat_order(steer_row: Message, steer_text: &str) {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        );
        let request = LlmRequest::new("gemma-4-31b", durable_in_turn_transcript_with(steer_row));
        let body = client
            .build_chat_completions_body(&request)
            .expect("body should build");
        let messages = body["messages"].as_array().expect("chat messages array");
        let call_index = messages
            .iter()
            .position(|message| {
                message["tool_calls"]
                    .as_array()
                    .is_some_and(|calls| !calls.is_empty())
            })
            .expect("assistant tool call message");
        assert_eq!(messages[call_index]["role"], "assistant");
        assert_eq!(messages[call_index]["tool_calls"][0]["id"], "call_1");
        let output_index = messages
            .iter()
            .position(|message| message["role"] == "tool")
            .expect("tool message");
        assert_eq!(messages[output_index]["tool_call_id"], "call_1");
        assert_eq!(
            output_index,
            call_index + 1,
            "nothing sits between the call and its output"
        );
        assert!(
            !messages[output_index].to_string().contains(steer_text),
            "the steer is never merged into the tool output"
        );
        let steer_index = messages
            .iter()
            .position(|message| message.to_string().contains(steer_text))
            .expect("steer message");
        assert_eq!(
            steer_index,
            output_index + 1,
            "the steer's row directly follows the tool output"
        );
        assert_eq!(messages[steer_index]["role"], "user");
    }

    #[test]
    fn durable_in_turn_notice_after_tool_results_builds_a_valid_chat_body() {
        assert_durable_in_turn_chat_order(
            Message::SystemNotice(meerkat_core::SystemNoticeMessage::new(
                meerkat_core::SystemNoticeKind::Generic,
                "background job finished",
            )),
            "background job finished",
        );
    }

    #[test]
    fn durable_in_turn_user_row_after_tool_results_builds_a_valid_chat_body() {
        assert_durable_in_turn_chat_order(
            Message::User(UserMessage::text("also check the second file")),
            "also check the second file",
        );
    }

    #[test]
    fn build_chat_completions_body_preserves_reasoning_overrides() {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        );
        let request = LlmRequest::new(
            "gemma-4-31b",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::Medium);
            t.chat_template_kwargs = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({"enable_thinking": true}),
                ),
            );
            t.thinking = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({"type": "enabled"}),
                ),
            );
        });

        let body = client
            .build_chat_completions_body(&request)
            .expect("body should build");

        assert_eq!(body["reasoning"]["effort"], "medium");
        assert_eq!(body["reasoning_effort"], "medium");
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], true);
        assert_eq!(body["thinking"]["type"], "enabled");
    }

    #[test]
    fn build_chat_completions_body_preserves_xhigh_reasoning_effort() {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "remote-model".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        );
        let request = LlmRequest::new(
            "gemma-4-31b",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::XHigh);
        });

        let body = client
            .build_chat_completions_body(&request)
            .expect("body should build");

        assert_eq!(body["reasoning"]["effort"], "xhigh");
        assert_eq!(body["reasoning_effort"], "xhigh");
    }

    #[test]
    fn chat_completions_lowers_cache_policy_key_and_durable_disable() {
        use meerkat_core::lifecycle::run_primitive::{
            OpenAiPromptCacheOptions, OpenAiPromptCacheRetention,
        };
        use meerkat_core::model_profile::capabilities::{
            OpenAiPromptCacheMode, OpenAiPromptCacheTtl,
        };

        // The lowering a backend that has admitted the prompt-cache fields
        // receives; no compatible route's backend has today.
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "gpt-5.6-sol".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        )
        .with_openai_backend(meerkat_core::provider_matrix::OpenAiBackendKind::OpenAiApi);
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_enabled = Some(true);
            tag.prompt_cache_key = Some("identity:parent-1".to_string());
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Implicit),
                ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
            });
        });
        let body = client
            .build_chat_completions_body(&request)
            .expect("cache-enabled body");
        assert_eq!(body["prompt_cache_key"], "identity:parent-1");
        assert_eq!(
            body["prompt_cache_options"],
            serde_json::json!({"mode":"implicit","ttl":"30m"})
        );
        assert!(
            !body.to_string().contains("prompt_cache_breakpoint"),
            "implicit mode must leave breakpoint placement to OpenAI"
        );

        let disabled = request.with_openai_tag_merge(|tag| {
            tag.prompt_cache_enabled = Some(false);
            tag.prompt_cache_retention = Some(OpenAiPromptCacheRetention::InMemory);
        });
        let disabled_body = client
            .build_chat_completions_body(&disabled)
            .expect("durable cache opt-out body");
        assert!(disabled_body.get("prompt_cache_key").is_none());
        assert!(disabled_body.get("prompt_cache_retention").is_none());
        assert_eq!(
            disabled_body["prompt_cache_options"],
            serde_json::json!({"mode":"explicit"})
        );
    }

    #[test]
    fn chat_completions_explicit_breakpoints_are_append_monotone() {
        use meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheOptions;
        use meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode;

        // The lowering a backend that has admitted the prompt-cache fields
        // receives; no compatible route's backend has today.
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "gpt-5.6-sol".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        )
        .with_openai_backend(meerkat_core::provider_matrix::OpenAiBackendKind::OpenAiApi);
        let first_request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Explicit),
                ttl: None,
            });
        });
        let first_body = client
            .build_chat_completions_body(&first_request)
            .expect("first explicit body");
        let mut second_request = first_request;
        second_request
            .messages
            .push(Message::User(UserMessage::text("again".to_string())));
        let second_body = client
            .build_chat_completions_body(&second_request)
            .expect("growing explicit body");

        assert_eq!(first_body["messages"][0], second_body["messages"][0]);
        assert_eq!(
            first_body["messages"][0]["content"][0]["prompt_cache_breakpoint"],
            serde_json::json!({"mode":"explicit"})
        );
        assert_eq!(
            second_body["messages"][1]["content"][0]["prompt_cache_breakpoint"],
            serde_json::json!({"mode":"explicit"})
        );
    }

    /// A plain System row appended between two turns, the stand-in for an
    /// operator instruction entry, keeps turn k's request a byte prefix of
    /// turn k+1's in both cache modes: every turn-k message, with its marker,
    /// is byte-equal in turn k+1, and the model, tools, `prompt_cache_key`
    /// and cache options are byte-equal.
    #[test]
    fn chat_completions_activation_is_append_monotone() {
        use meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheOptions;
        use meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode;

        const ENTRY: &str = "Operator instruction: give every time in 24-hour form.";
        const CACHE_KEY: &str = "meerkat:profile:openai:gpt-5.6-sol";

        // The lowering a backend that has admitted the prompt-cache fields
        // receives; no compatible route's backend has today.
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "gpt-5.6-sol".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        )
        .with_openai_backend(meerkat_core::provider_matrix::OpenAiBackendKind::OpenAiApi);
        let tools = vec![Arc::new(meerkat_core::ToolDef::new(
            "calendar_lookup",
            "calendar_lookup tool",
            serde_json::json!({"type": "object", "properties": {}}),
        ))];
        let answer = |text: &str| {
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: text.to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
            ))
        };
        let turn_k = vec![
            Message::System(meerkat_core::SystemMessage::new(
                "You are the calendar domain agent.",
            )),
            Message::User(UserMessage::text("note tomorrow's agenda")),
            answer("Tomorrow: standup at 9, dentist at 14."),
            Message::User(UserMessage::text("move the dentist to 15")),
        ];
        let mut next_turn = turn_k.clone();
        next_turn.extend([
            answer("Moved: dentist at 15."),
            Message::System(meerkat_core::SystemMessage::new(ENTRY)),
            Message::User(UserMessage::text("what is left for tomorrow?")),
        ]);
        let message_bytes = |body: &Value| -> Vec<String> {
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(Value::to_string)
                .collect()
        };
        let marked = |body: &Value| -> Vec<usize> {
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .filter_map(|(index, message)| {
                    message
                        .to_string()
                        .contains("prompt_cache_breakpoint")
                        .then_some(index)
                })
                .collect()
        };
        let without_messages = |body: &Value| {
            let mut body = body.clone();
            body.as_object_mut().unwrap().remove("messages");
            body.to_string()
        };

        for mode in [
            OpenAiPromptCacheMode::Explicit,
            OpenAiPromptCacheMode::Implicit,
        ] {
            let lower = |messages: &[Message]| {
                let request = LlmRequest::new("gpt-5.6-sol", messages.to_vec())
                    .with_tools(tools.clone())
                    .with_openai_tag_merge(|tag| {
                        tag.prompt_cache_enabled = Some(true);
                        tag.prompt_cache_key = Some(CACHE_KEY.to_string());
                        tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                            mode: Some(mode),
                            ttl: None,
                        });
                    });
                client
                    .build_chat_completions_body(&request)
                    .expect("chat completions body")
            };
            let prior = lower(&turn_k);
            let next = lower(&next_turn);

            assert_eq!(
                without_messages(&next),
                without_messages(&prior),
                "{mode:?}: model, tools and cache knobs are byte-equal"
            );
            assert_eq!(prior["prompt_cache_key"], CACHE_KEY, "{mode:?}");
            assert!(prior["tools"].is_array(), "{mode:?}: {prior}");

            let prior_messages = message_bytes(&prior);
            assert_eq!(prior_messages.len(), turn_k.len(), "{mode:?}");
            assert_eq!(
                message_bytes(&next)[..prior_messages.len()],
                prior_messages[..],
                "{mode:?}: every turn-k message, with its marker, is byte-equal in turn k+1"
            );
            // The entry keeps its transcript position: after turn k's answer,
            // before turn k+1's prompt.
            let entry = &next["messages"][prior_messages.len() + 1];
            assert_eq!(entry["role"], "system", "{mode:?}: {entry}");
            assert!(entry.to_string().contains(ENTRY), "{mode:?}: {entry}");

            let prior_marks = marked(&prior);
            let next_marks = marked(&next);
            if mode == OpenAiPromptCacheMode::Explicit {
                assert!(!prior_marks.is_empty(), "{prior}");
                assert_eq!(next_marks[..prior_marks.len()], prior_marks[..]);
                assert!(
                    next_marks[prior_marks.len()..]
                        .iter()
                        .all(|&index| index >= prior_messages.len()),
                    "turn k+1 adds markers only after turn k's messages: {next_marks:?}"
                );
            } else {
                assert!(
                    prior_marks.is_empty() && next_marks.is_empty(),
                    "implicit mode leaves breakpoint placement to OpenAI: {next}"
                );
            }
        }
    }

    #[test]
    fn chat_explicit_handles_no_boundary_and_marks_final_multimodal_part() {
        use meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheOptions;
        use meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode;

        // The lowering a backend that has admitted the prompt-cache fields
        // receives; no compatible route's backend has today.
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "gpt-5.6-sol".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        )
        .with_openai_backend(meerkat_core::provider_matrix::OpenAiBackendKind::OpenAiApi);
        let explicit = |messages| {
            LlmRequest::new("gpt-5.6-sol", messages).with_openai_tag_merge(|tag| {
                tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                    mode: Some(OpenAiPromptCacheMode::Explicit),
                    ttl: None,
                });
            })
        };

        let system_only = client
            .build_chat_completions_body(&explicit(vec![Message::System(
                meerkat_core::SystemMessage::new("system only"),
            )]))
            .expect("explicit mode without a markable boundary is valid");
        assert!(!system_only.to_string().contains("prompt_cache_breakpoint"));

        let multimodal = client
            .build_chat_completions_body(&explicit(vec![Message::User(UserMessage::with_blocks(
                vec![
                    ContentBlock::Text {
                        text: "describe this".to_string(),
                    },
                    ContentBlock::Image {
                        media_type: "image/png".to_string(),
                        data: ImageData::Inline {
                            data: "iVBOR...".to_string(),
                        },
                    },
                ],
            ))]))
            .expect("multimodal explicit body");
        assert!(
            multimodal["messages"][0]["content"][0]
                .get("prompt_cache_breakpoint")
                .is_none()
        );
        assert_eq!(
            multimodal["messages"][0]["content"][1]["prompt_cache_breakpoint"],
            serde_json::json!({"mode": "explicit"}),
            "the marker belongs on the final supported multimodal part"
        );
    }

    #[test]
    fn chat_explicit_tool_results_mark_last_cacheable_result() {
        use meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheOptions;
        use meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode;

        // The lowering a backend that has admitted the prompt-cache fields
        // receives; no compatible route's backend has today.
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "gpt-5.6-sol".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        )
        .with_openai_backend(meerkat_core::provider_matrix::OpenAiBackendKind::OpenAiApi);
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![
                Message::User(UserMessage::text("run tools".to_string())),
                Message::tool_results(vec![
                    ToolResult::new(
                        "call-1".to_string(),
                        "large stable output".to_string(),
                        false,
                    ),
                    ToolResult::new("call-2".to_string(), String::new(), false),
                ]),
            ],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Explicit),
                ttl: None,
            });
        });

        let body = client
            .build_chat_completions_body(&request)
            .expect("parallel tool results");
        assert_eq!(
            body["messages"][1]["content"][0]["prompt_cache_breakpoint"],
            serde_json::json!({"mode":"explicit"})
        );
        assert!(
            body["messages"][2]["content"]
                .to_string()
                .find("prompt_cache_breakpoint")
                .is_none()
        );
    }

    #[tokio::test]
    async fn chat_completions_maps_cache_read_and_write_usage() {
        let payload = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":2,\"prompt_tokens_details\":{\"cached_tokens\":80,\"cache_write_tokens\":20}}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();
        let (base_url, handle) = spawn_chat_stub_server(payload).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::ChatCompletions,
            "gpt-5.6-sol".to_string(),
            base_url,
            None,
            options(true, true, true, false),
        );
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let counter = meerkat_core::ModelRequestCounter::default();
        let projection = client
            .project_replay_request(&request.messages)
            .expect("replay");
        let prepared = PreparedLlmRequest::from_projection(request, projection)
            .with_model_request_counter(counter.clone());
        let events: Vec<_> = client.stream_prepared(&prepared).collect().await;
        let usage = events
            .into_iter()
            .filter_map(Result::ok)
            .find_map(|event| match event {
                LlmEvent::UsageUpdate { usage } => Some(usage),
                _ => None,
            })
            .expect("usage update");
        let mut report = meerkat_core::ModelRequestTokenUsage::new(Some(100), Some(2));
        report.cache_read_tokens = Some(80);
        report.cache_creation_tokens = Some(20);
        assert_eq!(counter.count(), Some(1));
        assert_eq!(counter.observed_requests()[0].reported_usage, Some(report));
        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.output_tokens, 2);
        assert_eq!(usage.cache_read_tokens, Some(80));
        assert_eq!(usage.cache_creation_tokens, Some(20));
        handle.abort();
    }

    #[tokio::test]
    async fn responses_mode_uses_single_v1_prefix_and_omits_auth_when_unset() {
        let payload = concat!(
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hello\"}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n",
            "data: {\"type\":\"response.done\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n"
        )
        .to_string();
        let (base_url, auth_headers, _request_bodies, handle) =
            spawn_responses_stub_server(payload).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::Responses,
            "gemma4:e2b".to_string(),
            base_url,
            None,
            options(true, true, true, true),
        );
        let request = LlmRequest::new(
            "gemma-4-e2b",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let events: Vec<_> = client.stream(&request).collect().await;
        assert!(
            events.iter().all(Result::is_ok),
            "responses mode should succeed against a single /v1/responses endpoint"
        );
        let auth_headers = auth_headers.lock().expect("auth header capture lock");
        assert_eq!(auth_headers.len(), 1);
        assert_eq!(auth_headers[0], None);
        handle.abort();
    }

    #[tokio::test]
    async fn responses_mode_posts_tool_result_images_as_responses_output_parts() {
        let payload = concat!(
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"ok\"}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
            "data: {\"type\":\"response.done\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n"
        )
        .to_string();
        let (base_url, _auth_headers, request_bodies, handle) =
            spawn_responses_stub_server(payload).await;
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::Responses,
            "gemma4:e2b".to_string(),
            base_url,
            None,
            options(true, true, true, true),
        );
        let request = LlmRequest::new(
            "gemma-4-e2b",
            vec![
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: "call_1".to_string(),
                        name: "screenshot".to_string(),
                        args: serde_json::value::RawValue::from_string("{}".to_string())
                            .expect("valid args"),
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )),
                Message::tool_results(vec![ToolResult::with_blocks(
                    "call_1".to_string(),
                    vec![
                        ContentBlock::Text {
                            text: "screenshot taken".to_string(),
                        },
                        ContentBlock::Image {
                            media_type: "image/png".to_string(),
                            data: ImageData::Inline {
                                data: "iVBOR...".to_string(),
                            },
                        },
                    ],
                    false,
                )]),
            ],
        );

        let events: Vec<_> = client.stream(&request).collect().await;
        assert!(
            events.iter().all(Result::is_ok),
            "responses mode should complete against the stub server"
        );
        let request_bodies = request_bodies.lock().expect("request body capture lock");
        assert_eq!(request_bodies.len(), 1);
        assert_eq!(request_bodies[0]["model"], "gemma4:e2b");
        let input = request_bodies[0]["input"].as_array().expect("input array");
        let tool_output = input
            .iter()
            .find(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
            .expect("function_call_output");
        let output = tool_output["output"].as_array().expect("output array");
        assert_eq!(output[0]["type"], "input_text");
        assert_eq!(output[0]["text"], "screenshot taken");
        assert_eq!(output[1]["type"], "input_image");
        assert_eq!(output[1]["image_url"], "data:image/png;base64,iVBOR...");
        handle.abort();
    }

    #[test]
    fn request_with_remote_model_preserves_self_hosted_capabilities_for_delegate() {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::Responses,
            "gemma4:e2b".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, true),
        );
        let request = LlmRequest::new(
            "gemma-4-e2b",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let storage = request.messages.as_ptr();
        let translated = client.request_with_remote_model(request);
        assert_eq!(translated.messages.as_ptr(), storage);

        assert_eq!(translated.model, "gemma4:e2b");
        let tag = match translated.provider_params.as_ref() {
            Some(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi(t)) => t,
            other => unreachable!("expected OpenAi variant, got {other:?}"),
        };
        assert_eq!(tag.supports_temperature_override, Some(true));
        assert_eq!(tag.supports_reasoning_override, Some(true));
    }

    /// A level resolved for the route of a self-hosted Responses server
    /// keeps its marker on the way to the Responses delegate, so the
    /// delegate writes it and does not judge it by the direct-API catalog
    /// row of a model whose id the server's remote model happens to share.
    /// The same level without the marker is still judged by that row.
    #[test]
    fn a_resolved_level_keeps_its_marker_for_the_responses_delegate() {
        use meerkat_core::lifecycle::run_primitive::ReasoningEffort;

        // A remote model named like a catalog model whose row has no `max`.
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::Responses,
            "gpt-5.5".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, true),
        );
        let delegate = client
            .responses_delegate
            .as_ref()
            .expect("a Responses-mode client has its delegate");
        let request = || {
            LlmRequest::new(
                "local-model",
                vec![Message::User(UserMessage::text("hello".to_string()))],
            )
        };

        let resolved = request().with_openai_tag_merge(|tag| {
            tag.reasoning_effort = Some(ReasoningEffort::Max);
            tag.reasoning_effort_resolved = true;
        });
        let body = delegate
            .build_request_body(&client.request_with_remote_model(resolved))
            .expect("a resolved level is not refused by the catalog row");
        assert_eq!(body["reasoning"]["effort"], "max");

        let raw = request().with_openai_tag_merge(|tag| {
            tag.reasoning_effort = Some(ReasoningEffort::Max);
        });
        assert!(
            matches!(
                delegate.build_request_body(&client.request_with_remote_model(raw)),
                Err(LlmError::InvalidRequest { .. })
            ),
            "a raw level is judged by the catalog row as before"
        );
    }

    #[test]
    fn responses_mode_replay_preserves_tool_result_images_for_delegate() {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::Responses,
            "gemma4:e2b".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, true),
        );
        let messages = vec![
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "call_1".to_string(),
                    name: "screenshot".to_string(),
                    args: serde_json::value::RawValue::from_string("{}".to_string())
                        .expect("valid args"),
                    meta: None,
                }],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![ToolResult::with_blocks(
                "call_1".to_string(),
                vec![ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: ImageData::Inline {
                        data: "iVBOR...".to_string(),
                    },
                }],
                false,
            )]),
        ];

        let projected = client
            .project_replay_messages(&messages)
            .expect("responses projection");
        assert!(
            matches!(&projected[1], Message::ToolResults { .. }),
            "expected tool results"
        );
        let Message::ToolResults { results, .. } = &projected[1] else {
            return;
        };
        assert!(
            results[0].has_images(),
            "compatible Responses mode must keep images for delegate serialization"
        );
    }

    #[test]
    fn responses_mode_replay_text_projects_tool_result_images_when_model_cannot_accept_them() {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::Responses,
            "gemma4:e2b".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            options(true, true, true, false),
        );
        let messages = vec![
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "call_1".to_string(),
                    name: "screenshot".to_string(),
                    args: serde_json::value::RawValue::from_string("{}".to_string())
                        .expect("valid args"),
                    meta: None,
                }],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![ToolResult::with_blocks(
                "call_1".to_string(),
                vec![ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: ImageData::Inline {
                        data: "iVBOR...".to_string(),
                    },
                }],
                false,
            )]),
        ];

        let projected = client
            .project_replay_messages(&messages)
            .expect("responses projection");
        assert!(
            matches!(&projected[1], Message::ToolResults { .. }),
            "expected tool results"
        );
        let Message::ToolResults { results, .. } = &projected[1] else {
            return;
        };
        assert!(
            !results[0].has_images(),
            "incapable compatible Responses models should receive text-projected images"
        );
        assert_eq!(results[0].text_content(), "[image: image/png]");
    }

    #[test]
    fn legacy_constructor_text_projects_tool_result_images() {
        let client = OpenAiCompatibleClient::new(
            OpenAiCompatibleMode::Responses,
            "gemma4:e2b".to_string(),
            "http://localhost:11434/v1".to_string(),
            None,
            true,
            true,
            true,
        );
        let messages = vec![
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "call_1".to_string(),
                    name: "screenshot".to_string(),
                    args: serde_json::value::RawValue::from_string("{}".to_string())
                        .expect("valid args"),
                    meta: None,
                }],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![ToolResult::with_blocks(
                "call_1".to_string(),
                vec![ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: ImageData::Inline {
                        data: "iVBOR...".to_string(),
                    },
                }],
                false,
            )]),
        ];

        let projected = client
            .project_replay_messages(&messages)
            .expect("responses projection");
        assert!(
            matches!(&projected[1], Message::ToolResults { .. }),
            "expected tool results"
        );
        let Message::ToolResults { results, .. } = &projected[1] else {
            return;
        };
        assert!(
            !results[0].has_images(),
            "legacy constructor should preserve source compatibility and keep image tool-results disabled"
        );
        assert_eq!(results[0].text_content(), "[image: image/png]");
    }

    #[test]
    fn parse_chat_completions_line_accepts_sse_data_without_space() {
        let line = r#"data:{"choices":[{"delta":{"content":"Hello"}}]}"#;
        let chunk =
            OpenAiCompatibleClient::parse_chat_completions_line(line).expect("line should parse");
        assert!(matches!(chunk, ChatCompletionsLine::Chunk(_)));
    }

    #[test]
    fn parse_chat_completions_line_separates_terminal_sentinel_from_ignored_lines() {
        // The terminal sentinel closes the turn; a line this adapter does not
        // interpret is only wire liveness. One decoded value cannot stand for
        // both.
        assert!(matches!(
            OpenAiCompatibleClient::parse_chat_completions_line("data: [DONE]")
                .expect("sentinel should parse"),
            ChatCompletionsLine::Done
        ));
        assert!(matches!(
            OpenAiCompatibleClient::parse_chat_completions_line("event: ping")
                .expect("unhandled field should parse"),
            ChatCompletionsLine::Ignored
        ));
    }

    #[test]
    fn parse_chat_completions_line_accepts_a_chunk_without_choices() {
        // A usage-only event may omit `choices` instead of sending it empty.
        let line = r#"data: {"usage":{"prompt_tokens":56,"completion_tokens":16}}"#;
        let parsed =
            OpenAiCompatibleClient::parse_chat_completions_line(line).expect("line should parse");
        let ChatCompletionsLine::Chunk(chunk) = parsed else {
            unreachable!("a data line carrying usage decodes to a chunk")
        };
        assert!(chunk.choices.is_empty());
        assert_eq!(
            chunk.usage.and_then(|usage| usage.prompt_tokens),
            Some(56),
            "the usage on a choices-less chunk must survive decoding"
        );
    }

    #[test]
    fn ensure_additional_properties_false_recurses_into_nested_objects() {
        let mut value = serde_json::json!({
            "type": "object",
            "properties": {
                "outer": {
                    "type": "object",
                    "properties": {
                        "inner": {
                            "type": "object",
                            "properties": {}
                        }
                    }
                }
            }
        });

        ensure_additional_properties_false(&mut value);

        assert_eq!(value["additionalProperties"], Value::Bool(false));
        assert_eq!(
            value["properties"]["outer"]["additionalProperties"],
            Value::Bool(false)
        );
        assert_eq!(
            value["properties"]["outer"]["properties"]["inner"]["additionalProperties"],
            Value::Bool(false)
        );
    }

    #[test]
    fn self_hosted_replay_uses_openai_wire_family_for_metadata() {
        use meerkat_core::ProviderMeta;

        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::Responses,
            "remote-model".to_string(),
            "https://example.test".to_string(),
            None,
            options(true, true, true, true),
        );
        // The OpenAI-family material is this server's own: the process
        // received it from the server the client declares.
        let ledger = Arc::new(meerkat_core::OpenAiContinuityLedger::new());
        let server = meerkat_core::OpenAiContinuityIssuer::self_hosted_server("local");
        let client = client
            .with_self_hosted_server("local")
            .with_continuity_ledger(Arc::clone(&ledger));
        assert_eq!(client.provider(), Provider::SelfHosted);
        let messages = vec![Message::BlockAssistant(BlockAssistantMessage::new(
            vec![
                AssistantBlock::Text {
                    text: "visible".to_string(),
                    meta: None,
                },
                AssistantBlock::Reasoning {
                    text: "openai".to_string(),
                    meta: Some(Box::new(ProviderMeta::OpenAi {
                        id: "rs_1".to_string(),
                        encrypted_content: Some("ciphertext".to_string()),
                        phase: Some("reasoning".to_string()),
                        response_id: None,
                    })),
                },
                AssistantBlock::Reasoning {
                    text: "anthropic".to_string(),
                    meta: Some(Box::new(ProviderMeta::Anthropic {
                        signature: "foreign".to_string(),
                    })),
                },
                AssistantBlock::Reasoning {
                    text: "gemini".to_string(),
                    meta: Some(Box::new(ProviderMeta::Gemini {
                        thought_signature: "foreign".to_string(),
                    })),
                },
            ],
            StopReason::EndTurn,
        ))];

        crate::client::record_received_for_test(&ledger, &server, &messages);
        let projected = client
            .project_replay_messages(&messages)
            .expect("SelfHosted OpenAI-family projection");
        let Message::BlockAssistant(assistant) = &projected[0] else {
            panic!("expected projected assistant message");
        };
        assert_eq!(assistant.blocks.len(), 2);
        assert!(
            matches!(assistant.blocks[1], AssistantBlock::Reasoning { meta: Some(ref meta), .. } if matches!(meta.as_ref(), ProviderMeta::OpenAi { .. }))
        );
        assert!(assistant.blocks.iter().all(|block| !matches!(
            block,
            AssistantBlock::Reasoning { text, .. } if text == "anthropic" || text == "gemini"
        )));
    }

    #[test]
    fn non_vision_self_hosted_replay_lowers_inline_images_to_text() {
        let client = OpenAiCompatibleClient::new_with_options(
            OpenAiCompatibleMode::Responses,
            "remote-model".to_string(),
            "https://example.test".to_string(),
            None,
            options(true, true, true, true),
        )
        .with_image_input_support(false);
        let messages = vec![Message::User(UserMessage::with_blocks(vec![
            ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: ImageData::Inline {
                    data: "AAAA".to_string(),
                },
            },
        ]))];

        let projected = client
            .project_replay_messages(&messages)
            .expect("non-vision SelfHosted replay should lower image history");
        let Message::User(user) = &projected[0] else {
            panic!("expected projected user message");
        };
        assert!(matches!(
            user.content.as_slice(),
            [ContentBlock::Text { .. }]
        ));
    }

    async fn assert_compatible_dispatch_strips_nested_image(mode: OpenAiCompatibleMode) {
        use meerkat_core::{SystemNoticeKind, SystemNoticeMessage};

        let payload = match mode {
            OpenAiCompatibleMode::Responses => concat!(
                "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
                "data: {\"type\":\"response.done\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
            ),
            OpenAiCompatibleMode::ChatCompletions => concat!(
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
                "data: [DONE]\n\n"
            ),
        }
        .to_string();
        let (base_url, request_bodies, server) =
            spawn_compatible_replay_capture_server(mode, payload).await;
        let client = OpenAiCompatibleClient::new_with_options(
            mode,
            "remote-model".to_string(),
            base_url,
            None,
            options(true, true, true, true),
        )
        .with_image_input_support(false);
        let request = LlmRequest::new(
            "remote-model",
            vec![Message::SystemNotice(SystemNoticeMessage::with_block(
                SystemNoticeKind::ExternalEvent,
                None,
                SystemNoticeBlock::ExternalEvent {
                    source: "console".to_string(),
                    event_type: "operator_message".to_string(),
                    summary: None,
                    body: Some("inspect this".to_string()),
                    payload: None,
                    content: vec![ContentBlock::Image {
                        media_type: "image/png".to_string(),
                        data: ImageData::Inline {
                            data: "NESTED_IMAGE_BYTES".to_string(),
                        },
                    }],
                },
            ))],
        );

        let events = client.stream(&request).collect::<Vec<_>>().await;
        assert!(events.iter().all(Result::is_ok));
        let bodies = request_bodies.lock().expect("request body capture lock");
        assert_eq!(bodies.len(), 1);
        let encoded = serde_json::to_string(&bodies[0]).expect("encode request body");
        assert!(!encoded.contains("NESTED_IMAGE_BYTES"));
        assert!(!encoded.contains("input_image"));
        assert!(!encoded.contains("image_url"));
        assert!(encoded.contains("[image: image/png]"));
        drop(bodies);
        server.abort();
    }

    #[tokio::test]
    async fn compatible_responses_dispatch_strips_nested_images_from_captured_request() {
        assert_compatible_dispatch_strips_nested_image(OpenAiCompatibleMode::Responses).await;
    }

    #[tokio::test]
    async fn compatible_chat_dispatch_strips_nested_images_from_captured_request() {
        assert_compatible_dispatch_strips_nested_image(OpenAiCompatibleMode::ChatCompletions).await;
    }

    #[tokio::test]
    async fn compatible_stream_dispatch_serializes_exact_collapsed_tool_result() {
        for mode in [
            OpenAiCompatibleMode::Responses,
            OpenAiCompatibleMode::ChatCompletions,
        ] {
            let payload = match mode {
                OpenAiCompatibleMode::Responses => concat!(
                    "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
                    "data: {\"type\":\"response.done\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
                ),
                OpenAiCompatibleMode::ChatCompletions => concat!(
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
                    "data: [DONE]\n\n"
                ),
            }
            .to_string();
            let (base_url, request_bodies, server) =
                spawn_compatible_replay_capture_server(mode, payload).await;
            let client = OpenAiCompatibleClient::new_with_options(
                mode,
                "remote-model".to_string(),
                base_url,
                None,
                options(true, true, true, false),
            );
            let request = LlmRequest::new(
                "remote-model",
                vec![
                    Message::BlockAssistant(BlockAssistantMessage::new(
                        vec![AssistantBlock::ToolUse {
                            id: "call-1".to_string(),
                            name: "lookup".to_string(),
                            args: serde_json::value::RawValue::from_string("{}".to_string())
                                .expect("valid tool arguments"),
                            meta: None,
                        }],
                        StopReason::ToolUse,
                    )),
                    Message::tool_results(vec![ToolResult::with_blocks(
                        "call-1".to_string(),
                        vec![
                            ContentBlock::Text {
                                text: "first".to_string(),
                            },
                            ContentBlock::Text {
                                text: "second".to_string(),
                            },
                        ],
                        false,
                    )]),
                ],
            );

            let events = client.stream(&request).collect::<Vec<_>>().await;
            assert!(events.iter().all(Result::is_ok));
            let bodies = request_bodies.lock().expect("request body capture lock");
            assert_eq!(bodies.len(), 1);
            let encoded = serde_json::to_string(&bodies[0]).expect("encode request body");
            assert!(encoded.contains("first\\nsecond"));
            drop(bodies);
            server.abort();
        }
    }
}
