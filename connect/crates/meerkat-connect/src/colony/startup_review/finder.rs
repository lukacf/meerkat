//! A reviewed public question is distinct from approving a destination.
//! The browser receives a short-lived handle. Only this planner retains
//! the model, search choice and the exact operator-supplied description.
use super::super::finder::{Answer, Finder, Search, Settings, check_host, model_id};
use super::{PortableTeam, Result};
use meerkat_connect::provisioning::lead::ReadLead;
use meerkat_core::{Config, Provider};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum Mode {
    Keywords,
    Suggest,
    Web,
    Exa,
}

impl Mode {
    fn search(self) -> Search {
        match self {
            Self::Keywords | Self::Suggest => Search::Off,
            Self::Web => Search::Core,
            Self::Exa => Search::Exa,
        }
    }
}

// Never resolve a model from the Guide, the browser or a fallback default.
// If an alias has more than one provider, it is not a unique choice.
pub(super) fn providers<'a>(
    team: &'a PortableTeam,
    config: &Config,
) -> BTreeMap<&'a str, Provider> {
    if check_host(config).is_err() {
        return BTreeMap::new();
    }
    let mut models = BTreeMap::new();
    for profile in team
        .definition
        .profiles
        .values()
        .filter_map(|p| p.as_inline())
    {
        if model_id(&profile.model).is_err() {
            continue;
        }
        let candidate = models
            .entry(profile.model.as_str())
            .or_insert(profile.provider);
        if *candidate != profile.provider {
            *candidate = None;
        }
    }
    models
        .into_iter()
        .filter_map(|(model, provider)| Some((model, provider?)))
        .collect()
}

#[derive(Serialize)]
pub(super) struct Question {
    review_id: Uuid,
    model: String,
    provider: Provider,
    mode: Mode,
    need: String,
}

impl Question {
    pub(super) fn preview(
        team: &PortableTeam,
        config: &Config,
        model: String,
        mode: Mode,
        need: String,
    ) -> Result<Self> {
        let provider = *providers(team, config)
            .get(model.as_str())
            .ok_or("Choose a team model.")?;
        ReadLead::prompt(&need, mode.search() == Search::Core)
            .ok_or("Expected a public description of 1–256 bytes.")?;
        Ok(Self {
            review_id: Uuid::new_v4(),
            model,
            provider,
            mode,
            need,
        })
    }

    pub(super) async fn query(
        self,
        team: &PortableTeam,
        config: &Config,
        review_id: Uuid,
        confirm: String,
    ) -> Result<Value> {
        if self.review_id != review_id
            || confirm != "find"
            || providers(team, config).get(self.model.as_str()) != Some(&self.provider)
        {
            return Err("Review the public question and search choice again.".into());
        }
        let settings = Settings {
            model: self.model,
            provider: Some(self.provider),
            search: self.mode.search(),
        };
        let finder = Finder {
            settings: &settings,
            config,
        };
        // Do not pass the team, its logical scope or any previously
        // inspected service to the isolated model turn.
        let answer =
            Box::pin(finder.ask_public(self.need, matches!(self.mode, Mode::Keywords))).await;
        Ok(match answer {
            Ok(Answer::Keywords(keywords)) => json!({"keywords":keywords}),
            Ok(Answer::Read(found)) => {
                let lead = &found.lead;
                json!({"lead":{
                    "provider":lead.provider, "source":lead.source, "operation":lead.operation,
                    "rationale":lead.rationale, "public_arguments":lead.public_arguments
                }})
            }
            Err(_) => {
                json!({"finder_error":"Finder returned no usable suggestion. Check the model and search settings, refine the public question or choose a source manually."})
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::startup_review::{Action, Review};

    const TEAM: &[u8] = include_bytes!("../../../tests/fixtures/portable/team.json");
    const MODEL: &str = "gpt-6.1-sol";

    fn preview(mode: Mode) -> Action {
        Action::FinderPreview {
            model: MODEL.into(),
            mode,
            need: "Public transit".into(),
        }
    }

    #[tokio::test]
    async fn only_latest_exact_question_can_be_sent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("state");
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let config = Config::default();
        let mut review = Review::open(&team, TEAM, &config, &root).await?;
        let view = review.view(&team, &config)?;
        assert_eq!(view["finder_models"], json!([MODEL]));
        assert_eq!(view["finder_providers"][MODEL], "openai");
        let mut first = None;
        for mode in [Mode::Keywords, Mode::Suggest, Mode::Web, Mode::Exa] {
            let result = review
                .act(&team, TEAM, &config, &root, preview(mode))
                .await?;
            let question = &result["finder"];
            let current = serde_json::from_value::<Uuid>(question["review_id"].clone())?;
            assert_eq!(
                *question,
                json!({"review_id":current, "mode":mode, "model":MODEL,
                "provider":"openai", "need":"Public transit"})
            );
            assert_ne!(first, Some(current));
            first.get_or_insert(current);
        }
        let latest = review.question.as_ref().unwrap().review_id;
        for review_id in [first.unwrap(), latest] {
            let command = Action::FinderQuery {
                review_id,
                confirm: "find".into(),
            };
            assert!(
                review
                    .act(&team, TEAM, &config, &root, command)
                    .await
                    .is_err()
            );
        }
        assert!(review.question.is_none());
        assert!(!review.ready());
        assert!(!root.exists());
        Ok(())
    }

    #[test]
    fn review_pins_team_route_and_host_policy() -> Result<()> {
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let mut config = Config::default();
        for (model, need) in [
            (MODEL, ""),
            ("not-a-team-model", "calendar"),
            (MODEL, "term\nsecret"),
        ] {
            assert!(
                Question::preview(&team, &config, model.into(), Mode::Web, need.into()).is_err()
            );
        }
        assert!(Mode::Keywords.search() == Search::Off);
        assert!(Mode::Suggest.search() == Search::Off);
        assert!(Mode::Web.search() == Search::Core);
        assert!(Mode::Exa.search() == Search::Exa);
        config.confinement.all = Some(meerkat_core::LaunchConfinement::TrustedHost);
        assert!(providers(&team, &config).is_empty());
        assert!(
            Question::preview(&team, &config, MODEL.into(), Mode::Exa, "calendar".into()).is_err()
        );
        let bad = json!({"action":"finder_query", "review_id":Uuid::new_v4(), "confirm":"find", "mode":"web"});
        assert!(serde_json::from_value::<Action>(bad).is_err());
        Ok(())
    }
}
