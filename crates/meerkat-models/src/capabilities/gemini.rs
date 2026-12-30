//! Per-model capability rows for Gemini models.
//!
//! All values are cited against authoritative Google primary sources:
//! `ai.google.dev/gemini-api/docs/models/*`, `ai.google.dev/gemini-api/docs/thinking`,
//! `ai.google.dev/gemini-api/docs/gemini-3`, and `aistudio.google.com/docs`.

use meerkat_core::Provider;
use meerkat_core::model_profile::capabilities::{
    AnthropicDisabledThinking, EffortLevel, ModelCapabilities, ThinkingSupport,
};
use meerkat_core::model_profile::catalog::{ModelReleaseStage, ModelTier};
use meerkat_core::provider_matrix::google::GoogleBackendKind;

/// Thinking levels of models that refuse `minimal`: the API answers 400
/// "Thinking level MINIMAL is not supported for this model" (live probe
/// 2026-10-14 for gemini-4-argon, gemini-3.8-flash, gemini-3.7-flash and
/// gemini-3.1-pro-preview; the thinking guide lists low/medium/high for them
/// and for gemini-4-carbon).
const GEMINI_LOW_TO_HIGH: &[EffortLevel] =
    &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High];

/// Thinking levels of gemini-4-hydrogen: low, medium, high and xhigh, and no
/// minimal (thinking guide and model page, checked 2026-12-10). The Gemini
/// provider tag's thinking level has no `xhigh`: the level is asked for with
/// the provider-neutral reasoning effort, see the model's row.
const GEMINI_LOW_TO_XHIGH: &[EffortLevel] = &[
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
];

/// Thinking levels of models that also accept `minimal` (thinking guide;
/// live probe 2026-10-14 answered 200).
const GEMINI_MINIMAL_TO_HIGH: &[EffortLevel] = &[
    EffortLevel::Minimal,
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
];

/// Capability rows for Gemini catalog models.
pub const CAPABILITIES: &[ModelCapabilities] = &[
    // Gemini 4 Carbon
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-4-carbon
    //     (stable; text, image, video, audio and PDF input, text output;
    //      1,048,576-token context window shared by input and output; max
    //      output 65,536 synchronous, up to 1,048,576 only with long decode;
    //      thinking levels low, medium and high; implicit caching only,
    //      explicit caching is not supported; function calling, structured
    //      outputs and Search grounding supported; Live API and image
    //      generation not supported)
    //   - Release notes, 2026-11-10:
    //     https://ai.google.dev/gemini-api/docs/changelog
    //     (generally available)
    //   - Latest model guide:
    //     https://ai.google.dev/gemini-api/docs/latest-model
    //     (Google's strongest reasoning model, slower than Gemini 4 Argon;
    //      thinking levels low, medium (default) and high)
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (levels low/medium/high, on at medium by default)
    //   - Pricing:
    //     https://ai.google.dev/gemini-api/docs/pricing
    //     (no free tier: paid Gemini API tiers only)
    //   - Long decode:
    //     https://ai.google.dev/gemini-api/docs/long-decode
    //     (set HTTP read timeouts to 15 to 20 minutes per stream)
    //
    // Google documents the limits, inputs, thinking levels, caching and tier
    // of Gemini 4 Argon for this model, so the row is the Argon row under
    // its own identity: sampling parameters are not sent, max_output_tokens
    // is the synchronous cap, and call_timeout_secs and
    // stream_inactivity_timeout_secs are the same 900 s. Not a default
    // model: the provider default is selected separately in catalog.rs.
    ModelCapabilities {
        id: "gemini-4-carbon",
        provider: Provider::Gemini,
        display_name: "Gemini 4 Carbon",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-4",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_LOW_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(900),
        // The stream can stay silent while the model thinks, as on Gemini 4
        // Argon: the same window bounds the silence like the call.
        stream_inactivity_timeout_secs: Some(900),
        supports_forced_tool_choice: true,
    },
    // Gemini 4 Argon
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-4-argon
    //     (stable; text, image, video, audio and PDF input, text output;
    //      1,048,576-token context window shared by input, thinking and
    //      output; max output 65,536 synchronous, up to 1,048,576 only with
    //      long decode; implicit caching only, explicit caching is not
    //      supported; function calling, structured outputs and Search
    //      grounding supported; Live API and image generation not supported)
    //   - Latest model guide:
    //     https://ai.google.dev/gemini-api/docs/latest-model
    //     (GA 2026-10-13, paid tier only; thinking_level low/medium/high with
    //      default "medium" and no way to disable thinking; temperature,
    //      top_p and top_k are ignored if sent; raise max_output_tokens to at
    //      least 32,768; set HTTP client timeouts to at least 15 minutes)
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (levels low/medium/high; synchronous max_output_tokens cap 65,536)
    //
    // Long decode beyond 65,536 output tokens needs background execution on
    // the Interactions API, which Meerkat does not use, so max_output_tokens
    // is the synchronous cap. Thinking budgets are not documented for this
    // model (thinking_level only). call_timeout_secs and
    // stream_inactivity_timeout_secs follow Google's 15-minute client-timeout
    // guidance. Default Gemini model from 0.9.1 through 0.9.17
    // (paid Gemini API tier only; the Google OAuth login route keeps its own
    // default).
    ModelCapabilities {
        id: "gemini-4-argon",
        provider: Provider::Gemini,
        display_name: "Gemini 4 Argon",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-4",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_LOW_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(900),
        // The stream can stay silent while the model thinks: Google's
        // 15-minute client-timeout guidance bounds the silence like the call.
        stream_inactivity_timeout_secs: Some(900),
        supports_forced_tool_choice: true,
    },
    // Gemini 4 Hydrogen
    //
    // Sources. The first six, checked 2026-11-14, are the Gemini developer
    // API pages, the route this crate's client uses by default; ai.google.dev
    // answers each of their addresses below with a redirect to the same path
    // under https://aistudio.google.com/docs/. The last three, read
    // 2026-12-10, are Google Cloud's pages: its page for the model, its
    // thinking guide and its API reference for the request.
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-4-hydrogen
    //     (stable; text, image, video, audio and PDF input, text output;
    //      1,048,576-token context window shared by input and output; max
    //      output 65,536 synchronous, up to 1,048,576 only with long decode;
    //      thinking levels low, medium, high and xhigh; implicit caching
    //      only, explicit caching is not supported; function calling,
    //      structured outputs and Search grounding supported; Live API and
    //      image generation not supported)
    //   - Release notes, 2026-11-12:
    //     https://ai.google.dev/gemini-api/docs/changelog
    //     (generally available, on the free tier and the paid tiers)
    //   - Latest model guide:
    //     https://ai.google.dev/gemini-api/docs/latest-model
    //     (the fast Gemini 4 model; thinking levels low, medium, high
    //      (default) and xhigh)
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (levels low/medium/high/xhigh, on at high by default; no minimal
    //      listed for it; checked again 2026-12-10, generateContent form:
    //      `generationConfig.thinkingConfig.thinkingLevel: "xhigh"`)
    //   - Pricing:
    //     https://ai.google.dev/gemini-api/docs/pricing
    //     (free tier and paid tiers)
    //   - Long decode:
    //     https://ai.google.dev/gemini-api/docs/long-decode
    //     (for gemini-4-carbon, gemini-4-argon and gemini-4-hydrogen; set
    //      HTTP read timeouts to 15 to 20 minutes per stream)
    //   - Google Cloud model page (the page states "Last updated 2026-12-09
    //     UTC"):
    //     https://docs.cloud.google.com/gemini/platform/models/gemini/4-hydrogen
    //     ("Thinking levels: Hydrogen supports thinking levels LOW, MEDIUM,
    //      HIGH (default), and XHIGH. Setting thinking_budget or
    //      thinking_level="MINIMAL" returns an HTTP 400 validation error.";
    //      it lists the GenerateContent API as supported. The page names the
    //      platform by its current name, "Gemini platform": the words
    //      "Vertex AI" are not in its text, and it names no API host.)
    //   - Google Cloud thinking guide (the page states "Last updated
    //     2026-12-09 UTC"):
    //     https://docs.cloud.google.com/gemini/platform/models/capabilities/thinking
    //     (its table "Supported thinking levels by model" has the row
    //      "Gemini 4 Hydrogen | LOW, MEDIUM, HIGH, XHIGH | HIGH"; of XHIGH it
    //      says "Supported on Gemini 4 Neon, Gemini 4 Neon for cyber, and
    //      Gemini 4 Hydrogen."; its SDK setup sections begin "Set
    //      environment variables to use the Google Gen AI SDK with Vertex
    //      AI".)
    //   - Google Cloud API reference for the request (the page states "Last
    //     updated 2026-12-09 UTC"):
    //     https://docs.cloud.google.com/gemini-enterprise-agent-platform/reference/models/inference
    //     (the field `thinkingLevel`: "Supported values are MINIMAL (not
    //      supported on Gemini 4 models), LOW, MEDIUM, and HIGH (support
    //      varies by model)."; the page does not name XHIGH anywhere; its
    //      examples name `aiplatform.googleapis.com`.)
    //     The model page and the thinking guide are the source for the
    //     Vertex AI backend, which is the Google Cloud route
    //     (`<region>-aiplatform.googleapis.com`). The three Google Cloud
    //     pages do not agree: those two name XHIGH for this model, and the
    //     reference's description of the field still lists four values
    //     without it. The row follows the two pages that speak of this
    //     model. No live request has confirmed the level on Vertex AI. If
    //     Google Cloud does not take it, the request is answered with an
    //     HTTP 400, which ends the run as a provider error of the kind
    //     `invalid_request` and is not retried.
    //
    // The row is the Argon row under its own identity, with a fourth
    // thinking level. Two more things differ from Argon and Carbon and are
    // not catalog fields: the model thinks at `high` when a request names no
    // level (theirs is `medium`), and Google serves it on the free tier too.
    // A request without a thinking level carries none, so Google's default
    // applies.
    //
    // effort_levels lists low, medium, high and xhigh, the levels Google
    // documents for the model. The first three are values of the Gemini
    // provider tag's thinking level. `xhigh` is not: a tag that names it
    // does not parse, and the tag's parameter schema does not list it. It is
    // asked for with the provider-neutral reasoning effort, which sends it
    // as `thinkingLevel: "xhigh"` on the Gemini API (the developer pages
    // above document it) and on Vertex AI (the Google Cloud model page and
    // thinking guide above document it; see the note there on the API
    // reference). On the Code Assist backend, for which Google publishes no
    // thinking levels, `xhigh` stays refused as an unsupported level. On
    // Copilot it is never sent: the account's entry for the model states the
    // levels there, not this row, and the chat route has no value for it.
    // `minimal`, which the guide does not list for the model, is refused
    // locally by the rule that reads the row's levels.
    //
    // Thinking budgets are not documented for this model (thinking_level
    // only), as for Argon.
    //
    // Google states no client timeout for this model by itself.
    // call_timeout_secs and stream_inactivity_timeout_secs are the 900 s of
    // the Argon and Carbon rows, TAKEN FROM the family's long decode
    // guidance above, which names this model. max_output_tokens is the
    // synchronous cap: long decode needs the Interactions API, which Meerkat
    // does not use.
    //
    // TAKEN FROM the Google Cloud model page only, another route than the
    // developer API, and not stated on the developer pages (checked
    // 2026-11-14 at
    //   https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/gemini/4-hydrogen
    //   which answered on 2026-12-10 with a redirect to the page's address
    //   above; custom temperature, top_p and top_k values are ignored): the
    //   three sampling flags are false, as on the Argon and Carbon rows.
    //
    // ASSUMED from the Argon row (image input and function calling are
    // documented; these are not called out separately): image_tool_results,
    // supports_forced_tool_choice.
    //
    // Not a default model: the provider default is selected in catalog.rs.
    ModelCapabilities {
        id: "gemini-4-hydrogen",
        provider: Provider::Gemini,
        display_name: "Gemini 4 Hydrogen",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-4",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_LOW_TO_XHIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(900),
        // The stream can stay silent while the model thinks, as on Gemini 4
        // Argon: the same window bounds the silence like the call.
        stream_inactivity_timeout_secs: Some(900),
        supports_forced_tool_choice: true,
    },
    // Gemini Helium. Opt in by its exact id on the native Gemini API.
    // Free and paid tiers, GA on 2026-12-18. generateContent sources:
    // https://aistudio.google.com/docs/changelog#12-18-2026
    // https://aistudio.google.com/docs/models/gemini-helium
    // https://aistudio.google.com/docs/whats-new-gemini-helium?generate-content=true
    // https://aistudio.google.com/docs/thinking?generate-content=true
    // https://aistudio.google.com/docs/long-decode?generate-content=true
    // https://aistudio.google.com/docs/function-calling?generate-content=true
    // https://aistudio.google.com/docs/structured-output?generate-content=true
    // https://aistudio.google.com/docs/google-search?generate-content=true
    //
    // Input, thinking and output share the window. The synchronous cap
    // excludes continuation. Google recommends at least 20 minutes. Leave
    // thinking unset for Google's high default and omit sampling controls.
    // As on Neon, ANY enables forced tool choice and the client represents
    // image tool results with sibling inlineData after functionResponse.
    ModelCapabilities {
        id: "gemini-helium",
        provider: Provider::Gemini,
        display_name: "Gemini Helium",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-4",
        google_backend_scope: Some(&[GoogleBackendKind::GoogleGenAi]),
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: &[
            EffortLevel::Minimal,
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
        ],
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(1_200),
        // Allow the same silence while thinking as the call timeout.
        stream_inactivity_timeout_secs: Some(1_200),
        supports_forced_tool_choice: true,
    },
    // Gemini 4 Neon: stable, paid Gemini API tiers; the Gemini provider default.
    // First-party generateContent evidence checked 2026-11-20:
    // https://aistudio.google.com/docs/models/gemini-4-neon
    // https://aistudio.google.com/docs/whats-new-gemini-4-neon
    // https://aistudio.google.com/docs/thinking?generate-content=true
    // https://aistudio.google.com/docs/function-calling?generate-content=true
    // https://aistudio.google.com/api-reference/generate-content
    //
    // The unified window includes input, thinking and output. Standard
    // synchronous output is capped at 65,536; longer output needs the
    // separate long-decode continuation/background protocol.
    // Google lists low/medium/high/xhigh, default high. This row states
    // low/medium/high, so neutral xhigh is refused locally for this model;
    // the Gemini tag's thinking level has no xhigh for any model.
    // No sampling knobs or explicit caching; leave the provider default
    // thinking level unset on the wire. HTTP timeout guidance is >= 15 min.
    //
    // Image tool results use the adapter's existing text functionResponse
    // followed by sibling Content.parts inlineData, covered by image input
    // and the mixed-part generateContent schema; this is not a claim about
    // nested functionResponse.parts. Function-calling ANY mode and the
    // supported-model table establish forced tool choice for Neon.
    // The provider default is selected separately in catalog.rs.
    ModelCapabilities {
        id: "gemini-4-neon",
        provider: Provider::Gemini,
        display_name: "Gemini 4 Neon",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-4",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_LOW_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(900),
        // The stream can stay silent while the model thinks, as on Gemini 4
        // Argon: the same window bounds the silence like the call.
        stream_inactivity_timeout_secs: Some(900),
        supports_forced_tool_choice: true,
    },
    // Gemini 3.8 Flash
    //
    // Sources:
    //   - Latest model guide:
    //     https://ai.google.dev/gemini-api/docs/latest-model
    //     (GA; input 1M; output 64k; vision + video inputs; structured output;
    //      thinking_level low/medium/high with default "medium"; sampling
    //      parameters and legacy thinking_budget are not supported)
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash
    ModelCapabilities {
        id: "gemini-3.8-flash",
        provider: Provider::Gemini,
        display_name: "Gemini 3.8 Flash",
        tier: ModelTier::Recommended,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-3",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_LOW_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(120),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Gemini 3.7 Flash
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-3.7-flash
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (thinking_level low/medium/high with default "medium")
    //   - Gemini 3.8 migration guidance:
    //     https://ai.google.dev/gemini-api/docs/latest-model
    //     (3.7 remains fully supported)
    //   - Release notes, 2026-10-08:
    //     https://ai.google.dev/gemini-api/docs/changelog
    //     (gemini-3.7-flash is deprecated; requests are routed to
    //      gemini-3.8-flash. The row stays so sessions that recorded this id
    //      keep resolving; the catalog has no deprecation field.)
    ModelCapabilities {
        id: "gemini-3.7-flash",
        provider: Provider::Gemini,
        display_name: "Gemini 3.7 Flash",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-3",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_LOW_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(120),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Gemini 3.6 Flash
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-3.6-flash
    //     (stable; text, image, video, audio and PDF input, text output;
    //      input 1,048,576; output 65,536; structured outputs, function
    //      calling and Search grounding supported)
    //   - What's new in Gemini 3.6 Flash and 3.5 Flash-Lite:
    //     https://ai.google.dev/gemini-api/docs/whats-new-gemini-3.6
    //     (GA 2026-07-21; previous-generation Flash model that remains
    //      available for production use; default thinking level "medium";
    //      temperature, top_p and top_k are deprecated and ignored; replace
    //      thinking_budget with thinking_level; prefilled model turns 400)
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (levels minimal/low/medium/high)
    //
    // Live check 2026-10-14: models.get lists generateContent with
    // 1,048,576 input and 65,536 output tokens, and a streamGenerateContent
    // call answers with modelVersion gemini-3.6-flash. Google routes
    // gemini-3.5-flash requests here since 2026-10-08.
    ModelCapabilities {
        id: "gemini-3.6-flash",
        provider: Provider::Gemini,
        display_name: "Gemini 3.6 Flash",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-3",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_MINIMAL_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(120),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Gemini 3.5 Flash
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-3.5-flash
    //     (input 1,048,576; output 65,536; vision + video inputs; structured output)
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (thinking_level minimal/low/medium/high; default "high")
    //   - Gemini 3 guide:
    //     https://ai.google.dev/gemini-api/docs/gemini-3
    //     (thinking_budget accepted for backward compatibility)
    //   - Release notes, 2026-10-08:
    //     https://ai.google.dev/gemini-api/docs/changelog
    //     (gemini-3.5-flash is deprecated; requests are routed to
    //      gemini-3.6-flash. The row stays so sessions that recorded this id
    //      keep resolving; the catalog has no deprecation field.)
    ModelCapabilities {
        id: "gemini-3.5-flash",
        provider: Provider::Gemini,
        display_name: "Gemini 3.5 Flash",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-3",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: true,
        // top_p/top_k support is not explicitly stated on the Gemini 3.x
        // model pages. Match the legacy schema which advertised both.
        supports_top_p: true,
        supports_top_k: true,
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_MINIMAL_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: true,
        beta_headers: &[],
        call_timeout_secs: Some(120),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Gemini 3.5 Flash-Lite
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-3.5-flash-lite
    //     (stable; text, image, video, audio and PDF input, text output;
    //      input 1,048,576; output 65,536; structured outputs, function
    //      calling and Search grounding supported)
    //   - What's new in Gemini 3.6 Flash and 3.5 Flash-Lite:
    //     https://ai.google.dev/gemini-api/docs/whats-new-gemini-3.6
    //     (GA 2026-07-21; fastest, lowest-cost 3.5 model; default thinking
    //      level "minimal"; temperature, top_p and top_k are deprecated and
    //      ignored; thinking_level replaces thinking_budget)
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (levels minimal/low/medium/high)
    //
    // Live check 2026-10-14: models.get lists generateContent with
    // 1,048,576 input and 65,536 output tokens, and a streamGenerateContent
    // call answers with modelVersion gemini-3.5-flash-lite.
    ModelCapabilities {
        id: "gemini-3.5-flash-lite",
        provider: Provider::Gemini,
        display_name: "Gemini 3.5 Flash Lite",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-3",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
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
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_MINIMAL_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: false,
        beta_headers: &[],
        call_timeout_secs: Some(120),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Gemini 3.1 Pro Preview
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-3.1-pro-preview
    //     (input 1,048,576; output 65,536)
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (thinking_level default "high")
    //   - Prior gemini-3-pro-preview deprecation: shutdown 2026-03-09;
    //     migrate to 3.1 Pro
    ModelCapabilities {
        id: "gemini-3.1-pro-preview",
        provider: Provider::Gemini,
        display_name: "Gemini 3.1 Pro Preview",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-3",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: true,
        supports_top_p: true,
        supports_top_k: true,
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_LOW_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: true,
        beta_headers: &[],
        call_timeout_secs: Some(600),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Gemini 3.1 Flash-Lite
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-3.1-flash-lite
    //     (stable, GA 2026-05-07; text, image, video, audio and PDF input,
    //      text output; input 1,048,576; output 65,536; structured outputs,
    //      function calling and Search grounding supported)
    //   - Gemini 3 guide:
    //     https://ai.google.dev/gemini-api/docs/gemini-3
    //     (thinking_level minimal (default)/low/medium/high; thinking_budget
    //      still accepted for backward compatibility; keep temperature at the
    //      1.0 default)
    //
    // Released before the 2026-07-21 sampling-parameter deprecation, which
    // applies from Gemini 3.6 Flash and 3.5 Flash-Lite on, so sampling
    // support mirrors the gemini-3.1-flash-lite-preview row (top_p/top_k
    // ASSUMED from that row; the pages do not state them). Live check
    // 2026-10-14: models.get lists generateContent with 1,048,576 input and
    // 65,536 output tokens, and a streamGenerateContent call answers with
    // modelVersion gemini-3.1-flash-lite. Google routes
    // gemini-3.1-flash-lite-preview requests here.
    ModelCapabilities {
        id: "gemini-3.1-flash-lite",
        provider: Provider::Gemini,
        display_name: "Gemini 3.1 Flash Lite",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-3",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: true,
        supports_top_p: true,
        supports_top_k: true,
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_MINIMAL_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: true,
        beta_headers: &[],
        call_timeout_secs: Some(120),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
    // Gemini 3.1 Flash Lite Preview
    //
    // Sources:
    //   - Model page:
    //     https://ai.google.dev/gemini-api/docs/models/gemini-3.1-flash-lite-preview
    //     (input 1,048,576; output 65,536)
    //   - Thinking:
    //     https://ai.google.dev/gemini-api/docs/thinking
    //     (thinking_level default "minimal")
    ModelCapabilities {
        id: "gemini-3.1-flash-lite-preview",
        provider: Provider::Gemini,
        display_name: "Gemini 3.1 Flash Lite Preview",
        tier: ModelTier::Supported,
        release_stage: ModelReleaseStage::Stable,
        model_family: "gemini-3",
        google_backend_scope: None,
        context_window: Some(1_048_576),
        max_input_tokens: None,
        max_output_tokens: Some(65_536),
        context_window_beta: None,
        max_output_tokens_beta: None,
        vision: true,
        image_tool_results: true,
        inline_video: true,
        realtime: false,
        realtime_supports_provider_managed_turns: false,
        realtime_supports_explicit_commit: false,
        realtime_interrupt_supported: false,
        realtime_transcript_supported: false,
        transcription_companion_model: None,
        image_generation: false,
        supports_temperature: true,
        supports_top_p: true,
        supports_top_k: true,
        thinking: ThinkingSupport::GeminiThinkingLevel,
        anthropic_disabled_thinking: AnthropicDisabledThinking::Refused,
        supports_reasoning: false,
        effort_levels: GEMINI_MINIMAL_TO_HIGH,
        openai_responses_params: None,
        supports_web_search: true,
        supports_mid_conversation_system_messages: false,
        supports_inference_geo: false,
        supports_compaction: false,
        supports_structured_output: true,
        supports_legacy_penalties: false,
        supports_thinking_budget_legacy: true,
        beta_headers: &[],
        call_timeout_secs: Some(120),
        stream_inactivity_timeout_secs: None,
        supports_forced_tool_choice: true,
    },
];
