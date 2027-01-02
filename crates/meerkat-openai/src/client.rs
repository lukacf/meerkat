//! OpenAI API client - Responses API
//!
//! Implements the LlmClient trait for OpenAI's Responses API.
//! This client uses the /v1/responses endpoint which supports reasoning items.

mod opening;

use async_trait::async_trait;
use futures::StreamExt;
use meerkat_core::ToolChoice;
use meerkat_core::lifecycle::run_primitive::{
    OpenAiPromptCacheRetention, OpenAiProviderTag, ProviderTag,
};
use meerkat_core::schema::{CompiledSchema, SchemaError};
use meerkat_core::{
    AssistantBlock, BlockAssistantMessage, ContentBlock, ImageData, ImageGenerationIntent,
    ImageGenerationWarning, ImageProviderErrorCode, ImageProviderTerminalObservation, Message,
    OpenAiImageMetadata, OutputSchema, Provider, ProviderImageMetadata, ProviderMeta,
    ProviderStopDetail, RevisedPromptDisposition, RevisedPromptSource, ServerToolKind, StopReason,
    SystemNoticeBlock, SystemNoticeMessage, ToolResult, Usage, UserMessage,
};
use meerkat_llm_core::{
    ImageGenerationExecutor, LlmClient, LlmDoneOutcome, LlmEvent, LlmRequest, LlmStream,
    PreparedLlmRequest, ProviderGeneratedImage, ProviderImageGenerationOutput,
    ProviderImageGenerationRequest, dimensions_from_size_preference,
    media_type_from_format_preference, normalize_base64_image_data,
};
use meerkat_llm_core::{LlmError, ToolChoiceRefusal};
use meerkat_llm_core::{http, streaming};
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::image_generation::{
    OpenAiImageGenerationProfile, OpenAiImageOutputOptions, OpenAiImageProviderParams,
    OpenAiImagesApiEndpoint, OpenAiImagesApiPlan, OpenAiImagesApiRequestShape,
    OpenAiResponsesImagePlan,
};

use meerkat_core::image_generation::ImageGenerationProviderProfile;

/// Extract the typed OpenAI provider tag from a request.
pub(crate) fn openai_tag(request: &LlmRequest) -> Option<&OpenAiProviderTag> {
    match request.provider_params.as_ref()? {
        ProviderTag::OpenAi(t) => Some(t),
        _ => None,
    }
}

/// The request's OpenAI tag as a backend receives it. A backend that has
/// admitted Meerkat's prompt-cache fields
/// ([`meerkat_core::provider_matrix::OpenAiBackendKind::admits_prompt_cache_fields`])
/// gets the tag as it is. Any other gets none of them, whether they came from
/// the factory's model defaults or a host's explicit `provider_params`, a
/// disabled cache included: the opt-out is itself a cache field (#1669).
pub(crate) fn admitted_openai_tag(
    request: &LlmRequest,
    admits_prompt_cache_fields: bool,
) -> Option<Cow<'_, OpenAiProviderTag>> {
    let tag = openai_tag(request)?;
    if admits_prompt_cache_fields || !carries_prompt_cache_fields(tag) {
        return Some(Cow::Borrowed(tag));
    }
    tracing::debug!(
        model = %request.model,
        "prompt-cache fields dropped: this OpenAI backend has not admitted them"
    );
    let mut gated = tag.clone();
    clear_prompt_cache_fields(&mut gated);
    Some(Cow::Owned(gated))
}

fn carries_prompt_cache_fields(tag: &OpenAiProviderTag) -> bool {
    tag.prompt_cache_enabled.is_some()
        || tag.prompt_cache_key.is_some()
        || tag.prompt_cache_retention.is_some()
        || tag.prompt_cache_options.is_some()
}

/// Clear every prompt-cache field of `tag`; see [`admitted_openai_tag`].
pub(crate) fn clear_prompt_cache_fields(tag: &mut OpenAiProviderTag) {
    tag.prompt_cache_enabled = None;
    tag.prompt_cache_key = None;
    tag.prompt_cache_retention = None;
    tag.prompt_cache_options = None;
}

/// Whether a request failed because its established connection broke: an
/// I/O error of kind connection reset, connection aborted, broken pipe or
/// unexpected end of file anywhere in the error's source chain. A peer that
/// closes the connection without a reset leaves no I/O error and is not one.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn connection_broke(error: &reqwest::Error) -> bool {
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>()
            && matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
            )
        {
            return true;
        }
        source = cause.source();
    }
    false
}

/// Project only the final wire target and provider-hosted capabilities. Policy
/// remains with the work owner; ordinary function tools are client-dispatched.
pub(crate) fn prepare_wire_authorization(
    prepared: Option<&PreparedLlmRequest>,
    endpoint: &str,
    body: &Value,
) -> Result<Option<meerkat_core::authorization::PreparedOperationCheck>, LlmError> {
    let Some(prepared) = prepared.filter(|request| request.authorization().is_some()) else {
        return Ok(None);
    };
    // Browser Fetch redirect control is not owned by this adapter yet.
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (prepared, endpoint, body);
        Err(LlmError::operation_refused(
            meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let wire_model = body.get("model").and_then(Value::as_str).ok_or_else(|| {
            LlmError::operation_refused(
                meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
            )
        })?;
        let capabilities = body
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|tool| match tool.get("type").and_then(Value::as_str) {
                Some("function") | None => None,
                Some("web_search" | "web_search_preview") => Some(ServerToolKind::WebSearch),
                Some(kind) => Some(ServerToolKind::ProviderNative {
                    name: kind.to_owned(),
                }),
            })
            .collect();
        prepared.prepare_model_authorization(endpoint, wire_model, capabilities)
    }
}

/// Client for OpenAI Responses API
pub struct OpenAiClient {
    api_key: Option<String>,
    base_url: String,
    responses_path: String,
    backend_wire: OpenAiBackendWire,
    /// The provider HTTP client, or why it could not be built. A failed
    /// build fails each request with that error instead of substituting a
    /// default client, whose redirect policy would follow redirects.
    http: Result<reqwest::Client, LlmError>,
    #[cfg(not(target_arch = "wasm32"))]
    checked_http: std::sync::OnceLock<Result<reqwest::Client, LlmError>>,
    /// Extra headers emitted on every request (e.g. `ChatGPT-Account-ID`,
    /// `X-OpenAI-Fedramp`). Populated by provider runtimes when the
    /// backend is the ChatGPT backend and the OAuth token's JWT carries
    /// identity claims per Codex `bearer_auth_provider.rs:23-38`.
    extra_headers: Vec<(String, String)>,
    /// Dynamic authorizer — when set, replaces the `Authorization:
    /// Bearer <api_key>` header path with `HttpAuthorizer::authorize`
    /// invocation. Used for ExternalAuthorizer flows that produce a
    /// DynamicAuthorizer envelope (host-managed OAuth refresh, etc.).
    authorizer: Option<std::sync::Arc<dyn meerkat_core::HttpAuthorizer>>,
    supports_image_input: bool,
    /// The GitHub Copilot Responses route identifies output items by their
    /// `output_index` slot; see [`Self::with_copilot_responses_item_identity`].
    copilot_responses_item_identity: bool,
    /// A model this client's backend lists under another id than the
    /// request's: the request's model and the id the wire names for it. Set
    /// by the GitHub Copilot route (`with_wire_model`).
    wire_model: Option<(String, String)>,
    /// Which service this client is as an issuer of continuity material
    /// (encrypted reasoning, item and response ids, hosted-tool items); see
    /// [`Self::continuity_issuer`].
    continuity_identity: ContinuityIdentity,
    /// What this process received from which issuer. Written by this
    /// client's response path, read by the replay owner.
    continuity_ledger: std::sync::Arc<meerkat_core::OpenAiContinuityLedger>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AzureOpenAiWireConfig {
    pub image_generation_deployment: Option<String>,
    pub image_generation_api_version: String,
}

impl Default for AzureOpenAiWireConfig {
    fn default() -> Self {
        Self {
            image_generation_deployment: None,
            image_generation_api_version: "preview".to_string(),
        }
    }
}

/// What a client is, as an issuer of continuity material, besides the base
/// URL it sends to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ContinuityIdentity {
    /// The backend of the client's wire.
    Backend,
    /// The Responses delegate of a self-hosted client. It speaks the public
    /// API's wire and is not the public API: it is the configured server
    /// that client declared, or a self-hosted server known by its base URL.
    SelfHosted { server: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OpenAiBackendWire {
    PublicOpenAi,
    ChatGptBackend,
    AzureOpenAi(AzureOpenAiWireConfig),
    /// The GitHub Copilot `/responses` route.
    Copilot,
}

impl OpenAiBackendWire {
    /// The backend kind this wire speaks to.
    fn backend_kind(&self) -> meerkat_core::provider_matrix::OpenAiBackendKind {
        match self {
            Self::PublicOpenAi => meerkat_core::provider_matrix::OpenAiBackendKind::OpenAiApi,
            Self::ChatGptBackend => {
                meerkat_core::provider_matrix::OpenAiBackendKind::ChatGptBackend
            }
            Self::AzureOpenAi(_) => meerkat_core::provider_matrix::OpenAiBackendKind::AzureOpenAi,
            Self::Copilot => meerkat_core::provider_matrix::OpenAiBackendKind::Copilot,
        }
    }

    /// Whether this backend has admitted Meerkat's prompt-cache fields,
    /// decided by [`meerkat_core::provider_matrix::OpenAiBackendKind::admits_prompt_cache_fields`].
    /// Every request this client sends passes it, whoever set the fields
    /// (#1669).
    fn admits_prompt_cache_fields(&self) -> bool {
        self.backend_kind().admits_prompt_cache_fields()
    }

    /// Whether this wire carries a hosted web search's evidence from one
    /// stateless step to the next: it asks for the sources each search
    /// consulted and replays them with the answer's `url_citation`
    /// annotations. Only the public OpenAI API wire does, the one a live
    /// provider row proves accepts them back. The ChatGPT backend, Azure
    /// OpenAI and Copilot wires keep the shape they had before: no sources
    /// asked for or replayed, and `annotations: []`.
    fn carries_web_search_evidence(&self) -> bool {
        matches!(self, Self::PublicOpenAi)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SystemMessageMode {
    IncludeInInput,
    ExtractToInstructions,
}

/// The renderer records each authored boundary with the number of input
/// items in its prefix. A single message can produce several items.
struct LoweredResponsesRequest {
    body: Value,
    system_mode: SystemMessageMode,
    boundaries: Vec<(meerkat_core::CacheBreakpointBoundary, usize)>,
}

/// Dispatch keeps the full JSON array. For sizing we can instead emit
/// completed items incrementally, retaining only the current message's
/// mutable items (e.g. a batch awaiting its last eligible breakpoint).
struct ResponsesInput<'a> {
    items: Vec<Value>,
    encoded: Option<&'a mut Vec<u8>>,
    emitted: usize,
    sorted: bool,
}

impl<'a> ResponsesInput<'a> {
    fn new(capacity: usize, encoded: Option<&'a mut Vec<u8>>) -> Self {
        let Some(bytes) = encoded else {
            return Self {
                items: Vec::with_capacity(capacity),
                encoded: None,
                emitted: 0,
                sorted: false,
            };
        };
        // Reserve a rough allowance for each item's keys and short text.
        let _ = bytes.try_reserve_exact(capacity.saturating_mul(128));
        // Match serde_json::Map even when a downstream dependency
        // enables preserve_order through feature unification.
        let mut order = serde_json::Map::new();
        order.insert("z".into(), Value::Null);
        order.insert("a".into(), Value::Null);
        let sorted = order.keys().next().is_some_and(|key| key == "a");
        Self {
            items: Vec::new(),
            encoded: Some(bytes),
            emitted: 0,
            sorted,
        }
    }

    fn len(&self) -> usize {
        self.emitted + self.items.len()
    }

    #[inline]
    fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
        let mut item = serde_json::Map::with_capacity(N);
        for (key, value) in fields {
            item.insert(key.to_owned(), value);
        }
        Value::Object(item)
    }

    #[inline]
    fn push_object<const N: usize>(
        &mut self,
        mut fields: [(&str, Value); N],
    ) -> Result<(), LlmError> {
        // Keep the order of mixed assistant blocks. A preceding mutable
        // item and its successors are emitted together at message end.
        if let Some(bytes) = self.encoded.as_deref_mut()
            && self.items.is_empty()
        {
            if self.sorted {
                fields.sort_unstable_by_key(|(key, _)| *key);
            }
            if self.emitted > 0 {
                bytes.push(b',');
            }
            OpenAiClient::write_input_fields(bytes, fields.iter().map(|(k, v)| (*k, v)), true)
                .map_err(OpenAiClient::request_encoding_error)?;
            self.emitted += 1;
        } else {
            self.items.push(Self::object(fields));
        }
        Ok(())
    }

    fn finish_message(&mut self) -> Result<(), LlmError> {
        if let Some(bytes) = self.encoded.as_deref_mut()
            && !self.items.is_empty()
        {
            if self.emitted > 0 {
                bytes.push(b',');
            }
            OpenAiClient::write_input_items(bytes, &self.items, true)
                .map_err(OpenAiClient::request_encoding_error)?;
            self.emitted += self.items.len();
            self.items.clear();
        }
        Ok(())
    }
}

/// Which lowered input items carry an explicit `prompt_cache_breakpoint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponsesCacheBreakpoints {
    /// OpenAI places breakpoints (implicit mode or the provider default).
    None,
    /// Explicit mode: every eligible input item, append-monotone, so the
    /// last input before the previous run's output always carries one.
    EveryInput,
    /// Implicit mode on a model that also accepts explicit breakpoints: one
    /// marker on the last input at or before the previous run's output
    /// ([`meerkat_core::prior_run_cache_anchor`]), when there is one. The
    /// implicit breakpoint writes only at the end of each request, so without
    /// this marker a run that starts on a cold cache leaves no entry a
    /// `fork_off` child cut at the previous turn end can read.
    ///
    /// Every input that can become the anchor is lowered as content parts
    /// even when unmarked, so marking it later adds only the marker and
    /// leaves the item's content bytes as the earlier requests sent them.
    ///
    /// Assumption: OpenAI keys cache entries on the prompt content and treats
    /// `prompt_cache_breakpoint` as placement metadata, not prefix content.
    /// The prompt-caching guide (developers.openai.com/api/docs/guides/
    /// prompt-caching) describes implicit breakpoints moving to "the end of
    /// the latest eligible message" on every request and explicit ones being
    /// added "without turning off the implicit breakpoint", which only
    /// works if markers are not hashed. If OpenAI did hash them, the anchor
    /// item would change bytes as the anchor moves, and each run boundary
    /// would re-bill from the previous anchor onward.
    ///
    /// This mode never authors cache-breakpoint evidence
    /// ([`LlmClient::authored_cache_breakpoints`] only lowers explicit mode),
    /// so it does not enter the per-request evidence path.
    ImplicitWithTurnAnchor { anchor_message: Option<usize> },
}

impl ResponsesCacheBreakpoints {
    fn authors(self, message_index: usize) -> bool {
        match self {
            Self::None => false,
            Self::EveryInput => true,
            Self::ImplicitWithTurnAnchor { anchor_message } => {
                anchor_message == Some(message_index)
            }
        }
    }

    /// Whether unmarked inputs that could carry a breakpoint are lowered as
    /// content parts rather than bare strings.
    fn lowers_inputs_as_parts(self) -> bool {
        matches!(self, Self::ImplicitWithTurnAnchor { .. })
    }

    /// The breakpoint placement `request` asks for, from its OpenAI tag as
    /// the client's backend admits it (see `OpenAiClient::wire_openai_tag`).
    fn for_request(request: &LlmRequest, tag: Option<&OpenAiProviderTag>) -> Self {
        use meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode;
        let Some(tag) = tag.filter(|tag| tag.prompt_cache_enabled != Some(false)) else {
            return Self::None;
        };
        match tag.prompt_cache_options.and_then(|options| options.mode) {
            Some(OpenAiPromptCacheMode::Explicit) => Self::EveryInput,
            Some(OpenAiPromptCacheMode::Implicit)
                if crate::request_support::supports_prompt_cache_mode(
                    &request.model,
                    OpenAiPromptCacheMode::Explicit,
                ) == Some(true) =>
            {
                Self::ImplicitWithTurnAnchor {
                    anchor_message: Self::turn_anchor_input(&request.messages),
                }
            }
            _ => Self::None,
        }
    }

    /// The last input message at or before the previous run's output.
    fn turn_anchor_input(messages: &[Message]) -> Option<usize> {
        let anchor = meerkat_core::prior_run_cache_anchor(messages)?;
        messages.get(..=anchor)?.iter().rposition(|message| {
            matches!(
                message,
                Message::User(_) | Message::SystemNotice(_) | Message::ToolResults { .. }
            )
        })
    }
}

// ChatGPT's Responses wire exposes one top-level instruction string. The
// provider request builder therefore accepts at most one leading System row;
// distinct canonical messages are never delimiter-joined into an ambiguous
// string.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenAiContinuationPlan {
    previous_response_id: String,
    replay_from_message_index: usize,
}

#[derive(Clone, Copy)]
pub(crate) enum OpenAiReplayProjectionMode {
    Responses,
    ChatCompletions,
}

fn invalid_replay(message: impl Into<String>) -> LlmError {
    LlmError::InvalidRequest {
        message: message.into(),
    }
}

/// The longest `call_id`, in bytes, that a Responses request is given.
///
/// The limit is the provider's. It is not documented in this tree: it was
/// observed in the provider's refusal of a request whose `call_id` was
/// longer, which named a maximum length of 64. Change it here if the
/// provider's limit changes. Bytes are counted, and an id never has more
/// characters than bytes, so an id within this bound is within the
/// provider's whichever of the two it counts.
///
/// The bound is applied to every Responses target alike, a self-hosted
/// server included, whoever issued the id: see the tradeoff at
/// [`ResponsesCallIds`].
const RESPONSES_CALL_ID_MAX_BYTES: usize = 64;

/// What every derived `call_id` starts with.
const DERIVED_CALL_ID_PREFIX: &str = "call_sha256_";

/// How many lowercase hex digits of the stored id's SHA-256 follow the
/// prefix of a derived `call_id`.
const DERIVED_CALL_ID_HEX_DIGITS: usize = 32;

const _: () = assert!(
    DERIVED_CALL_ID_PREFIX.len() + DERIVED_CALL_ID_HEX_DIGITS <= RESPONSES_CALL_ID_MAX_BYTES
);

/// Whether `id` has the shape of a derived `call_id`: the prefix, then
/// exactly [`DERIVED_CALL_ID_HEX_DIGITS`] lowercase hex digits.
fn has_derived_call_id_shape(id: &str) -> bool {
    id.strip_prefix(DERIVED_CALL_ID_PREFIX)
        .is_some_and(|digits| {
            digits.len() == DERIVED_CALL_ID_HEX_DIGITS
                && digits
                    .bytes()
                    .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// The `call_id` derived from a stored tool-use id: the prefix and the
/// first [`DERIVED_CALL_ID_HEX_DIGITS`] hex digits of the id's SHA-256. It
/// depends on the stored id alone, so it is the same in a call, in its
/// output and in every request that derives.
fn derived_call_id(stored: &str) -> String {
    let digest = meerkat_core::approval::decision::Sha256Digest::of(stored.as_bytes());
    let digits = digest.as_str();
    let digits = digits.rsplit(':').next().unwrap_or(digits);
    let mut call_id =
        String::with_capacity(DERIVED_CALL_ID_PREFIX.len() + DERIVED_CALL_ID_HEX_DIGITS);
    call_id.push_str(DERIVED_CALL_ID_PREFIX);
    call_id.extend(digits.chars().take(DERIVED_CALL_ID_HEX_DIGITS));
    call_id
}

/// What a Responses lowering carries, which decides whether it may replace
/// a stored tool-use id ([`ResponsesCallIds`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponsesCallIdMode {
    /// The request carries the history itself: every call item it holds
    /// comes with its output item, so the two can be given one `call_id`
    /// that is not the stored one.
    FullReplay,
    /// The request continues a response the service stored
    /// (`previous_response_id`) and carries only what followed the
    /// service's own last step. A result in it answers a call of that
    /// step, which the service holds under the id it issued and this
    /// process stored as returned: any other `call_id` would name a call
    /// the service does not have. Every id is written as stored.
    ContinuationSuffix,
}

/// The `call_id`s one Responses lowering writes for stored tool-use ids.
///
/// A stored tool-use id belongs to the conversation: another provider, or
/// another server, may have issued it under no length rule, and the
/// provider refuses a whole request for one `call_id` over its limit. In a
/// request that carries the history ([`ResponsesCallIdMode::FullReplay`])
/// an id the request can carry is written as stored. Any other is
/// replaced, in the request only, by a short id derived from it
/// ([`derived_call_id`]). The stored transcript keeps the id it has, so
/// every other wire still reads the stored one.
///
/// The tradeoff: the rule does not ask who issued an id. An id the target
/// itself issued is replaced too in a full replay when it is over the
/// bound or has the derived shape. The hosted services issue no such id
/// (they refuse one). A self-hosted Responses server that issues such ids
/// is sent the derived `call_id` in place of its own, on the call and on
/// its output alike, so the two still match in the request.
///
/// A continuation ([`ResponsesCallIdMode::ContinuationSuffix`]) is exempt:
/// it carries a result without its call, and the service holds that call
/// under the id it issued, so there the stored id is the only one that
/// matches. The full replay a refused continuation falls back to derives.
///
/// No two stored ids of one lowering are written as one `call_id`:
///
/// - A stored id written as stored never equals a derived `call_id`. Every
///   derived `call_id` has the derived shape
///   ([`has_derived_call_id_shape`]), and where ids are derived a stored id
///   of that shape is not written as stored: it is derived again, whatever
///   its length.
/// - Two stored ids that derive one `call_id` are refused
///   ([`Self::admit`]); the request is not built.
struct ResponsesCallIds<'m> {
    mode: ResponsesCallIdMode,
    /// Each derived `call_id` of this lowering, and the stored id it is for.
    derived: HashMap<String, &'m str>,
}

impl<'m> ResponsesCallIds<'m> {
    fn new(mode: ResponsesCallIdMode) -> Self {
        Self {
            mode,
            derived: HashMap::new(),
        }
    }

    /// The `call_id` this lowering writes for `stored`, in a call item and
    /// in its output item alike.
    fn lower(&mut self, stored: &'m str) -> Result<Cow<'m, str>, LlmError> {
        let as_stored = match self.mode {
            ResponsesCallIdMode::ContinuationSuffix => true,
            ResponsesCallIdMode::FullReplay => {
                stored.len() <= RESPONSES_CALL_ID_MAX_BYTES && !has_derived_call_id_shape(stored)
            }
        };
        if as_stored {
            return Ok(Cow::Borrowed(stored));
        }
        self.admit(stored, derived_call_id(stored)).map(Cow::Owned)
    }

    /// Record that `derived` stands for `stored` in this lowering. A
    /// `call_id` that already stands for another stored id is refused as an
    /// invalid request, in words that hold nothing of either id: sent, it
    /// would pair an output with another id's call.
    fn admit(&mut self, stored: &'m str, derived: String) -> Result<String, LlmError> {
        match self.derived.get(derived.as_str()) {
            Some(other) if *other != stored => Err(invalid_replay(
                "two stored tool-use ids of this request derive the same Responses call_id",
            )),
            Some(_) => Ok(derived),
            None => {
                self.derived.insert(derived.clone(), stored);
                Ok(derived)
            }
        }
    }
}

fn is_url_citation(annotation: &Value) -> bool {
    annotation.get("type").and_then(Value::as_str) == Some("url_citation")
}

/// Return only message annotations that prove OpenAI web-search provenance.
///
/// The Responses API includes `annotations: []` on ordinary output text and
/// can also carry annotation kinds unrelated to web search. Presence of the
/// field is therefore not evidence that a server-side search ran.
pub(crate) fn web_search_message_annotations(value: &Value) -> Option<Vec<Value>> {
    let annotations = value.as_array()?;
    let web_citations = annotations
        .iter()
        .filter(|annotation| is_url_citation(annotation))
        .cloned()
        .collect::<Vec<_>>();
    (!web_citations.is_empty()).then_some(web_citations)
}

/// The `message_annotations` server content of one assistant message: its
/// web-search citations, and how many `output_text` parts its text has.
/// Citation indices count from the start of their own part, and the parts
/// are joined into one text at capture, so only the citations of a message
/// with one text part can be placed on its replayed text.
pub(crate) fn message_citations_content(annotations: Vec<Value>, text_parts: usize) -> Value {
    serde_json::json!({
        "type": "message_annotations",
        "annotations": annotations,
        "text_parts": text_parts,
    })
}

/// The `include` entry that asks for the sources a hosted web search
/// consulted, inside its `web_search_call` item.
const WEB_SEARCH_SOURCES_INCLUDE: &str = "web_search_call.action.sources";

/// Add `field` to a Responses request's `include` list, once.
fn include_response_field(body: &mut Value, field: &str) {
    match body.get_mut("include").and_then(Value::as_array_mut) {
        Some(include) => {
            if !include.iter().any(|entry| entry.as_str() == Some(field)) {
                include.push(Value::String(field.to_owned()));
            }
        }
        None => body["include"] = serde_json::json!([field]),
    }
}

/// Whether `content` is a `message_annotations` block holding at least one
/// `url_citation`: the web-search citations of one assistant message,
/// captured beside its text.
fn is_web_search_citations(content: &Value) -> bool {
    content.get("type").and_then(Value::as_str) == Some("message_annotations")
        && content
            .get("annotations")
            .and_then(Value::as_array)
            .is_some_and(|annotations| annotations.iter().any(is_url_citation))
}

/// A replayed `web_search_call` as a wire not proven to accept its sources
/// receives it: `action.sources` removed, the rest as captured.
fn without_web_search_sources(item: &Value) -> Value {
    let mut item = item.clone();
    if let Some(action) = item.get_mut("action").and_then(Value::as_object_mut) {
        action.remove("sources");
    }
    item
}

/// The `url_citation` annotations captured beside the assistant messages of
/// one replayed assistant turn, by message item id.
#[derive(Default)]
struct WebSearchCitations<'a> {
    by_message: HashMap<&'a str, &'a [Value]>,
    /// Messages whose citations cannot be placed on the replayed text: its
    /// text came from several parts, the block does not say how many (it was
    /// recorded before the part count was), or the message has more than one
    /// citations block.
    unplaceable: HashSet<&'a str>,
}

impl<'a> WebSearchCitations<'a> {
    fn of(blocks: &'a [AssistantBlock]) -> Self {
        let mut citations = Self::default();
        for block in blocks {
            let AssistantBlock::ServerToolContent {
                id: Some(id),
                content,
                ..
            } = block
            else {
                continue;
            };
            if !is_web_search_citations(content) {
                continue;
            }
            let Some(annotations) = content.get("annotations").and_then(Value::as_array) else {
                continue;
            };
            let one_text_part = content.get("text_parts").and_then(Value::as_u64) == Some(1);
            if !one_text_part
                || citations
                    .by_message
                    .insert(id.as_str(), annotations.as_slice())
                    .is_some()
            {
                citations.unplaceable.insert(id.as_str());
            }
        }
        citations
    }

    /// The annotations replayed on message `id`, whose text is `text`: its
    /// `url_citation` entries whose character range fits the text. A range
    /// that does not fit is dropped, never moved.
    fn for_message(&self, id: &str, text: &str) -> Vec<Value> {
        if self.unplaceable.contains(id) {
            return Vec::new();
        }
        let Some(annotations) = self.by_message.get(id) else {
            return Vec::new();
        };
        let chars = text.chars().count();
        annotations
            .iter()
            .filter(|annotation| is_url_citation(annotation) && citation_fits(annotation, chars))
            .cloned()
            .collect()
    }
}

/// Whether a citation's `start_index..end_index` lies within a text of
/// `chars` characters.
fn citation_fits(annotation: &Value, chars: usize) -> bool {
    let index = |field: &str| {
        annotation
            .get(field)
            .and_then(Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())
    };
    matches!(
        (index("start_index"), index("end_index")),
        (Some(start), Some(end)) if start <= end && end <= chars
    )
}

fn project_openai_content_blocks(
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
                        "OpenAI replay cannot apply user-content disposition {disposition:?}"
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

fn project_openai_tool_result(
    replay_application: &mut meerkat_core::ReplayApplication<'_>,
    message: meerkat_core::ReplayMessageIndex,
    result_index: meerkat_core::ReplayToolResultIndex,
    result: &ToolResult,
) -> Result<ToolResult, LlmError> {
    replay_application
        .project_tool_result(message, result_index, result)
        .map_err(|error| invalid_replay(error.to_string()))
}

/// What a projection decided, carried with the request it prepared
/// (`LlmReplayProjection::with_replay_witness`): the service the projecting
/// client is, and a ledger of its own that knows exactly the steps the
/// projection admitted. The client that later lowers, measures and sends the
/// request reads this instead of the process ledger, so every use of one
/// request sees one decision whatever the process receives or forgets in
/// between.
#[derive(Debug, Clone)]
pub(crate) struct OpenAiReplayDecision {
    target: meerkat_core::OpenAiContinuityTarget,
}

impl OpenAiReplayDecision {
    /// Freeze the decision of a projection of `source` made for `issuer`:
    /// `projected` keeps continuity material only on the steps that were
    /// admitted, so those steps are recorded, as received from `issuer`, in
    /// a ledger that belongs to this request and never forgets.
    pub(crate) fn freeze(
        receiver: &meerkat_core::OpenAiContinuityTarget,
        source: &[Message],
        projected: &[Message],
    ) -> Self {
        let issuer = receiver.issuer();
        let ledger = meerkat_core::OpenAiContinuityLedger::with_generation(usize::MAX);
        for message in projected {
            if let Message::BlockAssistant(assistant) = message {
                ledger.record_step(issuer, &assistant.blocks);
            }
        }
        // Only the last assistant can be continued. Freeze its actual
        // response/history binding, not one inferred from the transcript.
        if let Some((index, assistant)) =
            projected
                .iter()
                .enumerate()
                .rev()
                .find_map(|(i, row)| match row {
                    Message::BlockAssistant(step) => Some((i, step)),
                    _ => None,
                })
            && let Some(id) = assistant
                .blocks
                .iter()
                .rev()
                .find_map(openai_response_id_from_block)
        {
            receiver.retain_response_prefix_in(&ledger, id, &projected[..index]);
        }
        // The one trace of a decision that otherwise shows only as missing
        // reasoning: how many steps carried provider material, and how many
        // of them go out as the service returned them. The service is named
        // by its kind; no endpoint and no material is logged.
        let carrying = |messages: &[Message]| {
            messages
                .iter()
                .filter(|message| {
                    matches!(message, Message::BlockAssistant(assistant) if assistant
                    .blocks
                    .iter()
                    .any(|block| {
                        meerkat_core::OpenAiContinuityMaterial::of_block(block)
                            .next()
                            .is_some()
                    }))
                })
                .count()
        };
        let with_material = carrying(source);
        let as_received = carrying(projected);
        tracing::debug!(
            service = ?issuer.service(),
            steps_with_provider_material = with_material,
            replayed_as_received = as_received,
            sent_in_plain_form = with_material.saturating_sub(as_received),
            "OpenAI-family replay decision"
        );
        Self {
            target: meerkat_core::OpenAiContinuityTarget::new(
                issuer.clone(),
                std::sync::Arc::new(ledger),
            ),
        }
    }

    /// The decision as a replay target, when it was made for `issuer`.
    pub(crate) fn target_for(
        &self,
        issuer: &meerkat_core::OpenAiContinuityIssuer,
    ) -> Option<meerkat_core::OpenAiContinuityTarget> {
        (self.target.issuer() == issuer).then(|| self.target.clone())
    }

    pub(crate) fn witness(self) -> meerkat_llm_core::LlmRequestRouteWitness {
        meerkat_llm_core::LlmRequestRouteWitness::new(self)
    }
}

/// Test scaffolding: record every assistant step of `messages` in `ledger`
/// as received from `issuer`.
#[cfg(test)]
pub(crate) fn record_received_for_test(
    ledger: &meerkat_core::OpenAiContinuityLedger,
    issuer: &meerkat_core::OpenAiContinuityIssuer,
    messages: &[Message],
) {
    for (index, message) in messages.iter().enumerate() {
        if let Message::BlockAssistant(assistant) = message {
            ledger.record_response_for_request(
                issuer,
                &messages[..index],
                assistant
                    .blocks
                    .iter()
                    .flat_map(meerkat_core::OpenAiContinuityMaterial::of_block),
            );
        }
    }
}

fn openai_reasoning_replayable(
    mode: OpenAiReplayProjectionMode,
    meta: &Option<Box<ProviderMeta>>,
) -> bool {
    matches!(mode, OpenAiReplayProjectionMode::Responses)
        && matches!(meta.as_deref(), Some(ProviderMeta::OpenAi { .. }))
}

fn openai_server_tool_content_replayable(
    mode: OpenAiReplayProjectionMode,
    content: &Value,
) -> bool {
    match mode {
        OpenAiReplayProjectionMode::Responses => matches!(
            content.get("type").and_then(Value::as_str),
            Some(
                "web_search_call"
                    | "web_search_result"
                    | "file_search_call"
                    | "computer_call"
                    | "code_interpreter_call"
                    | "image_generation_call"
                    | "mcp_call"
                    | "mcp_list_tools"
                    | "mcp_approval_request"
            )
        ),
        OpenAiReplayProjectionMode::ChatCompletions => false,
    }
}

fn openai_response_id_from_meta(meta: &Option<Box<ProviderMeta>>) -> Option<&str> {
    match meta.as_deref() {
        Some(
            ProviderMeta::OpenAi {
                response_id: Some(response_id),
                ..
            }
            | ProviderMeta::OpenAiAssistantMessage {
                response_id: Some(response_id),
                ..
            }
            | ProviderMeta::OpenAiResponse { response_id },
        ) => Some(response_id.as_str()),
        _ => None,
    }
}

fn openai_response_id_from_block(block: &AssistantBlock) -> Option<&str> {
    match block {
        AssistantBlock::Text { meta, .. }
        | AssistantBlock::Reasoning { meta, .. }
        | AssistantBlock::ToolUse { meta, .. }
        | AssistantBlock::Transcript { meta, .. }
        | AssistantBlock::ServerToolContent { meta, .. } => openai_response_id_from_meta(meta),
        AssistantBlock::Image { .. } | _ => None,
    }
}

pub(crate) fn openai_response_meta(response_id: Option<&str>) -> Option<Box<ProviderMeta>> {
    response_id.map(|response_id| {
        Box::new(ProviderMeta::OpenAiResponse {
            response_id: response_id.to_string(),
        })
    })
}

fn openai_response_id_from_response(response: &Value) -> Option<String> {
    response
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_string)
}

/// The server-side continuation a `store: true` request may ask for: the
/// response id of the transcript's last assistant step, with only what
/// followed it as input. The id is one of the continuity values a service
/// issues, so the shortcut exists only when `continuity` admits that step
/// (this process received it from the target service); a step of another
/// service, or of unknown issuer, is never named, and neither is an older
/// step behind it.
fn openai_continuation_plan(
    request: &LlmRequest,
    continuity: Option<&meerkat_core::OpenAiContinuityTarget>,
) -> Option<OpenAiContinuationPlan> {
    let tag = openai_tag(request)?;
    if tag.store != Some(true) {
        return None;
    }

    let (index, assistant) =
        request
            .messages
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, message)| match message {
                Message::BlockAssistant(assistant) => Some((index, assistant)),
                _ => None,
            })?;
    let admission = meerkat_core::ReplayStepAdmission::of(
        meerkat_core::ReplayWireFamily::OpenAi,
        continuity,
        &assistant.blocks,
    );
    assistant
        .blocks
        .iter()
        .rev()
        .filter(|block| {
            meerkat_core::replay_provider_metadata(block)
                .is_some_and(|metadata| admission.admits(metadata))
        })
        .find_map(openai_response_id_from_block)
        .map(|response_id| OpenAiContinuationPlan {
            previous_response_id: response_id.to_string(),
            replay_from_message_index: index + 1,
        })
        .filter(|plan| plan.replay_from_message_index < request.messages.len())
}

/// Whether a continuation from the assistant step before
/// `replay_from_message_index` would leave out a System row that step never
/// saw. A continuation sends only the rows after the step, so every row
/// before it must have been in the request the step answered.
///
/// A System row among the conversation rows stands where it was appended,
/// so the transcript's own order says it was. A row inside the leading
/// System prefix has no order against the conversation: an
/// operator-instruction entry the request places there, a compaction
/// fold's snapshot and a prompt update's new version all enter it after
/// steps that stand behind them. Rows carry no sequence that orders a
/// System row against a step, so their times decide: the step saw a leading
/// System row only when that row is strictly older. A tie is not proof, and
/// neither is a row stored without its time, which reads as written when it
/// was loaded. A step that cannot be read proves nothing either.
fn openai_leading_system_row_follows_step(
    messages: &[Message],
    replay_from_message_index: usize,
) -> bool {
    let step = replay_from_message_index
        .checked_sub(1)
        .and_then(|index| messages.get(index));
    let Some(Message::BlockAssistant(step)) = step else {
        return true;
    };
    messages
        .iter()
        .map_while(|message| match message {
            Message::System(system) => Some(system),
            _ => None,
        })
        .any(|system| system.created_at >= step.created_at)
}

/// Project one assistant step for an OpenAI-wire target. `admission` says
/// whether the target is sent the step's continuity material
/// ([`meerkat_core::ReplayStepAdmission`]). A step that is not admitted
/// keeps what the conversation said (text, tool calls) and loses everything
/// a service issued: its reasoning items, its hosted-tool items (they carry
/// a provider item id and are paired with the step's reasoning item), an
/// identity-only empty message, and the metadata of what remains.
fn project_openai_assistant_blocks(
    replay_application: &mut meerkat_core::ReplayApplication<'_>,
    admission: meerkat_core::ReplayStepAdmission,
    message: meerkat_core::ReplayMessageIndex,
    mode: OpenAiReplayProjectionMode,
    web_search_evidence: bool,
    blocks: &[AssistantBlock],
) -> Result<Vec<AssistantBlock>, LlmError> {
    let mut projected = Vec::with_capacity(blocks.len());
    let admitted = |meta: &Option<Box<ProviderMeta>>| {
        meta.as_deref()
            .is_some_and(|metadata| admission.admits(metadata))
    };
    let has_output_item = blocks.iter().any(|block| match block {
        AssistantBlock::Text { text, meta } => {
            !text.is_empty()
                || (admitted(meta)
                    && matches!(
                        meta.as_deref(),
                        Some(ProviderMeta::OpenAiAssistantMessage { .. })
                    ))
        }
        AssistantBlock::Transcript { text, .. } => !text.is_empty(),
        AssistantBlock::ToolUse { .. } => true,
        AssistantBlock::ServerToolContent { content, .. } => {
            admission.admits_provider_items()
                && openai_server_tool_content_replayable(mode, content)
        }
        _ => false,
    });
    for (block_index, block) in blocks.iter().enumerate() {
        let projected_block = match block {
            AssistantBlock::Text { text, meta }
                if text.is_empty()
                    && !(admitted(meta)
                        && matches!(
                            meta.as_deref(),
                            Some(ProviderMeta::OpenAiAssistantMessage { .. })
                        )) =>
            {
                None
            }
            AssistantBlock::Text { .. } | AssistantBlock::ToolUse { .. } => {
                Some(admission.strip_foreign_metadata(block.clone()))
            }
            // Spoken transcripts replay back to the provider as plain text;
            // OpenAI Responses API sees the assistant's visible output
            // regardless of capture lane.
            AssistantBlock::Transcript { text, .. } if text.is_empty() => None,
            AssistantBlock::Transcript { text, source, .. } => Some(AssistantBlock::Text {
                text: source.text_for_model(text).into_owned(),
                meta: None,
            }),
            AssistantBlock::Reasoning { meta, .. }
                if has_output_item && admitted(meta) && openai_reasoning_replayable(mode, meta) =>
            {
                Some(block.clone())
            }
            AssistantBlock::ServerToolContent { content, .. }
                if admission.admits_provider_items()
                    && openai_server_tool_content_replayable(mode, content) =>
            {
                Some(admission.strip_foreign_metadata(block.clone()))
            }
            // A message's web-search citations, on a wire that carries search
            // evidence: the Responses lowering puts them back on that
            // message's text; they are never an input item of their own.
            AssistantBlock::ServerToolContent {
                id: Some(_),
                content,
                ..
            } if admission.admits_provider_items()
                && web_search_evidence
                && matches!(mode, OpenAiReplayProjectionMode::Responses)
                && is_web_search_citations(content) =>
            {
                Some(admission.strip_foreign_metadata(block.clone()))
            }
            AssistantBlock::Reasoning { .. }
            | AssistantBlock::ServerToolContent { .. }
            | AssistantBlock::Image { .. } => None,
            _ => {
                return Err(invalid_replay(
                    "OpenAI replay cannot project an unknown assistant block",
                ));
            }
        };
        replay_application
            .record_assistant(
                meerkat_core::ReplaySubject::AssistantBlock {
                    message,
                    block: meerkat_core::ReplayAssistantBlockIndex(block_index),
                },
                block,
                projected_block.as_ref(),
            )
            .map_err(|error| invalid_replay(error.to_string()))?;
        let source_meta = meerkat_core::replay_provider_metadata(block);
        if let Some(meta) = source_meta {
            replay_application
                .record_provider_metadata(
                    meerkat_core::ReplaySubject::ProviderMetadata {
                        message,
                        block: meerkat_core::ReplayAssistantBlockIndex(block_index),
                    },
                    meta,
                    block,
                    projected_block.as_ref(),
                )
                .map_err(|error| invalid_replay(error.to_string()))?;
        }

        if let Some(block) = projected_block {
            projected.push(block);
        }
    }

    Ok(projected)
}

#[cfg(test)]
fn project_openai_replay_messages(
    messages: &[Message],
    mode: OpenAiReplayProjectionMode,
) -> Result<Vec<Message>, LlmError> {
    project_openai_replay_messages_for_capabilities(messages, mode, true, true, None)
}

/// `continuity`: the service the target is and what this process received
/// from which service; `None` for a target that issues no Responses
/// continuity material or does not know which service it is.
pub(crate) fn project_openai_replay_messages_for_capabilities(
    messages: &[Message],
    mode: OpenAiReplayProjectionMode,
    image_input: bool,
    image_tool_results: bool,
    continuity: Option<&meerkat_core::OpenAiContinuityTarget>,
) -> Result<Vec<Message>, LlmError> {
    project_openai_replay_messages_for_target(
        messages,
        mode,
        image_input,
        image_tool_results,
        false,
        continuity,
    )
}

/// `web_search_evidence`: whether the target wire carries a hosted web
/// search's evidence across steps
/// (`OpenAiBackendWire::carries_web_search_evidence`); only then do an
/// assistant message's citations stay in its replayed history.
pub(crate) fn project_openai_replay_messages_for_target(
    messages: &[Message],
    mode: OpenAiReplayProjectionMode,
    image_input: bool,
    image_tool_results: bool,
    web_search_evidence: bool,
    continuity: Option<&meerkat_core::OpenAiContinuityTarget>,
) -> Result<Vec<Message>, LlmError> {
    let plan = openai_replay_plan(messages, mode, image_input, image_tool_results, continuity)?;
    project_openai_replay_with_plan(messages, mode, web_search_evidence, &plan)
}

fn openai_replay_plan(
    messages: &[Message],
    mode: OpenAiReplayProjectionMode,
    image_input: bool,
    image_tool_results: bool,
    continuity: Option<&meerkat_core::OpenAiContinuityTarget>,
) -> Result<meerkat_core::ReplayPlan, LlmError> {
    // Responses can now accept image parts in `function_call_output.output`.
    // This projection intentionally preserves inline tool-result images across
    // the replayed history for capable models, matching Anthropic semantics.
    // Callers that need cheaper historical replay should add an explicit
    // fresh-vs-historical projection policy instead of changing this default.
    let image_tool_results =
        matches!(mode, OpenAiReplayProjectionMode::Responses) && image_tool_results;
    meerkat_core::ReplayPlan::build_with_openai_continuity(
        messages,
        meerkat_core::ReplayTarget::new(
            meerkat_core::ReplayWireFamily::OpenAi,
            image_input,
            false,
            image_tool_results,
            if image_tool_results {
                meerkat_core::ReplayToolResultProjection::PreserveBlocks
            } else {
                meerkat_core::ReplayToolResultProjection::CollapseToText
            },
            match mode {
                OpenAiReplayProjectionMode::Responses => {
                    meerkat_core::ReplayReasoningProjection::ProviderNative
                }
                OpenAiReplayProjectionMode::ChatCompletions => {
                    meerkat_core::ReplayReasoningProjection::Omit
                }
            },
        ),
        continuity,
    )
    .map_err(|error| invalid_replay(error.to_string()))
}

// Pressure and dispatch each validate the current request. A prepared request
// may have replacement messages. Borrow only if the complete replay plan
// validates in place, otherwise let ordinary projection change or reject it.
fn validate_borrowed_openai_replay(
    plan: &meerkat_core::ReplayPlan,
    messages: &[Message],
) -> Result<bool, meerkat_core::ReplayPlanError> {
    use meerkat_core::{
        ReplayAssistantBlockIndex, ReplayMessageIndex, ReplaySubject, ReplayUserContentIndex,
    };
    // Check the shape first so a late unsupported block does not
    // require applying the plan to the same prefix twice.
    if !messages.iter().all(|message| match message {
        Message::System(_) => true,
        Message::User(user) => user
            .content
            .iter()
            .all(|block| matches!(block, ContentBlock::Text { .. })),
        Message::BlockAssistant(assistant) => {
            !assistant.blocks.is_empty()
                && assistant.blocks.iter().all(|block| match block {
                    AssistantBlock::Text { text, meta: None } => !text.is_empty(),
                    AssistantBlock::ToolUse { meta: None, .. } => true,
                    _ => false,
                })
        }
        Message::ToolResults { results, .. } => results.iter().all(|result| {
            result.host_metadata.is_empty()
                && result.settlement_failures.is_empty()
                && result
                    .content
                    .iter()
                    .all(|block| matches!(block, ContentBlock::Text { .. }))
        }),
        _ => false,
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
            Message::BlockAssistant(assistant) => {
                for (index, block) in assistant.blocks.iter().enumerate() {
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
            Message::ToolResults { results, .. } => {
                // The replay application still projects and records every
                // result. Keep no second transcript if all of them match.
                for (index, result) in results.iter().enumerate() {
                    let projected = application.project_tool_result(
                        message,
                        meerkat_core::ReplayToolResultIndex(index),
                        result,
                    )?;
                    if projected != *result {
                        return Ok(false);
                    }
                }
            }
            _ => return Ok(false),
        }
    }
    plan.validate_projected(messages, messages, application)?;
    Ok(true)
}

fn project_openai_replay_with_plan(
    messages: &[Message],
    mode: OpenAiReplayProjectionMode,
    web_search_evidence: bool,
    replay_plan: &meerkat_core::ReplayPlan,
) -> Result<Vec<Message>, LlmError> {
    let mut projected = Vec::with_capacity(messages.len());
    let mut replay_application = replay_plan.application();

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
                    project_openai_tool_result(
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
                content: project_openai_content_blocks(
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
                let blocks = project_openai_assistant_blocks(
                    &mut replay_application,
                    replay_plan.step_admission(message_index),
                    message_index,
                    mode,
                    web_search_evidence,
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

        let Some(message) = next_message else {
            continue;
        };
        projected.push(message);
    }

    replay_plan
        .validate_projected(messages, &projected, replay_application)
        .map_err(|error| invalid_replay(error.to_string()))?;
    Ok(projected)
}

impl OpenAiClient {
    /// The provider HTTP client; a failed build fails the request.
    fn http(&self) -> Result<&reqwest::Client, LlmError> {
        self.http.as_ref().map_err(Clone::clone)
    }

    fn model_supports_temperature(model: &str) -> bool {
        crate::request_support::supports_temperature(model)
    }

    fn model_supports_reasoning_payload(model: &str) -> bool {
        crate::request_support::supports_reasoning(model)
    }

    fn request_supports_temperature(request: &LlmRequest) -> bool {
        openai_tag(request)
            .and_then(|t| t.supports_temperature_override)
            .unwrap_or_else(|| Self::model_supports_temperature(&request.model))
    }

    fn request_supports_reasoning_payload(request: &LlmRequest) -> bool {
        openai_tag(request)
            .and_then(|t| t.supports_reasoning_override)
            .unwrap_or_else(|| Self::model_supports_reasoning_payload(&request.model))
    }

    /// Create a new OpenAI client with the given API key
    pub fn new(api_key: String) -> Self {
        Self::new_with_optional_api_key_and_base_url(
            Some(api_key),
            "https://api.openai.com".to_string(),
        )
    }

    /// Create a new OpenAI client with an explicit base URL
    pub fn new_with_base_url(api_key: String, base_url: String) -> Self {
        Self::new_with_optional_api_key_and_base_url(Some(api_key), base_url)
    }

    /// Create a new OpenAI client with an optional API key and explicit base URL.
    pub fn new_with_optional_api_key_and_base_url(
        api_key: Option<String>,
        base_url: String,
    ) -> Self {
        let http = http::build_http_client_for_base_url(reqwest::Client::builder(), &base_url);
        Self {
            api_key,
            base_url,
            responses_path: "v1/responses".to_string(),
            backend_wire: OpenAiBackendWire::PublicOpenAi,
            http,
            #[cfg(not(target_arch = "wasm32"))]
            checked_http: std::sync::OnceLock::new(),
            extra_headers: Vec::new(),
            authorizer: None,
            supports_image_input: true,
            copilot_responses_item_identity: false,
            wire_model: None,
            continuity_identity: ContinuityIdentity::Backend,
            continuity_ledger: meerkat_core::OpenAiContinuityLedger::process(),
        }
    }

    /// Give this client its own record of what it received from which
    /// issuer, in place of the one every client of the process shares. For a
    /// host or a test that runs clients which must not see each other's
    /// responses; a new ledger knows nothing, as a new process.
    #[must_use]
    pub fn with_continuity_ledger(
        mut self,
        ledger: std::sync::Arc<meerkat_core::OpenAiContinuityLedger>,
    ) -> Self {
        self.continuity_ledger = ledger;
        self
    }

    /// Test scaffolding: this client in a process of its own that received
    /// every assistant step of `messages` from this client's service. For
    /// rows that write a transcript by hand and mean "this session's own
    /// history on this service".
    #[cfg(test)]
    pub(crate) fn having_received(mut self, messages: &[Message]) -> Self {
        self.continuity_ledger = std::sync::Arc::new(meerkat_core::OpenAiContinuityLedger::new());
        record_received_for_test(&self.continuity_ledger, &self.continuity_issuer(), messages);
        self
    }

    /// The service this client speaks to, as an issuer of continuity
    /// material: the kind of service its wire names and the base URL it
    /// sends to, or for a self-hosted client's delegate the configured
    /// server it declared (its base URL when it declared none). Computed
    /// from what the client is, never from a wrapper around it, and compared
    /// by value, so a client rebuilt for the same service is the same
    /// issuer.
    pub fn continuity_issuer(&self) -> meerkat_core::OpenAiContinuityIssuer {
        use meerkat_core::{OpenAiContinuityIssuer, OpenAiContinuityService};
        match &self.continuity_identity {
            ContinuityIdentity::Backend => OpenAiContinuityIssuer::at_base_url(
                self.backend_wire.backend_kind().into(),
                &self.base_url,
            ),
            ContinuityIdentity::SelfHosted {
                server: Some(server),
            } => OpenAiContinuityIssuer::self_hosted_server(server.clone()),
            ContinuityIdentity::SelfHosted { server: None } => OpenAiContinuityIssuer::at_base_url(
                OpenAiContinuityService::SelfHosted,
                &self.base_url,
            ),
        }
    }

    /// The record of received continuity material this client writes and
    /// replays from.
    pub fn continuity_ledger(&self) -> &std::sync::Arc<meerkat_core::OpenAiContinuityLedger> {
        &self.continuity_ledger
    }

    /// For the self-hosted client's Responses delegate: it is a
    /// self-hosted server, the configured one `server` names when the
    /// client was given it.
    pub(crate) fn into_self_hosted_delegate(mut self, server: Option<String>) -> Self {
        self.continuity_identity = ContinuityIdentity::SelfHosted { server };
        self
    }

    /// This client as a receiver of continuity material: the service it
    /// is and the ledger of what this process received.
    pub(crate) fn continuity_target(&self) -> meerkat_core::OpenAiContinuityTarget {
        meerkat_core::OpenAiContinuityTarget::new(
            self.continuity_issuer(),
            std::sync::Arc::clone(&self.continuity_ledger),
        )
    }

    /// The continuity target a request is lowered against: the decision
    /// its projection froze, when the request carries one made for this
    /// client's service, and otherwise what the process knows now.
    pub(crate) fn decided_continuity(
        &self,
        prepared: Option<&PreparedLlmRequest>,
    ) -> meerkat_core::OpenAiContinuityTarget {
        let issuer = self.continuity_issuer();
        prepared
            .and_then(|request| request.replay_witness::<OpenAiReplayDecision>())
            .and_then(|decision| decision.target_for(&issuer))
            .unwrap_or_else(|| self.continuity_target())
    }

    fn project_replay_messages_for(
        &self,
        messages: &[Message],
        continuity: &meerkat_core::OpenAiContinuityTarget,
    ) -> Result<Vec<Message>, LlmError> {
        project_openai_replay_messages_for_target(
            messages,
            OpenAiReplayProjectionMode::Responses,
            self.supports_image_input,
            true,
            self.backend_wire.carries_web_search_evidence(),
            Some(continuity),
        )
    }

    fn responses_replay_request<'r>(
        &self,
        request: &'r LlmRequest,
        continuity: &meerkat_core::OpenAiContinuityTarget,
    ) -> Result<Cow<'r, LlmRequest>, LlmError> {
        let mode = OpenAiReplayProjectionMode::Responses;
        let messages = &request.messages;
        let plan = openai_replay_plan(
            messages,
            mode,
            self.supports_image_input,
            true,
            Some(continuity),
        )?;
        if matches!(validate_borrowed_openai_replay(&plan, messages), Ok(true)) {
            return Ok(Cow::Borrowed(request));
        }
        let projected = project_openai_replay_with_plan(
            messages,
            mode,
            self.backend_wire.carries_web_search_evidence(),
            &plan,
        )?;
        Ok(Cow::Owned(request.clone_with_messages(projected)))
    }

    /// The response path's one write to the continuity ledger. When a
    /// response ends successfully, everything it carried is recorded as
    /// received from this client's service, as one response: the metadata
    /// and hosted-tool items of every event and of the final output blocks.
    /// That is a superset of what any commit path stores (the final blocks,
    /// the blocks assembled from the events, the `[DONE]` fallback), so the
    /// stored step is always known, and it holds nothing but material this
    /// response itself delivered from this service, so it can make nothing
    /// known that the process did not receive from that issuer. A response
    /// that fails records nothing.
    fn record_received_continuity<'a>(
        &'a self,
        inner: LlmStream<'a>,
        messages: &'a [Message],
    ) -> LlmStream<'a> {
        let issuer = self.continuity_issuer();
        let ledger = std::sync::Arc::clone(&self.continuity_ledger);
        let mut metadata: Vec<ProviderMeta> = Vec::new();
        let mut hosted_items: Vec<Value> = Vec::new();
        Box::pin(inner.map(move |event| {
            let mut receive = |meta: Option<&ProviderMeta>, hosted: Option<&Value>| {
                if let Some(meta) = meta
                    && !metadata.contains(meta)
                {
                    metadata.push(meta.clone());
                }
                if let Some(hosted) = hosted
                    && !hosted_items.contains(hosted)
                {
                    hosted_items.push(hosted.clone());
                }
            };
            match &event {
                Ok(
                    LlmEvent::TextDelta { meta, .. }
                    | LlmEvent::ReasoningComplete { meta, .. }
                    | LlmEvent::ToolCallComplete { meta, .. },
                ) => receive(meta.as_deref(), None),
                Ok(LlmEvent::ServerToolContent { content, meta, .. }) => {
                    receive(meta.as_deref(), Some(content));
                }
                Ok(LlmEvent::AssistantOutput { blocks, .. }) => {
                    for block in blocks {
                        let hosted = match block {
                            AssistantBlock::ServerToolContent { content, .. } => Some(content),
                            _ => None,
                        };
                        receive(meerkat_core::replay_provider_metadata(block), hosted);
                    }
                }
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { .. },
                }) => {
                    ledger.record_response_for_request(
                        &issuer,
                        messages,
                        metadata
                            .iter()
                            .map(meerkat_core::OpenAiContinuityMaterial::Metadata)
                            .chain(
                                hosted_items
                                    .iter()
                                    .map(meerkat_core::OpenAiContinuityMaterial::HostedToolItem),
                            ),
                    );
                    metadata.clear();
                    hosted_items.clear();
                }
                _ => {}
            }
            event
        }))
    }

    /// Install a set of (name, value) headers to include on every request.
    ///
    /// ChatGPT-backend callers pass `ChatGPT-Account-ID` and optionally
    /// `X-OpenAI-Fedramp` here.
    pub fn with_extra_headers(mut self, headers: Vec<(String, String)>) -> Self {
        self.extra_headers = headers;
        self
    }

    /// Set the Responses endpoint path relative to `base_url`.
    ///
    /// Public OpenAI uses `/v1/responses`; the ChatGPT Codex backend
    /// uses `/responses` under `https://chatgpt.com/backend-api/codex`.
    pub fn with_responses_path(mut self, path: impl Into<String>) -> Self {
        self.responses_path = path.into().trim_start_matches('/').to_string();
        self
    }

    /// For the GitHub Copilot Responses route only. Copilot gives an output
    /// item a new id on most events of its lifecycle (added, deltas, done,
    /// terminal) while its wire `output_index` stays, so on this route an
    /// item is its `output_index` slot: the first id any event of the slot
    /// carries is the item's id, and the terminal output is taken only when
    /// it lines up with the slots, each item under its slot's id with its
    /// own ciphertext (see `responses_output::CopilotSlots`). A terminal
    /// output that does not line up, or a stream that contradicts itself,
    /// fails the response with the retryable
    /// [`LlmError::IncompleteResponse`] and commits nothing. Function calls
    /// keep their `call_id`. Other routes are unchanged.
    pub fn with_copilot_responses_item_identity(mut self) -> Self {
        self.copilot_responses_item_identity = true;
        self
    }

    /// Name `wire_model` on the wire for requests whose model is `model`.
    /// For a backend that lists the model under an id of its own (a GitHub
    /// Copilot account). Only the Responses request's `model` field
    /// changes: the request's own model keeps selecting the catalog row.
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    pub(crate) fn with_wire_model(mut self, model: &str, wire_model: &str) -> Self {
        self.wire_model =
            (model != wire_model).then(|| (model.to_string(), wire_model.to_string()));
        self
    }

    /// The id the wire names for a request whose model is `model`, when the
    /// client was built with one (`with_wire_model`); `model` itself
    /// otherwise.
    fn wire_model_for<'a>(&'a self, model: &'a str) -> &'a str {
        match self.wire_model.as_ref() {
            Some((requested, wire)) if requested == model => wire,
            _ => model,
        }
    }

    pub fn with_chatgpt_backend_wire(self) -> Self {
        let mut client = self.with_responses_path("responses");
        client.backend_wire = OpenAiBackendWire::ChatGptBackend;
        client
    }

    pub fn with_azure_openai_wire(mut self, config: AzureOpenAiWireConfig) -> Self {
        self.backend_wire = OpenAiBackendWire::AzureOpenAi(config);
        self
    }

    /// For the GitHub Copilot `/responses` route: requests go to the Copilot
    /// backend, which has admitted none of Meerkat's prompt-cache fields.
    pub fn with_copilot_backend_wire(mut self) -> Self {
        self.backend_wire = OpenAiBackendWire::Copilot;
        self
    }

    /// Attach a dynamic authorizer. When set, overrides the
    /// `Authorization: Bearer <api_key>` path on every request with
    /// `HttpAuthorizer::authorize`. Extra headers (ChatGPT-Account-ID
    /// etc.) still flow through unchanged.
    pub fn with_authorizer(
        mut self,
        authorizer: std::sync::Arc<dyn meerkat_core::HttpAuthorizer>,
    ) -> Self {
        self.authorizer = Some(authorizer);
        self
    }

    #[must_use]
    pub fn with_image_input_support(mut self, supports_image_input: bool) -> Self {
        self.supports_image_input = supports_image_input;
        self
    }

    pub fn extra_headers(&self) -> &[(String, String)] {
        &self.extra_headers
    }

    fn is_chatgpt_backend_wire(&self) -> bool {
        matches!(self.backend_wire, OpenAiBackendWire::ChatGptBackend)
    }

    /// The request's OpenAI tag as this client's backend admits it
    /// ([`admitted_openai_tag`]), so breakpoint planning, validation, the
    /// body and the authored breakpoint claims all see what the wire carries.
    fn wire_openai_tag<'a>(&self, request: &'a LlmRequest) -> Option<Cow<'a, OpenAiProviderTag>> {
        admitted_openai_tag(request, self.backend_wire.admits_prompt_cache_fields())
    }

    fn azure_openai_wire_config(&self) -> Option<&AzureOpenAiWireConfig> {
        match &self.backend_wire {
            OpenAiBackendWire::AzureOpenAi(config) => Some(config),
            OpenAiBackendWire::PublicOpenAi
            | OpenAiBackendWire::ChatGptBackend
            | OpenAiBackendWire::Copilot => None,
        }
    }

    async fn apply_request_headers_with_receipt(
        &self,
        mut request_builder: reqwest::RequestBuilder,
        endpoint: &str,
        request_extra_headers: &[(String, String)],
    ) -> Result<
        (
            reqwest::RequestBuilder,
            meerkat_core::HttpAuthorizationReceipt,
        ),
        LlmError,
    > {
        let receipt = if let Some(authorizer) = &self.authorizer {
            let mut extra: Vec<(String, String)> = Vec::new();
            let mut auth_req = meerkat_core::HttpAuthorizationRequest {
                method: "POST",
                url: endpoint,
                headers: &mut extra,
            };
            let receipt = authorizer
                .authorize_with_receipt(&mut auth_req)
                .await
                .map_err(LlmError::from_authorizer)?;
            for (name, value) in extra {
                request_builder =
                    request_builder.header(name, http::sensitive_header_value(&value)?);
            }
            receipt
        } else if let Some(api_key) = &self.api_key {
            if self.azure_openai_wire_config().is_some() {
                request_builder =
                    request_builder.header("api-key", http::sensitive_header_value(api_key)?);
            } else {
                request_builder = request_builder.header(
                    "Authorization",
                    http::sensitive_header_value(&format!("Bearer {api_key}"))?,
                );
            }
            meerkat_core::HttpAuthorizationReceipt::untracked()
        } else {
            meerkat_core::HttpAuthorizationReceipt::untracked()
        };
        for (name, value) in &self.extra_headers {
            request_builder = request_builder.header(name, value);
        }
        for (name, value) in request_extra_headers {
            request_builder = request_builder.header(name, value);
        }
        Ok((request_builder, receipt))
    }

    async fn apply_request_headers(
        &self,
        request_builder: reqwest::RequestBuilder,
        endpoint: &str,
        request_extra_headers: &[(String, String)],
    ) -> Result<reqwest::RequestBuilder, LlmError> {
        self.apply_request_headers_with_receipt(request_builder, endpoint, request_extra_headers)
            .await
            .map(|(request, _)| request)
    }

    /// Remove from `diagnostic`, text a response carried, the credential
    /// that signed the request: the authorizer's, or without an authorizer
    /// this client's own API key. A provider, proxy or gateway can
    /// echo the request's headers in an error.
    fn redact_diagnostic(&self, diagnostic: &mut String) {
        match &self.authorizer {
            Some(authorizer) => authorizer.redact_response_diagnostic(diagnostic),
            None => meerkat_core::redact::redact_credentials(diagnostic, |visit| {
                if let Some(api_key) = &self.api_key {
                    visit(api_key);
                }
            }),
        }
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

    fn responses_endpoint(&self) -> String {
        format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            self.responses_path.trim_start_matches('/'),
        )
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

    /// Build request body for OpenAI Responses API.
    ///
    /// Public but hidden: the integration matrix in `meerkat-integration-tests`
    /// runs every built-in tool definition through this exact builder to prove
    /// the emitted `tools[].parameters` carry no root-level combinator. It is
    /// not a supported host API.
    ///
    /// The lowering asks the replay owner for every assistant step, under
    /// what the process knows now: continuity material of a step the process
    /// did not receive from this client's service is not lowered, whether or
    /// not the caller projected the transcript first.
    #[doc(hidden)]
    pub fn build_request_body(&self, request: &LlmRequest) -> Result<Value, LlmError> {
        self.lower_request_body(request, Some(&self.continuity_target()))
    }

    /// Lower a request to the Responses body under `continuity`, the
    /// decision the request was prepared with. The request carries its
    /// history itself.
    fn lower_request_body(
        &self,
        request: &LlmRequest,
        continuity: Option<&meerkat_core::OpenAiContinuityTarget>,
    ) -> Result<Value, LlmError> {
        self.lower_request_body_as(request, continuity, ResponsesCallIdMode::FullReplay, None)
            .map(|lowered| lowered.body)
    }

    /// [`Self::lower_request_body`] for a request that is what
    /// `call_id_mode` says: one that carries its history, or the suffix of
    /// a continuation. With a sizing buffer, a nonempty buffer on return
    /// holds the serialized input items (without brackets) and the body
    /// holds an empty input array for [`Self::input_envelope`].
    fn lower_request_body_as(
        &self,
        request: &LlmRequest,
        continuity: Option<&meerkat_core::OpenAiContinuityTarget>,
        call_id_mode: ResponsesCallIdMode,
        sizing: Option<&mut Vec<u8>>,
    ) -> Result<LoweredResponsesRequest, LlmError> {
        let wire_tag = self.wire_openai_tag(request);
        let cache_breakpoints =
            ResponsesCacheBreakpoints::for_request(request, wire_tag.as_deref());
        let web_search_evidence = self.backend_wire.carries_web_search_evidence();
        let system_mode = if self.is_chatgpt_backend_wire() {
            Self::validate_chatgpt_system_messages(&request.messages)?;
            SystemMessageMode::ExtractToInstructions
        } else {
            SystemMessageMode::IncludeInInput
        };
        let (input, instructions, boundaries) = Self::convert_to_responses_input_with_system_mode(
            &request.messages,
            system_mode,
            cache_breakpoints,
            web_search_evidence,
            continuity,
            call_id_mode,
            sizing,
        )?;
        let reasoning_enabled = Self::request_supports_reasoning_payload(request);

        if let Some(tag) = wire_tag.as_deref() {
            // A level that carries the marker was resolved against the
            // facts of the request's route (an account's model list, say),
            // so the direct-API catalog row does not judge it. A level
            // without the marker is a caller's raw param and keeps the check.
            if reasoning_enabled
                && !tag.reasoning_effort_resolved
                && let Some(effort) = tag.reasoning_effort
                && crate::request_support::supports_reasoning_effort(&request.model, effort)
                    == Some(false)
            {
                return Err(LlmError::InvalidRequest {
                    message: format!(
                        "OpenAI model '{}' does not support reasoning effort '{}'",
                        request.model,
                        effort.as_legacy_str()
                    ),
                });
            }
            if let Some(mode) = tag.reasoning_mode
                && crate::request_support::supports_reasoning_mode(&request.model, mode)
                    == Some(false)
            {
                return Err(LlmError::InvalidRequest {
                    message: format!(
                        "OpenAI model '{}' does not support reasoning mode '{}'",
                        request.model,
                        mode.as_wire_str()
                    ),
                });
            }
            if let Some(context) = tag.reasoning_context
                && crate::request_support::supports_reasoning_context(&request.model, context)
                    == Some(false)
            {
                return Err(LlmError::InvalidRequest {
                    message: format!(
                        "OpenAI model '{}' does not support reasoning context '{}'",
                        request.model,
                        context.as_wire_str()
                    ),
                });
            }
            if let Some(verbosity) = tag.text_verbosity
                && crate::request_support::supports_text_verbosity(&request.model, verbosity)
                    == Some(false)
            {
                return Err(LlmError::InvalidRequest {
                    message: format!(
                        "OpenAI model '{}' does not support text verbosity '{}'",
                        request.model,
                        verbosity.as_wire_str()
                    ),
                });
            }
            if (tag.seed.is_some()
                || tag.frequency_penalty.is_some()
                || tag.presence_penalty.is_some())
                && crate::request_support::supports_legacy_penalties(&request.model) == Some(false)
            {
                return Err(LlmError::InvalidRequest {
                    message: format!(
                        "OpenAI model '{}' does not support seed, frequency_penalty, or presence_penalty on the Responses API",
                        request.model
                    ),
                });
            }
            if let Some(enabled) = tag.prompt_cache_enabled {
                let required_mode = if enabled {
                    tag.prompt_cache_options
                        .and_then(|options| options.mode)
                        .unwrap_or(
                        meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode::Implicit,
                    )
                } else {
                    meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode::Explicit
                };
                if crate::request_support::supports_prompt_cache_mode(&request.model, required_mode)
                    == Some(false)
                {
                    return Err(LlmError::InvalidRequest {
                        message: format!(
                            "OpenAI model '{}' does not support the '{}' mode required by prompt_cache_enabled={enabled}",
                            request.model,
                            required_mode.as_wire_str()
                        ),
                    });
                }
            }
            if tag.prompt_cache_enabled != Some(false) {
                if let Some(message) = tag.prompt_cache_retention.and_then(|retention| {
                    crate::request_support::prompt_cache_retention_rejection(
                        &request.model,
                        retention,
                    )
                }) {
                    return Err(LlmError::InvalidRequest { message });
                }
                if let Some(options) = tag.prompt_cache_options {
                    if let Some(mode) = options.mode
                        && crate::request_support::supports_prompt_cache_mode(&request.model, mode)
                            == Some(false)
                    {
                        return Err(LlmError::InvalidRequest {
                            message: format!(
                                "OpenAI model '{}' does not support prompt cache mode '{}'",
                                request.model,
                                mode.as_wire_str()
                            ),
                        });
                    }
                    if let Some(ttl) = options.ttl
                        && crate::request_support::supports_prompt_cache_ttl(&request.model, ttl)
                            == Some(false)
                    {
                        return Err(LlmError::InvalidRequest {
                            message: format!(
                                "OpenAI model '{}' does not support prompt cache TTL '{}'",
                                request.model,
                                ttl.as_wire_str()
                            ),
                        });
                    }
                }
            }
        }

        let mut body = serde_json::json!({
            "model": self.wire_model_for(&request.model),
            "input": null,
            "max_output_tokens": request.max_tokens,
            "stream": true,
            "store": false,
        });
        // Preserve field order but move the already rendered input. Passing
        // it to json! would recursively copy all of the transcript values.
        body["input"] = Value::Array(input);

        if reasoning_enabled {
            // Request encrypted_content for stateless replay.
            body["include"] = serde_json::json!(["reasoning.encrypted_content"]);
            // Enable reasoning with default effort.
            body["reasoning"] = serde_json::json!({
                "effort": "medium",
                "summary": "auto"
            });
        }

        if self.is_chatgpt_backend_wire() {
            body["instructions"] = Value::String(
                instructions.unwrap_or_else(|| "You are a helpful assistant.".to_string()),
            );
            body["tools"] = Value::Array(Vec::new());
            body["tool_choice"] = Value::String("auto".to_string());
            body["parallel_tool_calls"] = Value::Bool(false);
            if let Some(obj) = body.as_object_mut() {
                obj.remove("max_output_tokens");
            }
        }

        if Self::request_supports_temperature(request)
            && let Some(temp) = request.temperature
            && let Some(num) = serde_json::Number::from_f64(temp as f64)
        {
            body["temperature"] = Value::Number(num);
        }

        if !request.tools.is_empty() {
            // Responses API tool format: {"type": "function", "name": "...", "parameters": {...}}
            let tools = request
                .tools
                .iter()
                .map(|t| -> Result<Value, LlmError> {
                    let parameters = crate::tool_schema::openai_tool_parameters(
                        t,
                        matches!(
                            self.continuity_identity,
                            ContinuityIdentity::SelfHosted { .. }
                        ),
                    )?;
                    // Responses may otherwise normalize optional parameters into
                    // required fields. Preserve the authored ToolDef contract;
                    // the dispatcher remains the argument-validation owner.
                    // Insert each key once in wire order. Move rewritten schemas
                    // and clone borrowed ones directly.
                    let mut tool = serde_json::Map::with_capacity(5);
                    tool.insert("type".into(), Value::String("function".into()));
                    tool.insert("name".into(), serde_json::json!(t.name));
                    tool.insert("description".into(), Value::String(t.description.clone()));
                    tool.insert("parameters".into(), parameters.into_owned());
                    tool.insert("strict".into(), Value::Bool(false));
                    Ok(Value::Object(tool))
                })
                .collect::<Result<Vec<Value>, LlmError>>()?;
            body["tools"] = Value::Array(tools);
        }

        // Inject provider-native web search tool from typed tag.
        let mut hosted_web_search = false;
        if let Some(web_search) = wire_tag.as_deref().and_then(|t| t.web_search.as_ref()) {
            let ws_value = web_search.as_value();
            if ws_value.is_object() {
                match body.get_mut("tools").and_then(|v| v.as_array_mut()) {
                    Some(arr) => arr.push(ws_value),
                    None => body["tools"] = Value::Array(vec![ws_value]),
                }
                hosted_web_search = true;
            }
        }
        // With `store: false` OpenAI keeps nothing of a search, so a later
        // step sees only what the replayed `web_search_call` item holds: ask
        // for the sources the search consulted, so they ride along in it.
        if hosted_web_search && web_search_evidence {
            include_response_field(&mut body, WEB_SEARCH_SOURCES_INCLUDE);
        }

        self.apply_tool_choice(request, &mut body)?;

        if let Some(tag) = wire_tag.as_deref() {
            if let Some(store) = tag.store {
                body["store"] = Value::Bool(store);
            }

            if tag.prompt_cache_enabled == Some(false) {
                // Durable Meerkat opt-out: explicit-only mode with no authored
                // breakpoints performs no cache reads or writes. Keep this
                // branch authoritative over explicit breakpoint authoring.
                body["prompt_cache_options"] = serde_json::json!({"mode": "explicit"});
            } else {
                if let Some(prompt_cache_key) = tag.prompt_cache_key.as_ref() {
                    body["prompt_cache_key"] = Value::String(prompt_cache_key.clone());
                }

                if let Some(retention) = tag.prompt_cache_retention {
                    body["prompt_cache_retention"] = Value::String(
                        match retention {
                            OpenAiPromptCacheRetention::InMemory => "in_memory",
                            OpenAiPromptCacheRetention::TwentyFourHours => "24h",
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

            if let Some(effort) = tag.reasoning_effort {
                let s = effort.as_legacy_str();
                if reasoning_enabled {
                    body["reasoning"]["effort"] = Value::String(s.to_string());
                } else if tag.reasoning_effort_resolved {
                    // The catalog enables no reasoning payload for this
                    // model (no row, or a row without reasoning), and the
                    // level was resolved for the request's route: send the
                    // level alone. `summary` and `include` belong to the
                    // payload of a catalogued reasoning model and are not
                    // sent here. A level without the marker is dropped, as
                    // it always was.
                    body["reasoning"] = serde_json::json!({ "effort": s });
                }
            }
            if reasoning_enabled && let Some(mode) = tag.reasoning_mode {
                body["reasoning"]["mode"] = Value::String(mode.as_wire_str().to_string());
            }
            if reasoning_enabled && let Some(context) = tag.reasoning_context {
                body["reasoning"]["context"] = Value::String(context.as_wire_str().to_string());
            }
            if let Some(verbosity) = tag.text_verbosity {
                if !body["text"].is_object() {
                    body["text"] = serde_json::json!({});
                }
                body["text"]["verbosity"] = Value::String(verbosity.as_wire_str().to_string());
            }

            if let Some(seed) = tag.seed {
                body["seed"] = Value::Number(seed.into());
            }

            if let Some(fp) = tag.frequency_penalty
                && let Some(n) = serde_json::Number::from_f64(fp as f64)
            {
                body["frequency_penalty"] = Value::Number(n);
            }

            if let Some(pp) = tag.presence_penalty
                && let Some(n) = serde_json::Number::from_f64(pp as f64)
            {
                body["presence_penalty"] = Value::Number(n);
            }

            if let Some(output_schema) = tag.structured_output.as_ref() {
                let compiled =
                    self.compile_schema(output_schema)
                        .map_err(|e| LlmError::InvalidRequest {
                            message: e.to_string(),
                        })?;
                let name = output_schema.name.as_deref().unwrap_or("output");
                let strict = output_schema.strict;

                if !body["text"].is_object() {
                    body["text"] = serde_json::json!({});
                }
                body["text"]["format"] = serde_json::json!({
                    "type": "json_schema",
                    "name": name,
                    "schema": compiled.schema,
                    "strict": strict
                });
            }
        }

        Ok(LoweredResponsesRequest {
            body,
            system_mode,
            boundaries,
        })
    }

    fn validate_chatgpt_system_messages(messages: &[Message]) -> Result<(), LlmError> {
        let mut leading_system_prefix = true;
        let mut system_count = 0usize;
        for (index, message) in messages.iter().enumerate() {
            if matches!(message, Message::System(_)) {
                if !leading_system_prefix || system_count != 0 {
                    return Err(LlmError::InvalidInputShape {
                        message: format!(
                            "ChatGPT Responses cannot exactly represent System message at \
                             transcript index {index}; its wire supports at most one leading \
                             System message"
                        ),
                    });
                }
                system_count += 1;
            } else {
                leading_system_prefix = false;
            }
        }
        Ok(())
    }

    /// Lower the typed tool choice to the Responses `tool_choice` field.
    /// `Auto` leaves the body as it always was (the ChatGPT backend's fixed
    /// `"auto"` included); that backend fixes the choice, so it refuses others.
    fn apply_tool_choice(&self, request: &LlmRequest, body: &mut Value) -> Result<(), LlmError> {
        request.validate_tool_choice("openai")?;
        let choice = match &request.tool_choice {
            ToolChoice::Auto => return Ok(()),
            _ if self.is_chatgpt_backend_wire() => {
                return Err(LlmError::ToolChoiceUnsupported {
                    provider: "openai".to_owned(),
                    choice: request.tool_choice.clone(),
                    reason: ToolChoiceRefusal::BackendFixesToolChoice,
                });
            }
            ToolChoice::Required => Value::String("required".to_owned()),
            ToolChoice::None => Value::String("none".to_owned()),
            ToolChoice::Tool { name } => serde_json::json!({"type": "function", "name": name}),
        };
        body["tool_choice"] = choice;
        Ok(())
    }

    /// The request body under what the process knows now (rows lower a
    /// transcript directly; a request in flight is lowered under the decision
    /// it was prepared with).
    #[cfg(test)]
    pub(crate) fn build_request_body_with_continuation(
        &self,
        request: &LlmRequest,
    ) -> Result<(Value, Option<OpenAiContinuationPlan>), LlmError> {
        self.build_request_body_with_continuation_for(request, &self.continuity_target(), None)
    }

    /// The continuation this client asks for `request`, if any: the plan of
    /// [`openai_continuation_plan`], unless the System history omitted by
    /// that plan differs from the step's request or a leading row is newer
    /// ([`openai_leading_system_row_follows_step`]). Such a request is
    /// replayed in full; the step it produces has seen the row, and the
    /// next request continues from that step. The ChatGPT backend's wire
    /// sends its one leading System row with every request, a continuation
    /// included, so nothing is left out there.
    fn continuation_plan(
        &self,
        request: &LlmRequest,
        continuity: &meerkat_core::OpenAiContinuityTarget,
    ) -> Option<OpenAiContinuationPlan> {
        let plan = openai_continuation_plan(request, Some(continuity))?;
        if !self.is_chatgpt_backend_wire()
            && (openai_leading_system_row_follows_step(
                &request.messages,
                plan.replay_from_message_index,
            ) || !continuity.received_response_with_prefix(
                &plan.previous_response_id,
                request
                    .messages
                    .get(..plan.replay_from_message_index.checked_sub(1)?)?,
            ))
        {
            return None;
        }
        Some(plan)
    }

    fn build_request_body_with_continuation_for(
        &self,
        request: &LlmRequest,
        continuity: &meerkat_core::OpenAiContinuityTarget,
        sizing: Option<&mut Vec<u8>>,
    ) -> Result<(Value, Option<OpenAiContinuationPlan>), LlmError> {
        let Some(plan) = self.continuation_plan(request, continuity) else {
            return self
                .lower_request_body_as(
                    request,
                    Some(continuity),
                    ResponsesCallIdMode::FullReplay,
                    sizing,
                )
                .map(|lowered| (lowered.body, None));
        };

        let continuation_request = request
            .clone_with_messages(request.messages[plan.replay_from_message_index..].to_vec());
        // The suffix holds no call, only results of the step the plan
        // names, which the service holds under the ids it issued: they are
        // written as stored. The full replay below, and the one a refused
        // continuation falls back to, carry each call with its result.
        let mut body = self
            .lower_request_body_as(
                &continuation_request,
                Some(continuity),
                ResponsesCallIdMode::ContinuationSuffix,
                None,
            )?
            .body;
        if self.is_chatgpt_backend_wire() {
            // The suffix already carries the default instructions. The only
            // override is the full history's single leading System row. Both
            // pressure and dispatch separately lower the full fallback.
            Self::validate_chatgpt_system_messages(&request.messages)?;
            if let Some(Message::System(system)) = request.messages.first() {
                body["instructions"] = Value::String(system.content.clone());
            }
        }
        body["previous_response_id"] = Value::String(plan.previous_response_id.clone());
        Ok((body, Some(plan)))
    }

    fn previous_response_id_retriable_error(status_code: u16, text: &str) -> bool {
        if !matches!(status_code, 400 | 404 | 409 | 422) {
            return false;
        }
        let lowered = text.to_ascii_lowercase();
        lowered.contains("previous_response_id")
            || lowered.contains("previous response")
            || lowered.contains("response id")
    }

    async fn send_responses_request(
        &self,
        endpoint: &str,
        body: &Value,
        content: meerkat_core::HttpAuthorizationContent,
        prepared: Option<&PreparedLlmRequest>,
        diagnostics: &mut Vec<LlmEvent>,
    ) -> Result<(reqwest::Response, meerkat_core::HttpAuthorizationReceipt), LlmError> {
        if prepared.is_some_and(|request| request.authorization().is_some()) {
            http::validate_authorization_base_url(&self.base_url)?;
        }
        let check = prepare_wire_authorization(prepared, endpoint, body)?;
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
        let mut request_builder = http
            .post(endpoint)
            .header("Content-Type", "application/json");
        if let Some(authorizer) = &self.authorizer {
            let mut content_headers = Vec::new();
            authorizer
                .append_content_headers(content, &mut content_headers)
                .map_err(|error| LlmError::AuthenticationFailed {
                    message: error.to_string(),
                })?;
            for (name, value) in content_headers {
                request_builder = request_builder.header(name, value);
            }
        }
        let (request_builder, receipt) = self
            .apply_request_headers_with_receipt(request_builder, endpoint, &[])
            .await?;
        // Browser reqwest's json() replaces Content-Type after all extra
        // and authorization headers have been appended. A raw body would
        // leave duplicate values for fetch to combine.
        #[cfg(target_arch = "wasm32")]
        let request_builder = request_builder.json(body);

        // Native reqwest keeps the existing Content-Type. On an encoding
        // error let json() produce its usual builder error.
        #[cfg(not(target_arch = "wasm32"))]
        let request_builder = if Self::has_long_compact_input(body)
            && let Ok(bytes) = Self::encode_responses_body(body)
        {
            request_builder.body(bytes)
        } else {
            request_builder.json(body)
        };
        let request = request_builder.build().map_err(|error| LlmError::Unknown {
            message: error.to_string(),
        })?;
        // All credential awaits and request construction precede the warm check.
        let response = http::execute_with_authorization_counted(
            http,
            request,
            check.as_ref(),
            diagnostics,
            prepared.and_then(PreparedLlmRequest::model_request_counter),
            |e| {
                if e.is_timeout() {
                    LlmError::NetworkTimeout { duration_ms: 30000 }
                } else {
                    #[cfg(not(target_arch = "wasm32"))]
                    if e.is_connect() || connection_broke(&e) {
                        return LlmError::ConnectionReset;
                    }

                    LlmError::Unknown {
                        message: e.to_string(),
                    }
                }
            },
        )
        .await?;
        Ok((response, receipt))
    }

    async fn responses_response_with_fallback(
        &self,
        endpoint: &str,
        body: &Value,
        fallback_body: Option<Value>,
        content: meerkat_core::HttpAuthorizationContent,
        prepared: Option<&PreparedLlmRequest>,
        diagnostics: &mut Vec<LlmEvent>,
    ) -> Result<reqwest::Response, LlmError> {
        let mut current_body = body;
        let mut used_fallback = false;
        let mut refreshed_authorization = false;
        loop {
            let (response, receipt) = self
                .send_responses_request(endpoint, current_body, content, prepared, diagnostics)
                .await?;
            let status = response.status().as_u16();
            if (200..=299).contains(&status) {
                return Ok(response);
            }
            let headers = response.headers().clone();
            let text = response
                .text()
                .await
                .map_err(|error| LlmError::StreamParseError {
                    message: format!("cannot read Responses rejection body: {error}"),
                })?;
            // The rejection is classified from the body as received, and the
            // error built from it is redacted: what the redaction removes
            // can then never change the error's class. (The continuation
            // fallback below reads the same body; it never shows it.)
            let rejection =
                self.redacted_error(LlmError::from_http_response(status, text.clone(), &headers));
            // A policy stop must reach the recovery owner before auth refresh
            // or stateless continuation fallback can issue another request.
            if matches!(rejection, LlmError::PolicyStop { .. }) {
                return Err(rejection);
            }
            if let Some(authorizer) = &self.authorizer {
                let action = authorizer
                    .observe_response_with_receipt(
                        receipt,
                        &meerkat_core::HttpAuthorizationResponse {
                            method: "POST",
                            url: endpoint,
                            status,
                        },
                    )
                    .await
                    .map_err(|error| LlmError::AuthenticationFailed {
                        message: error.to_string(),
                    })?;
                if !refreshed_authorization
                    && action == meerkat_core::HttpAuthorizationResponseAction::RetryWithFreshAuthorization
                {
                    refreshed_authorization = true;
                    continue;
                }
            }
            if !used_fallback
                && let Some(fallback) = fallback_body.as_ref()
                && Self::previous_response_id_retriable_error(status, &text)
            {
                used_fallback = true;
                refreshed_authorization = false;
                current_body = fallback;
                continue;
            }
            return Err(rejection);
        }
    }

    /// Convert messages to Responses API input format.
    ///
    /// OpenAI-hosted tool output items can depend on paired reasoning output
    /// items. `project_openai_replay_messages` filters provider-specific
    /// history before this point so Responses replay keeps OpenAI reasoning and
    /// final hosted-tool items together, while provider switches and Chat
    /// Completions mode do not receive OpenAI-private transcript state.
    fn convert_to_responses_input(
        messages: &[Message],
        web_search_evidence: bool,
    ) -> Result<Vec<Value>, LlmError> {
        Self::convert_to_responses_input_with_system_mode(
            messages,
            SystemMessageMode::IncludeInInput,
            ResponsesCacheBreakpoints::None,
            web_search_evidence,
            // The image path sends user and system content only; under no
            // service it lowers no continuity material at all.
            None,
            ResponsesCallIdMode::FullReplay,
            None,
        )
        .map(|(input, _, _)| input)
    }

    // Move already rendered content into the wire item. Interpolating it in
    // json! would serialize every text and image part into another JSON tree.
    fn push_responses_user_item(
        input: &mut ResponsesInput<'_>,
        mut content: Value,
        cache_breakpoints: ResponsesCacheBreakpoints,
        message_index: usize,
    ) -> Result<bool, LlmError> {
        // Finish the content before inserting it. Mutable JSON indexing
        // would allocate a key even for an existing field.
        let authored = if cache_breakpoints.authors(message_index) {
            Self::author_responses_content_breakpoint(&mut content)
        } else {
            if cache_breakpoints.lowers_inputs_as_parts() {
                Self::lower_responses_content_as_parts(&mut content);
            }
            false
        };
        input.push_object([
            ("type", "message".into()),
            ("role", "user".into()),
            ("content", content),
        ])?;
        Ok(authored)
    }

    fn content_block_to_responses_part(block: &ContentBlock) -> Value {
        match block {
            ContentBlock::Text { text } => serde_json::json!({
                "type": "input_text",
                "text": text
            }),
            ContentBlock::Image { media_type, data } => match data {
                ImageData::Inline { data } => {
                    // Move the data URL into the part. Interpolating the formatted
                    // string in json! copies the whole inline image a second time.
                    let url = ["data:", media_type.as_str(), ";base64,", data.as_str()].concat();
                    let mut part = serde_json::Map::new();
                    part.insert("type".into(), "input_image".into());
                    part.insert("image_url".into(), Value::String(url));
                    Value::Object(part)
                }
                ImageData::Blob { .. } => serde_json::json!({
                    "type": "input_text",
                    "text": block.text_projection()
                }),
            },
            _ => serde_json::json!({
                "type": "input_text",
                "text": block.text_projection()
            }),
        }
    }

    /// Lower a non-empty bare-string input as one `input_text` part, the
    /// form a breakpoint marker is authored on.
    fn lower_responses_content_as_parts(content: &mut Value) {
        if content.as_str().is_some_and(|text| !text.is_empty()) {
            let mut part = serde_json::Map::with_capacity(2);
            part.insert("type".into(), "input_text".into());
            part.insert("text".into(), content.take());
            *content = Value::Array(vec![Value::Object(part)]);
        }
    }

    fn author_responses_content_breakpoint(content: &mut Value) -> bool {
        Self::lower_responses_content_as_parts(content);
        if let Some(parts) = content.as_array_mut() {
            for part in parts.iter_mut().rev() {
                if matches!(
                    part.get("type").and_then(Value::as_str),
                    Some("input_text" | "input_image" | "input_file")
                ) {
                    part["prompt_cache_breakpoint"] = serde_json::json!({"mode": "explicit"});
                    return true;
                }
            }
        }
        false
    }

    fn tool_result_responses_output(result: &ToolResult) -> Result<Value, LlmError> {
        if result.has_video() {
            return Err(LlmError::InvalidRequest {
                message: "video blocks are not supported in OpenAI tool results".to_string(),
            });
        }

        if result.has_images() {
            Ok(Value::Array(
                result
                    .content
                    .iter()
                    .map(Self::content_block_to_responses_part)
                    .collect(),
            ))
        } else {
            Ok(Value::String(result.text_content()))
        }
    }

    fn system_notice_responses_content(notice: &SystemNoticeMessage) -> Value {
        let rendered = notice.model_projection_lead_text();
        let mut parts = Vec::new();
        if !rendered.trim().is_empty() {
            parts.push(serde_json::json!({
                "type": "input_text",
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
                        parts.extend(content.iter().map(Self::content_block_to_responses_part));
                    } else {
                        // The content's text is part of the notice text;
                        // only its media follows it.
                        for content_block in content {
                            if matches!(
                                content_block,
                                ContentBlock::Image { .. } | ContentBlock::Video { .. }
                            ) {
                                parts.push(Self::content_block_to_responses_part(content_block));
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        match parts.as_slice() {
            [] => Value::String(String::new()),
            [only] if only.get("type").and_then(Value::as_str) == Some("input_text") => only
                .get("text")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
            _ => Value::Array(parts),
        }
    }

    fn openai_reasoning_input_item(text: &str, meta: &ProviderMeta) -> Option<Value> {
        let ProviderMeta::OpenAi {
            id,
            encrypted_content,
            phase,
            ..
        } = meta
        else {
            return None;
        };

        let summary = if text.is_empty() {
            Value::Array(Vec::new())
        } else {
            serde_json::json!([{
                "type": "summary_text",
                "text": text
            }])
        };
        let mut item = serde_json::json!({
            "type": "reasoning",
            "id": id,
            "summary": summary
        });

        if let Some(encrypted_content) = encrypted_content {
            item["encrypted_content"] = Value::String(encrypted_content.clone());
        }
        if let Some(phase) = phase {
            item["phase"] = Value::String(phase.clone());
        }

        Some(item)
    }

    /// `web_search_evidence`: the target wire carries a hosted web search's
    /// evidence (`OpenAiBackendWire::carries_web_search_evidence`). Then an
    /// assistant message's text replays with its `url_citation` annotations
    /// and a `web_search_call` with its sources; otherwise the message
    /// replays `annotations: []` and the call without `action.sources`.
    ///
    /// `call_id_mode`: whether `messages` are a history the request carries
    /// itself or the suffix of a continuation, which decides whether a
    /// stored tool-use id may be replaced ([`ResponsesCallIds`]).
    fn convert_to_responses_input_with_system_mode(
        messages: &[Message],
        system_mode: SystemMessageMode,
        cache_breakpoints: ResponsesCacheBreakpoints,
        web_search_evidence: bool,
        continuity: Option<&meerkat_core::OpenAiContinuityTarget>,
        call_id_mode: ResponsesCallIdMode,
        sizing: Option<&mut Vec<u8>>,
    ) -> Result<
        (
            Vec<Value>,
            Option<String>,
            Vec<(meerkat_core::CacheBreakpointBoundary, usize)>,
        ),
        LlmError,
    > {
        // A step or tool-result batch can emit more than one input item.
        // This is only a capacity hint. Replay still decides what to omit.
        let capacity = messages
            .iter()
            .map(|message| match message {
                Message::BlockAssistant(step) => step.blocks.len(),
                Message::ToolResults { results, .. } => results.len(),
                _ => 1,
            })
            .sum();
        let mut input = ResponsesInput::new(capacity, sizing);
        let mut instructions = None;
        let mut authored_boundaries = Vec::new();
        // A call item and its output item take their `call_id` from here,
        // so the two always carry the same one.
        let mut call_ids = ResponsesCallIds::new(call_id_mode);
        let leading_system_count = messages
            .iter()
            .take_while(|message| matches!(message, Message::System(_)))
            .count();

        for (message_index, msg) in messages.iter().enumerate() {
            match msg {
                Message::System(s) => match system_mode {
                    SystemMessageMode::IncludeInInput => {
                        input.items.push(serde_json::json!({
                            "type": "message",
                            "role": "system",
                            "content": s.content
                        }));
                        let lowered_item_count = input.len();
                        if cache_breakpoints.authors(message_index)
                            && message_index + 1 == leading_system_count
                            && let Some(item) = input.items.last_mut()
                            && Self::author_responses_content_breakpoint(&mut item["content"])
                        {
                            authored_boundaries.push((
                                meerkat_core::CacheBreakpointBoundary::SystemProfilePrefix {
                                    message_count: (message_index + 1) as u64,
                                },
                                lowered_item_count,
                            ));
                        }
                    }
                    SystemMessageMode::ExtractToInstructions => {
                        if instructions.replace(s.content.clone()).is_some() {
                            return Err(LlmError::InvalidInputShape {
                                message: "a singular instructions field cannot represent multiple \
                                          System messages"
                                    .to_string(),
                            });
                        }
                    }
                },
                Message::SystemNotice(notice) => {
                    let authored = Self::push_responses_user_item(
                        &mut input,
                        Self::system_notice_responses_content(notice),
                        cache_breakpoints,
                        message_index,
                    )?;
                    if authored {
                        let lowered_item_count = input.len();
                        authored_boundaries.push((
                            meerkat_core::CacheBreakpointBoundary::TranscriptAfter {
                                message_count: (message_index + 1) as u64,
                            },
                            lowered_item_count,
                        ));
                    }
                }
                Message::User(u) => {
                    let content = if meerkat_core::has_non_text_content(&u.content) {
                        Value::Array(
                            u.content
                                .iter()
                                .map(Self::content_block_to_responses_part)
                                .collect(),
                        )
                    } else {
                        Value::String(u.text_content())
                    };
                    let authored = Self::push_responses_user_item(
                        &mut input,
                        content,
                        cache_breakpoints,
                        message_index,
                    )?;
                    if authored {
                        let lowered_item_count = input.len();
                        authored_boundaries.push((
                            meerkat_core::CacheBreakpointBoundary::TranscriptAfter {
                                message_count: (message_index + 1) as u64,
                            },
                            lowered_item_count,
                        ));
                    }
                }
                Message::BlockAssistant(a) => {
                    // The replay owner decides, for the step as a whole,
                    // whether the target is sent what a service issued:
                    // reasoning items, item ids and phases, hosted-tool
                    // items. Everything else is lowered as the conversation
                    // it was.
                    let admission = meerkat_core::ReplayStepAdmission::of(
                        meerkat_core::ReplayWireFamily::OpenAi,
                        continuity,
                        &a.blocks,
                    );
                    fn admitted<'m>(
                        admission: &meerkat_core::ReplayStepAdmission,
                        meta: &'m Option<Box<ProviderMeta>>,
                    ) -> Option<&'m ProviderMeta> {
                        meta.as_deref()
                            .filter(|metadata| admission.admits(metadata))
                    }
                    let citations = if web_search_evidence && admission.admits_provider_items() {
                        WebSearchCitations::of(&a.blocks)
                    } else {
                        WebSearchCitations::default()
                    };
                    // BlockAssistantMessage format - render blocks as items
                    for block in &a.blocks {
                        match block {
                            AssistantBlock::Text { text, meta } => {
                                let meta = admitted(&admission, meta);
                                if !text.is_empty()
                                    || matches!(
                                        meta,
                                        Some(ProviderMeta::OpenAiAssistantMessage { .. })
                                    )
                                {
                                    let fields = [
                                        ("type", "message".into()),
                                        ("role", "assistant".into()),
                                        ("content", Value::String(text.clone())),
                                    ];
                                    if let Some(ProviderMeta::OpenAiAssistantMessage {
                                        id,
                                        phase,
                                        ..
                                    }) = meta
                                    {
                                        let mut item = ResponsesInput::object(fields);
                                        item["id"] = Value::String(id.clone());
                                        item["status"] = Value::String("completed".into());
                                        let annotations = citations.for_message(id, text);
                                        item["content"] = serde_json::json!([{"type":"output_text","text":text,"annotations":annotations}]);
                                        if let Some(phase) = phase {
                                            item["phase"] =
                                                serde_json::to_value(phase).map_err(|error| {
                                                    invalid_replay(error.to_string())
                                                })?;
                                        }
                                        input.items.push(item);
                                    } else {
                                        input.push_object(fields)?;
                                    }
                                }
                            }
                            AssistantBlock::ToolUse { id, name, args, .. } => {
                                let call_id = call_ids.lower(id)?;
                                input.push_object([
                                    ("type", "function_call".into()),
                                    ("call_id", Value::String(call_id.into_owned())),
                                    ("name", Value::String(name.clone())),
                                    ("arguments", Value::String(args.get().to_owned())),
                                ])?;
                            }
                            AssistantBlock::Reasoning { text, meta } => {
                                if let Some(item) = admitted(&admission, meta)
                                    .and_then(|meta| Self::openai_reasoning_input_item(text, meta))
                                {
                                    input.items.push(item);
                                }
                            }
                            AssistantBlock::ServerToolContent { .. }
                                if !admission.admits_provider_items() => {}
                            AssistantBlock::ServerToolContent { content, .. } => {
                                match content.get("type").and_then(Value::as_str) {
                                    // Its citations ride on their message's
                                    // text (the `Text` arm above).
                                    Some("message_annotations") => {}
                                    Some("web_search_call") if !web_search_evidence => {
                                        input.items.push(without_web_search_sources(content));
                                    }
                                    _ => input.items.push(content.clone()),
                                }
                            }
                            // Unknown future variants are omitted unless the
                            // OpenAI projection explicitly admits them above.
                            _ => {}
                        }
                    }
                }
                Message::ToolResults { results, .. } => {
                    let first_result_item = input.items.len();
                    for r in results {
                        let mut output = Self::tool_result_responses_output(r)?;
                        if cache_breakpoints.lowers_inputs_as_parts() {
                            Self::lower_responses_content_as_parts(&mut output);
                        }
                        let call_id = call_ids.lower(&r.tool_use_id)?;
                        let fields = [
                            ("type", "function_call_output".into()),
                            ("call_id", Value::String(call_id.into_owned())),
                            ("output", output),
                        ];
                        if cache_breakpoints.authors(message_index) {
                            input.items.push(ResponsesInput::object(fields));
                        } else {
                            input.push_object(fields)?;
                        }
                    }
                    let lowered_item_count = input.len();
                    if cache_breakpoints.authors(message_index) {
                        for item in input.items[first_result_item..].iter_mut().rev() {
                            if item
                                .get_mut("output")
                                .is_some_and(Self::author_responses_content_breakpoint)
                            {
                                authored_boundaries.push((
                                    meerkat_core::CacheBreakpointBoundary::TranscriptAfter {
                                        message_count: (message_index + 1) as u64,
                                    },
                                    lowered_item_count,
                                ));
                                break;
                            }
                        }
                    }
                }
            }
            input.finish_message()?;
        }

        Ok((input.items, instructions, authored_boundaries))
    }

    /// Parse an SSE event from the Responses API stream.
    ///
    /// Returns `Ok(None)` when the line is not a `data:` event or is the
    /// `[DONE]` sentinel, and `Err(LlmError::StreamParseError)` when it IS a
    /// real `data:` event whose JSON fails to parse — a malformed-but-present
    /// event is a typed fault, not a silently skippable non-event.
    fn parse_responses_sse_line(line: &str) -> Result<Option<ResponsesStreamEvent>, LlmError> {
        let Some(data) = line
            .strip_prefix("data: ")
            .or_else(|| line.strip_prefix("data:"))
        else {
            return Ok(None);
        };
        Self::parse_responses_sse_data(data)
    }

    /// Parse the data of one event of the Responses API stream: `Ok(None)`
    /// for the `[DONE]` sentinel, and `Err(LlmError::StreamParseError)` for
    /// data that is not the event's JSON (an empty data field included).
    fn parse_responses_sse_data(data: &str) -> Result<Option<ResponsesStreamEvent>, LlmError> {
        if data == "[DONE]" {
            return Ok(None);
        }
        serde_json::from_str(data)
            .map(Some)
            .map_err(|error| LlmError::StreamParseError {
                message: format!("invalid OpenAI Responses SSE data event JSON: {error}"),
            })
    }

    fn image_prompt(request: &ProviderImageGenerationRequest) -> String {
        match &request.generate_request.intent {
            ImageGenerationIntent::Generate { prompt, .. } => prompt.content.clone(),
            ImageGenerationIntent::Edit { instruction, .. } => instruction.content.clone(),
        }
    }

    fn image_count_warning(
        request: &ProviderImageGenerationRequest,
        returned: usize,
    ) -> Vec<ImageGenerationWarning> {
        let requested = request.generate_request.count;
        let Some(returned_count) = std::num::NonZeroU32::new(returned as u32) else {
            return Vec::new();
        };
        if returned_count < requested {
            vec![ImageGenerationWarning::ProviderReturnedFewerImages {
                requested,
                returned: returned_count,
            }]
        } else {
            Vec::new()
        }
    }

    fn openai_error_observation(status_code: u16, text: &str) -> ImageProviderTerminalObservation {
        let code = if let Ok(value) = serde_json::from_str::<Value>(text) {
            Self::openai_structured_error_code(&value).unwrap_or(ImageProviderErrorCode::Unknown)
        } else {
            ImageProviderErrorCode::Unknown
        };
        ImageProviderTerminalObservation::ProviderHttpError {
            status_code: Some(status_code),
            code,
        }
    }

    fn openai_structured_error_code(value: &Value) -> Option<ImageProviderErrorCode> {
        let error = value.get("error").unwrap_or(value);
        ["code", "type"].into_iter().find_map(|field| {
            error
                .get(field)
                .and_then(Value::as_str)
                .and_then(Self::openai_structured_error_code_observation)
        })
    }

    fn openai_structured_error_code_observation(code: &str) -> Option<ImageProviderErrorCode> {
        match code {
            "content_filter"
            | "content_filtered"
            | "content_policy_violation"
            | "moderation_blocked"
            | "safety_violation" => Some(ImageProviderErrorCode::OpenAiContentFilter),
            "model_refusal" | "refusal" | "refused_by_model" => {
                Some(ImageProviderErrorCode::OpenAiModelRefusal)
            }
            _ => None,
        }
    }

    fn openai_streamed_image_error_message(
        event_type: &str,
        error: Option<&Value>,
        response: Option<&Value>,
    ) -> String {
        let error = error
            .or_else(|| response.and_then(|value| value.get("error")))
            .or_else(|| response.and_then(|value| value.get("last_error")));
        let code = error
            .and_then(|value| {
                value
                    .get("code")
                    .or_else(|| value.get("type"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("unknown");
        let message = error
            .and_then(|value| value.get("message").and_then(Value::as_str))
            .unwrap_or("unknown streaming error");
        format!("OpenAI streamed image response {event_type}: {code}: {message}")
    }

    fn openai_streamed_image_failure_output(
        request: ProviderImageGenerationRequest,
        event_type: &str,
        response: Option<Value>,
        error: Option<Value>,
    ) -> ProviderImageGenerationOutput {
        let code = response
            .as_ref()
            .and_then(Self::openai_structured_error_code)
            .or_else(|| error.as_ref().and_then(Self::openai_structured_error_code))
            .unwrap_or(ImageProviderErrorCode::Unknown);
        let response_id = response
            .as_ref()
            .and_then(|value| value.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let message = Self::openai_streamed_image_error_message(
            event_type,
            error.as_ref(),
            response.as_ref(),
        );

        ProviderImageGenerationOutput {
            operation_id: request.operation_id,
            terminal_observation: ImageProviderTerminalObservation::ProviderNativeError { code },
            images: Vec::new(),
            provider_text: None,
            revised_prompt: RevisedPromptDisposition::NotRequested,
            native_metadata: ProviderImageMetadata::OpenAi(OpenAiImageMetadata {
                target_model: request.model,
                response_id,
                image_generation_call_id: None,
            }),
            warnings: vec![ImageGenerationWarning::ProviderExecutionFailed { message }],
        }
    }

    async fn post_json_to_openai(
        &self,
        endpoint: &str,
        body: &Value,
    ) -> Result<reqwest::Response, LlmError> {
        self.post_json_to_openai_with_headers(endpoint, body, &[])
            .await
    }

    async fn post_json_to_openai_with_headers(
        &self,
        endpoint: &str,
        body: &Value,
        request_extra_headers: &[(String, String)],
    ) -> Result<reqwest::Response, LlmError> {
        let mut request_builder = self
            .http()?
            .post(endpoint)
            .header("Content-Type", "application/json");
        request_builder = self
            .apply_request_headers(request_builder, endpoint, request_extra_headers)
            .await?;
        request_builder.json(body).send().await.map_err(|e| {
            if e.is_timeout() {
                LlmError::NetworkTimeout { duration_ms: 30000 }
            } else {
                #[cfg(not(target_arch = "wasm32"))]
                if e.is_connect() || connection_broke(&e) {
                    return LlmError::ConnectionReset;
                }
                LlmError::Unknown {
                    message: e.to_string(),
                }
            }
        })
    }

    async fn execute_hosted_responses_image(
        &self,
        request: ProviderImageGenerationRequest,
        plan: OpenAiResponsesImagePlan,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        let input = if request.projected_messages.is_empty() {
            vec![serde_json::json!({
                "type": "message",
                "role": "user",
                "content": Self::image_prompt(&request)
            })]
        } else {
            Self::convert_to_responses_input(
                &request.projected_messages,
                self.backend_wire.carries_web_search_evidence(),
            )?
        };
        let mut tool = serde_json::Map::new();
        tool.insert(
            "type".to_string(),
            serde_json::Value::String(plan.tool_name),
        );
        if self.azure_openai_wire_config().is_none() {
            tool.insert(
                "model".to_string(),
                serde_json::Value::String(plan.model.to_string()),
            );
        }
        Self::apply_image_output_options(&mut tool, &plan.output);
        Self::apply_openai_image_provider_params(&mut tool, &plan.provider_params, true);
        let mut tools = Vec::new();
        if let Some(web_search_tool) = Self::openai_image_web_search_tool(&plan.provider_params) {
            tools.push(web_search_tool);
        }
        tools.push(serde_json::Value::Object(tool));
        let stream = self.is_chatgpt_backend_wire();
        let body = serde_json::json!({
            "model": request.model,
            "input": input,
            "instructions": "You are an image-generation agent. The user's input is always a request to produce one or more images. Call the image_generation tool to produce each image. Never reply in text instead of calling the tool. If the request cannot be fulfilled, refuse briefly and explicitly so the caller can see the reason.",
            "tools": tools,
            "tool_choice": "required",
            "stream": stream,
            "store": false,
        });
        let mut body = body;
        if let Some(effort) = plan.provider_params.reasoning_effort {
            body["reasoning"] = serde_json::json!({ "effort": effort.as_legacy_str() });
        }
        let mut extra_headers = Vec::new();
        if let Some(config) = self.azure_openai_wire_config() {
            let deployment = config
                .image_generation_deployment
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| LlmError::InvalidConfig {
                    message: "azure_openai image generation requires backend option `image_generation_deployment`".to_string(),
                })?;
            extra_headers.push((
                "x-ms-oai-image-generation-deployment".to_string(),
                deployment.to_string(),
            ));
            let api_version = config.image_generation_api_version.trim();
            if api_version.is_empty() {
                return Err(LlmError::InvalidConfig {
                    message: "azure_openai image generation requires a non-empty `image_generation_api_version`".to_string(),
                });
            }
            extra_headers.push(("api_version".to_string(), api_version.to_string()));
        }
        let endpoint = self.responses_endpoint();
        let response = self
            .post_json_to_openai_with_headers(&endpoint, &body, &extra_headers)
            .await?;
        if stream {
            let status_code = response.status().as_u16();
            if (200..=299).contains(&status_code) {
                return self.normalize_openai_image_stream(request, response).await;
            }
        }
        self.normalize_openai_image_response(request, response, true)
            .await
    }

    async fn execute_images_api(
        &self,
        request: ProviderImageGenerationRequest,
        model: String,
        plan: OpenAiImagesApiPlan,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        let endpoint_path = match plan.endpoint {
            OpenAiImagesApiEndpoint::Generations => "/v1/images/generations",
            OpenAiImagesApiEndpoint::Edits => "/v1/images/edits",
        };
        let mut body = serde_json::json!({
            "model": model,
            "prompt": Self::image_prompt(&request),
            "n": request.generate_request.count.get(),
        });
        if let Some(obj) = body.as_object_mut() {
            match plan.request_shape {
                OpenAiImagesApiRequestShape::GptImage => {
                    Self::apply_image_output_options(obj, &plan.output);
                    Self::apply_openai_image_provider_params(obj, &plan.provider_params, false);
                }
            }
        }
        let endpoint = format!("{}{}", self.base_url, endpoint_path);
        let response = self.post_json_to_openai(&endpoint, &body).await?;
        self.normalize_openai_image_response(request, response, false)
            .await
    }

    fn apply_image_output_options(
        obj: &mut serde_json::Map<String, serde_json::Value>,
        output: &OpenAiImageOutputOptions,
    ) {
        obj.insert(
            "size".to_string(),
            serde_json::Value::String(output.size.as_wire_value()),
        );
        obj.insert(
            "quality".to_string(),
            serde_json::Value::String(output.quality.as_wire_value().to_string()),
        );
        obj.insert(
            "output_format".to_string(),
            serde_json::Value::String(output.output_format.as_wire_value().to_string()),
        );
    }

    fn apply_openai_image_provider_params(
        obj: &mut serde_json::Map<String, serde_json::Value>,
        params: &OpenAiImageProviderParams,
        allow_action: bool,
    ) {
        if let Some(background) = params.background {
            obj.insert(
                "background".to_string(),
                serde_json::Value::String(background.as_wire_value().to_string()),
            );
        }
        if let Some(output_compression) = params.output_compression {
            obj.insert(
                "output_compression".to_string(),
                serde_json::Value::Number(output_compression.into()),
            );
        }
        if let Some(moderation) = params.moderation {
            obj.insert(
                "moderation".to_string(),
                serde_json::Value::String(moderation.as_wire_value().to_string()),
            );
        }
        if allow_action && let Some(action) = params.action {
            obj.insert(
                "action".to_string(),
                serde_json::Value::String(action.as_wire_value().to_string()),
            );
        }
    }

    fn openai_image_web_search_tool(
        params: &OpenAiImageProviderParams,
    ) -> Option<serde_json::Value> {
        let value = params.web_search.as_ref()?;
        match value {
            Value::Bool(false) | Value::Null => None,
            Value::Bool(true) => Some(serde_json::json!({"type": "web_search"})),
            Value::Object(map) => {
                let mut tool = map.clone();
                tool.insert("type".to_string(), Value::String("web_search".to_string()));
                Some(Value::Object(tool))
            }
            _ => None,
        }
    }

    fn normalize_openai_image_response_value(
        &self,
        request: ProviderImageGenerationRequest,
        value: Value,
        hosted_responses: bool,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        let (width, height) = dimensions_from_size_preference(&request.generate_request.size);
        let media_type = media_type_from_format_preference(request.generate_request.format);
        let mut images = Vec::new();
        let mut revised_prompt = RevisedPromptDisposition::NotRequested;
        let mut provider_text = Vec::new();
        let mut image_generation_call_id = None;

        if hosted_responses {
            if let Some(output) = value.get("output").and_then(Value::as_array) {
                for item in output {
                    match item.get("type").and_then(Value::as_str) {
                        Some("image_generation_call") => {
                            if image_generation_call_id.is_none() {
                                image_generation_call_id =
                                    item.get("id").and_then(Value::as_str).map(str::to_string);
                            }
                            if let Some(data) = item
                                .get("result")
                                .or_else(|| item.get("b64_json"))
                                .or_else(|| item.get("image_data"))
                                .and_then(Value::as_str)
                            {
                                images.push(ProviderGeneratedImage {
                                    media_type: media_type.clone(),
                                    base64_data: normalize_base64_image_data(data),
                                    width,
                                    height,
                                });
                            }
                            if let Some(text) = item.get("revised_prompt").and_then(Value::as_str)
                                && let Ok(prompt) = meerkat_core::PromptText::new(text.to_string())
                            {
                                revised_prompt = RevisedPromptDisposition::Revised {
                                    text: prompt,
                                    source: RevisedPromptSource::Provider,
                                };
                            }
                        }
                        Some("message") => {
                            if let Some(parts) = item.get("content").and_then(Value::as_array) {
                                for part in parts {
                                    if let Some(text) = part.get("text").and_then(Value::as_str) {
                                        provider_text.push(text.to_string());
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        } else if let Some(data) = value.get("data").and_then(Value::as_array) {
            for item in data {
                if let Some(data) = item.get("b64_json").and_then(Value::as_str) {
                    images.push(ProviderGeneratedImage {
                        media_type: media_type.clone(),
                        base64_data: normalize_base64_image_data(data),
                        width,
                        height,
                    });
                }
                if let Some(text) = item.get("revised_prompt").and_then(Value::as_str)
                    && let Ok(prompt) = meerkat_core::PromptText::new(text.to_string())
                {
                    revised_prompt = RevisedPromptDisposition::Revised {
                        text: prompt,
                        source: RevisedPromptSource::Provider,
                    };
                }
            }
        }

        let terminal_observation = if images.is_empty() {
            ImageProviderTerminalObservation::EmptyResult
        } else {
            ImageProviderTerminalObservation::Generated
        };
        let warnings = Self::image_count_warning(&request, images.len());
        Ok(ProviderImageGenerationOutput {
            operation_id: request.operation_id,
            terminal_observation,
            images,
            provider_text: if provider_text.is_empty() {
                None
            } else {
                Some(provider_text.join("\n"))
            },
            revised_prompt,
            native_metadata: ProviderImageMetadata::OpenAi(OpenAiImageMetadata {
                target_model: request.model,
                response_id: value.get("id").and_then(Value::as_str).map(str::to_string),
                image_generation_call_id,
            }),
            warnings,
        })
    }

    async fn normalize_openai_image_stream(
        &self,
        request: ProviderImageGenerationRequest,
        response: reqwest::Response,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        let mut stream = Box::pin(response.bytes_stream());
        let mut lines = meerkat_llm_core::streaming::Utf8LineBuffer::with_capacity(512);
        let mut streamed_output_items: Vec<Value> = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| LlmError::ConnectionReset)?;
            lines.push(&chunk);

            while let Some(line) = lines.next_line() {
                let line = line?;
                let line = line.trim();
                let should_process = !line.is_empty() && !line.starts_with(':');
                let parsed_event = if should_process {
                    Self::parse_responses_sse_line(line)?
                } else {
                    None
                };

                let Some(event) = parsed_event else {
                    continue;
                };
                if matches!(event.event_type.as_str(), "error" | "response.error") {
                    return Ok(Self::openai_streamed_image_failure_output(
                        request,
                        &event.event_type,
                        event.response,
                        event.error,
                    ));
                }
                if matches!(
                    event.event_type.as_str(),
                    "response.output_item.added" | "response.output_item.done"
                ) && let Some(item) = event.item.as_ref()
                    && item
                        .get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| kind == "image_generation_call")
                {
                    if let Some(id) = item.get("id").and_then(Value::as_str) {
                        if let Some(existing) = streamed_output_items
                            .iter_mut()
                            .find(|existing| existing.get("id").and_then(Value::as_str) == Some(id))
                        {
                            *existing = item.clone();
                        } else {
                            streamed_output_items.push(item.clone());
                        }
                    } else {
                        streamed_output_items.push(item.clone());
                    }
                }
                if event.event_type == "response.failed" {
                    return Ok(Self::openai_streamed_image_failure_output(
                        request,
                        &event.event_type,
                        event.response,
                        event.error,
                    ));
                }
                if event.event_type == "response.completed" {
                    let mut value = event.response.ok_or_else(|| LlmError::StreamParseError {
                        message: "OpenAI streamed image response.completed missing response"
                            .to_string(),
                    })?;
                    if !streamed_output_items.is_empty()
                        && !value
                            .get("output")
                            .and_then(Value::as_array)
                            .is_some_and(|items| {
                                items.iter().any(|item| {
                                    item.get("type").and_then(Value::as_str)
                                        == Some("image_generation_call")
                                })
                            })
                        && let Some(obj) = value.as_object_mut()
                    {
                        obj.insert(
                            "output".to_string(),
                            Value::Array(streamed_output_items.clone()),
                        );
                    }
                    return self.normalize_openai_image_response_value(request, value, true);
                }
            }
        }

        Err(LlmError::IncompleteResponse {
            message: "OpenAI streamed image response ended before response.completed".to_string(),
        })
    }

    async fn normalize_openai_image_response(
        &self,
        request: ProviderImageGenerationRequest,
        response: reqwest::Response,
        hosted_responses: bool,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        let status_code = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..=299).contains(&status_code) {
            let warning_text = if text.trim().is_empty() {
                format!("OpenAI image request failed with HTTP {status_code}")
            } else {
                format!("OpenAI image request failed with HTTP {status_code}: {text}")
            };
            return Ok(ProviderImageGenerationOutput {
                operation_id: request.operation_id,
                terminal_observation: Self::openai_error_observation(status_code, &text),
                images: Vec::new(),
                provider_text: None,
                revised_prompt: RevisedPromptDisposition::NotRequested,
                native_metadata: ProviderImageMetadata::OpenAi(OpenAiImageMetadata {
                    target_model: request.model,
                    response_id: None,
                    image_generation_call_id: None,
                }),
                warnings: vec![ImageGenerationWarning::ProviderExecutionFailed {
                    message: warning_text,
                }],
            });
        }

        let value: Value = serde_json::from_str(&text).map_err(|e| LlmError::StreamParseError {
            message: format!("invalid OpenAI image response JSON: {e}"),
        })?;
        self.normalize_openai_image_response_value(request, value, hosted_responses)
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ImageGenerationExecutor for OpenAiClient {
    async fn execute_image_generation(
        &self,
        request: ProviderImageGenerationRequest,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        // What a failed image request reports comes from the response (a
        // rejection body, a stream error event): it is redacted as every
        // other response diagnostic is.
        let mut result = self.execute_image_plan(request).await;
        match &mut result {
            Ok(output) => {
                for warning in &mut output.warnings {
                    if let ImageGenerationWarning::ProviderExecutionFailed { message } = warning {
                        self.redact_diagnostic(message);
                    }
                }
            }
            Err(error) => error.redact_diagnostics(|message| self.redact_diagnostic(message)),
        }
        result
    }
}

impl OpenAiClient {
    async fn execute_image_plan(
        &self,
        request: ProviderImageGenerationRequest,
    ) -> Result<ProviderImageGenerationOutput, LlmError> {
        match request.execution_plan.clone() {
            plan if OpenAiImageGenerationProfile.matches_provider_id(&plan.provider.0) => {
                match plan.backend {
                    meerkat_core::ImageGenerationBackendKind::HostedTool => {
                        let provider_plan: OpenAiResponsesImagePlan =
                            serde_json::from_value(plan.provider_plan).map_err(|err| {
                                LlmError::InvalidRequest {
                                    message: format!("invalid OpenAI hosted image plan: {err}"),
                                }
                            })?;
                        self.execute_hosted_responses_image(request, provider_plan)
                            .await
                    }
                    meerkat_core::ImageGenerationBackendKind::ProviderApi => {
                        let provider_plan: OpenAiImagesApiPlan =
                            serde_json::from_value(plan.provider_plan).map_err(|err| {
                                LlmError::InvalidRequest {
                                    message: format!("invalid OpenAI Images API plan: {err}"),
                                }
                            })?;
                        let model = request.model.clone();
                        self.execute_images_api(request, model, provider_plan).await
                    }
                    other => Err(LlmError::InvalidRequest {
                        message: format!("OpenAI image executor cannot run backend {other:?}"),
                    }),
                }
            }
            other => Err(LlmError::InvalidRequest {
                message: format!("OpenAI image executor cannot run plan {other:?}"),
            }),
        }
    }
}

/// OpenAI strict JSON schema mode requires `additionalProperties: false` on
/// object schemas. We preserve explicit caller values and only inject when
/// missing.
pub(crate) fn ensure_additional_properties_false(value: &mut Value) {
    meerkat_core::schema::visit_schema_objects_mut(value, |obj| {
        let is_object_type = match obj.get("type") {
            Some(Value::String(t)) => t == "object",
            Some(Value::Array(types)) => types.iter().any(|t| t.as_str() == Some("object")),
            _ => obj.contains_key("properties") || obj.contains_key("required"),
        };
        if is_object_type && !obj.contains_key("additionalProperties") {
            obj.insert("additionalProperties".to_string(), Value::Bool(false));
        }
    });
}

impl OpenAiClient {
    fn stream_request<'a>(
        &'a self,
        request: &'a LlmRequest,
        prepared: Option<&'a PreparedLlmRequest>,
    ) -> LlmStream<'a> {
        let inner: LlmStream<'a> = Box::pin(async_stream::try_stream! {
            let continuity = self.decided_continuity(prepared);
            let projected = self.responses_replay_request(request, &continuity)?;
            let events = self.stream_projected_request(&projected, prepared, &continuity);
            let mut received = self.record_received_continuity(events, &projected.messages);
            while let Some(event) = received.next().await {
                yield event?;
            }
        });
        streaming::redact_stream_errors(streaming::ensure_terminal_done(inner), move |diagnostic| {
            self.redact_diagnostic(diagnostic);
        })
    }

    fn stream_projected_request<'a>(
        &'a self,
        request: &'a LlmRequest,
        prepared: Option<&'a PreparedLlmRequest>,
        continuity: &'a meerkat_core::OpenAiContinuityTarget,
    ) -> LlmStream<'a> {
        Box::pin(async_stream::try_stream! {
            let (body, continuation_plan) =
                self.build_request_body_with_continuation_for(request, continuity, None)?;
            let fallback_body = if continuation_plan.is_some() {
                Some(self.lower_request_body(request, Some(continuity))?)
            } else {
                None
            };

            let endpoint = self.responses_endpoint();
            let copilot_item_identity = self.copilot_responses_item_identity;
            let mut diagnostics = Vec::new();
            let content = meerkat_core::HttpAuthorizationContent {
                has_images: request.has_images(),
                initiator: prepared.map_or_else(|| request.initiator(), PreparedLlmRequest::initiator),
            };
            let response = self
                .responses_response_with_fallback(
                    &endpoint, &body, fallback_body, content, prepared, &mut diagnostics,
                )
                .await;
            for diagnostic in diagnostics { yield diagnostic; }
            let response = response?;
            let dispatch = http::response_model_request_dispatch(&response);
            let mut stream = response.bytes_stream();
            // The body read as the SSE format defines its events: an event
            // ends at its blank line and its `data:` lines join; at the end of
            // the body its last line and its last event count.
            let mut events = meerkat_llm_core::streaming::SseEventReader::with_capacity(512);
            let mut usage = Usage::default();
            let mut active_response_id: Option<String> = None;
            let mut saw_stream_text_delta = false;
            let mut streamed_text_items: HashSet<String> = HashSet::new();
            let mut assistant_items: HashMap<String, Value> = HashMap::new();
            let mut completed_items: std::collections::BTreeMap<ResponsesOutputIndex, Value> = std::collections::BTreeMap::new();
            // Copilot only: each output item's identity by its wire
            // output_index slot (see `responses_output::CopilotSlots`).
            let mut copilot_slots = crate::responses_output::CopilotSlots::default();
            let copilot_coverage = |error: LlmError| {
                if copilot_item_identity {
                    crate::responses_output::copilot_coverage_mismatch(error)
                } else {
                    error
                }
            };
            let mut streamed_tool_ids: HashSet<String> = HashSet::with_capacity(4);
            let mut response_item_tool_calls: HashMap<String, (String, String)> =
                HashMap::with_capacity(4);
            let mut streamed_reasoning_ids: HashSet<String> = HashSet::with_capacity(2);
            let mut streamed_web_search_ids: HashSet<String> = HashSet::new();
            let mut done_emitted = false;
            let mut saw_terminal_fallback_output = false;
            // A `response.failed` that named no cause was read. The response
            // failed, and what ends it is its cause (an `error` event, or a
            // `response.failed` that carries one) or the end of the wait for
            // one: the end of the stream, a frame that cannot be read, or
            // `MAX_FRAMES_AWAITING_CAUSE` frames that are not the cause.
            let mut failed_without_cause = false;
            let mut frames_awaiting_cause = 0usize;
            let mut cause_wait_over = false;
            // The output_index of every item the stream added: one ended by
            // `[DONE]` without a terminal response must have completed.
            let mut announced_items: std::collections::BTreeSet<u64> =
                std::collections::BTreeSet::new();
            // A refusal the model streams (`response.refusal.delta`/`.done`):
            // never answer text, it ends the response as a refusal.
            let mut streamed_refusal = String::new();

            let mut body_ended = false;
            while !body_ended {
                match stream.next().await {
                    Some(chunk) => {
                        let chunk = chunk.map_err(|_| LlmError::ConnectionReset)?;
                        events.push(&chunk);
                    }
                    None => {
                        body_ended = true;
                        events.end();
                    }
                }

                let chunk_yielded = std::cell::Cell::new(false);
                let mut chunk_consumed_line = false;
                while let Some(step) = events.next_step() {
                    chunk_consumed_line = true;
                    let step = match step {
                        // A line that cannot be read while waiting for a
                        // cause is not the cause: the wait is over.
                        Err(_) if failed_without_cause => {
                            cause_wait_over = true;
                            break;
                        }
                        step => step?,
                    };
                    let meerkat_llm_core::streaming::SseStep::Event(data) = step else {
                        continue;
                    };
                    if data == "[DONE]" {
                        if failed_without_cause && !done_emitted {
                            // The stream ended and no cause came.
                            cause_wait_over = true;
                            break;
                        }
                        if !done_emitted && saw_terminal_fallback_output {
                            // Without a terminal response only what completed
                            // is committed: an item the stream announced and
                            // never completed (a started tool call included)
                            // ends the response as incomplete, never dropped.
                            // An item is announced by its `output_item.added`
                            // at an `output_index` and completed by its
                            // `output_item.done` there. On the Copilot route
                            // the slots answer for every item an event named
                            // with an id, and the indices for one no event
                            // named so (no slot holds it).
                            let announced_uncompleted = announced_items
                                .iter()
                                .copied()
                                .filter(|index| !copilot_item_identity || !copilot_slots.holds(*index))
                                .find(|index| !completed_items.contains_key(&ResponsesOutputIndex(*index)));
                            if copilot_item_identity {
                                if let Some(index) = copilot_slots
                                    .first_uncompleted()
                                    .or(announced_uncompleted)
                                {
                                    Err::<(), _>(crate::responses_output::copilot_mismatch(format!(
                                        "output_index {index} was announced but never completed"
                                    )))?;
                                }
                            } else if let Some(index) = announced_uncompleted {
                                Err::<(), _>(LlmError::IncompleteResponse {
                                    message: format!(
                                        "OpenAI Responses stream ended without a terminal response: output_index {index} was announced but never completed"
                                    ),
                                })?;
                            }
                            if !completed_items.is_empty() {
                                let blocks = crate::responses_output::lower_items(completed_items.values(), active_response_id.as_deref())?;
                                crate::responses_output::validate_coverage(
                                    &blocks, &streamed_tool_ids, &streamed_reasoning_ids, &streamed_text_items, &streamed_web_search_ids,
                                ).map_err(copilot_coverage)?;
                                yield LlmEvent::AssistantOutput { blocks };
                            }
                            done_emitted = true;
                            chunk_yielded.set(true);
                            if streamed_refusal.is_empty() {
                                let stop_reason = if streamed_tool_ids.is_empty() {
                                    StopReason::EndTurn
                                } else {
                                    StopReason::ToolUse
                                };
                                yield LlmEvent::Done {
                                    outcome: LlmDoneOutcome::success(stop_reason),
                                };
                            } else {
                                yield LlmEvent::Done {
                                    outcome: LlmDoneOutcome::success_with_detail(
                                        StopReason::Refusal,
                                        ProviderStopDetail::openai(
                                            "refusal",
                                            Some(std::mem::take(&mut streamed_refusal)),
                                        ),
                                    ),
                                };
                            }
                        }
                        continue;
                    }
                    // Ordinary opening events carry no output. Keep the normal
                    // path for Copilot slots and the bounded wait for a cause.
                    if !copilot_item_identity && !failed_without_cause
                        && let Some(id) = opening::response_id(&data)
                    {
                        active_response_id = Some(id);
                        continue;
                    }
                    // At the end of the body every complete event was read in
                    // its own chunk's pass, so data that does not parse here
                    // is the event the end cut: the response is incomplete, as
                    // for a body cut anywhere else, not a malformed event. A
                    // complete event that does not parse stays a parse error.
                    let parsed_event = match Self::parse_responses_sse_data(&data) {
                        // Data that cannot be read while waiting for a cause
                        // is not the cause: the wait is over.
                        Err(_) if failed_without_cause => {
                            cause_wait_over = true;
                            break;
                        }
                        parsed => parsed.map_err(|error| {
                            if body_ended {
                                LlmError::IncompleteResponse {
                                    message: "OpenAI Responses stream ended mid-event".to_string(),
                                }
                            } else {
                                error
                            }
                        })?,
                    };

                    if let Some(mut event) = parsed_event {
                        // A failed response has no output. After a
                        // `response.failed` that named no cause only its
                        // cause is read: an `error` event, or a
                        // `response.failed` that carries one. Every other
                        // frame is counted and skipped, and after
                        // `MAX_FRAMES_AWAITING_CAUSE` of them the wait is
                        // over, however long the body stays open.
                        if failed_without_cause
                            && event.event_type != "error"
                            && (event.event_type != "response.failed"
                                || responses_stream_cause(&event).is_none())
                        {
                            frames_awaiting_cause += 1;
                            if frames_awaiting_cause >= MAX_FRAMES_AWAITING_CAUSE {
                                cause_wait_over = true;
                                break;
                            }
                            continue;
                        }
                        let terminal_event = event.event_type == "response.completed"
                            || event.event_type == "response.incomplete"
                            || event.event_type == "response.done";
                        // A failed terminal can report tokens too. Record what
                        // this response says before its status or output is
                        // validated, without publishing a usage event on error.
                        let reported_usage = if !done_emitted && (terminal_event || (dispatch.is_some() && event.event_type == "response.failed")) {
                            event.response.as_ref().and_then(|response| response.get("usage")).map(responses_token_usage)
                        } else { None };
                        if let (Some(dispatch), Some(report)) = (&dispatch, reported_usage) {
                            dispatch.record_reported_usage(report);
                        }
                        // Copilot re-identifies an output item on most
                        // events of its lifecycle while its wire output_index
                        // stays: every event of a slot carries the slot's id.
                        if copilot_item_identity && !terminal_event {
                            copilot_slots.observe(
                                &event.event_type,
                                event.output_index,
                                event.item.as_mut(),
                                event.item_id.as_mut(),
                            )?;
                        }
                        if let Some(response_id) = event
                            .response
                            .as_ref()
                            .and_then(openai_response_id_from_response)
                        {
                            active_response_id = Some(response_id);
                        }
                        // Responses API terminal events carry the same full response
                        // object. `response.incomplete` is terminal too (for example,
                        // when max_output_tokens is exhausted), so it must take the
                        // same output/usage projection path as `response.completed`.
                        if terminal_event {
                            if done_emitted {
                                // Already processed a terminal event, skip
                                continue;
                            }
                            if event.response.is_none() {
                                done_emitted = true;
                                chunk_yielded.set(true);
                                yield LlmEvent::Done {
                                    outcome: missing_terminal_response_outcome(&event.event_type),
                                };
                                continue;
                            }
                            if let Some(response_obj) = event.response.as_mut() {
                                if let Err(error) = validate_responses_terminal_status(
                                    &event.event_type,
                                    response_obj,
                                ) {
                                    done_emitted = true;
                                    chunk_yielded.set(true);
                                    yield LlmEvent::Done {
                                        outcome: LlmDoneOutcome::Error { error },
                                    };
                                    continue;
                                }
                                // On Copilot the terminal output is taken
                                // only when it lines up with the stream's
                                // slots, each item under its slot's id.
                                if copilot_item_identity {
                                    copilot_slots.reconcile_terminal(response_obj)?;
                                }
                                let response_obj = &*response_obj;
                                let final_blocks = match response_obj.get("output") {
                                    Some(Value::Array(output)) if !output.is_empty() => {
                                        crate::responses_output::validate_completed_coverage(output, completed_items.values())
                                            .map_err(copilot_coverage)?;
                                        Some(crate::responses_output::lower_items(output, active_response_id.as_deref())?)
                                    },
                                    Some(Value::Array(_)) | None if !completed_items.is_empty() => Some(
                                        crate::responses_output::lower_items(completed_items.values(), active_response_id.as_deref())?
                                    ),
                                    Some(Value::Array(_)) | None => None,
                                    Some(_) => Err(LlmError::StreamParseError { message: "Responses output must be an array".into() })?,
                                };
                                if let Some(blocks) = final_blocks.as_ref() {
                                    crate::responses_output::validate_coverage(
                                        blocks, &streamed_tool_ids, &streamed_reasoning_ids, &streamed_text_items, &streamed_web_search_ids,
                                    ).map_err(copilot_coverage)?;
                                }
                                // Process output items
                                if let Some(output) = response_obj.get("output").and_then(|o| o.as_array()) {
                                    for item in output {
                                        if let Some(item_type) = item.get("type").and_then(|t| t.as_str()) {
                                            match item_type {
                                                "message" => {
                                                    // content is an array: [{"type": "output_text", "text": "..."}, ...]
                                                    if let Some(content_parts) = item.get("content").and_then(|c| c.as_array()) {
                                                        let text_parts = content_parts
                                                            .iter()
                                                            .filter(|part| part.get("type").and_then(Value::as_str) == Some("output_text"))
                                                            .count();
                                                        for part in content_parts {
                                                            if let Some(part_type) = part.get("type").and_then(|t| t.as_str()) {
                                                                match part_type {
                                                                    "output_text" => {
                                                                        if let Some(annotations) = part
                                                                            .get("annotations")
                                                                            .and_then(web_search_message_annotations)
                                                                        {
                                                                            chunk_yielded.set(true);
                                                                            yield LlmEvent::ServerToolContent {
                                                                                id: item.get("id")
                                                                                    .and_then(|v| v.as_str())
                                                                                    .map(std::string::ToString::to_string),
                                                                                kind: ServerToolKind::WebSearch,
                                                                                content: message_citations_content(annotations, text_parts),
                                                                                meta: openai_response_meta(active_response_id.as_deref()),
                                                                            };
                                                                        }
                                                                        if let Some(text) = part.get("text").and_then(|t| t.as_str())
                                                                            && !saw_stream_text_delta
                                                                            && !item.get("id").and_then(Value::as_str).is_some_and(|id| streamed_text_items.contains(id))
                                                                        {
                                                                            let meta = crate::responses_output::assistant_meta(item, active_response_id.as_deref())?;
                                                                            saw_terminal_fallback_output = true;
                                                                            chunk_yielded.set(true);
                                                                            yield LlmEvent::TextDelta { delta: text.to_string(), meta };
                                                                        }
                                                                    }
                                                                    // A refusal part is never answer text: it ends
                                                                    // the response as a refusal, its text the stop's
                                                                    // provider detail (see `responses_terminal_outcome`).
                                                                    "refusal" => {}
                                                                    _ => {}
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                                "reasoning" => {
                                                    // Required: reasoning item ID for replay
                                                    let Some(reasoning_id) = item.get("id").and_then(|i| i.as_str()) else {
                                                        tracing::warn!("reasoning item missing id, skipping");
                                                        continue;
                                                    };

                                                    // Skip if already emitted via streaming
                                                    if streamed_reasoning_ids.contains(reasoning_id) {
                                                        continue;
                                                    }

                                                    // Extract summary text
                                                    let mut summary_text = String::new();
                                                    if let Some(summaries) = item.get("summary").and_then(|s| s.as_array()) {
                                                        for summary in summaries {
                                                            if let Some(text) = summary.get("text").and_then(|t| t.as_str()) {
                                                                if !summary_text.is_empty() {
                                                                    summary_text.push('\n');
                                                                }
                                                                summary_text.push_str(text);
                                                            }
                                                        }
                                                    }

                                                    // encrypted_content is optional
                                                    let encrypted = item.get("encrypted_content")
                                                        .and_then(|v| v.as_str())
                                                        .map(std::string::ToString::to_string);
                                                    let phase = item.get("phase")
                                                        .and_then(|v| v.as_str())
                                                        .map(std::string::ToString::to_string);

                                                    let meta = Some(Box::new(ProviderMeta::OpenAi {
                                                        id: reasoning_id.to_string(),
                                                        encrypted_content: encrypted,
                                                        phase,
                                                        response_id: active_response_id.clone(),
                                                    }));

                                                    if !summary_text.is_empty() {
                                                        saw_terminal_fallback_output = true;
                                                    }

                                                    chunk_yielded.set(true);
                                                    yield LlmEvent::ReasoningComplete {
                                                        text: summary_text,
                                                        meta,
                                                    };
                                                }
                                                "function_call" => {
                                                    // Extract required fields
                                                    let Some(call_id) = item.get("call_id").and_then(|c| c.as_str()) else {
                                                        tracing::warn!("function_call missing call_id");
                                                        continue;
                                                    };

                                                    // Skip if already emitted via streaming
                                                    if streamed_tool_ids.contains(call_id) {
                                                        continue;
                                                    }
                                                    let Some(name) = item.get("name").and_then(|n| n.as_str()) else {
                                                        let call_id = self.redacted(call_id);
                                                        tracing::warn!(call_id = call_id.as_str(), "function_call missing name");
                                                        continue;
                                                    };
                                                    // arguments is a JSON string. Missing arguments
                                                    // represent a no-arg tool; malformed or non-object
                                                    // JSON fails closed before projection.
                                                    let (_, args_value) = match item.get("arguments").and_then(|a| a.as_str()) {
                                                        Some(args_str) => parse_tool_call_arguments(args_str, call_id)?,
                                                        None => {
                                                            // Empty args - treat as empty object
                                                            (empty_tool_args_raw_value(), serde_json::json!({}))
                                                        }
                                                    };

                                                    chunk_yielded.set(true);
                                                    yield LlmEvent::ToolCallComplete {
                                                        id: call_id.to_string(),
                                                        name: name.into(),
                                                        args: args_value,
                                                        meta: openai_response_meta(active_response_id.as_deref()),
                                                    };
                                                    saw_terminal_fallback_output = true;
                                                }
                                                "web_search_call" | "web_search_result" => {
                                                    let id = item.get("id")
                                                        .or_else(|| item.get("call_id"))
                                                        .and_then(|v| v.as_str())
                                                        .map(std::string::ToString::to_string);
                                                    // Sub-event discriminator (`web_search_call`
                                                    // vs `web_search_result`) is preserved in
                                                    // `content["type"]`; the semantic kind is web search.
                                                    chunk_yielded.set(true);
                                                    yield LlmEvent::ServerToolContent {
                                                        id,
                                                        kind: ServerToolKind::WebSearch,
                                                        content: item.clone(),
                                                        meta: openai_response_meta(active_response_id.as_deref()),
                                                    };
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                }

                                if let Some(blocks) = final_blocks {
                                    // Last content event: usage and terminal fate follow.
                                    chunk_yielded.set(true);
                                    yield LlmEvent::AssistantOutput { blocks };
                                }
                                // Extract usage
                                if let Some(report) = reported_usage {
                                    apply_responses_usage(&mut usage, report, &request.model);
                                    chunk_yielded.set(true);
                                    yield LlmEvent::UsageUpdate {
                                        usage: meerkat_core::TurnUsage::try_from_usage(usage.clone())
                                            .map_err(|error| LlmError::Unknown {
                                                message: error.to_string(),
                                            })?,
                                    };
                                }

                                done_emitted = true;
                                chunk_yielded.set(true);
                                yield LlmEvent::Done {
                                    outcome: responses_terminal_outcome(
                                        &event.event_type,
                                        response_obj,
                                        &streamed_refusal,
                                    ),
                                };
                            }
                        }
                        // Handle streaming delta events
                        else if event.event_type == "response.output_item.added" {
                            if let Some(index) = event.output_index {
                                announced_items.insert(index);
                            }
                            if let Some(item) = &event.item {
                                crate::responses_output::validate_item(item)?;
                                if item.get("type").and_then(Value::as_str) == Some("message")
                                    && let Some(id) = item.get("id").and_then(Value::as_str)
                                {
                                    assistant_items.insert(id.to_owned(), item.clone());
                                }
                            }
                            if let Some(item) = &event.item
                                && item.get("type").and_then(Value::as_str) == Some("function_call")
                                && let (Some(item_id), Some(call_id), Some(name)) = (
                                    item.get("id").and_then(Value::as_str),
                                    item.get("call_id").and_then(Value::as_str),
                                    item.get("name").and_then(Value::as_str),
                                )
                            {
                                response_item_tool_calls.insert(
                                    item_id.to_string(),
                                    (call_id.to_string(), name.to_string()),
                                );
                            }
                        }
                        // The model's refusal streams apart from its text: it is
                        // never answer text (no `TextDelta`), and it ends the
                        // response as a refusal (`responses_terminal_outcome`).
                        else if event.event_type == "response.refusal.delta" {
                            if let Some(delta) = &event.delta {
                                streamed_refusal.push_str(delta);
                                saw_terminal_fallback_output = true;
                            }
                        }
                        else if event.event_type == "response.refusal.done" {
                            if let Some(Value::String(refusal)) = &event.refusal {
                                streamed_refusal.clone_from(refusal);
                                saw_terminal_fallback_output = true;
                            }
                        }
                        else if event.event_type == "response.output_text.delta" {
                            if let Some(delta) = &event.delta {
                                // On Copilot the item id is already the slot's.
                                let item_id = event.item_id.clone();
                                if let Some(id) = &item_id {
                                    streamed_text_items.insert(id.clone());
                                } else {
                                    saw_stream_text_delta = true;
                                }
                                saw_terminal_fallback_output = true;
                                let meta = match item_id.as_ref().and_then(|id| assistant_items.get(id)) {
                                    Some(item) => crate::responses_output::assistant_meta(item, active_response_id.as_deref())?,
                                    None => openai_response_meta(active_response_id.as_deref()),
                                };
                                chunk_yielded.set(true);
                                yield LlmEvent::TextDelta { delta: delta.clone(), meta };
                            }
                        }
                        else if event.event_type == "response.reasoning_summary_text.delta" {
                            if let Some(delta) = &event.delta {
                                if !delta.trim().is_empty() {
                                    saw_terminal_fallback_output = true;
                                }
                                chunk_yielded.set(true);
                                yield LlmEvent::ReasoningDelta { delta: delta.clone() };
                            }
                        }
                        else if event.event_type == "response.function_call_arguments.delta" {
                            if let Some(delta) = &event.delta {
                                let item_lookup = event
                                    .item_id
                                    .as_ref()
                                    .and_then(|item_id| response_item_tool_calls.get(item_id));
                                let call_id = event
                                    .call_id
                                    .as_ref()
                                    .or_else(|| item_lookup.map(|(call_id, _)| call_id));
                                let Some(call_id) = call_id else {
                                    continue;
                                };
                                let name = event
                                    .name
                                    .clone()
                                    .or_else(|| item_lookup.map(|(_, name)| name.clone()));
                                chunk_yielded.set(true);
                                yield LlmEvent::ToolCallDelta {
                                    id: call_id.clone(),
                                    name,
                                    args_delta: delta.clone(),
                                };
                            }
                        }
                        else if event.event_type == "response.function_call_arguments.done" {
                            if let Some(arguments) = &event.arguments {
                                let item_lookup = event
                                    .item_id
                                    .as_ref()
                                    .and_then(|item_id| response_item_tool_calls.get(item_id));
                                let call_id = event
                                    .call_id
                                    .as_ref()
                                    .or_else(|| item_lookup.map(|(call_id, _)| call_id));
                                let Some(call_id) = call_id else {
                                    continue;
                                };
                                let name = event
                                    .name
                                    .clone()
                                    .or_else(|| item_lookup.map(|(_, name)| name.clone()))
                                    .unwrap_or_default();
                                let (_, args_value) =
                                    parse_tool_call_arguments(arguments, call_id)?;

                                streamed_tool_ids.insert(call_id.clone());
                                saw_terminal_fallback_output = true;
                                chunk_yielded.set(true);
                                yield LlmEvent::ToolCallComplete {
                                    id: call_id.clone(),
                                    name,
                                    args: args_value,
                                    meta: openai_response_meta(active_response_id.as_deref()),
                                };
                            }
                        }
                        else if event.event_type == "response.output_item.done" {
                            if let Some(item) = &event.item {
                                crate::responses_output::validate_item(item)?;
                                if let Some(index) = event.output_index {
                                    completed_items.insert(ResponsesOutputIndex(index), item.clone());
                                }
                            }
                            if let Some(item) = &event.item
                                && item.get("type").and_then(Value::as_str) == Some("function_call")
                            {
                                let Some(call_id) = item.get("call_id").and_then(Value::as_str)
                                else {
                                    tracing::warn!("function_call output item missing call_id");
                                    continue;
                                };
                                if streamed_tool_ids.contains(call_id) {
                                    continue;
                                }
                                let Some(name) = item.get("name").and_then(Value::as_str) else {
                                    let call_id = self.redacted(call_id);
                                    tracing::warn!(call_id = call_id.as_str(), "function_call output item missing name");
                                    continue;
                                };
                                let (_, args_value) = match item
                                    .get("arguments")
                                    .and_then(Value::as_str)
                                {
                                    Some(arguments) => {
                                        parse_tool_call_arguments(arguments, call_id)?
                                    }
                                    None => (empty_tool_args_raw_value(), serde_json::json!({})),
                                };

                                streamed_tool_ids.insert(call_id.to_string());
                                saw_terminal_fallback_output = true;
                                chunk_yielded.set(true);
                                yield LlmEvent::ToolCallComplete {
                                    id: call_id.to_string(),
                                    name: name.to_string(),
                                    args: args_value,
                                    meta: openai_response_meta(active_response_id.as_deref()),
                                };
                            }
                        }
                        else if event.event_type == "response.reasoning_summary.done" || event.event_type == "response.reasoning.done" {
                            // Extract reasoning item details from the item field
                            if let Some(item) = &event.item {
                                let Some(reasoning_id) = item.get("id")
                                    .and_then(|i| i.as_str()) else {
                                    tracing::warn!("reasoning item missing id, skipping");
                                    continue;
                                };

                                let mut summary_text = String::new();
                                if let Some(summaries) = item.get("summary").and_then(|s| s.as_array()) {
                                    for summary in summaries {
                                        if let Some(text) = summary.get("text").and_then(|t| t.as_str()) {
                                            if !summary_text.is_empty() {
                                                summary_text.push('\n');
                                            }
                                            summary_text.push_str(text);
                                        }
                                    }
                                }

                                let encrypted = item.get("encrypted_content")
                                    .and_then(|v| v.as_str())
                                    .map(std::string::ToString::to_string);
                                let phase = item.get("phase")
                                    .and_then(|v| v.as_str())
                                    .map(std::string::ToString::to_string);

                                let meta = Some(Box::new(ProviderMeta::OpenAi {
                                    id: reasoning_id.to_string(),
                                    encrypted_content: encrypted,
                                    phase,
                                    response_id: active_response_id.clone(),
                                }));

                                if !summary_text.is_empty() {
                                    saw_terminal_fallback_output = true;
                                }

                                streamed_reasoning_ids.insert(reasoning_id.to_string());
                                if !summary_text.trim().is_empty() || meta.is_some() {
                                    saw_terminal_fallback_output = true;
                                }
                                chunk_yielded.set(true);
                                yield LlmEvent::ReasoningComplete {
                                    text: summary_text,
                                    meta,
                                };
                            }
                        }
                        else if event.event_type.starts_with("response.web_search_call.") {
                            if let Some(id) = &event.item_id {
                                streamed_web_search_ids.insert(id.clone());
                            }
                            let mut content = serde_json::Map::new();
                            content.insert("type".to_string(), Value::String(event.event_type.clone()));
                            if let Some(item_id) = &event.item_id {
                                content.insert("item_id".to_string(), Value::String(item_id.clone()));
                            }
                            if let Some(output_index) = event.output_index {
                                content.insert("output_index".to_string(), Value::from(output_index));
                            }
                            if let Some(sequence_number) = event.sequence_number {
                                content.insert("sequence_number".to_string(), Value::from(sequence_number));
                            }
                            chunk_yielded.set(true);
                            yield LlmEvent::ServerToolContent {
                                id: event.item_id.clone(),
                                kind: ServerToolKind::WebSearch,
                                content: Value::Object(content),
                                meta: openai_response_meta(active_response_id.as_deref()),
                            };
                        }
                        else if event.event_type == "response.failed" {
                            let Some(cause) = responses_stream_cause(&event) else {
                                // No error object: this event decides
                                // nothing by itself. The cause, when the
                                // stream carries one, is in an event after
                                // it, so the stream is read on: under the
                                // same stream timeouts as any other event,
                                // and for a bounded number of frames.
                                tracing::warn!(
                                    "OpenAI response failed without an error object; reading on for its cause"
                                );
                                failed_without_cause = true;
                                continue;
                            };
                            let error_msg = cause.message.unwrap_or("response failed");
                            let error_code = cause.classifying_code().unwrap_or("server_error");

                            let logged_code = self.redacted(error_code);
                            let logged_message = self.redacted(error_msg);
                            tracing::error!(
                                code = logged_code.as_str(),
                                message = logged_message.as_str(),
                                "OpenAI response failed"
                            );

                            let error = cause.error(error_code, error_msg);

                            done_emitted = true;
                            chunk_yielded.set(true);
                            yield LlmEvent::Done {
                                outcome: LlmDoneOutcome::Error { error },
                            };
                        }
                        else if event.event_type == "error" {
                            // Streaming error event from OpenAI
                            let cause = responses_stream_cause(&event).unwrap_or_default();
                            let error_msg = cause.message.unwrap_or("unknown streaming error");
                            let error_code = cause.classifying_code().unwrap_or("unknown");

                            let logged_code = self.redacted(error_code);
                            let logged_message = self.redacted(error_msg);
                            tracing::error!(
                                code = logged_code.as_str(),
                                message = logged_message.as_str(),
                                "OpenAI streaming error"
                            );

                            let error = cause.error(error_code, error_msg);

                            done_emitted = true;
                            chunk_yielded.set(true);
                            yield LlmEvent::Done {
                                outcome: LlmDoneOutcome::Error { error },
                            };
                        }
                    }
                }
                // The wait for a cause is over and none came: the stream
                // ended (`[DONE]`, or the end of the body), a frame could
                // not be read, or too many frames that are not the cause
                // followed the `response.failed`.
                if failed_without_cause && !done_emitted && (body_ended || cause_wait_over) {
                    done_emitted = true;
                    chunk_yielded.set(true);
                    yield LlmEvent::Done {
                        outcome: LlmDoneOutcome::Error {
                            error: response_failed_without_cause(),
                        },
                    };
                }
                // A chunk whose lines produced no semantic event is still wire
                // liveness (keepalive comments, lifecycle bookkeeping); surface
                // it so the stream-inactivity watchdog re-arms. Bytes that never
                // complete a line intentionally do not count, and nothing does
                // while a failed response waits for its cause: the watchdog
                // bounds that wait whatever the body keeps sending.
                if chunk_consumed_line && !chunk_yielded.get() && !failed_without_cause {
                    yield LlmEvent::WireLiveness;
                }
            }
        })
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl LlmClient for OpenAiClient {
    fn counts_model_requests(&self, _request: &PreparedLlmRequest) -> bool {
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
            &self.responses_endpoint(),
            self.wire_model_for(logical_model),
        )
    }

    /// The Responses API on the backend of this client's wire. No account
    /// list and no operator levels are this client's to state; the GitHub
    /// Copilot routed client adds the account's statement for its route.
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        Some(meerkat_core::ReasoningRouteObservation {
            backend: meerkat_core::ReasoningBackend::OpenAi(self.backend_wire.backend_kind()),
            api: meerkat_core::ModelApi::Responses,
            account: meerkat_core::AccountLevelStatement::NotApplicable,
            operator_levels: None,
        })
    }

    /// Project for this client's service and freeze the decision into
    /// the projection's replay witness, so the request prepared from it is
    /// lowered, measured and sent under that one decision.
    fn project_replay_request(
        &self,
        messages: &[Message],
    ) -> Result<meerkat_llm_core::LlmReplayProjection, LlmError> {
        let continuity = self.continuity_target();
        let projected = self.project_replay_messages_for(messages, &continuity)?;
        let decision = OpenAiReplayDecision::freeze(&continuity, messages, &projected);
        Ok(meerkat_llm_core::LlmReplayProjection::new(projected)
            .with_replay_witness(decision.witness()))
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        self.project_replay_messages_for(messages, &self.continuity_target())
    }

    fn request_pressure(
        &self,
        request: &LlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.request_pressure_for(request, &self.continuity_target())
    }

    fn prepared_request_pressure(
        &self,
        request: &PreparedLlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.request_pressure_for(request.request(), &self.decided_continuity(Some(request)))
    }

    fn authored_cache_breakpoints(
        &self,
        request: &LlmRequest,
        canonical_messages: &[Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        self.authored_cache_breakpoints_for(request, canonical_messages, &self.continuity_target())
    }

    fn prepared_cache_breakpoints(
        &self,
        request: &PreparedLlmRequest,
        canonical_messages: &[Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        self.authored_cache_breakpoints_for(
            request.request(),
            canonical_messages,
            &self.decided_continuity(Some(request)),
        )
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.stream_request(request, None)
    }

    fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
        self.stream_request(request.request(), Some(request))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }

    fn compile_schema(&self, output_schema: &OutputSchema) -> Result<CompiledSchema, SchemaError> {
        let mut schema = output_schema.schema.as_value().clone();
        // OpenAI `strict` controls constrained decoding behavior for structured
        // output. `compat` is only used for provider-lowering policies where
        // warnings/errors may be emitted (e.g. Gemini keyword compatibility).
        if output_schema.strict {
            ensure_additional_properties_false(&mut schema);
        }

        Ok(CompiledSchema {
            schema,
            warnings: Vec::new(),
        })
    }
}

impl OpenAiClient {
    // Splitting the envelope buffers fields following the input, including
    // tools. Use the first long field to avoid this work on short exchanges
    // and on short escaped strings. The encoder still checks every
    // field independently.
    fn has_long_compact_input(body: &Value) -> bool {
        let Some(items) = body.get("input").and_then(Value::as_array) else {
            return false;
        };
        let mut long_part = None;
        for field in items
            .iter()
            .filter_map(Value::as_object)
            .flat_map(|fields| fields.values())
        {
            match field {
                // Keep the first long item field decisive. Otherwise a
                // short escaped part could preempt a long plain item.
                Value::String(text) if text.len() >= 1024 => {
                    return Self::use_word_scan(text) || Self::plain_input_line(text).is_some();
                }
                // Mixed media and cache breakpoints put the payload in
                // the fields of content or output parts.
                Value::Array(parts) if long_part.is_none() => {
                    long_part = parts
                        .iter()
                        .filter_map(Value::as_object)
                        .flat_map(|part| part.values())
                        .filter_map(Value::as_str)
                        .find(|text| text.len() >= 1024);
                }
                _ => {}
            }
        }
        long_part
            .is_some_and(|text| Self::use_word_scan(text) || Self::plain_input_line(text).is_some())
    }

    // A tool may end a long line with LF or CRLF. Copy its body only
    // after checking every byte and encode the line ending separately.
    // Other escapes need the full string writer.
    fn plain_input_line(text: &str) -> Option<(&str, &'static [u8])> {
        let (line, ending): (_, &[u8]) = if let Some(line) = text.strip_suffix("\r\n") {
            (line, br"\r\n")
        } else if let Some(line) = text.strip_suffix('\n') {
            (line, br"\n")
        } else {
            (text, b"")
        };
        (!Self::needs_escape(line)).then_some((line, ending))
    }

    // Test chunks together so a clean string needs no per-byte escape
    // table lookup, and stop at the first dirty chunk.
    fn needs_escape(text: &str) -> bool {
        let check = |chunk: &[u8]| {
            chunk.iter().fold(0_u8, |found, &byte| {
                found | u8::from(matches!(byte, 0..=0x1f | b'"' | b'\\'))
            }) != 0
        };
        // Check for a trailing newline before scanning the whole message.
        let mut chunks = text.as_bytes().chunks(128);
        chunks.next_back().is_some_and(check) || chunks.any(check)
    }

    // The word scan pays off on large source files and logs, but not
    // on a stream of control bytes. Sampling only selects a writer.
    // Also check for runs of controls after a plain header. Those
    // expand to six bytes each, unlike tabs, newlines and quotes.
    // Both writers still inspect the entire string.
    fn use_word_scan(text: &str) -> bool {
        let data = text.as_bytes();
        let long_controls =
            |sample: &[u8]| sample.iter().all(|&b| matches!(b, 0..=7 | 11 | 14..=31));
        data.len() >= 4096
            && !long_controls(&data[data.len() / 2..][..64])
            && !long_controls(&data[data.len() - 64..])
            && text.as_bytes()[..64]
                .iter()
                .filter(|&&b| matches!(b, 0..=0x1f | b'"' | b'\\'))
                .count()
                <= 16
    }

    // Mark the high bit of each byte needing a JSON escape. Clearing
    // the high bits before adding keeps the eight lanes independent:
    // 127 + 127 still fits in one byte. Adding 96 sets the high bit
    // for printable ASCII, and adding 127 to an XOR sets it for a
    // mismatch. All non-ASCII bytes in a Rust string pass through.
    fn escape_mask(chunk: &[u8; 8]) -> u64 {
        const HIGH: u64 = u64::from_le_bytes([0x80; 8]);
        let word = u64::from_le_bytes(*chunk);
        let low = word & !HIGH;
        let printable = low + u64::from_le_bytes([0x60; 8]);
        let unquoted = (low ^ u64::from_le_bytes([b'"'; 8])) + !HIGH;
        let unescaped = (low ^ u64::from_le_bytes([b'\\'; 8])) + !HIGH;
        !(word | (printable & unquoted & unescaped)) & HIGH
    }

    // Copy runs between escapes. Only ASCII bytes split the text.
    fn write_escaped_string(bytes: &mut Vec<u8>, text: &str) {
        let data = text.as_bytes();
        bytes.push(b'"');
        let mut start = 0;
        let (chunks, tail) = data.as_chunks::<8>();
        for (block, chunk) in chunks.iter().enumerate() {
            let mut mask = Self::escape_mask(chunk);
            while mask != 0 {
                let i = block * 8 + mask.trailing_zeros() as usize / 8;
                if i > start {
                    bytes.extend_from_slice(&data[start..i]);
                }
                Self::write_escape(bytes, data[i]);
                start = i + 1;
                mask &= mask - 1;
            }
        }
        for i in (data.len() - tail.len())..data.len() {
            if matches!(data[i], 0..=0x1f | b'"' | b'\\') {
                bytes.extend_from_slice(&data[start..i]);
                Self::write_escape(bytes, data[i]);
                start = i + 1;
            }
        }
        bytes.extend_from_slice(&data[start..]);
        bytes.push(b'"');
    }

    #[inline]
    fn write_escape(bytes: &mut Vec<u8>, byte: u8) {
        const SHORT: [u8; 256] = {
            let mut table = [0u8; 256];
            table[b'"' as usize] = b'"';
            table[b'\\' as usize] = b'\\';
            table[b'\n' as usize] = b'n';
            table[b'\r' as usize] = b'r';
            table[b'\t' as usize] = b't';
            table[8] = b'b';
            table[12] = b'f';
            table
        };
        let escaped = SHORT[usize::from(byte)];
        if escaped == 0 {
            let hex = b"0123456789abcdef";
            bytes.extend_from_slice(&[
                b'\\',
                b'u',
                b'0',
                b'0',
                hex[usize::from(byte >> 4)],
                hex[usize::from(byte & 15)],
            ]);
        } else {
            bytes.extend_from_slice(&[b'\\', escaped]);
        }
    }

    /// Encode the request exactly as compact serde_json does.
    fn encode_responses_body(body: &Value) -> Result<Vec<u8>, serde_json::Error> {
        let Some(items) = body.get("input").and_then(Value::as_array) else {
            return serde_json::to_vec(body);
        };
        let (mut bytes, tail) = Self::input_envelope(body)?;
        Self::write_input_items(&mut bytes, items, true)?;
        bytes.extend_from_slice(&tail);
        Ok(bytes)
    }

    // Input items can contain arrays of parts. Only descend once and leave
    // nested metadata (annotations, cache markers, etc.) to serde_json.
    fn write_input_items(
        bytes: &mut Vec<u8>,
        items: &[Value],
        allow_parts: bool,
    ) -> Result<(), serde_json::Error> {
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                bytes.push(b',');
            }
            let Some(fields) = item.as_object() else {
                serde_json::to_writer(&mut *bytes, item)?;
                continue;
            };
            Self::write_input_fields(
                bytes,
                fields.iter().map(|(key, value)| (key.as_str(), value)),
                allow_parts,
            )?;
        }
        Ok(())
    }

    fn write_input_fields<'a>(
        bytes: &mut Vec<u8>,
        fields: impl Iterator<Item = (&'a str, &'a Value)>,
        allow_parts: bool,
    ) -> Result<(), serde_json::Error> {
        bytes.push(b'{');
        for (index, (key, value)) in fields.enumerate() {
            if index > 0 {
                bytes.push(b',');
            }
            serde_json::to_writer(&mut *bytes, key)?;
            bytes.push(b':');
            if let Value::String(text) = value
                && text.len() >= 256
                && let Some((line, ending)) = Self::plain_input_line(text)
            {
                bytes.push(b'"');
                bytes.extend_from_slice(line.as_bytes());
                bytes.extend_from_slice(ending);
                bytes.push(b'"');
            } else if let Value::String(text) = value
                && Self::use_word_scan(text)
            {
                Self::write_escaped_string(bytes, text);
            } else if allow_parts && let Value::Array(parts) = value {
                bytes.push(b'[');
                Self::write_input_items(bytes, parts, false)?;
                bytes.push(b']');
            } else {
                serde_json::to_writer(&mut *bytes, value)?;
            }
        }
        bytes.push(b'}');
        Ok(())
    }

    fn request_encoding_error(error: serde_json::Error) -> LlmError {
        LlmError::InvalidRequest {
            message: format!("failed to serialize OpenAI request body: {error}"),
        }
    }

    /// The pressure of `body`, the lowering of `projected_request`; with a
    /// continuation, of the larger of it and the full replay it may fall
    /// back to.
    fn request_pressure_of(
        &self,
        projected_request: &LlmRequest,
        body: Value,
        has_continuation: bool,
        continuity: &meerkat_core::OpenAiContinuityTarget,
        mut encoded_input: Vec<u8>,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        let mut encoded_body = if !encoded_input.is_empty() {
            let (head, tail) = Self::input_envelope(&body).map_err(Self::request_encoding_error)?;
            // Keep the sizing buffer even for a large image or tool result.
            encoded_input.reserve_exact(head.len() + tail.len());
            encoded_input.splice(..0, head);
            encoded_input.extend_from_slice(&tail);
            Ok(encoded_input)
        } else if Self::has_long_compact_input(&body) {
            Self::encode_responses_body(&body)
        } else {
            serde_json::to_vec(&body)
        }
        .map_err(Self::request_encoding_error)?;
        // A rejected continuation is retried as a full replay. The pressure
        // witness must cover the largest body this one invocation may send.
        if has_continuation {
            let fallback_body = self.lower_request_body(projected_request, Some(continuity))?;
            let fallback_encoded = if fallback_body
                .get("input")
                .and_then(Value::as_array)
                .is_some_and(|items| items.len() >= 4)
            {
                Self::encode_responses_body(&fallback_body)
            } else {
                serde_json::to_vec(&fallback_body)
            }
            .map_err(|error| LlmError::InvalidRequest {
                message: format!("failed to serialize OpenAI fallback request body: {error}"),
            })?;
            if fallback_encoded.len() > encoded_body.len() {
                encoded_body = fallback_encoded;
            }
        }
        Ok(Some(
            meerkat_core::ProviderRequestPressure::new(
                encoded_body.len() as u64,
                meerkat_models::approximate_request_byte_cap(self.provider()),
            )
            .with_lowered_request_provenance(
                meerkat_core::LoweredRequestProvenance::from_body(
                    Provider::OpenAI,
                    meerkat_core::LoweredRequestEncoding::OpenAiResponsesJson,
                    &encoded_body,
                ),
            ),
        ))
    }

    fn request_pressure_for(
        &self,
        request: &LlmRequest,
        continuity: &meerkat_core::OpenAiContinuityTarget,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        let projected_request = self.responses_replay_request(request, continuity)?;
        // Amortize the incremental encoder setup over a longer history.
        // A continuation always uses the ordinary suffix and fallback path.
        let mut encoded_input = Vec::new();
        let sizing = (projected_request.messages.len() >= 16).then_some(&mut encoded_input);
        let (body, continuation_plan) =
            self.build_request_body_with_continuation_for(&projected_request, continuity, sizing)?;
        self.request_pressure_of(
            &projected_request,
            body,
            continuation_plan.is_some(),
            continuity,
            encoded_input,
        )
    }

    fn authored_cache_breakpoints_for(
        &self,
        request: &LlmRequest,
        canonical_messages: &[Message],
        continuity: &meerkat_core::OpenAiContinuityTarget,
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        let Some(tag) = self.wire_openai_tag(request) else {
            return Ok(Vec::new());
        };
        let explicit = tag.prompt_cache_enabled != Some(false)
            && tag.prompt_cache_options.is_some_and(|options| {
                options.mode
                    == Some(
                        meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode::Explicit,
                    )
            });
        if !explicit || request.messages.len() != canonical_messages.len() {
            return Ok(Vec::new());
        }
        // A previous_response_id request lowers only a replay suffix and may
        // fall back to full replay after provider rejection. It has no single
        // authored rendered prefix, so cache inheritance is unavailable.
        if self.continuation_plan(request, continuity).is_some() {
            return Ok(Vec::new());
        }

        // Use the boundaries from the validated full replay itself. Rebuilding
        // the input just to locate its markers would repeat the entire replay.
        let LoweredResponsesRequest {
            body,
            system_mode,
            boundaries,
        } = self.lower_request_body_as(
            request,
            Some(continuity),
            ResponsesCallIdMode::FullReplay,
            None,
        )?;
        let (encoded_body, offsets) =
            Self::encode_cache_body(&body).map_err(|error| LlmError::InvalidRequest {
                message: format!("failed to serialize OpenAI cache evidence body: {error}"),
            })?;
        // Every authored breakpoint is `{"mode": "explicit"}` without its own
        // `ttl`, so it takes the request-level `prompt_cache_options.ttl`.
        let ttl = {
            use meerkat_core::ProviderCacheTtl;
            use meerkat_core::model_profile::capabilities::OpenAiPromptCacheTtl;
            match tag.prompt_cache_options.and_then(|options| options.ttl) {
                Some(OpenAiPromptCacheTtl::ThirtyMinutes) => ProviderCacheTtl::ThirtyMinutes,
                Some(OpenAiPromptCacheTtl::TwelveHours) => ProviderCacheTtl::TwelveHours,
                None if matches!(
                    tag.prompt_cache_retention,
                    Some(OpenAiPromptCacheRetention::TwentyFourHours)
                ) =>
                {
                    ProviderCacheTtl::TwentyFourHours
                }
                None => ProviderCacheTtl::ProviderDefault,
            }
        };
        if boundaries.is_empty() {
            return Ok(Vec::new());
        }
        let invalid_prefix = |error| LlmError::InvalidRequest {
            message: format!("failed to serialize OpenAI rendered cache prefix: {error}"),
        };
        let (mut head, suffix) =
            Self::cache_prefix_envelope(body, system_mode).map_err(invalid_prefix)?;
        let mut claims = meerkat_core::provider_evidence::ProviderCacheBreakpointClaims::new(
            Provider::OpenAI,
            &request.model,
            canonical_messages,
            meerkat_core::LoweredRequestEncoding::OpenAiResponsesJson,
            &encoded_body,
        );
        let mut previous = offsets[0];
        boundaries
            .into_iter()
            .map(|(boundary, input_item_count)| {
                let end = offsets
                    .get(input_item_count)
                    .copied()
                    .filter(|end| previous <= *end)
                    .ok_or_else(|| LlmError::InvalidRequest {
                        message: "OpenAI cache breakpoint did not map to lowered input items"
                            .to_string(),
                    })?;
                let chunk = &encoded_body[previous..end];
                previous = end;
                // Only the first claim needs the cache envelope's opening fields.
                let additional = if head.is_empty() {
                    chunk
                } else {
                    head.extend_from_slice(chunk);
                    &head
                };
                let claim = claims
                    .claim(boundary, ttl, additional, &suffix)
                    .map_err(|error| LlmError::InvalidRequest {
                        message: format!("invalid OpenAI cache-breakpoint evidence: {error}"),
                    })?;
                head.clear();
                Ok(claim)
            })
            .collect()
    }

    /// Serialize the fixed fields on either side of the growing input array.
    /// Use the JSON map's iteration order, including with `preserve_order`,
    /// so each completed prefix matches serializing the whole object.
    fn cache_prefix_envelope(
        mut body: Value,
        system_mode: SystemMessageMode,
    ) -> Result<(Vec<u8>, Vec<u8>), serde_json::Error> {
        let mut fields = serde_json::json!({
            "renderer_mode": match system_mode {
                SystemMessageMode::IncludeInInput => "responses_full_replay_input_system_v1",
                SystemMessageMode::ExtractToInstructions => "responses_full_replay_instructions_v1",
            },
            "model": body.get("model"),
            "instructions": body.get("instructions"),
            "tools": null,
            "tool_choice": body.get("tool_choice"),
            "parallel_tool_calls": body.get("parallel_tool_calls"),
            "prompt_cache_key": body.get("prompt_cache_key"),
            "prompt_cache_retention": body.get("prompt_cache_retention"),
            "prompt_cache_options": body.get("prompt_cache_options"),
            "input": [],
        });
        // The full body has already been encoded. Move the tools into their
        // original slot without rebuilding every schema through json!.
        if let Some(tools) = body.get_mut("tools") {
            fields["tools"] = tools.take();
        }
        Self::input_envelope(&fields)
    }

    /// Encode the complete lowered body for provenance. The rendered cache
    /// prefix has different surrounding fields, but the same input items.
    /// Offset n is just after n items, before the next comma or closing ']'.
    fn encode_cache_body(body: &Value) -> Result<(Vec<u8>, Vec<usize>), serde_json::Error> {
        let items = body.get("input").and_then(Value::as_array).ok_or_else(|| {
            <serde_json::Error as serde::ser::Error>::custom("expected cache input array")
        })?;
        let (mut bytes, tail) = Self::input_envelope(body)?;
        let fast = Self::has_long_compact_input(body);
        let mut offsets = Vec::with_capacity(items.len() + 1);
        offsets.push(bytes.len());
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                bytes.push(b',');
            }
            if fast {
                Self::write_input_items(&mut bytes, std::slice::from_ref(item), true)?;
            } else {
                serde_json::to_writer(&mut bytes, item)?;
            }
            offsets.push(bytes.len());
        }
        bytes.extend_from_slice(&tail);
        Ok((bytes, offsets))
    }

    // Follow the same two levels as write_input_items. Read the lengths
    // of the strings without scanning their contents.
    fn input_text_bytes(items: &[Value], allow_parts: bool) -> usize {
        let mut bytes = 0;
        for value in items
            .iter()
            .filter_map(Value::as_object)
            .flat_map(|item| item.values())
        {
            match value {
                Value::String(text) => bytes += text.len(),
                Value::Array(parts) if allow_parts => bytes += Self::input_text_bytes(parts, false),
                _ => {}
            }
        }
        bytes
    }

    fn input_envelope(fields: &Value) -> Result<(Vec<u8>, Vec<u8>), serde_json::Error> {
        let mut head = vec![b'{'];
        let mut tail = vec![b']'];
        let mut out = &mut head;
        let fields = fields.as_object().ok_or_else(|| {
            <serde_json::Error as serde::ser::Error>::custom("expected cache prefix object")
        })?;
        for (index, (key, value)) in fields.iter().enumerate() {
            if index > 0 {
                out.push(b',');
            }
            serde_json::to_writer(&mut *out, key)?;
            out.push(b':');
            if key == "input" {
                out.push(b'[');
                out = &mut tail;
            } else {
                serde_json::to_writer(&mut *out, value)?;
            }
        }
        tail.push(b'}');
        if let Some(items) = fields.get("input").and_then(Value::as_array) {
            let text_bytes = Self::input_text_bytes(items, true);
            if text_bytes >= 4096 {
                // Allow for common escapes and enclosing item fields. This
                // is a hint only. Longer encodings grow in the usual way.
                let hint = text_bytes + text_bytes / 4 + items.len() * 64 + tail.len();
                let _ = head.try_reserve_exact(hint);
            }
        }
        Ok((head, tail))
    }
}

/// SSE event from OpenAI Responses API streaming
#[derive(Debug, Deserialize)]
struct ResponsesStreamEvent<Response = Value> {
    /// Event type (e.g., "response.output_text.delta", "response.done")
    #[serde(rename = "type")]
    event_type: String,
    /// Text delta for streaming events
    delta: Option<String>,
    /// The full refusal text of `response.refusal.done`, as raw evidence: a
    /// value that is not a string reads as no text.
    refusal: Option<Value>,
    /// Call ID for function call events
    call_id: Option<String>,
    /// Function name for function call events
    name: Option<String>,
    /// Complete arguments for function_call_arguments.done
    arguments: Option<String>,
    /// Item object for reasoning/function done events
    item: Option<Value>,
    /// Full response object for response.done and response.completed
    response: Option<Response>,
    /// Error object for streaming error events
    error: Option<Value>,
    /// Official Responses `error` events carry these at the top level;
    /// compatible endpoints may wrap them in `error` instead.
    code: Option<String>,
    message: Option<String>,
    /// Output item ID for built-in tool streaming events.
    item_id: Option<String>,
    /// Output index for built-in tool streaming events.
    output_index: Option<u64>,
    /// Sequence number for built-in tool streaming events.
    sequence_number: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ResponsesOutputIndex(u64);

fn map_responses_stream_error(error_code: &str, error_message: &str) -> LlmError {
    match error_code {
        "misalignment_policy_violation" => LlmError::PolicyStop {
            code: error_code.to_owned(),
            message: error_message.to_owned(),
        },
        "rate_limit_exceeded" => LlmError::RateLimited {
            retry_after_ms: None,
        },
        // Exhausted quota, credit, or spend limit shares the 429 family but
        // no retry clears it; see `LlmError::QuotaExhausted`.
        code if LlmError::code_signals_quota_exhausted(code) => LlmError::QuotaExhausted {
            message: format!("{error_code}: {error_message}"),
        },
        "server_error" => LlmError::ServerError {
            status: 500,
            message: error_message.to_string(),
        },
        "server_is_overloaded" => LlmError::ServerOverloaded,
        "context_length_exceeded" | "context_window_exceeded" => LlmError::ContextLengthExceeded {
            max: 0,
            requested: 1,
        },
        // A refused request: over HTTP a 400, in a stream one of these codes
        // (`invalid_request_error` is also the `type` of such an error
        // object). The message is classified as the body of that 400 is, so
        // a message that names another terminal class (a context overflow,
        // an oversized request, exhausted quota) keeps it; otherwise the
        // error is the invalid request, with the code in front of the
        // service's message, and the turn fails once instead of being sent
        // again. `invalid_request_body` is a general code, used for more
        // than one request fault: the message says which fault.
        "invalid_request_error"
        | "invalid_request_body"
        | "invalid_encrypted_content"
        | "invalid_prompt"
        | "invalid_value"
        | "invalid_argument"
        | "unsupported_value"
        | "unsupported_parameter" => refused_request_error(error_code, error_message),
        // One code, one class, whatever carries it: over HTTP this code is a
        // 404 (`LlmError::from_http_status`), and the realtime adapter maps
        // it the same way. Built here, not through the HTTP classifier: the
        // message is text, never an error body to parse.
        "model_not_found" => LlmError::ModelNotFound {
            model: error_message.to_string(),
        },
        _ => LlmError::Unknown {
            message: format!("{error_code}: {error_message}"),
        },
    }
}

/// A refused request named by `error_code`, classified as the body of an
/// HTTP 400 with `error_message` is: the invalid request with the code in
/// front of the message, or the class the message itself names (a context
/// overflow, an oversized request, exhausted quota). The message is text:
/// one that is itself a JSON object naming a policy violation selects no
/// policy stop, which only a structured code establishes.
fn refused_request_error(error_code: &str, error_message: &str) -> LlmError {
    match LlmError::from_http_status(400, error_message.to_string(), None) {
        LlmError::InvalidRequest { .. } | LlmError::PolicyStop { .. } => LlmError::InvalidRequest {
            message: format!("{error_code}: {error_message}"),
        },
        other => other,
    }
}

/// How many frames that are not the cause the client reads after a
/// `response.failed` without an error object before it stops waiting for
/// one. A count, not a timer: it ends the wait on a body that keeps sending
/// data frames without waiting for the stream-inactivity window, and where
/// no window is configured. Comment lines are not frames and are not
/// counted: a body that stays open and sends only those is ended by the
/// stream-inactivity window (no liveness is reported while waiting), and
/// where no window is configured this bound does not end it.
const MAX_FRAMES_AWAITING_CAUSE: usize = 16;

/// The cause a Responses stream event gives for a failed response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ResponsesStreamCause<'a> {
    code: Option<&'a str>,
    /// The `type` of the error object.
    error_type: Option<&'a str>,
    message: Option<&'a str>,
}

impl<'a> ResponsesStreamCause<'a> {
    /// The code that classifies this cause: its `code`, or, when it names
    /// none, its `type` where the type names a class by itself (the
    /// request-refusal type and the exhausted-quota codes). Any other type
    /// decides nothing, and the event keeps its default class: a type alone
    /// never establishes a policy stop, a rate limit or a server error.
    fn classifying_code(&self) -> Option<&'a str> {
        self.code.or_else(|| {
            self.error_type.filter(|error_type| {
                *error_type == "invalid_request_error"
                    || LlmError::code_signals_quota_exhausted(error_type)
            })
        })
    }

    /// The typed error of this cause for `error_code` (its classifying
    /// code, or the event's default) and `error_message`. A code this
    /// client does not know, on an error object whose type is the
    /// request-refusal type, is classified by that type, as the status
    /// classifies the same refusal over HTTP 400; the message keeps the
    /// code. With any other type an unknown code stays the unknown class.
    fn error(&self, error_code: &str, error_message: &str) -> LlmError {
        match map_responses_stream_error(error_code, error_message) {
            LlmError::Unknown { .. }
                if self.code.is_some() && self.error_type == Some("invalid_request_error") =>
            {
                refused_request_error(error_code, error_message)
            }
            error => error,
        }
    }
}

/// The cause `event` gives for a failed response, read from every place a
/// stream event can carry it, into one shape: the error object of the
/// event's response (`response.failed`; `error`, else
/// `status_details.error`), the event's own `error` object (the nested form
/// of an `error` event), or `code` and `message` at the top level of the
/// event (the flat form). An error given as a plain string is the message.
/// `None` when the event names no code, no type and no message: a
/// `response.failed` whose `error` is null or an empty object.
fn responses_stream_cause(event: &ResponsesStreamEvent) -> Option<ResponsesStreamCause<'_>> {
    fn non_empty(value: &Value) -> Option<&str> {
        value.as_str().filter(|text| !text.is_empty())
    }
    let response_error = event.response.as_ref().and_then(responses_error_object);
    let object = response_error
        .filter(|error| error.is_object())
        .or_else(|| event.error.as_ref().filter(|error| error.is_object()));
    let field = |name: &str| object.and_then(|error| error.get(name)).and_then(non_empty);
    // The message a response states under `status_details` when its error
    // object has none, and an error that is a plain string.
    let details_message = event
        .response
        .as_ref()
        .and_then(|response| response.get("status_details"))
        .and_then(|details| details.get("error"))
        .and_then(|error| error.get("message"))
        .and_then(non_empty);
    let string_error = response_error
        .and_then(non_empty)
        .or_else(|| event.error.as_ref().and_then(non_empty));
    let flat_code = event.code.as_deref().filter(|code| !code.is_empty());
    let flat_message = event
        .message
        .as_deref()
        .filter(|message| !message.is_empty());
    let cause = ResponsesStreamCause {
        code: field("code").or(flat_code),
        error_type: field("type"),
        message: field("message")
            .or(details_message)
            .or(string_error)
            .or(flat_message),
    };
    (cause != ResponsesStreamCause::default()).then_some(cause)
}

/// How a response ends whose `response.failed` named no cause and whose
/// wait for one ended without it: the stream ended, a frame could not be
/// read, or `MAX_FRAMES_AWAITING_CAUSE` other frames followed. Retryable,
/// as a failure without a cause was before: nothing says the request itself
/// was refused.
fn response_failed_without_cause() -> LlmError {
    LlmError::ServerError {
        status: 500,
        message: "response failed with no cause: `response.failed` carried no error and no \
                  cause followed it"
            .to_string(),
    }
}

fn responses_error_object(response: &Value) -> Option<&Value> {
    response
        .get("error")
        .filter(|error| !error.is_null())
        .or_else(|| {
            response
                .get("status_details")
                .and_then(|details| details.get("error"))
        })
}

fn validate_responses_terminal_status(event_type: &str, response: &Value) -> Result<(), LlmError> {
    if let Some(error) = responses_error_object(response)
        && error.get("code").and_then(Value::as_str) == Some("misalignment_policy_violation")
    {
        return Err(map_responses_stream_error(
            "misalignment_policy_violation",
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("provider policy stop"),
        ));
    }
    let status = response.get("status").and_then(Value::as_str);
    let status_is_valid_for_event = match event_type {
        "response.completed" => status == Some("completed"),
        "response.incomplete" => status == Some("incomplete"),
        // Retained for compatible Responses endpoints that emit the
        // Realtime-style terminal event used by existing integrations.
        "response.done" => matches!(status, Some("completed" | "incomplete" | "cancelled")),
        _ => false,
    };
    if !status_is_valid_for_event {
        return Err(LlmError::StreamParseError {
            message: format!(
                "OpenAI {event_type} carried incompatible status {}",
                status.unwrap_or("<missing>")
            ),
        });
    }
    Ok(())
}

/// The terminal outcome of a Responses API response.
///
/// A refusal (a `refusal` output part, or one the model streamed) wins over
/// every other stop, as an Anthropic refusal does: the response is refused
/// whole, text and tool calls beside it included, and nothing of it is
/// committed. Its text travels as the stop's provider detail, never as
/// answer text. A `content_filter` incomplete reason carries its raw reason.
fn responses_terminal_outcome(
    event_type: &str,
    response: &Value,
    streamed_refusal: &str,
) -> LlmDoneOutcome {
    if let Err(error) = validate_responses_terminal_status(event_type, response) {
        return LlmDoneOutcome::Error { error };
    }

    let refusal = responses_refusal_text(response)
        .or_else(|| (!streamed_refusal.is_empty()).then(|| streamed_refusal.to_string()));
    if let Some(refusal) = refusal {
        return LlmDoneOutcome::success_with_detail(
            StopReason::Refusal,
            ProviderStopDetail::openai("refusal", Some(refusal)),
        );
    }

    let status = response.get("status").and_then(Value::as_str);

    let stop_reason = match status {
        Some("completed") => {
            let has_tool_calls = response
                .get("output")
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    items.iter().any(|item| {
                        item.get("type").and_then(Value::as_str) == Some("function_call")
                    })
                });
            if has_tool_calls {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            }
        }
        Some("incomplete") => {
            let reason = response
                .get("incomplete_details")
                .and_then(|details| details.get("reason"))
                .and_then(Value::as_str);
            match reason {
                // Accept the documented/generated-schema spellings used by
                // OpenAI and compatible Responses endpoints.
                Some("max_tokens" | "max_output_tokens") => StopReason::MaxTokens,
                Some(reason @ "content_filter") => {
                    return LlmDoneOutcome::success_with_detail(
                        StopReason::ContentFilter,
                        ProviderStopDetail::openai(reason, None),
                    );
                }
                Some(reason) => {
                    return LlmDoneOutcome::Error {
                        error: LlmError::IncompleteResponse {
                            message: format!(
                                "OpenAI response was incomplete for unsupported reason '{reason}'"
                            ),
                        },
                    };
                }
                None => {
                    return LlmDoneOutcome::Error {
                        error: LlmError::IncompleteResponse {
                            message: "OpenAI response was incomplete without a reason".to_string(),
                        },
                    };
                }
            }
        }
        Some("cancelled") => StopReason::Cancelled,
        other => {
            return LlmDoneOutcome::Error {
                error: LlmError::StreamParseError {
                    message: format!(
                        "OpenAI {event_type} carried unsupported terminal status {}",
                        other.unwrap_or("<missing>")
                    ),
                },
            };
        }
    };

    LlmDoneOutcome::success(stop_reason)
}

/// The refusal text of a Responses output: every `refusal` part of its
/// assistant messages, joined. `None` when the output holds no refusal.
fn responses_refusal_text(response: &Value) -> Option<String> {
    let parts: Vec<&str> = response
        .get("output")
        .and_then(Value::as_array)?
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
        .filter_map(|item| item.get("content").and_then(Value::as_array))
        .flatten()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("refusal"))
        .filter_map(|part| part.get("refusal").and_then(Value::as_str))
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn missing_terminal_response_outcome(event_type: &str) -> LlmDoneOutcome {
    LlmDoneOutcome::Error {
        error: LlmError::StreamParseError {
            message: format!("OpenAI {event_type} event missing response object"),
        },
    }
}

fn responses_token_usage(usage: &Value) -> meerkat_core::ModelRequestTokenUsage {
    let mut report = meerkat_core::ModelRequestTokenUsage::new(
        usage.get("input_tokens").and_then(Value::as_u64),
        usage.get("output_tokens").and_then(Value::as_u64),
    );
    report.total_tokens = usage.get("total_tokens").and_then(Value::as_u64);
    let input_details = usage
        .get("input_tokens_details")
        .or_else(|| usage.get("prompt_tokens_details"));
    report.cache_read_tokens = input_details
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64);
    report.cache_creation_tokens = input_details
        .and_then(|d| d.get("cache_write_tokens"))
        .and_then(Value::as_u64);
    report.reasoning_tokens = usage
        .get("output_tokens_details")
        .or_else(|| usage.get("completion_tokens_details"))
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(Value::as_u64);
    report
}

fn apply_responses_usage(
    target: &mut Usage,
    report: meerkat_core::ModelRequestTokenUsage,
    model: &str,
) {
    target.input_tokens = report.input_tokens.unwrap_or(0);
    target.output_tokens = report.output_tokens.unwrap_or(0);
    target.cache_read_tokens = report.cache_read_tokens.or(target.cache_read_tokens);
    target.cache_creation_tokens = report
        .cache_creation_tokens
        .or(target.cache_creation_tokens);
    target.reasoning_tokens = report.reasoning_tokens.or(target.reasoning_tokens);
    target.provider_accounting = Some(meerkat_core::ProviderTokenAccounting::openai(
        model,
        target.input_tokens,
    ));
}

#[allow(clippy::unwrap_used, clippy::expect_used)]
fn empty_tool_args_raw_value() -> Box<RawValue> {
    RawValue::from_string("{}".to_string()).expect("static JSON is valid")
}

/// The arguments of a function call in the two forms they are handed on:
/// the text a final block carries, and the JSON value of a streamed call.
///
/// Arguments in which an object uses a key the JSON layer reserves for
/// itself are refused where each form enters
/// (`meerkat_core::ToolArgumentsRefusal`): the value by the stream adapter,
/// the text of a final block by the agent loop. The call is then answered
/// with a tool error and not run. The layer's own token as the first key of
/// an object reaches neither form: the layer refuses to carry such text, so
/// those arguments fail the response here, as arguments that are not JSON.
pub(crate) fn parse_tool_call_arguments(
    arguments: &str,
    call_id: &str,
) -> Result<(Box<RawValue>, Value), LlmError> {
    let raw = RawValue::from_string(arguments.to_string()).map_err(|error| {
        LlmError::StreamParseError {
            message: format!("invalid OpenAI tool call arguments JSON for {call_id}: {error}"),
        }
    })?;
    let value: Value =
        serde_json::from_str(raw.get()).map_err(|error| LlmError::StreamParseError {
            message: format!("invalid OpenAI tool call arguments JSON for {call_id}: {error}"),
        })?;
    if value.is_object() {
        Ok((raw, value))
    } else {
        Err(LlmError::StreamParseError {
            message: format!("OpenAI tool call arguments for {call_id} must be a JSON object"),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::post,
    };
    use meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheOptions;
    use meerkat_core::model_profile::capabilities::{
        OpenAiPromptCacheMode, OpenAiPromptCacheTtl, OpenAiReasoningContext, OpenAiReasoningMode,
        OpenAiTextVerbosity,
    };
    use meerkat_core::{
        AssistantImageId, BlobId, BlobRef, BlockAssistantMessage, MediaType, ProviderImageMetadata,
        RevisedPromptDisposition, ToolResult, UserMessage, VideoData,
    };
    use meerkat_llm_core::{ImageGenerationExecutor, LlmClientAdapter};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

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
    fn durable_in_turn_notice_after_tool_results_builds_a_valid_openai_body() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new("gpt-5.2", durable_in_turn_notice_transcript());
        let body = client.build_request_body(&request).unwrap();
        let input = body["input"].as_array().expect("responses input array");
        let call_index = input
            .iter()
            .position(|item| item["type"] == "function_call")
            .expect("function_call item");
        let output_index = input
            .iter()
            .position(|item| item["type"] == "function_call_output")
            .expect("function_call_output item");
        assert_eq!(input[call_index]["call_id"], "call_1");
        assert_eq!(input[output_index]["call_id"], "call_1");
        assert!(
            output_index > call_index,
            "the tool output follows its call"
        );
        let notice_index = input
            .iter()
            .position(|item| item.to_string().contains("background job finished"))
            .expect("notice item");
        assert!(
            notice_index > output_index,
            "the notice lands after the tool output"
        );
        assert_eq!(input[notice_index]["role"], "user");
        assert!(
            input
                .iter()
                .all(|item| item["role"] != "system" && item["role"] != "developer"),
            "a mid-conversation notice never becomes a system/developer row"
        );
    }

    #[test]
    fn durable_in_turn_user_row_after_tool_results_builds_a_valid_openai_body() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.2",
            durable_in_turn_transcript_with(durable_in_turn_user_row()),
        );
        let body = client.build_request_body(&request).unwrap();
        let input = body["input"].as_array().expect("responses input array");
        let call_index = input
            .iter()
            .position(|item| item["type"] == "function_call")
            .expect("function_call item");
        let output_index = input
            .iter()
            .position(|item| item["type"] == "function_call_output")
            .expect("function_call_output item");
        assert_eq!(input[call_index]["call_id"], "call_1");
        assert_eq!(input[output_index]["call_id"], "call_1");
        assert!(
            output_index > call_index,
            "the tool output follows its call"
        );
        let steer_index = input
            .iter()
            .position(|item| item.to_string().contains("also check the second file"))
            .expect("steer user item");
        assert_eq!(
            steer_index,
            output_index + 1,
            "the steer's User row directly follows the tool output"
        );
        assert_eq!(input[steer_index]["role"], "user");
    }

    fn assistant_image_block() -> AssistantBlock {
        AssistantBlock::Image {
            image_id: AssistantImageId::new(meerkat_core::time_compat::new_uuid_v7()),
            blob_ref: BlobRef {
                blob_id: BlobId::from("openai-image"),
                media_type: "image/png".to_string(),
            },
            media_type: MediaType::new("image/png"),
            width: 128,
            height: 128,
            revised_prompt: RevisedPromptDisposition::NotRequested,
            meta: ProviderImageMetadata::NotEmitted,
        }
    }

    fn build_projected_request_body(client: &OpenAiClient, request: &LlmRequest) -> Value {
        let mut projected = request.clone();
        projected.messages = client
            .project_replay_messages(&request.messages)
            .expect("project replay messages");
        client
            .build_request_body(&projected)
            .expect("build request")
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
        let client = OpenAiClient::new("test-key".to_string());
        for model in ["gpt-5.5", "gpt-5.4"] {
            for later in 1..=2 {
                let messages = detached_completion_transcript(later)?;
                let request = LlmRequest::new(model, client.project_replay_messages(&messages)?);
                let body = client.build_request_body(&request)?;
                let wire = body["input"]
                    .as_array()
                    .ok_or_else(|| format!("{model}: no {} in {body}", "input"))?;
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
    fn text_followup_keeps_unmeasured_voice_provenance_in_provider_request() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.5",
            vec![
                Message::User(UserMessage::text("listen")),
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
            ],
        );
        let body = build_projected_request_body(&client, &request);
        let assistant = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .collect::<Vec<_>>();
        assert_eq!(assistant[0]["content"], "ordinary speech");
        let observed = assistant[1]["content"].as_str().unwrap();
        assert!(observed.contains("voice-only discussion") && observed.contains("UNMEASURED"));
        assert!(observed.contains("Not proof"));
        assert!(body.to_string().contains("follow up on what we discussed"));
    }

    async fn responses_sse(State(payload): State<String>) -> impl IntoResponse {
        ([("content-type", "text/event-stream")], payload)
    }

    #[test]
    fn replay_projection_policy_handles_openai_history_blocks()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = OpenAiClient::new("test-key".to_string());
        let tool_args = RawValue::from_string(r#"{"query":"m"}"#.to_string())?;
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
                        text: "encrypted reasoning".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAi {
                            id: "rs_1".to_string(),
                            encrypted_content: Some("ciphertext".to_string()),
                            phase: Some("reasoning".to_string()),
                            response_id: None,
                        })),
                    },
                    AssistantBlock::Reasoning {
                        text: "foreign reasoning".to_string(),
                        meta: Some(Box::new(ProviderMeta::Anthropic {
                            signature: "signature".to_string(),
                        })),
                    },
                    AssistantBlock::ServerToolContent {
                        id: Some("ws_status".to_string()),
                        kind: ServerToolKind::WebSearch,
                        content: serde_json::json!({
                            "type": "response.web_search_call.searching",
                            "item_id": "ws_status"
                        }),
                        meta: None,
                    },
                    AssistantBlock::ServerToolContent {
                        id: Some("ws_1".to_string()),
                        kind: ServerToolKind::WebSearch,
                        content: serde_json::json!({
                            "type": "web_search_call",
                            "id": "ws_1",
                            "status": "completed"
                        }),
                        meta: None,
                    },
                    AssistantBlock::ServerToolContent {
                        id: None,
                        kind: ServerToolKind::WebSearch,
                        content: serde_json::json!({
                            "type": "message_annotations",
                            "annotations": []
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

        let client = client.having_received(&messages);
        let projected = client.project_replay_messages(&messages)?;

        let Message::User(user) = &projected[0] else {
            panic!("expected user message");
        };
        assert!(
            user.content
                .iter()
                .any(|block| matches!(block, ContentBlock::Image { .. })),
            "OpenAI should retain inline user images"
        );
        assert!(
            user.content.iter().any(|block| matches!(
                block,
                ContentBlock::Text { text } if text == "[video: video/mp4]"
            )),
            "OpenAI should degrade user video to text"
        );

        let Message::BlockAssistant(assistant) = &projected[1] else {
            panic!("expected assistant message");
        };
        assert!(
            assistant
                .blocks
                .iter()
                .any(|block| matches!(block, AssistantBlock::Reasoning { .. })),
            "OpenAI Responses replay projection should keep OpenAI reasoning blocks"
        );
        assert!(!assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::Reasoning { text, .. } if text == "foreign reasoning"
        )));
        assert!(assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::ServerToolContent { content, .. }
                if content.get("type").and_then(Value::as_str) == Some("web_search_call")
        )));
        assert!(!assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::ServerToolContent { content, .. }
                if content.get("type").and_then(Value::as_str)
                    == Some("response.web_search_call.searching")
        )));
        assert!(!assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::ServerToolContent { content, .. }
                if content.get("type").and_then(Value::as_str) == Some("message_annotations")
        )));
        assert!(
            !assistant
                .blocks
                .iter()
                .any(|block| matches!(block, AssistantBlock::Image { .. })),
            "assistant images must be removed from OpenAI replay"
        );
        let body = client.build_request_body(&LlmRequest::new("gpt-5.4", projected.clone()))?;
        let input = body["input"].as_array().expect("input array");
        assert!(input.iter().any(|item| {
            item.get("type").and_then(Value::as_str) == Some("reasoning")
                && item.get("id").and_then(Value::as_str) == Some("rs_1")
                && item.get("encrypted_content").and_then(Value::as_str) == Some("ciphertext")
                && item.get("phase").and_then(Value::as_str) == Some("reasoning")
        }));
        assert!(input.iter().any(|item| {
            item.get("type").and_then(Value::as_str) == Some("web_search_call")
                && item.get("id").and_then(Value::as_str) == Some("ws_1")
        }));
        let reasoning_pos = input
            .iter()
            .position(|item| item.get("type").and_then(Value::as_str) == Some("reasoning"))
            .expect("reasoning item");
        let web_search_pos = input
            .iter()
            .position(|item| item.get("type").and_then(Value::as_str) == Some("web_search_call"))
            .expect("web search item");
        assert!(
            reasoning_pos < web_search_pos,
            "reasoning must replay before dependent hosted-tool item"
        );

        let Message::ToolResults { results, .. } = &projected[2] else {
            panic!("expected tool results");
        };
        assert!(
            results[0].has_images(),
            "OpenAI Responses replay intentionally retains historical inline image tool results"
        );
        assert!(results[0].text_content().contains("[image: image/png]"));
        let tool_output = input
            .iter()
            .find(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
            .expect("function_call_output item");
        let output = tool_output["output"].as_array().expect("output array");
        assert_eq!(output[0]["type"], "input_text");
        assert_eq!(output[0]["text"], "tool text");
        assert_eq!(output[1]["type"], "input_image");
        assert_eq!(output[1]["image_url"], "data:image/png;base64,CCCC");
        assert!(matches!(projected[3], Message::SystemNotice(_)));
        Ok(())
    }

    #[test]
    fn non_vision_openai_replay_lowers_inline_images_to_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = OpenAiClient::new("test-key".to_string()).with_image_input_support(false);
        let messages = vec![Message::User(UserMessage::with_blocks(vec![
            ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: ImageData::Inline {
                    data: "AAAA".to_string(),
                },
            },
        ]))];

        let projected = client.project_replay_messages(&messages)?;
        let Message::User(user) = &projected[0] else {
            return Err("expected projected user message".into());
        };
        assert!(matches!(
            user.content.as_slice(),
            [ContentBlock::Text { .. }]
        ));
        Ok(())
    }

    #[test]
    fn mixed_tool_replay_borrows_only_unchanged_results() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = OpenAiClient::new("test-key".to_string());
        let mut rows = durable_in_turn_transcript_with(durable_in_turn_user_row());
        let Message::BlockAssistant(step) = &mut rows[1] else {
            return Err("expected tool use".into());
        };
        step.blocks.insert(
            0,
            AssistantBlock::Text {
                text: "Looking up.".into(),
                meta: None,
            },
        );
        let request = LlmRequest::new("gpt-5.2", rows);
        let prepared = PreparedLlmRequest::from_projection(
            request.clone(),
            client.project_replay_request(&request.messages)?,
        );
        let continuity = client.decided_continuity(Some(&prepared));
        assert!(matches!(
            client.responses_replay_request(prepared.request(), &continuity)?,
            Cow::Borrowed(_)
        ));
        let mut replacement = request;
        let Message::ToolResults { results, .. } = &mut replacement.messages[2] else {
            return Err("expected tool results".into());
        };
        results[0]
            .host_metadata
            .insert("internal".into(), Value::String("private".into()));
        let replaced = prepared.with_lowered_request(replacement);
        let projected = client.responses_replay_request(replaced.request(), &continuity)?;
        assert!(matches!(projected, Cow::Owned(_)));
        let Message::ToolResults { results, .. } = &projected.messages[2] else {
            return Err("expected projected tool results".into());
        };
        assert!(results[0].host_metadata.is_empty());
        assert_eq!(
            client.prepared_request_pressure(&prepared)?,
            client.prepared_request_pressure(&replaced)?
        );
        Ok(())
    }

    #[test]
    fn plain_responses_replay_validates_the_current_request() -> Result<(), LlmError> {
        let client = OpenAiClient::new("test-key".to_string());
        let continuity = client.continuity_target();
        let request = LlmRequest::new(
            "gpt-5.2",
            vec![
                Message::User(UserMessage::text("Check this.")),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Text {
                        text: "Done.".into(),
                        meta: None,
                    }],
                    StopReason::EndTurn,
                )),
            ],
        );
        let prepared = PreparedLlmRequest::from_projection(
            request.clone(),
            client.project_replay_request(&request.messages)?,
        );
        assert!(matches!(
            client.responses_replay_request(prepared.request(), &continuity)?,
            Cow::Borrowed(_)
        ));
        let changed = prepared.with_lowered_request(request.clone_with_messages(vec![
            Message::tool_results(vec![ToolResult::new("orphan".into(), "bad".into(), false)]),
        ]));
        assert!(matches!(
            client.prepared_request_pressure(&changed),
            Err(LlmError::InvalidRequest { .. })
        ));
        let empty =
            request.clone_with_messages(vec![Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: String::new(),
                    meta: None,
                }],
                StopReason::EndTurn,
            ))]);
        let projected = client.responses_replay_request(&empty, &continuity)?;
        assert!(matches!(projected, Cow::Owned(_)));
        assert!(projected.messages.is_empty());
        Ok(())
    }

    #[test]
    fn replay_projection_rejects_openai_orphan_tool_results() {
        let client = OpenAiClient::new("test-key".to_string());
        let err = client
            .project_replay_messages(&[Message::tool_results(vec![ToolResult::new(
                "tool_1".to_string(),
                "orphaned".to_string(),
                false,
            )])])
            .expect_err("orphan tool results must be rejected");
        assert!(matches!(err, LlmError::InvalidRequest { .. }));
    }

    /// A hosted-tool item whose content was kept as text (a string) is not
    /// sent again, and nothing is left half by it: a step that held only its
    /// reasoning item and that item sends neither, and a step that also has
    /// a message sends its reasoning item and the message.
    #[test]
    fn replay_leaves_out_a_hosted_tool_item_kept_as_text_and_nothing_half()
    -> Result<(), Box<dyn std::error::Error>> {
        let kept_as_text = Value::String(
            r#"{"$serde_json::private::RawValue":"{}","id":"ws_1","note":"private-notes","type":"web_search_call"}"#
                .to_string(),
        );
        let reasoning = || AssistantBlock::Reasoning {
            text: "encrypted reasoning".to_string(),
            meta: Some(Box::new(ProviderMeta::OpenAi {
                id: "rs_1".to_string(),
                encrypted_content: Some("ciphertext".to_string()),
                phase: Some("reasoning".to_string()),
                response_id: None,
            })),
        };
        let kept = || AssistantBlock::ServerToolContent {
            id: Some("ws_1".to_string()),
            kind: ServerToolKind::WebSearch,
            content: kept_as_text.clone(),
            meta: None,
        };

        for (case, blocks, reasoning_sent) in [
            (
                "a step of a reasoning item and the item kept as text",
                vec![reasoning(), kept()],
                false,
            ),
            (
                "the same step with a message after them",
                vec![
                    reasoning(),
                    kept(),
                    AssistantBlock::Text {
                        text: "answer".to_string(),
                        meta: None,
                    },
                ],
                true,
            ),
        ] {
            let messages = vec![
                Message::User(UserMessage::text("search")),
                Message::BlockAssistant(BlockAssistantMessage::new(blocks, StopReason::EndTurn)),
                Message::User(UserMessage::text("and then?")),
            ];
            let client = OpenAiClient::new("test-key".to_string()).having_received(&messages);
            let projected = client.project_replay_messages(&messages)?;
            let body = client.build_request_body(&LlmRequest::new("gpt-5.4", projected))?;
            let input = body["input"].as_array().expect("input array");

            assert!(
                !body.to_string().contains("private-notes"),
                "{case}: nothing of the item kept as text is sent"
            );
            assert!(
                input.iter().all(Value::is_object),
                "{case}: every input item is an object: {input:?}"
            );
            assert!(
                !input
                    .iter()
                    .any(|item| item.get("type").and_then(Value::as_str) == Some("web_search_call")),
                "{case}: no web search item is sent"
            );
            assert_eq!(
                input
                    .iter()
                    .any(|item| item.get("type").and_then(Value::as_str) == Some("reasoning")),
                reasoning_sent,
                "{case}: the reasoning item is sent only with an item of the step after it"
            );
        }
        Ok(())
    }

    #[test]
    fn replay_projection_drops_openai_provider_items_for_chat_completions()
    -> Result<(), Box<dyn std::error::Error>> {
        let messages = vec![Message::BlockAssistant(BlockAssistantMessage::new(
            vec![
                AssistantBlock::Reasoning {
                    text: "private".to_string(),
                    meta: Some(Box::new(ProviderMeta::OpenAi {
                        id: "rs_1".to_string(),
                        encrypted_content: Some("enc".to_string()),
                        phase: Some("reasoning".to_string()),
                        response_id: None,
                    })),
                },
                AssistantBlock::ServerToolContent {
                    id: Some("ws_1".to_string()),
                    kind: ServerToolKind::WebSearch,
                    content: serde_json::json!({
                        "type": "web_search_call",
                        "id": "ws_1",
                        "status": "completed"
                    }),
                    meta: None,
                },
                AssistantBlock::Text {
                    text: "visible".to_string(),
                    meta: None,
                },
            ],
            StopReason::EndTurn,
        ))];

        let projected =
            project_openai_replay_messages(&messages, OpenAiReplayProjectionMode::ChatCompletions)?;

        let Message::BlockAssistant(assistant) = &projected[0] else {
            panic!("expected assistant");
        };
        assert_eq!(assistant.blocks.len(), 1);
        assert!(matches!(
            &assistant.blocks[0],
            AssistantBlock::Text { text, .. } if text == "visible"
        ));
        Ok(())
    }

    #[test]
    fn replay_projection_allows_dropped_image_between_tool_use_and_result()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = OpenAiClient::new("test-key".to_string());
        let tool_args = RawValue::from_string(r#"{"path":"out.png"}"#.to_string())?;
        let messages = vec![
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "tool_1".to_string(),
                    name: "blob_save_file".to_string(),
                    args: tool_args,
                    meta: None,
                }],
                StopReason::ToolUse,
            )),
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![assistant_image_block()],
                StopReason::EndTurn,
            )),
            Message::tool_results(vec![ToolResult::new(
                "tool_1".to_string(),
                r#"{"path":"out.png"}"#.to_string(),
                false,
            )]),
        ];

        let projected = client.project_replay_messages(&messages)?;

        assert_eq!(projected.len(), 2);
        let Message::BlockAssistant(assistant) = &projected[0] else {
            panic!("expected assistant tool use");
        };
        assert!(assistant.blocks.iter().any(|block| {
            matches!(
                block,
                AssistantBlock::ToolUse { name, .. } if name == "blob_save_file"
            )
        }));
        assert!(matches!(projected[1], Message::ToolResults { .. }));
        Ok(())
    }

    #[derive(Clone)]
    struct StreamStubState {
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
    }

    async fn responses_sse_with_body(
        State(state): State<StreamStubState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state.seen.lock().expect("seen mutex").push(body);
        ([("content-type", "text/event-stream")], state.payload)
    }

    #[derive(Clone)]
    struct FallbackStreamStubState {
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
        calls: Arc<Mutex<usize>>,
        unauthorized_fallback_once: bool,
    }

    async fn responses_sse_with_previous_response_fallback(
        State(state): State<FallbackStreamStubState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state.seen.lock().expect("seen mutex").push(body.clone());
        let mut calls = state.calls.lock().expect("calls mutex");
        *calls += 1;
        if *calls == 1 && body.get("previous_response_id").is_some() {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": {
                        "message": "previous_response_id was not found"
                    }
                })),
            )
                .into_response();
        }
        if *calls == 2 && state.unauthorized_fallback_once {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        ([("content-type", "text/event-stream")], state.payload).into_response()
    }

    #[derive(Clone)]
    struct HeaderStreamStubState {
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
        seen_headers: Arc<Mutex<Vec<HeaderMap>>>,
    }

    async fn responses_sse_with_body_and_headers(
        State(state): State<HeaderStreamStubState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state.seen.lock().expect("seen mutex").push(body);
        state
            .seen_headers
            .lock()
            .expect("seen headers mutex")
            .push(headers);
        ([("content-type", "text/event-stream")], state.payload)
    }

    #[derive(Clone)]
    struct ImageStubState {
        response: Value,
        seen: Arc<Mutex<Vec<Value>>>,
        seen_headers: Arc<Mutex<Vec<HeaderMap>>>,
    }

    async fn openai_image_stub(
        State(state): State<ImageStubState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state.seen.lock().expect("seen mutex").push(body);
        state
            .seen_headers
            .lock()
            .expect("seen headers mutex")
            .push(headers);
        Json(state.response)
    }

    async fn spawn_openai_stub_server(payload: String) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/responses", post(responses_sse))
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
    struct AuthRetryStubState {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        always_unauthorized: bool,
    }

    async fn auth_retry_responses(State(state): State<AuthRetryStubState>) -> impl IntoResponse {
        let call = state
            .calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if call == 0 || state.always_unauthorized {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        ([("content-type", "text/event-stream")], "data: [DONE]\n\n").into_response()
    }

    struct RetryAuthorizer {
        authorizations: std::sync::atomic::AtomicUsize,
        observations: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl meerkat_core::HttpAuthorizer for RetryAuthorizer {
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
            self.observations
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(if response.status == 401 {
                meerkat_core::HttpAuthorizationResponseAction::RetryWithFreshAuthorization
            } else {
                meerkat_core::HttpAuthorizationResponseAction::Propagate
            })
        }

        fn label(&self) -> &'static str {
            "retry-test"
        }
    }

    /// Records the content facts every request hands it, signs with a fixed
    /// bearer and answers a 401 with a retry.
    #[derive(Default)]
    struct ContentRecordingAuthorizer {
        contents: Mutex<Vec<meerkat_core::HttpAuthorizationContent>>,
    }

    impl ContentRecordingAuthorizer {
        fn initiators(&self) -> Vec<meerkat_core::HttpRequestInitiator> {
            self.contents
                .lock()
                .unwrap()
                .iter()
                .map(|content| content.initiator)
                .collect()
        }
    }

    #[async_trait::async_trait]
    impl meerkat_core::HttpAuthorizer for ContentRecordingAuthorizer {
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
            "content-recording"
        }

        fn append_content_headers(
            &self,
            content: meerkat_core::HttpAuthorizationContent,
            _headers: &mut Vec<(String, String)>,
        ) -> Result<(), meerkat_core::AuthError> {
            self.contents.lock().unwrap().push(content);
            Ok(())
        }
    }

    /// A conversation whose last input is `last`: a user turn, then the
    /// assistant's tool call and its result, then `last` when given.
    fn conversation_ending_with(last: Option<Message>) -> Vec<Message> {
        let mut messages = vec![
            Message::User(UserMessage::text("look it up")),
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
                "found".to_string(),
                false,
            )]),
        ];
        messages.extend(last);
        messages
    }

    /// A Responses request tells its authorizer who initiated it, from its
    /// last input: the agent after a tool result or its own output, the
    /// user after a user message; a 401 retry tells the same.
    #[tokio::test]
    async fn responses_requests_name_who_initiated_them_on_every_attempt() {
        use meerkat_core::HttpRequestInitiator::{Agent, User};
        let assistant_output = Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: "Partial answer".to_string(),
                meta: None,
            }],
            StopReason::MaxTokens,
        ));
        let cases = [
            (
                "a user message",
                vec![Message::User(UserMessage::text("hello"))],
                User,
            ),
            ("a tool result", conversation_ending_with(None), Agent),
            (
                "the assistant's own output",
                conversation_ending_with(Some(assistant_output)),
                Agent,
            ),
            (
                "a user message after a tool result",
                conversation_ending_with(Some(Message::User(UserMessage::text("thanks")))),
                User,
            ),
        ];
        for (case, messages, initiator) in cases {
            let (base_url, calls, server) = spawn_auth_retry_server(false).await;
            let authorizer = Arc::new(ContentRecordingAuthorizer::default());
            let client = OpenAiClient::new_with_base_url("unused".to_string(), base_url)
                .with_authorizer(authorizer.clone());
            let request = LlmRequest::new("gpt-5.5", messages);
            let _ = client.stream(&request).collect::<Vec<_>>().await;
            server.abort();
            assert_eq!(
                calls.load(std::sync::atomic::Ordering::SeqCst),
                2,
                "{case}: the 401 is retried once"
            );
            assert_eq!(
                authorizer.initiators(),
                vec![initiator; 2],
                "{case}: both attempts name the same initiator"
            );
        }
    }

    /// A request-local call that commits no transcript message (a
    /// compaction summary, a tool's own model call) is the agent's own work
    /// whatever its last input is; a transcript turn is not.
    #[tokio::test]
    async fn request_local_calls_are_agent_initiated() {
        use meerkat_core::AgentLlmClient as _;
        use meerkat_core::HttpRequestInitiator::{Agent, User};
        let messages = vec![Message::User(UserMessage::text("summarize the work"))];

        let (base_url, _calls, server) = spawn_auth_retry_server(false).await;
        let authorizer = Arc::new(ContentRecordingAuthorizer::default());
        let client = OpenAiClient::new_with_base_url("unused".to_string(), base_url)
            .with_authorizer(authorizer.clone());
        let adapter = LlmClientAdapter::new(Arc::new(client), "gpt-5.5".into());
        let _ = adapter
            .stream_response_authorized(&messages, &[], 256, None, None, None)
            .await;
        server.abort();
        assert_eq!(
            authorizer.initiators(),
            vec![Agent; 2],
            "a request-local call is the agent's own work on every attempt"
        );

        let (base_url, _calls, server) = spawn_auth_retry_server(false).await;
        let authorizer = Arc::new(ContentRecordingAuthorizer::default());
        let client = OpenAiClient::new_with_base_url("unused".to_string(), base_url)
            .with_authorizer(authorizer.clone());
        let adapter = Arc::new(LlmClientAdapter::new(Arc::new(client), "gpt-5.5".into()));
        let attempt = adapter
            .prepare_request_attempt(Arc::new(messages), Arc::from([]), 256, None, None)
            .expect("prepare the transcript turn");
        let turn =
            serde_json::from_value(serde_json::json!("0190f5c2-4a1e-7c3d-8e2f-00000000cc01"))
                .expect("assistant message id");
        let _ = attempt.stream_response(turn).await;
        server.abort();
        assert_eq!(
            authorizer.initiators(),
            vec![User; 2],
            "a transcript turn after a user message is the user's"
        );
    }

    async fn spawn_auth_retry_server(
        always_unauthorized: bool,
    ) -> (
        String,
        Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = Router::new()
            .route("/v1/responses", post(auth_retry_responses))
            .with_state(AuthRetryStubState {
                calls: Arc::clone(&calls),
                always_unauthorized,
            });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), calls, handle)
    }

    /// A local endpoint that accepts one connection and resets it once the
    /// request has begun to arrive: a socket closed with unread data is
    /// reset.
    async fn spawn_resetting_endpoint() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind resetting endpoint");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept the connection");
            let mut first = [0_u8; 1];
            let arrived = stream.peek(&mut first).await.expect("the request arrives");
            assert_eq!(arrived, 1);
            drop(stream);
        });
        (format!("http://{addr}"), handle)
    }

    /// A base URL whose port is bound, never listens and stays bound while
    /// the socket lives: every connection to it is refused.
    fn refusing_endpoint() -> (String, tokio::net::TcpSocket) {
        let socket = tokio::net::TcpSocket::new_v4().expect("loopback socket");
        socket
            .bind("127.0.0.1:0".parse().expect("loopback address"))
            .expect("bind without listening");
        let addr = socket.local_addr().expect("local addr");
        (format!("http://{addr}"), socket)
    }

    async fn responses_send_error(base_url: String) -> Result<(), LlmError> {
        let client = OpenAiClient::new_with_base_url("unused".to_string(), base_url);
        let endpoint = client.responses_endpoint();
        client
            .send_responses_request(
                &endpoint,
                &serde_json::json!({"stream": true}),
                meerkat_core::HttpAuthorizationContent::default(),
                None,
                &mut Vec::new(),
            )
            .await
            .map(|_| ())
    }

    async fn image_send_error(base_url: String) -> Result<(), LlmError> {
        let client = OpenAiClient::new_with_base_url("unused".to_string(), base_url);
        let endpoint = format!("{}/v1/images/generations", client.base_url);
        client
            .post_json_to_openai(&endpoint, &serde_json::json!({}))
            .await
            .map(|_| ())
    }

    /// A Responses request whose connection the peer resets after it was
    /// established fails as a connection failure, as a refused one does.
    #[tokio::test]
    async fn responses_request_reset_after_the_connect_is_a_connection_reset() {
        let (base_url, peer) = spawn_resetting_endpoint().await;
        let reset = responses_send_error(base_url).await;
        peer.await.expect("resetting endpoint");
        assert!(
            matches!(reset, Err(LlmError::ConnectionReset)),
            "a connection reset after the connect: {reset:?}"
        );

        let (base_url, unlistened) = refusing_endpoint();
        let refused = responses_send_error(base_url).await;
        drop(unlistened);
        assert!(
            matches!(refused, Err(LlmError::ConnectionReset)),
            "a refused connection: {refused:?}"
        );
    }

    /// The image requests' send path classes a reset after the connect the
    /// same way.
    #[tokio::test]
    async fn image_request_reset_after_the_connect_is_a_connection_reset() {
        let (base_url, peer) = spawn_resetting_endpoint().await;
        let reset = image_send_error(base_url).await;
        peer.await.expect("resetting endpoint");
        assert!(
            matches!(reset, Err(LlmError::ConnectionReset)),
            "a connection reset after the connect: {reset:?}"
        );

        let (base_url, unlistened) = refusing_endpoint();
        let refused = image_send_error(base_url).await;
        drop(unlistened);
        assert!(
            matches!(refused, Err(LlmError::ConnectionReset)),
            "a refused connection: {refused:?}"
        );
    }

    #[tokio::test]
    async fn responses_reauthorizes_once_before_streaming() {
        let (base_url, calls, server) = spawn_auth_retry_server(false).await;
        let authorizer = Arc::new(RetryAuthorizer {
            authorizations: std::sync::atomic::AtomicUsize::new(0),
            observations: std::sync::atomic::AtomicUsize::new(0),
        });
        let client = OpenAiClient::new_with_base_url("unused".to_string(), base_url)
            .with_authorizer(authorizer.clone());
        let endpoint = client.responses_endpoint();
        let response = client
            .responses_response_with_fallback(
                &endpoint,
                &serde_json::json!({"stream": true}),
                None,
                meerkat_core::HttpAuthorizationContent::default(),
                None,
                &mut Vec::new(),
            )
            .await
            .expect("second authorization succeeds");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(
            authorizer
                .authorizations
                .load(std::sync::atomic::Ordering::SeqCst),
            2
        );
        server.abort();
    }

    #[tokio::test]
    async fn responses_never_retries_unauthorized_more_than_once() {
        let (base_url, calls, server) = spawn_auth_retry_server(true).await;
        let authorizer = Arc::new(RetryAuthorizer {
            authorizations: std::sync::atomic::AtomicUsize::new(0),
            observations: std::sync::atomic::AtomicUsize::new(0),
        });
        let client = OpenAiClient::new_with_base_url("unused".to_string(), base_url)
            .with_authorizer(authorizer.clone());
        let endpoint = client.responses_endpoint();
        client
            .responses_response_with_fallback(
                &endpoint,
                &serde_json::json!({"stream": true}),
                None,
                meerkat_core::HttpAuthorizationContent::default(),
                None,
                &mut Vec::new(),
            )
            .await
            .expect_err("second unauthorized response propagates");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(
            authorizer
                .observations
                .load(std::sync::atomic::Ordering::SeqCst),
            2
        );
        server.abort();
    }

    #[tokio::test]
    async fn policy_stop_precedes_authorizer_and_continuation_fallback() {
        for status in [StatusCode::FORBIDDEN, StatusCode::BAD_REQUEST] {
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counter = Arc::clone(&calls);
            let app = Router::new().route(
                "/v1/responses",
                post(move || {
                    let counter = Arc::clone(&counter);
                    async move {
                        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        (
                            status,
                            Json(serde_json::json!({"error":{
                                "type":"invalid_request_error",
                                "code":"misalignment_policy_violation",
                                "message":"previous_response_id is blocked"
                            }})),
                        )
                    }
                }),
            );
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base_url = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let authorizer = Arc::new(RetryAuthorizer {
                authorizations: std::sync::atomic::AtomicUsize::new(0),
                observations: std::sync::atomic::AtomicUsize::new(0),
            });
            let client = OpenAiClient::new_with_base_url("unused".into(), base_url)
                .with_authorizer(authorizer.clone());
            let error = client
                .responses_response_with_fallback(
                    &client.responses_endpoint(),
                    &serde_json::json!({"previous_response_id":"resp_blocked"}),
                    Some(serde_json::json!({"input":[]})),
                    meerkat_core::HttpAuthorizationContent::default(),
                    None,
                    &mut Vec::new(),
                )
                .await
                .unwrap_err();
            assert!(matches!(error, LlmError::PolicyStop { .. }));
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert_eq!(
                authorizer
                    .observations
                    .load(std::sync::atomic::Ordering::SeqCst),
                0
            );
            assert_eq!(
                authorizer
                    .authorizations
                    .load(std::sync::atomic::Ordering::SeqCst),
                1
            );
            server.abort();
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
    /// the request the Responses client builds, so the request's `Debug`
    /// (and HTTP/2 header compression) never keeps the credential.
    #[tokio::test]
    async fn authorizer_authorization_header_is_sensitive() {
        let client =
            OpenAiClient::new_with_base_url("unused".to_string(), "http://127.0.0.1:9".to_string())
                .with_authorizer(Arc::new(CanaryBearerAuthorizer));
        let endpoint = client.responses_endpoint();
        let (builder, _) = client
            .apply_request_headers_with_receipt(
                reqwest::Client::new().post(&endpoint),
                &endpoint,
                &[],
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

    /// A static API key travels in a header value marked sensitive: the
    /// `Authorization` bearer of the public API and Azure OpenAI's `api-key`,
    /// so the request's `Debug` (and HTTP/2 header compression) never keeps
    /// the key.
    #[tokio::test]
    async fn static_api_key_headers_are_sensitive() {
        const KEY_CANARY: &str = "c4n4ryStaticApiKey";
        for (azure, header) in [(false, "authorization"), (true, "api-key")] {
            let client = OpenAiClient::new_with_base_url(
                KEY_CANARY.to_string(),
                "http://127.0.0.1:9".to_string(),
            );
            let client = if azure {
                client.with_azure_openai_wire(AzureOpenAiWireConfig::default())
            } else {
                client
            };
            let endpoint = client.responses_endpoint();
            let (builder, _) = client
                .apply_request_headers_with_receipt(
                    reqwest::Client::new().post(&endpoint),
                    &endpoint,
                    &[],
                )
                .await
                .expect("the key signs the request");
            let request = builder.build().expect("the request builds");
            let value = request
                .headers()
                .get(header)
                .unwrap_or_else(|| panic!("a {header} header"));
            assert!(
                value.to_str().is_ok_and(|value| value.contains(KEY_CANARY)),
                "{header}"
            );
            assert!(
                value.is_sensitive(),
                "the static key's {header} value must be marked sensitive"
            );
            assert!(!format!("{request:?}").contains(KEY_CANARY), "{request:?}");
        }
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
        /// HTTP 200 stream whose `response.failed` event carries the value.
        StreamFailedEvent,
    }

    /// The upstream's echo of an Authorization value.
    fn echoed(authorization: &str) -> String {
        format!("upstream echo: {authorization}")
    }

    async fn spawn_echoing_responses_server(echo: Echo) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new().route(
            "/v1/responses",
            post(move |headers: HeaderMap| async move {
                let authorization = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                let message = echoed(&authorization);
                match echo {
                    Echo::RejectionBody => (
                        StatusCode::INTERNAL_SERVER_ERROR,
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
                            "code": "server_error",
                            "message": message,
                        });
                        (
                            [("content-type", "text/event-stream")],
                            format!("data: {event}\n\n"),
                        )
                            .into_response()
                    }
                    Echo::StreamFailedEvent => {
                        let event = serde_json::json!({
                            "type": "response.failed",
                            "response": {"error": {"code": "server_error", "message": message}},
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
    /// rejection body, a policy stop, a stream `error` event or a
    /// `response.failed` event never puts the authorizer's credential in the
    /// error the Responses client returns (its `Display`, `Debug` or wire
    /// JSON) or in a field it logs. The echo itself still reaches the error,
    /// and each error keeps its class.
    #[tokio::test]
    async fn echoed_authorization_stays_out_of_responses_errors_and_logs() {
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
            Echo::StreamFailedEvent,
        ] {
            let (base_url, server) = spawn_echoing_responses_server(echo).await;
            let client = OpenAiClient::new_with_base_url("unused".to_string(), base_url)
                .with_authorizer(Arc::new(CanaryBearerAuthorizer));
            let request =
                LlmRequest::new("gpt-5.4", vec![Message::User(UserMessage::text("hello"))]);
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
                Echo::RejectionBody | Echo::StreamErrorEvent | Echo::StreamFailedEvent => {
                    assert!(
                        matches!(error, LlmError::ServerError { status: 500, .. }),
                        "{echo:?}: {error:?}"
                    );
                }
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

    /// An authorizer that redacts response text by itself is the only
    /// redaction of its route's errors: the client asks it and adds no step
    /// of its own. Text the authorizer leaves, credential-shaped or not,
    /// reaches the error as the provider sent it. (The made-up value is
    /// assembled here so no scanner reads the source as a secret.)
    #[tokio::test]
    async fn an_authorizer_that_redacts_by_itself_is_the_only_redaction_of_a_stream_error() {
        let unsigned = format!("{}7", "notsignedbythisroute".repeat(2));
        let sent = format!(
            "upstream echo: authorization: Bearer {AUTHORIZATION_CANARY}; another route sent api_key={unsigned}"
        );
        let event = serde_json::json!({"type": "error", "code": "server_error", "message": sent});
        let body = format!("data: {event}\n\n");
        let app = Router::new().fallback(move || {
            let body = body.clone();
            async move { ([("content-type", "text/event-stream")], body).into_response() }
        });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind echoing server");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve echoing server");
        });
        let client =
            OpenAiClient::new_with_base_url("unused".to_string(), format!("http://{addr}"))
                .with_authorizer(Arc::new(CanaryBearerAuthorizer));
        let request = LlmRequest::new("gpt-5.4", vec![Message::User(UserMessage::text("hello"))]);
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
            .expect("the stream ends in an error");
        let LlmError::ServerError {
            status: 500,
            message,
        } = &error
        else {
            panic!("the stream error keeps its class: {error:?}");
        };
        assert_eq!(
            message,
            &format!(
                "upstream echo: authorization: Bearer <redacted>; another route sent api_key={unsigned}"
            ),
            "the authorizer's replacement and nothing else"
        );
        // The step a client without such an authorizer applies would have
        // replaced the value: without that, this row could not notice a
        // second step.
        let mut stepped = message.clone();
        meerkat_core::redact::redact_credentials(&mut stepped, |_| {});
        assert!(
            !stepped.contains(&unsigned),
            "the credential-shape step replaces the value: {stepped}"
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
        /// HTTP 200 stream whose `error` event names the header as sent.
        StreamError,
        /// HTTP 200 stream that fails with a code of its own and names the
        /// header as sent in its message. `code` is the code the event
        /// carries; `None` makes the code itself repeat the credential,
        /// after a fixed word. The failure arrives as an `error` event, or
        /// as a `response.failed` event when `failed_response` is set.
        StreamCodedError {
            code: Option<&'static str>,
            failed_response: bool,
        },
    }

    /// The message an upstream that received the credential header `name`
    /// with `value` answers with.
    fn credential_echo_message(echo: CredentialEcho, name: &str, value: &str) -> String {
        let bare = value.strip_prefix("Bearer ").unwrap_or(value);
        match echo {
            CredentialEcho::HeaderLine
            | CredentialEcho::StreamError
            | CredentialEcho::StreamCodedError { .. } => {
                format!("upstream echo: rejected request with header {name}: {value}")
            }
            CredentialEcho::Bare => format!("upstream echo: credential {bare} was refused"),
            CredentialEcho::Url => format!(
                "upstream echo: GET http://upstream.invalid/v1/models?session={bare}&page=2 failed"
            ),
        }
    }

    /// Answers every request, whatever its path, by repeating the header
    /// that carries its credential (`authorization`, or Azure's `api-key`).
    async fn spawn_credential_echo_server(
        echo: CredentialEcho,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new().fallback(move |headers: HeaderMap| async move {
            let (name, value) = ["authorization", "api-key"]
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
                        "code": "server_error",
                        "message": message,
                    });
                    (
                        [("content-type", "text/event-stream")],
                        format!("data: {event}\n\n"),
                    )
                        .into_response()
                }
                CredentialEcho::StreamCodedError {
                    code,
                    failed_response,
                } => {
                    let bare = value.strip_prefix("Bearer ").unwrap_or(&value);
                    let code = code.map_or_else(
                        || format!("rejected_credential:{bare}"),
                        ToString::to_string,
                    );
                    let event = if failed_response {
                        serde_json::json!({
                            "type": "response.failed",
                            "response": {
                                "id": "resp_echo",
                                "status": "failed",
                                "error": {"code": code, "message": message},
                            },
                        })
                    } else {
                        serde_json::json!({"type": "error", "code": code, "message": message})
                    };
                    (
                        [("content-type", "text/event-stream")],
                        format!("data: {event}\n\n"),
                    )
                        .into_response()
                }
                CredentialEcho::HeaderLine | CredentialEcho::Bare | CredentialEcho::Url => (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "error": {"message": message, "type": "invalid_request_error"},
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
        /// The client's own API key, sent as `Authorization: Bearer`: an
        /// API-key route, which has no authorizer.
        ClientApiKey,
        /// The client's own API key on the Azure OpenAI wire, sent as
        /// `api-key`.
        ClientAzureApiKey,
        /// A static bearer authorizer.
        StaticBearerAuthorizer,
    }

    fn credential_signed_client(
        signer: CredentialSigner,
        base_url: String,
        credential: &str,
    ) -> OpenAiClient {
        match signer {
            CredentialSigner::ClientApiKey => {
                OpenAiClient::new_with_base_url(credential.to_string(), base_url)
            }
            CredentialSigner::ClientAzureApiKey => {
                OpenAiClient::new_with_base_url(credential.to_string(), base_url)
                    .with_azure_openai_wire(AzureOpenAiWireConfig::default())
            }
            CredentialSigner::StaticBearerAuthorizer => {
                OpenAiClient::new_with_optional_api_key_and_base_url(None, base_url)
                    .with_authorizer(Arc::new(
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
        let adapter =
            LlmClientAdapter::with_event_channel(client, "gpt-5.4".to_string(), events_tx);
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
    /// `error` event) never puts it in the error the Responses client
    /// returns (`Display`, `Debug`, wire JSON) or in what the agent loop
    /// derives from it (the `AgentError`, the typed turn error's `detail`
    /// and `reason.provider_error.message`, published events), whether the
    /// client's own API key (as a bearer, or as Azure's `api-key`) or an
    /// authorizer signed the request. The server's answer still reaches the
    /// error.
    #[tokio::test]
    async fn echoed_credential_stays_out_of_responses_errors_for_every_signer() {
        let credential = format!("responses-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::ClientAzureApiKey,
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
                let request =
                    LlmRequest::new("gpt-5.4", vec![Message::User(UserMessage::text("hello"))]);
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

    /// A stream that fails with more than a server error's message: a model
    /// the service does not know (the message becomes the error's `model`),
    /// a refused request (the code goes in front of the message), and a
    /// code that itself repeats the credential (the code is a log field and
    /// part of the error), as an `error` event and as a `response.failed`
    /// event. None of them puts the credential in the error the Responses
    /// client returns, in what the agent loop derives from it and publishes,
    /// or in a field the client logs, whoever signed the request; each keeps
    /// its class.
    #[tokio::test]
    async fn echoed_credential_stays_out_of_coded_stream_errors_and_their_log_fields() {
        let log = LogCapture::default();
        let capture = CaptureSubscriber::dispatch(log.clone());
        // A second registered dispatcher makes callsite interest come from
        // every dispatcher, so a callsite first reached under no subscriber
        // still reaches this one.
        let _anchor = CaptureSubscriber::dispatch(LogCapture::default());
        let _guard = tracing::dispatcher::set_default(&capture);

        let credential = format!("responses-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::ClientAzureApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            for (code, failed_response) in [
                (Some("model_not_found"), false),
                (Some("invalid_request_body"), true),
                (None, false),
                (None, true),
            ] {
                let echo = CredentialEcho::StreamCodedError {
                    code,
                    failed_response,
                };
                let (base_url, server) = spawn_credential_echo_server(echo).await;
                let client = credential_signed_client(signer, base_url, &credential);
                let request =
                    LlmRequest::new("gpt-5.4", vec![Message::User(UserMessage::text("hello"))]);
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
                match (code, &error) {
                    (Some("model_not_found"), LlmError::ModelNotFound { model }) => assert!(
                        model.starts_with("upstream echo: rejected request with header "),
                        "{signer:?} {echo:?}: the message is the model: {model}"
                    ),
                    (Some(code), LlmError::InvalidRequest { message }) => assert!(
                        message.starts_with(&format!(
                            "{code}: upstream echo: rejected request with header "
                        )),
                        "{signer:?} {echo:?}: the code stands in front of the message: {message}"
                    ),
                    (None, LlmError::Unknown { message }) => assert!(
                        message.starts_with("rejected_credential:[REDACTED]: upstream echo: "),
                        "{signer:?} {echo:?}: the code keeps its word and loses the credential: {message}"
                    ),
                    _ => panic!("{signer:?} {echo:?}: the failure keeps its class: {error:?}"),
                }
            }
        }

        let logged = log.text();
        assert!(
            logged.contains("upstream echo") && logged.contains("rejected_credential:"),
            "the capture saw the client's error log fields, the code included: {logged}"
        );
        assert!(
            !logged.contains(&credential),
            "a log field leaked the credential: {logged}"
        );
    }

    /// A rejection is redacted where it is read, before the stream carries
    /// it: the error the request step returns holds no credential by itself,
    /// whoever signed the request, and keeps its class. (The stream's last
    /// wrapper redacts the same error again; this row pins the first step,
    /// which a caller of the request step outside the stream relies on.)
    #[tokio::test]
    async fn a_rejection_is_redacted_where_it_is_read() {
        let credential = format!("responses-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::ClientAzureApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            for echo in [
                CredentialEcho::HeaderLine,
                CredentialEcho::Bare,
                CredentialEcho::Url,
            ] {
                let (base_url, server) = spawn_credential_echo_server(echo).await;
                let client = credential_signed_client(signer, base_url, &credential);
                let endpoint = client.responses_endpoint();
                let error = client
                    .responses_response_with_fallback(
                        &endpoint,
                        &serde_json::json!({"stream": true}),
                        None,
                        meerkat_core::HttpAuthorizationContent::default(),
                        None,
                        &mut Vec::new(),
                    )
                    .await
                    .expect_err("the request is rejected");
                server.abort();
                let rendered = format!(
                    "{error} {error:?} {}",
                    serde_json::to_string(&error).expect("error JSON")
                );
                assert!(
                    !rendered.contains(&credential),
                    "{signer:?} {echo:?}: the rejection leaked the credential: {rendered}"
                );
                assert!(
                    rendered.contains("upstream echo"),
                    "{signer:?} {echo:?}: the server's answer reached the rejection: {rendered}"
                );
                assert!(
                    matches!(error, LlmError::InvalidRequest { .. }),
                    "{signer:?} {echo:?}: the rejection keeps its class: {error:?}"
                );
            }
        }
    }

    /// An image request the provider refuses with a body that repeats the
    /// request's credential reports the refusal without the credential.
    #[tokio::test]
    async fn echoed_credential_stays_out_of_an_image_request_failure() {
        let credential = format!("responses-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            for echo in [CredentialEcho::HeaderLine, CredentialEcho::Bare] {
                let (base_url, server) = spawn_credential_echo_server(echo).await;
                let client = credential_signed_client(signer, base_url, &credential);
                let output = client
                    .execute_image_generation(
                        image_executor_request_json(hosted_openai_plan_json()),
                    )
                    .await
                    .unwrap_or_else(|error| {
                        panic!("{signer:?} {echo:?}: a provider failure output: {error}")
                    });
                server.abort();
                let rendered = format!("{:?}", output.warnings);
                assert!(
                    !rendered.contains(&credential),
                    "{signer:?} {echo:?}: the warning leaked the credential: {rendered}"
                );
                assert!(
                    rendered.contains("upstream echo"),
                    "{signer:?} {echo:?}: the server's answer reached the warning: {rendered}"
                );
            }
        }
    }

    /// An image request whose streamed answer cannot be read fails with the
    /// parse error. The parser quotes the value it could not read, so a
    /// data line that repeats the request's credential there would put it
    /// in the error: the error carries the answer without the credential.
    #[tokio::test]
    async fn echoed_credential_stays_out_of_an_image_request_error() {
        let credential = format!("responses-{}", "madeupcredential".repeat(3));
        let app = Router::new().fallback(|headers: HeaderMap| async move {
            let authorization = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            // `output_index` is a number: the parser reports the text it
            // finds in its place.
            let event = serde_json::json!({
                "type": "response.created",
                "output_index": format!("upstream echo: header authorization: {authorization}"),
            });
            (
                [("content-type", "text/event-stream")],
                format!("data: {event}\n\n"),
            )
                .into_response()
        });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind echoing stream server");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve echoing stream server");
        });
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            let client = credential_signed_client(signer, format!("http://{addr}"), &credential)
                .with_chatgpt_backend_wire();
            let error = match client
                .execute_image_generation(image_executor_request_json(hosted_openai_plan_json()))
                .await
            {
                Err(error) => error,
                Ok(output) => panic!(
                    "{signer:?}: an unreadable stream is an error: {:?}",
                    output.warnings
                ),
            };
            assert!(
                matches!(error, LlmError::StreamParseError { .. }),
                "{signer:?}: {error:?}"
            );
            let rendered = format!("{error} {error:?}");
            assert!(
                !rendered.contains(&credential),
                "{signer:?}: the error leaked the credential: {rendered}"
            );
            assert!(
                rendered.contains("upstream echo"),
                "{signer:?}: the server's answer reached the error: {rendered}"
            );
        }
        server.abort();
    }

    /// A refusal for exhausted quota stays one whatever the redaction
    /// removes from its body. This body repeats the request's credential
    /// and holds the begin marker of a private-key block, which the shape
    /// rules replace together with its whole line: the error is classified
    /// from the body as received, and carries no credential.
    #[tokio::test]
    async fn a_quota_refusal_keeps_its_class_whatever_the_redaction_removes() {
        let credential = format!("responses-{}", "madeupcredential".repeat(3));
        let app = Router::new().fallback(|headers: HeaderMap| async move {
            let authorization = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            // (The marker is assembled here so no scanner reads the source
            // as a secret.)
            let marker = format!("-----BEGIN {}-----", "PRIVATE KEY");
            (
                StatusCode::TOO_MANY_REQUESTS,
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
            let request =
                LlmRequest::new("gpt-5.4", vec![Message::User(UserMessage::text("hello"))]);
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
    /// type, a code, a request id, a URL without credentials) reaches the
    /// caller byte for byte, whoever signed the request.
    #[tokio::test]
    async fn an_error_without_a_credential_is_returned_unchanged() {
        const BODY: &str = r#"{"error":{"message":"The model `gpt-5.4` does not exist or you do not have access to it. See https://docs.upstream.invalid/v1/models?page=2 for the list.","type":"invalid_request_error","param":"model","code":"model_not_found"},"request_id":"req_0123456789abcdef"}"#;
        let app = Router::new().fallback(|| async {
            (
                StatusCode::BAD_REQUEST,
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
        let credential = format!("responses-{}", "madeupcredential".repeat(3));
        for signer in [
            CredentialSigner::ClientApiKey,
            CredentialSigner::ClientAzureApiKey,
            CredentialSigner::StaticBearerAuthorizer,
        ] {
            let client = credential_signed_client(signer, format!("http://{addr}"), &credential);
            let request =
                LlmRequest::new("gpt-5.4", vec![Message::User(UserMessage::text("hello"))]);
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
    /// Serves each element of `chunks` as a separate paced HTTP body chunk so
    /// tests can pin per-chunk wire behavior (lifecycle-only chunks etc.).
    async fn paced_responses_sse(State(chunks): State<Vec<String>>) -> impl IntoResponse {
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

    async fn spawn_openai_paced_sse_server(
        chunks: Vec<String>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/responses", post(paced_responses_sse))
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

    async fn spawn_openai_paced_byte_server(
        route: &'static str,
        chunks: Vec<Vec<u8>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route(route, post(paced_byte_sse))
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

    const SPLIT_TEXT: &str = "don\u{2019}t panic \u{1F642}";

    fn split_responses_payload(text_json: &str) -> String {
        let delta =
            format!(r#"data: {{"type":"response.output_text.delta","delta":"{text_json}"}}"#);
        [
            delta.as_str(),
            r#"data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":3}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n")
    }

    /// The streamed Responses text and terminal outcome of one paced byte
    /// stream.
    async fn stream_responses_paced_bytes(
        chunks: Vec<Vec<u8>>,
    ) -> (String, Option<LlmDoneOutcome>) {
        let (base_url, server) = spawn_openai_paced_byte_server("/v1/responses", chunks).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5.5",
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

    /// A character split across network chunks reaches the Responses text
    /// exactly, never as U+FFFD, wherever the chunk boundary falls.
    /// (Fails-old: each chunk was decoded on its own, so a split character
    /// became U+FFFD.)
    #[tokio::test]
    async fn responses_text_split_inside_a_multibyte_character_arrives_exact() {
        let payload = split_responses_payload(SPLIT_TEXT);
        let mut failures = Vec::new();
        for (case, chunks) in utf8_split_cases(&payload, SPLIT_TEXT) {
            let (text, done) = stream_responses_paced_bytes(chunks).await;
            if text != SPLIT_TEXT || !matches!(done, Some(LlmDoneOutcome::Success { .. })) {
                failures.push(format!("{case}: {text:?} {done:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// A complete Responses line that is not valid UTF-8 fails the stream as
    /// a parse error; its bytes are never replaced with U+FFFD. (Fails-old:
    /// the invalid byte became U+FFFD in the text and the turn succeeded.)
    #[tokio::test]
    async fn responses_line_with_invalid_utf8_is_a_stream_parse_error() {
        let mut payload = split_responses_payload("bad \u{0001} byte").into_bytes();
        let marker = payload
            .iter()
            .position(|byte| *byte == 0x01)
            .expect("marker byte");
        payload[marker] = 0xFF;
        let (text, done) = stream_responses_paced_bytes(vec![payload]).await;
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

    /// A Responses `response.completed` event line, without its line break.
    const RESPONSES_COMPLETED_EVENT: &str = r#"data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":3}}}"#;

    /// A Responses body whose last line ends without a line break is read to
    /// its end: the event on that line counts. (Fails-old: the bytes after the
    /// last line break were dropped, so the stream ended without its terminal
    /// event.)
    #[tokio::test]
    async fn a_responses_body_whose_last_line_has_no_line_break_is_read() {
        let payload = format!(
            "data: {{\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}}\n\n{RESPONSES_COMPLETED_EVENT}"
        );
        let (text, done) = stream_responses_paced_bytes(vec![payload.into_bytes()]).await;
        assert_eq!(text, "ok");
        assert!(
            matches!(done, Some(LlmDoneOutcome::Success { .. })),
            "{done:?}"
        );
    }

    /// One Responses event whose data spans several `data:` lines is one
    /// event: its lines are joined with a line break, as the SSE format says.
    /// (Fails-old: each `data:` line was parsed on its own, so the event
    /// failed as invalid JSON.)
    #[tokio::test]
    async fn a_responses_event_whose_data_spans_lines_is_one_event() {
        let payload = format!(
            "data: {{\"type\":\"response.output_text.delta\",\ndata: \"delta\":\"ok\"}}\n\n{RESPONSES_COMPLETED_EVENT}\n\n"
        );
        let (text, done) = stream_responses_paced_bytes(vec![payload.into_bytes()]).await;
        assert_eq!(text, "ok");
        assert!(
            matches!(done, Some(LlmDoneOutcome::Success { .. })),
            "{done:?}"
        );
    }

    /// A Responses event whose `data:` field is empty is a parse error: an
    /// empty string is no event.
    #[tokio::test]
    async fn an_empty_responses_data_field_is_a_parse_error() {
        let payload = format!("data:\n\n{RESPONSES_COMPLETED_EVENT}\n\n");
        let (_, done) = stream_responses_paced_bytes(vec![payload.into_bytes()]).await;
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

    /// The streamed image path (ChatGPT backend) reads a provider message
    /// split inside a multi-byte character exactly. (Fails-old: the split
    /// character became U+FFFD in the reported failure.)
    #[tokio::test]
    async fn streamed_image_failure_split_inside_a_multibyte_character_arrives_exact() {
        let event = format!(
            r#"data: {{"type":"error","error":{{"code":"rate_limit_exceeded","message":"{SPLIT_TEXT}"}}}}"#
        );
        let payload = [event.as_str(), "data: [DONE]", ""].join("\n");
        let mut failures = Vec::new();
        for (case, chunks) in utf8_split_cases(&payload, SPLIT_TEXT) {
            let (base_url, handle) = spawn_openai_paced_byte_server("/responses", chunks).await;
            let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url)
                .with_chatgpt_backend_wire();
            let output = client
                .execute_image_generation(image_executor_request_json(hosted_openai_plan_json()))
                .await
                .unwrap_or_else(|err| panic!("{case}: a provider failure output: {err}"));
            handle.abort();
            if !matches!(
                output.warnings.as_slice(),
                [ImageGenerationWarning::ProviderExecutionFailed { message }]
                    if message.contains(SPLIT_TEXT) && !message.contains('\u{FFFD}')
            ) {
                failures.push(format!("{case}: {:?}", output.warnings));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    async fn spawn_openai_stub_server_with_body(
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/responses", post(responses_sse_with_body))
            .with_state(StreamStubState { payload, seen });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    async fn spawn_openai_fallback_stub_server(
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
        unauthorized_fallback_once: bool,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route(
                "/v1/responses",
                post(responses_sse_with_previous_response_fallback),
            )
            .with_state(FallbackStreamStubState {
                payload,
                seen,
                calls: Arc::new(Mutex::new(0)),
                unauthorized_fallback_once,
            });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    async fn spawn_chatgpt_stub_server(
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/responses", post(responses_sse_with_body))
            .with_state(StreamStubState { payload, seen });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    async fn spawn_azure_responses_stub_server(
        payload: String,
        seen: Arc<Mutex<Vec<Value>>>,
        seen_headers: Arc<Mutex<Vec<HeaderMap>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route(
                "/openai/v1/responses",
                post(responses_sse_with_body_and_headers),
            )
            .with_state(HeaderStreamStubState {
                payload,
                seen,
                seen_headers,
            });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    async fn spawn_openai_image_stub(
        response: Value,
        seen: Arc<Mutex<Vec<Value>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let seen_headers = Arc::new(Mutex::new(Vec::new()));
        spawn_openai_image_stub_with_headers(response, seen, seen_headers).await
    }

    async fn spawn_openai_image_stub_with_headers(
        response: Value,
        seen: Arc<Mutex<Vec<Value>>>,
        seen_headers: Arc<Mutex<Vec<HeaderMap>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/responses", post(openai_image_stub))
            .route("/openai/v1/responses", post(openai_image_stub))
            .route("/responses", post(openai_image_stub))
            .route("/v1/images/generations", post(openai_image_stub))
            .with_state(ImageStubState {
                response,
                seen,
                seen_headers,
            });
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test server");
        });
        (format!("http://{addr}"), handle)
    }

    fn image_executor_request_json(plan: Value) -> ProviderImageGenerationRequest {
        serde_json::from_value(serde_json::json!({
            "operation_id": "00000000-0000-0000-0000-000000000101",
            "model": "gpt-4.1-mini",
            "generate_request": {
                "intent": {
                    "intent": "generate",
                    "prompt": {"content": "draw a small red kite"},
                    "prompt_source": {
                        "source": "user_provided",
                        "message_id": "00000000-0000-0000-0000-000000000102"
                    },
                    "reference_images": []
                },
                "target": {"target": "auto"},
                "size": {"size": "landscape1536x1024"},
                "quality": "low",
                "format": "png",
                "count": 2
            },
            "execution_plan": plan,
            "projected_messages": []
        }))
        .expect("image executor request")
    }

    fn hosted_openai_plan_json() -> Value {
        serde_json::json!({
            "provider": "openai",
            "backend": "hosted_tool",
            "max_count": 4,
            "capabilities": {
                "hosted_image_generation_tool": true,
                "native_image_output": false,
                "custom_tools": true,
                "image_search_grounding": false,
                "image_continuity_tokens": "unsupported"
            },
            "requires_scoped_override": false,
            "provider_plan": {
                "tool_name": "image_generation",
                "model": "gpt-image-2.6-sunburst",
                "output": {
                    "size": "landscape1536x1024",
                    "quality": "low",
                    "output_format": "png"
                }
            }
        })
    }

    fn images_api_openai_plan_json() -> Value {
        serde_json::json!({
            "provider": "openai",
            "backend": "provider_api",
            "max_count": 4,
            "capabilities": {
                "hosted_image_generation_tool": false,
                "native_image_output": true,
                "custom_tools": false,
                "image_search_grounding": false,
                "image_continuity_tokens": "unsupported"
            },
            "requires_scoped_override": false,
            "provider_plan": {
                "endpoint": "generations",
                "request_shape": "gpt_image",
                "output": {
                    "size": "landscape1536x1024",
                    "quality": "low",
                    "output_format": "png"
                }
            }
        })
    }

    // =========================================================================
    // Responses API Request Format Tests
    // =========================================================================

    #[test]
    fn openai_image_error_observation_uses_structured_error_codes()
    -> Result<(), Box<dyn std::error::Error>> {
        let safety = serde_json::json!({
            "error": {
                "type": "invalid_request_error",
                "code": "content_policy_violation",
                "message": "Request rejected by policy."
            }
        });
        assert_eq!(
            OpenAiClient::openai_error_observation(400, &safety.to_string()),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(400),
                code: ImageProviderErrorCode::OpenAiContentFilter,
            }
        );

        let refusal = serde_json::json!({
            "error": {
                "type": "invalid_request_error",
                "code": "model_refusal",
                "message": "The model declined the request."
            }
        });
        assert_eq!(
            OpenAiClient::openai_error_observation(400, &refusal.to_string()),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(400),
                code: ImageProviderErrorCode::OpenAiModelRefusal,
            }
        );
        Ok(())
    }

    #[test]
    fn openai_image_error_observation_does_not_parse_message_text() {
        let message_only = serde_json::json!({
            "error": {
                "type": "invalid_request_error",
                "message": "diagnostic text mentions safety, content_filter, refusal, and refused"
            }
        });

        assert_eq!(
            OpenAiClient::openai_error_observation(400, &message_only.to_string()),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(400),
                code: ImageProviderErrorCode::Unknown,
            }
        );
        assert_eq!(
            OpenAiClient::openai_error_observation(
                503,
                "provider overloaded while checking safety filters"
            ),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(503),
                code: ImageProviderErrorCode::Unknown,
            }
        );
    }

    #[test]
    fn openai_image_error_observation_keeps_transport_status() {
        assert_eq!(
            OpenAiClient::openai_error_observation(408, "request timed out"),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(408),
                code: ImageProviderErrorCode::Unknown,
            }
        );
        assert_eq!(
            OpenAiClient::openai_error_observation(504, "gateway timeout"),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(504),
                code: ImageProviderErrorCode::Unknown,
            }
        );
        assert_eq!(
            OpenAiClient::openai_error_observation(499, "client closed request"),
            ImageProviderTerminalObservation::ProviderHttpError {
                status_code: Some(499),
                code: ImageProviderErrorCode::Unknown,
            }
        );
    }

    #[tokio::test]
    async fn openai_hosted_image_executor_normalizes_fake_response()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "id": "resp_img_1",
            "output": [
                {
                    "type": "message",
                    "content": [{"type": "output_text", "text": "Provider caption"}]
                },
                {
                    "type": "image_generation_call",
                    "id": "ig_1",
                    "result": "data:image/png;base64,aGVsbG8=",
                    "revised_prompt": "draw a small red kite in watercolor"
                }
            ]
        });
        let (base_url, handle) = spawn_openai_image_stub(response, seen.clone()).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);

        let output = client
            .execute_image_generation(image_executor_request_json(hosted_openai_plan_json()))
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
        assert_eq!(output.provider_text.as_deref(), Some("Provider caption"));
        assert!(matches!(
            output.revised_prompt,
            RevisedPromptDisposition::Revised { .. }
        ));
        assert!(matches!(
            output.native_metadata,
            ProviderImageMetadata::OpenAi(OpenAiImageMetadata {
                response_id: Some(_),
                image_generation_call_id: Some(_),
                ..
            })
        ));
        assert!(matches!(
            output.warnings.as_slice(),
            [ImageGenerationWarning::ProviderReturnedFewerImages { .. }]
        ));

        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured OpenAI image request");
        assert_eq!(body["model"], "gpt-4.1-mini");
        assert_eq!(body["tools"][0]["type"], "image_generation");
        assert_eq!(body["tools"][0]["model"], "gpt-image-2.6-sunburst");
        assert_eq!(body["tools"][0]["size"], "1536x1024");
        assert_eq!(body["tools"][0]["quality"], "low");
        assert_eq!(body["tools"][0]["output_format"], "png");
        assert_eq!(body["tool_choice"], "required");
        assert!(
            body["instructions"]
                .as_str()
                .is_some_and(|value| value.contains("Never reply in text"))
        );
        assert_eq!(body.get("stream").and_then(Value::as_bool), Some(false));

        handle.abort();
        Ok(())
    }

    #[tokio::test]
    async fn azure_openai_hosted_image_uses_deployment_header_and_omits_tool_model()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_headers = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "id": "resp_img_azure",
            "output": [{
                "type": "image_generation_call",
                "id": "ig_azure",
                "result": "data:image/png;base64,aGVsbG8="
            }]
        });
        let (base_url, handle) =
            spawn_openai_image_stub_with_headers(response, seen.clone(), seen_headers.clone())
                .await;
        let client =
            OpenAiClient::new_with_base_url("azure-key".to_string(), format!("{base_url}/openai"))
                .with_azure_openai_wire(AzureOpenAiWireConfig {
                    image_generation_deployment: Some("gpt-image-2".to_string()),
                    image_generation_api_version: "preview".to_string(),
                });
        let mut request = image_executor_request_json(hosted_openai_plan_json());
        request.model = "gpt-5.5".to_string();

        let output = client.execute_image_generation(request).await?;

        assert!(matches!(
            output.terminal_observation,
            ImageProviderTerminalObservation::Generated
        ));
        let headers = seen_headers.lock().expect("seen headers mutex");
        let headers = headers.first().expect("captured Azure image headers");
        assert_eq!(
            headers.get("api-key").and_then(|v| v.to_str().ok()),
            Some("azure-key")
        );
        assert!(headers.get("authorization").is_none());
        assert_eq!(
            headers
                .get("x-ms-oai-image-generation-deployment")
                .and_then(|v| v.to_str().ok()),
            Some("gpt-image-2")
        );
        assert_eq!(
            headers.get("api_version").and_then(|v| v.to_str().ok()),
            Some("preview")
        );
        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured Azure image request");
        assert_eq!(body["model"], "gpt-5.5");
        assert_eq!(body["tools"][0]["type"], "image_generation");
        assert!(
            !body["tools"][0]
                .as_object()
                .expect("tool object")
                .contains_key("model"),
            "Azure Responses image generation selects the image deployment via header"
        );
        assert_eq!(body["stream"], false);
        assert_eq!(body["store"], false);

        handle.abort();
        Ok(())
    }

    #[tokio::test]
    async fn azure_openai_hosted_image_requires_image_generation_deployment()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = OpenAiClient::new_with_base_url(
            "azure-key".to_string(),
            "http://127.0.0.1:1/openai".to_string(),
        )
        .with_azure_openai_wire(AzureOpenAiWireConfig::default());

        let err = match client
            .execute_image_generation(image_executor_request_json(hosted_openai_plan_json()))
            .await
        {
            Ok(_) => panic!("missing Azure image deployment should fail before HTTP"),
            Err(err) => err,
        };

        assert!(matches!(
            err,
            LlmError::InvalidConfig { message }
                if message.contains("image_generation_deployment")
        ));
        Ok(())
    }

    #[tokio::test]
    async fn chatgpt_backend_hosted_image_executor_sets_store_false()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = [
            r#"data: {"type":"response.output_item.added","item":{"id":"ig_1","type":"image_generation_call","status":"in_progress"}}"#,
            r#"data: {"type":"response.output_item.done","item":{"id":"ig_1","type":"image_generation_call","status":"completed","result":"data:image/png;base64,aGVsbG8="}}"#,
            r#"data: {"type":"response.completed","response":{"id":"resp_image","output":[]}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n");
        let (base_url, handle) = spawn_chatgpt_stub_server(payload, seen.clone()).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url)
            .with_chatgpt_backend_wire();

        let output = client
            .execute_image_generation(image_executor_request_json(hosted_openai_plan_json()))
            .await?;

        assert!(matches!(
            output.terminal_observation,
            ImageProviderTerminalObservation::Generated
        ));
        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured ChatGPT image request");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert_eq!(body["tool_choice"], "required");

        handle.abort();
        Ok(())
    }

    #[tokio::test]
    async fn chatgpt_backend_hosted_image_executor_surfaces_stream_error_events()
    -> Result<(), Box<dyn std::error::Error>> {
        let cases = [
            (
                "error event",
                r#"data: {"type":"error","error":{"code":"rate_limit_exceeded","message":"too many images"}}"#,
                None,
                "rate_limit_exceeded",
                "too many images",
            ),
            (
                "response.error event",
                r#"data: {"type":"response.error","response":{"id":"resp_error","error":{"code":"invalid_request_error","message":"bad image request"}}}"#,
                Some("resp_error"),
                "invalid_request_error",
                "bad image request",
            ),
        ];

        for (name, event, expected_response_id, expected_code, expected_message) in cases {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let payload = [event, "data: [DONE]", ""].join("\n");
            let (base_url, handle) = spawn_chatgpt_stub_server(payload, seen).await;
            let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url)
                .with_chatgpt_backend_wire();

            let output = client
                .execute_image_generation(image_executor_request_json(hosted_openai_plan_json()))
                .await
                .unwrap_or_else(|err| {
                    panic!("{name} should return provider failure output: {err}")
                });

            assert!(matches!(
                output.terminal_observation,
                ImageProviderTerminalObservation::ProviderNativeError { .. }
            ));
            assert!(output.images.is_empty());
            assert!(matches!(
                output.native_metadata,
                ProviderImageMetadata::OpenAi(OpenAiImageMetadata {
                    response_id,
                    ..
                }) if response_id.as_deref() == expected_response_id
            ));
            assert!(matches!(
                output.warnings.as_slice(),
                [ImageGenerationWarning::ProviderExecutionFailed { message }]
                    if message.contains(expected_code) && message.contains(expected_message)
            ));

            handle.abort();
        }

        Ok(())
    }

    #[tokio::test]
    async fn openai_images_api_executor_sends_output_options()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "created": 1713833628,
            "data": [{"b64_json": "data:image/png;base64,aGVsbG8="}]
        });
        let (base_url, handle) = spawn_openai_image_stub(response, seen.clone()).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let mut request = image_executor_request_json(images_api_openai_plan_json());
        request.model = "gpt-image-2".to_string();

        let output = client.execute_image_generation(request).await?;

        assert!(matches!(
            output.terminal_observation,
            ImageProviderTerminalObservation::Generated
        ));
        assert_eq!(
            (output.images[0].width, output.images[0].height),
            (1536, 1024)
        );
        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured OpenAI image request");
        assert_eq!(body["model"], "gpt-image-2");
        assert_eq!(body["size"], "1536x1024");
        assert_eq!(body["quality"], "low");
        assert_eq!(body["output_format"], "png");

        handle.abort();
        Ok(())
    }

    #[tokio::test]
    async fn openai_image_executor_sends_provider_params() -> Result<(), Box<dyn std::error::Error>>
    {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "id": "resp_img_1",
            "output": [{"type": "image_generation_call", "id": "ig_1", "result": "aGVsbG8="}]
        });
        let (base_url, handle) = spawn_openai_image_stub(response, seen.clone()).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let mut plan = hosted_openai_plan_json();
        plan["provider_plan"]["provider_params"] = serde_json::json!({
            "background": "opaque",
            "output_compression": 72,
            "moderation": "low",
            "action": "generate"
        });

        client
            .execute_image_generation(image_executor_request_json(plan))
            .await?;

        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured OpenAI image request");
        assert_eq!(body["tools"][0]["background"], "opaque");
        assert_eq!(body["tools"][0]["output_compression"], 72);
        assert_eq!(body["tools"][0]["moderation"], "low");
        assert_eq!(body["tools"][0]["action"], "generate");

        handle.abort();
        Ok(())
    }

    #[tokio::test]
    async fn openai_hosted_image_executor_sends_web_search_and_reasoning()
    -> Result<(), Box<dyn std::error::Error>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let response = serde_json::json!({
            "id": "resp_img_1",
            "output": [{"type": "image_generation_call", "id": "ig_1", "result": "aGVsbG8="}]
        });
        let (base_url, handle) = spawn_openai_image_stub(response, seen.clone()).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let mut plan = hosted_openai_plan_json();
        plan["provider_plan"]["provider_params"] = serde_json::json!({
            "reasoning_effort": "xhigh",
            "web_search": {
                "search_context_size": "low",
                "external_web_access": false,
                "filters": { "allowed_domains": ["example.com"] },
                "return_token_budget": "default"
            }
        });

        client
            .execute_image_generation(image_executor_request_json(plan))
            .await?;

        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured OpenAI image request");
        assert_eq!(body["reasoning"]["effort"], "xhigh");
        assert_eq!(body["tools"][0]["type"], "web_search");
        assert_eq!(body["tools"][0]["search_context_size"], "low");
        assert_eq!(body["tools"][0]["external_web_access"], false);
        assert_eq!(
            body["tools"][0]["filters"]["allowed_domains"][0],
            "example.com"
        );
        assert_eq!(body["tools"][1]["type"], "image_generation");
        assert_eq!(body["tools"][1]["model"], "gpt-image-2.6-sunburst");

        handle.abort();
        Ok(())
    }

    #[tokio::test]
    async fn openai_hosted_image_web_search_boolean_and_null_shapes()
    -> Result<(), Box<dyn std::error::Error>> {
        for (web_search, expect_search_tool) in [
            (serde_json::json!(true), true),
            (serde_json::json!({}), true),
            (serde_json::json!(false), false),
            (serde_json::Value::Null, false),
        ] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let response = serde_json::json!({
                "id": "resp_img_1",
                "output": [{"type": "image_generation_call", "id": "ig_1", "result": "aGVsbG8="}]
            });
            let (base_url, handle) = spawn_openai_image_stub(response, seen.clone()).await;
            let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
            let mut plan = hosted_openai_plan_json();
            plan["provider_plan"]["provider_params"] = serde_json::json!({
                "web_search": web_search
            });

            client
                .execute_image_generation(image_executor_request_json(plan))
                .await?;

            let bodies = seen.lock().expect("seen mutex");
            let body = bodies.first().expect("captured OpenAI image request");
            let tools = body["tools"].as_array().expect("tools array");
            if expect_search_tool {
                assert_eq!(tools.len(), 2);
                assert_eq!(tools[0]["type"], "web_search");
                assert_eq!(tools[1]["type"], "image_generation");
            } else {
                assert_eq!(tools.len(), 1);
                assert_eq!(tools[0]["type"], "image_generation");
            }
            handle.abort();
        }
        Ok(())
    }

    #[test]
    fn test_request_uses_responses_api_endpoint_format() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        );

        let body = client.build_request_body(&request).expect("build request");

        // Should have "input" not "messages"
        assert!(body.get("input").is_some(), "should have 'input' field");
        assert!(
            body.get("messages").is_none(),
            "should NOT have 'messages' field"
        );
        assert_eq!(
            body.get("store").and_then(Value::as_bool),
            Some(false),
            "Responses requests should not store provider-side copies by default"
        );

        // Should include reasoning.encrypted_content
        let include = body.get("include").expect("should have include");
        let include_arr = include.as_array().expect("include should be array");
        assert!(
            include_arr
                .iter()
                .any(|v| v.as_str() == Some("reasoning.encrypted_content")),
            "should include reasoning.encrypted_content"
        );
    }

    #[test]
    fn openai_prompt_cache_knobs_are_explicit_and_store_defaults_false() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.store = Some(true);
            t.prompt_cache_key = Some("tenant-a:stable-prefix".to_string());
            t.prompt_cache_retention = Some(OpenAiPromptCacheRetention::TwentyFourHours);
        });

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["store"], true);
        assert_eq!(body["prompt_cache_key"], "tenant-a:stable-prefix");
        assert_eq!(body["prompt_cache_retention"], "24h");

        let default_body = client
            .build_request_body(&LlmRequest::new(
                "gpt-5.4",
                vec![Message::User(UserMessage::text("Hello".to_string()))],
            ))
            .expect("build default request");
        assert_eq!(default_body["store"], false);
        assert!(default_body.get("prompt_cache_key").is_none());
        assert!(default_body.get("prompt_cache_retention").is_none());
    }

    #[test]
    fn gpt_56_advanced_responses_params_lower_together() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::Max);
            tag.reasoning_mode = Some(OpenAiReasoningMode::Pro);
            tag.reasoning_context = Some(OpenAiReasoningContext::AllTurns);
            tag.text_verbosity = Some(OpenAiTextVerbosity::High);
            tag.prompt_cache_key = Some("meerkat:session:stable".to_string());
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Implicit),
                ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
            });
        });

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["reasoning"]["effort"], "max");
        assert_eq!(body["reasoning"]["mode"], "pro");
        assert_eq!(body["reasoning"]["context"], "all_turns");
        assert_eq!(body["text"]["verbosity"], "high");
        assert_eq!(body["prompt_cache_key"], "meerkat:session:stable");
        assert_eq!(
            body["prompt_cache_options"],
            serde_json::json!({"mode": "implicit", "ttl": "30m"})
        );
        assert!(
            !body.to_string().contains("prompt_cache_breakpoint"),
            "implicit mode must leave breakpoint placement to OpenAI"
        );
    }

    /// GPT-5.6 and later accept a 12-hour minimum cache lifetime. It lowers
    /// as the request-level `prompt_cache_options.ttl`, which OpenAI applies
    /// to the implicit breakpoint and to every explicit breakpoint without
    /// its own `ttl`. Meerkat's breakpoint markers carry no `ttl`, so the
    /// input items are the same bytes under either lifetime, and the
    /// authored cache evidence records the 12-hour lifetime.
    #[test]
    fn twelve_hour_prompt_cache_ttl_lowers_as_the_request_level_ttl() {
        let client = OpenAiClient::new("test-key".to_string());
        let messages = vec![
            Message::System(meerkat_core::SystemMessage::new("Stable instructions")),
            Message::User(UserMessage::text("Hello".to_string())),
        ];
        let with_cache = |model: &str, mode: OpenAiPromptCacheMode, ttl: OpenAiPromptCacheTtl| {
            LlmRequest::new(model, messages.clone()).with_openai_tag_merge(|tag| {
                tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                    mode: Some(mode),
                    ttl: Some(ttl),
                });
            })
        };

        let explicit = with_cache(
            "gpt-5.6-sol",
            OpenAiPromptCacheMode::Explicit,
            OpenAiPromptCacheTtl::TwelveHours,
        );
        let body = client
            .build_request_body(&explicit)
            .expect("GPT-5.6 accepts the 12h TTL");
        assert_eq!(
            body["prompt_cache_options"],
            serde_json::json!({"mode": "explicit", "ttl": "12h"})
        );
        let thirty_minutes = client
            .build_request_body(&with_cache(
                "gpt-5.6-sol",
                OpenAiPromptCacheMode::Explicit,
                OpenAiPromptCacheTtl::ThirtyMinutes,
            ))
            .expect("GPT-5.6 accepts the 30m TTL");
        assert_eq!(
            thirty_minutes["prompt_cache_options"],
            serde_json::json!({"mode": "explicit", "ttl": "30m"})
        );
        assert!(
            body.to_string().contains("prompt_cache_breakpoint"),
            "explicit mode authors breakpoints"
        );
        assert_eq!(
            body["input"], thirty_minutes["input"],
            "the lifetime never changes the input items or their breakpoint markers"
        );
        assert!(
            !body["input"].to_string().contains("ttl"),
            "breakpoint markers carry no ttl of their own"
        );
        let claims = client
            .authored_cache_breakpoints(&explicit, &explicit.messages)
            .expect("authored breakpoints");
        assert!(!claims.is_empty(), "explicit mode claims its breakpoints");
        assert!(
            claims
                .iter()
                .all(|claim| claim.ttl() == meerkat_core::ProviderCacheTtl::TwelveHours),
            "the evidence records the 12h lifetime: {claims:?}"
        );

        let implicit = client
            .build_request_body(&with_cache(
                "gpt-6-astra",
                OpenAiPromptCacheMode::Implicit,
                OpenAiPromptCacheTtl::TwelveHours,
            ))
            .expect("GPT-6 accepts the 12h TTL");
        assert_eq!(
            implicit["prompt_cache_options"],
            serde_json::json!({"mode": "implicit", "ttl": "12h"})
        );
    }

    /// A cataloged model without GPT-5.6-and-later prompt caching refuses the
    /// 12-hour TTL with a typed error naming the model and the value, before
    /// any request is sent.
    #[test]
    fn twelve_hour_prompt_cache_ttl_is_refused_typed_on_older_models() {
        let client = OpenAiClient::new("test-key".to_string());
        for model in ["gpt-5.5", "gpt-5.5-pro", "gpt-5.4"] {
            let request = LlmRequest::new(
                model,
                vec![Message::User(UserMessage::text("Hello".to_string()))],
            )
            .with_openai_tag_merge(|tag| {
                tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                    mode: None,
                    ttl: Some(OpenAiPromptCacheTtl::TwelveHours),
                });
            });
            let Err(LlmError::InvalidRequest { message }) = client.build_request_body(&request)
            else {
                panic!("{model} must refuse the 12h prompt-cache TTL");
            };
            assert!(
                message.contains(&format!("'{model}'"))
                    && message.contains("prompt cache TTL '12h'"),
                "{message}"
            );
        }
    }

    #[test]
    fn older_catalog_model_rejects_gpt_56_advanced_params() {
        let client = OpenAiClient::new("test-key".to_string());

        let pro = LlmRequest::new(
            "gpt-5.5",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| tag.reasoning_mode = Some(OpenAiReasoningMode::Pro));
        assert!(matches!(
            client.build_request_body(&pro),
            Err(LlmError::InvalidRequest { .. })
        ));

        let context = LlmRequest::new(
            "gpt-5.5",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.reasoning_context = Some(OpenAiReasoningContext::AllTurns);
        });
        assert!(matches!(
            client.build_request_body(&context),
            Err(LlmError::InvalidRequest { .. })
        ));

        let cache = LlmRequest::new(
            "gpt-5.5",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Explicit),
                ttl: None,
            });
        });
        assert!(matches!(
            client.build_request_body(&cache),
            Err(LlmError::InvalidRequest { .. })
        ));

        let enabled = LlmRequest::new(
            "gpt-5.5",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_enabled = Some(true);
        });
        assert!(matches!(
            client.build_request_body(&enabled),
            Err(LlmError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn encoded_cache_body_indexes_exact_input_prefixes() {
        for input in [
            serde_json::json!([]),
            serde_json::json!([
                {"content": "λ\n🧩\t\"input\":[]"},
                {"arguments": "{\"n\":-0.0}"},
                {"output": [{"input": [null, false, 1, -0.0]}]},
            ]),
        ] {
            let body = serde_json::json!({
                "model": "fixture",
                "input": input,
                "tools": [{"parameters": {"input": []}}],
                "include": ["reasoning.encrypted_content"],
            });
            let (bytes, offsets) = OpenAiClient::encode_cache_body(&body).unwrap();
            assert_eq!(bytes, serde_json::to_vec(&body).unwrap());
            let items = input.as_array().unwrap();
            assert_eq!(offsets.len(), items.len() + 1);
            for (count, &end) in offsets.iter().enumerate() {
                let array = serde_json::to_vec(&items[..count]).unwrap();
                assert_eq!(&bytes[offsets[0]..end], &array[1..array.len() - 1]);
            }
        }
    }

    #[test]
    fn rendered_cache_prefix_keeps_missing_tools_null_and_empty_tools_distinct() {
        for tools in [None, Some(Value::Null), Some(serde_json::json!([]))] {
            let mut body = serde_json::json!({"input": [], "model": "fixture"});
            if let Some(value) = &tools {
                body["tools"] = value.clone();
            }
            let (head, tail) =
                OpenAiClient::cache_prefix_envelope(body, SystemMessageMode::IncludeInInput)
                    .unwrap();
            let prefix: Value = serde_json::from_slice(&[head, tail].concat()).unwrap();
            assert_eq!(prefix.get("tools"), Some(&tools.unwrap_or(Value::Null)));
        }
    }

    #[test]
    fn rendered_cache_prefix_encloses_exact_input_bytes_in_both_system_modes() {
        let body = serde_json::json!({
            "model": "fixture",
            "instructions": "λ\n\"input\":[]",
            "tools": [{"type": "function", "parameters": {"properties": {"input": []}}}],
            "prompt_cache_options": {"mode": "explicit", "ttl": "30m"},
            "input": [
                {"role": "user", "content": "🍏\n\t"},
                {"type": "function_call", "arguments": "{\"n\":1}"},
                {"type": "function_call_output", "output": "done"}
            ]
        });
        let inputs = body["input"].as_array().unwrap();
        for (mode, renderer) in [
            (
                SystemMessageMode::IncludeInInput,
                "responses_full_replay_input_system_v1",
            ),
            (
                SystemMessageMode::ExtractToInstructions,
                "responses_full_replay_instructions_v1",
            ),
        ] {
            let (head, tail) = OpenAiClient::cache_prefix_envelope(body.clone(), mode).unwrap();
            for count in 0..=inputs.len() {
                let prefix = &inputs[..count];
                let expected = serde_json::json!({
                    "renderer_mode": renderer,
                    "model": body["model"],
                    "instructions": body["instructions"],
                    "tools": body["tools"],
                    "tool_choice": null,
                    "parallel_tool_calls": null,
                    "prompt_cache_key": null,
                    "prompt_cache_retention": null,
                    "prompt_cache_options": body["prompt_cache_options"],
                    "input": prefix,
                });
                let array = serde_json::to_vec(prefix).unwrap();
                let actual =
                    [head.as_slice(), &array[1..array.len() - 1], tail.as_slice()].concat();
                assert_eq!(actual, serde_json::to_vec(&expected).unwrap());
            }
        }
    }

    #[test]
    fn explicit_cache_mode_authors_append_monotone_responses_breakpoints() {
        let client = OpenAiClient::new("test-key".to_string());
        let first_request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_retention = Some(OpenAiPromptCacheRetention::TwentyFourHours);
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Explicit),
                ttl: None,
            });
        });
        let first_body = client
            .build_request_body(&first_request)
            .expect("build first request");
        let mut second_request = first_request;
        second_request
            .messages
            .push(Message::User(UserMessage::text("Again".to_string())));
        let second_body = client
            .build_request_body(&second_request)
            .expect("build growing request");

        assert_eq!(first_body["prompt_cache_retention"], "24h");
        assert_eq!(
            first_body["prompt_cache_options"],
            serde_json::json!({"mode": "explicit"})
        );
        assert_eq!(
            first_body["input"][0]["content"][0]["prompt_cache_breakpoint"],
            serde_json::json!({"mode": "explicit"})
        );
        assert_eq!(
            first_body["input"][0], second_body["input"][0],
            "growing a conversation must not mutate an earlier marked prefix"
        );
        assert_eq!(
            second_body["input"][1]["content"][0]["prompt_cache_breakpoint"],
            serde_json::json!({"mode": "explicit"})
        );
    }

    #[test]
    fn implicit_anchor_keeps_unmarked_parts_and_skips_empty_tool_outputs() {
        use meerkat_core::CacheBreakpointBoundary::TranscriptAfter;
        let messages = [
            Message::User(UserMessage::text("start")),
            Message::SystemNotice(SystemNoticeMessage::new(
                meerkat_core::SystemNoticeKind::Generic,
                "completed",
            )),
            Message::tool_results(vec![
                ToolResult::new("a".into(), "first".into(), false),
                ToolResult::new("b".into(), "second".into(), false),
                ToolResult::new("c".into(), String::new(), false),
            ]),
        ];
        for anchor_message in [None, Some(0), Some(1), Some(2)] {
            let (items, _, boundaries) = OpenAiClient::convert_to_responses_input_with_system_mode(
                &messages,
                SystemMessageMode::IncludeInInput,
                ResponsesCacheBreakpoints::ImplicitWithTurnAnchor { anchor_message },
                false,
                None,
                ResponsesCallIdMode::FullReplay,
                None,
            )
            .unwrap();
            assert_eq!(items[4]["output"], "");
            for (index, row) in items[..4].iter().enumerate() {
                let part = &row[if index < 2 { "content" } else { "output" }][0];
                assert_eq!(part["type"], "input_text");
                assert_eq!(
                    part.get("prompt_cache_breakpoint").is_some(),
                    anchor_message.is_some_and(|anchor| index == [0, 1, 3][anchor])
                );
            }
            let expected = anchor_message.map(|anchor| {
                (
                    TranscriptAfter {
                        message_count: (anchor + 1) as u64,
                    },
                    [1, 2, 5][anchor],
                )
            });
            assert_eq!(boundaries, expected.as_slice());
        }
    }

    #[test]
    fn implicit_sizing_matches_dispatch_with_a_late_marked_batch() {
        let client = OpenAiClient::new("test-key".into());
        let mut history = vec![Message::User(UserMessage::text("check\n🌍")); 16];
        let ids = ["x".repeat(80), "call_b".to_owned()];
        let calls = ids.each_ref().map(|id| AssistantBlock::ToolUse {
            id: id.clone(),
            name: "inspect".into(),
            args: RawValue::from_string(r#"{ "key": "value" }"#.into()).unwrap(),
            meta: None,
        });
        history.extend([
            Message::BlockAssistant(BlockAssistantMessage::new(
                calls.into(),
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![
                ToolResult::new(ids[0].clone(), "quoted \"line\"\r\n".repeat(512), false),
                ToolResult::new(ids[1].clone(), String::new(), false),
            ]),
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: "done".into(),
                    meta: None,
                }],
                StopReason::EndTurn,
            )),
            Message::User(UserMessage::text("continue")),
        ]);
        let mut request = LlmRequest::new("gpt-6-astra", history).with_openai_tag_merge(|tag| {
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Implicit),
                ttl: None,
            });
        });
        let continuity = client.continuity_target();
        let lower = |sizing: Option<&mut Vec<u8>>| {
            client
                .lower_request_body_as(
                    &request,
                    Some(&continuity),
                    ResponsesCallIdMode::FullReplay,
                    sizing,
                )
                .unwrap()
        };
        let dispatch = lower(None);
        let mut items = Vec::new();
        let sized = lower(Some(&mut items));
        let input = serde_json::to_vec(&dispatch.body["input"]).unwrap();
        assert_eq!(items, &input[1..input.len() - 1]);
        assert_eq!(sized.boundaries, dispatch.boundaries);
        assert!(dispatch.body["input"][18]["output"][0]["prompt_cache_breakpoint"].is_object());
        assert_eq!(dispatch.body["input"][19]["output"], "");
        let bytes = serde_json::to_vec(&dispatch.body).unwrap();
        let pressure = client.request_pressure(&request).unwrap().unwrap();
        assert_eq!(pressure.encoded_bytes, bytes.len() as u64);
        assert_eq!(
            pressure.lowered_request_provenance,
            Some(meerkat_core::LoweredRequestProvenance::from_body(
                Provider::OpenAI,
                meerkat_core::LoweredRequestEncoding::OpenAiResponsesJson,
                &bytes,
            ))
        );

        // Validation after input lowering must still reject the request.
        request.tool_choice = ToolChoice::Required;
        assert!(client.request_pressure(&request).is_err());
        assert!(client.build_request_body(&request).is_err());
    }

    #[test]
    fn explicit_cache_boundaries_count_rendered_items_in_a_tool_batch() {
        use meerkat_core::CacheBreakpointBoundary::{SystemProfilePrefix, TranscriptAfter};
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![
                Message::System(meerkat_core::SystemMessage::new("Instructions")),
                Message::tool_results(vec![
                    ToolResult::new("call_a".into(), "first".into(), false),
                    ToolResult::new("call_b".into(), "second".into(), false),
                ]),
                Message::User(UserMessage::text("Continue")),
            ],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Explicit),
                ttl: None,
            });
        });
        let lowered = client
            .lower_request_body_as(
                &request,
                Some(&client.continuity_target()),
                ResponsesCallIdMode::FullReplay,
                None,
            )
            .unwrap();
        assert_eq!(
            lowered.boundaries,
            [
                (SystemProfilePrefix { message_count: 1 }, 1),
                (TranscriptAfter { message_count: 2 }, 3),
                (TranscriptAfter { message_count: 3 }, 4),
            ]
        );
        assert!(lowered.body["input"][2]["output"][0]["prompt_cache_breakpoint"].is_object());
        assert_eq!(
            client
                .authored_cache_breakpoints(&request, &request.messages)
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn explicit_responses_marks_final_supported_multimodal_part() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Text {
                    text: "describe this".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "iVBOR...".into(),
                },
            ]))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Explicit),
                ttl: None,
            });
        });

        let body = client.build_request_body(&request).expect("build request");
        assert!(
            body["input"][0]["content"][0]
                .get("prompt_cache_breakpoint")
                .is_none()
        );
        assert_eq!(
            body["input"][0]["content"][1]["prompt_cache_breakpoint"],
            serde_json::json!({"mode": "explicit"}),
            "the marker belongs on the final supported multimodal part"
        );
    }

    #[test]
    fn explicit_responses_authors_system_prefix_and_handles_empty_tail_tool_results() {
        let client = OpenAiClient::new("test-key".to_string());
        let explicit = |messages| {
            LlmRequest::new("gpt-5.6-sol", messages).with_openai_tag_merge(|tag| {
                tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                    mode: Some(OpenAiPromptCacheMode::Explicit),
                    ttl: None,
                });
            })
        };

        let system_only = client
            .build_request_body(&explicit(vec![Message::System(
                meerkat_core::SystemMessage::new("system only"),
            )]))
            .expect("explicit system-prefix breakpoint is valid");
        assert_eq!(
            system_only["input"][0]["content"][0]["prompt_cache_breakpoint"],
            serde_json::json!({"mode": "explicit"})
        );

        let tool_results = client
            .build_request_body(&explicit(vec![
                Message::User(UserMessage::text("run tools".to_string())),
                Message::tool_results(vec![
                    ToolResult::new(
                        "call-1".to_string(),
                        "large stable output".to_string(),
                        false,
                    ),
                    ToolResult::new("call-2".to_string(), String::new(), false),
                ]),
            ]))
            .expect("parallel tool results");
        assert_eq!(
            tool_results["input"][1]["output"][0]["prompt_cache_breakpoint"],
            serde_json::json!({"mode":"explicit"}),
            "an empty final result must fall back to the last cacheable result"
        );
        assert!(
            tool_results["input"][2]["output"]
                .to_string()
                .find("prompt_cache_breakpoint")
                .is_none()
        );
    }

    #[test]
    fn durable_cache_disable_overrides_conflicting_cache_fields() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_enabled = Some(false);
            tag.prompt_cache_key = Some("identity:must-not-leak".to_string());
            tag.prompt_cache_retention = Some(OpenAiPromptCacheRetention::InMemory);
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Implicit),
                ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
            });
        });

        let body = client
            .build_request_body(&request)
            .expect("disable must ignore inactive conflicting cache fields");
        assert!(body.get("prompt_cache_key").is_none());
        assert!(body.get("prompt_cache_retention").is_none());
        assert_eq!(
            body["prompt_cache_options"],
            serde_json::json!({"mode":"explicit"})
        );
    }

    #[test]
    fn gpt_56_rejects_in_memory_legacy_cache_retention() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_retention = Some(OpenAiPromptCacheRetention::InMemory);
        });

        assert!(matches!(
            client.build_request_body(&request),
            Err(LlmError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn empty_prompt_cache_options_use_api_defaults() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.prompt_cache_options = Some(OpenAiPromptCacheOptions::default());
        });
        let body = client.build_request_body(&request).expect("build request");
        assert_eq!(body["prompt_cache_options"], serde_json::json!({}));
    }

    #[test]
    fn gpt_56_rejects_legacy_responses_sampling_fields() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-luna",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.seed = Some(42);
            tag.frequency_penalty = Some(0.5);
            tag.presence_penalty = Some(0.5);
        });

        assert!(matches!(
            client.build_request_body(&request),
            Err(LlmError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn openai_continuation_uses_previous_response_id_and_new_turn_only() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("old question".to_string())),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Text {
                        text: "old answer".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAiResponse {
                            response_id: "resp_previous".to_string(),
                        })),
                    }],
                    StopReason::EndTurn,
                )),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        )
        .with_openai_tag_merge(|t| t.store = Some(true));

        let client = client.having_received(&request.messages);
        let (body, plan) = client
            .build_request_body_with_continuation(&request)
            .expect("build continuation request");

        assert_eq!(
            plan.expect("continuation plan").previous_response_id,
            "resp_previous"
        );
        assert_eq!(body["store"], true);
        assert_eq!(body["previous_response_id"], "resp_previous");
        let input = body["input"].as_array().expect("input array");
        assert_eq!(input.len(), 1);
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[0]["content"], "new question");
    }

    #[test]
    fn chatgpt_backend_continuation_preserves_full_request_instructions() {
        let client = OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire();
        let request = LlmRequest::new(
            "gpt-5.5",
            vec![
                Message::System(meerkat_core::SystemMessage::new(
                    "You are a careful assistant.".to_string(),
                )),
                Message::User(UserMessage::text("old question".to_string())),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Text {
                        text: "old answer".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAiResponse {
                            response_id: "resp_previous".to_string(),
                        })),
                    }],
                    StopReason::EndTurn,
                )),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        )
        .with_openai_tag_merge(|t| t.store = Some(true));

        let client = client.having_received(&request.messages);
        let (body, plan) = client
            .build_request_body_with_continuation(&request)
            .expect("build continuation request");

        assert_eq!(
            plan.expect("continuation plan").previous_response_id,
            "resp_previous"
        );
        assert_eq!(body["store"], true);
        assert_eq!(body["previous_response_id"], "resp_previous");
        assert_eq!(body["instructions"], "You are a careful assistant.");
        let input = body["input"].as_array().expect("input array");
        assert_eq!(input.len(), 1);
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[0]["content"], "new question");
    }

    #[test]
    fn ordered_system_messages_remain_interleaved_on_standard_responses_wire() {
        let client = OpenAiClient::new("test-key".to_string());
        let messages = vec![
            Message::User(UserMessage::text("work")),
            Message::System(meerkat_core::SystemMessage::new("")),
            Message::User(UserMessage::text("continue")),
            Message::System(meerkat_core::SystemMessage::new(" \t ")),
            Message::System(meerkat_core::SystemMessage::new("duplicate")),
            Message::System(meerkat_core::SystemMessage::new("duplicate")),
        ];
        let request = LlmRequest::new("gpt-5.6-sol", messages.clone());

        let body = client.build_request_body(&request).expect("build request");
        assert_eq!(request.messages, messages);
        let input = body["input"].as_array().expect("input array");
        assert_eq!(input.len(), 6);
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[0]["content"], "work");
        assert_eq!(input[1]["role"], "system");
        assert_eq!(input[1]["content"], "");
        assert_eq!(input[2]["role"], "user");
        assert_eq!(input[2]["content"], "continue");
        assert_eq!(input[3]["role"], "system");
        assert_eq!(input[3]["content"], " \t ");
        assert_eq!(input[4]["role"], "system");
        assert_eq!(input[4]["content"], "duplicate");
        assert_eq!(input[5]["role"], "system");
        assert_eq!(input[5]["content"], "duplicate");
    }

    #[test]
    fn chatgpt_backend_rejects_unrepresentable_system_message_sequence() {
        let client = OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire();
        let messages = vec![
            Message::System(meerkat_core::SystemMessage::new("")),
            Message::User(UserMessage::text("work")),
            Message::System(meerkat_core::SystemMessage::new("late")),
        ];
        let request = LlmRequest::new("gpt-5.5", messages.clone());

        assert!(matches!(
            client.build_request_body(&request),
            Err(LlmError::InvalidInputShape { .. })
        ));
        assert_eq!(request.messages, messages);
    }

    #[test]
    fn chatgpt_backend_rejects_multiple_system_rows_without_aliasing_them() {
        let client = OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire();
        let request = LlmRequest::new(
            "gpt-5.5",
            vec![
                Message::System(meerkat_core::SystemMessage::new("a\n\nb")),
                Message::System(meerkat_core::SystemMessage::new("a")),
            ],
        );

        assert!(matches!(
            client.build_request_body(&request),
            Err(LlmError::InvalidInputShape { .. })
        ));
    }

    #[test]
    fn chatgpt_backend_distinguishes_absent_empty_and_whitespace_system_messages() {
        let client = OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire();

        let absent = client
            .build_request_body(&LlmRequest::new("gpt-5.5", Vec::new()))
            .expect("build absent-System request");
        assert_eq!(absent["instructions"], "You are a helpful assistant.");

        let empty = client
            .build_request_body(&LlmRequest::new(
                "gpt-5.5",
                vec![Message::System(meerkat_core::SystemMessage::new(""))],
            ))
            .expect("build empty-System request");
        assert_eq!(empty["instructions"], "");

        let whitespace = client
            .build_request_body(&LlmRequest::new(
                "gpt-5.5",
                vec![Message::System(meerkat_core::SystemMessage::new(" \t "))],
            ))
            .expect("build whitespace-System request");
        assert_eq!(whitespace["instructions"], " \t ");
    }

    #[test]
    fn openai_store_false_keeps_full_replay_without_previous_response_id() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("old question".to_string())),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Text {
                        text: "old answer".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAiResponse {
                            response_id: "resp_previous".to_string(),
                        })),
                    }],
                    StopReason::EndTurn,
                )),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        );

        let (body, plan) = client
            .build_request_body_with_continuation(&request)
            .expect("build request");

        assert!(plan.is_none());
        assert_eq!(body["store"], false);
        assert!(body.get("previous_response_id").is_none());
        assert_eq!(body["input"].as_array().expect("input array").len(), 3);
    }

    // -----------------------------------------------------------------------
    // A `store: true` continuation sends only the rows after the transcript's
    // last assistant step. A System row that entered the leading System
    // prefix after that step (an operator-instruction entry the request
    // places there, a fold's snapshot, a prompt update's new version) stands
    // before the step, so a continuation would never send it. Such a request
    // is replayed in full; the step it produces has seen the row, and the
    // chain resumes from there.
    // -----------------------------------------------------------------------

    fn continuation_time(seconds: u64) -> meerkat_core::types::MessageTimestamp {
        chrono::DateTime::<chrono::Utc>::UNIX_EPOCH
            + std::time::Duration::from_secs(1_700_000_000 + seconds)
    }

    fn system_row_at(text: &str, seconds: u64) -> Message {
        let mut row = meerkat_core::SystemMessage::new(text.to_string());
        row.created_at = continuation_time(seconds);
        Message::System(row)
    }

    fn stored_step_at(text: &str, response_id: &str, seconds: u64) -> Message {
        let mut step = BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: text.to_string(),
                meta: Some(Box::new(ProviderMeta::OpenAiResponse {
                    response_id: response_id.to_string(),
                })),
            }],
            StopReason::EndTurn,
        );
        step.created_at = continuation_time(seconds);
        Message::BlockAssistant(step)
    }

    /// The body and the plan of a `store: true` request over `messages`, on
    /// a client that received every step of them from its service.
    fn stored_continuation(
        client: OpenAiClient,
        messages: Vec<Message>,
    ) -> (Value, Option<OpenAiContinuationPlan>) {
        let request =
            LlmRequest::new("gpt-5.5", messages).with_openai_tag_merge(|t| t.store = Some(true));
        client
            .having_received(&request.messages)
            .build_request_body_with_continuation(&request)
            .expect("build request")
    }

    fn assert_replayed_in_full(
        what: &str,
        body: &Value,
        plan: Option<&OpenAiContinuationPlan>,
        texts: &[&str],
    ) {
        assert!(plan.is_none(), "{what}: a continuation was asked");
        assert!(body.get("previous_response_id").is_none(), "{what}: {body}");
        let rendered = body.to_string();
        for text in texts {
            assert!(
                rendered.contains(text),
                "{what}: the request does not carry {text:?}: {rendered}"
            );
        }
    }

    #[test]
    fn a_fork_without_its_parents_instruction_replays_its_own_prefix() {
        let prompt = system_row_at("Original prompt", 2);
        let question = Message::User(UserMessage::text("First question"));
        let step = stored_step_at("Answer", "resp_parent", 10);
        let client = OpenAiClient::new("test-key".into()).having_received(&[
            prompt.clone(),
            system_row_at("Parent-only instruction", 3),
            question.clone(),
            step.clone(),
        ]);
        let child = LlmRequest::new(
            "gpt-5.5",
            vec![
                prompt,
                question,
                step,
                Message::User(UserMessage::text("Fork question")),
            ],
        )
        .with_openai_tag_merge(|tag| tag.store = Some(true));
        let (body, plan) = client.build_request_body_with_continuation(&child).unwrap();
        assert_replayed_in_full(
            "fork",
            &body,
            plan.as_ref(),
            &["Original prompt", "First question", "Fork question"],
        );
        assert!(!body.to_string().contains("Parent-only instruction"));
    }

    #[test]
    fn a_changed_mid_conversation_instruction_is_replayed_but_a_new_suffix_row_is_sent_once() {
        let parent = vec![
            system_row_at("Original prompt", 1),
            Message::User(UserMessage::text("First question")),
            system_row_at("Parent's active instruction", 3),
            stored_step_at("Answer", "resp_mid", 10),
        ];
        let client = OpenAiClient::new("test-key".into()).having_received(&parent);
        let mut messages = parent;
        messages.push(system_row_at("Next instruction", 15));
        let mut request = LlmRequest::new("gpt-5.5", messages)
            .with_openai_tag_merge(|tag| tag.store = Some(true));
        let (body, plan) = client
            .build_request_body_with_continuation(&request)
            .unwrap();
        assert_eq!(plan.expect("continuation").replay_from_message_index, 4);
        assert_eq!(body["previous_response_id"], "resp_mid");
        assert!(body.get("instructions").is_none());
        assert_eq!(
            body["input"],
            serde_json::json!([
                {"type": "message", "role": "system", "content": "Next instruction"}
            ])
        );

        request.messages[2] = system_row_at("Inactive instruction in the fork", 3);
        let (body, plan) = client
            .build_request_body_with_continuation(&request)
            .unwrap();
        assert!(plan.is_none());
        assert!(body.get("previous_response_id").is_none());
        assert!(body.get("instructions").is_none());
        assert_eq!(
            body["input"],
            serde_json::json!([
                {"type": "message", "role": "system", "content": "Original prompt"},
                {"type": "message", "role": "user", "content": "First question"},
                {"type": "message", "role": "system", "content": "Inactive instruction in the fork"},
                {"type": "message", "role": "assistant", "content": "Answer"},
                {"type": "message", "role": "system", "content": "Next instruction"}
            ])
        );
    }

    #[tokio::test]
    async fn successful_stream_records_system_history_at_its_projected_positions() {
        let payload = [
            r#"data: {"type":"response.created","response":{"id":"resp_projected"}}"#,
            r#"data: {"type":"response.output_text.delta","delta":"Answer"}"#,
            r#"data: {"type":"response.completed","response":{"id":"resp_projected","status":"completed","output":[],"usage":{"input_tokens":3,"output_tokens":1}}}"#,
            "data: [DONE]",
            "",
        ].join("\n\n");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (base_url, server) =
            spawn_openai_stub_server_with_body(payload, Arc::clone(&seen)).await;
        let client = OpenAiClient::new_with_base_url("test-key".into(), base_url);
        let mut request = LlmRequest::new(
            "gpt-5.5",
            vec![
                Message::User(UserMessage::text("First question")),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Reasoning {
                        text: "Foreign reasoning".into(),
                        meta: Some(Box::new(ProviderMeta::Gemini {
                            thought_signature: "foreign".into(),
                        })),
                    }],
                    StopReason::EndTurn,
                )),
                system_row_at("Use short answers", 1),
                Message::User(UserMessage::text("Second question")),
            ],
        )
        .with_openai_tag_merge(|tag| tag.store = Some(true));

        let events = client.stream(&request).collect::<Vec<_>>().await;
        let mut answer = Vec::new();
        let mut completed = false;
        for event in events {
            match event.expect("read first response") {
                LlmEvent::TextDelta { delta, meta } => {
                    answer.push(AssistantBlock::Text { text: delta, meta });
                }
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { .. },
                } => completed = true,
                _ => {}
            }
        }
        assert!(completed);
        assert!(
            matches!(answer.as_slice(), [AssistantBlock::Text { text, meta }]
            if text == "Answer" && matches!(meta.as_deref(), Some(ProviderMeta::OpenAiResponse { response_id }) if response_id == "resp_projected"))
        );
        request
            .messages
            .push(Message::BlockAssistant(BlockAssistantMessage::new(
                answer,
                StopReason::EndTurn,
            )));
        request
            .messages
            .push(Message::User(UserMessage::text("Next question")));
        let projection = client
            .project_replay_request(&request.messages)
            .expect("project next request");
        let prepared = PreparedLlmRequest::from_projection(request, projection);
        let events = client.stream_prepared(&prepared).collect::<Vec<_>>().await;
        server.abort();
        assert!(events.iter().all(Result::is_ok));
        assert!(events.iter().any(|event| matches!(
            event,
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::Success { .. }
            })
        )));
        let bodies = seen.lock().expect("captured requests");
        assert_eq!(bodies.len(), 2);
        assert!(bodies[0].get("previous_response_id").is_none());
        assert_eq!(
            bodies[0]["input"],
            serde_json::json!([
                {"type": "message", "role": "user", "content": "First question"},
                {"type": "message", "role": "system", "content": "Use short answers"},
                {"type": "message", "role": "user", "content": "Second question"}
            ])
        );
        assert_eq!(bodies[1]["previous_response_id"], "resp_projected");
        assert_eq!(
            bodies[1]["input"],
            serde_json::json!([
                {"type": "message", "role": "user", "content": "Next question"}
            ])
        );
    }

    #[test]
    fn prepared_continuation_keeps_both_positive_and_missing_history_evidence() {
        let ledger = Arc::new(meerkat_core::OpenAiContinuityLedger::with_generation(1));
        let client = OpenAiClient::new("test-key".into()).with_continuity_ledger(ledger.clone());
        let history = vec![
            system_row_at("Original prompt", 1),
            stored_step_at("Answer", "resp_frozen", 10),
            Message::User(UserMessage::text("Next question")),
        ];
        let request = LlmRequest::new("gpt-5.5", history.clone())
            .with_openai_tag_merge(|tag| tag.store = Some(true));
        let issuer = client.continuity_issuer();
        let Message::BlockAssistant(step) = &history[1] else {
            panic!("expected a step")
        };
        ledger.record_step(&issuer, &step.blocks);
        let prepare = || {
            PreparedLlmRequest::from_projection(
                request.clone(),
                client.project_replay_request(&history).unwrap(),
            )
        };
        let planned = |prepared: &PreparedLlmRequest| {
            client
                .continuation_plan(
                    prepared.request(),
                    &client.decided_continuity(Some(prepared)),
                )
                .is_some()
        };
        let without_history = prepare();
        record_received_for_test(&ledger, &issuer, &history);
        let with_history = prepare();
        assert!(!planned(&without_history));
        assert!(planned(&with_history));
        record_received_for_test(
            &ledger,
            &issuer,
            &[stored_step_at("Another answer", "resp_other", 20)],
        );
        assert!(
            client
                .continuation_plan(&request, &client.continuity_target())
                .is_none()
        );
        assert!(planned(&with_history));
        assert!(!planned(&without_history));
    }

    #[test]
    fn openai_continuation_is_not_asked_when_a_placed_entry_is_newer_than_the_last_step() {
        // An entry applied at this run's start stands in the leading System
        // prefix of the request, after the prompt.
        let (body, plan) = stored_continuation(
            OpenAiClient::new("test-key".to_string()),
            vec![
                system_row_at("You are a careful assistant.", 0),
                system_row_at("operator instructions: answer formally", 20),
                Message::User(UserMessage::text("old question".to_string())),
                stored_step_at("old answer", "resp_previous", 10),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        );
        assert_replayed_in_full(
            "a placed entry",
            &body,
            plan.as_ref(),
            &[
                "You are a careful assistant.",
                "operator instructions: answer formally",
                "old question",
                "new question",
            ],
        );
    }

    #[test]
    fn openai_continuation_is_not_asked_when_a_folds_snapshot_is_newer_than_the_last_step() {
        // A compaction keeps the most recent turns as they were, puts its
        // summary before them and the snapshot of the instructions in effect
        // after the leading System rows.
        let (body, plan) = stored_continuation(
            OpenAiClient::new("test-key".to_string()),
            vec![
                system_row_at("You are a careful assistant.", 0),
                system_row_at("operator instructions snapshot: answer formally", 20),
                Message::User(UserMessage::compaction_summary(
                    "summary of the earlier conversation".to_string(),
                )),
                Message::User(UserMessage::text("kept question".to_string())),
                stored_step_at("kept answer", "resp_previous", 10),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        );
        assert_replayed_in_full(
            "a fold's snapshot",
            &body,
            plan.as_ref(),
            &[
                "operator instructions snapshot: answer formally",
                "summary of the earlier conversation",
                "kept question",
                "new question",
            ],
        );
    }

    #[test]
    fn openai_continuation_is_not_asked_when_a_prompt_updates_version_is_newer_than_the_last_step()
    {
        // The real prompt update: the new version is a new row inside the
        // leading System prefix, and the request carries the latest version.
        let mut session = meerkat_core::Session::new();
        session.push(system_row_at("version one", 0));
        session.push(Message::User(UserMessage::text("old question".to_string())));
        session.push(stored_step_at("old answer", "resp_previous", 10));
        session
            .update_system_prompt(meerkat_core::SystemPromptUpdateRequest {
                key: meerkat_core::SystemPromptKey::new("primary").expect("key"),
                expected_version: None,
                target_message_index: Some(0),
                content: "version two".to_string(),
                actor: None,
                expected_parent_revision: None,
            })
            .expect("the prompt update commits");
        let mut messages = session
            .messages_for_model_boundary()
            .expect("the model boundary projection");
        messages.push(Message::User(UserMessage::text("new question".to_string())));
        assert!(
            matches!(&messages[0], Message::System(system) if system.content == "version two"),
            "{messages:?}"
        );

        let (body, plan) = stored_continuation(OpenAiClient::new("test-key".to_string()), messages);
        assert_replayed_in_full(
            "a prompt update's new version",
            &body,
            plan.as_ref(),
            &["version two", "old question", "new question"],
        );
    }

    #[test]
    fn openai_continuation_is_not_asked_on_a_tie_or_an_unread_row_time() {
        // A leading System row as old as the step: not proven older.
        let (body, plan) = stored_continuation(
            OpenAiClient::new("test-key".to_string()),
            vec![
                system_row_at("a prompt as old as the step", 10),
                Message::User(UserMessage::text("old question".to_string())),
                stored_step_at("old answer", "resp_previous", 10),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        );
        assert_replayed_in_full(
            "a tie",
            &body,
            plan.as_ref(),
            &["a prompt as old as the step"],
        );

        // A row stored without its time reads as written now.
        let undated: Message = serde_json::from_value(serde_json::json!({
            "role": "system",
            "content": "a prompt stored without its time"
        }))
        .expect("a System row without a created_at");
        let (body, plan) = stored_continuation(
            OpenAiClient::new("test-key".to_string()),
            vec![
                undated,
                Message::User(UserMessage::text("old question".to_string())),
                stored_step_at("old answer", "resp_previous", 10),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        );
        assert_replayed_in_full(
            "a row without its time",
            &body,
            plan.as_ref(),
            &["a prompt stored without its time"],
        );
    }

    #[test]
    fn openai_continuation_resumes_from_the_step_that_saw_the_newer_system_row() {
        // The request that was replayed in full produced a step; that step
        // is newer than every leading System row.
        let (body, plan) = stored_continuation(
            OpenAiClient::new("test-key".to_string()),
            vec![
                system_row_at("You are a careful assistant.", 0),
                system_row_at("operator instructions: answer formally", 20),
                Message::User(UserMessage::text("old question".to_string())),
                stored_step_at("old answer", "resp_previous", 10),
                Message::User(UserMessage::text("new question".to_string())),
                stored_step_at("new answer", "resp_after_the_replay", 30),
                Message::User(UserMessage::text("next question".to_string())),
            ],
        );
        assert_eq!(
            plan.expect("the chain resumes").previous_response_id,
            "resp_after_the_replay"
        );
        assert_eq!(body["previous_response_id"], "resp_after_the_replay");
        let input = body["input"].as_array().expect("input array");
        assert_eq!(input.len(), 1);
        assert_eq!(input[0]["content"], "next question");
    }

    #[test]
    fn openai_continuation_is_asked_when_every_leading_system_row_is_older_than_the_last_step() {
        let (body, plan) = stored_continuation(
            OpenAiClient::new("test-key".to_string()),
            vec![
                system_row_at("You are a careful assistant.", 0),
                system_row_at("operator instructions: answer formally", 5),
                Message::User(UserMessage::text("old question".to_string())),
                stored_step_at("old answer", "resp_previous", 10),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        );
        assert_eq!(
            plan.expect("continuation plan").previous_response_id,
            "resp_previous"
        );
        let input = body["input"].as_array().expect("input array");
        assert_eq!(input.len(), 1, "only what followed the step: {body}");
        assert_eq!(input[0]["content"], "new question");
    }

    /// The rule's cost for a leading System row the request itself authors.
    /// A session without a system prompt whose request carries a projected
    /// output-schema section gets that section as a new leading System row
    /// when the request is built (`project_output_schema_instructions`), so
    /// the row is never older than the last step and every such request is
    /// replayed in full. A continuation would leave the section out.
    #[test]
    fn openai_continuation_is_not_asked_for_a_leading_system_row_the_request_authors() {
        let mut messages = vec![
            Message::User(UserMessage::text("old question".to_string())),
            stored_step_at("old answer", "resp_previous", 10),
            Message::User(UserMessage::text("new question".to_string())),
        ];
        meerkat_core::structured_output::project_output_schema_instructions(
            &mut messages,
            "answer as the output schema says",
        );
        assert!(
            matches!(messages.first(), Some(Message::System(_))),
            "the projection authors a leading System row for a session without a prompt"
        );
        let (body, plan) = stored_continuation(OpenAiClient::new("test-key".to_string()), messages);
        assert_replayed_in_full(
            "a leading System row the request authors",
            &body,
            plan.as_ref(),
            &[
                "answer as the output schema says",
                "old question",
                "new question",
            ],
        );
    }

    #[test]
    fn openai_continuation_orders_a_system_row_among_the_conversation_by_the_transcript() {
        // A System row among the conversation rows stands where it was
        // appended: one before the step was sent with it, whatever its time
        // reads, and one after it follows in the continuation.
        let (body, plan) = stored_continuation(
            OpenAiClient::new("test-key".to_string()),
            vec![
                system_row_at("You are a careful assistant.", 0),
                Message::User(UserMessage::text("old question".to_string())),
                system_row_at("an instruction among the conversation rows", 40),
                stored_step_at("old answer", "resp_previous", 10),
                system_row_at("an instruction after the step", 50),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        );
        assert_eq!(
            plan.expect("continuation plan").previous_response_id,
            "resp_previous"
        );
        let rendered = body.to_string();
        assert!(rendered.contains("an instruction after the step"));
        assert!(!rendered.contains("an instruction among the conversation rows"));
        assert_eq!(body["input"].as_array().expect("input array").len(), 2);
    }

    #[test]
    fn primary_pressure_matches_the_long_request_bytes() {
        let client = OpenAiClient::new("test-key".to_owned());
        for text in [
            "a".repeat(1023),
            "a".repeat(1024),
            "世界🚲".repeat(1024),
            format!("{}\"\\\u{0000}\n{}", "b".repeat(2047), "c".repeat(1024)),
        ] {
            let plain = text.len() >= 1024 && !text.contains('\n');
            let request = LlmRequest::new("gpt-5.5", vec![Message::User(UserMessage::text(text))]);
            let body = client.build_request_body(&request).unwrap();
            assert_eq!(OpenAiClient::has_long_compact_input(&body), plain);
            let bytes = serde_json::to_vec(&body).unwrap();
            assert_eq!(OpenAiClient::encode_responses_body(&body).unwrap(), bytes);
            let pressure = client.request_pressure(&request).unwrap().unwrap();
            assert_eq!(pressure.encoded_bytes, bytes.len() as u64);
            assert_eq!(
                pressure.lowered_request_provenance,
                Some(meerkat_core::LoweredRequestProvenance::from_body(
                    Provider::OpenAI,
                    meerkat_core::LoweredRequestEncoding::OpenAiResponsesJson,
                    &bytes,
                ))
            );
        }
    }

    #[test]
    fn long_input_parts_match_compact_json_and_cache_offsets() {
        let mixed = serde_json::json!({"input": [
            {"output": [{"text":"x\n".repeat(600)}]},
            {"content":"a".repeat(1024)}
        ]});
        assert!(OpenAiClient::has_long_compact_input(&mixed));
        for key in ["output", "content"] {
            for text in ["a".repeat(1023), "漢字🌍".repeat(120), "x\n".repeat(600)] {
                let body = serde_json::json!({"input": [
                    {(key): [{"type":"input_text","text":text}]},
                    {"content":[
                        {"image_url":"data:image/png;base64,".to_owned() + &"A".repeat(2048)},
                        {"text":"\"\\\u{0}".repeat(400),"annotations":[{"note":"\n"}]}
                    ]}
                ]});
                assert_eq!(
                    OpenAiClient::has_long_compact_input(&body),
                    !text.contains('\n')
                );
                let expected = serde_json::to_vec(&body).unwrap();
                assert_eq!(
                    OpenAiClient::encode_responses_body(&body).unwrap(),
                    expected
                );
                let (encoded, offsets) = OpenAiClient::encode_cache_body(&body).unwrap();
                assert_eq!(encoded, expected);
                assert_eq!(
                    &encoded[offsets[0]..offsets[1]],
                    serde_json::to_vec(&body["input"][0]).unwrap()
                );
                assert_eq!(
                    &encoded[offsets[1] + 1..offsets[2]],
                    serde_json::to_vec(&body["input"][1]).unwrap()
                );
            }
        }
    }

    #[test]
    fn line_terminated_tool_outputs_match_compact_json_and_cache_offsets() {
        for (ending, direct) in [
            ("\n", true),
            ("\r\n", true),
            ("\n\n", false),
            ("\r", false),
            ("\\\n", false),
            ("\"\r\n", false),
            ("\u{0}\n", false),
        ] {
            let text = "作業".repeat(200) + ending;
            for output in [serde_json::json!(text), serde_json::json!([{"text":text}])] {
                let body = serde_json::json!({"input":[{"output":output},{"content":"next"}]});
                assert_eq!(OpenAiClient::has_long_compact_input(&body), direct);
                let expected = serde_json::to_vec(&body).unwrap();
                assert_eq!(
                    OpenAiClient::encode_responses_body(&body).unwrap(),
                    expected
                );
                let (encoded, offsets) = OpenAiClient::encode_cache_body(&body).unwrap();
                assert_eq!(encoded, expected);
                assert_eq!(
                    &encoded[offsets[0]..offsets[1]],
                    serde_json::to_vec(&body["input"][0]).unwrap()
                );
            }
        }
    }

    #[test]
    fn long_escaped_input_matches_compact_json_at_every_byte_position() {
        for byte in 0u8..=127 {
            for offset in 0..8 {
                let text = format!(
                    "{}{}🦜\n{}{}",
                    "x".repeat(4096 + offset),
                    char::from(byte),
                    "x".repeat(7),
                    char::from(byte)
                );
                assert!(OpenAiClient::use_word_scan(&text));
                let body =
                    serde_json::json!({"input":[{"output":text},{"content":[{"text":text}]}]});
                assert!(OpenAiClient::has_long_compact_input(&body));
                let expected = serde_json::to_vec(&body).unwrap();
                assert_eq!(
                    OpenAiClient::encode_responses_body(&body).unwrap(),
                    expected
                );
                let (bytes, offsets) = OpenAiClient::encode_cache_body(&body).unwrap();
                assert_eq!(bytes, expected);
                assert_eq!(
                    &bytes[offsets[0]..offsets[1]],
                    serde_json::to_vec(&body["input"][0]).unwrap()
                );
            }
        }
        assert!(!OpenAiClient::use_word_scan(&"\n".repeat(4096)));
        assert!(!OpenAiClient::use_word_scan(
            &("x".repeat(80) + &"\0".repeat(4096))
        ));
    }

    #[test]
    fn fallback_pressure_matches_compact_json_bytes() {
        let mut items = vec![
            serde_json::json!({"content": "漢字🌍".repeat(100)}),
            serde_json::json!({"output": [{"text": "nested\\\"\n".repeat(50)}]}),
            serde_json::json!({"arguments": r#"{"field": 1}"#}),
            serde_json::json!({"ab\ncd": "x".repeat(255)}),
        ];
        for byte in 0u8..=127 {
            items.push(serde_json::json!({
                "content": format!("{}{}{}", "a".repeat(127), char::from(byte), "b".repeat(128)),
            }));
        }
        let body = serde_json::json!({"model": "fixture", "input": items, "store": true});
        assert_eq!(
            OpenAiClient::encode_responses_body(&body).unwrap(),
            serde_json::to_vec(&body).unwrap()
        );
    }

    #[test]
    fn chatgpt_continuation_preserves_absent_empty_and_whitespace_instructions() {
        for (system, expected) in [
            (None, "You are a helpful assistant."),
            (Some(""), ""),
            (Some(" \t "), " \t "),
        ] {
            let mut messages = Vec::new();
            if let Some(text) = system {
                messages.push(system_row_at(text, 20));
            }
            messages.push(Message::User(UserMessage::text("old question")));
            messages.push(stored_step_at("old answer", "resp_previous", 10));
            messages.push(Message::User(UserMessage::text("new question")));
            let (body, plan) = stored_continuation(
                OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire(),
                messages,
            );
            assert!(plan.is_some());
            assert_eq!(body["instructions"], expected);
            assert_eq!(body["input"].as_array().expect("input array").len(), 1);
        }
    }

    #[test]
    fn chatgpt_backend_continuation_sends_a_newer_prompt_in_its_instructions() {
        // The ChatGPT backend's one leading System row is sent with every
        // request, a continuation included: a newer one needs no replay.
        let (body, plan) = stored_continuation(
            OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire(),
            vec![
                system_row_at("the prompt, updated after the step", 20),
                Message::User(UserMessage::text("old question".to_string())),
                stored_step_at("old answer", "resp_previous", 10),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        );
        assert_eq!(
            plan.expect("continuation plan").previous_response_id,
            "resp_previous"
        );
        assert_eq!(body["instructions"], "the prompt, updated after the step");
        assert_eq!(body["input"].as_array().expect("input array").len(), 1);
    }

    #[tokio::test]
    async fn chatgpt_backend_wire_uses_codex_responses_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let payload = [
            r#"data: {"type":"response.output_text.delta","delta":"Hello from ChatGPT"}"#,
            r#"data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":3}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (base_url, server) = spawn_chatgpt_stub_server(payload, seen.clone()).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url)
            .with_chatgpt_backend_wire();
        let request = LlmRequest::new(
            "gpt-5.5",
            vec![
                Message::System(meerkat_core::SystemMessage::new(
                    "You are a careful assistant.".to_string(),
                )),
                Message::User(UserMessage::text("hello".to_string())),
            ],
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
        server.abort();

        assert_eq!(deltas, vec!["Hello from ChatGPT"]);
        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured ChatGPT backend request");
        assert_eq!(body["instructions"], "You are a careful assistant.");
        assert_eq!(body["store"], false);
        assert_eq!(body["tools"], serde_json::json!([]));
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(body["parallel_tool_calls"], false);
        assert!(body.get("max_output_tokens").is_none());
        let input = body["input"].as_array().expect("input should be array");
        assert!(
            input
                .iter()
                .all(|item| item.get("role").and_then(Value::as_str) != Some("system")),
            "ChatGPT Codex backend rejects system messages in input; they must be lifted to instructions"
        );
        Ok(())
    }

    #[tokio::test]
    async fn openai_previous_response_id_rejection_falls_back_to_full_replay()
    -> Result<(), Box<dyn std::error::Error>> {
        previous_response_replay(None).await
    }

    #[tokio::test]
    async fn counted_transport_openai_previous_response_id_rejection_falls_back_to_full_replay()
    -> Result<(), Box<dyn std::error::Error>> {
        previous_response_replay(Some(meerkat_core::ModelRequestCounter::default())).await
    }

    async fn previous_response_replay(
        counter: Option<meerkat_core::ModelRequestCounter>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let payload = [
            r#"data: {"type":"response.created","response":{"id":"resp_retry"}}"#,
            r#"data: {"type":"response.output_text.delta","delta":"Recovered"}"#,
            r#"data: {"type":"response.done","response":{"id":"resp_retry","status":"completed","output":[],"usage":{"input_tokens":3,"output_tokens":1}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (base_url, server) =
            spawn_openai_fallback_stub_server(payload, seen.clone(), false).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("old question".to_string())),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Text {
                        text: "old answer".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAiResponse {
                            response_id: "resp_missing".to_string(),
                        })),
                    }],
                    StopReason::EndTurn,
                )),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        )
        .with_openai_tag_merge(|t| t.store = Some(true));

        let client = client.having_received(&request.messages);
        let prepared;
        let mut stream = if let Some(counter) = &counter {
            let projection = client.project_replay_request(&request.messages)?;
            prepared = PreparedLlmRequest::from_projection(request.clone(), projection)
                .with_model_request_counter(counter.clone());
            assert!(client.counts_model_requests(&prepared));
            client.stream_prepared(&prepared)
        } else {
            client.stream(&request)
        };
        let mut deltas = Vec::new();
        while let Some(event) = stream.next().await {
            match event? {
                LlmEvent::TextDelta { delta, meta } => {
                    deltas.push(delta);
                    assert!(matches!(
                        meta.as_deref(),
                        Some(ProviderMeta::OpenAiResponse { response_id })
                            if response_id == "resp_retry"
                    ));
                }
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        server.abort();

        assert_eq!(deltas, vec!["Recovered"]);
        let bodies = seen.lock().expect("seen mutex");
        assert_eq!(bodies.len(), 2);
        if let Some(counter) = counter {
            assert_eq!(
                counter.count(),
                Some(2),
                "one dispatch for each captured POST"
            );
            let rows = counter.observed_requests();
            assert_ne!(rows[0].id, rows[1].id);
            assert_eq!(
                rows[0].reported_usage, None,
                "no usage was reported by the rejected POST"
            );
            assert_eq!(
                rows[1].reported_usage,
                Some(meerkat_core::ModelRequestTokenUsage::new(Some(3), Some(1))),
                "only the replay returned these counters"
            );
            assert!(
                rows.iter()
                    .all(|row| row.authorization_operation_id.is_none())
            );
        }
        assert_eq!(bodies[0]["previous_response_id"], "resp_missing");
        assert_eq!(bodies[0]["input"].as_array().expect("input array").len(), 1);
        assert!(bodies[1].get("previous_response_id").is_none());
        assert_eq!(bodies[1]["input"].as_array().expect("input array").len(), 3);
        Ok(())
    }

    #[tokio::test]
    async fn semantic_fallback_reauthorizes_once_before_streaming()
    -> Result<(), Box<dyn std::error::Error>> {
        let payload = [
            r#"data: {"type":"response.output_text.delta","delta":"Recovered"}"#,
            r#"data: {"type":"response.done","response":{"id":"resp_retry","status":"completed","output":[],"usage":{"input_tokens":3,"output_tokens":1}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (base_url, server) = spawn_openai_fallback_stub_server(payload, seen, true).await;
        let authorizer = Arc::new(RetryAuthorizer {
            authorizations: std::sync::atomic::AtomicUsize::new(0),
            observations: std::sync::atomic::AtomicUsize::new(0),
        });
        let client = OpenAiClient::new_with_optional_api_key_and_base_url(None, base_url)
            .with_authorizer(authorizer.clone());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("old question".to_string())),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Text {
                        text: "old answer".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAiResponse {
                            response_id: "resp_missing".to_string(),
                        })),
                    }],
                    StopReason::EndTurn,
                )),
                Message::User(UserMessage::text("new question".to_string())),
            ],
        )
        .with_openai_tag_merge(|tag| tag.store = Some(true));

        let client = client.having_received(&request.messages);
        let events = client.stream(&request).collect::<Vec<_>>().await;
        server.abort();

        assert!(events.iter().all(Result::is_ok));
        assert_eq!(
            authorizer
                .authorizations
                .load(std::sync::atomic::Ordering::SeqCst),
            3
        );
        assert_eq!(
            authorizer
                .observations
                .load(std::sync::atomic::Ordering::SeqCst),
            2
        );
        Ok(())
    }

    #[tokio::test]
    async fn azure_openai_wire_uses_api_key_header_and_openai_responses_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let payload = [
            r#"data: {"type":"response.output_text.delta","delta":"Hello from Azure"}"#,
            r#"data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":3}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_headers = Arc::new(Mutex::new(Vec::new()));
        let (base_url, server) =
            spawn_azure_responses_stub_server(payload, seen.clone(), seen_headers.clone()).await;
        let client =
            OpenAiClient::new_with_base_url("azure-key".to_string(), format!("{base_url}/openai"))
                .with_azure_openai_wire(AzureOpenAiWireConfig::default());
        let request = LlmRequest::new(
            "gpt-5.5",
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
        server.abort();

        assert_eq!(deltas, vec!["Hello from Azure"]);
        let headers = seen_headers.lock().expect("seen headers mutex");
        let headers = headers.first().expect("captured Azure headers");
        assert_eq!(
            headers.get("api-key").and_then(|v| v.to_str().ok()),
            Some("azure-key")
        );
        assert!(headers.get("authorization").is_none());
        let bodies = seen.lock().expect("seen mutex");
        let body = bodies.first().expect("captured Azure request body");
        assert_eq!(body["model"], "gpt-5.5");
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert!(body.get("max_output_tokens").is_some());
        Ok(())
    }

    #[test]
    fn chatgpt_backend_wire_supplies_default_instructions_without_system_message() {
        let client = OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire();
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("Hello".to_string()))],
        );

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["instructions"], "You are a helpful assistant.");
        assert_eq!(body["store"], false);
        assert!(body.get("max_output_tokens").is_none());
    }

    /// The wire refuses an ordered System message after the leading prefix
    /// on exactly the backends the provider matrix says do not admit one, so
    /// the session capability resolved from that rule is what the wire does.
    #[test]
    fn mid_conversation_system_messages_reach_exactly_the_backends_that_admit_them() {
        use meerkat_core::provider_matrix::OpenAiBackendKind;
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![
                Message::System(meerkat_core::SystemMessage::new("leading")),
                Message::User(UserMessage::text("first")),
                Message::System(meerkat_core::SystemMessage::new("later")),
                Message::User(UserMessage::text("second")),
            ],
        );
        for kind in OpenAiBackendKind::ALL {
            let client = OpenAiClient::new("test-key".to_string());
            let client = match kind {
                OpenAiBackendKind::OpenAiApi => client,
                OpenAiBackendKind::ChatGptBackend => client.with_chatgpt_backend_wire(),
                OpenAiBackendKind::AzureOpenAi => {
                    client.with_azure_openai_wire(AzureOpenAiWireConfig::default())
                }
                OpenAiBackendKind::Copilot => client.with_copilot_backend_wire(),
            };
            let lowered = client.build_request_body(&request);
            if kind.admits_mid_conversation_system_messages() {
                assert!(lowered.is_ok(), "{}: {lowered:?}", kind.as_str());
            } else {
                assert!(
                    matches!(lowered, Err(LlmError::InvalidInputShape { .. })),
                    "{}: {lowered:?}",
                    kind.as_str()
                );
            }
        }
    }

    /// Every backend carries one leading System message, and the wire
    /// refuses a second one in the leading prefix on exactly the backends
    /// the provider matrix says do not admit one, so the operator-instruction
    /// lowering resolved from that rule is what the wire does.
    #[test]
    fn additional_leading_system_messages_reach_exactly_the_backends_that_admit_them() {
        use meerkat_core::provider_matrix::OpenAiBackendKind;
        let one_leading = LlmRequest::new(
            "gpt-5.6-sol",
            vec![
                Message::System(meerkat_core::SystemMessage::new("prompt")),
                Message::User(UserMessage::text("first")),
            ],
        );
        let two_leading = LlmRequest::new(
            "gpt-5.6-sol",
            vec![
                Message::System(meerkat_core::SystemMessage::new("prompt")),
                Message::System(meerkat_core::SystemMessage::new("operator instructions")),
                Message::User(UserMessage::text("first")),
            ],
        );
        for kind in OpenAiBackendKind::ALL {
            let client = OpenAiClient::new("test-key".to_string());
            let client = match kind {
                OpenAiBackendKind::OpenAiApi => client,
                OpenAiBackendKind::ChatGptBackend => client.with_chatgpt_backend_wire(),
                OpenAiBackendKind::AzureOpenAi => {
                    client.with_azure_openai_wire(AzureOpenAiWireConfig::default())
                }
                OpenAiBackendKind::Copilot => client.with_copilot_backend_wire(),
            };
            let lowered = client.build_request_body(&one_leading);
            assert!(lowered.is_ok(), "{}: {lowered:?}", kind.as_str());
            let lowered = client.build_request_body(&two_leading);
            if kind.admits_additional_leading_system_messages() {
                assert!(lowered.is_ok(), "{}: {lowered:?}", kind.as_str());
            } else {
                assert!(
                    matches!(lowered, Err(LlmError::InvalidInputShape { .. })),
                    "{}: {lowered:?}",
                    kind.as_str()
                );
            }
        }
    }

    #[test]
    fn test_request_input_format_system_message() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::System(meerkat_core::SystemMessage::new(
                    "You are helpful".to_string(),
                )),
                Message::User(UserMessage::text("Hello".to_string())),
            ],
        );

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input should be array");

        // System message should have type: "message"
        assert_eq!(input[0]["type"], "message");
        assert_eq!(input[0]["role"], "system");
        assert_eq!(input[0]["content"], "You are helpful");

        // User message
        assert_eq!(input[1]["type"], "message");
        assert_eq!(input[1]["role"], "user");
        assert_eq!(input[1]["content"], "Hello");
    }

    #[test]
    fn test_request_input_format_degrades_video_user_content_to_text() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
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

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input should be array");
        assert_eq!(input[0]["role"], "user");
        let content = input[0]["content"]
            .as_array()
            .expect("content should be array");
        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[0]["text"], "[video: video/mp4]");
    }

    #[test]
    fn test_request_input_rejects_video_tool_results() {
        let err = OpenAiClient::convert_to_responses_input(
            &[Message::ToolResults {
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
            true,
        )
        .expect_err("video tool results should be rejected");

        match err {
            LlmError::InvalidRequest { message } => {
                assert!(message.contains("video blocks are not supported"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn test_request_input_format_tool_call() {
        let client = OpenAiClient::new("test-key".to_string());
        let tool_args = serde_json::json!({"location": "Tokyo"});
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Weather?".to_string())),
                Message::BlockAssistant(meerkat_core::BlockAssistantMessage {
                    blocks: vec![meerkat_core::AssistantBlock::ToolUse {
                        id: "call_abc123".to_string(),
                        name: "get_weather".to_string(),
                        args: serde_json::value::RawValue::from_string(tool_args.to_string())
                            .expect("valid args"),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input should be array");

        // Tool call should be type: "function_call"
        assert_eq!(input[1]["type"], "function_call");
        assert_eq!(input[1]["call_id"], "call_abc123");
        assert_eq!(input[1]["name"], "get_weather");
        // arguments should be JSON string
        let args_str = input[1]["arguments"]
            .as_str()
            .expect("arguments should be string");
        let parsed_args: Value = serde_json::from_str(args_str).expect("should be valid JSON");
        assert_eq!(parsed_args["location"], "Tokyo");
    }

    #[test]
    fn test_request_input_format_tool_result() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Weather?".to_string())),
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::new(
                        "call_abc123".to_string(),
                        "Sunny, 25C".to_string(),
                        false,
                    )],
                    created_at: meerkat_core::types::message_timestamp_now(),
                },
            ],
        );

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input should be array");

        // Tool result should be type: "function_call_output"
        assert_eq!(input[1]["type"], "function_call_output");
        assert_eq!(input[1]["call_id"], "call_abc123");
        assert_eq!(input[1]["output"], "Sunny, 25C");
    }

    #[test]
    fn test_tool_definition_format() {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-4.1-mini",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "get_weather".into(),
            description: "Get weather info".to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "location": {"type": "string"}
                }
            }),
            provenance: None,
        })]);

        let body = client.build_request_body(&request).expect("build request");
        let tools = body["tools"].as_array().expect("tools should be array");

        // Responses API tool format: name at top level, not nested in "function"
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["name"], "get_weather");
        assert_eq!(tools[0]["description"], "Get weather info");
        assert!(tools[0]["parameters"].is_object());
        // Should NOT have "function" wrapper
        assert!(tools[0].get("function").is_none());
    }

    #[test]
    fn test_tool_definition_preserves_optional_nonnullable_fields_without_strict_normalization() {
        use meerkat_core::ToolDef;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "due_at": {"type": "string", "format": "date-time"},
                "not_before": {"type": "string", "format": "date-time"},
                "labels": {"type": "array", "items": {"type": "string"}}
            },
            "required": ["title"],
            "additionalProperties": false
        });
        let tool = Arc::new(ToolDef {
            audience: Default::default(),
            name: "workgraph_create".into(),
            description: "Create an item, optionally with a schedule.".to_string(),
            input_schema: schema.clone(),
            provenance: None,
        });
        let request = LlmRequest::new(
            "gpt-5.5",
            vec![Message::User(UserMessage::text(
                "Create an unscheduled work item.".to_string(),
            ))],
        )
        .with_tools(vec![Arc::clone(&tool)]);

        for (backend, client) in [
            ("public", OpenAiClient::new("test-key".to_string())),
            (
                "chatgpt",
                OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire(),
            ),
            (
                "azure",
                OpenAiClient::new("test-key".to_string())
                    .with_azure_openai_wire(AzureOpenAiWireConfig::default()),
            ),
        ] {
            let body = client.build_request_body(&request).expect("build request");
            let emitted_tool = &body["tools"][0];

            assert_eq!(
                emitted_tool["strict"], false,
                "{backend}: optional fields must not be made required by Responses"
            );
            assert_eq!(emitted_tool["parameters"], schema, "{backend}");
            assert_eq!(
                emitted_tool["parameters"]["required"],
                serde_json::json!(["title"]),
                "{backend}"
            );
            assert_eq!(
                emitted_tool["parameters"]["properties"]["due_at"]["type"], "string",
                "{backend}: optional does not imply nullable"
            );
            assert_eq!(
                tool.input_schema, schema,
                "{backend}: preserve the source schema"
            );
        }
    }

    /// Regression (A2): the `workgraph_claim` schema shipped from 0.8.22 to
    /// 0.8.33 carried a root-level `not`, which OpenAI's function-parameter
    /// validator rejects. The Responses tools array must carry the normalized
    /// schema while nested keywords OpenAI accepts stay untouched.
    #[test]
    fn test_tool_definition_drops_root_level_not_from_pre_fix_workgraph_claim_shape() {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.5",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef {
            audience: Default::default(),
            name: "workgraph_claim".into(),
            description: "Claim a ready WorkGraph item with CAS revision checking.".to_string(),
            input_schema: crate::tool_schema::test_fixtures::pre_fix_workgraph_claim_schema(),
            provenance: None,
        })]);

        let body = client.build_request_body(&request).expect("build request");
        let parameters = &body["tools"][0]["parameters"];

        assert_eq!(body["tools"][0]["name"], "workgraph_claim");
        assert!(
            parameters.get("not").is_none(),
            "root-level not must be dropped: {parameters}"
        );
        assert_eq!(parameters["type"], "object");
        assert_eq!(
            parameters["required"],
            serde_json::json!(["id", "expected_revision", "owner"])
        );
        assert_eq!(parameters["properties"]["lease_seconds"]["type"], "integer");
        assert_eq!(
            parameters["properties"]["owner"]["additionalProperties"],
            serde_json::json!(false),
            "nested keywords OpenAI accepts are left alone"
        );
    }

    #[test]
    fn test_request_includes_reasoning_config() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );

        let body = client.build_request_body(&request).expect("build request");

        // Should have reasoning config
        let reasoning = body.get("reasoning").expect("should have reasoning");
        assert_eq!(reasoning["effort"], "medium");
        assert_eq!(reasoning["summary"], "auto");
    }

    #[test]
    fn test_request_reasoning_effort_override() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::High);
        });

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["reasoning"]["effort"], "high");
    }

    #[test]
    fn test_request_reasoning_effort_none_override_for_catalog_reasoning_model() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.5",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::None);
        });

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["reasoning"]["effort"], "none");
    }

    #[test]
    fn test_request_reasoning_effort_xhigh_override() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::XHigh);
        });

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["reasoning"]["effort"], "xhigh");
    }

    #[test]
    fn test_gpt_56_request_reasoning_effort_max_override() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-sol",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort = Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::Max);
        });

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["reasoning"]["effort"], "max");
    }

    #[test]
    fn test_astra_request_validates_catalog_reasoning_efforts() {
        use meerkat_core::lifecycle::run_primitive::ReasoningEffort;

        let client = OpenAiClient::new("unused".to_string());
        for effort in [
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
            ReasoningEffort::Max,
        ] {
            let request = LlmRequest::new("gpt-6-astra", vec![])
                .with_openai_tag_merge(|tag| tag.reasoning_effort = Some(effort));
            let body = client
                .build_request_body(&request)
                .expect("supported effort");
            assert_eq!(body["reasoning"]["effort"], effort.as_legacy_str());
            assert_eq!(body["store"], false);
        }
        let request = LlmRequest::new("gpt-6-astra", vec![])
            .with_openai_tag_merge(|tag| tag.reasoning_effort = Some(ReasoningEffort::None));
        assert!(matches!(
            client.build_request_body(&request),
            Err(LlmError::InvalidRequest { .. })
        ));
        assert!(serde_json::from_value::<ReasoningEffort>(serde_json::json!("minimal")).is_err());
        for field in ["logprobs", "top_logprobs"] {
            let payload = serde_json::json!({field: true});
            assert!(serde_json::from_value::<meerkat_core::lifecycle::run_primitive::OpenAiProviderTag>(payload.clone()).is_err());
            assert!(
                serde_json::from_value::<
                    meerkat_core::lifecycle::run_primitive::ProviderParamsOverride,
                >(payload)
                .is_err()
            );
        }
    }

    #[test]
    fn test_max_reasoning_effort_rejected_for_older_catalog_model() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.5",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort = Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::Max);
        });

        let error = client
            .build_request_body(&request)
            .expect_err("gpt-5.5 must reject the GPT-5.6-only max effort");

        assert!(matches!(error, LlmError::InvalidRequest { .. }));
        assert!(error.to_string().contains("gpt-5.5"));
        assert!(error.to_string().contains("max"));
    }

    #[test]
    fn test_request_omits_reasoning_payload_for_non_gpt5_model() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-4.1-mini",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );

        let body = client.build_request_body(&request).expect("build request");
        assert!(body.get("reasoning").is_none());
        assert!(body.get("include").is_none());
    }

    #[test]
    fn test_reasoning_effort_ignored_for_non_gpt5_model() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-4.1-mini",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::High);
        });

        let body = client.build_request_body(&request).expect("build request");
        assert!(body.get("reasoning").is_none());
    }

    #[test]
    fn test_request_respects_internal_capability_overrides_for_self_hosted_aliases() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gemma4:e2b",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_temperature(0.3)
        .with_openai_tag_merge(|t| t.supports_temperature_override = Some(true))
        .with_openai_tag_merge(|t| t.supports_reasoning_override = Some(true))
        .with_openai_tag_merge(|t| {
            t.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::High);
        });

        let body = client.build_request_body(&request).expect("build request");

        let temperature = body["temperature"]
            .as_f64()
            .expect("temperature should be numeric");
        assert!((temperature - 0.3).abs() < 1e-6);
        assert_eq!(body["reasoning"]["effort"], "high");
        assert_eq!(body["reasoning"]["summary"], "auto");
    }

    /// #46: the `supports_*_override` provider-tag fields are a typed,
    /// fail-closed carve-out for off-catalog OpenAI-compatible endpoints.
    /// When no override is present the capability MUST fall through to the
    /// model catalog (the single typed owner), never default to a permissive
    /// `true`. This is the fail-closed contract: an override only takes
    /// effect when an off-catalog compatible client explicitly stamps it.
    #[test]
    fn request_capability_overrides_fall_back_to_catalog_when_absent() {
        // A catalogued model with no override falls through to the catalog
        // capability row — not to a hardcoded `true`.
        let catalog_request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );
        assert_eq!(
            OpenAiClient::request_supports_temperature(&catalog_request),
            OpenAiClient::model_supports_temperature("gpt-5.4"),
            "absent temperature override must fall through to the catalog row"
        );
        assert_eq!(
            OpenAiClient::request_supports_reasoning_payload(&catalog_request),
            OpenAiClient::model_supports_reasoning_payload("gpt-5.4"),
            "absent reasoning override must fall through to the catalog row"
        );

        // An off-catalog compatible-endpoint alias has no catalog row, so the
        // catalog says `false` (unknown -> false). With no override the
        // capability stays fail-closed `false`.
        let off_catalog_request = LlmRequest::new(
            "gemma4:e2b",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );
        assert!(
            !OpenAiClient::request_supports_temperature(&off_catalog_request),
            "off-catalog alias with no override must fail closed to false"
        );

        // The off-catalog compatible endpoint opts in via the typed override
        // (the only way the override is ever set — see
        // `OpenAiCompatibleClient::request_with_remote_model`).
        let with_override = off_catalog_request
            .with_openai_tag_merge(|t| t.supports_temperature_override = Some(true));
        assert!(
            OpenAiClient::request_supports_temperature(&with_override),
            "off-catalog endpoint sets the capability via the typed override"
        );
    }

    // =========================================================================
    // BlockAssistant Message Tests
    // =========================================================================

    #[test]
    fn test_request_input_format_block_assistant_text() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "Hi there!".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let body = build_projected_request_body(&client, &request);
        let input = body["input"].as_array().expect("input should be array");

        assert_eq!(input[1]["type"], "message");
        assert_eq!(input[1]["role"], "assistant");
        assert_eq!(input[1]["content"], "Hi there!");
    }

    #[test]
    fn test_request_input_format_block_assistant_reasoning_with_output_replays_reasoning() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![
                        AssistantBlock::Reasoning {
                            text: "Let me think about this".to_string(),
                            meta: Some(Box::new(ProviderMeta::OpenAi {
                                id: "rs_abc123".to_string(),
                                encrypted_content: Some("encrypted_data".to_string()),
                                phase: None,
                                response_id: None,
                            })),
                        },
                        AssistantBlock::Text {
                            text: "Here is my answer".to_string(),
                            meta: None,
                        },
                    ],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let client = client.having_received(&request.messages);
        let body = build_projected_request_body(&client, &request);
        let input = body["input"].as_array().expect("input should be array");

        assert_eq!(input.len(), 3);
        assert_eq!(input[1]["type"], "reasoning");
        assert_eq!(input[1]["id"], "rs_abc123");
        assert_eq!(input[1]["encrypted_content"], "encrypted_data");
        assert_eq!(input[2]["type"], "message");
        assert_eq!(input[2]["role"], "assistant");
    }

    #[test]
    fn test_request_input_format_block_assistant_tool_use() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let args = RawValue::from_string(r#"{"location":"Tokyo"}"#.to_string()).unwrap();
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Weather?".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::ToolUse {
                        id: "call_xyz".to_string(),
                        name: "get_weather".into(),
                        args,
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input should be array");

        assert_eq!(input[1]["type"], "function_call");
        assert_eq!(input[1]["call_id"], "call_xyz");
        assert_eq!(input[1]["name"], "get_weather");
        // arguments should be the raw JSON string
        let args_str = input[1]["arguments"]
            .as_str()
            .expect("arguments should be string");
        assert_eq!(args_str, r#"{"location":"Tokyo"}"#);
    }

    // =========================================================================
    // Provider Parameters Tests
    // =========================================================================

    #[test]
    fn test_request_includes_seed_from_provider_params() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| t.seed = Some(12345));

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["seed"], 12345);
    }

    #[test]
    fn test_request_includes_frequency_penalty_from_provider_params() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| t.frequency_penalty = Some(0.5));

        let body = client.build_request_body(&request).expect("build request");

        let fp = body["frequency_penalty"].as_f64().expect("fp numeric");
        assert!((fp - 0.5).abs() < 1e-6, "fp drift: {fp}");
    }

    #[test]
    fn test_request_includes_presence_penalty_from_provider_params() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| t.presence_penalty = Some(0.8));

        let body = client.build_request_body(&request).expect("build request");

        let pp = body["presence_penalty"].as_f64().expect("pp numeric");
        assert!((pp - 0.8).abs() < 1e-6, "pp drift: {pp}");
    }

    #[test]
    fn test_request_omits_temperature_for_gpt5_family() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.2-codex",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_temperature(0.2);

        let body = client.build_request_body(&request).expect("build request");
        assert!(
            body.get("temperature").is_none(),
            "gpt-5/codex requests should not include temperature"
        );
    }

    #[test]
    fn test_astra_preserves_unsupported_sampling_omission() {
        let client = OpenAiClient::new("unused".to_string());
        let request = LlmRequest::new("gpt-6-astra", vec![]).with_temperature(0.2);
        let body = client.build_request_body(&request).expect("build request");
        for field in ["temperature", "top_p", "logprobs", "top_logprobs"] {
            assert!(body.get(field).is_none(), "{field} must not reach Astra");
        }
        assert_eq!(request.temperature, Some(0.2));
    }

    #[test]
    fn test_request_includes_temperature_for_supported_model() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-realtime-2",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_temperature(0.3);

        let body = client.build_request_body(&request).expect("build request");
        let temp = body["temperature"]
            .as_f64()
            .expect("temperature should be numeric");
        assert!((temp - 0.3).abs() < 1e-6);
    }

    #[test]
    fn test_multiple_provider_params_combined() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.reasoning_effort =
                Some(meerkat_core::lifecycle::run_primitive::ReasoningEffort::High);
        })
        .with_openai_tag_merge(|t| t.seed = Some(999))
        .with_openai_tag_merge(|t| t.frequency_penalty = Some(0.3))
        .with_openai_tag_merge(|t| t.presence_penalty = Some(0.4));

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["reasoning"]["effort"], "high");
        assert_eq!(body["seed"], 999);
        let fp = body["frequency_penalty"].as_f64().expect("fp numeric");
        assert!((fp - 0.3).abs() < 1e-6, "fp drift: {fp}");
        let pp = body["presence_penalty"].as_f64().expect("pp numeric");
        assert!((pp - 0.4).abs() < 1e-6, "pp drift: {pp}");
    }

    #[test]
    fn test_tool_args_serialization_no_double_encoding() -> Result<(), Box<dyn std::error::Error>> {
        let client = OpenAiClient::new("test-key".to_string());

        let tool_args = serde_json::json!({"city": "Tokyo", "units": "celsius"});
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("What's the weather?".to_string())),
                Message::BlockAssistant(meerkat_core::BlockAssistantMessage {
                    blocks: vec![meerkat_core::AssistantBlock::ToolUse {
                        id: "call_123".to_string(),
                        name: "get_weather".to_string(),
                        args: serde_json::value::RawValue::from_string(tool_args.to_string())
                            .expect("valid args"),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let body = client.build_request_body(&request).expect("build request");

        let input = body["input"].as_array().ok_or("not array")?;
        let tool_call = input
            .iter()
            .find(|item| item["type"] == "function_call")
            .ok_or("no tool call")?;
        let arguments = tool_call["arguments"].as_str().ok_or("not string")?;

        let parsed: serde_json::Value = serde_json::from_str(arguments)?;

        assert_eq!(parsed["city"], "Tokyo");
        assert_eq!(parsed["units"], "celsius");

        assert!(
            !arguments.starts_with(r"{\"),
            "arguments should not be double-encoded: {arguments}"
        );
        Ok(())
    }

    // =========================================================================
    // Structured Output Tests
    // =========================================================================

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

    const PINNED_OPENAI_RESPONSES: [(&str, bool, &str); 4] = [
        (
            "review",
            false,
            r#"{"name":"output","schema":{"additionalProperties":false,"properties":{"general_comments":{"items":{"type":"string"},"type":"array"},"inline_comments":{"items":{"additionalProperties":false,"properties":{"category":{"enum":["bug","security","performance","style","docs"],"type":"string"},"confidence":{"maximum":1,"minimum":0,"type":"number"},"line":{"minimum":1,"type":"integer"},"message":{"type":"string"},"path":{"type":"string"}},"required":["path","line","category","message","confidence"],"type":"object"},"type":"array"},"verdict":{"enum":["approve","request_changes","comment"],"type":"string"}},"required":["verdict","inline_comments"],"type":"object"},"strict":false,"type":"json_schema"}"#,
        ),
        (
            "review",
            true,
            r#"{"name":"output","schema":{"additionalProperties":false,"properties":{"general_comments":{"items":{"type":"string"},"type":"array"},"inline_comments":{"items":{"additionalProperties":false,"properties":{"category":{"enum":["bug","security","performance","style","docs"],"type":"string"},"confidence":{"maximum":1,"minimum":0,"type":"number"},"line":{"minimum":1,"type":"integer"},"message":{"type":"string"},"path":{"type":"string"}},"required":["path","line","category","message","confidence"],"type":"object"},"type":"array"},"verdict":{"enum":["approve","request_changes","comment"],"type":"string"}},"required":["verdict","inline_comments"],"type":"object"},"strict":true,"type":"json_schema"}"#,
        ),
        (
            "constraints",
            false,
            r#"{"name":"output","schema":{"properties":{"choice":{"oneOf":[{"format":"int64","type":"string"},{"minimum":1,"type":"integer"}]},"count":{"exclusiveMaximum":100,"format":"uint32","minimum":0,"type":["integer","null"]},"ids":{"items":{"format":"uuid","type":"string"},"maxItems":5,"minItems":2,"type":"array","uniqueItems":true},"meta":{"minProperties":1,"properties":{"a":{"minLength":1,"pattern":"^a","type":"string"}},"propertyNames":{"pattern":"^a$"},"required":[],"type":"object"},"not_x":{"not":{"const":"x"},"type":"string"},"score":{"description":"Score.","maximum":1,"minimum":0,"multipleOf":0.01,"type":"number"}},"required":["score","count","ids","choice","meta","not_x"],"type":"object"},"strict":false,"type":"json_schema"}"#,
        ),
        (
            "constraints",
            true,
            r#"{"name":"output","schema":{"additionalProperties":false,"properties":{"choice":{"oneOf":[{"format":"int64","type":"string"},{"minimum":1,"type":"integer"}]},"count":{"exclusiveMaximum":100,"format":"uint32","minimum":0,"type":["integer","null"]},"ids":{"items":{"format":"uuid","type":"string"},"maxItems":5,"minItems":2,"type":"array","uniqueItems":true},"meta":{"additionalProperties":false,"minProperties":1,"properties":{"a":{"minLength":1,"pattern":"^a","type":"string"}},"propertyNames":{"pattern":"^a$"},"required":[],"type":"object"},"not_x":{"not":{"const":"x"},"type":"string"},"score":{"description":"Score.","maximum":1,"minimum":0,"multipleOf":0.01,"type":"number"}},"required":["score","count","ids","choice","meta","not_x"],"type":"object"},"strict":true,"type":"json_schema"}"#,
        ),
    ];

    #[test]
    fn structured_output_schema_pins_are_byte_identical() {
        let client = OpenAiClient::new("test-key".to_string());
        for (name, strict, expected) in PINNED_OPENAI_RESPONSES {
            let raw = match name {
                "review" => pinned_review_schema(),
                _ => pinned_constraint_schema(),
            };
            let mut output_schema = OutputSchema::new(raw).expect("valid schema");
            output_schema.strict = strict;
            let compiled = client.compile_schema(&output_schema).expect("compile");
            assert!(compiled.warnings.is_empty());
            let request = LlmRequest::new(
                "gpt-5.4",
                vec![Message::User(UserMessage::text("extract".to_string()))],
            )
            .with_openai_tag_merge(|t| t.structured_output = Some(output_schema.clone()));
            let body = client.build_request_body(&request).expect("build request");
            let format = &body["text"]["format"];
            assert_eq!(format["schema"], compiled.schema, "{name} strict={strict}");
            assert_eq!(format.to_string(), expected, "{name} strict={strict}");
        }
    }

    #[test]
    fn test_build_request_body_with_structured_output() {
        let client = OpenAiClient::new("test-key".to_string());

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "age": {"type": "integer"}
            },
            "required": ["name", "age"]
        });

        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.structured_output = serde_json::from_value::<OutputSchema>(serde_json::json!({
                "schema": schema,
                "name": "person",
                "strict": true
            }))
            .ok();
        });

        let body = client.build_request_body(&request).expect("build request");

        // Responses API uses "text.format" for structured output
        let text = body.get("text").expect("should have text");
        let format = text.get("format").expect("should have format");
        assert_eq!(format["type"], "json_schema");
        assert_eq!(format["name"], "person");
        assert_eq!(format["strict"], true);
        assert!(format["schema"].is_object());
    }

    #[test]
    fn gpt_56_text_verbosity_coexists_with_structured_output() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.6-terra",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|tag| {
            tag.text_verbosity = Some(OpenAiTextVerbosity::Low);
            tag.structured_output = serde_json::from_value::<OutputSchema>(serde_json::json!({
                "schema": {"type": "object"},
                "name": "answer",
                "strict": true
            }))
            .ok();
        });

        let body = client.build_request_body(&request).expect("build request");

        assert_eq!(body["text"]["verbosity"], "low");
        assert_eq!(body["text"]["format"]["type"], "json_schema");
        assert_eq!(body["text"]["format"]["name"], "answer");
    }

    #[test]
    fn test_build_request_body_with_structured_output_defaults() {
        let client = OpenAiClient::new("test-key".to_string());

        let schema = serde_json::json!({"type": "object"});

        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.structured_output = serde_json::from_value::<OutputSchema>(serde_json::json!({
                "schema": schema
            }))
            .ok();
        });

        let body = client.build_request_body(&request).expect("build request");

        let format = &body["text"]["format"];
        assert_eq!(format["name"], "output"); // default name
        assert_eq!(format["strict"], false); // default strict
    }

    #[test]
    fn test_build_request_body_without_structured_output() {
        let client = OpenAiClient::new("test-key".to_string());

        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        );

        let body = client.build_request_body(&request).expect("build request");

        // text field should not be present
        assert!(
            body.get("text").is_none(),
            "text should not be present without structured_output"
        );
    }

    #[test]
    fn test_strict_structured_output_injects_additional_properties_recursively() {
        let client = OpenAiClient::new("test-key".to_string());

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "profile": {
                    "type": "object",
                    "properties": {
                        "city": {"type": "string"}
                    }
                },
                "addresses": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "street": {"type": "string"}
                        }
                    }
                },
                "choice": {
                    "anyOf": [
                        {
                            "type": "object",
                            "properties": {
                                "kind": {"type": "string"}
                            }
                        },
                        {"type": "string"}
                    ]
                }
            },
            "required": ["name", "profile", "addresses"]
        });

        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.structured_output = serde_json::from_value::<OutputSchema>(serde_json::json!({
                "schema": schema,
                "name": "person",
                "strict": true
            }))
            .ok();
        });

        let body = client.build_request_body(&request).expect("build request");
        let compiled = &body["text"]["format"]["schema"];

        assert_eq!(compiled["additionalProperties"], false);
        assert_eq!(
            compiled["properties"]["profile"]["additionalProperties"],
            false
        );
        assert_eq!(
            compiled["properties"]["addresses"]["items"]["additionalProperties"],
            false
        );
        assert_eq!(
            compiled["properties"]["choice"]["anyOf"][0]["additionalProperties"],
            false
        );
    }

    #[test]
    fn test_strict_structured_output_preserves_explicit_additional_properties() {
        let client = OpenAiClient::new("test-key".to_string());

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
                        "y": {"type": "integer"}
                    }
                }
            }
        });

        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.structured_output = serde_json::from_value::<OutputSchema>(serde_json::json!({
                "schema": schema,
                "strict": true
            }))
            .ok();
        });

        let body = client.build_request_body(&request).expect("build request");
        let compiled = &body["text"]["format"]["schema"];

        assert_eq!(compiled["additionalProperties"], true);
        assert_eq!(
            compiled["properties"]["nested"]["additionalProperties"],
            serde_json::json!({"type": "string"})
        );
        assert_eq!(
            compiled["properties"]["auto"]["additionalProperties"],
            false
        );
    }

    #[test]
    fn test_non_strict_structured_output_does_not_inject_additional_properties() {
        let client = OpenAiClient::new("test-key".to_string());

        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "nested": {
                    "type": "object",
                    "properties": {
                        "x": {"type": "string"}
                    }
                }
            }
        });

        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.structured_output = serde_json::from_value::<OutputSchema>(serde_json::json!({
                "schema": schema,
                "strict": false
            }))
            .ok();
        });

        let body = client.build_request_body(&request).expect("build request");
        let compiled = &body["text"]["format"]["schema"];

        assert!(
            compiled.get("additionalProperties").is_none(),
            "root should not be modified in non-strict mode"
        );
        assert!(
            compiled["properties"]["nested"]
                .get("additionalProperties")
                .is_none(),
            "nested object should not be modified in non-strict mode"
        );
    }

    #[test]
    fn test_compile_schema_strict_handles_object_union_and_defs() {
        let client = OpenAiClient::new("test-key".to_string());
        let schema = serde_json::json!({
            "type": ["object", "null"],
            "$defs": {
                "Meta": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string"}
                    }
                }
            },
            "properties": {
                "meta": {"$ref": "#/$defs/Meta"},
                "items": {
                    "type": "array",
                    "items": {
                        "type": ["object", "null"],
                        "properties": {
                            "value": {"type": "number"}
                        }
                    }
                }
            }
        });
        let output_schema = OutputSchema::new(schema).expect("valid schema").strict();
        let compiled = client
            .compile_schema(&output_schema)
            .expect("compile should succeed");

        assert!(compiled.warnings.is_empty());
        assert_eq!(compiled.schema["additionalProperties"], false);
        assert_eq!(
            compiled.schema["$defs"]["Meta"]["additionalProperties"],
            false
        );
        assert_eq!(
            compiled.schema["properties"]["items"]["items"]["additionalProperties"],
            false
        );
    }

    #[test]
    fn test_compile_schema_strict_keeps_explicit_additional_properties_forms() {
        let client = OpenAiClient::new("test-key".to_string());
        let schema = serde_json::json!({
            "type": "object",
            "additionalProperties": {"type": "integer"},
            "properties": {
                "a": {"type": "string"},
                "b": {
                    "type": "object",
                    "additionalProperties": true,
                    "properties": {
                        "x": {"type": "string"}
                    }
                }
            }
        });
        let output_schema = OutputSchema::new(schema).expect("valid schema").strict();
        let compiled = client
            .compile_schema(&output_schema)
            .expect("compile should succeed");

        assert!(compiled.warnings.is_empty());
        assert_eq!(
            compiled.schema["additionalProperties"],
            serde_json::json!({"type": "integer"})
        );
        assert_eq!(
            compiled.schema["properties"]["b"]["additionalProperties"],
            true
        );
    }

    // =========================================================================
    // SSE Parsing Tests
    // =========================================================================

    #[test]
    fn test_parse_responses_sse_line_text_delta() {
        let line = r#"data: {"type":"response.output_text.delta","delta":"Hello"}"#;
        let event = OpenAiClient::parse_responses_sse_line(line)
            .expect("well-formed data event parses")
            .expect("event present");
        assert_eq!(event.event_type, "response.output_text.delta");
        assert_eq!(event.delta, Some("Hello".to_string()));
    }

    #[test]
    fn test_parse_responses_sse_line_reasoning_delta() {
        let line =
            r#"data: {"type":"response.reasoning_summary_text.delta","delta":"thinking..."}"#;
        let event = OpenAiClient::parse_responses_sse_line(line)
            .expect("well-formed data event parses")
            .expect("event present");
        assert_eq!(event.event_type, "response.reasoning_summary_text.delta");
        assert_eq!(event.delta, Some("thinking...".to_string()));
    }

    #[test]
    fn test_parse_responses_sse_line_function_call_done() {
        let line = r#"data: {"type":"response.function_call_arguments.done","call_id":"call_123","name":"get_weather","arguments":"{\"location\":\"Tokyo\"}"}"#;
        let event = OpenAiClient::parse_responses_sse_line(line)
            .expect("well-formed data event parses")
            .expect("event present");
        assert_eq!(event.event_type, "response.function_call_arguments.done");
        assert_eq!(event.call_id, Some("call_123".to_string()));
        assert_eq!(event.name, Some("get_weather".to_string()));
        assert_eq!(event.arguments, Some(r#"{"location":"Tokyo"}"#.to_string()));
    }

    #[test]
    fn test_parse_responses_sse_line_response_done() {
        let line = r#"data: {"type":"response.done","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"Hi"}]}],"usage":{"input_tokens":10,"output_tokens":5}}}"#;
        let event = OpenAiClient::parse_responses_sse_line(line)
            .expect("well-formed data event parses")
            .expect("event present");
        assert_eq!(event.event_type, "response.done");
        let response = event.response.expect("response present");
        assert_eq!(response["status"], "completed");
    }

    #[test]
    fn test_responses_usage_maps_cached_tokens() {
        let usage_value = serde_json::json!({
            "input_tokens": 100,
            "output_tokens": 7,
            "input_tokens_details": {
                "cached_tokens": 64,
                "cache_write_tokens": 32
            }
        });
        let mut usage = Usage::default();

        apply_responses_usage(&mut usage, responses_token_usage(&usage_value), "gpt-5.5");

        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.output_tokens, 7);
        assert_eq!(usage.cache_read_tokens, Some(64));
        assert_eq!(usage.cache_creation_tokens, Some(32));

        let fallback = serde_json::json!({
            "input_tokens": 10,
            "output_tokens": 2,
            "prompt_tokens_details": {
                "cached_tokens": 8,
                "cache_write_tokens": 4
            }
        });
        let mut fallback_usage = Usage::default();
        apply_responses_usage(
            &mut fallback_usage,
            responses_token_usage(&fallback),
            "gpt-5.5",
        );
        assert_eq!(fallback_usage.cache_read_tokens, Some(8));
        assert_eq!(fallback_usage.cache_creation_tokens, Some(4));
    }

    #[test]
    fn test_responses_usage_maps_recorded_gpt56_reasoning_and_cache_counts() {
        // Recorded verbatim from a live gpt-5.6-luna `response.completed`.
        let usage_value = serde_json::json!({
            "input_tokens": 37679,
            "input_tokens_details": {"cache_write_tokens": 10710, "cached_tokens": 26966},
            "output_tokens": 2722,
            "output_tokens_details": {"reasoning_tokens": 2588},
            "total_tokens": 40401
        });
        let mut usage = Usage::default();
        apply_responses_usage(
            &mut usage,
            responses_token_usage(&usage_value),
            "gpt-5.6-luna",
        );
        assert_eq!(usage.input_tokens, 37679);
        assert_eq!(usage.cache_read_tokens, Some(26966));
        assert_eq!(usage.cache_creation_tokens, Some(10710));
        assert_eq!(usage.output_tokens, 2722);
        assert_eq!(usage.reasoning_tokens, Some(2588));

        let chat_shape = serde_json::json!({
            "input_tokens": 10,
            "output_tokens": 6,
            "completion_tokens_details": {"reasoning_tokens": 4}
        });
        let mut chat_usage = Usage::default();
        apply_responses_usage(
            &mut chat_usage,
            responses_token_usage(&chat_shape),
            "gpt-5.6-luna",
        );
        assert_eq!(chat_usage.reasoning_tokens, Some(4));

        let without = serde_json::json!({"input_tokens": 3, "output_tokens": 1});
        let mut without_usage = Usage::default();
        apply_responses_usage(
            &mut without_usage,
            responses_token_usage(&without),
            "gpt-5.6-luna",
        );
        assert_eq!(without_usage.reasoning_tokens, None);
    }

    #[test]
    fn test_parse_responses_sse_line_done_marker() {
        let line = "data: [DONE]";
        let event = OpenAiClient::parse_responses_sse_line(line);
        assert!(matches!(event, Ok(None)));
    }

    #[test]
    fn test_parse_responses_sse_line_without_trailing_space() {
        let line = r#"data:{"type":"response.output_text.delta","delta":"hello"}"#;
        let event = OpenAiClient::parse_responses_sse_line(line);
        assert!(matches!(event, Ok(Some(_))));
    }

    #[test]
    fn test_parse_responses_sse_line_non_data_line() {
        let line = "event: message";
        let event = OpenAiClient::parse_responses_sse_line(line);
        assert!(matches!(event, Ok(None)));
    }

    #[test]
    fn test_parse_responses_sse_line_malformed_data_event_is_typed_error() {
        // A real `data:` line whose JSON is truncated is a typed fault, not a
        // silently-dropped non-event.
        let line = r#"data: {"type":"response.output_text.delta""#;
        let event = OpenAiClient::parse_responses_sse_line(line);
        assert!(matches!(event, Err(LlmError::StreamParseError { .. })));
    }

    #[test]
    fn test_parse_responses_sse_line_reasoning_item_with_encrypted() {
        let line = r#"data: {"type":"response.reasoning.done","item":{"id":"rs_abc123","summary":[{"type":"summary_text","text":"I need to think"}],"encrypted_content":"enc_xyz"}}"#;
        let event = OpenAiClient::parse_responses_sse_line(line)
            .expect("well-formed data event parses")
            .expect("event present");
        assert_eq!(event.event_type, "response.reasoning.done");
        let item = event.item.expect("should have item");
        assert_eq!(item["id"], "rs_abc123");
        assert_eq!(item["encrypted_content"], "enc_xyz");
        let summary = item["summary"].as_array().expect("summary array");
        assert_eq!(summary[0]["text"], "I need to think");
    }

    #[test]
    fn test_response_incomplete_known_reason_vocabulary_is_typed() {
        for (reason, expected) in [
            ("max_tokens", StopReason::MaxTokens),
            ("max_output_tokens", StopReason::MaxTokens),
            ("content_filter", StopReason::ContentFilter),
        ] {
            let response = serde_json::json!({
                "status": "incomplete",
                "incomplete_details": { "reason": reason },
                "output": []
            });
            assert!(matches!(
                responses_terminal_outcome("response.incomplete", &response, ""),
                LlmDoneOutcome::Success { stop_reason, .. } if stop_reason == expected
            ));
        }
    }

    #[tokio::test]
    async fn test_stream_does_not_duplicate_text_when_completed_replays_output() {
        let payload = [
            r#"data: {"type":"response.output_text.delta","delta":"Hello"}"#,
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"Hello"}]}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            r#"data: {"type":"response.done","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"Hello"}]}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut deltas = Vec::new();
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::TextDelta { delta, .. } => deltas.push(delta),
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        server.abort();

        assert_eq!(deltas, vec!["Hello"]);
    }

    /// Every event of one stubbed Responses stream, through the first `Done`.
    async fn responses_stream_events(lines: &[&str]) -> Vec<LlmEvent> {
        let mut payload = lines.join("\n\n");
        payload.push_str("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );
        let mut stream = client.stream(&request);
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

    /// The last event's success outcome: stop reason and provider detail.
    fn responses_done(events: &[LlmEvent]) -> (StopReason, Option<ProviderStopDetail>) {
        match events.last() {
            Some(LlmEvent::Done {
                outcome:
                    LlmDoneOutcome::Success {
                        stop_reason,
                        stop_detail,
                        ..
                    },
            }) => (*stop_reason, stop_detail.as_deref().cloned()),
            other => panic!("expected a successful Done, got {other:?}"),
        }
    }

    /// An OpenAI refusal is never answer text. Streamed refusal
    /// deltas yield no `TextDelta`, and the response ends as a refusal with
    /// its text as the stop's provider detail.
    #[tokio::test]
    async fn responses_refusal_streams_no_text_and_ends_as_a_refusal() {
        let refusal = "I can't help with that.";
        let events = responses_stream_events(&[
            r#"data: {"type":"response.refusal.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":"I can't "}"#,
            r#"data: {"type":"response.refusal.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":"help with that."}"#,
            r#"data: {"type":"response.refusal.done","item_id":"msg_1","output_index":0,"content_index":0,"refusal":"I can't help with that."}"#,
            r#"data: {"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"refusal","refusal":"I can't help with that."}]}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
        ])
        .await;
        assert!(
            !events.iter().any(|event| matches!(
                event,
                LlmEvent::TextDelta { delta, .. } if delta.contains("help with that")
            )),
            "{events:?}"
        );
        assert_eq!(
            responses_done(&events),
            (
                StopReason::Refusal,
                Some(ProviderStopDetail::openai(
                    "refusal",
                    Some(refusal.to_string())
                ))
            )
        );
    }

    /// #1888: a `response.refusal.done` whose refusal is not a string never
    /// fails the stream. The refusal it closes still ends the response as a
    /// refusal, with the text its deltas streamed.
    #[tokio::test]
    async fn responses_malformed_refusal_done_still_ends_as_a_refusal() {
        let events = responses_stream_events(&[
            r#"data: {"type":"response.refusal.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":"I can't help with that."}"#,
            r#"data: {"type":"response.refusal.done","item_id":"msg_1","output_index":0,"content_index":0,"refusal":7}"#,
            r#"data: {"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
        ])
        .await;
        assert_eq!(
            responses_done(&events),
            (
                StopReason::Refusal,
                Some(ProviderStopDetail::openai(
                    "refusal",
                    Some("I can't help with that.".to_string())
                ))
            )
        );
    }

    /// The refusal wins over text and tool calls in the same response, as an
    /// Anthropic refusal does: the response ends as a refusal, so nothing of
    /// it is committed.
    #[tokio::test]
    async fn responses_refusal_wins_over_text_and_tool_calls() {
        for (label, output) in [
            (
                "text and refusal",
                r#"[{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"Sure, here is"},{"type":"refusal","refusal":"I can't continue."}]}]"#,
            ),
            (
                "tool call and refusal",
                r#"[{"type":"function_call","call_id":"call_1","name":"get_weather","arguments":"{\"location\":\"Tokyo\"}"},{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"refusal","refusal":"I can't continue."}]}]"#,
            ),
        ] {
            let completed = format!(
                r#"data: {{"type":"response.completed","response":{{"id":"resp_1","status":"completed","output":{output},"usage":{{"input_tokens":10,"output_tokens":5}}}}}}"#
            );
            let events = responses_stream_events(&[completed.as_str()]).await;
            assert_eq!(
                responses_done(&events),
                (
                    StopReason::Refusal,
                    Some(ProviderStopDetail::openai(
                        "refusal",
                        Some("I can't continue.".to_string())
                    ))
                ),
                "{label}"
            );
        }
    }

    /// A refusal streamed before a bare `[DONE]` (no terminal response) still
    /// ends the response as a refusal; a `content_filter` incomplete reason
    /// carries its raw reason.
    #[tokio::test]
    async fn responses_refusal_before_done_and_content_filter_carry_their_detail() {
        let events = responses_stream_events(&[
            r#"data: {"type":"response.refusal.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":"No."}"#,
            "data: [DONE]",
        ])
        .await;
        assert_eq!(
            responses_done(&events),
            (
                StopReason::Refusal,
                Some(ProviderStopDetail::openai(
                    "refusal",
                    Some("No.".to_string())
                ))
            )
        );

        let events = responses_stream_events(&[
            r#"data: {"type":"response.incomplete","response":{"id":"resp_2","status":"incomplete","incomplete_details":{"reason":"content_filter"},"output":[],"usage":{"input_tokens":10,"output_tokens":2}}}"#,
        ])
        .await;
        assert_eq!(
            responses_done(&events),
            (
                StopReason::ContentFilter,
                Some(ProviderStopDetail::openai("content_filter", None))
            )
        );
    }

    /// Watchdog liveness regression: Responses lifecycle events with no
    /// yielding handler (response.created, response.in_progress,
    /// response.output_item.added) plus SSE keepalive comments are real wire
    /// traffic. A chunk made only of them must surface as `WireLiveness` so a
    /// long reasoning-only stretch does not trip the inactivity watchdog.
    #[tokio::test]
    async fn stream_emits_wire_liveness_for_lifecycle_only_chunks() {
        let chunks = vec![
            concat!(
                "data: {\"type\":\"response.created\",",
                "\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n",
                "data: {\"type\":\"response.in_progress\",",
                "\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n",
                "data: {\"type\":\"response.output_item.added\",\"output_index\":0,",
                "\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\"}}\n\n",
                ": keepalive\n\n"
            )
            .to_string(),
            concat!(
                "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",",
                "\"output\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
                "data: [DONE]\n\n"
            )
            .to_string(),
        ];
        let (base_url, server) = spawn_openai_paced_sse_server(chunks).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5.6-terra",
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
            "a lifecycle-only chunk must surface wire liveness before the terminal event"
        );
    }

    #[tokio::test]
    async fn test_stream_maps_cached_tokens_from_completed_usage() {
        let payload = [
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[],"usage":{"input_tokens":100,"output_tokens":5,"input_tokens_details":{"cached_tokens":40}}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut usage_updates = Vec::new();
        while let Some(event) = stream.next().await {
            if let LlmEvent::UsageUpdate { usage } = event.expect("stream event") {
                usage_updates.push(usage);
            }
        }
        server.abort();

        assert_eq!(usage_updates.len(), 1);
        assert_eq!(usage_updates[0].input_tokens, 100);
        assert_eq!(usage_updates[0].output_tokens, 5);
        assert_eq!(usage_updates[0].cache_read_tokens, Some(40));
    }

    #[tokio::test]
    async fn test_stream_response_incomplete_at_4096_cap_preserves_partial_usage_and_done() {
        let payload = [
            r#"data: {"type":"response.incomplete","response":{"id":"resp_incomplete","status":"incomplete","incomplete_details":{"reason":"max_tokens"},"output":[{"type":"message","content":[{"type":"output_text","text":"{\"ops\":["}]}],"usage":{"input_tokens":1200,"output_tokens":4096,"output_tokens_details":{"reasoning_tokens":3072}}}}"#,
            r#"data: {"type":"response.completed","response":{"id":"resp_late","status":"completed","output":[],"usage":{"input_tokens":1200,"output_tokens":4096}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (base_url, server) =
            spawn_openai_stub_server_with_body(payload, Arc::clone(&seen)).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5.6-terra",
            vec![Message::User(UserMessage::text("return JSON".to_string()))],
        )
        .with_max_tokens(4096);

        let mut stream = client.stream(&request);
        let mut text = String::new();
        let mut usage_updates = Vec::new();
        let mut outcomes = Vec::new();
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::TextDelta { delta, .. } => text.push_str(&delta),
                LlmEvent::UsageUpdate { usage } => usage_updates.push(usage),
                LlmEvent::Done { outcome } => outcomes.push(outcome),
                _ => {}
            }
        }
        server.abort();

        assert_eq!(text, r#"{"ops":["#);
        assert_eq!(usage_updates.len(), 1);
        assert_eq!(usage_updates[0].input_tokens, 1200);
        assert_eq!(usage_updates[0].output_tokens, 4096);
        assert_eq!(
            outcomes.len(),
            1,
            "terminal event must yield exactly one Done"
        );
        assert!(matches!(
            outcomes[0],
            LlmDoneOutcome::Success {
                stop_reason: StopReason::MaxTokens,
                ..
            }
        ));
        let bodies = seen.lock().expect("seen request bodies");
        assert_eq!(bodies.len(), 1);
        assert_eq!(
            bodies[0].get("model").and_then(Value::as_str),
            Some("gpt-5.6-terra")
        );
        assert_eq!(
            bodies[0].get("max_output_tokens").and_then(Value::as_u64),
            Some(4096),
            "the regression must exercise the same outbound cap as the steward failure"
        );
    }

    #[tokio::test]
    async fn test_stream_response_incomplete_unknown_reason_fails_closed_once() {
        let payload = [
            r#"data: {"type":"response.incomplete","response":{"id":"resp_incomplete","status":"incomplete","incomplete_details":{"reason":"provider_policy_changed"},"output":[],"usage":{"input_tokens":10,"output_tokens":2}}}"#,
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5.6-terra",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut outcomes = Vec::new();
        while let Some(event) = stream.next().await {
            if let LlmEvent::Done { outcome } = event.expect("stream event") {
                outcomes.push(outcome);
            }
        }
        server.abort();

        assert_eq!(
            outcomes.len(),
            1,
            "terminal event must yield exactly one Done"
        );
        assert!(matches!(
            &outcomes[0],
            LlmDoneOutcome::Error {
                error: LlmError::IncompleteResponse { message }
            } if message.contains("provider_policy_changed")
        ));
    }

    #[tokio::test]
    async fn test_stream_terminal_event_missing_or_incompatible_response_fails_closed() {
        let cases = [
            r#"data: {"type":"response.completed"}"#,
            r#"data: {"type":"response.completed","response":{"status":"incomplete","output":[{"type":"message","content":[{"type":"output_text","text":"must not project"}]}],"usage":{"input_tokens":1,"output_tokens":1}}}"#,
            r#"data: {"type":"response.incomplete","response":{"output":[],"usage":{"input_tokens":1,"output_tokens":1}}}"#,
            r#"data: {"type":"response.incomplete","response":{"status":"completed","output":[],"usage":{"input_tokens":1,"output_tokens":1}}}"#,
            r#"data: {"type":"response.done","response":{"status":"failed","usage":{"input_tokens":1,"output_tokens":1}}}"#,
        ];

        for terminal in cases {
            let payload = [terminal, "data: [DONE]", ""].join("\n\n");
            let (base_url, server) = spawn_openai_stub_server(payload).await;
            let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
            let request = LlmRequest::new(
                "gpt-5.6-terra",
                vec![Message::User(UserMessage::text("hello".to_string()))],
            );

            let events = client
                .stream(&request)
                .collect::<Vec<_>>()
                .await
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
                .expect("terminal validation is represented by Done, not stream failure");
            server.abort();

            assert_eq!(
                events.len(),
                1,
                "malformed terminal must not project output or usage: {terminal}"
            );
            assert!(matches!(
                &events[0],
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error {
                        error: LlmError::StreamParseError { .. }
                    }
                }
            ));
        }
    }

    #[tokio::test]
    async fn test_stream_maps_cached_tokens_from_done_usage() {
        let payload = [
            r#"data: {"type":"response.done","response":{"status":"completed","output":[],"usage":{"input_tokens":101,"output_tokens":6,"input_tokens_details":{"cached_tokens":41}}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut usage_updates = Vec::new();
        while let Some(event) = stream.next().await {
            if let LlmEvent::UsageUpdate { usage } = event.expect("stream event") {
                usage_updates.push(usage);
            }
        }
        server.abort();

        assert_eq!(usage_updates.len(), 1);
        assert_eq!(usage_updates[0].input_tokens, 101);
        assert_eq!(usage_updates[0].output_tokens, 6);
        assert_eq!(usage_updates[0].cache_read_tokens, Some(41));
    }

    #[tokio::test]
    async fn test_stream_done_marker_after_delta_yields_success() {
        let payload = [
            r#"data: {"type":"response.output_text.delta","delta":"Hello"}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut deltas = Vec::new();
        let mut saw_success_done = false;
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::TextDelta { delta, .. } => deltas.push(delta),
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { stop_reason, .. },
                } => {
                    assert_eq!(stop_reason, StopReason::EndTurn);
                    saw_success_done = true;
                    break;
                }
                other => panic!("unexpected event: {other:?}"),
            }
        }
        server.abort();

        assert_eq!(deltas, vec!["Hello"]);
        assert!(
            saw_success_done,
            "[DONE] after streamed output should be accepted as a terminal fallback"
        );
    }

    #[tokio::test]
    async fn test_stream_done_marker_after_reasoning_delta_yields_success() {
        let payload = [
            r#"data: {"type":"response.reasoning_summary_text.delta","delta":"thinking"}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut reasoning_deltas = Vec::new();
        let mut saw_success_done = false;
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::ReasoningDelta { delta } => reasoning_deltas.push(delta),
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { stop_reason, .. },
                } => {
                    assert_eq!(stop_reason, StopReason::EndTurn);
                    saw_success_done = true;
                    break;
                }
                other => panic!("unexpected event: {other:?}"),
            }
        }
        server.abort();

        assert_eq!(reasoning_deltas, vec!["thinking"]);
        assert!(
            saw_success_done,
            "[DONE] after streamed reasoning should be accepted as a terminal fallback"
        );
    }

    #[tokio::test]
    async fn test_stream_done_marker_after_reasoning_meta_yields_success() {
        let payload = [
            r#"data: {"type":"response.reasoning.done","item":{"id":"rs_meta","summary":[],"encrypted_content":"enc_meta"}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut saw_reasoning_meta = false;
        let mut saw_success_done = false;
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::ReasoningComplete { text, meta } => {
                    assert_eq!(text, "");
                    assert!(matches!(
                        meta.as_deref(),
                        Some(ProviderMeta::OpenAi {
                            id,
                            encrypted_content: Some(encrypted),
                            ..
                        }) if id == "rs_meta" && encrypted == "enc_meta"
                    ));
                    saw_reasoning_meta = true;
                }
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { stop_reason, .. },
                } => {
                    assert_eq!(stop_reason, StopReason::EndTurn);
                    saw_success_done = true;
                    break;
                }
                other => panic!("unexpected event: {other:?}"),
            }
        }
        server.abort();

        assert!(saw_reasoning_meta);
        assert!(
            saw_success_done,
            "[DONE] after reasoning metadata should be accepted as a terminal fallback"
        );
    }

    #[tokio::test]
    async fn test_stream_done_marker_without_output_still_fails_incomplete() {
        let payload = ["data: [DONE]", ""].join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut saw_incomplete_done = false;
        while let Some(event) = stream.next().await {
            if let LlmEvent::Done {
                outcome: LlmDoneOutcome::Error { error },
            } = event.expect("stream event")
            {
                assert!(matches!(error, LlmError::IncompleteResponse { .. }));
                saw_incomplete_done = true;
                break;
            }
        }
        server.abort();

        assert!(
            saw_incomplete_done,
            "empty [DONE] streams should remain fail-closed"
        );
    }

    #[tokio::test]
    async fn test_web_search_call_blocks_are_emitted() {
        let payload = [
            r#"data: {"type":"response.web_search_call.searching","output_index":0,"item_id":"ws_123","sequence_number":1}"#,
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"web_search_call","id":"ws_123","status":"completed","action":{"type":"search","queries":["meerkat runtime"]}},{"type":"message","content":[{"type":"output_text","text":"done","annotations":[{"type":"url_citation","url":"https://example.com","title":"Example","start_index":0,"end_index":4}]}]}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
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

        assert_eq!(server_blocks.len(), 3);
        // All OpenAI web-search sub-events project to the typed WebSearch kind;
        // the provider-native sub-event discriminator lives in `content["type"]`.
        assert_eq!(server_blocks[0].0.as_deref(), Some("ws_123"));
        assert_eq!(server_blocks[0].1, ServerToolKind::WebSearch);
        assert_eq!(
            server_blocks[0].2["type"],
            "response.web_search_call.searching"
        );
        assert_eq!(server_blocks[1].0.as_deref(), Some("ws_123"));
        assert_eq!(server_blocks[1].1, ServerToolKind::WebSearch);
        assert_eq!(server_blocks[1].2["type"], "web_search_call");
        assert_eq!(
            server_blocks[1].2["action"]["queries"][0],
            "meerkat runtime"
        );
        assert_eq!(server_blocks[2].1, ServerToolKind::WebSearch);
        assert_eq!(server_blocks[2].2["type"], "message_annotations");
        assert_eq!(
            server_blocks[2].2["annotations"][0]["url"],
            "https://example.com"
        );
    }

    #[tokio::test]
    async fn empty_or_non_web_annotations_do_not_claim_web_search() {
        let payload = [
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"message","id":"msg_123","content":[{"type":"output_text","text":"ordinary","annotations":[]},{"type":"output_text","text":" file","annotations":[{"type":"file_citation","file_id":"file_123"}]}]}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("answer".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut text = String::new();
        let mut server_blocks = Vec::new();
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::TextDelta { delta, .. } => text.push_str(&delta),
                LlmEvent::ServerToolContent { kind, content, .. } => {
                    server_blocks.push((kind, content));
                }
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        server.abort();

        assert_eq!(text, "ordinary file");
        assert!(
            server_blocks.is_empty(),
            "annotation presence alone must not assert server-side web-search provenance: {server_blocks:?}"
        );
    }

    // =========================================================================
    // Response Parsing Tests
    // =========================================================================

    #[test]
    fn test_response_completed_parses_message_content() {
        // Test that response.completed event correctly parses message content array
        let response_json = serde_json::json!({
            "status": "completed",
            "output": [
                {
                    "type": "message",
                    "content": [
                        {"type": "output_text", "text": "Hello"},
                        {"type": "output_text", "text": " World"}
                    ]
                }
            ],
            "usage": {"input_tokens": 10, "output_tokens": 5}
        });

        // Verify structure matches what we expect to parse
        let output = response_json["output"].as_array().expect("output array");
        assert_eq!(output[0]["type"], "message");
        let content = output[0]["content"].as_array().expect("content array");
        assert_eq!(content[0]["type"], "output_text");
        assert_eq!(content[0]["text"], "Hello");
    }

    #[test]
    fn test_response_completed_parses_reasoning_item() {
        let response_json = serde_json::json!({
            "status": "completed",
            "output": [
                {
                    "type": "reasoning",
                    "id": "rs_abc123",
                    "summary": [
                        {"type": "summary_text", "text": "Let me think about this"}
                    ],
                    "encrypted_content": "encrypted_stuff_here"
                }
            ],
            "usage": {"input_tokens": 10, "output_tokens": 5}
        });

        let output = response_json["output"].as_array().expect("output array");
        let reasoning = &output[0];
        assert_eq!(reasoning["type"], "reasoning");
        assert_eq!(reasoning["id"], "rs_abc123");
        assert_eq!(reasoning["encrypted_content"], "encrypted_stuff_here");
        let summary = reasoning["summary"].as_array().expect("summary array");
        assert_eq!(summary[0]["text"], "Let me think about this");
    }

    #[test]
    fn test_response_completed_parses_function_call() {
        let response_json = serde_json::json!({
            "status": "completed",
            "output": [
                {
                    "type": "function_call",
                    "call_id": "call_xyz789",
                    "name": "get_weather",
                    "arguments": "{\"location\":\"Tokyo\"}"
                }
            ],
            "usage": {"input_tokens": 10, "output_tokens": 5}
        });

        let output = response_json["output"].as_array().expect("output array");
        let func_call = &output[0];
        assert_eq!(func_call["type"], "function_call");
        assert_eq!(func_call["call_id"], "call_xyz789");
        assert_eq!(func_call["name"], "get_weather");
        // arguments is a JSON STRING
        let args_str = func_call["arguments"].as_str().expect("string");
        let args: Value = serde_json::from_str(args_str).expect("valid json");
        assert_eq!(args["location"], "Tokyo");
    }

    // =========================================================================
    // Orphaned Reasoning Stripping Tests
    // =========================================================================

    #[test]
    fn test_orphaned_reasoning_at_end_is_stripped() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                // Reasoning-only response (e.g., stream interrupted after reasoning)
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Reasoning {
                        text: "Let me think".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAi {
                            id: "rs_orphan".to_string(),
                            encrypted_content: None,
                            phase: None,
                            response_id: None,
                        })),
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let body = build_projected_request_body(&client, &request);
        let input = body["input"].as_array().expect("input should be array");

        // Orphaned reasoning should be stripped, leaving only the user message
        assert_eq!(input.len(), 1);
        assert_eq!(input[0]["type"], "message");
        assert_eq!(input[0]["role"], "user");
    }

    #[test]
    fn test_orphaned_reasoning_before_user_message_is_stripped() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("First question".to_string())),
                // Reasoning without output, followed by next user turn
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Reasoning {
                        text: "Thinking...".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAi {
                            id: "rs_mid".to_string(),
                            encrypted_content: None,
                            phase: None,
                            response_id: None,
                        })),
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
                Message::User(UserMessage::text("Second question".to_string())),
            ],
        );

        let body = build_projected_request_body(&client, &request);
        let input = body["input"].as_array().expect("input should be array");

        // Reasoning followed by user message (not assistant output) should be stripped
        assert_eq!(input.len(), 2);
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[0]["content"], "First question");
        assert_eq!(input[1]["role"], "user");
        assert_eq!(input[1]["content"], "Second question");
    }

    #[test]
    fn test_orphaned_reasoning_before_tool_result_is_stripped() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let args = RawValue::from_string(r"{}".to_string()).unwrap();
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::ToolUse {
                        id: "call_123".to_string(),
                        name: "lookup".to_string(),
                        args,
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
                // Reasoning-only at end of one assistant message
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Reasoning {
                        text: "Thinking...".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAi {
                            id: "rs_before_tool".to_string(),
                            encrypted_content: None,
                            phase: None,
                            response_id: None,
                        })),
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
                // Next message is tool results; the reasoning-only message
                // must be dropped without breaking tool-call adjacency.
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::new(
                        "call_123".to_string(),
                        "result".to_string(),
                        false,
                    )],
                    created_at: meerkat_core::types::message_timestamp_now(),
                },
            ],
        );

        let body = build_projected_request_body(&client, &request);
        let input = body["input"].as_array().expect("input should be array");

        // Reasoning should be stripped; tool call/result adjacency remains.
        assert_eq!(input.len(), 3);
        assert_eq!(input[0]["type"], "message");
        assert_eq!(input[1]["type"], "function_call");
        assert_eq!(input[2]["type"], "function_call_output");
    }

    #[test]
    fn test_reasoning_followed_by_function_call_replays_reasoning() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let args = RawValue::from_string(r#"{"q":"test"}"#.to_string()).unwrap();
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![
                        AssistantBlock::Reasoning {
                            text: "I should search".to_string(),
                            meta: Some(Box::new(ProviderMeta::OpenAi {
                                id: "rs_valid".to_string(),
                                encrypted_content: Some("enc_valid".to_string()),
                                phase: None,
                                response_id: None,
                            })),
                        },
                        AssistantBlock::ToolUse {
                            id: "call_1".to_string(),
                            name: "search".into(),
                            args,
                            meta: None,
                        },
                    ],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let client = client.having_received(&request.messages);
        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input should be array");

        assert_eq!(input.len(), 3);
        assert_eq!(input[1]["type"], "reasoning");
        assert_eq!(input[1]["id"], "rs_valid");
        assert_eq!(input[1]["encrypted_content"], "enc_valid");
        assert_eq!(input[2]["type"], "function_call");
    }

    #[test]
    fn test_non_openai_reasoning_blocks_are_skipped() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![
                        AssistantBlock::Reasoning {
                            text: "Anthropic thinking".to_string(),
                            meta: Some(Box::new(ProviderMeta::Anthropic {
                                signature: "sig_abc".to_string(),
                            })),
                        },
                        AssistantBlock::Text {
                            text: "Answer".to_string(),
                            meta: None,
                        },
                    ],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let body = build_projected_request_body(&client, &request);
        let input = body["input"].as_array().expect("input should be array");

        // Non-OpenAI reasoning is not serialized at all, only text remains
        assert_eq!(input.len(), 2);
        assert_eq!(input[0]["type"], "message");
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[1]["type"], "message");
        assert_eq!(input[1]["role"], "assistant");
    }

    #[test]
    fn test_consecutive_orphaned_reasoning_items_all_stripped() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                // Two consecutive reasoning-only messages (e.g., repeated interruptions)
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Reasoning {
                        text: "First thought".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAi {
                            id: "rs_first".to_string(),
                            encrypted_content: Some("enc_1".to_string()),
                            phase: None,
                            response_id: None,
                        })),
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Reasoning {
                        text: "Second thought".to_string(),
                        meta: Some(Box::new(ProviderMeta::OpenAi {
                            id: "rs_second".to_string(),
                            encrypted_content: None,
                            phase: None,
                            response_id: None,
                        })),
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
                Message::User(UserMessage::text("Still here".to_string())),
            ],
        );

        let body = build_projected_request_body(&client, &request);
        let input = body["input"].as_array().expect("input should be array");

        // Both orphaned reasoning items stripped, only user messages remain
        assert_eq!(input.len(), 2);
        assert_eq!(input[0]["content"], "Hello");
        assert_eq!(input[1]["content"], "Still here");
    }

    // =========================================================================
    // Response Status Tests
    // =========================================================================

    #[test]
    fn test_stop_reason_from_response_status() {
        // completed with tool calls -> ToolUse
        let response_tool = serde_json::json!({
            "status": "completed",
            "output": [{"type": "function_call", "call_id": "1", "name": "x", "arguments": "{}"}]
        });
        let has_tools = response_tool["output"].as_array().is_some_and(|arr| {
            arr.iter()
                .any(|item| item.get("type").and_then(|t| t.as_str()) == Some("function_call"))
        });
        assert!(has_tools);

        // completed without tool calls -> EndTurn
        let response_text = serde_json::json!({
            "status": "completed",
            "output": [{"type": "message", "content": [{"type": "output_text", "text": "Hi"}]}]
        });
        let has_tools = response_text["output"].as_array().is_some_and(|arr| {
            arr.iter()
                .any(|item| item.get("type").and_then(|t| t.as_str()) == Some("function_call"))
        });
        assert!(!has_tools);
    }

    // =========================================================================
    // Reasoning encrypted_content replay tests
    // =========================================================================

    #[test]
    fn test_reasoning_without_encrypted_content_is_replayed_without_encrypted_content() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let args = RawValue::from_string(r#"{"q":"test"}"#.to_string()).unwrap();
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![
                        AssistantBlock::Reasoning {
                            text: "I should search".to_string(),
                            meta: Some(Box::new(ProviderMeta::OpenAi {
                                id: "rs_no_enc".to_string(),
                                encrypted_content: None,
                                phase: None,
                                response_id: None,
                            })),
                        },
                        AssistantBlock::ToolUse {
                            id: "call_1".to_string(),
                            name: "search".into(),
                            args,
                            meta: None,
                        },
                    ],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let client = client.having_received(&request.messages);
        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input should be array");

        assert_eq!(input.len(), 3);
        assert_eq!(input[0]["type"], "message");
        assert_eq!(input[1]["type"], "reasoning");
        assert_eq!(input[1]["id"], "rs_no_enc");
        assert!(input[1].get("encrypted_content").is_none());
        assert_eq!(input[2]["type"], "function_call");
    }

    #[test]
    fn test_reasoning_with_encrypted_content_is_replayed() {
        use meerkat_core::BlockAssistantMessage;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Hello".to_string())),
                Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![
                        AssistantBlock::Reasoning {
                            text: "Let me think".to_string(),
                            meta: Some(Box::new(ProviderMeta::OpenAi {
                                id: "rs_enc".to_string(),
                                encrypted_content: Some("enc_data_here".to_string()),
                                phase: None,
                                response_id: None,
                            })),
                        },
                        AssistantBlock::Text {
                            text: "Here is my answer".to_string(),
                            meta: None,
                        },
                    ],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                    created_at: meerkat_core::types::message_timestamp_now(),
                    assistant_message_id: None,
                }),
            ],
        );

        let client = client.having_received(&request.messages);
        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input should be array");

        assert_eq!(input.len(), 3);
        assert_eq!(input[1]["type"], "reasoning");
        assert_eq!(input[1]["id"], "rs_enc");
        assert_eq!(input[1]["encrypted_content"], "enc_data_here");
        assert_eq!(input[2]["type"], "message");
    }

    // =========================================================================
    // Stream deduplication tests
    // =========================================================================

    #[tokio::test]
    async fn test_stream_does_not_duplicate_tool_calls_when_completed_replays() {
        let payload = [
            // Streaming tool call events
            r#"data: {"type":"response.function_call_arguments.delta","call_id":"call_1","name":"get_weather","delta":"{\"loc"}"#,
            r#"data: {"type":"response.function_call_arguments.delta","call_id":"call_1","delta":"ation\":\"Tokyo\"}"}"#,
            r#"data: {"type":"response.function_call_arguments.done","call_id":"call_1","name":"get_weather","arguments":"{\"location\":\"Tokyo\"}"}"#,
            // response.completed replays the same tool call
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","call_id":"call_1","name":"get_weather","arguments":"{\"location\":\"Tokyo\"}"}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            r#"data: {"type":"response.done","response":{"status":"completed","output":[{"type":"function_call","call_id":"call_1","name":"get_weather","arguments":"{\"location\":\"Tokyo\"}"}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("weather".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut tool_completes = Vec::new();
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::ToolCallComplete { id, .. } => tool_completes.push(id),
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        server.abort();

        // Should only get one ToolCallComplete, not duplicated from response.completed
        assert_eq!(tool_completes.len(), 1);
        assert_eq!(tool_completes[0], "call_1");
    }

    #[tokio::test]
    async fn test_stream_function_call_arguments_can_reference_output_item_id() {
        let payload = [
            r#"data: {"type":"response.output_item.added","item":{"id":"fc_1","type":"function_call","status":"in_progress","arguments":"","call_id":"call_1","name":"datetime"},"output_index":0,"sequence_number":1}"#,
            r#"data: {"type":"response.function_call_arguments.delta","delta":"{}","item_id":"fc_1","output_index":0,"sequence_number":2}"#,
            r#"data: {"type":"response.function_call_arguments.done","arguments":"{}","item_id":"fc_1","output_index":0,"sequence_number":3}"#,
            r#"data: {"type":"response.output_item.done","item":{"id":"fc_1","type":"function_call","status":"completed","arguments":"{}","call_id":"call_1","name":"datetime"},"output_index":0,"sequence_number":4}"#,
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("date".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut tool_completes = Vec::new();
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::ToolCallComplete { id, name, args, .. } => {
                    tool_completes.push((id, name, args));
                }
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        server.abort();

        assert_eq!(tool_completes.len(), 1);
        assert_eq!(tool_completes[0].0, "call_1");
        assert_eq!(tool_completes[0].1, "datetime");
        assert_eq!(tool_completes[0].2, serde_json::json!({}));
    }

    /// Where a function call's arguments go: the value of the streamed call
    /// keeps a key the JSON layer reserves for itself, for the stream
    /// adapter's check, and the final block carries the arguments as the
    /// provider wrote them, for the agent loop's check. Both refuse them.
    ///
    /// Arguments in which the layer's own token is the first key of an
    /// object reach neither: the response fails as one whose tool call
    /// arguments are not JSON.
    #[tokio::test]
    async fn a_function_call_with_a_reserved_key_in_its_arguments_reaches_both_checks() {
        fn payload(arguments: &str) -> String {
            let done = serde_json::json!({
                "type": "response.function_call_arguments.done",
                "call_id": "call_1",
                "name": "get_weather",
                "arguments": arguments,
            });
            let completed = serde_json::json!({
                "type": "response.completed",
                "response": {
                    "status": "completed",
                    "output": [{
                        "type": "function_call",
                        "call_id": "call_1",
                        "name": "get_weather",
                        "arguments": arguments,
                    }],
                    "usage": { "input_tokens": 10, "output_tokens": 5 },
                },
            });
            [
                format!("data: {done}"),
                format!("data: {completed}"),
                "data: [DONE]".to_string(),
                String::new(),
            ]
            .join("\n\n")
        }
        async fn events(arguments: &str) -> Vec<LlmEvent> {
            let (base_url, server) = spawn_openai_stub_server(payload(arguments)).await;
            let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
            let request = LlmRequest::new(
                "gpt-5-mini",
                vec![Message::User(UserMessage::text("weather".to_string()))],
            );
            let mut stream = client.stream(&request);
            let mut events = Vec::new();
            while let Some(event) = stream.next().await {
                let event = event.expect("stream event");
                let done = matches!(event, LlmEvent::Done { .. });
                events.push(event);
                if done {
                    break;
                }
            }
            server.abort();
            events
        }

        let refused = r#"{"location":"Tokyo","$serde_json::private::RawValue":"{}"}"#;
        let seen = events(refused).await;
        let streamed: Vec<&Value> = seen
            .iter()
            .filter_map(|event| match event {
                LlmEvent::ToolCallComplete { args, .. } => Some(args),
                _ => None,
            })
            .collect();
        let [args] = streamed.as_slice() else {
            panic!("one streamed call: {seen:?}");
        };
        assert_eq!(
            meerkat_core::ToolArgumentsRefusal::of_value(args),
            Some(meerkat_core::ToolArgumentsRefusal::ReservedKey),
            "the value handed to the stream adapter keeps the key"
        );
        let final_calls: Vec<&serde_json::value::RawValue> = seen
            .iter()
            .filter_map(|event| match event {
                LlmEvent::AssistantOutput { blocks } => Some(blocks),
                _ => None,
            })
            .flatten()
            .filter_map(|block| match block {
                meerkat_core::AssistantBlock::ToolUse { args, .. } => Some(args.as_ref()),
                _ => None,
            })
            .collect();
        let [args] = final_calls.as_slice() else {
            panic!("one call in the final blocks: {seen:?}");
        };
        assert_eq!(
            args.get(),
            refused,
            "the final block carries the arguments as the provider wrote them"
        );
        assert_eq!(
            meerkat_core::ToolArgumentsRefusal::of_raw_json(args),
            Some(meerkat_core::ToolArgumentsRefusal::ReservedKey),
            "which the agent loop's check refuses"
        );

        let own_token = r#"{"$serde_json::private::RawValue":"{\"location\":\"Tokyo\"}"}"#;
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
                }) if message.contains("invalid OpenAI tool call arguments JSON")
            ),
            "the response fails as arguments that are not JSON: {:?}",
            seen.last()
        );
    }

    #[tokio::test]
    async fn test_stream_malformed_function_call_arguments_done_fails_closed() {
        let payload = [
            r#"data: {"type":"response.function_call_arguments.done","call_id":"call_bad","name":"get_weather","arguments":"{\"location\":"}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("weather".to_string()))],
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
                .contains("invalid OpenAI tool call arguments JSON"),
            "error should name invalid OpenAI tool args: {error}"
        );
    }

    #[tokio::test]
    async fn test_stream_does_not_duplicate_reasoning_when_completed_replays() {
        let payload = [
            // Streaming reasoning events
            r#"data: {"type":"response.reasoning_summary_text.delta","delta":"thinking..."}"#,
            r#"data: {"type":"response.reasoning.done","item":{"id":"rs_1","summary":[{"type":"summary_text","text":"thinking..."}],"encrypted_content":"enc_xyz"}}"#,
            // response.completed replays the same reasoning
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"thinking..."}],"encrypted_content":"enc_xyz"},{"type":"message","content":[{"type":"output_text","text":"Hello"}]}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            r#"data: {"type":"response.done","response":{"status":"completed","output":[],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let mut stream = client.stream(&request);
        let mut reasoning_completes = 0;
        while let Some(event) = stream.next().await {
            match event.expect("stream event") {
                LlmEvent::ReasoningComplete { .. } => reasoning_completes += 1,
                LlmEvent::Done { .. } => break,
                _ => {}
            }
        }
        server.abort();

        // Should only get one ReasoningComplete, not duplicated from response.completed
        assert_eq!(reasoning_completes, 1);
    }

    #[tokio::test]
    async fn test_agent_adapter_accepts_reasoning_only_completed_response() {
        let payload = [
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning","id":"rs_silent","summary":[],"encrypted_content":"enc_silent"}],"usage":{"input_tokens":10,"output_tokens":409770}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = Arc::new(OpenAiClient::new_with_base_url(
            "test-key".to_string(),
            base_url,
        ));
        let adapter = LlmClientAdapter::new(client, "gpt-5.5".to_string());

        let result = meerkat_core::AgentLlmClient::stream_response(
            &adapter,
            &[Message::User(UserMessage::text("ack silently".to_string()))],
            &[],
            1024,
            None,
            None,
        )
        .await
        .expect("reasoning-only OpenAI response should assemble successfully");
        server.abort();

        assert_eq!(result.usage().output_tokens, 409770);
        assert!(matches!(
            result.blocks(),
            [AssistantBlock::Reasoning { text, meta }]
                if text.is_empty() && meta.is_some()
        ));
        assert!(
            result
                .blocks()
                .iter()
                .any(|block| matches!(block, AssistantBlock::Reasoning { .. })),
            "adapter should preserve the reasoning item for the core commit boundary"
        );
    }

    #[tokio::test]
    async fn test_agent_adapter_preserves_reasoning_delta_when_completed_omits_reasoning_item() {
        let payload = [
            r#"data: {"type":"response.reasoning_summary_text.delta","delta":"thinking then silent"}"#,
            r#"data: {"type":"response.completed","response":{"status":"completed","output":[],"usage":{"input_tokens":10,"output_tokens":409770}}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = Arc::new(OpenAiClient::new_with_base_url(
            "test-key".to_string(),
            base_url,
        ));
        let adapter = LlmClientAdapter::new(client, "gpt-5.5".to_string());

        let result = meerkat_core::AgentLlmClient::stream_response(
            &adapter,
            &[Message::User(UserMessage::text("ack silently".to_string()))],
            &[],
            1024,
            None,
            None,
        )
        .await
        .expect("terminal OpenAI stream should preserve pending reasoning deltas");
        server.abort();

        assert_eq!(result.usage().output_tokens, 409770);
        assert!(matches!(
            result.blocks(),
            [AssistantBlock::Reasoning { text, meta }]
                if text == "thinking then silent" && meta.is_none()
        ));
        assert!(
            meerkat_core::assistant_blocks_have_visible_or_actionable_output(result.blocks()),
            "pending reasoning summary text should satisfy the core commit predicate"
        );
    }

    #[tokio::test]
    async fn test_stream_error_event_yields_done_with_error() {
        let payload = [
            r#"data: {"type":"error","error":{"code":"server_error","message":"Internal server error"}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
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
                    matches!(error, LlmError::ServerError { status: 500, .. }),
                    "expected ServerError, got: {error:?}"
                );
                let msg = error.to_string();
                assert!(
                    msg.contains("Internal server error"),
                    "error should contain message: {msg}"
                );
                saw_error_done = true;
                break;
            }
        }
        server.abort();

        assert!(saw_error_done, "Expected Done with error outcome");
    }

    #[tokio::test]
    async fn test_stream_response_failed_yields_done_with_error() {
        let payload = [
            r#"data: {"type":"response.failed","response":{"id":"resp_fail","status":"failed","error":{"code":"server_error","message":"reasoning decryption failed"}}}"#,
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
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
                    matches!(error, LlmError::ServerError { status: 500, .. }),
                    "expected ServerError, got: {error:?}"
                );
                let msg = error.to_string();
                assert!(
                    msg.contains("reasoning decryption failed"),
                    "error should contain message: {msg}"
                );
                saw_error_done = true;
                break;
            }
        }
        server.abort();

        assert!(
            saw_error_done,
            "Expected Done with error outcome from response.failed"
        );
    }

    #[tokio::test]
    async fn response_failed_server_is_overloaded_is_typed_retryable() {
        let payload = [
            r#"data: {"type":"response.failed","response":{"id":"resp_overloaded","status":"failed","error":{"code":"server_is_overloaded","message":"The server is overloaded. Please retry later."},"usage":{"input_tokens":0}}}"#,
            "",
        ]
        .join("\n\n");
        let (base_url, server) = spawn_openai_stub_server(payload).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url);
        let request = LlmRequest::new(
            "gpt-5-mini",
            vec![Message::User(UserMessage::text("hello".to_string()))],
        );

        let counter = meerkat_core::ModelRequestCounter::default();
        let projection = client
            .project_replay_request(&request.messages)
            .expect("replay");
        let prepared = PreparedLlmRequest::from_projection(request, projection)
            .with_model_request_counter(counter.clone());
        let mut stream = client.stream_prepared(&prepared);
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

        let error = observed.expect("response.failed must yield a terminal error event");
        assert!(matches!(&error, LlmError::ServerOverloaded));
        assert_eq!(counter.count(), Some(1));
        assert_eq!(
            counter.observed_requests()[0].reported_usage,
            Some(meerkat_core::ModelRequestTokenUsage::new(Some(0), None)),
            "the failed response reported zero input, not zero output"
        );
        let meerkat_core::error::LlmFailureReason::ProviderError(provider_error) =
            error.failure_reason()
        else {
            panic!("overload must retain a typed provider failure");
        };
        assert_eq!(
            provider_error.kind,
            meerkat_core::error::LlmProviderErrorKind::ServerOverloaded
        );
        assert!(provider_error.is_retryable());
    }

    #[test]
    fn insufficient_quota_stream_error_terminalizes_instead_of_retrying() {
        let error = map_responses_stream_error(
            "insufficient_quota",
            "You exceeded your current quota, please check your plan and billing details.",
        );

        assert!(
            matches!(&error, LlmError::QuotaExhausted { .. }),
            "insufficient_quota must classify as exhausted quota, got {error:?}"
        );
        assert!(!error.is_retryable());
        let meerkat_core::error::LlmFailureReason::ProviderError(provider_error) =
            error.failure_reason()
        else {
            panic!("exhausted quota must retain a typed provider carrier");
        };
        assert!(!provider_error.is_retryable());
    }

    #[test]
    fn unrecognized_stream_error_code_defaults_to_retryable_unknown() {
        let error = map_responses_stream_error(
            "future_transient_provider_error",
            "provider asks the caller to try again later",
        );

        assert!(matches!(&error, LlmError::Unknown { .. }));
        assert!(error.is_retryable());
        let meerkat_core::error::LlmFailureReason::ProviderError(provider_error) =
            error.failure_reason()
        else {
            panic!("unknown provider failure must retain a typed provider carrier");
        };
        assert_eq!(
            provider_error.kind,
            meerkat_core::error::LlmProviderErrorKind::Unknown
        );
        assert!(provider_error.is_retryable());
    }

    // =========================================================================
    // Multimodal content (ContentBlock::Image) serialization tests
    // =========================================================================

    #[test]
    fn openai_user_message_with_image() {
        use meerkat_core::ContentBlock;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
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

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input array");
        let user_item = &input[0];

        assert_eq!(user_item["type"], "message");
        assert_eq!(user_item["role"], "user");

        // Content should be an array with typed content parts
        let content = user_item["content"].as_array().expect("content array");
        assert_eq!(content.len(), 2);

        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[0]["text"], "describe this");

        assert_eq!(content[1]["type"], "input_image");
        assert_eq!(
            content[1]["image_url"], "data:image/png;base64,iVBOR...",
            "should be a data URI"
        );

        // source_path must NOT leak
        let body_str = serde_json::to_string(&body).unwrap();
        assert!(
            !body_str.contains("source_path"),
            "source_path must never appear in provider payload"
        );
        assert!(
            !body_str.contains("/tmp/img.png"),
            "source_path value must never appear in provider payload"
        );
    }

    #[test]
    fn openai_system_notice_with_image_emits_typed_image_part() {
        use meerkat_core::{
            SystemNoticeDirection, SystemNoticeKind, SystemNoticeMessage, SystemNoticePeer,
        };

        let client = OpenAiClient::new("test-key".to_string());
        let mut request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::SystemNotice(SystemNoticeMessage::with_block(
                SystemNoticeKind::Comms,
                None,
                SystemNoticeBlock::Comms {
                    sender_taint: None,
                    kind: meerkat_core::types::CommsNoticeKind::Message,
                    direction: SystemNoticeDirection::Incoming,
                    peer: Some(SystemNoticePeer {
                        id: meerkat_core::comms::PeerId::new(),
                        display_name: Some("operator".to_string()),
                    }),
                    request_id: None,
                    intent: None,
                    status: None,
                    summary: None,
                    payload: None,
                    content: vec![
                        ContentBlock::Text {
                            text: "describe this poster".to_string(),
                        },
                        ContentBlock::Image {
                            media_type: "image/png".to_string(),
                            data: ImageData::Inline {
                                data: "iVBOR...".to_string(),
                            },
                        },
                    ],
                    delivery_id: None,
                    in_reply_to: None,
                },
            ))],
        );
        request.messages = client
            .project_replay_messages(&request.messages)
            .expect("project system notice");

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input array");
        let notice_item = &input[0];

        assert_eq!(notice_item["type"], "message");
        assert_eq!(notice_item["role"], "user");
        let content = notice_item["content"].as_array().expect("content array");
        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[1]["type"], "input_image");
        assert_eq!(content[1]["image_url"], "data:image/png;base64,iVBOR...");
    }

    #[test]
    fn openai_comms_response_blocks_lower_once() {
        use meerkat_core::{
            SystemNoticeDirection, SystemNoticeKind, SystemNoticeMessage, SystemNoticePeer,
        };

        let client = OpenAiClient::new("test-key".to_string());
        let mut request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::SystemNotice(SystemNoticeMessage::with_block(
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
            ))],
        );
        request.messages = client
            .project_replay_messages(&request.messages)
            .expect("project comms response");

        let body = client.build_request_body(&request).expect("build request");
        let rendered = body["input"][0]["content"].to_string();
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
    fn openai_runtime_notice_content_lowers_in_order_once() {
        use meerkat_core::{SystemNoticeKind, SystemNoticeMessage};

        let client = OpenAiClient::new("test-key".to_string());
        let mut request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::SystemNotice(SystemNoticeMessage::with_block(
                SystemNoticeKind::Generic,
                None,
                SystemNoticeBlock::RuntimeNotice {
                    category: "consent_attempt".to_string(),
                    detail: Some("correlated result".to_string()),
                    payload: Some(serde_json::json!({"payload_marker": "never-projected"})),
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
            ))],
        );
        request.messages = client
            .project_replay_messages(&request.messages)
            .expect("project runtime notice");

        let body = client.build_request_body(&request).expect("build request");
        assert!(!body.to_string().contains("never-projected"));
        let input = body["input"].as_array().expect("input array");
        assert_eq!(input[0]["role"], "user");
        let parts: Vec<(String, String)> = input[0]["content"]
            .as_array()
            .expect("content array")
            .iter()
            .map(|part| {
                (
                    part["type"].as_str().unwrap_or_default().to_owned(),
                    part["text"]
                        .as_str()
                        .or_else(|| part["image_url"].as_str())
                        .unwrap_or_default()
                        .to_owned(),
                )
            })
            .collect();
        let expected: Vec<(String, String)> = [
            ("input_text", "correlated result"),
            ("input_text", "first"),
            ("input_image", "data:image/png;base64,aW1hZ2Ux"),
            ("input_text", "second"),
            ("input_image", "data:image/png;base64,aW1hZ2Uy"),
            ("input_text", "{\"rows\":2}"),
        ]
        .iter()
        .map(|(kind, value)| ((*kind).to_owned(), (*value).to_owned()))
        .collect();
        assert_eq!(
            parts, expected,
            "detail first, then the content in order, once"
        );
    }

    #[test]
    fn openai_text_only_user_message_stays_string() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::User(UserMessage::text("just text"))],
        );

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input array");

        // Text-only user message content should remain a plain string
        assert!(
            input[0]["content"].is_string(),
            "text-only user message content should be a string"
        );
        assert_eq!(input[0]["content"], "just text");
    }

    #[test]
    fn openai_tool_result_with_inline_image_emits_responses_parts_array() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Take a screenshot")),
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::with_blocks(
                        "call_1".to_string(),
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

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input array");

        // Tool result item
        let tool_output = &input[1];
        assert_eq!(tool_output["type"], "function_call_output");
        assert_eq!(tool_output["call_id"], "call_1");

        let output = tool_output["output"]
            .as_array()
            .expect("output should be an array when images are present");
        assert_eq!(output[0]["type"], "input_text");
        assert_eq!(output[0]["text"], "screenshot taken");
        assert_eq!(output[1]["type"], "input_image");
        assert_eq!(output[1]["image_url"], "data:image/png;base64,iVBOR...");
    }

    #[test]
    fn openai_tool_result_with_blob_image_uses_text_projection_part() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![
                Message::User(UserMessage::text("Take a screenshot")),
                Message::ToolResults {
                    results: vec![meerkat_core::ToolResult::with_blocks(
                        "call_1".to_string(),
                        vec![
                            ContentBlock::Text {
                                text: "screenshot stored".to_string(),
                            },
                            ContentBlock::Image {
                                media_type: "image/png".to_string(),
                                data: ImageData::Blob {
                                    blob_id: "sha256:abc".into(),
                                },
                            },
                        ],
                        false,
                    )],
                    created_at: meerkat_core::types::message_timestamp_now(),
                },
            ],
        );

        let body = client.build_request_body(&request).expect("build request");
        let input = body["input"].as_array().expect("input array");
        let output = input[1]["output"].as_array().expect("output array");

        assert_eq!(output[0]["type"], "input_text");
        assert_eq!(output[0]["text"], "screenshot stored");
        assert_eq!(output[1]["type"], "input_text");
        assert_eq!(output[1]["text"], "[image: image/png]");
    }

    // =========================================================================
    // Web search tool injection tests
    // =========================================================================

    #[test]
    fn test_web_search_tool_appended_openai() {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-4.1-mini",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef::new(
            "my_tool",
            "A test tool",
            serde_json::json!({"type": "object"}),
        ))])
        .with_openai_tag_merge(|t| {
            t.web_search = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({"type": "web_search"}),
                ),
            );
        });
        let body = client.build_request_body(&request).expect("build request");
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(tools.len(), 2, "should have regular tool + web_search");
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[1]["type"], "web_search");
    }

    #[test]
    fn test_web_search_only_openai() {
        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-4.1-mini",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_openai_tag_merge(|t| {
            t.web_search = Some(
                meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                    &serde_json::json!({"type": "web_search"}),
                ),
            );
        });
        let body = client.build_request_body(&request).expect("build request");
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["type"], "web_search");
    }

    #[test]
    fn test_no_web_search_when_absent_openai() {
        use meerkat_core::ToolDef;
        use std::sync::Arc;

        let client = OpenAiClient::new("test-key".to_string());
        let request = LlmRequest::new(
            "gpt-4.1-mini",
            vec![Message::User(UserMessage::text("test".to_string()))],
        )
        .with_tools(vec![Arc::new(ToolDef::new(
            "my_tool",
            "A test tool",
            serde_json::json!({"type": "object"}),
        ))]);
        let body = client.build_request_body(&request).expect("build request");
        let tools = body["tools"].as_array().expect("tools should be array");
        assert_eq!(tools.len(), 1, "should only have the regular tool");
        assert_eq!(tools[0]["type"], "function");
    }

    #[tokio::test]
    async fn prepared_dispatch_preserves_projected_body_and_backend_cache_evidence() {
        for backend in ["public", "chatgpt", "azure"] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let payload = concat!(
                "data: {\"type\":\"response.completed\",",
                "\"response\":{\"status\":\"completed\",\"output\":[]}}\n\n"
            )
            .to_string();
            let (base_url, server) = match backend {
                "chatgpt" => spawn_chatgpt_stub_server(payload, Arc::clone(&seen)).await,
                "azure" => {
                    let (base_url, server) = spawn_azure_responses_stub_server(
                        payload,
                        Arc::clone(&seen),
                        Arc::new(Mutex::new(Vec::new())),
                    )
                    .await;
                    (format!("{base_url}/openai"), server)
                }
                _ => spawn_openai_stub_server_with_body(payload, Arc::clone(&seen)).await,
            };
            let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url)
                .with_image_input_support(false);
            let client = match backend {
                "chatgpt" => client.with_chatgpt_backend_wire(),
                "azure" => client.with_azure_openai_wire(AzureOpenAiWireConfig::default()),
                _ => client,
            };
            let request = LlmRequest::new(
                "gpt-5.6-sol",
                vec![Message::User(UserMessage::with_blocks(vec![
                    ContentBlock::Text {
                        text: "inspect this".to_string(),
                    },
                    ContentBlock::Image {
                        media_type: "image/png".to_string(),
                        data: ImageData::Inline {
                            data: "PREPARED_IMAGE_BYTES".to_string(),
                        },
                    },
                ]))],
            )
            .with_openai_tag_merge(|tag| {
                tag.prompt_cache_key = Some("prepared-cache-key".to_string());
                tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
                    mode: Some(OpenAiPromptCacheMode::Explicit),
                    ttl: None,
                });
            });
            let canonical = request.messages.clone();
            let projection = client.project_replay_request(&canonical).unwrap();
            let prepared = PreparedLlmRequest::from_projection(request, projection);
            let before = serde_json::to_value(prepared.request()).unwrap();
            assert_eq!(
                serde_json::to_value(
                    client
                        .project_replay_messages(&prepared.request().messages)
                        .unwrap()
                )
                .unwrap(),
                before["messages"],
                "{backend}: preparing and dispatching must not change replay twice"
            );
            let pressure = client
                .prepared_request_pressure(&prepared)
                .unwrap()
                .unwrap();
            let claims = client
                .prepared_cache_breakpoints(&prepared, &canonical)
                .unwrap();
            let events = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                client.stream_prepared(&prepared).collect::<Vec<_>>(),
            )
            .await;
            server.abort();
            let _ = server.await;

            let events = events.expect("prepared dispatch completes");
            assert!(events.iter().all(Result::is_ok), "{backend}: {events:?}");
            assert!(events.iter().any(|event| matches!(
                event,
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { .. },
                    ..
                })
            )));
            let bodies = seen.lock().expect("request body capture lock");
            assert_eq!(bodies.len(), 1, "{backend}: one physical request");
            let encoded = serde_json::to_vec(&bodies[0]).unwrap();
            let rendered = String::from_utf8(encoded.clone()).unwrap();
            assert!(!rendered.contains("PREPARED_IMAGE_BYTES"));
            assert!(!rendered.contains("input_image"));
            assert!(rendered.contains("[image: image/png]"));
            assert_eq!(pressure.encoded_bytes, encoded.len() as u64);
            assert_eq!(
                pressure.lowered_request_provenance,
                Some(meerkat_core::LoweredRequestProvenance::from_body(
                    Provider::OpenAI,
                    meerkat_core::LoweredRequestEncoding::OpenAiResponsesJson,
                    &encoded,
                ))
            );
            assert_eq!(rendered.contains("prompt_cache_"), backend == "public");
            assert_eq!(claims.is_empty(), backend != "public");
            assert_eq!(serde_json::to_value(prepared.request()).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn stream_dispatch_applies_non_vision_replay_to_captured_request() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let payload = concat!(
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
            "data: {\"type\":\"response.done\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
        )
        .to_string();
        let (base_url, server) =
            spawn_openai_stub_server_with_body(payload, Arc::clone(&seen)).await;
        let client = OpenAiClient::new_with_base_url("test-key".to_string(), base_url)
            .with_image_input_support(false);
        let request = LlmRequest::new(
            "gpt-5.4",
            vec![Message::SystemNotice(SystemNoticeMessage::with_block(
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
                            data: "NESTED_IMAGE_BYTES".to_string(),
                        },
                    }],
                },
            ))],
        );

        let events = client.stream(&request).collect::<Vec<_>>().await;
        assert!(events.iter().all(Result::is_ok));
        let bodies = seen.lock().expect("request body capture lock");
        assert_eq!(bodies.len(), 1);
        let encoded = serde_json::to_string(&bodies[0]).expect("encode captured request");
        assert!(!encoded.contains("NESTED_IMAGE_BYTES"));
        assert!(!encoded.contains("input_image"));
        assert!(encoded.contains("[image: image/png]"));
        server.abort();
    }

    #[test]
    fn replay_projection_rejects_duplicate_tool_use_ids() {
        let client = OpenAiClient::new("test-key".to_string());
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
        let client = OpenAiClient::new("test-key".to_string());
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
        let client = OpenAiClient::new("test-key".to_string());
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
    fn mcp_structured_openai_nested_result_reaches_request_body() {
        let client = OpenAiClient::new("test-key".into());
        let body = client
            .build_request_body(&mcp_structured_request("gpt-5.4", false))
            .unwrap();
        let result = &body["input"][2];
        assert_eq!(result["type"], "function_call_output");
        assert_eq!(result["call_id"], "call-structured");
        assert_eq!(
            serde_json::from_str::<Value>(result["output"].as_str().unwrap()).unwrap(),
            mcp_structured_payload()
        );
    }

    #[test]
    fn mcp_structured_openai_mixed_result_keeps_order_and_image() {
        let client = OpenAiClient::new("test-key".into());
        let body = client
            .build_request_body(&mcp_structured_request("gpt-5.4", true))
            .unwrap();
        let result = &body["input"][2];
        assert_eq!(result["type"], "function_call_output");
        assert_eq!(result["call_id"], "call-structured");
        let parts = result["output"].as_array().unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(
            parts[0],
            serde_json::json!({"type": "input_text", "text": "before"})
        );
        assert_eq!(
            parts[1],
            serde_json::json!({"type": "input_image", "image_url": "data:image/png;base64,cG5n"})
        );
        assert_eq!(
            parts[2],
            serde_json::json!({"type": "input_text", "text": "after"})
        );
        assert_eq!(parts[3]["type"], "input_text");
        assert_eq!(
            serde_json::from_str::<Value>(parts[3]["text"].as_str().unwrap()).unwrap(),
            mcp_structured_payload()
        );
    }

    /// A derived `call_id` has the derived shape and fits the bound,
    /// whatever the stored id. The value for a known input is pinned: the
    /// derivation is part of what a request carries from one turn to the
    /// next.
    #[test]
    fn derived_call_id_has_the_derived_shape_and_fits_the_bound() {
        let long = "x".repeat(10_000);
        for stored in ["", "call_1", long.as_str()] {
            let derived = derived_call_id(stored);
            assert!(has_derived_call_id_shape(&derived));
            assert_eq!(
                derived.len(),
                DERIVED_CALL_ID_PREFIX.len() + DERIVED_CALL_ID_HEX_DIGITS
            );
            assert!(derived.len() <= RESPONSES_CALL_ID_MAX_BYTES);
            assert_eq!(derived, derived_call_id(stored));
        }
        assert_eq!(
            derived_call_id("abc"),
            "call_sha256_ba7816bf8f01cfea414140de5dae2223"
        );
    }

    /// The derived shape is the prefix and exactly the hex digits: nothing
    /// shorter, longer, upper case or under another prefix has it.
    #[test]
    fn derived_call_id_shape_is_the_prefix_and_exactly_the_hex_digits() {
        let derived = derived_call_id("abc");
        assert!(has_derived_call_id_shape(&derived));
        assert!(!has_derived_call_id_shape(&derived[..derived.len() - 1]));
        assert!(!has_derived_call_id_shape(&format!("{derived}0")));
        assert!(!has_derived_call_id_shape(&derived.to_uppercase()));
        assert!(!has_derived_call_id_shape(
            &derived.replace("call_sha256_", "call_sha512_")
        ));
        assert!(!has_derived_call_id_shape(
            "call_sha256_ba7816bf8f01cfea414140de5dae222g"
        ));
        assert!(!has_derived_call_id_shape("call_1"));
        assert!(!has_derived_call_id_shape(""));
    }

    /// An id within the bound that has not the derived shape is written as
    /// stored and borrowed; any other is derived.
    #[test]
    fn responses_call_ids_write_an_id_the_request_can_carry_as_stored() {
        let at_bound = "b".repeat(RESPONSES_CALL_ID_MAX_BYTES);
        let over_bound = "b".repeat(RESPONSES_CALL_ID_MAX_BYTES + 1);
        let lookalike = derived_call_id(&over_bound);
        let mut ids = ResponsesCallIds::new(ResponsesCallIdMode::FullReplay);

        assert!(matches!(ids.lower("call_1"), Ok(Cow::Borrowed("call_1"))));
        assert!(matches!(ids.lower(""), Ok(Cow::Borrowed(""))));
        assert!(matches!(ids.lower(&at_bound), Ok(Cow::Borrowed(id)) if id == at_bound.as_str()));
        assert_eq!(ids.lower(&over_bound).unwrap(), lookalike.as_str());
        assert_eq!(
            ids.lower(&lookalike).unwrap(),
            derived_call_id(&lookalike).as_str()
        );
        assert_ne!(derived_call_id(&lookalike), lookalike);
    }

    /// A continuation's suffix writes every id as stored and borrowed: one
    /// over the bound and one of the derived shape too.
    #[test]
    fn responses_call_ids_write_every_id_of_a_continuation_suffix_as_stored() {
        let over_bound = "b".repeat(RESPONSES_CALL_ID_MAX_BYTES + 1);
        let lookalike = derived_call_id(&over_bound);
        let mut ids = ResponsesCallIds::new(ResponsesCallIdMode::ContinuationSuffix);

        for stored in ["call_1", "", over_bound.as_str(), lookalike.as_str()] {
            assert!(matches!(ids.lower(stored), Ok(Cow::Borrowed(id)) if id == stored));
        }
        assert!(ids.derived.is_empty());
    }

    /// The whole request body for a history whose ids are within the bound,
    /// byte for byte. The reference is the same request lowered with no
    /// derivation in play: the continuation mode writes every stored id as
    /// stored, which is all the lowering did before ids were derived, and
    /// nothing else in the body depends on the mode. The ids are an
    /// OpenAI-shaped one, an Anthropic-shaped one, one exactly at the bound
    /// and one a provider reuses in every round; the request has a system
    /// row and a tool, so the body has more than its input.
    #[test]
    fn responses_body_for_ids_within_the_bound_is_byte_equal_to_the_as_stored_lowering() {
        fn round(id: &str) -> [Message; 2] {
            [
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: id.to_string(),
                        name: "lookup".to_string(),
                        args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )),
                Message::tool_results(vec![ToolResult::new(
                    id.to_string(),
                    "lookup result".to_string(),
                    false,
                )]),
            ]
        }
        fn request(ids: &[&str]) -> LlmRequest {
            let mut messages = vec![
                Message::System(meerkat_core::SystemMessage::new("Be brief.".to_string())),
                Message::User(UserMessage::text("look it up")),
            ];
            for id in ids {
                messages.extend(round(id));
            }
            messages.push(Message::User(UserMessage::text("and again")));
            LlmRequest::new("gpt-5.2", messages).with_tools(vec![Arc::new(meerkat_core::ToolDef {
                audience: Default::default(),
                name: "lookup".into(),
                description: "lookup tool".to_string(),
                input_schema: serde_json::json!({"type": "object", "properties": {}}),
                provenance: None,
            })])
        }
        fn bytes(
            client: &OpenAiClient,
            request: &LlmRequest,
            mode: ResponsesCallIdMode,
        ) -> Vec<u8> {
            let body = client
                .lower_request_body_as(request, Some(&client.continuity_target()), mode, None)
                .unwrap()
                .body;
            serde_json::to_vec(&body).unwrap()
        }

        let at_bound = "b".repeat(RESPONSES_CALL_ID_MAX_BYTES);
        let ordinary = request(&[
            "call_1",
            "toolu_01synthetic",
            at_bound.as_str(),
            "fc_0",
            "fc_0",
        ]);
        for client in [
            OpenAiClient::new("test-key".to_string()),
            OpenAiClient::new("test-key".to_string()).with_chatgpt_backend_wire(),
        ] {
            let as_stored = bytes(&client, &ordinary, ResponsesCallIdMode::ContinuationSuffix);
            assert_eq!(
                bytes(&client, &ordinary, ResponsesCallIdMode::FullReplay),
                as_stored
            );
            assert_eq!(
                serde_json::to_vec(&client.build_request_body(&ordinary).unwrap()).unwrap(),
                as_stored,
                "the body a request is sent with"
            );
            for id in ["call_1", "toolu_01synthetic", at_bound.as_str(), "fc_0"] {
                let needle = format!("\"call_id\":\"{id}\"");
                assert!(String::from_utf8_lossy(&as_stored).contains(&needle));
            }

            // The comparison can tell the two lowerings apart: with one id
            // over the bound the bodies differ.
            let over_bound = "b".repeat(RESPONSES_CALL_ID_MAX_BYTES + 1);
            let long = request(&["call_1", over_bound.as_str()]);
            assert_ne!(
                bytes(&client, &long, ResponsesCallIdMode::FullReplay),
                bytes(&client, &long, ResponsesCallIdMode::ContinuationSuffix)
            );
        }
    }

    /// Two stored ids that derive one `call_id` in a lowering are refused
    /// as an invalid request, and the refusal holds nothing of either id.
    /// No two known inputs derive one value, so the row hands the second
    /// id the first one's derived `call_id`.
    #[test]
    fn responses_call_ids_refuse_one_derived_call_id_for_two_stored_ids() {
        let mut ids = ResponsesCallIds::new(ResponsesCallIdMode::FullReplay);
        let first = "first-stored-id-of-the-row";
        let second = "second-stored-id-of-the-row";
        let derived = derived_call_id(first);

        assert_eq!(ids.admit(first, derived.clone()).unwrap(), derived);
        assert_eq!(
            ids.admit(first, derived.clone()).unwrap(),
            derived,
            "the same stored id again is the same call_id"
        );
        let error = ids
            .admit(second, derived.clone())
            .expect_err("another stored id under the same call_id");
        let LlmError::InvalidRequest { message } = &error else {
            panic!("expected an invalid request, got {error:?}");
        };
        assert_eq!(
            message,
            "two stored tool-use ids of this request derive the same Responses call_id"
        );
        for held in [first, second, derived.as_str()] {
            assert!(!message.contains(held));
        }
    }
}

#[cfg(test)]
#[path = "authorization_tests.rs"]
mod authorization_tests;

#[cfg(test)]
#[path = "web_search_evidence_tests.rs"]
mod web_search_evidence_tests;
