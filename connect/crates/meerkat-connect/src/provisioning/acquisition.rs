//! Turn host-reviewed software into a verified local installation. The host
//! keeps the review, directory, runtime and evidence. Core owns tool access.

pub mod preview;

use super::{
    Connector, ContentDigest,
    download::{self, DownloadError},
    live::{self, AttachError, LiveSession},
    mcpb::{self, McpbInputs, McpbReopen, StageError, StagedMcpb},
    proposal::{self, Proposal},
    recipe::{Documents, Recipe, RecipeError},
};
use meerkat_core::{ToolCatalogView, approval::decision::StoredDecision};
use serde::{Deserialize, Serialize};
use std::{fs::File, path::Path, sync::Arc};
pub use toolkit_package::local_artifacts::PreparedArtifactEvidence;

/// Retain the original proposal with the host's independent software selection.
/// No member of this record grants access. Pin its exact JSON bytes separately
/// in the host's review system before passing them to Connect.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub proposal: Proposal,
    pub recipe: Recipe,
}

#[derive(Debug, thiserror::Error)]
pub enum AcquisitionError {
    #[error("expected a reviewed document of at most 1 MiB matching its SHA-256")]
    Pin,
    #[error("invalid Connect recipe or selection")]
    Document,
    #[error("the selection does not match the original proposal, citation and operation")]
    Proposal,
    #[error(transparent)]
    Recipe(#[from] RecipeError),
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error(transparent)]
    Stage(#[from] StageError),
    #[error("staging outcome unknown, inspect the installation directory")]
    Unconfirmed,
}

/// Validated, immutable host input. Clones share the reviewed bytes.
/// Construction and cloning perform no network or process activity.
#[derive(Clone)]
pub struct ReviewedBundle {
    recipe: Arc<Recipe>,
    documents: Arc<Documents>,
}

/// Serde also accepts positional arrays for structs. Require objects and
/// reject duplicate keys before deserialization could erase a declaration.
fn pinned_object(
    bytes: &[u8],
    expected: &ContentDigest,
) -> Result<serde_json::Value, AcquisitionError> {
    if bytes.len() > ReviewedBundle::MAX_REVIEW_BYTES || ContentDigest::of_bytes(bytes) != *expected
    {
        return Err(AcquisitionError::Pin);
    }
    let value = toolkit_package::strict_mcpb_json(bytes).map_err(|_| AcquisitionError::Document)?;
    if !value.is_object() {
        return Err(AcquisitionError::Document);
    }
    Ok(value)
}

fn pinned_recipe(bytes: &[u8], expected: &ContentDigest) -> Result<Recipe, AcquisitionError> {
    serde_json::from_value(pinned_object(bytes, expected)?).map_err(|_| AcquisitionError::Document)
}

enum Source<'a> {
    Mirror(File),
    Retained(&'a PreparedArtifactEvidence),
}

impl ReviewedBundle {
    /// Maximum raw size for a recipe or a recorded selection. When reading
    /// untrusted files, read at most one byte more to detect oversized inputs.
    pub const MAX_REVIEW_BYTES: usize = 1024 * 1024;

    /// Accept an independently selected host recipe without an inbox entry.
    /// The host must pin the exact JSON bytes through its own review process.
    /// This establishes neither a link to an agent suggestion nor tool access.
    pub fn from_recipe(bytes: &[u8], expected: &ContentDigest) -> Result<Self, AcquisitionError> {
        Self::validated(pinned_recipe(bytes, expected)?, None)
    }

    /// The host independently reviewed a recipe and a live inbox entry.
    /// Supply the original proposal alongside the pin for the recipe alone.
    /// For a previously recorded pair, use [Self::from_review] instead.
    pub fn from_recipe_for_proposal(
        bytes: &[u8],
        expected: &ContentDigest,
        proposal: &Proposal,
    ) -> Result<Self, AcquisitionError> {
        Self::validated(pinned_recipe(bytes, expected)?, Some(proposal))
    }

    /// The expected pin comes from the trusted host's software review. Computing
    /// it from an incoming request does not establish that review. Supply the
    /// proposal from the original session, run and call in the host's inbox.
    pub fn from_review(
        bytes: &[u8],
        expected: &ContentDigest,
        proposal: &Proposal,
    ) -> Result<Self, AcquisitionError> {
        let value = pinned_object(bytes, expected)?;
        if !value["recipe"].is_object() || !proposal::object_shape(&value["proposal"]) {
            return Err(AcquisitionError::Document);
        }
        let selected: Selection =
            serde_json::from_value(value).map_err(|_| AcquisitionError::Document)?;
        if &selected.proposal != proposal {
            return Err(AcquisitionError::Proposal);
        }
        Self::validated(selected.recipe, Some(proposal))
    }

    fn validated(recipe: Recipe, proposal: Option<&Proposal>) -> Result<Self, AcquisitionError> {
        if let Some(proposal) = proposal
            && (!proposal::valid(proposal)
                || recipe.source != proposal.source
                || recipe.operation.as_str() != proposal.operation
                || proposal.bundle.as_ref().is_some_and(|lead| {
                    recipe.archive_url != lead.archive_url
                        || recipe.archive_digest != lead.archive_sha256
                        || preview::schema_digest(lead).as_ref() != Some(&recipe.schema_digest)
                }))
        {
            return Err(AcquisitionError::Proposal);
        }
        let documents = recipe.documents()?;
        Ok(Self {
            recipe: Arc::new(recipe),
            documents: Arc::new(documents),
        })
    }

    /// SHA-256 of the raw archive selected by the host, including for a mirror.
    pub fn archive_digest(&self) -> &ContentDigest {
        &self.recipe.archive_digest
    }

    /// Preview the operation for discovery and review. Installation,
    /// readiness and tool access each require separate host checks.
    pub fn offer(&self) -> &Connector {
        &self.documents.offer
    }

    /// Download only the independently reviewed archive, then verify and unpack
    /// it on a blocking worker. Use a fresh, empty, private (0700) root and a
    /// trusted absolute Node path. Keep custody of both through use. Cancellation
    /// can leave staging in progress. Reconcile the directory before retrying.
    pub async fn install(self, root: &Path, node: &Path) -> Result<Installation, AcquisitionError> {
        self.install_with(root, node, download::fetch).await
    }

    async fn install_with(
        self,
        root: &Path,
        node: &Path,
        fetch: impl AsyncFnOnce(&str, &ContentDigest) -> Result<File, DownloadError>,
    ) -> Result<Installation, AcquisitionError> {
        let archive = fetch(&self.recipe.archive_url, &self.recipe.archive_digest).await?;
        let (root, node) = (root.to_owned(), node.to_owned());
        tokio::task::spawn_blocking(move || self.stage(archive, &root, &node))
            .await
            .map_err(|_| AcquisitionError::Unconfirmed)?
    }

    /// Blocking alternative for a host mirror. Toolkit verifies the same pin.
    pub fn stage(
        self,
        archive: File,
        root: &Path,
        node: &Path,
    ) -> Result<Installation, AcquisitionError> {
        self.prepare(Source::Mirror(archive), root, node)
    }

    /// Blocking recovery under the original review. Use independently retained
    /// evidence, never a record supplied by the installed program. Reopening
    /// neither starts a process nor recovers or replaces any Core grant.
    pub fn reopen(
        self,
        root: &Path,
        node: &Path,
        evidence: &PreparedArtifactEvidence,
    ) -> Result<Installation, AcquisitionError> {
        self.prepare(Source::Retained(evidence), root, node)
    }

    fn prepare(
        self,
        source: Source<'_>,
        root: &Path,
        node: &Path,
    ) -> Result<Installation, AcquisitionError> {
        let Documents {
            package,
            activation,
            configuration,
            offer,
        } = self.documents.as_ref();
        let package = (package.as_slice(), &ContentDigest::of_bytes(package));
        let activation = (activation.as_slice(), &ContentDigest::of_bytes(activation));
        let configuration = (
            configuration.as_slice(),
            &ContentDigest::of_bytes(configuration),
        );
        let component = &self.recipe.name;
        let staged = match source {
            Source::Mirror(archive) => mcpb::stage(McpbInputs {
                package,
                activation,
                configuration,
                component,
                root,
                node,
                archive,
            })?,
            Source::Retained(evidence) => mcpb::reopen(McpbReopen {
                package,
                activation,
                configuration,
                component,
                root,
                node,
                evidence,
            })?,
        };
        Ok(Installation {
            offer: offer.clone(),
            staged,
        })
    }
}

/// The exact candidate and verified tree from one host selection.
pub struct Installation {
    offer: Connector,
    staged: StagedMcpb,
}

impl Installation {
    /// Publish this offer through the host's current catalog.
    pub fn offer(&self) -> &Connector {
        &self.offer
    }

    pub fn staged(&self) -> &StagedMcpb {
        &self.staged
    }

    /// After separate launch approval, attach between turns under the same
    /// exclusive router and session control required by [live::attach].
    pub async fn attach(
        &self,
        session: LiveSession<'_, impl Fn() -> Option<ToolCatalogView>>,
        decision: &StoredDecision,
        node_version: &str,
    ) -> Result<(), AttachError> {
        live::attach(session, decision, &self.offer, &self.staged, node_version).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provisioning::{DeclaredEffect, Id};
    use crate::public_https::tests::{Server, response};
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    fn selection(archive_url: String, archive_digest: ContentDigest) -> Selection {
        let proposal = Proposal {
            bundle: None,
            need: "Slack".into(),
            provider: "Fixture".into(),
            source: "https://example.org".into(),
            operation: "channel_history".into(),
            rationale: "Retrieve channel messages".into(),
        };
        let recipe = Recipe {
            publisher: Id::new("fixture").unwrap(),
            name: Id::new("slack").unwrap(),
            version: "1.0.0".into(),
            description: "Local messages".into(),
            license: "fixture".into(),
            source: proposal.source.clone(),
            archive_url,
            archive_digest,
            entrypoint: "server.mjs".into(),
            arguments: vec![],
            configuration: Default::default(),
            operation: Id::new(&proposal.operation).unwrap(),
            schema_digest: ContentDigest::of_bytes(b"schema checked only on attach"),
            effect: DeclaredEffect::Read,
            tool: "slack_channel_history".into(),
            duration_ms: 60000,
        };
        Selection { proposal, recipe }
    }

    #[test]
    fn pinned_recipe_accepts_only_an_exact_bounded_object_and_valid_policy() {
        let mut recipe = selection(
            "https://example.org/a.mcpb".into(),
            ContentDigest::of_bytes(b"a"),
        )
        .recipe;
        let mut bytes = serde_json::to_vec(&recipe).unwrap();
        let stale = ContentDigest::of_bytes(&bytes);
        bytes.resize(1024 * 1024, b' ');
        let reviewed =
            ReviewedBundle::from_recipe(&bytes, &ContentDigest::of_bytes(&bytes)).unwrap();
        assert_eq!(reviewed.archive_digest(), &recipe.archive_digest);
        assert!(matches!(
            ReviewedBundle::from_recipe(&bytes, &stale),
            Err(AcquisitionError::Pin)
        ));
        bytes.push(b' ');
        assert!(matches!(
            ReviewedBundle::from_recipe(&bytes, &ContentDigest::of_bytes(&bytes)),
            Err(AcquisitionError::Pin)
        ));

        let text = serde_json::to_string(&recipe).unwrap();
        for invalid in [
            text.replacen('{', r#"{"tool":"alternate","#, 1),
            text.replacen('{', r#"{"approved":true,"#, 1),
            "[]".to_owned(),
        ] {
            let bytes = invalid.as_bytes();
            assert!(matches!(
                ReviewedBundle::from_recipe(bytes, &ContentDigest::of_bytes(bytes)),
                Err(AcquisitionError::Document)
            ));
        }
        recipe.effect = DeclaredEffect::Unknown;
        let bytes = serde_json::to_vec(&recipe).unwrap();
        assert!(matches!(
            ReviewedBundle::from_recipe(&bytes, &ContentDigest::of_bytes(&bytes)),
            Err(AcquisitionError::Recipe(_))
        ));
    }

    #[test]
    fn linking_a_recipe_to_a_proposal_preserves_the_review_boundary() {
        let review = selection(
            "https://example.org/a.mcpb".into(),
            ContentDigest::of_bytes(b"a"),
        );
        let bytes = serde_json::to_vec(&review.recipe).unwrap();
        let pin = ContentDigest::of_bytes(&bytes);
        let standalone = ReviewedBundle::from_recipe(&bytes, &pin).unwrap();
        let live =
            ReviewedBundle::from_recipe_for_proposal(&bytes, &pin, &review.proposal).unwrap();
        assert_eq!(standalone.offer().id(), live.offer().id());
        let mut other = review.proposal.clone();
        other.provider.clear();
        assert!(matches!(
            ReviewedBundle::from_recipe_for_proposal(&bytes, &pin, &other),
            Err(AcquisitionError::Proposal)
        ));
        assert!(matches!(
            ReviewedBundle::from_review(&bytes, &pin, &review.proposal),
            Err(AcquisitionError::Document)
        ));

        let pair = serde_json::to_vec(&review).unwrap();
        let expected = ContentDigest::of_bytes(&pair);
        assert!(matches!(
            ReviewedBundle::from_recipe(&pair, &expected),
            Err(AcquisitionError::Document)
        ));
        let recorded = ReviewedBundle::from_review(&pair, &expected, &review.proposal).unwrap();
        assert_eq!(standalone.offer().id(), recorded.offer().id());
        other.provider = "Different provider".into();
        assert!(matches!(
            ReviewedBundle::from_review(&pair, &expected, &other),
            Err(AcquisitionError::Proposal)
        ));
    }

    #[tokio::test]
    async fn downloaded_archive_passes_directly_to_local_verification() {
        let private = tempfile::tempdir().unwrap();
        let root = private.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
        let python =
            std::env::var("CONNECT_FIXTURE_PYTHON").unwrap_or_else(|_| "/usr/bin/python3".into());
        assert!(Path::new(&python).is_absolute());
        assert!(
            Command::new(python)
                .arg("-I")
                .arg(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/provisioning/fixtures/generate.py")
                )
                .arg(root)
                .status()
                .unwrap()
                .success()
        );
        let archive = fs::read(root.join("slack/artifact.mcpb")).unwrap();
        let server = Server::start(
            response(
                "200 OK",
                &format!("Content-Length: {}\r\n", archive.len()),
                &archive,
            ),
            false,
        )
        .await;
        let target = server.target("document-reader.invalid", "/slack.mcpb");
        let review = selection(target.requested.clone(), ContentDigest::of_bytes(&archive));
        let bytes = serde_json::to_vec(&review).unwrap();
        let reviewed =
            ReviewedBundle::from_review(&bytes, &ContentDigest::of_bytes(&bytes), &review.proposal)
                .unwrap();
        let slot = root.join("slot");
        fs::create_dir(&slot).unwrap();
        fs::set_permissions(&slot, fs::Permissions::from_mode(0o700)).unwrap();
        // Pin only the TLS fixture's client to loopback. No executable is run.
        let client = server
            .client(&target, true, Arc::default())
            .build()
            .unwrap();
        let installed = reviewed
            .install_with(
                &slot,
                &std::env::current_exe().unwrap(),
                async move |url, digest| {
                    assert_eq!(url, target.requested);
                    download::download(&target, client, digest, archive.len() as u64).await
                },
            )
            .await
            .unwrap();
        server.finish().await;
        assert_eq!(
            installed.staged().evidence().manifest_digest(),
            &installed.offer().manifest
        );
        installed.staged().recheck().unwrap();
    }
}
