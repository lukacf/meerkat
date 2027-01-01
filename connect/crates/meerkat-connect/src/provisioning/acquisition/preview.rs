//! Turn a research lead into a software review without executing the bundle.
//! The host supplies an independently checked release pin, reviews the code
//! and tool contract, and chooses public settings and policy. Only the normal
//! selection and installation interfaces can take a draft further.

use super::{Proposal, Recipe, ReviewedBundle, Selection, download, proposal};
use crate::provisioning::{ContentDigest, DeclaredEffect, Id, proposal::BundleLead};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Seek},
};
use toolkit_package::{
    ImportedMcpbManifest, McpbManifest, canonical_json,
    local_artifacts::{InspectedZipEntry, PreparationLimits, inspect_zip_selection},
};

#[derive(Debug, thiserror::Error)]
pub enum PreviewError {
    #[error("Expected a complete bundle lead with a public release and input schema")]
    Lead,
    #[error("The proposed or actual archive differs from the verified SHA-256")]
    Pin,
    #[error("Expected a readable, bounded MCPB archive file")]
    File,
    #[error("Expected a supported self-contained Node MCPB with an available entry point")]
    Bundle,
    #[error("Unsupported public settings or operation. Review the bundle and its tool contract")]
    Contract,
    #[error("This software selection cannot be represented in a bounded review")]
    Size,
}

/// A proposal bound to a host-selected artifact. Holds no deployment authority.
pub struct Release<'a> {
    proposal: &'a Proposal,
    lead: &'a BundleLead,
}

impl<'a> Release<'a> {
    /// Verify the public URL and digest independently before authorizing a
    /// fetch. Never copy the pin from the model or the submitted proposal.
    pub fn checked(proposal: &'a Proposal, pin: &ContentDigest) -> Result<Self, PreviewError> {
        let lead = proposal.bundle.as_ref().ok_or(PreviewError::Lead)?;
        let release = Self::validated(proposal, lead)?;
        if lead.archive_sha256 != *pin {
            return Err(PreviewError::Pin);
        }
        Ok(release)
    }

    /// Complete a citation-only suggestion with the host's independently
    /// verified archive URL, SHA-256 and input schema for the cited operation.
    /// The original proposal stays unchanged. Review the evidence separately
    /// and retain the pin of the entire selection before installation.
    pub fn from_citation(
        proposal: &'a Proposal,
        verified: &'a BundleLead,
    ) -> Result<Self, PreviewError> {
        if proposal.bundle.is_some() || proposal.public_read.is_some() || !verified.valid() {
            return Err(PreviewError::Lead);
        }
        Self::validated(proposal, verified)
    }

    fn validated(proposal: &'a Proposal, lead: &'a BundleLead) -> Result<Self, PreviewError> {
        if !proposal::valid(proposal)
            || crate::public_https::PublicUrl::parse(&proposal.source).is_err()
            || download::archive_url(&lead.archive_url).is_err()
        {
            return Err(PreviewError::Lead);
        }
        Ok(Self { proposal, lead })
    }

    /// Fetch exactly the checked URL into an anonymous file for inspection.
    pub async fn fetch(&self) -> Result<File, download::DownloadError> {
        download::fetch(&self.lead.archive_url, &self.lead.archive_sha256).await
    }

    /// Blocking. Supply either the downloaded file or a host mirror. Verify
    /// the whole ZIP and read its manifest without extracting to disk. Staging
    /// always checks the archive pin again, including for the same file.
    pub fn inspect(self, archive: &mut File) -> Result<Preview, PreviewError> {
        let contents = ArchiveContents::read(archive, &self.lead.archive_sha256)?;
        Ok(Preview {
            proposal: self.proposal.clone(),
            evidence: self.lead.clone(),
            imported: contents.imported,
            inventory: contents.inventory,
            minimum_node: contents.minimum_node,
        })
    }
}

// The same ZIP, manifest and runtime checks apply before the operation
// contract is known and when producing the final installation review.
pub(super) struct ArchiveContents {
    pub(super) imported: ImportedMcpbManifest,
    pub(super) inventory: Vec<InspectedZipEntry>,
    pub(super) minimum_node: [u32; 3],
}

pub(super) fn pinned_bytes(
    archive: &mut File,
    pin: &ContentDigest,
) -> Result<Vec<u8>, PreviewError> {
    let limits = PreparationLimits::default();
    let meta = archive.metadata().map_err(|_| PreviewError::File)?;
    if !meta.is_file() || meta.len() > limits.maximum_raw_bytes {
        return Err(PreviewError::File);
    }
    archive.rewind().map_err(|_| PreviewError::File)?;
    let mut raw = Vec::new();
    archive
        .take(limits.maximum_raw_bytes + 1)
        .read_to_end(&mut raw)
        .map_err(|_| PreviewError::File)?;
    if raw.len() as u64 > limits.maximum_raw_bytes || ContentDigest::of_bytes(&raw) != *pin {
        return Err(PreviewError::Pin);
    }
    Ok(raw)
}

impl ArchiveContents {
    pub(super) fn read(archive: &mut File, pin: &ContentDigest) -> Result<Self, PreviewError> {
        let limits = PreparationLimits::default();
        let raw = pinned_bytes(archive, pin)?;
        let bound = ReviewedBundle::MAX_REVIEW_BYTES as u64;
        let zip = inspect_zip_selection(
            &raw,
            &BTreeSet::from(["manifest.json".into()]),
            &limits,
            bound,
            bound,
        )
        .map_err(|_| PreviewError::Bundle)?;
        let manifest = zip.files.get("manifest.json").ok_or(PreviewError::Bundle)?;
        let imported = ImportedMcpbManifest::parse(manifest).map_err(|_| PreviewError::Bundle)?;
        let minimum_node = imported.node_profile().map_err(|_| PreviewError::Bundle)?;
        if !zip.inventory.iter().any(|entry| {
            !entry.directory
                && entry.path == imported.manifest().server.entry_point
                && entry.byte_length > 0
        }) {
            return Err(PreviewError::Bundle);
        }
        Ok(Self {
            imported,
            inventory: zip.inventory,
            minimum_node,
        })
    }
}

/// All declaration text remains untrusted. A successful inspection says
/// nothing about code behavior, provenance, or the authenticity of a schema.
pub struct Preview {
    proposal: Proposal,
    evidence: BundleLead,
    imported: ImportedMcpbManifest,
    inventory: Vec<InspectedZipEntry>,
    minimum_node: [u32; 3],
}

pub struct ReviewInputs {
    pub publisher: Id,
    pub license: String,
    pub configuration: BTreeMap<String, String>,
    pub effect: DeclaredEffect,
    pub tool: String,
    pub duration_ms: u64,
}

pub(super) fn schema_digest(lead: &BundleLead) -> Option<ContentDigest> {
    let bytes = canonical_json(&lead.input_schema()?).ok()?;
    Some(ContentDigest::of_bytes(&bytes))
}

impl Preview {
    /// The release evidence used to construct the recipe. Show the complete
    /// schema to the operator even when the proposal supplied only a citation.
    pub fn evidence(&self) -> &BundleLead {
        &self.evidence
    }

    pub fn manifest(&self) -> &McpbManifest {
        self.imported.manifest()
    }

    pub fn inventory(&self) -> &[InspectedZipEntry] {
        &self.inventory
    }

    pub fn minimum_node(&self) -> [u32; 3] {
        self.minimum_node
    }

    /// Return the complete proposed selection for a separate host decision.
    /// Present the input schema and all launch arguments to the reviewer.
    /// After approval retain these exact bytes and their pin for
    /// [ReviewedBundle::from_review]. Never treat this output as consent.
    pub fn draft(&self, host: ReviewInputs) -> Result<Vec<u8>, PreviewError> {
        let manifest = self.manifest();
        let lead = self.evidence();
        let arguments = self
            .imported
            .node_arguments(&host.configuration)
            .map_err(|_| PreviewError::Contract)?;
        let recipe = Recipe {
            publisher: host.publisher,
            name: Id::new(&manifest.name).map_err(|_| PreviewError::Contract)?,
            version: manifest.version.clone(),
            description: manifest.description.clone(),
            license: host.license,
            source: self.proposal.source.clone(),
            archive_url: lead.archive_url.clone(),
            archive_digest: lead.archive_sha256.clone(),
            entrypoint: manifest.server.entry_point.clone(),
            arguments,
            configuration: host.configuration,
            operation: Id::new(&self.proposal.operation).map_err(|_| PreviewError::Contract)?,
            schema_digest: schema_digest(lead).ok_or(PreviewError::Lead)?,
            effect: host.effect,
            tool: host.tool,
            duration_ms: host.duration_ms,
        };
        recipe.documents().map_err(|_| PreviewError::Contract)?;
        let bytes = canonical_json(&Selection {
            proposal: self.proposal.clone(),
            recipe,
        })
        .map_err(|_| PreviewError::Contract)?;
        if bytes.len() > ReviewedBundle::MAX_REVIEW_BYTES {
            return Err(PreviewError::Size);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::super::AcquisitionError;
    use super::*;
    #[cfg(unix)]
    use crate::public_https::tests::{Server, response};
    use serde_json::json;
    #[cfg(unix)]
    use std::{path::Path, process::Command};

    fn proposal(url: &str, digest: &ContentDigest) -> Proposal {
        Proposal {
            provider: "Local fixtures".into(),
            need: "Create a workbook".into(),
            operation: "create_workbook".into(),
            rationale: "Export the numbers".into(),
            source: "https://example.org/releases".into(),
            public_read: None,
            bundle: Some(BundleLead {
                archive_url: url.into(),
                archive_sha256: digest.clone(),
                input_schema_json: r#"{ "type": "object", "properties": {} }"#.into(),
            }),
        }
    }

    #[cfg(unix)]
    fn inputs() -> ReviewInputs {
        ReviewInputs {
            publisher: Id::new("reviewed").unwrap(),
            license: "fixture-only".into(),
            configuration: BTreeMap::from([("output".into(), "/tmp/reviewed".into())]),
            effect: DeclaredEffect::Write,
            tool: "excel_create_workbook".into(),
            duration_ms: 600000,
        }
    }

    #[test]
    fn inspection_requires_independent_release_approval_and_matching_bytes() {
        let digest = ContentDigest::of_bytes(b"not a zip");
        let wrong = ContentDigest::of_bytes(b"different");
        let valid = proposal("https://example.org/package.mcpb", &digest);
        assert!(matches!(
            Release::checked(&valid, &wrong),
            Err(PreviewError::Pin)
        ));
        let private = proposal("https://127.0.0.1/package.mcpb", &digest);
        assert!(matches!(
            Release::checked(&private, &digest),
            Err(PreviewError::Lead)
        ));
        let mut file = tempfile::tempfile().unwrap();
        let inspect = |file: &mut File| Release::checked(&valid, &digest).unwrap().inspect(file);
        assert!(matches!(inspect(&mut file), Err(PreviewError::Pin)));
        std::io::Write::write_all(&mut file, b"not a zip").unwrap();
        assert!(matches!(inspect(&mut file), Err(PreviewError::Bundle)));
    }

    #[test]
    fn citation_completion_requires_a_bare_citation_and_valid_release() {
        let digest = ContentDigest::of_bytes(b"archive");
        let mut citation = proposal("https://example.org/package.mcpb", &digest);
        let verified = citation.bundle.clone().unwrap();
        assert!(Release::from_citation(&citation, &verified).is_err());
        citation.public_read = Some(
            serde_json::from_value(json!({
                "resource":"docs", "purpose":"research", "arguments":{"query":"Example"}
            }))
            .unwrap(),
        );
        assert!(Release::from_citation(&citation, &verified).is_err());
        assert!(Release::checked(&citation, &digest).is_err());
        citation.bundle = None;
        assert!(Release::from_citation(&citation, &verified).is_err());
        citation.public_read = None;
        assert!(Release::checked(&citation, &digest).is_err());
        for url in [
            "https://127.0.0.1/file.mcpb",
            "https://example.org/file.mcpb?key=value",
            "https://example.org/file.mcpb#fragment",
        ] {
            let mut invalid = verified.clone();
            invalid.archive_url = url.into();
            assert!(Release::from_citation(&citation, &invalid).is_err());
        }
        for schema in [
            r#"{"type":"array"}"#.to_owned(),
            r#"{"type":"array","type":"object"}"#.to_owned(),
            format!(r#"{{"type":"object"}}{}"#, " ".repeat(16384)),
        ] {
            let mut invalid = verified.clone();
            invalid.input_schema_json = schema;
            assert!(Release::from_citation(&citation, &invalid).is_err());
        }
        let mut wrong_file = tempfile::tempfile().unwrap();
        assert!(matches!(
            Release::from_citation(&citation, &verified)
                .unwrap()
                .inspect(&mut wrong_file),
            Err(PreviewError::Pin)
        ));
        citation.source = "https://127.0.0.1/docs".into();
        assert!(Release::from_citation(&citation, &verified).is_err());
    }

    #[cfg(unix)]
    fn fixtures() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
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
                .arg(dir.path())
                .status()
                .unwrap()
                .success()
        );
        dir
    }

    #[cfg(unix)]
    #[test]
    fn citation_preview_preserves_the_original_and_pins_the_host_contract() {
        let dir = fixtures();
        let path = dir.path().join("excel/artifact.mcpb");
        let digest = ContentDigest::of_bytes(&std::fs::read(&path).unwrap());
        let mut citation = proposal("https://example.org/excel.mcpb", &digest);
        let mut verified = citation.bundle.take().unwrap();
        verified.input_schema_json = r#"{
            "type":"object", "required":["values"], "additionalProperties":false,
            "properties":{"values":{"type":"array","minItems":3,"maxItems":3,
            "items":{"type":"integer","minimum":-1000000,"maximum":1000000}}}
        }"#
        .into();
        let inspect = || {
            Release::from_citation(&citation, &verified)
                .unwrap()
                .inspect(&mut File::open(&path).unwrap())
                .unwrap()
        };
        // Cancelling here leaves the original mirror usable, with no extraction.
        drop(inspect());
        assert!(!path.with_file_name("server.mjs").exists());
        assert!(!path.with_file_name("manifest.json").exists());
        let preview = inspect();
        assert_eq!(preview.evidence(), &verified);
        let bytes = preview.draft(inputs()).unwrap();
        let pin = ContentDigest::of_bytes(&bytes);
        let document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(document["proposal"], json!(citation));
        let reviewed = ReviewedBundle::from_review(&bytes, &pin, &citation).unwrap();
        assert_eq!(reviewed.recipe.archive_url, verified.archive_url);
        assert_eq!(reviewed.archive_digest(), &digest);
        let activation: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path.with_file_name("activation.json")).unwrap())
                .unwrap();
        assert_eq!(
            activation["exports"][0]["operations"][0]["schema_digest"],
            reviewed.recipe.schema_digest.as_str()
        );
        let mut substituted = citation.clone();
        substituted.bundle = Some(verified.clone());
        assert!(matches!(
            ReviewedBundle::from_review(&bytes, &pin, &substituted),
            Err(AcquisitionError::Proposal)
        ));
        // The host selection pin binds these fields for a citation-only lead.
        for (key, replacement) in [
            ("archive_url", json!("https://example.org/other.mcpb")),
            ("archive_digest", json!(ContentDigest::of_bytes(b"new"))),
            ("schema_digest", json!(ContentDigest::of_bytes(b"other"))),
        ] {
            let mut changed = document.clone();
            changed["recipe"][key] = replacement;
            assert!(matches!(
                ReviewedBundle::from_review(&canonical_json(&changed).unwrap(), &pin, &citation),
                Err(AcquisitionError::Pin)
            ));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn inspected_https_archive_yields_a_bound_selection_before_installation() {
        let dir = fixtures();
        let archive = std::fs::read(dir.path().join("excel/artifact.mcpb")).unwrap();
        let digest = ContentDigest::of_bytes(&archive);
        let server = Server::start(
            response(
                "200 OK",
                &format!("Content-Length: {}\r\n", archive.len()),
                &archive,
            ),
            false,
        )
        .await;
        let target = server.target("document-reader.invalid", "/excel.mcpb");
        let proposal = proposal(&target.requested, &digest);
        let release = Release::checked(&proposal, &digest).unwrap();
        // Only the fixture pins its transport to an in-process TLS server.
        let client = server
            .client(&target, true, Default::default())
            .build()
            .unwrap();
        let mut file = download::download(&target, client, &digest, archive.len() as u64)
            .await
            .unwrap();
        server.finish().await;
        let preview = release.inspect(&mut file).unwrap();
        assert_eq!(preview.evidence(), proposal.bundle.as_ref().unwrap());
        assert_eq!(preview.minimum_node(), [22, 2, 0]);
        assert_eq!(preview.inventory().len(), 2);
        assert!(matches!(
            preview.draft(ReviewInputs {
                configuration: BTreeMap::new(),
                ..inputs()
            }),
            Err(PreviewError::Contract)
        ));
        let bytes = preview.draft(inputs()).unwrap();
        let pin = ContentDigest::of_bytes(&bytes);
        let reviewed = ReviewedBundle::from_review(&bytes, &pin, &proposal).unwrap();
        assert_eq!(reviewed.recipe.arguments, vec!["/tmp/reviewed"]);
        assert_eq!(
            reviewed.recipe.schema_digest,
            ContentDigest::of_bytes(br#"{"properties":{},"type":"object"}"#)
        );
        assert_eq!(reviewed.archive_digest(), &digest);
        let document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for (key, replacement) in [
            ("archive_url", json!("https://example.org/other.mcpb")),
            ("archive_digest", json!(ContentDigest::of_bytes(b"new"))),
            ("schema_digest", json!(ContentDigest::of_bytes(b"other"))),
        ] {
            let mut changed = document.clone();
            changed["recipe"][key] = replacement;
            let replaced = canonical_json(&changed).unwrap();
            assert!(matches!(
                ReviewedBundle::from_review(
                    &replaced,
                    &ContentDigest::of_bytes(&replaced),
                    &proposal
                ),
                Err(AcquisitionError::Proposal)
            ));
        }
        let bundle = &document["proposal"]["bundle"];
        for replacement in [
            json!(null),
            json!([
                bundle["archive_url"],
                bundle["archive_sha256"],
                bundle["input_schema_json"]
            ]),
        ] {
            let mut changed = document.clone();
            changed["proposal"]["bundle"] = replacement;
            let replaced = canonical_json(&changed).unwrap();
            assert!(matches!(
                ReviewedBundle::from_review(
                    &replaced,
                    &ContentDigest::of_bytes(&replaced),
                    &proposal
                ),
                Err(AcquisitionError::Document)
            ));
        }
    }
}
