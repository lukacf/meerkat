//! Data-backed catalog/capability/profile tests.
//!
//! These tests pin the canonical model data (real model IDs, defaults,
//! timeouts, schemas). They moved here from `meerkat-core` when the catalog
//! data was extracted: core owns the vocabulary and mechanics, this crate
//! owns the data.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use meerkat_core::Provider;
use meerkat_core::model_profile::capabilities::{
    AnthropicDisabledThinking, BetaFeature, EffortLevel, ThinkingSupport,
};
use meerkat_core::model_profile::catalog::{
    ImageGenerationModelRoute, ImageGenerationSizeParameter, ModelTier,
};
use meerkat_core::provider_matrix::OpenAiBackendKind;
use meerkat_models::capabilities::{all_capabilities, capabilities_for};
use meerkat_models::catalog::{
    allowed_models, canonical, catalog, catalog_providers, default_image_generation_model,
    default_model, entry_for, global_default_model, image_generation_model,
    image_generation_provider_defaults, image_generation_provider_for_model, infer_provider,
    openai_route_default_model, provider_defaults, provider_names, provider_priority,
    route_default_model,
};
use meerkat_models::profile::{inline_video_support_for, profile_for};
use std::collections::HashSet;

const IMAGE_DEFAULT_OPENAI: &str = "gpt-image-2.6-sunburst";
const IMAGE_DEFAULT_GEMINI: &str = "gemini-nano-banana-2.1";

fn provider_from_catalog(provider: &str) -> Provider {
    Provider::parse_strict(provider)
        .unwrap_or_else(|| panic!("catalog provider '{provider}' must parse"))
}

// ---------------------------------------------------------------------------
// Canonical instance coherence
// ---------------------------------------------------------------------------

#[test]
fn canonical_instance_wires_the_same_data_as_the_free_functions() {
    let c = canonical();
    assert_eq!(c.entries.len(), catalog().len());
    assert_eq!(c.providers, catalog_providers());
    assert_eq!(c.provider_priority, provider_priority());
    assert_eq!(c.global_default_model, global_default_model());
    assert_eq!(c.provider_defaults.len(), provider_defaults().len());
    for &provider in catalog_providers() {
        assert_eq!(c.default_model(provider), default_model(provider));
    }
    assert_eq!(c.capabilities.len(), all_capabilities().count());
}

// ---------------------------------------------------------------------------
// Catalog tests (moved from crates/meerkat-core/src/model_profile/catalog.rs)
// ---------------------------------------------------------------------------

#[test]
fn exactly_one_default_per_provider() {
    for &provider in catalog_providers() {
        assert!(
            default_model(provider).is_some(),
            "provider '{provider:?}' must have a default model"
        );
    }
}

#[test]
fn provider_names_is_projection_of_typed_catalog_providers() {
    let projected: Vec<&str> = catalog_providers().iter().map(|p| p.as_str()).collect();
    assert_eq!(
        provider_names(),
        projected.as_slice(),
        "provider_names() must be a divergence-free projection of the typed providers"
    );
}

#[test]
fn defaults_exist_in_catalog() {
    for &provider in catalog_providers() {
        let default = default_model(provider);
        assert!(
            default.is_some(),
            "provider '{provider:?}' must have a default model"
        );
        if let Some(default) = default {
            assert!(
                entry_for(provider, default).is_some(),
                "default model '{default}' for provider '{provider:?}' must exist in catalog"
            );
        }
    }
}

#[test]
fn untyped_providers_fail_closed_at_typed_selection_boundary() {
    assert!(default_model(Provider::Other).is_none());
    assert!(default_model(Provider::SelfHosted).is_none());
    assert!(entry_for(Provider::Other, global_default_model()).is_none());
    assert_eq!(allowed_models(Provider::Other).count(), 0);
}

#[test]
fn all_provider_strings_canonical() {
    let canonical_names: HashSet<&str> = provider_names().iter().copied().collect();
    for entry in catalog() {
        assert!(
            canonical_names.contains(entry.provider),
            "catalog entry '{}' has non-canonical provider '{}'",
            entry.id,
            entry.provider
        );
    }
}

#[test]
fn no_duplicate_model_ids_within_provider() {
    for &provider in provider_names() {
        let ids: Vec<&str> = catalog()
            .iter()
            .filter(|e| e.provider == provider)
            .map(|e| e.id)
            .collect();
        let unique: HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(
            ids.len(),
            unique.len(),
            "provider '{provider}' has duplicate model IDs"
        );
    }
}

#[test]
fn provider_defaults_complete() {
    let defaults = provider_defaults();
    assert_eq!(
        defaults.len(),
        provider_names().len(),
        "provider_defaults() must cover all providers"
    );
    for pd in defaults {
        assert!(
            !pd.models.is_empty(),
            "provider '{}' must have at least one model",
            pd.provider
        );
        let has_default = pd.models.iter().any(|m| m.id == pd.default_model_id);
        assert!(
            has_default,
            "default model '{}' for provider '{}' must be in the models list",
            pd.default_model_id, pd.provider
        );
    }
}

#[test]
fn allowed_models_matches_catalog() {
    for &provider in catalog_providers() {
        let allowed: Vec<&str> = allowed_models(provider).collect();
        let from_catalog: Vec<&str> = catalog()
            .iter()
            .filter(|e| e.provider == provider.as_str())
            .map(|e| e.id)
            .collect();
        assert_eq!(
            allowed, from_catalog,
            "allowed_models({provider:?}) must match catalog entries"
        );
    }
}

#[test]
fn catalog_matches_capability_table() {
    for entry in catalog() {
        let provider = provider_from_catalog(entry.provider);
        let caps =
            capabilities_for(provider, entry.id).expect("catalog entry must have a capability row");
        assert_eq!(entry.id, caps.id);
        assert_eq!(entry.provider, caps.provider.as_str());
        assert_eq!(entry.display_name, caps.display_name);
        assert_eq!(entry.tier, caps.tier);
        assert_eq!(entry.context_window, caps.context_window);
        assert_eq!(entry.max_input_tokens, caps.max_input_tokens);
        assert_eq!(entry.max_output_tokens, caps.max_output_tokens);
    }
}

#[test]
fn claude_fable_51_is_recommended_without_changing_default_ladder() {
    let entry = entry_for(Provider::Anthropic, "claude-fable-5-1")
        .expect("claude-fable-5-1 must be in the catalog");
    assert_eq!(entry.provider, "anthropic");
    assert_eq!(entry.display_name, "Claude Fable 5.1");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.context_window, Some(1_000_000));
    assert_eq!(entry.max_output_tokens, Some(128_000));
    assert!(
        allowed_models(Provider::Anthropic).any(|id| id == "claude-fable-5-1"),
        "claude-fable-5-1 must be in the Anthropic allowlist"
    );
    assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-6"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

/// Claude Fable 5.2 (released 2026-11-09) is the recommended Fable row and
/// does not change the Anthropic or the global default.
/// <https://platform.claude.com/docs/en/models/fable-5-2/overview>
/// <https://platform.claude.com/docs/en/models/fable-5-2/whats-new-fable-5-2>
#[test]
fn claude_fable_5_2_is_cataloged_without_changing_the_defaults() {
    let id = "claude-fable-5-2";
    let entry =
        entry_for(Provider::Anthropic, id).expect("claude-fable-5-2 must be in the catalog");
    assert_eq!(entry.provider, "anthropic");
    assert_eq!(entry.display_name, "Claude Fable 5.2");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.release_stage, meerkat_core::ModelReleaseStage::Stable);
    assert_eq!(entry.context_window, Some(1_000_000));
    assert_eq!(entry.max_input_tokens, None);
    assert_eq!(entry.max_output_tokens, Some(128_000));
    assert!(
        allowed_models(Provider::Anthropic).any(|allowed| allowed == id),
        "claude-fable-5-2 must be in the Anthropic allowlist"
    );
    assert_eq!(infer_provider(id), Some(Provider::Anthropic));
    assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-6"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

#[test]
fn gemini_4_neon_owns_the_gemini_default() {
    assert_eq!(default_model(Provider::Gemini), Some("gemini-4-neon"));
    let entry =
        entry_for(Provider::Gemini, "gemini-4-neon").expect("gemini-4-neon must be in the catalog");
    assert_eq!(entry.provider, "gemini");
    assert_eq!(entry.display_name, "Gemini 4 Neon");
    assert_eq!(entry.tier, ModelTier::Recommended);
    let defaults = provider_defaults()
        .iter()
        .find(|defaults| defaults.provider == "gemini")
        .expect("gemini provider defaults");
    assert_eq!(defaults.default_model_id, "gemini-4-neon");
    // The platform-wide default stays OpenAI-owned.
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

/// Gemini 4 Carbon (GA 2026-11-10, paid Gemini API tiers only) is a
/// recommended row and does not change the Gemini or the global default.
/// <https://ai.google.dev/gemini-api/docs/models/gemini-4-carbon>
/// <https://ai.google.dev/gemini-api/docs/changelog>
#[test]
fn gemini_4_carbon_is_cataloged_without_changing_the_defaults() {
    let id = "gemini-4-carbon";
    let entry = entry_for(Provider::Gemini, id).expect("gemini-4-carbon must be in the catalog");
    assert_eq!(entry.provider, "gemini");
    assert_eq!(entry.display_name, "Gemini 4 Carbon");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.release_stage, meerkat_core::ModelReleaseStage::Stable);
    assert_eq!(entry.context_window, Some(1_048_576));
    assert_eq!(entry.max_input_tokens, None);
    assert_eq!(entry.max_output_tokens, Some(65_536));
    assert!(
        allowed_models(Provider::Gemini).any(|allowed| allowed == id),
        "gemini-4-carbon must be in the Gemini allowlist"
    );
    assert_eq!(infer_provider(id), Some(Provider::Gemini));
    assert_eq!(default_model(Provider::Gemini), Some("gemini-4-neon"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

/// Gemini 4 Hydrogen (GA 2026-11-12, on the free and the paid Gemini API
/// tiers) is a recommended row and does not change the Gemini or the global
/// default.
/// <https://ai.google.dev/gemini-api/docs/models/gemini-4-hydrogen>
/// <https://ai.google.dev/gemini-api/docs/changelog>
#[test]
fn gemini_4_hydrogen_is_cataloged_without_changing_the_defaults() {
    let id = "gemini-4-hydrogen";
    let entry = entry_for(Provider::Gemini, id).expect("gemini-4-hydrogen must be in the catalog");
    assert_eq!(entry.provider, "gemini");
    assert_eq!(entry.display_name, "Gemini 4 Hydrogen");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.release_stage, meerkat_core::ModelReleaseStage::Stable);
    assert_eq!(entry.context_window, Some(1_048_576));
    assert_eq!(entry.max_input_tokens, None);
    assert_eq!(entry.max_output_tokens, Some(65_536));
    assert!(
        allowed_models(Provider::Gemini).any(|allowed| allowed == id),
        "gemini-4-hydrogen must be in the Gemini allowlist"
    );
    assert_eq!(infer_provider(id), Some(Provider::Gemini));
    assert_eq!(default_model(Provider::Gemini), Some("gemini-4-neon"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

#[test]
fn gemini_helium_is_an_opt_in_native_model_with_five_thinking_levels() {
    use meerkat_core::provider_matrix::google::GoogleBackendKind;
    let id = "gemini-helium";
    for row in all_capabilities() {
        if row.id == id {
            assert_eq!(
                row.google_backend_scope,
                Some(&[GoogleBackendKind::GoogleGenAi][..])
            );
        } else {
            assert_eq!(
                row.google_backend_scope, None,
                "preserve the route policy for {}",
                row.id
            );
        }
    }
    let caps = capabilities_for(Provider::Gemini, id).expect("Helium capabilities");
    assert_eq!(caps.display_name, "Gemini Helium");
    assert_eq!(caps.release_stage, meerkat_core::ModelReleaseStage::Stable);
    assert_eq!(infer_provider(id), Some(Provider::Gemini));
    assert_eq!(caps.context_window, Some(1_048_576));
    assert_eq!(caps.max_input_tokens, None);
    assert_eq!(caps.max_output_tokens, Some(65_536));
    assert_eq!(caps.thinking, ThinkingSupport::GeminiThinkingLevel);
    assert_eq!(
        caps.effort_levels,
        [
            EffortLevel::Minimal,
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
        ]
    );
    assert!(!caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k);
    assert!(caps.vision && caps.inline_video && caps.image_tool_results);
    assert!(caps.supports_structured_output && caps.supports_web_search);
    assert!(!caps.realtime && !caps.image_generation && !caps.supports_thinking_budget_legacy);
    assert_eq!(caps.call_timeout_secs, Some(1_200));
    assert_eq!(caps.stream_inactivity_timeout_secs, Some(1_200));
    assert!(entry_for(Provider::Gemini, "gemini-4-helium").is_none());
}

#[test]
fn gpt_live_1_2_is_an_opt_in_voice_session_model() {
    let id = "gpt-live-1.2";
    let caps = capabilities_for(Provider::OpenAI, id).expect("GPT Live 1.2 capabilities");
    assert_eq!(caps.display_name, "GPT Live 1.2");
    assert_eq!(caps.tier, ModelTier::Supported);
    assert_eq!(caps.release_stage, meerkat_core::ModelReleaseStage::Stable);
    assert_eq!(caps.model_family, "gpt-live");
    assert_eq!(infer_provider(id), Some(Provider::OpenAI));
    assert!(allowed_models(Provider::OpenAI).any(|model| model == id));
    assert!(caps.realtime && caps.realtime_supports_provider_managed_turns);
    assert!(caps.realtime_interrupt_supported && caps.realtime_transcript_supported);
    assert!(!caps.realtime_supports_explicit_commit);
    assert!(!caps.vision && !caps.inline_video && !caps.image_generation);
    assert!(caps.transcription_companion_model.is_none());
    assert!(caps.openai_responses_params.is_none());
    assert_eq!(caps.context_window, None);
    assert_eq!(caps.max_output_tokens, None);
}

/// Neon is the Gemini default on paid API tiers, with the synchronous output cap.
#[test]
fn gemini_4_neon_is_cataloged_without_changing_global_or_image_defaults() {
    let id = "gemini-4-neon";
    let entry = entry_for(Provider::Gemini, id).expect("gemini-4-neon must be in the catalog");
    assert_eq!(entry.provider, "gemini");
    assert_eq!(entry.display_name, "Gemini 4 Neon");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.release_stage, meerkat_core::ModelReleaseStage::Stable);
    assert_eq!(entry.context_window, Some(1_048_576));
    assert_eq!(entry.max_input_tokens, None);
    assert_eq!(entry.max_output_tokens, Some(65_536));
    assert!(
        allowed_models(Provider::Gemini).any(|allowed| allowed == id),
        "gemini-4-neon must be in the Gemini allowlist"
    );
    assert_eq!(infer_provider(id), Some(Provider::Gemini));
    assert_eq!(default_model(Provider::Gemini), Some("gemini-4-neon"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
    let caps = capabilities_for(Provider::Gemini, id).expect("Neon capabilities");
    assert_eq!(caps.thinking, ThinkingSupport::GeminiThinkingLevel);
    assert_eq!(
        caps.effort_levels,
        [EffortLevel::Low, EffortLevel::Medium, EffortLevel::High]
    );
    assert!(!caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k);
    assert!(caps.vision && caps.inline_video && caps.image_tool_results);
    assert!(
        caps.supports_structured_output
            && caps.supports_web_search
            && caps.supports_forced_tool_choice
    );
    assert!(!caps.realtime && !caps.image_generation && !caps.supports_thinking_budget_legacy);
    assert_eq!(caps.call_timeout_secs, Some(900));
    assert_eq!(caps.stream_inactivity_timeout_secs, Some(900));
}

#[test]
fn gemini_default_and_discovery_keep_hydrogen_and_supported_pro_available() {
    let config = meerkat_core::Config::default();
    assert!(config.models.gemini.is_empty());
    let registry = config.model_registry(canonical()).expect("registry");
    assert_eq!(
        registry.default_model(Provider::Gemini),
        Some("gemini-4-neon")
    );
    assert_eq!(
        default_image_generation_model(Provider::Gemini).map(|profile| profile.model_id),
        Some(IMAGE_DEFAULT_GEMINI)
    );
    assert_eq!(global_default_model(), "gpt-6.3-astra");

    let grouped = provider_defaults()
        .iter()
        .find(|p| p.provider == "gemini")
        .expect("Gemini discovery");
    assert_eq!(grouped.default_model_id, "gemini-4-neon");
    for (id, tier) in [
        ("gemini-4-neon", ModelTier::Recommended),
        ("gemini-4-hydrogen", ModelTier::Recommended),
        ("gemini-helium", ModelTier::Recommended),
        ("gemini-4-argon", ModelTier::Recommended),
        ("gemini-3.1-pro-preview", ModelTier::Supported),
    ] {
        let discovered = grouped
            .models
            .iter()
            .find(|m| m.id == id)
            .expect("discoverable model");
        assert_eq!(discovered.tier, tier, "{id}");
        assert!(allowed_models(Provider::Gemini).any(|model| model == id));
        assert_eq!(
            registry
                .entry_for_provider(Provider::Gemini, id)
                .expect("explicit selection")
                .id,
            id
        );
    }
}

#[test]
fn gemini_38_stays_recommended_without_owning_the_default() {
    let recommended = entry_for(Provider::Gemini, "gemini-3.8-flash")
        .expect("gemini-3.8-flash must be in the catalog");
    assert_eq!(recommended.display_name, "Gemini 3.8 Flash");
    assert_eq!(recommended.tier, ModelTier::Recommended);
    assert_ne!(default_model(Provider::Gemini), Some("gemini-3.8-flash"));

    for supported_id in ["gemini-3.7-flash", "gemini-3.5-flash"] {
        let supported = entry_for(Provider::Gemini, supported_id)
            .unwrap_or_else(|| panic!("{supported_id} must be in the catalog"));
        assert_eq!(supported.tier, ModelTier::Supported);
    }
}

#[test]
fn claude_opus_5_remains_cataloged_without_owning_the_anthropic_default() {
    let entry =
        entry_for(Provider::Anthropic, "claude-opus-5").expect("claude-opus-5 must be in catalog");
    assert_eq!(entry.provider, "anthropic");
    assert_eq!(entry.display_name, "Claude Opus 5");
    assert_eq!(entry.context_window, Some(1_000_000));
    assert_eq!(entry.max_output_tokens, Some(128_000));
    assert!(
        allowed_models(Provider::Anthropic).any(|id| id == "claude-opus-5"),
        "claude-opus-5 must be in the Anthropic allowlist"
    );
    assert_eq!(infer_provider("claude-opus-5"), Some(Provider::Anthropic));
    assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-6"));
}

#[test]
fn anthropic_final_block_handling_requires_a_known_later_model() {
    use meerkat_models::capabilities::anthropic_requires_final_text_block;
    for id in ["claude-opus-5-6", "claude-sonnet-5-6"] {
        assert!(anthropic_requires_final_text_block(id), "{id}");
    }
    for id in [
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-fable-5-2",
        "claude-opus-5-6-proxy",
        "claude-sonnet-5-7",
    ] {
        assert!(!anthropic_requires_final_text_block(id), "{id}");
    }
}

#[test]
fn claude_opus_5_6_is_the_anthropic_default_and_sonnet_5_6_remains_selectable() {
    for (id, name, family, timeout) in [
        ("claude-opus-5-6", "Claude Opus 5.6", "claude-opus-5", 300),
        (
            "claude-sonnet-5-6",
            "Claude Sonnet 5.6",
            "claude-sonnet-5",
            120,
        ),
    ] {
        let entry = entry_for(Provider::Anthropic, id).unwrap_or_else(|| panic!("{id} entry"));
        assert_eq!(entry.display_name, name);
        assert_eq!(entry.tier, ModelTier::Recommended, "{id}");
        assert_eq!(
            entry.release_stage,
            meerkat_core::ModelReleaseStage::Stable,
            "{id}"
        );
        assert_eq!(entry.context_window, Some(1_000_000), "{id}");
        assert_eq!(entry.max_output_tokens, Some(128_000), "{id}");
        assert!(
            allowed_models(Provider::Anthropic).any(|model| model == id),
            "{id}"
        );
        assert_eq!(infer_provider(id), Some(Provider::Anthropic), "{id}");

        let caps = capabilities_for(Provider::Anthropic, id).unwrap_or_else(|| panic!("{id} row"));
        assert_eq!(caps.model_family, family);
        assert_eq!(caps.call_timeout_secs, Some(timeout), "{id}");
        assert!(caps.context_window_beta.is_none(), "{id}");
        assert!(
            caps.max_output_tokens_beta.is_none(),
            "{id} has no 300k batch output"
        );
        assert!(caps.vision && caps.image_tool_results, "{id}");
        assert!(
            !caps.inline_video && !caps.realtime && !caps.image_generation,
            "{id}"
        );
        assert!(caps.supports_web_search, "{id}");
        assert!(caps.supports_mid_conversation_system_messages, "{id}");
        assert!(caps.supports_inference_geo, "{id}");
        assert!(
            caps.supports_compaction && caps.supports_structured_output,
            "{id}"
        );
        assert!(
            !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
            "{id}"
        );
        assert!(!caps.supports_thinking_budget_legacy, "{id}");
        assert_eq!(
            caps.thinking,
            ThinkingSupport::AnthropicAdaptiveOnly,
            "{id}"
        );
    }
    assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-6"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

#[test]
fn claude_opus_5_5_remains_selectable_after_the_default_changes() {
    let entry = entry_for(Provider::Anthropic, "claude-opus-5-5")
        .expect("claude-opus-5-5 must be in catalog");
    assert_eq!(entry.provider, "anthropic");
    assert_eq!(entry.display_name, "Claude Opus 5.5");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.context_window, Some(1_000_000));
    assert_eq!(entry.max_output_tokens, Some(128_000));
    assert!(
        allowed_models(Provider::Anthropic).any(|id| id == "claude-opus-5-5"),
        "claude-opus-5-5 must be in the Anthropic allowlist"
    );
    assert_eq!(infer_provider("claude-opus-5-5"), Some(Provider::Anthropic));
    assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-6"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

#[test]
fn claude_sonnet_5_5_is_cataloged_without_changing_the_anthropic_default() {
    let entry = entry_for(Provider::Anthropic, "claude-sonnet-5-5")
        .expect("claude-sonnet-5-5 must be in catalog");
    assert_eq!(entry.provider, "anthropic");
    assert_eq!(entry.display_name, "Claude Sonnet 5.5");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.context_window, Some(1_000_000));
    assert_eq!(entry.max_output_tokens, Some(128_000));
    assert!(
        allowed_models(Provider::Anthropic).any(|id| id == "claude-sonnet-5-5"),
        "claude-sonnet-5-5 must be in the Anthropic allowlist"
    );
    assert_eq!(
        infer_provider("claude-sonnet-5-5"),
        Some(Provider::Anthropic)
    );
    assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-6"));
}

#[test]
fn claude_sonnet_5_5_capability_row_matches_the_official_model_page() {
    let caps = capabilities_for(Provider::Anthropic, "claude-sonnet-5-5")
        .expect("claude-sonnet-5-5 must be in the Anthropic catalog");
    assert_eq!(caps.provider, Provider::Anthropic);
    assert_eq!(caps.model_family, "claude-sonnet-5");
    assert_eq!(caps.context_window, Some(1_000_000));
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert_eq!(
        caps.max_output_tokens_beta.map(|beta| beta.value),
        Some(300_000),
        "Sonnet 5.5 is listed for the output-300k batch beta"
    );
    assert_eq!(
        caps.thinking,
        ThinkingSupport::AnthropicAdaptiveOrBetweenTools
    );
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "non-default sampling parameters return 400 on Sonnet 5.5"
    );
    assert!(
        !caps.supports_thinking_budget_legacy,
        "budget_tokens returns 400 on Sonnet 5.5"
    );
    assert!(caps.vision);
    assert!(caps.supports_mid_conversation_system_messages);
    assert!(caps.supports_inference_geo);
    assert!(caps.supports_compaction);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(
        !caps.supports_forced_tool_choice,
        "forced tool_choice returns 400 on Sonnet 5.5"
    );
    assert_eq!(
        caps.effort_levels,
        &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max,
        ]
    );
}

#[test]
fn claude_haiku_5_5_is_cataloged_without_changing_the_anthropic_default() {
    let entry = entry_for(Provider::Anthropic, "claude-haiku-5-5")
        .expect("claude-haiku-5-5 must be in catalog");
    assert_eq!(entry.provider, "anthropic");
    assert_eq!(entry.display_name, "Claude Haiku 5.5");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.context_window, Some(1_000_000));
    assert_eq!(entry.max_output_tokens, Some(128_000));
    assert!(
        allowed_models(Provider::Anthropic).any(|id| id == "claude-haiku-5-5"),
        "claude-haiku-5-5 must be in the Anthropic allowlist"
    );
    assert_eq!(
        infer_provider("claude-haiku-5-5"),
        Some(Provider::Anthropic)
    );
    assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-6"));
}

#[test]
fn claude_haiku_5_5_capability_row_matches_the_official_model_page() {
    let caps = capabilities_for(Provider::Anthropic, "claude-haiku-5-5")
        .expect("claude-haiku-5-5 must be in the Anthropic catalog");
    assert_eq!(caps.provider, Provider::Anthropic);
    assert_eq!(caps.model_family, "claude-haiku-5");
    assert_eq!(caps.context_window, Some(1_000_000));
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert_eq!(
        caps.max_output_tokens_beta.map(|beta| beta.value),
        Some(300_000),
        "Haiku 5.5 is listed for the output-300k batch beta"
    );
    assert_eq!(caps.thinking, ThinkingSupport::AnthropicAdaptiveOnly);
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "non-default sampling parameters return 400 on Haiku 5.5"
    );
    assert!(
        !caps.supports_thinking_budget_legacy,
        "budget_tokens returns 400 on Haiku 5.5"
    );
    assert!(caps.vision);
    assert!(!caps.inline_video);
    assert!(caps.supports_mid_conversation_system_messages);
    assert!(caps.supports_inference_geo);
    assert!(caps.supports_compaction);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(
        caps.supports_forced_tool_choice,
        "Haiku 5.5 accepts a forced tool_choice (the call then skips thinking)"
    );
    assert_eq!(
        caps.effort_levels,
        &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max,
        ]
    );
    assert_eq!(caps.call_timeout_secs, Some(120));
}

#[test]
fn claude_sonnet_5_is_cataloged_as_a_supported_legacy_model() {
    let entry = entry_for(Provider::Anthropic, "claude-sonnet-5")
        .expect("claude-sonnet-5 is still available upstream and must be in the catalog");
    assert_eq!(entry.provider, "anthropic");
    assert_eq!(entry.display_name, "Claude Sonnet 5");
    assert_eq!(entry.tier, ModelTier::Supported);
    assert_eq!(entry.context_window, Some(1_000_000));
    assert_eq!(entry.max_output_tokens, Some(128_000));
    assert!(
        allowed_models(Provider::Anthropic).any(|id| id == "claude-sonnet-5"),
        "claude-sonnet-5 must be in the Anthropic allowlist"
    );
    assert_eq!(infer_provider("claude-sonnet-5"), Some(Provider::Anthropic));
    assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-6"));
}

#[test]
fn claude_sonnet_5_capability_row_matches_the_official_model_page() {
    let caps = capabilities_for(Provider::Anthropic, "claude-sonnet-5")
        .expect("claude-sonnet-5 must be in the Anthropic catalog");
    assert_eq!(caps.provider, Provider::Anthropic);
    assert_eq!(caps.model_family, "claude-sonnet-5");
    assert_eq!(caps.context_window, Some(1_000_000));
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert_eq!(
        caps.max_output_tokens_beta.map(|beta| beta.value),
        Some(300_000),
        "Sonnet 5 is listed for the output-300k batch beta"
    );
    assert_eq!(caps.thinking, ThinkingSupport::AnthropicAdaptiveOnly);
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "non-default sampling parameters return 400 on Sonnet 5"
    );
    assert!(!caps.supports_thinking_budget_legacy);
    assert!(caps.vision);
    assert!(
        !caps.supports_mid_conversation_system_messages,
        "mid-conversation system messages are not available on Sonnet 5"
    );
    assert!(
        caps.supports_forced_tool_choice,
        "Sonnet 5 accepts forced tool_choice; only Sonnet 5.5 refuses it"
    );
    assert!(caps.supports_inference_geo);
    assert!(caps.supports_compaction);
    assert!(caps.supports_structured_output);
    assert_eq!(
        caps.effort_levels,
        &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max,
        ]
    );
}

/// `thinking: {"type": "disabled"}` per Anthropic row, from the per-model
/// table "Thinking support, defaults, and rejected configurations by model"
/// (https://platform.claude.com/docs/en/build-with-claude/thinking-troubleshooting):
/// a thinking type a row does not list as rejected is accepted, and footnote 2
/// limits Opus 5 and Haiku 5.5 to `high` effort or below.
#[test]
fn anthropic_disabled_thinking_rows_follow_the_per_model_thinking_table() {
    use AnthropicDisabledThinking::{AnyEffort, AtOrBelowHighEffort, Refused};
    let expected = [
        ("claude-fable-5-2", Refused),
        ("claude-fable-5-1", Refused),
        ("claude-fable-5", Refused),
        ("claude-opus-5-6", Refused),
        ("claude-opus-5-5", Refused),
        ("claude-opus-5", AtOrBelowHighEffort),
        ("claude-opus-4-8", AnyEffort),
        ("claude-opus-4-7", AnyEffort),
        ("claude-sonnet-5-6", Refused),
        ("claude-sonnet-5-5", Refused),
        ("claude-sonnet-5", AnyEffort),
        ("claude-sonnet-4-6", AnyEffort),
        ("claude-sonnet-4-5", AnyEffort),
        ("claude-haiku-5-5", AtOrBelowHighEffort),
        ("claude-haiku-4-5-20251001", AnyEffort),
        ("claude-haiku-4-5", AnyEffort),
        ("claude-opus-4-5", AnyEffort),
    ];
    for (id, disabled) in expected {
        let caps = capabilities_for(Provider::Anthropic, id).unwrap_or_else(|| panic!("{id} row"));
        assert_eq!(caps.anthropic_disabled_thinking, disabled, "{id}");
    }
    let anthropic: HashSet<&str> = all_capabilities()
        .filter(|caps| caps.provider == Provider::Anthropic)
        .map(|caps| caps.id)
        .collect();
    assert_eq!(
        anthropic,
        expected.iter().map(|(id, _)| *id).collect::<HashSet<_>>(),
        "every Anthropic row records its disabled-thinking fact here"
    );
    for caps in all_capabilities().filter(|caps| caps.provider != Provider::Anthropic) {
        assert_eq!(caps.anthropic_disabled_thinking, Refused, "{}", caps.id);
    }
}

/// When `thinking` is omitted, per the "Default" column of the per-model
/// table "Thinking support, defaults, and rejected configurations by model"
/// (https://platform.claude.com/docs/en/build-with-claude/thinking-troubleshooting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OmittedThinking {
    /// "Always on": thinking cannot be turned off.
    AlwaysOn,
    /// "On": the model thinks by default.
    On,
    /// "Off": the model answers without thinking.
    Off,
}

/// The thinking-binding beta (`thinking.block_binding`) sits on exactly the
/// catalogued models that check replayed thinking blocks against their
/// request prefix (including Opus 5.6 and Sonnet 5.6, which check by default,
/// and excluding the two Mythos models, which have no catalog rows,
/// per the preserved-thinking guide at
/// https://platform.claude.com/docs/en/build-with-claude/preserved-thinking).
/// The client names adaptive beside the control when `thinking` is omitted,
/// so every such row must be documented thinking-on by default ("Omit the
/// `thinking` parameter and the request runs with adaptive thinking",
/// https://platform.claude.com/docs/en/api/errors) and accept adaptive, and no
/// row whose default is no thinking (Opus 4.8, Opus 4.7, Sonnet 4.6; Opus 4.6
/// is not a catalog row) may carry it.
#[test]
fn thinking_binding_rows_are_the_prefix_checked_models_that_think_by_default() {
    use OmittedThinking::{AlwaysOn, Off, On};
    const PREFIX_CHECKED: &[&str] = &[
        "claude-fable-5-2",
        "claude-mythos-5-2",
        "claude-fable-5-1",
        "claude-mythos-5-1",
        "claude-opus-5-6",
        "claude-opus-5-5",
        "claude-sonnet-5-6",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
    ];
    let omitted = [
        ("claude-fable-5-2", AlwaysOn),
        ("claude-fable-5-1", AlwaysOn),
        ("claude-fable-5", AlwaysOn),
        ("claude-opus-5-6", AlwaysOn),
        ("claude-opus-5-5", AlwaysOn),
        ("claude-opus-5", On),
        ("claude-opus-4-8", Off),
        ("claude-opus-4-7", Off),
        ("claude-sonnet-5-6", AlwaysOn),
        ("claude-sonnet-5-5", On),
        ("claude-sonnet-5", On),
        ("claude-sonnet-4-6", Off),
        ("claude-sonnet-4-5", Off),
        ("claude-haiku-5-5", On),
        ("claude-haiku-4-5-20251001", Off),
        ("claude-haiku-4-5", Off),
        ("claude-opus-4-5", Off),
    ];
    let anthropic: HashSet<&str> = all_capabilities()
        .filter(|caps| caps.provider == Provider::Anthropic)
        .map(|caps| caps.id)
        .collect();
    assert_eq!(
        anthropic,
        omitted.iter().map(|(id, _)| *id).collect::<HashSet<_>>(),
        "every Anthropic row records its omitted-thinking default here"
    );
    let binding = |id: &str| {
        capabilities_for(Provider::Anthropic, id)
            .map(|caps| {
                caps.beta_headers
                    .iter()
                    .filter(|header| header.feature == BetaFeature::ThinkingBindingControls)
                    .map(|header| header.header_value)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    for (id, default) in omitted {
        let caps = capabilities_for(Provider::Anthropic, id).unwrap_or_else(|| panic!("{id} row"));
        let expected: &[&str] = if PREFIX_CHECKED.contains(&id) {
            &["thinking-binding-controls-2026-08-01"]
        } else {
            &[]
        };
        assert_eq!(binding(id), expected, "{id}");
        if !expected.is_empty() {
            assert_ne!(default, Off, "{id}: a binding row thinks by default");
            assert!(
                caps.accepts_anthropic_thinking(
                    &meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig::Adaptive
                ),
                "{id}: a binding row accepts the adaptive type the client names"
            );
        }
    }
    // The models the review names as default-off; Opus 4.6 has no row today.
    for id in [
        "claude-opus-4-8",
        "claude-opus-4-7",
        "claude-opus-4-6",
        "claude-sonnet-4-6",
    ] {
        assert!(binding(id).is_empty(), "{id} thinks only when configured");
    }
    for caps in all_capabilities().filter(|caps| caps.provider != Provider::Anthropic) {
        assert!(
            !caps
                .beta_headers
                .iter()
                .any(|header| header.feature == BetaFeature::ThinkingBindingControls),
            "{}",
            caps.id
        );
    }
}

/// Forced tool choice (`tool_choice` `any` or a named tool) per Anthropic
/// row. Live checks on 2026-12-21 confirmed 400 responses for both settings
/// on Opus 5.6 and Sonnet 5.6. Earlier models follow "Forced tool use not supported"
/// (https://platform.claude.com/docs/en/api/errors), the "Forcing tool
/// use" table (https://platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools)
/// and, for Fable 5.2 and Mythos 5.2, "Forced tool use isn't supported"
/// (https://platform.claude.com/docs/en/models/fable-5-2/whats-new-fable-5-2).
/// The rows that refuse it locally are exactly the catalogued ones among
/// them (Mythos 5.2 and Mythos 5.1 are not catalog rows); every other row
/// sends it, and Anthropic's own refusal maps to the same typed error.
#[test]
fn forced_tool_choice_refusals_are_the_documented_models() {
    use std::collections::BTreeSet;
    const DOCUMENTED_REFUSALS: &[&str] = &[
        "claude-opus-5-6",
        "claude-opus-5-5",
        "claude-sonnet-5-6",
        "claude-sonnet-5-5",
        "claude-fable-5-2",
        "claude-mythos-5-2",
        "claude-fable-5-1",
        "claude-mythos-5-1",
    ];
    let refusing: BTreeSet<&str> = all_capabilities()
        .filter(|caps| caps.provider == Provider::Anthropic && !caps.supports_forced_tool_choice)
        .map(|caps| caps.id)
        .collect();
    let documented: BTreeSet<&str> = DOCUMENTED_REFUSALS
        .iter()
        .copied()
        .filter(|id| capabilities_for(Provider::Anthropic, id).is_some())
        .collect();
    assert_eq!(
        refusing, documented,
        "the catalogued rows refusing a forced tool choice are the documented ones"
    );
}

/// Provider inference is an exact catalog match by design: an uncatalogued
/// `claude-*` id fails loudly instead of resolving by family or prefix, and
/// the Sonnet 5 row does not make neighbouring ids resolve.
#[test]
fn uncatalogued_claude_ids_still_fail_provider_inference() {
    for model in [
        "claude-sonnet-6",
        "claude-sonnet-5-0",
        "claude-sonnet",
        "claude-sonnet-5-",
    ] {
        assert_eq!(
            infer_provider(model),
            None,
            "{model} is not a catalog id and must not be inferred by prefix"
        );
        assert!(entry_for(Provider::Anthropic, model).is_none());
    }
}

#[test]
fn gpt_6_sol_and_luna_are_cataloged_without_changing_the_openai_default() {
    for (id, name) in [
        ("gpt-6-sol", "GPT-6 Sol"),
        ("gpt-6.1-sol", "GPT-6.1 Sol"),
        ("gpt-6.1-terra", "GPT-6.1 Terra"),
        ("gpt-6.2-astra", "GPT-6.2 Astra"),
        ("gpt-6.2-sol", "GPT-6.2 Sol"),
        ("gpt-6-luna", "GPT-6 Luna"),
    ] {
        let entry = entry_for(Provider::OpenAI, id)
            .unwrap_or_else(|| panic!("{id} must be in the catalog"));
        assert_eq!(entry.provider, "openai");
        assert_eq!(entry.display_name, name);
        assert_eq!(entry.tier, ModelTier::Supported);
        assert_eq!(entry.context_window, Some(1_050_000));
        assert_eq!(entry.max_output_tokens, Some(128_000));
        assert!(
            allowed_models(Provider::OpenAI).any(|allowed| allowed == id),
            "{id} must be in the OpenAI allowlist"
        );
        assert_eq!(infer_provider(id), Some(Provider::OpenAI));
    }
    assert_eq!(default_model(Provider::OpenAI), Some("gpt-6.3-astra"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

#[test]
fn gpt_56_family_remains_cataloged_without_changing_explicit_selection() {
    for (id, display_name) in [
        ("gpt-5.6-sol", "GPT-5.6 Sol"),
        ("gpt-5.6-terra", "GPT-5.6 Terra"),
        ("gpt-5.6-luna", "GPT-5.6 Luna"),
        ("gpt-5.6", "GPT-5.6 Sol"),
    ] {
        let entry = entry_for(Provider::OpenAI, id)
            .unwrap_or_else(|| panic!("{id} must be in the catalog"));
        assert_eq!(entry.provider, "openai");
        assert_eq!(entry.display_name, display_name);
        assert_eq!(
            entry.tier,
            meerkat_core::model_profile::catalog::ModelTier::Supported
        );
        assert_eq!(entry.context_window, Some(1_050_000));
        assert_eq!(entry.max_output_tokens, Some(128_000));
        assert!(allowed_models(Provider::OpenAI).any(|model| model == id));
        assert_eq!(infer_provider(id), Some(Provider::OpenAI));

        let profile = profile_for(Provider::OpenAI, id)
            .unwrap_or_else(|| panic!("{id} must have a model profile"));
        assert_eq!(profile.model_family, "gpt-5");
        assert!(profile.vision);
        assert!(profile.image_input);
        assert!(profile.image_tool_results);
        assert!(profile.image_generation);
        assert!(profile.supports_reasoning);
        assert!(profile.supports_web_search);
        assert!(!profile.inline_video);
        assert!(!profile.realtime);
        assert!(!profile.supports_temperature);
    }

    assert_eq!(default_model(Provider::OpenAI), Some("gpt-6.3-astra"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

/// `gpt-6-astra` was the OpenAI and global default through 0.9.22. It stays
/// in the catalog with its own limits and stays the default of the OpenAI
/// routes that keep it (see the route rows); the provider's catalog default
/// and the global default are `gpt-6.3-astra`.
#[test]
fn gpt_6_astra_stays_cataloged_and_projects_independent_input_limit() {
    let caps = capabilities_for(Provider::OpenAI, "gpt-6-astra").expect("Astra capabilities");
    assert_eq!(caps.display_name, "GPT-6 Astra");
    assert_eq!(caps.model_family, "gpt-6");
    assert_eq!(caps.tier, ModelTier::Recommended);
    assert_eq!(caps.context_window, Some(1_050_000));
    assert_eq!(caps.max_input_tokens, Some(922_000));
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert!(caps.vision && caps.image_tool_results);
    assert!(caps.supports_reasoning && caps.supports_web_search);
    assert!(caps.supports_structured_output);
    assert!(!caps.inline_video && !caps.realtime && !caps.image_generation);
    assert!(image_generation_model(Provider::OpenAI, "gpt-6-astra").is_none());
    assert_eq!(image_generation_provider_for_model("gpt-6-astra"), None);
    assert!(image_generation_provider_defaults().iter().all(|provider| {
        provider
            .models
            .iter()
            .all(|model| model.model_id != "gpt-6-astra")
    }));
    assert_eq!(default_model(Provider::OpenAI), Some("gpt-6.3-astra"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
    assert_eq!(infer_provider("gpt-6-astra"), Some(Provider::OpenAI));
    assert!(allowed_models(Provider::OpenAI).any(|id| id == "gpt-6-astra"));

    let config = meerkat_core::Config::default();
    let registry = config.model_registry(canonical()).expect("registry");
    let witness = registry
        .profile_witness_for_provider(Provider::OpenAI, "gpt-6-astra")
        .expect("Astra witness");
    assert_eq!(witness.context_window(), caps.context_window);
    assert_eq!(witness.max_input_tokens(), caps.max_input_tokens);
    assert_eq!(witness.max_output_tokens(), caps.max_output_tokens);
    assert_eq!(
        registry.default_model(Provider::OpenAI),
        Some("gpt-6.3-astra")
    );
    assert!(
        registry
            .profile_witness_for_provider(Provider::SelfHosted, "gpt-6-astra")
            .is_none()
    );
    assert!(
        registry
            .profile_witness_for_provider(Provider::Other, "gpt-6-astra")
            .is_none()
    );
    // The separate input ceiling is a GPT-6 family property (Astra, Sol, Terra
    // and Luna all document 922,000); every other catalog entry projects none.
    for entry in catalog() {
        let family = capabilities_for(Provider::OpenAI, entry.id).map(|caps| caps.model_family);
        if family == Some("gpt-6") {
            assert_eq!(entry.max_input_tokens, Some(922_000), "{}", entry.id);
        } else {
            assert_eq!(entry.max_input_tokens, None, "{}", entry.id);
        }
    }
}

#[test]
fn gpt_6_astra_params_advertise_only_supported_efforts_and_no_sampling() {
    let caps = capabilities_for(Provider::OpenAI, "gpt-6-astra").expect("Astra capabilities");
    assert_eq!(
        caps.effort_levels,
        &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max
        ]
    );
    assert!(!caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k);
    let profile = profile_for(Provider::OpenAI, "gpt-6-astra").expect("Astra profile");
    assert_eq!(profile.params_schema["additionalProperties"], false);
    assert_eq!(
        profile.params_schema["properties"]["reasoning_effort"]["enum"],
        serde_json::json!(["low", "medium", "high", "xhigh", "max"])
    );
    for unsupported in [
        "temperature",
        "top_p",
        "logprobs",
        "reasoning_mode",
        "reasoning_context",
    ] {
        assert!(
            profile.params_schema["properties"]
                .get(unsupported)
                .is_none(),
            "{unsupported}"
        );
    }
}

#[test]
fn gpt_6_astra_input_ceiling_does_not_grow_when_output_reserve_shrinks() {
    let registry = meerkat_core::Config::default()
        .model_registry(canonical())
        .expect("registry");
    let witness = registry
        .profile_witness_for_provider(Provider::OpenAI, "gpt-6-astra")
        .expect("Astra witness");
    for (input, reserve, state, overage) in [
        (
            922_000,
            128_000,
            meerkat_core::ContextBudgetState::Within,
            0,
        ),
        (922_001, 1, meerkat_core::ContextBudgetState::Exceeded, 1),
        (
            900_000,
            151_000,
            meerkat_core::ContextBudgetState::Exceeded,
            1_000,
        ),
    ] {
        let fact = meerkat_core::context_budget_fact_for_provider_request(
            &[],
            &[],
            reserve,
            &witness,
            meerkat_core::ProviderRequestPressure::new(1, None)
                .with_provider_issued_input_tokens(input),
        )
        .expect("budget");
        assert_eq!(fact.max_input_tokens, Some(922_000));
        assert_eq!(fact.state, state);
        assert_eq!(fact.overage_tokens, overage);
    }
}

#[test]
fn explicitly_configured_openai_defaults_are_not_rewritten() {
    for selected in ["gpt-5.5", "gpt-5.6-sol"] {
        let mut config = meerkat_core::Config::default();
        config.agent.model = selected.to_string();
        config.models.openai = selected.to_string();
        let registry = config.model_registry(canonical()).expect("registry");
        assert!(
            registry
                .entry_for_provider(Provider::OpenAI, selected)
                .is_some()
        );
        assert_eq!(config.agent.model, selected);
        assert_eq!(config.models.openai, selected);
    }
}

#[test]
fn gpt_55_rows_remain_broadly_available_production_recommendations() {
    for id in ["gpt-5.5", "gpt-5.5-pro"] {
        let entry = entry_for(Provider::OpenAI, id)
            .unwrap_or_else(|| panic!("{id} must remain in the catalog"));
        assert_eq!(
            entry.tier,
            meerkat_core::model_profile::catalog::ModelTier::Recommended
        );
    }
}

#[test]
fn image_generation_defaults_are_catalog_owned_and_typed() {
    let openai = default_image_generation_model(Provider::OpenAI)
        .expect("OpenAI must have an image-generation default");
    assert_eq!(openai.model_id, IMAGE_DEFAULT_OPENAI);
    assert_eq!(openai.provider, Provider::OpenAI);
    assert!(matches!(
        openai.route,
        ImageGenerationModelRoute::OpenAiHostedResponsesTool { .. }
    ));

    let gemini = default_image_generation_model(Provider::Gemini)
        .expect("Gemini must have an image-generation default");
    assert_eq!(gemini.model_id, IMAGE_DEFAULT_GEMINI);
    assert_eq!(gemini.provider, Provider::Gemini);
    assert!(matches!(
        gemini.route,
        ImageGenerationModelRoute::GeminiNativeModel { .. }
    ));

    assert!(default_image_generation_model(Provider::Anthropic).is_none());
    assert!(default_image_generation_model(Provider::Other).is_none());
}

#[test]
fn gemini_nano_banana_21_owns_the_gemini_image_default() {
    let default = default_image_generation_model(Provider::Gemini)
        .expect("Gemini must have an image-generation default");
    assert_eq!(default.model_id, "gemini-nano-banana-2.1");
    assert_eq!(default.display_name, "Gemini Nano Banana 2.1");
    assert_eq!(default.tier, ModelTier::Recommended);
    assert!(matches!(
        default.route,
        ImageGenerationModelRoute::GeminiNativeModel {
            image_size_parameter: ImageGenerationSizeParameter::Supported,
        }
    ));

    // The previous default stays resolvable on the same route.
    let previous = image_generation_model(Provider::Gemini, "gemini-3.1-flash-image-preview")
        .expect("the previous Gemini image default must stay cataloged");
    assert_eq!(previous.tier, ModelTier::Supported);
    assert!(matches!(
        previous.route,
        ImageGenerationModelRoute::GeminiNativeModel {
            image_size_parameter: ImageGenerationSizeParameter::Supported,
        }
    ));
}

/// Nano Banana 3 is offered beside the default: a request that names it gets
/// its own row on the native route, and the Gemini default stays Nano Banana
/// 2.1.
#[test]
fn gemini_nano_banana_3_is_selectable_by_model_and_is_not_the_default() {
    let model = image_generation_model(Provider::Gemini, "gemini-nano-banana-3")
        .expect("Nano Banana 3 must be cataloged");
    assert_eq!(model.provider, Provider::Gemini);
    assert_eq!(model.model_id, "gemini-nano-banana-3");
    assert_eq!(model.display_name, "Gemini Nano Banana 3");
    assert_eq!(model.tier, ModelTier::Supported);
    assert_eq!(
        model.route,
        ImageGenerationModelRoute::GeminiNativeModel {
            image_size_parameter: ImageGenerationSizeParameter::Supported,
        }
    );
    assert_eq!(
        image_generation_provider_for_model("gemini-nano-banana-3"),
        Some(Provider::Gemini)
    );
    assert!(
        image_generation_model(Provider::OpenAI, "gemini-nano-banana-3").is_none(),
        "the row belongs to Gemini alone"
    );

    // The default is untouched, and the provider's models hold both.
    let default = default_image_generation_model(Provider::Gemini)
        .expect("Gemini must have an image-generation default");
    assert_eq!(default.model_id, IMAGE_DEFAULT_GEMINI);
    let gemini = image_generation_provider_defaults()
        .iter()
        .find(|defaults| defaults.provider == Provider::Gemini)
        .expect("Gemini must have image-generation provider defaults");
    assert_eq!(gemini.default_model_id, IMAGE_DEFAULT_GEMINI);
    for model_id in ["gemini-nano-banana-3", IMAGE_DEFAULT_GEMINI] {
        assert!(
            gemini.models.iter().any(|model| model.model_id == model_id),
            "{model_id} must be among Gemini's image models"
        );
    }
}

#[test]
fn gpt_image_26_sunburst_owns_the_openai_image_default() {
    let default = default_image_generation_model(Provider::OpenAI)
        .expect("OpenAI must have an image-generation default");
    assert_eq!(default.model_id, "gpt-image-2.6-sunburst");
    assert_eq!(default.display_name, "GPT Image 2.6 Sunburst");
    assert_eq!(default.tier, ModelTier::Recommended);
    // The default runs on the hosted Responses image tool: the catalog's host
    // model makes the call and the tool runs the image model.
    assert_eq!(
        default.route,
        ImageGenerationModelRoute::OpenAiHostedResponsesTool {
            provider_call_model_id: Some("gpt-5.4"),
            tool_model_id: "gpt-image-2.6-sunburst",
        }
    );

    // OpenAI text models that generate images run the default image model.
    let via_text = image_generation_model(Provider::OpenAI, "gpt-5.4")
        .expect("OpenAI text catalog model admitted through the hosted tool");
    assert_eq!(
        via_text.route,
        ImageGenerationModelRoute::OpenAiHostedResponsesTool {
            provider_call_model_id: None,
            tool_model_id: "gpt-image-2.6-sunburst",
        }
    );

    // The previous default stays selectable by model, on its own tool model.
    let previous = image_generation_model(Provider::OpenAI, "gpt-image-2")
        .expect("the previous OpenAI image default must stay cataloged");
    assert_eq!(previous.tier, ModelTier::Supported);
    assert_eq!(
        previous.route,
        ImageGenerationModelRoute::OpenAiHostedResponsesTool {
            provider_call_model_id: Some("gpt-5.4"),
            tool_model_id: "gpt-image-2",
        }
    );
}

#[test]
fn gpt_image_26_flare_is_selectable_by_model() {
    let flare = image_generation_model(Provider::OpenAI, "gpt-image-2.6-flare")
        .expect("GPT Image 2.6 Flare must be cataloged");
    assert_eq!(flare.display_name, "GPT Image 2.6 Flare");
    assert_eq!(flare.tier, ModelTier::Supported);
    assert_eq!(
        flare.route,
        ImageGenerationModelRoute::OpenAiHostedResponsesTool {
            provider_call_model_id: Some("gpt-5.4"),
            tool_model_id: "gpt-image-2.6-flare",
        }
    );
    assert_eq!(
        image_generation_provider_for_model("gpt-image-2.6-flare"),
        Some(Provider::OpenAI)
    );
}

/// OpenAI shut these image models down (`dall-e-2` and `dall-e-3` on
/// 2026-05-12, `gpt-image-1` on 2026-10-23), so the catalog does not offer
/// them.
#[test]
fn shut_down_openai_image_models_are_not_cataloged() {
    for model in ["gpt-image-1", "dall-e-3", "dall-e-2"] {
        assert!(
            image_generation_model(Provider::OpenAI, model).is_none(),
            "{model} must not be a cataloged OpenAI image model"
        );
        assert_eq!(
            image_generation_provider_for_model(model),
            None,
            "{model} must not infer an image-generation provider"
        );
    }
}

#[test]
fn image_generation_lookup_fails_closed_for_unknown_or_mismatched_models() {
    assert!(image_generation_model(Provider::Gemini, "gemini-unknown-image-preview").is_none());
    assert!(image_generation_model(Provider::OpenAI, "gpt-image-unknown").is_none());
    assert!(image_generation_model(Provider::Gemini, IMAGE_DEFAULT_OPENAI).is_none());
    assert!(image_generation_model(Provider::OpenAI, IMAGE_DEFAULT_GEMINI).is_none());
    assert!(image_generation_model(Provider::Other, IMAGE_DEFAULT_OPENAI).is_none());
}

#[test]
fn image_generation_provider_inference_is_catalog_only() {
    assert_eq!(
        image_generation_provider_for_model(IMAGE_DEFAULT_OPENAI),
        Some(Provider::OpenAI)
    );
    assert_eq!(
        image_generation_provider_for_model(IMAGE_DEFAULT_GEMINI),
        Some(Provider::Gemini)
    );
    assert_eq!(
        image_generation_provider_for_model("gpt-5.4"),
        Some(Provider::OpenAI)
    );
    assert_eq!(
        image_generation_provider_for_model("gpt-image-future"),
        None
    );
    assert_eq!(
        image_generation_provider_for_model("gemini-3.5-flash"),
        None,
        "Gemini text catalog rows are not image-generation model authority"
    );
}

#[test]
fn openai_text_models_route_through_hosted_image_tool() {
    let via_text = image_generation_model(Provider::OpenAI, "gpt-5.4")
        .expect("OpenAI text catalog model admitted through hosted tool");
    assert!(matches!(
        via_text.route,
        ImageGenerationModelRoute::OpenAiHostedResponsesTool {
            provider_call_model_id: None,
            tool_model_id: IMAGE_DEFAULT_OPENAI,
        }
    ));
}

#[test]
fn global_default_and_provider_priority_are_catalog_owned() {
    assert_eq!(global_default_model(), "gpt-6.3-astra");

    let priority = provider_priority();
    assert_eq!(
        priority.len(),
        3,
        "provider priority must cover three providers"
    );
    assert_eq!(
        priority.first(),
        Some(&Provider::Anthropic),
        "Anthropic must be the highest-priority provider"
    );
    assert!(priority.contains(&Provider::OpenAI));
    assert!(priority.contains(&Provider::Gemini));
}

/// The OpenAI routes state a default of their own per backend kind. Every
/// answer is a catalog OpenAI model, and the lookup by a backend profile's
/// kind agrees with the typed one. The id each route states is pinned by a
/// row of its own below.
#[test]
fn openai_routes_state_their_own_default_per_backend_kind() {
    for kind in OpenAiBackendKind::ALL {
        let model = openai_route_default_model(*kind);
        assert!(
            entry_for(Provider::OpenAI, model).is_some(),
            "the default of the {} route must be a catalog OpenAI model, got {model}",
            kind.as_str()
        );
        assert_eq!(
            route_default_model(Provider::OpenAI, kind.as_str()),
            Some(model),
            "{}",
            kind.as_str()
        );
    }
}

/// The public OpenAI API route states `gpt-6.3-astra`: it follows the
/// provider's catalog default, which is also the global default.
#[test]
fn the_openai_api_route_states_gpt_6_3_astra() {
    assert_eq!(
        openai_route_default_model(OpenAiBackendKind::OpenAiApi),
        "gpt-6.3-astra"
    );
    assert_eq!(
        Some(openai_route_default_model(OpenAiBackendKind::OpenAiApi)),
        default_model(Provider::OpenAI),
        "the public API follows the provider's catalog default"
    );
}

/// The Azure OpenAI route states `gpt-6-astra`: an Azure binding names a
/// deployment, and a move of the catalog default does not rename one.
#[test]
fn the_azure_openai_route_states_gpt_6_astra() {
    assert_eq!(
        openai_route_default_model(OpenAiBackendKind::AzureOpenAi),
        "gpt-6-astra"
    );
}

/// The ChatGPT backend route states `gpt-6-astra`: which models a ChatGPT
/// sign-in serves depends on its plan.
#[test]
fn the_chatgpt_backend_route_states_gpt_6_astra() {
    assert_eq!(
        openai_route_default_model(OpenAiBackendKind::ChatGptBackend),
        "gpt-6-astra"
    );
}

/// The GitHub Copilot OpenAI route states `gpt-6-astra`: a Copilot account
/// serves the models of its own list.
#[test]
fn the_copilot_openai_route_states_gpt_6_astra() {
    assert_eq!(
        openai_route_default_model(OpenAiBackendKind::Copilot),
        "gpt-6-astra"
    );
}

/// A backend kind the OpenAI matrix does not know, and every route of
/// another provider, states no default of its own: the provider's catalog
/// default applies there.
#[test]
fn only_known_openai_routes_state_a_route_default() {
    assert_eq!(route_default_model(Provider::OpenAI, "test_backend"), None);
    assert_eq!(route_default_model(Provider::OpenAI, ""), None);
    for provider in [
        Provider::Anthropic,
        Provider::Gemini,
        Provider::SelfHosted,
        Provider::Other,
    ] {
        for kind in OpenAiBackendKind::ALL {
            assert_eq!(
                route_default_model(provider, kind.as_str()),
                None,
                "{provider:?} {}",
                kind.as_str()
            );
        }
    }
}

#[test]
fn image_generation_provider_defaults_are_complete() {
    let defaults = image_generation_provider_defaults();
    assert_eq!(defaults.len(), 2);
    for defaults in defaults {
        let default_profile = default_image_generation_model(defaults.provider)
            .expect("provider default must resolve");
        assert_eq!(defaults.default_model_id, default_profile.model_id);
        assert!(
            defaults
                .models
                .iter()
                .any(|model| model.model_id == defaults.default_model_id),
            "image-generation default must be present in provider models"
        );
    }
}

#[test]
fn infer_provider_is_exact_catalog_match_only() {
    assert_eq!(infer_provider("claude-opus-4-8"), Some(Provider::Anthropic));
    assert_eq!(
        infer_provider("claude-haiku-4-5-20251001"),
        Some(Provider::Anthropic)
    );
    assert_eq!(infer_provider("gpt-5.4"), Some(Provider::OpenAI));
    assert_eq!(infer_provider("gpt-5.4-mini"), Some(Provider::OpenAI));
    assert_eq!(infer_provider("gemini-3.5-flash"), Some(Provider::Gemini));
    assert_eq!(infer_provider("gpt-unknown-preview"), None);
    assert_eq!(infer_provider("claude-unknown-preview"), None);
    assert_eq!(infer_provider("gemini-unknown-preview"), None);
    assert_eq!(infer_provider("llama-3"), None);
    assert_eq!(infer_provider(""), None);
}

// ---------------------------------------------------------------------------
// Capability tests (moved from crates/meerkat-core/src/model_profile/capabilities.rs)
// ---------------------------------------------------------------------------

#[test]
fn every_capability_matches_a_catalog_entry() {
    for caps in all_capabilities() {
        assert!(
            entry_for(caps.provider, caps.id).is_some(),
            "capability row '{}' (provider '{}') has no catalog entry",
            caps.id,
            caps.provider.as_str(),
        );
    }
}

#[test]
fn no_duplicate_capability_ids_within_provider() {
    for provider_name in provider_names() {
        let provider = provider_from_catalog(provider_name);
        let ids: Vec<&str> = all_capabilities()
            .filter(|c| c.provider == provider)
            .map(|c| c.id)
            .collect();
        let mut unique: Vec<&str> = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "duplicate ids in {provider_name}");
    }
}

#[test]
fn every_catalog_entry_has_capabilities() {
    for entry in catalog() {
        let provider = provider_from_catalog(entry.provider);
        assert!(
            capabilities_for(provider, entry.id).is_some(),
            "catalog model '{}' (provider '{}') has no capability row",
            entry.id,
            entry.provider,
        );
    }
}

#[test]
fn tier_matches_catalog_entry() {
    for caps in all_capabilities() {
        let entry = entry_for(caps.provider, caps.id)
            .unwrap_or_else(|| panic!("missing catalog entry for {}", caps.id));
        assert_eq!(caps.tier, entry.tier, "tier mismatch for {}", caps.id);
    }
}

#[test]
fn claude_haiku_45_is_cataloged_with_official_limits() {
    for model in ["claude-haiku-4-5-20251001", "claude-haiku-4-5"] {
        let caps = capabilities_for(Provider::Anthropic, model)
            .unwrap_or_else(|| panic!("{model} must be in the Anthropic catalog"));
        assert_eq!(caps.model_family, "claude-haiku-4");
        assert_eq!(caps.context_window, Some(200_000));
        assert_eq!(caps.max_output_tokens, Some(64_000));
        assert_eq!(caps.thinking, ThinkingSupport::AnthropicEnabledOnly);
        assert!(!caps.supports_compaction);
    }
}

#[test]
fn claude_fable_5_is_cataloged_with_official_limits() {
    let caps = capabilities_for(Provider::Anthropic, "claude-fable-5")
        .expect("claude-fable-5 must be in the Anthropic catalog");
    assert_eq!(caps.provider, Provider::Anthropic);
    assert_eq!(caps.model_family, "claude-fable-5");
    assert_eq!(caps.context_window, Some(1_000_000));
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert!(
        caps.max_output_tokens_beta.is_none(),
        "Fable 5 is not listed for the output-300k batch beta"
    );
    assert_eq!(caps.thinking, ThinkingSupport::AnthropicAdaptiveOnly);
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "Fable 5 rejects all sampling parameters"
    );
    assert!(
        !caps.supports_thinking_budget_legacy,
        "budget_tokens is fully removed on Fable 5"
    );
    assert!(caps.vision);
    assert!(caps.supports_compaction);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(caps.effort_levels.contains(&EffortLevel::Xhigh));
    assert!(caps.effort_levels.contains(&EffortLevel::Max));
}

#[test]
fn claude_fable_51_is_cataloged_with_official_limits() {
    let caps = capabilities_for(Provider::Anthropic, "claude-fable-5-1")
        .expect("claude-fable-5-1 must be in the Anthropic catalog");
    assert_eq!(caps.provider, Provider::Anthropic);
    assert_eq!(caps.model_family, "claude-fable-5-1");
    assert_eq!(caps.context_window, Some(1_000_000));
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert!(caps.max_output_tokens_beta.is_none());
    assert_eq!(caps.thinking, ThinkingSupport::AnthropicAdaptiveOnly);
    assert!(!caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k);
    assert!(!caps.supports_thinking_budget_legacy);
    assert!(caps.vision);
    assert!(caps.supports_compaction);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(caps.effort_levels.contains(&EffortLevel::Xhigh));
    assert!(caps.effort_levels.contains(&EffortLevel::Max));
}

/// The Claude Fable 5.2 row, per its model page and the feature pages that
/// list it: 1M context (the default and the maximum), 128K output on the
/// synchronous Messages API and no output-300k beta, text and image input,
/// adaptive thinking that is always on (`enabled` with `budget_tokens` and
/// `disabled` return 400), the five effort levels `low` to `max`, no
/// sampling parameters, no forced tool choice, and the prefix check on every
/// account (the thinking-binding controls beta beside Fable 5.1's
/// compaction, structured output and interleaved thinking betas).
/// <https://platform.claude.com/docs/en/models/fable-5-2/whats-new-fable-5-2>
/// <https://platform.claude.com/docs/en/build-with-claude/thinking-troubleshooting>
#[test]
fn claude_fable_5_2_capability_row_matches_the_model_page() {
    let betas = |id: &str| -> Vec<(BetaFeature, &'static str, &'static str)> {
        capabilities_for(Provider::Anthropic, id)
            .unwrap_or_else(|| panic!("{id} row"))
            .beta_headers
            .iter()
            .map(|header| (header.feature, header.header_name, header.header_value))
            .collect()
    };
    let caps = capabilities_for(Provider::Anthropic, "claude-fable-5-2")
        .expect("claude-fable-5-2 must be in the Anthropic catalog");
    assert_eq!(caps.provider, Provider::Anthropic);
    assert_eq!(caps.model_family, "claude-fable-5-2");
    assert_eq!(caps.context_window, Some(1_000_000));
    assert!(caps.context_window_beta.is_none());
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert!(
        caps.max_output_tokens_beta.is_none(),
        "Fable 5.2 is not listed for the output-300k beta"
    );
    assert!(caps.vision && caps.image_tool_results);
    assert!(
        !caps.inline_video && !caps.realtime && !caps.image_generation,
        "text and images in, text out"
    );
    assert_eq!(caps.thinking, ThinkingSupport::AnthropicAdaptiveOnly);
    assert_eq!(
        caps.anthropic_disabled_thinking,
        AnthropicDisabledThinking::Refused,
        "thinking is always on"
    );
    assert!(
        !caps.supports_thinking_budget_legacy,
        "`enabled` with budget_tokens returns 400"
    );
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "omit temperature, top_p and top_k"
    );
    assert!(!caps.supports_reasoning && !caps.supports_legacy_penalties);
    assert_eq!(
        caps.effort_levels,
        &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max,
        ]
    );
    assert!(
        !caps.supports_forced_tool_choice,
        "forced tool use returns 400"
    );
    assert!(caps.supports_compaction);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(caps.supports_mid_conversation_system_messages);
    assert!(caps.supports_inference_geo);
    assert_eq!(caps.call_timeout_secs, Some(300));
    assert_eq!(caps.stream_inactivity_timeout_secs, None);
    assert_eq!(betas("claude-fable-5-2"), betas("claude-fable-5-1"));
    assert!(
        betas("claude-fable-5-2")
            .iter()
            .any(
                |(feature, _, value)| *feature == BetaFeature::ThinkingBindingControls
                    && *value == "thinking-binding-controls-2026-08-01"
            ),
        "the prefix check applies on every account"
    );
}

#[test]
fn gemini_38_and_37_capability_rows_match_the_current_flash_contract() {
    for model in ["gemini-3.8-flash", "gemini-3.7-flash"] {
        let caps = capabilities_for(Provider::Gemini, model)
            .unwrap_or_else(|| panic!("{model} must be in the Gemini catalog"));
        assert_eq!(caps.model_family, "gemini-3");
        assert_eq!(caps.context_window, Some(1_048_576));
        assert_eq!(caps.max_output_tokens, Some(65_536));
        assert_eq!(caps.thinking, ThinkingSupport::GeminiThinkingLevel);
        assert!(!caps.supports_temperature);
        assert!(!caps.supports_top_p);
        assert!(!caps.supports_top_k);
        assert!(!caps.supports_thinking_budget_legacy);
        assert!(caps.vision);
        assert!(caps.image_tool_results);
        assert!(caps.inline_video);
        assert!(caps.supports_structured_output);
        assert!(caps.supports_web_search);
    }
}

#[test]
fn gemini_36_flash_35_flash_lite_and_31_flash_lite_rows_match_their_model_pages() {
    // (id, display name, sampling parameters accepted, legacy thinking_budget)
    for (id, display_name, sampling, thinking_budget_legacy) in [
        ("gemini-3.6-flash", "Gemini 3.6 Flash", false, false),
        (
            "gemini-3.5-flash-lite",
            "Gemini 3.5 Flash Lite",
            false,
            false,
        ),
        ("gemini-3.1-flash-lite", "Gemini 3.1 Flash Lite", true, true),
    ] {
        let entry = entry_for(Provider::Gemini, id)
            .unwrap_or_else(|| panic!("{id} must be in the Gemini catalog"));
        assert_eq!(entry.display_name, display_name);
        assert_eq!(entry.tier, ModelTier::Supported, "{id}");
        assert_eq!(infer_provider(id), Some(Provider::Gemini), "{id}");
        assert!(
            allowed_models(Provider::Gemini).any(|allowed| allowed == id),
            "{id} must be in the Gemini allowlist"
        );

        let caps = capabilities_for(Provider::Gemini, id)
            .unwrap_or_else(|| panic!("{id} must have a capability row"));
        assert_eq!(caps.model_family, "gemini-3", "{id}");
        assert_eq!(caps.context_window, Some(1_048_576), "{id}");
        assert_eq!(caps.max_output_tokens, Some(65_536), "{id}");
        assert_eq!(caps.thinking, ThinkingSupport::GeminiThinkingLevel, "{id}");
        assert_eq!(caps.supports_temperature, sampling, "{id}");
        assert_eq!(caps.supports_top_p, sampling, "{id}");
        assert_eq!(caps.supports_top_k, sampling, "{id}");
        assert_eq!(
            caps.supports_thinking_budget_legacy, thinking_budget_legacy,
            "{id}"
        );
        assert!(
            caps.vision && caps.image_tool_results && caps.inline_video,
            "{id}"
        );
        assert!(!caps.realtime && !caps.image_generation, "{id}");
        assert!(caps.supports_structured_output, "{id}");
        assert!(caps.supports_web_search, "{id}");
        assert_eq!(caps.call_timeout_secs, Some(120), "{id}");
    }
}

#[test]
fn gemini_4_argon_capability_row_matches_the_official_model_page() {
    let caps = capabilities_for(Provider::Gemini, "gemini-4-argon")
        .expect("gemini-4-argon must be in the Gemini catalog");
    assert_eq!(caps.provider, Provider::Gemini);
    assert_eq!(caps.display_name, "Gemini 4 Argon");
    assert_eq!(caps.tier, ModelTier::Recommended);
    assert_eq!(caps.model_family, "gemini-4");
    assert_eq!(
        caps.context_window,
        Some(1_048_576),
        "input, thinking and output share one 1,048,576-token window"
    );
    assert_eq!(caps.max_input_tokens, None);
    assert_eq!(
        caps.max_output_tokens,
        Some(65_536),
        "synchronous output cap; longer output needs Interactions background mode"
    );
    assert_eq!(caps.thinking, ThinkingSupport::GeminiThinkingLevel);
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "Gemini 4 Argon ignores sampling parameters"
    );
    assert!(
        !caps.supports_thinking_budget_legacy,
        "Gemini 4 Argon documents thinking_level only"
    );
    assert!(caps.vision);
    assert!(caps.image_tool_results);
    assert!(caps.inline_video);
    assert!(!caps.realtime, "the Live API does not serve Gemini 4 Argon");
    assert!(!caps.image_generation);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(caps.supports_forced_tool_choice);
    assert_eq!(
        caps.call_timeout_secs,
        Some(900),
        "Google asks for client timeouts of at least 15 minutes"
    );
    assert_eq!(infer_provider("gemini-4-argon"), Some(Provider::Gemini));
    assert!(
        allowed_models(Provider::Gemini).any(|id| id == "gemini-4-argon"),
        "gemini-4-argon must be in the Gemini allowlist"
    );
}

/// Google's model page, thinking guide and pricing page give Gemini 4 Carbon
/// the limits, inputs, thinking levels, caching and tier of Gemini 4 Argon,
/// so its row is the Argon row under its own identity.
#[test]
fn gemini_4_carbon_capability_row_matches_the_official_model_page() {
    let caps = capabilities_for(Provider::Gemini, "gemini-4-carbon")
        .expect("gemini-4-carbon must be in the Gemini catalog");
    assert_eq!(caps.provider, Provider::Gemini);
    assert_eq!(caps.display_name, "Gemini 4 Carbon");
    assert_eq!(caps.tier, ModelTier::Recommended);
    assert_eq!(caps.model_family, "gemini-4");
    assert_eq!(
        caps.context_window,
        Some(1_048_576),
        "input, thinking and output share one 1,048,576-token window"
    );
    assert_eq!(caps.max_input_tokens, None);
    assert_eq!(
        caps.max_output_tokens,
        Some(65_536),
        "synchronous output cap; longer output needs long decode"
    );
    assert_eq!(caps.thinking, ThinkingSupport::GeminiThinkingLevel);
    assert_eq!(
        caps.effort_levels,
        [EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
        "Gemini 4 Carbon documents thinking levels low, medium and high"
    );
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "Gemini 4 Carbon takes no sampling parameters, as Gemini 4 Argon"
    );
    assert!(
        !caps.supports_thinking_budget_legacy,
        "Gemini 4 Carbon documents thinking_level only"
    );
    assert!(caps.vision);
    assert!(caps.image_tool_results);
    assert!(caps.inline_video);
    assert!(
        !caps.realtime,
        "the Live API does not serve Gemini 4 Carbon"
    );
    assert!(!caps.image_generation);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(caps.supports_forced_tool_choice);
    assert_eq!(
        caps.call_timeout_secs,
        Some(900),
        "Google asks for stream read timeouts of 15 to 20 minutes"
    );
    assert_eq!(caps.stream_inactivity_timeout_secs, Some(900));

    // Every other field equals the Argon row's: the two rows differ in
    // identity only.
    let argon = capabilities_for(Provider::Gemini, "gemini-4-argon")
        .expect("gemini-4-argon must be in the Gemini catalog");
    let carbon_as_argon = format!("{caps:?}")
        .replace("gemini-4-carbon", "gemini-4-argon")
        .replace("Gemini 4 Carbon", "Gemini 4 Argon");
    assert_eq!(carbon_as_argon, format!("{argon:?}"));
}

/// Google's model page, thinking guide and long decode page give Gemini 4
/// Hydrogen the limits, inputs, caching and client-timeout guidance of
/// Gemini 4 Argon. Its thinking levels are low, medium, high and xhigh, and
/// its default is high: the row lists all four.
#[test]
fn gemini_4_hydrogen_capability_row_matches_the_official_model_page() {
    let caps = capabilities_for(Provider::Gemini, "gemini-4-hydrogen")
        .expect("gemini-4-hydrogen must be in the Gemini catalog");
    assert_eq!(caps.provider, Provider::Gemini);
    assert_eq!(caps.display_name, "Gemini 4 Hydrogen");
    assert_eq!(caps.tier, ModelTier::Recommended);
    assert_eq!(caps.model_family, "gemini-4");
    assert_eq!(
        caps.context_window,
        Some(1_048_576),
        "input, thinking and output share one 1,048,576-token window"
    );
    assert_eq!(caps.max_input_tokens, None);
    assert_eq!(
        caps.max_output_tokens,
        Some(65_536),
        "synchronous output cap; longer output needs long decode"
    );
    assert_eq!(caps.thinking, ThinkingSupport::GeminiThinkingLevel);
    assert_eq!(
        caps.effort_levels,
        [
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh
        ],
        "the levels Google's thinking guide and model page list for the model"
    );
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "the row records no sampling parameters, as the Argon row"
    );
    assert!(
        !caps.supports_thinking_budget_legacy,
        "Gemini 4 Hydrogen documents thinking_level only"
    );
    assert!(caps.vision);
    assert!(caps.image_tool_results);
    assert!(caps.inline_video);
    assert!(
        !caps.realtime,
        "the Live API does not serve Gemini 4 Hydrogen"
    );
    assert!(!caps.image_generation);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(caps.supports_forced_tool_choice);
    assert!(
        !caps.supports_mid_conversation_system_messages,
        "generateContent takes system rows as a leading prefix only"
    );
    assert_eq!(
        caps.call_timeout_secs,
        Some(900),
        "the Gemini 4 long decode guidance: stream read timeouts of 15 to 20 minutes"
    );
    assert_eq!(caps.stream_inactivity_timeout_secs, Some(900));

    // Every other field equals the Argon row's: the two rows differ in
    // identity and in the fourth thinking level.
    let argon = capabilities_for(Provider::Gemini, "gemini-4-argon")
        .expect("gemini-4-argon must be in the Gemini catalog");
    let hydrogen = format!("{caps:?}");
    let four_levels = "effort_levels: [Low, Medium, High, Xhigh]";
    assert!(hydrogen.contains(four_levels), "{hydrogen}");
    let hydrogen_as_argon = hydrogen
        .replace("gemini-4-hydrogen", "gemini-4-argon")
        .replace("Gemini 4 Hydrogen", "Gemini 4 Argon")
        .replace(four_levels, "effort_levels: [Low, Medium, High]");
    assert_eq!(hydrogen_as_argon, format!("{argon:?}"));
}

/// The provider-neutral `reasoning_effort` on Gemini 4 Neon, resolved as
/// every door resolves it (`resolve_reasoning_effort`, on the direct
/// generateContent route, against the catalog row). Google's thinking guide
/// lists low, medium, high (the default) and xhigh for the model, and no
/// minimal. The row states low, medium and high, so:
/// - `high` is written as the Gemini thinking level;
/// - `xhigh`, which Meerkat does not send for this model, and `minimal` are
///   refused as `unsupported_level` with the row's levels and `catalog` as
///   their source, and the request's params are left as they were.
#[test]
// The closure returns the resolver's own result, whose refusal carries its
// cause and time; the resolver itself allows the same.
#[allow(clippy::result_large_err)]
fn gemini_4_neon_reasoning_effort_resolves_low_to_high_and_refuses_xhigh() {
    use meerkat_core::lifecycle::run_primitive::{
        GeminiThinkingLevel, ProviderParamsOverride, ProviderTag,
    };
    use meerkat_core::{
        ReasoningEffortDecidedBy, ReasoningFactsSource, ReasoningLevelFacts, ReasoningResolveInput,
        ReasoningResolveMode, direct_route_observation, resolve_reasoning_effort,
        supported_reasoning_levels,
    };

    const MODEL: &str = "gemini-4-neon";
    let row = capabilities_for(Provider::Gemini, MODEL);
    assert!(row.is_some(), "{MODEL} must be in the catalog");
    let route = direct_route_observation(Provider::Gemini);
    let resolve = |level: EffortLevel, params: &mut Option<ProviderParamsOverride>| {
        resolve_reasoning_effort(
            ReasoningResolveInput::new(
                level,
                Provider::Gemini,
                MODEL,
                route.as_ref(),
                row,
                ReasoningEffortDecidedBy::Request,
            ),
            params,
            ReasoningResolveMode::Strict,
        )
    };

    assert_eq!(
        supported_reasoning_levels(Provider::Gemini, route.as_ref(), row),
        ReasoningLevelFacts::Stated {
            levels: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            source: ReasoningFactsSource::Catalog,
        }
    );

    for level in [EffortLevel::Low, EffortLevel::Medium, EffortLevel::High] {
        let mut params = None;
        let resolution = resolve(level, &mut params).expect("a level the row states resolves");
        assert_eq!(resolution.level, level);
        assert_eq!(
            resolution.fields,
            ["generationConfig.thinkingConfig.thinkingLevel"]
        );
        assert_eq!(resolution.facts, ReasoningFactsSource::Catalog);
        let written = match params.and_then(|params| params.provider_tag) {
            Some(ProviderTag::Gemini(tag)) => tag.thinking_level,
            other => panic!("{level:?}: expected the Gemini tag, got {other:?}"),
        };
        let expected = match level {
            EffortLevel::Low => GeminiThinkingLevel::Low,
            EffortLevel::Medium => GeminiThinkingLevel::Medium,
            _ => GeminiThinkingLevel::High,
        };
        assert_eq!(written, Some(expected), "{level:?}");
    }

    for level in [
        EffortLevel::None,
        EffortLevel::Minimal,
        EffortLevel::Xhigh,
        EffortLevel::Max,
    ] {
        let mut params = None;
        let refusal = resolve(level, &mut params).expect_err("a level the row does not state");
        assert!(params.is_none(), "{level:?}: a refusal writes nothing");
        assert_eq!(
            serde_json::to_value(&refusal).expect("a refusal serializes"),
            serde_json::json!({
                "requested": level.as_wire_str(),
                "provider": "gemini",
                "model": MODEL,
                "route": { "backend": "google_genai", "api": "generate_content" },
                "reason": "unsupported_level",
                "supported": ["low", "medium", "high"],
                "facts": "catalog",
            }),
            "{level:?}"
        );
    }
}

/// The provider-neutral `reasoning_effort` on Gemini 4 Hydrogen, on the
/// generateContent routes Google documents the model's levels for: the
/// Gemini API and Google Cloud (Vertex AI). Google's thinking guide lists
/// low, medium, high (the default) and xhigh for the model, and no minimal,
/// and the row states those four, so:
/// - `xhigh` resolves to `generationConfig.thinkingConfig.thinkingLevel`.
///   The Gemini provider tag has no such thinking level, so neither of its
///   level fields carries it and nothing the params serialize names it: the
///   level travels on the request's own copy only;
/// - low, medium and high are written as the Gemini thinking level, as
///   before;
/// - `none`, `minimal` and `max` are refused as `unsupported_level` with the
///   row's four levels and `catalog` as their source, and the request's
///   params are left as they were.
#[test]
// The closure returns the resolver's own result, whose refusal carries its
// cause and time; the resolver itself allows the same.
#[allow(clippy::result_large_err)]
fn gemini_4_hydrogen_reasoning_effort_resolves_low_to_xhigh_where_google_documents_it() {
    use meerkat_core::lifecycle::run_primitive::{
        GeminiResolvedThinkingLevel, GeminiThinkingLevel, ProviderParamsOverride, ProviderTag,
    };
    use meerkat_core::provider_matrix::GoogleBackendKind;
    use meerkat_core::{
        AccountLevelStatement, ModelApi, ReasoningBackend, ReasoningEffortDecidedBy,
        ReasoningFactsSource, ReasoningLevelFacts, ReasoningResolveInput, ReasoningResolveMode,
        ReasoningRouteObservation, direct_route_observation, resolve_reasoning_effort,
        supported_reasoning_levels,
    };

    const MODEL: &str = "gemini-4-hydrogen";
    let row = capabilities_for(Provider::Gemini, MODEL);
    assert!(row.is_some(), "{MODEL} must be in the catalog");
    let observation = |backend: GoogleBackendKind| ReasoningRouteObservation {
        backend: ReasoningBackend::Google(backend),
        api: ModelApi::GenerateContent,
        account: AccountLevelStatement::NotApplicable,
        operator_levels: None,
    };
    assert_eq!(
        direct_route_observation(Provider::Gemini),
        Some(observation(GoogleBackendKind::GoogleGenAi)),
        "the provider's direct route is the Gemini API"
    );

    for (backend, backend_name) in [
        (GoogleBackendKind::GoogleGenAi, "google_genai"),
        (GoogleBackendKind::VertexAi, "vertex_ai"),
    ] {
        let route = observation(backend);
        let resolve = |level: EffortLevel, params: &mut Option<ProviderParamsOverride>| {
            resolve_reasoning_effort(
                ReasoningResolveInput::new(
                    level,
                    Provider::Gemini,
                    MODEL,
                    Some(&route),
                    row,
                    ReasoningEffortDecidedBy::Request,
                ),
                params,
                ReasoningResolveMode::Strict,
            )
        };

        // The level this row is about, first.
        let mut params = None;
        let resolution = resolve(EffortLevel::Xhigh, &mut params).unwrap_or_else(|refusal| {
            panic!("{backend_name}: xhigh resolves where Google documents it: {refusal:?}")
        });
        assert_eq!(resolution.level, EffortLevel::Xhigh, "{backend_name}");
        assert_eq!(
            resolution.fields,
            ["generationConfig.thinkingConfig.thinkingLevel"],
            "{backend_name}"
        );
        assert_eq!(
            resolution.facts,
            ReasoningFactsSource::Catalog,
            "{backend_name}"
        );
        let params = params.expect("the resolved copy carries params");
        match params.provider_tag.as_ref() {
            Some(ProviderTag::Gemini(tag)) => {
                assert_eq!(
                    tag.resolved_thinking_level,
                    Some(GeminiResolvedThinkingLevel::Xhigh),
                    "{backend_name}: the request's own copy carries the level"
                );
                assert_eq!(
                    tag.thinking_level, None,
                    "{backend_name}: the Gemini thinking level has no xhigh"
                );
                assert!(tag.thinking.is_none(), "{backend_name}: {tag:?}");
            }
            other => panic!("{backend_name}: expected the Gemini tag, got {other:?}"),
        }
        assert_eq!(
            serde_json::to_value(&params).expect("params serialize"),
            serde_json::json!({ "provider_tag": { "provider": "gemini" } }),
            "{backend_name}: nothing that is stored or sent on a wire names the level"
        );

        assert_eq!(
            supported_reasoning_levels(Provider::Gemini, Some(&route), row),
            ReasoningLevelFacts::Stated {
                levels: vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                ],
                source: ReasoningFactsSource::Catalog,
            },
            "{backend_name}"
        );

        for level in [EffortLevel::Low, EffortLevel::Medium, EffortLevel::High] {
            let mut params = None;
            let resolution = resolve(level, &mut params).expect("a level the row states resolves");
            assert_eq!(resolution.level, level);
            assert_eq!(
                resolution.fields,
                ["generationConfig.thinkingConfig.thinkingLevel"]
            );
            assert_eq!(resolution.facts, ReasoningFactsSource::Catalog);
            let written = match params.and_then(|params| params.provider_tag) {
                Some(ProviderTag::Gemini(tag)) => tag.thinking_level,
                other => panic!("{backend_name} {level:?}: expected the Gemini tag, got {other:?}"),
            };
            let expected = match level {
                EffortLevel::Low => GeminiThinkingLevel::Low,
                EffortLevel::Medium => GeminiThinkingLevel::Medium,
                _ => GeminiThinkingLevel::High,
            };
            assert_eq!(written, Some(expected), "{backend_name} {level:?}");
        }

        for level in [EffortLevel::None, EffortLevel::Minimal, EffortLevel::Max] {
            let mut params = None;
            let refusal = resolve(level, &mut params).expect_err("a level the row does not state");
            assert!(
                params.is_none(),
                "{backend_name} {level:?}: a refusal writes nothing"
            );
            assert_eq!(
                serde_json::to_value(&refusal).expect("a refusal serializes"),
                serde_json::json!({
                    "requested": level.as_wire_str(),
                    "provider": "gemini",
                    "model": MODEL,
                    "route": { "backend": backend_name, "api": "generate_content" },
                    "reason": "unsupported_level",
                    "supported": ["low", "medium", "high", "xhigh"],
                    "facts": "catalog",
                }),
                "{backend_name} {level:?}"
            );
        }
    }
}

/// Where Google does not document the level, Gemini 4 Hydrogen keeps low,
/// medium and high: on the Code Assist backend, which reads the same catalog
/// row and has no public statement of the model's thinking levels, and on the
/// Copilot backend, whose Chat Completions route cannot express the level
/// even when the account's entry states it. `xhigh` is refused there as
/// `unsupported_level` and nothing is written; `high` still resolves.
#[test]
// The closure returns the resolver's own result, whose refusal carries its
// cause and time; the resolver itself allows the same.
#[allow(clippy::result_large_err)]
fn gemini_4_hydrogen_xhigh_is_refused_where_google_does_not_document_it() {
    use meerkat_core::lifecycle::run_primitive::{
        GeminiThinkingLevel, ProviderParamsOverride, ProviderTag,
    };
    use meerkat_core::provider_matrix::GoogleBackendKind;
    use meerkat_core::{
        AccountLevelStatement, ModelApi, ReasoningBackend, ReasoningEffortDecidedBy,
        ReasoningFactsSource, ReasoningLevelFacts, ReasoningResolveInput, ReasoningResolveMode,
        ReasoningRouteObservation, resolve_reasoning_effort, supported_reasoning_levels,
    };

    const MODEL: &str = "gemini-4-hydrogen";
    let row = capabilities_for(Provider::Gemini, MODEL);
    assert!(row.is_some(), "{MODEL} must be in the catalog");

    let code_assist = ReasoningRouteObservation {
        backend: ReasoningBackend::Google(GoogleBackendKind::GoogleCodeAssist),
        api: ModelApi::GenerateContent,
        account: AccountLevelStatement::NotApplicable,
        operator_levels: None,
    };
    let copilot = ReasoningRouteObservation {
        backend: ReasoningBackend::Google(GoogleBackendKind::Copilot),
        api: ModelApi::ChatCompletions,
        account: AccountLevelStatement::Stated(vec![
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
        ]),
        operator_levels: None,
    };

    for (route, backend_name, api_name, source, source_name) in [
        (
            &code_assist,
            "google_code_assist",
            "generate_content",
            ReasoningFactsSource::Catalog,
            "catalog",
        ),
        (
            &copilot,
            "copilot",
            "chat_completions",
            ReasoningFactsSource::Account,
            "account",
        ),
    ] {
        let resolve = |level: EffortLevel, params: &mut Option<ProviderParamsOverride>| {
            resolve_reasoning_effort(
                ReasoningResolveInput::new(
                    level,
                    Provider::Gemini,
                    MODEL,
                    Some(route),
                    row,
                    ReasoningEffortDecidedBy::Request,
                ),
                params,
                ReasoningResolveMode::Strict,
            )
        };

        assert_eq!(
            supported_reasoning_levels(Provider::Gemini, Some(route), row),
            ReasoningLevelFacts::Stated {
                levels: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                source,
            },
            "{backend_name}"
        );

        let mut params = None;
        let refusal = resolve(EffortLevel::Xhigh, &mut params)
            .expect_err("xhigh is refused where Google does not document it");
        assert!(params.is_none(), "{backend_name}: a refusal writes nothing");
        assert_eq!(
            serde_json::to_value(&refusal).expect("a refusal serializes"),
            serde_json::json!({
                "requested": "xhigh",
                "provider": "gemini",
                "model": MODEL,
                "route": { "backend": backend_name, "api": api_name },
                "reason": "unsupported_level",
                "supported": ["low", "medium", "high"],
                "facts": source_name,
            }),
            "{backend_name}"
        );

        let mut params = None;
        let resolution = resolve(EffortLevel::High, &mut params)
            .unwrap_or_else(|refusal| panic!("{backend_name}: high resolves: {refusal:?}"));
        assert_eq!(resolution.level, EffortLevel::High, "{backend_name}");
        assert_eq!(resolution.facts, source, "{backend_name}");
        let written = match params.and_then(|params| params.provider_tag) {
            Some(ProviderTag::Gemini(tag)) => tag.thinking_level,
            other => panic!("{backend_name}: expected the Gemini tag, got {other:?}"),
        };
        assert_eq!(written, Some(GeminiThinkingLevel::High), "{backend_name}");
    }
}

/// A turn's reasoning preference of `xhigh` on Gemini 4 Hydrogen follows the
/// same routes as the strict option. On the Gemini API and on Google Cloud
/// (Vertex AI) it is taken: it replaces the thinking level the request's copy
/// carries, as the tag's request-local level, and the copy's other fields
/// stay. On the Code Assist backend and on the Copilot Chat Completions route
/// it is not taken, and the copy is left as it was: a preference never fails
/// a request, so the refusal is only the reason it is not applied.
#[test]
// The closure returns the resolver's own result, whose refusal carries its
// cause and time; the resolver itself allows the same.
#[allow(clippy::result_large_err)]
fn gemini_4_hydrogen_takes_a_preference_of_xhigh_only_where_google_documents_it() {
    use meerkat_core::lifecycle::run_primitive::{
        GeminiProviderTag, GeminiResolvedThinkingLevel, GeminiThinkingLevel,
        ProviderParamsOverride, ProviderTag,
    };
    use meerkat_core::provider_matrix::GoogleBackendKind;
    use meerkat_core::{
        AccountLevelStatement, ModelApi, ReasoningBackend, ReasoningEffortDecidedBy,
        ReasoningEffortRefusalReason, ReasoningResolveInput, ReasoningResolveMode,
        ReasoningRouteObservation, resolve_reasoning_effort,
    };

    const MODEL: &str = "gemini-4-hydrogen";
    let row = capabilities_for(Provider::Gemini, MODEL);
    assert!(row.is_some(), "{MODEL} must be in the catalog");

    let generate_content = |backend: GoogleBackendKind| ReasoningRouteObservation {
        backend: ReasoningBackend::Google(backend),
        api: ModelApi::GenerateContent,
        account: AccountLevelStatement::NotApplicable,
        operator_levels: None,
    };
    let copilot = ReasoningRouteObservation {
        backend: ReasoningBackend::Google(GoogleBackendKind::Copilot),
        api: ModelApi::ChatCompletions,
        account: AccountLevelStatement::Stated(vec![
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
        ]),
        operator_levels: None,
    };
    let prefer = |route: &ReasoningRouteObservation,
                  params: &mut Option<ProviderParamsOverride>| {
        resolve_reasoning_effort(
            ReasoningResolveInput::new(
                EffortLevel::Xhigh,
                Provider::Gemini,
                MODEL,
                Some(route),
                row,
                ReasoningEffortDecidedBy::Preference,
            ),
            params,
            ReasoningResolveMode::Preference,
        )
    };
    let baseline = Some(ProviderParamsOverride {
        provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag {
            thinking_level: Some(GeminiThinkingLevel::High),
            top_k: Some(20),
            ..Default::default()
        })),
        ..Default::default()
    });

    for (backend, backend_name) in [
        (GoogleBackendKind::GoogleGenAi, "google_genai"),
        (GoogleBackendKind::VertexAi, "vertex_ai"),
    ] {
        let mut params = baseline.clone();
        let resolution =
            prefer(&generate_content(backend), &mut params).unwrap_or_else(|refusal| {
                panic!("{backend_name}: the preference is taken: {refusal:?}")
            });
        assert_eq!(resolution.level, EffortLevel::Xhigh, "{backend_name}");
        assert_eq!(
            resolution.decided_by,
            ReasoningEffortDecidedBy::Preference,
            "{backend_name}"
        );
        match params.and_then(|params| params.provider_tag) {
            Some(ProviderTag::Gemini(tag)) => assert_eq!(
                tag,
                GeminiProviderTag {
                    top_k: Some(20),
                    resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
                    ..Default::default()
                },
                "{backend_name}: the level replaces the copy's thinking level"
            ),
            other => panic!("{backend_name}: expected the Gemini tag, got {other:?}"),
        }
    }

    for (route, backend_name) in [
        (
            generate_content(GoogleBackendKind::GoogleCodeAssist),
            "google_code_assist",
        ),
        (copilot, "copilot"),
    ] {
        let mut params = baseline.clone();
        let refusal = prefer(&route, &mut params)
            .expect_err("the preference is not taken where Google does not document the level");
        assert_eq!(
            refusal.reason,
            ReasoningEffortRefusalReason::UnsupportedLevel,
            "{backend_name}"
        );
        assert_eq!(params, baseline, "{backend_name}: the copy is as it was");
    }
}

#[test]
fn claude_opus_5_capability_row_mirrors_the_claude_5_generation() {
    let caps = capabilities_for(Provider::Anthropic, "claude-opus-5")
        .expect("claude-opus-5 must be in the Anthropic catalog");
    assert_eq!(caps.provider, Provider::Anthropic);
    assert_eq!(caps.model_family, "claude-opus-5");
    assert_eq!(caps.context_window, Some(1_000_000));
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert!(
        caps.max_output_tokens_beta.is_none(),
        "Opus 5 is not listed for the output-300k batch beta"
    );
    assert_eq!(caps.thinking, ThinkingSupport::AnthropicAdaptiveOnly);
    assert!(
        !caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k,
        "Opus 5 rejects all sampling parameters"
    );
    assert!(
        !caps.supports_thinking_budget_legacy,
        "budget_tokens is fully removed on Opus 5"
    );
    assert!(caps.vision);
    assert!(caps.supports_compaction);
    assert!(caps.supports_structured_output);
    assert!(caps.supports_web_search);
    assert!(caps.effort_levels.contains(&EffortLevel::Xhigh));
    assert!(caps.effort_levels.contains(&EffortLevel::Max));
}

#[test]
fn typed_provider_mismatch_fails_closed() {
    assert!(capabilities_for(Provider::Anthropic, "gpt-5.4").is_none());
    assert!(capabilities_for(Provider::OpenAI, "gemini-3.5-flash").is_none());
    assert!(capabilities_for(Provider::Other, "gpt-5.4").is_none());
}

#[test]
fn display_provider_string_cannot_be_promoted_to_capability_owner() {
    let display_provider = Provider::parse_strict("Gemini").unwrap_or(Provider::Other);
    assert_eq!(display_provider, Provider::Other);
    assert!(
        capabilities_for(display_provider, "gemini-3.5-flash").is_none(),
        "display provider strings must fail closed at the typed capability boundary"
    );
}

// ---------------------------------------------------------------------------
// Profile tests (moved from crates/meerkat-core/src/model_profile/mod.rs)
// ---------------------------------------------------------------------------

#[test]
fn profile_for_all_catalog_models() {
    for entry in catalog() {
        let profile = profile_for(provider_from_catalog(entry.provider), entry.id);
        assert!(
            profile.is_some(),
            "catalog model '{}' (provider '{}') must have a profile",
            entry.id,
            entry.provider
        );
    }
}

#[test]
fn unknown_provider_returns_none() {
    assert!(profile_for(Provider::Other, "some-model").is_none());
}

#[test]
fn uncatalogued_model_returns_none_for_known_provider() {
    assert!(profile_for(Provider::OpenAI, "gpt-5.9-future").is_none());
    assert!(profile_for(Provider::Anthropic, "claude-opus-4-8-20260501-preview").is_none());
    assert!(profile_for(Provider::Gemini, "gemini-4-future").is_none());
}

#[test]
fn wrong_typed_provider_for_known_model_returns_none() {
    assert!(profile_for(Provider::Anthropic, "gpt-5.4").is_none());
    assert!(profile_for(Provider::OpenAI, "gemini-3.5-flash").is_none());
}

#[test]
fn unknown_provider_model_pairs_fail_closed_without_defaults() {
    assert!(profile_for(Provider::Other, "gpt-5.4").is_none());
    assert!(profile_for(Provider::Other, "uncatalogued-gpt-compatible").is_none());
    assert!(inline_video_support_for(Provider::Other, "gemini-3.5-flash").is_none());
}

#[test]
fn claude_profile_vision_and_image_tool_results_true() {
    let profile = profile_for(Provider::Anthropic, "claude-opus-4-8")
        .expect("claude-opus-4-8 must have a profile");
    assert!(profile.vision, "Anthropic models must support vision");
    assert!(
        profile.image_tool_results,
        "Anthropic models must support image tool results"
    );
    assert!(
        !profile.inline_video,
        "Anthropic models must NOT support inline video"
    );

    let profile = profile_for(Provider::Anthropic, "claude-sonnet-4-5")
        .expect("claude-sonnet-4-5 must have a profile");
    assert!(profile.vision);
    assert!(profile.image_tool_results);
}

#[test]
fn gpt_profile_vision_and_image_tool_results_true() {
    let profile = profile_for(Provider::OpenAI, "gpt-5.4").expect("gpt-5.4 must have a profile");
    assert!(profile.vision, "OpenAI models must support vision");
    assert!(
        profile.image_tool_results,
        "OpenAI Responses models must support image tool results"
    );
    assert!(
        !profile.inline_video,
        "OpenAI models must NOT support inline video"
    );

    let pro =
        profile_for(Provider::OpenAI, "gpt-5.5-pro").expect("gpt-5.5-pro must have a profile");
    assert!(pro.image_tool_results);
    let realtime = profile_for(Provider::OpenAI, "gpt-realtime-2")
        .expect("gpt-realtime-2 must have a profile");
    assert!(
        !realtime.image_tool_results,
        "OpenAI realtime uses a separate tool-result wire path"
    );
}

#[test]
fn gemini_profile_vision_and_image_tool_results_true() {
    let profile = profile_for(Provider::Gemini, "gemini-3.5-flash")
        .expect("gemini-3.5-flash must have a profile");
    assert!(profile.vision, "Gemini models must support vision");
    assert!(
        profile.image_tool_results,
        "Gemini models must support image tool results"
    );
    assert!(
        profile.inline_video,
        "Gemini models must support inline video"
    );
}

#[test]
fn all_gemini_profiles_preserve_inline_video_support() {
    for entry in catalog().iter().filter(|entry| entry.provider == "gemini") {
        assert!(
            profile_for(provider_from_catalog(entry.provider), entry.id)
                .as_ref()
                .is_some_and(|profile| profile.inline_video),
            "Gemini model '{}' must support inline video",
            entry.id
        );
    }
}

#[test]
fn inline_video_support_for_reads_capability_truth() {
    assert_eq!(
        inline_video_support_for(Provider::Gemini, "gemini-3.5-flash"),
        Some(true)
    );
    assert_eq!(
        inline_video_support_for(Provider::OpenAI, "gpt-5.4"),
        Some(false)
    );
    assert_eq!(
        inline_video_support_for(Provider::Gemini, "gemini-4-future"),
        None
    );
}

#[test]
fn params_schema_non_empty_for_all_profiles() {
    for entry in catalog() {
        let profile = profile_for(provider_from_catalog(entry.provider), entry.id);
        if let Some(p) = profile {
            assert!(
                p.params_schema.is_object(),
                "params_schema for '{}' must be a JSON object, got {:?}",
                entry.id,
                p.params_schema
            );
        }
    }
}

#[test]
fn call_timeout_secs_populated_for_known_models() {
    for entry in catalog() {
        let profile = profile_for(provider_from_catalog(entry.provider), entry.id);
        if let Some(p) = profile {
            assert!(
                p.call_timeout_secs.is_some(),
                "catalog model '{}' (provider '{}', family '{}') must have call_timeout_secs",
                entry.id,
                entry.provider,
                p.model_family
            );
        }
    }
}

/// A row declares its own stream-inactivity window only where the provider
/// documents responses that can stay silent for minutes, and then no longer
/// than the row's call timeout; every other row keeps the global window.
/// The profile carries the row's value.
#[test]
fn stream_inactivity_windows_follow_documented_long_silent_responses() {
    for caps in all_capabilities() {
        let expected = match (caps.provider, caps.id) {
            // Google: set client timeouts to at least 15 minutes (Argon);
            // stream read timeouts of 15 to 20 minutes (the Gemini 4 long
            // decode guidance, which names Carbon and Hydrogen too).
            (
                Provider::Gemini,
                "gemini-4-argon" | "gemini-4-carbon" | "gemini-4-hydrogen" | "gemini-4-neon",
            ) => Some(900),
            (Provider::Gemini, "gemini-helium") => Some(1_200),
            // OpenAI: requests may take several minutes; no streaming.
            (Provider::OpenAI, "gpt-5.5-pro") => Some(7200),
            _ => None,
        };
        assert_eq!(
            caps.stream_inactivity_timeout_secs, expected,
            "{}: stream_inactivity_timeout_secs",
            caps.id
        );
        if let Some(window) = caps.stream_inactivity_timeout_secs {
            assert!(
                caps.call_timeout_secs.is_some_and(|call| window <= call),
                "{}: the window must not outlast the call timeout",
                caps.id
            );
            assert!(
                window >= meerkat_core::MIN_MODEL_STREAM_INACTIVITY_TIMEOUT.as_secs(),
                "{}: the window must not be shorter than the per-model minimum",
                caps.id
            );
        }
        assert_eq!(
            profile_for(caps.provider, caps.id)
                .expect("catalog row projects to a profile")
                .stream_inactivity_timeout_secs,
            caps.stream_inactivity_timeout_secs,
            "{}",
            caps.id
        );
    }
}

#[test]
fn anthropic_opus_has_longer_timeout_than_haiku() {
    let opus = profile_for(Provider::Anthropic, "claude-opus-4-8").unwrap();
    let haiku = profile_for(Provider::Anthropic, "claude-haiku-4-5-20251001").unwrap();
    assert!(
        opus.call_timeout_secs.unwrap() > haiku.call_timeout_secs.unwrap(),
        "Opus should have a longer default timeout than Haiku"
    );
}

#[test]
fn openai_pro_has_longer_timeout_than_standard_gpt5() {
    let pro = profile_for(Provider::OpenAI, "gpt-5.5-pro").unwrap();
    let standard = profile_for(Provider::OpenAI, "gpt-5.5").unwrap();
    assert!(
        pro.call_timeout_secs.unwrap() > standard.call_timeout_secs.unwrap(),
        "gpt-5.5-pro ({}) should have a much longer timeout than gpt-5.5 ({})",
        pro.call_timeout_secs.unwrap(),
        standard.call_timeout_secs.unwrap(),
    );
}

#[test]
fn gemini_flash_has_shorter_timeout_than_pro() {
    let flash = profile_for(Provider::Gemini, "gemini-3.1-flash-lite-preview").unwrap();
    let pro = profile_for(Provider::Gemini, "gemini-3.1-pro-preview").unwrap();
    assert!(
        flash.call_timeout_secs.unwrap() < pro.call_timeout_secs.unwrap(),
        "gemini flash ({}) should have shorter timeout than gemini pro ({})",
        flash.call_timeout_secs.unwrap(),
        pro.call_timeout_secs.unwrap(),
    );
}

/// Gate (row #92): `image_generation` is a model-owned catalog fact, not a
/// per-provider derivation. A Gemini text model's provider (Gemini) HAS an
/// image-generation default model, yet the text row itself declares
/// `image_generation = false` and the projected profile must report false —
/// proving the fact comes from the model row, not a provider lookup.
#[test]
fn image_generation_is_model_owned_not_provider_derived() {
    assert!(
        default_image_generation_model(Provider::Gemini).is_some(),
        "Gemini provider must have an image-generation default model"
    );
    let gemini_text = profile_for(Provider::Gemini, "gemini-3.5-flash")
        .expect("gemini-3.5-flash must have a profile");
    assert!(
        !gemini_text.image_generation,
        "Gemini text model must report image_generation=false despite the \
         provider having an image-gen default"
    );

    // OpenAI text rows route through the hosted image tool: model-owned true.
    let gpt = profile_for(Provider::OpenAI, "gpt-5.4").expect("gpt-5.4 must have a profile");
    assert!(gpt.image_generation);

    // Anthropic has no image-gen route: model-owned false.
    let claude = profile_for(Provider::Anthropic, "claude-opus-4-8")
        .expect("claude-opus-4-8 must have a profile");
    assert!(!claude.image_generation);
}

/// The fallback `web_search` executor runs on its provider's catalog default
/// model and fails closed when that row lacks web search, so every provider
/// default must keep it.
#[test]
fn every_provider_default_model_supports_web_search() {
    for &provider in catalog_providers() {
        let model = default_model(provider)
            .unwrap_or_else(|| panic!("{provider:?} must have a default model"));
        let profile = profile_for(provider, model)
            .unwrap_or_else(|| panic!("{provider:?} default '{model}' must have a profile"));
        assert!(
            profile.supports_web_search,
            "{provider:?} default '{model}' must support web search"
        );
    }
}

#[test]
fn web_search_supported_across_default_models() {
    for (provider, model) in [
        (Provider::Anthropic, "claude-opus-4-8"),
        (Provider::OpenAI, "gpt-5.4"),
        (Provider::Gemini, "gemini-3.5-flash"),
    ] {
        let profile = profile_for(provider, model).unwrap();
        assert!(
            profile.supports_web_search,
            "{model} must support web search"
        );
    }
}

// ---------------------------------------------------------------------------
// Schema tests over real rows (moved from
// crates/meerkat-core/src/model_profile/schema_builder.rs)
// ---------------------------------------------------------------------------

mod schema {
    use super::*;
    use meerkat_core::model_profile::schema_builder::build_params_schema;
    use serde_json::Value;

    fn property_keys(schema: &Value) -> std::collections::BTreeSet<String> {
        schema
            .get("properties")
            .and_then(|p| p.as_object())
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn enum_values_for(schema: &Value, prop: &str) -> Option<std::collections::BTreeSet<String>> {
        let val = schema
            .get("properties")
            .and_then(|p| p.get(prop))
            .and_then(|v| v.get("enum"))
            .and_then(|e| e.as_array())?;
        Some(
            val.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect(),
        )
    }

    #[test]
    fn builder_emits_properties_for_every_catalog_model() {
        for caps in all_capabilities() {
            let schema = build_params_schema(caps);
            assert!(
                schema.is_object(),
                "schema for {} must be a JSON object",
                caps.id
            );
            assert_eq!(
                schema.get("type").and_then(|t| t.as_str()),
                Some("object"),
                "schema for {} must be type=object",
                caps.id
            );
            assert!(
                schema.get("properties").is_some(),
                "schema for {} must have a properties map",
                caps.id
            );
        }
    }

    /// The profile's advertised params schema is exactly the builder output
    /// for the model's capability row.
    #[test]
    fn profile_params_schema_matches_builder_output() {
        for caps in all_capabilities() {
            let built = build_params_schema(caps);
            let profile_schema = profile_for(caps.provider, caps.id)
                .unwrap_or_else(|| panic!("no profile for {}", caps.id))
                .params_schema;
            assert_eq!(built, profile_schema, "schema mismatch for {}", caps.id);
        }
    }

    /// Gate (row #30): the advertised effort/reasoning_effort enum values are
    /// projected from the typed `EffortLevel` vocabulary, never from string
    /// literals. Every emitted value must round-trip back to a typed level.
    #[test]
    fn effort_enum_values_derive_from_typed_effort_levels() {
        let typed_wire = |s: &str| -> bool {
            [
                EffortLevel::None,
                EffortLevel::Minimal,
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High,
                EffortLevel::Xhigh,
                EffortLevel::Max,
            ]
            .iter()
            .any(|level| level.as_wire_str() == s)
        };

        for caps in all_capabilities() {
            let schema = build_params_schema(caps);
            let declared: std::collections::BTreeSet<String> = caps
                .effort_levels
                .iter()
                .map(|level| level.as_wire_str().to_string())
                .collect();

            for prop in ["effort", "reasoning_effort"] {
                if let Some(values) = enum_values_for(&schema, prop) {
                    for v in &values {
                        assert!(
                            typed_wire(v),
                            "{}.{} emitted '{}' which is not a typed EffortLevel wire value",
                            caps.id,
                            prop,
                            v
                        );
                    }
                    assert_eq!(
                        values, declared,
                        "{}.{} enum must equal the catalog's typed effort_levels",
                        caps.id, prop
                    );
                }
            }
        }
    }

    #[test]
    fn opus_48_effort_includes_xhigh() {
        let caps = capabilities_for(Provider::Anthropic, "claude-opus-4-8").expect("opus 4.8 row");
        let schema = build_params_schema(caps);
        let values = enum_values_for(&schema, "effort").expect("effort enum");
        assert!(values.contains("xhigh"), "opus 4.8 must advertise xhigh");
        assert!(values.contains("low"));
        assert!(values.contains("max"));
    }

    #[test]
    fn gpt_56_family_advertises_api_max_effort_not_codex_ultra_mode() {
        for id in ["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna", "gpt-5.6"] {
            let caps = capabilities_for(Provider::OpenAI, id)
                .unwrap_or_else(|| panic!("{id} capability row"));
            let schema = build_params_schema(caps);
            let values = enum_values_for(&schema, "reasoning_effort")
                .unwrap_or_else(|| panic!("{id} reasoning_effort enum"));

            assert_eq!(
                values,
                ["none", "low", "medium", "high", "xhigh", "max"]
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
                "{id} must advertise the model API effort ladder"
            );
            assert!(
                !values.contains("ultra"),
                "Codex ultra is multi-agent orchestration, not reasoning.effort"
            );

            let expected = |values: &[&str]| {
                values
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect::<std::collections::BTreeSet<_>>()
            };
            assert_eq!(
                enum_values_for(&schema, "reasoning_mode").expect("reasoning_mode enum"),
                expected(&["standard", "pro"])
            );
            assert_eq!(
                enum_values_for(&schema, "reasoning_context").expect("reasoning_context enum"),
                expected(&["auto", "current_turn", "all_turns"])
            );
            assert_eq!(
                enum_values_for(&schema, "text_verbosity").expect("text_verbosity enum"),
                expected(&["low", "medium", "high"])
            );

            let cache = schema
                .get("properties")
                .and_then(|properties| properties.get("prompt_cache_options"))
                .unwrap_or_else(|| panic!("{id} prompt_cache_options schema"));
            let cache_enum = |name: &str| {
                cache
                    .get("properties")
                    .and_then(|properties| properties.get(name))
                    .and_then(|property| property.get("enum"))
                    .and_then(Value::as_array)
                    .unwrap_or_else(|| panic!("{id} prompt_cache_options.{name} enum"))
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<std::collections::BTreeSet<_>>()
            };
            assert_eq!(cache_enum("mode"), expected(&["implicit", "explicit"]));
            assert_eq!(cache_enum("ttl"), expected(&["30m", "12h"]));
            assert!(cache.get("minProperties").is_none());

            let keys = property_keys(&schema);
            assert!(keys.contains("prompt_cache_enabled"));
            assert!(keys.contains("prompt_cache_key"));
            assert_eq!(
                schema["properties"]["prompt_cache_enabled"]["type"],
                "boolean"
            );
            assert_eq!(schema["properties"]["prompt_cache_key"]["type"], "string");
            for unsupported in ["seed", "frequency_penalty", "presence_penalty"] {
                assert!(
                    !keys.contains(unsupported),
                    "{id} Responses metadata must not advertise {unsupported}"
                );
            }
        }
    }

    /// OpenAI's prompt-caching guide ("Summary of model differences"):
    /// GPT-5.6 and later set the cache lifetime with
    /// `prompt_cache_options.ttl`, `30m` (the default) or `12h`; GPT-5.5,
    /// GPT-5.5 Pro and earlier models use `prompt_cache_retention` and have
    /// no TTL control. Every OpenAI row is named here, so a new row has to
    /// take a side.
    #[test]
    fn openai_prompt_cache_ttls_follow_the_gpt_56_and_later_split() {
        use meerkat_core::model_profile::capabilities::OpenAiPromptCacheTtl;
        let gpt_56_and_later = [
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6.1-sol",
            "gpt-6.1-terra",
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6.3-astra",
            "gpt-6-luna",
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-5.6-luna",
            "gpt-5.6",
        ];
        let without_ttl_control = [
            "gpt-5.5",
            "gpt-5.5-pro",
            "gpt-5.4",
            "gpt-5.4-mini",
            "gpt-5.3-codex",
            "gpt-live-1-codex",
            "gpt-live-1.2",
            "gpt-live-1.1",
            "gpt-live-1",
            "gpt-realtime-2",
        ];
        let mut seen = std::collections::BTreeSet::new();
        for caps in all_capabilities().filter(|caps| caps.provider == Provider::OpenAI) {
            seen.insert(caps.id);
            let ttls = caps
                .openai_responses_params
                .map(|params| params.prompt_cache_ttls)
                .unwrap_or_default();
            let schema = build_params_schema(caps);
            let advertised = schema
                .pointer("/properties/prompt_cache_options/properties/ttl/enum")
                .cloned();
            if gpt_56_and_later.contains(&caps.id) {
                assert_eq!(
                    ttls,
                    [
                        OpenAiPromptCacheTtl::ThirtyMinutes,
                        OpenAiPromptCacheTtl::TwelveHours
                    ],
                    "{}",
                    caps.id
                );
                assert_eq!(
                    advertised,
                    Some(serde_json::json!(["30m", "12h"])),
                    "{}",
                    caps.id
                );
            } else {
                assert!(
                    without_ttl_control.contains(&caps.id),
                    "OpenAI row {} is in neither list",
                    caps.id
                );
                assert!(ttls.is_empty(), "{} must accept no TTL", caps.id);
                assert_eq!(advertised, None, "{} must advertise no TTL", caps.id);
            }
        }
        for id in gpt_56_and_later.iter().chain(&without_ttl_control) {
            assert!(seen.contains(id), "{id} is not an OpenAI catalog row");
        }
    }

    #[test]
    fn fable_5_schema_is_adaptive_only_with_full_effort_ladder() {
        let caps = capabilities_for(Provider::Anthropic, "claude-fable-5").expect("fable 5 row");
        let schema = build_params_schema(caps);

        let keys = property_keys(&schema);
        assert!(
            !keys.contains("thinking_budget"),
            "fable 5 must not advertise the legacy thinking budget"
        );

        let values = enum_values_for(&schema, "effort").expect("effort enum");
        assert!(values.contains("xhigh"), "fable 5 must advertise xhigh");
        assert!(values.contains("max"), "fable 5 must advertise max");

        // The thinking schema admits only {"type": "adaptive"} — Fable 5
        // rejects both enabled and explicit disabled modes.
        let thinking_type = schema
            .get("properties")
            .and_then(|p| p.get("thinking"))
            .and_then(|t| t.get("properties"))
            .and_then(|p| p.get("type"))
            .and_then(|t| t.get("enum"))
            .expect("fable 5 thinking type enum");
        assert_eq!(thinking_type, &serde_json::json!(["adaptive"]));
    }

    #[test]
    fn fable_5_2_opus_5_6_and_sonnet_5_6_schemas_allow_only_adaptive_with_all_efforts() {
        for id in ["claude-fable-5-2", "claude-opus-5-6", "claude-sonnet-5-6"] {
            let caps =
                capabilities_for(Provider::Anthropic, id).unwrap_or_else(|| panic!("{id} row"));
            let schema = build_params_schema(caps);
            let keys = property_keys(&schema);
            for absent in ["thinking_budget", "top_k"] {
                assert!(!keys.contains(absent), "{id} must not advertise {absent}");
            }
            for present in ["thinking", "effort", "inference_geo", "compaction"] {
                assert!(keys.contains(present), "{id} must advertise {present}");
            }
            let efforts = enum_values_for(&schema, "effort").expect("effort enum");
            assert_eq!(
                efforts,
                ["low", "medium", "high", "xhigh", "max"]
                    .into_iter()
                    .map(str::to_string)
                    .collect::<std::collections::BTreeSet<String>>(),
                "{id}"
            );
            assert_eq!(
                schema["properties"]["thinking"]["properties"]["type"]["enum"],
                serde_json::json!(["adaptive"]),
                "{id}"
            );
        }
    }

    #[test]
    fn anthropic_thinking_schemas_list_disabled_only_where_the_row_accepts_it() {
        for caps in all_capabilities().filter(|caps| caps.provider == Provider::Anthropic) {
            let schema = build_params_schema(caps);
            let thinking = schema["properties"]["thinking"].to_string();
            assert_eq!(
                thinking.contains("\"disabled\""),
                caps.anthropic_disabled_thinking != AnthropicDisabledThinking::Refused,
                "{}: {thinking}",
                caps.id
            );
        }
    }

    #[test]
    fn sonnet_45_has_no_effort_property() {
        let caps =
            capabilities_for(Provider::Anthropic, "claude-sonnet-4-5").expect("sonnet 4.5 row");
        let schema = build_params_schema(caps);
        assert!(
            !property_keys(&schema).contains("effort"),
            "sonnet 4.5 must not advertise effort"
        );
    }

    #[test]
    fn gemini_3_schema_exposes_thinking_level() {
        let caps =
            capabilities_for(Provider::Gemini, "gemini-3.5-flash").expect("gemini 3 flash row");
        let schema = build_params_schema(caps);
        assert!(
            property_keys(&schema).contains("thinking_level"),
            "gemini 3 must advertise thinking_level"
        );

        let values = enum_values_for(&schema, "thinking_level").expect("thinking_level enum");
        let expected: std::collections::BTreeSet<String> = ["high", "low", "medium", "minimal"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(values, expected);
    }

    /// Live probe 2026-10-14: `thinkingConfig.thinkingLevel: "minimal"`
    /// answers 400 "Thinking level MINIMAL is not supported for this model"
    /// on these models and 200 on every other Gemini row, so only the others
    /// may advertise `minimal`. Gemini 4 Carbon (GA 2026-11-10) is listed
    /// from the thinking guide, which gives it low, medium and high. Gemini 4
    /// Hydrogen (GA 2026-11-12) is listed from the thinking guide too, which
    /// gives it low, medium, high and xhigh and no `minimal`. Its row records
    /// `xhigh`, the one level of a Gemini row that the Gemini provider tag
    /// has no value for: the parameter schema of the tag's `thinking_level`
    /// stays at low, medium and high, and the level is asked for with
    /// `reasoning_effort`. Helium adds `minimal` to those four levels on
    /// the native API and likewise takes `xhigh` via `reasoning_effort`.
    #[test]
    fn gemini_rows_advertise_only_the_thinking_levels_the_model_accepts() {
        const REFUSES_MINIMAL: &[&str] = &[
            "gemini-4-carbon",
            "gemini-4-argon",
            "gemini-4-hydrogen",
            "gemini-4-neon",
            "gemini-3.8-flash",
            "gemini-3.7-flash",
            "gemini-3.1-pro-preview",
        ];
        let gemini_rows: Vec<_> = all_capabilities()
            .filter(|caps| caps.provider == Provider::Gemini)
            .collect();
        assert!(!gemini_rows.is_empty());
        for caps in gemini_rows {
            // The levels a row records beyond the tag's own four values.
            let beyond_the_tag: &[EffortLevel] =
                if matches!(caps.id, "gemini-4-hydrogen" | "gemini-helium") {
                    &[EffortLevel::Xhigh]
                } else {
                    &[]
                };
            assert_eq!(
                caps.effort_levels
                    .iter()
                    .copied()
                    .filter(|level| !matches!(
                        level,
                        EffortLevel::Minimal
                            | EffortLevel::Low
                            | EffortLevel::Medium
                            | EffortLevel::High
                    ))
                    .collect::<Vec<_>>(),
                beyond_the_tag,
                "{} records Gemini thinking levels, and xhigh only on Hydrogen and Helium",
                caps.id
            );
            let expected = if REFUSES_MINIMAL.contains(&caps.id) {
                serde_json::json!(["low", "medium", "high"])
            } else {
                serde_json::json!(["minimal", "low", "medium", "high"])
            };
            let schema = build_params_schema(caps);
            assert_eq!(
                schema["properties"]["thinking_level"]["enum"], expected,
                "{} thinking_level",
                caps.id
            );
            assert_eq!(
                schema["properties"]["thinking"]["properties"]["thinking_level"]["enum"], expected,
                "{} thinking.thinking_level",
                caps.id
            );
        }
    }

    #[test]
    fn gemini_schema_has_no_include_thoughts() {
        for caps in all_capabilities().filter(|c| c.provider == Provider::Gemini) {
            let schema = build_params_schema(caps);
            assert!(
                !property_keys(&schema).contains("include_thoughts"),
                "gemini {} must not advertise include_thoughts (client ignores it)",
                caps.id,
            );
            let thinking = schema.get("properties").and_then(|p| p.get("thinking"));
            if let Some(inner_props) = thinking.and_then(|t| t.get("properties")) {
                let obj = inner_props.as_object().expect("inner properties");
                assert!(
                    !obj.contains_key("include_thoughts"),
                    "gemini {} must not advertise thinking.include_thoughts",
                    caps.id,
                );
            }
        }
    }
}

#[test]
fn gpt_6_1_sol_uses_the_astra_effort_ladder() {
    let caps = capabilities_for(Provider::OpenAI, "gpt-6.1-sol").expect("gpt-6.1-sol capabilities");
    assert_eq!(
        caps.effort_levels,
        &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max,
        ]
    );
    assert_eq!(caps.max_input_tokens, Some(922_000));
    assert!(caps.openai_responses_params.is_some());
}

/// GPT-6.1 Terra documents `none` through `max` (default `medium`), the Sol
/// and Luna ladder rather than Astra's, plus text/image input and text
/// output only. Source: https://developers.openai.com/api/docs/models/gpt-6.1-terra
#[test]
fn gpt_6_1_terra_uses_the_sol_luna_effort_ladder() {
    let caps =
        capabilities_for(Provider::OpenAI, "gpt-6.1-terra").expect("gpt-6.1-terra capabilities");
    assert_eq!(
        caps.effort_levels,
        &[
            EffortLevel::None,
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max,
        ]
    );
    assert_eq!(caps.model_family, "gpt-6");
    assert_eq!(caps.max_input_tokens, Some(922_000));
    assert!(caps.vision && caps.image_tool_results);
    assert!(!caps.inline_video && !caps.realtime && !caps.image_generation);
    assert!(caps.supports_web_search && caps.supports_structured_output);
    assert!(caps.openai_responses_params.is_some());
}

/// GPT-6.2 Astra and GPT-6.2 Sol: OpenAI documents that the API rejects
/// requests that set reasoning effort to `none` and lists no other level.
/// Live calls to the Responses API on 17 Nov 2026 accepted `low`, `medium`,
/// `high`, `xhigh` and `max` and refused `none` and `minimal` on both, so the
/// rows list exactly `low` through `max`. Text/image input, text output; the
/// model pages list the Realtime endpoint as not supported. Adding them
/// moves no default.
/// Sources:
///   - https://developers.openai.com/api/docs/models/gpt-6.2-astra
///   - https://developers.openai.com/api/docs/models/gpt-6.2-sol
///   - https://developers.openai.com/api/docs/guides/reasoning
#[test]
fn gpt_6_2_astra_and_sol_never_offer_effort_none() {
    for id in ["gpt-6.2-astra", "gpt-6.2-sol"] {
        let caps =
            capabilities_for(Provider::OpenAI, id).unwrap_or_else(|| panic!("{id} capabilities"));
        assert_eq!(
            caps.effort_levels,
            &[
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High,
                EffortLevel::Xhigh,
                EffortLevel::Max,
            ],
            "{id}"
        );
        assert!(
            !caps.effort_levels.contains(&EffortLevel::None)
                && !caps.effort_levels.contains(&EffortLevel::Minimal),
            "{id} must not offer `none` or `minimal`"
        );
        assert!(caps.supports_reasoning, "{id}");
        assert_eq!(caps.tier, ModelTier::Supported, "{id}");
        assert_eq!(caps.model_family, "gpt-6", "{id}");
        assert_eq!(caps.context_window, Some(1_050_000), "{id}");
        assert_eq!(caps.max_input_tokens, Some(922_000), "{id}");
        assert_eq!(caps.max_output_tokens, Some(128_000), "{id}");
        assert!(caps.vision && caps.image_tool_results, "{id}");
        assert!(
            !caps.inline_video && !caps.realtime && !caps.image_generation,
            "{id}"
        );
        assert!(
            caps.supports_web_search && caps.supports_structured_output,
            "{id}"
        );
        assert!(caps.openai_responses_params.is_some(), "{id}");
    }
    assert_eq!(default_model(Provider::OpenAI), Some("gpt-6.3-astra"));
    assert_eq!(global_default_model(), "gpt-6.3-astra");
}

/// GPT-6.3 Astra. OpenAI's model page gives it the limits of GPT-6.2 Astra
/// (1,050,000 context window, 922,000 max input tokens, 128,000 max output
/// tokens), text output, the Responses endpoint and no Realtime endpoint, and
/// the fixed reasoning efforts `low`, `medium`, `high`, `xhigh` and `max`.
/// The row is therefore the GPT-6.2 Astra row under its own id and display
/// name, in the recommended tier. The page also lists audio input, which the
/// catalog has no member for and the row does not offer.
/// Sources:
///   - https://developers.openai.com/api/docs/models/gpt-6.3-astra
///   - https://developers.openai.com/api/docs/guides/latest-model
///   - https://developers.openai.com/api/docs/guides/reasoning
#[test]
fn gpt_6_3_astra_row_is_the_gpt_6_2_astra_row_under_its_own_id_and_tier() {
    use meerkat_core::model_profile::capabilities::ModelCapabilities;

    let caps =
        capabilities_for(Provider::OpenAI, "gpt-6.3-astra").expect("GPT-6.3 Astra capabilities");
    let previous =
        capabilities_for(Provider::OpenAI, "gpt-6.2-astra").expect("GPT-6.2 Astra capabilities");
    let expected = ModelCapabilities {
        id: "gpt-6.3-astra",
        display_name: "GPT-6.3 Astra",
        tier: ModelTier::Recommended,
        ..*previous
    };
    // Every member of the row, compared whole.
    assert_eq!(format!("{caps:#?}"), format!("{expected:#?}"));

    // The members a request is shaped by, stated outright.
    assert_eq!(caps.model_family, "gpt-6");
    assert_eq!(caps.context_window, Some(1_050_000));
    assert_eq!(caps.max_input_tokens, Some(922_000));
    assert_eq!(caps.max_output_tokens, Some(128_000));
    assert_eq!(
        caps.effort_levels,
        &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max,
        ]
    );
    assert!(caps.supports_reasoning && caps.supports_forced_tool_choice);
    assert!(caps.vision && caps.image_tool_results);
    assert!(!caps.inline_video && !caps.realtime && !caps.image_generation);
    assert!(caps.supports_web_search && caps.supports_structured_output);
    assert!(!caps.supports_temperature && !caps.supports_top_p && !caps.supports_top_k);
    assert_eq!(caps.call_timeout_secs, Some(600));
}

/// What the catalog, the model profile and the registry project from the
/// GPT-6.3 Astra row: a recommended OpenAI entry with the separate input
/// ceiling, a parameter schema with the five efforts and none of the
/// GPT-5.6-only reasoning controls or sampling parameters, and the row's
/// limits on the registry witness.
#[test]
fn gpt_6_3_astra_is_cataloged_as_recommended_with_the_astra_projection() {
    let entry =
        entry_for(Provider::OpenAI, "gpt-6.3-astra").expect("gpt-6.3-astra must be in the catalog");
    assert_eq!(entry.provider, "openai");
    assert_eq!(entry.display_name, "GPT-6.3 Astra");
    assert_eq!(entry.tier, ModelTier::Recommended);
    assert_eq!(entry.context_window, Some(1_050_000));
    assert_eq!(entry.max_input_tokens, Some(922_000));
    assert_eq!(entry.max_output_tokens, Some(128_000));
    assert!(allowed_models(Provider::OpenAI).any(|id| id == "gpt-6.3-astra"));
    assert_eq!(infer_provider("gpt-6.3-astra"), Some(Provider::OpenAI));

    let profile = profile_for(Provider::OpenAI, "gpt-6.3-astra").expect("GPT-6.3 Astra profile");
    assert_eq!(profile.params_schema["additionalProperties"], false);
    assert_eq!(
        profile.params_schema["properties"]["reasoning_effort"]["enum"],
        serde_json::json!(["low", "medium", "high", "xhigh", "max"])
    );
    for unsupported in [
        "temperature",
        "top_p",
        "logprobs",
        "reasoning_mode",
        "reasoning_context",
    ] {
        assert!(
            profile.params_schema["properties"]
                .get(unsupported)
                .is_none(),
            "{unsupported}"
        );
    }
    assert_eq!(
        profile.params_schema,
        profile_for(Provider::OpenAI, "gpt-6.2-astra")
            .expect("GPT-6.2 Astra profile")
            .params_schema,
        "the parameter schema is the GPT-6.2 Astra schema"
    );

    let registry = meerkat_core::Config::default()
        .model_registry(canonical())
        .expect("registry");
    let witness = registry
        .profile_witness_for_provider(Provider::OpenAI, "gpt-6.3-astra")
        .expect("GPT-6.3 Astra witness");
    assert_eq!(witness.context_window(), Some(1_050_000));
    assert_eq!(witness.max_input_tokens(), Some(922_000));
    assert_eq!(witness.max_output_tokens(), Some(128_000));
    for other in [Provider::SelfHosted, Provider::Other] {
        assert!(
            registry
                .profile_witness_for_provider(other, "gpt-6.3-astra")
                .is_none()
        );
    }
}

/// A configuration that defined `gpt-6.3-astra` itself, to run the model
/// before the catalog had the row, no longer builds a registry: model ids
/// are unique across the catalog, `[models.<id>]` entries and self-hosted
/// models, and the refusal names the id.
#[test]
fn a_configuration_that_defines_gpt_6_3_astra_itself_is_refused() {
    let mut config = meerkat_core::Config::default();
    config.models.custom.insert(
        "gpt-6.3-astra".to_string(),
        meerkat_core::config::CustomModelConfig {
            provider: Provider::OpenAI,
            display_name: None,
            context_window: Some(1_050_000),
            max_input_tokens: None,
            max_output_tokens: None,
            vision: None,
            web_search: None,
            call_timeout_secs: None,
        },
    );
    let refusal = match config.model_registry(canonical()) {
        Ok(_) => panic!("a second definition of a catalog id must be refused"),
        Err(error) => error.to_string(),
    };
    assert!(
        refusal.contains(
            "model id 'gpt-6.3-astra' must be unique across built-in, custom, and self-hosted entries"
        ),
        "{refusal}"
    );
}
