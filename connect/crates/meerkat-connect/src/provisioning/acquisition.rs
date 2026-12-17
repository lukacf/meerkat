//! Turn a reviewed suggestion into a verified local installation. The host
//! keeps the review, directory, runtime and evidence. Core owns tool access.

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
use std::{fs::File, path::Path};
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
    #[error("expected a reviewed selection of at most 1 MiB matching its SHA-256")]
    Pin,
    #[error("invalid Connect selection")]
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

/// Validated host input for one acquisition. No network or process activity
/// occurs during construction.
pub struct ReviewedBundle {
    recipe: Recipe,
    documents: Documents,
}

enum Source<'a> {
    Mirror(File),
    Retained(&'a PreparedArtifactEvidence),
}

impl ReviewedBundle {
    /// The expected pin comes from the trusted host's software review. Computing
    /// it from an incoming request does not establish that review. Supply the
    /// proposal from the original session, run and call in the host's inbox.
    pub fn from_review(
        bytes: &[u8],
        expected: &ContentDigest,
        proposal: &Proposal,
    ) -> Result<Self, AcquisitionError> {
        if bytes.len() > 1024 * 1024 || ContentDigest::of_bytes(bytes) != *expected {
            return Err(AcquisitionError::Pin);
        }
        let value =
            toolkit_package::strict_mcpb_json(bytes).map_err(|_| AcquisitionError::Document)?;
        if !value.is_object() || !value["recipe"].is_object() || !value["proposal"].is_object() {
            return Err(AcquisitionError::Document);
        }
        let selected: Selection =
            serde_json::from_value(value).map_err(|_| AcquisitionError::Document)?;
        let recipe = selected.recipe;
        if &selected.proposal != proposal
            || !proposal::valid(proposal)
            || recipe.source != proposal.source
            || recipe.operation.as_str() != proposal.operation
        {
            return Err(AcquisitionError::Proposal);
        }
        let documents = recipe.documents()?;
        Ok(Self { recipe, documents })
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
        } = self.documents;
        let package = (package.as_slice(), &ContentDigest::of_bytes(&package));
        let activation = (activation.as_slice(), &ContentDigest::of_bytes(&activation));
        let configuration = (
            configuration.as_slice(),
            &ContentDigest::of_bytes(&configuration),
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
        Ok(Installation { offer, staged })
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
    use std::{fs, os::unix::fs::PermissionsExt, process::Command, sync::Arc};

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
        let proposal = Proposal {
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
            archive_url: target.requested.clone(),
            archive_digest: ContentDigest::of_bytes(&archive),
            entrypoint: "server.mjs".into(),
            arguments: vec![],
            configuration: Default::default(),
            operation: Id::new(&proposal.operation).unwrap(),
            schema_digest: ContentDigest::of_bytes(b"schema checked only on attach"),
            effect: DeclaredEffect::Read,
            tool: "slack_channel_history".into(),
            duration_ms: 60000,
        };
        let bytes = serde_json::to_vec(&Selection {
            proposal: proposal.clone(),
            recipe,
        })
        .unwrap();
        let reviewed =
            ReviewedBundle::from_review(&bytes, &ContentDigest::of_bytes(&bytes), &proposal)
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
