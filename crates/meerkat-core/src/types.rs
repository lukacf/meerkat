//! Core types for Meerkat
//!
//! These types form the representation boundary for session persistence and wire formats.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::fmt;
use uuid::Uuid;

use crate::blob::{BlobId, BlobRef};
use crate::image_generation::{
    AssistantImageId, MediaType, ProviderImageMetadata, RevisedPromptDisposition,
};
use crate::schema::{MeerkatSchema, SchemaCompat, SchemaError, SchemaFormat, SchemaWarning};

/// Wall-clock timestamp for canonical transcript messages.
pub type MessageTimestamp = chrono::DateTime<chrono::Utc>;

pub fn message_timestamp_now() -> MessageTimestamp {
    chrono::Utc::now()
}

/// Stable runtime identity for a transcript message.
///
/// These fields are optional so older persisted sessions deserialize without a
/// migration, while new runtime-backed turns can expose the same identity that
/// live event streams carry.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct TranscriptMessageIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_id: Option<crate::interaction::InteractionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<crate::lifecycle::RunId>,
    /// Durable delegated-objective causality, shared by every message in a
    /// causally-related turn chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective_id: Option<crate::interaction::ObjectiveId>,
    /// Session-owned provenance; not accepted by transcript rewrite wire inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realtime_origin: Option<RealtimeMessageOrigin>,
    /// Who authored the input of the turn that produced this message, when it
    /// was not conversational input: stamped at admission from the turn's
    /// work attribution, never inferred from transcript position. Absent for
    /// conversational turns (typed, spoken or peer input).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_input: Option<TranscriptTurnInput>,
    /// The original requester the turn served: the requester its inputs
    /// share, stamped at admission from the inputs, never inferred from
    /// content. Absent when the turn's inputs carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester: Option<TurnRequester>,
}

/// The original requester of a turn: the principal its inputs share, and
/// whether it reached them directly.
///
/// The principal is opaque to Core. A host supplies it for the inputs it
/// admits (the authenticated caller it acts for), or a governed input's work
/// association names it. Core carries it and never interprets it: it has no
/// person, account or assurance concept for it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TurnRequester {
    principal: crate::PrincipalRef,
    /// Set when an input of the turn reached it through an actor other than
    /// the requester: governed work another agent sent (a peer hop), or work
    /// another owner admitted for the requester. Absent when the requester's
    /// own ingress admitted every input.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    carried: bool,
}

impl TurnRequester {
    /// A requester whose own ingress admitted the turn's inputs.
    #[must_use]
    pub fn direct(principal: crate::PrincipalRef) -> Self {
        Self {
            principal,
            carried: false,
        }
    }

    /// A requester whose work reached the turn through another actor.
    #[must_use]
    pub fn carried(principal: crate::PrincipalRef) -> Self {
        Self {
            principal,
            carried: true,
        }
    }

    /// The requester's principal, whether direct or carried.
    #[must_use]
    pub fn principal(&self) -> &crate::PrincipalRef {
        &self.principal
    }

    /// Whether the requester reached the turn through another actor.
    #[must_use]
    pub fn is_carried(&self) -> bool {
        self.carried
    }

    /// The principal, only when the requester's own ingress admitted every
    /// input of the turn. Consumers that act for a person use only this.
    #[must_use]
    pub fn direct_principal(&self) -> Option<&crate::PrincipalRef> {
        (!self.carried).then_some(&self.principal)
    }
}

/// Authorship of a turn's input that readers act on (see
/// [`TranscriptMessageIdentity::turn_input`]). Absent for every other turn
/// (spoken, peer-driven, or a batch whose inputs disagree).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptTurnInput {
    /// Runtime-authored injected execution context, such as a voice job's
    /// result merged into its source member after the voice channel closed.
    RuntimeAuthored,
    /// Text a host submitted as a turn (`turn/start`, a session's initial
    /// prompt): the text chat. Its user row and its reply are shown in the
    /// chat, so a live voice channel takes them as context, never as speech
    /// to voice.
    TypedText,
}

/// Session-scoped identity of one committed assistant message occurrence.
///
/// The agent loop mints this id when a provider turn starts, before any
/// streamed delta, and stamps the same value on every live event for that
/// message (`turn_started`, `text_delta`, `text_complete`, `reasoning_*`,
/// `server_tool_content`, `assistant_image_appended`, `turn_completed`) and on
/// the canonical [`BlockAssistantMessage`] it commits. A consumer joins live
/// rows to history by this id alone; it never has to compare text or rank.
///
/// The value is opaque. It is never derived from content, so two
/// byte-identical answers always carry different ids, and it is not a
/// timestamp: native builds happen to mint UUIDv7 while browser builds mint
/// UUIDv4, so ordering by the id is meaningless. Only `meerkat-core` mints
/// ids; other crates copy and compare them. Persisted and wire values
/// round-trip verbatim through serde.
///
/// Retries of the same provider turn (same-model, empty-output, stall,
/// timeout, model fallback, and a re-poll after compaction) reuse the id, so
/// an id is on at most one committed message. Rows a live display-text drain
/// commits get their own id when committed. Messages written before this
/// field existed, rows the realtime transcript materializer commits (they
/// pair with the live transport's realtime observations through
/// [`RealtimeMessageOrigin::provider_item_ids`]), and compaction summaries
/// carry none.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AssistantMessageId(#[cfg_attr(feature = "schema", schemars(with = "String"))] Uuid);

impl AssistantMessageId {
    /// Mint a fresh id. Core-owned: assistant message identity is assigned by
    /// the provider-neutral agent loop, never by a host or provider adapter.
    pub(crate) fn mint() -> Self {
        Self(crate::time_compat::new_uuid_v7())
    }

    /// The underlying UUID, for hosts that key storage by UUID.
    #[must_use]
    pub fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl fmt::Display for AssistantMessageId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Opaque provenance identifier. Its namespace is data, not admission or
/// temporal authority; only the runtime's generated registry grants a claim.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveContextObservationId {
    namespace: String,
    channel_id: crate::LiveChannelId,
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    nonce: uuid::Uuid,
}

impl LiveContextObservationId {
    #[must_use]
    pub fn new(namespace: impl Into<String>, channel_id: crate::LiveChannelId) -> Self {
        Self {
            namespace: namespace.into(),
            channel_id,
            nonce: uuid::Uuid::new_v4(),
        }
    }

    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }
    #[must_use]
    pub fn channel_id(&self) -> &crate::LiveChannelId {
        &self.channel_id
    }
}

impl std::fmt::Display for LiveContextObservationId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}:{}:{}",
            self.namespace, self.channel_id, self.nonce
        )
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealtimeMessageOrigin {
    session_id: crate::types::SessionId,
    channel_id: crate::LiveChannelId,
    canonical_row_sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_observation_id: Option<LiveContextObservationId>,
    /// Every provider item id this row materialized from, in transcript
    /// order. A user row has one; an assistant row carries one per item of
    /// the response group it committed (a barge-in that re-keys speech into
    /// a second item yields two), so a console that rendered the live deltas
    /// for any of them can retire that rendering by id and replace it with
    /// this canonical row. Empty on rows committed before the field existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    provider_item_ids: Vec<String>,
}

impl RealtimeMessageOrigin {
    pub(crate) fn new(
        session_id: crate::types::SessionId,
        channel_id: crate::LiveChannelId,
        canonical_row_sequence: u64,
    ) -> Self {
        Self {
            session_id,
            channel_id,
            canonical_row_sequence,
            context_observation_id: None,
            provider_item_ids: Vec::new(),
        }
    }

    pub(crate) fn with_context_observation(mut self, id: LiveContextObservationId) -> Self {
        self.context_observation_id = Some(id);
        self
    }

    pub(crate) fn with_provider_item_ids(mut self, item_ids: Vec<String>) -> Self {
        self.provider_item_ids = item_ids;
        self
    }

    /// The first provider item this row materialized from, when recorded.
    /// See [`Self::provider_item_ids`] for the whole group.
    #[must_use]
    pub fn provider_item_id(&self) -> Option<&str> {
        self.provider_item_ids.first().map(String::as_str)
    }

    /// Every provider item this row materialized from, in transcript order.
    #[must_use]
    pub fn provider_item_ids(&self) -> &[String] {
        &self.provider_item_ids
    }

    #[must_use]
    pub fn context_observation_id(&self) -> Option<&LiveContextObservationId> {
        self.context_observation_id.as_ref()
    }

    #[must_use]
    pub fn matches(
        &self,
        session_id: &crate::types::SessionId,
        channel_id: &crate::LiveChannelId,
        canonical_row_sequence: u64,
    ) -> bool {
        &self.session_id == session_id
            && &self.channel_id == channel_id
            && self.canonical_row_sequence == canonical_row_sequence
    }
}

impl TranscriptMessageIdentity {
    pub fn is_empty(&self) -> bool {
        self.interaction_id.is_none()
            && self.run_id.is_none()
            && self.objective_id.is_none()
            && self.realtime_origin.is_none()
            && self.turn_input.is_none()
            && self.requester.is_none()
    }

    pub fn with_run_id(&self, run_id: crate::lifecycle::RunId) -> Self {
        Self {
            interaction_id: self.interaction_id,
            run_id: Some(run_id),
            objective_id: self.objective_id,
            realtime_origin: self.realtime_origin.clone(),
            turn_input: self.turn_input,
            requester: self.requester.clone(),
        }
    }
}

// ===========================================================================
// Multimodal content blocks
// ===========================================================================

pub const SUPPORTED_VIDEO_MEDIA_TYPES: &[&str] = &["video/mp4", "video/webm", "video/quicktime"];

/// A block of content in user messages and tool results.
///
/// Supports text and images for multimodal agent interactions.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum ImageData {
    /// Base64-encoded inline bytes used for ingress and live execution.
    Inline { data: String },
    /// Durable blob reference used by persisted history/runtime state.
    Blob { blob_id: BlobId },
}

impl From<String> for ImageData {
    fn from(data: String) -> Self {
        Self::Inline { data }
    }
}

impl From<&str> for ImageData {
    fn from(data: &str) -> Self {
        Self::Inline {
            data: data.to_string(),
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum VideoData {
    /// Base64-encoded inline bytes used for ingress and live execution.
    Inline { data: String },
    /// Provider-readable media URI used for by-reference video input.
    Uri { uri: String },
}

impl From<String> for VideoData {
    fn from(data: String) -> Self {
        Self::Inline { data }
    }
}

impl From<&str> for VideoData {
    fn from(data: &str) -> Self {
        Self::Inline {
            data: data.to_string(),
        }
    }
}

#[non_exhaustive]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Plain text content.
    Text { text: String },
    /// Base64-encoded image content.
    Image {
        /// MIME type (e.g. "image/png", "image/jpeg").
        media_type: String,
        /// Image bytes or a durable blob reference.
        #[serde(flatten)]
        data: ImageData,
    },
    /// Base64-encoded video content.
    Video {
        /// MIME type (e.g. "video/mp4", "video/webm").
        media_type: String,
        /// Caller-provided clip duration in milliseconds.
        duration_ms: u64,
        /// Inline video bytes.
        #[serde(flatten)]
        data: VideoData,
    },
    /// Structured JSON content returned by a tool, preserved as JSON rather
    /// than laundered through a stringified `Text` block.
    ///
    /// Tools whose result is structured data (lists, records) emit this so the
    /// canonical transcript carries the typed JSON shape. The payload is opaque
    /// pass-through JSON (`Box<RawValue>`, the allow-listed §3 pattern shared
    /// with `ToolUse` args): Meerkat does not impose a closed schema on
    /// arbitrary tool output. The model-facing text projection is *derived*
    /// from this JSON, never the other way around.
    Structured {
        /// Provider-opaque structured JSON, parsed at most once by consumers.
        #[serde(
            serialize_with = "serialize_canonical_raw_json",
            deserialize_with = "deserialize_structured_data"
        )]
        #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))]
        data: Box<RawValue>,
    },
    /// Rendered skill context injected by per-turn skill activation.
    ///
    /// The typed `skill_key` preserves the activation provenance in the
    /// durable transcript — activation is never folded into anonymous
    /// operator text. `text` is the rendered skill body; the model-facing
    /// representation is the text projection of this block.
    SkillContext {
        /// Canonical identity of the activated skill.
        skill_key: crate::skills::SkillKey,
        /// Rendered skill body delivered to the model.
        text: String,
    },
}

// Recognize a subset of already canonical JSON without constructing a Value.
// Serde still parses every token. Strings and keys must borrow their unescaped
// input, integers must fit, and object keys must increase strictly. Each token
// then occupies at least its canonical width. Equal total width rules out
// extra whitespace and alternate spellings such as negative integer zero.
// Anything else takes the normal path, including floats and reserved keys.
struct CompactWidth(usize);

impl<'de> Deserialize<'de> for CompactWidth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Width;
        impl<'de> serde::de::Visitor<'de> for Width {
            type Value = CompactWidth;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("compact JSON with sorted keys")
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(CompactWidth(4))
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
                Ok(CompactWidth(if value { 4 } else { 5 }))
            }

            fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E> {
                Ok(CompactWidth(value.len() + 2))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(CompactWidth(value.max(1).ilog10() as usize + 1))
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
                let CompactWidth(digits) = self.visit_u64(value.unsigned_abs())?;
                Ok(CompactWidth(digits + usize::from(value < 0)))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut width = 2;
                while let Some(CompactWidth(len)) = seq.next_element()? {
                    width += usize::from(width > 2) + len;
                }
                Ok(CompactWidth(width))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut width = 2;
                let mut previous = None;
                while let Some(key) = map.next_key::<&'de str>()? {
                    if previous.is_some_and(|prior| prior >= key)
                        || key.starts_with(crate::RESERVED_JSON_KEY_NAMESPACE)
                    {
                        return Err(serde::de::Error::custom("key requires canonicalization"));
                    }
                    let CompactWidth(len) = map.next_value()?;
                    width += usize::from(previous.is_some()) + key.len() + 3 + len;
                    previous = Some(key);
                }
                Ok(CompactWidth(width))
            }
        }
        deserializer.deserialize_any(Width)
    }
}

fn is_compact_json(data: &RawValue) -> bool {
    let text = data.get();
    // Avoid a speculative parse for small arguments and escaped strings.
    text.len() >= 256
        && !text.contains('\\')
        && matches!(serde_json::from_str(text), Ok(CompactWidth(n)) if n == text.len())
}

/// Canonicalize opaque JSON without laundering it through a string field.
///
/// Message deserialization must buffer internally tagged variants through
/// [`Value`], so object spelling and key order are not a durable property.
/// Persisting the recursively key-sorted value makes direct serialization and
/// buffered round trips byte-identical.
pub(crate) fn canonicalize_raw_json(data: &RawValue) -> Result<Box<RawValue>, serde_json::Error> {
    canonical_raw_value(data).map(Cow::into_owned)
}

fn canonical_raw_value(data: &RawValue) -> Result<Cow<'_, RawValue>, serde_json::Error> {
    if is_compact_json(data) {
        return Ok(Cow::Borrowed(data));
    }
    let mut value: Value = serde_json::from_str(data.get())?;
    // This is a no-op for the default ordered map. With preserve_order,
    // sort nested objects as well, including objects in arrays.
    value.sort_all_objects();
    // Keep RawValue validation after sorting, including reserved first keys.
    serde_json::value::to_raw_value(&value).map(Cow::Owned)
}

/// Serializes a `Box<RawValue>` structured payload as canonical inline JSON
/// (no double string-encoding).
fn serialize_canonical_raw_json<S>(data: &RawValue, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    canonical_raw_value(data)
        .map_err(serde::ser::Error::custom)?
        .serialize(serializer)
}

/// Deserializes a structured payload via `Value` so it survives the
/// internally-tagged `Message` buffering step, mirroring `deserialize_tool_use_args`.
fn deserialize_structured_data<'de, D>(deserializer: D) -> Result<Box<RawValue>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    let raw = serde_json::to_string(&value).map_err(serde::de::Error::custom)?;
    RawValue::from_string(raw).map_err(serde::de::Error::custom)
}

impl ContentBlock {
    /// Canonical text projection for display, hooks, and indexing.
    ///
    /// Text blocks return their content. Media blocks return `[kind: {media_type}]`.
    /// `source_path` is internal metadata and is NOT included in the projection.
    pub fn text_projection(&self) -> Cow<'_, str> {
        match self {
            ContentBlock::Text { text } => Cow::Borrowed(text),
            ContentBlock::Image { media_type, .. } => Cow::Owned(format!("[image: {media_type}]")),
            ContentBlock::Video { media_type, .. } => Cow::Owned(format!("[video: {media_type}]")),
            ContentBlock::Structured { data } => Cow::Owned(data.get().to_string()),
            ContentBlock::SkillContext { text, .. } => Cow::Borrowed(text),
        }
    }

    /// Convenience: wrap a string into a single-element Vec of Text blocks.
    pub fn text_vec(s: String) -> Vec<ContentBlock> {
        vec![ContentBlock::Text { text: s }]
    }

    /// Construct a structured-JSON content block from any serializable value.
    ///
    /// This is the typed path tools use instead of stringifying structured
    /// output into a `Text` block. Fails closed if the value cannot be
    /// serialized to JSON.
    pub fn structured<T: Serialize>(value: &T) -> Result<Self, serde_json::Error> {
        let raw = serde_json::value::to_raw_value(value)?;
        Ok(ContentBlock::Structured { data: raw })
    }

    /// Borrow the raw structured JSON payload, if this is a `Structured` block.
    pub fn structured_data(&self) -> Option<&RawValue> {
        match self {
            ContentBlock::Structured { data } => Some(data),
            _ => None,
        }
    }

    pub fn image_inline_data(&self) -> Option<(&str, &str)> {
        match self {
            ContentBlock::Image {
                media_type,
                data: ImageData::Inline { data },
            } => Some((media_type, data)),
            _ => None,
        }
    }

    pub fn image_blob_ref(&self) -> Option<(&str, &BlobId)> {
        match self {
            ContentBlock::Image {
                media_type,
                data: ImageData::Blob { blob_id },
            } => Some((media_type, blob_id)),
            _ => None,
        }
    }

    pub fn video_inline_data(&self) -> Option<(&str, u64, &str)> {
        match self {
            ContentBlock::Video {
                media_type,
                duration_ms,
                data: VideoData::Inline { data },
            } => Some((media_type, *duration_ms, data)),
            _ => None,
        }
    }

    pub fn video_uri(&self) -> Option<(&str, u64, &str)> {
        match self {
            ContentBlock::Video {
                media_type,
                duration_ms,
                data: VideoData::Uri { uri },
            } => Some((media_type, *duration_ms, uri)),
            _ => None,
        }
    }
}

impl fmt::Display for ContentBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text_projection())
    }
}

impl PartialEq for ContentBlock {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ContentBlock::Text { text: t1 }, ContentBlock::Text { text: t2 }) => t1 == t2,
            (
                ContentBlock::Image {
                    media_type: mt1,
                    data: d1,
                },
                ContentBlock::Image {
                    media_type: mt2,
                    data: d2,
                },
            ) => mt1 == mt2 && d1 == d2,
            (
                ContentBlock::Video {
                    media_type: mt1,
                    duration_ms: dur1,
                    data: d1,
                },
                ContentBlock::Video {
                    media_type: mt2,
                    duration_ms: dur2,
                    data: d2,
                },
            ) => mt1 == mt2 && dur1 == dur2 && d1 == d2,
            // `RawValue` carries no `PartialEq`; compare the canonical JSON text,
            // mirroring `AssistantBlock::ToolUse` args equality.
            (ContentBlock::Structured { data: d1 }, ContentBlock::Structured { data: d2 }) => {
                d1.get() == d2.get()
            }
            (
                ContentBlock::SkillContext {
                    skill_key: k1,
                    text: t1,
                },
                ContentBlock::SkillContext {
                    skill_key: k2,
                    text: t2,
                },
            ) => k1 == k2 && t1 == t2,
            _ => false,
        }
    }
}

impl Eq for ContentBlock {}

/// Concatenate text projections from a slice of content blocks.
pub fn text_content(blocks: &[ContentBlock]) -> String {
    let mut result = String::new();
    for block in blocks {
        let projection = block.text_projection();
        if !result.is_empty() && !projection.is_empty() {
            result.push('\n');
        }
        result.push_str(&projection);
    }
    result
}

/// Check if any content blocks contain images.
pub fn has_images(blocks: &[ContentBlock]) -> bool {
    blocks
        .iter()
        .any(|b| matches!(b, ContentBlock::Image { .. }))
}

/// Check if any content blocks contain video.
pub fn has_video(blocks: &[ContentBlock]) -> bool {
    blocks
        .iter()
        .any(|b| matches!(b, ContentBlock::Video { .. }))
}

/// Check if any content blocks are non-text.
pub fn has_non_text_content(blocks: &[ContentBlock]) -> bool {
    blocks
        .iter()
        .any(|b| !matches!(b, ContentBlock::Text { .. }))
}

pub fn is_supported_video_media_type(media_type: &str) -> bool {
    SUPPORTED_VIDEO_MEDIA_TYPES.contains(&media_type)
}

pub fn validate_inline_video_blocks(blocks: &[ContentBlock]) -> Result<(), String> {
    for block in blocks {
        if let ContentBlock::Video {
            media_type,
            duration_ms,
            data,
        } = block
        {
            if !is_supported_video_media_type(media_type) {
                return Err(format!(
                    "unsupported video media type '{media_type}'; expected one of {}",
                    SUPPORTED_VIDEO_MEDIA_TYPES.join(", ")
                ));
            }
            if *duration_ms == 0 {
                return Err(format!(
                    "video block duration_ms must be greater than 0 for {media_type}"
                ));
            }
            match data {
                VideoData::Inline { data } if data.is_empty() => {
                    return Err(format!(
                        "video block data must not be empty for {media_type}"
                    ));
                }
                VideoData::Inline { .. } => {}
                VideoData::Uri { uri } if uri.trim().is_empty() => {
                    return Err(format!(
                        "video block uri must not be empty for {media_type}"
                    ));
                }
                VideoData::Uri { .. } => {}
            }
        }
    }
    Ok(())
}

/// Custom serde for `Vec<ContentBlock>` fields that provides backwards
/// compatibility with legacy `String` content.
///
/// - Deserialize: `"text"` -> `[Text { text }]`, `[{...}]` -> `[ContentBlock...]`
/// - Serialize: text-only -> `"concatenated"`, mixed -> `[{...}, ...]`
mod content_blocks_serde {
    use super::ContentBlock;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S>(blocks: &Vec<ContentBlock>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        // Single text block → plain string (backwards compat).
        // Multiple text blocks (e.g. after compaction replaces images with text
        // placeholders) must serialize as an array to preserve block boundaries.
        if blocks.len() == 1
            && let ContentBlock::Text { text } = &blocks[0]
        {
            return text.serialize(serializer);
        }
        // Multiple blocks or any non-text → array
        blocks.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<ContentBlock>, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum StringOrBlocks {
            Text(String),
            Blocks(Vec<ContentBlock>),
        }

        match StringOrBlocks::deserialize(deserializer)? {
            StringOrBlocks::Text(s) => Ok(vec![ContentBlock::Text { text: s }]),
            StringOrBlocks::Blocks(blocks) => Ok(blocks),
        }
    }
}

/// Input content that can be either a plain text string or multimodal content blocks.
///
/// Deserializes from either `"text"` or `[{type: "text", text: "..."}, ...]`.
/// Provides `From<String>` and `From<&str>` for ergonomic construction.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ContentInput {
    /// Plain text input.
    Text(String),
    /// Multimodal content blocks (text + images).
    Blocks(Vec<ContentBlock>),
}

impl ContentInput {
    /// Convert to content blocks.
    pub fn into_blocks(self) -> Vec<ContentBlock> {
        match self {
            ContentInput::Text(s) => ContentBlock::text_vec(s),
            ContentInput::Blocks(blocks) => blocks,
        }
    }

    /// Get text content (text projection for all blocks).
    pub fn text_content(&self) -> String {
        match self {
            ContentInput::Text(s) => s.clone(),
            ContentInput::Blocks(blocks) => text_content(blocks),
        }
    }

    /// Check if this input contains any images.
    pub fn has_images(&self) -> bool {
        match self {
            ContentInput::Text(_) => false,
            ContentInput::Blocks(blocks) => has_images(blocks),
        }
    }

    /// Check if this input contains any video blocks.
    pub fn has_video(&self) -> bool {
        match self {
            ContentInput::Text(_) => false,
            ContentInput::Blocks(blocks) => has_video(blocks),
        }
    }

    /// Check if this input contains any non-text blocks.
    pub fn has_non_text_content(&self) -> bool {
        match self {
            ContentInput::Text(_) => false,
            ContentInput::Blocks(blocks) => has_non_text_content(blocks),
        }
    }
}

impl From<String> for ContentInput {
    fn from(s: String) -> Self {
        ContentInput::Text(s)
    }
}

impl From<&str> for ContentInput {
    fn from(s: &str) -> Self {
        ContentInput::Text(s.to_string())
    }
}

/// Typed input fact for a run boundary.
///
/// A run either starts from caller-provided content or resumes from tool
/// results already staged at the session's pending-continuation boundary.
/// The pending-tail case is its own typed variant — run-boundary events and
/// hooks never fabricate an empty-string prompt to stand in for it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunInput {
    /// The run starts from caller-provided content (text or blocks).
    Content { content: ContentInput },
    /// The run resumes a pending continuation whose transcript tail is a
    /// staged tool-results message; there is no caller prompt.
    PendingToolResults,
}

impl RunInput {
    /// Borrow the caller-provided content, when this run has one.
    pub fn content(&self) -> Option<&ContentInput> {
        match self {
            RunInput::Content { content } => Some(content),
            RunInput::PendingToolResults => None,
        }
    }

    /// Text projection of the caller-provided content, when present.
    /// `PendingToolResults` has no prompt and projects to `None` — never to
    /// a fabricated empty string.
    pub fn prompt_text(&self) -> Option<String> {
        self.content().map(ContentInput::text_content)
    }
}

impl From<ContentInput> for RunInput {
    fn from(content: ContentInput) -> Self {
        RunInput::Content { content }
    }
}

/// Handling mode for ordinary content-bearing work.
///
/// `Queue` means outer-loop / next-turn handling and leaves the current run
/// untouched.
/// `Steer` means inner-loop handling and requests injection at the earliest
/// admissible cooperative boundary, while remaining ordinary work rather than
/// an out-of-band control-plane command.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HandlingMode {
    #[default]
    Queue,
    Steer,
}

/// Standardized rendering class for injected ordinary work.
///
/// This metadata is for normalization/injection rendering, not for core
/// runtime scheduling. It lets the system consistently frame peer messages,
/// external events, tool-scope notices, and similar inputs when they are
/// rendered into model-visible context.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderClass {
    UserPrompt,
    PeerMessage,
    PeerRequest,
    PeerResponse,
    ExternalEvent,
    FlowStep,
    Continuation,
    SystemNotice,
    ToolScopeNotice,
    OpsProgress,
}

/// Constrained salience metadata for injected ordinary work.
///
/// This is intentionally a small closed enum so call sites do not invent
/// arbitrary free-text urgency language.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RenderSalience {
    Background,
    #[default]
    Normal,
    Important,
    Urgent,
}

/// Optional rendering metadata carried alongside ordinary work content.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderMetadata {
    pub class: RenderClass,
    #[serde(default)]
    pub salience: RenderSalience,
}

// ===========================================================================
// New ordered transcript types (spec section 3.1)
// ===========================================================================

/// Responses assistant-message phase, distinct from reasoning metadata.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum OpenAiAssistantPhase {
    Commentary,
    FinalAnswer,
}

/// The kind of service that issues OpenAI-family continuity material: the
/// OpenAI backend kinds of the provider matrix
/// ([`crate::provider_matrix::OpenAiBackendKind`]) and self-hosted servers.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpenAiContinuityService {
    /// The public OpenAI API.
    OpenAiApi,
    /// The ChatGPT backend.
    ChatGptBackend,
    /// Azure OpenAI.
    AzureOpenAi,
    /// GitHub Copilot.
    Copilot,
    /// A self-hosted OpenAI-compatible server.
    SelfHosted,
}

impl From<crate::provider_matrix::OpenAiBackendKind> for OpenAiContinuityService {
    fn from(kind: crate::provider_matrix::OpenAiBackendKind) -> Self {
        use crate::provider_matrix::OpenAiBackendKind;
        match kind {
            OpenAiBackendKind::OpenAiApi => Self::OpenAiApi,
            OpenAiBackendKind::ChatGptBackend => Self::ChatGptBackend,
            OpenAiBackendKind::AzureOpenAi => Self::AzureOpenAi,
            OpenAiBackendKind::Copilot => Self::Copilot,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum OpenAiContinuityEndpoint {
    /// The base URL requests are sent to, normalised.
    BaseUrl(String),
    /// A configured self-hosted server, by its `[self_hosted.servers.<id>]`
    /// id.
    SelfHostedServer(String),
}

/// The service that issued a piece of OpenAI-family continuity material:
/// encrypted reasoning, a message or hosted-tool item id, a response id.
///
/// Every OpenAI-wire backend speaks the same Responses grammar, but such
/// material means something only to the service that issued it: another
/// service cannot read the ciphertext and does not know the ids. An issuer
/// is a kind of service and the endpoint it is reached at: the base URL the
/// client sends to, or for a configured self-hosted server its id. Two
/// Azure OpenAI resources, two self-hosted servers and the public OpenAI API
/// behind another base URL are therefore different issuers; the account or
/// organisation is not part of it.
///
/// A fact of the running process only: it has no serialized form, so it
/// reaches no stored row, event, export or SDK payload. A process learns it
/// when it receives the material ([`crate::OpenAiContinuityLedger`]). It is
/// compared by value, so it outlives the client that computed it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OpenAiContinuityIssuer {
    service: OpenAiContinuityService,
    endpoint: OpenAiContinuityEndpoint,
}

impl OpenAiContinuityIssuer {
    /// A service of kind `service` reached at `base_url`.
    #[must_use]
    pub fn at_base_url(service: OpenAiContinuityService, base_url: &str) -> Self {
        Self {
            service,
            endpoint: OpenAiContinuityEndpoint::BaseUrl(normalize_continuity_base_url(base_url)),
        }
    }

    /// The configured self-hosted server `server`
    /// (`[self_hosted.servers.<id>]`), wherever its base URL points.
    #[must_use]
    pub fn self_hosted_server(server: impl Into<String>) -> Self {
        Self {
            service: OpenAiContinuityService::SelfHosted,
            endpoint: OpenAiContinuityEndpoint::SelfHostedServer(server.into()),
        }
    }

    /// The kind of service.
    #[must_use]
    pub fn service(&self) -> OpenAiContinuityService {
        self.service
    }
}

/// The one normal form of a base URL inside an issuer: surrounding
/// whitespace and trailing slashes removed, scheme and host in lower case
/// (they are case-insensitive; the path is not).
fn normalize_continuity_base_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return trimmed.to_string();
    };
    let (host, path) = match rest.find('/') {
        Some(index) => rest.split_at(index),
        None => (rest, ""),
    };
    format!(
        "{}://{}{}",
        scheme.to_ascii_lowercase(),
        host.to_ascii_lowercase(),
        path
    )
}

/// Provider-specific metadata for replay continuity.
#[non_exhaustive]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum ProviderMeta {
    /// Anthropic thinking block signature
    Anthropic {
        /// Opaque signature for thinking continuity
        signature: String,
    },
    /// Anthropic redacted thinking (encrypted by safety systems, must be preserved verbatim)
    AnthropicRedacted {
        /// Opaque encrypted data
        data: String,
    },
    /// Anthropic compaction summary (server-side context compression)
    AnthropicCompaction {
        /// Summary text that replaces prior context
        content: String,
    },
    /// Gemini thought signature for tool calls
    Gemini {
        /// Opaque signature for tool call continuity
        #[serde(rename = "thoughtSignature")]
        thought_signature: String,
    },
    /// Gemini-issued function-call identity for replay and response pairing.
    /// The enclosing tool-use ID remains Meerkat's internal correlation key.
    GeminiFunctionCall {
        /// Opaque `functionCall.id` supplied by the provider, never a fallback.
        provider_id: String,
        /// A signature belongs to the call part, not its function response.
        #[serde(
            default,
            rename = "thoughtSignature",
            skip_serializing_if = "Option::is_none"
        )]
        thought_signature: Option<String>,
    },
    /// OpenAI reasoning item metadata for stateless replay.
    /// The `id`, `encrypted_content`, and `phase` fields must be preserved
    /// verbatim when present so Responses API output items can be replayed.
    OpenAi {
        /// Reasoning item ID (required by OpenAI schema)
        id: String,
        /// Encrypted reasoning tokens for continuity
        #[serde(default)]
        #[serde(skip_serializing_if = "Option::is_none")]
        encrypted_content: Option<String>,
        /// Responses API phase marker for manual stateless replay.
        #[serde(default)]
        #[serde(skip_serializing_if = "Option::is_none")]
        phase: Option<String>,
        /// Provider response ID for server-side continuation. This is an
        /// optimization hint only; canonical transcript replay does not
        /// depend on it being present or valid.
        #[serde(default)]
        #[serde(skip_serializing_if = "Option::is_none")]
        response_id: Option<String>,
    },
    /// OpenAI response-level continuation metadata for non-reasoning blocks.
    /// The ID is an optimization hint for `previous_response_id`; it is not
    /// semantic transcript content.
    OpenAiResponse {
        /// Provider response ID returned by the Responses API.
        response_id: String,
    },
    /// One Responses assistant message, not a reasoning item. Item identity
    /// keeps adjacent messages distinct during stream assembly and replay.
    OpenAiAssistantMessage {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phase: Option<OpenAiAssistantPhase>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response_id: Option<String>,
    },
}

/// The byte cap on each text field of a [`ProviderStopDetail`]. Longer text
/// is cut at a character boundary and ends with
/// [`PROVIDER_STOP_DETAIL_TRUNCATION_MARKER`].
pub const PROVIDER_STOP_DETAIL_TEXT_CAP: usize = 4 * 1024;

/// The marker that ends a [`ProviderStopDetail`] text cut at
/// [`PROVIDER_STOP_DETAIL_TEXT_CAP`].
pub const PROVIDER_STOP_DETAIL_TRUNCATION_MARKER: &str = " [truncated]";

/// A provider's own account of why it refused or filtered a response, held
/// as tagged provider data.
///
/// The meaning is the [`StopReason`] (and, for a failed run,
/// [`ContentFilteredStop`]); this is evidence. Its fields are the provider's
/// raw strings, tagged by provider, and nothing in the agent loop, retry,
/// error classification or error codes reads them: provider crates build a
/// detail with the constructors below and core only carries it to the
/// caller. Each text field is capped at [`PROVIDER_STOP_DETAIL_TEXT_CAP`]
/// bytes.
#[non_exhaustive]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum ProviderStopDetail {
    /// Anthropic `stop_details` of a `refusal` stop.
    #[non_exhaustive]
    Anthropic {
        /// The policy category that triggered the refusal (for example
        /// `cyber`); absent when the refusal maps to no named category.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        category: Option<String>,
        /// Anthropic's human-readable explanation, for display only: the
        /// text is not stable.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        explanation: Option<String>,
    },
    /// OpenAI: what refused or filtered the response.
    #[non_exhaustive]
    OpenAi {
        /// `refusal` for a refusal output, otherwise the raw filter reason
        /// (`incomplete_details.reason`, a Chat `finish_reason` or a
        /// realtime `status_details.reason`).
        reason: String,
        /// The model's refusal text, for a refusal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refusal: Option<String>,
    },
    /// Gemini: the raw reason a prompt or a candidate was blocked.
    #[non_exhaustive]
    Gemini {
        /// Whether the prompt or a candidate was blocked.
        stage: GeminiStopStage,
        /// `promptFeedback.blockReason` for the prompt, the candidate's
        /// `finishReason` otherwise.
        reason: String,
        /// The `safetyRatings` categories Gemini marked `blocked`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        blocked_categories: Vec<String>,
    },
}

impl ProviderStopDetail {
    /// Anthropic `stop_details` of a refusal.
    pub fn anthropic(category: Option<String>, explanation: Option<String>) -> Self {
        Self::Anthropic {
            category: category.map(cap_provider_stop_text),
            explanation: explanation.map(cap_provider_stop_text),
        }
    }

    /// An OpenAI refusal or filter: `reason` is `refusal` or the raw filter
    /// reason, `refusal` the model's refusal text.
    pub fn openai(reason: impl Into<String>, refusal: Option<String>) -> Self {
        Self::OpenAi {
            reason: cap_provider_stop_text(reason.into()),
            refusal: refusal.map(cap_provider_stop_text),
        }
    }

    /// A Gemini block of the prompt or of a candidate.
    pub fn gemini(
        stage: GeminiStopStage,
        reason: impl Into<String>,
        blocked_categories: Vec<String>,
    ) -> Self {
        Self::Gemini {
            stage,
            reason: cap_provider_stop_text(reason.into()),
            blocked_categories: blocked_categories
                .into_iter()
                .map(cap_provider_stop_text)
                .collect(),
        }
    }
}

/// Where Gemini blocked a response.
#[non_exhaustive]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeminiStopStage {
    /// The prompt itself (`promptFeedback.blockReason`, no candidate).
    Prompt,
    /// A generated candidate (its `finishReason`).
    Candidate,
}

/// Cut `text` to [`PROVIDER_STOP_DETAIL_TEXT_CAP`] bytes at a character
/// boundary, ending it with [`PROVIDER_STOP_DETAIL_TRUNCATION_MARKER`].
fn cap_provider_stop_text(text: String) -> String {
    if text.len() <= PROVIDER_STOP_DETAIL_TEXT_CAP {
        return text;
    }
    let mut end = PROVIDER_STOP_DETAIL_TEXT_CAP - PROVIDER_STOP_DETAIL_TRUNCATION_MARKER.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut capped = String::with_capacity(end + PROVIDER_STOP_DETAIL_TRUNCATION_MARKER.len());
    capped.push_str(&text[..end]);
    capped.push_str(PROVIDER_STOP_DETAIL_TRUNCATION_MARKER);
    capped
}

/// Decode an optional [`ProviderStopDetail`] leniently: an unknown provider
/// tag or a malformed detail reads as `None`, so provider evidence never
/// makes the record that carries it undecodable.
pub fn deserialize_lenient_provider_stop_detail<'de, D>(
    deserializer: D,
) -> Result<Option<ProviderStopDetail>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// [`deserialize_lenient_provider_stop_detail`] for a boxed detail.
pub fn deserialize_lenient_boxed_provider_stop_detail<'de, D>(
    deserializer: D,
) -> Result<Option<Box<ProviderStopDetail>>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_lenient_provider_stop_detail(deserializer).map(|detail| detail.map(Box::new))
}

/// Deserializes `Box<RawValue>` from a possibly-buffered serde value.
///
/// `Message` uses internally-tagged serde representation, which buffers enum
/// content during dispatch. In that path, `RawValue` cannot deserialize directly.
/// This converts via `Value` so ToolUse arguments survive that buffering step.
fn deserialize_tool_use_args<'de, D>(deserializer: D) -> Result<Box<RawValue>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    let raw = serde_json::to_string(&value).map_err(serde::de::Error::custom)?;
    RawValue::from_string(raw).map_err(serde::de::Error::custom)
}

/// Source lane for a `Transcript` assistant block.
///
/// Transcripts originate from a non-text output channel (today only spoken
/// audio from realtime providers). Modeled as a typed enum so future lanes
/// (e.g. captions, sign-language gloss) can be added without breaking
/// downstream consumers.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptSource {
    /// Spoken-audio transcript (provider audio output → text).
    Spoken,
    /// Observed assistant speech without measured playback or hearing
    /// evidence. Provider termination is independent: the enclosing message's
    /// optional stop reason is absent for nonterminal snapshots.
    SpokenUnmeasured,
}

impl TranscriptSource {
    /// Preserve transcript provenance when a text-only model protocol cannot
    /// carry the typed source field. Ordinary speech is unchanged.
    pub fn text_for_model<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
        if text.is_empty() {
            return std::borrow::Cow::Borrowed(text);
        }
        match self {
            Self::Spoken => std::borrow::Cow::Borrowed(text),
            Self::SpokenUnmeasured => std::borrow::Cow::Owned(format!(
                "[Observed assistant speech; playback UNMEASURED. Not proof of \
                 played/heard text or a provider-final utterance.]\n{text}"
            )),
        }
    }
}

/// Typed semantic kind of a provider-executed (server-side) tool.
///
/// This is the single typed owner of the server-tool identity. Each provider
/// adapter parses its native discriminator into this enum once at the streaming
/// boundary, so downstream consumers never re-classify by matching a
/// `name: String`. Provider-native sub-event detail (e.g. OpenAI's
/// `web_search_call` vs `web_search_result`) is preserved in the accompanying
/// `content` JSON, not in this kind.
///
/// `ProviderNative` is the verbatim escape hatch for dynamic provider tool
/// names (Anthropic `server_tool_use` carries an arbitrary tool name that must
/// round-trip exactly on replay). It is the only variant carrying a string,
/// and that string IS the typed fact — not a re-derivable label.
#[non_exhaustive]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerToolKind {
    /// Provider-hosted web search (Anthropic `web_search*`, OpenAI
    /// `web_search*`). Sub-event detail lives in the evidence `content`.
    WebSearch,
    /// Gemini grounding via Google Search (grounding metadata block).
    GoogleSearch,
    /// A provider-native server tool whose exact name must round-trip verbatim
    /// (Anthropic `server_tool_use` dynamic name and any unrecognized future
    /// server tool). The `name` is provider-owned and replayed unchanged.
    ProviderNative { name: String },
}

impl ServerToolKind {
    /// The provider-native tool name for this kind.
    ///
    /// Replay sites that must reconstruct a provider request item read this
    /// derived projection instead of carrying a parallel `name: String`.
    pub fn provider_name(&self) -> &str {
        match self {
            ServerToolKind::WebSearch => "web_search",
            ServerToolKind::GoogleSearch => "google_search",
            ServerToolKind::ProviderNative { name } => name,
        }
    }

    pub fn from_provider_name(name: impl Into<String>) -> Self {
        let name = name.into();
        match name.as_str() {
            "web_search" => ServerToolKind::WebSearch,
            "google_search" => ServerToolKind::GoogleSearch,
            _ => ServerToolKind::ProviderNative { name },
        }
    }
}

fn deserialize_server_tool_kind<'de, D>(deserializer: D) -> Result<ServerToolKind, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ServerToolKindCompat {
        Current(ServerToolKind),
        LegacyName(String),
    }

    match ServerToolKindCompat::deserialize(deserializer)? {
        ServerToolKindCompat::Current(kind) => Ok(kind),
        ServerToolKindCompat::LegacyName(name) => Ok(ServerToolKind::from_provider_name(name)),
    }
}

impl fmt::Display for ServerToolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.provider_name())
    }
}

/// A block of content in an assistant message, preserving order.
///
/// Uses adjacently tagged serde representation to support `Box<RawValue>` in
/// ToolUse, with a custom deserializer on `args` to tolerate Message-level
/// internal enum buffering.
#[non_exhaustive]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "block_type", content = "data", rename_all = "snake_case")]
pub enum AssistantBlock {
    /// Plain text output.
    /// Note: Gemini may attach thoughtSignature to trailing text parts for continuity.
    Text {
        text: String,
        /// Provider metadata (Gemini thoughtSignature on text parts)
        #[serde(skip_serializing_if = "Option::is_none")]
        meta: Option<Box<ProviderMeta>>,
    },

    /// Spoken-transcript output captured from a non-text lane (realtime
    /// provider audio output → transcribed text). Distinguished from
    /// `Text` so projection sites that care about lane provenance (display
    /// vs. spoken) can render or filter independently. Both project to the
    /// same human-readable text stream.
    Transcript {
        text: String,
        /// Origin lane, including explicitly unmeasured speech observations.
        source: TranscriptSource,
        /// Provider continuity metadata, if any.
        #[serde(skip_serializing_if = "Option::is_none")]
        meta: Option<Box<ProviderMeta>>,
    },

    /// Visible reasoning/thinking notes emitted by the model
    Reasoning {
        /// Human-readable text (may be empty if only encrypted content)
        #[serde(default)]
        text: String,
        /// Provider continuity metadata (typed, not arbitrary JSON)
        #[serde(skip_serializing_if = "Option::is_none")]
        meta: Option<Box<ProviderMeta>>,
    },

    /// Tool use request
    ToolUse {
        id: String,
        name: String,
        /// Arguments as raw JSON - only dispatcher parses this
        #[serde(
            serialize_with = "serialize_canonical_raw_json",
            deserialize_with = "deserialize_tool_use_args"
        )]
        args: Box<RawValue>,
        /// Provider continuity metadata
        #[serde(skip_serializing_if = "Option::is_none")]
        meta: Option<Box<ProviderMeta>>,
    },

    /// Provider-executed tool evidence, such as OpenAI web search calls,
    /// Anthropic server-side web search blocks, or Gemini grounding metadata.
    ServerToolContent {
        /// Provider item or tool-use ID when one exists.
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// Typed semantic tool kind, parsed once at the provider adapter.
        #[serde(alias = "name", deserialize_with = "deserialize_server_tool_kind")]
        kind: ServerToolKind,
        /// Provider-native JSON payload, preserved for citations and grounding evidence.
        content: Value,
        /// Provider continuity metadata, if any.
        #[serde(skip_serializing_if = "Option::is_none")]
        meta: Option<Box<ProviderMeta>>,
    },

    /// Canonical generated image output.
    Image {
        image_id: AssistantImageId,
        blob_ref: BlobRef,
        media_type: MediaType,
        width: u32,
        height: u32,
        revised_prompt: RevisedPromptDisposition,
        meta: ProviderImageMetadata,
    },
}

pub fn assistant_blocks_have_visible_or_actionable_output(blocks: &[AssistantBlock]) -> bool {
    blocks.iter().any(|block| match block {
        AssistantBlock::Text { text, .. } | AssistantBlock::Transcript { text, .. } => {
            !text.trim().is_empty()
        }
        AssistantBlock::ToolUse { .. } | AssistantBlock::Image { .. } => true,
        AssistantBlock::Reasoning { text, meta } => !text.trim().is_empty() || meta.is_some(),
        AssistantBlock::ServerToolContent { .. } => false,
    })
}

impl PartialEq for AssistantBlock {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                AssistantBlock::Text { text: t1, meta: m1 },
                AssistantBlock::Text { text: t2, meta: m2 },
            )
            | (
                AssistantBlock::Reasoning { text: t1, meta: m1 },
                AssistantBlock::Reasoning { text: t2, meta: m2 },
            ) => t1 == t2 && m1 == m2,
            (
                AssistantBlock::Transcript {
                    text: t1,
                    source: s1,
                    meta: m1,
                },
                AssistantBlock::Transcript {
                    text: t2,
                    source: s2,
                    meta: m2,
                },
            ) => t1 == t2 && s1 == s2 && m1 == m2,
            (
                AssistantBlock::ToolUse {
                    id: i1,
                    name: n1,
                    args: a1,
                    meta: m1,
                },
                AssistantBlock::ToolUse {
                    id: i2,
                    name: n2,
                    args: a2,
                    meta: m2,
                },
            ) => i1 == i2 && n1 == n2 && a1.get() == a2.get() && m1 == m2,
            (
                AssistantBlock::ServerToolContent {
                    id: i1,
                    kind: k1,
                    content: c1,
                    meta: m1,
                },
                AssistantBlock::ServerToolContent {
                    id: i2,
                    kind: k2,
                    content: c2,
                    meta: m2,
                },
            ) => i1 == i2 && k1 == k2 && c1 == c2 && m1 == m2,
            (
                AssistantBlock::Image {
                    image_id: i1,
                    blob_ref: b1,
                    media_type: mt1,
                    width: w1,
                    height: h1,
                    revised_prompt: rp1,
                    meta: m1,
                },
                AssistantBlock::Image {
                    image_id: i2,
                    blob_ref: b2,
                    media_type: mt2,
                    width: w2,
                    height: h2,
                    revised_prompt: rp2,
                    meta: m2,
                },
            ) => {
                i1 == i2 && b1 == b2 && mt1 == mt2 && w1 == w2 && h1 == h2 && rp1 == rp2 && m1 == m2
            }
            _ => false,
        }
    }
}

impl Eq for AssistantBlock {}

/// Borrowed view into a tool call block. Zero allocations.
#[derive(Debug, Clone, Copy)]
pub struct ToolCallView<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub args: &'a RawValue,
}

impl ToolCallView<'_> {
    /// Parse args into a concrete type. Called by dispatcher, not core.
    ///
    /// # Errors
    /// Returns `serde_json::Error` if args don't match expected schema.
    pub fn parse_args<T: serde::de::DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_str(self.args.get())
    }
}

/// Iterator over tool calls in a [`BlockAssistantMessage`]. Zero allocations.
pub struct ToolCallIter<'a> {
    inner: std::slice::Iter<'a, AssistantBlock>,
}

impl<'a> Iterator for ToolCallIter<'a> {
    type Item = ToolCallView<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let AssistantBlock::ToolUse { id, name, args, .. } = self.inner.next()? {
                return Some(ToolCallView { id, name, args });
            }
        }
    }
}

// ===========================================================================
// Legacy types (will be migrated in later phases)
// ===========================================================================

/// Configuration for structured output extraction.
///
/// When provided to an agent, the agent will perform an extraction turn after
/// completing the agentic work, forcing the LLM to output validated JSON that
/// conforms to the provided schema. [`RunResult::text`] remains the committed
/// main-turn output; extraction populates [`RunResult::structured_output`] on
/// success or [`RunResult::extraction_error`] on failure.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize)]
pub struct OutputSchema {
    /// The JSON schema that the output must conform to
    pub schema: MeerkatSchema,
    /// Optional name for the schema (used by some providers)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether to enforce strict schema validation (provider-specific)
    #[serde(default)]
    pub strict: bool,
    /// Compatibility mode for provider lowering (lossy or strict)
    #[serde(default)]
    pub compat: SchemaCompat,
    /// Schema format version
    #[serde(default)]
    pub format: SchemaFormat,
}

impl PartialEq for OutputSchema {
    fn eq(&self, other: &Self) -> bool {
        self.schema == other.schema
            && self.name == other.name
            && self.strict == other.strict
            && self.compat == other.compat
            && self.format == other.format
    }
}

impl Eq for OutputSchema {}

impl OutputSchema {
    /// Create a new output schema
    pub fn new(schema: Value) -> Result<Self, SchemaError> {
        Ok(Self {
            schema: MeerkatSchema::new(schema)?,
            name: None,
            strict: false,
            compat: SchemaCompat::default(),
            format: SchemaFormat::default(),
        })
    }

    /// Set the schema name
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Enable strict mode for schema validation
    pub fn strict(mut self) -> Self {
        self.strict = true;
        self
    }

    /// Set compatibility mode for provider lowering
    pub fn with_compat(mut self, compat: SchemaCompat) -> Self {
        self.compat = compat;
        self
    }

    /// Set the schema format
    pub fn with_format(mut self, format: SchemaFormat) -> Self {
        self.format = format;
        self
    }

    /// Parse from a JSON string (wrapper or raw schema).
    pub fn from_json_str(raw: &str) -> Result<Self, SchemaError> {
        let value: Value = serde_json::from_str(raw).map_err(|_| SchemaError::InvalidRoot)?;
        Self::from_json_value(value)
    }

    /// Parse from a JSON value (wrapper or raw schema).
    pub fn from_json_value(value: Value) -> Result<Self, SchemaError> {
        match value {
            Value::Object(obj) if is_wrapped_schema(&obj) => {
                let wrapped: OutputSchemaWire = serde_json::from_value(Value::Object(obj))
                    .map_err(|_| SchemaError::InvalidRoot)?;
                Ok(Self {
                    schema: MeerkatSchema::new(wrapped.schema)?,
                    name: wrapped.name,
                    strict: wrapped.strict,
                    compat: wrapped.compat,
                    format: wrapped.format,
                })
            }
            other => OutputSchema::new(other),
        }
    }

    /// Create from a Rust type via schemars.
    pub fn from_type<T: schemars::JsonSchema>() -> Result<Self, SchemaError> {
        let schema = schemars::schema_for!(T);
        let mut value = serde_json::to_value(&schema).map_err(|_| SchemaError::InvalidRoot)?;
        // Ensure object schemas always have `properties` and `required` keys.
        if let Value::Object(ref mut obj) = value
            && obj.get("type").and_then(Value::as_str) == Some("object")
        {
            obj.entry("properties".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            obj.entry("required".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
        }
        OutputSchema::new(value)
    }

    /// Convert to a JSON value for provider params.
    pub fn to_value(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("schema".to_string(), self.schema.as_value().clone());
        if let Some(name) = &self.name {
            obj.insert("name".to_string(), Value::String(name.clone()));
        }
        obj.insert("strict".to_string(), Value::Bool(self.strict));
        obj.insert(
            "compat".to_string(),
            serde_json::to_value(self.compat).unwrap_or(Value::String("lossy".to_string())),
        );
        obj.insert(
            "format".to_string(),
            serde_json::to_value(self.format).unwrap_or(Value::String("meerkat_v1".to_string())),
        );
        Value::Object(obj)
    }
}

impl<'de> Deserialize<'de> for OutputSchema {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        OutputSchema::from_json_value(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Deserialize)]
struct OutputSchemaWire {
    pub schema: Value,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub compat: SchemaCompat,
    #[serde(default)]
    pub format: SchemaFormat,
}

fn is_wrapped_schema(obj: &Map<String, Value>) -> bool {
    let has_schema = obj.contains_key("schema");
    let has_format_marker = obj
        .get("format")
        .and_then(Value::as_str)
        .is_some_and(|f| f == "meerkat_v1");
    let only_wrapper_keys = obj.keys().all(|key| {
        matches!(
            key.as_str(),
            "schema" | "name" | "strict" | "compat" | "format"
        )
    });
    has_schema && (has_format_marker || only_wrapper_keys)
}

/// Unique identifier for a session (UUID v7 for time-ordering)
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SessionId(#[cfg_attr(feature = "schema", schemars(with = "String"))] pub Uuid);

impl SessionId {
    /// Create a new session ID using UUID v7
    pub fn new() -> Self {
        Self(crate::time_compat::new_uuid_v7())
    }

    /// Create from an existing UUID
    pub fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Parse from string
    pub fn parse(s: &str) -> Result<Self, uuid::Error> {
        Ok(Self(Uuid::parse_str(s)?))
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A message in the conversation history
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Ordinary ordered System instruction, legal at any transcript position.
    System(SystemMessage),
    /// Typed synthetic/runtime system notice.
    SystemNotice(SystemNoticeMessage),
    /// User input
    User(UserMessage),
    /// Assistant response with ordered blocks
    BlockAssistant(BlockAssistantMessage),
    /// Results from tool execution
    ToolResults {
        results: Vec<ToolResult>,
        #[allow(missing_docs)]
        created_at: MessageTimestamp,
    },
}

const MAX_INSTRUCTION_IDENTIFIER_BYTES: usize = 128;

fn validate_instruction_identifier(value: &str) -> Result<(), InvalidInstructionIdentifier> {
    if value.is_empty() || value.trim() != value {
        return Err(InvalidInstructionIdentifier::EmptyOrUntrimmed);
    }
    if value.len() > MAX_INSTRUCTION_IDENTIFIER_BYTES {
        return Err(InvalidInstructionIdentifier::TooLong);
    }
    if value.chars().any(char::is_control) {
        return Err(InvalidInstructionIdentifier::ControlCharacter);
    }
    Ok(())
}

/// Failure to construct a bounded instruction identity component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidInstructionIdentifier {
    #[error("instruction identifier must be non-empty and trimmed")]
    EmptyOrUntrimmed,
    #[error("instruction identifier exceeds 128 UTF-8 bytes")]
    TooLong,
    #[error("instruction identifier contains a control character")]
    ControlCharacter,
}

macro_rules! instruction_identifier {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, InvalidInstructionIdentifier> {
                let value = value.into();
                validate_instruction_identifier(&value)?;
                Ok(Self(value))
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let value = String::deserialize(deserializer)?;
                Self::new(value).map_err(serde::de::Error::custom)
            }
        }
    };
}

instruction_identifier!(
    /// Application or issuer namespace for one instruction artifact family.
    InstructionNamespace
);
instruction_identifier!(
    /// Application-owned instruction key within one namespace.
    InstructionKey
);
instruction_identifier!(
    /// Immutable application-owned revision identifier.
    InstructionRevisionId
);
instruction_identifier!(
    /// Caller-stable identity for one activation or rollback event.
    InstructionActivationId
);

/// Canonical SHA-256 digest of an exact instruction body.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct InstructionContentDigest(String);

impl InstructionContentDigest {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidInstructionContentDigest> {
        let value = value.into();
        let Some(hex) = value.strip_prefix("sha256:") else {
            return Err(InvalidInstructionContentDigest);
        };
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(InvalidInstructionContentDigest);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn for_body(body: &str) -> Self {
        use sha2::{Digest as _, Sha256};
        Self(format!("sha256:{:x}", Sha256::digest(body.as_bytes())))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for InstructionContentDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<'de> Deserialize<'de> for InstructionContentDigest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("instruction content digest must be canonical sha256:<64 lowercase hex digits>")]
pub struct InvalidInstructionContentDigest;

/// Immutable application-owned instruction artifact reference.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct InstructionRevisionRef {
    pub namespace: InstructionNamespace,
    pub key: InstructionKey,
    pub revision_id: InstructionRevisionId,
    pub content_sha256: InstructionContentDigest,
}

/// Typed identity sealed onto one durable chronological activation row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct InstructionActivationIdentity {
    pub activation_id: InstructionActivationId,
    pub revision: InstructionRevisionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<InstructionActivationId>,
    pub origin_session_id: SessionId,
    pub render_version: u16,
}

/// The typed marker of an instruction activation row whose body a
/// compaction retired, because a later activation row of its key superseded
/// it. The row keeps its [`InstructionActivationIdentity`], whose digest
/// still binds the body, and this marker keeps the body's length; the row's
/// content is the retired header (`[meerkat-retired-instruction-v1]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct RetiredInstructionBody {
    /// The render version of the retired header:
    /// [`crate::RETIRED_INSTRUCTION_RENDER_VERSION_V1`]. Render versions are
    /// additive and permanently ratcheted.
    pub render_version: u16,
    /// The UTF-8 byte length of the retired body.
    pub body_bytes: u64,
}

/// Stable host-chosen identity for one replaceable system-prompt slot.
///
/// The key is domain identity, not an idempotency token. Every explicit
/// update for the same key advances its [`SystemPromptVersion`], while
/// unrelated ordinary System messages remain unkeyed ordered transcript
/// events.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SystemPromptKey(String);

impl SystemPromptKey {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidSystemPromptKey> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(InvalidSystemPromptKey);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SystemPromptKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<'de> Deserialize<'de> for SystemPromptKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("system prompt key must not be empty")]
pub struct InvalidSystemPromptKey;

/// Monotonic version of one keyed system-prompt slot.
///
/// Version zero is unrepresentable. A host's first explicit adoption or
/// replacement mints version one; later explicit updates increment it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SystemPromptVersion(u64);

impl SystemPromptVersion {
    pub const INITIAL: Self = Self(1);

    pub fn new(value: u64) -> Result<Self, InvalidSystemPromptVersion> {
        if value == 0 {
            return Err(InvalidSystemPromptVersion);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    pub fn checked_next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

impl<'de> Deserialize<'de> for SystemPromptVersion {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = u64::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("system prompt version must be greater than zero")]
pub struct InvalidSystemPromptVersion;

/// Typed identity carried by one durable versioned System row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct SystemPromptVersionIdentity {
    pub key: SystemPromptKey,
    pub version: SystemPromptVersion,
}

/// Return the offsets of versioned System rows superseded by a later version
/// of the same key.
///
/// Unkeyed System rows are never superseded. Current session materialization
/// and compaction both consume this one selector, so the two boundaries cannot
/// disagree about which prompt version is active.
#[must_use]
pub fn superseded_system_prompt_offsets(messages: &[Message]) -> std::collections::BTreeSet<usize> {
    let mut latest =
        std::collections::BTreeMap::<&SystemPromptKey, (SystemPromptVersion, usize)>::new();
    for (offset, message) in messages.iter().enumerate() {
        let Message::System(system) = message else {
            continue;
        };
        let Some(identity) = system.prompt_version.as_ref() else {
            continue;
        };
        match latest.get(&identity.key) {
            Some((version, _)) if *version >= identity.version => {}
            _ => {
                latest.insert(&identity.key, (identity.version, offset));
            }
        }
    }

    if latest.is_empty() {
        return std::collections::BTreeSet::new();
    }
    messages
        .iter()
        .enumerate()
        .filter_map(|(offset, message)| {
            let Message::System(system) = message else {
                return None;
            };
            let identity = system.prompt_version.as_ref()?;
            (latest
                .get(&identity.key)
                .is_some_and(|(_, latest_offset)| *latest_offset != offset))
            .then_some(offset)
        })
        .collect()
}

/// Whether the newest System row the model reads as a prompt holds exactly
/// `prompt`. A prompt row is a System row without an append identity, an
/// instruction activation or an operator-instruction entry, that is not a
/// superseded prompt version; the rows after it that are not prompt rows do
/// not count.
pub(crate) fn newest_prompt_row_is(messages: &[Message], prompt: &str) -> bool {
    let superseded = superseded_system_prompt_offsets(messages);
    messages
        .iter()
        .enumerate()
        .rev()
        .find_map(|(offset, message)| match message {
            Message::System(system)
                if system.identity.is_none()
                    && system.instruction_activation.is_none()
                    && system.instruction_entry.is_none()
                    && !superseded.contains(&offset) =>
            {
                Some(system)
            }
            _ => None,
        })
        .is_some_and(|system| system.content == prompt)
}

/// Materialize the transcript view presented to a model or summarizer.
///
/// Historical prompt versions remain durable transcript rows and therefore
/// remain reachable through transcript revision history. Only their latest
/// keyed version is projected at an active model boundary.
#[must_use]
pub fn materialize_latest_system_prompt_versions(messages: &[Message]) -> Vec<Message> {
    let superseded = superseded_system_prompt_offsets(messages);
    // The ordered offsets give both the final length and the runs of
    // rows to copy. A filtered iterator loses the slice's size hint.
    let mut projected = Vec::with_capacity(messages.len() - superseded.len());
    let mut start = 0;
    for offset in superseded {
        projected.extend_from_slice(&messages[start..offset]);
        start = offset + 1;
    }
    projected.extend_from_slice(&messages[start..]);
    projected
}

/// Apply the same prompt selection to an owned projection without
/// cloning its rows again. Offsets refer to the input before any removals.
pub(crate) fn retain_latest_system_prompt_versions(messages: &mut Vec<Message>) {
    let superseded = superseded_system_prompt_offsets(messages);
    if !superseded.is_empty() {
        let mut offset = 0;
        messages.retain(|_| {
            let keep = !superseded.contains(&offset);
            offset += 1;
            keep
        });
    }
}

/// Remove protocol-owned host data from an already-cloned model projection.
///
/// Canonical transcript rows retain this data for authorized host inspection.
/// Model request and realtime seed owners call this at their projection
/// boundary, before handing messages to a provider implementation.
pub fn strip_tool_result_host_metadata(messages: &mut [Message]) {
    for message in messages {
        if let Message::ToolResults { results, .. } = message {
            for result in results {
                result.host_metadata.clear();
            }
        }
    }
}

/// Validate the per-key ordering carried by durable versioned System rows.
///
/// Compaction may remove historical versions, so the first retained version
/// need not be one. Versions that remain in one materialized transcript must
/// nevertheless be strictly increasing in transcript order for each key.
pub fn validate_system_prompt_version_order(messages: &[Message]) -> Result<(), String> {
    let mut latest = std::collections::BTreeMap::<&SystemPromptKey, SystemPromptVersion>::new();
    for message in messages {
        let Message::System(system) = message else {
            continue;
        };
        let Some(identity) = system.prompt_version.as_ref() else {
            continue;
        };
        if let Some(previous) = latest.insert(&identity.key, identity.version)
            && previous >= identity.version
        {
            return Err(format!(
                "system prompt key '{}' has non-increasing durable versions {} then {}",
                identity.key,
                previous.get(),
                identity.version.get()
            ));
        }
    }
    Ok(())
}

impl Message {
    pub fn tool_results(results: Vec<ToolResult>) -> Self {
        Self::ToolResults {
            results,
            created_at: message_timestamp_now(),
        }
    }

    /// Classify this message for semantic indexing as a typed decision.
    ///
    /// The include/exclude policy is an explicit typed value, not a hidden
    /// empty-string convention: conversation turns (user/assistant) project to
    /// [`MemoryIndexableContent::Indexable`], while system prompts, synthetic
    /// system notices, and tool results carry a typed
    /// [`MemoryIndexExclusion`] reason so a consumer (e.g. the memory store)
    /// can see and own indexability rather than inferring it from an empty
    /// flattened `String`.
    pub fn indexable_content(&self) -> MemoryIndexableContent {
        match self {
            // The typed transcript role is the indexability owner for the user
            // channel: ordinary conversation indexes, while runtime compaction
            // summaries (projections of already-indexed history) and
            // host-attached injected context carry typed exclusion reasons.
            Message::User(u) => match u.transcript_role {
                TranscriptUserRole::Conversational => {
                    MemoryIndexableContent::from_text(u.text_content())
                }
                TranscriptUserRole::CompactionSummary => {
                    MemoryIndexableContent::Excluded(MemoryIndexExclusion::CompactionSummary)
                }
                TranscriptUserRole::InjectedContext => {
                    MemoryIndexableContent::Excluded(MemoryIndexExclusion::InjectedContext)
                }
            },
            Message::BlockAssistant(ba) => {
                let mut result = String::new();
                for text in ba.text_blocks() {
                    if !result.is_empty() {
                        result.push('\n');
                    }
                    result.push_str(text);
                }
                // An assistant turn with no text blocks (tool calls or
                // reasoning only) has nothing to index.
                MemoryIndexableContent::from_text(result)
            }
            Message::System(_) => {
                MemoryIndexableContent::Excluded(MemoryIndexExclusion::SystemPrompt)
            }
            Message::SystemNotice(_) => {
                MemoryIndexableContent::Excluded(MemoryIndexExclusion::SystemNotice)
            }
            Message::ToolResults { .. } => {
                MemoryIndexableContent::Excluded(MemoryIndexExclusion::ToolResults)
            }
        }
    }

    /// Extract text content suitable for semantic indexing.
    ///
    /// Text projection of [`Message::indexable_content`]: excluded messages
    /// (system prompts, system notices, tool results) project to an empty
    /// string. Prefer [`Message::indexable_content`] when the indexability
    /// decision itself matters.
    pub fn as_indexable_text(&self) -> String {
        self.indexable_content().into_indexable_text()
    }
}

/// Typed indexability decision for a [`Message`] in semantic-memory indexing.
///
/// Replaces the empty-`String` "this message is not indexable" convention with
/// an explicit, exhaustive decision the consumer can match on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryIndexableContent {
    /// Conversation content to index, projected to plain text.
    Indexable(String),
    /// Message excluded from indexing, with the typed reason.
    Excluded(MemoryIndexExclusion),
}

impl MemoryIndexableContent {
    /// Classify projected text: empty or whitespace-only text is
    /// [`MemoryIndexExclusion::EmptyText`], never an indexable entry.
    pub fn from_text(text: String) -> Self {
        if text.trim().is_empty() {
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::EmptyText)
        } else {
            MemoryIndexableContent::Indexable(text)
        }
    }

    /// Re-apply the [`Self::from_text`] rule to a decision built directly
    /// from the variant: `Indexable` with empty or whitespace-only text
    /// becomes `Excluded(EmptyText)`. Memory stores call this at their
    /// indexing seam so no producer can index text that cannot match.
    #[must_use]
    pub fn normalized(self) -> Self {
        match self {
            MemoryIndexableContent::Indexable(text) => Self::from_text(text),
            excluded @ MemoryIndexableContent::Excluded(_) => excluded,
        }
    }

    /// Whether this message contributes content to the index.
    pub fn is_indexable(&self) -> bool {
        matches!(self, MemoryIndexableContent::Indexable(_))
    }

    /// The indexable text, or empty string for excluded messages.
    pub fn into_indexable_text(self) -> String {
        match self {
            MemoryIndexableContent::Indexable(text) => text,
            MemoryIndexableContent::Excluded(_) => String::new(),
        }
    }

    /// Borrow the indexable text, if any.
    pub fn indexable_text(&self) -> Option<&str> {
        match self {
            MemoryIndexableContent::Indexable(text) => Some(text.as_str()),
            MemoryIndexableContent::Excluded(_) => None,
        }
    }
}

/// Typed reason a [`Message`] is excluded from semantic-memory indexing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryIndexExclusion {
    /// System prompt — not conversation content.
    SystemPrompt,
    /// Synthetic/runtime system notice — not conversation content.
    SystemNotice,
    /// Tool results — structured data, not conversation prose.
    ToolResults,
    /// Runtime compaction summary — a projection of already-indexed history;
    /// re-indexing it would promote the projection to source content.
    CompactionSummary,
    /// Host-attached injected context — ambient material delivered alongside
    /// (not inside) the user's message; not user-authored conversation.
    InjectedContext,
    /// The message projects to empty or whitespace-only text (for example an
    /// assistant turn with only tool calls or reasoning): there is nothing
    /// to match, and an empty embedding would match every query.
    EmptyText,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
enum MessageWire {
    System(SystemMessage),
    SystemNotice(SystemNoticeMessage),
    User(UserMessage),
    #[serde(rename = "block_assistant")]
    BlockAssistant(BlockAssistantMessage),
    #[serde(rename = "tool_results")]
    ToolResults {
        results: Vec<ToolResult>,
        #[serde(default = "message_timestamp_now")]
        created_at: MessageTimestamp,
    },
}

impl Serialize for Message {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let wire = match self {
            Self::System(message) => MessageWire::System(message.clone()),
            Self::SystemNotice(message) => MessageWire::SystemNotice(message.clone()),
            Self::User(message) => MessageWire::User(message.clone()),
            Self::BlockAssistant(message) => MessageWire::BlockAssistant(message.clone()),
            Self::ToolResults {
                results,
                created_at,
            } => MessageWire::ToolResults {
                results: results.clone(),
                created_at: *created_at,
            },
        };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = MessageWire::deserialize(deserializer)?;
        Ok(match wire {
            MessageWire::System(message) => Self::System(message),
            MessageWire::SystemNotice(message) => Self::SystemNotice(message),
            MessageWire::User(message) => Self::User(message),
            MessageWire::BlockAssistant(message) => Self::BlockAssistant(message),
            MessageWire::ToolResults {
                results,
                created_at,
            } => Self::ToolResults {
                results,
                created_at,
            },
        })
    }
}

/// System message content
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SystemMessage {
    pub content: String,
    #[serde(default = "message_timestamp_now")]
    pub created_at: MessageTimestamp,
    /// Optional control-ingress identity for an explicitly appended System
    /// message.
    ///
    /// This metadata belongs to the message itself: it exists only to make an
    /// append request exactly idempotent and is never projected to providers.
    /// Ordinary System messages omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<SystemMessageIdentity>,
    /// Typed version identity for an explicitly replaceable prompt slot.
    ///
    /// This field is minted only by the explicit system-prompt update
    /// operation. Creation, boot, resume, and ordinary materialization never
    /// infer or add it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_version: Option<SystemPromptVersionIdentity>,
    /// Typed identity for a chronological instruction activation.
    ///
    /// Only the explicit instruction-activation authority may mint this
    /// identity. It is mutually exclusive with append identity and prompt
    /// version identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_activation: Option<InstructionActivationIdentity>,
    /// Typed identity of an operator-instruction entry.
    ///
    /// Only the session-document authorization of a fresh run start or of a
    /// compaction fold mints this identity. It is mutually exclusive with the
    /// append identity, the prompt version identity and the instruction
    /// activation identity, and the rendered content is validated against it
    /// by re-rendering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_entry: Option<crate::session::InstructionEntryIdentity>,
    /// The marker of an instruction activation row whose body a compaction
    /// retired. The row keeps its activation identity, its timestamp and its
    /// place; its content is the retired header the identity and this marker
    /// render, which names the key, the revision and the body's length and
    /// holds no body. Only valid beside `instruction_activation`, and only a
    /// compaction's authorized retirement sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_instruction_body: Option<RetiredInstructionBody>,
}

impl SystemMessage {
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            created_at: message_timestamp_now(),
            identity: None,
            prompt_version: None,
            instruction_activation: None,
            instruction_entry: None,
            retired_instruction_body: None,
        }
    }

    /// Construct one ordinary System message owned by a control append.
    pub fn with_identity(
        content: impl Into<String>,
        source: Option<String>,
        idempotency_key: Option<String>,
    ) -> Self {
        Self::with_identity_at(content, source, idempotency_key, message_timestamp_now())
    }

    /// Construct an identity-bearing System message with an exact timestamp.
    ///
    /// The explicit timestamp is used only when a frozen persisted append is
    /// adopted into the ordered transcript.
    pub fn with_identity_at(
        content: impl Into<String>,
        source: Option<String>,
        idempotency_key: Option<String>,
        created_at: MessageTimestamp,
    ) -> Self {
        Self {
            content: content.into(),
            created_at,
            identity: Some(SystemMessageIdentity {
                source,
                idempotency_key,
            }),
            prompt_version: None,
            instruction_activation: None,
            instruction_entry: None,
            retired_instruction_body: None,
        }
    }
}

/// Transport identity attached to one ordinary System transcript message.
///
/// Keeping the identity on the message makes the transcript the singular
/// durable owner: there is no parallel applied/pending prompt authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SystemMessageIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// Typed system notice content carried in the transcript.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemNoticeKind {
    Generic,
    Comms,
    ExternalEvent,
    McpPending,
    Mcp,
    BackgroundJob,
    ToolScope,
    ToolScopeWarning,
    /// Auth lease transitioned to `reauth_required` — the active
    /// `auth_binding` needs manual re-authentication before the next LLM
    /// call can proceed (Phase 1.5-rev).
    AuthReauthRequired,
    /// A tool process from an interrupted run was settled by the host's
    /// process-custody recovery; the run's input was not replayed.
    ToolProcessRecovery,
}

impl SystemNoticeKind {
    /// Whether notices of this kind are ephemeral runtime projections whose
    /// replacement is mechanical bookkeeping, not an operator transcript
    /// rewrite.
    #[must_use]
    pub const fn is_synthetic_refresh_projection(self) -> bool {
        matches!(
            self,
            Self::McpPending | Self::BackgroundJob | Self::AuthReauthRequired
        )
    }

    pub const fn render_class(self) -> RenderClass {
        match self {
            Self::Generic
            | Self::McpPending
            | Self::AuthReauthRequired
            | Self::ToolProcessRecovery => RenderClass::SystemNotice,
            Self::Comms => RenderClass::PeerMessage,
            Self::ExternalEvent => RenderClass::ExternalEvent,
            Self::Mcp => RenderClass::SystemNotice,
            Self::BackgroundJob => RenderClass::OpsProgress,
            Self::ToolScope | Self::ToolScopeWarning => RenderClass::ToolScopeNotice,
        }
    }
}

/// Direction for runtime-authored communication metadata.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemNoticeDirection {
    Incoming,
    Outgoing,
    Internal,
}

/// Closed comms-notice vocabulary carried by [`SystemNoticeBlock::Comms`].
///
/// This is the typed owner of the comms transcript-block discriminator that
/// used to be a raw `kind: String` re-matched (with a silent fail-open arm) in
/// [`SystemNoticeBlock::model_projection_text`]. It mirrors the runtime
/// `PeerConvention` / `InputKind` vocabulary: a peer-to-peer message, a
/// correlated request, an in-flight response progress update, and a terminal
/// response.
///
/// Wire form is a plain string. The canonical tags match the strings the
/// runtime producer has always emitted (`message`, `request`,
/// `response_progress`, `response_terminal`). Any unknown wire value is
/// captured explicitly as [`CommsNoticeKind::Other`] (NOT a silent
/// fall-through) so the projection match stays exhaustive while remaining
/// forward-compatible; an `Other` value round-trips to its original string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommsNoticeKind {
    /// Simple peer-to-peer message (wire tag `message`).
    Message,
    /// Correlated request expecting a response (wire tag `request`).
    Request,
    /// Progress update for an in-flight response (wire tag
    /// `response_progress`).
    ResponseProgress,
    /// Terminal response, completed or failed (wire tag `response_terminal`).
    ResponseTerminal,
    /// One-way peer lifecycle notice such as a member-kickoff status (wire
    /// tag `lifecycle`). The notice's `intent` names the lifecycle kind
    /// (`mob.kickoff_*`); it never carries a request id.
    Lifecycle,
    /// Forward-compatible escape hatch for an unrecognized wire kind. Projects
    /// as a plain peer message but is matched explicitly, never silently.
    Other(String),
}

impl CommsNoticeKind {
    /// Canonical wire string for this kind.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Message => "message",
            Self::Request => "request",
            Self::ResponseProgress => "response_progress",
            Self::ResponseTerminal => "response_terminal",
            Self::Lifecycle => "lifecycle",
            Self::Other(raw) => raw.as_str(),
        }
    }

    /// Classify a wire string into the typed vocabulary. Unrecognized values
    /// become [`CommsNoticeKind::Other`].
    #[must_use]
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "message" => Self::Message,
            "request" => Self::Request,
            "response_progress" => Self::ResponseProgress,
            "response_terminal" => Self::ResponseTerminal,
            "lifecycle" => Self::Lifecycle,
            other => Self::Other(other.to_string()),
        }
    }
}

impl std::fmt::Display for CommsNoticeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for CommsNoticeKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CommsNoticeKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::from_wire(&raw))
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for CommsNoticeKind {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "CommsNoticeKind".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <String as schemars::JsonSchema>::json_schema(generator)
    }
}

// Schema of the lifecycle bit an `mcp` notice block carries: `settled` as
// this version builds it, or the `persisted` a block stored by 0.9.3 and
// earlier was written with.
#[cfg(feature = "schema")]
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct McpNoticeLifecycleBitSchema {
    /// Whether the block reports a settled lifecycle fact, never whether
    /// anything was written to configuration. Readers derive it from `phase`
    /// when the block has one and use the stored bit only for a block
    /// without one.
    #[serde(default)]
    settled: bool,
    /// The bit a block stored by 0.9.3 and earlier carries instead of
    /// `settled`, served back unchanged. It reads like `settled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    persisted: Option<bool>,
}

/// Peer identity carried in a typed comms transcript block.
///
/// `id` is the canonical routing identity ([`crate::comms::PeerId`]), serialized
/// as a hyphenated UUID string on the wire; `display_name` is the presentation
/// label. Keeping `id` typed lets the projection logic consume the identity
/// directly instead of re-parsing a `String` back into a `PeerId`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemNoticePeer {
    pub id: crate::comms::PeerId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

/// Typed runtime-authored transcript metadata.
///
/// These blocks are the durable contract for comms, tool/MCP state, auth,
/// background work, and other runtime facts. They are never user-authored text.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SystemNoticeBlock {
    Comms {
        kind: CommsNoticeKind,
        direction: SystemNoticeDirection,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peer: Option<SystemNoticePeer>,
        /// Sender-declared content taint carried in the signed envelope.
        /// `None` means the sender made no declaration — a real third state
        /// that must never be coalesced into
        /// [`crate::comms::SenderContentTaint::Clean`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender_taint: Option<crate::comms::SenderContentTaint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        intent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<ContentBlock>,
        /// The delivery id of an incoming peer message: the sender's envelope
        /// id, which `reply_to_peer` takes as `reply_to`. The model reads it
        /// as the notice's `Delivery ID` line. A correlation fact, so the
        /// transcript content digest erases it like a notice's runtime
        /// origin, and a reader that drops the field digests the row the
        /// same way.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery_id: Option<crate::interaction::InteractionId>,
        /// The delivery an incoming peer message answers, as its sender
        /// declared it (`reply_to_peer` sets it). The model reads it as the
        /// notice's `In reply to` line. A correlation fact: the transcript
        /// content digest erases it like `delivery_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<crate::interaction::InteractionId>,
    },
    ExternalEvent {
        source: String,
        event_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<ContentBlock>,
    },
    ToolConfig {
        payload: crate::event::ToolConfigChangedPayload,
    },
    Mcp {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<crate::event::ToolConfigChangeOperation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phase: Option<crate::event::ExternalToolDeltaPhase>,
        // The lifecycle bit as written: `settled` for a block built by 0.9.4,
        // or the bit a decoded row stored (`persisted` from 0.9.3), kept for
        // byte fidelity. Readers use `SystemNoticeBlock::lifecycle_settled`.
        #[serde(flatten)]
        #[cfg_attr(feature = "schema", schemars(with = "McpNoticeLifecycleBitSchema"))]
        lifecycle_bit: crate::event::ToolConfigLifecycleBit,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// Bounded setup diagnostic supplied by the accepted lifecycle result.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confinement_refusal: Option<crate::confinement::ConfinementRefusal>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pending_sources: Vec<String>,
    },
    BackgroundJob {
        job_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
        status: crate::event::BackgroundJobTerminalStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// Durable completion record rather than a refresh projection.
        ///
        /// `false` (the default): a progress/completion notice the agent
        /// refreshes at each model call and never stores. `true`: the one
        /// durable record of a detached job's outcome (fork_off, council),
        /// kept in the transcript like other history. This flag is the typed
        /// marker hosts use to recognise completion entries.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        persisted: bool,
    },
    Auth {
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        binding: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    RuntimeNotice {
        // Which runtime fact the notice carries. It is a string to every
        // reader, so a category a build does not know is still read. Among
        // the categories this crate writes: `runtime_notice`,
        // `model_fallback`, `operation_refused`, `operation_review_required`,
        // `operation_authorization_unavailable`, `consent_attempt`,
        // `background_hook_completion`, `background_hook_not_scheduled`,
        // `foreground_hook_launch_refused`,
        // `mandatory_hook_prerequisite_failed`, and `compaction_near`
        // (`crate::compact::COMPACTION_NEAR_NOTICE_CATEGORY`: the context is
        // close to a compaction; its payload is a
        // `crate::compact::CompactionNearNotice`). Other crates write their
        // own (`flow_step`, `workgraph_attention`,
        // `live_transcript_row_unrecorded`).
        category: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// Persisted with the notice; never sent to the model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        /// Typed content the model receives after the detail (for example
        /// the published result of a later attempt correlated with an
        /// earlier call). It is stored, hydrated, replayed and lowered as
        /// comms and external-event notice content is.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<ContentBlock>,
    },
    /// Recovery settled a tool process of an earlier run. Its effects may
    /// be partial or complete. The disposition records whether recovery
    /// also settled the run's inputs.
    ToolProcessInterrupted {
        /// The run the process belonged to; with the other fields, the
        /// notice's typed identity.
        run_id: crate::lifecycle::RunId,
        /// Provider tool-call id of the interrupted call, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
        /// Identifies the issuing round when provider call ids repeat.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_message_id: Option<AssistantMessageId>,
        spawner: crate::tool_process::ToolProcessSpawner,
        cessation: crate::tool_process::ToolProcessCessation,
        disposition: crate::tool_process::InterruptedToolRunDisposition,
    },
    /// What a fork child was given of its source, delivered once before its
    /// first input ([`crate::fork_notice`]). Its `summary` is the notice as
    /// the model reads it, so a reader that does not know this block type
    /// still shows it as an unknown notice.
    ForkBoundary(Box<crate::fork_notice::ForkBoundaryNotice>),
    Unknown {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum SystemNoticeBlockKnown {
    Comms {
        kind: CommsNoticeKind,
        direction: SystemNoticeDirection,
        #[serde(default)]
        peer: Option<SystemNoticePeer>,
        #[serde(default)]
        sender_taint: Option<crate::comms::SenderContentTaint>,
        #[serde(default)]
        request_id: Option<String>,
        #[serde(default)]
        intent: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        summary: Option<String>,
        #[serde(default, deserialize_with = "deserialize_present_json_value")]
        payload: Option<Value>,
        #[serde(default)]
        content: Vec<ContentBlock>,
        #[serde(default)]
        delivery_id: Option<crate::interaction::InteractionId>,
        #[serde(default)]
        in_reply_to: Option<crate::interaction::InteractionId>,
    },
    ExternalEvent {
        source: String,
        event_type: String,
        #[serde(default)]
        summary: Option<String>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default, deserialize_with = "deserialize_present_json_value")]
        payload: Option<Value>,
        #[serde(default)]
        content: Vec<ContentBlock>,
    },
    ToolConfig {
        payload: crate::event::ToolConfigChangedPayload,
    },
    Mcp {
        #[serde(default)]
        server_id: Option<String>,
        #[serde(default)]
        operation: Option<crate::event::ToolConfigChangeOperation>,
        #[serde(default)]
        phase: Option<crate::event::ExternalToolDeltaPhase>,
        #[serde(default)]
        settled: Option<bool>,
        #[serde(default)]
        persisted: Option<bool>,
        #[serde(default)]
        detail: Option<String>,
        #[serde(default)]
        confinement_refusal: Option<crate::confinement::ConfinementRefusal>,
        #[serde(default)]
        pending_sources: Vec<String>,
    },
    BackgroundJob {
        job_id: String,
        #[serde(default)]
        display_name: Option<String>,
        status: crate::event::BackgroundJobTerminalStatus,
        #[serde(default)]
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        persisted: bool,
    },
    Auth {
        state: String,
        #[serde(default)]
        binding: Option<String>,
        #[serde(default)]
        detail: Option<String>,
    },
    RuntimeNotice {
        category: String,
        #[serde(default)]
        detail: Option<String>,
        #[serde(default, deserialize_with = "deserialize_present_json_value")]
        payload: Option<Value>,
        #[serde(default)]
        content: Vec<ContentBlock>,
    },
    ToolProcessInterrupted {
        run_id: crate::lifecycle::RunId,
        #[serde(default)]
        tool_call_id: Option<String>,
        #[serde(default)]
        assistant_message_id: Option<AssistantMessageId>,
        spawner: crate::tool_process::ToolProcessSpawner,
        cessation: crate::tool_process::ToolProcessCessation,
        disposition: crate::tool_process::InterruptedToolRunDisposition,
    },
    ForkBoundary(Box<crate::fork_notice::ForkBoundaryNotice>),
    Unknown {
        #[serde(default)]
        summary: Option<String>,
        #[serde(default, deserialize_with = "deserialize_present_json_value")]
        payload: Option<Value>,
    },
}

/// Deserialize an optional JSON payload without collapsing an explicitly
/// present `null` into the absent-field state selected by `#[serde(default)]`.
pub(crate) fn deserialize_present_json_value<'de, D>(
    deserializer: D,
) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

impl From<SystemNoticeBlockKnown> for SystemNoticeBlock {
    fn from(value: SystemNoticeBlockKnown) -> Self {
        match value {
            SystemNoticeBlockKnown::Comms {
                kind,
                direction,
                peer,
                sender_taint,
                request_id,
                intent,
                status,
                summary,
                payload,
                content,
                delivery_id,
                in_reply_to,
            } => Self::Comms {
                kind,
                direction,
                peer,
                sender_taint,
                request_id,
                intent,
                status,
                summary,
                payload,
                content,
                delivery_id,
                in_reply_to,
            },
            SystemNoticeBlockKnown::ExternalEvent {
                source,
                event_type,
                summary,
                body,
                payload,
                content,
            } => Self::ExternalEvent {
                source,
                event_type,
                summary,
                body,
                payload,
                content,
            },
            SystemNoticeBlockKnown::ToolConfig { payload } => Self::ToolConfig { payload },
            SystemNoticeBlockKnown::Mcp {
                server_id,
                operation,
                phase,
                settled,
                persisted,
                detail,
                confinement_refusal,
                pending_sources,
            } => Self::Mcp {
                server_id,
                operation,
                phase,
                lifecycle_bit: crate::event::ToolConfigLifecycleBit::from_stored(
                    settled, persisted,
                ),
                detail,
                confinement_refusal,
                pending_sources,
            },
            SystemNoticeBlockKnown::BackgroundJob {
                job_id,
                display_name,
                status,
                detail,
                persisted,
            } => Self::BackgroundJob {
                job_id,
                display_name,
                status,
                detail,
                persisted,
            },
            SystemNoticeBlockKnown::Auth {
                state,
                binding,
                detail,
            } => Self::Auth {
                state,
                binding,
                detail,
            },
            SystemNoticeBlockKnown::RuntimeNotice {
                category,
                detail,
                payload,
                content,
            } => Self::RuntimeNotice {
                category,
                detail,
                payload,
                content,
            },
            SystemNoticeBlockKnown::ToolProcessInterrupted {
                run_id,
                tool_call_id,
                assistant_message_id,
                spawner,
                cessation,
                disposition,
            } => Self::ToolProcessInterrupted {
                run_id,
                tool_call_id,
                assistant_message_id,
                spawner,
                cessation,
                disposition,
            },
            SystemNoticeBlockKnown::ForkBoundary(notice) => Self::ForkBoundary(notice),
            SystemNoticeBlockKnown::Unknown { summary, payload } => {
                Self::Unknown { summary, payload }
            }
        }
    }
}

impl<'de> Deserialize<'de> for SystemNoticeBlock {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let block_type = value.get("type").and_then(Value::as_str);
        match block_type {
            Some(
                "comms"
                | "external_event"
                | "tool_config"
                | "mcp"
                | "background_job"
                | "auth"
                | "runtime_notice"
                | "tool_process_interrupted"
                | "unknown",
            ) => serde_json::from_value::<SystemNoticeBlockKnown>(value)
                .map(Into::into)
                .map_err(serde::de::Error::custom),
            // A fork notice a later release writes may hold a value this
            // release does not know (a new fork kind or tools-not-compared
            // reason). It decodes as an unknown block with its summary, so
            // the transcript that holds it still loads.
            Some("fork_boundary") => Ok(serde_json::from_value::<SystemNoticeBlockKnown>(
                value.clone(),
            )
            .map_or_else(|_| Self::unknown_from_value(value), Into::into)),
            Some(_) => Ok(Self::unknown_from_value(value)),
            None => Err(serde::de::Error::custom("missing system notice block type")),
        }
    }
}

impl SystemNoticeBlock {
    /// Whether a tool-config or `mcp` block reports a settled lifecycle fact
    /// (`None` for every other block). A tool-config block derives it from its
    /// payload's status; an `mcp` block from its phase, and from the bit it
    /// stored only when it has no phase. The stored bit
    /// ([`crate::event::ToolConfigLifecycleBit`]) is kept for byte fidelity
    /// and is never read otherwise.
    #[must_use]
    pub fn lifecycle_settled(&self) -> Option<bool> {
        match self {
            Self::ToolConfig { payload } => Some(payload.settled()),
            Self::Mcp {
                phase,
                lifecycle_bit,
                ..
            } => Some(phase.map_or(
                lifecycle_bit.stored_value(),
                crate::event::ExternalToolDeltaPhase::is_settled,
            )),
            _ => None,
        }
    }

    fn unknown_from_value(value: Value) -> Self {
        let summary = value
            .get("summary")
            .or_else(|| value.get("body"))
            .or_else(|| value.get("detail"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        Self::Unknown {
            summary,
            payload: Some(value),
        }
    }

    pub fn summary(&self) -> Option<&str> {
        match self {
            Self::Comms { summary, .. } | Self::Unknown { summary, .. } => summary.as_deref(),
            Self::ExternalEvent { summary, body, .. } => summary.as_deref().or(body.as_deref()),
            Self::Mcp { detail, .. }
            | Self::BackgroundJob { detail, .. }
            | Self::Auth { detail, .. }
            | Self::RuntimeNotice { detail, .. } => detail.as_deref(),
            Self::ToolConfig { .. } | Self::ToolProcessInterrupted { .. } => None,
            Self::ForkBoundary(notice) => Some(notice.summary.as_str()),
        }
    }

    pub fn model_projection_text(&self) -> String {
        match self {
            Self::Comms {
                kind,
                peer,
                sender_taint,
                request_id,
                intent,
                status,
                summary,
                payload,
                content,
                delivery_id,
                in_reply_to,
                ..
            } => {
                let peer_id = peer.as_ref().map(|peer| peer.id);
                let peer_id_label = peer_id.map(|peer_id| peer_id.as_str());
                let peer_label = peer
                    .as_ref()
                    .and_then(|peer| peer.display_name.as_deref())
                    .or(peer_id_label.as_deref())
                    .unwrap_or("peer");
                let mut body_lines = Vec::new();
                for block in content {
                    let text = block.text_projection();
                    if !text.trim().is_empty() {
                        body_lines.push(text.into_owned());
                    }
                }
                let body = body_lines.join("\n");
                // The carrier is the typed `CommsNoticeKind`, matched
                // exhaustively. The peer identity is the canonical typed
                // `PeerId`, so the correlated-request projection no longer
                // re-parses a string and branches on Ok/Err; the only
                // remaining fallback is the structural "no peer identity
                // present" case.
                let mut lines = match kind {
                    CommsNoticeKind::Request => {
                        let params = payload.as_ref().unwrap_or(&Value::Null);
                        match peer_id {
                            Some(peer_id) => {
                                let mut lines =
                                    vec![crate::interaction::format_peer_request_projection(
                                        peer_id,
                                        Some(peer_label),
                                        request_id.as_deref().unwrap_or_default(),
                                        intent.as_deref().unwrap_or("request"),
                                        params,
                                    )];
                                if !body.trim().is_empty() {
                                    lines.push(body);
                                }
                                lines
                            }
                            None => {
                                vec![format!("Peer request from {peer_label}\n{body}")]
                            }
                        }
                    }
                    CommsNoticeKind::ResponseProgress => vec![format!(
                        "Peer response progress from {peer_label}\nRequest ID: {}",
                        request_id.as_deref().unwrap_or_default()
                    )],
                    CommsNoticeKind::ResponseTerminal => {
                        let mut text = format!(
                            "Peer terminal response from {peer_label}\nRequest ID: {}",
                            request_id.as_deref().unwrap_or_default()
                        );
                        if let Some(status) = status.as_deref() {
                            text.push_str(&format!("\nStatus: {status}"));
                        }
                        if let Some(payload) = payload {
                            text.push_str(&format!("\nResult: {}", format_notice_payload(payload)));
                        }
                        vec![text]
                    }
                    CommsNoticeKind::Lifecycle => {
                        let notice = crate::interaction::format_peer_lifecycle_projection(
                            peer_id,
                            peer.as_ref().and_then(|peer| peer.display_name.as_deref()),
                            intent.as_deref().unwrap_or("lifecycle"),
                            payload.as_ref().unwrap_or(&Value::Null),
                        );
                        // The admitted content is normally this same rendered
                        // notice; only distinct content is appended.
                        let distinct_body = !body.trim().is_empty() && body.trim() != notice.trim();
                        let mut lines = vec![notice];
                        if distinct_body {
                            lines.push(body);
                        }
                        lines
                    }
                    CommsNoticeKind::Message | CommsNoticeKind::Other(_) => {
                        // A peer message without content blocks is admitted
                        // as this same projection: its content already
                        // begins with this peer's header line. Only content
                        // that does not begin with it gets the header, so
                        // the model reads the line once. A header line the
                        // sender wrote for another peer is not this line,
                        // and the host's own header still stands before it.
                        let header =
                            crate::interaction::format_peer_message_projection(peer_label, "");
                        if body.starts_with(header.as_str()) {
                            vec![body]
                        } else {
                            vec![crate::interaction::format_peer_message_projection(
                                peer_label, &body,
                            )]
                        }
                    }
                };
                let appends_extras = !matches!(
                    kind,
                    CommsNoticeKind::Request
                        | CommsNoticeKind::ResponseTerminal
                        | CommsNoticeKind::Lifecycle
                );
                if appends_extras {
                    if let Some(request_id) = request_id {
                        lines.push(format!("Request ID: {request_id}"));
                    }
                    if let Some(intent) = intent {
                        lines.push(format!("Intent: {intent}"));
                    }
                    if let Some(status) = status {
                        lines.push(format!("Status: {status}"));
                    }
                    if let Some(summary) = summary {
                        lines.push(summary.clone());
                    }
                }
                if let Some(payload) = payload
                    && appends_extras
                {
                    lines.push(format!("Payload: {}", format_notice_payload(payload)));
                }
                // The id `reply_to_peer` takes as `reply_to` for this
                // delivery, before the taint marker so that stays last.
                if let Some(delivery_id) = delivery_id {
                    lines.push(format!("Delivery ID: {delivery_id}"));
                }
                // The delivery the sender says this message answers. Only a
                // label: the sender declares it, so the model reads it as the
                // sender's claim.
                if let Some(in_reply_to) = in_reply_to {
                    lines.push(format!("In reply to: {in_reply_to}"));
                }
                // Model-visible marker for DECLARED-tainted content only.
                // `Clean` and `None` (no declaration) deliberately render
                // identically: the typed `sender_taint` field is the carrier
                // of the three-way distinction, and the projection flags only
                // the state the model must treat with caution.
                if matches!(
                    sender_taint,
                    Some(crate::comms::SenderContentTaint::Tainted)
                ) {
                    lines.push(crate::interaction::SENDER_TAINT_MARKER.to_string());
                }
                lines.join("\n")
            }
            Self::ExternalEvent {
                source,
                event_type,
                body,
                payload,
                content,
                ..
            } => {
                let mut lines = vec![crate::interaction::format_external_event_projection(
                    source,
                    body.as_deref().or(Some(event_type.as_str())),
                )];
                for block in content {
                    let text = block.text_projection();
                    if !text.trim().is_empty() {
                        lines.push(text.into_owned());
                    }
                }
                if let Some(payload) = payload {
                    lines.push(format!("Payload: {}", format_notice_payload(payload)));
                }
                lines.join("\n")
            }
            Self::RuntimeNotice {
                detail, content, ..
            } => {
                // The text-only projection: the detail, then the text of each
                // typed content block in order. Providers instead send the
                // lead text and lower the content itself, in order, after it
                // (see `SystemNoticeMessage::model_projection_lead_text`).
                let mut lines: Vec<String> = detail.iter().cloned().collect();
                for block in content {
                    let text = block.text_projection();
                    if !text.trim().is_empty() {
                        lines.push(text.into_owned());
                    }
                }
                lines.join("\n")
            }
            Self::ToolConfig { payload } => match payload.status_info() {
                // The deferred-catalog notice body names each change. Its
                // counters cannot tell a tool the boundary made visible from
                // one that left the catalog, so the model text omits them.
                crate::event::ToolConfigChangeStatus::DeferredCatalogDelta { .. } => {
                    "Tool configuration changed: deferred catalog updated".to_string()
                }
                _ => format!("Tool configuration changed: {}", payload.status_text()),
            },
            Self::ToolProcessInterrupted {
                tool_call_id,
                spawner,
                cessation,
                disposition,
                ..
            } => {
                use crate::tool_process::InterruptedToolRunDisposition;
                let call = tool_call_id
                    .as_deref()
                    .map(|id| format!(" (tool call {id})"))
                    .unwrap_or_default();
                let spawner = spawner.description();
                let cessation = cessation.description();
                match disposition {
                    InterruptedToolRunDisposition::InputsSettled { inputs, unrestored } => {
                        let absorbed = inputs.saturating_sub(1);
                        let request = if absorbed == 0 {
                            "The interrupted request was".to_owned()
                        } else {
                            format!(
                                "The interrupted request, and {absorbed} message(s) delivered to \
                                 it while it was running, were"
                            )
                        };
                        let unrestored = if unrestored.is_empty() {
                            String::new()
                        } else {
                            let kinds: Vec<&str> =
                                unrestored.iter().map(|kind| kind.description()).collect();
                            format!(
                                " Not shown above (not user requests, or too large): {}.",
                                kinds.join(", ")
                            )
                        };
                        format!(
                            "A previous run was interrupted when the host stopped abruptly. Its \
                             {spawner}{call} {cessation}. {request} not re-run automatically; \
                             effects may be partial or complete. Verify the current state before \
                             repeating the action.{unrestored}"
                        )
                    }
                    InterruptedToolRunDisposition::RunCompleted => format!(
                        "The {spawner}{call} of an earlier run {cessation}. That run has ended. \
                         Verify the process's effects before relying on them."
                    ),
                    InterruptedToolRunDisposition::Unknown => format!(
                        "The {spawner}{call} of an earlier run {cessation}. \
                         Verify the current state before repeating the action."
                    ),
                }
            }
            _ => self.summary().unwrap_or_default().to_string(),
        }
    }

    /// Whether this block's typed content is lowered after the notice text in
    /// its own order, each block once: a runtime notice's content, and the
    /// blocks of a comms response, whose text names the request and its
    /// result but not its body. Otherwise the content's text is part of the
    /// notice text and only its media follows it.
    #[must_use]
    pub fn content_follows_notice_text(&self) -> bool {
        match self {
            Self::RuntimeNotice { .. } => true,
            Self::Comms { kind, .. } => matches!(
                kind,
                CommsNoticeKind::ResponseProgress | CommsNoticeKind::ResponseTerminal
            ),
            _ => false,
        }
    }

    /// This block's text before typed content that lowers in its own order
    /// after the notice text: a runtime notice's detail alone (its content
    /// follows, block by block); every other block's whole projection.
    fn model_projection_lead_text(&self) -> String {
        match self {
            Self::RuntimeNotice { detail, .. } => detail.clone().unwrap_or_default(),
            _ => self.model_projection_text(),
        }
    }
}

fn format_notice_payload(payload: &Value) -> String {
    serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string())
}

/// Exact runtime application provenance for one canonical notice.
///
/// Input and ordinal identify the logical append; session and run identify
/// its application attempt. This record grants no execution or commit authority.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeAppendOrigin {
    pub session_id: SessionId,
    pub run_id: crate::lifecycle::RunId,
    pub input_id: crate::lifecycle::InputId,
    /// Zero-based position in the input's complete projected append list.
    pub append_ordinal: u64,
}

/// A typed system notice to append to the transcript without a turn,
/// preceded by the user requests it accounts for.
///
/// Appending is idempotent as a whole: when an equal notice (same kind and
/// typed blocks) is already in the transcript, nothing is appended, so the
/// requests are never duplicated either.
#[derive(Debug, Clone, PartialEq)]
pub struct SystemNoticeRecord {
    /// User requests to append before the notice, in order (for example the
    /// requests of an interrupted run that was not re-run and never
    /// committed).
    pub requests: Vec<UserMessage>,
    pub notice: SystemNoticeMessage,
}

impl From<SystemNoticeMessage> for SystemNoticeRecord {
    fn from(notice: SystemNoticeMessage) -> Self {
        Self {
            requests: Vec::new(),
            notice,
        }
    }
}

/// System notice message stored in the canonical transcript.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SystemNoticeMessage {
    pub kind: SystemNoticeKind,
    /// Runtime-owned provenance, absent for legacy and direct notices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_origin: Option<RuntimeAppendOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<SystemNoticeBlock>,
    #[cfg_attr(
        feature = "schema",
        schemars(with = "String", transform = omit_dynamic_timestamp_default)
    )]
    #[serde(default = "message_timestamp_now")]
    pub created_at: MessageTimestamp,
}

#[cfg(feature = "schema")]
fn omit_dynamic_timestamp_default(schema: &mut schemars::Schema) {
    // The runtime fills an omitted timestamp with now, not a fixed schema value.
    schema.remove("default");
}

impl SystemNoticeMessage {
    pub fn new(kind: SystemNoticeKind, body: impl Into<String>) -> Self {
        let body = body.into();
        Self {
            kind,
            runtime_origin: None,
            body: if body.is_empty() { None } else { Some(body) },
            blocks: Vec::new(),
            created_at: message_timestamp_now(),
        }
    }

    pub fn with_blocks(
        kind: SystemNoticeKind,
        body: Option<String>,
        blocks: Vec<SystemNoticeBlock>,
    ) -> Self {
        Self {
            kind,
            runtime_origin: None,
            body,
            blocks,
            created_at: message_timestamp_now(),
        }
    }

    pub fn with_block(
        kind: SystemNoticeKind,
        body: Option<String>,
        block: SystemNoticeBlock,
    ) -> Self {
        Self::with_blocks(kind, body, vec![block])
    }

    /// Whether nested model-facing notice content contains an image.
    #[must_use]
    pub fn has_images(&self) -> bool {
        self.blocks.iter().any(|block| match block {
            SystemNoticeBlock::Comms { content, .. }
            | SystemNoticeBlock::ExternalEvent { content, .. }
            | SystemNoticeBlock::RuntimeNotice { content, .. } => has_images(content),
            _ => false,
        })
    }

    /// Whether this exact notice is an ephemeral refresh projection.
    ///
    /// `McpPending` blocks that report a settled lifecycle fact are durable
    /// facts despite sharing the pending kind, so kind alone is not sufficient
    /// authority for mechanical transcript removal.
    #[must_use]
    pub fn is_synthetic_refresh_projection(&self) -> bool {
        match self.kind {
            SystemNoticeKind::McpPending => self.blocks.iter().all(|block| {
                matches!(block, SystemNoticeBlock::Mcp { .. })
                    && block.lifecycle_settled() == Some(false)
            }),
            // A persisted completion record is durable history; only
            // non-persisted background-job notices are refresh projections.
            SystemNoticeKind::BackgroundJob => self.blocks.iter().all(|block| {
                !matches!(
                    block,
                    SystemNoticeBlock::BackgroundJob {
                        persisted: true,
                        ..
                    }
                )
            }),
            SystemNoticeKind::AuthReauthRequired => true,
            _ => false,
        }
    }

    /// Build the durable completion record of a detached job: a
    /// `BackgroundJob` notice whose block is `persisted`, the record
    /// [`Self::persisted_background_job_id`] recognizes. The outcome `detail`
    /// is stored once, in the block; the body is the header that names the
    /// job, and the model sees the header followed by the detail.
    #[must_use]
    pub fn persisted_background_job(
        display_name: &str,
        job_id: &str,
        status: crate::event::BackgroundJobTerminalStatus,
        detail: String,
    ) -> Self {
        Self::with_blocks(
            SystemNoticeKind::BackgroundJob,
            Some(format!(
                "Background {display_name} job {job_id} finished ({}):",
                status.as_str()
            )),
            vec![SystemNoticeBlock::BackgroundJob {
                job_id: job_id.to_string(),
                display_name: Some(display_name.to_string()),
                status,
                detail: Some(detail),
                persisted: true,
            }],
        )
    }

    /// Record an earlier run's recovered processes and the disposition of
    /// its inputs. Recovery may occur in the same host process.
    pub fn tool_process_interrupted(blocks: Vec<SystemNoticeBlock>) -> Self {
        Self::with_blocks(
            SystemNoticeKind::ToolProcessRecovery,
            Some("Recovery settled tool processes of an earlier run.".to_string()),
            blocks,
        )
    }

    /// The fork notice a fork child is given once, before its first input
    /// ([`crate::fork_notice`]). It renders as an ordinary system notice.
    pub fn fork_boundary(notice: crate::fork_notice::ForkBoundaryNotice) -> Self {
        Self::with_block(
            SystemNoticeKind::Generic,
            None,
            SystemNoticeBlock::ForkBoundary(Box::new(notice)),
        )
    }

    /// The durable completion record of a detached job, if this is one:
    /// a `BackgroundJob` notice whose block is `persisted`.
    #[must_use]
    pub fn persisted_background_job_id(&self) -> Option<&str> {
        if self.kind != SystemNoticeKind::BackgroundJob {
            return None;
        }
        self.blocks.iter().find_map(|block| match block {
            SystemNoticeBlock::BackgroundJob {
                job_id,
                persisted: true,
                ..
            } => Some(job_id.as_str()),
            _ => None,
        })
    }

    /// Internal model-facing projection for typed runtime facts.
    ///
    /// This is used only while assembling provider-visible prompt/context text.
    /// The projection is not the transcript contract and must not be persisted
    /// as user-authored content.
    pub fn model_projection_text(&self) -> String {
        self.joined_projection(SystemNoticeBlock::model_projection_text)
    }

    /// The notice text a provider sends before the typed content it lowers
    /// in order: the body and each block's projection, where a runtime
    /// notice contributes only its detail. That notice's content follows,
    /// block by block in its own order, each lowered once through the
    /// provider's own content lowering. Text-only consumers use
    /// [`Self::model_projection_text`], which carries the content's text in
    /// place.
    pub fn model_projection_lead_text(&self) -> String {
        self.joined_projection(SystemNoticeBlock::model_projection_lead_text)
    }

    fn joined_projection(&self, project: impl Fn(&SystemNoticeBlock) -> String) -> String {
        let mut parts = Vec::new();
        let body = self.body.as_deref().filter(|body| !body.trim().is_empty());
        if let Some(body) = body {
            parts.push(body.to_string());
        }
        for block in &self.blocks {
            // A refresh notice of a background job states its whole text in
            // its body, the outcome detail included; its block carries the
            // same detail typed, not more text. The block's text is left
            // out exactly when the body already holds it. A persisted
            // completion record keeps its result in the block alone, after
            // a body that is the header, and a refresh block whose detail
            // the body does not hold is read as before.
            if let (
                Some(body),
                SystemNoticeBlock::BackgroundJob {
                    persisted: false,
                    detail: Some(detail),
                    ..
                },
            ) = (body, block)
                && !detail.trim().is_empty()
                && body.contains(detail.as_str())
            {
                continue;
            }
            // A boundary's tool-scope notice states the change in its body,
            // status text included; its block carries the same change typed,
            // not more text. The block's text is left out exactly when the
            // body already holds the block's status text, so the model is
            // told once. A deferred catalog notice, whose body names each
            // change and holds no status text, keeps its block's line.
            if let (Some(body), SystemNoticeBlock::ToolConfig { payload }) = (body, block) {
                let status = payload.status_text();
                if !status.trim().is_empty() && body.contains(status.as_str()) {
                    continue;
                }
            }
            let projection = project(block);
            if !projection.trim().is_empty() {
                parts.push(projection);
            }
        }
        parts.join("\n")
    }
}

/// Typed transcript role for a user-channel message.
///
/// This is the canonical replacement for `[Context compacted]` string-prefix
/// folklore in the transcript-continuity save-guard. A user message produced as
/// a runtime compaction boundary carries [`TranscriptUserRole::CompactionSummary`];
/// everything else stays [`TranscriptUserRole::Conversational`]. The producer of
/// the compaction summary sets this typed marker; the save-guard reads the typed
/// field instead of classifying the rendered message body by content.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptUserRole {
    /// Ordinary conversational user input.
    #[default]
    Conversational,
    /// A runtime-produced compaction summary that opens a rebuilt transcript.
    CompactionSummary,
    /// Host-attached ambient context delivered alongside (not inside) the
    /// user's message. Excluded from semantic-memory indexing, and it never
    /// satisfies the transcript-continuity save-guard
    /// ([`Self::is_compaction_summary`] stays `CompactionSummary`-only).
    InjectedContext,
}

impl TranscriptUserRole {
    /// Whether this is the default (`Conversational`) role. Used by
    /// `skip_serializing_if` so ordinary user messages serialize without the
    /// field.
    #[must_use]
    pub fn is_conversational(&self) -> bool {
        matches!(self, Self::Conversational)
    }

    /// Whether this user message is a runtime compaction summary.
    #[must_use]
    pub fn is_compaction_summary(&self) -> bool {
        matches!(self, Self::CompactionSummary)
    }

    /// Whether this user message is host-attached injected context.
    #[must_use]
    pub fn is_injected_context(&self) -> bool {
        matches!(self, Self::InjectedContext)
    }
}

/// User message content
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct UserMessage {
    #[serde(with = "content_blocks_serde")]
    pub content: Vec<ContentBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_metadata: Option<RenderMetadata>,
    #[serde(default, skip_serializing_if = "TranscriptMessageIdentity::is_empty")]
    pub identity: TranscriptMessageIdentity,
    /// Typed transcript role. Defaults to [`TranscriptUserRole::Conversational`];
    /// runtime compaction marks the summary boundary message as
    /// [`TranscriptUserRole::CompactionSummary`].
    #[serde(default, skip_serializing_if = "TranscriptUserRole::is_conversational")]
    pub transcript_role: TranscriptUserRole,
    #[serde(default = "message_timestamp_now")]
    pub created_at: MessageTimestamp,
}

impl UserMessage {
    /// Create a text-only user message.
    pub fn text(content: impl Into<String>) -> Self {
        Self::text_with_render_metadata(content, None)
    }

    /// Create a text-only user message with optional render metadata.
    pub fn text_with_render_metadata(
        content: impl Into<String>,
        render_metadata: Option<RenderMetadata>,
    ) -> Self {
        Self {
            content: ContentBlock::text_vec(content.into()),
            render_metadata,
            identity: TranscriptMessageIdentity::default(),
            transcript_role: TranscriptUserRole::Conversational,
            created_at: message_timestamp_now(),
        }
    }

    /// Create a runtime compaction-summary boundary message.
    ///
    /// The returned message carries [`TranscriptUserRole::CompactionSummary`] so
    /// the transcript-continuity save-guard recognizes the rebuilt-transcript
    /// boundary from a typed field rather than a rendered string prefix.
    pub fn compaction_summary(content: impl Into<String>) -> Self {
        Self {
            content: ContentBlock::text_vec(content.into()),
            render_metadata: None,
            identity: TranscriptMessageIdentity::default(),
            transcript_role: TranscriptUserRole::CompactionSummary,
            created_at: message_timestamp_now(),
        }
    }

    /// Create a text-only host-attached injected-context message.
    ///
    /// The returned message carries [`TranscriptUserRole::InjectedContext`] so
    /// consumers (semantic-memory indexing, wire projections) read the typed
    /// fact instead of classifying the rendered content.
    pub fn injected_context(content: impl Into<String>) -> Self {
        Self {
            content: ContentBlock::text_vec(content.into()),
            render_metadata: None,
            identity: TranscriptMessageIdentity::default(),
            transcript_role: TranscriptUserRole::InjectedContext,
            created_at: message_timestamp_now(),
        }
    }

    /// Create a multimodal host-attached injected-context message.
    ///
    /// Block-bearing sibling of [`UserMessage::injected_context`].
    pub fn injected_context_with_blocks(content: Vec<ContentBlock>) -> Self {
        Self {
            content,
            render_metadata: None,
            identity: TranscriptMessageIdentity::default(),
            transcript_role: TranscriptUserRole::InjectedContext,
            created_at: message_timestamp_now(),
        }
    }

    /// Create a multimodal user message.
    pub fn with_blocks(content: Vec<ContentBlock>) -> Self {
        Self::with_blocks_and_render_metadata(content, None)
    }

    /// Create a multimodal user message with optional render metadata.
    pub fn with_blocks_and_render_metadata(
        content: Vec<ContentBlock>,
        render_metadata: Option<RenderMetadata>,
    ) -> Self {
        Self {
            content,
            render_metadata,
            identity: TranscriptMessageIdentity::default(),
            transcript_role: TranscriptUserRole::Conversational,
            created_at: message_timestamp_now(),
        }
    }

    /// Get concatenated text content (text projection for all blocks).
    pub fn text_content(&self) -> String {
        text_content(&self.content)
    }

    /// Check whether any content blocks are images.
    pub fn has_images(&self) -> bool {
        has_images(&self.content)
    }

    /// Check whether any content blocks are video.
    pub fn has_video(&self) -> bool {
        has_video(&self.content)
    }

    /// Check whether any content blocks are non-text.
    pub fn has_non_text_content(&self) -> bool {
        has_non_text_content(&self.content)
    }
}

/// Assistant message with ordered blocks - no billing metadata.
///
/// The canonical transcript representation for assistant output: an ordered
/// sequence of typed [`AssistantBlock`]s plus any observed stop reason.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BlockAssistantMessage {
    /// Ordered sequence of content blocks
    pub blocks: Vec<AssistantBlock>,
    /// How the provider turn ended, when that boundary was observed. A
    /// canonical transcript snapshot may have content without stop evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    #[serde(default, skip_serializing_if = "TranscriptMessageIdentity::is_empty")]
    pub identity: TranscriptMessageIdentity,
    /// Session-scoped occurrence id of this assistant message, identical to
    /// the `assistant_message_id` on every live event the message streamed.
    /// Absent on messages committed before 0.8.45, on rows the realtime
    /// transcript materializer commits, and on rows a transcript rewrite or
    /// fork edit replaced; it is never backfilled or derived from content. A
    /// revision restore keeps the ids of the rows it restores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_message_id: Option<AssistantMessageId>,
    /// When this assistant message was committed to the transcript.
    #[serde(default = "message_timestamp_now")]
    pub created_at: MessageTimestamp,
}

// Usage is NOT part of BlockAssistantMessage.
// It's billing metadata returned separately from LLM calls.
// See LlmResponse in meerkat-client.

impl BlockAssistantMessage {
    pub fn new(blocks: Vec<AssistantBlock>, stop_reason: StopReason) -> Self {
        Self {
            blocks,
            stop_reason: Some(stop_reason),
            identity: TranscriptMessageIdentity::default(),
            assistant_message_id: None,
            created_at: message_timestamp_now(),
        }
    }

    /// Commit observed content without manufacturing provider terminality.
    pub fn snapshot(blocks: Vec<AssistantBlock>) -> Self {
        Self {
            blocks,
            stop_reason: None,
            identity: TranscriptMessageIdentity::default(),
            assistant_message_id: None,
            created_at: message_timestamp_now(),
        }
    }

    /// Stamp the core-minted occurrence id this message streamed under.
    pub(crate) fn with_assistant_message_id(mut self, id: AssistantMessageId) -> Self {
        self.assistant_message_id = Some(id);
        self
    }

    /// Iterate over tool calls without allocation.
    pub fn tool_calls(&self) -> ToolCallIter<'_> {
        ToolCallIter {
            inner: self.blocks.iter(),
        }
    }

    /// Check if any tool calls are present.
    pub fn has_tool_calls(&self) -> bool {
        self.blocks
            .iter()
            .any(|b| matches!(b, AssistantBlock::ToolUse { .. }))
    }

    pub fn has_visible_or_actionable_output(&self) -> bool {
        assistant_blocks_have_visible_or_actionable_output(&self.blocks)
    }

    /// Get tool use block by ID.
    pub fn get_tool_use(&self, id: &str) -> Option<ToolCallView<'_>> {
        self.tool_calls().find(|tc| tc.id == id)
    }

    /// Iterate over visible text blocks without allocation.
    ///
    /// Includes both `Text` (display lane) and `Transcript` (spoken lane)
    /// since both project to the same human-readable text stream. Lane
    /// provenance is preserved structurally on `AssistantBlock` itself; this
    /// helper is for callers that just want the rendered text.
    pub fn text_blocks(&self) -> impl Iterator<Item = &str> {
        self.blocks.iter().filter_map(|b| match b {
            AssistantBlock::Text { text, .. } | AssistantBlock::Transcript { text, .. } => {
                Some(text.as_str())
            }
            _ => None,
        })
    }
}

/// Display implementation for text content - zero intermediate allocations.
///
/// Renders both `Text` (display) and `Transcript` (spoken) blocks since both
/// project to the same human-readable text stream. Lane provenance lives on
/// the `AssistantBlock` enum itself for callers that need it.
impl fmt::Display for BlockAssistantMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for block in &self.blocks {
            match block {
                AssistantBlock::Text { text, .. } | AssistantBlock::Transcript { text, .. } => {
                    f.write_str(text)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// A tool call requested by the model
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ToolCall {
    /// Unique ID for this tool use (from the model)
    pub id: String,
    /// Name of the tool to invoke
    pub name: String,
    /// Arguments as JSON
    pub args: Value,
}

impl ToolCall {
    /// Create a new tool call
    pub fn new(id: String, name: String, args: Value) -> Self {
        Self { id, name, args }
    }

    /// Return the typed model-facing tool name for internal policy and routing.
    pub fn tool_name(&self) -> ToolName {
        ToolName::new(self.name.clone())
    }
}

/// Result of executing a tool
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ToolResult {
    /// Matches the tool_call.id
    pub tool_use_id: String,
    /// Content returned by the tool (text or multimodal blocks).
    ///
    /// Backwards-compatible serde: deserializes from plain string or array,
    /// serializes text-only content as string.
    #[serde(with = "content_blocks_serde")]
    pub content: Vec<ContentBlock>,
    /// Whether this is an error result
    #[serde(default)]
    pub is_error: bool,
    /// Admission settlement diagnostics. These do not change the tool result
    /// or authorize retry of a tool whose body already ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settlement_failures: Vec<crate::ops::ToolDispatchSettlementFailure>,
    /// Protocol-owned host data persisted with this result, never model input.
    ///
    /// Keys name extension protocols; their owning integration defines and
    /// validates each opaque value. Core does not interpret these values for
    /// admission, identity, policy or tool execution. Model-boundary projection
    /// removes this map while retaining the ordinary content above.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub host_metadata: std::collections::BTreeMap<String, Value>,
}

impl ToolResult {
    /// Create a text-only tool result.
    pub fn new(tool_use_id: String, content: String, is_error: bool) -> Self {
        Self {
            tool_use_id,
            content: ContentBlock::text_vec(content),
            is_error,
            settlement_failures: Vec::new(),
            host_metadata: Default::default(),
        }
    }

    /// Create a tool result from a ToolCall with text content.
    pub fn from_tool_call(tool_call: &ToolCall, content: String, is_error: bool) -> Self {
        Self {
            tool_use_id: tool_call.id.clone(),
            content: ContentBlock::text_vec(content),
            is_error,
            settlement_failures: Vec::new(),
            host_metadata: Default::default(),
        }
    }

    /// Create a tool result with multimodal content blocks.
    pub fn with_blocks(tool_use_id: String, content: Vec<ContentBlock>, is_error: bool) -> Self {
        Self {
            tool_use_id,
            content,
            is_error,
            settlement_failures: Vec::new(),
            host_metadata: Default::default(),
        }
    }

    /// Get concatenated text content (text projection for all blocks).
    pub fn text_content(&self) -> String {
        text_content(&self.content)
    }

    /// Check whether any content blocks are images.
    pub fn has_images(&self) -> bool {
        has_images(&self.content)
    }

    /// Check whether any content blocks are video.
    pub fn has_video(&self) -> bool {
        has_video(&self.content)
    }

    /// Set text content, replacing all blocks with a single text block.
    pub fn set_text_content(&mut self, text: String) {
        self.content = ContentBlock::text_vec(text);
    }
}

/// Why the model stopped generating
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// Model finished naturally
    #[default]
    EndTurn,
    /// Model wants to call tools
    ToolUse,
    /// Hit max output tokens
    MaxTokens,
    /// Hit a stop sequence
    StopSequence,
    /// Blocked by content filter
    ContentFilter,
    /// Request was cancelled
    Cancelled,
    /// The model declined the response (Anthropic `refusal`). The agent loop
    /// commits nothing of a refused turn and never runs its tool calls.
    Refusal,
    /// The provider paused a long-running server-tool turn (Anthropic
    /// `pause_turn`). The turn is committed as it stands; sending it back
    /// lets the model continue.
    PauseTurn,
    /// Generation stopped because the model's context window filled
    /// (Anthropic `model_context_window_exceeded`). The agent loop commits
    /// nothing of the turn and fails the run as context exceeded.
    ContextWindowExceeded,
}

/// The refusing stop a content-filtered run ended on: the closed pair of
/// [`StopReason`]s that fail a run as
/// [`AgentError::ContentFiltered`](crate::error::AgentError::ContentFiltered).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentFilteredStop {
    /// The model declined the response ([`StopReason::Refusal`]).
    Refusal,
    /// A provider content filter blocked it ([`StopReason::ContentFilter`]).
    ContentFilter,
}

impl ContentFilteredStop {
    /// The refusing stop `stop_reason` names, `None` for every other stop.
    pub fn from_stop_reason(stop_reason: StopReason) -> Option<Self> {
        match stop_reason {
            StopReason::Refusal => Some(Self::Refusal),
            StopReason::ContentFilter => Some(Self::ContentFilter),
            StopReason::EndTurn
            | StopReason::ToolUse
            | StopReason::MaxTokens
            | StopReason::StopSequence
            | StopReason::Cancelled
            | StopReason::PauseTurn
            | StopReason::ContextWindowExceeded => None,
        }
    }

    /// The stop reason this refusing stop is.
    pub fn stop_reason(self) -> StopReason {
        match self {
            Self::Refusal => StopReason::Refusal,
            Self::ContentFilter => StopReason::ContentFilter,
        }
    }
}

/// Security mode for tool execution (e.g. shell)
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SecurityMode {
    /// No restrictions. (Default)
    #[default]
    Unrestricted,
    /// Only allow commands matching specified patterns.
    AllowList,
    /// Block commands matching specified patterns.
    DenyList,
}

/// Token usage statistics.
///
/// # The same field names carry two different denominators
///
/// This shape is reused for two semantically different accounts, and
/// `input_tokens` does not mean the same thing in both:
///
/// - **Per-call** ([`TurnUsage`], carried by `turn_completed.usage`): raw
///   provider counters for exactly one provider request. For Anthropic
///   `input_tokens` is the *uncached* input only, with cache-write and
///   cache-read input reported separately in `cache_creation_tokens` and
///   `cache_read_tokens`. The normalized presented-input total for that one
///   call is [`TurnUsage::presented_tokens`].
/// - **Cumulative** ([`CumulativeUsage`], carried by `run_completed.usage`): a
///   running total over every provider call recorded on the *session*, not on
///   one run. Its `input_tokens` is the saturating sum of each call's
///   *presented* tokens (see [`CumulativeUsage::add_turn`]). Its cache detail
///   fields and `reasoning_tokens` are provider-normalized sums: every
///   provider's cache-read and cache-write counts are disjoint parts of that
///   call's presented input, and reasoning is a subset of output, so on a
///   cumulative value `cache_read_tokens + cache_creation_tokens <=
///   input_tokens` and `reasoning_tokens <= output_tokens` on every provider.
///   A field stays `None` until some call reports it.
///
/// # What consumers must not sum
///
/// - Never sum `run_completed.usage` with per-call usage, and never sum
///   `run_completed.usage` across runs: each value is already the whole
///   session's total to date, so adding two of them double-counts everything
///   before the later one. Take the latest value.
/// - Never sum per-call `input_tokens` and expect it to match
///   `run_completed.usage.input_tokens`. On a cache-heavy Anthropic session the
///   two use different denominators and will not agree. Sum
///   `turn_completed.usage.accounting.presented_tokens` (that is,
///   [`TurnUsage::presented_tokens`]) instead, which is exactly what
///   [`CumulativeUsage::add_turn`] does.
/// - Do not expect the per-call rows to reconcile with the cumulative account
///   unconditionally. An agent-loop call publishes a `turn_completed` row
///   when its turn completes and every extraction request a `request_usage`
///   row on the extraction outcome event, but the compaction summary call and
///   a call whose turn fails after the provider answered are charged to the
///   cumulative account without a row. That includes a call whose assistant
///   row was already committed when a later hook failed the run, so a
///   committed row does not imply a `turn_completed`.
///
/// The worked example lives in `docs/reference/usage-accounting.mdx`. Its
/// numbers are pinned against the agent loop by
/// `turn_rows_cover_every_call_while_the_run_total_is_session_cumulative`
/// (`crates/meerkat-core/src/agent/usage_accounting_tests.rs`) and against this type's
/// arithmetic by `cumulative_usage_matches_documented_aggregation_example`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    /// Reasoning (thinking) tokens the provider reported as a subset of
    /// `output_tokens`. `None` when the provider does not report a separate
    /// reasoning count (Anthropic folds thinking into `output_tokens`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// Provider-authored normalized input accounting for one model turn.
    ///
    /// Cumulative usage intentionally leaves this `None`: an aggregate may
    /// span providers and models and therefore cannot truthfully carry one
    /// per-turn convention. Shared policy reads [`Usage::presented_tokens`]
    /// on turn usage and never interprets cache detail fields directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_accounting: Option<crate::ProviderTokenAccounting>,
}

impl Usage {
    /// Raw provider counters plus output. Shared provider policy must use a
    /// validated [`TurnUsage`] instead.
    ///
    /// On a per-call usage this is the raw (for Anthropic: uncached-only) input
    /// plus output, so it is not comparable with
    /// [`TurnUsage::normalized_total_tokens`]. On a cumulative usage the input
    /// component is already a presented-token sum, so the two agree.
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    /// Provider-normalized tokens presented to the model for this turn.
    pub fn presented_tokens(&self) -> Option<u64> {
        self.provider_accounting
            .as_ref()
            .map(|accounting| accounting.presented_tokens)
    }

    /// Accumulate already-normalized cumulative usage.
    ///
    /// Provider turn usage must first pass through [`TurnUsage`] and
    /// [`CumulativeUsage::add_turn`], which normalizes the cache and reasoning
    /// details into subsets of input and output. Two such cumulative values
    /// add field by field; a detail field stays `None` only when neither side
    /// reports it.
    pub fn add(&mut self, other: &Usage) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cache_creation_tokens =
            add_optional_counts(self.cache_creation_tokens, other.cache_creation_tokens);
        self.cache_read_tokens =
            add_optional_counts(self.cache_read_tokens, other.cache_read_tokens);
        self.reasoning_tokens = add_optional_counts(self.reasoning_tokens, other.reasoning_tokens);
        // Per-turn provider/model/convention evidence cannot be promoted to a
        // potentially cross-provider cumulative aggregate.
        self.provider_accounting = None;
    }

    /// True when every counter is zero; an absent detail counter and
    /// `Some(0)` both count as zero.
    pub fn is_zero(&self) -> bool {
        self.input_tokens == 0
            && self.output_tokens == 0
            && self.cache_creation_tokens.unwrap_or(0) == 0
            && self.cache_read_tokens.unwrap_or(0) == 0
            && self.reasoning_tokens.unwrap_or(0) == 0
    }

    /// Usage accrued between an `earlier` snapshot of the same cumulative
    /// account and this one.
    ///
    /// Returns `None` when any counter went backwards, which means the two
    /// values are not snapshots of one monotone account. A detail field
    /// absent from `earlier` counts as zero there.
    pub fn cumulative_delta_since(&self, earlier: &Usage) -> Option<Usage> {
        /// `Err(())` when the counter went backwards; `Ok(None)` when neither
        /// snapshot reports it.
        fn optional_delta(later: Option<u64>, earlier: Option<u64>) -> Result<Option<u64>, ()> {
            match (later, earlier) {
                (None, None) => Ok(None),
                (None, Some(_)) => Err(()),
                (Some(later), earlier) => {
                    later.checked_sub(earlier.unwrap_or(0)).map(Some).ok_or(())
                }
            }
        }
        Some(Usage {
            input_tokens: self.input_tokens.checked_sub(earlier.input_tokens)?,
            output_tokens: self.output_tokens.checked_sub(earlier.output_tokens)?,
            cache_creation_tokens: optional_delta(
                self.cache_creation_tokens,
                earlier.cache_creation_tokens,
            )
            .ok()?,
            cache_read_tokens: optional_delta(self.cache_read_tokens, earlier.cache_read_tokens)
                .ok()?,
            reasoning_tokens: optional_delta(self.reasoning_tokens, earlier.reasoning_tokens)
                .ok()?,
            provider_accounting: None,
        })
    }
}

/// Clamp cache reads and writes to disjoint subsets of `input`: reads to
/// `input`, then writes to what reads leave. Every provider reports them as
/// disjoint parts of the presented input, so a clamp only ever bites on
/// malformed or pre-0.8.22 summed counters.
fn clamp_cache_counts(
    cache_read: Option<u64>,
    cache_creation: Option<u64>,
    input: u64,
) -> (Option<u64>, Option<u64>) {
    let cache_read = cache_read.map(|count| count.min(input));
    let remaining = input.saturating_sub(cache_read.unwrap_or(0));
    (cache_read, cache_creation.map(|count| count.min(remaining)))
}

/// Sum two optional counters, treating a missing side as zero, and keep
/// `None` only when both sides are missing.
fn add_optional_counts(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (None, None) => None,
        (left, right) => Some(left.unwrap_or(0).saturating_add(right.unwrap_or(0))),
    }
}

/// Usage for one provider turn.
///
/// This is deliberately distinct from cumulative [`Usage`] on event
/// boundaries, while retaining the existing flat wire shape.
///
/// # Model and provider attribution
///
/// `accounting` is the single owner of per-call attribution: it carries the
/// [`crate::Provider`] and the model string of the request that produced these
/// counters, minted by the provider adapter from the lowered request rather than
/// from configuration intent. A consumer reading only the event stream can
/// therefore attribute one `turn_completed` row to a model without joining
/// against session metadata:
/// `turn_completed.usage.accounting.provider` /
/// `turn_completed.usage.accounting.model`.
///
/// There is deliberately no second copy of the model or provider beside
/// `accounting` on the event: attribution has one owner.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct TurnUsage {
    #[serde(flatten)]
    usage: Usage,
    accounting: crate::ProviderTokenAccounting,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("provider turn usage is missing normalized accounting evidence")]
pub struct TurnUsageAccountingMissing;

impl TurnUsage {
    pub fn new(mut usage: Usage, accounting: crate::ProviderTokenAccounting) -> Self {
        usage.provider_accounting = None;
        Self { usage, accounting }
    }

    pub fn try_from_usage(usage: Usage) -> Result<Self, TurnUsageAccountingMissing> {
        let accounting = usage
            .provider_accounting
            .clone()
            .ok_or(TurnUsageAccountingMissing)?;
        let mut usage = usage;
        usage.provider_accounting = None;
        Ok(Self { usage, accounting })
    }

    pub fn host_declared(
        provider: crate::Provider,
        model: impl Into<String>,
        usage: Usage,
    ) -> Self {
        let accounting =
            crate::ProviderTokenAccounting::host_declared(provider, model, usage.input_tokens);
        Self::new(usage, accounting)
    }

    pub fn into_inner(self) -> Usage {
        let mut usage = self.usage;
        usage.provider_accounting = Some(self.accounting);
        usage
    }

    pub fn as_usage(&self) -> &Usage {
        &self.usage
    }

    pub fn accounting(&self) -> &crate::ProviderTokenAccounting {
        &self.accounting
    }

    pub fn presented_tokens(&self) -> u64 {
        self.accounting.presented_tokens
    }

    pub fn normalized_total_tokens(&self) -> u64 {
        self.presented_tokens()
            .saturating_add(self.usage.output_tokens)
    }
}

impl std::ops::Deref for TurnUsage {
    type Target = Usage;

    fn deref(&self) -> &Self::Target {
        &self.usage
    }
}

/// Cumulative usage across committed turns. Cache detail counters and
/// reasoning are aggregated as provider-normalized subsets: see
/// [`CumulativeUsage::add_turn`].
///
/// This value is **already a total**, and the total is session-scoped: on the
/// event stream it is `Session::total_usage()`, which is persisted with the
/// session and restored on resume, so `run_completed.usage` on the second run of
/// a session already contains the first run's calls. Adding it to per-call
/// usage, or summing the values observed on two runs, double-counts. It also
/// intentionally carries no [`crate::ProviderTokenAccounting`], because one
/// session may span providers and models and so cannot truthfully claim a
/// single per-call convention; per-model attribution is read from the per-call
/// rows (`turn_completed.usage` and the extraction events' `request_usage`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct CumulativeUsage(Usage);

impl CumulativeUsage {
    /// Wrap a value that is already a cumulative, normalized total (for
    /// example a persisted `Session` total). Detail counters are kept but
    /// clamped so the invariant holds even for a malformed or pre-0.8.22
    /// input: cache reads to `input_tokens`, cache writes to what reads leave,
    /// reasoning to `output_tokens`.
    pub fn from_usage(mut usage: Usage) -> Self {
        let (cache_read, cache_creation) = clamp_cache_counts(
            usage.cache_read_tokens,
            usage.cache_creation_tokens,
            usage.input_tokens,
        );
        usage.cache_read_tokens = cache_read;
        usage.cache_creation_tokens = cache_creation;
        usage.reasoning_tokens = usage
            .reasoning_tokens
            .map(|count| count.min(usage.output_tokens));
        usage.provider_accounting = None;
        Self(usage)
    }

    /// Fold one committed provider call into the run total.
    ///
    /// The input component accumulates [`TurnUsage::presented_tokens`], the
    /// provider-normalized presented-input total, never the raw per-call
    /// `input_tokens`. The cache-read and cache-write counters accumulate the
    /// call's cache counters, clamped jointly to the call's presented tokens:
    /// reads to presented, then writes to what reads leave. Every provider
    /// convention reports them as disjoint parts of presented input
    /// (Anthropic as components of it, OpenAI, Gemini and OpenAI-compatible
    /// backends as details inside it), so the clamp only bites on malformed
    /// counters. Reasoning accumulates clamped to the call's output. This is the reference
    /// aggregation consumers should reproduce; see the worked example in
    /// `docs/reference/usage-accounting.mdx`.
    pub fn add_turn(&mut self, turn: &TurnUsage) {
        let presented = turn.presented_tokens();
        self.0.input_tokens = self.0.input_tokens.saturating_add(presented);
        self.0.output_tokens = self.0.output_tokens.saturating_add(turn.output_tokens);
        let (cache_read, cache_creation) = clamp_cache_counts(
            turn.cache_read_tokens,
            turn.cache_creation_tokens,
            presented,
        );
        self.0.cache_creation_tokens =
            add_optional_counts(self.0.cache_creation_tokens, cache_creation);
        self.0.cache_read_tokens = add_optional_counts(self.0.cache_read_tokens, cache_read);
        self.0.reasoning_tokens = add_optional_counts(
            self.0.reasoning_tokens,
            turn.reasoning_tokens
                .map(|count| count.min(turn.output_tokens)),
        );
        self.0.provider_accounting = None;
    }

    pub fn as_usage(&self) -> &Usage {
        &self.0
    }

    pub fn into_inner(self) -> Usage {
        self.0
    }
}

impl From<Usage> for CumulativeUsage {
    fn from(value: Usage) -> Self {
        Self::from_usage(value)
    }
}

impl From<CumulativeUsage> for Usage {
    fn from(value: CumulativeUsage) -> Self {
        value.into_inner()
    }
}

impl std::ops::Deref for CumulativeUsage {
    type Target = Usage;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Source kind for tool provenance tracking.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSourceKind {
    Builtin,
    Shell,
    Comms,
    Memory,
    Schedule,
    WorkGraph,
    Mob,
    Callback,
    Mcp,
    RustBundle,
}

/// Provenance metadata for a tool definition.
///
/// Tracks which subsystem materialized this tool and the specific source
/// instance (e.g., MCP server name, bundle name).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolProvenance {
    pub kind: ToolSourceKind,
    /// The source instance: an MCP server name, a bundle name, a host's
    /// callback surface. Visibility witnesses (an inherited tool ceiling, a
    /// filter) match a tool by `kind` and this id, so a host that rebuilds an
    /// agent must give one surface the same id in every build. An id minted
    /// per build makes every witness recorded against an earlier build miss
    /// the rebuilt tool.
    pub source_id: ToolSourceId,
    /// The installed artifact this tool's implementation came from, set only
    /// after its host verified the reference against the artifacts it
    /// installed. Attribution, never authority: nothing grants or refuses a
    /// call by it, and a tool's name never implies one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ToolArtifactRef>,
}

impl ToolProvenance {
    pub fn new(kind: ToolSourceKind, source_id: impl Into<ToolSourceId>) -> Self {
        Self {
            kind,
            source_id: source_id.into(),
            artifact: None,
        }
    }

    #[must_use]
    pub fn with_artifact(mut self, artifact: ToolArtifactRef) -> Self {
        self.artifact = Some(artifact);
        self
    }

    /// Whether both name the same source (`kind` and `source_id`). Tool
    /// visibility identity is the source: the artifact is attribution, not
    /// part of which tool a visibility witness names. Native tool identity
    /// and installed-surface checks keep full equality.
    pub fn same_source(&self, other: &Self) -> bool {
        self.kind == other.kind && self.source_id == other.source_id
    }
}

/// Upper bound on each part of a [`ToolArtifactRef`], in bytes.
pub const TOOL_ARTIFACT_REF_PART_MAX_BYTES: usize = 256;

/// An installed artifact (an extension package, a plugin manifest) named by
/// its host: an opaque artifact id and the digest the host installed. Both
/// parts are opaque to Meerkat.
///
/// An association records which installed artifact the host says a tool's
/// handler came from, checked only against the host's own installed set. It
/// is not proof of the executable bytes or the semantics of the handler that
/// actually runs, and it is not invocation authority: nothing grants or
/// refuses a call by it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ToolArtifactRef {
    artifact_id: String,
    digest: String,
}

/// Why a [`ToolArtifactRef`] part is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ToolArtifactRefError {
    #[error("tool artifact {0} must not be empty")]
    Empty(ToolArtifactRefPart),
    #[error("tool artifact {0} exceeds {TOOL_ARTIFACT_REF_PART_MAX_BYTES} bytes")]
    TooLong(ToolArtifactRefPart),
    #[error("tool artifact {0} must not contain whitespace or control characters")]
    InvalidCharacter(ToolArtifactRefPart),
}

/// The part of a [`ToolArtifactRef`] an error names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolArtifactRefPart {
    ArtifactId,
    Digest,
}

impl fmt::Display for ToolArtifactRefPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ArtifactId => "id",
            Self::Digest => "digest",
        })
    }
}

impl ToolArtifactRef {
    pub fn new(
        artifact_id: impl Into<String>,
        digest: impl Into<String>,
    ) -> Result<Self, ToolArtifactRefError> {
        let artifact_id = artifact_id.into();
        let digest = digest.into();
        Self::check(&artifact_id, ToolArtifactRefPart::ArtifactId)?;
        Self::check(&digest, ToolArtifactRefPart::Digest)?;
        Ok(Self {
            artifact_id,
            digest,
        })
    }

    fn check(part: &str, which: ToolArtifactRefPart) -> Result<(), ToolArtifactRefError> {
        if part.is_empty() {
            return Err(ToolArtifactRefError::Empty(which));
        }
        if part.len() > TOOL_ARTIFACT_REF_PART_MAX_BYTES {
            return Err(ToolArtifactRefError::TooLong(which));
        }
        if part.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ToolArtifactRefError::InvalidCharacter(which));
        }
        Ok(())
    }

    pub fn artifact_id(&self) -> &str {
        &self.artifact_id
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }
}

/// Why a build's callback tools were refused for their artifact references.
/// A build refusal, never a tool result: the build fails before any of its
/// callback tools is published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ToolArtifactRefusal {
    /// The tool names an artifact the host did not install.
    #[error(
        "tool_artifact_refused: tool `{tool}` names artifact `{artifact_id}`, which the host did not install"
    )]
    UnknownArtifact { tool: String, artifact_id: String },
    /// The tool names an installed artifact with a different digest.
    #[error(
        "tool_artifact_refused: tool `{tool}` names artifact `{artifact_id}` with digest `{declared}`, but the installed digest is `{installed}`"
    )]
    DigestMismatch {
        tool: String,
        artifact_id: String,
        declared: String,
        installed: String,
    },
    /// The host selected installed artifacts, and this callback tool names
    /// none.
    #[error(
        "tool_artifact_refused: the host selected installed artifacts and callback tool `{tool}` names none"
    )]
    Unassociated { tool: String },
    /// The tool names an artifact, but the host selected no installed
    /// artifacts to verify it against.
    #[error(
        "tool_artifact_refused: tool `{tool}` names artifact `{artifact_id}`, but the host selected no installed artifacts"
    )]
    NoInstalledArtifacts { tool: String, artifact_id: String },
    /// The build declares two callback tools with this name.
    #[error("tool_artifact_refused: the build declares callback tool `{tool}` more than once")]
    DuplicateTool { tool: String },
}

impl ToolArtifactRefusal {
    /// The stable kind name of this refusal. It prefixes the display text;
    /// in a build error that text is display only, and structured error
    /// data (where a surface emits it) carries it as `kind`.
    pub const KIND: &'static str = "tool_artifact_refused";

    pub fn tool(&self) -> &str {
        match self {
            Self::UnknownArtifact { tool, .. }
            | Self::DigestMismatch { tool, .. }
            | Self::Unassociated { tool }
            | Self::NoInstalledArtifacts { tool, .. }
            | Self::DuplicateTool { tool } => tool,
        }
    }
}

impl<'de> Deserialize<'de> for ToolArtifactRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            artifact_id: String,
            digest: String,
        }
        let wire = Wire::deserialize(deserializer)?;
        Self::new(wire.artifact_id, wire.digest).map_err(serde::de::Error::custom)
    }
}

/// Canonical typed source identifier for tool provenance.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolSourceId(String);

impl ToolSourceId {
    pub fn new(source_id: impl Into<String>) -> Self {
        Self(source_id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl From<String> for ToolSourceId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<ToolSourceId> for String {
    fn from(value: ToolSourceId) -> Self {
        value.into_string()
    }
}

impl From<&str> for ToolSourceId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl AsRef<str> for ToolSourceId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::ops::Deref for ToolSourceId {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for ToolSourceId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Display for ToolSourceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<str> for ToolSourceId {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ToolSourceId {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for ToolSourceId {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<ToolSourceId> for String {
    fn eq(&self, other: &ToolSourceId) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<ToolSourceId> for str {
    fn eq(&self, other: &ToolSourceId) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<ToolSourceId> for &str {
    fn eq(&self, other: &ToolSourceId) -> bool {
        *self == other.as_str()
    }
}

/// Canonical typed name for an LLM-callable tool.
///
/// The model-facing wire shape is still the provider's string tool name, but
/// internal policy, routing, and registry surfaces carry this handle so raw
/// strings do not become the tool identity owner.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolName(String);

impl ToolName {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl From<String> for ToolName {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<ToolName> for String {
    fn from(value: ToolName) -> Self {
        value.into_string()
    }
}

impl From<&str> for ToolName {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl AsRef<str> for ToolName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::ops::Deref for ToolName {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for ToolName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Display for ToolName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<str> for ToolName {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ToolName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for ToolName {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<ToolName> for String {
    fn eq(&self, other: &ToolName) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<ToolName> for str {
    fn eq(&self, other: &ToolName) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<ToolName> for &str {
    fn eq(&self, other: &ToolName) -> bool {
        *self == other.as_str()
    }
}

/// Set of canonical tool names.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct ToolNameSet(pub std::collections::HashSet<ToolName>);

impl Serialize for ToolNameSet {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut names = self.0.iter().collect::<Vec<_>>();
        names.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        names.serialize(serializer)
    }
}

impl ToolNameSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, name: impl Into<ToolName>) -> bool {
        self.0.insert(name.into())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        self.0.remove(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.0.contains(name)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &ToolName> {
        self.0.iter()
    }

    pub fn retain(&mut self, mut f: impl FnMut(&ToolName) -> bool) {
        self.0.retain(|name| f(name));
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn into_inner(self) -> std::collections::HashSet<ToolName> {
        self.0
    }

    pub fn to_string_set(&self) -> std::collections::HashSet<String> {
        self.iter().map(|name| name.as_str().to_string()).collect()
    }
}

impl From<ToolName> for ToolNameSet {
    fn from(value: ToolName) -> Self {
        Self(std::iter::once(value).collect())
    }
}

impl std::iter::FromIterator<ToolName> for ToolNameSet {
    fn from_iter<T: IntoIterator<Item = ToolName>>(iter: T) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl std::iter::FromIterator<String> for ToolNameSet {
    fn from_iter<T: IntoIterator<Item = String>>(iter: T) -> Self {
        Self(iter.into_iter().map(ToolName::from).collect())
    }
}

impl<'a> std::iter::FromIterator<&'a str> for ToolNameSet {
    fn from_iter<T: IntoIterator<Item = &'a str>>(iter: T) -> Self {
        Self(iter.into_iter().map(ToolName::from).collect())
    }
}

impl Extend<ToolName> for ToolNameSet {
    fn extend<T: IntoIterator<Item = ToolName>>(&mut self, iter: T) {
        self.0.extend(iter);
    }
}

impl<'a> Extend<&'a ToolName> for ToolNameSet {
    fn extend<T: IntoIterator<Item = &'a ToolName>>(&mut self, iter: T) {
        self.0.extend(iter.into_iter().cloned());
    }
}

impl Extend<String> for ToolNameSet {
    fn extend<T: IntoIterator<Item = String>>(&mut self, iter: T) {
        self.0.extend(iter.into_iter().map(ToolName::from));
    }
}

impl IntoIterator for ToolNameSet {
    type Item = ToolName;
    type IntoIter = std::collections::hash_set::IntoIter<ToolName>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a ToolNameSet {
    type Item = &'a ToolName;
    type IntoIter = std::collections::hash_set::Iter<'a, ToolName>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// Provenance-aware identity for a concrete tool definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolIdentity {
    pub name: ToolName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<ToolProvenance>,
}

/// Audiences allowed to discover and invoke a tool.
///
/// This is independent of execution permission. Both audiences still pass
/// through the member's policy and tool-execution authority.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolAudience {
    #[default]
    Model,
    App,
    ModelAndApp,
    /// Neither model nor app callers can discover or invoke this tool.
    Hidden,
}

impl ToolAudience {
    pub const fn allows_model(self) -> bool {
        matches!(self, Self::Model | Self::ModelAndApp)
    }

    pub const fn allows_app(self) -> bool {
        matches!(self, Self::App | Self::ModelAndApp)
    }

    fn is_default(&self) -> bool {
        *self == Self::Model
    }
}

/// Tool definition projected for supported callers.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ToolDef {
    pub name: ToolName,
    pub description: String,
    pub input_schema: Value,
    /// Optional provenance metadata tracking which subsystem materialized this tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<ToolProvenance>,
    #[serde(default, skip_serializing_if = "ToolAudience::is_default")]
    pub audience: ToolAudience,
}

impl ToolDef {
    /// Create a new ToolDef without provenance.
    pub fn new(
        name: impl Into<ToolName>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
            provenance: None,
            audience: ToolAudience::default(),
        }
    }

    /// Set provenance on this ToolDef (chainable builder).
    pub fn with_provenance(mut self, provenance: ToolProvenance) -> Self {
        self.provenance = Some(provenance);
        self
    }

    /// Declare the supported caller audiences without granting execution access.
    pub fn with_audience(mut self, audience: ToolAudience) -> Self {
        self.audience = audience;
        self
    }

    /// Return the typed, provenance-aware identity for this tool definition.
    pub fn identity(&self) -> ToolIdentity {
        ToolIdentity {
            name: self.name.clone(),
            provenance: self.provenance.clone(),
        }
    }

    /// Return the typed model-facing tool name.
    pub fn tool_name(&self) -> ToolName {
        self.name.clone()
    }
}

/// Structured-output extraction failure details for a run whose main agentic
/// turn completed successfully.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExtractionError {
    /// The committed main-turn assistant output that extraction attempted to
    /// transform.
    pub last_output: String,
    /// Number of extraction attempts made before the failure was reported.
    ///
    /// For validation exhaustion this is the number of failed validation
    /// attempts. Other extraction failures may report the attempts completed
    /// before the failing extraction step.
    pub attempts: u32,
    /// Human-readable extraction failure reason.
    pub reason: String,
}

/// Result of a successful agent run
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RunResult {
    /// Final committed text response from the main agentic turn.
    pub text: String,
    /// Session ID for resumption
    pub session_id: SessionId,
    /// Session-cumulative token usage: every provider call recorded on the
    /// session so far, including earlier runs. Take the latest value; never
    /// sum it across runs. See [`CumulativeUsage`].
    pub usage: Usage,
    /// Usage accrued by this run alone: the change in the session total from
    /// the start of the run to its end, with the same normalized fields as
    /// `usage`. On a fresh session it equals `usage`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_usage: Option<Usage>,
    /// One row per provider request this run made, in order, with the raw
    /// per-call counters and the adapter's accounting evidence. Includes tool
    /// loop calls, the structured-output extraction call and any compaction
    /// summary call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_usage: Vec<TurnUsage>,
    /// Number of turns taken
    pub turns: u32,
    /// Number of tool calls made
    pub tool_calls: u32,
    /// Machine-owned terminal cause when success represents a typed terminal
    /// condition, such as budget exhaustion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_cause_kind: Option<crate::turn_execution_authority::TurnTerminalCauseKind>,
    /// Structured output (if output_schema was provided and extraction succeeded).
    /// A schema whose root admits null can extract JSON null: that is a
    /// present value and reads back as one, since the digests stored beside a
    /// run result are taken over it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json_value"
    )]
    pub structured_output: Option<Value>,
    /// Extraction failure details when output_schema extraction was configured
    /// and a post-main-turn extraction step failed after the main run
    /// completed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extraction_error: Option<ExtractionError>,
    /// Warnings produced during schema compilation (if any).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_warnings: Option<Vec<SchemaWarning>>,
    /// Skill subsystem diagnostics for operator surfaces.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_diagnostics: Option<crate::skills::SkillRuntimeDiagnostics>,
    /// The provider-neutral `reasoning_effort` level the run's requests
    /// named and what the run sent: one row per distinct resolution, in
    /// first-use order, with its request count. Absent when the session
    /// sets no level.
    ///
    /// Stored-form rule for this struct. A finished turn's stored input
    /// row keeps its run result under digests, and an earlier release
    /// recomputes those digests from what its own run result decodes: it
    /// drops a member it does not know. So this member is left out of the
    /// digests (`meerkat-runtime`, `InteractionTerminalDigestPayload`), and
    /// they do not bind it. A member added to this struct needs the same
    /// decision, and a rollback row: a stored row, read the way the
    /// previous release's shape decodes it, still verifies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<crate::ReasoningEffortReport>,
}

/// Reference to an artifact stored externally
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ArtifactRef {
    /// Unique artifact identifier
    pub id: String,
    /// Session this artifact belongs to
    pub session_id: SessionId,
    /// Size in bytes
    pub size_bytes: u64,
    /// Time-to-live in seconds (None = permanent)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
    /// Format version for migrations
    pub version: u32,
}

#[cfg(test)]
mod tests;
