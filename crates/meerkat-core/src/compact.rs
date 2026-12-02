//! Compactor trait — provider-agnostic context compaction.
//!
//! The `Compactor` trait defines how and when to compact (summarize) the
//! conversation history to reclaim context window space. Implementations
//! live in `meerkat-session` (behind the `session-compaction` feature).

use crate::types::Message;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Metadata key used to persist compaction cadence across session reuse.
pub const SESSION_COMPACTION_CADENCE_KEY: &str = "session_compaction_cadence";

/// Durable session-scoped cadence state for compaction decisions.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct SessionCompactionCadence {
    /// Monotonic index of pre-LLM boundaries seen in this session.
    pub session_boundary_index: u64,
    /// Boundary index where compaction last completed successfully.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_compaction_boundary_index: Option<u64>,
    /// Boundary index where compaction was last attempted, successful or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_compaction_attempt_boundary_index: Option<u64>,
    /// Boundary index of the last main model request that did not fit: the
    /// provider refused it because it did not fit the model's context, or it
    /// carried the open run's own tool results shortened for that request
    /// only. Kept until a compaction of the whole transcript is attempted, or
    /// until a request that carried every result whole is answered (the
    /// transcript then fits); the answer to a shortened request keeps it.
    ///
    /// Either way the transcript holds content a request could not carry: a
    /// refused request reports no usage, so no measure moves, and a shortened
    /// result stays whole in the transcript, so the next run would send the
    /// same content again. The fact is the evidence for
    /// [`CompactionContext::last_context_refusal_boundary_index`], shown at a
    /// check whose compaction covers the whole transcript (a run's first
    /// check), since a compaction inside a run keeps the run's request and
    /// newest round. That check compacts once, and the attempt clears the
    /// fact whether it commits or not. The run that was refused stays failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_context_refusal_boundary_index: Option<u64>,
    /// Estimated history tokens the last compaction rewrite left: the
    /// committed rewrite's transcript, or the unchanged transcript of a
    /// rewrite rejected as a no-op. A failed attempt leaves it as it was.
    ///
    /// The evidence for [`CompactionContext::last_rewrite_history_tokens`].
    /// `None` before the first rewrite, when the transcript the last rewrite
    /// left could not be measured, and for a session last written by a binary
    /// before 0.9.4, which neither writes nor reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_rewrite_history_tokens: Option<u64>,
    /// The last answered model request: the anchor of
    /// [`CompactionContext::projected_input_tokens`].
    ///
    /// Set when a response reports its usage, dropped by a committed
    /// transcript rewrite (and restored with the transcript when that
    /// rewrite rolls back), and dropped by the next check when the active
    /// provider or model is not the one that counted it. A response to a
    /// request that carried the open run's own tool results shortened sets
    /// nothing: that request presented less than the transcript holds.
    /// Persisted, so an agent rebuilt from its store projects its first
    /// request too. `None` before the first answered request and for a
    /// session last written by a binary that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_answered_request: Option<AnsweredRequestInput>,
}

/// The input of the last model request a provider answered: the anchor of
/// the projection of the next request's input tokens.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct AnsweredRequestInput {
    /// Input tokens the provider presented for that request (its normalized
    /// count, cache reads and writes included).
    pub presented_tokens: u64,
    /// Transcript rows the request was composed from: everything before the
    /// response it got. The rows after them are what the next request adds.
    pub transcript_rows: u64,
    /// The provider that counted them (`Provider::as_str`).
    pub provider: String,
    /// The model that counted them.
    pub model: String,
}

impl AnsweredRequestInput {
    /// Whether `provider` and `model` counted these tokens: another
    /// tokenizer's count is not this one's.
    #[must_use]
    pub fn counted_by(&self, provider: crate::Provider, model: &str) -> bool {
        self.provider == provider.as_str() && self.model == model
    }
}

/// The projected input tokens of the request a boundary would send: the
/// provider's count for the last answered request plus the transcript
/// estimate of only the rows appended since.
///
/// The prefix the provider counted is exact, so only the appended rows are
/// estimated, whatever the estimator's error on the rest of the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputTokenProjection {
    /// Input tokens the provider presented for the last answered request.
    pub anchor_tokens: u64,
    /// Estimated tokens of the transcript rows appended since, in the unit
    /// of [`CompactionContext::estimated_history_tokens`].
    pub appended_tokens: u64,
}

impl InputTokenProjection {
    /// The projected input tokens: the anchor plus the appended estimate.
    #[must_use]
    pub fn projected_tokens(self) -> u64 {
        self.anchor_tokens.saturating_add(self.appended_tokens)
    }
}

/// Context provided to `Compactor::should_compact` for trigger decisions.
#[derive(Debug, Clone)]
pub struct CompactionContext {
    /// Input token count from the last LLM response.
    pub last_input_tokens: u64,
    /// Total number of messages in the session.
    pub message_count: usize,
    /// Estimated history tokens (JSON bytes / 4).
    pub estimated_history_tokens: u64,
    /// Estimated serialized size in bytes of the transcript as an LLM
    /// request (content byte lengths, inline media payloads included, times
    /// a documented safety factor — see
    /// `crate::agent::compact::estimate_request_bytes`).
    ///
    /// Providers cap requests in BYTES, not tokens. A byte-heavy/token-light
    /// transcript (2026-07-29 production incident: inline media pushed a
    /// transcript past Anthropic's request-size cap, failing every turn with
    /// `request_too_large` while the token trigger stayed far below its
    /// threshold) must be visible to trigger decisions in the same unit the
    /// provider enforces.
    pub estimated_request_bytes: u64,
    /// Whole-request token budget for the exact request this boundary would
    /// send, when the active model profile declares a context window.
    ///
    /// The two token measures above are not commensurable with the threshold
    /// they are compared against. `last_input_tokens` is the provider's own
    /// count, so it already includes tool schemas and provider framing, and it
    /// lags the transcript by whatever the current boundary appended.
    /// `estimated_history_tokens` measures the transcript alone: no tool
    /// definitions, no blob payloads a later hydration pass inlines, no output
    /// reserve. A threshold derived from the model context window has to hold
    /// the whole request, so comparing it against a strictly smaller quantity
    /// under-triggers by exactly the omitted components. This fact is the same
    /// measurement the pre-dispatch preflight performs, over the fully
    /// hydrated request messages, the exact visible tool set, and the effective
    /// output reserve. When the open run's own tool results are bounded for
    /// the request, it measures the request as composed, before the bound:
    /// the pressure a compaction could relieve. The preflight then measures
    /// the bounded request.
    ///
    /// `None` is truthful rather than tolerant: custom and self-hosted models
    /// may declare no context window, and no substitute ceiling may be invented
    /// for them.
    pub request_context_budget: Option<crate::ContextBudgetFact>,
    /// Exact provider-lowered request-body pressure, when the active client can
    /// prove it. This is measured after ordered System-message projection,
    /// blob hydration, tool selection, provider-parameter resolution, replay
    /// projection, and provider-native JSON lowering. Like
    /// `request_context_budget`, it measures the request as composed, before
    /// any bound of the open run's own tool results.
    ///
    /// Custom clients default to `None`: an unavailable witness is truthful,
    /// while relabeling the transcript estimate as exact would make the
    /// compaction safety decision unsound.
    pub provider_request_pressure: Option<ProviderRequestPressure>,
    /// Session-scoped pre-LLM boundary index used by the cadence guard.
    ///
    /// This is the latest successful compaction boundary or failed compaction
    /// attempt boundary, whichever is newer.
    pub last_compaction_boundary_index: Option<u64>,
    /// Current session-scoped pre-LLM boundary index.
    pub session_boundary_index: u64,
    /// Estimated history tokens, in the unit of `estimated_history_tokens`,
    /// that the last compaction rewrite left, or `None` before the first and
    /// when what it left could not be measured.
    ///
    /// A rewrite always keeps the System rows, the in-flight request and the
    /// recent turns, and adds a summary. When what it left is still at or
    /// above the threshold, that floor alone crosses it, and compacting again
    /// cannot bring the history under it.
    pub last_rewrite_history_tokens: Option<u64>,
    /// Projected input tokens of the request this boundary would send: the
    /// provider's count for the last answered request plus the estimate of
    /// only the transcript rows appended since.
    ///
    /// `last_input_tokens` lags this boundary by exactly what it appended
    /// (a tool result, for one), and the two transcript estimates count text
    /// bytes, which under-reads dense content such as JSON listings; the
    /// projection keeps the provider's exact count for everything it counted
    /// and estimates only the growth.
    ///
    /// `None` without an anchor: before the first answered request, after a
    /// committed rewrite until the next answer, when another provider or
    /// model counted the last answer, and for a session last written by a
    /// binary that predates the anchor.
    pub projected_input_tokens: Option<InputTokenProjection>,
    /// Boundary index of the last main request that did not fit, refused by
    /// the provider for the model's context or sent with the open run's own
    /// tool results shortened, until a compaction of the whole transcript is
    /// attempted or a request sent with every result whole is answered
    /// ([`SessionCompactionCadence::last_context_refusal_boundary_index`]).
    /// Set only at a check whose compaction covers the whole transcript (a
    /// run's first check): inside a run a compaction keeps the run's request
    /// and newest round, which hold what did not fit.
    ///
    /// No other measure here shows it: a refused request reported no usage,
    /// and a shortened result stays whole in the transcript, so without
    /// compacting the next request carries the same content again.
    pub last_context_refusal_boundary_index: Option<u64>,
}

/// Provider-authored witness for the exact JSON body an invocation may send.
///
/// `encoded_bytes` is the largest serialized JSON body among all request
/// bodies the invocation can issue. This matters for clients such as OpenAI
/// Responses, where a continuation request may fall back to a full replay.
/// `max_bytes` is the active provider's conservative request-body cap, when
/// known. Both values are recomputed through the currently active fallback
/// candidate for every model boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderRequestPressure {
    pub encoded_bytes: u64,
    pub max_bytes: Option<u64>,
    /// Exact provider-issued input-token count for this fully lowered request,
    /// when the provider exposes a synchronous counting API before dispatch.
    /// Byte measurement alone must never populate this field.
    pub provider_issued_input_tokens: Option<u64>,
    /// Explicit identity of the fully lowered request body. `None` is truthful
    /// for custom clients that expose only a byte count.
    pub lowered_request_provenance: Option<crate::LoweredRequestProvenance>,
}

impl ProviderRequestPressure {
    pub fn new(encoded_bytes: u64, max_bytes: Option<u64>) -> Self {
        Self {
            encoded_bytes,
            max_bytes,
            provider_issued_input_tokens: None,
            lowered_request_provenance: None,
        }
    }

    /// Attach an exact provider-issued input-token count.
    pub fn with_provider_issued_input_tokens(mut self, input_tokens: u64) -> Self {
        self.provider_issued_input_tokens = Some(input_tokens);
        self
    }

    pub fn with_lowered_request_provenance(
        mut self,
        provenance: crate::LoweredRequestProvenance,
    ) -> Self {
        self.lowered_request_provenance = Some(provenance);
        self
    }

    /// Effective request-body cap after combining provider and host policy.
    ///
    /// Either authority may be stricter. A configured cap is not allowed to
    /// widen the provider's real limit, and an inferred provider limit is not
    /// allowed to widen an explicit deployment policy.
    pub fn effective_cap(self, configured_cap: Option<u64>) -> Option<u64> {
        match (configured_cap, self.max_bytes) {
            (Some(configured), Some(provider)) => Some(configured.min(provider)),
            (Some(configured), None) => Some(configured),
            (None, Some(provider)) => Some(provider),
            (None, None) => None,
        }
    }

    /// Four-fifths of the effective request-size cap.
    pub fn trigger_threshold(self, configured_cap: Option<u64>) -> Option<u64> {
        self.effective_cap(configured_cap).map(|cap| {
            cap.saturating_mul(REQUEST_BYTE_TRIGGER_NUMERATOR) / REQUEST_BYTE_TRIGGER_DENOMINATOR
        })
    }
}

/// Result of a compaction rebuild.
#[derive(Debug, Clone)]
pub struct CompactionResult {
    /// The rebuilt message history (summary + retained recent turns).
    pub messages: Vec<Message>,
    /// The one runtime-validated summary inserted into the rebuilt transcript.
    ///
    /// This mapping is explicit so validation never infers the summary from an
    /// otherwise-unowned rebuilt slot. Public compactors must identify the
    /// exact typed summary message and its rebuilt offset.
    pub summary: CompactionSummary,
    /// Source messages retained in `messages`, paired with exact source and
    /// rebuilt offsets.
    ///
    /// Retained provenance is explicit rather than inferred by value. Message
    /// values are not unique, so a value-only diff cannot prove which copy of
    /// a duplicate was removed and which copy remains authoritative.
    pub retained: Vec<CompactionRetained>,
    /// Messages removed from history, paired with their canonical offsets in
    /// the pre-compaction transcript.
    ///
    /// A compactor must not return a discard-slice-local index: provenance is
    /// interpreted against the full [`CompactionWindow::messages`] history and
    /// validated before any memory projection is written.
    pub discarded: Vec<CompactionDiscard>,
}

/// A compactor-proposed summary and its exact rebuilt-transcript slot.
///
/// The core runtime validates this mapping, the typed role, canonical content,
/// and chronology before any transcript or memory projection is committed.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionSummary {
    /// Offset of `message` in the rebuilt transcript.
    pub rebuilt_offset: u64,
    /// Typed compaction-summary message inserted by the rebuild.
    pub message: Message,
}

impl CompactionSummary {
    /// Bind the inserted summary to its rebuilt-transcript slot.
    pub fn new(rebuilt_offset: u64, message: Message) -> Self {
        Self {
            rebuilt_offset,
            message,
        }
    }
}

/// Canonical rendered prefix for the typed compaction-summary boundary.
///
/// Keeping this in the core contract lets the validator prove that the one
/// inserted message contains the exact summary produced for this attempt.
pub const COMPACTION_SUMMARY_PREFIX: &str = "\
[Context compacted] A previous context produced the following summary of work so far. \
The current tool and session state is preserved. Use this summary to continue without \
duplicating work:\n\n";

/// One message removed by compaction plus its source transcript offset.
///
/// The source offset is part of the compactor contract because reconstructing
/// it from the returned discard slice loses retained messages outside the
/// discarded region and cannot represent non-contiguous custom compaction
/// strategies without guessing.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionDiscard {
    /// Offset of `message` in the full pre-compaction transcript.
    pub source_offset: u64,
    /// Message removed from the active transcript.
    pub message: Message,
}

impl CompactionDiscard {
    /// Bind a discarded message to its canonical pre-compaction offset.
    pub fn new(source_offset: u64, message: Message) -> Self {
        Self {
            source_offset,
            message,
        }
    }
}

/// One source message retained by compaction and its rebuilt-transcript slot.
///
/// Together, [`CompactionResult::retained`] and
/// [`CompactionResult::discarded`] must partition the full source transcript.
/// Retained rebuilt offsets must identify the same message in
/// [`CompactionResult::messages`]. This explicit mapping makes removal
/// provenance exact even when multiple source messages have identical values.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionRetained {
    /// Offset of `message` in the full pre-compaction transcript.
    pub source_offset: u64,
    /// Offset of `message` in the rebuilt transcript.
    pub rebuilt_offset: u64,
    /// Message retained from the source transcript.
    pub message: Message,
}

impl CompactionRetained {
    /// Bind one retained source message to its rebuilt-transcript slot.
    pub fn new(source_offset: u64, rebuilt_offset: u64, message: Message) -> Self {
        Self {
            source_offset,
            rebuilt_offset,
            message,
        }
    }
}

/// Fraction of `CompactionConfig::max_request_bytes` at which the byte-aware
/// trigger fires, mirroring the model-aware token default (4/5 of the model
/// context window). The remaining 1/5 is headroom for the active turn's new
/// content plus request components the estimate cannot see (tool schemas,
/// provider parameters).
const REQUEST_BYTE_TRIGGER_NUMERATOR: u64 = 4;
const REQUEST_BYTE_TRIGGER_DENOMINATOR: u64 = 5;

/// Configuration for the default compactor implementation.
#[derive(Debug, Clone)]
pub struct CompactionConfig {
    /// Compaction triggers when `last_input_tokens >= auto_compact_threshold`.
    pub auto_compact_threshold: u64,
    /// Provider request-size cap in bytes, when known.
    ///
    /// `None` disables the byte-aware trigger (pre-incident behavior). When
    /// set, compaction also triggers when the estimated serialized request
    /// size crosses [`CompactionConfig::request_byte_trigger_threshold`]
    /// (4/5 of this cap). The token trigger alone missed the 2026-07-29
    /// production incident: providers cap requests in bytes, and byte-heavy /
    /// token-light content (inline media) crosses the byte cap first, after
    /// which every turn fails terminally with `request_too_large`.
    pub max_request_bytes: Option<u64>,
    /// Number of recent complete turns to retain after compaction.
    pub recent_turn_budget: usize,
    /// Maximum tokens for the compaction summary LLM response.
    pub max_summary_tokens: u32,
    /// Minimum session-scoped LLM boundaries between ordinary consecutive
    /// compactions. Built-in compaction bypasses this cost guard when the
    /// current history or exact provider request has already crossed a live
    /// capacity threshold; cadence cannot veto recovery.
    pub min_turns_between_compactions: u32,
    /// Recent transcript rewrites whose bodies the session graph keeps after
    /// a compaction; older ones are retired. Zero is treated as one: the
    /// newest rewrite is always retained.
    pub history_retained_rewrites: usize,
}

impl CompactionConfig {
    /// The typed retention bound for [`Self::history_retained_rewrites`].
    #[must_use]
    pub fn transcript_history_retention(&self) -> crate::TranscriptHistoryRetention {
        crate::TranscriptHistoryRetention::from_count(self.history_retained_rewrites.max(1))
            .unwrap_or_default()
    }
}

impl CompactionConfig {
    /// Effective byte-trigger threshold: 4/5 of `max_request_bytes`, or
    /// `None` when no request-size cap is configured.
    ///
    /// This is the one owner of the byte-trigger arithmetic so every
    /// compactor evaluates the same fraction of the same cap.
    pub fn request_byte_trigger_threshold(&self) -> Option<u64> {
        self.max_request_bytes.map(|cap| {
            cap.saturating_mul(REQUEST_BYTE_TRIGGER_NUMERATOR) / REQUEST_BYTE_TRIGGER_DENOMINATOR
        })
    }
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            auto_compact_threshold: 100_000,
            max_request_bytes: None,
            recent_turn_budget: 4,
            max_summary_tokens: 4096,
            min_turns_between_compactions: 3,
            history_retained_rewrites: crate::TranscriptHistoryRetention::DEFAULT_RETAINED_REWRITES,
        }
    }
}

/// Serialized source bytes a model-derived summarization budget allows per
/// token of the summarizing model's input window: half the transcript
/// estimator's four bytes per token, so a source that tokenizes densely
/// (code, JSON, non-Latin scripts) still fits the window. The request-only
/// bound of an open run's tool results converts its token room to bytes at
/// the same rate.
pub(crate) const SUMMARIZATION_SOURCE_BYTES_PER_TOKEN: u64 = 2;
/// Fraction of the compaction threshold available to the source when the
/// summarizing model declares no context window. The threshold is normally
/// four-fifths of a context window; a quarter of it leaves room for JSON
/// escaping, the compaction prompt and the summary response, even when one
/// tool result jumps from a healthy request past the window in a single
/// boundary.
const THRESHOLD_SUMMARIZATION_SOURCE_DENOMINATOR: u64 = 4;
/// The smallest summarization source budget.
const MIN_SUMMARIZATION_SOURCE_BYTES: u64 = 4 * 1024;

/// Serialized-byte budget for the transcript a compactor sends to the model
/// that writes the compaction summary.
///
/// This type is the one owner of the summarization source arithmetic. The
/// agent's compaction seam derives it from the summarizing client's
/// registry-owned limits ([`Self::for_summary_model`]); for a model that
/// declares no context window a compactor falls back to its compaction
/// threshold ([`Self::from_compaction_threshold`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SummarizationSourceBudget {
    bytes: u64,
}

impl SummarizationSourceBudget {
    /// The budget for a summary written by `model`: the input side of its
    /// context window (the window less the `max_summary_tokens` output
    /// reserve, capped by a separately declared input ceiling) at two
    /// serialized bytes per token, less the `prompt` sent after the source,
    /// and at least 4 KiB. `None` when `model` declares no context window.
    #[must_use]
    pub fn for_summary_model(
        model: &crate::ModelProfileWitness,
        max_summary_tokens: u32,
        prompt: &str,
    ) -> Option<Self> {
        let window = u64::from(model.context_window()?);
        let mut input_tokens = window.saturating_sub(u64::from(max_summary_tokens));
        if let Some(ceiling) = model.max_input_tokens() {
            input_tokens = input_tokens.min(u64::from(ceiling));
        }
        let prompt_bytes = u64::try_from(prompt.len()).unwrap_or(u64::MAX);
        Some(Self::at_least_minimum(
            input_tokens
                .saturating_mul(SUMMARIZATION_SOURCE_BYTES_PER_TOKEN)
                .saturating_sub(prompt_bytes),
        ))
    }

    /// The budget when the summarizing model declares no context window: a
    /// quarter of the compaction `threshold`, at least 4 KiB.
    #[must_use]
    pub fn from_compaction_threshold(threshold: u64) -> Self {
        Self::at_least_minimum(threshold.div_ceil(THRESHOLD_SUMMARIZATION_SOURCE_DENOMINATOR))
    }

    fn at_least_minimum(bytes: u64) -> Self {
        Self {
            bytes: bytes.max(MIN_SUMMARIZATION_SOURCE_BYTES),
        }
    }

    /// The budget in serialized bytes of the source messages.
    #[must_use]
    pub fn bytes(self) -> u64 {
        self.bytes
    }
}

/// How much of the history being compacted a summarization source carries.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SummarizationSourceBound {
    /// Every message, nothing cut to fit the budget.
    Whole,
    /// Every message, with the texts too large for the budget cut around an
    /// omission marker the summarizing model sees.
    Trimmed {
        /// The last kind of text cut to fit.
        through: SummarizationTrimStage,
    },
    /// Only the newest `kept` of the history's `of` user requests; everything
    /// else is omitted.
    RequestsOnly {
        /// User requests the source carries.
        kept: usize,
        /// User requests in the history being compacted.
        of: usize,
    },
}

/// The kinds of text a summarization source is trimmed through, in order:
/// tool results first, user requests last.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SummarizationTrimStage {
    /// Tool results.
    ToolResults,
    /// System prompts and assistant text, with oversized tool-call arguments
    /// replaced by their size.
    Context,
    /// User requests.
    UserRequests,
}

/// The transcript a compactor sends to the summarizing model, and how much of
/// the history it carries.
#[derive(Debug, Clone, PartialEq)]
pub struct SummarizationSource {
    /// The source messages. The compaction prompt is sent after them.
    pub messages: Vec<Message>,
    /// How much of the history `messages` carries.
    pub bound: SummarizationSourceBound,
}

impl SummarizationSource {
    /// A source that carries the whole history.
    #[must_use]
    pub fn whole(messages: Vec<Message>) -> Self {
        Self {
            messages,
            bound: SummarizationSourceBound::Whole,
        }
    }
}

/// Provider-agnostic compaction strategy.
///
/// Determines when to compact and how to rebuild the history after summarization.
pub trait Compactor: Send + Sync {
    /// Check whether compaction should run given the current context.
    fn should_compact(&self, ctx: &CompactionContext) -> bool;

    /// Whether a compaction is near: the context has grown close to where
    /// [`Self::should_compact`] answers yes. The agent asks only at a check
    /// that does not compact, and tells the model once per compaction cycle
    /// (a notice of category [`COMPACTION_NEAR_NOTICE_CATEGORY`]) so that it
    /// can write its handover while the turns it would write it from are
    /// still in its context. The default never says so.
    fn compaction_is_near(&self, _ctx: &CompactionContext) -> bool {
        false
    }

    /// Effective hard request-body cap for post-compaction fit checks.
    ///
    /// Custom compactors inherit the provider witness. Implementations with a
    /// stricter host-configured cap override this so trigger and fit semantics
    /// use the same authority.
    fn request_byte_cap(&self, pressure: ProviderRequestPressure) -> Option<u64> {
        pressure.max_bytes
    }

    /// How many recent transcript rewrites keep their bodies in the session
    /// graph after a compaction commits; older ones are retired (commits and
    /// digests kept). Defaults to
    /// [`crate::TranscriptHistoryRetention::DEFAULT_RETAINED_REWRITES`].
    fn transcript_history_retention(&self) -> crate::TranscriptHistoryRetention {
        crate::TranscriptHistoryRetention::default()
    }

    /// Return the prompt to send to the LLM for summarization.
    fn compaction_prompt(&self) -> &str;

    /// Maximum tokens the summarization response may consume.
    fn max_summary_tokens(&self) -> u32;

    /// Prepare the source for the summarization LLM call.
    ///
    /// Called before sending the history to the LLM for summarization.
    /// Implementations may strip content that is not suitable for the
    /// summarization pass (e.g. base64-encoded images), and should drop
    /// superseded versions of typed keyed system prompts
    /// ([`crate::types::materialize_latest_system_prompt_versions`]).
    /// `messages` holds no operator-instruction entry row: the agent takes
    /// them out before any summarizer reads the transcript.
    ///
    /// `budget` is the serialized size the model that writes the summary can
    /// take for its source ([`SummarizationSourceBudget::for_summary_model`]);
    /// `None` when that model declares no context window. A source larger
    /// than the budget makes the summary request exceed the model's window.
    /// The returned source states how much of the history it carries; the
    /// compaction completion reports it.
    fn prepare_for_summarization(
        &self,
        messages: &[Message],
        budget: Option<SummarizationSourceBudget>,
    ) -> SummarizationSource;

    /// Rebuild history while carrying the exact provider request pressure that
    /// triggered compaction, when available.
    ///
    /// The default preserves the original custom-compactor contract. Built-in
    /// compaction uses the pressure witness to ensure its exact retained tail
    /// cannot itself recreate the oversized request it is meant to repair.
    fn rebuild_history_under_pressure(
        &self,
        messages: &[Message],
        summary: &str,
        _pressure: Option<ProviderRequestPressure>,
    ) -> CompactionResult {
        self.rebuild_history(messages, summary)
    }

    /// Rebuild the session history from a summary and current messages.
    ///
    /// The implementation should:
    /// 1. Preserve every unkeyed and latest-version `Message::System` verbatim
    ///    and in relative source order; discard superseded keyed versions.
    /// 2. Inject a summary message.
    /// 3. Retain recent complete turns per `recent_turn_budget`.
    /// 4. Return retained source messages as `retained`, with their offsets in
    ///    both the full source slice and rebuilt history.
    /// 5. Return everything else as `discarded`, with each message's offset in
    ///    the full `messages` slice.
    ///
    /// `retained` and `discarded` must partition the source transcript. The
    /// `summary` must identify the one injected message at the rebuilt position
    /// of the first discarded source row: every retained source row before that
    /// boundary remains before the summary, and every retained source row after
    /// it remains after the summary. Its typed role and text must match the
    /// exact summary supplied to this method. At least one source message must
    /// be discarded, and the rebuild must not grow the transcript.
    /// Operator-instruction entry rows are System rows like any other here:
    /// keep them; the agent then takes them out and inserts its snapshot,
    /// which the shrink rule does not count.
    ///
    /// `messages` is the whole transcript, except inside a run after its first
    /// response: the agent then hands over only the rows before that run, and
    /// keeps the run's own rows verbatim after the rebuilt ones. The newest
    /// turn of such a prefix is complete (it has its final answer), so it is
    /// not a request in flight. A rebuild that keeps the last user row while
    /// putting the summary first is refused there, because the summary must
    /// stand at the first discarded row. When the rows before a run hold no
    /// turn, the agent folds the run's completed rounds itself and does not
    /// call this method.
    fn rebuild_history(&self, messages: &[Message], summary: &str) -> CompactionResult;
}

/// Borrowed view of the compaction inputs handed to a [`CompactionCurator`].
///
/// This is exactly the data the agent-loop compaction flow already holds when
/// it would otherwise run the summarization LLM call: the transcript the
/// summary is written from (including every ordered System message other
/// than an operator-instruction entry, and any prior typed
/// compaction-summary user message), the last observed input token count,
/// and the session-scoped boundary index at which compaction runs. No
/// summarizer reads an operator-instruction entry: the compaction carries
/// the instructions in effect into its snapshot instead.
///
/// The transcript is the whole current one, except inside a run after its
/// first response while the rows before the run still hold a turn: the
/// compaction then folds only those rows, and the window holds only them.
/// When nothing before the run is left, a compaction folds the run's own
/// completed rounds and keeps its request and newest round; the window then
/// holds the whole transcript again.
#[derive(Debug, Clone, Copy)]
pub struct CompactionWindow<'a> {
    /// The transcript messages the summary is written from.
    pub messages: &'a [Message],
    /// Input token count from the last LLM response.
    pub last_input_tokens: u64,
    /// Session-scoped pre-LLM boundary index at which compaction runs.
    pub session_boundary_index: u64,
}

/// Validated non-empty summary text produced by a [`CompactionCurator`].
///
/// The fallible constructor is the only way to mint a value, so a curated
/// summary can never smuggle an empty string past the typed contract and
/// re-create the empty-summary failure mode downstream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuratedCompactionSummary(String);

impl CuratedCompactionSummary {
    /// Construct from summary text; whitespace-only text is rejected.
    pub fn new(text: impl Into<String>) -> Result<Self, CompactionCuratorError> {
        let text = text.into();
        if text.trim().is_empty() {
            return Err(CompactionCuratorError::EmptySummary);
        }
        Ok(Self(text))
    }

    /// The summary text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume into the owned summary text.
    pub fn into_string(self) -> String {
        self.0
    }
}

/// Errors from a host-supplied compaction curator.
#[derive(Debug, thiserror::Error)]
pub enum CompactionCuratorError {
    /// The curator produced an empty summary, so there is nothing to commit.
    #[error("curator produced an empty compaction summary")]
    EmptySummary,
    /// The curator failed to produce a summary.
    #[error("curator failed to produce a compaction summary: {0}")]
    Failed(String),
}

/// Host-supplied compaction summary curation.
///
/// When configured on the agent, the compaction flow asks the curator to
/// produce the summary text INSTEAD of running the summarization LLM call
/// (`prepare_for_summarization` and the client `stream_response` call are
/// skipped entirely; the recorded summary usage is zero).
///
/// The compaction TRIGGER stays machine-emitted (`CheckCompaction`) and gated
/// by [`Compactor::should_compact`]; the curator substitutes summary CONTENT
/// production only. There is no LLM fallback: a failing curator surfaces a
/// typed `CompactionFailed` event and the original history is preserved.
/// The window it gets is the transcript the summary is written from (see
/// [`CompactionWindow`]): inside a run, only the rows before the run while
/// those are what folds.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait CompactionCurator: Send + Sync {
    /// Produce the compaction summary for the supplied window.
    async fn curate_summary(
        &self,
        window: CompactionWindow<'_>,
    ) -> Result<CuratedCompactionSummary, CompactionCuratorError>;
}

/// Name of the tool an agent writes its handover with.
pub const COMPACTION_HANDOVER_TOOL_NAME: &str = "memory_handover";

/// Most entries one field of a handover holds.
pub const MAX_HANDOVER_FIELD_ENTRIES: usize = 32;
/// Most bytes the entries of one field of a handover hold together.
pub const MAX_HANDOVER_FIELD_BYTES: usize = 4 * 1024;

/// What an agent hands over to its own next context: what it owes, what was
/// decided, the ids it will need, and what it does next.
///
/// The agent is the only author. It writes the handover through its tool
/// ([`COMPACTION_HANDOVER_TOOL_NAME`]); a compaction that folds those calls
/// carries the handover on the summary row it inserts, as structured data
/// beside the summary's text, and a later compaction carries it on from that
/// row. No summarizer writes it and nothing reads it out of prose.
///
/// Reading is tolerant and carrying is exact. A handover is a JSON object;
/// this version reads four of its members. A member it does not know is
/// kept as it was read, and so is a member it knows whose value has a shape
/// it does not read, and a member of an id it does not know. So a handover
/// a newer version wrote is carried whole: nothing in it makes it
/// unreadable, and what this version reads of it, it uses.
///
/// A later version may read more members: the type is non-exhaustive, so
/// outside this crate a handover is built from [`Default`] and its members
/// are set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompactionHandover {
    /// What the agent owes, to whom, and until when.
    pub obligations: Vec<String>,
    /// What was decided, and by whom.
    pub decisions: Vec<String>,
    /// The ids the agent will need: work items, schedules, records, files.
    pub ids: Vec<HandoverId>,
    /// What the agent does next, in order.
    pub next_actions: Vec<String>,
    /// Members this version does not read, kept as they were read: a member
    /// it does not know, and a member it knows (under that member's own
    /// name) whose value has a shape it does not read.
    pub other: std::collections::BTreeMap<String, serde_json::Value>,
}

/// The members of a handover this version reads.
const HANDOVER_OBLIGATIONS: &str = "obligations";
const HANDOVER_DECISIONS: &str = "decisions";
const HANDOVER_IDS: &str = "ids";
const HANDOVER_NEXT_ACTIONS: &str = "next_actions";

impl CompactionHandover {
    /// Whether the handover holds nothing.
    pub fn is_empty(&self) -> bool {
        self.obligations.is_empty()
            && self.decisions.is_empty()
            && self.ids.is_empty()
            && self.next_actions.is_empty()
            && self.other.is_empty()
    }

    /// Replace each member `members` names, as a call of the handover tool
    /// does: a member that is named replaces that member whole, whatever it
    /// held and in whatever shape; an empty list clears it; the members
    /// that are not named stay as they are. A member named with `null` is
    /// not named. A value this version does not read (a member it does not
    /// know, or one it knows in another shape) is kept as it was given.
    pub fn replace_members(
        &mut self,
        members: impl IntoIterator<Item = (String, serde_json::Value)>,
    ) {
        for (name, value) in members {
            if value.is_null() {
                continue;
            }
            if value.as_array().is_some_and(Vec::is_empty) {
                self.clear_member(&name);
                continue;
            }
            self.set_member(name, value);
        }
    }

    /// Hold `value` as the member `name`, in the place of what that member
    /// held: typed when this version reads it and it holds something, as it
    /// was given otherwise. This is how a stored handover is read, so every
    /// member of it is kept, whatever its value.
    fn set_member(&mut self, name: String, value: serde_json::Value) {
        fn read_into<T: serde::de::DeserializeOwned>(
            field: &mut Vec<T>,
            value: &serde_json::Value,
        ) -> bool {
            match Vec::<T>::deserialize(value) {
                Ok(read) if !read.is_empty() => {
                    *field = read;
                    true
                }
                _ => false,
            }
        }
        self.clear_member(&name);
        let read = match name.as_str() {
            HANDOVER_OBLIGATIONS => read_into(&mut self.obligations, &value),
            HANDOVER_DECISIONS => read_into(&mut self.decisions, &value),
            HANDOVER_IDS => read_into(&mut self.ids, &value),
            HANDOVER_NEXT_ACTIONS => read_into(&mut self.next_actions, &value),
            _ => false,
        };
        if !read {
            self.other.insert(name, value);
        }
    }

    /// Hold nothing as the member `name`.
    fn clear_member(&mut self, name: &str) {
        self.other.remove(name);
        match name {
            HANDOVER_OBLIGATIONS => self.obligations.clear(),
            HANDOVER_DECISIONS => self.decisions.clear(),
            HANDOVER_IDS => self.ids.clear(),
            HANDOVER_NEXT_ACTIONS => self.next_actions.clear(),
            _ => {}
        }
    }

    /// The handover's members as they are stored: each member this version
    /// reads that holds something, and each member it keeps as it was read.
    fn members(&self) -> Result<serde_json::Map<String, serde_json::Value>, serde_json::Error> {
        let mut members: serde_json::Map<String, serde_json::Value> =
            self.other.clone().into_iter().collect();
        if !self.obligations.is_empty() {
            members.insert(
                HANDOVER_OBLIGATIONS.to_string(),
                serde_json::to_value(&self.obligations)?,
            );
        }
        if !self.decisions.is_empty() {
            members.insert(
                HANDOVER_DECISIONS.to_string(),
                serde_json::to_value(&self.decisions)?,
            );
        }
        if !self.ids.is_empty() {
            members.insert(HANDOVER_IDS.to_string(), serde_json::to_value(&self.ids)?);
        }
        if !self.next_actions.is_empty() {
            members.insert(
                HANDOVER_NEXT_ACTIONS.to_string(),
                serde_json::to_value(&self.next_actions)?,
            );
        }
        Ok(members)
    }

    /// The structured block a compaction's summary row carries this handover
    /// in: `{"handover": {...}}`, beside the summary's text.
    pub fn summary_block(&self) -> Result<crate::types::ContentBlock, serde_json::Error> {
        crate::types::ContentBlock::structured(&CompactionHandoverBlock {
            handover: self.clone(),
        })
    }

    /// The handover `message` carries, when it is a compaction's summary row
    /// that carries one. Read from the row's typed role and its structured
    /// block; the summary's text is not consulted.
    pub fn of_summary_row(message: &Message) -> Option<Self> {
        Self::of_summary_row_with_its_block(message).map(|(handover, _)| handover)
    }

    /// The handover `message` carries and the block it was read from, when
    /// `message` is a compaction's summary row that carries one.
    pub(crate) fn of_summary_row_with_its_block(
        message: &Message,
    ) -> Option<(Self, &crate::types::ContentBlock)> {
        let Message::User(user) = message else {
            return None;
        };
        if !user.transcript_role.is_compaction_summary() {
            return None;
        }
        user.content.iter().find_map(|block| {
            let data = block.structured_data()?;
            let read = serde_json::from_str::<CompactionHandoverBlock>(data.get()).ok()?;
            Some((read.handover, block))
        })
    }

    /// `block`, the block a handover was read from, with this handover in
    /// the place of the one it held: every other member of the block stays
    /// as it was read.
    pub(crate) fn in_the_block_it_was_read_from(
        &self,
        block: &crate::types::ContentBlock,
    ) -> Result<crate::types::ContentBlock, serde_json::Error> {
        let Some(data) = block.structured_data() else {
            return self.summary_block();
        };
        let mut members: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(data.get())?;
        members.insert(
            HANDOVER_BLOCK_MEMBER.to_string(),
            serde_json::Value::Object(self.members()?),
        );
        crate::types::ContentBlock::structured(&members)
    }
}

impl Serialize for CompactionHandover {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.members()
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for CompactionHandover {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let members =
            std::collections::BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
        let mut handover = Self::default();
        for (name, value) in members {
            handover.set_member(name, value);
        }
        Ok(handover)
    }
}

/// The member of a summary row's structured block that holds the handover.
const HANDOVER_BLOCK_MEMBER: &str = "handover";

/// The structured block a summary row carries a handover in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CompactionHandoverBlock {
    handover: CompactionHandover,
}

/// One id an agent hands over, with what it names.
///
/// Read tolerantly, like the handover that holds it: a member this version
/// does not know is kept as it was read. The handover tool refuses a call
/// whose id names one, so what an agent writes here is a label and an id.
/// Non-exhaustive: outside this crate an id is built with [`HandoverId::new`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HandoverId {
    /// What the id names ("work item", "schedule").
    pub label: String,
    /// The id, exactly as the system that issued it wrote it.
    pub id: String,
    /// Members this version does not know, kept as they were read.
    #[serde(flatten)]
    pub other: std::collections::BTreeMap<String, serde_json::Value>,
}

impl HandoverId {
    /// An id and what it names.
    pub fn new(label: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            id: id.into(),
            other: std::collections::BTreeMap::new(),
        }
    }
}

/// One call of the handover tool: the fields the agent names. A field it
/// names replaces that field of its handover (an empty list clears it); a
/// field it does not name stays as it was. Non-exhaustive: outside this
/// crate a call is read from JSON or built from [`Default`] with its fields
/// set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CompactionHandoverEdit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obligations: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<HandoverId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_actions: Option<Vec<String>>,
}

/// Category of the runtime notice that tells an agent a compaction is near
/// (a `Generic` system notice holding a
/// [`crate::types::SystemNoticeBlock::RuntimeNotice`] of this category, whose
/// payload is a [`CompactionNearNotice`]).
pub const COMPACTION_NEAR_NOTICE_CATEGORY: &str = "compaction_near";

/// What the notice of a near compaction records beside its sentence: the
/// tool the agent writes its handover with, and the session boundary the
/// notice was given at. One notice is given per compaction cycle: a notice
/// counts for the current cycle when its boundary is past the boundary of
/// the session's last compaction. Non-exhaustive: outside this crate it is
/// built with [`CompactionNearNotice::new`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CompactionNearNotice {
    /// Name of the handover tool.
    pub handover_tool: String,
    /// Session-scoped pre-LLM boundary index the notice was given at.
    pub session_boundary_index: u64,
}

impl CompactionNearNotice {
    /// A notice that names the handover tool and the boundary it is given at.
    pub fn new(handover_tool: impl Into<String>, session_boundary_index: u64) -> Self {
        Self {
            handover_tool: handover_tool.into(),
            session_boundary_index,
        }
    }

    /// The system notice that tells the model: a `Generic` notice whose body
    /// is the text the model reads, holding one runtime-notice block of
    /// category [`COMPACTION_NEAR_NOTICE_CATEGORY`] whose payload is this
    /// value. The payload is stored with the notice and is never sent to
    /// the model. The text ends by saying what a refused call leaves
    /// (nothing): every notice says so, whatever the run, and it predicts
    /// no permission.
    pub fn into_notice(self) -> Result<Message, serde_json::Error> {
        let payload = serde_json::to_value(&self)?;
        let body = format!(
            "Your context is close to being compacted: older turns will be replaced by a \
             summary written for you. What your next context must not lose, write down now \
             with `{}` (obligations, decisions, ids, next actions); it is carried over exactly \
             as you write it. A call that is refused (where the host has not permitted it, or \
             its arguments are invalid) records nothing, and nothing of it is carried over.",
            self.handover_tool
        );
        Ok(Message::SystemNotice(
            crate::types::SystemNoticeMessage::with_block(
                crate::types::SystemNoticeKind::Generic,
                Some(body),
                crate::types::SystemNoticeBlock::RuntimeNotice {
                    category: COMPACTION_NEAR_NOTICE_CATEGORY.into(),
                    detail: None,
                    payload: Some(payload),
                    content: Vec::new(),
                },
            ),
        ))
    }

    /// The notice `message` is, when it is one.
    pub fn of_notice(message: &Message) -> Option<Self> {
        let Message::SystemNotice(notice) = message else {
            return None;
        };
        notice.blocks.iter().find_map(|block| match block {
            crate::types::SystemNoticeBlock::RuntimeNotice {
                category,
                payload: Some(payload),
                ..
            } if category == COMPACTION_NEAR_NOTICE_CATEGORY => {
                serde_json::from_value(payload.clone()).ok()
            }
            _ => None,
        })
    }
}

/// What the handover tool answers an accepted call with, as structured data:
/// the fields it recorded, as it validated them. The compaction that folds
/// the call reads this answer of the tool, never the model's arguments.
/// Non-exhaustive: outside this crate it is built with
/// [`CompactionHandoverReceipt::new`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CompactionHandoverReceipt {
    /// The fields the call named, as the tool took them.
    pub recorded: CompactionHandoverEdit,
}

impl CompactionHandoverReceipt {
    /// The receipt of a call that recorded `recorded`.
    pub fn new(recorded: CompactionHandoverEdit) -> Self {
        Self { recorded }
    }

    /// The members a receipt recorded, when `data` is the structured answer
    /// of the handover tool. This is how a compaction reads a receipt: by
    /// its one member `recorded`, an object, and tolerantly, so that a
    /// receipt a newer version wrote (a field this version does not know, a
    /// member more in an id) is folded with everything it names
    /// ([`CompactionHandover::replace_members`]).
    pub fn recorded_members(
        data: &serde_json::value::RawValue,
    ) -> Option<std::collections::BTreeMap<String, serde_json::Value>> {
        #[derive(Deserialize)]
        struct Recorded {
            recorded: std::collections::BTreeMap<String, serde_json::Value>,
        }
        serde_json::from_str::<Recorded>(data.get())
            .ok()
            .map(|receipt| receipt.recorded)
    }
}

/// Why a handover call is refused. Non-exhaustive: a later version may
/// refuse a call for a reason this list does not hold.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CompactionHandoverEditError {
    /// The call names no field.
    #[error(
        "a handover call names at least one of `obligations`, `decisions`, `ids`, `next_actions`"
    )]
    NoField,
    /// A field holds more entries than a handover carries.
    #[error("`{field}` holds {entries} entries; a handover carries at most {max} per field")]
    TooManyEntries {
        field: &'static str,
        entries: usize,
        max: usize,
    },
    /// A field's entries are larger together than a handover carries.
    #[error("`{field}` holds {bytes} bytes; a handover carries at most {max} per field")]
    TooLarge {
        field: &'static str,
        bytes: usize,
        max: usize,
    },
    /// An entry is empty.
    #[error("`{field}` holds an empty entry")]
    EmptyEntry { field: &'static str },
    /// An id names a member a handover's id does not have.
    #[error("an entry of `ids` names `{member}`; an id is a `label` and an `id`")]
    UnknownIdMember { member: String },
}

impl CompactionHandoverEdit {
    /// The names of the fields the call names, in the handover's order.
    pub fn named_fields(&self) -> Vec<&'static str> {
        [
            ("obligations", self.obligations.is_some()),
            ("decisions", self.decisions.is_some()),
            ("ids", self.ids.is_some()),
            ("next_actions", self.next_actions.is_some()),
        ]
        .into_iter()
        .filter_map(|(field, named)| named.then_some(field))
        .collect()
    }

    /// Whether the call is one a handover takes: it names a field, and every
    /// field it names is within what a handover carries. Each field is
    /// replaced whole, so these bounds bound the whole handover.
    pub fn validate(&self) -> Result<(), CompactionHandoverEditError> {
        if self.named_fields().is_empty() {
            return Err(CompactionHandoverEditError::NoField);
        }
        let texts = [
            ("obligations", self.obligations.as_deref()),
            ("decisions", self.decisions.as_deref()),
            ("next_actions", self.next_actions.as_deref()),
        ];
        for (field, entries) in texts {
            let Some(entries) = entries else { continue };
            Self::within_bounds(
                field,
                entries.len(),
                entries.iter().map(String::len).sum(),
                entries.iter().any(|entry| entry.trim().is_empty()),
            )?;
        }
        if let Some(ids) = self.ids.as_deref() {
            if let Some(member) = ids.iter().find_map(|id| id.other.keys().next()) {
                return Err(CompactionHandoverEditError::UnknownIdMember {
                    member: member.clone(),
                });
            }
            Self::within_bounds(
                "ids",
                ids.len(),
                ids.iter().map(|id| id.label.len() + id.id.len()).sum(),
                ids.iter()
                    .any(|id| id.label.trim().is_empty() || id.id.trim().is_empty()),
            )?;
        }
        Ok(())
    }

    fn within_bounds(
        field: &'static str,
        entries: usize,
        bytes: usize,
        holds_an_empty_entry: bool,
    ) -> Result<(), CompactionHandoverEditError> {
        if entries > MAX_HANDOVER_FIELD_ENTRIES {
            return Err(CompactionHandoverEditError::TooManyEntries {
                field,
                entries,
                max: MAX_HANDOVER_FIELD_ENTRIES,
            });
        }
        if bytes > MAX_HANDOVER_FIELD_BYTES {
            return Err(CompactionHandoverEditError::TooLarge {
                field,
                bytes,
                max: MAX_HANDOVER_FIELD_BYTES,
            });
        }
        if holds_an_empty_entry {
            return Err(CompactionHandoverEditError::EmptyEntry { field });
        }
        Ok(())
    }

    /// Replace each field of `handover` the call names; keep the others. A
    /// field the call names is replaced whole, also where `handover` kept it
    /// as it was read ([`CompactionHandover::other`]).
    pub fn apply_to(self, handover: &mut CompactionHandover) {
        if let Some(obligations) = self.obligations {
            handover.other.remove(HANDOVER_OBLIGATIONS);
            handover.obligations = obligations;
        }
        if let Some(decisions) = self.decisions {
            handover.other.remove(HANDOVER_DECISIONS);
            handover.decisions = decisions;
        }
        if let Some(ids) = self.ids {
            handover.other.remove(HANDOVER_IDS);
            handover.ids = ids;
        }
        if let Some(next_actions) = self.next_actions {
            handover.other.remove(HANDOVER_NEXT_ACTIONS);
            handover.next_actions = next_actions;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// The types a released reader reads a system notice row with, copied
    /// from the last release (`MessageWire`, `SystemNoticeMessage`,
    /// `SystemNoticeKind` and the block reader `SystemNoticeBlockKnown` of
    /// `types.rs`): the same tags, the same closed set of notice kinds, and
    /// a runtime notice whose category is a string. The payload of the block
    /// kinds the near-compaction notice never holds is not modelled.
    #[allow(dead_code)]
    mod released_notice_reader {
        #[derive(Debug, serde::Deserialize)]
        #[serde(tag = "role", rename_all = "snake_case")]
        pub(super) enum Row {
            SystemNotice(Notice),
        }

        #[derive(Debug, serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub(super) struct Notice {
            pub(super) kind: Kind,
            #[serde(default)]
            pub(super) body: Option<String>,
            #[serde(default)]
            pub(super) blocks: Vec<Block>,
        }

        #[derive(Debug, PartialEq, Eq, serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub(super) enum Kind {
            Generic,
            Comms,
            ExternalEvent,
            McpPending,
            Mcp,
            BackgroundJob,
            ToolScope,
            ToolScopeWarning,
            AuthReauthRequired,
            ToolProcessRecovery,
        }

        #[derive(Debug, PartialEq, serde::Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        pub(super) enum Block {
            Comms(serde_json::Value),
            ExternalEvent(serde_json::Value),
            ToolConfig(serde_json::Value),
            Mcp(serde_json::Value),
            BackgroundJob(serde_json::Value),
            Auth(serde_json::Value),
            RuntimeNotice {
                category: String,
                #[serde(default)]
                detail: Option<String>,
                #[serde(default)]
                payload: Option<serde_json::Value>,
                #[serde(default)]
                content: Vec<serde_json::Value>,
            },
            ToolProcessInterrupted(serde_json::Value),
            ForkBoundary(serde_json::Value),
            Unknown(serde_json::Value),
        }
    }

    /// The notice of a near compaction is stored as a generic notice with
    /// one runtime-notice block, which a released reader's types take: the
    /// kind is one it knows and the category is a string to it. The model
    /// is sent the sentence and nothing of what the block stores.
    #[test]
    fn a_released_reader_reads_the_near_compaction_notice_as_a_runtime_notice() {
        let notice = CompactionNearNotice {
            handover_tool: COMPACTION_HANDOVER_TOOL_NAME.to_string(),
            session_boundary_index: 7,
        };
        let message = notice.clone().into_notice().unwrap();
        assert_eq!(
            CompactionNearNotice::of_notice(&message),
            Some(notice),
            "this build reads back the notice it wrote"
        );

        // What the model is sent: the sentence, which names the tool, and
        // neither the payload nor the category.
        let row = match &message {
            Message::SystemNotice(row) => Some(row),
            _ => None,
        }
        .unwrap();
        let sent = row.model_projection_text();
        assert!(sent.contains("`memory_handover`"), "{sent}");
        for stored_only in [
            "session_boundary_index",
            "handover_tool",
            COMPACTION_NEAR_NOTICE_CATEGORY,
        ] {
            assert!(
                !sent.contains(stored_only),
                "`{stored_only}` is stored, not sent: {sent}"
            );
        }
        assert_eq!(row.model_projection_lead_text(), sent);

        // The stored form, member for member.
        let payload = serde_json::json!({
            "handover_tool": "memory_handover",
            "session_boundary_index": 7,
        });
        let stored = serde_json::to_value(&message).unwrap();
        assert_eq!(stored["role"], "system_notice");
        assert_eq!(stored["kind"], "generic");
        assert_eq!(
            stored["blocks"],
            serde_json::json!([{
                "type": "runtime_notice",
                "category": "compaction_near",
                "payload": payload,
            }])
        );

        // The released reader's types take it, as a runtime notice.
        let released_notice_reader::Row::SystemNotice(read) =
            serde_json::from_value::<released_notice_reader::Row>(stored).unwrap();
        assert_eq!(read.kind, released_notice_reader::Kind::Generic);
        assert_eq!(read.body, row.body);
        assert_eq!(
            read.blocks,
            vec![released_notice_reader::Block::RuntimeNotice {
                category: "compaction_near".to_string(),
                detail: None,
                payload: Some(payload),
                content: Vec::new(),
            }],
            "one runtime-notice block"
        );
    }

    /// The notice the model is sent says what a refused handover call
    /// leaves: nothing. Every notice says so, whatever the run, and it
    /// predicts no permission.
    #[test]
    fn the_near_compaction_notice_says_a_refused_call_records_nothing() {
        let message = CompactionNearNotice::new(COMPACTION_HANDOVER_TOOL_NAME, 7)
            .into_notice()
            .unwrap();
        let row = match &message {
            Message::SystemNotice(row) => Some(row),
            _ => None,
        }
        .unwrap();
        let sent = row.model_projection_text();
        assert!(
            sent.ends_with(
                "A call that is refused (where the host has not permitted it, or its arguments \
                 are invalid) records nothing, and nothing of it is carried over."
            ),
            "the notice does not say what a refused call leaves: {sent}"
        );
    }

    #[test]
    fn curated_compaction_summary_rejects_empty_text() {
        assert!(matches!(
            CuratedCompactionSummary::new(""),
            Err(CompactionCuratorError::EmptySummary)
        ));
        assert!(matches!(
            CuratedCompactionSummary::new("   \n\t"),
            Err(CompactionCuratorError::EmptySummary)
        ));
    }

    #[test]
    fn curated_compaction_summary_round_trips_text() {
        let summary = CuratedCompactionSummary::new("curated summary").unwrap();
        assert_eq!(summary.as_str(), "curated summary");
        assert_eq!(summary.into_string(), "curated summary");
    }

    fn summary_model(
        context_window: Option<u32>,
        max_input_tokens: Option<u32>,
    ) -> crate::ModelProfileWitness {
        let mut config = crate::Config::default();
        config.models.custom.insert(
            "summary-budget-model".to_string(),
            crate::config::CustomModelConfig {
                provider: crate::Provider::OpenAI,
                display_name: None,
                context_window,
                max_input_tokens,
                max_output_tokens: Some(8_192),
                vision: None,
                web_search: None,
                call_timeout_secs: None,
            },
        );
        crate::ModelRegistry::from_config(
            &config,
            *crate::model_profile::test_catalog::TEST_CATALOG,
        )
        .unwrap()
        .profile_witness_for_provider(crate::Provider::OpenAI, "summary-budget-model")
        .unwrap()
    }

    #[test]
    fn summarization_source_budget_is_two_bytes_per_token_of_the_input_window() {
        // The window less the summary's output reserve, less the prompt.
        let budget = SummarizationSourceBudget::for_summary_model(
            &summary_model(Some(200_000), None),
            4_096,
            "summarize",
        )
        .unwrap();
        assert_eq!(budget.bytes(), (200_000 - 4_096) * 2 - 9);

        // A separate input ceiling caps the input side.
        let budget = SummarizationSourceBudget::for_summary_model(
            &summary_model(Some(200_000), Some(50_000)),
            4_096,
            "",
        )
        .unwrap();
        assert_eq!(budget.bytes(), 50_000 * 2);

        // An output reserve that fills the window leaves the 4 KiB floor.
        let budget = SummarizationSourceBudget::for_summary_model(
            &summary_model(Some(4_000), None),
            4_096,
            "",
        )
        .unwrap();
        assert_eq!(budget.bytes(), 4 * 1024);

        // A model without a declared window has no model budget.
        assert_eq!(
            SummarizationSourceBudget::for_summary_model(&summary_model(None, None), 4_096, ""),
            None
        );
    }

    #[test]
    fn summarization_source_budget_from_the_threshold_is_a_quarter_with_a_floor() {
        assert_eq!(
            SummarizationSourceBudget::from_compaction_threshold(160_000).bytes(),
            40_000
        );
        assert_eq!(
            SummarizationSourceBudget::from_compaction_threshold(1_000).bytes(),
            4 * 1024
        );
    }

    #[test]
    fn request_byte_trigger_threshold_is_four_fifths_of_the_cap() {
        let config = CompactionConfig {
            max_request_bytes: Some(10_000_000),
            ..CompactionConfig::default()
        };
        assert_eq!(config.request_byte_trigger_threshold(), Some(8_000_000));

        // Default None keeps the byte trigger disabled (pre-incident behavior).
        assert_eq!(
            CompactionConfig::default().request_byte_trigger_threshold(),
            None
        );
    }

    #[test]
    fn provider_and_configured_request_caps_compose_by_minimum() {
        let pressure = ProviderRequestPressure::new(1, Some(8_000_000));
        assert_eq!(pressure.effective_cap(Some(10_000_000)), Some(8_000_000));
        assert_eq!(pressure.effective_cap(Some(6_000_000)), Some(6_000_000));
        assert_eq!(
            pressure.trigger_threshold(Some(10_000_000)),
            Some(6_400_000)
        );
        assert_eq!(pressure.trigger_threshold(Some(6_000_000)), Some(4_800_000));
        assert_eq!(
            ProviderRequestPressure::new(1, None).effective_cap(Some(6_000_000)),
            Some(6_000_000)
        );
        assert_eq!(
            ProviderRequestPressure::new(1, Some(8_000_000)).effective_cap(None),
            Some(8_000_000)
        );
    }

    #[test]
    fn byte_only_constructor_does_not_claim_provider_token_truth() {
        let byte_only = ProviderRequestPressure::new(2_400, None);
        assert_eq!(byte_only.provider_issued_input_tokens, None);

        let counted = byte_only.with_provider_issued_input_tokens(731);
        assert_eq!(counted.provider_issued_input_tokens, Some(731));
    }
}
