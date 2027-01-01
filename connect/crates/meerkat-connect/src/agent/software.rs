//! The operator can preapprove a recipe or review it with a live inbox entry.
//! Only the recipe supplies software, policy, launch arguments and the archive pin.

use meerkat_connect::provisioning::{
    Connector, ContentDigest,
    acquisition::{AcquisitionError, Installation, ReviewedBundle},
    download::DownloadError,
    mcpb::StageError,
    proposal::Proposal,
};
use std::{fs::File, io::Read, path::Path};
use toolkit_package::local_artifacts::PreparationError;

pub(super) struct Software {
    pub offer: Connector,
    pub archive_digest: ContentDigest,
    bundle: ReviewedBundle,
    // Hold the inspected descriptor, never an archive path supplied by the agent.
    inspected: Option<File>,
}

#[derive(Debug, thiserror::Error)]
enum SoftwareError {
    #[error("Could not read the reviewed recipe")]
    Read,
    #[error("Expected a recipe of at most 1 MiB matching the operator's SHA-256 pin")]
    Pin,
    #[error("Expected a valid Connect recipe JSON object with unique keys")]
    Recipe,
    #[error("The inbox proposal must be valid and match the recipe's citation and operation")]
    Proposal,
    #[error("Could not open the selected mirror archive")]
    Mirror,
    #[error("Artifact digest mismatch. Inspect the installation directory before retrying")]
    Archive,
    #[error("Expected an absolute path to an executable Node file")]
    Node,
    #[error("Expected an absolute, empty, private installation directory")]
    Root,
    #[error(transparent)]
    Download(DownloadError),
    #[error(
        "Could not verify or stage the reviewed bundle. Inspect the installation directory before retrying"
    )]
    Stage,
    #[error("Staging outcome unknown. Inspect the installation directory before retrying")]
    Unconfirmed,
}

// Avoid exposing local paths or archive contents even in debug output.
impl From<AcquisitionError> for SoftwareError {
    fn from(error: AcquisitionError) -> Self {
        match error {
            AcquisitionError::LocalArchive => Self::Mirror,
            AcquisitionError::Proposal => Self::Proposal,
            AcquisitionError::Pin => Self::Pin,
            AcquisitionError::Document | AcquisitionError::Recipe(_) => Self::Recipe,
            AcquisitionError::Download(error) => Self::Download(error),
            AcquisitionError::Stage(StageError::Node) => Self::Node,
            AcquisitionError::Stage(StageError::Root) => Self::Root,
            AcquisitionError::Stage(StageError::Preparation(PreparationError::DigestMismatch)) => {
                Self::Archive
            }
            AcquisitionError::Stage(StageError::Preparation(
                PreparationError::PublishedButUnconfirmed { .. },
            ))
            | AcquisitionError::Unconfirmed => Self::Unconfirmed,
            AcquisitionError::Stage(_) => Self::Stage,
        }
    }
}

impl Software {
    pub(super) fn review(path: &Path, pin: &str, proposal: &Proposal) -> super::Result<Self> {
        let (bytes, expected) = Self::read(path, pin)?;
        let bundle = ReviewedBundle::from_recipe_for_proposal(&bytes, &expected, proposal)
            .map_err(SoftwareError::from)?;
        Ok(Self::new(bundle))
    }

    pub(super) fn preapproved(path: &Path, pin: &str) -> super::Result<Self> {
        let (bytes, expected) = Self::read(path, pin)?;
        let bundle = ReviewedBundle::from_recipe(&bytes, &expected).map_err(SoftwareError::from)?;
        Ok(Self::new(bundle))
    }

    pub(super) fn accepted(
        bytes: &[u8],
        pin: &ContentDigest,
        proposal: &Proposal,
        archive: File,
    ) -> super::Result<Self> {
        let bundle =
            ReviewedBundle::from_review(bytes, pin, proposal).map_err(SoftwareError::from)?;
        let mut selected = Self::new(bundle);
        selected.inspected = Some(archive);
        Ok(selected)
    }

    fn read(path: &Path, pin: &str) -> super::Result<(Vec<u8>, ContentDigest)> {
        let expected = ContentDigest::parse(pin).map_err(|_| SoftwareError::Pin)?;
        let mut bytes = Vec::new();
        super::review_input(path)
            .and_then(|file| {
                file.take(ReviewedBundle::MAX_REVIEW_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|_| SoftwareError::Read)?;
        Ok((bytes, expected))
    }

    pub(super) fn validate_source(&self, mirror: Option<&Path>) -> super::Result<()> {
        if self.bundle.recipe().requires_mirror()
            && mirror.is_none()
            && !self.has_inspected_archive()
        {
            return Err("Use --mirror DIR to supply the reviewed local archive".into());
        }
        Ok(())
    }

    pub(super) fn has_inspected_archive(&self) -> bool {
        self.inspected.is_some()
    }

    pub(super) fn reviewed_bundle(&self) -> ReviewedBundle {
        self.bundle.clone()
    }

    pub(super) fn new(bundle: ReviewedBundle) -> Self {
        Self {
            offer: bundle.offer().clone(),
            archive_digest: bundle.archive_digest().clone(),
            bundle,
            inspected: None,
        }
    }

    /// Stage only. Keep the private slot for inspection on error or cancellation.
    pub(super) async fn install(
        &self,
        root: &Path,
        node: &Path,
        mirror: Option<&Path>,
    ) -> super::Result<Installation> {
        if !node.is_absolute() {
            return Err(SoftwareError::Node.into());
        }
        if !root.is_absolute() {
            return Err(SoftwareError::Root.into());
        }
        let bundle = self.bundle.clone();
        if let Some(file) = &self.inspected {
            let archive = file.try_clone().map_err(|_| SoftwareError::Archive)?;
            let (root, node) = (root.to_owned(), node.to_owned());
            return Ok(
                tokio::task::spawn_blocking(move || bundle.stage(archive, &root, &node))
                    .await
                    .map_err(|_| SoftwareError::Unconfirmed)?
                    .map_err(SoftwareError::from)?,
            );
        }
        let Some(mirror) = mirror else {
            return Ok(bundle
                .install(root, node)
                .await
                .map_err(SoftwareError::from)?);
        };
        let (mirror, root, node) = (mirror.to_owned(), root.to_owned(), node.to_owned());
        let installed = tokio::task::spawn_blocking(move || {
            let archive = super::review_input(&mirror).map_err(|_| SoftwareError::Mirror)?;
            bundle
                .stage(archive, &root, &node)
                .map_err(SoftwareError::from)
        })
        .await
        .map_err(|_| SoftwareError::Unconfirmed)??;
        Ok(installed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_connect::provisioning::{
        DeclaredEffect, Id, acquisition::Selection, recipe::Recipe,
    };
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    use toolkit_package::canonical_json;

    fn inputs() -> (Recipe, Proposal) {
        let proposal = Proposal {
            public_read: None,
            bundle: None,
            need: "Reports".into(),
            provider: "Example".into(),
            source: "https://example.org/reports".into(),
            operation: "read_report".into(),
            rationale: "Summarize the public report".into(),
        };
        let recipe = Recipe {
            publisher: Id::new("example").unwrap(),
            name: Id::new("reports").unwrap(),
            version: "1.0.0".into(),
            description: proposal.rationale.clone(),
            license: "MIT".into(),
            source: proposal.source.clone(),
            archive_url: "https://example.org/releases/reports.mcpb".into(),
            archive_digest: ContentDigest::of_bytes(b"reviewed archive"),
            entrypoint: "server.mjs".into(),
            arguments: vec![],
            configuration: Default::default(),
            operation: Id::new(&proposal.operation).unwrap(),
            schema_digest: ContentDigest::of_bytes(b"{}"),
            effect: DeclaredEffect::Read,
            tool: "reports_read_report".into(),
            duration_ms: 60_000,
        };
        (recipe, proposal)
    }

    #[test]
    fn local_recipe_requires_a_separately_selected_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let (mut recipe, _) = inputs();
        recipe.archive_url = format!("file:///elsewhere/{}.mcpb", recipe.archive_digest);
        let bytes = canonical_json(&recipe).unwrap();
        let path = dir.path().join("local.json");
        fs::write(&path, &bytes).unwrap();
        let software =
            Software::preapproved(&path, ContentDigest::of_bytes(&bytes).as_str()).unwrap();
        assert!(software.validate_source(None).is_err());
        software.validate_source(Some(dir.path())).unwrap();
    }

    #[tokio::test]
    async fn preapproved_offer_survives_cancellation_and_never_rereads_the_recipe() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recipe.json");
        let (recipe, _) = inputs();
        let bytes = canonical_json(&recipe).unwrap();
        let pin = ContentDigest::of_bytes(&bytes);
        fs::write(&path, &bytes).unwrap();
        let pending = Software::preapproved(&path, pin.as_str()).unwrap();
        assert_eq!(pending.offer.id(), recipe.documents().unwrap().offer.id());
        assert_eq!(pending.archive_digest, recipe.archive_digest);
        fs::write(&path, b"changed").unwrap();
        let error = Software::preapproved(&path, pin.as_str()).err().unwrap();
        assert!(matches!(
            error.downcast_ref::<SoftwareError>(),
            Some(SoftwareError::Pin)
        ));

        let node = std::env::current_exe().unwrap();
        let missing = dir.path().join("missing.mcpb");
        drop(pending.install(dir.path(), &node, Some(&missing)));
        let error = pending
            .install(dir.path(), &node, Some(&missing))
            .await
            .err()
            .unwrap();
        assert!(matches!(
            error.downcast_ref::<SoftwareError>(),
            Some(SoftwareError::Mirror)
        ));
        assert_eq!(pending.offer.id(), recipe.documents().unwrap().offer.id());
    }

    #[test]
    fn preview_requires_exact_recipe_bytes_and_matching_inbox_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recipe.json");
        let (recipe, proposal) = inputs();
        let bytes = serde_json::to_vec_pretty(&recipe).unwrap();
        fs::write(&path, &bytes).unwrap();
        let pin = ContentDigest::of_bytes(&bytes);
        let review = |p: &Proposal| Software::review(&path, pin.as_str(), p);
        let software = review(&proposal).unwrap();
        assert_eq!(software.offer.id(), recipe.documents().unwrap().offer.id());
        assert_eq!(software.archive_digest, recipe.archive_digest);
        for other in [
            Proposal {
                source: "https://example.org/other".into(),
                ..proposal.clone()
            },
            Proposal {
                operation: "write_report".into(),
                ..proposal.clone()
            },
        ] {
            let error = review(&other).err().unwrap();
            assert!(matches!(
                error.downcast_ref::<SoftwareError>(),
                Some(SoftwareError::Proposal)
            ));
        }
        fs::write(&path, canonical_json(&recipe).unwrap()).unwrap();
        let error = review(&proposal).err().unwrap();
        assert!(matches!(
            error.downcast_ref::<SoftwareError>(),
            Some(SoftwareError::Pin)
        ));
    }

    #[test]
    fn rejects_duplicate_keys_unknown_fields_and_preassembled_selections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recipe.json");
        let (recipe, proposal) = inputs();
        let text = serde_json::to_string(&recipe).unwrap();
        for invalid in [
            text.replace(
                r#""configuration":{}"#,
                r#""configuration":{"a":"1","\u0061":"2"}"#,
            ),
            text.replacen('{', r#"{"approved":true,"#, 1),
            serde_json::to_string(&Selection {
                recipe,
                proposal: proposal.clone(),
            })
            .unwrap(),
        ] {
            let pin = ContentDigest::of_bytes(invalid.as_bytes());
            fs::write(&path, invalid).unwrap();
            let error = Software::review(&path, pin.as_str(), &proposal)
                .err()
                .unwrap();
            assert!(matches!(
                error.downcast_ref::<SoftwareError>(),
                Some(SoftwareError::Recipe)
            ));
        }
    }

    #[tokio::test]
    async fn rejects_relative_node_and_checks_local_mirror_bytes_without_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recipe.json");
        let slot = dir.path().join("slot");
        #[cfg(unix)]
        fs::DirBuilder::new().mode(0o700).create(&slot).unwrap();
        #[cfg(windows)]
        forge_windows::storage::create_private_dir(&slot).unwrap();
        let (recipe, proposal) = inputs();
        let bytes = canonical_json(&recipe).unwrap();
        fs::write(&path, &bytes).unwrap();
        let pin = ContentDigest::of_bytes(&bytes);
        let review = || Software::review(&path, pin.as_str(), &proposal).unwrap();
        let mirror = dir.path().join("private-mirror.mcpb");
        let error = review()
            .install(&slot, Path::new("node"), Some(&mirror))
            .await
            .err()
            .unwrap();
        assert!(matches!(
            error.downcast_ref::<SoftwareError>(),
            Some(SoftwareError::Node)
        ));
        let node = std::env::current_exe().unwrap(); // Staging never executes Node.
        let error = review()
            .install(&slot, &node, Some(&mirror))
            .await
            .err()
            .unwrap();
        assert!(matches!(
            error.downcast_ref::<SoftwareError>(),
            Some(SoftwareError::Mirror)
        ));
        assert!(!format!("{error:?} {error}").contains("private-mirror"));
        fs::write(&mirror, b"substituted bytes").unwrap();
        let error = review()
            .install(&slot, &node, Some(&mirror))
            .await
            .err()
            .unwrap();
        assert!(matches!(
            error.downcast_ref::<SoftwareError>(),
            Some(SoftwareError::Archive)
        ));
    }
}
