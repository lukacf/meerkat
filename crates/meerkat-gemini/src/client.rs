//! Google Gemini API client
//!
//! Implements the LlmClient trait for Google's Gemini API.

use async_trait::async_trait;
use futures::StreamExt;
use meerkat_core::lifecycle::run_primitive::{GeminiProviderTag, ProviderTag};
use meerkat_core::provider_matrix::google::GoogleBackendKind;
use meerkat_core::schema::{CompiledSchema, SchemaCompat, SchemaError, SchemaWarning};
use meerkat_core::{
    AssistantBlock, BlockAssistantMessage, ContentBlock, GeminiImageMetadata, GeminiStopStage,
    ImageData, ImageGenerationIntent, ImageProviderErrorCode, ImageProviderTerminalObservation,
    Message, OutputSchema, Provider, ProviderImageMetadata, ProviderStopDetail, ServerToolKind,
    StopReason, SystemNoticeBlock, SystemNoticeMessage, ToolResult, Usage, UserMessage,
};
use meerkat_llm_core::LlmError;
#[cfg(target_arch = "wasm32")]
use meerkat_llm_core::tokio::time as async_time;
use meerkat_llm_core::{
    ImageGenerationExecutor, LlmClient, LlmDoneOutcome, LlmEvent, LlmRequest, LlmStream,
    ProviderGeneratedImage, ProviderImageGenerationOutput, ProviderImageGenerationRequest,
    dimensions_from_size_preference, normalize_base64_image_data,
};
use meerkat_llm_core::{http, streaming};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time as async_time;

use crate::image_generation::{
    GeminiImageGenerationProfile, GeminiImageOutputOptions, GeminiImageTurnPlan,
};
use meerkat_core::image_generation::ImageGenerationProviderProfile;

/// Extract the typed Gemini provider tag from a request.
fn gemini_tag(request: &LlmRequest) -> Option<&GeminiProviderTag> {
    match request.provider_params.as_ref()? {
        ProviderTag::Gemini(t) => Some(t),
        _ => None,
    }
}

/// Client for Google Gemini API
pub struct GeminiClient {
    api_key: String,
    base_url: String,
    /// The provider HTTP client, or why it could not be built. A failed
    /// build fails each request with that error instead of substituting a
    /// default client, whose redirect policy would follow redirects.
    http: Result<reqwest::Client, LlmError>,
    #[cfg(not(target_arch = "wasm32"))]
    checked_http: std::sync::OnceLock<Result<reqwest::Client, LlmError>>,
    wire_mode: GeminiWireMode,
    google_backend_kind: GoogleBackendKind,
    code_assist_project_id: Option<String>,
    /// Dynamic authorizer — when set, replaces the `x-goog-api-key`
    /// header path with `HttpAuthorizer::authorize` invocation (used
    /// for Code Assist + Vertex ADC backends where the Bearer token
    /// is acquired at request time from Google auth / metadata server).
    authorizer: Option<std::sync::Arc<dyn meerkat_core::HttpAuthorizer>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GeminiWireMode {
    PublicGenerateContent,
    CodeAssist,
}

const GEMINI_FILE_POLL_ATTEMPTS: usize = 60;

fn gemini_file_poll_interval() -> Duration {
    if cfg!(test) {
        Duration::from_millis(1)
    } else {
        Duration::from_secs(2)
    }
}

/// The model the Code Assist wire sends for `model`.
///
/// Code Assist serves the GA Gemini models: `gemini-3.1-flash-lite` is the
/// base flash-lite model the Gemini CLI itself sends there. A preview id
/// goes out as its GA model, as the public API routes it. Every substitute is
/// a catalog Gemini model that accepts every thinking level of the requested
/// model's row, which the request was judged against (pinned by a test).
///
/// Until 0.9.2 both flash-lite ids went out as `gemini-2.5-flash`, a model
/// Google limits to users who had used it before 2026-09-18.
fn code_assist_model(model: &str) -> &str {
    match model {
        "gemini-3.1-flash-lite-preview" => "gemini-3.1-flash-lite",
        other => other,
    }
}

fn invalid_replay(message: impl Into<String>) -> LlmError {
    LlmError::InvalidRequest {
        message: message.into(),
    }
}

fn project_gemini_content_blocks(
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
                        "Gemini replay cannot apply user-content disposition {disposition:?}"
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

fn project_gemini_tool_result(
    replay_application: &mut meerkat_core::ReplayApplication<'_>,
    message: meerkat_core::ReplayMessageIndex,
    result_index: meerkat_core::ReplayToolResultIndex,
    result: &ToolResult,
) -> Result<ToolResult, LlmError> {
    replay_application
        .project_tool_result(message, result_index, result)
        .map_err(|error| invalid_replay(error.to_string()))
}

fn project_gemini_assistant_blocks(
    replay_application: &mut meerkat_core::ReplayApplication<'_>,
    message: meerkat_core::ReplayMessageIndex,
    blocks: &[AssistantBlock],
) -> Result<Vec<AssistantBlock>, LlmError> {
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
                    meerkat_core::ReplayWireFamily::Gemini.strip_foreign_metadata(block.clone()),
                ),
                AssistantBlock::Transcript { text, .. } if text.is_empty() => None,
                AssistantBlock::Transcript { text, source, .. } => Some(AssistantBlock::Text {
                    text: source.text_for_model(text).into_owned(),
                    meta: None,
                }),
                AssistantBlock::Reasoning { text, .. } if !text.is_empty() => {
                    Some(AssistantBlock::Text {
                        text: format!("[Reasoning: {text}]"),
                        meta: None,
                    })
                }
                AssistantBlock::Reasoning { .. }
                | AssistantBlock::ServerToolContent { .. }
                | AssistantBlock::Image { .. } => None,
                _ => {
                    return Err(invalid_replay(
                        "Gemini replay cannot project unknown assistant block",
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

fn project_gemini_replay_messages(messages: &[Message]) -> Result<Vec<Message>, LlmError> {
    let replay_plan = meerkat_core::ReplayPlan::build(
        messages,
        meerkat_core::ReplayTarget::new(
            meerkat_core::ReplayWireFamily::Gemini,
            true,
            true,
            true,
            meerkat_core::ReplayToolResultProjection::PreserveBlocks,
            meerkat_core::ReplayReasoningProjection::LowerToText,
        ),
    )
    .map_err(|error| invalid_replay(error.to_string()))?;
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
                    project_gemini_tool_result(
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
            Message::User(user) => Some(Message::User(UserMessage {
                content: project_gemini_content_blocks(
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
                let blocks = project_gemini_assistant_blocks(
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

/// Encode compact JSON for pressure, provenance and native streaming. Only
/// descend through Gemini's content fields. Leave arbitrary tool arguments,
/// schemas, and the Code Assist envelope to serde_json.
fn encode_gemini_body(body: &Value) -> Result<Vec<u8>, serde_json::Error> {
    fn clean_prefix(text: &str) -> usize {
        let mut clean = 0;
        for chunk in text.as_bytes().chunks(128) {
            // Compact serde_json escapes only controls, quotes and backslashes.
            if chunk.iter().fold(false, |found, &byte| {
                found | (byte < 0x20) | (byte == b'"') | (byte == b'\\')
            }) {
                return text.floor_char_boundary(clean);
            }
            clean += chunk.len();
        }
        clean
    }

    fn write(out: &mut Vec<u8>, value: &Value, depth: usize) -> Result<(), serde_json::Error> {
        match value {
            Value::String(text) if text.len() >= 256 => {
                let (prefix, rest) = text.split_at(clean_prefix(text));
                // Splitting the first run of clean bytes across writes can
                // change Vec growth. Let serde_json write the entire run
                // when a short prefix alone would require a larger buffer.
                if prefix.is_empty()
                    || (rest.len() > prefix.len() && out.capacity() - out.len() <= prefix.len())
                {
                    return serde_json::to_writer(out, text);
                }
                out.push(b'"');
                out.extend_from_slice(prefix.as_bytes());
                if rest.is_empty() {
                    out.push(b'"');
                } else {
                    // Join the escaped suffix without its opening quote.
                    let start = out.len();
                    serde_json::to_writer(&mut *out, rest)?;
                    out.remove(start);
                }
            }
            Value::Array(items) if depth > 0 => {
                out.push(b'[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(b',');
                    }
                    write(out, item, depth - 1)?;
                }
                out.push(b']');
            }
            Value::Object(fields) if depth > 0 => {
                out.push(b'{');
                for (index, (key, field)) in fields.iter().enumerate() {
                    if index > 0 {
                        out.push(b',');
                    }
                    serde_json::to_writer(&mut *out, key)?;
                    out.push(b':');
                    match key.as_str() {
                        "contents" | "parts" | "text" | "functionResponse" | "response"
                        | "output" | "error" => write(out, field, depth - 1)?,
                        _ => serde_json::to_writer(&mut *out, field)?,
                    }
                }
                out.push(b'}');
            }
            _ => serde_json::to_writer(out, value)?,
        }
        Ok(())
    }

    if !matches!(body.get("contents"), Some(Value::Array(rows)) if rows.len() >= 4) {
        return serde_json::to_vec(body);
    }
    let mut out = Vec::with_capacity(128);
    // contents[].parts[].functionResponse.response.{output,error}
    write(&mut out, body, 8)?;
    Ok(out)
}

// The caller sets application/json before signing. Native reqwest keeps
// those headers, while the browser's json() replaces the content type.
fn build_gemini_stream_request(
    builder: reqwest::RequestBuilder,
    body: &Value,
) -> Result<reqwest::Request, LlmError> {
    let invalid = || LlmError::InvalidRequest {
        message: "could not construct model request".to_owned(),
    };
    #[cfg(target_arch = "wasm32")]
    return builder.json(body).build().map_err(|_| invalid());

    #[cfg(not(target_arch = "wasm32"))]
    {
        // Like reqwest's json(), skip serialization if the URL or headers were invalid.
        let mut request = builder.build().map_err(|_| invalid())?;
        *request.body_mut() = Some(encode_gemini_body(body).map_err(|_| invalid())?.into());
        Ok(request)
    }
}

impl GeminiClient {
    /// The provider HTTP client; a failed build fails the request.
    fn http(&self) -> Result<&reqwest::Client, LlmError> {
        self.http.as_ref().map_err(Clone::clone)
    }

    /// Create a new Gemini client with the given API key
    pub fn new(api_key: String) -> Self {
        Self::new_with_base_url(
            api_key,
            "https://generativelanguage.googleapis.com".to_string(),
        )
    }

    /// Create a new Gemini client with an explicit base URL
    pub fn new_with_base_url(api_key: String, base_url: String) -> Self {
        let http = http::build_http_client_for_base_url(reqwest::Client::builder(), &base_url);
        Self {
            api_key,
            base_url,
            http,
            #[cfg(not(target_arch = "wasm32"))]
            checked_http: std::sync::OnceLock::new(),
            wire_mode: GeminiWireMode::PublicGenerateContent,
            google_backend_kind: GoogleBackendKind::GoogleGenAi,
            code_assist_project_id: None,
            authorizer: None,
        }
    }

    /// Set custom base URL
    pub fn with_base_url(mut self, url: String) -> Self {
        self.http = http::build_http_client_for_base_url(reqwest::Client::builder(), &url);
        self.base_url = url;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.checked_http = std::sync::OnceLock::new();
        }
        self
    }

    /// Attach a dynamic authorizer (Code Assist / Vertex ADC Bearer
    /// token path). When set, `x-goog-api-key` is NOT sent; the
    /// authorizer injects its own headers (typically
    /// `Authorization: Bearer <token>`).
    pub fn with_authorizer(
        mut self,
        authorizer: std::sync::Arc<dyn meerkat_core::HttpAuthorizer>,
    ) -> Self {
        self.authorizer = Some(authorizer);
        self
    }

    pub fn with_code_assist_wire(mut self) -> Self {
        self.wire_mode = GeminiWireMode::CodeAssist;
        self.google_backend_kind = GoogleBackendKind::GoogleCodeAssist;
        self
    }

    pub fn with_google_backend_kind(mut self, backend_kind: GoogleBackendKind) -> Self {
        self.google_backend_kind = backend_kind;
        self
    }

    pub fn with_code_assist_project_id(mut self, project_id: Option<String>) -> Self {
        self.code_assist_project_id = project_id.filter(|project| !project.trim().is_empty());
        self
    }

    // json! reserializes interpolated values. Move the assembled parts into
    // their parent instead, keeping the same field order for request provenance.
    fn content_with_parts(role: &str, parts: Vec<Value>) -> Value {
        Value::from_iter([("role", Value::from(role)), ("parts", Value::Array(parts))])
    }

    fn content_block_to_gemini_part(block: &ContentBlock) -> Value {
        match block {
            ContentBlock::Text { text } => serde_json::json!({
                "text": text
            }),
            ContentBlock::Image {
                media_type,
                data: ImageData::Inline { data },
            } => serde_json::json!({
                "inlineData": {
                    "mimeType": media_type,
                    "data": data
                }
            }),
            ContentBlock::Video {
                media_type,
                duration_ms: _,
                data: meerkat_core::VideoData::Inline { data },
            } => serde_json::json!({
                "inlineData": {
                    "mimeType": media_type,
                    "data": data
                }
            }),
            ContentBlock::Video {
                media_type,
                duration_ms: _,
                data: meerkat_core::VideoData::Uri { uri },
            } => serde_json::json!({
                "fileData": {
                    "mimeType": media_type,
                    "fileUri": uri
                }
            }),
            _ => serde_json::json!({
                "text": block.text_projection()
            }),
        }
    }

    fn system_notice_gemini_parts(notice: &SystemNoticeMessage) -> Vec<Value> {
        let rendered = notice.model_projection_lead_text();
        let mut parts = Vec::new();
        if !rendered.trim().is_empty() {
            parts.push(serde_json::json!({ "text": rendered }));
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
                        parts.extend(content.iter().map(Self::content_block_to_gemini_part));
                    } else {
                        // The content's text is part of the notice text;
                        // only its media follows it.
                        for content_block in content {
                            if matches!(
                                content_block,
                                ContentBlock::Image { .. } | ContentBlock::Video { .. }
                            ) {
                                parts.push(Self::content_block_to_gemini_part(content_block));
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if parts.is_empty() {
            parts.push(serde_json::json!({ "text": "" }));
        }
        parts
    }

    /// Build request body for Gemini API.
    ///
    /// Public but hidden: the integration matrix in `meerkat-integration-tests`
    /// runs every built-in tool definition through this exact builder to prove
    /// the emitted `functionDeclarations[].parameters` stay inside the Gemini
    /// Schema proto. It is not a supported host API.
    #[doc(hidden)]
    pub fn build_request_body(&self, request: &LlmRequest) -> Result<Value, LlmError> {
        // Enforce the catalog route even for a request built by hand,
        // including one that leaves the provider's thinking default intact.
        let backend = match self.wire_mode {
            GeminiWireMode::PublicGenerateContent => self.google_backend_kind,
            GeminiWireMode::CodeAssist => GoogleBackendKind::GoogleCodeAssist,
        };
        let row = meerkat_models::capabilities_for(Provider::Gemini, &request.model);
        if row.is_some_and(|row| !row.covers_google_backend(backend)) {
            return Err(LlmError::InvalidRequest {
                message: format!(
                    "Gemini model '{}' has no catalog support for the {} backend",
                    request.model,
                    backend.as_str()
                ),
            });
        }
        // Refuse a thinking level the cataloged model does not accept before
        // anything is lowered, so it fails typed here and never as a provider
        // 400. Uncatalogued models keep the pass-through.
        if let Some(message) =
            gemini_tag(request).and_then(|tag| row?.gemini_provider_tag_rejection(tag))
        {
            return Err(LlmError::InvalidRequest { message });
        }
        // The request-local level is sent only on a backend the provider
        // documents it for. The provider-neutral `reasoning_effort` never
        // resolves it for another backend, so a copy that carries it there
        // was built by hand: refused here, typed, and never as a provider
        // error.
        if let Some(level) = gemini_tag(request).and_then(|tag| tag.resolved_thinking_level)
            && !self
                .google_backend_kind
                .documents_extended_thinking_levels()
        {
            return Err(LlmError::InvalidRequest {
                message: format!(
                    "Gemini thinking level '{}' is not documented for the {} backend",
                    level.as_str(),
                    self.google_backend_kind.as_str()
                ),
            });
        }
        let mut contents = Vec::with_capacity(request.messages.len());
        let mut system_instruction_parts = Vec::new();
        let mut leading_system_prefix = true;

        let mut tool_call_by_id: HashMap<String, (String, Option<String>)> = HashMap::new();

        for (index, msg) in request.messages.iter().enumerate() {
            match msg {
                Message::System(s) => {
                    if !leading_system_prefix {
                        return Err(LlmError::InvalidInputShape {
                            message: format!(
                                "Gemini GenerateContent cannot represent System message at \
                                 transcript index {index}; System rows must form a leading prefix"
                            ),
                        });
                    }
                    system_instruction_parts.push(serde_json::json!({"text": s.content}));
                }
                Message::SystemNotice(notice) => {
                    leading_system_prefix = false;
                    contents.push(Self::content_with_parts(
                        "user",
                        Self::system_notice_gemini_parts(notice),
                    ));
                }
                Message::User(u) => {
                    leading_system_prefix = false;
                    let parts = if meerkat_core::has_non_text_content(&u.content) {
                        u.content
                            .iter()
                            .map(Self::content_block_to_gemini_part)
                            .collect()
                    } else {
                        vec![Value::from_iter([("text", u.text_content())])]
                    };
                    contents.push(Self::content_with_parts("user", parts));
                }
                Message::BlockAssistant(a) => {
                    leading_system_prefix = false;
                    // Ordered blocks with ProviderMeta
                    let mut parts = Vec::with_capacity(a.blocks.len());

                    for block in &a.blocks {
                        match block {
                            meerkat_core::AssistantBlock::Text { text, meta } => {
                                if !text.is_empty() {
                                    let mut part = serde_json::json!({"text": text});
                                    // Gemini may have thoughtSignature on text parts for continuity
                                    if let Some(meerkat_core::ProviderMeta::Gemini {
                                        thought_signature,
                                    }) = meta.as_deref()
                                    {
                                        part["thoughtSignature"] =
                                            serde_json::json!(thought_signature);
                                    }
                                    parts.push(part);
                                }
                            }
                            meerkat_core::AssistantBlock::Reasoning { text, .. } => {
                                // Gemini doesn't accept reasoning blocks back
                                // Just include as text if needed for context
                                if !text.is_empty() {
                                    parts.push(serde_json::json!({"text": format!("[Reasoning: {}]", text)}));
                                }
                            }
                            meerkat_core::AssistantBlock::ToolUse {
                                id,
                                name,
                                args,
                                meta,
                            } => {
                                let (provider_id, signature) = match meta.as_deref() {
                                    Some(meerkat_core::ProviderMeta::GeminiFunctionCall {
                                        provider_id,
                                        thought_signature,
                                    }) => (Some(provider_id), thought_signature.as_ref()),
                                    Some(meerkat_core::ProviderMeta::Gemini {
                                        thought_signature,
                                    }) => (None, Some(thought_signature)),
                                    _ => (None, None),
                                };
                                tool_call_by_id
                                    .insert(id.clone(), (name.clone(), provider_id.cloned()));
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
                                let mut part = json!({"functionCall": {"name": name}});
                                part["functionCall"]["args"] = args_value;
                                if let Some(provider_id) = provider_id {
                                    part["functionCall"]["id"] = serde_json::json!(provider_id);
                                }
                                // Only add signature if present (first parallel call has it)
                                if let Some(signature) = signature {
                                    part["thoughtSignature"] = serde_json::json!(signature);
                                }
                                parts.push(part);
                            }
                            _ => {} // non_exhaustive: ignore unknown future variants
                        }
                    }

                    contents.push(Self::content_with_parts("model", parts));
                }
                Message::ToolResults { results, .. } => {
                    leading_system_prefix = false;
                    // Per spec section 2.3: thoughtSignature NEVER on functionResponse
                    // Signature belongs on functionCall, not on the response
                    let mut parts = Vec::with_capacity(results.len());

                    for r in results {
                        if r.has_video() {
                            return Err(LlmError::InvalidRequest {
                                message: "video blocks are not supported in Gemini tool results"
                                    .to_string(),
                            });
                        }
                        let (function_name, provider_id) = tool_call_by_id
                            .get(&r.tool_use_id)
                            .cloned()
                            .unwrap_or_else(|| (r.tool_use_id.clone(), None));

                        // functionResponse only supports text content. For tool
                        // results with images we emit text in the functionResponse
                        // and append the images as separate inlineData parts so
                        // the model still sees the actual image data.
                        //
                        // The response object uses Gemini's documented keys: the
                        // tool's output under "output", or, for a failed call, its
                        // error details under "error". An "error" key on every
                        // result told the model that no call produced output.
                        let key = if r.is_error { "error" } else { "output" };
                        let response = Value::from_iter([(key, r.text_content())]);
                        let mut part = json!({"functionResponse": {"name": function_name}});
                        part["functionResponse"]["response"] = response;
                        if let Some(provider_id) = provider_id {
                            part["functionResponse"]["id"] = serde_json::json!(provider_id);
                        }
                        parts.push(part);
                        // NOTE: thoughtSignature is intentionally NOT included here
                        // Verified by scripts/test_gemini_thought_signature.py:
                        // - sig on functionCall only: PASS
                        // - sig on functionResponse only: FAIL (400 error)

                        if r.has_images() {
                            for block in &r.content {
                                if let ContentBlock::Image { media_type, data } = block {
                                    match data {
                                        ImageData::Inline { data } => {
                                            parts.push(serde_json::json!({
                                                "inlineData": {
                                                    "mimeType": media_type,
                                                    "data": data
                                                }
                                            }));
                                        }
                                        ImageData::Blob { .. } => parts.push(serde_json::json!({
                                            "text": block.text_projection()
                                        })),
                                    }
                                }
                            }
                        }
                    }

                    contents.push(Self::content_with_parts("user", parts));
                }
            }
        }

        let mut body = Value::from_iter([
            ("contents", Value::Array(contents)),
            (
                "generationConfig",
                json!({"maxOutputTokens": request.max_tokens}),
            ),
        ]);

        if !system_instruction_parts.is_empty() {
            body["systemInstruction"] =
                Value::from_iter([("parts", Value::Array(system_instruction_parts))]);
        }

        if let Some(temp) = request.temperature
            && let Some(num) = serde_json::Number::from_f64(temp as f64)
        {
            body["generationConfig"]["temperature"] = Value::Number(num);
        }

        if let Some(tag) = gemini_tag(request) {
            // Thinking: Gemini 3 uses thinking_level; legacy rows may still
            // supply thinking_budget through the nested or flat shape. A
            // level the provider-neutral `reasoning_effort` resolved beyond
            // the thinking level's own values (`xhigh`) is the tag's
            // request-local level, sent in the same field.
            let thinking_level = tag
                .resolved_thinking_level
                .map(|level| level.as_str())
                .or_else(|| {
                    tag.thinking
                        .as_ref()
                        .and_then(|cfg| cfg.thinking_level)
                        .or(tag.thinking_level)
                        .map(|level| level.as_str())
                });
            let thinking_budget = tag
                .thinking
                .as_ref()
                .and_then(|cfg| cfg.thinking_budget)
                .or(tag.thinking_budget);

            if thinking_level.is_some() || thinking_budget.is_some() {
                let mut thinking_config = Map::new();
                if let Some(level) = thinking_level {
                    thinking_config.insert("thinkingLevel".into(), Value::String(level.into()));
                } else if let Some(budget) = thinking_budget {
                    thinking_config.insert(
                        "thinkingBudget".into(),
                        Value::Number(serde_json::Number::from(budget)),
                    );
                }
                body["generationConfig"]["thinkingConfig"] = Value::Object(thinking_config);
            }

            if let Some(top_k) = tag.top_k {
                body["generationConfig"]["topK"] = Value::Number(serde_json::Number::from(top_k));
            }

            if let Some(top_p) = tag.top_p
                && let Some(n) = serde_json::Number::from_f64(top_p as f64)
            {
                body["generationConfig"]["topP"] = Value::Number(n);
            }

            if let Some(output_schema) = tag.structured_output.as_ref() {
                let compiled = Self::compile_schema_for_gemini(output_schema).map_err(|e| {
                    LlmError::InvalidRequest {
                        message: e.to_string(),
                    }
                })?;
                body["generationConfig"]["responseMimeType"] =
                    Value::String("application/json".to_string());
                body["generationConfig"]["responseJsonSchema"] = compiled.schema;
            }

            if let Some(name) = tag.cached_content_name.as_ref() {
                body["cachedContent"] = Value::String(name.clone());
            }
        }

        let has_function_declarations = !request.tools.is_empty();
        if has_function_declarations {
            let function_declarations: Vec<Value> = request
                .tools
                .iter()
                .map(|t| {
                    let parameters = normalize_gemini_function_parameters_schema(&t.input_schema)?;
                    let mut declaration = json!({"name": t.name, "description": t.description});
                    declaration["parameters"] = parameters;
                    Ok(declaration)
                })
                .collect::<Result<Vec<_>, LlmError>>()?;

            let declarations = Value::Array(function_declarations);
            body["tools"] = Value::Array(vec![Value::from_iter([(
                "functionDeclarations",
                declarations,
            )])]);
        }

        // Inject provider-native google_search tool from typed tag.
        let mut has_server_side_tool = false;
        if let Some(gs) = gemini_tag(request).and_then(|t| t.google_search.as_ref()) {
            let gs_value = gs.as_value();
            if gs_value.is_object() {
                has_server_side_tool = true;
                match body.get_mut("tools").and_then(|v| v.as_array_mut()) {
                    Some(arr) => arr.push(serde_json::json!({"google_search": gs_value})),
                    None => {
                        body["tools"] =
                            Value::Array(vec![serde_json::json!({"google_search": gs_value})]);
                    }
                }
            }
        }

        if has_function_declarations && has_server_side_tool {
            if !body["toolConfig"].is_object() {
                body["toolConfig"] = serde_json::json!({});
            }
            body["toolConfig"]["includeServerSideToolInvocations"] = Value::Bool(true);
        }

        // functionCallingConfig; `Auto` sends nothing (as before).
        request.validate_tool_choice("gemini")?;
        let function_calling = match &request.tool_choice {
            meerkat_core::ToolChoice::Auto => None,
            meerkat_core::ToolChoice::Required => Some(serde_json::json!({"mode": "ANY"})),
            meerkat_core::ToolChoice::None => Some(serde_json::json!({"mode": "NONE"})),
            meerkat_core::ToolChoice::Tool { name } => Some(serde_json::json!({
                "mode": "ANY",
                "allowedFunctionNames": [name],
            })),
        };
        if let Some(config) = function_calling {
            if !body["toolConfig"].is_object() {
                body["toolConfig"] = serde_json::json!({});
            }
            body["toolConfig"]["functionCallingConfig"] = config;
        }

        Ok(body)
    }

    fn build_stream_request_body(&self, request: &LlmRequest) -> Result<Value, LlmError> {
        let body = self.build_request_body(request)?;
        match self.wire_mode {
            GeminiWireMode::PublicGenerateContent => Ok(body),
            GeminiWireMode::CodeAssist => {
                let mut outer = Map::new();
                outer.insert(
                    "model".to_string(),
                    Value::String(code_assist_model(&request.model).to_string()),
                );
                outer.insert(
                    "user_prompt_id".to_string(),
                    Value::String(format!(
                        "meerkat-{}",
                        meerkat_core::time_compat::new_uuid_v7()
                    )),
                );
                if let Some(project_id) = &self.code_assist_project_id {
                    outer.insert("project".to_string(), Value::String(project_id.clone()));
                }
                outer.insert("request".to_string(), body);
                Ok(Value::Object(outer))
            }
        }
    }

    fn stream_wire_model<'a>(&self, model: &'a str) -> &'a str {
        match self.wire_mode {
            GeminiWireMode::PublicGenerateContent => model,
            GeminiWireMode::CodeAssist => code_assist_model(model),
        }
    }

    fn stream_generate_content_url(&self, model: &str) -> String {
        match self.wire_mode {
            GeminiWireMode::PublicGenerateContent => format!(
                "{}/v1beta/models/{}:streamGenerateContent?alt=sse",
                self.base_url.trim_end_matches('/'),
                model,
            ),
            GeminiWireMode::CodeAssist => {
                let base_url = self.base_url.trim_end_matches('/');
                let versioned = if base_url.ends_with("/v1internal") {
                    base_url.to_string()
                } else {
                    format!("{base_url}/v1internal")
                };
                format!("{versioned}:streamGenerateContent?alt=sse")
            }
        }
    }

    /// Parse a streaming response line.
    ///
    /// Returns `Ok(None)` when the line is blank (not a data event), and
    /// `Err(LlmError::StreamParseError)` when a non-empty line fails to parse —
    /// a malformed-but-present data event is a typed fault, not a silently
    /// skippable non-event.
    fn parse_stream_line(line: &str) -> Result<Option<GenerateContentResponse>, LlmError> {
        if line.trim().is_empty() {
            return Ok(None);
        }
        serde_json::from_str(line)
            .map(Some)
            .map_err(|error| LlmError::StreamParseError {
                message: format!("invalid Gemini SSE data event JSON: {error}"),
            })
    }

    fn parse_stream_line_for_wire(
        &self,
        line: &str,
    ) -> Result<Option<GenerateContentResponse>, LlmError> {
        match self.wire_mode {
            GeminiWireMode::PublicGenerateContent => Self::parse_stream_line(line),
            GeminiWireMode::CodeAssist => {
                if line.trim().is_empty() {
                    return Ok(None);
                }
                // CodeAssist responses are wrapped; fall back to the bare wire
                // shape only when the wrapper does not match. A line that parses
                // as neither is a typed fault.
                if let Ok(wrapper) = serde_json::from_str::<CodeAssistGenerateContentResponse>(line)
                {
                    let response = if let Some(mut response) = wrapper.response {
                        if response.response_id.is_none() {
                            response.response_id = wrapper.trace_id;
                        }
                        response
                    } else {
                        GenerateContentResponse {
                            candidates: Some(Vec::new()),
                            usage_metadata: None,
                            response_id: wrapper.trace_id,
                            prompt_feedback: None,
                        }
                    };
                    return Ok(Some(response));
                }
                Self::parse_stream_line(line)
            }
        }
    }

    fn image_prompt(request: &ProviderImageGenerationRequest) -> String {
        match &request.generate_request.intent {
            ImageGenerationIntent::Generate { prompt, .. } => prompt.content.clone(),
            ImageGenerationIntent::Edit { instruction, .. } => instruction.content.clone(),
        }
    }

    /// `request` signed for `url`: the authorizer's headers when the client
    /// has one, else the API key (`x-goog-api-key`), every value marked
    /// sensitive ([`http::sensitive_header_value`]).
    async fn sign_request(
        &self,
        request: reqwest::RequestBuilder,
        method: &str,
        url: &str,
    ) -> Result<reqwest::RequestBuilder, LlmError> {
        match &self.authorizer {
            Some(authorizer) => {
                Self::authorizer_signed(authorizer.as_ref(), request, method, url).await
            }
            None => Ok(request.header(
                "x-goog-api-key",
                http::sensitive_header_value(&self.api_key)?,
            )),
        }
    }

    /// `request` with the headers `authorizer` supplies for `url`.
    async fn authorizer_signed(
        authorizer: &dyn meerkat_core::HttpAuthorizer,
        mut request: reqwest::RequestBuilder,
        method: &str,
        url: &str,
    ) -> Result<reqwest::RequestBuilder, LlmError> {
        let mut extra: Vec<(String, String)> = Vec::new();
        authorizer
            .authorize(&mut meerkat_core::HttpAuthorizationRequest {
                method,
                url,
                headers: &mut extra,
            })
            .await
            .map_err(|e| LlmError::AuthenticationFailed {
                message: format!("gemini authorizer failed: {e}"),
            })?;
        for (name, value) in extra {
            request = request.header(name, http::sensitive_header_value(&value)?);
        }
        Ok(request)
    }

    /// Remove from `diagnostic`, text a response carried, the credential
    /// that signed the request: the authorizer's, or without an authorizer
    /// this client's own API key. A provider, proxy or gateway can
    /// echo the request's headers in an error.
    fn redact_diagnostic(&self, diagnostic: &mut String) {
        match &self.authorizer {
            Some(authorizer) => authorizer.redact_response_diagnostic(diagnostic),
            None => meerkat_core::redact::redact_credentials(diagnostic, |visit| {
                visit(&self.api_key);
            }),
        }
    }

    async fn post_gemini_json(
        &self,
        endpoint: &str,
        body: &Value,
    ) -> Result<reqwest::Response, LlmError> {
        let req = self
            .sign_request(
                self.http()?
                    .post(endpoint)
                    .header("Content-Type", "application/json"),
                "POST",
                endpoint,
            )
            .await?;
        req.json(body)
            .send()
            .await
            .map_err(|_| LlmError::NetworkTimeout { duration_ms: 30000 })
    }

    fn files_register_url(&self) -> String {
        format!(
            "{}/v1beta/files:register",
            self.base_url.trim_end_matches('/')
        )
    }

    fn files_get_url(&self, name: &str) -> String {
        format!("{}/v1beta/{}", self.base_url.trim_end_matches('/'), name)
    }

    async fn post_gemini_authorized_json(
        &self,
        endpoint: &str,
        body: &Value,
    ) -> Result<reqwest::Response, LlmError> {
        let Some(authorizer) = &self.authorizer else {
            return Err(LlmError::InvalidRequest {
                message: "Gemini API gs:// video references require Google bearer auth for Files API registration; use the vertex_ai backend for direct gs:// references or pass a pre-registered file URI".to_string(),
            });
        };
        let req = Self::authorizer_signed(
            authorizer.as_ref(),
            self.http()?
                .post(endpoint)
                .header("Content-Type", "application/json"),
            "POST",
            endpoint,
        )
        .await?;
        req.json(body)
            .send()
            .await
            .map_err(|_| LlmError::NetworkTimeout { duration_ms: 30000 })
    }

    async fn get_gemini_authorized_json(
        &self,
        endpoint: &str,
    ) -> Result<reqwest::Response, LlmError> {
        let Some(authorizer) = &self.authorizer else {
            return Err(LlmError::InvalidRequest {
                message: "Gemini API gs:// video references require Google bearer auth for Files API registration; use the vertex_ai backend for direct gs:// references or pass a pre-registered file URI".to_string(),
            });
        };
        let req = Self::authorizer_signed(
            authorizer.as_ref(),
            self.http()?.get(endpoint),
            "GET",
            endpoint,
        )
        .await?;
        req.send()
            .await
            .map_err(|_| LlmError::NetworkTimeout { duration_ms: 30000 })
    }

    async fn read_response_text_or_error(
        response: reqwest::Response,
        context: &str,
    ) -> Result<String, LlmError> {
        let status_code = response.status().as_u16();
        let headers = response.headers().clone();
        let text = response.text().await.unwrap_or_default();
        if !(200..=299).contains(&status_code) {
            return Err(LlmError::from_http_response(status_code, text, &headers));
        }
        if text.trim().is_empty() {
            return Err(LlmError::StreamParseError {
                message: format!("empty Gemini {context} response"),
            });
        }
        Ok(text)
    }

    async fn register_gcs_file(&self, uri: &str) -> Result<String, LlmError> {
        let response = self
            .post_gemini_authorized_json(&self.files_register_url(), &json!({ "uris": [uri] }))
            .await?;
        let text = Self::read_response_text_or_error(response, "files.register").await?;
        let parsed: GeminiFilesRegisterResponse =
            serde_json::from_str(&text).map_err(|error| LlmError::StreamParseError {
                message: format!("invalid Gemini files.register response JSON: {error}"),
            })?;
        let file = parsed
            .files
            .into_iter()
            .next()
            .ok_or_else(|| LlmError::InvalidRequest {
                message: "Gemini files.register response did not include a file".to_string(),
            })?;
        self.wait_for_registered_file(file).await
    }

    async fn get_gemini_file(&self, name: &str) -> Result<GeminiFileResource, LlmError> {
        let response = self
            .get_gemini_authorized_json(&self.files_get_url(name))
            .await?;
        let text = Self::read_response_text_or_error(response, "files.get").await?;
        parse_gemini_file_resource(&text, "files.get")
    }

    async fn wait_for_registered_file(
        &self,
        mut file: GeminiFileResource,
    ) -> Result<String, LlmError> {
        let name = file.name.clone().ok_or_else(|| LlmError::InvalidRequest {
            message: "Gemini files.register response did not include a file name".to_string(),
        })?;

        for attempt in 0..GEMINI_FILE_POLL_ATTEMPTS {
            match file.state.as_deref() {
                Some("ACTIVE") => {
                    return file.uri.ok_or_else(|| LlmError::InvalidRequest {
                        message: "Gemini registered file did not include a file URI".to_string(),
                    });
                }
                Some("FAILED") => {
                    return Err(LlmError::InvalidRequest {
                        message: format!("Gemini registered file {name} failed processing"),
                    });
                }
                _ => {}
            }

            if attempt + 1 == GEMINI_FILE_POLL_ATTEMPTS {
                break;
            }

            async_time::sleep(gemini_file_poll_interval()).await;
            file = self.get_gemini_file(&name).await?;
        }

        Err(LlmError::NetworkTimeout {
            duration_ms: (gemini_file_poll_interval().as_millis() as u64)
                * (GEMINI_FILE_POLL_ATTEMPTS as u64),
        })
    }

    async fn prepare_referenced_videos(&self, messages: &mut [Message]) -> Result<(), LlmError> {
        for message in messages {
            match message {
                Message::User(user) => {
                    self.prepare_referenced_video_blocks(&mut user.content)
                        .await?;
                }
                Message::SystemNotice(notice) => {
                    for block in &mut notice.blocks {
                        match block {
                            SystemNoticeBlock::Comms { content, .. }
                            | SystemNoticeBlock::ExternalEvent { content, .. }
                            | SystemNoticeBlock::RuntimeNotice { content, .. } => {
                                self.prepare_referenced_video_blocks(content).await?;
                            }
                            _ => {}
                        }
                    }
                }
                Message::System(_) | Message::BlockAssistant(_) | Message::ToolResults { .. } => {}
            }
        }
        Ok(())
    }

    fn requires_referenced_video_preparation(&self, messages: &[Message]) -> bool {
        if !matches!(self.google_backend_kind, GoogleBackendKind::GoogleGenAi) {
            return false;
        }
        let blocks_require_preparation = |blocks: &[ContentBlock]| {
            blocks.iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::Video {
                        data: meerkat_core::VideoData::Uri { uri },
                        ..
                    } if uri.starts_with("gs://")
                )
            })
        };
        messages.iter().any(|message| match message {
            Message::User(user) => blocks_require_preparation(&user.content),
            Message::SystemNotice(notice) => notice.blocks.iter().any(|block| match block {
                SystemNoticeBlock::Comms { content, .. }
                | SystemNoticeBlock::ExternalEvent { content, .. }
                | SystemNoticeBlock::RuntimeNotice { content, .. } => {
                    blocks_require_preparation(content)
                }
                _ => false,
            }),
            Message::System(_) | Message::BlockAssistant(_) | Message::ToolResults { .. } => false,
        })
    }

    async fn prepare_referenced_video_blocks(
        &self,
        blocks: &mut [ContentBlock],
    ) -> Result<(), LlmError> {
        for block in blocks {
            let ContentBlock::Video {
                media_type: _,
                duration_ms: _,
                data: meerkat_core::VideoData::Uri { uri },
            } = block
            else {
                continue;
            };
            if matches!(self.google_backend_kind, GoogleBackendKind::GoogleGenAi)
                && uri.starts_with("gs://")
            {
                let registered_uri = self.register_gcs_file(uri).await?;
                *uri = registered_uri;
            }
        }
        Ok(())
    }

    fn build_image_request_body(
        &self,
        request: &ProviderImageGenerationRequest,
        output: &GeminiImageOutputOptions,
    ) -> Result<Value, LlmError> {
        let messages = if request.projected_messages.is_empty() {
            vec![Message::User(meerkat_core::UserMessage::text(
                Self::image_prompt(request),
            ))]
        } else {
            request.projected_messages.clone()
        };
        let llm_request = LlmRequest::new(&request.model, messages);
        let mut body = self.build_request_body(&llm_request)?;
        // The generation config of an image request is its own: the image
        // modality and the image config. What the shared builder writes for a
        // text request is not carried over, an output token limit least of
        // all: no image request chose one, and an image model need not take
        // one.
        body["generationConfig"] = serde_json::json!({
            "responseModalities": ["IMAGE"],
            "imageConfig": gemini_image_config(output),
        });
        Ok(body)
    }

    fn gemini_error_observation(status_code: u16, text: &str) -> ImageProviderTerminalObservation {
        let code = if let Ok(value) = serde_json::from_str::<Value>(text) {
            Self::gemini_structured_error_code(&value).unwrap_or(ImageProviderErrorCode::Unknown)
        } else {
            ImageProviderErrorCode::Unknown
        };
        ImageProviderTerminalObservation::ProviderHttpError {
            status_code: Some(status_code),
            code,
        }
    }

    fn gemini_structured_error_code(value: &Value) -> Option<ImageProviderErrorCode> {
        let error = value.get("error").unwrap_or(value);
        if let Some(terminal) = error
            .get("status")
            .and_then(Value::as_str)
            .and_then(Self::gemini_structured_error_code_observation)
        {
            return Some(terminal);
        }
        if let Some(terminal) = error
            .get("reason")
            .and_then(Value::as_str)
            .and_then(Self::gemini_structured_error_code_observation)
        {
            return Some(terminal);
        }
        error
            .get("details")
            .and_then(Value::as_array)
            .and_then(|details| {
                details.iter().find_map(|detail| {
                    detail
                        .get("reason")
                        .and_then(Value::as_str)
                        .or_else(|| detail.get("status").and_then(Value::as_str))
                        .and_then(Self::gemini_structured_error_code_observation)
                })
            })
    }

    fn gemini_structured_error_code_observation(code: &str) -> Option<ImageProviderErrorCode> {
        match code {
            "BLOCKLIST" | "IMAGE_SAFETY" | "PROHIBITED_CONTENT" | "RECITATION" | "SAFETY"
            | "SPII" => Some(ImageProviderErrorCode::GeminiSafety),
            "MODEL_REFUSAL" => Some(ImageProviderErrorCode::GeminiModelRefusal),
            "DEADLINE_EXCEEDED" => Some(ImageProviderErrorCode::GeminiDeadlineExceeded),
            _ => None,
        }
    }

    async fn execute_native_image(
        &self,
        mut request: ProviderImageGenerationRequest,
        plan: GeminiImageTurnPlan,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        self.prepare_referenced_videos(&mut request.projected_messages)
            .await?;
        let body = self.build_image_request_body(&request, &plan.output)?;
        let url = format!(
            "{}/v1beta/models/{}:generateContent",
            self.base_url, request.model
        );
        let response = self.post_gemini_json(&url, &body).await?;
        let status_code = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..=299).contains(&status_code) {
            return Ok(ProviderImageGenerationOutput {
                operation_id: request.operation_id,
                terminal_observation: Self::gemini_error_observation(status_code, &text),
                images: Vec::new(),
                provider_text: None,
                revised_prompt: meerkat_core::RevisedPromptDisposition::UnsupportedByBackend,
                native_metadata: ProviderImageMetadata::Gemini(GeminiImageMetadata {
                    target_model: request.model,
                    response_id: None,
                    continuity_ref: None,
                }),
                warnings: Vec::new(),
            });
        }

        let parsed: GenerateContentResponse =
            serde_json::from_str(&text).map_err(|e| LlmError::StreamParseError {
                message: format!("invalid Gemini image response JSON: {e}"),
            })?;
        let (width, height) = dimensions_from_size_preference(&request.generate_request.size);
        let mut images = Vec::new();
        let mut provider_text = Vec::new();
        let mut finish_reason = None;
        if let Some(candidates) = parsed.candidates {
            for cand in candidates {
                finish_reason = cand.finish_reason.clone().or(finish_reason);
                if let Some(content) = cand.content
                    && let Some(parts) = content.parts
                {
                    for part in parts {
                        if let Some(text) = part.text
                            && !text.is_empty()
                            && !part.thought.unwrap_or(false)
                        {
                            provider_text.push(text);
                        }
                        if let Some(inline_data) = part.inline_data {
                            images.push(ProviderGeneratedImage {
                                media_type: meerkat_core::MediaType::new(inline_data.mime_type),
                                base64_data: normalize_base64_image_data(&inline_data.data),
                                width,
                                height,
                            });
                        }
                    }
                }
            }
        }
        let terminal_observation = if images.is_empty() {
            let prompt_block_reason = parsed
                .prompt_feedback
                .as_ref()
                .and_then(|feedback| feedback.block_reason.as_deref());
            match finish_reason
                .as_deref()
                .and_then(Self::gemini_structured_error_code_observation)
                .or_else(|| {
                    prompt_block_reason.and_then(Self::gemini_structured_error_code_observation)
                }) {
                Some(code) => ImageProviderTerminalObservation::ProviderNativeError { code },
                None => ImageProviderTerminalObservation::EmptyResult,
            }
        } else {
            ImageProviderTerminalObservation::Generated
        };
        let warnings = if let Some(returned) = std::num::NonZeroU32::new(images.len() as u32) {
            if returned < request.generate_request.count {
                vec![
                    meerkat_core::ImageGenerationWarning::ProviderReturnedFewerImages {
                        requested: request.generate_request.count,
                        returned,
                    },
                ]
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        Ok(ProviderImageGenerationOutput {
            operation_id: request.operation_id,
            terminal_observation,
            images,
            provider_text: if provider_text.is_empty() {
                None
            } else {
                Some(provider_text.join("\n"))
            },
            revised_prompt: meerkat_core::RevisedPromptDisposition::UnsupportedByBackend,
            native_metadata: ProviderImageMetadata::Gemini(GeminiImageMetadata {
                target_model: request.model,
                response_id: parsed.response_id,
                continuity_ref: None,
            }),
            warnings,
        })
    }

    /// Compile an output schema for Gemini structured outputs.
    ///
    /// Uses `responseJsonSchema` without destructive lowering so schema
    /// semantics are preserved.
    fn compile_schema_for_gemini(
        output_schema: &OutputSchema,
    ) -> Result<CompiledSchema, SchemaError> {
        let schema = output_schema.schema.as_value().clone();
        let warnings = validate_gemini_response_json_schema(&schema, Provider::Gemini);

        if output_schema.compat == SchemaCompat::Strict && !warnings.is_empty() {
            return Err(SchemaError::UnsupportedFeatures {
                provider: Provider::Gemini,
                warnings,
            });
        }

        Ok(CompiledSchema { schema, warnings })
    }
}

fn gemini_image_config(output: &GeminiImageOutputOptions) -> serde_json::Value {
    let mut config = serde_json::Map::new();
    config.insert(
        "aspectRatio".to_string(),
        Value::String(output.aspect_ratio.as_wire_value().to_string()),
    );
    if let Some(image_size) = output.image_size {
        config.insert(
            "imageSize".to_string(),
            Value::String(image_size.as_wire_value().to_string()),
        );
    }
    Value::Object(config)
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ImageGenerationExecutor for GeminiClient {
    async fn execute_image_generation(
        &self,
        request: ProviderImageGenerationRequest,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        match request.execution_plan.clone() {
            plan if GeminiImageGenerationProfile.matches_provider_id(&plan.provider.0) => {
                if plan.backend != meerkat_core::ImageGenerationBackendKind::NativeModel {
                    return Err(LlmError::InvalidRequest {
                        message: format!(
                            "Gemini image executor cannot run backend {:?}",
                            plan.backend
                        ),
                    });
                }
                let provider_plan: GeminiImageTurnPlan = serde_json::from_value(plan.provider_plan)
                    .map_err(|err| LlmError::InvalidRequest {
                        message: format!("invalid Gemini image plan: {err}"),
                    })?;
                // What a failed image request reports can come from a
                // response (the Files API's refusal to register a referenced
                // video): it is redacted as every other response diagnostic
                // is.
                self.execute_native_image(request, provider_plan)
                    .await
                    .map_err(|mut error| {
                        error.redact_diagnostics(|message| self.redact_diagnostic(message));
                        error
                    })
            }
            other => Err(LlmError::InvalidRequest {
                message: format!("Gemini image executor cannot run plan {other:?}"),
            }),
        }
    }
}

fn normalize_gemini_function_parameters_schema(schema: &Value) -> Result<Value, LlmError> {
    let mut unresolved_refs = Vec::new();
    let mut normalized =
        inline_local_schema_refs(schema, schema, &mut Vec::new(), 0, &mut unresolved_refs);
    if !unresolved_refs.is_empty() {
        unresolved_refs.sort();
        unresolved_refs.dedup();
        return Err(LlmError::InvalidRequest {
            message: format!(
                "Gemini function parameters schema contains unresolved $ref values: {}. \
                 Only local refs (e.g. '#/$defs/...') are supported for inlining.",
                unresolved_refs.join(", ")
            ),
        });
    }
    lower_gemini_function_parameters_schema(&mut normalized);
    normalize_gemini_enum_members(&mut normalized);
    Ok(normalized)
}

/// Fields declared by Gemini's `Schema` message
/// (`google/ai/generativelanguage/v1beta/content.proto`), which is what
/// `FunctionDeclaration.parameters` is parsed as. The proto3 JSON parser
/// rejects any undeclared field with `400 INVALID_ARGUMENT`, so after lowering
/// every object node is reduced to this positive list; a denylist of JSON
/// Schema keywords can never be complete.
///
/// `title` is declared by the proto but deliberately not retained: the
/// lowering has always removed it, and Vertex / Code Assist acceptance of
/// `title` on function parameters is unverified. `format` values are passed
/// through untouched; the proto documents the field as free-form.
const GEMINI_FUNCTION_PARAMETERS_SCHEMA_FIELDS: &[&str] = &[
    "type",
    "format",
    "description",
    "nullable",
    "enum",
    "maxItems",
    "minItems",
    "properties",
    "required",
    "minProperties",
    "maxProperties",
    "minLength",
    "maxLength",
    "pattern",
    "example",
    "anyOf",
    "propertyOrdering",
    "default",
    "items",
    "minimum",
    "maximum",
];

/// Lower a (ref-inlined) JSON Schema into the Gemini `Schema` proto subset.
///
/// Per object node, in order: tuple-form `items`/`prefixItems` collapse into
/// one item schema, boolean schemas become the empty Schema or are removed,
/// literal compositions and `const` collapse into `enum`, type arrays become
/// scalar `type` plus `nullable` or `anyOf` (pre-order); the schema-bearing
/// children (`properties` values, `items`, `anyOf`, `oneOf`, `allOf`) are
/// lowered recursively; then `null` branches fold into `nullable`, a surviving
/// `oneOf` is rewritten as `anyOf` (the only union the proto declares),
/// `allOf` members are merged into the node, and finally every field outside
/// [`GEMINI_FUNCTION_PARAMETERS_SCHEMA_FIELDS`] is dropped. Literal-valued
/// fields (`enum`, `required`, `default`, `example`, `propertyOrdering`) are
/// never walked as schemas. [`normalize_gemini_enum_members`] then makes every
/// surviving `enum` proto-shaped in a second pass.
fn lower_gemini_function_parameters_schema(value: &mut Value) {
    match value {
        Value::Object(obj) => {
            lower_tuple_items(obj);
            lower_boolean_child_schemas(obj);
            collapse_single_literal_composition(obj, "oneOf");
            collapse_single_literal_composition(obj, "anyOf");
            normalize_const_keyword(obj);
            normalize_type_array_keyword(obj);

            for key in ["items", "oneOf", "anyOf", "allOf"] {
                if let Some(child) = obj.get_mut(key) {
                    lower_gemini_function_parameters_schema(child);
                }
            }
            if let Some(Value::Object(properties)) = obj.get_mut("properties") {
                // `properties` maps user-defined field names to schemas. Only
                // the schemas are lowered; the names are never keywords.
                for property_schema in properties.values_mut() {
                    lower_gemini_function_parameters_schema(property_schema);
                }
            }

            normalize_nullable_composition(obj, "oneOf");
            normalize_nullable_composition(obj, "anyOf");
            rewrite_one_of_as_any_of(obj);
            complete_required_only_union_branches(obj);
            fold_all_of_into_parent(obj);
            retain_gemini_schema_fields(obj);
        }
        Value::Array(items) => {
            for item in items {
                lower_gemini_function_parameters_schema(item);
            }
        }
        _ => {}
    }
}

/// JSON Schema tuple validation puts a LIST at `items` (draft-07, what
/// schemars 0.8 emits for Rust tuples) or under `prefixItems` (2020-12), but
/// `Schema.items` in the proto is a single message, so a list there is
/// rejected with the same `Invalid value at ... (Schema)` 400 as a boolean
/// schema. The positional members are lowered to one union item schema (every
/// position may hold any of the declared members; a single member is used as
/// is, no members means any item). A `prefixItems` list absorbs the `items`
/// tail: an object tail joins the union, `items: false` closes the tuple so
/// `maxItems` is pinned to the prefix length when unset, and `true` adds
/// nothing. The `prefixItems` key itself falls to the allowlist.
fn lower_tuple_items(obj: &mut Map<String, Value>) {
    let prefix = match obj.remove("prefixItems") {
        Some(Value::Array(prefix)) => Some(prefix),
        Some(_) | None => None,
    };
    let positional = match obj.get("items") {
        Some(Value::Array(_)) => match obj.remove("items") {
            Some(Value::Array(positional)) => Some(positional),
            Some(_) | None => None,
        },
        Some(_) | None => None,
    };
    if prefix.is_none() && positional.is_none() {
        return;
    }

    let mut members: Vec<Value> = Vec::new();
    if let Some(prefix) = prefix {
        let prefix_len = prefix.len();
        members.extend(prefix);
        match obj.remove("items") {
            Some(Value::Bool(false)) => {
                if !obj.contains_key("maxItems") {
                    obj.insert("maxItems".to_string(), Value::from(prefix_len));
                }
            }
            Some(Value::Object(tail)) => members.push(Value::Object(tail)),
            Some(_) | None => {}
        }
    }
    if let Some(positional) = positional {
        members.extend(positional);
    }
    let mut distinct: Vec<Value> = Vec::with_capacity(members.len());
    for member in members {
        if !distinct.contains(&member) {
            distinct.push(member);
        }
    }

    let item_schema = if distinct.len() == 1 {
        distinct.pop().unwrap_or_else(|| Value::Object(Map::new()))
    } else if distinct.is_empty() {
        Value::Object(Map::new())
    } else {
        let mut union = Map::new();
        union.insert("anyOf".to_string(), Value::Array(distinct));
        Value::Object(union)
    };
    obj.insert("items".to_string(), item_schema);
}

/// `Schema.enum` is `repeated string` in the proto, and the Gemini / Vertex
/// Schema reference documents non-string enumerations in stringified form
/// (`{type: INTEGER, format: enum, enum: ["101", "201"]}`). The `const` and
/// literal-composition passes collapse whatever literals a schema carried, so
/// after the structural lowering every `enum` is normalized: numbers and
/// booleans are stringified, a `null` member is expressed as `nullable` and
/// dropped, and an `enum` carrying an object or array member (which the proto
/// cannot hold) is removed, leaving `type` and `description`. This is a
/// separate pass because the `enum: [null]` marker is how
/// `normalize_nullable_composition` recognises a collapsed `const: null`
/// branch while the parent node is still being lowered.
fn normalize_gemini_enum_members(value: &mut Value) {
    let Value::Object(obj) = value else {
        return;
    };
    if let Some(Value::Array(members)) = obj.remove("enum") {
        let mut normalized = Vec::with_capacity(members.len());
        let mut saw_null = false;
        let mut unrepresentable = false;
        for member in members {
            match member {
                Value::String(text) => normalized.push(Value::String(text)),
                Value::Number(number) => normalized.push(Value::String(number.to_string())),
                Value::Bool(flag) => normalized.push(Value::String(flag.to_string())),
                Value::Null => saw_null = true,
                Value::Array(_) | Value::Object(_) => unrepresentable = true,
            }
        }
        if saw_null {
            obj.insert("nullable".to_string(), Value::Bool(true));
        }
        if !unrepresentable && !normalized.is_empty() {
            obj.insert("enum".to_string(), Value::Array(normalized));
        }
    }
    if let Some(Value::Object(properties)) = obj.get_mut("properties") {
        for schema in properties.values_mut() {
            normalize_gemini_enum_members(schema);
        }
    }
    if let Some(items) = obj.get_mut("items") {
        normalize_gemini_enum_members(items);
    }
    if let Some(Value::Array(variants)) = obj.get_mut("anyOf") {
        for variant in variants {
            normalize_gemini_enum_members(variant);
        }
    }
}

/// JSON Schema allows a bare boolean wherever a schema is expected: `true`
/// admits any value (the shape schemars emits for `serde_json::Value` fields)
/// and `false` admits none. The Schema proto is a message, so a boolean at a
/// schema-bearing position is rejected with `Invalid value at ... (Schema),
/// true`. `true` becomes the empty Schema (`TYPE_UNSPECIFIED`, no constraint;
/// verified accepted by the API). `false` is expressed by removal: a property
/// that admits no value is dropped together with its `required` entry, a union
/// or conjunction member that admits nothing is dropped, and `items: false`
/// becomes `maxItems: 0`.
fn lower_boolean_child_schemas(obj: &mut Map<String, Value>) {
    match obj.get("items") {
        Some(Value::Bool(true)) => {
            obj.insert("items".to_string(), Value::Object(Map::new()));
        }
        Some(Value::Bool(false)) => {
            obj.insert("items".to_string(), Value::Object(Map::new()));
            obj.insert("maxItems".to_string(), Value::from(0));
        }
        _ => {}
    }
    for key in ["oneOf", "anyOf", "allOf"] {
        if let Some(Value::Array(members)) = obj.get_mut(key) {
            members.retain(|member| !matches!(member, Value::Bool(false)));
            for member in members.iter_mut() {
                if matches!(member, Value::Bool(true)) {
                    *member = Value::Object(Map::new());
                }
            }
        }
    }
    let mut dropped_properties = Vec::new();
    if let Some(Value::Object(properties)) = obj.get_mut("properties") {
        properties.retain(|name, schema| {
            if matches!(schema, Value::Bool(false)) {
                dropped_properties.push(name.clone());
                false
            } else {
                true
            }
        });
        for schema in properties.values_mut() {
            if matches!(schema, Value::Bool(true)) {
                *schema = Value::Object(Map::new());
            }
        }
    }
    if dropped_properties.is_empty() {
        return;
    }
    if let Some(Value::Array(required)) = obj.get_mut("required") {
        required.retain(|name| {
            name.as_str()
                .is_none_or(|name| !dropped_properties.iter().any(|dropped| dropped == name))
        });
    }
}

/// The Schema proto declares `any_of` but no `one_of`. Gemini documents
/// `oneOf` as treated like `anyOf`, and the dispatcher validates the real
/// exclusivity at call time, so a non-literal `oneOf` is moved into `anyOf`.
fn rewrite_one_of_as_any_of(obj: &mut Map<String, Value>) {
    let Some(Value::Array(variants)) = obj.remove("oneOf") else {
        return;
    };
    match obj.get_mut("anyOf") {
        Some(Value::Array(existing)) => existing.extend(variants),
        _ => {
            obj.insert("anyOf".to_string(), Value::Array(variants));
        }
    }
}

/// "Exactly one of these properties" is commonly written as a union of
/// branches that carry only `required` (`oneOf: [{required: ["a"]},
/// {required: ["b"]}]` beside the parent's `properties`). The Schema proto
/// allows `required` only on an OBJECT schema that declares the named
/// properties itself, so Gemini refuses the whole request for such a branch
/// (`any_of[0].required: only allowed for OBJECT type`, `property is not
/// defined`). Each such branch is completed from the parent: it becomes an
/// object whose `properties` are copies of the parent's (already lowered)
/// schemas for the names it requires. A branch that requires a name the
/// parent does not declare cannot be completed and is dropped; the dispatcher
/// validates the real constraint at call time. An emptied union is removed.
fn complete_required_only_union_branches(obj: &mut Map<String, Value>) {
    let parent_properties = match obj.get("properties") {
        Some(Value::Object(properties)) => properties.clone(),
        _ => Map::new(),
    };
    let Some(Value::Array(variants)) = obj.get_mut("anyOf") else {
        return;
    };
    variants.retain_mut(|variant| {
        let Value::Object(variant) = variant else {
            return true;
        };
        if variant.contains_key("properties") {
            return true;
        }
        let Some(Value::Array(required)) = variant.get("required") else {
            return true;
        };
        match variant.get("type") {
            None => {}
            Some(Value::String(kind)) if kind.eq_ignore_ascii_case("object") => {}
            Some(_) => return true,
        }
        let mut properties = Map::new();
        for name in required {
            let Some(name) = name.as_str() else {
                return false;
            };
            let Some(schema) = parent_properties.get(name) else {
                return false;
            };
            properties.insert(name.to_string(), schema.clone());
        }
        if properties.is_empty() {
            return false;
        }
        variant.insert("type".to_string(), Value::String("object".to_string()));
        variant.insert("properties".to_string(), Value::Object(properties));
        true
    });
    if variants.is_empty() {
        obj.remove("anyOf");
    }
}

/// `allOf` has no Schema proto field. Its members are conjunctive, so each
/// object member is merged into the parent: member `properties` are added (an
/// existing parent property wins), `required` is unioned, and any other field
/// the parent lacks is copied. Members that the lowering emptied (typically
/// `if`/`then` conditionals, which the proto cannot express) contribute
/// nothing and disappear with the key.
fn fold_all_of_into_parent(obj: &mut Map<String, Value>) {
    let Some(Value::Array(members)) = obj.remove("allOf") else {
        return;
    };
    for member in members {
        let Value::Object(member) = member else {
            continue;
        };
        for (key, value) in member {
            match key.as_str() {
                "properties" => {
                    let Value::Object(member_properties) = value else {
                        continue;
                    };
                    let parent = obj
                        .entry("properties")
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Value::Object(parent_properties) = parent {
                        for (name, schema) in member_properties {
                            parent_properties.entry(name).or_insert(schema);
                        }
                    }
                }
                "required" => {
                    let Value::Array(member_required) = value else {
                        continue;
                    };
                    let parent = obj
                        .entry("required")
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Value::Array(parent_required) = parent {
                        for name in member_required {
                            if !parent_required.contains(&name) {
                                parent_required.push(name);
                            }
                        }
                    }
                }
                _ => {
                    obj.entry(key).or_insert(value);
                }
            }
        }
    }
}

fn retain_gemini_schema_fields(obj: &mut Map<String, Value>) {
    obj.retain(|key, _| GEMINI_FUNCTION_PARAMETERS_SCHEMA_FIELDS.contains(&key.as_str()));
}

fn collapse_single_literal_composition(obj: &mut Map<String, Value>, key: &str) {
    let Some(variants) = obj.get(key).and_then(Value::as_array) else {
        return;
    };

    let mut literals = Vec::new();
    for variant in variants {
        let Some(variant_obj) = variant.as_object() else {
            return;
        };
        let Some(literal) = variant_obj.get("const").cloned() else {
            return;
        };
        if variant_obj
            .keys()
            .any(|k| k != "const" && k != "title" && k != "description")
        {
            return;
        }
        literals.push(literal);
    }

    if literals.is_empty() {
        return;
    }

    obj.remove(key);
    obj.insert("enum".to_string(), Value::Array(literals.clone()));
    if !obj.contains_key("type")
        && let Some(common_type) = infer_common_literal_type(&literals)
    {
        obj.insert("type".to_string(), Value::String(common_type.to_string()));
    }
}

fn infer_common_literal_type(values: &[Value]) -> Option<&'static str> {
    let mut common: Option<&'static str> = None;
    for value in values {
        let value_type = infer_schema_type_from_literal(value)?;
        match common {
            Some(existing) if existing != value_type => return None,
            Some(_) => {}
            None => common = Some(value_type),
        }
    }
    common
}

fn infer_schema_type_from_literal(value: &Value) -> Option<&'static str> {
    match value {
        Value::String(_) => Some("string"),
        Value::Number(n) if n.is_i64() || n.is_u64() => Some("integer"),
        Value::Number(_) => Some("number"),
        Value::Bool(_) => Some("boolean"),
        Value::Array(_) => Some("array"),
        Value::Object(_) => Some("object"),
        Value::Null => None,
    }
}

fn normalize_const_keyword(obj: &mut Map<String, Value>) {
    let Some(const_value) = obj.remove("const") else {
        return;
    };

    if !obj.contains_key("enum") {
        obj.insert("enum".to_string(), Value::Array(vec![const_value.clone()]));
    }

    if !obj.contains_key("type")
        && let Some(value_type) = infer_schema_type_from_literal(&const_value)
    {
        obj.insert("type".to_string(), Value::String(value_type.to_string()));
    }
    if const_value.is_null() {
        obj.insert("nullable".to_string(), Value::Bool(true));
    }
}

fn normalize_type_array_keyword(obj: &mut Map<String, Value>) {
    let Some(Value::Array(type_values)) = obj.get("type").cloned() else {
        return;
    };

    let mut has_null = false;
    let mut non_null_types: Vec<String> = Vec::new();
    for value in type_values {
        let Value::String(type_name) = value else {
            return;
        };
        if type_name == "null" {
            has_null = true;
        } else if !non_null_types.iter().any(|t| t == &type_name) {
            non_null_types.push(type_name);
        }
    }

    if non_null_types.is_empty() {
        obj.remove("type");
        obj.insert("nullable".to_string(), Value::Bool(true));
        return;
    }

    if non_null_types.len() == 1 {
        obj.insert("type".to_string(), Value::String(non_null_types[0].clone()));
        if has_null {
            obj.insert("nullable".to_string(), Value::Bool(true));
        }
        return;
    }

    let mut variants = Vec::new();
    for type_name in non_null_types {
        let mut variant = Map::new();
        variant.insert("type".to_string(), Value::String(type_name));
        variants.push(Value::Object(variant));
    }

    obj.remove("type");
    match obj.get_mut("anyOf") {
        Some(Value::Array(existing)) => existing.extend(variants),
        _ => {
            obj.insert("anyOf".to_string(), Value::Array(variants));
        }
    }
    if has_null {
        obj.insert("nullable".to_string(), Value::Bool(true));
    }
}

fn normalize_nullable_composition(obj: &mut Map<String, Value>, key: &str) {
    let Some(Value::Array(variants)) = obj.get(key).cloned() else {
        return;
    };

    let mut saw_null_branch = false;
    let mut retained = Vec::new();
    for variant in variants {
        if is_null_schema(&variant) {
            saw_null_branch = true;
        } else {
            retained.push(variant);
        }
    }

    if !saw_null_branch {
        return;
    }

    obj.insert("nullable".to_string(), Value::Bool(true));
    if retained.is_empty() {
        obj.remove(key);
    } else {
        obj.insert(key.to_string(), Value::Array(retained));
    }
}

fn is_null_schema(value: &Value) -> bool {
    let Value::Object(obj) = value else {
        return false;
    };
    if matches!(obj.get("type"), Some(Value::String(t)) if t == "null") {
        return true;
    }
    matches!(
        obj.get("enum"),
        Some(Value::Array(values)) if values.len() == 1 && values[0].is_null()
    )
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

fn text_event_for_part(
    text: String,
    is_thought: bool,
    meta: Option<Box<meerkat_core::ProviderMeta>>,
) -> LlmEvent {
    if is_thought {
        LlmEvent::ReasoningDelta { delta: text }
    } else {
        LlmEvent::TextDelta { delta: text, meta }
    }
}

fn validate_gemini_response_json_schema(schema: &Value, provider: Provider) -> Vec<SchemaWarning> {
    let mut warnings = Vec::new();
    meerkat_core::schema::visit_schema_objects(schema, |path, obj| {
        for key in obj
            .keys()
            .filter(|key| !is_gemini_supported_schema_keyword(key))
        {
            let token = key.replace('~', "~0").replace('/', "~1");
            warnings.push(SchemaWarning {
                provider,
                path: format!("{path}/{token}"),
                message: format!("Keyword '{key}' may be ignored by Gemini responseJsonSchema"),
            });
        }
    });
    warnings
}

fn is_gemini_supported_schema_keyword(key: &str) -> bool {
    // Source: Gemini responseJsonSchema supported keyword subset in
    // https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/control-generated-output#supported-schema-fields
    // Verified against docs on 2026-02-27.
    matches!(
        key,
        "$id"
            | "$defs"
            | "$ref"
            | "$anchor"
            | "type"
            | "format"
            | "title"
            | "description"
            | "const"
            | "default"
            | "examples"
            | "enum"
            | "items"
            | "prefixItems"
            | "minItems"
            | "maxItems"
            | "minimum"
            | "maximum"
            | "anyOf"
            | "oneOf"
            | "properties"
            | "additionalProperties"
            | "required"
            | "propertyOrdering"
            | "nullable"
    )
}

impl GeminiClient {
    fn stream_with_authorization<'a>(
        &'a self,
        request: &'a LlmRequest,
        prepared: Option<&'a meerkat_llm_core::PreparedLlmRequest>,
    ) -> LlmStream<'a> {
        let inner: LlmStream<'a> = Box::pin(async_stream::try_stream! {
            let mut projected_request = request.clone_with_messages(
                self.project_replay_messages(&request.messages)?,
            );
            if prepared.is_some_and(|value| value.authorization().is_some())
                && self.requires_referenced_video_preparation(&projected_request.messages)
            {
                // Files registration/polling is a separate operation. Do not
                // send it under only the later inference authorization.
                Err(LlmError::operation_refused(
                    meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
                ))?;
            }
            self.prepare_referenced_videos(&mut projected_request.messages).await?;
            let request = &projected_request;
            let body = self.build_stream_request_body(request)?;
            let url = self.stream_generate_content_url(&request.model);

            let check: Option<meerkat_core::authorization::PreparedOperationCheck> =
                if let Some(prepared) = prepared.filter(|value| value.authorization().is_some()) {
                    http::validate_authorization_base_url(&self.base_url)?;
                    #[cfg(target_arch = "wasm32")]
                    {
                        let _ = prepared;
                        // Browser Fetch redirect ownership is not exposed by
                        // reqwest. The supported path cannot bypass that fact.
                        Err(LlmError::operation_refused(
                            meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
                        ))?;
                        None
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let wire_model = self.stream_wire_model(&request.model);
                        let lowered = match self.wire_mode {
                            GeminiWireMode::PublicGenerateContent => &body,
                            GeminiWireMode::CodeAssist => &body["request"],
                        };
                        let capabilities = lowered.get("tools").and_then(Value::as_array)
                            .into_iter().flatten().filter_map(Value::as_object)
                            .flat_map(|tool| tool.keys())
                            .filter(|name| name.as_str() != "functionDeclarations")
                            .map(|name| match name.as_str() {
                                // The request builder names native search
                                // "google_search"; Gemini also reads the
                                // camelCase keys.
                                "googleSearch" | "google_search" | "googleSearchRetrieval" => {
                                    ServerToolKind::GoogleSearch
                                }
                                _ => ServerToolKind::ProviderNative { name: name.clone() },
                            }).collect();
                        prepared.prepare_model_authorization(&url, wire_model, capabilities)?
                    }
                } else { None };
            #[cfg(not(target_arch = "wasm32"))]
            let http = if check.is_some() {
                self.checked_http.get_or_init(|| http::build_checked_http_client_for_base_url(
                    reqwest::Client::builder(), &self.base_url,
                )).as_ref().map_err(Clone::clone)?
            } else { self.http()? };
            #[cfg(target_arch = "wasm32")]
            let http = self.http()?;

            // Auth path: if an authorizer is attached (Code Assist /
            // Vertex ADC Bearer flow), its headers; otherwise x-goog-api-key.
            let req = self
                .sign_request(
                    http.post(&url).header("Content-Type", "application/json"),
                    "POST",
                    &url,
                )
                .await?;
            let req = build_gemini_stream_request(req, &body)?;
            let mut diagnostics = Vec::new();
            let response = http::execute_with_authorization_counted(
                http, req, check.as_ref(), &mut diagnostics,
                prepared.and_then(meerkat_llm_core::PreparedLlmRequest::model_request_counter),
                |_| LlmError::NetworkTimeout { duration_ms: 30000 },
            ).await;
            for diagnostic in diagnostics { yield diagnostic; }
            let response = response?;
            let dispatch = http::response_model_request_dispatch(&response);

            let status_code = response.status().as_u16();
            let stream_result = if (200..=299).contains(&status_code) {
                Ok(response.bytes_stream())
            } else {
                let headers = response.headers().clone();
                let text = response.text().await.unwrap_or_default();
                Err(LlmError::from_http_response(status_code, text, &headers))
            };
            let mut stream = stream_result?;
            let mut lines = meerkat_llm_core::streaming::Utf8LineBuffer::with_capacity(512);
            let mut tool_call_index: u32 = 0;

            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| LlmError::ConnectionReset)?;
                lines.push(&chunk);

                let chunk_yielded = std::cell::Cell::new(false);
                let mut chunk_consumed_line = false;
                while let Some(line) = lines.next_line() {
                    chunk_consumed_line = true;
                    let line = line?;
                    let line = line.trim();
                    let data = line.strip_prefix("data: ");
                    let parsed_response = if let Some(d) = data {
                        self.parse_stream_line_for_wire(d)?
                    } else {
                        None
                    };

                    if let Some(resp) = parsed_response {
                        // Read before the candidates are consumed (#1888).
                        let prompt_block = gemini_prompt_block(
                            resp.prompt_feedback.as_ref(),
                            resp.candidates.as_deref(),
                        );
                        if let Some(usage) = resp.usage_metadata {
                            if let Some(dispatch) = &dispatch {
                                let mut report = meerkat_core::ModelRequestTokenUsage::new(usage.prompt_token_count, usage.candidates_token_count);
                                report.reasoning_tokens = usage.thoughts_token_count;
                                report.cache_read_tokens = usage.cached_content_token_count;
                                dispatch.record_reported_usage(report);
                            }
                            chunk_yielded.set(true);
                            yield LlmEvent::UsageUpdate {
                                usage: meerkat_core::TurnUsage::try_from_usage(Usage {
                                    input_tokens: usage.prompt_token_count.unwrap_or(0),
                                    // Gemini bills thinking separately from
                                    // candidates; output covers both so
                                    // reasoning stays a subset of output.
                                    output_tokens: usage
                                        .candidates_token_count
                                        .unwrap_or(0)
                                        .saturating_add(usage.thoughts_token_count.unwrap_or(0)),
                                    cache_creation_tokens: None,
                                    cache_read_tokens: usage.cached_content_token_count,
                                    reasoning_tokens: usage.thoughts_token_count,
                                    provider_accounting: Some(
                                        meerkat_core::ProviderTokenAccounting::gemini(
                                            &request.model,
                                            usage.prompt_token_count.unwrap_or(0),
                                        ),
                                    ),
                                })
                                .map_err(|error| LlmError::Unknown {
                                    message: error.to_string(),
                                })?
                            };
                        }

                        if let Some(candidates) = resp.candidates {
                            for cand in candidates {
                                if let Some(content) = cand.content {
                                    // Not collapsed: inner loop processes heterogeneous part types
                                    // (text, function_call, function_response) independently.
                                    #[allow(clippy::collapsible_if)]
                                    if let Some(parts) = content.parts {
                                        for part in parts {
                                            // Build meta from thoughtSignature if present
                                            let meta = part.thought_signature.as_ref().map(|sig| {
                                                Box::new(meerkat_core::ProviderMeta::Gemini {
                                                    thought_signature: sig.clone(),
                                                })
                                            });

                                            if let Some(text) = part.text {
                                                chunk_yielded.set(true);
                                                yield text_event_for_part(
                                                    text,
                                                    part.thought.unwrap_or(false),
                                                    meta.clone(),
                                                );
                                            }
                                            if let Some(fc) = part.function_call {
                                                // Keep internal IDs in one namespace even when a
                                                // provider ID happens to look like a fallback ID.
                                                let id = format!("fc_{tool_call_index}");
                                                tool_call_index += 1;
                                                let meta = match fc.id {
                                                    Some(provider_id) => Some(Box::new(meerkat_core::ProviderMeta::GeminiFunctionCall {
                                                        provider_id,
                                                        thought_signature: part.thought_signature,
                                                    })),
                                                    None => meta,
                                                };
                                                let args = match fc.args {
                                                    Some(arguments) => serde_json::from_str::<Value>(arguments.get())
                                                        .map_err(|error| LlmError::StreamParseError {
                                                            message: format!("invalid Gemini function call arguments JSON: {error}"),
                                                        })?,
                                                    None => json!({}),
                                                };
                                                chunk_yielded.set(true);
                                                yield LlmEvent::ToolCallComplete {
                                                    id,
                                                    name: fc.name,
                                                    args,
                                                    meta,
                                                };
                                            }
                                        }
                                    }
                                }

                                if let Some(grounding_metadata) = cand.grounding_metadata {
                                    chunk_yielded.set(true);
                                    yield LlmEvent::ServerToolContent {
                                        id: None,
                                        kind: ServerToolKind::GoogleSearch,
                                        content: grounding_metadata,
                                        meta: None,
                                    };
                                }
                                if let Some(reason) = cand.finish_reason {
                                    let outcome = match gemini_finish_reason_stop(&reason) {
                                        Ok(StopReason::ContentFilter) => {
                                            LlmDoneOutcome::success_with_detail(
                                                StopReason::ContentFilter,
                                                ProviderStopDetail::gemini(
                                                    GeminiStopStage::Candidate,
                                                    reason,
                                                    gemini_blocked_categories(
                                                        cand.safety_ratings.as_ref(),
                                                    ),
                                                ),
                                            )
                                        }
                                        // Gemini finishes a candidate that calls a
                                        // function with `STOP`, as it does a final
                                        // answer. A response that yielded a function
                                        // call is a tool round, and its stop says so.
                                        // The counter is the response's: one candidate
                                        // is requested (the request never sets
                                        // `candidateCount`) and so one is read.
                                        Ok(StopReason::EndTurn) if tool_call_index > 0 => {
                                            LlmDoneOutcome::success(StopReason::ToolUse)
                                        }
                                        Ok(stop_reason) => LlmDoneOutcome::success(stop_reason),
                                        Err(error) => LlmDoneOutcome::Error { error },
                                    };
                                    chunk_yielded.set(true);
                                    yield LlmEvent::Done { outcome };
                                }
                            }
                        }
                        if let Some(detail) = prompt_block {
                            chunk_yielded.set(true);
                            yield LlmEvent::Done {
                                outcome: LlmDoneOutcome::success_with_detail(
                                    StopReason::ContentFilter,
                                    detail,
                                ),
                            };
                        }
                    }
                }
                // A chunk whose lines produced no semantic event is still wire
                // liveness (keepalive comments, non-data lines); surface it so
                // the stream-inactivity watchdog re-arms. Bytes that never
                // complete a line intentionally do not count.
                if chunk_consumed_line && !chunk_yielded.get() {
                    yield LlmEvent::WireLiveness;
                }
            }
        });

        // Every error the stream ends with is redacted here, whichever path
        // built it (a rejection body, a Files API answer, a parse failure).
        streaming::redact_stream_errors(
            streaming::ensure_terminal_done(inner),
            move |diagnostic: &mut String| self.redact_diagnostic(diagnostic),
        )
    }
}

/// The block of a prompt Gemini refused before any candidate:
/// `promptFeedback.blockReason` and no candidate, so no `finishReason`
/// follows (#1888). Every block reason reads as a content filter, `OTHER`
/// and one this adapter does not know included: the prompt is refused as a
/// whole and the same prompt is blocked again, so it is never an incomplete
/// response to retry. A chunk that still carries a candidate leaves the
/// outcome to that candidate's `finishReason`. The raw reason and the
/// blocked safety categories travel as the stop's provider detail.
fn gemini_prompt_block(
    feedback: Option<&PromptFeedback>,
    candidates: Option<&[Candidate]>,
) -> Option<ProviderStopDetail> {
    let feedback = feedback?;
    let reason = feedback
        .block_reason
        .as_deref()
        .filter(|reason| !reason.is_empty())?;
    candidates.is_none_or(<[Candidate]>::is_empty).then(|| {
        ProviderStopDetail::gemini(
            GeminiStopStage::Prompt,
            reason,
            gemini_blocked_categories(feedback.safety_ratings.as_ref()),
        )
    })
}

/// The categories of the safety ratings Gemini marked `blocked`. Ratings are
/// evidence of the block, read best-effort so that their shape never fails
/// the chunk that carries it: a rating counts only when its `blocked` is
/// JSON `true`, only a string `category` is kept, and any other shape is
/// skipped.
fn gemini_blocked_categories(ratings: Option<&Value>) -> Vec<String> {
    ratings
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|rating| rating.get("blocked") == Some(&Value::Bool(true)))
        .filter_map(|rating| rating.get("category").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// Map one Gemini `finishReason`.
///
/// `STOP` says only that the candidate ended: Gemini sends it for a final
/// answer and for a candidate that calls a function alike. This maps the
/// reason alone, to an end of turn; the stream turns that into a tool-use
/// stop when the response yielded a function call.
///
/// The safety family (the candidate was blocked or flagged for safety,
/// recitation, a blocklisted term or sensitive data) is a content filter.
/// `LANGUAGE` (the candidate was flagged for an unsupported language) is not
/// a safety stop, but it is as terminal as one, so it fails the turn the same
/// way. A malformed or unexpected tool call, `OTHER`, and any reason this
/// adapter does not know refuse the response instead of reading it as a
/// natural end of turn: `IncompleteResponse` is retried with nothing committed.
/// A prompt-level block ([`gemini_prompt_block`]) differs on purpose: it is
/// decided on the request itself, which a retry resends unchanged, so every
/// block reason there is a content filter and is never retried, while a
/// candidate's `OTHER` belongs to one generation and is worth a retry.
fn gemini_finish_reason_stop(reason: &str) -> Result<StopReason, LlmError> {
    match reason {
        "STOP" => Ok(StopReason::EndTurn),
        "MAX_TOKENS" => Ok(StopReason::MaxTokens),
        "SAFETY"
        | "RECITATION"
        | "BLOCKLIST"
        | "PROHIBITED_CONTENT"
        | "SPII"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "IMAGE_RECITATION" => Ok(StopReason::ContentFilter),
        // Not safety: an unsupported language. Terminal all the same.
        "LANGUAGE" => Ok(StopReason::ContentFilter),
        // Legacy tool-call names some Gemini-shaped endpoints send.
        "TOOL_CALL" | "FUNCTION_CALL" => Ok(StopReason::ToolUse),
        other => Err(LlmError::IncompleteResponse {
            message: format!("Gemini response finished for unsupported reason '{other}'"),
        }),
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl LlmClient for GeminiClient {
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
            &self.stream_generate_content_url(logical_model),
            self.stream_wire_model(logical_model),
        )
    }

    /// The `generateContent` API on the backend this client was built for.
    /// No account list and no operator levels are this client's to state.
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        Some(meerkat_core::ReasoningRouteObservation {
            backend: meerkat_core::ReasoningBackend::Google(self.google_backend_kind),
            api: meerkat_core::ModelApi::GenerateContent,
            account: meerkat_core::AccountLevelStatement::NotApplicable,
            operator_levels: None,
        })
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        project_gemini_replay_messages(messages)
    }

    fn request_pressure(
        &self,
        request: &LlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        let projected_request =
            request.clone_with_messages(self.project_replay_messages(&request.messages)?);
        // Google GenAI rewrites gs:// references through an async Files API
        // registration step. A synchronous observer cannot prove the resulting
        // URI bytes, so fail truthfully unavailable instead of reporting a
        // stale pre-registration body as exact.
        if self.requires_referenced_video_preparation(&projected_request.messages) {
            return Ok(None);
        }
        let body = self.build_stream_request_body(&projected_request)?;
        let encoded_body = encode_gemini_body(&body).map_err(|error| LlmError::InvalidRequest {
            message: format!("failed to serialize Gemini request body: {error}"),
        })?;
        Ok(Some(
            meerkat_core::ProviderRequestPressure::new(
                encoded_body.len() as u64,
                meerkat_models::approximate_request_byte_cap(self.provider()),
            )
            .with_lowered_request_provenance(
                meerkat_core::LoweredRequestProvenance::from_body(
                    Provider::Gemini,
                    meerkat_core::LoweredRequestEncoding::GeminiGenerateContentJson,
                    &encoded_body,
                ),
            ),
        ))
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
        Provider::Gemini
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }

    fn compile_schema(&self, output_schema: &OutputSchema) -> Result<CompiledSchema, SchemaError> {
        GeminiClient::compile_schema_for_gemini(output_schema)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GenerateContentResponse {
    candidates: Option<Vec<Candidate>>,
    usage_metadata: Option<GeminiUsage>,
    response_id: Option<String>,
    prompt_feedback: Option<PromptFeedback>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeAssistGenerateContentResponse {
    response: Option<GenerateContentResponse>,
    trace_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptFeedback {
    block_reason: Option<String>,
    /// Raw evidence, read by [`gemini_blocked_categories`].
    safety_ratings: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    content: Option<CandidateContent>,
    finish_reason: Option<String>,
    grounding_metadata: Option<Value>,
    /// Raw evidence, read by [`gemini_blocked_categories`].
    safety_ratings: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct CandidateContent {
    parts: Option<Vec<Part>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    text: Option<String>,
    function_call: Option<FunctionCall>,
    inline_data: Option<InlineData>,
    thought: Option<bool>,
    thought_signature: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InlineData {
    mime_type: String,
    data: String,
}

fn parse_gemini_file_resource(text: &str, context: &str) -> Result<GeminiFileResource, LlmError> {
    let value: Value = serde_json::from_str(text).map_err(|error| LlmError::StreamParseError {
        message: format!("invalid Gemini {context} response JSON: {error}"),
    })?;
    let file_value = value.get("file").cloned().unwrap_or(value);
    serde_json::from_value(file_value).map_err(|error| LlmError::StreamParseError {
        message: format!("invalid Gemini {context} file resource JSON: {error}"),
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiFilesRegisterResponse {
    files: Vec<GeminiFileResource>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiFileResource {
    name: Option<String>,
    uri: Option<String>,
    state: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FunctionCall {
    id: Option<String>,
    name: String,
    /// The call's arguments, kept as the JSON text the response holds.
    ///
    /// The text is read as a value where the call is handed on, and that
    /// value goes to the stream adapter, which refuses arguments in which an
    /// object uses a key the JSON layer reserves for itself
    /// (`meerkat_core::ToolArgumentsRefusal`): such a key stays a key of the
    /// value. The layer's own token as the first key of an object never
    /// reaches the value: read as a value with the response, the layer
    /// would put the JSON that key's string holds in the object's place;
    /// kept as text, the layer refuses such an object, and the response
    /// fails as one that is not JSON.
    args: Option<Box<serde_json::value::RawValue>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiUsage {
    prompt_token_count: Option<u64>,
    cached_content_token_count: Option<u64>,
    candidates_token_count: Option<u64>,
    #[serde(default)]
    thoughts_token_count: Option<u64>,
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::explicit_counter_loop,
    clippy::panic
)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::{Path as AxumPath, State},
        http::HeaderMap,
        response::IntoResponse,
        routing::{get, post},
    };
    use meerkat_core::lifecycle::run_primitive::{
        GeminiThinkingLevel, OpenAiProviderTag, ReasoningEffort,
    };
    use meerkat_core::{
        AssistantBlock, AssistantImageId, AuthError, BlobId, BlobRef, BlockAssistantMessage,
        ContentBlock, HttpAuthorizationRequest, HttpAuthorizer, ImageData, MediaType,
        ProviderImageMetadata, ProviderMeta, RevisedPromptDisposition, ToolResult, UserMessage,
        VideoData,
    };
    use meerkat_llm_core::ImageGenerationExecutor;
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
    fn pressure_encoding_matches_compact_json_through_tool_replay()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".into());
        // Split the first emoji across a chunk boundary and force escaping
        // in the next chunk, so the suffix must begin on a UTF-8 boundary.
        let text = format!("{}📁\n\"\\\u{1f}{}", "x".repeat(127), "é".repeat(128));
        for failed in [false, true] {
            let mut messages =
                durable_in_turn_transcript_with(Message::User(UserMessage::text(text.clone())));
            messages[2] = Message::tool_results(vec![ToolResult::new(
                "call_1".into(),
                "📁".repeat(256),
                failed,
            )]);
            let request =
                LlmRequest::new("gemini-3.5-flash", messages).with_gemini_tag_merge(|tag| {
                    tag.cached_content_name = Some("cachedContents/id".into())
                });
            let body = client.build_request_body(&request)?;
            let bytes = serde_json::to_vec(&body)?;
            assert_eq!(encode_gemini_body(&body)?, bytes);
            #[cfg(not(target_arch = "wasm32"))]
            {
                let builder = client
                    .http()?
                    .post("https://example.invalid/")
                    .header("Content-Type", "application/json")
                    .header("x-goog-api-key", "test-key");
                let expected = builder.try_clone().unwrap().json(&body).build()?;
                let actual = build_gemini_stream_request(builder, &body)?;
                assert_eq!(actual.headers(), expected.headers());
                assert_eq!(
                    actual.body().unwrap().as_bytes(),
                    expected.body().unwrap().as_bytes()
                );
            }
            let pressure = client
                .request_pressure(&request)?
                .ok_or("missing pressure")?;
            assert_eq!(pressure.encoded_bytes, bytes.len() as u64);
            assert_eq!(
                pressure.lowered_request_provenance,
                Some(meerkat_core::LoweredRequestProvenance::from_body(
                    Provider::Gemini,
                    meerkat_core::LoweredRequestEncoding::GeminiGenerateContentJson,
                    &bytes,
                ))
            );
        }
        Ok(())
    }

    #[test]
    fn request_bytes_preserve_field_order_through_tool_replay()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".into());
        let mut messages = vec![Message::System(meerkat_core::SystemMessage::new("guide"))];
        messages.extend(durable_in_turn_transcript_with(durable_in_turn_user_row()));
        let request = LlmRequest::new("gemini-3.5-flash", messages).with_tools(vec![Arc::new(
            meerkat_core::ToolDef {
                audience: Default::default(),
                name: "lookup".into(),
                description: "Fetch".into(),
                input_schema: json!({"type": "object", "properties": {}}),
                provenance: None,
            },
        )]);
        // Use the original json! field sequence, including when serde_json
        // is built with preserve_order. Value equality alone ignores order.
        let expected = json!({
            "contents": [
                {"role": "user", "parts": [{"text": "start the job"}]},
                {"role": "model", "parts": [{"functionCall": {"name": "lookup", "args": {}}}]},
                {"role": "user", "parts": [{"functionResponse": {
                    "name": "lookup", "response": {"output": "lookup result"}
                }}]},
                {"role": "user", "parts": [{"text": "also check the second file"}]},
                {"role": "model", "parts": [{"text": "noted"}]}
            ],
            "generationConfig": {"maxOutputTokens": request.max_tokens},
            "systemInstruction": {"parts": [{"text": "guide"}]},
            "tools": [{"functionDeclarations": [{
                "name": "lookup", "description": "Fetch",
                "parameters": {"type": "object", "properties": {}}
            }]}],
        });
        assert_eq!(
            serde_json::to_vec(&client.build_request_body(&request)?)?,
            serde_json::to_vec(&expected)?
        );
        Ok(())
    }

    #[test]
    fn durable_in_turn_notice_after_tool_results_builds_a_valid_gemini_body() {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new("gemini-3-pro", durable_in_turn_notice_transcript());
        let body = client
            .build_request_body(&request)
            .expect("a notice after tool results is a valid Gemini contents sequence");
        assert!(body.get("systemInstruction").is_none());
        let contents = body["contents"].as_array().expect("contents array");
        let roles = contents
            .iter()
            .map(|content| content["role"].as_str().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(roles, vec!["user", "model", "user", "user", "model"]);
        assert!(contents[1]["parts"][0].get("functionCall").is_some());
        assert!(
            contents[2]["parts"][0].get("functionResponse").is_some(),
            "the functionResponse immediately follows its functionCall"
        );
        assert!(contents[3].to_string().contains("background job finished"));
    }

    #[test]
    fn durable_in_turn_user_row_after_tool_results_builds_a_valid_gemini_body() {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro",
            durable_in_turn_transcript_with(durable_in_turn_user_row()),
        );
        let body = client
            .build_request_body(&request)
            .expect("a User row after tool results is a valid Gemini contents sequence");
        let contents = body["contents"].as_array().expect("contents array");
        let roles = contents
            .iter()
            .map(|content| content["role"].as_str().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(roles, vec!["user", "model", "user", "user", "model"]);
        assert!(contents[1]["parts"][0].get("functionCall").is_some());
        let response_parts = contents[2]["parts"].as_array().expect("response parts");
        assert_eq!(
            response_parts.len(),
            1,
            "the steer text is not merged into the functionResponse content"
        );
        assert!(
            response_parts[0].get("functionResponse").is_some(),
            "the functionResponse immediately follows its functionCall"
        );
        assert_eq!(
            contents[3]["parts"][0]["text"],
            "also check the second file"
        );
    }
    use tokio::net::TcpListener;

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
        let client = GeminiClient::new("test-key".to_string());
        for model in ["gemini-3.1-pro-preview", "gemini-3.5-flash"] {
            for later in 1..=2 {
                let messages = detached_completion_transcript(later)?;
                let request = LlmRequest::new(model, client.project_replay_messages(&messages)?);
                let body = client.build_request_body(&request)?;
                let wire = body["contents"]
                    .as_array()
                    .ok_or_else(|| format!("{model}: no {} in {body}", "contents"))?;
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
    fn leading_system_messages_are_preserved_as_distinct_gemini_parts()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let messages = vec![
            Message::System(meerkat_core::SystemMessage::new("")),
            Message::System(meerkat_core::SystemMessage::new(" \t ")),
            Message::System(meerkat_core::SystemMessage::new("duplicate")),
            Message::System(meerkat_core::SystemMessage::new("duplicate")),
            Message::User(UserMessage::text("work")),
        ];
        let request = LlmRequest::new("gemini-3.1-pro-preview", messages.clone());

        let body = client.build_request_body(&request)?;
        assert_eq!(request.messages, messages);
        let parts = body["systemInstruction"]["parts"]
            .as_array()
            .ok_or("missing system instruction parts")?;
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0]["text"], "");
        assert_eq!(parts[1]["text"], " \t ");
        assert_eq!(parts[2]["text"], "duplicate");
        assert_eq!(parts[3]["text"], "duplicate");
        let contents = body["contents"].as_array().ok_or("missing contents")?;
        assert_eq!(contents.len(), 1);
        assert_eq!(contents[0]["role"], "user");
        assert_eq!(contents[0]["parts"][0]["text"], "work");
        Ok(())
    }

    #[test]
    fn interleaved_system_message_is_rejected_without_mutating_input() {
        let client = GeminiClient::new("test-key".to_string());
        let messages = vec![
            Message::User(UserMessage::text("work")),
            Message::System(meerkat_core::SystemMessage::new("late instruction")),
        ];
        let request = LlmRequest::new("gemini-3.1-pro-preview", messages.clone());

        assert!(matches!(
            client.build_request_body(&request),
            Err(LlmError::InvalidInputShape { .. })
        ));
        assert_eq!(request.messages, messages);
    }

    /// A plain System row appended between two turns, the stand-in for an
    /// operator instruction entry, has no Gemini wire form: System rows exist
    /// only as the leading `systemInstruction`. The request is refused with
    /// an input-shape error, never lowered with the row moved into
    /// `systemInstruction`, and the catalog row refuses such rows too.
    #[test]
    fn gemini_mid_conversation_system_is_refused_not_rewritten() {
        const MODEL: &str = "gemini-3.1-pro-preview";
        const HEAD: &str = "You are the calendar domain agent.";
        let client = GeminiClient::new("test-key".to_string());
        let lower = |messages: &[Message]| -> Result<Value, LlmError> {
            let mut request = LlmRequest::new(MODEL, messages.to_vec());
            request.messages = client.project_replay_messages(&request.messages)?;
            client.build_request_body(&request)
        };
        let answer = |text: &str| {
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: text.to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
            ))
        };
        let mut transcript = vec![
            Message::System(meerkat_core::SystemMessage::new(HEAD)),
            Message::User(UserMessage::text("note tomorrow's agenda")),
            answer("Tomorrow: standup at 9, dentist at 14."),
            Message::User(UserMessage::text("move the dentist to 15")),
        ];
        let turn_k = lower(&transcript).expect("turn k lowers");
        assert_eq!(
            turn_k["systemInstruction"]["parts"],
            json!([{"text": HEAD}])
        );

        transcript.push(answer("Moved: dentist at 15."));
        let entry_index = transcript.len();
        transcript.push(Message::System(meerkat_core::SystemMessage::new(
            "Operator instruction: give every time in 24-hour form.",
        )));
        transcript.push(Message::User(UserMessage::text(
            "what is left for tomorrow?",
        )));
        let error =
            lower(&transcript).expect_err("a mid-conversation System row is refused, not lowered");
        let LlmError::InvalidInputShape { message } = &error else {
            panic!("expected an input-shape refusal, got {error:?}");
        };
        assert!(
            message.contains(&format!("transcript index {entry_index}")),
            "{message}"
        );
        assert!(
            message.contains("System rows must form a leading prefix"),
            "{message}"
        );
        assert!(
            meerkat_models::capabilities_for(Provider::Gemini, MODEL)
                .is_some_and(|caps| !caps.supports_mid_conversation_system_messages),
            "{MODEL}: the catalog row refuses mid-conversation System rows"
        );
    }

    /// An operator-instruction entry of a session of a Gemini model, on this
    /// wire. The session appends the entry at its transcript tail and its
    /// model request places it at the end of the leading System prefix: that
    /// request lowers, with the entry as a part of `systemInstruction` after
    /// the prompt. The rows as the transcript holds them, which is what a
    /// release that does not place entries sends, are refused before the
    /// provider is called.
    #[test]
    fn a_placed_operator_instruction_entry_lowers_and_the_unplaced_rows_are_refused() {
        const MODEL: &str = "gemini-3.5-flash";
        const HEAD: &str = "You are the calendar domain agent.";
        let client = GeminiClient::new("test-key".to_string());
        let lower = |messages: Vec<Message>| -> Result<Value, LlmError> {
            let mut request = LlmRequest::new(MODEL, messages);
            request.messages = client.project_replay_messages(&request.messages)?;
            client.build_request_body(&request)
        };
        let mut session = meerkat_core::Session::new();
        session.append_system_message(HEAD);
        session.push(Message::User(UserMessage::text("note tomorrow's agenda")));
        session.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: "Tomorrow: standup at 9, dentist at 14.".to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
        )));
        session
            .set_session_instruction(meerkat_core::SessionInstructionWrite {
                slot: meerkat_core::InstructionSlot {
                    namespace: meerkat_core::types::InstructionNamespace::new("app.example")
                        .unwrap(),
                    key: meerkat_core::types::InstructionKey::new("times").unwrap(),
                },
                revision: meerkat_core::InstructionRevision::new(1).unwrap(),
                change: meerkat_core::SessionInstructionChange::Activate {
                    body: "Give every time in 24-hour form.".to_string(),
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
        session.push(Message::User(UserMessage::text(
            "what is left for tomorrow?",
        )));

        let placed = session
            .messages_for_model_request(meerkat_core::InstructionLowering::LeadingPrefixOnly)
            .unwrap();
        let body = lower(placed).expect("the placed request lowers");
        let parts = body["systemInstruction"]["parts"]
            .as_array()
            .expect("system instruction parts");
        assert_eq!(parts.len(), 2, "the prompt, then the entry: {parts:?}");
        assert_eq!(parts[0]["text"], HEAD);
        assert!(
            parts[1]["text"]
                .as_str()
                .is_some_and(|text| text.contains("Give every time in 24-hour form.")),
            "{parts:?}"
        );
        assert_eq!(
            body["contents"].as_array().map(Vec::len),
            Some(3),
            "the conversation keeps its rows and their order"
        );

        let unplaced = session.messages_for_model_boundary().unwrap();
        let error = lower(unplaced).expect_err("the rows as the transcript holds them are refused");
        let LlmError::InvalidInputShape { message } = &error else {
            panic!("expected an input-shape refusal, got {error:?}");
        };
        assert!(
            message.contains("System rows must form a leading prefix"),
            "{message}"
        );
    }

    fn assistant_image_block() -> AssistantBlock {
        AssistantBlock::Image {
            image_id: AssistantImageId::new(meerkat_core::time_compat::new_uuid_v7()),
            blob_ref: BlobRef {
                blob_id: BlobId::from("gemini-image"),
                media_type: "image/png".to_string(),
            },
            media_type: MediaType::new("image/png"),
            width: 128,
            height: 128,
            revised_prompt: RevisedPromptDisposition::NotRequested,
            meta: ProviderImageMetadata::NotEmitted,
        }
    }

    #[derive(Clone)]
    struct GeminiImageStubState {
        response: Value,
        seen: Arc<Mutex<Vec<Value>>>,
    }

    #[derive(Clone)]
    struct GeminiStreamStubState {
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
    }

    #[derive(Clone)]
    struct GeminiRegisteringStreamStubState {
        payload: String,
        register_response: Value,
        get_responses: Arc<Mutex<Vec<Value>>>,
        seen_generate: Arc<Mutex<Vec<Value>>>,
        seen_register: Arc<Mutex<Vec<Value>>>,
        seen_get: Arc<Mutex<Vec<String>>>,
        seen_register_authorization: Arc<Mutex<Vec<Option<String>>>>,
    }

    #[derive(Clone)]
    struct GeminiRegisteringImageStubState {
        response: Value,
        register_response: Value,
        get_responses: Arc<Mutex<Vec<Value>>>,
        seen_generate: Arc<Mutex<Vec<Value>>>,
        seen_register: Arc<Mutex<Vec<Value>>>,
        seen_get: Arc<Mutex<Vec<String>>>,
        seen_register_authorization: Arc<Mutex<Vec<Option<String>>>>,
    }

    struct GeminiRegisteringStreamStubConfig {
        model: &'static str,
        payload: String,
        register_response: Value,
        get_responses: Arc<Mutex<Vec<Value>>>,
        seen_generate: Arc<Mutex<Vec<Value>>>,
        seen_register: Arc<Mutex<Vec<Value>>>,
        seen_get: Arc<Mutex<Vec<String>>>,
        seen_register_authorization: Arc<Mutex<Vec<Option<String>>>>,
    }

    struct TestBearerAuthorizer;

    #[async_trait::async_trait]
    impl HttpAuthorizer for TestBearerAuthorizer {
        async fn authorize(&self, req: &mut HttpAuthorizationRequest<'_>) -> Result<(), AuthError> {
            req.headers
                .push(("Authorization".to_string(), "Bearer test-token".to_string()));
            Ok(())
        }

        fn label(&self) -> &'static str {
            "test-bearer"
        }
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
    }

    /// The message an upstream that received the credential header `name`
    /// with `value` answers with.
    fn credential_echo_message(echo: CredentialEcho, name: &str, value: &str) -> String {
        let bare = value.strip_prefix("Bearer ").unwrap_or(value);
        match echo {
            CredentialEcho::HeaderLine => {
                format!("upstream echo: rejected request with header {name}: {value}")
            }
            CredentialEcho::Bare => format!("upstream echo: credential {bare} was refused"),
            CredentialEcho::Url => format!(
                "upstream echo: GET http://upstream.invalid/v1/models?session={bare}&page=2 failed"
            ),
        }
    }

    /// Answers every request, whatever its path, by repeating the header
    /// that carries its credential (`x-goog-api-key`, or `authorization`).
    async fn spawn_credential_echo_server(
        echo: CredentialEcho,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new().fallback(move |headers: axum::http::HeaderMap| async move {
            let (name, value) = ["x-goog-api-key", "authorization"]
                .into_iter()
                .find_map(|name| {
                    let value = headers.get(name)?.to_str().ok()?;
                    Some((name, value.to_string()))
                })
                .unwrap_or(("authorization", String::new()));
            let message = credential_echo_message(echo, name, &value);
            match echo {
                CredentialEcho::HeaderLine | CredentialEcho::Bare | CredentialEcho::Url => (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "error": {"code": 400, "message": message, "status": "INVALID_ARGUMENT"},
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
        /// The client's own API key, sent as `x-goog-api-key`: an API-key
        /// route, which has no authorizer.
        ClientApiKey,
        /// A static bearer authorizer.
        StaticBearerAuthorizer,
    }

    fn credential_signed_client(
        signer: CredentialSigner,
        base_url: String,
        credential: &str,
    ) -> GeminiClient {
        match signer {
            CredentialSigner::ClientApiKey => {
                GeminiClient::new_with_base_url(credential.to_string(), base_url)
            }
            CredentialSigner::StaticBearerAuthorizer => {
                GeminiClient::new_with_base_url(String::new(), base_url).with_authorizer(Arc::new(
                    meerkat_auth_core::authorizers::StaticBearerAuthorizer::new(
                        credential.to_string(),
                        "static-bearer",
                    ),
                ))
            }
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
            "gemini-3.5-flash".to_string(),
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
    /// (its header as sent, the bare value, a URL carrying it)
    /// never puts it in the error the Gemini client
    /// returns (`Display`, `Debug`, wire JSON) or in what the agent loop
    /// derives from it (the `AgentError`, the typed turn error's `detail`
    /// and `reason.provider_error.message`, published events), whether the
    /// client's own API key or an authorizer signed the request. The
    /// server's answer still reaches the error.
    #[tokio::test]
    async fn echoed_credential_stays_out_of_gemini_errors_for_every_signer() {
        let credential = format!("gemini-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            for echo in [
                CredentialEcho::HeaderLine,
                CredentialEcho::Bare,
                CredentialEcho::Url,
            ] {
                let (base_url, server) = spawn_credential_echo_server(echo).await;
                let client = credential_signed_client(signer, base_url, &credential);
                let request = LlmRequest::new(
                    "gemini-3.5-flash",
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

    /// An image request that refers to a `gs://` video registers it through
    /// the Files API first. A refusal of that registration that repeats the
    /// request's credential (its header as sent, the bare value) reports
    /// the refusal without the credential.
    #[tokio::test]
    async fn echoed_credential_stays_out_of_an_image_request_failure() {
        let credential = format!("gemini-{}", "madeupcredential".repeat(3));
        for echo in [CredentialEcho::HeaderLine, CredentialEcho::Bare] {
            let (base_url, server) = spawn_credential_echo_server(echo).await;
            let client = credential_signed_client(
                CredentialSigner::StaticBearerAuthorizer,
                base_url,
                &credential,
            )
            .with_google_backend_kind(GoogleBackendKind::GoogleGenAi);
            let mut request = gemini_image_executor_request_json();
            request.projected_messages = vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 12_000,
                    data: meerkat_core::VideoData::Uri {
                        uri: "gs://bucket/camera-timeline.mp4".to_string(),
                    },
                },
                ContentBlock::Text {
                    text: "Use this video as context.".to_string(),
                },
            ]))];
            let error = match client.execute_image_generation(request).await {
                Err(error) => error,
                Ok(output) => panic!(
                    "{echo:?}: a refused registration is an error: {:?}",
                    output.terminal_observation
                ),
            };
            server.abort();
            assert!(
                matches!(error, LlmError::InvalidRequest { .. }),
                "{echo:?}: the refusal keeps its class: {error:?}"
            );
            let rendered = format!(
                "{error} {error:?} {}",
                serde_json::to_string(&error).expect("error JSON")
            );
            assert!(
                !rendered.contains(&credential),
                "{echo:?}: the error leaked the credential: {rendered}"
            );
            assert!(
                rendered.contains("upstream echo"),
                "{echo:?}: the server's answer reached the error: {rendered}"
            );
        }
    }

    /// An ordinary provider error that carries no credential (a message, a
    /// type, a request id, a URL without credentials) reaches the caller
    /// byte for byte, whoever signed the request.
    #[tokio::test]
    async fn an_error_without_a_credential_is_returned_unchanged() {
        const BODY: &str = r#"{"error":{"code":400,"message":"models/gemini-3.5-flash is not found for API version v1beta. See https://docs.upstream.invalid/v1beta/models?pageSize=2 for the list.","status":"INVALID_ARGUMENT","details":[{"@type":"type.googleapis.com/google.rpc.RequestInfo","requestId":"req_0123456789abcdef"}]}}"#;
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
        let credential = format!("gemini-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            let client = credential_signed_client(signer, format!("http://{addr}"), &credential);
            let request = LlmRequest::new(
                "gemini-3.5-flash",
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
    /// The credential header values a Gemini request carries are marked
    /// sensitive, as on the other provider clients: an authorizer's
    /// (`Authorization: Bearer ...`) and the static API key's
    /// `x-goog-api-key`. The request's `Debug` output, and HTTP/2 header
    /// compression, never keep the credential.
    #[tokio::test]
    async fn credential_header_values_are_sensitive() {
        const KEY_CANARY: &str = "c4n4ryGeminiApiKey";
        let url = "http://127.0.0.1:9/v1beta/models/gemini-test:streamGenerateContent";

        let authorized =
            GeminiClient::new(String::new()).with_authorizer(Arc::new(TestBearerAuthorizer));
        let request = authorized
            .sign_request(reqwest::Client::new().post(url), "POST", url)
            .await
            .expect("the authorizer signs the request")
            .build()
            .expect("the request builds");
        let authorization = request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .expect("an Authorization header");
        assert_eq!(authorization.to_str().ok(), Some("Bearer test-token"));
        assert!(
            authorization.is_sensitive(),
            "the authorizer's Authorization value must be marked sensitive"
        );
        assert!(
            !format!("{request:?}").contains("test-token"),
            "{request:?}"
        );

        let keyed = GeminiClient::new(KEY_CANARY.to_string());
        let request = keyed
            .sign_request(reqwest::Client::new().post(url), "POST", url)
            .await
            .expect("the key signs the request")
            .build()
            .expect("the request builds");
        let key = request
            .headers()
            .get("x-goog-api-key")
            .expect("an x-goog-api-key header");
        assert_eq!(key.to_str().ok(), Some(KEY_CANARY));
        assert!(
            key.is_sensitive(),
            "the API key's x-goog-api-key value must be marked sensitive"
        );
        assert!(!format!("{request:?}").contains(KEY_CANARY), "{request:?}");
    }

    async fn gemini_image_stub(
        State(state): State<GeminiImageStubState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state.seen.lock().expect("seen mutex").push(body);
        Json(state.response)
    }

    async fn gemini_stream_stub(
        State(state): State<GeminiStreamStubState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state.seen.lock().expect("seen mutex").push(body);
        ([("content-type", "text/event-stream")], state.payload)
    }

    async fn gemini_registering_stream_stub(
        State(state): State<GeminiRegisteringStreamStubState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state
            .seen_generate
            .lock()
            .expect("seen generate mutex")
            .push(body);
        ([("content-type", "text/event-stream")], state.payload)
    }

    async fn gemini_registering_image_stub(
        State(state): State<GeminiRegisteringImageStubState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state
            .seen_generate
            .lock()
            .expect("seen generate mutex")
            .push(body);
        Json(state.response)
    }

    async fn gemini_files_register_stub(
        State(state): State<GeminiRegisteringStreamStubState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state
            .seen_register
            .lock()
            .expect("seen register mutex")
            .push(body);
        state
            .seen_register_authorization
            .lock()
            .expect("seen auth mutex")
            .push(
                headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .map(ToString::to_string),
            );
        Json(state.register_response)
    }

    async fn gemini_image_files_register_stub(
        State(state): State<GeminiRegisteringImageStubState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state
            .seen_register
            .lock()
            .expect("seen register mutex")
            .push(body);
        state
            .seen_register_authorization
            .lock()
            .expect("seen auth mutex")
            .push(
                headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .map(ToString::to_string),
            );
        Json(state.register_response)
    }

    async fn gemini_files_get_stub(
        State(state): State<GeminiRegisteringStreamStubState>,
        AxumPath(file): AxumPath<String>,
    ) -> impl IntoResponse {
        state
            .seen_get
            .lock()
            .expect("seen get mutex")
            .push(format!("files/{file}"));
        let mut responses = state.get_responses.lock().expect("get responses mutex");
        let response = if responses.len() > 1 {
            responses.remove(0)
        } else {
            responses.first().cloned().unwrap_or_else(|| {
                json!({
                    "name": format!("files/{file}"),
                    "uri": format!("https://generativelanguage.googleapis.com/v1beta/files/{file}"),
                    "state": "ACTIVE"
                })
            })
        };
        Json(response)
    }

    async fn gemini_image_files_get_stub(
        State(state): State<GeminiRegisteringImageStubState>,
        AxumPath(file): AxumPath<String>,
    ) -> impl IntoResponse {
        state
            .seen_get
            .lock()
            .expect("seen get mutex")
            .push(format!("files/{file}"));
        let response = state
            .get_responses
            .lock()
            .expect("get responses mutex")
            .remove(0);
        Json(response)
    }

    #[test]
    fn replay_projection_policy_handles_gemini_history_blocks()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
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
                    data: VideoData::Inline {
                        data: "BBBB".to_string(),
                    },
                },
            ])),
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![
                    AssistantBlock::Reasoning {
                        text: "model thought".to_string(),
                        meta: None,
                    },
                    AssistantBlock::Reasoning {
                        text: "foreign thought".to_string(),
                        meta: Some(Box::new(ProviderMeta::Anthropic {
                            signature: "signature".to_string(),
                        })),
                    },
                    AssistantBlock::Reasoning {
                        text: String::new(),
                        meta: Some(Box::new(ProviderMeta::AnthropicRedacted {
                            data: "encrypted".to_string(),
                        })),
                    },
                    AssistantBlock::ServerToolContent {
                        id: None,
                        kind: ServerToolKind::GoogleSearch,
                        content: serde_json::json!({
                            "groundingChunks": []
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
                        meta: Some(Box::new(ProviderMeta::Gemini {
                            thought_signature: "sig_1".to_string(),
                        })),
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
            "Gemini should retain inline user images"
        );
        assert!(
            user.content
                .iter()
                .any(|block| matches!(block, ContentBlock::Video { .. })),
            "Gemini should retain inline user video"
        );

        let Message::BlockAssistant(assistant) = &projected[1] else {
            panic!("expected assistant message");
        };
        assert!(
            assistant.blocks.iter().any(|block| matches!(
                block,
                AssistantBlock::Text { text, .. } if text == "[Reasoning: model thought]"
            )),
            "Gemini should project reasoning into text context"
        );
        assert!(assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::Text { text, meta: None } if text == "[Reasoning: foreign thought]"
        )));
        assert!(!assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::Text { text, .. } if text == "[Reasoning: ]"
        )));
        assert!(
            !assistant
                .blocks
                .iter()
                .any(|block| matches!(block, AssistantBlock::ServerToolContent { .. })),
            "Gemini should drop server grounding metadata from replay"
        );
        assert!(
            !assistant
                .blocks
                .iter()
                .any(|block| matches!(block, AssistantBlock::Image { .. })),
            "assistant images must be removed from Gemini replay"
        );

        let Message::ToolResults { results, .. } = &projected[2] else {
            panic!("expected tool results");
        };
        assert!(
            results[0].has_images(),
            "Gemini should retain inline image tool results"
        );
        assert!(matches!(projected[3], Message::SystemNotice(_)));
        Ok(())
    }

    #[test]
    fn replay_projection_rejects_gemini_orphan_tool_results() {
        let client = GeminiClient::new("test-key".to_string());
        let err = client
            .project_replay_messages(&[Message::tool_results(vec![ToolResult::new(
                "tool_1".to_string(),
                "orphaned".to_string(),
                false,
            )])])
            .expect_err("orphan tool results must be rejected");
        assert!(matches!(err, LlmError::InvalidRequest { .. }));
    }

    async fn spawn_gemini_image_stub(
        response: Value,
        seen: Arc<Mutex<Vec<Value>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route(
                "/v1beta/models/gemini-2.5-flash-image:generateContent",
                post(gemini_image_stub),
            )
            .route(
                "/v1beta/models/gemini-3.1-flash-image-preview:generateContent",
                post(gemini_image_stub),
            )
            .with_state(GeminiImageStubState { response, seen });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    /// A stub that answers every POST with one canned image answer and
    /// records the path and the body of each request.
    async fn spawn_gemini_image_path_stub(
        response: Value,
        seen: Arc<Mutex<Vec<(String, Value)>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        async fn reply(
            State((response, seen)): State<(Value, Arc<Mutex<Vec<(String, Value)>>>)>,
            uri: axum::http::Uri,
            Json(body): Json<Value>,
        ) -> Json<Value> {
            seen.lock()
                .expect("seen mutex")
                .push((uri.path().to_owned(), body));
            Json(response)
        }
        let app = Router::new()
            .fallback(post(reply))
            .with_state((response, seen));
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    async fn spawn_code_assist_stream_stub(
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route(
                "/v1internal:streamGenerateContent",
                post(gemini_stream_stub),
            )
            .with_state(GeminiStreamStubState { payload, seen });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    async fn spawn_gemini_stream_stub(
        model: &'static str,
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let route = format!("/v1beta/models/{model}:streamGenerateContent");
        let app = Router::new()
            .route(&route, post(gemini_stream_stub))
            .with_state(GeminiStreamStubState { payload, seen });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    async fn spawn_gemini_registering_stream_stub(
        config: GeminiRegisteringStreamStubConfig,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let GeminiRegisteringStreamStubConfig {
            model,
            payload,
            register_response,
            get_responses,
            seen_generate,
            seen_register,
            seen_get,
            seen_register_authorization,
        } = config;
        let route = format!("/v1beta/models/{model}:streamGenerateContent");
        let state = GeminiRegisteringStreamStubState {
            payload,
            register_response,
            get_responses,
            seen_generate,
            seen_register,
            seen_get,
            seen_register_authorization,
        };
        let app = Router::new()
            .route(&route, post(gemini_registering_stream_stub))
            .route("/v1beta/files:register", post(gemini_files_register_stub))
            .route("/v1beta/files/{file}", get(gemini_files_get_stub))
            .with_state(state);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    async fn spawn_gemini_registering_image_stub(
        model: &'static str,
        response: Value,
        register_response: Value,
        seen_generate: Arc<Mutex<Vec<Value>>>,
        seen_register: Arc<Mutex<Vec<Value>>>,
        seen_get: Arc<Mutex<Vec<String>>>,
        seen_register_authorization: Arc<Mutex<Vec<Option<String>>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let route = format!("/v1beta/models/{model}:generateContent");
        let state = GeminiRegisteringImageStubState {
            response,
            register_response,
            get_responses: Arc::new(Mutex::new(Vec::new())),
            seen_generate,
            seen_register,
            seen_get,
            seen_register_authorization,
        };
        let app = Router::new()
            .route(&route, post(gemini_registering_image_stub))
            .route(
                "/v1beta/files:register",
                post(gemini_image_files_register_stub),
            )
            .route("/v1beta/files/{file}", get(gemini_image_files_get_stub))
            .with_state(state);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    fn gemini_image_executor_request_json() -> ProviderImageGenerationRequest {
        serde_json::from_value(serde_json::json!({
            "operation_id": "00000000-0000-0000-0000-000000000201",
            "model": "gemini-2.5-flash-image",
            "generate_request": {
                "intent": {
                    "intent": "generate",
                    "prompt": {"content": "draw a small blue boat"},
                    "prompt_source": {
                        "source": "user_provided",
                        "message_id": "00000000-0000-0000-0000-000000000202"
                    },
                    "reference_images": []
                },
                "target": {"target": "auto"},
                "size": {"size": "landscape1536x1024"},
                "quality": "auto",
                "format": "auto",
                "count": 1
            },
            "execution_plan": {
                "provider": "gemini",
                "backend": "native_model",
                "max_count": 1,
                "capabilities": {
                    "hosted_image_generation_tool": false,
                    "native_image_output": true,
                    "custom_tools": true,
                    "image_search_grounding": false,
                    "image_continuity_tokens": "same_provider_only"
                },
                "requires_scoped_override": true,
                "provider_plan": {
                    "projection_snapshot_id": "00000000-0000-0000-0000-000000000203",
                    "output": {
                        "aspect_ratio": "landscape16x9",
                        "image_size": null
                    }
                }
            },
            "projected_messages": []
        }))
        .expect("gemini image executor request")
    }

    fn assert_no_const_or_type_arrays(value: &Value) {
        match value {
            Value::Object(obj) => {
                assert!(
                    obj.get("const").is_none(),
                    "const must be lowered/removed for Gemini function parameters: {value:?}"
                );
                if let Some(schema_type) = obj.get("type") {
                    assert!(
                        !schema_type.is_array(),
                        "type must be scalar in Gemini function parameters: {value:?}"
                    );
                }
                for child in obj.values() {
                    assert_no_const_or_type_arrays(child);
                }
            }
            Value::Array(items) => {
                for item in items {
                    assert_no_const_or_type_arrays(item);
                }
            }
            _ => {}
        }
    }

    /// The Code Assist wire substitutes only catalog Gemini models, so it
    /// never sends a model the catalog has dropped: Gemini 2.5 models are
    /// limited to users who used them before 2026-09-18. The substitute must
    /// also accept every thinking level of the requested model's row, which
    /// the request was judged against.
    #[test]
    fn code_assist_wire_models_are_catalog_models() {
        for requested in meerkat_models::allowed_models(Provider::Gemini) {
            let wire = code_assist_model(requested);
            let requested_row = meerkat_models::capabilities_for(Provider::Gemini, requested)
                .expect("an allowed model has a catalog row");
            let wire_row = meerkat_models::capabilities_for(Provider::Gemini, wire)
                .unwrap_or_else(|| {
                    panic!("Code Assist sends '{requested}' as '{wire}', which is not a catalog Gemini model")
                });
            for level in requested_row.effort_levels {
                assert!(
                    wire_row.effort_levels.contains(level),
                    "'{wire}' (sent for '{requested}') refuses thinking level {level:?}"
                );
            }
        }
        // Both flash-lite ids reach Code Assist as the GA model it serves.
        assert_eq!(
            code_assist_model("gemini-3.1-flash-lite"),
            "gemini-3.1-flash-lite"
        );
        assert_eq!(
            code_assist_model("gemini-3.1-flash-lite-preview"),
            "gemini-3.1-flash-lite"
        );
    }

    #[tokio::test]
    async fn code_assist_stream_uses_internal_endpoint_and_wrapper()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"response":{"candidates":[{"content":{"parts":[{"text":"hello from code assist"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":4}},"traceId":"trace-123"}"#,
            "",
        ]
        .join("\n");
        let (base_url, handle) = spawn_code_assist_stream_stub(payload, seen.clone()).await;
        let client = GeminiClient::new_with_base_url(String::new(), base_url.clone())
            .with_code_assist_wire();
        let plain = client
            .plain_model_route("gemini-3.1-flash-lite-preview")
            .expect("request-free CodeAssist lowering");
        assert!(seen.lock().expect("seen mutex").is_empty());
        assert_eq!(plain.wire_model(), "gemini-3.1-flash-lite");
        assert_eq!(
            plain.endpoint(),
            client.stream_generate_content_url("gemini-3.1-flash-lite-preview")
        );
        let request = LlmRequest::new(
            "gemini-3.1-flash-lite-preview",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut deltas = Vec::new();
        while let Some(event) = stream.next().await {
            match event? {
                LlmEvent::TextDelta { delta, .. } => deltas.push(delta),
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        handle.abort();

        assert_eq!(deltas, vec!["hello from code assist"]);
        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured Code Assist request");
        assert_eq!(body["model"], "gemini-3.1-flash-lite");
        assert_eq!(body["model"], plain.wire_model());
        assert!(
            body.get("user_prompt_id").and_then(Value::as_str).is_some(),
            "Code Assist requires a user_prompt_id on generate requests",
        );
        assert!(
            body.get("request")
                .and_then(|request| request.get("contents"))
                .is_some(),
            "Code Assist request must wrap public generateContent payload under `request`",
        );
        assert!(
            body.get("contents").is_none(),
            "Code Assist must not send public generateContent fields at top level",
        );
        Ok(())
    }

    #[tokio::test]
    async fn code_assist_preserves_uri_video_inside_internal_wrapper()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"response":{"candidates":[{"content":{"parts":[{"text":"saw uri"}]},"finishReason":"STOP"}]}}"#,
            "",
        ]
        .join("\n");
        let (base_url, handle) = spawn_code_assist_stream_stub(payload, seen.clone()).await;
        let client =
            GeminiClient::new_with_base_url(String::new(), base_url).with_code_assist_wire();
        let request = LlmRequest::new(
            "gemini-2.5-flash",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 12_000,
                    data: VideoData::Uri {
                        uri: "gs://bucket/camera-timeline.mp4".to_string(),
                    },
                },
            ]))],
        );

        let mut stream = client.stream(&request);
        while let Some(event) = stream.next().await {
            if matches!(event?, LlmEvent::Done { .. }) {
                break;
            }
        }
        handle.abort();

        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured Code Assist request");
        assert_eq!(
            body["request"]["contents"][0]["parts"][0]["fileData"]["fileUri"],
            "gs://bucket/camera-timeline.mp4"
        );
        assert_eq!(
            body["request"]["contents"][0]["parts"][0]["fileData"]["mimeType"],
            "video/mp4"
        );
        assert!(
            body.get("contents").is_none(),
            "Code Assist must keep generateContent fields under `request`",
        );
        Ok(())
    }

    #[tokio::test]
    async fn adapter_attempt_stamps_gemini_live_events_and_keeps_request_bytes()
    -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::AgentLlmClient as _;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"Plan the search.","thought":true}]}}]}"#,
            "",
            r#"data: {"candidates":[{"content":{"parts":[{"text":"grounded"}]},"finishReason":"STOP","groundingMetadata":{"webSearchQueries":["meerkat runtime"],"groundingChunks":[{"web":{"uri":"https://example.com","title":"Example"}}]}}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":4}}"#,
            "",
        ]
        .join("\n");
        let (base_url, handle) =
            spawn_gemini_stream_stub("gemini-3.5-flash", payload, seen.clone()).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let adapter = Arc::new(meerkat_llm_core::LlmClientAdapter::with_event_channel(
            Arc::new(client),
            "gemini-3.5-flash".to_string(),
            tx,
        ));
        let history_id: meerkat_core::AssistantMessageId =
            serde_json::from_value(serde_json::json!("0190f5c2-4a1e-7c3d-8e2f-00000000dd01"))?;
        let turn_id: meerkat_core::AssistantMessageId =
            serde_json::from_value(serde_json::json!("0190f5c2-4a1e-7c3d-8e2f-00000000dd02"))?;
        let mut prior = BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: "prior answer".to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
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
            let attempt = Arc::clone(&adapter).prepare_request_attempt(
                Arc::new(messages),
                Arc::from([]),
                1024,
                None,
                None,
            )?;
            attempt.stream_response(turn_id).await?;
        }
        handle.abort();

        let published = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        let kinds = published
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
            published
                .iter()
                .all(|event| event.assistant_message_id() == Some(turn_id)),
            "every live event names the provider turn's message"
        );
        let bodies = seen.lock().expect("seen mutex");
        assert_eq!(bodies.len(), 2);
        assert_eq!(
            bodies[0], bodies[1],
            "assistant message ids never change the provider request"
        );
        assert!(!bodies[0].to_string().contains(&history_id.to_string()));
        Ok(())
    }

    #[tokio::test]
    async fn stream_emits_grounding_metadata_as_server_tool_content()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"grounded"}]},"finishReason":"STOP","groundingMetadata":{"webSearchQueries":["meerkat runtime"],"groundingChunks":[{"web":{"uri":"https://example.com","title":"Example"}}],"groundingSupports":[{"segment":{"startIndex":0,"endIndex":8},"groundingChunkIndices":[0]}]}}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":4}}"#,
            "",
        ]
        .join("\n");
        let (base_url, handle) =
            spawn_gemini_stream_stub("gemini-2.5-flash", payload, seen.clone()).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gemini-2.5-flash",
            vec![Message::User(UserMessage::text("search".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut grounding = None;
        while let Some(event) = stream.next().await {
            match event? {
                LlmEvent::ServerToolContent { kind, content, .. } => {
                    assert_eq!(kind, ServerToolKind::GoogleSearch);
                    grounding = Some(content);
                }
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        handle.abort();

        let grounding = grounding.expect("grounding metadata");
        assert_eq!(grounding["webSearchQueries"][0], "meerkat runtime");
        assert_eq!(
            grounding["groundingChunks"][0]["web"]["uri"],
            "https://example.com"
        );
        Ok(())
    }

    /// Serves each element of `chunks` as a separate paced HTTP body chunk of
    /// raw bytes, so one character can straddle two network reads.
    async fn paced_byte_gemini_sse(State(chunks): State<Vec<Vec<u8>>>) -> impl IntoResponse {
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

    /// The streamed text and terminal outcome of one paced Gemini byte stream.
    async fn stream_gemini_paced_bytes(chunks: Vec<Vec<u8>>) -> (String, Option<LlmDoneOutcome>) {
        let app = Router::new()
            .route(
                "/v1beta/models/gemini-2.5-flash:streamGenerateContent",
                post(paced_byte_gemini_sse),
            )
            .with_state(chunks);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        let client =
            GeminiClient::new_with_base_url("test-key".to_string(), format!("http://{addr}"));
        let request = LlmRequest::new(
            "gemini-2.5-flash",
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
        handle.abort();
        (text, done)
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

    fn split_gemini_payload(text_json: &str) -> String {
        format!(
            "data: {{\"candidates\":[{{\"content\":{{\"parts\":[{{\"text\":\"{text_json}\"}}]}},\"finishReason\":\"STOP\"}}],\"usageMetadata\":{{\"promptTokenCount\":3,\"candidatesTokenCount\":4}}}}\n\n"
        )
    }

    /// A character split across network chunks reaches the Gemini text
    /// exactly, never as U+FFFD, wherever the chunk boundary falls.
    /// (Fails-old: each chunk was decoded on its own, so a split character
    /// became U+FFFD.)
    #[tokio::test]
    async fn stream_text_split_inside_a_multibyte_character_arrives_exact() {
        let payload = split_gemini_payload(SPLIT_TEXT);
        let mut failures = Vec::new();
        for (case, chunks) in utf8_split_cases(&payload, SPLIT_TEXT) {
            let (text, done) = stream_gemini_paced_bytes(chunks).await;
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
        let mut payload = split_gemini_payload("bad \u{0001} byte").into_bytes();
        let marker = payload
            .iter()
            .position(|byte| *byte == 0x01)
            .expect("marker byte");
        payload[marker] = 0xFF;
        let (text, done) = stream_gemini_paced_bytes(vec![payload]).await;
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

    #[test]
    fn gemini_image_error_observation_uses_structured_error_reason() {
        let safety = serde_json::json!({
            "error": {
                "code": 400,
                "status": "INVALID_ARGUMENT",
                "details": [{
                    "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                    "reason": "SAFETY",
                    "domain": "generativelanguage.googleapis.com"
                }]
            }
        });

        assert_eq!(
            GeminiClient::gemini_error_observation(400, &safety.to_string()),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(400),
                code: ImageProviderErrorCode::GeminiSafety,
            }
        );

        let refusal = serde_json::json!({
            "error": {
                "code": 400,
                "status": "FAILED_PRECONDITION",
                "details": [{
                    "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                    "reason": "MODEL_REFUSAL",
                    "domain": "generativelanguage.googleapis.com"
                }]
            }
        });

        assert_eq!(
            GeminiClient::gemini_error_observation(400, &refusal.to_string()),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(400),
                code: ImageProviderErrorCode::GeminiModelRefusal,
            }
        );
    }

    #[test]
    fn gemini_image_error_observation_does_not_parse_message_text() {
        let message_only = serde_json::json!({
            "error": {
                "code": 400,
                "status": "INVALID_ARGUMENT",
                "message": "diagnostic text mentions blocked, safety, refusal, and refused"
            }
        });

        assert_eq!(
            GeminiClient::gemini_error_observation(400, &message_only.to_string()),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(400),
                code: ImageProviderErrorCode::Unknown,
            }
        );
        assert_eq!(
            GeminiClient::gemini_error_observation(
                503,
                r#"{"error":{"status":"UNAVAILABLE","message":"safety backend unavailable"}}"#
            ),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(503),
                code: ImageProviderErrorCode::Unknown,
            }
        );
    }

    #[test]
    fn gemini_image_error_observation_keeps_transport_status() {
        assert_eq!(
            GeminiClient::gemini_error_observation(408, "request timed out"),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(408),
                code: ImageProviderErrorCode::Unknown,
            }
        );
        assert_eq!(
            GeminiClient::gemini_error_observation(504, "gateway timeout"),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(504),
                code: ImageProviderErrorCode::Unknown,
            }
        );
    }

    #[tokio::test]
    async fn gemini_native_image_executor_requests_text_and_image_modalities()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "responseId": "gem_resp_1",
            "candidates": [{
                "content": {
                    "parts": [
                        {"text": "Here is a blue boat."},
                        {
                            "inlineData": {
                                "mimeType": "image/png",
                                "data": "data:image/png;base64,aGVsbG8="
                            }
                        }
                    ]
                },
                "finishReason": "STOP"
            }]
        });
        let (base_url, handle) = spawn_gemini_image_stub(response, seen.clone()).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);

        let output = client
            .execute_image_generation(gemini_image_executor_request_json())
            .await?;

        assert!(matches!(
            output.terminal_observation,
            ImageProviderTerminalObservation::Generated
        ));
        assert_eq!(output.images.len(), 1);
        assert_eq!(output.images[0].base64_data, "aGVsbG8=");
        assert_eq!(output.images[0].media_type.as_str(), "image/png");
        assert_eq!(
            (output.images[0].width, output.images[0].height),
            (1536, 1024)
        );
        assert_eq!(
            output.provider_text.as_deref(),
            Some("Here is a blue boat.")
        );
        assert!(matches!(
            output.native_metadata,
            ProviderImageMetadata::Gemini(GeminiImageMetadata {
                response_id: Some(_),
                ..
            })
        ));

        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured Gemini image request");
        // The whole object: an image request asks for the image modality and
        // its image config, and carries nothing else of a text request.
        assert_eq!(
            body["generationConfig"],
            serde_json::json!({
                "responseModalities": ["IMAGE"],
                "imageConfig": {
                    "aspectRatio": "16:9"
                }
            })
        );
        assert_eq!(
            body["contents"][0]["parts"][0]["text"],
            "draw a small blue boat"
        );

        handle.abort();
        Ok(())
    }

    #[tokio::test]
    async fn gemini_native_image_executor_maps_prompt_feedback_safety()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "responseId": "gem_resp_blocked",
            "promptFeedback": {
                "blockReason": "SAFETY"
            }
        });
        let (base_url, handle) = spawn_gemini_image_stub(response, seen).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);

        let output = client
            .execute_image_generation(gemini_image_executor_request_json())
            .await?;

        assert_eq!(
            output.terminal_observation,
            ImageProviderTerminalObservation::ProviderNativeError {
                code: ImageProviderErrorCode::GeminiSafety,
            }
        );
        assert!(output.images.is_empty());

        handle.abort();
        Ok(())
    }

    #[tokio::test]
    async fn gemini_preview_image_executor_includes_image_size()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "responseId": "gem_resp_1",
            "candidates": [{
                "content": {
                    "parts": [{
                        "inlineData": {
                            "mimeType": "image/png",
                            "data": "data:image/png;base64,aGVsbG8="
                        }
                    }]
                },
                "finishReason": "STOP"
            }]
        });
        let (base_url, handle) = spawn_gemini_image_stub(response, seen.clone()).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);
        let mut request = gemini_image_executor_request_json();
        request.model = "gemini-3.1-flash-image-preview".to_string();
        request.generate_request.size = meerkat_core::ImageSizePreference::Portrait1024x1536;
        let mut plan: crate::image_generation::GeminiImageTurnPlan =
            serde_json::from_value(request.execution_plan.provider_plan.clone())?;
        plan.output = crate::image_generation::GeminiImageOutputOptions {
            aspect_ratio: crate::image_generation::GeminiImageAspectRatio::Portrait9x16,
            image_size: Some(crate::image_generation::GeminiImageSize::OneK),
        };
        request.execution_plan.provider_plan = serde_json::to_value(plan)?;

        let output = client.execute_image_generation(request).await?;
        assert!(matches!(
            output.terminal_observation,
            ImageProviderTerminalObservation::Generated
        ));

        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured Gemini image request");
        assert_eq!(
            body["generationConfig"],
            serde_json::json!({
                "responseModalities": ["IMAGE"],
                "imageConfig": {
                    "aspectRatio": "9:16",
                    "imageSize": "1K"
                }
            })
        );

        handle.abort();
        Ok(())
    }

    /// Nano Banana 3, planned from its catalog row, is asked for under its
    /// own name on the `generateContent` route, and the image bytes of the
    /// answer are the bytes the executor hands on.
    #[tokio::test]
    async fn gemini_native_image_executor_runs_nano_banana_3_from_its_catalog_row()
    -> Result<(), Box<dyn std::error::Error>> {
        const MODEL: &str = "gemini-nano-banana-3";
        const IMAGE_BASE64: &str = "Y2FubmVkIGltYWdlIGJ5dGVzIGZvciB0aGUgbmFtZWQgbW9kZWw=";
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "responseId": "gem_resp_named_model",
            "candidates": [{
                "content": {
                    "parts": [{
                        "inlineData": {
                            "mimeType": "image/jpeg",
                            "data": IMAGE_BASE64
                        }
                    }]
                },
                "finishReason": "STOP"
            }]
        });
        let (base_url, handle) = spawn_gemini_image_path_stub(response, seen.clone()).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);

        // The plan is the one the provider profile makes of the catalog's row.
        let profile = meerkat_models::image_generation_model(Provider::Gemini, MODEL)
            .expect("Nano Banana 3 must be cataloged");
        let mut request = gemini_image_executor_request_json();
        request.generate_request.size = meerkat_core::ImageSizePreference::Square1024;
        let resolution = GeminiImageGenerationProfile
            .resolve_execution_plan(
                request.operation_id,
                &profile,
                &request.generate_request,
                request.execution_plan.capabilities.clone(),
                std::num::NonZeroU32::MIN,
            )
            .map_err(|err| std::io::Error::other(format!("resolve plan: {err:?}")))?;
        request.model = resolution.provider_call_model.to_string();
        request.execution_plan = resolution.execution_plan;

        let output = client.execute_image_generation(request).await?;

        assert_eq!(
            output.terminal_observation,
            ImageProviderTerminalObservation::Generated
        );
        assert_eq!(output.images.len(), 1);
        assert_eq!(output.images[0].base64_data, IMAGE_BASE64);
        assert_eq!(output.images[0].media_type.as_str(), "image/jpeg");
        assert_eq!(
            (output.images[0].width, output.images[0].height),
            (1024, 1024)
        );
        assert!(output.warnings.is_empty(), "{:?}", output.warnings);
        let ProviderImageMetadata::Gemini(metadata) = &output.native_metadata else {
            panic!(
                "expected Gemini image metadata, got {:?}",
                output.native_metadata
            );
        };
        assert_eq!(metadata.target_model, MODEL);
        assert_eq!(
            metadata.response_id.as_deref(),
            Some("gem_resp_named_model")
        );

        // One request went out, on the named model's own route, in the body
        // the Gemini image route sends: the prompt and a generation config of
        // the image modality and the image config alone. Nothing of a text
        // request rides along, an output token limit least of all: the model
        // refuses a request that carries one.
        let requests = seen.lock().expect("seen mutex");
        assert_eq!(requests.len(), 1, "{requests:?}");
        let (path, body) = &requests[0];
        assert_eq!(path, "/v1beta/models/gemini-nano-banana-3:generateContent");
        assert_eq!(
            body.as_object()
                .map(|members| members.keys().map(String::as_str).collect::<Vec<_>>()),
            Some(vec!["contents", "generationConfig"])
        );
        assert_eq!(
            body["generationConfig"],
            serde_json::json!({
                "responseModalities": ["IMAGE"],
                "imageConfig": {
                    "aspectRatio": "1:1",
                    "imageSize": "1K"
                }
            })
        );
        assert_eq!(
            body["contents"][0]["parts"][0]["text"],
            "draw a small blue boat"
        );

        handle.abort();
        Ok(())
    }

    #[test]
    fn test_build_request_body_with_thinking_budget() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| t.thinking_budget = Some(10000));

        let body = client.build_request_body(&request)?;

        let generation_config = body.get("generationConfig").ok_or("missing config")?;
        let thinking_config = generation_config
            .get("thinkingConfig")
            .ok_or("missing thinking")?;
        let thinking_budget = thinking_config
            .get("thinkingBudget")
            .ok_or("missing budget")?;

        assert_eq!(thinking_budget.as_i64(), Some(10000));
        Ok(())
    }

    #[test]
    fn test_build_request_body_with_thinking_level() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| t.thinking_level = Some(GeminiThinkingLevel::Low));

        let body = client.build_request_body(&request)?;

        let thinking_config = body
            .get("generationConfig")
            .and_then(|config| config.get("thinkingConfig"))
            .ok_or("missing thinking")?;
        assert_eq!(
            thinking_config
                .get("thinkingLevel")
                .and_then(serde_json::Value::as_str),
            Some("low")
        );
        assert!(thinking_config.get("thinkingBudget").is_none());
        Ok(())
    }

    fn thinking_level_request(model: &str, level: GeminiThinkingLevel, nested: bool) -> LlmRequest {
        let tag = if nested {
            GeminiProviderTag {
                thinking: Some(
                    meerkat_core::lifecycle::run_primitive::GeminiThinkingConfig {
                        include_thoughts: None,
                        thinking_level: Some(level),
                        thinking_budget: None,
                    },
                ),
                ..Default::default()
            }
        } else {
            GeminiProviderTag {
                thinking_level: Some(level),
                ..Default::default()
            }
        };
        let mut request = LlmRequest::new(
            model,
            vec![Message::User(UserMessage::text("test".to_string()))],
        );
        request.provider_params = Some(ProviderTag::Gemini(tag));
        request
    }

    /// A thinking level the cataloged model refuses (the API answers 400
    /// "Thinking level MINIMAL is not supported for this model") is refused
    /// locally with a typed error before anything is sent, whether the level
    /// is set in the nested `thinking` config or flat.
    #[test]
    fn a_thinking_level_the_model_refuses_is_refused_locally() {
        let client = GeminiClient::new("test-key".to_string());
        for model in [
            "gemini-4-carbon",
            "gemini-4-argon",
            "gemini-4-hydrogen",
            "gemini-4-neon",
            "gemini-3.8-flash",
            "gemini-3.7-flash",
            "gemini-3.1-pro-preview",
        ] {
            for nested in [false, true] {
                let request = thinking_level_request(model, GeminiThinkingLevel::Minimal, nested);
                match client.build_request_body(&request) {
                    Err(LlmError::InvalidRequest { message }) => {
                        assert!(
                            message.contains(model) && message.contains("'minimal'"),
                            "{model} (nested: {nested}): {message}"
                        );
                    }
                    other => panic!(
                        "{model} (nested: {nested}): expected a typed local refusal, got {other:?}"
                    ),
                }
            }
        }
    }

    /// The levels a cataloged model accepts are sent, `minimal` included on
    /// the rows that record it; a model without a catalog row keeps the
    /// pass-through.
    #[test]
    fn a_thinking_level_the_model_accepts_is_sent() {
        let client = GeminiClient::new("test-key".to_string());
        for (model, level, wire) in [
            ("gemini-3.8-flash", GeminiThinkingLevel::Low, "low"),
            ("gemini-4-argon", GeminiThinkingLevel::High, "high"),
            ("gemini-4-carbon", GeminiThinkingLevel::High, "high"),
            ("gemini-4-hydrogen", GeminiThinkingLevel::Low, "low"),
            ("gemini-4-hydrogen", GeminiThinkingLevel::Medium, "medium"),
            ("gemini-4-hydrogen", GeminiThinkingLevel::High, "high"),
            ("gemini-helium", GeminiThinkingLevel::Minimal, "minimal"),
            ("gemini-4-neon", GeminiThinkingLevel::Low, "low"),
            ("gemini-4-neon", GeminiThinkingLevel::Medium, "medium"),
            ("gemini-4-neon", GeminiThinkingLevel::High, "high"),
            (
                "gemini-3.5-flash-lite",
                GeminiThinkingLevel::Minimal,
                "minimal",
            ),
            (
                "gemini-3.1-flash-lite",
                GeminiThinkingLevel::Minimal,
                "minimal",
            ),
            (
                "gemini-uncatalogued-preview",
                GeminiThinkingLevel::Minimal,
                "minimal",
            ),
        ] {
            for nested in [false, true] {
                let body = client
                    .build_request_body(&thinking_level_request(model, level, nested))
                    .unwrap_or_else(|error| panic!("{model} (nested: {nested}): {error}"));
                assert_eq!(
                    body["generationConfig"]["thinkingConfig"]["thinkingLevel"], wire,
                    "{model} (nested: {nested})"
                );
            }
        }
    }

    /// The Gemini family: the generateContent client reports the
    /// backend it was built for. No account list and no operator levels are
    /// its to state.
    #[test]
    fn every_adapter_reports_its_route() {
        use meerkat_core::{
            AccountLevelStatement, ModelApi, ReasoningBackend, ReasoningRouteObservation,
        };

        let observation = |backend: GoogleBackendKind| ReasoningRouteObservation {
            backend: ReasoningBackend::Google(backend),
            api: ModelApi::GenerateContent,
            account: AccountLevelStatement::NotApplicable,
            operator_levels: None,
        };
        assert_eq!(
            GeminiClient::new("test-key".to_string()).reasoning_route(),
            Some(observation(GoogleBackendKind::GoogleGenAi)),
            "a client built directly serves the Gemini API"
        );
        for backend in [
            GoogleBackendKind::GoogleGenAi,
            GoogleBackendKind::VertexAi,
            GoogleBackendKind::GoogleCodeAssist,
        ] {
            assert_eq!(
                GeminiClient::new("test-key".to_string())
                    .with_google_backend_kind(backend)
                    .reasoning_route(),
                Some(observation(backend)),
                "{backend:?}"
            );
        }
        assert_eq!(
            GeminiClient::new("test-key".to_string())
                .with_code_assist_wire()
                .reasoning_route(),
            Some(observation(GoogleBackendKind::GoogleCodeAssist)),
            "the Code Assist wire"
        );
    }

    /// generateContent: the level Core writes on the tag reaches the
    /// wire as `generationConfig.thinkingConfig.thinkingLevel`, in the flat
    /// field and in the nested config, on every backend, and no thinking
    /// budget is written with it.
    #[test]
    fn translated_level_reaches_the_wire() {
        for backend in [
            GoogleBackendKind::GoogleGenAi,
            GoogleBackendKind::VertexAi,
            GoogleBackendKind::GoogleCodeAssist,
        ] {
            let client =
                GeminiClient::new("test-key".to_string()).with_google_backend_kind(backend);
            for (model, level, wire) in [
                (
                    "gemini-3.5-flash-lite",
                    GeminiThinkingLevel::Minimal,
                    "minimal",
                ),
                ("gemini-3.8-flash", GeminiThinkingLevel::Low, "low"),
                ("gemini-3.8-flash", GeminiThinkingLevel::Medium, "medium"),
                ("gemini-3.8-flash", GeminiThinkingLevel::High, "high"),
            ] {
                for nested in [false, true] {
                    let body = client
                        .build_request_body(&thinking_level_request(model, level, nested))
                        .unwrap_or_else(|error| {
                            panic!("{backend:?} {model} (nested: {nested}): {error}")
                        });
                    assert_eq!(
                        body["generationConfig"]["thinkingConfig"],
                        serde_json::json!({"thinkingLevel": wire}),
                        "{backend:?} {model} (nested: {nested})"
                    );
                }
            }
        }
    }

    #[test]
    fn test_build_request_body_with_top_k() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| t.top_k = Some(40));

        let body = client.build_request_body(&request)?;
        let generation_config = body.get("generationConfig").ok_or("missing config")?;
        let top_k = generation_config.get("topK").ok_or("missing top_k")?;

        assert_eq!(top_k.as_i64(), Some(40));
        Ok(())
    }

    #[test]
    fn test_build_request_body_with_multiple_provider_params()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| t.top_k = Some(50))
        .with_gemini_tag_merge(|t| t.thinking_budget = Some(5000));

        let body = client.build_request_body(&request)?;
        let generation_config = body.get("generationConfig").ok_or("missing config")?;

        let top_k = generation_config.get("topK").ok_or("missing top_k")?;
        assert_eq!(top_k.as_i64(), Some(50));

        let thinking_config = generation_config
            .get("thinkingConfig")
            .ok_or("missing thinking")?;
        let thinking_budget = thinking_config
            .get("thinkingBudget")
            .ok_or("missing budget")?;
        assert_eq!(thinking_budget.as_i64(), Some(5000));
        Ok(())
    }

    #[test]
    fn test_build_request_body_no_provider_params() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );

        let body = client.build_request_body(&request)?;
        let generation_config = body.get("generationConfig").ok_or("missing config")?;

        assert!(generation_config.get("thinkingConfig").is_none());
        assert!(generation_config.get("topK").is_none());
        Ok(())
    }

    /// Google documents a fourth thinking level, `xhigh`, for Gemini 4
    /// Hydrogen and Neon. The Gemini provider tag's thinking level has no
    /// such value: a tag that names it does not parse, in the flat field or
    /// in the nested config, so no stored or sent tag can carry it. (On
    /// Hydrogen the level is asked for with the provider-neutral
    /// `reasoning_effort`.) The levels the type has parse and are sent in
    /// lower case.
    #[test]
    fn the_gemini_tag_has_no_xhigh_thinking_level() {
        for tag in [
            serde_json::json!({"provider": "gemini", "thinking_level": "xhigh"}),
            serde_json::json!({"provider": "gemini", "thinking": {"thinking_level": "xhigh"}}),
        ] {
            let error = match serde_json::from_value::<ProviderTag>(tag.clone()) {
                Err(error) => error.to_string(),
                Ok(parsed) => panic!("{tag}: expected no such level, parsed {parsed:?}"),
            };
            assert!(error.contains("xhigh"), "{tag}: {error}");
        }

        let client = GeminiClient::new("test-key".to_string());
        for level in ["low", "medium", "high"] {
            let tag: ProviderTag = serde_json::from_value(
                serde_json::json!({"provider": "gemini", "thinking_level": level}),
            )
            .unwrap_or_else(|error| panic!("{level}: {error}"));
            let mut request = LlmRequest::new(
                "gemini-4-hydrogen",
                vec![Message::User(UserMessage::text("test".to_string()))],
            );
            request.provider_params = Some(tag);
            let body = client
                .build_request_body(&request)
                .unwrap_or_else(|error| panic!("{level}: {error}"));
            assert_eq!(
                body["generationConfig"]["thinkingConfig"],
                serde_json::json!({"thinkingLevel": level}),
                "{level}"
            );
        }
    }

    /// The tag's request-local level, which the provider-neutral
    /// `reasoning_effort` writes on a request's own copy for `xhigh`, is
    /// sent as `thinkingLevel: "xhigh"` on the backends Google documents
    /// the level for (the Gemini API and Vertex AI), in place of any
    /// thinking level the same copy carries, and no thinking budget is
    /// written with it. A model whose row does not record the level, and a
    /// backend Google does not document it for, refuse it locally with a
    /// typed error before anything is sent. A model without a catalog row
    /// keeps the pass-through.
    #[test]
    fn the_request_local_thinking_level_is_sent_where_google_documents_it() {
        use meerkat_core::lifecycle::run_primitive::{
            GeminiResolvedThinkingLevel, GeminiThinkingConfig,
        };

        let request = |model: &str, tag: GeminiProviderTag| {
            let mut request = LlmRequest::new(
                model,
                vec![Message::User(UserMessage::text("test".to_string()))],
            );
            request.provider_params = Some(ProviderTag::Gemini(GeminiProviderTag {
                resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
                ..tag
            }));
            request
        };
        let with_thinking_levels = GeminiProviderTag {
            thinking: Some(GeminiThinkingConfig {
                include_thoughts: None,
                thinking_level: Some(GeminiThinkingLevel::Low),
                thinking_budget: None,
            }),
            thinking_level: Some(GeminiThinkingLevel::Medium),
            ..Default::default()
        };

        for backend in [GoogleBackendKind::GoogleGenAi, GoogleBackendKind::VertexAi] {
            let client =
                GeminiClient::new("test-key".to_string()).with_google_backend_kind(backend);
            for (model, tag) in [
                ("gemini-4-hydrogen", GeminiProviderTag::default()),
                ("gemini-4-hydrogen", with_thinking_levels.clone()),
                ("gemini-uncatalogued-preview", GeminiProviderTag::default()),
            ] {
                let body = client
                    .build_request_body(&request(model, tag))
                    .unwrap_or_else(|error| panic!("{backend:?} {model}: {error}"));
                assert_eq!(
                    body["generationConfig"]["thinkingConfig"],
                    serde_json::json!({"thinkingLevel": "xhigh"}),
                    "{backend:?} {model}"
                );
            }

            // A row that does not record the level refuses it.
            for model in ["gemini-4-neon", "gemini-4-argon", "gemini-3.8-flash"] {
                match client.build_request_body(&request(model, GeminiProviderTag::default())) {
                    Err(LlmError::InvalidRequest { message }) => assert!(
                        message.contains(model) && message.contains("'xhigh'"),
                        "{backend:?} {model}: {message}"
                    ),
                    other => {
                        panic!("{backend:?} {model}: expected a typed local refusal, got {other:?}")
                    }
                }
            }
        }

        // A backend Google does not document the level for refuses it,
        // whatever the row records: on the public wire and on the Code
        // Assist wire.
        for (client, backend) in [
            (
                GeminiClient::new("test-key".to_string())
                    .with_google_backend_kind(GoogleBackendKind::GoogleCodeAssist),
                "google_code_assist",
            ),
            (
                GeminiClient::new("test-key".to_string()).with_code_assist_wire(),
                "google_code_assist",
            ),
            (
                GeminiClient::new("test-key".to_string())
                    .with_google_backend_kind(GoogleBackendKind::Copilot),
                "copilot",
            ),
        ] {
            match client
                .build_request_body(&request("gemini-4-hydrogen", GeminiProviderTag::default()))
            {
                Err(LlmError::InvalidRequest { message }) => assert!(
                    message.contains("'xhigh'") && message.contains(backend),
                    "{backend}: {message}"
                ),
                other => panic!("{backend}: expected a typed local refusal, got {other:?}"),
            }
            // The thinking level's own values are sent there as before.
            let mut high = LlmRequest::new(
                "gemini-4-hydrogen",
                vec![Message::User(UserMessage::text("test".to_string()))],
            );
            high.provider_params = Some(ProviderTag::Gemini(GeminiProviderTag {
                thinking_level: Some(GeminiThinkingLevel::High),
                ..Default::default()
            }));
            let body = client
                .build_request_body(&high)
                .unwrap_or_else(|error| panic!("{backend}: {error}"));
            let generation_config = if body.get("request").is_some() {
                &body["request"]["generationConfig"]
            } else {
                &body["generationConfig"]
            };
            assert_eq!(
                generation_config["thinkingConfig"],
                serde_json::json!({"thinkingLevel": "high"}),
                "{backend}"
            );
        }
    }

    #[test]
    fn helium_rejects_non_native_generate_content_even_without_a_level() {
        use meerkat_core::lifecycle::run_primitive::GeminiResolvedThinkingLevel;

        let model = "gemini-helium";
        let default = LlmRequest::new(
            model,
            vec![Message::User(UserMessage::text("test".to_string()))],
        );
        let minimal = thinking_level_request(model, GeminiThinkingLevel::Minimal, false);
        let mut resolved = default.clone();
        resolved.provider_params = Some(ProviderTag::Gemini(GeminiProviderTag {
            resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
            ..Default::default()
        }));
        let client = || GeminiClient::new("test-key".to_string());
        for route in [
            client().with_google_backend_kind(GoogleBackendKind::VertexAi),
            client().with_code_assist_wire(),
            client().with_google_backend_kind(GoogleBackendKind::Copilot),
        ] {
            for request in [&default, &minimal, &resolved] {
                assert!(matches!(
                    route.build_request_body(request),
                    Err(LlmError::InvalidRequest { message })
                        if message.contains(model) && message.contains(route.google_backend_kind.as_str())
                ));
            }
        }
    }

    /// Gemini 4 Argon and Gemini 4 Carbon ignore sampling parameters, do not
    /// support explicit context caching, and think at their default level
    /// (`medium`) unless the caller picks one. Gemini 4 Hydrogen's row is
    /// theirs under its own identity, with a fourth thinking level. Hydrogen
    /// and Neon, like Helium, default to `high`. A default request carries
    /// none of those fields and keeps the caller's output budget.
    #[test]
    fn test_gemini_4_default_request_sends_no_sampling_caching_or_thinking_override()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        for model in [
            "gemini-4-argon",
            "gemini-4-carbon",
            "gemini-4-hydrogen",
            "gemini-helium",
            "gemini-4-neon",
        ] {
            let mut request = LlmRequest::new(
                model,
                vec![Message::User(UserMessage::text("test".to_string()))],
            );
            request.max_tokens = 65_536;

            let body = client.build_request_body(&request)?;
            let generation_config = body.get("generationConfig").ok_or("missing config")?;

            assert_eq!(generation_config["maxOutputTokens"], 65_536, "{model}");
            for field in ["temperature", "topP", "topK", "thinkingConfig"] {
                assert!(
                    generation_config.get(field).is_none(),
                    "{model}: {field} must not be sent by default: {body}"
                );
            }
            assert!(body.get("cachedContent").is_none(), "{model}: {body}");
        }
        Ok(())
    }

    #[test]
    fn test_build_request_body_with_cached_content_name() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| {
            t.cached_content_name = Some("cachedContents/stable-prefix".to_string());
        });

        let body = client.build_request_body(&request)?;

        assert_eq!(body["cachedContent"], "cachedContents/stable-prefix");
        Ok(())
    }

    #[test]
    fn test_openai_reasoning_effort_provider_tag_does_not_affect_gemini_body()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_provider_params(ProviderTag::OpenAi(OpenAiProviderTag {
            reasoning_effort: Some(ReasoningEffort::XHigh),
            ..Default::default()
        }));

        let body = client.build_request_body(&request)?;
        let generation_config = body.get("generationConfig").ok_or("missing config")?;

        assert!(generation_config.get("thinkingConfig").is_none());
        assert!(!body.to_string().contains("xhigh"));
        Ok(())
    }

    /// Test that functionCall has thoughtSignature but functionResponse does NOT
    /// Per spec section 2.3: Signatures on functionCall, NEVER on functionResponse
    /// Uses BlockAssistant with ProviderMeta::Gemini for thoughtSignature.
    #[test]
    fn test_tool_response_uses_function_name_no_signature() -> Result<(), Box<dyn std::error::Error>>
    {
        use serde_json::value::RawValue;
        let client = GeminiClient::new("test-key".to_string());
        let args_raw = RawValue::from_string(json!({"city": "Tokyo"}).to_string()).unwrap();
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![
                Message::User(UserMessage::text("test".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::ToolUse {
                        id: "call_1".to_string(),
                        name: "get_weather".into(),
                        args: args_raw,
                        meta: Some(Box::new(ProviderMeta::Gemini {
                            thought_signature: "sig_123".to_string(),
                        })),
                    }],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::new(
                        "call_1".to_string(),
                        "Sunny".to_string(),
                        false,
                    )],
                    created_at: meerkat_core::types::message_timestamp_now(),
                },
            ],
        );

        let body = client.build_request_body(&request)?;
        let contents = body
            .get("contents")
            .and_then(|c| c.as_array())
            .ok_or("missing contents")?;

        // Find the assistant message (role: "model") - functionCall SHOULD have signature
        let model_content = contents
            .iter()
            .find(|c| c.get("role").and_then(|r| r.as_str()) == Some("model"))
            .ok_or("missing model content")?;
        let model_parts = model_content
            .get("parts")
            .and_then(|p| p.as_array())
            .ok_or("missing model parts")?;
        let fc_part = model_parts
            .iter()
            .find(|p| p.get("functionCall").is_some())
            .ok_or("missing functionCall part")?;
        assert_eq!(
            fc_part["thoughtSignature"], "sig_123",
            "functionCall SHOULD have signature"
        );

        // Find the tool result (last message) - functionResponse MUST NOT have signature
        let tool_result_parts = contents
            .last()
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.as_array())
            .ok_or("missing parts")?;

        let function_response = &tool_result_parts[0]["functionResponse"];
        assert_eq!(function_response["name"], "get_weather");
        // IMPORTANT: functionResponse MUST NOT have thoughtSignature (spec section 2.3)
        assert!(
            tool_result_parts[0].get("thoughtSignature").is_none(),
            "functionResponse MUST NOT have thoughtSignature"
        );
        Ok(())
    }

    #[test]
    fn test_parse_stream_line_valid_response() -> Result<(), Box<dyn std::error::Error>> {
        let line =
            r#"{"candidates":[{"content":{"parts":[{"text":"Hello"}]},"finishReason":"STOP"}]}"#;
        let response = GeminiClient::parse_stream_line(line)?.ok_or("missing response")?;
        assert!(response.candidates.is_some());
        let candidates = response.candidates.ok_or("missing candidates")?;
        assert_eq!(candidates.len(), 1);
        Ok(())
    }

    #[test]
    fn test_parse_stream_line_with_usage() -> Result<(), Box<dyn std::error::Error>> {
        let line = r#"{"usageMetadata":{"promptTokenCount":10,"cachedContentTokenCount":7,"candidatesTokenCount":5}}"#;
        let response = GeminiClient::parse_stream_line(line)?.ok_or("missing response")?;
        assert!(response.usage_metadata.is_some());
        let usage = response.usage_metadata.ok_or("missing usage")?;
        assert_eq!(usage.prompt_token_count, Some(10));
        assert_eq!(usage.cached_content_token_count, Some(7));
        Ok(())
    }

    #[tokio::test]
    async fn stream_emits_cached_content_usage() -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"usageMetadata":{"promptTokenCount":100,"cachedContentTokenCount":64,"candidatesTokenCount":5}}"#,
            r#"data: {"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}]}"#,
            "",
        ]
        .join("\n");
        let (base_url, handle) =
            spawn_gemini_stream_stub("gemini-3.5-flash", payload, seen.clone()).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let counter = meerkat_core::ModelRequestCounter::default();
        let projection = client.project_replay_request(&request.messages)?;
        let prepared = meerkat_llm_core::PreparedLlmRequest::from_projection(request, projection)
            .with_model_request_counter(counter.clone());
        let mut stream = client.stream_prepared(&prepared);
        let mut usage_update = None;
        while let Some(event) = stream.next().await {
            match event? {
                LlmEvent::UsageUpdate { usage } => usage_update = Some(usage),
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        handle.abort();

        let usage = usage_update.ok_or("missing usage update")?;
        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.output_tokens, 5);
        assert_eq!(usage.cache_read_tokens, Some(64));
        assert_eq!(usage.cache_creation_tokens, None);
        let mut report = meerkat_core::ModelRequestTokenUsage::new(Some(100), Some(5));
        report.cache_read_tokens = Some(64);
        assert_eq!(counter.count(), Some(1));
        assert_eq!(counter.observed_requests()[0].reported_usage, Some(report));
        Ok(())
    }

    #[test]
    fn test_parse_stream_line_function_call() -> Result<(), Box<dyn std::error::Error>> {
        let line = r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"get_weather","args":{"city":"Tokyo"}}}]}}]}"#;
        let response = GeminiClient::parse_stream_line(line)?.ok_or("missing response")?;
        let candidates = response.candidates.as_ref().ok_or("missing candidates")?;
        let parts = candidates[0]
            .content
            .as_ref()
            .ok_or("missing content")?
            .parts
            .as_ref()
            .ok_or("missing parts")?;
        let fc = parts[0].function_call.as_ref().ok_or("missing fc")?;
        assert_eq!(fc.name, "get_weather");
        assert_eq!(
            fc.args.as_ref().ok_or("missing args")?.get(),
            r#"{"city":"Tokyo"}"#
        );
        Ok(())
    }

    #[test]
    fn test_parse_stream_line_empty() {
        // A blank line is legitimately "not a data event" -> Ok(None).
        let line = "";
        let response = GeminiClient::parse_stream_line(line);
        assert!(matches!(response, Ok(None)));
    }

    #[test]
    fn test_parse_stream_line_invalid_json() {
        // A non-empty but unparseable line is a typed fault, not a dropped event.
        let line = "{invalid}";
        let response = GeminiClient::parse_stream_line(line);
        assert!(matches!(response, Err(LlmError::StreamParseError { .. })));
    }

    /// Regression: Gemini tool-call finish reasons must map to ToolUse.
    /// Previously TOOL_CALL and FUNCTION_CALL mapped to EndTurn incorrectly.
    #[test]
    fn test_regression_gemini_finish_reason_tool_call_maps_to_tool_use() {
        for reason in ["TOOL_CALL", "FUNCTION_CALL"] {
            assert_eq!(
                gemini_finish_reason_stop(reason).expect(reason),
                StopReason::ToolUse,
                "finish_reason '{reason}' should map to ToolUse"
            );
        }
    }

    /// Regression: every Gemini safety-family finish reason (the candidate
    /// was blocked or flagged for safety) maps to ContentFilter, and so does
    /// `LANGUAGE`, which is not safety but just as terminal.
    #[test]
    fn test_regression_gemini_safety_family_maps_to_content_filter() {
        for reason in [
            "SAFETY",
            "RECITATION",
            "BLOCKLIST",
            "PROHIBITED_CONTENT",
            "SPII",
            "IMAGE_SAFETY",
            "IMAGE_PROHIBITED_CONTENT",
            "IMAGE_RECITATION",
        ] {
            assert_eq!(
                gemini_finish_reason_stop(reason).expect(reason),
                StopReason::ContentFilter,
                "{reason}"
            );
        }
        assert_eq!(
            gemini_finish_reason_stop("LANGUAGE").expect("LANGUAGE"),
            StopReason::ContentFilter,
            "an unsupported language fails the turn instead of being retried"
        );
        assert_eq!(
            gemini_finish_reason_stop("STOP").expect("STOP"),
            StopReason::EndTurn
        );
        assert_eq!(
            gemini_finish_reason_stop("MAX_TOKENS").expect("MAX_TOKENS"),
            StopReason::MaxTokens
        );
    }

    /// A malformed or unexpected tool call, OTHER, and any unknown reason are
    /// not a natural end of turn: the response fails as incomplete.
    #[test]
    fn gemini_unexpected_finish_reasons_fail_as_incomplete() {
        for reason in [
            "MALFORMED_FUNCTION_CALL",
            "UNEXPECTED_TOOL_CALL",
            "TOO_MANY_TOOL_CALLS",
            "OTHER",
            "IMAGE_OTHER",
            "NO_IMAGE",
            "FINISH_REASON_UNSPECIFIED",
            "SOMETHING_NEW",
        ] {
            match gemini_finish_reason_stop(reason) {
                Err(LlmError::IncompleteResponse { message }) => {
                    assert!(message.contains(&format!("'{reason}'")), "{message}");
                }
                other => panic!("{reason}: expected IncompleteResponse, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn gemini_stream_with_malformed_tool_call_finish_fails_the_response() {
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"Calling"}]},"finishReason":"MALFORMED_FUNCTION_CALL"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":1}}"#,
            "",
        ]
        .join("\n");
        let (base_url, handle) = spawn_gemini_stream_stub(
            "gemini-3.5-flash",
            payload,
            Arc::new(Mutex::new(Vec::new())),
        )
        .await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );
        let events: Vec<LlmEvent> = client
            .stream(&request)
            .map(|event| event.expect("stream wrapper should convert errors to Done"))
            .collect()
            .await;
        handle.abort();
        match events.last() {
            Some(LlmEvent::Done {
                outcome:
                    LlmDoneOutcome::Error {
                        error: LlmError::IncompleteResponse { message },
                    },
            }) => assert!(message.contains("'MALFORMED_FUNCTION_CALL'"), "{message}"),
            other => panic!("expected Done{{Error{{IncompleteResponse}}}}, got {other:?}"),
        }
    }

    /// One stubbed stream through the real client: every event it yields.
    async fn gemini_stream_events(payload: String) -> Vec<LlmEvent> {
        let (base_url, handle) = spawn_gemini_stream_stub(
            "gemini-3.5-flash",
            payload,
            Arc::new(Mutex::new(Vec::new())),
        )
        .await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );
        let events: Vec<LlmEvent> = client
            .stream(&request)
            .map(|event| event.expect("stream wrapper should convert errors to Done"))
            .collect()
            .await;
        handle.abort();
        events
    }

    /// #1888: a prompt blocked by `promptFeedback.blockReason` streams no
    /// candidate and so no `finishReason`. Every block reason, `OTHER` and
    /// one this adapter does not know included, ends the response as a
    /// content filter, never as an incomplete stream that is retried.
    #[tokio::test]
    async fn gemini_stream_with_prompt_block_ends_as_content_filter() {
        for block_reason in [
            "SAFETY",
            "BLOCKLIST",
            "PROHIBITED_CONTENT",
            "IMAGE_SAFETY",
            "OTHER",
            "SOMETHING_NEW",
        ] {
            let payload = format!(
                "data: {{\"promptFeedback\":{{\"blockReason\":\"{block_reason}\"}},\"usageMetadata\":{{\"promptTokenCount\":3,\"totalTokenCount\":3}}}}\n"
            );
            let events = gemini_stream_events(payload).await;
            assert_eq!(
                done_success(&events),
                Some((
                    StopReason::ContentFilter,
                    Some(ProviderStopDetail::gemini(
                        GeminiStopStage::Prompt,
                        block_reason,
                        Vec::new(),
                    )),
                )),
                "{block_reason}: {:?}",
                events.last()
            );
        }
    }

    /// The last event's success outcome: its stop reason and provider detail.
    fn done_success(events: &[LlmEvent]) -> Option<(StopReason, Option<ProviderStopDetail>)> {
        match events.last()? {
            LlmEvent::Done {
                outcome:
                    LlmDoneOutcome::Success {
                        stop_reason,
                        stop_detail,
                        ..
                    },
            } => Some((*stop_reason, stop_detail.as_deref().cloned())),
            _ => None,
        }
    }

    /// #1888: the raw block reason and the blocked safety categories ride
    /// the stop's provider detail, so a SAFETY block and a BLOCKLIST block
    /// of the prompt, and of a candidate, can be told apart.
    #[tokio::test]
    async fn gemini_blocks_carry_their_raw_reason_and_blocked_categories() {
        let ratings = r#"[{"category":"HARM_CATEGORY_DANGEROUS_CONTENT","probability":"HIGH","blocked":true},{"category":"HARM_CATEGORY_HARASSMENT","probability":"NEGLIGIBLE"}]"#;
        let cases = [
            (
                format!(
                    "data: {{\"promptFeedback\":{{\"blockReason\":\"SAFETY\",\"safetyRatings\":{ratings}}}}}\n"
                ),
                ProviderStopDetail::gemini(
                    GeminiStopStage::Prompt,
                    "SAFETY",
                    vec!["HARM_CATEGORY_DANGEROUS_CONTENT".to_string()],
                ),
            ),
            (
                "data: {\"promptFeedback\":{\"blockReason\":\"BLOCKLIST\"}}\n".to_string(),
                ProviderStopDetail::gemini(GeminiStopStage::Prompt, "BLOCKLIST", Vec::new()),
            ),
            (
                format!(
                    "data: {{\"candidates\":[{{\"content\":{{\"parts\":[{{\"text\":\"Partial\"}}]}},\"finishReason\":\"SAFETY\",\"safetyRatings\":{ratings}}}]}}\n"
                ),
                ProviderStopDetail::gemini(
                    GeminiStopStage::Candidate,
                    "SAFETY",
                    vec!["HARM_CATEGORY_DANGEROUS_CONTENT".to_string()],
                ),
            ),
            (
                "data: {\"candidates\":[{\"finishReason\":\"BLOCKLIST\"}]}\n".to_string(),
                ProviderStopDetail::gemini(GeminiStopStage::Candidate, "BLOCKLIST", Vec::new()),
            ),
        ];
        let mut seen = Vec::new();
        for (payload, expected) in cases {
            let events = gemini_stream_events(payload).await;
            assert_eq!(
                done_success(&events),
                Some((StopReason::ContentFilter, Some(expected.clone()))),
                "{expected:?}"
            );
            assert!(
                !seen.contains(&expected),
                "details must differ: {expected:?}"
            );
            seen.push(expected);
        }
    }

    /// #1888: safety ratings are evidence, read best-effort, so a rating
    /// whose shape the adapter does not expect never fails the blocked
    /// chunk: the block still ends as a content filter with its raw reason.
    /// A rating counts only when `blocked` is JSON `true`, and only a string
    /// category is kept.
    #[tokio::test]
    async fn malformed_safety_ratings_never_fail_a_block() {
        let ratings = r#"[{"category":"HARM_CATEGORY_DANGEROUS_CONTENT","blocked":"yes"},{"category":7,"blocked":true},"not a rating",{"category":"HARM_CATEGORY_HARASSMENT","blocked":true}]"#;
        let kept = vec!["HARM_CATEGORY_HARASSMENT".to_string()];
        let cases = [
            (
                format!(
                    "data: {{\"promptFeedback\":{{\"blockReason\":\"SAFETY\",\"safetyRatings\":{ratings}}}}}\n"
                ),
                ProviderStopDetail::gemini(GeminiStopStage::Prompt, "SAFETY", kept.clone()),
            ),
            (
                format!(
                    "data: {{\"candidates\":[{{\"finishReason\":\"SAFETY\",\"safetyRatings\":{ratings}}}]}}\n"
                ),
                ProviderStopDetail::gemini(GeminiStopStage::Candidate, "SAFETY", kept),
            ),
            (
                "data: {\"promptFeedback\":{\"blockReason\":\"SAFETY\",\"safetyRatings\":\"none\"}}\n"
                    .to_string(),
                ProviderStopDetail::gemini(GeminiStopStage::Prompt, "SAFETY", Vec::new()),
            ),
        ];
        for (payload, expected) in cases {
            let events = gemini_stream_events(payload).await;
            assert_eq!(
                done_success(&events),
                Some((StopReason::ContentFilter, Some(expected.clone()))),
                "{expected:?}: {events:?}"
            );
        }
    }

    /// #1888: a Code Assist-wrapped prompt block unwraps to the same
    /// response and ends as a content filter with its prompt detail.
    #[tokio::test]
    async fn code_assist_wrapped_prompt_block_ends_as_content_filter() {
        let payload = concat!(
            r#"data: {"response":{"promptFeedback":{"blockReason":"SAFETY"}},"traceId":"t"}"#,
            "\n"
        )
        .to_string();
        let (base_url, handle) =
            spawn_code_assist_stream_stub(payload, Arc::new(Mutex::new(Vec::new()))).await;
        let client =
            GeminiClient::new_with_base_url(String::new(), base_url).with_code_assist_wire();
        let request = LlmRequest::new(
            "gemini-3.1-flash-lite-preview",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );
        let events: Vec<LlmEvent> = client
            .stream(&request)
            .map(|event| event.expect("stream wrapper should convert errors to Done"))
            .collect()
            .await;
        handle.abort();
        assert_eq!(
            done_success(&events),
            Some((
                StopReason::ContentFilter,
                Some(ProviderStopDetail::gemini(
                    GeminiStopStage::Prompt,
                    "SAFETY",
                    Vec::new(),
                )),
            )),
            "{:?}",
            events.last()
        );
    }

    /// Prompt feedback without a block reason (safety ratings only) leaves
    /// the candidate's `finishReason` in charge.
    #[tokio::test]
    async fn gemini_prompt_feedback_without_block_reason_keeps_the_finish_reason() {
        let payload = [
            r#"data: {"promptFeedback":{"safetyRatings":[{"category":"HARM_CATEGORY_HARASSMENT","probability":"NEGLIGIBLE"}]},"candidates":[{"content":{"parts":[{"text":"hello"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":1}}"#,
            "",
        ]
        .join("\n");
        let events = gemini_stream_events(payload).await;
        assert_eq!(
            done_success(&events),
            Some((StopReason::EndTurn, None)),
            "{:?}",
            events.last()
        );
    }

    /// Gemini finishes a candidate that calls a function with `STOP`, the
    /// same reason it gives a final answer: it has no finish reason of its
    /// own for a tool round. A response that yielded a function call and
    /// finishes with `STOP` is a tool-use stop, as the same turn is on the
    /// other providers: the stored assistant row then carries the stop of the
    /// round it is, and the turn's completion event says `tool_use`. The
    /// function call may arrive in the chunk that carries the finish reason
    /// or in an earlier one. A `STOP` with text only stays an end of turn.
    #[tokio::test]
    async fn a_stop_finish_after_a_function_call_is_a_tool_use_stop() {
        let function_call = r#"{"functionCall":{"name":"weather","args":{"city":"Oslo"}},"thoughtSignature":"opaque-signature"}"#;
        let one_chunk = format!(
            "data: {{\"candidates\":[{{\"content\":{{\"parts\":[{function_call}]}},\"finishReason\":\"STOP\"}}],\"usageMetadata\":{{\"promptTokenCount\":3,\"candidatesTokenCount\":4}}}}\n"
        );
        let two_chunks = format!(
            "data: {{\"candidates\":[{{\"content\":{{\"parts\":[{{\"text\":\"Looking it up.\"}},{function_call}]}}}}]}}\n\
             data: {{\"candidates\":[{{\"finishReason\":\"STOP\"}}],\"usageMetadata\":{{\"promptTokenCount\":3,\"candidatesTokenCount\":4}}}}\n"
        );
        for (shape, payload) in [
            ("the call beside the finish reason", one_chunk),
            ("the call in an earlier chunk", two_chunks),
        ] {
            let events = gemini_stream_events(payload).await;
            let calls = events
                .iter()
                .filter(|event| matches!(event, LlmEvent::ToolCallComplete { .. }))
                .count();
            assert_eq!(calls, 1, "{shape}: the fixture yields its function call");
            assert_eq!(
                done_success(&events),
                Some((StopReason::ToolUse, None)),
                "{shape}: {:?}",
                events.last()
            );
        }

        let text_only = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"done\"}]},\"finishReason\":\"STOP\"}]}\n";
        let events = gemini_stream_events(text_only.to_string()).await;
        assert_eq!(
            done_success(&events),
            Some((StopReason::EndTurn, None)),
            "a STOP with no function call stays an end of turn: {:?}",
            events.last()
        );
    }

    /// Where a function call's arguments go: the value read of them is
    /// handed to the stream adapter, which refuses arguments that use a key
    /// the JSON layer reserves for itself. The call is reported as refused,
    /// with the size of its arguments, and its block holds neither the
    /// arguments nor an empty object.
    ///
    /// Arguments in which the layer's own token is the first key of an
    /// object never reach that value: the response fails as one that is
    /// not JSON.
    #[tokio::test]
    async fn a_function_call_with_a_reserved_key_in_its_arguments_is_reported_refused() {
        use meerkat_core::AgentLlmClient as _;

        fn payload(arguments: &str) -> String {
            format!(
                "data: {{\"candidates\":[{{\"content\":{{\"parts\":[{{\"functionCall\":{{\"name\":\"weather\",\"args\":{arguments}}}}}]}},\"finishReason\":\"STOP\"}}],\"usageMetadata\":{{\"promptTokenCount\":3,\"candidatesTokenCount\":4}}}}\n"
            )
        }

        let refused = r#"{"city":"Oslo","$serde_json::private::RawValue":"{}"}"#;
        let (base_url, handle) = spawn_gemini_stream_stub(
            "gemini-3.5-flash",
            payload(refused),
            Arc::new(Mutex::new(Vec::new())),
        )
        .await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);
        let result = meerkat_llm_core::LlmClientAdapter::new(
            Arc::new(client),
            "gemini-3.5-flash".to_string(),
        )
        .stream_response(
            &[Message::User(UserMessage::text("hello".to_string()))],
            &[],
            1024,
            None,
            None,
        )
        .await
        .expect("the response is assembled");
        handle.abort();
        let [reported] = result.refused_tool_arguments() else {
            panic!("one refused call: {:?}", result.refused_tool_arguments());
        };
        assert_eq!(
            reported.refusal(),
            &meerkat_core::ToolArgumentsRefusal::ReservedKey
        );
        assert_eq!(reported.arguments_bytes(), refused.len());
        let [AssistantBlock::ToolUse { id, args, .. }] = result.blocks() else {
            panic!("one tool-use block: {:?}", result.blocks());
        };
        assert_eq!(reported.tool_use_id(), id.as_str());
        assert_eq!(args.get(), "null");

        let own_token = r#"{"$serde_json::private::RawValue":"{\"city\":\"Oslo\"}"}"#;
        let events = gemini_stream_events(payload(own_token)).await;
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, LlmEvent::ToolCallComplete { .. })),
            "no call is handed on: {events:?}"
        );
        assert!(
            matches!(
                events.last(),
                Some(LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error {
                        error: LlmError::StreamParseError { message },
                    },
                }) if message.contains("invalid Gemini SSE data event JSON")
            ),
            "the response fails as one that is not JSON: {:?}",
            events.last()
        );
    }

    /// Exercise provider parsing, block assembly, durable serialization, replay
    /// projection and the actual next HTTP request together.
    async fn function_call_id_roundtrip(chunks: Vec<Vec<Value>>) -> (Vec<AssistantBlock>, Value) {
        use std::fmt::Write as _;

        let mut payload = String::new();
        for parts in chunks {
            writeln!(
                payload,
                "data: {}",
                json!({"candidates": [{"content": {"parts": parts}}]})
            )
            .expect("write to a String");
        }
        payload.push_str("data: {\"candidates\":[{\"finishReason\":\"STOP\"}]}\n");
        let events = gemini_stream_events(payload).await;
        let mut assembler = meerkat_llm_core::BlockAssembler::new();
        let mut results = Vec::new();
        for event in events {
            if let LlmEvent::ToolCallComplete {
                id,
                name,
                args,
                meta,
            } = event
            {
                results.push(ToolResult::new(id.clone(), args["city"].to_string(), false));
                assembler
                    .on_tool_call_complete(
                        id,
                        name,
                        serde_json::value::to_raw_value(&args).unwrap(),
                        meta,
                    )
                    .unwrap();
            }
        }
        let blocks = assembler.finalize();
        assert!(
            !blocks.is_empty(),
            "fixture must produce tool calls through the real stream"
        );
        // Results may finish in another order, including calls to the same tool.
        results.reverse();
        let messages = vec![
            Message::User(UserMessage::text("Look up the cities")),
            Message::BlockAssistant(BlockAssistantMessage::new(
                blocks.clone(),
                StopReason::ToolUse,
            )),
            Message::tool_results(results),
        ];
        let messages = serde_json::from_value(serde_json::to_value(messages).unwrap()).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"done\"}]},\"finishReason\":\"STOP\"}]}\n";
        let (base_url, server) =
            spawn_gemini_stream_stub("gemini-3.5-flash", response.into(), Arc::clone(&seen)).await;
        let client = GeminiClient::new_with_base_url("test-key".into(), base_url);
        let request = LlmRequest::new("gemini-3.5-flash", messages);
        let events = client.stream(&request).collect::<Vec<_>>().await;
        server.abort();
        assert!(events.iter().all(Result::is_ok));
        let bodies = seen.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        (blocks, bodies[0].clone())
    }

    #[tokio::test]
    async fn native_function_call_ids_survive_parallel_replay_and_match_results() {
        let (blocks, body) = function_call_id_roundtrip(vec![vec![
            json!({"functionCall": {"id": "native-A", "name": "weather", "args": {"city": "Oslo"}},
                   "thoughtSignature": "opaque-signature"}),
            json!({"functionCall": {"id": "native-B", "name": "weather", "args": {"city": "Paris"}}}),
        ]]).await;
        let first = &body["contents"][1]["parts"][0];
        let second = &body["contents"][1]["parts"][1];
        assert_eq!(first["functionCall"]["id"], "native-A");
        assert_eq!(second["functionCall"]["id"], "native-B");
        assert!(first["functionCall"].get("provider_id").is_none());
        assert!(second["functionCall"].get("provider_id").is_none());
        assert_eq!(first["thoughtSignature"], "opaque-signature");
        assert!(second.get("thoughtSignature").is_none());
        let responses = body["contents"][2]["parts"].as_array().unwrap();
        assert_eq!(responses[0]["functionResponse"]["id"], "native-B");
        assert_eq!(responses[1]["functionResponse"]["id"], "native-A");
        assert!(
            responses
                .iter()
                .all(|part| part["functionResponse"].get("provider_id").is_none())
        );
        assert_eq!(
            responses[0]["functionResponse"]["response"],
            json!({"output": "\"Paris\""})
        );
        assert!(
            responses
                .iter()
                .all(|part| part.get("thoughtSignature").is_none())
        );
        assert!(
            matches!(&blocks[0], AssistantBlock::ToolUse { meta: Some(meta), .. }
            if matches!(meta.as_ref(), ProviderMeta::GeminiFunctionCall { provider_id, thought_signature }
                if provider_id == "native-A" && thought_signature.as_deref() == Some("opaque-signature")))
        );
        let stored = serde_json::to_value(&blocks[0]).unwrap();
        assert_eq!(stored["data"]["id"], "fc_0");
        assert_eq!(stored["data"]["meta"]["provider_id"], "native-A");
        assert!(stored["data"]["meta"].get("id").is_none());
    }

    #[tokio::test]
    async fn generated_correlation_ids_are_never_replayed_as_provider_ids() {
        let (blocks, body) = function_call_id_roundtrip(vec![vec![
            json!({"functionCall": {"name": "weather", "args": {"city": "Oslo"}},
                   "thoughtSignature": "legacy-signature"}),
            json!({"functionCall": {"name": "weather", "args": {"city": "Paris"}}}),
        ]])
        .await;
        let calls = body["contents"][1]["parts"].as_array().unwrap();
        let responses = body["contents"][2]["parts"].as_array().unwrap();
        assert!(
            calls
                .iter()
                .all(|part| part["functionCall"].get("id").is_none())
        );
        assert!(
            responses
                .iter()
                .all(|part| part["functionResponse"].get("id").is_none())
        );
        assert_eq!(calls[0]["thoughtSignature"], "legacy-signature");
        assert!(matches!(&blocks[0], AssistantBlock::ToolUse { id, .. } if id == "fc_0"));
        assert!(matches!(&blocks[1], AssistantBlock::ToolUse { id, .. } if id == "fc_1"));
    }

    #[tokio::test]
    async fn pre_native_id_persisted_messages_load_and_replay_without_invented_ids() {
        // Synthetic persisted JSON derived from the writer/type definitions at
        // v0.9.4 e91835c5fea0170d0dfc1d297d70269234fd4a16 and pre-#1936
        // 169a89905500a25ef34c62d26f772724cd40e194, not emitted by today's writer
        // or captured by executing either historical binary. Those versions
        // stored only signature metadata or no metadata, never a native ID.
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/pre_native_id_messages.json"
        ))
        .unwrap();
        for explicit_null_meta in [false, true] {
            let mut persisted = fixture.clone();
            if explicit_null_meta {
                persisted[1]["blocks"][1]["data"]["meta"] = Value::Null;
            }
            let messages: Vec<Message> = serde_json::from_value(persisted).unwrap();
            let Message::BlockAssistant(assistant) = &messages[1] else {
                panic!("legacy assistant row must load");
            };
            assert!(matches!(
                &assistant.blocks[0],
                AssistantBlock::ToolUse { id, meta: Some(meta), .. }
                    if id == "fc_0" && matches!(meta.as_ref(),
                        ProviderMeta::Gemini { thought_signature }
                            if thought_signature == "legacy-signature")
            ));
            assert!(matches!(
                &assistant.blocks[1],
                AssistantBlock::ToolUse { id, meta: None, .. } if id == "fc_1"
            ));
            let stored = serde_json::to_value(&messages).unwrap();
            assert_eq!(stored[1]["blocks"], fixture[1]["blocks"]);
            assert_eq!(stored[2]["results"], fixture[2]["results"]);

            let seen = Arc::new(Mutex::new(Vec::new()));
            let response = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"done\"}]},\"finishReason\":\"STOP\"}]}\n";
            let (base_url, server) =
                spawn_gemini_stream_stub("gemini-3.5-flash", response.into(), Arc::clone(&seen))
                    .await;
            let client = GeminiClient::new_with_base_url("test-key".into(), base_url);
            let request = LlmRequest::new("gemini-3.5-flash", messages);
            let events = client.stream(&request).collect::<Vec<_>>().await;
            server.abort();
            assert!(events.iter().all(Result::is_ok));
            let bodies = seen.lock().unwrap();
            assert_eq!(bodies.len(), 1);
            let calls = bodies[0]["contents"][1]["parts"].as_array().unwrap();
            let responses = bodies[0]["contents"][2]["parts"].as_array().unwrap();
            assert_eq!(calls.len(), 2);
            assert_eq!(responses.len(), 2);
            assert_eq!(calls[0]["thoughtSignature"], "legacy-signature");
            assert!(calls[1].get("thoughtSignature").is_none());
            assert_eq!(
                calls[0]["functionCall"]["args"],
                fixture[1]["blocks"][0]["data"]["args"]
            );
            assert_eq!(responses[0]["functionResponse"]["name"], "time_zone");
            assert_eq!(responses[1]["functionResponse"]["name"], "weather");
            assert_eq!(
                responses[0]["functionResponse"]["response"],
                json!({"output": "UTC+09:00"})
            );
            assert_eq!(
                responses[1]["functionResponse"]["response"],
                json!({"output": "Clear, 12 C"})
            );
            assert!(
                calls
                    .iter()
                    .all(|part| part["functionCall"].get("id").is_none())
            );
            assert!(
                responses
                    .iter()
                    .all(|part| part["functionResponse"].get("id").is_none())
            );
            assert!(
                responses
                    .iter()
                    .all(|part| part.get("thoughtSignature").is_none())
            );
        }
    }

    #[tokio::test]
    async fn mixed_native_and_generated_ids_stay_distinct_across_stream_chunks() {
        let (blocks, body) = function_call_id_roundtrip(vec![
            vec![json!({"functionCall": {"name": "weather", "args": {"city": "Oslo"}}})],
            vec![json!({"functionCall": {"id": "fc_0", "name": "weather", "args": {"city": "Paris"}}})],
        ]).await;
        assert!(
            matches!(&blocks[0], AssistantBlock::ToolUse { id, meta: None, .. } if id == "fc_0")
        );
        assert!(
            matches!(&blocks[1], AssistantBlock::ToolUse { id, meta: Some(_), .. } if id == "fc_1")
        );
        let calls = body["contents"][1]["parts"].as_array().unwrap();
        assert!(calls[0]["functionCall"].get("id").is_none());
        assert_eq!(calls[1]["functionCall"]["id"], "fc_0");
        let responses = body["contents"][2]["parts"].as_array().unwrap();
        assert_eq!(responses[0]["functionResponse"]["id"], "fc_0");
        assert!(responses[1]["functionResponse"].get("id").is_none());
        assert_eq!(
            responses[0]["functionResponse"]["response"],
            json!({"output": "\"Paris\""})
        );
    }

    /// Regression: Multiple tool calls to the same tool must get unique IDs.
    /// Previously, IDs were set to the tool name, causing collisions when
    /// the same tool was called multiple times (e.g., two "search" calls
    /// both got id="search", breaking tool-result correlation).
    #[test]
    fn test_regression_gemini_tool_call_ids_must_be_unique() {
        // Simulate the ID generation logic from streaming
        let mut tool_call_index: u32 = 0;

        // Simulate 3 calls to "search" tool
        let tool_names = ["search", "search", "search"];
        let mut generated_ids = Vec::new();

        for _name in tool_names {
            let id = format!("fc_{tool_call_index}");
            tool_call_index += 1;
            generated_ids.push(id);
        }

        // All IDs must be unique
        assert_eq!(generated_ids[0], "fc_0");
        assert_eq!(generated_ids[1], "fc_1");
        assert_eq!(generated_ids[2], "fc_2");

        // Verify no duplicates
        let mut seen = std::collections::HashSet::new();
        for id in &generated_ids {
            assert!(
                seen.insert(id.clone()),
                "Duplicate tool call ID found: {id}"
            );
        }
    }

    /// Regression: Tool call IDs must be unique across mixed tool types.
    #[test]
    fn test_regression_gemini_tool_call_ids_unique_across_different_tools() {
        let mut tool_call_index: u32 = 0;

        // Simulate mixed tool calls
        let tool_names = ["search", "write_file", "search", "read_file"];
        let mut id_to_name = Vec::new();

        for name in tool_names {
            let id = format!("fc_{tool_call_index}");
            tool_call_index += 1;
            id_to_name.push((id, name));
        }

        // Each call gets a unique ID regardless of tool name
        assert_eq!(id_to_name[0], ("fc_0".to_string(), "search"));
        assert_eq!(id_to_name[1], ("fc_1".to_string(), "write_file"));
        assert_eq!(id_to_name[2], ("fc_2".to_string(), "search")); // Second search gets fc_2
        assert_eq!(id_to_name[3], ("fc_3".to_string(), "read_file"));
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

    const PINNED_GEMINI: [(&str, &str, &str); 2] = [
        (
            "review",
            r#"{"additionalProperties":false,"properties":{"general_comments":{"items":{"type":"string"},"type":"array"},"inline_comments":{"items":{"additionalProperties":false,"properties":{"category":{"enum":["bug","security","performance","style","docs"],"type":"string"},"confidence":{"maximum":1,"minimum":0,"type":"number"},"line":{"minimum":1,"type":"integer"},"message":{"type":"string"},"path":{"type":"string"}},"required":["path","line","category","message","confidence"],"type":"object"},"type":"array"},"verdict":{"enum":["approve","request_changes","comment"],"type":"string"}},"required":["verdict","inline_comments"],"type":"object"}"#,
            "[]",
        ),
        (
            "constraints",
            r#"{"properties":{"choice":{"oneOf":[{"format":"int64","type":"string"},{"minimum":1,"type":"integer"}]},"count":{"exclusiveMaximum":100,"format":"uint32","minimum":0,"type":["integer","null"]},"ids":{"items":{"format":"uuid","type":"string"},"maxItems":5,"minItems":2,"type":"array","uniqueItems":true},"meta":{"minProperties":1,"properties":{"a":{"minLength":1,"pattern":"^a","type":"string"}},"propertyNames":{"pattern":"^a$"},"required":[],"type":"object"},"not_x":{"not":{"const":"x"},"type":"string"},"score":{"description":"Score.","maximum":1,"minimum":0,"multipleOf":0.01,"type":"number"}},"required":["score","count","ids","choice","meta","not_x"],"type":"object"}"#,
            r#"[{"provider":"gemini","path":"/properties/count/exclusiveMaximum","message":"Keyword 'exclusiveMaximum' may be ignored by Gemini responseJsonSchema"},{"provider":"gemini","path":"/properties/ids/uniqueItems","message":"Keyword 'uniqueItems' may be ignored by Gemini responseJsonSchema"},{"provider":"gemini","path":"/properties/meta/minProperties","message":"Keyword 'minProperties' may be ignored by Gemini responseJsonSchema"},{"provider":"gemini","path":"/properties/meta/propertyNames","message":"Keyword 'propertyNames' may be ignored by Gemini responseJsonSchema"},{"provider":"gemini","path":"/properties/meta/properties/a/minLength","message":"Keyword 'minLength' may be ignored by Gemini responseJsonSchema"},{"provider":"gemini","path":"/properties/meta/properties/a/pattern","message":"Keyword 'pattern' may be ignored by Gemini responseJsonSchema"},{"provider":"gemini","path":"/properties/meta/propertyNames/pattern","message":"Keyword 'pattern' may be ignored by Gemini responseJsonSchema"},{"provider":"gemini","path":"/properties/not_x/not","message":"Keyword 'not' may be ignored by Gemini responseJsonSchema"},{"provider":"gemini","path":"/properties/score/multipleOf","message":"Keyword 'multipleOf' may be ignored by Gemini responseJsonSchema"}]"#,
        ),
    ];

    #[test]
    fn structured_output_schema_pins_are_byte_identical() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = GeminiClient::new("test-key".to_string());
        for (name, expected_schema, expected_warnings) in PINNED_GEMINI {
            let raw = match name {
                "review" => pinned_review_schema(),
                _ => pinned_constraint_schema(),
            };
            let output_schema = OutputSchema::new(raw)?;
            let compiled = client.compile_schema(&output_schema)?;
            let request = LlmRequest::new(
                "gemini-3-pro-preview",
                vec![Message::User(UserMessage::text("extract".to_string()))],
            )
            .with_gemini_tag_merge(|t| t.structured_output = Some(output_schema.clone()));
            let body = client.build_request_body(&request)?;
            let slot = &body["generationConfig"]["responseJsonSchema"];
            assert_eq!(slot, &compiled.schema, "{name}");
            assert_eq!(slot.to_string(), expected_schema, "{name}");
            assert_eq!(
                serde_json::to_string(&compiled.warnings)?,
                expected_warnings,
                "{name}"
            );
        }
        Ok(())
    }

    #[test]
    fn test_build_request_body_with_structured_output() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "age": {"type": "integer"}
            },
            "required": ["name", "age"]
        });

        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| {
            t.structured_output = serde_json::from_value::<OutputSchema>(serde_json::json!({
                "schema": schema,
                "name": "person",
                "strict": true
            }))
            .ok();
        });

        let body = client.build_request_body(&request)?;

        let gen_config = body
            .get("generationConfig")
            .ok_or("missing generationConfig")?;
        assert_eq!(gen_config["responseMimeType"], "application/json");
        assert!(gen_config.get("responseJsonSchema").is_some());

        let response_schema = &gen_config["responseJsonSchema"];
        assert_eq!(response_schema["type"], "object");
        assert!(response_schema.get("properties").is_some());
        Ok(())
    }

    #[test]
    fn test_build_request_body_serializes_inline_video_user_content()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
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
        let contents = body["contents"].as_array().ok_or("missing contents")?;
        let parts = contents[0]["parts"].as_array().ok_or("missing parts")?;
        assert_eq!(parts[0]["inlineData"]["mimeType"], "video/mp4");
        assert_eq!(parts[0]["inlineData"]["data"], "AAAA");
        Ok(())
    }

    #[test]
    fn test_build_request_body_serializes_uri_video_user_content()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 12_000,
                    data: meerkat_core::VideoData::Uri {
                        uri: "https://example.com/timeline.mp4".to_string(),
                    },
                },
            ]))],
        );

        let body = client.build_request_body(&request)?;
        let contents = body["contents"].as_array().ok_or("missing contents")?;
        let parts = contents[0]["parts"].as_array().ok_or("missing parts")?;
        assert_eq!(parts[0]["fileData"]["mimeType"], "video/mp4");
        assert_eq!(
            parts[0]["fileData"]["fileUri"],
            "https://example.com/timeline.mp4"
        );
        Ok(())
    }

    #[tokio::test]
    async fn google_genai_registers_gcs_video_refs_before_stream()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen_generate = Arc::new(Mutex::new(Vec::new()));
        let seen_register = Arc::new(Mutex::new(Vec::new()));
        let seen_get = Arc::new(Mutex::new(Vec::new()));
        let seen_auth = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"saw video"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":4}}"#,
            "",
        ]
        .join("\n");
        let register_response = json!({
            "files": [{
                "name": "files/registered-video",
                "uri": "https://generativelanguage.googleapis.com/v1beta/files/registered-video",
                "mimeType": "video/mp4",
                "state": "ACTIVE"
            }]
        });
        let (base_url, handle) =
            spawn_gemini_registering_stream_stub(GeminiRegisteringStreamStubConfig {
                model: "gemini-3.5-flash",
                payload,
                register_response,
                get_responses: Arc::new(Mutex::new(Vec::new())),
                seen_generate: seen_generate.clone(),
                seen_register: seen_register.clone(),
                seen_get: seen_get.clone(),
                seen_register_authorization: seen_auth.clone(),
            })
            .await;
        let client = GeminiClient::new_with_base_url(String::new(), base_url)
            .with_authorizer(Arc::new(TestBearerAuthorizer))
            .with_google_backend_kind(GoogleBackendKind::GoogleGenAi);
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 12_000,
                    data: meerkat_core::VideoData::Uri {
                        uri: "gs://bucket/camera-timeline.mp4".to_string(),
                    },
                },
            ]))],
        );

        let mut stream = client.stream(&request);
        while let Some(event) = stream.next().await {
            if matches!(event?, LlmEvent::Done { .. }) {
                break;
            }
        }
        handle.abort();

        let register_bodies = seen_register.lock().expect("register mutex");
        assert_eq!(register_bodies.len(), 1);
        assert_eq!(
            register_bodies[0]["uris"][0],
            "gs://bucket/camera-timeline.mp4"
        );
        let auth_headers = seen_auth.lock().expect("auth mutex");
        assert_eq!(auth_headers[0].as_deref(), Some("Bearer test-token"));
        assert!(
            seen_get.lock().expect("seen get mutex").is_empty(),
            "ACTIVE register response should not require files.get polling"
        );

        let generate_bodies = seen_generate.lock().expect("generate mutex");
        let parts = generate_bodies[0]["contents"][0]["parts"]
            .as_array()
            .ok_or("missing generate parts")?;
        assert_eq!(
            parts[0]["fileData"]["fileUri"],
            "https://generativelanguage.googleapis.com/v1beta/files/registered-video"
        );
        assert_eq!(parts[0]["fileData"]["mimeType"], "video/mp4");
        Ok(())
    }

    #[tokio::test]
    async fn google_genai_api_key_rejects_gcs_video_refs_without_bearer_registration_auth()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"should not be called"}]},"finishReason":"STOP"}]}"#,
            "",
        ]
        .join("\n");
        let (base_url, handle) =
            spawn_gemini_stream_stub("gemini-3.5-flash", payload, seen.clone()).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url)
            .with_google_backend_kind(GoogleBackendKind::GoogleGenAi);
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 12_000,
                    data: meerkat_core::VideoData::Uri {
                        uri: "gs://bucket/camera-timeline.mp4".to_string(),
                    },
                },
            ]))],
        );

        let mut stream = client.stream(&request);
        let event = stream
            .next()
            .await
            .ok_or("stream ended without terminal error event")??;
        handle.abort();

        match event {
            LlmEvent::Done {
                outcome:
                    LlmDoneOutcome::Error {
                        error: LlmError::InvalidRequest { message },
                    },
                ..
            } => {
                assert!(message.contains("require Google bearer auth"));
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(
            seen.lock().expect("seen mutex").is_empty(),
            "generateContent should not be called when registration auth is missing"
        );
        Ok(())
    }

    #[tokio::test]
    async fn google_genai_polls_registered_gcs_video_until_active()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen_generate = Arc::new(Mutex::new(Vec::new()));
        let seen_register = Arc::new(Mutex::new(Vec::new()));
        let seen_get = Arc::new(Mutex::new(Vec::new()));
        let seen_auth = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"saw video after polling"}]},"finishReason":"STOP"}]}"#,
            "",
        ]
        .join("\n");
        let register_response = json!({
            "files": [{
                "name": "files/registered-video",
                "uri": "https://generativelanguage.googleapis.com/v1beta/files/registered-video",
                "mimeType": "video/mp4",
                "state": "PROCESSING"
            }]
        });
        let get_responses = Arc::new(Mutex::new(vec![json!({
            "name": "files/registered-video",
            "uri": "https://generativelanguage.googleapis.com/v1beta/files/registered-video",
            "mimeType": "video/mp4",
            "state": "ACTIVE"
        })]));
        let (base_url, handle) =
            spawn_gemini_registering_stream_stub(GeminiRegisteringStreamStubConfig {
                model: "gemini-3.5-flash",
                payload,
                register_response,
                get_responses,
                seen_generate: seen_generate.clone(),
                seen_register: seen_register.clone(),
                seen_get: seen_get.clone(),
                seen_register_authorization: seen_auth,
            })
            .await;
        let client = GeminiClient::new_with_base_url(String::new(), base_url)
            .with_authorizer(Arc::new(TestBearerAuthorizer))
            .with_google_backend_kind(GoogleBackendKind::GoogleGenAi);
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 12_000,
                    data: meerkat_core::VideoData::Uri {
                        uri: "gs://bucket/camera-timeline.mp4".to_string(),
                    },
                },
            ]))],
        );

        let mut stream = client.stream(&request);
        while let Some(event) = stream.next().await {
            if matches!(event?, LlmEvent::Done { .. }) {
                break;
            }
        }
        handle.abort();

        assert_eq!(seen_register.lock().expect("register mutex").len(), 1);
        assert_eq!(
            seen_get.lock().expect("seen get mutex").as_slice(),
            &["files/registered-video".to_string()]
        );
        let generate_bodies = seen_generate.lock().expect("generate mutex");
        assert_eq!(
            generate_bodies[0]["contents"][0]["parts"][0]["fileData"]["fileUri"],
            "https://generativelanguage.googleapis.com/v1beta/files/registered-video"
        );
        Ok(())
    }

    #[tokio::test]
    async fn google_genai_image_generation_registers_gcs_projected_video_refs()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen_generate = Arc::new(Mutex::new(Vec::new()));
        let seen_register = Arc::new(Mutex::new(Vec::new()));
        let seen_get = Arc::new(Mutex::new(Vec::new()));
        let seen_auth = Arc::new(Mutex::new(Vec::new()));
        let response = json!({
            "responseId": "gem_resp_1",
            "candidates": [{
                "content": {
                    "parts": [{
                        "inlineData": {
                            "mimeType": "image/png",
                            "data": "aGVsbG8="
                        }
                    }]
                },
                "finishReason": "STOP"
            }]
        });
        let register_response = json!({
            "files": [{
                "name": "files/registered-video",
                "uri": "https://generativelanguage.googleapis.com/v1beta/files/registered-video",
                "mimeType": "video/mp4",
                "state": "ACTIVE"
            }]
        });
        let (base_url, handle) = spawn_gemini_registering_image_stub(
            "gemini-2.5-flash-image",
            response,
            register_response,
            seen_generate.clone(),
            seen_register.clone(),
            seen_get.clone(),
            seen_auth.clone(),
        )
        .await;
        let client = GeminiClient::new_with_base_url(String::new(), base_url)
            .with_authorizer(Arc::new(TestBearerAuthorizer))
            .with_google_backend_kind(GoogleBackendKind::GoogleGenAi);
        let mut request = gemini_image_executor_request_json();
        request.projected_messages = vec![Message::User(UserMessage::with_blocks(vec![
            ContentBlock::Video {
                media_type: "video/mp4".to_string(),
                duration_ms: 12_000,
                data: meerkat_core::VideoData::Uri {
                    uri: "gs://bucket/camera-timeline.mp4".to_string(),
                },
            },
            ContentBlock::Text {
                text: "Use this video as context.".to_string(),
            },
        ]))];

        let output = client.execute_image_generation(request).await?;
        handle.abort();

        assert!(matches!(
            output.terminal_observation,
            ImageProviderTerminalObservation::Generated
        ));
        assert_eq!(seen_register.lock().expect("register mutex").len(), 1);
        assert_eq!(
            seen_register.lock().expect("register mutex")[0]["uris"][0],
            "gs://bucket/camera-timeline.mp4"
        );
        assert_eq!(
            seen_auth.lock().expect("auth mutex")[0].as_deref(),
            Some("Bearer test-token")
        );
        assert!(
            seen_get.lock().expect("seen get mutex").is_empty(),
            "ACTIVE register response should not require files.get polling"
        );
        let generate_bodies = seen_generate.lock().expect("generate mutex");
        assert_eq!(
            generate_bodies[0]["contents"][0]["parts"][0]["fileData"]["fileUri"],
            "https://generativelanguage.googleapis.com/v1beta/files/registered-video"
        );
        // A projected transcript changes the contents alone: the generation
        // config stays the image modality and the image config.
        assert_eq!(
            generate_bodies[0]["generationConfig"],
            json!({
                "responseModalities": ["IMAGE"],
                "imageConfig": {
                    "aspectRatio": "16:9"
                }
            })
        );
        Ok(())
    }

    #[tokio::test]
    async fn vertex_gcs_video_refs_stream_without_files_registration()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"saw vertex video"}]},"finishReason":"STOP"}]}"#,
            "",
        ]
        .join("\n");
        let (base_url, handle) =
            spawn_gemini_stream_stub("gemini-3.5-flash", payload, seen.clone()).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url)
            .with_google_backend_kind(GoogleBackendKind::VertexAi);
        let request = LlmRequest::new(
            "gemini-3.5-flash",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Video {
                    media_type: "video/mp4".to_string(),
                    duration_ms: 12_000,
                    data: meerkat_core::VideoData::Uri {
                        uri: "gs://bucket/camera-timeline.mp4".to_string(),
                    },
                },
            ]))],
        );

        let mut stream = client.stream(&request);
        while let Some(event) = stream.next().await {
            if matches!(event?, LlmEvent::Done { .. }) {
                break;
            }
        }
        handle.abort();

        let bodies = seen.lock().expect("seen mutex");
        assert_eq!(
            bodies[0]["contents"][0]["parts"][0]["fileData"]["fileUri"],
            "gs://bucket/camera-timeline.mp4"
        );
        Ok(())
    }

    /// CHARACTERIZATION of today's request, not an endorsement of the route.
    ///
    /// The streaming request the adapter builds today for the `vertex_ai`
    /// backend kind when an authorizer signs it: the shape a Google identity
    /// gives the client, which a stub stands for here. One request goes to a
    /// local stub, which records it.
    ///
    /// What is recorded: the Gemini developer-API streaming request sent to
    /// the configured base URL.
    /// `POST {base_url}/v1beta/models/{model}:streamGenerateContent?alt=sse`,
    /// the credential in the authorizer's `Authorization` header alone (no
    /// `x-goog-api-key`), and the public generateContent body (`contents` at
    /// the top level, no wrapper).
    ///
    /// This row claims nothing about what a Vertex host accepts. It exists so
    /// that a change of this request shape is seen.
    #[tokio::test]
    async fn today_the_vertex_backend_kind_streams_the_developer_api_request_no_claim_about_vertex()
    -> Result<(), Box<dyn std::error::Error>> {
        use axum::{
            body::Bytes,
            http::{Method, Uri},
        };

        const MODEL: &str = "gemini-3.5-flash";

        type Recorded = Arc<Mutex<Vec<(Method, Uri, HeaderMap, Value)>>>;
        let recorded: Recorded = Arc::default();
        let recorder = Arc::clone(&recorded);
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"recorded"}]},"finishReason":"STOP"}]}"#,
            "",
        ]
        .join("\n");
        let app = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let recorder = Arc::clone(&recorder);
                let payload = payload.clone();
                async move {
                    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    recorder
                        .lock()
                        .expect("recorder")
                        .push((method, uri, headers, body));
                    ([("content-type", "text/event-stream")], payload)
                }
            },
        );
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the local stub");
        let base_url = format!("http://{}", listener.local_addr().expect("local addr"));
        let handle = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve the local stub");
        });

        let client = GeminiClient::new_with_base_url(String::new(), base_url)
            .with_authorizer(Arc::new(TestBearerAuthorizer))
            .with_google_backend_kind(GoogleBackendKind::VertexAi);
        let request = LlmRequest::new(MODEL, vec![Message::User(UserMessage::text("hello"))]);
        let mut stream = client.stream(&request);
        while let Some(event) = stream.next().await {
            if matches!(event?, LlmEvent::Done { .. }) {
                break;
            }
        }
        drop(stream);
        handle.abort();

        let recorded = recorded.lock().expect("recorded");
        assert_eq!(recorded.len(), 1, "one request reaches the stub");
        let (method, uri, headers, body) = &recorded[0];
        let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());

        // The method, the whole path and the query: the developer API's, with
        // no project, location or publisher in it.
        assert_eq!(method, Method::POST);
        assert_eq!(
            uri.path(),
            format!("/v1beta/models/{MODEL}:streamGenerateContent")
        );
        assert_eq!(uri.query(), Some("alt=sse"));

        // The credential is the authorizer's bearer, and nothing else.
        assert_eq!(header("authorization"), Some("Bearer test-token"));
        assert!(headers.get("x-goog-api-key").is_none());

        // The body is the public generateContent body.
        assert!(body.get("contents").is_some(), "{body}");
        assert!(body.get("request").is_none(), "{body}");
        Ok(())
    }

    #[test]
    fn test_build_request_body_rejects_video_tool_results() {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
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
    fn test_build_request_body_with_structured_output_preserves_schema_keywords()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());

        // Schema keywords supported by Gemini responseJsonSchema should be preserved.
        let schema = serde_json::json!({
            "type": "object",
            "$defs": {
                "Address": {"type": "object"}
            },
            "$ref": "#/$defs/Address",
            "anyOf": [
                {"type": "object"},
                {"type": "null"}
            ],
            "properties": {
                "name": {"type": "string"}
            },
            "additionalProperties": false
        });

        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| {
            t.structured_output =
                serde_json::from_value::<OutputSchema>(serde_json::json!({"schema": schema})).ok();
        });

        let body = client.build_request_body(&request)?;

        let gen_config = body
            .get("generationConfig")
            .ok_or("missing generationConfig")?;
        let response_schema = &gen_config["responseJsonSchema"];

        // These should be preserved
        assert!(response_schema.get("$defs").is_some());
        assert_eq!(response_schema["$ref"], "#/$defs/Address");
        assert!(response_schema.get("anyOf").is_some());
        assert_eq!(response_schema["additionalProperties"], false);
        assert_eq!(response_schema["type"], "object");
        assert!(response_schema.get("properties").is_some());
        Ok(())
    }

    #[test]
    fn test_compile_schema_for_gemini_strict_errors_on_unsupported_keywords() {
        let schema = serde_json::json!({
            "type": "object",
            "allOf": [
                {"type": "object"}
            ]
        });

        let output_schema = OutputSchema::new(schema)
            .expect("valid schema")
            .with_compat(SchemaCompat::Strict);
        let err = GeminiClient::compile_schema_for_gemini(&output_schema)
            .expect_err("strict mode should reject unsupported keywords");

        match err {
            SchemaError::UnsupportedFeatures { provider, warnings } => {
                assert_eq!(provider, Provider::Gemini);
                assert!(!warnings.is_empty());
                assert!(
                    warnings.iter().any(|w| w.path.contains("/allOf")),
                    "expected warning path to include /allOf, got: {warnings:?}"
                );
            }
            other => panic!("expected UnsupportedFeatures, got: {other:?}"),
        }
    }

    #[test]
    fn test_compile_schema_for_gemini_lossy_keeps_schema_and_emits_warnings() {
        let schema = serde_json::json!({
            "type": "object",
            "allOf": [{"type": "object"}],
            "properties": {
                "name": {
                    "type": "string",
                    "pattern": "^[a-z]+$"
                }
            }
        });
        let output_schema = OutputSchema::new(schema).expect("valid schema");
        let expected = output_schema.schema.as_value().clone();
        let compiled = GeminiClient::compile_schema_for_gemini(&output_schema)
            .expect("lossy mode should not error");

        assert_eq!(compiled.schema, expected);
        assert!(!compiled.warnings.is_empty());
        assert!(
            compiled.warnings.iter().any(|w| w.path.contains("/allOf")),
            "expected /allOf warning"
        );
        assert!(
            compiled
                .warnings
                .iter()
                .any(|w| w.path.contains("/properties/name/pattern")),
            "expected /properties/name/pattern warning"
        );
    }

    #[test]
    fn test_compile_schema_for_gemini_strict_accepts_supported_keywords() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "score": {"type": "number", "minimum": 0.0, "maximum": 1.0}
                        },
                        "required": ["id", "score"],
                        "additionalProperties": false
                    }
                },
                "choice": {
                    "oneOf": [
                        {"type": "string"},
                        {"type": "null"}
                    ]
                }
            },
            "required": ["items", "choice"],
            "additionalProperties": false
        });
        let output_schema = OutputSchema::new(schema)
            .expect("valid schema")
            .with_compat(SchemaCompat::Strict);
        let compiled = GeminiClient::compile_schema_for_gemini(&output_schema)
            .expect("strict mode should accept supported keywords");

        assert!(compiled.warnings.is_empty());
        assert_eq!(compiled.schema["type"], "object");
    }

    #[test]
    fn test_compile_schema_for_gemini_warns_nested_unsupported_paths() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "nested": {
                    "type": "object",
                    "allOf": [
                        {"type": "object", "properties": {"x": {"type": "string"}}}
                    ],
                    "properties": {
                        "payload": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "patternProperties": {
                                    "^k_": {"type": "integer"}
                                }
                            }
                        }
                    }
                }
            }
        });
        let output_schema = OutputSchema::new(schema).expect("valid schema");
        let compiled = GeminiClient::compile_schema_for_gemini(&output_schema)
            .expect("lossy mode should still compile");

        let paths: Vec<String> = compiled.warnings.iter().map(|w| w.path.clone()).collect();
        assert!(
            paths.iter().any(|p| p.contains("/properties/nested/allOf")),
            "expected warning at /properties/nested/allOf, got: {paths:?}"
        );
        assert!(
            paths.iter().any(|p| {
                p.contains("/properties/nested/properties/payload/items/patternProperties")
            }),
            "expected warning at nested patternProperties path, got: {paths:?}"
        );
    }

    #[test]
    fn test_build_request_body_strict_compat_rejects_unsupported_schema() {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| {
            t.structured_output = serde_json::from_value::<OutputSchema>(serde_json::json!({
                "schema": {
                    "type": "object",
                    "allOf": [{"type": "object"}]
                },
                "compat": "strict"
            }))
            .ok();
        });

        let err = client
            .build_request_body(&request)
            .expect_err("strict compat should reject unsupported schema keywords");

        match err {
            LlmError::InvalidRequest { message } => {
                assert!(
                    message.contains("unsupported"),
                    "unexpected message: {message}"
                );
                assert!(message.contains("Gemini"), "unexpected message: {message}");
            }
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn test_build_request_body_without_structured_output() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = GeminiClient::new("test-key".to_string());

        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );

        let body = client.build_request_body(&request)?;

        let gen_config = body
            .get("generationConfig")
            .ok_or("missing generationConfig")?;
        assert!(
            gen_config.get("responseMimeType").is_none(),
            "responseMimeType should not be present"
        );
        assert!(
            gen_config.get("responseJsonSchema").is_none(),
            "responseJsonSchema should not be present"
        );
        Ok(())
    }

    /// Regression: type arrays must be lowered for functionDeclaration parameters.
    #[test]
    fn test_tool_schema_lowers_type_arrays() -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "age": {"type": ["integer", "null"]},
                "email": {"type": ["string", "null"]},
                "score": {"type": ["string", "number"]}
            }
        });

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "test_tool".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);
        let body = client.build_request_body(&request)?;
        let lowered = &body["tools"][0]["functionDeclarations"][0]["parameters"];

        assert_eq!(
            lowered["properties"]["age"]["type"], "integer",
            "['integer', 'null'] should lower to scalar type"
        );
        assert_eq!(
            lowered["properties"]["age"]["nullable"],
            serde_json::json!(true),
            "null in type array should map to nullable=true"
        );
        assert_eq!(
            lowered["properties"]["email"]["type"], "string",
            "['string', 'null'] should lower to scalar type"
        );
        assert_eq!(
            lowered["properties"]["email"]["nullable"],
            serde_json::json!(true),
            "null in type array should map to nullable=true"
        );
        assert!(
            lowered["properties"]["score"].get("type").is_none(),
            "multi-type union should move from type array to anyOf variants"
        );
        assert!(
            lowered["properties"]["score"].get("anyOf").is_some(),
            "multi-type union should become anyOf"
        );
        assert_eq!(
            lowered["properties"]["name"]["type"], "string",
            "'string' should remain 'string'"
        );
        assert_no_const_or_type_arrays(lowered);
        Ok(())
    }

    /// Regression: const-based enum encodings must be lowered for Gemini tool schemas.
    #[test]
    fn test_tool_schema_lowers_const_compositions() -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "status": {
                    "oneOf": [
                        {"const": "active"},
                        {"const": "inactive"}
                    ]
                },
                "category": {
                    "anyOf": [
                        {
                            "oneOf": [
                                {"const": "alpha"},
                                {"const": "beta"},
                                {"const": "gamma"}
                            ]
                        },
                        {"type": "null"}
                    ]
                },
                "value": {
                    "anyOf": [
                        {"type": "string"},
                        {"type": "number"}
                    ]
                }
            },
            "allOf": [
                {"required": ["status"]}
            ]
        });

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "test_tool".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);
        let body = client.build_request_body(&request)?;
        let lowered = &body["tools"][0]["functionDeclarations"][0]["parameters"];

        assert!(
            lowered["properties"]["status"].get("enum").is_some(),
            "const oneOf branches should collapse into enum"
        );
        assert_eq!(
            lowered["properties"]["status"]["enum"],
            serde_json::json!(["active", "inactive"])
        );
        assert_eq!(
            lowered["properties"]["status"]["type"], "string",
            "collapsed const enum should infer string type"
        );
        assert!(
            lowered["properties"]["category"]["nullable"] == serde_json::json!(true),
            "null composition branch should set nullable=true"
        );
        assert!(
            lowered["properties"]["value"].get("anyOf").is_some(),
            "anyOf should be preserved"
        );
        assert!(
            lowered.get("allOf").is_none(),
            "allOf has no Gemini Schema field and must be folded into the parent"
        );
        assert_eq!(
            lowered["required"],
            serde_json::json!(["status"]),
            "allOf member `required` must be merged into the parent"
        );
        assert_no_const_or_type_arrays(lowered);
        assert_gemini_schema_fields_only(lowered);
        Ok(())
    }

    #[test]
    fn test_tool_schema_parameters_inlines_ref_and_strips_unsupported_keywords()
    -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": "RootParameters",
            "type": "object",
            "properties": {
                "payload": {
                    "$ref": "#/$defs/Payload"
                }
            },
            "required": ["payload"],
            "$defs": {
                "Payload": {
                    "title": "Payload",
                    "type": "object",
                    "properties": {
                        "message": {
                            "title": "Message",
                            "type": "string"
                        }
                    },
                    "required": ["message"],
                    "additionalProperties": false
                }
            },
            "additionalProperties": false
        });

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "test_tool".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);
        let body = client.build_request_body(&request)?;
        let parameters = &body["tools"][0]["functionDeclarations"][0]["parameters"];

        assert!(
            parameters.get("$schema").is_none(),
            "tool parameters should not include $schema"
        );
        assert!(
            parameters.get("$defs").is_none(),
            "tool parameters should not include $defs"
        );
        assert!(
            parameters.get("title").is_none(),
            "tool parameters should not include title"
        );
        assert!(
            parameters.get("additionalProperties").is_none(),
            "tool parameters should strip root additionalProperties for Gemini"
        );
        assert!(
            parameters["properties"]["payload"].get("$ref").is_none(),
            "tool parameters should inline $ref targets"
        );
        assert!(
            parameters["properties"]["payload"].get("title").is_none(),
            "inlined payload should strip title"
        );
        assert_eq!(
            parameters["properties"]["payload"]["type"], "object",
            "inlined payload should preserve referenced type"
        );
        assert_eq!(
            parameters["properties"]["payload"]["properties"]["message"]["type"], "string",
            "inlined payload should preserve nested properties"
        );
        assert!(
            parameters["properties"]["payload"]["properties"]["message"]
                .get("title")
                .is_none(),
            "nested title should be stripped"
        );
        assert!(
            parameters["properties"]["payload"]
                .get("additionalProperties")
                .is_none(),
            "inlined payload should strip additionalProperties"
        );
        Ok(())
    }

    #[test]
    fn test_tool_schema_parameters_strip_conditionals() -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "mode": {"type": "string"},
                "payload": {"type": "object"}
            },
            "allOf": [
                {
                    "if": {"properties": {"mode": {"const": "shell"}}},
                    "then": {"required": ["payload"]},
                    "else": {"required": ["mode"]}
                }
            ],
            "additionalProperties": false
        });

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "conditional_tool".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);
        let body = client.build_request_body(&request)?;
        let parameters = &body["tools"][0]["functionDeclarations"][0]["parameters"];
        let rendered = serde_json::to_string(parameters)?;

        assert!(!rendered.contains("\"if\""));
        assert!(!rendered.contains("\"then\""));
        assert!(!rendered.contains("\"else\""));
        assert!(!rendered.contains("additionalProperties"));
        assert!(
            parameters.get("allOf").is_none(),
            "an allOf emptied by conditional stripping must not survive as `allOf: [{{}}]`"
        );
        assert_eq!(parameters["properties"]["mode"]["type"], "string");
        assert_gemini_schema_fields_only(parameters);
        Ok(())
    }

    #[test]
    fn test_tool_schema_parameters_strip_conditionals_inside_compositions()
    -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "target": {
                    "oneOf": [
                        {
                            "allOf": [
                                {
                                    "if": {"properties": {"kind": {"const": "model"}}},
                                    "then": {"required": ["model"]},
                                    "else": {"required": ["provider"]}
                                }
                            ]
                        }
                    ]
                }
            },
            "additionalProperties": false
        });

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "test_tool".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);
        let body = client.build_request_body(&request)?;
        let parameters = &body["tools"][0]["functionDeclarations"][0]["parameters"];

        assert!(
            !serde_json::to_string(parameters)?.contains("\"additionalProperties\""),
            "Gemini function parameters should strip additionalProperties at every depth"
        );
        assert!(
            !serde_json::to_string(parameters)?.contains("\"if\""),
            "Gemini function parameters should strip conditional schemas"
        );
        assert!(
            !serde_json::to_string(parameters)?.contains("\"then\""),
            "Gemini function parameters should strip conditional schemas"
        );
        assert!(
            !serde_json::to_string(parameters)?.contains("\"else\""),
            "Gemini function parameters should strip conditional schemas"
        );
        Ok(())
    }

    #[test]
    fn test_tool_schema_parameters_inline_ref_inside_anyof()
    -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "context": {
                    "anyOf": [
                        {"$ref": "#/$defs/Context"},
                        {"type": "null"}
                    ]
                }
            },
            "$defs": {
                "Context": {
                    "type": "object",
                    "properties": {
                        "ticket": {"type": "string"}
                    },
                    "required": ["ticket"],
                    "additionalProperties": false
                }
            }
        });

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "test_tool".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);

        let body = client.build_request_body(&request)?;
        let parameters = &body["tools"][0]["functionDeclarations"][0]["parameters"];
        let context_schema = &parameters["properties"]["context"];
        let any_of = context_schema["anyOf"]
            .as_array()
            .ok_or("missing anyOf array")?;
        let object_branch = any_of
            .iter()
            .find(|item| item["type"] == "object")
            .ok_or("missing inlined object branch")?;

        assert!(
            object_branch.get("$ref").is_none(),
            "inlined anyOf branch should not keep $ref"
        );
        assert!(
            object_branch.get("additionalProperties").is_none(),
            "additionalProperties should be stripped from inlined branch"
        );
        assert_eq!(object_branch["properties"]["ticket"]["type"], "string");
        Ok(())
    }

    #[test]
    fn test_tool_schema_parameters_rejects_unresolved_external_ref() {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "payload": {
                    "$ref": "https://example.com/schemas/Payload.json"
                }
            }
        });

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "test_tool".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);

        let err = client
            .build_request_body(&request)
            .expect_err("external refs should fail fast for function parameters");

        match err {
            LlmError::InvalidRequest { message } => {
                assert!(
                    message.contains("unresolved $ref"),
                    "unexpected message: {message}"
                );
                assert!(
                    message.contains("https://example.com/schemas/Payload.json"),
                    "unexpected message: {message}"
                );
            }
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn test_tool_schema_preserves_property_named_title() -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "title": { "type": "string", "description": "Human readable title" },
                "summary": { "type": "string" }
            },
            "required": ["id", "title", "summary"]
        });

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "upsert_record".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);
        let body = client.build_request_body(&request)?;
        let parameters = &body["tools"][0]["functionDeclarations"][0]["parameters"];
        let props = parameters["properties"]
            .as_object()
            .ok_or("missing properties")?;

        assert!(
            props.contains_key("title"),
            "property named 'title' must not be stripped — it's a user field, not a schema keyword"
        );
        assert!(
            props.contains_key("id"),
            "property 'id' should be preserved"
        );
        assert!(
            props.contains_key("summary"),
            "property 'summary' should be preserved"
        );

        // The JSON Schema keyword `title` at the root level should still be stripped
        assert!(
            parameters.get("title").is_none(),
            "root-level title keyword should be stripped"
        );

        Ok(())
    }

    /// Run one tool schema through the real request builder and return the
    /// emitted `functionDeclarations[0].parameters`.
    fn lower_tool_parameters_via_request_builder(schema: Value) -> Result<Value, LlmError> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "test_tool".into(),
            description: "test".to_string(),
            input_schema: schema,
            provenance: None,
        })]);
        let body = client.build_request_body(&request)?;
        Ok(body["tools"][0]["functionDeclarations"][0]["parameters"].clone())
    }

    /// Every node reachable through schema-bearing positions is a Schema
    /// message carrying only fields the Gemini Schema proto declares, with
    /// `items` a single message, `anyOf` a list of messages, and `enum`
    /// members strings (`repeated string`).
    fn assert_gemini_schema_fields_only(value: &Value) {
        let Value::Object(obj) = value else {
            panic!("{value} is not a Schema message");
        };
        for (key, child) in obj {
            assert!(
                GEMINI_FUNCTION_PARAMETERS_SCHEMA_FIELDS.contains(&key.as_str()),
                "`{key}` is not a Gemini Schema field: {value}"
            );
            match key.as_str() {
                "properties" => {
                    if let Value::Object(properties) = child {
                        for property_schema in properties.values() {
                            assert_gemini_schema_fields_only(property_schema);
                        }
                    }
                }
                "items" => {
                    assert!(
                        child.is_object(),
                        "`items` must be a single Schema message, got {child}: {value}"
                    );
                    assert_gemini_schema_fields_only(child);
                }
                "anyOf" => {
                    let Value::Array(entries) = child else {
                        panic!("`anyOf` must be a list of Schema messages: {value}");
                    };
                    for entry in entries {
                        assert_gemini_schema_fields_only(entry);
                    }
                }
                "enum" => {
                    let Value::Array(members) = child else {
                        panic!("`enum` must be a list: {value}");
                    };
                    for member in members {
                        assert!(
                            member.is_string(),
                            "`enum` members are strings in the proto, got {member}: {value}"
                        );
                    }
                }
                _ => {}
            }
        }
    }

    /// Regression (X1/A2): a root-level `not`, the pre-fix `workgraph_claim`
    /// shape, has no Schema proto field and must not reach Gemini. `format`
    /// values travel untouched.
    #[test]
    fn test_tool_schema_parameters_lower_boolean_schemas() -> Result<(), Box<dyn std::error::Error>>
    {
        // `true` is what schemars emits for `serde_json::Value` fields (the
        // `council` merge arguments, `mob_wire` peers); the live Gemini run
        // rejected it with `Invalid value at ... (Schema), true`.
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "payload": true,
                "never": false,
                "list": {"type": "array", "items": true},
                "closed": {"type": "array", "items": false},
                "either": {"anyOf": [true, false, {"type": "string"}]},
                "nested": {
                    "type": "object",
                    "properties": {"inner": true},
                    "required": ["inner"]
                }
            },
            "required": ["payload", "never", "list"]
        });

        let parameters = lower_tool_parameters_via_request_builder(schema)?;

        assert_eq!(
            parameters["properties"]["payload"],
            serde_json::json!({}),
            "a `true` schema becomes the empty Schema: {parameters}"
        );
        assert!(
            parameters["properties"].get("never").is_none(),
            "a `false` property is dropped: {parameters}"
        );
        assert_eq!(
            parameters["required"],
            serde_json::json!(["payload", "list"]),
            "the dropped property leaves `required`"
        );
        assert_eq!(
            parameters["properties"]["list"]["items"],
            serde_json::json!({})
        );
        assert_eq!(
            parameters["properties"]["closed"]["items"],
            serde_json::json!({})
        );
        assert_eq!(parameters["properties"]["closed"]["maxItems"], 0);
        assert_eq!(
            parameters["properties"]["either"]["anyOf"],
            serde_json::json!([{}, {"type": "string"}]),
            "`true` branches become the empty Schema and `false` branches are dropped"
        );
        assert_eq!(
            parameters["properties"]["nested"]["properties"]["inner"],
            serde_json::json!({}),
            "boolean schemas are lowered at every depth"
        );
        assert_gemini_schema_fields_only(&parameters);
        Ok(())
    }

    #[test]
    fn test_tool_schema_parameters_drop_root_level_not() -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "lease_seconds": {"type": "integer", "minimum": 1, "maximum": 86400},
                "lease_expires_at": {"type": "string", "format": "date-time"}
            },
            "required": ["id"],
            "additionalProperties": false,
            "not": {"required": ["lease_seconds", "lease_expires_at"]}
        });

        let parameters = lower_tool_parameters_via_request_builder(schema)?;

        assert!(
            parameters.get("not").is_none(),
            "root-level `not` must be dropped: {parameters}"
        );
        assert_eq!(parameters["required"], serde_json::json!(["id"]));
        assert_eq!(
            parameters["properties"]["lease_expires_at"]["format"], "date-time",
            "format values are passed through untouched"
        );
        assert_eq!(parameters["properties"]["lease_seconds"]["maximum"], 86400);
        assert_gemini_schema_fields_only(&parameters);
        Ok(())
    }

    /// Object-variant `oneOf` (the workgraph attention-target and schedule
    /// target shapes) is rewritten as `anyOf`, which the proto declares; the
    /// `const` discriminators inside the variants lower to `enum`.
    #[test]
    fn test_tool_schema_parameters_rewrite_object_one_of_as_any_of()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "target": {
                    "oneOf": [
                        {
                            "type": "object",
                            "properties": {
                                "kind": {"const": "session"},
                                "session_id": {"type": "string"}
                            },
                            "required": ["kind", "session_id"],
                            "additionalProperties": false
                        },
                        {
                            "type": "object",
                            "properties": {
                                "kind": {"const": "owner"},
                                "owner_key": {
                                    "type": "object",
                                    "properties": {"id": {"type": "string"}},
                                    "required": ["id"],
                                    "additionalProperties": false
                                }
                            },
                            "required": ["kind", "owner_key"],
                            "additionalProperties": false
                        }
                    ]
                }
            },
            "required": ["target"]
        });

        let parameters = lower_tool_parameters_via_request_builder(schema)?;
        let target = &parameters["properties"]["target"];

        assert!(
            target.get("oneOf").is_none(),
            "object oneOf must be rewritten: {target}"
        );
        let variants = target["anyOf"].as_array().ok_or("anyOf array")?;
        assert_eq!(variants.len(), 2);
        assert_eq!(
            variants[0]["properties"]["kind"]["enum"],
            serde_json::json!(["session"])
        );
        assert_eq!(variants[0]["properties"]["kind"]["type"], "string");
        assert_eq!(
            variants[1]["required"],
            serde_json::json!(["kind", "owner_key"])
        );
        assert_eq!(
            variants[1]["properties"]["owner_key"]["properties"]["id"]["type"],
            "string"
        );
        assert_gemini_schema_fields_only(&parameters);
        Ok(())
    }

    #[test]
    fn root_union_tool_parameters_keep_every_target_shape() -> Result<(), LlmError> {
        let path = serde_json::json!({"type": "string"});
        let inline =
            serde_json::json!({"type": "object", "properties": {"body": {"type": "string"}}});
        for keyword in ["oneOf", "anyOf"] {
            for (first, second) in [(&path, &inline), (&inline, &path)] {
                let branches = serde_json::json!([
                    {"type": "object", "properties": {"target": first}, "required": ["target"]},
                    {"type": "object", "properties": {"target": second}, "required": ["target"]}
                ]);
                let parameters = lower_tool_parameters_via_request_builder(serde_json::json!({
                    "type": "object", (keyword): branches
                }))?;
                assert_eq!(
                    parameters,
                    serde_json::json!({"type": "object", "anyOf": branches})
                );
            }
        }
        Ok(())
    }

    /// A union of `required`-only branches (the "exactly one of these
    /// properties" idiom) is completed from the parent's properties so that
    /// each branch is an OBJECT declaring what it requires; Gemini refuses
    /// `required` on a branch without them. A branch naming an undeclared
    /// property is dropped, and a union emptied that way disappears.
    #[test]
    fn test_tool_schema_parameters_complete_required_only_union_branches()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "entity_id": {"type": "string", "description": "entity"},
                "source_id": {"type": "string"},
                "definition": {"const": "profile"}
            },
            "oneOf": [
                {"required": ["entity_id"]},
                {"required": ["source_id"]},
                {"required": ["definition"]},
                {"required": ["not_declared"]}
            ]
        });

        let parameters = lower_tool_parameters_via_request_builder(schema)?;

        assert!(parameters.get("oneOf").is_none(), "{parameters}");
        let variants = parameters["anyOf"].as_array().ok_or("anyOf array")?;
        assert_eq!(
            variants.len(),
            3,
            "undeclared branch is dropped: {parameters}"
        );
        for (variant, name) in variants
            .iter()
            .zip(["entity_id", "source_id", "definition"])
        {
            assert_eq!(variant["type"], "object");
            assert_eq!(variant["required"], serde_json::json!([name]));
            assert_eq!(
                variant["properties"][name], parameters["properties"][name],
                "branch property is the parent's lowered schema"
            );
            assert_eq!(variant["properties"].as_object().map(Map::len), Some(1));
        }
        assert_eq!(
            variants[2]["properties"]["definition"]["enum"],
            serde_json::json!(["profile"])
        );
        assert_gemini_schema_fields_only(&parameters);

        let only_undeclared = serde_json::json!({
            "type": "object",
            "properties": {"a": {"type": "string"}},
            "anyOf": [{"required": ["missing"]}]
        });
        let parameters = lower_tool_parameters_via_request_builder(only_undeclared)?;
        assert!(parameters.get("anyOf").is_none(), "{parameters}");
        assert_eq!(parameters["properties"]["a"]["type"], "string");
        Ok(())
    }

    /// `allOf` folds into its parent: `{if, then}` members (the schedule
    /// target-binding shape) are emptied by the lowering and vanish, object
    /// members contribute `properties` (parent wins on a name clash) and
    /// union their `required`, other fields are copied when absent, and the
    /// key itself is removed.
    #[test]
    fn test_tool_schema_parameters_fold_all_of_into_parent()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {"mode": {"type": "string"}},
            "required": ["mode"],
            "allOf": [
                {
                    "if": {"properties": {"mode": {"const": "shell"}}},
                    "then": {"required": ["command"]}
                },
                {
                    "properties": {
                        "command": {"type": "string"},
                        "mode": {"type": "integer"}
                    },
                    "required": ["command", "mode"]
                },
                {"description": "merged description", "minProperties": 1}
            ]
        });

        let parameters = lower_tool_parameters_via_request_builder(schema)?;

        assert!(
            parameters.get("allOf").is_none(),
            "allOf must be folded away: {parameters}"
        );
        assert_eq!(parameters["properties"]["command"]["type"], "string");
        assert_eq!(
            parameters["properties"]["mode"]["type"], "string",
            "an existing parent property wins over an allOf member"
        );
        assert_eq!(
            parameters["required"],
            serde_json::json!(["mode", "command"]),
            "member required lists are unioned in order"
        );
        assert_eq!(parameters["description"], "merged description");
        assert_eq!(parameters["minProperties"], 1);
        assert_gemini_schema_fields_only(&parameters);
        Ok(())
    }

    /// Fields outside the Schema proto are dropped at every depth, while
    /// declared fields (including free-form `format` values) survive and
    /// literal-valued fields such as `default` are not rewritten as schemas.
    #[test]
    fn test_tool_schema_parameters_retain_only_gemini_schema_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$comment": "root comment",
            "type": "object",
            "properties": {
                "count": {
                    "type": "integer",
                    "format": "uint32",
                    "exclusiveMinimum": 0,
                    "multipleOf": 1,
                    "examples": [1]
                },
                "tags": {
                    "type": "array",
                    "items": {"type": "string", "pattern": "^[a-z]+$"},
                    "uniqueItems": true,
                    "contains": {"type": "string"}
                },
                "labels": {
                    "type": "object",
                    "patternProperties": {"^x-": {"type": "string"}},
                    "additionalProperties": {"type": "string"},
                    "default": {"title": "kept literal"}
                }
            },
            "dependentRequired": {"count": ["tags"]},
            "unevaluatedProperties": false
        });

        let parameters = lower_tool_parameters_via_request_builder(schema)?;

        assert_gemini_schema_fields_only(&parameters);
        assert_eq!(parameters["properties"]["count"]["format"], "uint32");
        assert!(
            parameters["properties"]["count"]
                .get("exclusiveMinimum")
                .is_none()
        );
        assert_eq!(
            parameters["properties"]["tags"]["items"]["pattern"],
            "^[a-z]+$"
        );
        assert!(parameters["properties"]["tags"].get("contains").is_none());
        assert_eq!(
            parameters["properties"]["labels"]["default"],
            serde_json::json!({"title": "kept literal"}),
            "literal default values are not walked as schemas"
        );
        assert!(
            parameters["properties"]["labels"]
                .get("patternProperties")
                .is_none()
        );
        Ok(())
    }

    /// Tuple validation puts a list at `items` (or under `prefixItems`);
    /// `Schema.items` is a single message, so the positions collapse into one
    /// union item schema and the tuple length survives as `maxItems`.
    #[test]
    fn test_tool_schema_parameters_lower_tuple_items() -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "pair": {
                    "type": "array",
                    "items": [{"type": "string"}, {"type": "integer"}],
                    "minItems": 2,
                    "maxItems": 2
                },
                "single": {"type": "array", "items": [{"type": "boolean"}]},
                "empty": {"type": "array", "items": []},
                "prefixed_closed": {
                    "type": "array",
                    "prefixItems": [{"type": "string"}, {"type": "number"}],
                    "items": false
                },
                "prefixed_open": {
                    "type": "array",
                    "prefixItems": [{"type": "string"}],
                    "items": {"type": "integer"}
                },
                "prefixed_any": {"type": "array", "prefixItems": [true, {"type": "string"}]}
            }
        });

        let parameters = lower_tool_parameters_via_request_builder(schema)?;

        assert_eq!(
            parameters["properties"]["pair"]["items"],
            serde_json::json!({"anyOf": [{"type": "string"}, {"type": "integer"}]}),
            "positional members become one union item schema: {parameters}"
        );
        assert_eq!(parameters["properties"]["pair"]["maxItems"], 2);
        assert_eq!(
            parameters["properties"]["single"]["items"],
            serde_json::json!({"type": "boolean"}),
            "a single position is used as the item schema"
        );
        assert_eq!(
            parameters["properties"]["empty"]["items"],
            serde_json::json!({}),
            "an empty tuple admits any item"
        );
        assert_eq!(
            parameters["properties"]["prefixed_closed"]["items"],
            serde_json::json!({"anyOf": [{"type": "string"}, {"type": "number"}]})
        );
        assert_eq!(
            parameters["properties"]["prefixed_closed"]["maxItems"], 2,
            "`items: false` after a prefix closes the tuple at the prefix length"
        );
        assert!(
            parameters["properties"]["prefixed_closed"]
                .get("prefixItems")
                .is_none()
        );
        assert_eq!(
            parameters["properties"]["prefixed_open"]["items"],
            serde_json::json!({"anyOf": [{"type": "string"}, {"type": "integer"}]}),
            "an object `items` tail joins the union"
        );
        assert_eq!(
            parameters["properties"]["prefixed_any"]["items"],
            serde_json::json!({"anyOf": [{}, {"type": "string"}]}),
            "a boolean prefix member is lowered like any other boolean schema"
        );
        assert_gemini_schema_fields_only(&parameters);
        Ok(())
    }

    /// `Schema.enum` is `repeated string`: literal compositions and `const`
    /// values of other primitive types are stringified the way the Schema
    /// reference documents (`{type: INTEGER, enum: ["101", "201"]}`), `null`
    /// becomes `nullable`, and object literals cannot be enumerated at all.
    #[test]
    fn test_tool_schema_parameters_stringify_non_string_enum_members()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "level": {"oneOf": [{"const": 1}, {"const": 2}, {"const": 3}]},
                "flag": {"const": true},
                "ratio": {"type": "number", "enum": [0.5, 1.5]},
                "maybe": {"enum": ["a", null]},
                "none": {"const": null},
                "shape": {"enum": [{"x": 1}, {"x": 2}], "description": "object literals"}
            }
        });

        let parameters = lower_tool_parameters_via_request_builder(schema)?;

        assert_eq!(
            parameters["properties"]["level"],
            serde_json::json!({"type": "integer", "enum": ["1", "2", "3"]}),
            "integer literals keep their type and are enumerated as strings: {parameters}"
        );
        assert_eq!(
            parameters["properties"]["flag"],
            serde_json::json!({"type": "boolean", "enum": ["true"]})
        );
        assert_eq!(
            parameters["properties"]["ratio"],
            serde_json::json!({"type": "number", "enum": ["0.5", "1.5"]})
        );
        assert_eq!(
            parameters["properties"]["maybe"],
            serde_json::json!({"enum": ["a"], "nullable": true}),
            "a null member becomes nullable"
        );
        assert_eq!(
            parameters["properties"]["none"],
            serde_json::json!({"nullable": true}),
            "a lone null literal is just nullable"
        );
        assert_eq!(
            parameters["properties"]["shape"],
            serde_json::json!({"description": "object literals"}),
            "object literals cannot be enumerated in the proto"
        );
        assert_gemini_schema_fields_only(&parameters);
        Ok(())
    }

    // =========================================================================
    // Thought Signature Tests (Spec Section 3.5)
    // =========================================================================

    /// Parse thoughtSignature from functionCall parts into ProviderMeta::Gemini
    #[test]
    fn test_parse_function_call_with_thought_signature() -> Result<(), Box<dyn std::error::Error>> {
        let line = r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"get_weather","args":{"city":"Tokyo"}},"thoughtSignature":"sig_abc123"}]}}]}"#;
        let response = GeminiClient::parse_stream_line(line)?.ok_or("missing response")?;
        let candidates = response.candidates.as_ref().ok_or("missing candidates")?;
        let parts = candidates[0]
            .content
            .as_ref()
            .ok_or("missing content")?
            .parts
            .as_ref()
            .ok_or("missing parts")?;

        assert!(
            parts[0].function_call.is_some(),
            "should have function_call"
        );
        assert_eq!(
            parts[0].thought_signature.as_deref(),
            Some("sig_abc123"),
            "should have thoughtSignature"
        );
        Ok(())
    }

    /// Parse thoughtSignature from text parts into ProviderMeta::Gemini
    #[test]
    fn test_parse_text_with_thought_signature() -> Result<(), Box<dyn std::error::Error>> {
        let line = r#"{"candidates":[{"content":{"parts":[{"text":"Hello world","thoughtSignature":"sig_text_456"}]}}]}"#;
        let response = GeminiClient::parse_stream_line(line)?.ok_or("missing response")?;
        let candidates = response.candidates.as_ref().ok_or("missing candidates")?;
        let parts = candidates[0]
            .content
            .as_ref()
            .ok_or("missing content")?
            .parts
            .as_ref()
            .ok_or("missing parts")?;

        assert_eq!(parts[0].text.as_deref(), Some("Hello world"));
        assert_eq!(
            parts[0].thought_signature.as_deref(),
            Some("sig_text_456"),
            "text parts can have thoughtSignature for continuity"
        );
        Ok(())
    }

    #[test]
    fn test_parse_text_with_thought_flag() -> Result<(), Box<dyn std::error::Error>> {
        let line =
            r#"{"candidates":[{"content":{"parts":[{"text":"thinking...","thought":true}]}}]}"#;
        let response = GeminiClient::parse_stream_line(line)?.ok_or("missing response")?;
        let candidates = response.candidates.as_ref().ok_or("missing candidates")?;
        let parts = candidates[0]
            .content
            .as_ref()
            .ok_or("missing content")?
            .parts
            .as_ref()
            .ok_or("missing parts")?;

        assert_eq!(parts[0].text.as_deref(), Some("thinking..."));
        assert_eq!(parts[0].thought, Some(true));
        Ok(())
    }

    /// Parallel tool calls: only FIRST call has signature per spec section 2.3
    #[test]
    fn test_parallel_calls_only_first_has_signature() -> Result<(), Box<dyn std::error::Error>> {
        // Simulating 3 parallel function calls from Gemini - only first has signature
        let line = r#"{"candidates":[{"content":{"parts":[
            {"functionCall":{"name":"get_weather","args":{"city":"Tokyo"}},"thoughtSignature":"sig_first"},
            {"functionCall":{"name":"get_time","args":{"tz":"JST"}}},
            {"functionCall":{"name":"get_population","args":{"city":"Tokyo"}}}
        ]}}]}"#;

        let response = GeminiClient::parse_stream_line(line)?.ok_or("missing response")?;
        let candidates = response.candidates.ok_or("missing candidates")?;
        let parts = candidates[0]
            .content
            .as_ref()
            .ok_or("missing content")?
            .parts
            .as_ref()
            .ok_or("missing parts")?;

        assert_eq!(parts.len(), 3);
        assert_eq!(
            parts[0].thought_signature.as_deref(),
            Some("sig_first"),
            "first parallel call MUST have signature"
        );
        assert!(
            parts[1].thought_signature.is_none(),
            "second parallel call must NOT have signature"
        );
        assert!(
            parts[2].thought_signature.is_none(),
            "third parallel call must NOT have signature"
        );
        Ok(())
    }

    /// Request building: thoughtSignature on functionCall via ProviderMeta, NEVER on functionResponse
    #[test]
    fn test_request_building_no_signature_on_function_response()
    -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::value::RawValue;
        let client = GeminiClient::new("test-key".to_string());

        let args_raw = RawValue::from_string(json!({"city": "Tokyo"}).to_string()).unwrap();
        let request = LlmRequest::new(
            "gemini-3-pro-preview",
            vec![
                Message::User(UserMessage::text("What's the weather?".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::ToolUse {
                        id: "call_1".to_string(),
                        name: "get_weather".into(),
                        args: args_raw,
                        meta: Some(Box::new(ProviderMeta::Gemini {
                            thought_signature: "sig_123".to_string(),
                        })),
                    }],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::new(
                        "call_1".to_string(),
                        "Sunny, 25C".to_string(),
                        false,
                    )],
                    created_at: meerkat_core::types::message_timestamp_now(),
                },
            ],
        );

        let body = client.build_request_body(&request)?;
        let contents = body
            .get("contents")
            .and_then(|c| c.as_array())
            .ok_or("missing contents")?;

        // Find the assistant message (role: "model")
        let assistant_content = contents
            .iter()
            .find(|c| c.get("role").and_then(|r| r.as_str()) == Some("model"))
            .ok_or("missing model content")?;
        let assistant_parts = assistant_content
            .get("parts")
            .and_then(|p| p.as_array())
            .ok_or("missing parts")?;

        // Assistant's functionCall SHOULD have thoughtSignature
        let fc_part = assistant_parts
            .iter()
            .find(|p| p.get("functionCall").is_some())
            .ok_or("missing functionCall part")?;
        assert!(
            fc_part.get("thoughtSignature").is_some(),
            "functionCall part SHOULD have thoughtSignature"
        );

        // Find the tool results message (role: "user" with functionResponse)
        let tool_results_content = contents.last().ok_or("missing last content")?;
        let tool_result_parts = tool_results_content
            .get("parts")
            .and_then(|p| p.as_array())
            .ok_or("missing tool result parts")?;

        // Tool result's functionResponse MUST NOT have thoughtSignature
        let fr_part = tool_result_parts
            .iter()
            .find(|p| p.get("functionResponse").is_some())
            .ok_or("missing functionResponse part")?;
        assert!(
            fr_part.get("thoughtSignature").is_none(),
            "functionResponse MUST NOT have thoughtSignature"
        );

        Ok(())
    }

    /// ToolCallComplete event should use ProviderMeta::Gemini instead of deprecated thought_signature field
    #[test]
    fn test_tool_call_complete_uses_provider_meta() {
        use meerkat_core::ProviderMeta;

        // This test verifies the LlmEvent::ToolCallComplete uses the `meta` field
        // with ProviderMeta::Gemini variant instead of the deprecated `thought_signature` field
        let meta = Some(Box::new(ProviderMeta::Gemini {
            thought_signature: "sig_test".to_string(),
        }));

        let event = LlmEvent::ToolCallComplete {
            id: "fc_0".to_string(),
            name: "test_tool".into(),
            args: json!({}),
            meta, // new field
        };

        if let LlmEvent::ToolCallComplete { meta: m, .. } = event {
            assert!(m.is_some(), "meta should be Some");
            match *m.unwrap() {
                ProviderMeta::Gemini { thought_signature } => {
                    assert_eq!(thought_signature, "sig_test");
                }
                _ => panic!("expected Gemini variant"),
            }
        }
    }

    /// TextDelta event should include meta for Gemini text parts with thoughtSignature
    #[test]
    fn test_text_delta_uses_provider_meta() {
        use meerkat_core::ProviderMeta;

        let meta = Some(Box::new(ProviderMeta::Gemini {
            thought_signature: "sig_text".to_string(),
        }));

        let event = LlmEvent::TextDelta {
            delta: "Hello".to_string(),
            meta,
        };

        if let LlmEvent::TextDelta { meta: m, .. } = event {
            assert!(m.is_some());
            match *m.unwrap() {
                ProviderMeta::Gemini { thought_signature } => {
                    assert_eq!(thought_signature, "sig_text");
                }
                _ => panic!("expected Gemini variant"),
            }
        }
    }

    #[test]
    fn test_text_event_for_part_emits_reasoning_delta_when_thought() {
        let event = text_event_for_part("plan step".to_string(), true, None);
        match event {
            LlmEvent::ReasoningDelta { delta } => assert_eq!(delta, "plan step"),
            _ => panic!("expected ReasoningDelta"),
        }
    }

    #[test]
    fn test_text_event_for_part_emits_text_delta_when_not_thought() {
        use meerkat_core::ProviderMeta;

        let event = text_event_for_part(
            "final answer".to_string(),
            false,
            Some(Box::new(ProviderMeta::Gemini {
                thought_signature: "sig_text".to_string(),
            })),
        );
        match event {
            LlmEvent::TextDelta { delta, meta } => {
                assert_eq!(delta, "final answer");
                let meta = meta.expect("meta");
                match meta.as_ref() {
                    ProviderMeta::Gemini { thought_signature } => {
                        assert_eq!(thought_signature, "sig_text");
                    }
                    _ => panic!("expected Gemini meta"),
                }
            }
            _ => panic!("expected TextDelta"),
        }
    }

    // =========================================================================
    // Multimodal content (ContentBlock::Image) serialization tests
    // =========================================================================

    #[test]
    fn gemini_user_message_with_image_inline_data() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3.1-pro-preview",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Text {
                    text: "describe this".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "iVBOR...".into(),
                },
            ]))],
        );

        let body = client.build_request_body(&request)?;
        let contents = body["contents"].as_array().ok_or("missing contents")?;
        let user_content = &contents[0];

        assert_eq!(user_content["role"], "user");

        let parts = user_content["parts"].as_array().ok_or("missing parts")?;
        assert_eq!(parts.len(), 2);

        assert_eq!(parts[0]["text"], "describe this");

        assert_eq!(parts[1]["inlineData"]["mimeType"], "image/png");
        assert_eq!(parts[1]["inlineData"]["data"], "iVBOR...");

        // source_path must NOT leak
        let body_str = serde_json::to_string(&body)?;
        assert!(
            !body_str.contains("source_path"),
            "source_path must never appear in provider payload"
        );
        assert!(
            !body_str.contains("/tmp/img.png"),
            "source_path value must never appear in provider payload"
        );
        Ok(())
    }

    #[test]
    fn gemini_system_notice_with_image_emits_inline_data_part()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let mut request = LlmRequest::new(
            "gemini-3.1-pro-preview",
            vec![Message::SystemNotice(
                meerkat_core::SystemNoticeMessage::with_block(
                    meerkat_core::SystemNoticeKind::ExternalEvent,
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
                ),
            )],
        );
        request.messages = client.project_replay_messages(&request.messages)?;

        let body = client.build_request_body(&request)?;
        let contents = body["contents"].as_array().ok_or("missing contents")?;
        let parts = contents[0]["parts"].as_array().ok_or("missing parts")?;

        assert!(
            parts[0]["text"]
                .as_str()
                .is_some_and(|text| text.contains("[image: image/png]"))
        );
        assert_eq!(parts[1]["inlineData"]["mimeType"], "image/png");
        assert_eq!(parts[1]["inlineData"]["data"], "iVBOR...");
        Ok(())
    }

    #[test]
    fn gemini_comms_response_blocks_lower_once() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let mut request = LlmRequest::new(
            "gemini-3.1-pro-preview",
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
        let rendered = body["contents"][0]["parts"].to_string();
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
    fn gemini_runtime_notice_content_lowers_in_order_once() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = GeminiClient::new("test-key".to_string());
        let mut request = LlmRequest::new(
            "gemini-3.1-pro-preview",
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
        let parts: Vec<(String, String)> = body["contents"][0]["parts"]
            .as_array()
            .ok_or("missing parts")?
            .iter()
            .map(|part| match part["text"].as_str() {
                Some(text) => ("text".to_owned(), text.to_owned()),
                None => (
                    "inlineData".to_owned(),
                    part["inlineData"]["data"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                ),
            })
            .collect();
        let expected: Vec<(String, String)> = [
            ("text", "correlated result"),
            ("text", "first"),
            ("inlineData", "aW1hZ2Ux"),
            ("text", "second"),
            ("inlineData", "aW1hZ2Uy"),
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
    fn gemini_text_only_user_message_stays_simple() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3.1-pro-preview",
            vec![Message::User(UserMessage::text("just text"))],
        );

        let body = client.build_request_body(&request)?;
        let contents = body["contents"].as_array().ok_or("missing contents")?;
        let parts = contents[0]["parts"].as_array().ok_or("missing parts")?;

        // Text-only should use simple single-part format
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0]["text"], "just text");
        assert!(
            parts[0].get("inlineData").is_none(),
            "text-only should not have inlineData"
        );
        Ok(())
    }

    /// A tool result's functionResponse.response uses Gemini's documented
    /// keys: a successful call's text under "output", with no "error" key,
    /// and a failed call's text under "error", with no "output" key. Name and
    /// id are unchanged, and the response part carries no thoughtSignature.
    #[test]
    fn gemini_function_response_names_output_or_error() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-3.1-pro-preview",
            vec![
                Message::User(UserMessage::text("look both up")),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![
                        AssistantBlock::ToolUse {
                            id: "call-ok".into(),
                            name: "lookup".into(),
                            args: serde_json::value::to_raw_value(&json!({"q": "a"}))?,
                            meta: None,
                        },
                        AssistantBlock::ToolUse {
                            id: "call-failed".into(),
                            name: "lookup".into(),
                            args: serde_json::value::to_raw_value(&json!({"q": "b"}))?,
                            meta: None,
                        },
                    ],
                    StopReason::ToolUse,
                )),
                Message::tool_results(vec![
                    ToolResult::new("call-ok".into(), "found a".into(), false),
                    ToolResult::new("call-failed".into(), "lookup b failed".into(), true),
                ]),
            ],
        );

        let body = client.build_request_body(&request)?;
        let parts = body["contents"][2]["parts"]
            .as_array()
            .ok_or("missing tool result parts")?;
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["functionResponse"]["name"], "lookup");
        assert_eq!(
            parts[0]["functionResponse"]["response"],
            json!({"output": "found a"})
        );
        assert_eq!(parts[1]["functionResponse"]["name"], "lookup");
        assert_eq!(
            parts[1]["functionResponse"]["response"],
            json!({"error": "lookup b failed"})
        );
        assert!(
            parts
                .iter()
                .all(|part| part.get("thoughtSignature").is_none())
        );
        Ok(())
    }

    #[test]
    fn gemini_tool_result_with_image_preserves_inline_data()
    -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::value::RawValue;
        let client = GeminiClient::new("test-key".to_string());
        let args_raw = RawValue::from_string(json!({"url": "http://example.com"}).to_string())?;

        let request = LlmRequest::new(
            "gemini-3.1-pro-preview",
            vec![
                Message::User(UserMessage::text("take a screenshot")),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::ToolUse {
                        id: "call_1".to_string(),
                        name: "screenshot".into(),
                        args: args_raw,
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::with_blocks(
                        "call_1".to_string(),
                        vec![
                            ContentBlock::Text {
                                text: "captured".to_string(),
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
        let contents = body["contents"].as_array().ok_or("missing contents")?;

        // Last content entry is the tool result
        let tool_result_content = contents.last().ok_or("no last content")?;
        let parts = tool_result_content["parts"]
            .as_array()
            .ok_or("missing parts")?;

        // First part: functionResponse with text content, as the output
        let response = &parts[0]["functionResponse"]["response"];
        let content_str = response["output"].as_str().ok_or("output not string")?;
        assert!(
            content_str.contains("captured"),
            "text content should be preserved in functionResponse"
        );
        assert!(
            response.get("error").is_none(),
            "a successful result names no error"
        );

        // Second part: inlineData with the actual image
        assert!(
            parts.len() >= 2,
            "should have functionResponse + inlineData parts, got {} parts",
            parts.len()
        );
        let inline_data = &parts[1]["inlineData"];
        assert_eq!(
            inline_data["mimeType"].as_str(),
            Some("image/png"),
            "image mimeType should be preserved"
        );
        assert_eq!(
            inline_data["data"].as_str(),
            Some("iVBOR..."),
            "image base64 data should be preserved"
        );
        Ok(())
    }

    // =========================================================================
    // Google search tool injection tests
    // =========================================================================

    #[test]
    fn test_google_search_alongside_functions() -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef::new(
            "my_tool",
            "A test tool",
            serde_json::json!({"type": "object", "properties": {}}),
        ))])
        .with_gemini_tag_merge(|t| {
            t.google_search = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({}),
                ),
            );
        });
        let body = client.build_request_body(&request)?;
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(
            tools.len(),
            2,
            "should have functionDeclarations + google_search"
        );
        assert!(
            tools[0].get("functionDeclarations").is_some(),
            "first element should be functionDeclarations"
        );
        assert!(
            tools[1].get("google_search").is_some(),
            "second element should be google_search"
        );
        assert_eq!(
            body["toolConfig"]["includeServerSideToolInvocations"].as_bool(),
            Some(true),
            "mixed built-in + function tools must opt into server-side tool invocations"
        );
        Ok(())
    }

    #[test]
    fn test_google_search_alone() -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_gemini_tag_merge(|t| {
            t.google_search = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({}),
                ),
            );
        });
        let body = client.build_request_body(&request)?;
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(tools.len(), 1, "should have only google_search");
        assert!(tools[0].get("google_search").is_some());
        assert!(
            body.get("toolConfig").is_none() || body["toolConfig"].is_null(),
            "google_search alone should not force toolConfig"
        );
        Ok(())
    }

    #[test]
    fn test_no_google_search_when_absent() -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let client = GeminiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemini-1.5-pro",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef::new(
            "my_tool",
            "A test tool",
            serde_json::json!({"type": "object", "properties": {}}),
        ))]);
        let body = client.build_request_body(&request)?;
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(tools.len(), 1, "should only have functionDeclarations");
        assert!(tools[0].get("functionDeclarations").is_some());
        assert!(
            body.get("toolConfig").is_none() || body["toolConfig"].is_null(),
            "functionDeclarations alone should not force toolConfig"
        );
        Ok(())
    }

    #[tokio::test]
    async fn stream_dispatch_projects_canonical_replay_into_captured_request() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":1,"candidatesTokenCount":1}}"#,
            "",
        ]
        .join("\n");
        let (base_url, server) =
            spawn_gemini_stream_stub("gemini-3.5-flash", payload, Arc::clone(&seen)).await;
        let client = GeminiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gemini-3.5-flash",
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
        let bodies = seen.lock().expect("request body capture lock");
        assert_eq!(bodies.len(), 1);
        let contents = bodies[0]["contents"].as_array().expect("contents array");
        let assistant = contents
            .iter()
            .find(|message| message["role"] == "model")
            .expect("projected model message");
        assert_eq!(
            assistant["parts"][0],
            serde_json::json!({"text": "spoken replay"})
        );
        let observed = assistant["parts"][1]["text"].as_str().unwrap();
        assert!(observed.contains("voice-only discussion") && observed.contains("UNMEASURED"));
        assert!(observed.contains("Not proof"));
        server.abort();
    }

    #[test]
    fn replay_preserves_argument_objects_or_reports_an_invalid_request()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = GeminiClient::new("test-key".into());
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
                "gemini-2.5-flash",
                client.project_replay_messages(&messages)?,
            );
            client.build_request_body(&request)
        };
        for text in ["{}", r#"{"limit":3,"data":[true,null]}"#] {
            assert_eq!(
                build(text)?["contents"][1]["parts"][0]["functionCall"]["args"],
                serde_json::from_str::<Value>(text)?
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
        let client = GeminiClient::new("test-key".to_string());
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
        let client = GeminiClient::new("test-key".to_string());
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
        let client = GeminiClient::new("test-key".to_string());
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
    fn mcp_structured_gemini_nested_result_reaches_request_body() {
        let client = GeminiClient::new("test-key".into());
        let body = client
            .build_request_body(&mcp_structured_request("gemini-3.1-pro-preview", false))
            .unwrap();
        let parts = body["contents"][2]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 1);
        let result = &parts[0]["functionResponse"];
        assert_eq!(result["name"], "lookup");
        assert!(result["response"].get("error").is_none());
        assert_eq!(
            serde_json::from_str::<Value>(result["response"]["output"].as_str().unwrap()).unwrap(),
            mcp_structured_payload()
        );
    }

    #[test]
    fn mcp_structured_gemini_mixed_result_keeps_nested_text_and_image() {
        let client = GeminiClient::new("test-key".into());
        let body = client
            .build_request_body(&mcp_structured_request("gemini-3.1-pro-preview", true))
            .unwrap();
        let parts = body["contents"][2]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        let result = &parts[0]["functionResponse"];
        assert_eq!(result["name"], "lookup");
        assert!(result["response"].get("error").is_none());
        let text = result["response"]["output"].as_str().unwrap();
        let structured = text
            .strip_prefix("before\n[image: image/png]\nafter\n")
            .expect("ordered text and image projection");
        assert_eq!(
            serde_json::from_str::<Value>(structured).unwrap(),
            mcp_structured_payload()
        );
        assert_eq!(
            parts[1],
            serde_json::json!({"inlineData": {"mimeType": "image/png", "data": "cG5n"}})
        );
    }
}
