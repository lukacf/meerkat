//! Review one registry-selected npm server. The agent can recommend a
//! release and an operation, never a command, dependency graph or grant.
use super::{ContentDigest, Result, Session, Terminal, listing, prepare};
use meerkat_connect::provisioning::{
    Id,
    acquisition::{Selection, preview::ReviewInputs},
    npm::{NpmReview, fetch},
    proposal::Proposal,
    research::registry::NpmListing,
};
use std::{collections::BTreeMap, path::Path};
use tokio::task::spawn_blocking;

const LOCAL_IMPORT: &str = "local-npm-import";

// The agent cites this exact npm release to identify its choice in a
// listing turn. That's not an independent offer for HTTP or MCPB setup.
pub(super) fn operation_choice(proposal: &Proposal) -> bool {
    proposal.provider == LOCAL_IMPORT
        && proposal
            .source
            .starts_with("https://www.npmjs.com/package/")
        && proposal.bundle.is_none()
        && proposal.public_read.is_none()
}

fn checked_pin(item: &NpmListing, review: &NpmReview, answer: &str) -> Result<ContentDigest> {
    if item.package != review.package
        || item.package_version != review.version
        || answer != review.archive_sha256.as_str()
    {
        return Err(
            "The approved digest must match this exact npm release and dependency lock.".into(),
        );
    }
    Ok(review.archive_sha256.clone())
}

fn selection(
    root: &Path,
    review: &NpmReview,
    proposal: &Proposal,
    schema: &str,
    effect: meerkat_connect::provisioning::DeclaredEffect,
) -> Result<Vec<u8>> {
    let name = Id::new(&review.server)?;
    let recipe = review.recipe(
        &root.canonicalize()?,
        &proposal.operation,
        schema,
        ReviewInputs {
            publisher: Id::new(LOCAL_IMPORT)?,
            license: review.license.clone(),
            configuration: BTreeMap::new(),
            effect,
            tool: prepare::published_name(&name, &proposal.operation),
            duration_ms: 600_000,
        },
    )?;
    Ok(toolkit_package::canonical_json(&Selection {
        proposal: proposal.clone(),
        recipe,
    })?)
}

impl Session<'_> {
    pub(super) async fn list_npm(
        &mut self,
        terminal: &Terminal,
        item: &NpmListing,
    ) -> Result<prepare::AfterAcceptance> {
        if self.options.mirror.is_some() {
            return Err("npm downloads are unavailable with --mirror.".into());
        }
        eprintln!(
            "Unverified MCP Registry entry {:?} version {:?}. Check the publisher independently.\nFetch metadata and archives for npm {:?} version {:?} and its dependencies from registry.npmjs.org. This shares the package names and versions. No package code or lifecycle scripts will run during download.",
            item.name, item.version, item.package, item.package_version
        );
        terminal
            .confirm(&format!(
                "fetch npm {}@{}",
                item.package, item.package_version
            ))
            .await?;
        let bundle = tokio::select! {
            biased;
            _ = terminal.interrupted() => return Err("Terminal interrupted".into()),
            result = fetch::acquire(&item.package, &item.package_version) => result?,
        };
        let review = bundle.review().clone();
        let name = Id::new(&review.server)?;
        if self
            .candidates
            .iter()
            .any(|entry| entry.offer().server == name)
        {
            return Err("This server already has an offer".into());
        }
        eprintln!(
            "Inspect this locally packaged npm release and dependency lock. Registry integrity values do not verify the publisher or establish trust. Check all source code, licenses and provenance independently.\n{}",
            serde_json::to_string_pretty(&review)?
        );
        eprintln!(
            "Archive SHA-256 {} · {} files\nOnly approve a package that works without credentials, settings or extra arguments. This approval permits preparation for listing only.",
            review.archive_sha256,
            bundle.files().count()
        );
        let answer = terminal.ask("Approved archive SHA-256 or cancel").await?;
        let pin = checked_pin(item, &review, &answer)?;
        let archive = bundle.approve(&pin)?;
        let [major, minor, patch] = archive.minimum_node();
        eprintln!(
            "Entry point {:?} requires Node {major}.{minor}.{patch} or newer.",
            archive.manifest().server.entry_point
        );
        self.select_node(terminal).await?;
        let node = self
            .options
            .node
            .as_deref()
            .ok_or("Missing Node executable")?;
        let path = node.to_owned();
        let digest = spawn_blocking(move || listing::node_digest(&path)).await??;
        eprintln!(
            "npm {:?} version {:?} · archive SHA-256 {} · lock SHA-256 {}\nNode {node:?} SHA-256 {digest}\nLaunching once to list tools runs this package unsandboxed as your OS user with access to your files and network. Connect makes no tool calls and grants no access.",
            review.package, review.version, review.archive_sha256, review.lock_sha256
        );
        terminal
            .confirm(&format!("launch {name} once to list tools"))
            .await?;
        let (archive, operations) = listing::list_once(self.root, archive, node, digest).await?;
        let (proposal, schema) = self
            .choose_npm_operation(terminal, &name, &review, operations)
            .await?;
        eprintln!(
            "Review {:?} with its observed input schema {schema:?}. The local import label does not verify the publisher.",
            proposal.operation
        );
        let effect = prepare::classify(terminal, &proposal.operation).await?;
        // The file URL is provenance only. Software::accepted retains the
        // inspected descriptor and staging verifies its digest again.
        let bytes = selection(self.root, &review, &proposal, &schema, effect)?;
        self.accept_selection(terminal, &proposal, &bytes, &schema, archive)
            .await
    }

    async fn choose_npm_operation(
        &mut self,
        terminal: &Terminal,
        name: &Id,
        review: &NpmReview,
        mut operations: BTreeMap<String, String>,
    ) -> Result<(Proposal, String)> {
        eprintln!("Untrusted operation names and input schemas from {name}");
        for (i, (operation, schema)) in operations.iter().enumerate() {
            eprintln!("Operation {}   {operation:?}   {schema:?}", i + 1);
        }
        let publisher = Id::new(LOCAL_IMPORT)?;
        eprintln!("Type agent to ask the agent to suggest one operation instead.");
        let prompt = "Operation number for software review or cancel";
        let mut number = terminal.ask(prompt).await?;
        if number == "agent" {
            let new = self
                .package_suggestions(terminal, name, &publisher, &review.source, &operations)
                .await?;
            if let Ok(proposal) =
                listing::suggested_operation(&publisher, &review.source, &operations, &new)
            {
                let schema = operations
                    .remove(&proposal.operation)
                    .ok_or("Operation unavailable")?;
                eprintln!(
                    "Agent suggested {} on {name} for {:?}. Unverified rationale {:?}\nReview the observed input schema {schema:?}. This choice grants no access.",
                    proposal.operation, proposal.need, proposal.rationale
                );
                terminal
                    .confirm(&format!("review {name} {}", proposal.operation))
                    .await?;
                return Ok((proposal, schema));
            }
            eprintln!(
                "No single matching suggestion. The same inventory is still available for manual review."
            );
            number = terminal.ask(prompt).await?;
        }
        listing::manual_operation(&publisher, review.source.clone(), operations, &number)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Software;
    use super::*;
    use meerkat_connect::provisioning::DeclaredEffect;

    fn reviewed() -> NpmReview {
        NpmReview {
            package: "@example/routes".into(),
            version: "1.2.3".into(),
            source: "https://www.npmjs.com/package/@example/routes/v/1.2.3".into(),
            server: "npm-aabbccddeeff112233445566".into(),
            description: "npm package @example/routes@1.2.3".into(),
            license: "MIT".into(),
            entrypoint: "node_modules/@example/routes/dist/index.js".into(),
            lock_sha256: ContentDigest::of_bytes(b"lock"),
            archive_sha256: ContentDigest::of_bytes(b"archive with lock"),
            packages: vec![],
        }
    }

    #[test]
    fn npm_approval_requires_the_displayed_release_and_complete_archive_digest() {
        let item = NpmListing {
            name: "org.example/routes".into(),
            version: "1".into(),
            package: "@example/routes".into(),
            package_version: "1.2.3".into(),
        };
        let review = reviewed();
        let digest = review.archive_sha256.clone();
        let check = |package: &str, version: &str, answer: &str| {
            checked_pin(
                &item,
                &NpmReview {
                    package: package.into(),
                    version: version.into(),
                    ..review.clone()
                },
                answer,
            )
        };
        assert!(check("routes", "1.2.3", digest.as_str()).is_err());
        assert!(check("@example/routes", "1.2.4", digest.as_str()).is_err());
        for answer in [
            "cancel",
            "",
            &digest.as_str()[..12],
            &format!("{digest} "),
            ContentDigest::of_bytes(b"another lock").as_str(),
        ] {
            assert!(check("@example/routes", "1.2.3", answer).is_err());
        }
        assert_eq!(
            check("@example/routes", "1.2.3", digest.as_str()).unwrap(),
            digest
        );
    }

    #[test]
    fn npm_offer_retains_the_inspected_archive_without_exposing_host_paths() -> Result<()> {
        let root = tempfile::tempdir()?;
        let review = reviewed();
        let operations = BTreeMap::from([("get_route".into(), r#"{"type":"object"}"#.into())]);
        let (proposal, schema) = listing::manual_operation(
            &Id::new(LOCAL_IMPORT)?,
            review.source.clone(),
            operations,
            "1",
        )?;
        let bytes = selection(
            root.path(),
            &review,
            &proposal,
            &schema,
            DeclaredEffect::Read,
        )?;
        let pin = ContentDigest::of_bytes(&bytes);
        let mut archive = tempfile::tempfile()?;
        std::io::Write::write_all(&mut archive, b"archive with lock")?;
        let software = Software::accepted(&bytes, &pin, &proposal, archive)?;
        software.validate_source(None)?;
        assert!(software.has_inspected_archive());
        assert_eq!(software.archive_digest, review.archive_sha256);
        let bundle = software.reviewed_bundle();
        assert_eq!(bundle.recipe().entrypoint, review.entrypoint);
        assert_eq!(
            bundle.recipe().schema_digest,
            ContentDigest::of_bytes(schema.as_bytes())
        );
        assert!(bundle.recipe().requires_mirror());
        assert!(Software::new(bundle).validate_source(None).is_err());
        let catalog = serde_json::to_string(&software.offer)?;
        assert!(!catalog.contains(root.path().to_str().unwrap()));
        assert!(!catalog.contains("node_modules"));
        assert_eq!(software.offer.operation.as_str(), "get_route");
        let other = Proposal {
            operation: "change_route".into(),
            ..proposal
        };
        assert!(Software::accepted(&bytes, &pin, &other, tempfile::tempfile()?).is_err());
        Ok(())
    }

    #[test]
    fn npm_operation_uses_only_the_inspected_contract_and_exact_citation() -> Result<()> {
        let provider = Id::new(LOCAL_IMPORT)?;
        let source = "https://www.npmjs.com/package/@example/routes/v/1.2.3";
        let schema = r#"{"type":"object","required":["route"]}"#;
        let operations = BTreeMap::from([("get_route".into(), schema.into())]);
        let (manual, selected) =
            listing::manual_operation(&provider, source.into(), operations.clone(), "1")?;
        assert_eq!(selected, schema);
        assert!(manual.bundle.is_none() && manual.public_read.is_none());
        assert!(operation_choice(&manual));
        let suggest = |proposals: &[Proposal]| {
            listing::suggested_operation(&provider, source, &operations, proposals)
        };
        assert_eq!(suggest(std::slice::from_ref(&manual))?, manual);
        assert!(
            suggest(&[Proposal {
                source: "https://example.org/".into(),
                ..manual.clone()
            }])
            .is_err()
        );
        assert!(
            suggest(&[Proposal {
                operation: "get_other".into(),
                ..manual
            }])
            .is_err()
        );
        Ok(())
    }
}
