//! §18 Run primitives — the ONLY input core receives from the runtime layer.
//!
//! Core's entire world is: conversation mutations, run boundaries, and staged inputs.
//! It knows nothing about input acceptance, policy, queueing, or topology.

use serde::de::{self, DeserializeOwned};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use super::identifiers::InputId;
use crate::connection::AuthBindingRef;
use crate::interaction::InteractionId;
use crate::model_profile::capabilities::{
    EffortLevel, OpenAiPromptCacheMode, OpenAiPromptCacheTtl, OpenAiReasoningContext,
    OpenAiReasoningMode, OpenAiTextVerbosity,
};
use crate::provider::Provider;
use crate::service::TurnToolOverlay;
use crate::skills::SkillKey;
use crate::types::{
    HandlingMode, RenderMetadata, SystemNoticeBlock, SystemNoticeKind, TranscriptMessageIdentity,
};

/// Exact host-generated context projected into provider requests for one
/// runtime-owned logical turn.
///
/// This is deliberately not a [`crate::types::Message`]: it cannot be appended
/// to a [`crate::Session`] or acquire durable transcript semantics. As a
/// [`RuntimeTurnMetadata::transient_turn_context`], runtime input persistence
/// owns the bytes until the input reaches a terminal state; as a
/// [`RuntimeTurnMetadata::request_only_context`] value, it lives only in the
/// process that admitted the input. The agent only borrows this clone-cheap
/// value while composing foreground provider requests for that turn.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, PartialEq, Eq)]
pub struct TurnRequestContext(#[cfg_attr(feature = "schema", schemars(length(min = 1)))] Arc<str>);

/// `Debug` never prints the text, only its length: a request context can
/// be a person's own memory or a caller's own context, and a `{:?}` of it or
/// of a value that carries it (a tracing field, an error message) must not
/// write it to a log.
impl std::fmt::Debug for TurnRequestContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TurnRequestContext(<{} bytes redacted>)", self.0.len())
    }
}

impl TurnRequestContext {
    /// Preserve the caller's exact UTF-8 bytes. Empty context is refused;
    /// whitespace is otherwise significant and is never normalized.
    pub fn new(value: impl Into<String>) -> Result<Self, &'static str> {
        let value = value.into();
        if value.is_empty() {
            return Err("transient turn context must not be empty");
        }
        Ok(Self(Arc::from(value)))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for TurnRequestContext {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TurnRequestContext {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(de::Error::custom)
    }
}

/// When to apply a conversation mutation relative to the run lifecycle.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunApplyBoundary {
    /// Apply immediately (no run boundary required).
    Immediate,
    /// Apply at the start of the next run.
    RunStart,
    /// Apply at the next checkpoint within a run.
    RunCheckpoint,
}

/// Renderable content that can be appended to a conversation.
#[non_exhaustive]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoreRenderable {
    /// Plain text content.
    Text { text: String },
    /// Multimodal content blocks (text + images).
    Blocks {
        blocks: Vec<crate::types::ContentBlock>,
    },
    /// JSON-structured content. Uses `Value` because the runtime layer constructs
    /// these from various typed sources (peer messages, external events) and core
    /// needs to render them into conversation messages — not a pass-through boundary.
    Json { value: serde_json::Value },
    /// Typed runtime-authored system notice content.
    SystemNotice {
        kind: SystemNoticeKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        blocks: Vec<SystemNoticeBlock>,
    },
    /// Reference to an external artifact.
    Reference { uri: String, label: Option<String> },
}

impl CoreRenderable {
    /// Construct a plain-text renderable.
    ///
    /// Convenience constructor for callers that only carry a `String` body
    /// (the common runtime/system-context append case). Richer producers build
    /// the `Blocks` / `SystemNotice` / `Json` / `Reference` variants directly.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    /// Render this content to its canonical plain-text projection.
    ///
    /// This is the single owner of the renderable -> text lowering used by
    /// system-context surfaces; callers must not re-implement per-variant
    /// flattening. Non-text variants project to their model-facing text form
    /// (multimodal blocks collapse to their text, JSON pretty-prints, a
    /// reference renders a `[Reference] ...` line, a system notice renders its
    /// model-projection text).
    #[must_use]
    pub fn render_text(&self) -> String {
        match self {
            Self::Text { text } => text.clone(),
            Self::Blocks { blocks } => crate::types::text_content(blocks),
            Self::Json { value } => {
                serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
            }
            Self::Reference { uri, label } => match label {
                Some(label) if !label.trim().is_empty() => format!("[Reference] {label} ({uri})"),
                _ => format!("[Reference] {uri}"),
            },
            Self::SystemNotice { kind, body, blocks } => {
                crate::types::SystemNoticeMessage::with_blocks(*kind, body.clone(), blocks.clone())
                    .model_projection_text()
            }
        }
    }

    /// Lower runtime-authored content into the canonical system-notice
    /// transcript representation.
    ///
    /// This is shared by ordinary conversation appends and typed terminal
    /// response facts so the two paths cannot drift in their wire/model
    /// projection.
    #[must_use]
    pub fn into_system_notice_message(self) -> crate::types::SystemNoticeMessage {
        use crate::types::{SystemNoticeBlock, SystemNoticeKind, SystemNoticeMessage};

        match self {
            Self::SystemNotice { kind, body, blocks } => {
                SystemNoticeMessage::with_blocks(kind, body, blocks)
            }
            Self::Text { text } => SystemNoticeMessage::with_block(
                SystemNoticeKind::Generic,
                Some(text.clone()),
                SystemNoticeBlock::RuntimeNotice {
                    category: "runtime_notice".to_string(),
                    detail: Some(text),
                    payload: None,
                    content: Vec::new(),
                },
            ),
            Self::Blocks { blocks } => SystemNoticeMessage::with_block(
                SystemNoticeKind::Generic,
                None,
                SystemNoticeBlock::RuntimeNotice {
                    category: "runtime_notice".to_string(),
                    detail: Some(crate::types::text_content(&blocks)),
                    payload: None,
                    content: Vec::new(),
                },
            ),
            Self::Json { value } => SystemNoticeMessage::with_block(
                SystemNoticeKind::Generic,
                None,
                SystemNoticeBlock::RuntimeNotice {
                    category: "runtime_notice".to_string(),
                    detail: None,
                    payload: Some(value),
                    content: Vec::new(),
                },
            ),
            Self::Reference { uri, label } => SystemNoticeMessage::with_block(
                SystemNoticeKind::Generic,
                label,
                SystemNoticeBlock::RuntimeNotice {
                    category: "runtime_notice".to_string(),
                    detail: Some(uri),
                    payload: None,
                    content: Vec::new(),
                },
            ),
        }
    }
}

/// Which role to append to in the conversation.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationAppendRole {
    /// Ordinary durable System message at this exact transcript position.
    System,
    /// User message.
    User,
    /// Assistant message.
    Assistant,
    /// System notice (injected context).
    SystemNotice,
    /// Tool result.
    Tool,
    /// Host-attached injected context on the user channel.
    ///
    /// Lowers into a `Message::User` carrying
    /// [`crate::types::TranscriptUserRole::InjectedContext`], so the typed
    /// slot the content arrived in — not free-form role strings — mints the
    /// transcript role.
    InjectedContext,
}

/// Runtime-local provenance assigned before per-input appends are flattened.
///
/// This seed is intentionally not serializable. Accepted input persistence
/// reconstructs it before execution; caller JSON cannot mint runtime provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeAppendSource {
    pub input_id: InputId,
    pub append_ordinal: u64,
}

/// A single conversation append operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationAppend {
    /// Runtime-only input/ordinal seed. It is not ordinary System adoption identity.
    #[serde(skip)]
    pub runtime_source: Option<RuntimeAppendSource>,
    /// The role for this message.
    pub role: ConversationAppendRole,
    /// The content to append.
    pub content: CoreRenderable,
    /// Optional identity for an ordinary System append.
    ///
    /// This is used only by one-time cross-store adoption to converge two
    /// historical copies of the same accepted append. Current unkeyed System
    /// producers leave it absent; non-System roles reject it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<crate::types::SystemMessageIdentity>,
}

/// Typed execution intent classified by the runtime layer.
///
/// The runtime stamps this on `RuntimeTurnMetadata` so the session layer can
/// dispatch `run_turn` vs `run_pending` from typed intent rather than inferring
/// from prompt emptiness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeExecutionKind {
    /// Ordinary content turn: prompts, peer messages/requests/terminal-responses,
    /// external events, flow steps.
    ContentTurn,
    /// Explicit continuation that resumes pending work at a boundary.
    ResumePending,
    /// The continuation of a run that a durable session left open when its
    /// process stopped. The run keeps its id and its bound inputs, and the
    /// agent re-enters its loop from the session's run cursor instead of
    /// appending those inputs again.
    ///
    /// Only the runtime's resumed-run step dispatches this kind. It is a
    /// dispatch kind, never an admission kind: no input is admitted or
    /// stored with it.
    ResumeRun,
}

/// Machine-owned apply intent for terminal peer responses.
///
/// Terminal peer responses append one ordinary durable `SystemNotice`, then
/// wake/run the requester reaction. This closed intent prevents executor
/// shortcuts from inferring a different meaning from the primitive's append
/// shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerResponseTerminalApplyIntent {
    /// Append the durable notice, then run the requester reaction turn.
    ///
    AppendContentAndRun,
}

/// Opaque model identifier carried by a per-turn override.
///
/// A bare string here is a failure of the typed-metadata invariant: validation
/// against the catalog happens at the runtime boundary before `ModelId` is
/// constructed. Construct via [`ModelId::new`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelId(String);

impl ModelId {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ModelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Keep-alive policy for a materialized session during a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeepAlivePolicy {
    #[serde(with = "duration_seconds")]
    pub ttl: std::time::Duration,
    pub policy: KeepAliveMode,
}

/// Keep-alive mode: pinned (caller-owned) or policy-driven (runtime sweeps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepAliveMode {
    Pinned,
    PolicyDriven,
}

/// Per-turn keep-alive directive carried on [`RuntimeTurnMetadata`].
///
/// Together with the carrier's `Option`, this is the typed tri-state the
/// generated `RuntimeKeepAliveRequest` admission input models:
/// `Some(Enable(policy))` -> `Enable`, `Some(Disable)` -> `Disable` (explicit
/// operator intent to turn keep-alive off), and `None` -> `Preserve` (the
/// session's existing keep-alive stands unchanged). The former
/// `Option<KeepAlivePolicy>` carrier had no `Disable` representation, so a
/// caller's `keep_alive: false` was silently collapsed into `Preserve`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "directive", rename_all = "snake_case")]
pub enum KeepAliveDirective {
    /// Enable keep-alive for the session with the given policy.
    Enable(KeepAlivePolicy),
    /// Explicitly disable keep-alive for the session.
    Disable,
}

/// Single additional instruction attached to a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnInstruction {
    pub kind: TurnInstructionKind,
    pub body: String,
}

/// Typed category of [`TurnInstruction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnInstructionKind {
    User,
    System,
    Host,
}

/// Typed non-semantic opaque bag for per-turn provider knobs that cannot be
/// fully typed without blocking a wave boundary. Explicitly marked
/// non-semantic and RMAT-exempt.
///
/// Use of this type is a deliberate boundary marker: content is passed
/// through without interpretation. Any consumer that needs to interpret the
/// content must promote the relevant structure into a proper typed variant
/// in its own wave.
///
/// Relocated from `meerkat_contracts::wire::runtime` into core so
/// `ProviderTag::Unknown { bag }` can name the bag without a cross-crate
/// cycle (adversarial review flaw 5). `meerkat-contracts` re-exports this
/// type so the wire path is preserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StructuredProviderExtension {
    /// Free-form provider namespace discriminator (e.g. `"anthropic"`).
    pub namespace: String,
    /// Opaque key identifying the extension within the namespace.
    pub key: String,
    /// Opaque body. Non-semantic — never pattern matched across the wire.
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    #[serde(default)]
    pub body: String,
}

/// Provider-specific typed override payload carried on a single turn.
///
/// Each provider family gets its own typed variant. Anything that does not
/// fit a typed field belongs on the per-binding auth/backend profile, not
/// on the per-turn override — the per-turn seam carries only scalars the
/// runtime can route authoritatively.
///
/// `Unknown { bag }` is the typed escape hatch for V3 legacy-row
/// deserialize (see C-TM-V3): the untyped `serde_json::Value` thinking
/// carrier from pre-wave rows projects into `StructuredProviderExtension`
/// rather than being silently dropped (persistence-migration.md §3.1,
/// adversarial review flaw 5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum ProviderTag {
    Anthropic(AnthropicProviderTag),
    OpenAi(OpenAiProviderTag),
    Gemini(GeminiProviderTag),
    /// Opaque pass-through for legacy-row knobs that don't (yet) map to a
    /// typed variant. Carries the namespaced bag so a later wave can
    /// promote the structure to a typed variant without losing data.
    Unknown {
        bag: StructuredProviderExtension,
    },
}

/// Opaque provider-native JSON body carried verbatim from caller to
/// provider. Used for pass-through sub-shapes (web search config,
/// provider-native custom compaction edits, OpenAI-compatible
/// `chat_template_kwargs`/`thinking`/`reasoning` forwards) where the
/// exact wire shape varies across downstream providers (Anthropic /
/// DeepSeek / OpenRouter / custom proxies) and the runtime deliberately
/// does not parse the body — it simply forwards it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct OpaqueProviderBody {
    /// Serialized JSON body. Callers that have a `serde_json::Value`
    /// should use [`OpaqueProviderBody::from_value`]. Providers reading
    /// the body call [`OpaqueProviderBody::as_value`] to recover a
    /// `Value` for wire emission.
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub body: String,
}

impl OpaqueProviderBody {
    pub fn from_value(v: &serde_json::Value) -> Self {
        Self {
            body: v.to_string(),
        }
    }

    pub fn as_value(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

/// Typed shape of Anthropic's extended-thinking knob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnthropicThinkingConfig {
    /// Adaptive thinking — provider picks the budget.
    Adaptive,
    /// Explicit budget — model emits at most `budget_tokens` tokens of
    /// reasoning before the assistant text.
    Enabled { budget_tokens: u32 },
    /// No up-front thinking: the model only writes short progress updates
    /// between tool calls. The lowest thinking setting on models whose
    /// catalog row admits it (Claude Sonnet 5.5), accepted at `high` effort
    /// or below; wire shape `{"type": "between_tools"}`.
    BetweenTools,
    /// Thinking turned off: the model answers without thinking blocks.
    /// Accepted only on models whose catalog row admits it (its
    /// `anthropic_disabled_thinking`), on some of them only at `high`
    /// effort or below; wire shape `{"type": "disabled"}`.
    Disabled,
}

impl AnthropicThinkingConfig {
    /// Provider wire name of the thinking `type`.
    pub const fn wire_type(&self) -> &'static str {
        match self {
            Self::Adaptive => "adaptive",
            Self::Enabled { .. } => "enabled",
            Self::BetweenTools => "between_tools",
            Self::Disabled => "disabled",
        }
    }
}

/// Typed shape of Anthropic's response-effort knob.
/// `XHigh` is the Opus 4.8 / 4.7 extended-high effort level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AnthropicEffort {
    Low,
    Medium,
    High,
    Max,
    // Written `x_high` (stored sessions, schedule targets and the published
    // schemas carry it). `xhigh`, the spelling the model catalog advertises,
    // the wire type writes and Anthropic receives, reads too.
    #[serde(alias = "xhigh")]
    XHigh,
}

impl AnthropicEffort {
    pub fn as_legacy_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Max => "max",
            Self::XHigh => "xhigh",
        }
    }
}

/// Typed shape of Anthropic's data-residency knob.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnthropicInferenceGeo {
    Us,
    Global,
    /// Caller-provided region string — providers may accept region codes
    /// this typed variant does not yet enumerate.
    Other {
        region: String,
    },
}

/// Typed shape of Anthropic's context-window opt-in.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnthropicContextWindow {
    /// 1M-token beta context window (2025-08-07 beta header).
    OneMegabyte,
}

/// Typed shape of Anthropic's automatic-compaction knob.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnthropicCompactionConfig {
    /// `"auto"` — provider picks trigger and instructions.
    Auto,
    /// Caller-provided edit body merged into the compact edit shape.
    /// Fields like `trigger` / `instructions` are preserved verbatim.
    Custom { edit: OpaqueProviderBody },
}

/// Typed shape of Anthropic's prompt-cache breakpoint policy.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnthropicCacheControlPolicy {
    /// Do not request Anthropic prompt-cache breakpoints.
    Disabled,
    /// Ask Anthropic to keep a moving breakpoint on the last cacheable block.
    ///
    /// This is the normal multi-turn policy: the provider advances the
    /// breakpoint as conversation history grows. Anthropic searches backward
    /// up to 20 cacheable blocks from that breakpoint, so a hit is not
    /// guaranteed when more than 20 new blocks are added between requests.
    Automatic,
    /// Mark the stable top-level system prompt as an ephemeral cache prefix.
    SystemPrefix,
    /// Mark the stable system/profile prefix and up to three recent
    /// conversation boundaries. This is explicit provider authoring, not a
    /// process-wide cache default.
    SystemAndConversation,
}

/// Anthropic prompt-cache TTL selected per agent/profile.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnthropicCacheTtl {
    /// Provider-default five-minute cache lifetime.
    #[serde(rename = "5m")]
    FiveMinutes,
    /// One-hour cache lifetime for sufficiently frequent profiles.
    #[serde(rename = "1h")]
    OneHour,
}

/// Per-turn Anthropic-specific knobs carried in `ProviderTag::Anthropic`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AnthropicProviderTag {
    /// Extended-thinking configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<AnthropicThinkingConfig>,
    /// Legacy flat `thinking_budget_tokens` — preserved for V3
    /// persistence round-trip (single-key legacy projector) and for
    /// callers that cannot express the full `thinking` shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget_tokens: Option<u32>,
    /// Provider-native web-search tool body, injected alongside
    /// `tools` at the provider-runtime boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<OpaqueProviderBody>,
    /// Override top-k sampling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    /// Response-effort knob.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<AnthropicEffort>,
    /// Structured-output schema (forces JSON-schema output envelope).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<crate::OutputSchema>,
    /// Data-residency override for inference routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_geo: Option<AnthropicInferenceGeo>,
    /// Automatic compaction configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<AnthropicCompactionConfig>,
    /// Context-window opt-in (1M beta).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<AnthropicContextWindow>,
    /// Prompt-cache breakpoint policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<AnthropicCacheControlPolicy>,
    /// Prompt-cache lifetime. Effective only when this profile explicitly
    /// enables a cache-control policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl: Option<AnthropicCacheTtl>,
    /// Internal override: force-enable temperature for this request even
    /// when the model profile says unsupported. Used by proxied /
    /// custom deployments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_temperature_override: Option<bool>,
}

/// Typed shape of OpenAI's prompt-cache retention hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum OpenAiPromptCacheRetention {
    /// Retain only in memory.
    InMemory,
    /// Retain for 24 hours.
    #[serde(rename = "24h")]
    TwentyFourHours,
}

/// GPT-5.6 request-wide prompt-cache controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OpenAiPromptCacheOptions {
    /// Automatic (`implicit`) placement or Meerkat-authored explicit placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<OpenAiPromptCacheMode>,
    /// Minimum cache lifetime: `30m` (default) or `12h` on GPT-5.6 and later.
    // The adaptive mobpack LayerDecision schema keeps this field's released
    // 0.9.1 description (`meerkat_mob::adaptive::layer_decision_schema`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<OpenAiPromptCacheTtl>,
}

/// Per-turn OpenAI-specific knobs carried in `ProviderTag::OpenAi`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OpenAiProviderTag {
    /// Reasoning-effort level for o-series and GPT-5 models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    /// GPT-5.6 Responses execution mode (`standard` or `pro`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_mode: Option<OpenAiReasoningMode>,
    /// GPT-5.6 persisted-reasoning context selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_context: Option<OpenAiReasoningContext>,
    /// Default GPT-5.6 text-output detail level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_verbosity: Option<OpenAiTextVerbosity>,
    /// Deterministic-sampling seed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// Frequency penalty (-2.0 .. 2.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f32>,
    /// Presence penalty (-2.0 .. 2.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f32>,
    /// Provider-native web-search tool body, injected alongside `tools`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<OpaqueProviderBody>,
    /// Structured-output schema (forces `text.format.json_schema`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<crate::OutputSchema>,
    /// OpenAI-compatible endpoints (DeepSeek / OpenRouter / vLLM):
    /// full `reasoning` body forwarded verbatim alongside
    /// `reasoning_effort`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<OpaqueProviderBody>,
    /// OpenAI-compatible endpoints: `chat_template_kwargs` passthrough.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_template_kwargs: Option<OpaqueProviderBody>,
    /// OpenAI-compatible endpoints: vendor-specific `thinking` body
    /// forwarded verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<OpaqueProviderBody>,
    /// Responses API persistence override. Absent means the client sends
    /// `store: false` by default; callers may explicitly opt in with
    /// `Some(true)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<bool>,
    /// Meerkat-owned prompt-cache enable intent.
    ///
    /// `false` is a durable opt-out. On GPT-5.6 it lowers to explicit-only
    /// mode with no authored breakpoints, which performs no cache reads or
    /// writes and incurs no cache-write charges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache_enabled: Option<bool>,
    /// OpenAI prompt-cache affinity routing key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache_key: Option<String>,
    /// OpenAI prompt-cache retention hint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache_retention: Option<OpenAiPromptCacheRetention>,
    /// GPT-5.6 request-wide prompt-cache policy and minimum TTL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache_options: Option<OpenAiPromptCacheOptions>,
    /// Internal override: force-enable temperature for this request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_temperature_override: Option<bool>,
    /// Internal override: force-enable reasoning payload for this
    /// request (used by client_compatible endpoints).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_reasoning_override: Option<bool>,
    /// Request-local marker: `reasoning_effort` on this copy of the tag was
    /// written from the provider-neutral `reasoning_effort` option after it
    /// was resolved for the request's route. Set only on one request's own
    /// copy. Never serialized: it cannot be persisted into session params or
    /// sent on a wire, and a serialized form that names it is refused. Never
    /// merged from defaults.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub reasoning_effort_resolved: bool,
}

/// Gemini 3 reasoning levels accepted by the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GeminiThinkingLevel {
    Minimal,
    Low,
    Medium,
    High,
}

impl GeminiThinkingLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// This level in the shared effort vocabulary the catalog rows use
    /// (`ModelCapabilities::effort_levels`).
    pub fn as_effort_level(self) -> crate::model_profile::capabilities::EffortLevel {
        use crate::model_profile::capabilities::EffortLevel;
        match self {
            Self::Minimal => EffortLevel::Minimal,
            Self::Low => EffortLevel::Low,
            Self::Medium => EffortLevel::Medium,
            Self::High => EffortLevel::High,
        }
    }

    /// The thinking level that names `level` of the shared effort
    /// vocabulary; `None` for a level this type has no value for (`none`,
    /// `xhigh`, `max`).
    pub fn from_effort_level(
        level: crate::model_profile::capabilities::EffortLevel,
    ) -> Option<Self> {
        use crate::model_profile::capabilities::EffortLevel;
        match level {
            EffortLevel::Minimal => Some(Self::Minimal),
            EffortLevel::Low => Some(Self::Low),
            EffortLevel::Medium => Some(Self::Medium),
            EffortLevel::High => Some(Self::High),
            EffortLevel::None | EffortLevel::Xhigh | EffortLevel::Max => None,
        }
    }
}

/// A Gemini thinking level that [`GeminiThinkingLevel`] has no value for,
/// carried on one request's own copy of the tag
/// ([`GeminiProviderTag::resolved_thinking_level`]).
///
/// The provider-neutral `reasoning_effort` option writes it when it resolves
/// such a level for a request's route. It is not a serialized vocabulary:
/// the tag's own thinking level keeps its four values in every stored and
/// sent form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GeminiResolvedThinkingLevel {
    /// `xhigh`, the level above `high`.
    Xhigh,
}

impl GeminiResolvedThinkingLevel {
    /// The level as the generateContent API takes it, in lower case.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Xhigh => "xhigh",
        }
    }

    /// This level in the shared effort vocabulary the catalog rows use
    /// (`ModelCapabilities::effort_levels`).
    pub fn as_effort_level(self) -> crate::model_profile::capabilities::EffortLevel {
        use crate::model_profile::capabilities::EffortLevel;
        match self {
            Self::Xhigh => EffortLevel::Xhigh,
        }
    }
}

/// Typed shape of Gemini's thinking knob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct GeminiThinkingConfig {
    /// Whether reasoning output is included in the response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_thoughts: Option<bool>,
    /// Gemini 3 reasoning level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<GeminiThinkingLevel>,
    /// Reasoning token budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
}

/// Per-turn Gemini-specific knobs carried in `ProviderTag::Gemini`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct GeminiProviderTag {
    /// Thinking configuration (Gemini 3+ models).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<GeminiThinkingConfig>,
    /// Legacy flat `thinking_budget` — preserved for V3 persistence
    /// round-trip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
    /// Gemini 3 flat thinking level override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<GeminiThinkingLevel>,
    /// Top-K sampling override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    /// Top-P (nucleus) sampling override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    /// Structured-output schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<crate::OutputSchema>,
    /// Provider-native google_search grounding tool body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_search: Option<OpaqueProviderBody>,
    /// Number of candidate completions (runtime/persistence knob, not
    /// read by the Gemini client today — preserved for V3 round-trip).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_count: Option<u32>,
    /// Gemini explicit context-cache resource name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_content_name: Option<String>,
    /// Request-local thinking level, for a level [`GeminiThinkingLevel`]
    /// has no value for (`xhigh`). The provider-neutral `reasoning_effort`
    /// option writes it on one request's own copy of the tag when it
    /// resolves such a level for the request's route; that copy then carries
    /// no `thinking_level` and no `thinking.thinking_level`, and the
    /// generateContent lowering sends this level as `thinkingLevel`. Never
    /// serialized: it cannot be persisted into session params or sent on a
    /// wire, and a serialized form that names it is refused. A serialized
    /// view of a request copy that carries it therefore shows the tag
    /// without a thinking level; the reasoning effort events report the
    /// level. Never merged from defaults.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub resolved_thinking_level: Option<GeminiResolvedThinkingLevel>,
}

/// Typed projection of OpenAI's reasoning-effort knob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    None,
    Low,
    #[default]
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

impl ReasoningEffort {
    pub fn as_legacy_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// Typed mode for generalized reasoning emission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReasoningMode {
    /// Reasoning output is emitted inline to the caller.
    Emit,
    /// Reasoning is performed but not emitted.
    Silent,
    /// Reasoning is disabled entirely for this turn.
    Off,
}

/// An opt-in preference for the reasoning effort of one turn's provider
/// requests, set by the owner that admitted the input (a live channel's
/// delegated member turns). It is request-local: each request's own copy is
/// lowered to the selected model's typed effort knob when that model's
/// catalog row accepts the level, and otherwise left exactly as the baseline
/// (see the agent's per-attempt lowering). It never becomes durable session
/// identity, and an explicit reasoning setting on the same input wins.
///
/// `Minimal` is refused: the runtime carries a preference as one level of its
/// portable ladder, which has no `minimal` (some Gemini rows accept it, but
/// only as an explicit `thinking_level`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestReasoningPreference {
    /// Request this effort level.
    Set(EffortLevel),
}

/// A [`RequestReasoningPreference`] that names a level outside the accepted
/// subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsupportedReasoningPreference(pub EffortLevel);

impl std::fmt::Display for UnsupportedReasoningPreference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "reasoning preference level `{}` is not accepted",
            self.0.as_wire_str()
        )
    }
}

impl std::error::Error for UnsupportedReasoningPreference {}

impl RequestReasoningPreference {
    /// Prefer `level`; `Minimal` is refused.
    pub fn set(level: EffortLevel) -> Result<Self, UnsupportedReasoningPreference> {
        match level {
            EffortLevel::Minimal => Err(UnsupportedReasoningPreference(level)),
            EffortLevel::None
            | EffortLevel::Low
            | EffortLevel::Medium
            | EffortLevel::High
            | EffortLevel::Xhigh
            | EffortLevel::Max => Ok(Self::Set(level)),
        }
    }

    /// The preferred level.
    pub const fn level(self) -> EffortLevel {
        match self {
            Self::Set(level) => level,
        }
    }
}

impl Serialize for RequestReasoningPreference {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("set", self.level().as_wire_str())?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for RequestReasoningPreference {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            set: String,
        }
        let wire = Wire::deserialize(deserializer)?;
        let level = EffortLevel::from_wire_str(&wire.set).ok_or_else(|| {
            de::Error::custom(format!("unknown reasoning effort level `{}`", wire.set))
        })?;
        Self::set(level).map_err(de::Error::custom)
    }
}

/// How one runtime batch resolved its inputs' reasoning preferences. The
/// fold is order-independent (set semantics over the batch); every outcome
/// other than [`Self::Apply`] leaves the baseline request unchanged, and the
/// batch always runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "disposition", content = "level", rename_all = "snake_case")]
pub enum ReasoningBatchDisposition {
    /// Every contributor that expressed one preferred this level, and no
    /// contributor set reasoning explicitly or went without a preference.
    Apply(EffortLevel),
    /// A contributor set a reasoning knob explicitly (or cleared its
    /// params): that setting wins over any preference.
    SupersededByExplicit,
    /// Contributors preferred different levels.
    Conflicting,
    /// Some contributors preferred a level and others expressed none.
    MixedWithUnpreferred,
}

impl ReasoningBatchDisposition {
    /// The level to request, when the batch applies one.
    pub const fn applied_level(self) -> Option<EffortLevel> {
        match self {
            Self::Apply(level) => Some(level),
            Self::SupersededByExplicit | Self::Conflicting | Self::MixedWithUnpreferred => None,
        }
    }
}

/// What one provider attempt's baseline request already said about effort,
/// before any preference was considered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", content = "level", rename_all = "snake_case")]
pub enum ReasoningLoweringBaseline {
    /// The baseline carried this effort level explicitly.
    Explicit(EffortLevel),
    /// The baseline carried none: the provider's own default applies.
    ProviderDefault,
}

/// Why a reasoning preference left one attempt's request unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReasoningNotAppliedReason {
    /// The selected model has no catalog row (custom, self-hosted or other).
    NoCatalogFact,
    /// The catalog row does not accept this level.
    UnsupportedLevel,
    /// The catalog does not record which levels the model accepts.
    UnknownSupportedLevels,
    /// The baseline sets a thinking budget, which the level cannot replace.
    BudgetConflict,
    /// The baseline thinking mode does not admit this level.
    ThinkingModeConflict,
    /// The baseline forwards an opaque reasoning body.
    OpaqueReasoningBody,
    /// The baseline turns reasoning off.
    ReasoningDisabledByBaseline,
}

/// What one provider attempt did with the turn's reasoning preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum ReasoningLoweringOutcome {
    /// The request carries this level.
    Applied(EffortLevel),
    /// The request is the baseline, unchanged.
    NotApplied(ReasoningNotAppliedReason),
}

/// Which tool use the model may or must make on one provider call.
///
/// `Auto` is today's behaviour and the default: the model decides, and the
/// provider request carries no choice beyond what each adapter always sent.
/// Every other variant is lowered to the provider's native tool-choice field.
/// A provider or model that cannot honour a requested choice refuses the
/// call with a typed unsupported error; a choice is never downgraded to
/// `Auto` silently.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToolChoice {
    /// The model decides whether to call a tool.
    #[default]
    Auto,
    /// The model must call at least one of the offered tools.
    Required,
    /// The model must not call any tool.
    None,
    /// The model must call the named tool, which must be offered.
    Tool { name: String },
}

impl ToolChoice {
    #[must_use]
    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    /// Whether this choice obliges the model to call a tool.
    #[must_use]
    pub fn forces_a_tool_call(&self) -> bool {
        matches!(self, Self::Required | Self::Tool { .. })
    }
}

/// Typed per-turn provider parameter overrides.
///
/// Replaces the legacy untyped `serde_json::Value` bag. Every knob exposed
/// by the runtime on a per-turn seam must have a typed field here. Anything
/// provider-specific enough to not fit goes on [`ProviderTag`]; anything
/// that is fundamentally per-binding (not per-turn) lives on the auth /
/// backend profile and never traverses this seam.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProviderParamsOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_tag: Option<ProviderTag>,
    /// Provider-neutral reasoning effort level for the session's requests:
    /// `none`, `minimal`, `low`, `medium`, `high`, `xhigh` or `max` (one
    /// spelling each). It is not a provider setting itself: a request that
    /// still carries it when it reaches a provider client is refused, so the
    /// level is never sent as it is and never dropped. A session keeps it
    /// across a replacement of its other provider params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<EffortLevel>,
    /// Request-local tool choice for one provider call. The agent loop sets
    /// it on each request's own copy from the turn's tool-choice plan
    /// (`TurnToolOverlay::tool_choice_plan`) and replaces any value that
    /// arrived with session or turn params. Never serialized: it cannot be
    /// persisted into session defaults or sent on a wire. `None` is `Auto`.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub tool_choice: Option<ToolChoice>,
    /// Request-local route witness of a resolved `reasoning_effort` level:
    /// what the client that serves the request observed about its route
    /// when the level was resolved for it. The agent loop writes it on a
    /// request's own copy beside the route's typed field; the provider
    /// adapter compares it with the route the request is bound to and asks
    /// for a new preparation when they differ. Never serialized: it cannot
    /// be persisted into session defaults or sent on a wire. Boxed: these
    /// params are held inline by a session's identity, by a turn's metadata
    /// and by the events that carry an identity, and at opt-level 0 every
    /// temporary of one of those has its own stack slot; only a request's
    /// own copy ever sets this field.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub reasoning_route_witness: Option<Box<crate::ReasoningRouteObservation>>,
}

impl ProviderParamsOverride {
    /// Whether these params set a reasoning knob explicitly: the generic
    /// reasoning mode or thinking budget, the provider-neutral reasoning
    /// effort level, or any provider tag's effort, thinking or reasoning
    /// field (nested or flat). Unrelated knobs
    /// (temperature, sampling, limits, caching, search) do not count; an
    /// untyped tag bag counts, since it may carry one.
    #[must_use]
    pub fn sets_reasoning(&self) -> bool {
        if self.reasoning.is_some()
            || self.thinking_budget_tokens.is_some()
            || self.reasoning_effort.is_some()
        {
            return true;
        }
        match &self.provider_tag {
            None => false,
            Some(ProviderTag::OpenAi(tag)) => {
                tag.reasoning_effort.is_some()
                    || tag.reasoning_mode.is_some()
                    || tag.reasoning.is_some()
                    || tag.thinking.is_some()
            }
            Some(ProviderTag::Anthropic(tag)) => {
                tag.effort.is_some()
                    || tag.thinking.is_some()
                    || tag.thinking_budget_tokens.is_some()
            }
            Some(ProviderTag::Gemini(tag)) => {
                tag.thinking.is_some()
                    || tag.thinking_level.is_some()
                    || tag.thinking_budget.is_some()
                    || tag.resolved_thinking_level.is_some()
            }
            Some(ProviderTag::Unknown { .. }) => true,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.temperature.is_none()
            && self.top_p.is_none()
            && self.max_output_tokens.is_none()
            && self.reasoning.is_none()
            && self.thinking_budget_tokens.is_none()
            && self.provider_tag.is_none()
            && self.reasoning_effort.is_none()
            && self.tool_choice.is_none()
            && self.reasoning_route_witness.is_none()
    }

    /// Clear any provider-native web-search / grounding tool body from this
    /// override. Used when an extraction (deterministic, tool-free) turn must
    /// suppress web search without re-deriving provider-native key names.
    pub fn clear_web_search(&mut self) {
        match self.provider_tag.as_mut() {
            Some(ProviderTag::Anthropic(t)) => t.web_search = None,
            Some(ProviderTag::OpenAi(t)) => t.web_search = None,
            Some(ProviderTag::Gemini(t)) => t.google_search = None,
            _ => {}
        }
    }

    /// Remove every provider-native server tool represented by the typed
    /// provider parameter vocabulary. New native tool fields must be added to
    /// this owner before they can cross a restrictive final-request gate.
    pub fn clear_provider_native_tools(&mut self) {
        self.clear_web_search();
    }

    /// Inject the structured-output schema for an extraction turn into the
    /// provider tag slot owned by `provider`.
    ///
    /// Fails closed when the override already carries a tag for a different
    /// provider family (an identity conflict is a typed fault, never a silent
    /// overwrite) and when the provider has no typed structured-output slot.
    pub fn set_structured_output(
        &mut self,
        provider: Provider,
        schema: crate::OutputSchema,
    ) -> Result<StructuredOutputInjection, ProviderParamsMergeError> {
        match (provider, self.provider_tag.as_mut()) {
            (Provider::Anthropic, Some(ProviderTag::Anthropic(tag))) => {
                tag.structured_output = Some(schema);
            }
            (Provider::Anthropic, None) => {
                self.provider_tag = Some(ProviderTag::Anthropic(AnthropicProviderTag {
                    structured_output: Some(schema),
                    ..Default::default()
                }));
            }
            // Self-hosted endpoints speak the OpenAI-compatible surface.
            (Provider::OpenAI | Provider::SelfHosted, Some(ProviderTag::OpenAi(tag))) => {
                tag.structured_output = Some(schema);
            }
            (Provider::OpenAI | Provider::SelfHosted, None) => {
                self.provider_tag = Some(ProviderTag::OpenAi(OpenAiProviderTag {
                    structured_output: Some(schema),
                    ..Default::default()
                }));
            }
            (Provider::Gemini, Some(ProviderTag::Gemini(tag))) => {
                tag.structured_output = Some(schema);
            }
            (Provider::Gemini, None) => {
                self.provider_tag = Some(ProviderTag::Gemini(GeminiProviderTag {
                    structured_output: Some(schema),
                    ..Default::default()
                }));
            }
            (Provider::Other, _) => {
                // `Other` has no provider-native structured-output slot —
                // a typed capability fact, not a fault. Extraction proceeds
                // prompt-based; the schema is still enforced at the
                // validation seam after the call.
                return Ok(StructuredOutputInjection::NoProviderSlot);
            }
            (_, Some(tag)) => {
                return Err(ProviderParamsMergeError::ProviderTagMismatch {
                    explicit: tag.provider_label(),
                    defaults: provider.as_str(),
                });
            }
        }
        Ok(StructuredOutputInjection::Injected)
    }
}

/// Typed outcome of [`ProviderParamsOverride::set_structured_output`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuredOutputInjection {
    /// The schema was injected into the provider's typed structured-output
    /// slot — the provider enforces the output envelope natively.
    Injected,
    /// The provider has no typed structured-output slot; extraction runs
    /// prompt-based and the schema is enforced at the validation seam.
    NoProviderSlot,
}

/// Typed fault from the field-wise provider-params merge.
///
/// A merge conflict between the explicit per-session override and the
/// build-derived defaults (or an extraction injection) is a configuration
/// identity fault — it propagates typed instead of fabricating a mixed bag.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderParamsMergeError {
    #[error(
        "provider params carry a `{explicit}` provider tag but the merge target is `{defaults}`"
    )]
    ProviderTagMismatch {
        explicit: &'static str,
        defaults: &'static str,
    },
}

impl ProviderTag {
    /// Stable label for the provider family this tag belongs to.
    pub fn provider_label(&self) -> &'static str {
        match self {
            Self::Anthropic(_) => "anthropic",
            Self::OpenAi(_) => "openai",
            Self::Gemini(_) => "gemini",
            Self::Unknown { .. } => "unknown",
        }
    }

    /// Field-wise merge: fill every `None` knob on `self` from `defaults`.
    /// Explicitly-set knobs always win; a provider-family mismatch is a typed
    /// fault rather than a silent union of unrelated provider bags.
    pub fn merge_missing_from(
        &mut self,
        defaults: &ProviderTag,
    ) -> Result<(), ProviderParamsMergeError> {
        fn fill<T: Clone>(target: &mut Option<T>, default: &Option<T>) {
            if target.is_none()
                && let Some(value) = default
            {
                *target = Some(value.clone());
            }
        }
        // Every tag is destructured without `..`: a new provider knob is a
        // compile error here until it is merged, never silently dropped.
        match (self, defaults) {
            (Self::Anthropic(target), Self::Anthropic(default)) => {
                let AnthropicProviderTag {
                    thinking: target_thinking,
                    thinking_budget_tokens: target_thinking_budget_tokens,
                    web_search: target_web_search,
                    top_k: target_top_k,
                    effort: target_effort,
                    structured_output: target_structured_output,
                    inference_geo: target_inference_geo,
                    compaction: target_compaction,
                    context: target_context,
                    cache_control: target_cache_control,
                    cache_ttl: target_cache_ttl,
                    supports_temperature_override: target_supports_temperature_override,
                } = target;
                let AnthropicProviderTag {
                    thinking: default_thinking,
                    thinking_budget_tokens: default_thinking_budget_tokens,
                    web_search: default_web_search,
                    top_k: default_top_k,
                    effort: default_effort,
                    structured_output: default_structured_output,
                    inference_geo: default_inference_geo,
                    compaction: default_compaction,
                    context: default_context,
                    cache_control: default_cache_control,
                    cache_ttl: default_cache_ttl,
                    supports_temperature_override: default_supports_temperature_override,
                } = default;
                fill(target_thinking, default_thinking);
                fill(
                    target_thinking_budget_tokens,
                    default_thinking_budget_tokens,
                );
                fill(target_web_search, default_web_search);
                fill(target_top_k, default_top_k);
                fill(target_effort, default_effort);
                fill(target_structured_output, default_structured_output);
                fill(target_inference_geo, default_inference_geo);
                fill(target_compaction, default_compaction);
                fill(target_context, default_context);
                fill(target_cache_control, default_cache_control);
                fill(target_cache_ttl, default_cache_ttl);
                fill(
                    target_supports_temperature_override,
                    default_supports_temperature_override,
                );
                Ok(())
            }
            (Self::OpenAi(target), Self::OpenAi(default)) => {
                let OpenAiProviderTag {
                    reasoning_effort: target_reasoning_effort,
                    reasoning_mode: target_reasoning_mode,
                    reasoning_context: target_reasoning_context,
                    text_verbosity: target_text_verbosity,
                    seed: target_seed,
                    frequency_penalty: target_frequency_penalty,
                    presence_penalty: target_presence_penalty,
                    web_search: target_web_search,
                    structured_output: target_structured_output,
                    reasoning: target_reasoning,
                    chat_template_kwargs: target_chat_template_kwargs,
                    thinking: target_thinking,
                    store: target_store,
                    prompt_cache_enabled: target_prompt_cache_enabled,
                    prompt_cache_key: target_prompt_cache_key,
                    prompt_cache_retention: target_prompt_cache_retention,
                    supports_temperature_override: target_supports_temperature_override,
                    supports_reasoning_override: target_supports_reasoning_override,
                    prompt_cache_options: target_prompt_cache_options,
                    // Request-local: the target keeps its own marker and a
                    // default's marker is ignored.
                    reasoning_effort_resolved: _,
                } = target;
                let OpenAiProviderTag {
                    reasoning_effort: default_reasoning_effort,
                    reasoning_mode: default_reasoning_mode,
                    reasoning_context: default_reasoning_context,
                    text_verbosity: default_text_verbosity,
                    seed: default_seed,
                    frequency_penalty: default_frequency_penalty,
                    presence_penalty: default_presence_penalty,
                    web_search: default_web_search,
                    structured_output: default_structured_output,
                    reasoning: default_reasoning,
                    chat_template_kwargs: default_chat_template_kwargs,
                    thinking: default_thinking,
                    store: default_store,
                    prompt_cache_enabled: default_prompt_cache_enabled,
                    prompt_cache_key: default_prompt_cache_key,
                    prompt_cache_retention: default_prompt_cache_retention,
                    supports_temperature_override: default_supports_temperature_override,
                    supports_reasoning_override: default_supports_reasoning_override,
                    prompt_cache_options: default_prompt_cache_options,
                    reasoning_effort_resolved: _,
                } = default;
                fill(target_reasoning_effort, default_reasoning_effort);
                fill(target_reasoning_mode, default_reasoning_mode);
                fill(target_reasoning_context, default_reasoning_context);
                fill(target_text_verbosity, default_text_verbosity);
                fill(target_seed, default_seed);
                fill(target_frequency_penalty, default_frequency_penalty);
                fill(target_presence_penalty, default_presence_penalty);
                fill(target_web_search, default_web_search);
                fill(target_structured_output, default_structured_output);
                fill(target_reasoning, default_reasoning);
                fill(target_chat_template_kwargs, default_chat_template_kwargs);
                fill(target_thinking, default_thinking);
                fill(target_store, default_store);
                fill(target_prompt_cache_enabled, default_prompt_cache_enabled);
                fill(target_prompt_cache_key, default_prompt_cache_key);
                fill(
                    target_prompt_cache_retention,
                    default_prompt_cache_retention,
                );
                fill(
                    target_supports_temperature_override,
                    default_supports_temperature_override,
                );
                fill(
                    target_supports_reasoning_override,
                    default_supports_reasoning_override,
                );
                match (
                    target_prompt_cache_options.as_mut(),
                    default_prompt_cache_options.as_ref(),
                ) {
                    (Some(target), Some(default)) => {
                        let OpenAiPromptCacheOptions {
                            mode: target_mode,
                            ttl: target_ttl,
                        } = target;
                        let OpenAiPromptCacheOptions {
                            mode: default_mode,
                            ttl: default_ttl,
                        } = default;
                        fill(target_mode, default_mode);
                        fill(target_ttl, default_ttl);
                    }
                    (None, Some(default)) => *target_prompt_cache_options = Some(*default),
                    _ => {}
                }
                Ok(())
            }
            (Self::Gemini(target), Self::Gemini(default)) => {
                let GeminiProviderTag {
                    thinking: target_thinking,
                    thinking_budget: target_thinking_budget,
                    thinking_level: target_thinking_level,
                    top_k: target_top_k,
                    top_p: target_top_p,
                    structured_output: target_structured_output,
                    google_search: target_google_search,
                    candidate_count: target_candidate_count,
                    cached_content_name: target_cached_content_name,
                    // Request-local: the target keeps its own level and a
                    // default's level is ignored.
                    resolved_thinking_level: _,
                } = target;
                let GeminiProviderTag {
                    thinking: default_thinking,
                    thinking_budget: default_thinking_budget,
                    thinking_level: default_thinking_level,
                    top_k: default_top_k,
                    top_p: default_top_p,
                    structured_output: default_structured_output,
                    google_search: default_google_search,
                    candidate_count: default_candidate_count,
                    cached_content_name: default_cached_content_name,
                    resolved_thinking_level: _,
                } = default;
                fill(target_thinking, default_thinking);
                fill(target_thinking_budget, default_thinking_budget);
                fill(target_thinking_level, default_thinking_level);
                fill(target_top_k, default_top_k);
                fill(target_top_p, default_top_p);
                fill(target_structured_output, default_structured_output);
                fill(target_google_search, default_google_search);
                fill(target_candidate_count, default_candidate_count);
                fill(target_cached_content_name, default_cached_content_name);
                Ok(())
            }
            // An opaque pass-through bag cannot be field-merged; the explicit
            // bag wins wholesale only when both sides are the same opaque tag.
            (Self::Unknown { .. }, Self::Unknown { .. }) => Ok(()),
            (explicit, defaults) => Err(ProviderParamsMergeError::ProviderTagMismatch {
                explicit: explicit.provider_label(),
                defaults: defaults.provider_label(),
            }),
        }
    }

    /// Inverse of [`Self::merge_missing_from`]: clear every knob on `self`
    /// whose value is exactly the one `defaults` would have filled in.
    ///
    /// What remains is what the caller asked for beyond the build-derived
    /// request defaults (cache policy, native tool bodies). A tag of another
    /// provider family, or an opaque tag, shares no defaults and is left
    /// untouched.
    pub fn clear_matching_defaults(&mut self, defaults: &ProviderTag) {
        fn clear<T: PartialEq>(target: &mut Option<T>, default: &Option<T>) {
            if default.is_some() && target == default {
                *target = None;
            }
        }
        // Destructured without `..` like `merge_missing_from`: a new knob a
        // build default can set must be cleared here too, or it would read as
        // a caller requirement.
        match (self, defaults) {
            (Self::Anthropic(target), Self::Anthropic(default)) => {
                let AnthropicProviderTag {
                    thinking: target_thinking,
                    thinking_budget_tokens: target_thinking_budget_tokens,
                    web_search: target_web_search,
                    top_k: target_top_k,
                    effort: target_effort,
                    structured_output: target_structured_output,
                    inference_geo: target_inference_geo,
                    compaction: target_compaction,
                    context: target_context,
                    cache_control: target_cache_control,
                    cache_ttl: target_cache_ttl,
                    supports_temperature_override: target_supports_temperature_override,
                } = target;
                let AnthropicProviderTag {
                    thinking: default_thinking,
                    thinking_budget_tokens: default_thinking_budget_tokens,
                    web_search: default_web_search,
                    top_k: default_top_k,
                    effort: default_effort,
                    structured_output: default_structured_output,
                    inference_geo: default_inference_geo,
                    compaction: default_compaction,
                    context: default_context,
                    cache_control: default_cache_control,
                    cache_ttl: default_cache_ttl,
                    supports_temperature_override: default_supports_temperature_override,
                } = default;
                clear(target_thinking, default_thinking);
                clear(
                    target_thinking_budget_tokens,
                    default_thinking_budget_tokens,
                );
                clear(target_web_search, default_web_search);
                clear(target_top_k, default_top_k);
                clear(target_effort, default_effort);
                clear(target_structured_output, default_structured_output);
                clear(target_inference_geo, default_inference_geo);
                clear(target_compaction, default_compaction);
                clear(target_context, default_context);
                clear(target_cache_control, default_cache_control);
                clear(target_cache_ttl, default_cache_ttl);
                clear(
                    target_supports_temperature_override,
                    default_supports_temperature_override,
                );
            }
            (Self::OpenAi(target), Self::OpenAi(default)) => {
                let OpenAiProviderTag {
                    reasoning_effort: target_reasoning_effort,
                    reasoning_mode: target_reasoning_mode,
                    reasoning_context: target_reasoning_context,
                    text_verbosity: target_text_verbosity,
                    seed: target_seed,
                    frequency_penalty: target_frequency_penalty,
                    presence_penalty: target_presence_penalty,
                    web_search: target_web_search,
                    structured_output: target_structured_output,
                    reasoning: target_reasoning,
                    chat_template_kwargs: target_chat_template_kwargs,
                    thinking: target_thinking,
                    store: target_store,
                    prompt_cache_enabled: target_prompt_cache_enabled,
                    prompt_cache_key: target_prompt_cache_key,
                    prompt_cache_retention: target_prompt_cache_retention,
                    supports_temperature_override: target_supports_temperature_override,
                    supports_reasoning_override: target_supports_reasoning_override,
                    prompt_cache_options: target_prompt_cache_options,
                    // Request-local: no build default sets the marker, so
                    // there is nothing to clear and the target keeps its own.
                    reasoning_effort_resolved: _,
                } = target;
                let OpenAiProviderTag {
                    reasoning_effort: default_reasoning_effort,
                    reasoning_mode: default_reasoning_mode,
                    reasoning_context: default_reasoning_context,
                    text_verbosity: default_text_verbosity,
                    seed: default_seed,
                    frequency_penalty: default_frequency_penalty,
                    presence_penalty: default_presence_penalty,
                    web_search: default_web_search,
                    structured_output: default_structured_output,
                    reasoning: default_reasoning,
                    chat_template_kwargs: default_chat_template_kwargs,
                    thinking: default_thinking,
                    store: default_store,
                    prompt_cache_enabled: default_prompt_cache_enabled,
                    prompt_cache_key: default_prompt_cache_key,
                    prompt_cache_retention: default_prompt_cache_retention,
                    supports_temperature_override: default_supports_temperature_override,
                    supports_reasoning_override: default_supports_reasoning_override,
                    prompt_cache_options: default_prompt_cache_options,
                    reasoning_effort_resolved: _,
                } = default;
                clear(target_reasoning_effort, default_reasoning_effort);
                clear(target_reasoning_mode, default_reasoning_mode);
                clear(target_reasoning_context, default_reasoning_context);
                clear(target_text_verbosity, default_text_verbosity);
                clear(target_seed, default_seed);
                clear(target_frequency_penalty, default_frequency_penalty);
                clear(target_presence_penalty, default_presence_penalty);
                clear(target_web_search, default_web_search);
                clear(target_structured_output, default_structured_output);
                clear(target_reasoning, default_reasoning);
                clear(target_chat_template_kwargs, default_chat_template_kwargs);
                clear(target_thinking, default_thinking);
                clear(target_store, default_store);
                clear(target_prompt_cache_enabled, default_prompt_cache_enabled);
                clear(target_prompt_cache_key, default_prompt_cache_key);
                clear(
                    target_prompt_cache_retention,
                    default_prompt_cache_retention,
                );
                clear(
                    target_supports_temperature_override,
                    default_supports_temperature_override,
                );
                clear(
                    target_supports_reasoning_override,
                    default_supports_reasoning_override,
                );
                if let (Some(options), Some(default)) = (
                    target_prompt_cache_options.as_mut(),
                    default_prompt_cache_options.as_ref(),
                ) {
                    let OpenAiPromptCacheOptions {
                        mode: target_mode,
                        ttl: target_ttl,
                    } = options;
                    let OpenAiPromptCacheOptions {
                        mode: default_mode,
                        ttl: default_ttl,
                    } = default;
                    clear(target_mode, default_mode);
                    clear(target_ttl, default_ttl);
                    if target_mode.is_none() && target_ttl.is_none() {
                        *target_prompt_cache_options = None;
                    }
                }
            }
            (Self::Gemini(target), Self::Gemini(default)) => {
                let GeminiProviderTag {
                    thinking: target_thinking,
                    thinking_budget: target_thinking_budget,
                    thinking_level: target_thinking_level,
                    top_k: target_top_k,
                    top_p: target_top_p,
                    structured_output: target_structured_output,
                    google_search: target_google_search,
                    candidate_count: target_candidate_count,
                    cached_content_name: target_cached_content_name,
                    // Request-local: no build default sets it, so there is
                    // nothing of a default's to clear.
                    resolved_thinking_level: _,
                } = target;
                let GeminiProviderTag {
                    thinking: default_thinking,
                    thinking_budget: default_thinking_budget,
                    thinking_level: default_thinking_level,
                    top_k: default_top_k,
                    top_p: default_top_p,
                    structured_output: default_structured_output,
                    google_search: default_google_search,
                    candidate_count: default_candidate_count,
                    cached_content_name: default_cached_content_name,
                    resolved_thinking_level: _,
                } = default;
                clear(target_thinking, default_thinking);
                clear(target_thinking_budget, default_thinking_budget);
                clear(target_thinking_level, default_thinking_level);
                clear(target_top_k, default_top_k);
                clear(target_top_p, default_top_p);
                clear(target_structured_output, default_structured_output);
                clear(target_google_search, default_google_search);
                clear(target_candidate_count, default_candidate_count);
                clear(target_cached_content_name, default_cached_content_name);
            }
            _ => {}
        }
    }
}

/// Config-resident typed owner of provider parameter facts.
///
/// The carrier pairs the explicit, persisted [`ProviderParamsOverride`] (the
/// LLM-edge value domain) with build-derived provider-native request defaults,
/// including tool bodies and cache policy. It is parsed fail-closed at config
/// ingress — malformed provider
/// params are rejected when the config is read, never deferred to the first
/// LLM call — and the per-turn effective params are produced by a typed
/// field-wise merge ([`ProviderParamsCarrier::effective_params`]), replacing
/// the retired RFC-7396 raw-JSON merge-patch.
///
/// Serde shape is transparent over `params`: the durable/wire face of the
/// carrier is exactly the typed override shape. `tool_defaults` is never
/// persisted; it is re-derived on every build from config + model profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct ProviderParamsCarrier {
    /// Explicit provider parameter overrides (persisted).
    pub params: ProviderParamsOverride,
    /// Build-derived provider-native request defaults for the session's
    /// provider (e.g. web-search / grounding tool bodies and cache policy).
    /// Never persisted.
    #[serde(skip)]
    pub tool_defaults: Option<ProviderTag>,
}

impl ProviderParamsCarrier {
    /// Carrier with explicit params and no build-derived defaults.
    pub fn from_params(params: ProviderParamsOverride) -> Self {
        Self {
            params,
            tool_defaults: None,
        }
    }

    /// Whether the carrier holds no facts at all.
    pub fn is_empty(&self) -> bool {
        self.params.is_empty() && self.tool_defaults.is_none()
    }

    /// Whether the carrier's durable face serializes nothing: serde is
    /// transparent over `params` and `tool_defaults` is `#[serde(skip)]`
    /// (build-derived, never persisted), so only the params half decides.
    pub fn serializes_empty(&self) -> bool {
        self.params.is_empty()
    }

    /// Produce the effective per-turn params: explicit overrides win, request
    /// defaults fill the unset provider-native slots. A provider-family
    /// conflict propagates typed.
    pub fn effective_params(&self) -> Result<ProviderParamsOverride, ProviderParamsMergeError> {
        let mut effective = self.params.clone();
        if let Some(defaults) = self.tool_defaults.as_ref() {
            match effective.provider_tag.as_mut() {
                None => effective.provider_tag = Some(defaults.clone()),
                Some(tag) => tag.merge_missing_from(defaults)?,
            }
        }
        Ok(effective)
    }
}

/// Error returned when [`RuntimeTurnMetadata::merge`] sees two distinct scalar
/// overrides for the same field in a single batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnMetadataMergeConflict {
    pub field: &'static str,
    pub reason: &'static str,
}

impl std::fmt::Display for TurnMetadataMergeConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "batch turn-metadata scalar conflict on field `{}`: {}",
            self.field, self.reason
        )
    }
}

impl std::error::Error for TurnMetadataMergeConflict {}

/// Tri-state per-turn metadata override.
///
/// `None` on the containing field means preserve the durable session value.
/// `Some(Set(value))` overrides it for this turn, and `Some(Clear)` removes it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "action", content = "value", rename_all = "snake_case")]
pub enum TurnMetadataOverride<T> {
    Set(T),
    Clear,
}

impl TurnMetadataOverride<ProviderParamsOverride> {
    /// Whether this per-input params override decides reasoning explicitly:
    /// clearing the params asks for the baseline, and a set override counts
    /// when it touches a reasoning knob (see
    /// [`ProviderParamsOverride::sets_reasoning`]).
    #[must_use]
    pub fn decides_reasoning(&self) -> bool {
        match self {
            Self::Clear => true,
            Self::Set(params) => params.sets_reasoning(),
        }
    }
}

impl<T> TurnMetadataOverride<T> {
    pub fn set(value: T) -> Self {
        Self::Set(value)
    }

    pub const fn clear() -> Self {
        Self::Clear
    }

    pub fn as_set(&self) -> Option<&T> {
        match self {
            Self::Set(value) => Some(value),
            Self::Clear => None,
        }
    }

    pub fn into_set(self) -> Option<T> {
        match self {
            Self::Set(value) => Some(value),
            Self::Clear => None,
        }
    }

    pub const fn is_clear(&self) -> bool {
        matches!(self, Self::Clear)
    }

    /// Borrow the inner value, mapping `&TurnMetadataOverride<T>` to
    /// `TurnMetadataOverride<&T>` (mirrors [`Option::as_ref`]). Useful when a
    /// borrowed override seam (e.g. `SessionLlmIdentityOverride<'a>`) needs the
    /// tri-state without taking ownership.
    pub fn as_ref(&self) -> TurnMetadataOverride<&T> {
        match self {
            Self::Set(value) => TurnMetadataOverride::Set(value),
            Self::Clear => TurnMetadataOverride::Clear,
        }
    }
}

impl<'de, T> Deserialize<'de> for TurnMetadataOverride<T>
where
    T: DeserializeOwned,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = serde_json::Value::deserialize(deserializer)?;
        if let Some(object) = raw.as_object() {
            let Some(action_value) = object.get("action") else {
                return serde_json::from_value(raw)
                    .map(Self::Set)
                    .map_err(de::Error::custom);
            };
            let action = action_value.as_str().ok_or_else(|| {
                de::Error::custom("turn metadata override action must be a string")
            })?;
            return match action {
                "clear" => {
                    if object.contains_key("value") {
                        return Err(de::Error::custom("clear override cannot include value"));
                    }
                    Ok(Self::Clear)
                }
                "set" => {
                    let value = object
                        .get("value")
                        .ok_or_else(|| de::Error::custom("set override is missing value"))?;
                    serde_json::from_value(value.clone())
                        .map(Self::Set)
                        .map_err(de::Error::custom)
                }
                other => Err(de::Error::custom(format!(
                    "unknown turn metadata override action `{other}`"
                ))),
            };
        }

        serde_json::from_value(raw)
            .map(Self::Set)
            .map_err(de::Error::custom)
    }
}

/// Canonical per-turn runtime metadata carried alongside a
/// [`StagedRunInput`]. This is the typed seam consumed by the core layer —
/// `serde_json::Value` does not appear anywhere in this shape.
///
/// Construction in the runtime crate MUST go through the single canonical
/// `for_input(&Input)` constructor. Other code paths that previously built
/// a `RuntimeTurnMetadata` literal are updated to call `for_input` or be
/// deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RuntimeTurnMetadata {
    /// Exact process-local context rebuilt by the native input owner from every
    /// retained contributor. Serialized metadata cannot install or restore it.
    #[serde(skip)]
    pub work_authorization: Option<crate::WorkAuthorizationContext>,
    /// Handling mode for staged ordinary work when admitted through runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handling_mode: Option<HandlingMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_references: Option<Vec<SkillKey>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_tool_overlay: Option<TurnToolOverlay>,
    /// Additional instructions for this turn, typed by role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<TurnInstruction>>,
    /// Explicit ordinary System messages admitted with inputs in this runtime
    /// turn.
    ///
    /// This is a convenience ingress, not a singleton prompt/configuration
    /// slot. A batch may carry more than one; preserve exact bytes and
    /// admission order and append each before the batched conversational
    /// appends are applied. Existing System rows are never replaced,
    /// reconciled, deduplicated, or moved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub system_prompts: Vec<String>,
    /// Host-regenerated facts available only to foreground model requests for
    /// this admitted logical turn. The value remains on the persisted pending
    /// runtime input for crash retry and never becomes Session history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transient_turn_context: Option<TurnRequestContext>,
    /// Runtime-admitted steer contexts appended after the caller context.
    ///
    /// This is an internal projection cache rebuilt from admitted Inputs on
    /// recovery. It is never accepted from or serialized onto a public wire
    /// surface; runtime batch merge preserves admission order.
    #[serde(skip)]
    pub transient_turn_context_appends: Vec<TurnRequestContext>,
    /// Request-only context that lives only in this process, for the turn of
    /// the input that carries it (a host's per-requester recall, for one).
    ///
    /// It is never persisted: it is not serialized, so a stored input never
    /// holds it and serialized metadata cannot install it. It is never part
    /// of the prompt replay identity, so a retry that carries another value
    /// is the same prompt. It is dropped at a restart and at a ledger resume:
    /// an input recovered from the store, or a run resumed from its ledger,
    /// carries none. It is projected like [`Self::transient_turn_context`]:
    /// at the request tail of every foreground model request of the turn, in
    /// the `InjectedContext` role, never as a Session row. A batch merge and
    /// a durable join of a running turn accumulate distinct values in order,
    /// and it never keeps an input from joining a running turn.
    #[serde(skip)]
    pub request_only_context: Vec<TurnRequestContext>,
    /// Override model for this turn (hot-swap on materialized sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelId>,
    /// Override provider for this turn (hot-swap on materialized sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Provider>,
    /// Exact self-hosted server route for this turn.
    ///
    /// Model identifiers are not sufficient route identity for local models:
    /// distinct configured servers may expose the same model identifier. This
    /// field therefore travels beside `provider` and `model` all the way to
    /// the executor-owned LLM reconfigure boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_hosted_server_id: Option<String>,
    /// Override, clear, or preserve provider-specific parameters for this turn
    /// (typed; no Value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<TurnMetadataOverride<ProviderParamsOverride>>,
    /// Set, clear, or preserve the session's provider-neutral reasoning
    /// effort level, for this turn and the turns after it. It is its own
    /// field: a turn that replaces or clears `provider_params` keeps the
    /// level unless it also names this field, or its new params name the
    /// nested `reasoning_effort` key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<TurnMetadataOverride<EffortLevel>>,
    /// Override, clear, or preserve the auth binding reference this turn must
    /// resolve against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<TurnMetadataOverride<AuthBindingRef>>,
    /// Keep-alive directive for materialized resources for this turn.
    ///
    /// `None` preserves the session's existing keep-alive setting; see
    /// [`KeepAliveDirective`] for the explicit enable/disable tri-state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_alive: Option<KeepAliveDirective>,
    /// Optional normalized rendering metadata for this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_metadata: Option<RenderMetadata>,
    /// Typed execution intent classified by the runtime layer.
    ///
    /// `None` is retained only for legacy/caller-owned metadata before runtime
    /// admission. Runtime boundaries must stamp this field before applying a
    /// turn; the session layer must not invent a runtime execution kind.
    /// `Some(ContentTurn)` forces `run_turn`.
    /// `Some(ResumePending)` forces `run_pending`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_kind: Option<RuntimeExecutionKind>,
    /// Typed terminal peer-response apply intent classified by the runtime
    /// machine at admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_response_terminal_apply_intent: Option<PeerResponseTerminalApplyIntent>,
    /// Exact interaction IDs for directed flow-step inputs whose terminal
    /// outcome must be published independently. This is deliberately a
    /// collection: one runtime turn may batch multiple directed inputs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directed_interaction_ids: Vec<InteractionId>,
    /// Stable transcript identity derived at runtime admission. Persisting this
    /// on transcript messages lets history readers join persisted frames with
    /// live frames without falling back to message text.
    #[serde(default, skip_serializing_if = "TranscriptMessageIdentity::is_empty")]
    pub transcript_identity: TranscriptMessageIdentity,
    /// This input's opt-in reasoning-effort preference, set only by the
    /// owner that admitted it (never accepted from a public wire). Persisted
    /// with the pending input so a retry replays the accepted intent. The
    /// runtime's batch fold resolves it across contributors into
    /// [`Self::request_reasoning_disposition`]; pairwise [`Self::merge`]
    /// never touches it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_reasoning: Option<RequestReasoningPreference>,
    /// The batch's resolved reasoning preference, computed by the runtime
    /// batch fold from the contributors' preferences and their explicit
    /// reasoning settings. Rebuilt from the admitted inputs; never serialized.
    #[serde(skip)]
    pub request_reasoning_disposition: Option<ReasoningBatchDisposition>,
}

impl RuntimeTurnMetadata {
    /// True when every optional field is `None` and every collection is empty
    /// — used to skip serializing empty metadata carriers on the wire.
    pub fn is_empty(&self) -> bool {
        self.work_authorization.is_none()
            && self.handling_mode.is_none()
            && self.skill_references.is_none()
            && self.turn_tool_overlay.is_none()
            && self.additional_instructions.is_none()
            && self.system_prompts.is_empty()
            && self.transient_turn_context.is_none()
            && self.transient_turn_context_appends.is_empty()
            && self.request_only_context.is_empty()
            && self.model.is_none()
            && self.provider.is_none()
            && self.self_hosted_server_id.is_none()
            && self.provider_params.is_none()
            && self.reasoning_effort.is_none()
            && self.auth_binding.is_none()
            && self.keep_alive.is_none()
            && self.render_metadata.is_none()
            && self.execution_kind.is_none()
            && self.peer_response_terminal_apply_intent.is_none()
            && self.directed_interaction_ids.is_empty()
            && self.transcript_identity.is_empty()
            && self.request_reasoning.is_none()
            && self.request_reasoning_disposition.is_none()
    }

    pub fn transcript_message_identity(&self) -> Option<TranscriptMessageIdentity> {
        (!self.transcript_identity.is_empty()).then(|| self.transcript_identity.clone())
    }

    /// Whether an input carrying this metadata may join an already running
    /// turn through a durable in-turn boundary delivery.
    ///
    /// Such a delivery writes only the input's typed conversation appends into
    /// the running turn; it honours the routing facts (`handling_mode`,
    /// `execution_kind`), the transcript identity it stamps on the rows and
    /// the input's request-only context (added to the running turn's
    /// requests, never a row), and nothing else. Every other field is a
    /// turn-start directive that only a fresh turn applies (System rows,
    /// skill activation, a tool overlay, instructions, request-local context,
    /// model/provider/auth routing, keep-alive, render metadata, a terminal
    /// peer-response intent, directed interaction terminals). An input that
    /// carries one takes its follow-up turn, so the two delivery paths can
    /// never write different rows.
    #[must_use]
    pub fn joins_running_turn(&self) -> bool {
        // Exhaustive destructuring: a new field must decide here whether a
        // running turn can honour it.
        let Self {
            work_authorization,
            handling_mode: _,
            skill_references,
            turn_tool_overlay,
            additional_instructions,
            system_prompts,
            transient_turn_context,
            transient_turn_context_appends,
            // Request-only context writes no row: a durable join carries it
            // into the running turn's requests (distinct values, in order),
            // so it never keeps an input from joining.
            request_only_context: _,
            model,
            provider,
            self_hosted_server_id,
            provider_params,
            // The reasoning effort level is model routing, like
            // `provider_params`: only a fresh turn applies it.
            reasoning_effort,
            auth_binding,
            keep_alive,
            render_metadata,
            execution_kind: _,
            peer_response_terminal_apply_intent,
            directed_interaction_ids,
            transcript_identity: _,
            request_reasoning,
            request_reasoning_disposition,
        } = self;
        work_authorization.is_none()
            && skill_references.as_ref().is_none_or(Vec::is_empty)
            && turn_tool_overlay.is_none()
            && additional_instructions.as_ref().is_none_or(Vec::is_empty)
            && system_prompts.is_empty()
            && transient_turn_context.is_none()
            && transient_turn_context_appends.is_empty()
            && model.is_none()
            && provider.is_none()
            && self_hosted_server_id.is_none()
            && provider_params.is_none()
            && reasoning_effort.is_none()
            && auth_binding.is_none()
            && keep_alive.is_none()
            && render_metadata.is_none()
            && peer_response_terminal_apply_intent.is_none()
            && directed_interaction_ids.is_empty()
            && request_reasoning.is_none()
            && request_reasoning_disposition.is_none()
    }

    /// Merge another metadata carrier into this one. Scalar conflicts (two
    /// inputs in a batch disagreeing on `model`, `provider`, `auth_binding`,
    /// etc.) return a typed [`TurnMetadataMergeConflict`] rather than
    /// last-wins. Collection fields accumulate.
    ///
    /// The reasoning preference is not merged here: the runtime folds it
    /// across the whole batch (order-independent, never a conflict), so
    /// `other`'s preference and disposition are left to that fold.
    pub fn merge(&mut self, other: Self) -> Result<(), TurnMetadataMergeConflict> {
        merge_scalar(
            &mut self.work_authorization,
            other.work_authorization,
            "work_authorization",
        )?;
        // Scalar: conflict-refusing merge.
        merge_scalar(
            &mut self.handling_mode,
            other.handling_mode,
            "handling_mode",
        )?;
        merge_scalar(
            &mut self.turn_tool_overlay,
            other.turn_tool_overlay,
            "turn_tool_overlay",
        )?;
        merge_scalar(&mut self.model, other.model, "model")?;
        merge_scalar(
            &mut self.transient_turn_context,
            other.transient_turn_context,
            "transient_turn_context",
        )?;
        self.transient_turn_context_appends
            .extend(other.transient_turn_context_appends);
        // Request-only context keeps each distinct value once, in order.
        for context in other.request_only_context {
            if !self.request_only_context.contains(&context) {
                self.request_only_context.push(context);
            }
        }
        merge_scalar(&mut self.provider, other.provider, "provider")?;
        merge_scalar(
            &mut self.self_hosted_server_id,
            other.self_hosted_server_id,
            "self_hosted_server_id",
        )?;
        merge_override(
            &mut self.provider_params,
            other.provider_params,
            "provider_params",
        )?;
        merge_override(
            &mut self.reasoning_effort,
            other.reasoning_effort,
            "reasoning_effort",
        )?;
        merge_override(&mut self.auth_binding, other.auth_binding, "auth_binding")?;
        merge_scalar(&mut self.keep_alive, other.keep_alive, "keep_alive")?;
        merge_scalar(
            &mut self.render_metadata,
            other.render_metadata,
            "render_metadata",
        )?;
        merge_scalar(
            &mut self.execution_kind,
            other.execution_kind,
            "execution_kind",
        )?;
        merge_scalar(
            &mut self.peer_response_terminal_apply_intent,
            other.peer_response_terminal_apply_intent,
            "peer_response_terminal_apply_intent",
        )?;
        merge_transcript_identity(&mut self.transcript_identity, other.transcript_identity)?;

        for interaction_id in other.directed_interaction_ids {
            if !self.directed_interaction_ids.contains(&interaction_id) {
                self.directed_interaction_ids.push(interaction_id);
            }
        }

        // Collections: accumulate.
        if let Some(extra) = other.skill_references {
            self.skill_references
                .get_or_insert_with(Vec::new)
                .extend(extra);
        }
        if let Some(extra) = other.additional_instructions {
            self.additional_instructions
                .get_or_insert_with(Vec::new)
                .extend(extra);
        }
        self.system_prompts.extend(other.system_prompts);
        Ok(())
    }
}

fn merge_transcript_identity(
    lhs: &mut TranscriptMessageIdentity,
    rhs: TranscriptMessageIdentity,
) -> Result<(), TurnMetadataMergeConflict> {
    if rhs.is_empty() {
        return Ok(());
    }
    if lhs.is_empty() {
        *lhs = rhs;
        return Ok(());
    }
    if *lhs != rhs {
        return Err(TurnMetadataMergeConflict {
            field: "transcript_identity",
            reason: "distinct transcript identities require batch-level field consensus",
        });
    }
    Ok(())
}

fn merge_scalar<T: PartialEq>(
    lhs: &mut Option<T>,
    rhs: Option<T>,
    field: &'static str,
) -> Result<(), TurnMetadataMergeConflict> {
    match (lhs.as_ref(), rhs) {
        (_, None) => Ok(()),
        (None, Some(v)) => {
            *lhs = Some(v);
            Ok(())
        }
        (Some(existing), Some(new)) => {
            if *existing == new {
                Ok(())
            } else {
                Err(TurnMetadataMergeConflict {
                    field,
                    reason: "two inputs in one batch set distinct scalar overrides",
                })
            }
        }
    }
}

fn merge_override<T: PartialEq>(
    lhs: &mut Option<TurnMetadataOverride<T>>,
    rhs: Option<TurnMetadataOverride<T>>,
    field: &'static str,
) -> Result<(), TurnMetadataMergeConflict> {
    match (lhs.as_ref(), rhs) {
        (_, None) => Ok(()),
        (None, Some(override_fact)) => {
            *lhs = Some(override_fact);
            Ok(())
        }
        (Some(existing), Some(new)) if *existing == new => Ok(()),
        (Some(TurnMetadataOverride::Set(_)), Some(TurnMetadataOverride::Set(_))) => {
            Err(TurnMetadataMergeConflict {
                field,
                reason: "two inputs in one batch set distinct scalar overrides",
            })
        }
        (Some(_), Some(_)) => Err(TurnMetadataMergeConflict {
            field,
            reason: "one input sets the field while another clears it",
        }),
    }
}

mod duration_seconds {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S: Serializer>(value: &Duration, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_u64(value.as_secs())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Duration, D::Error> {
        let secs = u64::deserialize(de)?;
        Ok(Duration::from_secs(secs))
    }
}

/// An input staged for application at a run boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StagedRunInput {
    /// When to apply this input.
    pub boundary: RunApplyBoundary,
    /// Conversation mutations to apply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appends: Vec<ConversationAppend>,
    /// Input IDs contributing to this staged input (opaque to core).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contributing_input_ids: Vec<InputId>,
    /// Optional turn semantics that must survive crash recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_metadata: Option<RuntimeTurnMetadata>,
}

/// The ONLY type core receives from the runtime layer for run execution.
///
/// This is the complete interface between the runtime control-plane and core.
/// Core does not know about Input, InputState, PolicyDecision, or any
/// runtime-layer types. It only sees this.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "primitive_type", rename_all = "snake_case")]
// StagedInput is intentionally large — it carries the full
// RuntimeTurnMetadata (model/provider/auth_binding overrides,
// rendering metadata, skill refs, etc.). Boxing would force an
// allocation on every input construction, which is in the hot path.
#[allow(clippy::large_enum_variant)]
pub enum RunPrimitive {
    /// Apply conversation mutations at a boundary.
    StagedInput(StagedRunInput),
    /// Inject content immediately (no boundary required).
    ImmediateAppend(ConversationAppend),
}

impl RunPrimitive {
    /// Get all contributing input IDs (if any).
    pub fn contributing_input_ids(&self) -> &[InputId] {
        match self {
            RunPrimitive::StagedInput(staged) => &staged.contributing_input_ids,
            RunPrimitive::ImmediateAppend(_) => &[],
        }
    }

    pub fn turn_metadata(&self) -> Option<&RuntimeTurnMetadata> {
        match self {
            RunPrimitive::StagedInput(staged) => staged.turn_metadata.as_ref(),
            RunPrimitive::ImmediateAppend(_) => None,
        }
    }

    /// Extract content input from this primitive's conversation appends.
    ///
    /// Consolidates the 5 near-identical `extract_prompt` / `extract_runtime_prompt`
    /// functions that were duplicated across RPC, REST, MCP, mob, and CLI surfaces.
    pub fn extract_content_input(&self) -> crate::types::ContentInput {
        match self {
            RunPrimitive::StagedInput(staged) => {
                content_input_from_conversation_appends(&staged.appends)
            }
            RunPrimitive::ImmediateAppend(append) => {
                content_input_from_core_renderable(&append.content)
            }
        }
    }

    /// Project this primitive into provider-visible input.
    ///
    /// Unlike [`RunPrimitive::extract_content_input`], this is allowed to
    /// render typed runtime-authored notices into model text. The rendered text
    /// is an internal provider projection only; transcript persistence remains
    /// typed `SystemNotice` content.
    pub fn model_projection_content_input(&self) -> crate::types::ContentInput {
        match self {
            RunPrimitive::StagedInput(staged) => {
                model_projection_content_input_from_conversation_appends(&staged.appends)
            }
            RunPrimitive::ImmediateAppend(append) => {
                model_projection_content_input_from_core_renderable(&append.content)
            }
        }
    }

    /// Runtime-authored transcript appends carried by this primitive.
    ///
    /// Provider prompt text is derived separately; these appends remain the
    /// durable authorship source for transcript persistence.
    pub fn typed_turn_appends(&self) -> Vec<ConversationAppend> {
        match self {
            RunPrimitive::StagedInput(staged) => staged.appends.clone(),
            RunPrimitive::ImmediateAppend(append) => vec![append.clone()],
        }
    }

    /// Host-attached injected-context entries carried by this primitive's
    /// appends, projected back to content inputs in delivery order.
    ///
    /// Used when a surface re-lowers the primitive through a direct
    /// `StartTurnRequest` (deferred-session promotion) and must move the
    /// injected context onto the request's typed carrier instead of the
    /// cleared appends.
    pub fn injected_context_content_inputs(&self) -> Vec<crate::types::ContentInput> {
        match self {
            RunPrimitive::StagedInput(staged) => staged
                .appends
                .iter()
                .filter(|append| append.role == ConversationAppendRole::InjectedContext)
                .map(|append| content_input_from_core_renderable(&append.content))
                .collect(),
            RunPrimitive::ImmediateAppend(append)
                if append.role == ConversationAppendRole::InjectedContext =>
            {
                vec![content_input_from_core_renderable(&append.content)]
            }
            RunPrimitive::ImmediateAppend(_) => Vec::new(),
        }
    }

    /// Return the canonical runtime apply boundary for this primitive.
    pub fn apply_boundary(&self) -> RunApplyBoundary {
        match self {
            RunPrimitive::StagedInput(staged) => staged.boundary,
            RunPrimitive::ImmediateAppend(_) => RunApplyBoundary::Immediate,
        }
    }

    pub fn peer_response_terminal_apply_intent(&self) -> Option<PeerResponseTerminalApplyIntent> {
        self.turn_metadata()
            .and_then(|metadata| metadata.peer_response_terminal_apply_intent)
    }

    pub fn is_peer_response_terminal_notice_and_run(&self) -> bool {
        matches!(
            self.peer_response_terminal_apply_intent(),
            Some(PeerResponseTerminalApplyIntent::AppendContentAndRun)
        )
    }

    pub fn peer_response_terminal_apply_intent_violation(&self) -> Option<&'static str> {
        if !self.is_peer_response_terminal_notice_and_run() {
            return None;
        }

        let RunPrimitive::StagedInput(staged) = self else {
            return Some("terminal peer-response apply intent requires a staged primitive");
        };
        if staged.boundary != RunApplyBoundary::RunStart {
            return Some("terminal peer-response apply intent requires RunStart boundary");
        }
        let notice_count = staged
            .appends
            .iter()
            .filter(|append| append.role == ConversationAppendRole::SystemNotice)
            .count();
        if notice_count != 1 {
            return Some(
                "terminal peer-response apply intent requires exactly one SystemNotice append",
            );
        }
        if staged
            .turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.execution_kind)
            != Some(RuntimeExecutionKind::ContentTurn)
        {
            return Some("terminal peer-response apply intent requires ContentTurn execution kind");
        }
        None
    }
}

pub fn content_input_from_conversation_appends(
    appends: &[ConversationAppend],
) -> crate::types::ContentInput {
    let mut all_blocks = Vec::new();
    for append in appends {
        // Injected context is delivered ALONGSIDE the turn's boundary
        // content, never inside it: those appends materialize as separate
        // typed transcript messages. Folding them into the extracted prompt
        // would bake the ambient context into the user message (and
        // double-deliver it wherever the extraction is re-lowered).
        if matches!(
            append.role,
            ConversationAppendRole::InjectedContext | ConversationAppendRole::System
        ) {
            continue;
        }
        append_content_blocks(&append.content, &mut all_blocks);
    }
    content_input_from_blocks(all_blocks)
}

pub fn model_projection_content_input_from_conversation_appends(
    appends: &[ConversationAppend],
) -> crate::types::ContentInput {
    let mut all_blocks = Vec::new();
    for append in appends {
        append_model_projection_blocks(&append.content, &mut all_blocks);
    }
    content_input_from_blocks(all_blocks)
}

fn content_input_from_core_renderable(content: &CoreRenderable) -> crate::types::ContentInput {
    let mut all_blocks = Vec::new();
    append_content_blocks(content, &mut all_blocks);
    content_input_from_blocks(all_blocks)
}

fn model_projection_content_input_from_core_renderable(
    content: &CoreRenderable,
) -> crate::types::ContentInput {
    let mut all_blocks = Vec::new();
    append_model_projection_blocks(content, &mut all_blocks);
    content_input_from_blocks(all_blocks)
}

fn append_content_blocks(
    content: &CoreRenderable,
    all_blocks: &mut Vec<crate::types::ContentBlock>,
) {
    use crate::types::ContentBlock;
    match content {
        CoreRenderable::Text { text } => {
            all_blocks.push(ContentBlock::Text { text: text.clone() });
        }
        CoreRenderable::Blocks { blocks } => {
            all_blocks.extend(blocks.iter().cloned());
        }
        CoreRenderable::SystemNotice { .. } => {}
        _ => {}
    }
}

fn append_model_projection_blocks(
    content: &CoreRenderable,
    all_blocks: &mut Vec<crate::types::ContentBlock>,
) {
    use crate::types::{ContentBlock, SystemNoticeMessage};
    match content {
        CoreRenderable::SystemNotice { kind, body, blocks } => {
            let projection = SystemNoticeMessage::with_blocks(*kind, body.clone(), blocks.clone())
                .model_projection_lead_text();
            if !projection.trim().is_empty() {
                all_blocks.push(ContentBlock::Text { text: projection });
            }
            append_system_notice_media_blocks(blocks, all_blocks);
        }
        _ => append_content_blocks(content, all_blocks),
    }
}

fn append_system_notice_media_blocks(
    blocks: &[SystemNoticeBlock],
    all_blocks: &mut Vec<crate::types::ContentBlock>,
) {
    for block in blocks {
        match block {
            SystemNoticeBlock::Comms { content, .. }
            | SystemNoticeBlock::ExternalEvent { content, .. }
            | SystemNoticeBlock::RuntimeNotice { content, .. } => {
                if block.content_follows_notice_text() {
                    // Runtime notice content and comms response blocks follow
                    // the notice text in their own order, each block once.
                    all_blocks.extend(content.iter().cloned());
                } else {
                    // The content's text is part of the notice text; only its
                    // media follows it.
                    all_blocks.extend(
                        content
                            .iter()
                            .filter(|block| {
                                matches!(
                                    block,
                                    crate::types::ContentBlock::Image { .. }
                                        | crate::types::ContentBlock::Video { .. }
                                )
                            })
                            .cloned(),
                    );
                }
            }
            _ => {}
        }
    }
}

fn content_input_from_blocks(
    all_blocks: Vec<crate::types::ContentBlock>,
) -> crate::types::ContentInput {
    use crate::types::{ContentBlock, ContentInput};
    if all_blocks.is_empty() {
        ContentInput::Text(String::new())
    } else if all_blocks.len() == 1 {
        if let ContentBlock::Text { text } = &all_blocks[0] {
            ContentInput::Text(text.clone())
        } else {
            ContentInput::Blocks(all_blocks)
        }
    } else {
        ContentInput::Blocks(all_blocks)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn turn_request_context_rejects_empty_and_preserves_exact_text() {
        assert!(TurnRequestContext::new("").is_err());
        assert!(serde_json::from_str::<TurnRequestContext>("\"\"").is_err());

        let exact = " \n\tregenerated facts\u{00a0} ";
        let context = TurnRequestContext::new(exact).expect("non-empty exact context");
        assert_eq!(context.as_str(), exact);
        assert_eq!(
            serde_json::to_string(&context).expect("serialize exact context"),
            serde_json::to_string(exact).expect("serialize exact fixture")
        );
    }

    #[test]
    fn run_apply_boundary_serde_roundtrip() {
        for boundary in [
            RunApplyBoundary::Immediate,
            RunApplyBoundary::RunStart,
            RunApplyBoundary::RunCheckpoint,
        ] {
            let json = serde_json::to_value(boundary).unwrap();
            let parsed: RunApplyBoundary = serde_json::from_value(json).unwrap();
            assert_eq!(boundary, parsed);
        }
    }

    #[test]
    fn core_renderable_text_serde() {
        let r = CoreRenderable::Text {
            text: "hello".into(),
        };
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["type"], "text");
        assert_eq!(json["text"], "hello");
        let parsed: CoreRenderable = serde_json::from_value(json).unwrap();
        assert_eq!(r, parsed);
    }

    #[test]
    fn core_renderable_json_serde() {
        let r = CoreRenderable::Json {
            value: serde_json::json!({"key": "val"}),
        };
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["type"], "json");
        let parsed: CoreRenderable = serde_json::from_value(json).unwrap();
        assert_eq!(r, parsed);
    }

    // --- extract_content_input tests ---

    fn make_staged(appends: Vec<ConversationAppend>) -> RunPrimitive {
        RunPrimitive::StagedInput(StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends,
            contributing_input_ids: vec![],
            turn_metadata: None,
        })
    }

    #[test]
    fn extract_content_from_staged_text() {
        let p = make_staged(vec![ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::User,
            identity: None,
            content: CoreRenderable::Text {
                text: "hello".into(),
            },
        }]);
        assert_eq!(
            p.extract_content_input(),
            crate::types::ContentInput::Text("hello".into())
        );
    }

    #[test]
    fn extract_content_from_staged_blocks() {
        let p = make_staged(vec![ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::User,
            identity: None,
            content: CoreRenderable::Blocks {
                blocks: vec![
                    crate::types::ContentBlock::Text { text: "a".into() },
                    crate::types::ContentBlock::Text { text: "b".into() },
                ],
            },
        }]);
        let result = p.extract_content_input();
        assert!(
            matches!(&result, crate::types::ContentInput::Blocks(blocks) if blocks.len() == 2),
            "expected Blocks with 2 elements, got {result:?}"
        );
    }

    #[test]
    fn extract_content_from_staged_empty() {
        let p = make_staged(vec![]);
        assert_eq!(
            p.extract_content_input(),
            crate::types::ContentInput::Text(String::new())
        );
    }

    #[test]
    fn extract_content_single_text_block_collapses() {
        let p = make_staged(vec![ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::User,
            identity: None,
            content: CoreRenderable::Blocks {
                blocks: vec![crate::types::ContentBlock::Text {
                    text: "single".into(),
                }],
            },
        }]);
        assert_eq!(
            p.extract_content_input(),
            crate::types::ContentInput::Text("single".into())
        );
    }

    #[test]
    fn system_notice_append_does_not_leak_projection_into_operator_prompt() {
        let append = ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            identity: None,
            content: CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::Comms,
                body: Some("Peer request: checksum_token".to_string()),
                blocks: vec![SystemNoticeBlock::Comms {
                    kind: crate::types::CommsNoticeKind::Request,
                    direction: crate::types::SystemNoticeDirection::Incoming,
                    peer: Some(crate::types::SystemNoticePeer {
                        id: crate::comms::PeerId::new(),
                        display_name: Some("worker-1".to_string()),
                    }),
                    sender_taint: None,
                    request_id: Some(crate::time_compat::new_uuid_v7().to_string()),
                    intent: Some("checksum_token".to_string()),
                    status: None,
                    summary: Some("Peer request: checksum_token".to_string()),
                    payload: None,
                    content: vec![crate::types::ContentBlock::Text {
                        text: "What is the token?".to_string(),
                    }],
                    delivery_id: None,
                    in_reply_to: None,
                }],
            },
        };
        let p = make_staged(vec![append.clone()]);

        assert_eq!(p.typed_turn_appends(), vec![append]);
        assert_eq!(
            p.extract_content_input(),
            crate::types::ContentInput::Text(String::new())
        );
        let projection = p.model_projection_content_input().text_content();
        assert!(projection.contains("Peer request"));
        assert!(projection.contains("checksum_token"));
        assert!(projection.contains("What is the token?"));
    }

    #[test]
    fn system_notice_media_remains_typed_notice_not_operator_prompt() {
        let image = crate::types::ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: crate::types::ImageData::Inline {
                data: "aW1hZ2U=".to_string(),
            },
        };
        let p = make_staged(vec![ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            identity: None,
            content: CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::ExternalEvent,
                body: Some("External event".to_string()),
                blocks: vec![SystemNoticeBlock::ExternalEvent {
                    source: "webhook".to_string(),
                    event_type: "image".to_string(),
                    summary: Some("Webhook image".to_string()),
                    body: Some("Do not inject this prose".to_string()),
                    payload: None,
                    content: vec![
                        crate::types::ContentBlock::Text {
                            text: "Do not inject this text".to_string(),
                        },
                        image,
                    ],
                }],
            },
        }]);

        assert_eq!(
            p.extract_content_input(),
            crate::types::ContentInput::Text(String::new())
        );
        match p.model_projection_content_input() {
            crate::types::ContentInput::Blocks(blocks) => {
                assert!(blocks.iter().any(|block| matches!(
                    block,
                    crate::types::ContentBlock::Text { text }
                        if text.contains("Do not inject this prose")
                            && text.contains("Do not inject this text")
                )));
                assert!(
                    blocks
                        .iter()
                        .any(|block| matches!(block, crate::types::ContentBlock::Image { .. }))
                );
            }
            other => panic!("expected typed notice projection with media blocks, got {other:?}"),
        }
    }

    #[test]
    fn comms_response_blocks_project_once() {
        let block =
            crate::types::ContentBlock::structured(&serde_json::json!({"block_marker_z9": 2}))
                .expect("structured response block");
        let p = make_staged(vec![ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            identity: None,
            content: CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::Comms,
                body: None,
                blocks: vec![SystemNoticeBlock::Comms {
                    kind: crate::types::CommsNoticeKind::ResponseTerminal,
                    direction: crate::types::SystemNoticeDirection::Incoming,
                    peer: Some(crate::types::SystemNoticePeer {
                        id: crate::comms::PeerId::new(),
                        display_name: Some("operator".to_string()),
                    }),
                    sender_taint: None,
                    request_id: Some("request-7".to_string()),
                    intent: None,
                    status: Some("completed".to_string()),
                    summary: None,
                    payload: Some(serde_json::json!({"result_marker_q7": true})),
                    content: vec![block.clone()],
                    delivery_id: None,
                    in_reply_to: None,
                }],
            },
        }]);

        let crate::types::ContentInput::Blocks(blocks) = p.model_projection_content_input() else {
            panic!("a notice with a structured block projects as blocks");
        };
        assert_eq!(
            blocks.len(),
            2,
            "the notice text, then the block: {blocks:?}"
        );
        assert!(matches!(
            &blocks[0],
            crate::types::ContentBlock::Text { text }
                if text.matches("result_marker_q7").count() == 1
                    && !text.contains("block_marker_z9")
        ));
        assert_eq!(blocks[1], block, "the response block, once");
    }

    #[test]
    fn runtime_notice_content_projects_in_order_once() {
        let image = |data: &str| crate::types::ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: crate::types::ImageData::Inline {
                data: data.to_string(),
            },
        };
        let content = vec![
            crate::types::ContentBlock::Text {
                text: "first".to_string(),
            },
            image("aW1hZ2Ux"),
            crate::types::ContentBlock::Text {
                text: "second".to_string(),
            },
            image("aW1hZ2Uy"),
            crate::types::ContentBlock::structured(&serde_json::json!({"rows": 2}))
                .expect("structured"),
        ];
        let p = make_staged(vec![ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            identity: None,
            content: CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::Generic,
                body: Some("Correlated outcome".to_string()),
                blocks: vec![SystemNoticeBlock::RuntimeNotice {
                    category: "consent_attempt".to_string(),
                    detail: Some("call-1".to_string()),
                    payload: None,
                    content: content.clone(),
                }],
            },
        }]);

        let mut expected = vec![crate::types::ContentBlock::Text {
            text: "Correlated outcome\ncall-1".to_string(),
        }];
        expected.extend(content);
        assert_eq!(
            p.model_projection_content_input(),
            crate::types::ContentInput::Blocks(expected),
            "the notice text, then its content in order, each block once"
        );
    }

    #[test]
    fn terminal_peer_response_notice_and_run_needs_no_context_sidecar() {
        let p = RunPrimitive::StagedInput(StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends: vec![ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::SystemNotice,
                identity: None,
                content: CoreRenderable::SystemNotice {
                    kind: SystemNoticeKind::Comms,
                    body: Some("Peer terminal response: done".into()),
                    blocks: Vec::new(),
                },
            }],
            contributing_input_ids: vec![InputId::new()],
            turn_metadata: Some(RuntimeTurnMetadata {
                execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                peer_response_terminal_apply_intent: Some(
                    PeerResponseTerminalApplyIntent::AppendContentAndRun,
                ),
                ..Default::default()
            }),
        });

        assert!(p.is_peer_response_terminal_notice_and_run());
        assert_eq!(p.peer_response_terminal_apply_intent_violation(), None);
    }

    #[test]
    fn terminal_peer_response_notice_can_accompany_conversation_append() {
        let p = RunPrimitive::StagedInput(StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends: vec![
                ConversationAppend {
                    runtime_source: None,
                    role: ConversationAppendRole::User,
                    identity: None,
                    content: CoreRenderable::Blocks {
                        blocks: vec![crate::types::ContentBlock::Text {
                            text: "Peer terminal response: done".into(),
                        }],
                    },
                },
                ConversationAppend {
                    runtime_source: None,
                    role: ConversationAppendRole::SystemNotice,
                    identity: None,
                    content: CoreRenderable::SystemNotice {
                        kind: SystemNoticeKind::Comms,
                        body: Some("Peer terminal response: done".into()),
                        blocks: Vec::new(),
                    },
                },
            ],
            contributing_input_ids: vec![InputId::new()],
            turn_metadata: Some(RuntimeTurnMetadata {
                execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                peer_response_terminal_apply_intent: Some(
                    PeerResponseTerminalApplyIntent::AppendContentAndRun,
                ),
                ..Default::default()
            }),
        });

        assert!(p.is_peer_response_terminal_notice_and_run());
        assert_eq!(p.peer_response_terminal_apply_intent_violation(), None);
    }

    #[test]
    fn core_renderable_reference_serde() {
        let r = CoreRenderable::Reference {
            uri: "file:///tmp/a.txt".into(),
            label: Some("a file".into()),
        };
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["type"], "reference");
        let parsed: CoreRenderable = serde_json::from_value(json).unwrap();
        assert_eq!(r, parsed);
    }

    #[test]
    fn execution_kind_serde_round_trip() {
        for kind in [
            RuntimeExecutionKind::ContentTurn,
            RuntimeExecutionKind::ResumePending,
            RuntimeExecutionKind::ResumeRun,
        ] {
            let json = serde_json::to_value(kind).unwrap();
            let parsed: RuntimeExecutionKind = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(kind, parsed);
        }
        // Verify snake_case naming
        assert_eq!(
            serde_json::to_value(RuntimeExecutionKind::ContentTurn).unwrap(),
            serde_json::Value::String("content_turn".into())
        );
        assert_eq!(
            serde_json::to_value(RuntimeExecutionKind::ResumePending).unwrap(),
            serde_json::Value::String("resume_pending".into())
        );
        assert_eq!(
            serde_json::to_value(RuntimeExecutionKind::ResumeRun).unwrap(),
            serde_json::Value::String("resume_run".into())
        );
    }

    #[test]
    fn turn_metadata_execution_kind_defaults_to_none() {
        let meta = RuntimeTurnMetadata::default();
        assert_eq!(meta.execution_kind, None);
    }

    #[test]
    fn turn_metadata_execution_kind_round_trips() {
        let meta = RuntimeTurnMetadata {
            execution_kind: Some(RuntimeExecutionKind::ContentTurn),
            ..Default::default()
        };
        let json = serde_json::to_value(&meta).unwrap();
        assert_eq!(json["execution_kind"], "content_turn");
        let parsed: RuntimeTurnMetadata = serde_json::from_value(json).unwrap();
        assert_eq!(
            parsed.execution_kind,
            Some(RuntimeExecutionKind::ContentTurn)
        );
    }

    #[test]
    fn turn_metadata_without_execution_kind_deserializes() {
        // Backward compat: old payloads without execution_kind deserialize to None
        let json = serde_json::json!({});
        let parsed: RuntimeTurnMetadata = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.execution_kind, None);
    }

    #[test]
    fn turn_metadata_system_prompts_round_trip_merge_and_preserve_order() {
        let mut metadata = RuntimeTurnMetadata {
            system_prompts: vec!["first".into()],
            ..Default::default()
        };
        metadata
            .merge(RuntimeTurnMetadata {
                system_prompts: vec!["second".into(), "third".into()],
                ..Default::default()
            })
            .expect("ordered System prompt merge");
        assert_eq!(metadata.system_prompts, ["first", "second", "third"]);
        let json = serde_json::to_value(&metadata).expect("serialize metadata");
        assert_eq!(
            serde_json::from_value::<RuntimeTurnMetadata>(json).expect("parse metadata"),
            metadata
        );
    }
    #[test]
    fn turn_metadata_internal_steer_contexts_merge_in_order_and_stay_off_wire() {
        let context = |text| TurnRequestContext::new(text).expect("non-empty context");
        let mut metadata = RuntimeTurnMetadata {
            transient_turn_context: Some(context("caller")),
            transient_turn_context_appends: vec![context("steer one")],
            ..Default::default()
        };
        metadata
            .merge(RuntimeTurnMetadata {
                transient_turn_context_appends: vec![context("steer two")],
                ..Default::default()
            })
            .expect("ordered internal append merge");
        assert_eq!(
            metadata
                .transient_turn_context_appends
                .iter()
                .map(TurnRequestContext::as_str)
                .collect::<Vec<_>>(),
            ["steer one", "steer two"]
        );
        let json = serde_json::to_value(&metadata).expect("serialize metadata");
        assert_eq!(json["transient_turn_context"], "caller");
        assert!(json.get("transient_turn_context_appends").is_none());
    }
    /// Request-only context lives in this process only: serialization (a
    /// stored input, a wire value) never carries it, a round trip drops it,
    /// and serialized metadata cannot install it.
    #[test]
    fn request_only_context_is_never_serialized() {
        let context = |text| TurnRequestContext::new(text).expect("non-empty context");
        let metadata = RuntimeTurnMetadata {
            transient_turn_context: Some(context("caller")),
            request_only_context: vec![context("operator section")],
            ..Default::default()
        };
        let json = serde_json::to_value(&metadata).expect("serialize metadata");
        assert!(
            json.get("request_only_context").is_none(),
            "a serialized carrier never holds request-only context: {json}"
        );
        let round_trip =
            serde_json::from_value::<RuntimeTurnMetadata>(json).expect("parse metadata");
        assert!(round_trip.request_only_context.is_empty());
        assert_eq!(
            round_trip.transient_turn_context,
            Some(context("caller")),
            "the serialized fields survive the round trip"
        );
        assert!(
            serde_json::from_value::<RuntimeTurnMetadata>(serde_json::json!({
                "request_only_context": ["installed from outside"]
            }))
            .is_err(),
            "serialized metadata cannot install request-only context"
        );
    }
    /// A turn's request context is a person's own memory or a caller's own
    /// context: `Debug` never prints its text, so a `{:?}` of it or of a
    /// carrier (a tracing field, an error message) cannot write it to a log.
    #[test]
    fn request_only_context_debug_never_prints_its_text() {
        let context = TurnRequestContext::new("operator section text").expect("non-empty context");
        let metadata = RuntimeTurnMetadata {
            transient_turn_context: Some(context.clone()),
            request_only_context: vec![context.clone()],
            ..Default::default()
        };
        for rendered in [
            format!("{context:?}"),
            format!("{metadata:?}"),
            format!("{metadata:#?}"),
        ] {
            assert!(
                !rendered.contains("operator section text"),
                "Debug never prints a request context's text: {rendered}"
            );
        }
        assert!(
            format!("{context:?}").starts_with("TurnRequestContext("),
            "Debug still names the value"
        );
    }
    /// A batch merge accumulates request-only context as distinct values in
    /// order, and request-only context never keeps an input from joining a
    /// running turn (it writes no row).
    #[test]
    fn request_only_context_merges_distinct_values_and_never_blocks_a_join() {
        let context = |text| TurnRequestContext::new(text).expect("non-empty context");
        let mut metadata = RuntimeTurnMetadata {
            request_only_context: vec![context("first section")],
            ..Default::default()
        };
        metadata
            .merge(RuntimeTurnMetadata {
                request_only_context: vec![context("first section"), context("second section")],
                ..Default::default()
            })
            .expect("request-only context never conflicts");
        assert_eq!(
            metadata
                .request_only_context
                .iter()
                .map(TurnRequestContext::as_str)
                .collect::<Vec<_>>(),
            ["first section", "second section"],
            "distinct values accumulate in order"
        );
        let joining = RuntimeTurnMetadata {
            handling_mode: Some(HandlingMode::Steer),
            request_only_context: vec![context("first section")],
            ..Default::default()
        };
        assert!(joining.joins_running_turn());
        assert!(!joining.is_empty());
    }
    #[test]
    fn conversation_append_role_serde() {
        for role in [
            ConversationAppendRole::System,
            ConversationAppendRole::User,
            ConversationAppendRole::Assistant,
            ConversationAppendRole::SystemNotice,
            ConversationAppendRole::Tool,
            ConversationAppendRole::InjectedContext,
        ] {
            let json = serde_json::to_value(role).unwrap();
            let parsed: ConversationAppendRole = serde_json::from_value(json).unwrap();
            assert_eq!(role, parsed);
        }
    }
    #[test]
    fn conversation_append_role_injected_context_is_snake_case() {
        assert_eq!(
            serde_json::to_value(ConversationAppendRole::InjectedContext).unwrap(),
            serde_json::json!("injected_context"),
        );
    }

    #[test]
    fn runtime_append_source_is_clone_only_and_cannot_be_deserialized() {
        let source = RuntimeAppendSource {
            input_id: InputId::new(),
            append_ordinal: 2,
        };
        let append = ConversationAppend {
            role: ConversationAppendRole::SystemNotice,
            content: CoreRenderable::text("notice"),
            identity: None,
            runtime_source: Some(source.clone()),
        };
        let mut wire = serde_json::to_value(append.clone()).unwrap();
        assert_eq!(append.runtime_source, Some(source));
        assert!(wire.get("runtime_source").is_none());
        wire["runtime_source"] =
            serde_json::json!({"input_id": InputId::new(), "append_ordinal": 999});
        let decoded: ConversationAppend = serde_json::from_value(wire).unwrap();
        assert!(
            decoded.runtime_source.is_none(),
            "caller JSON cannot supply runtime provenance"
        );
        assert_eq!(decoded.role, append.role);
        assert_eq!(decoded.content, append.content);
    }

    #[test]
    fn conversation_append_serde() {
        let append = ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::User,
            identity: None,
            content: CoreRenderable::Text {
                text: "hello".into(),
            },
        };
        let json = serde_json::to_value(&append).unwrap();
        let parsed: ConversationAppend = serde_json::from_value(json).unwrap();
        assert_eq!(append, parsed);
    }
    #[test]
    fn staged_run_input_serde() {
        let staged = StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends: vec![ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::User,
                identity: None,
                content: CoreRenderable::Text {
                    text: "prompt".into(),
                },
            }],
            contributing_input_ids: vec![InputId::new()],
            turn_metadata: Some(RuntimeTurnMetadata {
                keep_alive: Some(KeepAliveDirective::Enable(KeepAlivePolicy {
                    ttl: std::time::Duration::from_secs(30),
                    policy: KeepAliveMode::Pinned,
                })),
                ..Default::default()
            }),
        };
        let json = serde_json::to_value(&staged).unwrap();
        let parsed: StagedRunInput = serde_json::from_value(json).unwrap();
        assert_eq!(staged, parsed);
    }
    /// Dogma K13: the per-turn keep-alive carrier must represent the full
    /// tri-state. `Disable` must survive serde round-trips distinctly from
    /// both `Enable` and absence (`Preserve`).
    #[test]
    fn keep_alive_directive_tri_state_round_trip() {
        let disable = RuntimeTurnMetadata {
            keep_alive: Some(KeepAliveDirective::Disable),
            ..Default::default()
        };
        let json = serde_json::to_value(&disable).unwrap();
        let parsed: RuntimeTurnMetadata = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.keep_alive, Some(KeepAliveDirective::Disable));
        assert!(!parsed.is_empty(), "explicit Disable is not empty metadata");
        let enable = RuntimeTurnMetadata {
            keep_alive: Some(KeepAliveDirective::Enable(KeepAlivePolicy {
                ttl: std::time::Duration::from_secs(30),
                policy: KeepAliveMode::Pinned,
            })),
            ..Default::default()
        };
        let json = serde_json::to_value(&enable).unwrap();
        let parsed: RuntimeTurnMetadata = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.keep_alive, enable.keep_alive);
        assert_ne!(parsed.keep_alive, Some(KeepAliveDirective::Disable));
    }
    #[test]
    fn run_primitive_staged_input_serde() {
        let primitive = RunPrimitive::StagedInput(StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends: vec![],
            contributing_input_ids: vec![InputId::new(), InputId::new()],
            turn_metadata: None,
        });
        let json = serde_json::to_value(&primitive).unwrap();
        assert_eq!(json["primitive_type"], "staged_input");
        let parsed: RunPrimitive = serde_json::from_value(json).unwrap();
        assert_eq!(primitive, parsed);
    }
    #[test]
    fn run_primitive_immediate_append_serde() {
        let primitive = RunPrimitive::ImmediateAppend(ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            identity: None,
            content: CoreRenderable::Text {
                text: "notice".into(),
            },
        });
        let json = serde_json::to_value(&primitive).unwrap();
        assert_eq!(json["primitive_type"], "immediate_append");
        let parsed: RunPrimitive = serde_json::from_value(json).unwrap();
        assert_eq!(primitive, parsed);
    }
    #[test]
    fn run_primitive_contributing_input_ids() {
        let ids = vec![InputId::new(), InputId::new()];
        let primitive = RunPrimitive::StagedInput(StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends: vec![],
            contributing_input_ids: ids.clone(),
            turn_metadata: None,
        });
        assert_eq!(primitive.contributing_input_ids(), &ids);
        let immediate = RunPrimitive::ImmediateAppend(ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::User,
            identity: None,
            content: CoreRenderable::Text { text: "hi".into() },
        });
        assert!(immediate.contributing_input_ids().is_empty());
    }
    /// K2 invariant: the per-turn effective params come from a typed
    /// field-wise merge on the carrier — explicit overrides win, build-derived
    /// tool defaults fill unset slots, and nothing round-trips through JSON.
    #[test]
    fn carrier_effective_params_typed_fieldwise_merge() {
        let carrier = ProviderParamsCarrier {
            params: ProviderParamsOverride {
                temperature: Some(0.3),
                provider_tag: Some(ProviderTag::Anthropic(AnthropicProviderTag {
                    effort: Some(AnthropicEffort::High),
                    cache_control: Some(AnthropicCacheControlPolicy::Disabled),
                    ..Default::default()
                })),
                ..Default::default()
            },
            tool_defaults: Some(ProviderTag::Anthropic(AnthropicProviderTag {
                effort: Some(AnthropicEffort::Low),
                cache_control: Some(AnthropicCacheControlPolicy::SystemPrefix),
                web_search: Some(OpaqueProviderBody::from_value(
                    &serde_json::json!({"type": "web_search_20250305"}),
                )),
                ..Default::default()
            })),
        };
        let effective = carrier.effective_params().expect("merge succeeds");
        assert_eq!(effective.temperature, Some(0.3));
        let Some(ProviderTag::Anthropic(tag)) = effective.provider_tag else {
            panic!("anthropic tag expected");
        };
        // Explicit knob wins over the default.
        assert_eq!(tag.effort, Some(AnthropicEffort::High));
        assert_eq!(
            tag.cache_control,
            Some(AnthropicCacheControlPolicy::Disabled)
        );
        // Unset slot is filled from the build-derived default.
        assert_eq!(
            tag.web_search,
            Some(OpaqueProviderBody::from_value(
                &serde_json::json!({"type": "web_search_20250305"})
            ))
        );
    }
    /// A profile-carried Anthropic `cache_ttl` must survive a per-turn tag
    /// merge exactly like `cache_control` does: the explicit side wins when
    /// set, and an unset side is filled from the defaults.
    #[test]
    fn anthropic_tag_merge_fills_cache_ttl_from_defaults() {
        let profile = ProviderTag::Anthropic(AnthropicProviderTag {
            cache_control: Some(AnthropicCacheControlPolicy::SystemPrefix),
            cache_ttl: Some(AnthropicCacheTtl::OneHour),
            ..Default::default()
        });

        let mut turn = ProviderTag::Anthropic(AnthropicProviderTag {
            effort: Some(AnthropicEffort::High),
            ..Default::default()
        });
        turn.merge_missing_from(&profile)
            .expect("same provider family merges");
        let ProviderTag::Anthropic(merged) = turn else {
            panic!("anthropic tag expected");
        };
        assert_eq!(merged.effort, Some(AnthropicEffort::High));
        assert_eq!(
            merged.cache_control,
            Some(AnthropicCacheControlPolicy::SystemPrefix)
        );
        assert_eq!(
            merged.cache_ttl,
            Some(AnthropicCacheTtl::OneHour),
            "an unset per-turn cache_ttl is filled from the profile"
        );

        let mut explicit = ProviderTag::Anthropic(AnthropicProviderTag {
            cache_ttl: Some(AnthropicCacheTtl::FiveMinutes),
            ..Default::default()
        });
        explicit
            .merge_missing_from(&profile)
            .expect("same provider family merges");
        let ProviderTag::Anthropic(explicit) = explicit else {
            panic!("anthropic tag expected");
        };
        assert_eq!(
            explicit.cache_ttl,
            Some(AnthropicCacheTtl::FiveMinutes),
            "an explicit per-turn cache_ttl wins over the profile"
        );
    }

    /// Clearing the build-derived defaults out of a merged tag leaves exactly
    /// the knobs the caller set: a value equal to the default is cleared, a
    /// value that differs from it survives, and a nested cache-options slot
    /// that only held defaults disappears.
    #[test]
    fn clear_matching_defaults_is_the_inverse_of_the_default_merge() {
        let defaults = ProviderTag::OpenAi(OpenAiProviderTag {
            prompt_cache_enabled: Some(true),
            prompt_cache_key: Some("meerkat:profile:openai:gpt-6-astra".into()),
            prompt_cache_options: Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Implicit),
                ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
            }),
            ..Default::default()
        });

        let mut merged = ProviderTag::OpenAi(OpenAiProviderTag::default());
        merged
            .merge_missing_from(&defaults)
            .expect("same provider family merges");
        merged.clear_matching_defaults(&defaults);
        assert_eq!(merged, ProviderTag::OpenAi(OpenAiProviderTag::default()));

        let mut explicit = ProviderTag::OpenAi(OpenAiProviderTag {
            seed: Some(7),
            prompt_cache_key: Some("caller-bucket".into()),
            prompt_cache_options: Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Explicit),
                ttl: None,
            }),
            ..Default::default()
        });
        explicit
            .merge_missing_from(&defaults)
            .expect("same provider family merges");
        explicit.clear_matching_defaults(&defaults);
        assert_eq!(
            explicit,
            ProviderTag::OpenAi(OpenAiProviderTag {
                seed: Some(7),
                prompt_cache_key: Some("caller-bucket".into()),
                prompt_cache_options: Some(OpenAiPromptCacheOptions {
                    mode: Some(OpenAiPromptCacheMode::Explicit),
                    ttl: None,
                }),
                ..Default::default()
            })
        );

        let mut foreign = ProviderTag::Anthropic(AnthropicProviderTag {
            effort: Some(AnthropicEffort::High),
            ..Default::default()
        });
        let before = foreign.clone();
        foreign.clear_matching_defaults(&defaults);
        assert_eq!(foreign, before, "another family shares no defaults");
    }

    /// The resolved marker lives on one request's own copy of the tag: it is
    /// never written to a serialized form, never read from one, and never
    /// taken from a default during a merge.
    #[test]
    fn the_resolved_marker_is_request_local() {
        let marked = OpenAiProviderTag {
            reasoning_effort: Some(ReasoningEffort::High),
            reasoning_effort_resolved: true,
            ..Default::default()
        };
        assert!(!OpenAiProviderTag::default().reasoning_effort_resolved);

        let serialized = serde_json::to_value(&marked).expect("the tag serializes");
        assert_eq!(serialized, serde_json::json!({"reasoning_effort": "high"}));
        let read_back: OpenAiProviderTag =
            serde_json::from_value(serialized).expect("the tag reads back");
        assert!(!read_back.reasoning_effort_resolved);
        assert_eq!(read_back.reasoning_effort, Some(ReasoningEffort::High));

        let via_params = serde_json::to_value(ProviderParamsOverride {
            provider_tag: Some(ProviderTag::OpenAi(marked.clone())),
            ..Default::default()
        })
        .expect("params serialize");
        assert_eq!(
            via_params,
            serde_json::json!({
                "provider_tag": {"provider": "open_ai", "reasoning_effort": "high"}
            })
        );

        assert!(
            serde_json::from_value::<OpenAiProviderTag>(serde_json::json!({
                "reasoning_effort": "high",
                "reasoning_effort_resolved": true
            }))
            .is_err(),
            "a serialized form cannot carry the marker"
        );

        // A default's marker is ignored: the target keeps its own.
        let marked_default = ProviderTag::OpenAi(marked.clone());
        let mut unmarked_target = ProviderTag::OpenAi(OpenAiProviderTag {
            seed: Some(7),
            ..Default::default()
        });
        unmarked_target
            .merge_missing_from(&marked_default)
            .expect("same provider family merges");
        assert_eq!(
            unmarked_target,
            ProviderTag::OpenAi(OpenAiProviderTag {
                seed: Some(7),
                reasoning_effort: Some(ReasoningEffort::High),
                reasoning_effort_resolved: false,
                ..Default::default()
            })
        );

        let unmarked_default = ProviderTag::OpenAi(OpenAiProviderTag {
            seed: Some(7),
            ..Default::default()
        });
        let mut marked_target = ProviderTag::OpenAi(marked.clone());
        marked_target
            .merge_missing_from(&unmarked_default)
            .expect("same provider family merges");
        assert_eq!(
            marked_target,
            ProviderTag::OpenAi(OpenAiProviderTag {
                seed: Some(7),
                reasoning_effort: Some(ReasoningEffort::High),
                reasoning_effort_resolved: true,
                ..Default::default()
            })
        );

        // Clearing build defaults leaves the target's marker alone too.
        let mut cleared = ProviderTag::OpenAi(marked);
        cleared.clear_matching_defaults(&marked_default);
        assert_eq!(
            cleared,
            ProviderTag::OpenAi(OpenAiProviderTag {
                reasoning_effort_resolved: true,
                ..Default::default()
            })
        );
    }

    /// The resolved thinking level of the Gemini tag lives on one request's
    /// own copy: it is never written to a serialized form, never read from
    /// one, and never taken from a default during a merge. The tag's own
    /// thinking level keeps its four values, so `xhigh` still does not parse
    /// there.
    #[test]
    fn the_resolved_thinking_level_is_request_local() {
        use crate::model_profile::capabilities::EffortLevel;

        let resolved = GeminiProviderTag {
            top_k: Some(20),
            resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
            ..Default::default()
        };
        assert_eq!(GeminiProviderTag::default().resolved_thinking_level, None);
        assert_eq!(GeminiResolvedThinkingLevel::Xhigh.as_str(), "xhigh");
        assert_eq!(
            GeminiResolvedThinkingLevel::Xhigh.as_effort_level(),
            EffortLevel::Xhigh
        );

        let serialized = serde_json::to_value(&resolved).expect("the tag serializes");
        assert_eq!(serialized, serde_json::json!({"top_k": 20}));
        let read_back: GeminiProviderTag =
            serde_json::from_value(serialized).expect("the tag reads back");
        assert_eq!(read_back.resolved_thinking_level, None);
        assert_eq!(read_back.top_k, Some(20));

        let params = ProviderParamsOverride {
            provider_tag: Some(ProviderTag::Gemini(resolved.clone())),
            ..Default::default()
        };
        assert!(
            params.sets_reasoning(),
            "a copy that carries the level sets a reasoning knob"
        );
        assert_eq!(
            serde_json::to_value(&params).expect("params serialize"),
            serde_json::json!({"provider_tag": {"provider": "gemini", "top_k": 20}})
        );

        for serialized in [
            serde_json::json!({"resolved_thinking_level": "xhigh"}),
            serde_json::json!({"thinking_level": "xhigh"}),
            serde_json::json!({"thinking": {"thinking_level": "xhigh"}}),
        ] {
            assert!(
                serde_json::from_value::<GeminiProviderTag>(serialized.clone()).is_err(),
                "a serialized form cannot carry the level: {serialized}"
            );
        }

        // A default's level is ignored: the target keeps its own.
        let resolved_default = ProviderTag::Gemini(resolved.clone());
        let mut plain_target = ProviderTag::Gemini(GeminiProviderTag {
            top_p: Some(0.5),
            ..Default::default()
        });
        plain_target
            .merge_missing_from(&resolved_default)
            .expect("same provider family merges");
        assert_eq!(
            plain_target,
            ProviderTag::Gemini(GeminiProviderTag {
                top_p: Some(0.5),
                top_k: Some(20),
                resolved_thinking_level: None,
                ..Default::default()
            })
        );

        let plain_default = ProviderTag::Gemini(GeminiProviderTag {
            top_p: Some(0.5),
            thinking_level: Some(GeminiThinkingLevel::High),
            ..Default::default()
        });
        let mut resolved_target = ProviderTag::Gemini(resolved.clone());
        resolved_target
            .merge_missing_from(&plain_default)
            .expect("same provider family merges");
        assert_eq!(
            resolved_target,
            ProviderTag::Gemini(GeminiProviderTag {
                top_p: Some(0.5),
                top_k: Some(20),
                thinking_level: Some(GeminiThinkingLevel::High),
                resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
                ..Default::default()
            })
        );

        // Clearing build defaults leaves the target's level alone too.
        let mut cleared = ProviderTag::Gemini(resolved);
        cleared.clear_matching_defaults(&resolved_default);
        assert_eq!(
            cleared,
            ProviderTag::Gemini(GeminiProviderTag {
                resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
                ..Default::default()
            })
        );

        // The four values the thinking level names, and the three levels of
        // the shared vocabulary it has no value for.
        for level in [
            GeminiThinkingLevel::Minimal,
            GeminiThinkingLevel::Low,
            GeminiThinkingLevel::Medium,
            GeminiThinkingLevel::High,
        ] {
            assert_eq!(
                GeminiThinkingLevel::from_effort_level(level.as_effort_level()),
                Some(level)
            );
        }
        for level in [EffortLevel::None, EffortLevel::Xhigh, EffortLevel::Max] {
            assert_eq!(GeminiThinkingLevel::from_effort_level(level), None);
        }
    }

    /// Anthropic cache knobs live on the typed provider tag. The nested form is
    /// the documented profile / request shape; a flat `cache_control` key is
    /// rejected by `deny_unknown_fields` before any agent boots.
    #[test]
    fn anthropic_cache_control_nests_under_provider_tag() {
        let nested: ProviderParamsOverride = serde_json::from_value(serde_json::json!({
            "provider_tag": {
                "provider": "anthropic",
                "cache_control": "disabled",
                "cache_ttl": "1h"
            }
        }))
        .expect("nested provider_tag form parses");
        let Some(ProviderTag::Anthropic(tag)) = nested.provider_tag else {
            panic!("anthropic tag expected");
        };
        assert_eq!(
            tag.cache_control,
            Some(AnthropicCacheControlPolicy::Disabled)
        );
        assert_eq!(tag.cache_ttl, Some(AnthropicCacheTtl::OneHour));

        let flat = serde_json::from_value::<ProviderParamsOverride>(serde_json::json!({
            "cache_control": "disabled"
        }))
        .expect_err("a flat cache_control key must fail the parse");
        assert!(
            flat.to_string().contains("cache_control"),
            "the rejection must name the misplaced key: {flat}"
        );
    }

    /// K2 invariant: a provider-family conflict between explicit params and
    /// tool defaults is a typed fault, never a silently-fabricated mixed bag.
    #[test]
    fn carrier_effective_params_provider_mismatch_fails_typed() {
        let carrier = ProviderParamsCarrier {
            params: ProviderParamsOverride {
                provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag::default())),
                ..Default::default()
            },
            tool_defaults: Some(ProviderTag::OpenAi(OpenAiProviderTag::default())),
        };
        let err = carrier.effective_params().expect_err("mismatch is a fault");
        assert_eq!(
            err,
            ProviderParamsMergeError::ProviderTagMismatch {
                explicit: "gemini",
                defaults: "openai",
            }
        );
    }
    #[test]
    fn carrier_effective_params_preserves_explicit_openai_store_false() {
        let carrier = ProviderParamsCarrier {
            params: ProviderParamsOverride {
                provider_tag: Some(ProviderTag::OpenAi(OpenAiProviderTag {
                    store: Some(false),
                    ..Default::default()
                })),
                ..Default::default()
            },
            tool_defaults: Some(ProviderTag::OpenAi(OpenAiProviderTag {
                store: Some(true),
                prompt_cache_key: Some("default-key".to_string()),
                ..Default::default()
            })),
        };
        let effective = carrier.effective_params().expect("merge succeeds");
        let Some(ProviderTag::OpenAi(tag)) = effective.provider_tag else {
            panic!("openai tag expected");
        };
        assert_eq!(tag.store, Some(false));
        assert_eq!(tag.prompt_cache_key.as_deref(), Some("default-key"));
    }
    #[test]
    fn openai_advanced_params_serde_and_field_merge_round_trip() {
        let explicit: ProviderParamsOverride = serde_json::from_value(serde_json::json!({
            "provider_tag": {
                "provider": "open_ai",
                "reasoning_effort": "max",
                "reasoning_mode": "pro",
                "prompt_cache_options": { "mode": "explicit" }
            }
        }))
        .expect("advanced OpenAI params parse");
        let carrier = ProviderParamsCarrier {
            params: explicit,
            tool_defaults: Some(ProviderTag::OpenAi(OpenAiProviderTag {
                reasoning_mode: Some(OpenAiReasoningMode::Standard),
                reasoning_context: Some(OpenAiReasoningContext::AllTurns),
                text_verbosity: Some(OpenAiTextVerbosity::High),
                prompt_cache_options: Some(OpenAiPromptCacheOptions {
                    mode: Some(OpenAiPromptCacheMode::Implicit),
                    ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
                }),
                ..Default::default()
            })),
        };
        let effective = carrier.effective_params().expect("merge succeeds");
        let Some(ProviderTag::OpenAi(ref tag)) = effective.provider_tag else {
            panic!("openai tag expected");
        };
        assert_eq!(tag.reasoning_effort, Some(ReasoningEffort::Max));
        assert_eq!(tag.reasoning_mode, Some(OpenAiReasoningMode::Pro));
        assert_eq!(
            tag.reasoning_context,
            Some(OpenAiReasoningContext::AllTurns)
        );
        assert_eq!(tag.text_verbosity, Some(OpenAiTextVerbosity::High));
        assert_eq!(
            tag.prompt_cache_options,
            Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Explicit),
                ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
            })
        );
        let json = serde_json::to_value(&effective).expect("serialize merged params");
        assert_eq!(
            json["provider_tag"]["prompt_cache_options"]["ttl"],
            serde_json::json!("30m")
        );
    }
    /// An explicit `12h` prompt-cache TTL (a profile, config or turn override)
    /// parses, wins over the `30m` build default the factory derives, survives
    /// clearing those defaults again, and serializes back as `"12h"`. The
    /// default stays `30m`: only an explicit choice selects `12h`.
    #[test]
    fn openai_twelve_hour_prompt_cache_ttl_wins_over_the_default_and_round_trips() {
        let explicit: ProviderParamsOverride = serde_json::from_value(serde_json::json!({
            "provider_tag": {
                "provider": "open_ai",
                "prompt_cache_options": { "ttl": "12h" }
            }
        }))
        .expect("a 12h prompt-cache TTL parses");
        let defaults = ProviderTag::OpenAi(OpenAiProviderTag {
            prompt_cache_enabled: Some(true),
            prompt_cache_key: Some("meerkat:profile:openai:gpt-6-astra".into()),
            prompt_cache_options: Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Implicit),
                ttl: Some(OpenAiPromptCacheTtl::ThirtyMinutes),
            }),
            ..Default::default()
        });
        let carrier = ProviderParamsCarrier {
            params: explicit,
            tool_defaults: Some(defaults.clone()),
        };
        let effective = carrier.effective_params().expect("merge succeeds");
        let Some(ProviderTag::OpenAi(ref tag)) = effective.provider_tag else {
            panic!("openai tag expected");
        };
        assert_eq!(
            tag.prompt_cache_options,
            Some(OpenAiPromptCacheOptions {
                mode: Some(OpenAiPromptCacheMode::Implicit),
                ttl: Some(OpenAiPromptCacheTtl::TwelveHours),
            }),
            "the explicit TTL wins; the default fills only the unset mode"
        );
        let json = serde_json::to_value(&effective).expect("serialize merged params");
        assert_eq!(
            json["provider_tag"]["prompt_cache_options"],
            serde_json::json!({ "mode": "implicit", "ttl": "12h" })
        );

        let mut cleared = effective.provider_tag.expect("merged provider tag");
        cleared.clear_matching_defaults(&defaults);
        assert_eq!(
            cleared,
            ProviderTag::OpenAi(OpenAiProviderTag {
                prompt_cache_options: Some(OpenAiPromptCacheOptions {
                    mode: None,
                    ttl: Some(OpenAiPromptCacheTtl::TwelveHours),
                }),
                ..Default::default()
            }),
            "a TTL that differs from the default is the caller's own knob"
        );
    }
    /// K2 invariant: the carrier's durable face is exactly the typed override
    /// shape (transparent serde), and unknown keys fail closed at ingress.
    #[test]
    fn carrier_serde_is_transparent_and_fail_closed() {
        let parsed: ProviderParamsCarrier =
            serde_json::from_value(serde_json::json!({ "temperature": 0.7 }))
                .expect("typed shape parses");
        assert_eq!(parsed.params.temperature, Some(0.7));
        assert!(parsed.tool_defaults.is_none());
        let unknown =
            serde_json::from_value::<ProviderParamsCarrier>(serde_json::json!({ "thinking": {} }));
        assert!(
            unknown.is_err(),
            "legacy/unknown provider-params keys must be rejected at ingress"
        );
        // The durable face is exactly the typed override shape: one
        // `temperature` key (f32-backed, so the JSON number is the f32
        // value), and the re-parsed carrier is identical.
        let round = serde_json::to_value(&parsed).expect("serialize");
        let keys: Vec<&str> = round
            .as_object()
            .expect("carrier serializes as an object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["temperature"]);
        let reparsed: ProviderParamsCarrier =
            serde_json::from_value(round).expect("round-trip parses");
        assert_eq!(reparsed, parsed);
    }
    /// K2 invariant: extraction structured-output injection goes through the
    /// typed ProviderTag owner and fails typed on identity conflicts.
    #[test]
    fn set_structured_output_typed_injection() {
        let schema = crate::OutputSchema::from_json_value(
            serde_json::json!({"type": "object", "properties": {}}),
        )
        .expect("schema");
        let mut params = ProviderParamsOverride::default();
        params
            .set_structured_output(Provider::Anthropic, schema.clone())
            .expect("inject into empty override");
        assert!(matches!(
            params.provider_tag,
            Some(ProviderTag::Anthropic(AnthropicProviderTag {
                structured_output: Some(_),
                ..
            }))
        ));
        let mut mismatched = ProviderParamsOverride {
            provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag::default())),
            ..Default::default()
        };
        let err = mismatched
            .set_structured_output(Provider::Anthropic, schema.clone())
            .expect_err("identity conflict is typed");
        assert!(matches!(
            err,
            ProviderParamsMergeError::ProviderTagMismatch { .. }
        ));
        // `Other` has no provider-native slot: a typed capability outcome,
        // never a fault and never a silent injection.
        let mut other = ProviderParamsOverride::default();
        let outcome = other
            .set_structured_output(Provider::Other, schema)
            .expect("no-slot providers proceed prompt-based");
        assert_eq!(outcome, StructuredOutputInjection::NoProviderSlot);
        assert!(other.provider_tag.is_none());
    }
    #[test]
    fn opaque_provider_body_round_trip() {
        let v = serde_json::json!({"max_uses": 5, "allowed_domains": ["example.com"]});
        let body = OpaqueProviderBody::from_value(&v);
        assert_eq!(body.as_value(), v);
    }

    // The Claude effort level above `high` has two spellings: `xhigh`, which
    // the model catalog advertises, the wire type writes and Anthropic
    // receives, and `x_high`, which this type writes. Input accepts both.

    #[test]
    fn claude_effort_reads_the_xhigh_spelling() {
        let effort: AnthropicEffort = serde_json::from_value(serde_json::json!("xhigh"))
            .expect("the spelling the catalog and the wire type use reads");
        assert_eq!(effort, AnthropicEffort::XHigh);
    }

    /// Pin: the written spelling stays `x_high` (stored sessions, schedule
    /// keys and the published schemas carry it), and it still reads.
    #[test]
    fn claude_effort_keeps_writing_x_high() {
        assert_eq!(
            serde_json::to_value(AnthropicEffort::XHigh).expect("serialize"),
            serde_json::json!("x_high")
        );
        let effort: AnthropicEffort =
            serde_json::from_value(serde_json::json!("x_high")).expect("written spelling reads");
        assert_eq!(effort, AnthropicEffort::XHigh);
        assert_eq!(AnthropicEffort::XHigh.as_legacy_str(), "xhigh");
    }

    /// Pin: the generated schema lists the written spelling only (schemars
    /// does not enumerate serde aliases), so the published schemas and the
    /// generated SDK types do not change with the accepted input spelling.
    #[cfg(feature = "schema")]
    #[test]
    fn claude_effort_schema_lists_the_written_spelling() {
        let schema = serde_json::to_value(schemars::schema_for!(AnthropicEffort)).expect("schema");
        assert_eq!(
            schema["enum"],
            serde_json::json!(["low", "medium", "high", "max", "x_high"])
        );
    }

    /// Every level a Claude catalog row can advertise in its `params_schema`
    /// (`EffortLevel::as_wire_str`) reads as the typed effort.
    #[test]
    fn every_catalog_claude_effort_level_reads() {
        use crate::model_profile::capabilities::EffortLevel;
        for (level, effort) in [
            (EffortLevel::Low, AnthropicEffort::Low),
            (EffortLevel::Medium, AnthropicEffort::Medium),
            (EffortLevel::High, AnthropicEffort::High),
            (EffortLevel::Xhigh, AnthropicEffort::XHigh),
            (EffortLevel::Max, AnthropicEffort::Max),
        ] {
            let parsed: AnthropicEffort =
                serde_json::from_value(serde_json::json!(level.as_wire_str())).unwrap_or_else(
                    |error| panic!("catalog level {} must read: {error}", level.as_wire_str()),
                );
            assert_eq!(parsed, effort);
            assert_eq!(effort.as_legacy_str(), level.as_wire_str());
        }
    }

    /// Session, run and turn params (RPC `session/create` and `turn/start`,
    /// the CLI's `--params-json`, MCP `meerkat_run`, schedules) read the
    /// Claude effort in either spelling, in every override form.
    #[test]
    fn provider_params_read_claude_xhigh_in_either_spelling() {
        let xhigh = |params: &ProviderParamsOverride| {
            matches!(
                params.provider_tag,
                Some(ProviderTag::Anthropic(AnthropicProviderTag {
                    effort: Some(AnthropicEffort::XHigh),
                    ..
                }))
            )
        };
        for spelling in ["xhigh", "x_high"] {
            let params = serde_json::json!({
                "provider_tag": {"provider": "anthropic", "effort": spelling}
            });
            let parsed: ProviderParamsOverride = serde_json::from_value(params.clone())
                .unwrap_or_else(|error| panic!("params with `{spelling}` must read: {error}"));
            assert!(xhigh(&parsed), "{spelling}");
            for turn in [
                params.clone(),
                serde_json::json!({"action": "set", "value": params}),
            ] {
                let parsed: TurnMetadataOverride<ProviderParamsOverride> =
                    serde_json::from_value(turn).unwrap_or_else(|error| {
                        panic!("turn params with `{spelling}` must read: {error}")
                    });
                assert!(parsed.as_set().is_some_and(xhigh), "{spelling}");
            }
        }
    }

    #[test]
    fn reasoning_effort_round_trips_through_params_identity_and_wire() {
        let params = ProviderParamsOverride {
            temperature: Some(0.5),
            reasoning_effort: Some(EffortLevel::Xhigh),
            ..Default::default()
        };
        let json = serde_json::to_value(&params).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"temperature": 0.5, "reasoning_effort": "xhigh"})
        );
        assert_eq!(
            serde_json::from_value::<ProviderParamsOverride>(json).unwrap(),
            params
        );

        // Params written without the level read as no level and write the
        // same JSON again.
        let stored = serde_json::json!({"temperature": 0.5});
        let read: ProviderParamsOverride = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(read.reasoning_effort, None);
        assert_eq!(serde_json::to_value(&read).unwrap(), stored);

        // The level is an explicit reasoning setting, and a params value
        // that holds only the level is not empty.
        let level_only = ProviderParamsOverride {
            reasoning_effort: Some(EffortLevel::Low),
            ..Default::default()
        };
        assert!(level_only.sets_reasoning());
        assert!(!level_only.is_empty());
        assert!(!ProviderParamsOverride::default().sets_reasoning());
        assert!(ProviderParamsOverride::default().is_empty());

        // `x_high` is not a level; the refusal lists the levels.
        let error = serde_json::from_value::<ProviderParamsOverride>(
            serde_json::json!({"reasoning_effort": "x_high"}),
        )
        .expect_err("`x_high` is not a level")
        .to_string();
        assert!(error.contains("`xhigh`"), "{error}");

        // The turn field: set, clear and absent, each through JSON.
        for (turn, json) in [
            (
                Some(TurnMetadataOverride::Set(EffortLevel::Medium)),
                serde_json::json!({"reasoning_effort": {"action": "set", "value": "medium"}}),
            ),
            (
                Some(TurnMetadataOverride::Clear),
                serde_json::json!({"reasoning_effort": {"action": "clear"}}),
            ),
            (None, serde_json::json!({})),
        ] {
            let metadata = RuntimeTurnMetadata {
                reasoning_effort: turn,
                ..Default::default()
            };
            assert_eq!(serde_json::to_value(&metadata).unwrap(), json);
            assert_eq!(
                serde_json::from_value::<RuntimeTurnMetadata>(json).unwrap(),
                metadata
            );
            assert_eq!(metadata.is_empty(), metadata.reasoning_effort.is_none());
        }
        let error = serde_json::from_value::<RuntimeTurnMetadata>(
            serde_json::json!({"reasoning_effort": "x_high"}),
        )
        .expect_err("`x_high` is not a level on a turn either")
        .to_string();
        assert!(error.contains("`xhigh`"), "{error}");
    }

    #[test]
    fn batch_and_join_rules() {
        let level = |level: Option<TurnMetadataOverride<EffortLevel>>| RuntimeTurnMetadata {
            reasoning_effort: level,
            ..Default::default()
        };
        let set = |value| Some(TurnMetadataOverride::Set(value));
        let clear = Some(TurnMetadataOverride::Clear);

        // Two different turn levels in one batch conflict.
        let mut merged = level(set(EffortLevel::Low));
        let conflict = merged
            .merge(level(set(EffortLevel::High)))
            .expect_err("two levels in one batch conflict");
        assert_eq!(conflict.field, "reasoning_effort");
        // A set and a clear conflict too.
        let mut merged = level(set(EffortLevel::Low));
        let conflict = merged
            .merge(level(clear.clone()))
            .expect_err("a set and a clear in one batch conflict");
        assert_eq!(conflict.field, "reasoning_effort");

        // Equal levels merge, and an input without the field takes the
        // other's.
        let mut merged = level(set(EffortLevel::High));
        merged.merge(level(set(EffortLevel::High))).unwrap();
        assert_eq!(merged.reasoning_effort, set(EffortLevel::High));
        let mut merged = level(None);
        merged.merge(level(clear.clone())).unwrap();
        assert_eq!(merged.reasoning_effort, clear);
        let mut merged = level(set(EffortLevel::High));
        merged.merge(level(None)).unwrap();
        assert_eq!(merged.reasoning_effort, set(EffortLevel::High));

        // The level is independent of `provider_params`: a batch may carry
        // both, each merged by its own field.
        let mut merged = RuntimeTurnMetadata {
            provider_params: Some(TurnMetadataOverride::Clear),
            ..Default::default()
        };
        merged.merge(level(set(EffortLevel::High))).unwrap();
        assert_eq!(merged.provider_params, Some(TurnMetadataOverride::Clear));
        assert_eq!(merged.reasoning_effort, set(EffortLevel::High));

        // An input that carries the field is model routing: it takes its own
        // turn and never joins a running one.
        assert!(level(None).joins_running_turn());
        assert!(!level(set(EffortLevel::High)).joins_running_turn());
        assert!(!level(clear).joins_running_turn());
    }
}
