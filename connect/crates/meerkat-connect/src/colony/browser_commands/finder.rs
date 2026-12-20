//! Finder can advise on a public read. Its only authority is a single
//! operator-confirmed question about the host's current listing or schema.
use super::{Commands, Host, REVIEW_TTL, Request, Result, Review, STALE, Window, packages};
use crate::{
    ContentDigest, Id, PortableTeam,
    startup_review::finder::{LiveSource, Mode, Question, providers},
};
use meerkat_connect::provisioning::research::registry::Registry;
use meerkat_core::Config;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Instant;
use uuid::Uuid;

const INVALID: &str = "Choose a team model and enter a public question of 1–256 bytes.";
const EXPIRED: &str = "Review the public question again before asking Finder.";

// Other startup modes can contact search services. Only keywords can
// be requested without a current listing or an inspected operation.
pub(super) fn keywords<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Mode, D::Error> {
    match String::deserialize(input)?.as_str() {
        "keywords" => Ok(Mode::Keywords),
        _ => Err(serde::de::Error::custom("expected keywords")),
    }
}

pub(super) fn package_ids<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Vec<ContentDigest>, D::Error> {
    let ids = Vec::<ContentDigest>::deserialize(input)?;
    if !(1..=16).contains(&ids.len()) || ids.iter().enumerate().any(|(i, id)| ids[..i].contains(id))
    {
        return Err(serde::de::Error::custom(
            "expected 1–16 distinct package IDs",
        ));
    }
    Ok(ids)
}

fn package_registry<'a>(review: &Review, registry: &'a mut Window) -> Result<&'a Registry> {
    if !packages::available(review) {
        return Err(STALE);
    }
    registry.package_registry()
}

enum Source {
    Keywords,
    Packages,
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
    fn resolve<'a>(&self, review: &Review, registry: &'a mut Window) -> Result<LiveSource<'a>> {
        match self {
            Self::Keywords => Ok(LiveSource::Keywords),
            Self::Packages => Ok(LiveSource::Packages(package_registry(review, registry)?)),
            Self::Inventory { id, url } => Ok(LiveSource::Inventory(registry.inventory(*id, url)?)),
            Self::Inspection {
                id,
                url,
                operation,
                digest,
            } => {
                let (_, inspection) = registry.inspection(*id, url, operation, digest.as_str())?;
                Ok(LiveSource::Inspection(inspection))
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
        host: &Host<'_>,
        registry: &mut Window,
        review_id: Uuid,
        confirm: String,
    ) -> Result<Value> {
        let source = self.source.resolve(host.review, registry)?;
        let answer = Box::pin(self.question.query_live(
            team,
            host.inputs.config,
            review_id,
            confirm,
            source,
        ))
        .await
        .map_err(|_| EXPIRED)?;
        // A slow model can outlive the listing or the shared registry window.
        // The answer must still refer to a choice the operator can use.
        self.source.resolve(host.review, registry)?;
        Ok(answer)
    }
}

impl Commands {
    fn finder_team<'a>(&mut self, review: &'a Review) -> Result<&'a PortableTeam> {
        if self.registry(review).is_none() || review.live_reads.is_none() {
            return Err(STALE);
        }
        review.finder_team.as_deref().ok_or(STALE)
    }

    pub(super) fn finder_controls(
        &mut self,
        review: &Review,
        config: &Config,
        controls: &mut Value,
    ) {
        if let Ok(team) = self.finder_team(review) {
            let routes = providers(team, config);
            if !routes.is_empty() && controls["live_installed_reads"] == true {
                controls["live_package_finder"] = json!(true);
            }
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
        if let Request::FinderQuery { review_id, confirm } = request {
            let pending = self.take_question(host.review, review_id)?;
            host.check()?;
            let team = self.finder_team(host.review)?;
            let answer = pending
                .query(team, host, &mut self.registry, review_id, confirm)
                .await?;
            host.check()?;
            return Ok(answer);
        }
        host.check()?;
        let team = self.finder_team(host.review)?;
        self.preview_question(request, host.review, team, host.inputs.config)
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
            Request::FinderPackages {
                model,
                need,
                package_ids,
            } => (
                Question::packages(
                    team,
                    config,
                    model,
                    need,
                    package_registry(review, &mut self.registry)?,
                    &package_ids,
                ),
                Source::Packages,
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
        let question = question.map_err(|_| match source {
            Source::Packages => "Choose current package listings, a team model and a public question of 1–256 bytes.",
            _ => INVALID,
        })?;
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

    fn package_request() -> Value {
        json!({"action":"finder_packages","need":"Transit","model":MODEL,
            "package_ids":[ContentDigest::of_bytes(b"transit")]})
    }

    fn selections() -> [Value; 3] {
        let url = "https://example.org/mcp";
        let inventory_id = Uuid::new_v4();
        [
            package_request(),
            json!({"action":"finder_select","need":"Transit","model":MODEL,"url":url,
                "inventory_id":inventory_id}),
            json!({"action":"finder_draft","need":"Transit","model":MODEL,"url":url,
                "inventory_id":inventory_id,"operation":"read",
                "definition_sha256":ContentDigest::of_bytes(b"read")}),
        ]
    }

    #[test]
    fn running_finder_only_accepts_typed_selections_and_confirmation() {
        let [packages, select, draft] = selections();
        let query = json!({"action":"finder_query","review_id":Uuid::new_v4(),"confirm":"find"});
        for request in [preview(), packages, select, draft, query] {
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
                "tool",
                "packages",
                "package_ids",
                "npm_packages",
                "npm_package_ids",
                "package",
                "package_version",
                "selection_id",
                "archive_url",
                "archive_sha256",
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
            json!("packages"),
            json!({"keywords":null}),
            Value::Null,
        ] {
            let mut request = preview();
            request["mode"] = mode;
            assert!(serde_json::from_value::<Request>(request).is_err());
        }
    }

    #[test]
    fn package_selection_requires_one_to_sixteen_distinct_ordered_digests() {
        let ids = (0_u8..17)
            .map(|n| ContentDigest::of_bytes(&[n]))
            .collect::<Vec<_>>();
        let mut request = package_request();
        request["package_ids"] = json!(&ids[..16]);
        assert!(matches!(
            serde_json::from_value::<Request>(request.clone()),
            Ok(Request::FinderPackages { package_ids, .. }) if package_ids == ids[..16]
        ));
        for bad in [
            Value::Null,
            json!([]),
            json!(ids[0]),
            json!([null]),
            json!(["A".repeat(64)]),
            json!(["a".repeat(63)]),
            json!([ids[0], ids[1], ids[0]]),
            json!(ids),
        ] {
            request["package_ids"] = bad;
            assert!(serde_json::from_value::<Request>(request.clone()).is_err());
        }
    }

    #[tokio::test]
    async fn package_finder_requires_live_installation_and_an_available_team_model()
    -> crate::Result<()> {
        let root = tempfile::tempdir()?;
        let store = toolkit_store::SqliteStore::open(root.path().join("finder.sqlite"))?;
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let existing = crate::catalog(
            &team,
            Some(include_bytes!(
                "../../../examples/portable_team/launch-brief.history.json"
            )),
        )?;
        let live = meerkat_connect::portable::live::LiveReads::open(
            store,
            Uuid::new_v4(),
            &team,
            &existing,
        )
        .await?;
        let mut review = Review {
            finder_team: Some(team.into()),
            allow_public: true,
            live_reads: Some(live),
            ..Default::default()
        };
        let mut commands = Commands::default();
        let config = Config::default();
        let mut view = json!({});
        commands.finder_controls(&review, &config, &mut view);
        assert_eq!(view["finder_models"], json!([MODEL]));
        assert!(view.get("live_package_finder").is_none());
        let enabled = |review: &Review, config: &Config| {
            let mut view = json!({"live_installed_reads":true});
            Commands::default().finder_controls(review, config, &mut view);
            view["live_package_finder"] == true
        };
        assert!(enabled(&review, &config));
        let mut blocked = Config::default();
        blocked.confinement.all = Some(meerkat_core::LaunchConfinement::TrustedHost);
        assert!(!enabled(&review, &blocked));
        let team = commands.finder_team(&review)?;
        assert!(
            commands
                .preview_question(
                    serde_json::from_value(package_request())?,
                    &review,
                    team,
                    &config,
                )
                .is_err()
        );
        assert!(commands.question.is_none());
        assert_eq!(commands.registry.remaining(), 8);
        review.allow_public = false;
        assert!(!enabled(&review, &config));
        review.allow_public = true;
        review.live_reads = None;
        assert!(!enabled(&review, &config));
        Ok(())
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
