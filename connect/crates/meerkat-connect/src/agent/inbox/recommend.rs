//! A recommendation annotates one existing, untrusted directory listing.
//! The host never follows an address supplied by this tool.
use super::{Inbox, Listing, PackageListing, ProposalError, Suggestion};
use async_trait::async_trait;
use meerkat_connect::provisioning::slack;
use meerkat_core::{
    AgentToolDispatcher, ToolCallView, ToolCatalogCapabilities, ToolDef, ToolDispatchContext,
    ToolDispatchOutcome, ToolError, ToolMutationClass, ToolResult,
    approval::review::ReviewEntrySupport,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub(crate) const NAME: &str = "recommend_registry_server";
pub(crate) const PACKAGE: &str = "recommend_registry_package";

pub(crate) fn reserved(name: &str) -> bool {
    matches!(name, NAME | PACKAGE)
}

fn valid_text(need: &str, rationale: &str) -> bool {
    [(need, 256), (rationale, 1024)]
        .into_iter()
        .all(|(text, limit)| {
            !text.trim().is_empty()
                && text.chars().count() <= limit
                && !text.chars().any(char::is_control)
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    name: String,
    version: String,
    endpoint: String,
    need: String,
    rationale: String,
}

impl Selection {
    fn resolve(self, listings: &[Listing]) -> Option<Suggestion> {
        if !valid_text(&self.need, &self.rationale) {
            return None;
        }
        // The model sees page-local results, never the operator's numbering.
        // A second match with different website metadata would be ambiguous.
        let mut matches = listings.iter().filter(|item| {
            item.name == self.name && item.version == self.version && item.endpoint == self.endpoint
        });
        let item = matches.next()?;
        if matches.next().is_some() || slack::requires_registration(&item.endpoint) {
            return None;
        }
        Some(Suggestion::Registry(
            item.clone(),
            self.need,
            self.rationale,
        ))
    }
}

// A model can identify a directory entry but cannot provide the checksum
// the operator must verify independently.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageSelection {
    name: String,
    version: String,
    archive_url: String,
    need: String,
    rationale: String,
}

fn conflicting(item: &PackageListing, packages: &[PackageListing]) -> bool {
    packages.iter().any(|other| {
        other.archive_url == item.archive_url && other.archive_sha256 != item.archive_sha256
    })
}

impl PackageSelection {
    fn resolve(self, packages: &[PackageListing]) -> Option<Suggestion> {
        if !valid_text(&self.need, &self.rationale)
            || [&self.need, &self.rationale].iter().any(|text| {
                text.split(|c: char| !c.is_ascii_hexdigit())
                    .any(|part| part.len() >= 64)
            })
        {
            return None;
        }
        let item = packages.iter().find(|item| {
            item.name == self.name
                && item.version == self.version
                && item.archive_url == self.archive_url
        })?;
        if conflicting(item, packages) {
            return None;
        }
        Some(Suggestion::Package(item.clone(), self.need, self.rationale))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PackageReview {
    pub item: PackageListing,
    pub conflict: bool,
    pub notes: Vec<String>,
}

impl Inbox {
    pub(crate) fn package_review(
        &self,
        packages: &[PackageListing],
    ) -> super::super::Result<Vec<PackageReview>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(packages
            .iter()
            .map(|item| {
                // A later search can reveal conflicting evidence. Preserve the
                // original receipt without endorsing either digest in that case.
                let conflict = conflicting(item, packages);
                let notes = entries
                    .iter()
                    .filter_map(|entry| match &entry.suggestion {
                        Suggestion::Package(package, need, rationale)
                            if !conflict && package == item =>
                        {
                            Some(format!("for {need:?} · Unverified rationale {rationale:?}"))
                        }
                        _ => None,
                    })
                    .collect();
                PackageReview {
                    item: item.clone(),
                    conflict,
                    notes,
                }
            })
            .collect())
    }

    pub(crate) fn registry_review(&self) -> super::super::Result<Vec<(Listing, Vec<String>)>> {
        self.annotate(self.listings()?)
    }

    fn annotate(
        &self,
        listings: Vec<Listing>,
    ) -> super::super::Result<Vec<(Listing, Vec<String>)>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(listings
            .into_iter()
            .map(|listing| {
                let notes = entries
                    .iter()
                    .filter_map(|entry| match &entry.suggestion {
                        Suggestion::Registry(item, need, rationale) if *item == listing => {
                            Some(format!("for {need:?} · Unverified rationale {rationale:?}"))
                        }
                        _ => None,
                    })
                    .collect();
                (listing, notes)
            })
            .collect())
    }
}

pub(crate) fn compose(
    tools: Arc<dyn AgentToolDispatcher>,
    inbox: Arc<Inbox>,
) -> Arc<dyn AgentToolDispatcher> {
    if inbox.registry.is_none() {
        return tools;
    }
    Arc::new(meerkat_core::DynamicToolComposite::new(vec![
        tools,
        Arc::new(Recommender::new(inbox)),
    ]))
}

struct Recommender {
    inbox: Arc<Inbox>,
    tools: Arc<[Arc<ToolDef>]>,
}

impl Recommender {
    fn new(inbox: Arc<Inbox>) -> Self {
        let definition = |name, description, address: &str| {
            ToolDef::new(
                name,
                description,
                json!({
                    "type":"object",
                    "properties":{
                        "name":{"type":"string","minLength":1,"maxLength":334},
                        "version":{"type":"string","minLength":1,"maxLength":80},
                        (address):{"type":"string","minLength":1,"maxLength":512},
                        "need":{"type":"string","minLength":1,"maxLength":256},
                        "rationale":{"type":"string","minLength":1,"maxLength":1024}
                    },
                    "required":["name","version",address,"need","rationale"],
                    "additionalProperties":false
                }),
            )
        };
        let hosted = definition(
            NAME,
            "Recommend the best matching public MCP Registry listing for operator inspection. Copy name, version and endpoint exactly from one registry result. Explain the fit, alternatives and uncertainty. Use only public details. No inspection or access.",
            "endpoint",
        );
        let package = definition(
            PACKAGE,
            "Recommend a local MCPB for operator review before listing operations. Copy name, version and archive_url exactly from one registry.packages result. Explain the fit, alternatives and uncertainty using public details. Omit checksums. No download, launch or access.",
            "archive_url",
        );
        Self {
            inbox,
            tools: Arc::from([Arc::new(hosted), Arc::new(package)]),
        }
    }
}

#[async_trait]
impl AgentToolDispatcher for Recommender {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tools.clone()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
        if reserved(name) {
            ToolMutationClass::Mutating
        } else {
            ToolMutationClass::Unknown
        }
    }

    fn review_entry_support(&self, name: &str) -> ReviewEntrySupport {
        if reserved(name) {
            ReviewEntrySupport::ConsumesAtEntry
        } else {
            ReviewEntrySupport::Unsupported
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::access_denied(call.name))
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let denied = || ToolError::access_denied(call.name);
        if !reserved(call.name)
            || context.origin_session_id() != Some(&self.inbox.session)
            || call.id.trim().is_empty()
            || call.id.len() > 512
            || call.args.get().len() > 8192
        {
            return Err(denied());
        }
        let run = context.run_id().ok_or_else(denied)?;
        let invalid = || {
            ToolError::invalid_arguments(
                call.name,
                if call.name == PACKAGE {
                    "Copy name, version and archive_url from one observed registry package without conflicting digests. Include a short public need and rationale. Omit checksums."
                } else {
                    "Copy name, version and endpoint from one eligible public registry listing in this session. Include a short public need and rationale."
                },
            )
        };
        if !call.args.get().trim_start().starts_with('{') {
            return Err(invalid());
        }
        let unavailable = |_| ToolError::execution_failed("Registry evidence unavailable");
        let suggestion = if call.name == PACKAGE {
            let selection: PackageSelection = call.parse_args().map_err(|_| invalid())?;
            selection.resolve(&self.inbox.packages().map_err(unavailable)?)
        } else {
            let selection: Selection = call.parse_args().map_err(|_| invalid())?;
            selection.resolve(&self.inbox.listings().map_err(unavailable)?)
        }
        .ok_or_else(invalid)?;
        let _entered = context.enter_reviewed_effect(call, None)?;
        self.inbox
            .record(&self.inbox.session, run, call.id, suggestion)
            .map_err(|error| match error {
                ProposalError::Refused => denied(),
                ProposalError::OutcomeUnknown => ToolError::execution_failed(
                    "Recommendation receipt uncertain. Check with the operator before retrying.",
                ),
            })?;
        let receipt = json!({
            "status":"recommended_for_inspection",
            "next": if call.name == PACKAGE {
                "Recorded for operator review only. No download, launch or access was approved. Wait for the operator to choose a package and independently verify the release. Never supply a digest."
            } else {
                "Recorded for operator review. This did not contact or approve the server. Wait for the host to share live operation names for this service."
            }
        });
        Ok(ToolResult::new(call.id.into(), receipt.to_string(), false).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_connect::provisioning::ContentDigest;
    use meerkat_core::{RunId, SessionId};

    fn package(name: &str) -> PackageListing {
        PackageListing {
            name: format!("org.example/{name}"),
            version: "1".into(),
            archive_url: format!("https://downloads.example.org/{name}.mcpb"),
            archive_sha256: ContentDigest::of_bytes(name.as_bytes()),
        }
    }

    fn pick(package: &PackageListing) -> PackageSelection {
        PackageSelection {
            name: package.name.clone(),
            version: package.version.clone(),
            archive_url: package.archive_url.clone(),
            need: "Train times".into(),
            rationale: "Rail seems relevant. Verify coverage.".into(),
        }
    }

    #[test]
    fn package_recommendations_only_annotate_the_exact_observed_release() {
        let session = SessionId::new();
        let run = RunId::new();
        let inbox = Inbox::new(session.clone(), None);
        let flights = package("flights");
        let rail = package("rail");
        let mut packages = vec![flights.clone(), rail.clone()];
        let choice = || pick(&rail).resolve(&packages).unwrap();
        assert!(
            inbox
                .record(&SessionId::new(), &run, "pick", choice())
                .is_err()
        );
        for _ in 0..2 {
            inbox.record(&session, &run, "pick", choice()).unwrap();
        }
        let other = pick(&flights).resolve(&packages).unwrap();
        assert_eq!(
            inbox.record(&session, &run, "pick", other),
            Err(ProposalError::Refused)
        );
        assert!(inbox.proposals().unwrap().is_empty());
        assert!(inbox.servers().unwrap().is_empty());
        assert!(
            inbox.annotate(vec![listing("rail")]).unwrap()[0]
                .1
                .is_empty()
        );
        let rows = inbox.package_review(&packages).unwrap();
        assert_eq!(rows[0].item, flights);
        assert!(rows[0].notes.is_empty());
        assert_eq!(rows[1].item, rail);
        assert_eq!(rows[1].notes.len(), 1);
        assert!(rows[1].notes[0].contains("Train times"));
        assert!(rows[1].notes[0].contains("Verify coverage"));

        let replaced = PackageListing {
            archive_sha256: ContentDigest::of_bytes(b"changed"),
            ..rail.clone()
        };
        assert!(
            inbox
                .package_review(std::slice::from_ref(&replaced))
                .unwrap()[0]
                .notes
                .is_empty()
        );
        packages.push(replaced);
        assert!(pick(&rail).resolve(&packages).is_none());
        assert!(
            inbox.package_review(&packages).unwrap()[1..]
                .iter()
                .all(|row| row.conflict && row.notes.is_empty())
        );
        packages[2].name.clone_from(&flights.name);
        assert!(pick(&rail).resolve(&packages).is_none());
    }

    #[test]
    fn reject_invented_mixed_and_operator_supplied_fields_in_package_recommendations() {
        let rail = package("rail");
        let packages = [rail.clone(), package("flights")];
        assert!(pick(&rail).resolve(&[]).is_none());
        let mut mixed = pick(&rail);
        mixed.archive_url.clone_from(&packages[1].archive_url);
        assert!(mixed.resolve(&packages).is_none());
        let mut wrong = pick(&rail);
        wrong.version = "2".into();
        assert!(wrong.resolve(&packages).is_none());
        for text in [
            "\n".to_owned(),
            "x".repeat(1025),
            format!("Use {}", rail.archive_sha256),
        ] {
            let mut selection = pick(&rail);
            selection.rationale = text;
            assert!(selection.resolve(&packages).is_none());
        }
        let args = json!({
            "name":rail.name,"version":rail.version,"archive_url":rail.archive_url,
            "need":"Times","rationale":"Nearest match"
        });
        assert!(serde_json::from_value::<Selection>(args.clone()).is_err());
        assert!(
            serde_json::from_value::<PackageSelection>(args.clone())
                .unwrap()
                .resolve(&packages)
                .is_some()
        );
        for (key, value) in [
            ("archive_sha256", json!(rail.archive_sha256)),
            ("approve", json!(true)),
            ("operation", json!("run")),
            ("endpoint", json!("https://example.org/rail")),
        ] {
            let mut invalid = args.clone();
            invalid[key] = value;
            assert!(serde_json::from_value::<PackageSelection>(invalid).is_err());
        }
    }

    fn listing(name: &str) -> Listing {
        Listing {
            name: format!("org.example/{name}"),
            version: "1".into(),
            endpoint: format!("https://example.org/{name}"),
            website: None,
        }
    }

    fn select(listing: &Listing) -> Selection {
        Selection {
            name: listing.name.clone(),
            version: listing.version.clone(),
            endpoint: listing.endpoint.clone(),
            need: "Train times".into(),
            rationale: "Rail is a closer match than flights. Check coverage.".into(),
        }
    }

    #[test]
    fn recommendation_keeps_the_exact_listing_and_original_order() {
        let session = SessionId::new();
        let run = RunId::new();
        let inbox = Inbox::new(session.clone(), None);
        let flights = listing("flights");
        let rail = listing("rail");
        let listings = vec![flights.clone(), rail.clone()];
        let choice = || select(&rail).resolve(&listings).unwrap();
        assert!(
            inbox
                .record(&SessionId::new(), &run, "pick", choice())
                .is_err()
        );
        for _ in 0..2 {
            inbox.record(&session, &run, "pick", choice()).unwrap();
        }
        let changed = select(&flights).resolve(&listings).unwrap();
        assert_eq!(
            inbox.record(&session, &run, "pick", changed),
            Err(ProposalError::Refused)
        );
        assert!(inbox.proposals().unwrap().is_empty());
        assert!(inbox.servers().unwrap().is_empty());
        let mut updated = rail.clone();
        updated.version = "2".into();
        let rows = inbox
            .annotate(vec![flights.clone(), rail.clone(), updated.clone()])
            .unwrap();
        assert_eq!(rows[0], (flights, vec![]));
        assert_eq!(rows[1].0, rail);
        assert_eq!(rows[1].1.len(), 1);
        assert!(rows[1].1[0].contains("Train times"));
        assert!(rows[1].1[0].contains("closer match than flights"));
        assert_eq!(rows[2], (updated, vec![]));
    }

    #[test]
    fn reject_mixed_invented_ambiguous_or_ineligible_listings() {
        let rail = listing("rail");
        let flights = listing("flights");
        let mut mixed = select(&rail);
        mixed.endpoint.clone_from(&flights.endpoint);
        assert!(mixed.resolve(&[rail.clone(), flights]).is_none());
        assert!(select(&rail).resolve(&[]).is_none());
        let mut changed = rail.clone();
        changed.website = Some("https://example.org/new".into());
        assert!(select(&rail).resolve(&[rail.clone(), changed]).is_none());
        let mut wrong = select(&rail);
        wrong.version = "2".into();
        assert!(wrong.resolve(std::slice::from_ref(&rail)).is_none());
        let signed_in = Listing {
            endpoint: slack::ENDPOINT.into(),
            ..rail
        };
        assert!(select(&signed_in).resolve(&[signed_in]).is_none());
    }

    #[test]
    fn reject_empty_control_or_oversized_text_and_unexpected_fields() {
        let rail = listing("rail");
        for text in [" ".to_owned(), "a\nb".to_owned(), "x".repeat(1025)] {
            let mut selection = select(&rail);
            selection.rationale = text;
            assert!(selection.resolve(std::slice::from_ref(&rail)).is_none());
        }
        let mut selection = select(&rail);
        selection.need = "駅".repeat(256);
        selection.rationale = "発".repeat(1024);
        assert!(selection.resolve(std::slice::from_ref(&rail)).is_some());
        let mut selection = select(&rail);
        selection.need = "x".repeat(257);
        assert!(selection.resolve(&[rail]).is_none());
        assert!(
            serde_json::from_value::<Selection>(json!({
                "name":"org.example/rail", "endpoint":"https://example.org/rail", "version":"1",
                "need":"Times", "rationale":"Closest match", "approve":true
            }))
            .is_err()
        );
    }
}
