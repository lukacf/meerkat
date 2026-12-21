//! A reviewed public question is distinct from approving a destination.
//! The browser receives a short-lived handle. Only the host retains
//! the model, search choice and the exact operator-supplied description.
use super::super::finder::{Answer, Discovery, Finder, Search, Settings, check_host, model_id};
use super::{ContentDigest, Id, PortableTeam, Result, Review};
use meerkat_connect::provisioning::http::{PublicInspection, PublicInventory};
use meerkat_connect::provisioning::lead::ReadLead;
use meerkat_connect::provisioning::research::registry::{NpmListing, PackageListing, Registry};
use meerkat_core::{Config, Provider};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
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
pub(crate) fn providers<'a>(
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

// Resolve both fields from this planner's installation. The browser can
// identify a receipt but cannot attach an arbitrary schema to a question.
#[derive(Serialize, PartialEq)]
struct InstalledDraft {
    #[serde(skip)]
    tool: String,
    receipt_sha256: ContentDigest,
    operation: Id,
    input_schema_json: String,
}

impl InstalledDraft {
    fn resolve(review: &Review, tool: &str, pin: &ContentDigest) -> Result<Self> {
        let item = review
            .installed
            .get(tool)
            .filter(|record| {
                record.view["tool"] == tool && record.view["receipt_sha256"] == pin.as_str()
            })
            .ok_or("The package selection changed. Review the installation again.")?;
        let input_schema_json = item
            .input_schema_json
            .clone()
            .ok_or("No fresh package schema in this review.")?;
        Ok(Self {
            tool: tool.to_owned(),
            receipt_sha256: pin.clone(),
            operation: serde_json::from_value(item.view["software"]["raw_operation"].clone())?,
            input_schema_json,
        })
    }
}

// Only the host can build a disclosure from an actual listing or an
// inspected definition. These modes are deliberately absent from Mode,
// the set of methods a browser can name in an ordinary public question.
#[derive(Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum Task {
    InstalledDraft(InstalledDraft),
    Packages {
        packages: Vec<ReviewedPackage>,
    },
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
    Public {
        mode: Mode,
    },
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
            Self::InstalledDraft(_)
            | Self::Packages { .. }
            | Self::Select { .. }
            | Self::Draft { .. } => Search::Off,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Question {
    review_id: Uuid,
    model: String,
    provider: Provider,
    need: String,
    #[serde(flatten)]
    task: Task,
}

enum Source<'a> {
    Startup(&'a Review),
    Live(LiveSource<'a>),
}

// A live question borrows exactly one kind of evidence from the host.
// A registry record identifies software, never an approval to install it.
pub(crate) enum LiveSource<'a> {
    Keywords,
    Inventory(&'a PublicInventory),
    Inspection(&'a PublicInspection),
    Packages(&'a Registry),
}

impl Review {
    pub(super) fn review_question(&mut self, preview: Question) -> Result<Value> {
        let result = json!({"finder":preview});
        self.question = Some(preview);
        Ok(result)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum ReviewedPackage {
    Mcpb(PackageListing),
    Npm(NpmListing),
}

fn retained_packages(registry: &Registry) -> Result<Vec<ReviewedPackage>> {
    Ok(unambiguous_packages(
        &registry.packages()?,
        &registry.npm_packages()?,
    ))
}

// Compare each listing with all retained pages, including those outside
// the operator's selection. Confirmation repeats this same check.
fn unambiguous_packages(mcpb: &[PackageListing], npm: &[NpmListing]) -> Vec<ReviewedPackage> {
    mcpb.iter()
        .filter(|row| !row.conflicts_with(mcpb))
        .cloned()
        .map(ReviewedPackage::Mcpb)
        .chain(
            npm.iter()
                .filter(|row| !row.conflicts_with(npm))
                .cloned()
                .map(ReviewedPackage::Npm),
        )
        .collect()
}

pub(crate) fn package_id(record: &Value) -> Result<ContentDigest> {
    Ok(ContentDigest::of_bytes(&toolkit_package::canonical_json(
        record,
    )?))
}

// A browser can choose from previous pages but cannot supply any listing
// contents or override a publisher, version, release URL or digest.
pub(crate) fn identify_packages(mut result: Value) -> Result<Value> {
    for (list, field) in [
        ("packages", "package_ids"),
        ("npm_packages", "npm_package_ids"),
    ] {
        if let Some(rows) = result[list].as_array() {
            let ids = rows.iter().map(package_id).collect::<Result<Vec<_>>>()?;
            result[field] = json!(ids);
        }
    }
    Ok(result)
}

fn selected_packages(
    known: Vec<ReviewedPackage>,
    ids: &[ContentDigest],
) -> Result<Vec<ReviewedPackage>> {
    if !(1..=16).contains(&ids.len()) {
        return Err("Choose between one and sixteen package listings.".into());
    }
    let mut records = BTreeMap::new();
    for row in known {
        records.insert(package_id(&json!(row))?.to_string(), row);
    }
    ids.iter()
        .map(|id| {
            records
                .remove(id.as_str())
                .ok_or_else(|| "Choose distinct packages listed during this review.".into())
        })
        .collect()
}

impl Question {
    pub(crate) fn id(&self) -> Uuid {
        self.review_id
    }

    pub(super) fn is_package(&self) -> bool {
        matches!(self.task, Task::Packages { .. } | Task::InstalledDraft(_))
    }

    pub(super) fn installed(
        team: &PortableTeam,
        config: &Config,
        model: String,
        need: String,
        review: &Review,
        tool: String,
        receipt: ContentDigest,
    ) -> Result<Self> {
        let draft = InstalledDraft::resolve(review, &tool, &receipt)?;
        Self::new(team, config, model, need, Task::InstalledDraft(draft))
    }

    pub(crate) fn packages(
        team: &PortableTeam,
        config: &Config,
        model: String,
        need: String,
        registry: &Registry,
        ids: &[ContentDigest],
    ) -> Result<Self> {
        let packages = selected_packages(retained_packages(registry)?, ids)?;
        Self::new(team, config, model, need, Task::Packages { packages })
    }

    pub(crate) fn preview(
        team: &PortableTeam,
        config: &Config,
        model: String,
        mode: Mode,
        need: String,
    ) -> Result<Self> {
        Self::new(team, config, model, need, Task::Public { mode })
    }

    pub(crate) fn select(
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

    pub(crate) fn draft(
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
        self.execute(team, config, review_id, confirm, Source::Startup(review))
            .await
    }

    /// The running host checks the listing handle and selected operation
    /// before passing the corresponding retained snapshot to Finder.
    pub(crate) async fn query_live(
        self,
        team: &PortableTeam,
        config: &Config,
        review_id: Uuid,
        confirm: String,
        source: LiveSource<'_>,
    ) -> Result<Value> {
        self.execute(team, config, review_id, confirm, Source::Live(source))
            .await
    }

    async fn execute(
        self,
        team: &PortableTeam,
        config: &Config,
        review_id: Uuid,
        confirm: String,
        source: Source<'_>,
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
        let answer = match (self.task, source) {
            (Task::InstalledDraft(draft), Source::Startup(review)) => {
                if InstalledDraft::resolve(review, &draft.tool, &draft.receipt_sha256)? != draft {
                    return Err("The package changed. Review the public question again.".into());
                }
                let schema = toolkit_package::strict_mcpb_json(draft.input_schema_json.as_bytes())?;
                let validator = jsonschema::validator_for(&schema)
                    .map_err(|_| "Invalid reviewed input schema.")?;
                Box::pin(finder.draft_values(&self.need, draft.operation.as_str(), &schema))
                    .await
                    .and_then(|args| {
                        if args.is_empty() {
                            return Err("Enter arguments manually for an unfiltered read.".into());
                        }
                        let value = serde_json::to_value(args)?;
                        if !validator.is_valid(&value) {
                            return Err("Draft does not match the reviewed package schema.".into());
                        }
                        Ok(json!({"public_arguments":value}))
                    })
            }
            (Task::Packages { packages }, Source::Startup(Review { registry, .. }))
            | (Task::Packages { packages }, Source::Live(LiveSource::Packages(registry))) => {
                let retained = retained_packages(registry)?;
                if packages.iter().any(|row| !retained.contains(row)) {
                    return Err(
                        "The directory results changed. Review the public question again.".into(),
                    );
                }
                // Only static operator messages cross this boundary. Neither
                // model output nor provider diagnostics become error text.
                return Ok(Box::pin(finder.recommend_package(&self.need, &packages))
                    .await
                    .unwrap_or_else(|reason| json!({"finder_error": reason})));
            }
            (
                Task::Public {
                    mode: Mode::Suggest | Mode::Web,
                },
                Source::Startup(_),
            ) => Box::pin(finder.discover(&self.need))
                .await
                .map(|found| match found {
                    Discovery::Read(lead) => suggestion(&lead),
                    Discovery::Connector(service) => json!({"connector":service}),
                    Discovery::Hosted(service) => json!({"hosted":service}),
                }),
            (
                Task::Public {
                    mode: mode @ Mode::Keywords,
                },
                Source::Startup(_) | Source::Live(LiveSource::Keywords),
            )
            | (
                Task::Public {
                    mode: mode @ Mode::Exa,
                },
                Source::Startup(_),
            ) => Box::pin(finder.ask_public(self.need, matches!(mode, Mode::Keywords)))
                .await
                .map(|answer| match answer {
                    Answer::Keywords(keywords) => json!({"keywords":keywords}),
                    Answer::Read(found) => suggestion(&found.lead),
                }),
            (Task::Select { url, operations }, source) => {
                let inventory = match source {
                    Source::Startup(review) => review.inventory.as_ref(),
                    Source::Live(LiveSource::Inventory(inventory)) => Some(inventory),
                    Source::Live(_) => None,
                }
                .filter(|i| i.endpoint() == url && i.operations() == operations)
                .ok_or("The listing changed. Review the public question again.")?;
                Box::pin(finder.suggest_listed(&self.need, inventory))
                    .await
                    .map(|lead| suggestion(&lead))
            }
            (
                Task::Draft {
                    url,
                    operation,
                    definition_sha256,
                    input_schema,
                },
                source,
            ) => {
                let inspection = match source {
                    Source::Startup(review) => {
                        review.inspected.get(&(url.clone(), operation.clone()))
                    }
                    Source::Live(LiveSource::Inspection(inspection)) => Some(inspection),
                    Source::Live(_) => None,
                }
                .filter(|i| {
                    i.endpoint() == url
                        && i.definition_digest() == &definition_sha256
                        && i.input_schema() == &input_schema
                })
                .ok_or("The definition changed. Review the public question again.")?;
                Box::pin(finder.draft_checked(&self.need, operation.as_str(), inspection))
                    .await
                    .map(|args| json!({"public_arguments":args}))
            }
            (_, Source::Live(_)) => {
                return Err("This Finder question is unavailable on a running colony.".into());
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

    #[test]
    fn later_conflicts_invalidate_earlier_selections_without_hiding_other_packages() -> Result<()> {
        let first = PackageListing {
            name: "org.example/weather".into(),
            version: "1".into(),
            archive_url: "https://example.org/weather.mcpb".into(),
            archive_sha256: ContentDigest::of_bytes(b"first"),
        };
        let other = PackageListing {
            archive_url: "https://example.org/other.mcpb".into(),
            ..first.clone()
        };
        let npm = NpmListing {
            name: "org.example/weather".into(),
            version: "1".into(),
            package: "@example/weather".into(),
            package_version: "1.0.0".into(),
        };
        let mut archives = vec![first.clone(), other.clone()];
        let mut packages = vec![npm.clone()];
        let ids = [package_id(&json!(first))?, package_id(&json!(npm))?];
        let selected = selected_packages(unambiguous_packages(&archives, &packages), &ids)?;
        archives.push(PackageListing {
            name: "org.example/changed".into(),
            archive_sha256: ContentDigest::of_bytes(b"changed"),
            ..first
        });
        let retained = unambiguous_packages(&archives, &packages);
        assert!(!retained.contains(&selected[0]));
        assert!(retained.contains(&selected[1]));
        assert!(selected_packages(retained, &ids[..1]).is_err());
        packages.push(NpmListing {
            package_version: "2.0.0".into(),
            ..npm
        });
        let retained = unambiguous_packages(&archives, &packages);
        assert_eq!(retained, [ReviewedPackage::Mcpb(other)]);
        assert!(selected_packages(retained, &ids[1..]).is_err());
        Ok(())
    }

    #[test]
    fn package_only_page_ids_bind_exact_records_in_reviewed_order() -> Result<()> {
        let first = PackageListing {
            name: "org.example/weather".into(),
            version: "1".into(),
            archive_url: "https://example.org/weather.mcpb".into(),
            archive_sha256: ContentDigest::of_bytes(b"first"),
        };
        let changed = PackageListing {
            archive_url: "https://example.org/weather-next.mcpb".into(),
            archive_sha256: ContentDigest::of_bytes(b"changed"),
            ..first.clone()
        };
        let first = ReviewedPackage::Mcpb(first);
        let changed = ReviewedPackage::Mcpb(changed);
        let npm = ReviewedPackage::Npm(NpmListing {
            name: "org.example/weather".into(),
            version: "1".into(),
            package: "@example/weather".into(),
            package_version: "1.0.0".into(),
        });
        let known = vec![first.clone(), changed.clone(), npm.clone()];
        let page = identify_packages(
            json!({"listings":[], "packages":[first,changed], "npm_packages":[npm]}),
        )?;
        let mut ids: Vec<ContentDigest> = serde_json::from_value(page["package_ids"].clone())?;
        ids.push(serde_json::from_value(page["npm_package_ids"][0].clone())?);
        assert_ne!(ids[0], ids[1]);
        let mut reversed = ids.clone();
        reversed.reverse();
        assert_eq!(
            selected_packages(known.clone(), &reversed)?,
            [npm, changed, first.clone()]
        );
        assert!(selected_packages(vec![first], &ids).is_err());
        assert!(selected_packages(known.clone(), &[ids[0].clone(), ids[0].clone()]).is_err());
        assert!(selected_packages(known, &[]).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn live_packages_require_the_reviewed_registry_even_after_confirmation() -> Result<()> {
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let config = Config::default();
        let registry = Registry::default();
        let row = PackageListing {
            name: "org.example/weather".into(),
            version: "1".into(),
            archive_url: "https://example.org/weather.mcpb".into(),
            archive_sha256: ContentDigest::of_bytes(b"first"),
        };
        let id = package_id(&json!(row))?;
        assert!(
            Question::packages(
                &team,
                &config,
                MODEL.into(),
                "Weather".into(),
                &registry,
                &[id]
            )
            .is_err()
        );
        // The selected records were available at preview, but the window
        // supplied at confirmation no longer contains this release.
        let task = Task::Packages {
            packages: vec![ReviewedPackage::Mcpb(row.clone())],
        };
        assert!(task.search() == Search::Off);
        let question = Question::new(&team, &config, MODEL.into(), "Weather".into(), task)?;
        assert_eq!(json!(question)["packages"], json!([row]));
        let review_id = question.id();
        let error = question
            .query_live(
                &team,
                &config,
                review_id,
                "find".into(),
                LiveSource::Packages(&registry),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("directory results changed"));
        Ok(())
    }

    fn preview(mode: Mode) -> Action {
        Action::FinderPreview {
            model: MODEL.into(),
            mode,
            need: "Public transit".into(),
        }
    }

    #[tokio::test]
    async fn live_keywords_recheck_confirmation_and_the_host_route() -> Result<()> {
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let config = Config::default();
        let keywords = || {
            Question::preview(
                &team,
                &config,
                MODEL.into(),
                Mode::Keywords,
                "Transit".into(),
            )
        };
        let first = keywords()?;
        let next = keywords()?;
        assert_eq!(
            json!(first),
            json!({
                "review_id":first.review_id, "mode":"keywords", "need":"Transit",
                "model":MODEL, "provider":"openai"
            })
        );
        let id = next.review_id;
        let mut changed = Config::default();
        changed.confinement.all = Some(meerkat_core::LaunchConfinement::TrustedHost);
        let blocked = keywords()?;
        let blocked_id = blocked.review_id;
        let mut rerouted = keywords()?;
        rerouted.provider = Provider::Anthropic;
        let rerouted_id = rerouted.review_id;
        for (question, host, review_id, confirm) in [
            (first, &config, id, "find"),
            (next, &config, id, "search"),
            (blocked, &changed, blocked_id, "find"),
            (rerouted, &config, rerouted_id, "find"),
        ] {
            let error = question
                .query_live(&team, host, review_id, confirm.into(), LiveSource::Keywords)
                .await
                .unwrap_err();
            assert_eq!(
                error.to_string(),
                "Review the public question and search choice again."
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn keyword_questions_exclude_discovery_and_packages() -> Result<()> {
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let config = Config::default();
        for task in [
            Task::Public {
                mode: Mode::Suggest,
            },
            Task::Public { mode: Mode::Web },
            Task::Public { mode: Mode::Exa },
            Task::Packages { packages: vec![] },
            Task::InstalledDraft(InstalledDraft {
                tool: "private_tool".into(),
                receipt_sha256: ContentDigest::of_bytes(b"receipt"),
                operation: Id::new("read")?,
                input_schema_json: "{}".into(),
            }),
        ] {
            let question = Question::new(&team, &config, MODEL.into(), "Transit".into(), task)?;
            let id = question.review_id;
            let error = question
                .query_live(&team, &config, id, "find".into(), LiveSource::Keywords)
                .await
                .unwrap_err();
            assert_eq!(
                error.to_string(),
                "This Finder question is unavailable on a running colony."
            );
        }
        Ok(())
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
        let installed = json!({"action":"finder_installed_draft","model":MODEL,"need":"Transit",
            "tool":"read_launch","receipt_sha256":ContentDigest::of_bytes(b"receipt")});
        for (request, context) in [
            (select, "operations"),
            (draft, "input_schema"),
            (installed, "operation"),
        ] {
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
        for mode in ["select", "draft", "installed_draft"] {
            let request =
                json!({"action":"finder_preview","model":MODEL,"need":"Transit","mode":mode});
            assert!(serde_json::from_value::<Action>(request).is_err());
        }
        assert!(!root.exists());
        Ok(())
    }

    #[tokio::test]
    async fn installed_draft_requires_this_planners_exact_installation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("state");
        let team = PortableTeam::parse("launch-brief", TEAM)?;
        let config = Config::default();
        let mut review = Review::open(&team, TEAM, &config, &root).await?;
        let receipt = ContentDigest::of_bytes(b"receipt");
        let text = r#"{ "type":"object", "maxProperties":2 }"#;
        let tool = "read_launch";
        let item = super::super::package::Installed {
            view: json!({"tool":tool,"receipt_sha256":receipt,"software":{"raw_operation":"read"}}),
            input_schema_json: Some(text.to_owned()),
        };
        review.installed.insert(tool.into(), item);
        assert!(InstalledDraft::resolve(&review, tool, &ContentDigest::of_bytes(b"old")).is_err());
        assert!(InstalledDraft::resolve(&review, "other", &receipt).is_err());
        let q = Question::installed(
            &team,
            &config,
            MODEL.into(),
            "Transit".into(),
            &review,
            tool.into(),
            receipt.clone(),
        )?;
        assert!(q.is_package());
        assert_eq!(json!(q)["input_schema_json"], text);
        let id = q.review_id;
        review.installed.get_mut(tool).unwrap().input_schema_json = None;
        assert!(
            q.query(&team, &config, id, "find".into(), &review)
                .await
                .is_err()
        );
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
        let select = || Task::Select {
            url: url.clone(),
            operations: vec!["read".into()],
        };
        let operation = Id::new("read")?;
        let draft = || Task::Draft {
            url: url.clone(),
            operation: operation.clone(),
            definition_sha256: pin.clone(),
            input_schema: schema.clone(),
        };
        let installed = Task::InstalledDraft(InstalledDraft {
            tool: "private_host_tool".into(),
            receipt_sha256: pin.clone(),
            operation: Id::new("read")?,
            input_schema_json: schema.to_string(),
        });
        for (task, expected) in [
            (
                installed,
                json!({"mode":"installed_draft","operation":"read","receipt_sha256":pin,"input_schema_json":schema.to_string()}),
            ),
            (
                select(),
                json!({"mode":"select","url":url,"operations":["read"]}),
            ),
            (
                draft(),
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
        for task in [select(), draft()] {
            let question = Question::new(&team, &config, MODEL.into(), "Transit".into(), task)?;
            let id = question.review_id;
            let error = question
                .query_live(&team, &config, id, "find".into(), LiveSource::Keywords)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("changed"));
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
