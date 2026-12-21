//! Recommendations annotate directory evidence. They cannot create candidates.
use super::{Listing, NpmListing, PackageListing, Registry};
use crate::provisioning::{
    RECOMMEND_REGISTRY_NPM as NPM, RECOMMEND_REGISTRY_PACKAGE as PACKAGE,
    RECOMMEND_REGISTRY_SERVER as NAME, proposal::ProposalError, slack_endpoint,
};
use async_trait::async_trait;
use meerkat_core::{RunId, SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// Untrusted advice about an exact listing observed in the session registry.
/// The listing, including any digest, comes from the registry. The agent
/// supplies only its selection, public need and rationale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryRecommendation {
    Server {
        listing: Listing,
        need: String,
        rationale: String,
    },
    Package {
        listing: PackageListing,
        need: String,
        rationale: String,
    },
    Npm {
        listing: NpmListing,
        need: String,
        rationale: String,
    },
}

/// Record advice for operator inspection only. Deduplicate by session, run
/// and call ID across suggestion kinds. Do not contact a server, download
/// software or grant access on receipt. Before displaying package advice,
/// recheck [PackageListing::conflicts_with] against [Registry::packages]
/// and [NpmListing::conflicts_with] against [Registry::npm_packages].
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait RegistryRecommendationSink: Send + Sync {
    async fn submit_recommendation(
        &self,
        session: &SessionId,
        run: &RunId,
        call_id: &str,
        recommendation: RegistryRecommendation,
    ) -> Result<(), ProposalError>;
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
    fn resolve(self, listings: &[Listing]) -> Option<RegistryRecommendation> {
        if !valid_text(&self.need, &self.rationale) {
            return None;
        }
        // The model sees page-local results, never the operator's numbering.
        // A second match with different website metadata would be ambiguous.
        let mut matches = listings.iter().filter(|item| {
            item.name == self.name && item.version == self.version && item.endpoint == self.endpoint
        });
        let item = matches.next()?;
        if matches.next().is_some() || slack_endpoint::requires_registration(&item.endpoint) {
            return None;
        }
        Some(RegistryRecommendation::Server {
            listing: item.clone(),
            need: self.need,
            rationale: self.rationale,
        })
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

fn valid_package_text(need: &str, rationale: &str) -> bool {
    valid_text(need, rationale)
        && ![need, rationale].iter().any(|text| {
            text.split(|c: char| !c.is_ascii_hexdigit())
                .any(|part| part.len() >= 64)
        })
}

impl PackageSelection {
    fn resolve(self, packages: &[PackageListing]) -> Option<RegistryRecommendation> {
        if !valid_package_text(&self.need, &self.rationale) {
            return None;
        }
        let item = packages.iter().find(|item| {
            item.name == self.name
                && item.version == self.version
                && item.archive_url == self.archive_url
        })?;
        if item.conflicts_with(packages) {
            return None;
        }
        Some(RegistryRecommendation::Package {
            listing: item.clone(),
            need: self.need,
            rationale: self.rationale,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NpmSelection {
    name: String,
    version: String,
    package: String,
    package_version: String,
    need: String,
    rationale: String,
}

impl NpmSelection {
    fn resolve(self, packages: &[NpmListing]) -> Option<RegistryRecommendation> {
        if !valid_package_text(&self.need, &self.rationale) {
            return None;
        }
        let item = packages.iter().find(|item| {
            item.name == self.name
                && item.version == self.version
                && item.package == self.package
                && item.package_version == self.package_version
        })?;
        if item.conflicts_with(packages) {
            return None;
        }
        Some(RegistryRecommendation::Npm {
            listing: item.clone(),
            need: self.need,
            rationale: self.rationale,
        })
    }
}

pub(in crate::provisioning) fn definitions() -> [Arc<ToolDef>; 3] {
    let definition = |name, description, fields: &[&str]| {
        let mut required = vec!["name", "version"];
        required.extend_from_slice(fields);
        required.extend(["need", "rationale"]);
        let mut schema = json!({
            "type":"object",
            "properties":{
                "name":{"type":"string","minLength":1,"maxLength":334},
                "version":{"type":"string","minLength":1,"maxLength":80},
                "need":{"type":"string","minLength":1,"maxLength":256},
                "rationale":{"type":"string","minLength":1,"maxLength":1024}
            },
            "required":required,
            "additionalProperties":false
        });
        for &field in fields {
            schema["properties"][field] = json!({"type":"string","minLength":1,"maxLength":512});
        }
        ToolDef::new(name, description, schema)
    };
    let hosted = definition(
        NAME,
        "Recommend the best matching public MCP Registry listing for operator inspection. Copy name, version and endpoint exactly from one registry result. Explain the fit, alternatives and uncertainty. Use only public details. No inspection or access.",
        &["endpoint"],
    );
    let package = definition(
        PACKAGE,
        "Recommend a local MCPB for operator review before listing operations. Copy name, version and archive_url exactly from one registry.packages result. Explain the fit, alternatives and uncertainty using public details. Omit checksums. No download, launch or access.",
        &["archive_url"],
    );
    let npm = definition(
        NPM,
        "Recommend an npm stdio release for operator inspection. Copy name, version, package and package_version exactly from one registry.npm_packages result. Explain the fit, alternatives and uncertainty using public details. Omit commands and checksums. No download, launch or access.",
        &["package", "package_version"],
    );
    [Arc::new(hosted), Arc::new(package), Arc::new(npm)]
}

pub(in crate::provisioning) async fn dispatch(
    registry: &Registry,
    sink: &dyn RegistryRecommendationSink,
    session: &SessionId,
    run: &RunId,
    call: ToolCallView<'_>,
    context: &ToolDispatchContext,
) -> Result<Value, ToolError> {
    let denied = || ToolError::access_denied(call.name);
    let invalid = || {
        ToolError::invalid_arguments(
            call.name,
            if call.name == NPM {
                "Copy name, version, package and package_version from one observed npm listing without conflicting releases. Include a short public need and rationale."
            } else if call.name == PACKAGE {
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
    let suggestion = if call.name == NPM {
        let selection: NpmSelection = call.parse_args().map_err(|_| invalid())?;
        selection.resolve(&registry.npm_packages().map_err(unavailable)?)
    } else if call.name == PACKAGE {
        let selection: PackageSelection = call.parse_args().map_err(|_| invalid())?;
        selection.resolve(&registry.packages().map_err(unavailable)?)
    } else {
        let selection: Selection = call.parse_args().map_err(|_| invalid())?;
        selection.resolve(&registry.listings().map_err(unavailable)?)
    }
    .ok_or_else(invalid)?;
    let _entered = context.enter_reviewed_effect(call, None)?;
    sink.submit_recommendation(session, run, call.id, suggestion)
        .await
        .map_err(|error| match error {
            ProposalError::Refused => denied(),
            ProposalError::OutcomeUnknown => ToolError::execution_failed(
                "Recommendation receipt uncertain. Check with the operator before retrying.",
            ),
        })?;
    let receipt = json!({
        "status":"recommended_for_inspection",
        "next": if matches!(call.name, PACKAGE | NPM) {
            "Recorded for operator review only. No download, launch or access was approved. Wait for the operator to choose a package and independently verify the release. Never supply a digest."
        } else {
            "Recorded for operator review. This did not contact or approve the server. Wait for the host to share live operation names for this service."
        }
    });
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provisioning::ContentDigest;

    #[derive(Default)]
    struct Sink {
        received: std::sync::Mutex<Vec<(SessionId, RunId, String, RegistryRecommendation)>>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl RegistryRecommendationSink for Sink {
        async fn submit_recommendation(
            &self,
            session: &SessionId,
            run: &RunId,
            call_id: &str,
            recommendation: RegistryRecommendation,
        ) -> Result<(), ProposalError> {
            self.received.lock().unwrap().push((
                session.clone(),
                run.clone(),
                call_id.to_owned(),
                recommendation,
            ));
            Ok(())
        }
    }

    #[tokio::test]
    async fn recommendations_preserve_observed_evidence_and_attribution() {
        let session = SessionId::new();
        let run = RunId::new();
        let context = ToolDispatchContext::default().with_runtime_identity(session.clone(), None);
        let registry = Registry::with_receipt(|| panic!("unexpected public lookup"));
        let sink = Sink::default();
        let server = Listing {
            website: Some("https://example.org/docs".into()),
            ..listing("rail")
        };
        let archive = package("rail");
        Registry::remember(&registry.leads, [server.clone()]).unwrap();
        Registry::remember(&registry.packages, [archive.clone()]).unwrap();
        registry.finish();
        for (name, address, url) in [
            (NAME, "endpoint", &server.endpoint),
            (PACKAGE, "archive_url", &archive.archive_url),
        ] {
            let args = serde_json::value::to_raw_value(&json!({
                "name":server.name, "version":server.version, (address):url,
                "need":"Times", "rationale":"Check coverage"
            }))
            .unwrap();
            let call = ToolCallView {
                id: name,
                name,
                args: &args,
            };
            assert!(
                dispatch(&Registry::default(), &sink, &session, &run, call, &context)
                    .await
                    .is_err()
            );
            let reply = dispatch(&registry, &sink, &session, &run, call, &context)
                .await
                .unwrap();
            assert_eq!(reply["status"], "recommended_for_inspection");
            assert!(!reply.to_string().contains(archive.archive_sha256.as_str()));
        }
        let received = sink.received.into_inner().unwrap();
        assert_eq!(
            received,
            vec![
                (
                    session.clone(),
                    run.clone(),
                    NAME.to_owned(),
                    RegistryRecommendation::Server {
                        listing: server,
                        need: "Times".into(),
                        rationale: "Check coverage".into()
                    }
                ),
                (
                    session,
                    run,
                    PACKAGE.to_owned(),
                    RegistryRecommendation::Package {
                        listing: archive,
                        need: "Times".into(),
                        rationale: "Check coverage".into()
                    }
                )
            ]
        );
    }

    #[tokio::test]
    async fn npm_advice_requires_one_current_observed_release_and_never_accepts_launch_data() {
        let session = SessionId::new();
        let run = RunId::new();
        let context = ToolDispatchContext::default().with_runtime_identity(session.clone(), None);
        let registry = Registry::with_receipt(|| panic!("unexpected public lookup"));
        let sink = Sink::default();
        let item = NpmListing {
            name: "org.example/rail".into(),
            version: "1".into(),
            package: "@example/rail".into(),
            package_version: "2.1.3".into(),
        };
        let mut input = json!(item);
        input["need"] = json!("Times");
        input["rationale"] = json!("Check coverage");
        let args = serde_json::value::to_raw_value(&input).unwrap();
        let call = ToolCallView {
            id: "pick",
            name: NPM,
            args: &args,
        };
        assert!(
            dispatch(&registry, &sink, &session, &run, call, &context)
                .await
                .is_err()
        );
        Registry::remember(&registry.npm_packages, [item.clone()]).unwrap();
        for (field, value) in [
            ("package", json!("rail")),
            ("version", json!("2.1.3")),
            ("package_version", json!("1")),
            ("name", json!("org.example/flights")),
            ("rationale", json!("a".repeat(64))),
            ("need", json!("time\nzone")),
            ("archive_url", json!("https://example.org/rail.tgz")),
            ("command", json!("npx")),
            ("approve", json!(true)),
        ] {
            let mut forged = input.clone();
            forged[field] = value;
            let invalid = serde_json::value::to_raw_value(&forged).unwrap();
            let forged = ToolCallView {
                args: &invalid,
                ..call
            };
            assert!(
                dispatch(&registry, &sink, &session, &run, forged, &context)
                    .await
                    .is_err(),
                "{field}"
            );
        }
        let reply = dispatch(&registry, &sink, &session, &run, call, &context)
            .await
            .unwrap();
        assert_eq!(reply["status"], "recommended_for_inspection");
        let changed = NpmListing {
            package_version: "3.0.0".into(),
            ..item.clone()
        };
        Registry::remember(&registry.npm_packages, [changed]).unwrap();
        assert!(
            dispatch(&registry, &sink, &session, &run, call, &context)
                .await
                .is_err()
        );
        assert_eq!(
            sink.received.into_inner().unwrap(),
            vec![(
                session,
                run,
                "pick".into(),
                RegistryRecommendation::Npm {
                    listing: item,
                    need: "Times".into(),
                    rationale: "Check coverage".into()
                }
            )]
        );
    }

    #[tokio::test]
    async fn conflicting_later_evidence_blocks_submission_even_under_another_name() {
        let session = SessionId::new();
        let run = RunId::new();
        let context = ToolDispatchContext::default().with_runtime_identity(session.clone(), None);
        let registry = Registry::default();
        let sink = Sink::default();
        let first = package("rail");
        let mut next = package("flights");
        next.archive_url.clone_from(&first.archive_url);
        Registry::remember(&registry.packages, [first.clone()]).unwrap();
        Registry::remember(&registry.packages, [next]).unwrap();
        let args = serde_json::value::to_raw_value(&json!({
            "name":first.name, "version":first.version, "archive_url":first.archive_url,
            "need":"Times", "rationale":"Nearest match"
        }))
        .unwrap();
        let call = ToolCallView {
            id: "pick",
            name: PACKAGE,
            args: &args,
        };
        assert!(
            dispatch(&registry, &sink, &session, &run, call, &context)
                .await
                .is_err()
        );
        assert!(sink.received.into_inner().unwrap().is_empty());
    }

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
            endpoint: "https://mcp.slack.com/mcp".into(),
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
