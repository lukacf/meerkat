//! Per-attempt lowering of a turn's reasoning-effort preference onto one
//! provider request's own copy of its params (see
//! [`crate::lifecycle::run_primitive::RequestReasoningPreference`]).
//!
//! A thin wrapper over the resolver of the provider-neutral
//! `reasoning_effort` option ([`crate::reasoning_effort`]) in its preference
//! mode, against the route the serving client observes (the provider's
//! direct route for a client that reports none) and the selected model's
//! catalog row. Pure and bounded: it either writes the provider's existing
//! typed effort field or leaves the baseline byte-identical. It never fails
//! a request.

use crate::Provider;
use crate::lifecycle::run_primitive::{
    GeminiThinkingLevel, ProviderParamsOverride, ProviderTag, ReasoningLoweringBaseline,
    ReasoningLoweringOutcome, ReasoningNotAppliedReason,
};
use crate::model_profile::capabilities::{EffortLevel, ModelCapabilities};
use crate::reasoning_effort::{
    AccountLevelStatement, ModelApi, ReasoningEffortDecidedBy, ReasoningEffortRefusalReason,
    ReasoningFactsSource, ReasoningResolveInput, ReasoningResolveMode, ReasoningRouteObservation,
    direct_route_observation, explicit_provider_effort, resolve_reasoning_effort,
};

// Named by the rows below through `super::*`.
#[cfg(test)]
use crate::lifecycle::run_primitive::{
    AnthropicEffort, AnthropicThinkingConfig, ReasoningEffort, ReasoningMode,
};

/// What the client that serves a request observes about its route, and the
/// provider tag it applies to a request that carries none: what a
/// preference is judged by when the client reports its route.
pub(crate) struct PreferenceRoute {
    pub(crate) observation: ReasoningRouteObservation,
    pub(crate) default_tag: Option<ProviderTag>,
}

/// Lower `level` onto `params`, the request copy for `provider`, against the
/// selected model's catalog row (`None` for a model without one), on the
/// provider's direct route.
#[cfg(test)]
pub(crate) fn lower_reasoning_preference(
    capabilities: Option<&ModelCapabilities>,
    provider: Provider,
    level: EffortLevel,
    params: &mut Option<ProviderParamsOverride>,
) -> (ReasoningLoweringBaseline, ReasoningLoweringOutcome) {
    lower_reasoning_preference_on_route(capabilities, provider, None, None, level, params)
}

/// Lower `level` onto `params`, the request copy for `model` of `provider`,
/// on `route`, the route the serving client observes: its levels come from
/// the source that route names (the catalog row, the account's statement,
/// the operator's declaration). `None` judges the level on the provider's
/// direct route against the catalog row, as for a client that reports no
/// route.
///
/// A copy that carries the session's provider-neutral `reasoning_effort`
/// level is not written: where the route takes `level`, it replaces the
/// neutral level on the copy, and the request preparation resolves it for
/// the route the request is sent on.
pub(crate) fn lower_reasoning_preference_on_route(
    capabilities: Option<&ModelCapabilities>,
    provider: Provider,
    model: Option<&str>,
    route: Option<&PreferenceRoute>,
    level: EffortLevel,
    params: &mut Option<ProviderParamsOverride>,
) -> (ReasoningLoweringBaseline, ReasoningLoweringOutcome) {
    let baseline = baseline_effort(params.as_ref());
    let session_level = params.as_ref().and_then(|params| params.reasoning_effort);
    let applied = if session_level.is_some() {
        // Judged on a scratch copy without the neutral level, as the client
        // would send it: the session's level is the baseline the preference
        // may replace.
        let mut scratch = params.clone();
        if let Some(scratch) = scratch.as_mut() {
            scratch.reasoning_effort = None;
        }
        crate::agent::request_reasoning_effort::with_client_default_tag(
            &mut scratch,
            route.and_then(|route| route.default_tag.as_ref()),
        );
        apply(capabilities, provider, model, route, level, &mut scratch).map(|()| {
            if let Some(params) = params.as_mut() {
                params.reasoning_effort = Some(level);
            }
        })
    } else {
        apply(capabilities, provider, model, route, level, params)
    };
    let outcome = match applied {
        Ok(()) => ReasoningLoweringOutcome::Applied(level),
        Err(reason) => ReasoningLoweringOutcome::NotApplied(reason),
    };
    (baseline, outcome)
}

/// Whether `level` travels, for `provider`, in a request-local field that
/// only a client on a route it observes itself is known to send: a Gemini
/// level the provider tag's thinking level has no value for (`xhigh`), which
/// is written as the tag's request-local level.
fn needs_observed_route(provider: Provider, level: EffortLevel) -> bool {
    provider == Provider::Gemini && GeminiThinkingLevel::from_effort_level(level).is_none()
}

fn apply(
    capabilities: Option<&ModelCapabilities>,
    provider: Provider,
    model: Option<&str>,
    route: Option<&PreferenceRoute>,
    level: EffortLevel,
    params: &mut Option<ProviderParamsOverride>,
) -> Result<(), ReasoningNotAppliedReason> {
    let row = capabilities.filter(|caps| caps.provider == provider);
    // The route the level is judged on: the one the serving client
    // observes, else the direct route of the model's provider.
    let direct = match route {
        Some(_) => None,
        None => direct_route_observation(provider),
    };
    let observation = route.map(|route| &route.observation).or(direct.as_ref());
    // Whether the route gives a preference nothing to be judged by: no
    // catalog fact, whatever else the baseline says. The catalog row states
    // the levels of a catalog route and, while the account states nothing
    // for the model (its entry states no levels, or its list is not
    // loaded), of an account's route: a model without a row of its own
    // provider has none there. An operator's route has none where the
    // operator declared no levels, as for every self-hosted model before a
    // client could report its route. An account entry or an operator
    // declaration that states levels needs no row.
    let no_catalog_fact = match observation {
        None => row.is_none(),
        Some(observation) => match observation.backend.levels_source() {
            ReasoningFactsSource::Catalog => row.is_none(),
            ReasoningFactsSource::Account => match &observation.account {
                AccountLevelStatement::NotStated | AccountLevelStatement::ListUnavailable => {
                    row.is_none()
                }
                AccountLevelStatement::Stated(_) | AccountLevelStatement::NotApplicable => false,
            },
            ReasoningFactsSource::Operator => observation.operator_levels.is_none(),
        },
    };
    if no_catalog_fact {
        return Err(ReasoningNotAppliedReason::NoCatalogFact);
    }
    let input = ReasoningResolveInput::new(
        level,
        provider,
        row.map(|row| row.id).or(model).unwrap_or_default(),
        observation,
        row,
        ReasoningEffortDecidedBy::Preference,
    );
    // A Gemini level the thinking level has no value for (`xhigh`) travels
    // in the tag's request-local level: only a client that knows that field
    // sends it, and the provider documents the level for some backends
    // only. It is applied on a route the serving client itself observes,
    // never on the direct route assumed for a client that reports none: a
    // custom client, and a model-fallback attempt, which is lowered before
    // the target's client is active. A client that does not read the field
    // would send no level, and a preference never reports a level that is
    // not sent. There the level is judged on a scratch copy and is not
    // applied, with the reason it had before it could be sent: the route
    // cannot express it. A turn that falls back to such a model therefore
    // sends the retry itself without the level; the requests that follow on
    // the target, in the same turn and in later ones, are judged on the
    // route the target's client observes.
    if route.is_none() && needs_observed_route(provider, level) {
        use ReasoningEffortRefusalReason as Refusal;
        let mut scratch = params.clone();
        return Err(
            match resolve_reasoning_effort(input, &mut scratch, ReasoningResolveMode::Preference) {
                // The direct route would take the level.
                Ok(_) => ReasoningNotAppliedReason::UnsupportedLevel,
                Err(refusal) => match refusal.reason {
                    // Refusals only a level the route takes can meet: the
                    // level is judged before the settings beside it.
                    Refusal::ConflictingProviderEffort
                    | Refusal::ConflictingThinkingBudget
                    | Refusal::ConflictingThinkingType
                    | Refusal::ConflictingReasoningBody => {
                        ReasoningNotAppliedReason::UnsupportedLevel
                    }
                    Refusal::UnsupportedLevel
                    | Refusal::SupportedLevelsUnknown
                    | Refusal::SupportedLevelsUnavailable
                    | Refusal::ConflictingReasoningMode => not_applied_reason(
                        refusal.reason,
                        observation.is_some(),
                        carries_another_providers_tag(provider, params.as_ref()),
                    ),
                },
            },
        );
    }
    match resolve_reasoning_effort(input, params, ReasoningResolveMode::Preference) {
        Ok(resolution) => {
            // The resolved marker tells the Responses client that a source
            // other than the catalog stated the level, so the client sends
            // it without judging it by the catalog row. A preference keeps
            // it only there: for a level an account's entry or an
            // operator's declaration stated, on the Responses API. Where
            // the catalog row decided, the level goes out unmarked, as it
            // always did. On a Chat Completions route it goes out unmarked
            // too: a client built for a model without reasoning support
            // refuses a marked level and drops an unmarked one, and a
            // preference never fails a request.
            let keeps_marker = resolution.facts != ReasoningFactsSource::Catalog
                && resolution.route.api == ModelApi::Responses;
            if !keeps_marker
                && let Some(ProviderTag::OpenAi(tag)) = params
                    .as_mut()
                    .and_then(|params| params.provider_tag.as_mut())
            {
                tag.reasoning_effort_resolved = false;
            }
            Ok(())
        }
        Err(refusal) => Err(not_applied_reason(
            refusal.reason,
            observation.is_some(),
            carries_another_providers_tag(provider, params.as_ref()),
        )),
    }
}

/// The preference's reason for a refused level. `has_direct_route` is
/// whether there was a route to judge the level on: the one the serving
/// client observes, else the provider's direct route (the self-hosted
/// family and a provider outside the families have none);
/// `another_providers_tag` is whether the request copy carries a tag that
/// is not the provider's own.
fn not_applied_reason(
    reason: ReasoningEffortRefusalReason,
    has_direct_route: bool,
    another_providers_tag: bool,
) -> ReasoningNotAppliedReason {
    use ReasoningEffortRefusalReason as Refusal;
    match reason {
        Refusal::UnsupportedLevel => ReasoningNotAppliedReason::UnsupportedLevel,
        // No route to judge the level on: no catalog fact. A row that
        // records no levels, or a source that cannot be read now: unknown.
        Refusal::SupportedLevelsUnknown if !has_direct_route => {
            ReasoningNotAppliedReason::NoCatalogFact
        }
        Refusal::SupportedLevelsUnknown | Refusal::SupportedLevelsUnavailable => {
            ReasoningNotAppliedReason::UnknownSupportedLevels
        }
        Refusal::ConflictingThinkingBudget => ReasoningNotAppliedReason::BudgetConflict,
        Refusal::ConflictingThinkingType => ReasoningNotAppliedReason::ThinkingModeConflict,
        // A request copy that carries another provider's tag has no place
        // for the provider's typed effort field: no catalog fact.
        Refusal::ConflictingReasoningBody | Refusal::ConflictingProviderEffort
            if another_providers_tag =>
        {
            ReasoningNotAppliedReason::NoCatalogFact
        }
        // The preference mode replaces a provider effort and never refuses
        // on one; the reason is listed because the set is closed.
        Refusal::ConflictingReasoningBody | Refusal::ConflictingProviderEffort => {
            ReasoningNotAppliedReason::OpaqueReasoningBody
        }
        Refusal::ConflictingReasoningMode => ReasoningNotAppliedReason::ReasoningDisabledByBaseline,
    }
}

/// Whether the request copy carries a provider tag that is not `provider`'s
/// own typed tag.
fn carries_another_providers_tag(
    provider: Provider,
    params: Option<&ProviderParamsOverride>,
) -> bool {
    match (
        provider,
        params.and_then(|params| params.provider_tag.as_ref()),
    ) {
        (_, None)
        | (Provider::OpenAI, Some(ProviderTag::OpenAi(_)))
        | (Provider::Anthropic, Some(ProviderTag::Anthropic(_)))
        | (Provider::Gemini, Some(ProviderTag::Gemini(_))) => false,
        (_, Some(_)) => true,
    }
}

/// The effort the baseline request carries explicitly, if any: the
/// session's provider-neutral level, else a provider tag's own effort.
pub(crate) fn baseline_effort(
    params: Option<&ProviderParamsOverride>,
) -> ReasoningLoweringBaseline {
    params
        .and_then(|params| params.reasoning_effort)
        .or_else(|| explicit_provider_effort(params))
        .map_or(
            ReasoningLoweringBaseline::ProviderDefault,
            ReasoningLoweringBaseline::Explicit,
        )
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::lifecycle::run_primitive::{
        AnthropicProviderTag, GeminiProviderTag, GeminiResolvedThinkingLevel, GeminiThinkingConfig,
        GeminiThinkingLevel, OpenAiProviderTag,
    };

    fn caps(
        provider: Provider,
        supports_reasoning: bool,
        levels: &'static [EffortLevel],
    ) -> ModelCapabilities {
        use crate::model_profile::test_catalog::{
            ANTHROPIC_MODEL, OPENAI_MODEL, TEST_CATALOG, VIDEO_MODEL,
        };
        let model = match provider {
            Provider::OpenAI => OPENAI_MODEL,
            Provider::Anthropic => ANTHROPIC_MODEL,
            _ => VIDEO_MODEL,
        };
        let row = TEST_CATALOG
            .capabilities_for(provider, model)
            .expect("test catalog row");
        ModelCapabilities {
            supports_reasoning,
            effort_levels: levels,
            ..*row
        }
    }

    const OPENAI_LEVELS: &[EffortLevel] = &[
        EffortLevel::None,
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
    ];
    const ANTHROPIC_LEVELS: &[EffortLevel] = &[
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::Max,
    ];

    #[test]
    fn openai_applies_a_catalog_level_and_reports_the_baseline() {
        let caps = caps(Provider::OpenAI, true, OPENAI_LEVELS);
        let mut params = Some(ProviderParamsOverride {
            temperature: Some(0.2),
            provider_tag: Some(ProviderTag::OpenAi(OpenAiProviderTag {
                reasoning_effort: Some(ReasoningEffort::High),
                ..Default::default()
            })),
            ..Default::default()
        });
        let (baseline, outcome) = lower_reasoning_preference(
            Some(&caps),
            Provider::OpenAI,
            EffortLevel::Low,
            &mut params,
        );
        assert_eq!(
            baseline,
            ReasoningLoweringBaseline::Explicit(EffortLevel::High)
        );
        assert_eq!(outcome, ReasoningLoweringOutcome::Applied(EffortLevel::Low));
        let params = params.expect("params");
        assert_eq!(params.temperature, Some(0.2), "unrelated knobs stay");
        let Some(ProviderTag::OpenAi(tag)) = params.provider_tag else {
            panic!("openai tag")
        };
        assert_eq!(tag.reasoning_effort, Some(ReasoningEffort::Low));

        let mut absent = None;
        let (baseline, outcome) = lower_reasoning_preference(
            Some(&caps),
            Provider::OpenAI,
            EffortLevel::Low,
            &mut absent,
        );
        assert_eq!(baseline, ReasoningLoweringBaseline::ProviderDefault);
        assert_eq!(outcome, ReasoningLoweringOutcome::Applied(EffortLevel::Low));
    }

    #[test]
    fn not_applied_leaves_the_baseline_byte_identical() {
        let openai_without_reasoning = caps(Provider::OpenAI, false, OPENAI_LEVELS);
        let anthropic = caps(Provider::Anthropic, false, ANTHROPIC_LEVELS);
        let gemini = caps(Provider::Gemini, false, &[]);
        let cases: Vec<(
            Option<&ModelCapabilities>,
            Provider,
            EffortLevel,
            Option<ProviderParamsOverride>,
            ReasoningNotAppliedReason,
        )> = vec![
            (
                None,
                Provider::OpenAI,
                EffortLevel::Low,
                None,
                ReasoningNotAppliedReason::NoCatalogFact,
            ),
            (
                Some(&openai_without_reasoning),
                Provider::OpenAI,
                EffortLevel::Low,
                None,
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
            (
                Some(&anthropic),
                Provider::Anthropic,
                EffortLevel::None,
                Some(ProviderParamsOverride {
                    provider_tag: Some(ProviderTag::Anthropic(AnthropicProviderTag {
                        effort: Some(AnthropicEffort::Medium),
                        ..Default::default()
                    })),
                    ..Default::default()
                }),
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
            (
                Some(&anthropic),
                Provider::Anthropic,
                EffortLevel::Low,
                Some(ProviderParamsOverride {
                    provider_tag: Some(ProviderTag::Anthropic(AnthropicProviderTag {
                        thinking: Some(AnthropicThinkingConfig::Enabled {
                            budget_tokens: 2048,
                        }),
                        ..Default::default()
                    })),
                    ..Default::default()
                }),
                ReasoningNotAppliedReason::BudgetConflict,
            ),
            (
                Some(&gemini),
                Provider::Gemini,
                EffortLevel::Low,
                Some(ProviderParamsOverride {
                    provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag {
                        thinking: Some(GeminiThinkingConfig {
                            include_thoughts: Some(true),
                            thinking_level: Some(GeminiThinkingLevel::High),
                            thinking_budget: None,
                        }),
                        ..Default::default()
                    })),
                    ..Default::default()
                }),
                ReasoningNotAppliedReason::UnknownSupportedLevels,
            ),
            (
                Some(&anthropic),
                Provider::Anthropic,
                EffortLevel::Low,
                Some(ProviderParamsOverride {
                    reasoning: Some(ReasoningMode::Off),
                    ..Default::default()
                }),
                ReasoningNotAppliedReason::ReasoningDisabledByBaseline,
            ),
        ];
        for (caps, provider, level, params, reason) in cases {
            let mut copy = params.clone();
            let (_, outcome) = lower_reasoning_preference(caps, provider, level, &mut copy);
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::NotApplied(reason),
                "{provider:?} {level:?}"
            );
            assert_eq!(copy, params, "{reason:?}: the baseline is untouched");
        }
    }

    #[test]
    fn anthropic_applies_effort_and_between_tools_caps_it_at_high() {
        let caps = caps(Provider::Anthropic, false, ANTHROPIC_LEVELS);
        let between_tools = Some(ProviderParamsOverride {
            provider_tag: Some(ProviderTag::Anthropic(AnthropicProviderTag {
                thinking: Some(AnthropicThinkingConfig::BetweenTools),
                ..Default::default()
            })),
            ..Default::default()
        });
        let mut low = between_tools.clone();
        let (_, outcome) = lower_reasoning_preference(
            Some(&caps),
            Provider::Anthropic,
            EffortLevel::Low,
            &mut low,
        );
        assert_eq!(outcome, ReasoningLoweringOutcome::Applied(EffortLevel::Low));
        let Some(ProviderTag::Anthropic(tag)) = low.and_then(|params| params.provider_tag) else {
            panic!("anthropic tag")
        };
        assert_eq!(tag.effort, Some(AnthropicEffort::Low));
        assert_eq!(tag.thinking, Some(AnthropicThinkingConfig::BetweenTools));

        let mut max = between_tools.clone();
        let (_, outcome) = lower_reasoning_preference(
            Some(&caps),
            Provider::Anthropic,
            EffortLevel::Max,
            &mut max,
        );
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::NotApplied(ReasoningNotAppliedReason::ThinkingModeConflict)
        );
        assert_eq!(max, between_tools);
    }

    #[test]
    fn anthropic_disabled_thinking_caps_the_level_only_where_the_row_records_a_ceiling() {
        use crate::model_profile::capabilities::AnthropicDisabledThinking;
        let disabled = Some(ProviderParamsOverride {
            provider_tag: Some(ProviderTag::Anthropic(AnthropicProviderTag {
                thinking: Some(AnthropicThinkingConfig::Disabled),
                ..Default::default()
            })),
            ..Default::default()
        });
        let row = |ceiling| ModelCapabilities {
            anthropic_disabled_thinking: ceiling,
            ..caps(Provider::Anthropic, false, ANTHROPIC_LEVELS)
        };
        let lower = |caps: &ModelCapabilities, level| {
            let mut params = disabled.clone();
            let (_, outcome) =
                lower_reasoning_preference(Some(caps), Provider::Anthropic, level, &mut params);
            (outcome, params)
        };

        let capped = row(AnthropicDisabledThinking::AtOrBelowHighEffort);
        let (outcome, params) = lower(&capped, EffortLevel::High);
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::Applied(EffortLevel::High)
        );
        let Some(ProviderTag::Anthropic(tag)) = params.and_then(|params| params.provider_tag)
        else {
            panic!("anthropic tag")
        };
        assert_eq!(tag.effort, Some(AnthropicEffort::High));
        assert_eq!(tag.thinking, Some(AnthropicThinkingConfig::Disabled));

        let (outcome, params) = lower(&capped, EffortLevel::Max);
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::NotApplied(ReasoningNotAppliedReason::ThinkingModeConflict)
        );
        assert_eq!(params, disabled, "the baseline is untouched");

        let any = row(AnthropicDisabledThinking::AnyEffort);
        let (outcome, _) = lower(&any, EffortLevel::Max);
        assert_eq!(outcome, ReasoningLoweringOutcome::Applied(EffortLevel::Max));
    }

    #[test]
    fn gemini_nested_level_is_reported_as_the_baseline() {
        let params = ProviderParamsOverride {
            provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag {
                thinking: Some(GeminiThinkingConfig {
                    include_thoughts: None,
                    thinking_level: Some(GeminiThinkingLevel::High),
                    thinking_budget: None,
                }),
                thinking_level: Some(GeminiThinkingLevel::Low),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(
            baseline_effort(Some(&params)),
            ReasoningLoweringBaseline::Explicit(EffortLevel::High),
            "nested wins over flat"
        );
    }

    const GEMINI_LEVELS: &[EffortLevel] =
        &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High];

    fn gemini_tag(params: Option<ProviderParamsOverride>) -> GeminiProviderTag {
        match params.and_then(|params| params.provider_tag) {
            Some(ProviderTag::Gemini(tag)) => tag,
            other => panic!("expected a gemini tag, got {other:?}"),
        }
    }

    /// A Gemini thinking-level row lowers an accepted preference onto the
    /// level field the request actually sends: the nested `thinking` config
    /// when the baseline has one (it wins over the flat field on the wire),
    /// else the flat field, creating the tag when the baseline has none.
    #[test]
    fn gemini_applies_a_catalog_level_to_the_thinking_level_it_sends() {
        let caps = caps(Provider::Gemini, false, GEMINI_LEVELS);

        let mut flat = Some(ProviderParamsOverride {
            temperature: Some(0.2),
            provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag {
                thinking_level: Some(GeminiThinkingLevel::High),
                top_k: Some(20),
                ..Default::default()
            })),
            ..Default::default()
        });
        let (baseline, outcome) =
            lower_reasoning_preference(Some(&caps), Provider::Gemini, EffortLevel::Low, &mut flat);
        assert_eq!(
            baseline,
            ReasoningLoweringBaseline::Explicit(EffortLevel::High)
        );
        assert_eq!(outcome, ReasoningLoweringOutcome::Applied(EffortLevel::Low));
        assert_eq!(flat.as_ref().and_then(|p| p.temperature), Some(0.2));
        let tag = gemini_tag(flat);
        assert_eq!(tag.thinking_level, Some(GeminiThinkingLevel::Low));
        assert_eq!(tag.top_k, Some(20), "unrelated knobs stay");

        let mut nested = Some(ProviderParamsOverride {
            provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag {
                thinking: Some(GeminiThinkingConfig {
                    include_thoughts: Some(true),
                    thinking_level: Some(GeminiThinkingLevel::High),
                    thinking_budget: None,
                }),
                ..Default::default()
            })),
            ..Default::default()
        });
        let (_, outcome) = lower_reasoning_preference(
            Some(&caps),
            Provider::Gemini,
            EffortLevel::Medium,
            &mut nested,
        );
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::Applied(EffortLevel::Medium)
        );
        let thinking = gemini_tag(nested).thinking.expect("nested thinking config");
        assert_eq!(thinking.thinking_level, Some(GeminiThinkingLevel::Medium));
        assert_eq!(thinking.include_thoughts, Some(true));

        let mut absent = None;
        let (baseline, outcome) = lower_reasoning_preference(
            Some(&caps),
            Provider::Gemini,
            EffortLevel::High,
            &mut absent,
        );
        assert_eq!(baseline, ReasoningLoweringBaseline::ProviderDefault);
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::Applied(EffortLevel::High)
        );
        assert_eq!(
            gemini_tag(absent).thinking_level,
            Some(GeminiThinkingLevel::High)
        );
    }

    /// A Gemini row that states `xhigh` lowers a preference for it as the
    /// tag's request-local level, on a route the serving client observes and
    /// the provider documents the level for (the Gemini API, Vertex AI): the
    /// Gemini thinking level has no such value, so the copy carries neither
    /// the nested nor the flat thinking level, and its other fields stay. A
    /// later preference for a level the thinking level names takes its
    /// place.
    ///
    /// Everywhere else the preference is not applied and the copy is as it
    /// was: on the direct route that is only assumed for a client that
    /// reports none (a client that does not read the request-local level
    /// would send no level at all), on Code Assist, and on the Copilot Chat
    /// Completions route, even where the account's entry states the level.
    /// `high` still applies on each of them.
    #[test]
    fn gemini_applies_xhigh_as_the_request_local_level() {
        use crate::provider_matrix::GoogleBackendKind;
        use crate::reasoning_effort::ReasoningBackend;

        const LEVELS: &[EffortLevel] = &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
        ];
        let caps = caps(Provider::Gemini, false, LEVELS);
        let observed = |kind: GoogleBackendKind, api: ModelApi, account: AccountLevelStatement| {
            PreferenceRoute {
                observation: ReasoningRouteObservation {
                    backend: ReasoningBackend::Google(kind),
                    api,
                    account,
                    operator_levels: None,
                },
                default_tag: None,
            }
        };
        let baseline = Some(ProviderParamsOverride {
            temperature: Some(0.2),
            provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag {
                thinking: Some(GeminiThinkingConfig {
                    include_thoughts: Some(true),
                    thinking_level: Some(GeminiThinkingLevel::High),
                    thinking_budget: None,
                }),
                thinking_level: Some(GeminiThinkingLevel::Low),
                top_k: Some(20),
                ..Default::default()
            })),
            ..Default::default()
        });

        for kind in [GoogleBackendKind::GoogleGenAi, GoogleBackendKind::VertexAi] {
            let route = observed(
                kind,
                ModelApi::GenerateContent,
                AccountLevelStatement::NotApplicable,
            );
            let mut params = baseline.clone();
            let (reported, outcome) = lower_reasoning_preference_on_route(
                Some(&caps),
                Provider::Gemini,
                None,
                Some(&route),
                EffortLevel::Xhigh,
                &mut params,
            );
            assert_eq!(
                reported,
                ReasoningLoweringBaseline::Explicit(EffortLevel::High),
                "{kind:?}: the nested level is the one the baseline sends"
            );
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::Applied(EffortLevel::Xhigh),
                "{kind:?}"
            );
            assert_eq!(params.as_ref().and_then(|p| p.temperature), Some(0.2));
            assert_eq!(
                gemini_tag(params.clone()),
                GeminiProviderTag {
                    thinking: Some(GeminiThinkingConfig {
                        include_thoughts: Some(true),
                        thinking_level: None,
                        thinking_budget: None,
                    }),
                    top_k: Some(20),
                    resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
                    ..Default::default()
                },
                "{kind:?}"
            );

            let (reported, outcome) = lower_reasoning_preference_on_route(
                Some(&caps),
                Provider::Gemini,
                None,
                Some(&route),
                EffortLevel::Medium,
                &mut params,
            );
            assert_eq!(
                reported,
                ReasoningLoweringBaseline::Explicit(EffortLevel::Xhigh),
                "{kind:?}: the request-local level is the one the copy sent"
            );
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::Applied(EffortLevel::Medium),
                "{kind:?}"
            );
            let tag = gemini_tag(params);
            assert_eq!(tag.resolved_thinking_level, None, "{kind:?}");
            assert_eq!(
                tag.thinking.and_then(|thinking| thinking.thinking_level),
                Some(GeminiThinkingLevel::Medium),
                "{kind:?}"
            );

            let mut absent = None;
            let (reported, outcome) = lower_reasoning_preference_on_route(
                Some(&caps),
                Provider::Gemini,
                None,
                Some(&route),
                EffortLevel::Xhigh,
                &mut absent,
            );
            assert_eq!(reported, ReasoningLoweringBaseline::ProviderDefault);
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::Applied(EffortLevel::Xhigh),
                "{kind:?}"
            );
            assert_eq!(
                gemini_tag(absent),
                GeminiProviderTag {
                    resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
                    ..Default::default()
                },
                "{kind:?}"
            );
        }

        let chat_baseline = Some(ProviderParamsOverride {
            temperature: Some(0.2),
            ..Default::default()
        });
        for (label, route, baseline) in [
            (
                "a route the client does not observe",
                None,
                baseline.clone(),
            ),
            (
                "code assist",
                Some(observed(
                    GoogleBackendKind::GoogleCodeAssist,
                    ModelApi::GenerateContent,
                    AccountLevelStatement::NotApplicable,
                )),
                baseline,
            ),
            (
                "copilot chat completions",
                Some(observed(
                    GoogleBackendKind::Copilot,
                    ModelApi::ChatCompletions,
                    AccountLevelStatement::Stated(LEVELS.to_vec()),
                )),
                chat_baseline,
            ),
        ] {
            let mut params = baseline.clone();
            let (_, outcome) = lower_reasoning_preference_on_route(
                Some(&caps),
                Provider::Gemini,
                None,
                route.as_ref(),
                EffortLevel::Xhigh,
                &mut params,
            );
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::NotApplied(ReasoningNotAppliedReason::UnsupportedLevel),
                "{label}"
            );
            assert_eq!(params, baseline, "{label}: the copy is as it was");

            let (_, outcome) = lower_reasoning_preference_on_route(
                Some(&caps),
                Provider::Gemini,
                None,
                route.as_ref(),
                EffortLevel::High,
                &mut params,
            );
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::Applied(EffortLevel::High),
                "{label}: high still applies"
            );
        }
    }

    /// On the direct route that is only assumed, for a client that reports
    /// no route and for a model-fallback attempt (which is lowered before
    /// the target's client is active), a Gemini level the thinking level
    /// cannot name is never written, whatever the copy carries so far: the
    /// row states it and the direct route would take it, and still the
    /// preference is reported as not applied and the copy is as it was. A
    /// level the thinking level names is applied there as before. Where the
    /// direct route refuses the level, the reason is the one it reported
    /// before the level could be sent: a row that does not state it, a model
    /// without a row, a baseline that turns reasoning off or carries a
    /// thinking budget. Another family's `xhigh` is its own typed field and
    /// is applied on the assumed route as before.
    #[test]
    fn a_level_only_an_observed_route_can_carry_is_never_written_on_an_assumed_route() {
        const LOW_TO_XHIGH: &[EffortLevel] = &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
        ];
        let states_xhigh = caps(Provider::Gemini, false, LOW_TO_XHIGH);
        let low_to_high = caps(Provider::Gemini, false, GEMINI_LEVELS);
        let session_level = ProviderParamsOverride {
            reasoning_effort: Some(EffortLevel::High),
            ..Default::default()
        };
        let explicit_level = ProviderParamsOverride {
            provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag {
                thinking_level: Some(GeminiThinkingLevel::Low),
                top_k: Some(20),
                ..Default::default()
            })),
            ..Default::default()
        };
        let reasoning_off = ProviderParamsOverride {
            reasoning: Some(ReasoningMode::Off),
            ..Default::default()
        };
        let budget = ProviderParamsOverride {
            thinking_budget_tokens: Some(4096),
            ..Default::default()
        };

        for (label, capabilities, params, reason) in [
            (
                "the row states the level, an absent copy",
                Some(&states_xhigh),
                None,
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
            (
                "the row states the level, a session level",
                Some(&states_xhigh),
                Some(&session_level),
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
            (
                "the row states the level, an explicit thinking level",
                Some(&states_xhigh),
                Some(&explicit_level),
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
            (
                "a row that does not state the level",
                Some(&low_to_high),
                None,
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
            (
                "a model without a row",
                None,
                None,
                ReasoningNotAppliedReason::NoCatalogFact,
            ),
            (
                "reasoning turned off",
                Some(&states_xhigh),
                Some(&reasoning_off),
                ReasoningNotAppliedReason::ReasoningDisabledByBaseline,
            ),
            (
                "a thinking budget",
                Some(&states_xhigh),
                Some(&budget),
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
        ] {
            let mut copy = params.cloned();
            let (_, outcome) = lower_reasoning_preference(
                capabilities,
                Provider::Gemini,
                EffortLevel::Xhigh,
                &mut copy,
            );
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::NotApplied(reason),
                "{label}"
            );
            assert_eq!(copy, params.cloned(), "{label}: the copy is as it was");
        }

        // A level the thinking level names is applied on the assumed route.
        for level in [EffortLevel::Low, EffortLevel::Medium, EffortLevel::High] {
            let mut copy = None;
            let (_, outcome) =
                lower_reasoning_preference(Some(&states_xhigh), Provider::Gemini, level, &mut copy);
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::Applied(level),
                "{level:?}"
            );
            assert_eq!(
                gemini_tag(copy).thinking_level,
                GeminiThinkingLevel::from_effort_level(level),
                "{level:?}"
            );
        }

        // Another family's `xhigh` is its own typed field.
        const OPENAI_XHIGH: &[EffortLevel] = &[EffortLevel::High, EffortLevel::Xhigh];
        let openai = caps(Provider::OpenAI, true, OPENAI_XHIGH);
        let mut copy = None;
        let (_, outcome) = lower_reasoning_preference(
            Some(&openai),
            Provider::OpenAI,
            EffortLevel::Xhigh,
            &mut copy,
        );
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::Applied(EffortLevel::Xhigh)
        );
    }

    /// A level outside the row, a row that records no levels, and a baseline
    /// thinking budget (which a level would replace on the wire) leave the
    /// Gemini baseline byte-identical.
    #[test]
    fn gemini_not_applied_leaves_the_baseline_byte_identical() {
        let unrecorded = caps(Provider::Gemini, false, &[]);
        let levels = caps(Provider::Gemini, false, GEMINI_LEVELS);
        let budget_tag = |thinking_budget: Option<u32>, nested_budget: Option<u32>| {
            Some(ProviderParamsOverride {
                provider_tag: Some(ProviderTag::Gemini(GeminiProviderTag {
                    thinking_budget,
                    thinking: nested_budget.map(|budget| GeminiThinkingConfig {
                        include_thoughts: None,
                        thinking_level: None,
                        thinking_budget: Some(budget),
                    }),
                    ..Default::default()
                })),
                ..Default::default()
            })
        };
        let cases: Vec<(
            &ModelCapabilities,
            EffortLevel,
            Option<ProviderParamsOverride>,
            ReasoningNotAppliedReason,
        )> = vec![
            (
                &levels,
                EffortLevel::Xhigh,
                None,
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
            (
                &levels,
                EffortLevel::None,
                None,
                ReasoningNotAppliedReason::UnsupportedLevel,
            ),
            (
                &unrecorded,
                EffortLevel::Low,
                None,
                ReasoningNotAppliedReason::UnknownSupportedLevels,
            ),
            (
                &levels,
                EffortLevel::Low,
                budget_tag(Some(4096), None),
                ReasoningNotAppliedReason::BudgetConflict,
            ),
            (
                &levels,
                EffortLevel::Low,
                budget_tag(None, Some(4096)),
                ReasoningNotAppliedReason::BudgetConflict,
            ),
            (
                &levels,
                EffortLevel::Low,
                Some(ProviderParamsOverride {
                    thinking_budget_tokens: Some(4096),
                    ..Default::default()
                }),
                ReasoningNotAppliedReason::BudgetConflict,
            ),
        ];
        for (caps, level, params, reason) in cases {
            let mut copy = params.clone();
            let (_, outcome) =
                lower_reasoning_preference(Some(caps), Provider::Gemini, level, &mut copy);
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::NotApplied(reason),
                "{level:?}"
            );
            assert_eq!(copy, params, "{reason:?}: the baseline is untouched");
        }
    }

    /// On a route whose levels an account states, the preferred level is
    /// judged by the account's statement, not by the catalog row of the
    /// provider's direct API: a level the row lists is not applied where
    /// the model's entry does not state it. While the account states nothing
    /// for the model (its entry states no levels, or its list is not
    /// loaded) the row decides, as before the account's list was read. The
    /// same level on the direct route (a client that reports no route) is
    /// applied from the row, as before.
    #[test]
    fn an_account_route_is_judged_by_the_accounts_statement() {
        use crate::provider_matrix::OpenAiBackendKind;
        use crate::{AccountLevelStatement, ModelApi, ReasoningBackend};

        let caps = caps(Provider::OpenAI, true, OPENAI_LEVELS);
        let on_account = |account: AccountLevelStatement, level: EffortLevel| {
            let route = PreferenceRoute {
                observation: ReasoningRouteObservation {
                    backend: ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot),
                    api: ModelApi::Responses,
                    account,
                    operator_levels: None,
                },
                default_tag: None,
            };
            let mut params = None;
            let (_, outcome) = lower_reasoning_preference_on_route(
                Some(&caps),
                Provider::OpenAI,
                Some(caps.id),
                Some(&route),
                level,
                &mut params,
            );
            (outcome, params)
        };
        let stated = || AccountLevelStatement::Stated(vec![EffortLevel::Low, EffortLevel::High]);

        // The row lists `medium`; the account's entry does not state it.
        let (outcome, params) = on_account(stated(), EffortLevel::Medium);
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::NotApplied(ReasoningNotAppliedReason::UnsupportedLevel)
        );
        assert_eq!(params, None, "the baseline is untouched");

        // A level the entry states is applied.
        let (outcome, params) = on_account(stated(), EffortLevel::Low);
        assert_eq!(outcome, ReasoningLoweringOutcome::Applied(EffortLevel::Low));
        let Some(ProviderTag::OpenAi(tag)) = params.and_then(|params| params.provider_tag) else {
            panic!("the level is written to the OpenAI tag")
        };
        assert_eq!(tag.reasoning_effort, Some(ReasoningEffort::Low));

        // The account states nothing for the model (its entry states no
        // levels, or its list is not loaded): the row decides. A level the
        // row lists is applied, one it does not list is not.
        for account in [
            AccountLevelStatement::NotStated,
            AccountLevelStatement::ListUnavailable,
        ] {
            let (outcome, params) = on_account(account.clone(), EffortLevel::Medium);
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::Applied(EffortLevel::Medium),
                "{account:?}"
            );
            let Some(ProviderTag::OpenAi(tag)) = params.and_then(|params| params.provider_tag)
            else {
                panic!("{account:?}: the level is written to the OpenAI tag")
            };
            assert_eq!(
                tag.reasoning_effort,
                Some(ReasoningEffort::Medium),
                "{account:?}"
            );
            let (outcome, params) = on_account(account.clone(), EffortLevel::Xhigh);
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::NotApplied(ReasoningNotAppliedReason::UnsupportedLevel),
                "{account:?}"
            );
            assert_eq!(params, None, "{account:?}: the baseline is untouched");
        }

        // A client that reports no route is judged on the direct route of
        // the model's provider against the catalog row.
        let mut params = None;
        let (_, outcome) = lower_reasoning_preference_on_route(
            Some(&caps),
            Provider::OpenAI,
            Some(caps.id),
            None,
            EffortLevel::Medium,
            &mut params,
        );
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::Applied(EffortLevel::Medium)
        );
    }

    /// While the account states nothing for the model, a model without a
    /// catalog row has nothing to judge a preference by: no catalog fact,
    /// and the baseline untouched, on every Copilot route. An entry that
    /// states levels needs no row.
    #[test]
    fn an_account_route_without_a_statement_or_a_row_has_no_catalog_fact() {
        use crate::provider_matrix::{AnthropicBackendKind, GoogleBackendKind, OpenAiBackendKind};
        use crate::{AccountLevelStatement, ModelApi, ReasoningBackend};

        let routes = [
            (
                Provider::OpenAI,
                ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot),
                ModelApi::Responses,
            ),
            (
                Provider::OpenAI,
                ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot),
                ModelApi::ChatCompletions,
            ),
            (
                Provider::Anthropic,
                ReasoningBackend::Anthropic(AnthropicBackendKind::Copilot),
                ModelApi::Messages,
            ),
            (
                Provider::Gemini,
                ReasoningBackend::Google(GoogleBackendKind::Copilot),
                ModelApi::ChatCompletions,
            ),
        ];
        for (provider, backend, api) in routes {
            let lower = |account: AccountLevelStatement| {
                let route = PreferenceRoute {
                    observation: ReasoningRouteObservation {
                        backend,
                        api,
                        account,
                        operator_levels: None,
                    },
                    default_tag: None,
                };
                let mut params = None;
                let (_, outcome) = lower_reasoning_preference_on_route(
                    None,
                    provider,
                    Some("account-model"),
                    Some(&route),
                    EffortLevel::Low,
                    &mut params,
                );
                (outcome, params)
            };
            for account in [
                AccountLevelStatement::NotStated,
                AccountLevelStatement::ListUnavailable,
            ] {
                let (outcome, params) = lower(account.clone());
                assert_eq!(
                    outcome,
                    ReasoningLoweringOutcome::NotApplied(ReasoningNotAppliedReason::NoCatalogFact),
                    "{backend:?} {api} {account:?}"
                );
                assert_eq!(params, None, "{backend:?} {api} {account:?}");
            }
            let (outcome, params) = lower(AccountLevelStatement::Stated(vec![EffortLevel::Low]));
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::Applied(EffortLevel::Low),
                "{backend:?} {api}"
            );
            assert!(params.is_some(), "{backend:?} {api}");
        }
    }

    /// The resolved marker tells the Responses client that a source other
    /// than the catalog stated the level. A preference keeps it only there:
    /// for a level an account's entry or an operator's declaration stated,
    /// on the Responses API. Where the catalog row decided (a catalog
    /// route, a client that reports no route, an account that states
    /// nothing for the model) the level is written without it, the typed
    /// effort alone, as before the route was observed. On a Chat
    /// Completions route it is written without it too: a client built for a
    /// model without reasoning support refuses a marked level and drops an
    /// unmarked one, and a preference never fails a request. A level the
    /// request names keeps the marker wherever it resolves.
    #[test]
    fn a_preference_keeps_the_resolved_marker_only_for_a_level_the_catalog_did_not_state() {
        use crate::provider_matrix::{OpenAiBackendKind, SelfHostedBackendKind};
        use crate::{AccountLevelStatement, ModelApi, ReasoningBackend};

        let caps = caps(Provider::OpenAI, true, OPENAI_LEVELS);
        let levels = vec![EffortLevel::Low, EffortLevel::High];
        let openai = |kind, api, account| ReasoningRouteObservation {
            backend: ReasoningBackend::OpenAi(kind),
            api,
            account,
            operator_levels: None,
        };
        let self_hosted = |api| ReasoningRouteObservation {
            backend: ReasoningBackend::SelfHosted(SelfHostedBackendKind::SelfHosted),
            api,
            account: AccountLevelStatement::NotApplicable,
            operator_levels: Some(levels.clone()),
        };
        let stated = || AccountLevelStatement::Stated(levels.clone());
        let openai_tag = |params: Option<ProviderParamsOverride>| {
            let Some(ProviderTag::OpenAi(tag)) = params.and_then(|params| params.provider_tag)
            else {
                panic!("the level is written to the OpenAI tag")
            };
            tag
        };
        // The provider and its row, the route the client observes, whether
        // the preference keeps the marker, and whether a level the request
        // names resolves there.
        let cases = [
            // An account's entry or an operator's declaration states the
            // level.
            (
                Provider::OpenAI,
                Some(&caps),
                Some(openai(
                    OpenAiBackendKind::Copilot,
                    ModelApi::Responses,
                    stated(),
                )),
                true,
                true,
            ),
            (
                Provider::OpenAI,
                Some(&caps),
                Some(openai(
                    OpenAiBackendKind::Copilot,
                    ModelApi::ChatCompletions,
                    stated(),
                )),
                false,
                true,
            ),
            (
                Provider::SelfHosted,
                None,
                Some(self_hosted(ModelApi::Responses)),
                true,
                true,
            ),
            (
                Provider::SelfHosted,
                None,
                Some(self_hosted(ModelApi::ChatCompletions)),
                false,
                true,
            ),
            // The catalog row decides.
            (
                Provider::OpenAI,
                Some(&caps),
                Some(openai(
                    OpenAiBackendKind::OpenAiApi,
                    ModelApi::Responses,
                    AccountLevelStatement::NotApplicable,
                )),
                false,
                true,
            ),
            (
                Provider::OpenAI,
                Some(&caps),
                Some(openai(
                    OpenAiBackendKind::Copilot,
                    ModelApi::Responses,
                    AccountLevelStatement::NotStated,
                )),
                false,
                false,
            ),
            (
                Provider::OpenAI,
                Some(&caps),
                Some(openai(
                    OpenAiBackendKind::Copilot,
                    ModelApi::Responses,
                    AccountLevelStatement::ListUnavailable,
                )),
                false,
                false,
            ),
            (Provider::OpenAI, Some(&caps), None, false, false),
        ];
        for (provider, capabilities, observation, marked, strict_resolves) in cases {
            let context = format!("{observation:?}");
            let route = observation.clone().map(|observation| PreferenceRoute {
                observation,
                default_tag: None,
            });
            let mut params = None;
            let (_, outcome) = lower_reasoning_preference_on_route(
                capabilities,
                provider,
                Some("route-model"),
                route.as_ref(),
                EffortLevel::Low,
                &mut params,
            );
            assert_eq!(
                outcome,
                ReasoningLoweringOutcome::Applied(EffortLevel::Low),
                "{context}"
            );
            let tag = openai_tag(params);
            assert_eq!(
                tag.reasoning_effort,
                Some(ReasoningEffort::Low),
                "{context}"
            );
            assert_eq!(tag.reasoning_effort_resolved, marked, "{context}");

            // The level a request names keeps the marker on either API.
            let mut params = None;
            let resolved = resolve_reasoning_effort(
                ReasoningResolveInput::new(
                    EffortLevel::Low,
                    provider,
                    "route-model",
                    observation.as_ref(),
                    capabilities,
                    ReasoningEffortDecidedBy::Request,
                ),
                &mut params,
                ReasoningResolveMode::Strict,
            );
            assert_eq!(resolved.is_ok(), strict_resolves, "{context}");
            if strict_resolves {
                assert!(
                    openai_tag(params).reasoning_effort_resolved,
                    "{context}: a strict level is marked"
                );
            }
        }
    }

    /// A copy that carries the session's provider-neutral level is not
    /// written: where the route takes the preferred level it replaces the
    /// neutral level on the copy (the request preparation resolves it), and
    /// where it does not the copy is as it was. The neutral level is the
    /// baseline either way.
    #[test]
    fn a_neutral_session_level_is_replaced_on_the_copy_not_translated() {
        let caps = caps(Provider::OpenAI, true, OPENAI_LEVELS);
        let with_level = || {
            Some(ProviderParamsOverride {
                temperature: Some(0.2),
                reasoning_effort: Some(EffortLevel::High),
                ..Default::default()
            })
        };

        let mut params = with_level();
        let (baseline, outcome) = lower_reasoning_preference(
            Some(&caps),
            Provider::OpenAI,
            EffortLevel::Low,
            &mut params,
        );
        assert_eq!(
            baseline,
            ReasoningLoweringBaseline::Explicit(EffortLevel::High)
        );
        assert_eq!(outcome, ReasoningLoweringOutcome::Applied(EffortLevel::Low));
        let applied = params.expect("params");
        assert_eq!(applied.reasoning_effort, Some(EffortLevel::Low));
        assert_eq!(applied.provider_tag, None, "no typed field is written");
        assert_eq!(applied.temperature, Some(0.2));

        let mut params = with_level();
        let (baseline, outcome) = lower_reasoning_preference(
            Some(&caps),
            Provider::OpenAI,
            EffortLevel::Xhigh,
            &mut params,
        );
        assert_eq!(
            baseline,
            ReasoningLoweringBaseline::Explicit(EffortLevel::High)
        );
        assert_eq!(
            outcome,
            ReasoningLoweringOutcome::NotApplied(ReasoningNotAppliedReason::UnsupportedLevel)
        );
        assert_eq!(params, with_level(), "the copy is as it was");
    }
}
