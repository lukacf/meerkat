//! A reviewed public question is distinct from approving a destination.
//! The browser receives a short-lived handle. Only this planner retains
//! the model, search choice and the exact operator-supplied description.
use super::super::finder::{Answer, Discovery, Finder, Search, Settings, check_host, model_id};
use super::{ContentDigest, Id, PortableTeam, Result, Review};
use meerkat_connect::provisioning::http::{PublicInspection, PublicInventory};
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

// Only the planner can build a disclosure from an actual listing or an
// inspected definition. These modes are deliberately absent from Mode,
// the set of methods a browser can name in an ordinary public question.
#[derive(Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum Task {
    Select {
        url: String,
        operations: Vec<String>,
    },
    Draft {
        #[serde(skip)]
        url: String,
        operation: Id,
        definition_sha256: ContentDigest,
        #[serde(rename = "input_schema_json", serialize_with = "schema_text")]
        input_schema: Value,
    },
    #[serde(untagged)]
    Public { mode: Mode },
}

// The browser's number type cannot represent every schema integer. Keep
// the reviewed disclosure lossless through both the relay and the browser.
fn schema_text<S: serde::Serializer>(
    schema: &Value,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut text = serde_json::to_string_pretty(schema).map_err(serde::ser::Error::custom)?;
    if text.len() > 32768 {
        text = schema.to_string();
    }
    serializer.serialize_str(&text)
}

impl Task {
    fn search(&self) -> Search {
        match self {
            Self::Public { mode } => mode.search(),
            Self::Select { .. } | Self::Draft { .. } => Search::Off,
        }
    }
}

#[derive(Serialize)]
pub(super) struct Question {
    review_id: Uuid,
    model: String,
    provider: Provider,
    need: String,
    #[serde(flatten)]
    task: Task,
}

impl Review {
    pub(super) fn review_question(&mut self, preview: Question) -> Result<Value> {
        let result = json!({"finder":preview});
        self.question = Some(preview);
        Ok(result)
    }
}

impl Question {
    pub(super) fn preview(
        team: &PortableTeam,
        config: &Config,
        model: String,
        mode: Mode,
        need: String,
    ) -> Result<Self> {
        Self::new(team, config, model, need, Task::Public { mode })
    }

    pub(super) fn select(
        team: &PortableTeam,
        config: &Config,
        model: String,
        need: String,
        inventory: &PublicInventory,
    ) -> Result<Self> {
        Self::new(
            team,
            config,
            model,
            need,
            Task::Select {
                url: inventory.endpoint().to_owned(),
                operations: inventory.operations().to_vec(),
            },
        )
    }

    pub(super) fn draft(
        team: &PortableTeam,
        config: &Config,
        model: String,
        need: String,
        operation: Id,
        inspection: &PublicInspection,
    ) -> Result<Self> {
        Self::new(
            team,
            config,
            model,
            need,
            Task::Draft {
                url: inspection.endpoint().to_owned(),
                operation,
                definition_sha256: inspection.definition_digest().clone(),
                input_schema: inspection.input_schema().clone(),
            },
        )
    }

    fn new(
        team: &PortableTeam,
        config: &Config,
        model: String,
        need: String,
        task: Task,
    ) -> Result<Self> {
        let provider = *providers(team, config)
            .get(model.as_str())
            .ok_or("Choose a team model.")?;
        ReadLead::prompt(&need, task.search() == Search::Core)
            .ok_or("Expected a public description of 1–256 bytes.")?;
        Ok(Self {
            review_id: Uuid::new_v4(),
            model,
            provider,
            task,
            need,
        })
    }

    pub(super) async fn query(
        self,
        team: &PortableTeam,
        config: &Config,
        review_id: Uuid,
        confirm: String,
        review: &Review,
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
            search: self.task.search(),
        };
        let finder = Finder {
            settings: &settings,
            config,
        };
        // Recheck the host's selection. Only the approved fields enter a
        // fresh model context. A suggestion cannot alter the stored read.
        let answer = match self.task {
            Task::Public {
                mode: Mode::Suggest | Mode::Web,
            } => Box::pin(finder.discover(&self.need))
                .await
                .map(|found| match found {
                    Discovery::Read(lead) => suggestion(&lead),
                    Discovery::Connector(service) => json!({"connector":service}),
                    Discovery::Hosted(service) => json!({"hosted":service}),
                }),
            Task::Public { mode } => {
                Box::pin(finder.ask_public(self.need, matches!(mode, Mode::Keywords)))
                    .await
                    .map(|answer| match answer {
                        Answer::Keywords(keywords) => json!({"keywords":keywords}),
                        Answer::Read(found) => suggestion(&found.lead),
                    })
            }
            Task::Select { url, operations } => {
                let inventory = review
                    .inventory
                    .as_ref()
                    .filter(|i| i.endpoint() == url && i.operations() == operations)
                    .ok_or("The listing changed. Review the public question again.")?;
                Box::pin(finder.suggest_listed(&self.need, inventory))
                    .await
                    .map(|lead| suggestion(&lead))
            }
            Task::Draft {
                url,
                operation,
                definition_sha256,
                input_schema,
            } => {
                let inspection = review
                    .inspected
                    .get(&(url, operation.clone()))
                    .filter(|i| {
                        i.definition_digest() == &definition_sha256
                            && i.input_schema() == &input_schema
                    })
                    .ok_or("The definition changed. Review the public question again.")?;
                Box::pin(finder.draft_checked(&self.need, operation.as_str(), inspection))
                    .await
                    .map(|args| json!({"public_arguments":args}))
            }
        };
        Ok(answer.unwrap_or_else(|_| json!({
            "finder_error":"Finder returned no usable suggestion. Check the model and search settings, refine the public question or choose a source manually."
        })))
    }
}

fn suggestion(lead: &ReadLead) -> Value {
    json!({"lead":{
        "provider":lead.provider, "source":lead.source, "operation":lead.operation,
        "rationale":lead.rationale, "public_arguments":lead.public_arguments
    }})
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

    #[tokio::test]
    async fn browser_cannot_supply_the_listing_or_definition() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("state");
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let config = Config::default();
        let mut review = Review::open(&team, TEAM, &config, &root).await?;
        let url = "https://example.org/tools";
        let select = json!({"action":"finder_select", "model":MODEL, "url":url, "need":"Transit"});
        let draft = json!({"action":"finder_draft", "model":MODEL, "url":url, "need":"Transit",
            "operation":"read", "definition_sha256":ContentDigest::of_bytes(b"definition")});
        for (request, context) in [(select, "operations"), (draft, "input_schema")] {
            for field in [
                context,
                "input_schema_json",
                "mode",
                "search",
                "provider",
                "public_arguments",
            ] {
                let mut forged = request.clone();
                forged[field] = json!("outside");
                assert!(serde_json::from_value::<Action>(forged).is_err());
            }
            review
                .act(&team, TEAM, &config, &root, preview(Mode::Web))
                .await?;
            assert!(review.question.is_some());
            let command = serde_json::from_value::<Action>(request)?;
            assert!(
                review
                    .act(&team, TEAM, &config, &root, command)
                    .await
                    .is_err()
            );
            assert!(review.question.is_none());
        }
        for mode in ["select", "draft"] {
            let request =
                json!({"action":"finder_preview","model":MODEL,"need":"Transit","mode":mode});
            assert!(serde_json::from_value::<Action>(request).is_err());
        }
        assert!(!root.exists());
        Ok(())
    }

    #[tokio::test]
    async fn disclosure_is_specific_to_the_task_and_requires_the_reviewed_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("state");
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let config = Config::default();
        let review = Review::open(&team, TEAM, &config, &root).await?;
        let url = "https://example.org/tools".to_owned();
        let pin = ContentDigest::of_bytes(b"definition");
        let schema =
            json!({"type":"object","properties":{"index":{"type":"integer", "maximum":u64::MAX}}});
        let select = Task::Select {
            url: url.clone(),
            operations: vec!["read".into()],
        };
        let draft = Task::Draft {
            url: url.clone(),
            operation: Id::new("read")?,
            definition_sha256: pin.clone(),
            input_schema: schema.clone(),
        };
        for (task, expected) in [
            (
                select,
                json!({"mode":"select","url":url,"operations":["read"]}),
            ),
            (
                draft,
                json!({"mode":"draft","operation":"read","definition_sha256":pin,"input_schema_json":serde_json::to_string_pretty(&schema)?}),
            ),
        ] {
            assert!(task.search() == Search::Off);
            assert_eq!(json!(task), expected);
            let question = Question::new(&team, &config, MODEL.into(), "Transit".into(), task)?;
            let id = question.review_id;
            let err = question
                .query(&team, &config, id, "find".into(), &review)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("changed"));
        }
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
