//! Per-model capability rows for OpenAI models.
//!
//! All values are cited against authoritative OpenAI primary sources:
//! `developers.openai.com/api/docs/models/*`, `developers.openai.com/api/docs/guides/reasoning`,
//! `openai.com/index/*`, and the Codex model index.

use meerkat_core::Provider;
use meerkat_core::model_profile::capabilities::{
    AnthropicDisabledThinking, EffortLevel, ModelCapabilities, OpenAiPromptCacheMode,
    OpenAiPromptCacheTtl, OpenAiReasoningContext, OpenAiReasoningMode,
    OpenAiResponsesParamCapabilities, OpenAiTextVerbosity, ThinkingSupport,
};
use meerkat_core::model_profile::catalog::{ModelReleaseStage, ModelTier};

/// Astra is reasoning-only; `none` and `minimal` are not supported.
/// Source: https://developers.openai.com/api/docs/models/gpt-6-astra
///
/// GPT-6.1 Sol, GPT-6.2 Astra and GPT-6.2 Sol list the same levels. For the
/// two GPT-6.2 models OpenAI documents only that the API rejects `none`
/// (their model pages and https://developers.openai.com/api/docs/guides/reasoning);
/// live calls to the Responses API on 17 Nov 2026 accepted `low`, `medium`,
/// `high`, `xhigh` and `max` and refused `none` and `minimal` on both.
///
/// GPT-6.3 Astra uses the ladder too: its model page names `low`, `medium`,
/// `high`, `xhigh` and `max` as the fixed reasoning efforts
/// (https://developers.openai.com/api/docs/models/gpt-6.3-astra, as read on
/// 11 Dec 2026).
const GPT6_ASTRA_EFFORT: &[EffortLevel] = &[
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
    EffortLevel::Max,
];

/// GPT-6 Sol, GPT-6 Luna and GPT-6.1 Terra accept the full ladder including
/// `none`; the documented default is `medium`. Chat Completions supports
/// function calling for Sol and Luna only with `reasoning_effort: none`, and
/// Terra's tool calling requires the Responses API; meerkat drives all three
/// through the Responses API, where function calling is unrestricted.
/// Sources:
///   - https://developers.openai.com/api/docs/models/gpt-6-sol
///   - https://developers.openai.com/api/docs/models/gpt-6-luna
///   - https://developers.openai.com/api/docs/models/gpt-6.1-terra
const GPT6_SOL_LUNA_EFFORT: &[EffortLevel] = &[
    EffortLevel::None,
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
    EffortLevel::Max,
];

/// Reasoning-effort levels accepted by recent GPT-5.x models (5.4, 5.5, 5.5-pro).
///
/// Verified against the live API: `minimal` is rejected with
/// "Supported values are: 'none', 'low', 'medium', 'high', and 'xhigh'."
/// Earlier docs implying `minimal` support appear to apply only to older
/// GPT-5.x models. Default is `none` — opt-in reasoning.
const GPT5_RECENT_EFFORT: &[EffortLevel] = &[
    EffortLevel::None,
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
];

/// Reasoning-effort levels accepted by the GPT-5.6 family.
///
/// Source: https://developers.openai.com/api/docs/guides/latest-model
/// (`max` is the new API effort value; Codex `ultra` is a separate
/// multi-agent product mode, not a `reasoning.effort` wire value).
const GPT56_EFFORT: &[EffortLevel] = &[
    EffortLevel::None,
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
    EffortLevel::Max,
];

/// Prompt-cache lifetimes accepted by GPT-5.6 and later (every GPT-5.6 and
/// GPT-6 row): `30m` (OpenAI's default, the one Meerkat requests by default)
/// and `12h` (an explicit opt-in).
///
/// Source: https://developers.openai.com/api/docs/guides/prompt-caching
/// ("Summary of model differences", GPT-5.6 and later: supported values
/// `"30m"` (default) or `"12h"`, a minimum lifetime of 30 minutes or 12
/// hours, cache writes billed at 1.25x for `"30m"` and 2.5x for `"12h"`;
/// GPT-5.5, GPT-5.5 Pro and earlier models set `prompt_cache_retention`
/// instead).
const GPT56_AND_LATER_PROMPT_CACHE_TTLS: &[OpenAiPromptCacheTtl] = &[
    OpenAiPromptCacheTtl::ThirtyMinutes,
    OpenAiPromptCacheTtl::TwelveHours,
];

const GPT56_RESPONSES_PARAMS: OpenAiResponsesParamCapabilities = OpenAiResponsesParamCapabilities {
    reasoning_modes: &[OpenAiReasoningMode::Standard, OpenAiReasoningMode::Pro],
    reasoning_contexts: &[
        OpenAiReasoningContext::Auto,
        OpenAiReasoningContext::CurrentTurn,
        OpenAiReasoningContext::AllTurns,
    ],
    text_verbosity_levels: &[
        OpenAiTextVerbosity::Low,
        OpenAiTextVerbosity::Medium,
        OpenAiTextVerbosity::High,
    ],
    prompt_cache_modes: &[
        OpenAiPromptCacheMode::Implicit,
        OpenAiPromptCacheMode::Explicit,
    ],
    default_prompt_cache_mode: Some(OpenAiPromptCacheMode::Explicit),
    prompt_cache_ttls: GPT56_AND_LATER_PROMPT_CACHE_TTLS,
    supports_in_memory_prompt_cache_retention: false,
};

/// GPT-6 prompt-cache controls. The reasoning-mode, reasoning-context and
/// text-verbosity ladders are GPT-5.6-only controls and stay empty here; only
/// the prompt-cache regime is shared.
///
/// Sources:
///   - https://developers.openai.com/api/docs/guides/prompt-caching
///     ("GPT-5.6 and later": implicit breakpoints at the end of the latest
///     eligible message, explicit breakpoints supported, `30m` (default) and
///     `12h` TTLs; "You can add explicit breakpoints without turning off the
///     implicit breakpoint")
///   - https://developers.openai.com/api/docs/guides/latest-model
///     (gpt-6-astra is the latest model; migrating replaces
///     `prompt_cache_retention` with `prompt_cache_options.ttl` = `"30m"`)
///   - https://developers.openai.com/api/docs/models/gpt-6-astra
///     (prompt caching supported, priced cache writes)
const GPT6_RESPONSES_PARAMS: OpenAiResponsesParamCapabilities = OpenAiResponsesParamCapabilities {
    reasoning_modes: &[],
    reasoning_contexts: &[],
    text_verbosity_levels: &[],
    prompt_cache_modes: &[
        OpenAiPromptCacheMode::Implicit,
        OpenAiPromptCacheMode::Explicit,
    ],
    // Implicit by default: explicit mode marks every input, which would
    // re-bill each live session's transcript once when adopted and relies on
    // unspecified behaviour when more than four marked prefixes are
    // uncached. Implicit mode plus the single turn anchor keeps fork_off
    // children cacheable (#1235). Explicit stays available as an opt-in.
    default_prompt_cache_mode: Some(OpenAiPromptCacheMode::Implicit),
    prompt_cache_ttls: GPT56_AND_LATER_PROMPT_CACHE_TTLS,
    supports_in_memory_prompt_cache_retention: false,
};

/// Reasoning-effort levels accepted by GPT-5.3 Codex.
///
/// Source: https://developers.openai.com/api/docs/models/gpt-5.3-codex
/// (Codex is a reasoning-only model — no `none`/`minimal`).
const GPT5_3_CODEX_EFFORT: &[EffortLevel] = &[
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
];

/// Reasoning-effort levels accepted by `gpt-realtime-2`.
///
/// Sources:
///   - https://developers.openai.com/api/docs/models/gpt-realtime-2
///   - https://openai.com/index/advancing-voice-intelligence-with-new-models-in-the-api/
///
/// "Developers can now select from minimal, low, medium, high, and xhigh
/// reasoning levels, with low as the default" — gpt-realtime-2 introduced
/// configurable reasoning over the audio-first streaming substrate.
const REALTIME_2_EFFORT: &[EffortLevel] = &[
    EffortLevel::Minimal,
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
];

/// Capability rows for OpenAI catalog models.
pub const CAPABILITIES: &[ModelCapabilities] = &[
    // Source: https://developers.openai.com/api/docs/models/gpt-6-astra
    // Text/image input and text output through ordinary Responses function
    // calling. The output allowance includes reasoning tokens. GPT-5.6-only
    // reasoning controls and non-OpenAI backend support are not implied by
    // this row; the GPT-5.6-and-later prompt-cache regime is.
    ModelCapabilities {
        id: "gpt-6-astra",
        provider: Provider::OpenAI,
        display_name: "GPT-6 Astra",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-6",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: Some(922_000),
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT6_ASTRA_EFFORT,
        openai_responses_params: Some(GPT6_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Source: https://developers.openai.com/api/docs/models/gpt-6-sol
    // Built for complex coding and agentic workflows. 1,050,000 context window with a separate
    // 922,000 input ceiling, 128,000 max output (reasoning tokens included),
    // text/image input, text output, knowledge cutoff 2026-04-20. Pricing at
    // catalog time: $2 input / $0.20 cached input / $10 output per
    // MTok. Responses, Chat Completions and Batch; no Realtime/Live.
    ModelCapabilities {
        id: "gpt-6-sol",
        provider: Provider::OpenAI,
        display_name: "GPT-6 Sol",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-6",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: Some(922_000),
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT6_SOL_LUNA_EFFORT,
        openai_responses_params: Some(GPT6_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Source: https://developers.openai.com/api/docs/models/gpt-6.1-sol
    // Near-Astra performance at lower cost for complex coding, computer use
    // and professional work. 1,050,000 context window with a separate 922,000
    // input ceiling, 128,000 max output (reasoning tokens included),
    // text/image input, text output, knowledge cutoff 2026-04-30. Pricing at
    // catalog time: $2 input / $0.10 cached input / $10 output per MTok.
    // Responses, Chat Completions (no tool calling there) and Batch; no
    // Realtime/Live. Effort ladder matches Astra: `none`/`minimal` are not
    // supported.
    ModelCapabilities {
        id: "gpt-6.1-sol",
        provider: Provider::OpenAI,
        display_name: "GPT-6.1 Sol",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-6",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: Some(922_000),
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT6_ASTRA_EFFORT,
        openai_responses_params: Some(GPT6_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Sources:
    //   - https://developers.openai.com/api/docs/models/gpt-6.1-terra
    //   - https://developers.openai.com/api/docs/pricing
    //   - https://developers.openai.com/api/docs/guides/prompt-caching
    //
    // A fast, efficient model for visual reasoning, precise computer use and
    // clear, natural writing (matching product photos to catalog entries,
    // interpreting technical drawings, acting on application screens).
    // 1,050,000 context window with a separate 922,000 input ceiling, 128,000
    // max output, text/image input, text output, knowledge cutoff 2026-06-01.
    // Pricing at catalog time: $1 input / $0.05 cached input / $5 output per
    // MTok, cache writes $1.25 (`30m`) or $2.50 (`12h`); above 272K input
    // tokens the input and cache rates double and output is 1.5x. The
    // prompt-caching guide prices its cache reads at 0.05x input under the
    // GPT-5.6-and-later rules. Responses, Chat Completions (tool calling
    // requires Responses) and Batch; no Realtime/Live. Effort ladder matches
    // Sol and Luna: `none` through `max`, default `medium`.
    ModelCapabilities {
        id: "gpt-6.1-terra",
        provider: Provider::OpenAI,
        display_name: "GPT-6.1 Terra",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-6",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: Some(922_000),
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT6_SOL_LUNA_EFFORT,
        openai_responses_params: Some(GPT6_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Sources:
    //   - https://developers.openai.com/api/docs/models/gpt-6.2-astra (as
    //     read on 17 Nov 2026): the limits, modalities, knowledge cutoff,
    //     prices, endpoints and features below
    //   - https://developers.openai.com/api/docs/guides/reasoning (the API
    //     rejects reasoning effort `none`)
    //   - live calls to the Responses API on 17 Nov 2026, 21:40 UTC: the
    //     effort levels
    //
    // The most capable model for the hardest projects, from start to finish:
    // it can build and revise software, use a computer and work with
    // documents. From the model page: 1,050,000 context window, 922,000 max
    // input tokens, 128,000 max output tokens, text/image input, text
    // output, knowledge cutoff 2026-05-18. Pricing at catalog time, from the
    // same page: $8 input / $0.40 cached input / $40 output per MTok, cache
    // writes $10; above 272K input tokens the input and cache rates double
    // and output is 1.5x. Endpoints on the page: Responses, Chat Completions
    // and Batch; it lists the Realtime endpoint as not supported. Its
    // features include streaming, function calling, structured outputs, web
    // search and prompt caching. Effort levels: the page and the guide say
    // only that `none` is rejected; live calls accepted `low`, `medium`,
    // `high`, `xhigh` and `max` and refused `none` and `minimal` (HTTP 400,
    // `unsupported_value`). With no level set the provider answered at
    // `medium`. The provider default is selected separately in catalog.rs.
    ModelCapabilities {
        id: "gpt-6.2-astra",
        provider: Provider::OpenAI,
        display_name: "GPT-6.2 Astra",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-6",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: Some(922_000),
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT6_ASTRA_EFFORT,
        openai_responses_params: Some(GPT6_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Sources:
    //   - https://developers.openai.com/api/docs/models/gpt-6.2-sol (as read
    //     on 17 Nov 2026): the limits, modalities, knowledge cutoff, prices,
    //     endpoints and features below
    //   - https://developers.openai.com/api/docs/guides/reasoning (the API
    //     rejects reasoning effort `none`)
    //   - live calls to the Responses API on 17 Nov 2026, 21:40 UTC: the
    //     effort levels
    //
    // The go-to model for everyday work, from coding to powering agents at
    // scale. From the model page: 1,050,000 context window, 922,000 max
    // input tokens, 128,000 max output tokens, text/image input, text
    // output, knowledge cutoff 2026-06-01. Pricing at catalog time, from the
    // same page: $2 input / $0.10 cached input / $10 output per MTok, cache
    // writes $2.50; above 272K input tokens the input and cache rates double
    // and output is 1.5x. Endpoints on the page: Responses, Chat Completions
    // and Batch; it lists the Realtime endpoint as not supported. Its
    // features include streaming, function calling, structured outputs, web
    // search and prompt caching. Effort levels: the page and the guide say
    // only that `none` is rejected; live calls accepted `low`, `medium`,
    // `high`, `xhigh` and `max` and refused `none` and `minimal` (HTTP 400,
    // `unsupported_value`). With no level set the provider answered at
    // `medium`.
    ModelCapabilities {
        id: "gpt-6.2-sol",
        provider: Provider::OpenAI,
        display_name: "GPT-6.2 Sol",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-6",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: Some(922_000),
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT6_ASTRA_EFFORT,
        openai_responses_params: Some(GPT6_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Sources:
    //   - https://developers.openai.com/api/docs/models/gpt-6.3-astra (as
    //     read on 11 Dec 2026): the limits, modalities, knowledge cutoff,
    //     prices, endpoints, features and fixed reasoning efforts below
    //   - https://developers.openai.com/api/docs/guides/latest-model (as
    //     read on 11 Dec 2026): a request written for GPT-6.2 Astra carries
    //     over; the model takes neither Pro mode nor the Ultrafast service
    //     tier
    //   - https://developers.openai.com/api/docs/guides/reasoning
    //
    // A reasoning model for complex coding, visual design and research, the
    // successor of GPT-6.2 Astra. From the model page: 1,050,000 context
    // window, 922,000 max input tokens, 128,000 max output tokens,
    // text/image/audio input, text output, knowledge cutoff 2026-05-18. The
    // catalog has no member for audio input and the row does not offer it.
    // Pricing at catalog time, from the same page: $8 input / $0.40 cached
    // input / $40 output per MTok, cache writes $10; above 272K input tokens
    // the whole request is billed at $16 / $0.80 / $60, with cache writes at
    // $20 (30 minutes) or $40 (12 hours). Endpoints on the page: Responses,
    // Chat Completions and Batch; it lists the Realtime endpoint as not
    // supported. Its features include streaming, function calling,
    // structured outputs, web search and prompt caching. Effort levels: the
    // page lists `low`, `medium`, `high`, `xhigh` and `max` as the fixed
    // efforts. The page also describes persistent reasoning, for which the
    // effort is left out; Meerkat does not offer it, and it sends neither
    // `reasoning.mode` nor `service_tier` for this row. The provider default
    // is selected separately in catalog.rs.
    ModelCapabilities {
        id: "gpt-6.3-astra",
        provider: Provider::OpenAI,
        display_name: "GPT-6.3 Astra",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-6",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: Some(922_000),
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT6_ASTRA_EFFORT,
        openai_responses_params: Some(GPT6_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Source: https://developers.openai.com/api/docs/models/gpt-6-luna
    // The efficient GPT-6 tier for focused, high-volume tasks. 1,050,000 context window with a separate
    // 922,000 input ceiling, 128,000 max output (reasoning tokens included),
    // text/image input, text output, knowledge cutoff 2026-05-18. Pricing at
    // catalog time: $0.10 input / $0.01 cached input / $0.50 output per
    // MTok. Responses, Chat Completions and Batch; no Realtime/Live.
    ModelCapabilities {
        id: "gpt-6-luna",
        provider: Provider::OpenAI,
        display_name: "GPT-6 Luna",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-6",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: Some(922_000),
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT6_SOL_LUNA_EFFORT,
        openai_responses_params: Some(GPT6_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT-5.6 Sol / Terra / Luna (plus the official Sol alias)
    //
    // Sources:
    //   - https://developers.openai.com/api/docs/models/gpt-5.6-sol
    //   - https://developers.openai.com/api/docs/models/gpt-5.6-terra
    //   - https://developers.openai.com/api/docs/models/gpt-5.6-luna
    //   - https://developers.openai.com/api/docs/guides/latest-model
    //
    // Availability remains a limited preview for selected trusted partners
    // and organizations. All three expose a 1,050,000-token context window, 128,000-token max
    // output, text+image input, text output, Responses/Chat Completions/Batch,
    // structured outputs, function calling, image generation, and web search.
    // GPT-5.6 defaults to medium reasoning and adds the `max` effort tier.
    // Sampling and legacy penalty/seed fields stay conservative: the current
    // Responses Create contract does not establish model-specific support for
    // them. The 600s timeout is the existing Meerkat operational default for
    // standard frontier OpenAI requests.
    ModelCapabilities {
        id: "gpt-5.6-sol",
        provider: Provider::OpenAI,
        display_name: "GPT-5.6 Sol",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-5",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: None,
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT56_EFFORT,
        openai_responses_params: Some(GPT56_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    ModelCapabilities {
        id: "gpt-5.6-terra",
        provider: Provider::OpenAI,
        display_name: "GPT-5.6 Terra",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-5",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: None,
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT56_EFFORT,
        openai_responses_params: Some(GPT56_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    ModelCapabilities {
        id: "gpt-5.6-luna",
        provider: Provider::OpenAI,
        display_name: "GPT-5.6 Luna",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-5",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: None,
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT56_EFFORT,
        openai_responses_params: Some(GPT56_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Official alias: gpt-5.6 routes to gpt-5.6-sol.
    // Keep it catalog-owned so selection does not fall back to prefix inference.
    ModelCapabilities {
        id: "gpt-5.6",
        provider: Provider::OpenAI,
        display_name: "GPT-5.6 Sol",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-5",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: None,
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT56_EFFORT,
        openai_responses_params: Some(GPT56_RESPONSES_PARAMS),
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT-5.5
    //
    // Successor to GPT-5.4. Capability shape is a catalog-owned row so
    // request policy does not infer facts from the model name.
    ModelCapabilities {
        id: "gpt-5.5",
        provider: Provider::OpenAI,
        display_name: "GPT-5.5",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-5",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: None,
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT5_RECENT_EFFORT,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: true,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT-5.5 Pro
    //
    // Pro tier of GPT-5.5. The long-running timeout is explicit catalog data,
    // not derived from the `-pro` suffix.
    // Source: https://developers.openai.com/api/docs/models/gpt-5.5-pro
    // ("some requests may take several minutes to finish"; streaming is not
    // listed).
    ModelCapabilities {
        id: "gpt-5.5-pro",
        provider: Provider::OpenAI,
        display_name: "GPT-5.5 Pro",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-5",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: None,
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT5_RECENT_EFFORT,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: true,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(7200),
        // "Some requests may take several minutes to finish" and the model
        // page lists no streaming: the response can stay silent until it
        // completes, so the window is the row's call timeout.
        stream_inactivity_timeout_secs: Some(7200),
        supports_forced_tool_choice: true,
    },
    // GPT-5.4
    //
    // Sources:
    //   - Model page:
    //     https://developers.openai.com/api/docs/models/gpt-5.4
    //     (context 1,050,000; max output 128,000; reasoning opt-in default none)
    //   - Reasoning guide:
    //     https://developers.openai.com/api/docs/guides/reasoning
    //
    // Demoted to Supported with the GPT-5.5 release; remains a fully
    // supported choice. The provider default is selected separately in
    // catalog.rs.
    ModelCapabilities {
        id: "gpt-5.4",
        provider: Provider::OpenAI,
        display_name: "GPT-5.4",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-5",
        google_backend_scope: None,
        context_window: Some(1_050_000),
        max_input_tokens: None,
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        // Primary docs on the model page do not definitively state
        // temperature acceptance when reasoning is `none`. Stay with the
        // conservative pre-refactor stance (reject) until confirmed.
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT5_RECENT_EFFORT,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: true,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT-5.4 mini
    //
    // Sources:
    //   - Model page:
    //     https://developers.openai.com/api/docs/models/gpt-5.4-mini
    //     (model type reasoning; current snapshot gpt-5.4-mini-2026-03-17)
    //   - Changelog:
    //     https://developers.openai.com/api/docs/changelog
    //     (Chat Completions + Responses API; supports tool search,
    //      built-in computer use, and compaction)
    ModelCapabilities {
        id: "gpt-5.4-mini",
        provider: Provider::OpenAI,
        display_name: "GPT-5.4 Mini",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-5",
        google_backend_scope: None,
        context_window: Some(128_000),
        max_input_tokens: None,
        max_output_tokens: Some(16_384),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT5_RECENT_EFFORT,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: true,
        supports_structured_output: true,
        supports_legacy_penalties: true,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT-5.3 Codex
    //
    // Sources:
    //   - Model page:
    //     https://developers.openai.com/api/docs/models/gpt-5.3-codex
    //     (context 400,000; max output 128,000; reasoning always-on)
    //   - Announcement:
    //     https://openai.com/index/introducing-gpt-5-3-codex/
    //   - Web search: not listed among Codex-supported tools on the model page
    ModelCapabilities {
        id: "gpt-5.3-codex",
        provider: Provider::OpenAI,
        display_name: "GPT-5.3 Codex",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "codex",
        google_backend_scope: None,
        context_window: Some(400_000),
        max_input_tokens: None,
        max_output_tokens: Some(128_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: false,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: true,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: GPT5_3_CODEX_EFFORT,
        openai_responses_params: None,
        supports_web_search: false,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: true,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT Live 1 Codex
    //
    // Private, pre-release ChatGPT-brokered realtime voice model. This row
    // records only capabilities established by the validated direct protocol
    // probe. Unknown context and output limits stay unknown rather than being
    // copied from the public Realtime family. Its Experimental release stage
    // requires a separate, off-by-default admission path and must never select
    // the public Realtime factory.
    ModelCapabilities {
        id: "gpt-live-1-codex",
        provider: Provider::OpenAI,
        display_name: "GPT Live 1 Codex (Experimental)",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Experimental,
        model_family: "gpt-live",
        google_backend_scope: None,
        context_window: None,
        max_input_tokens: None,
        max_output_tokens: None,
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: false,
        image_tool_results: false,
        inline_video: false,
        realtime: true,
        realtime_supports_provider_managed_turns: true,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: true,
        realtime_transcript_supported: true,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: &[],
        openai_responses_params: None,
        supports_web_search: false,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: false,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        // Live transport owns its finer-grained readiness, finalization, and
        // close deadlines. This is the catalog-required loose ceiling for any
        // synchronous provider operation around the channel lifecycle.
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT Live 1.1
    //
    // Public OpenAI Live API voice model (`/v1/live/sessions`), released
    // 2026-11-19: the default of the public Live path. It runs on the same
    // public Live protocol as GPT Live 1 (continuous audio, provider-owned turn
    // detection, client delegation to the channel-bound Meerkat executor) and
    // improves multilingual pronunciation, accent consistency and
    // transcription. Like every `gpt-live` row it is reached only through the
    // WebRTC `live/open` seam with an execution identity, never the Realtime
    // WebSocket factory. Context and output limits are not published for the
    // Live API and stay unknown rather than being copied from Realtime.
    ModelCapabilities {
        id: "gpt-live-1.1",
        provider: Provider::OpenAI,
        display_name: "GPT Live 1.1",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-live",
        google_backend_scope: None,
        context_window: None,
        max_input_tokens: None,
        max_output_tokens: None,
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: false,
        image_tool_results: false,
        inline_video: false,
        realtime: true,
        realtime_supports_provider_managed_turns: true,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: true,
        realtime_transcript_supported: true,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: &[],
        openai_responses_params: None,
        supports_web_search: false,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: false,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        // Live transport owns its finer-grained readiness, finalization, and
        // close deadlines. This is the catalog-required loose ceiling for any
        // synchronous provider operation around the channel lifecycle.
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT Live 1
    //
    // Original public OpenAI Live API voice model (`/v1/live/sessions`), kept
    // for hosts that pin its behaviour; GPT Live 1.1 above is the default.
    // Live audio runs continuously with provider-owned turn detection; the
    // voice model speaks while a client delegation hands work to the
    // channel-bound Meerkat executor. The `gpt-live` family never selects the
    // Realtime WebSocket factory: it is reached only through the WebRTC
    // `live/open` seam with an execution identity. Context and output limits
    // are not published for the Live API and stay unknown rather than being
    // copied from Realtime.
    ModelCapabilities {
        id: "gpt-live-1",
        provider: Provider::OpenAI,
        display_name: "GPT Live 1",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-live",
        google_backend_scope: None,
        context_window: None,
        max_input_tokens: None,
        max_output_tokens: None,
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: false,
        image_tool_results: false,
        inline_video: false,
        realtime: true,
        realtime_supports_provider_managed_turns: true,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: true,
        realtime_transcript_supported: true,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: &[],
        openai_responses_params: None,
        supports_web_search: false,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: false,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        // Live transport owns its finer-grained readiness, finalization, and
        // close deadlines. This is the catalog-required loose ceiling for any
        // synchronous provider operation around the channel lifecycle.
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // GPT Live 1.2
    // Source: https://developers.openai.com/api/docs/models/gpt-live-1.2
    //
    // Opt in through the same public Live WebRTC voice path. The provider
    // also accepts live video, but this adapter negotiates audio only. Live
    // context and token limits remain unpublished. The host default stays 1.1.
    ModelCapabilities {
        id: "gpt-live-1.2",
        provider: Provider::OpenAI,
        display_name: "GPT Live 1.2",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-live",
        google_backend_scope: None,
        context_window: None,
        max_input_tokens: None,
        max_output_tokens: None,
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: false,
        image_tool_results: false,
        inline_video: false,
        realtime: true,
        realtime_supports_provider_managed_turns: true,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: true,
        realtime_transcript_supported: true,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: false,
        supports_top_p: false,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: &[],
        openai_responses_params: None,
        supports_web_search: false,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: false,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        // Live transport owns its finer-grained readiness, finalization, and
        // close deadlines. This is the catalog-required loose ceiling for any
        // synchronous provider operation around the channel lifecycle.
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // gpt-realtime-2
    //
    // OpenAI's canonical realtime model (supersedes gpt-realtime / gpt-4o-realtime-preview).
    // gpt-realtime-2: OpenAI's current canonical realtime voice model.
    //
    // Audio-first streaming model used via the realtime WebSocket API.
    // Tool-calling supported via realtime session function declarations.
    // Accepts text + audio + image input; emits text + audio output.
    // Configurable reasoning effort (minimal/low/medium/high/xhigh, default
    // low) — this is the first realtime generation with reasoning.
    // Structured outputs are NOT supported (per OpenAI model docs).
    //
    // Verified specs (May 2026):
    //   - context window: 128,000 tokens
    //   - max output tokens: 32,000
    //   - input: text, audio, image — vision: true, inline_video: false
    //   - reasoning: minimal/low/medium/high/xhigh (default low)
    //   - structured outputs: not supported
    //
    // Sources:
    //   - https://developers.openai.com/api/docs/models/gpt-realtime-2
    //   - https://openai.com/index/advancing-voice-intelligence-with-new-models-in-the-api/
    //
    // Session capability meaning: realtime=true unlocks the realtime transport
    // substrate on a session whose current LLM is a realtime-capable model.
    // Sessions on non-realtime models (gpt-5.4, etc.) must
    // `session/reconfigure_llm` to a realtime-capable model before opening a
    // realtime channel.
    ModelCapabilities {
        id: "gpt-realtime-2",
        provider: Provider::OpenAI,
        display_name: "GPT Realtime 2",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gpt-realtime",
        google_backend_scope: None,
        context_window: Some(128_000),
        max_input_tokens: None,
        max_output_tokens: Some(32_000),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: false,
        inline_video: false,
        realtime: true,
        // Realtime transport capability facts for gpt-realtime-2: both turn
        // modes (server VAD + explicit commit), barge-in, and spoken
        // transcripts are supported; input ASR pairs with the mini transcribe
        // companion. The provider seam maps these into the wire
        // `RealtimeCapabilities` (turning_modes / interrupt / transcript) and
        // resolves the transcription model from `transcription_companion_model`.
        realtime_supports_provider_managed_turns: true,
        realtime_supports_explicit_commit: true,
        realtime_interrupt_supported: true,
        realtime_transcript_supported: true,
        transcription_companion_model: Some("gpt-4o-mini-transcribe"),
        image_generation: true,
        supports_temperature: true,
        supports_top_p: true,
        supports_top_k: false,
        thinking: ThinkingSupport::None,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: true,
        effort_levels: REALTIME_2_EFFORT,
        openai_responses_params: None,
        supports_web_search: false,
        supports_mid_conversation_system_messages: true,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: false,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        // Realtime is streaming (WebSocket) — per-call timeout here is a
        // loose ceiling on synchronous fallback paths. Realtime transport
        // owns its own reconnect/heartbeat policy.
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
];
