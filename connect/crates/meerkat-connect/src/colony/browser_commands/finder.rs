//! Finder can advise on a public read. Its only authority is a single
//! operator-confirmed question about the host's current listing or schema.
use super::{Commands, Host, REVIEW_TTL, Request, Result, Review, STALE, Window};
use crate::{
    ContentDigest, Id, PortableTeam,
    startup_review::finder::{Mode, Question, providers},
};
use meerkat_connect::provisioning::http::{PublicInspection, PublicInventory};
use meerkat_core::Config;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Instant;
use uuid::Uuid;

const INVALID: &str = "Choose a team model and enter a public question of 1–256 bytes.";
const EXPIRED: &str = "Review the public question again before asking Finder.";

// Other startup modes can contact search services. A running colony only
// offers keywords, the current listing and the inspected operation.
pub(super) fn keywords<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Mode, D::Error> {
    match String::deserialize(input)?.as_str() {
        "keywords" => Ok(Mode::Keywords),
        _ => Err(serde::de::Error::custom("expected keywords")),
    }
}

enum Source {
    Keywords,
    Inventory {
        id: Uuid,
        url: String,
    },
    Inspection {
        id: Uuid,
        url: String,
        operation: Id,
        digest: ContentDigest,
    },
}

impl Source {
    fn resolve<'a>(
        &self,
        registry: &'a mut Window,
    ) -> Result<(Option<&'a PublicInventory>, Option<&'a PublicInspection>)> {
        match self {
            Self::Keywords => Ok((None, None)),
            Self::Inventory { id, url } => Ok((Some(registry.inventory(*id, url)?), None)),
            Self::Inspection {
                id,
                url,
                operation,
                digest,
            } => {
                let (_, inspection) = registry.inspection(*id, url, operation, digest.as_str())?;
                Ok((None, Some(inspection)))
            }
        }
    }
}

pub(super) struct Pending {
    offered: Instant,
    deployment: String,
    live_revision: usize,
    source: Source,
    question: Question,
}

impl Pending {
    async fn query(
        self,
        team: &PortableTeam,
        config: &Config,
        registry: &mut Window,
        review_id: Uuid,
        confirm: String,
    ) -> Result<Value> {
        let (inventory, inspection) = self.source.resolve(registry)?;
        let answer = Box::pin(
            self.question
                .query_live(team, config, review_id, confirm, inventory, inspection),
        )
        .await
        .map_err(|_| EXPIRED)?;
        // A slow model can outlive the listing or the shared registry window.
        // The answer must still refer to a choice the operator can use.
        self.source.resolve(registry)?;
        Ok(answer)
    }
}

impl Commands {
    fn finder_team<'a>(&mut self, host: &Host<'a>) -> Result<&'a PortableTeam> {
        if self.registry(host.review).is_none() || host.review.live_reads.is_none() {
            return Err(STALE);
        }
        host.review.finder_team.as_deref().ok_or(STALE)
    }

    pub(super) fn finder_controls(&mut self, host: &Host<'_>, controls: &mut Value) {
        if let Ok(team) = self.finder_team(host) {
            let routes = providers(team, host.inputs.config);
            controls["finder_models"] = json!(routes.keys().collect::<Vec<_>>());
            controls["finder_providers"] = json!(routes);
        }
    }

    fn take_question(&mut self, review: &Review, id: Uuid) -> Result<Box<Pending>> {
        self.question
            .take_if(|pending| pending.question.id() == id)
            .filter(|pending| {
                pending.offered.elapsed() < REVIEW_TTL
                    && pending.deployment == review.flows.binding
                    && pending.live_revision == review.live_revision
            })
            .ok_or(EXPIRED)
    }

    pub(super) async fn finder(&mut self, request: Request, host: &Host<'_>) -> Result<Value> {
        // Take before checking the host or awaiting the provider. A refusal,
        // cancellation or lost reply must never make this approval reusable.
        let config = host.inputs.config;
        if let Request::FinderQuery { review_id, confirm } = request {
            let pending = self.take_question(host.review, review_id)?;
            host.check()?;
            let team = self.finder_team(host)?;
            let answer = pending
                .query(team, config, &mut self.registry, review_id, confirm)
                .await?;
            host.check()?;
            return Ok(answer);
        }
        host.check()?;
        let team = self.finder_team(host)?;
        self.preview_question(request, host.review, team, config)
    }

    fn preview_question(
        &mut self,
        request: Request,
        review: &Review,
        team: &PortableTeam,
        config: &Config,
    ) -> Result<Value> {
        let (question, source) = match request {
            Request::FinderPreview { model, mode, need } => (
                Question::preview(team, config, model, mode, need),
                Source::Keywords,
            ),
            Request::FinderSelect {
                model,
                need,
                url,
                inventory_id: id,
            } => {
                let inventory = self.registry.inventory(id, &url)?;
                (
                    Question::select(team, config, model, need, inventory),
                    Source::Inventory { id, url },
                )
            }
            Request::FinderDraft {
                model,
                need,
                url,
                operation,
                definition_sha256: digest,
                inventory_id: id,
            } => {
                let (selected, inspection) =
                    self.registry
                        .inspection(id, &url, &operation, digest.as_str())?;
                (
                    Question::draft(team, config, model, need, selected.clone(), inspection),
                    Source::Inspection {
                        id,
                        url,
                        operation,
                        digest,
                    },
                )
            }
            _ => return Err(STALE),
        };
        let question = question.map_err(|_| INVALID)?;
        let reply = json!({"finder":question});
        self.question = Some(Box::new(Pending {
            offered: Instant::now(),
            deployment: review.flows.binding.clone(),
            live_revision: review.live_revision,
            source,
            question,
        }));
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEAM: &[u8] = include_bytes!("../../../tests/fixtures/portable/team.json");
    const MODEL: &str = "gpt-6.1-sol";

    fn preview() -> Value {
        json!({"action":"finder_preview","mode":"keywords","need":"Transit","model":MODEL})
    }

    fn selections() -> [Value; 2] {
        let url = "https://example.org/mcp";
        let inventory_id = Uuid::new_v4();
        [
            json!({"action":"finder_select","need":"Transit","model":MODEL,"url":url,
                "inventory_id":inventory_id}),
            json!({"action":"finder_draft","need":"Transit","model":MODEL,"url":url,
                "inventory_id":inventory_id,"operation":"read",
                "definition_sha256":ContentDigest::of_bytes(b"read")}),
        ]
    }

    #[test]
    fn running_finder_only_accepts_typed_selections_and_confirmation() {
        let [select, draft] = selections();
        let query = json!({"action":"finder_query","review_id":Uuid::new_v4(),"confirm":"find"});
        for request in [preview(), select, draft, query] {
            assert!(serde_json::from_value::<Request>(request.clone()).is_ok());
            for key in request.as_object().unwrap().keys() {
                let mut missing = request.clone();
                missing.as_object_mut().unwrap().remove(key);
                assert!(serde_json::from_value::<Request>(missing).is_err(), "{key}");
            }
            for field in [
                "provider",
                "team",
                "search",
                "input_schema",
                "operations",
                "public_arguments",
                "model",
                "mode",
                "need",
                "url",
                "inventory_id",
            ] {
                if request.get(field).is_none() {
                    let mut extra = request.clone();
                    extra[field] = json!("override");
                    assert!(serde_json::from_value::<Request>(extra).is_err(), "{field}");
                }
            }
        }
        for mode in [
            json!("web"),
            json!("exa"),
            json!("suggest"),
            json!("select"),
            json!("draft"),
            json!({"keywords":null}),
            Value::Null,
        ] {
            let mut request = preview();
            request["mode"] = mode;
            assert!(serde_json::from_value::<Request>(request).is_err());
        }
    }

    #[test]
    fn a_question_is_single_use_and_bound_to_the_current_live_review() -> crate::Result<()> {
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let config = Config::default();
        let mut review = Review::default();
        let mut commands = Commands::default();
        let offer = |commands: &mut Commands, review: &Review| -> crate::Result<Uuid> {
            let result = commands.preview_question(
                serde_json::from_value(preview())?,
                review,
                &team,
                &config,
            )?;
            let id = serde_json::from_value(result["finder"]["review_id"].clone())?;
            assert_eq!(
                result,
                json!({"finder":{"review_id":id,"model":MODEL,
                "provider":"openai","mode":"keywords","need":"Transit"}})
            );
            Ok(id)
        };
        let first = offer(&mut commands, &review)?;
        let second = offer(&mut commands, &review)?;
        assert_ne!(first, second);
        // A stale send from one tab must not consume another tab's request.
        assert!(commands.take_question(&review, first).is_err());
        assert_eq!(
            commands.take_question(&review, second)?.question.id(),
            second
        );
        assert!(commands.take_question(&review, second).is_err());

        let expired = offer(&mut commands, &review)?;
        commands.question.as_mut().unwrap().offered -= REVIEW_TTL;
        assert!(commands.take_question(&review, expired).is_err());
        let replaced = offer(&mut commands, &review)?;
        review.live_revision += 1;
        assert!(commands.take_question(&review, replaced).is_err());
        let prior = offer(&mut commands, &review)?;
        review.flows.binding = "other".to_owned();
        assert!(commands.take_question(&review, prior).is_err());
        assert!(commands.question.is_none());
        assert!(commands.pending.is_none());
        Ok(())
    }

    #[test]
    fn browser_fields_cannot_replace_a_retained_listing_or_definition() -> crate::Result<()> {
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let mut commands = Commands::default();
        let mut unknown = preview();
        unknown["model"] = json!("other");
        for request in selections().into_iter().chain([unknown]) {
            assert!(
                commands
                    .preview_question(
                        serde_json::from_value(request)?,
                        &Review::default(),
                        &team,
                        &Config::default(),
                    )
                    .is_err()
            );
            assert!(commands.question.is_none());
        }
        assert_eq!(commands.registry.remaining(), 8);
        Ok(())
    }
}
