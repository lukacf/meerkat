//! One unconfigured npm stdio server, converted offline to a local Node
//! MCPB. Never interpret a registry suggestion or a computed digest as
//! operator approval. Listing runs third-party code unsandboxed. Installation,
//! launch and the Core grant each retain their normal independent review.

pub mod fetch;

use super::{
    ContentDigest, Id,
    acquisition::{listing::Archive, preview::ReviewInputs},
    proposal::BundleLead,
    recipe::Recipe,
};
use serde::Serialize;
use std::{io::Write, path::Path};
pub use toolkit_package::local_artifacts::npm::{
    PackageReview, matches, tarball_url, valid_name, valid_range, valid_selection,
};
use toolkit_package::{canonical_json, local_artifacts::npm};
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum NpmError {
    #[error(transparent)]
    Import(#[from] npm::ImportError),
    #[error("could not retain the npm package for inspection")]
    File,
    #[error("the generated package is outside the supported Node MCPB profile")]
    Bundle,
    #[error("the approved archive digest differs from the inspected npm package")]
    Pin,
    #[error("invalid local mirror, operation, schema or host review settings")]
    Recipe,
}

/// Display the whole graph to the software reviewer. The selected lock is
/// embedded verbatim as package-lock.json alongside the unmodified payloads.
#[derive(Clone, Debug, Serialize)]
pub struct NpmReview {
    pub package: String,
    pub version: String,
    pub server: String,
    pub description: String,
    pub license: String,
    pub source: String,
    pub entrypoint: String,
    pub lock_sha256: ContentDigest,
    pub archive_sha256: ContentDigest,
    pub packages: Vec<PackageReview>,
}

/// Retains the inspected bytes in an anonymous file, outside the installed tree.
pub struct NpmBundle {
    review: NpmReview,
    archive: Archive,
}

/// Blocking offline import. The lock must select exactly this package and
/// version. Supply each unique tarball once, in any order. No network access,
/// filesystem extraction or execution is performed.
pub fn inspect(
    package: &str,
    version: &str,
    lock: &[u8],
    archives: &[Vec<u8>],
) -> Result<NpmBundle, NpmError> {
    let packed = npm::pack(package, version, lock, archives)?;
    let archive_sha256 = ContentDigest::of_bytes(&packed.bytes);
    let mut file = tempfile::tempfile().map_err(|_| NpmError::File)?;
    file.write_all(&packed.bytes).map_err(|_| NpmError::File)?;
    drop(packed.bytes);
    let archive = Archive::inspect(file, &archive_sha256).map_err(|_| NpmError::Bundle)?;
    archive
        .check_metadata(&packed.server)
        .map_err(|_| NpmError::Bundle)?;
    Ok(NpmBundle {
        review: NpmReview {
            package: package.into(),
            version: version.into(),
            source: format!("https://www.npmjs.com/package/{package}/v/{version}"),
            server: packed.server,
            description: packed.description,
            license: packed.license,
            entrypoint: packed.entrypoint,
            lock_sha256: ContentDigest::of_bytes(lock),
            archive_sha256,
            packages: packed.packages,
        },
        archive,
    })
}

impl NpmBundle {
    pub fn review(&self) -> &NpmReview {
        &self.review
    }

    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.archive.files()
    }

    pub fn minimum_node(&self) -> [u32; 3] {
        self.archive.minimum_node()
    }

    /// Return the exact inspected archive for a separately authorized one-time
    /// launch. Supply the pin from the operator's independent software review.
    pub fn approve(self, expected: &ContentDigest) -> Result<Archive, NpmError> {
        if expected != &self.review.archive_sha256 {
            return Err(NpmError::Pin);
        }
        Ok(self.archive)
    }
}

impl NpmReview {
    /// Draft an inert local recipe after listing. The generated archive has
    /// no public download URL. Keep the file returned by Listing::list_once
    /// and use ReviewedBundle::stage after reviewing the complete selection.
    pub fn recipe(
        &self,
        mirror: &Path,
        operation: &str,
        input_schema_json: &str,
        host: ReviewInputs,
    ) -> Result<Recipe, NpmError> {
        if !mirror.is_absolute()
            || !host.configuration.is_empty()
            || input_schema_json.len() > BundleLead::MAX_SCHEMA_BYTES
        {
            return Err(NpmError::Recipe);
        }
        let schema = toolkit_package::strict_mcpb_json(input_schema_json.as_bytes())
            .map_err(|_| NpmError::Recipe)?;
        if schema["type"] != "object" {
            return Err(NpmError::Recipe);
        }
        let archive = mirror.join(format!("{}.mcpb", self.archive_sha256));
        let recipe = Recipe {
            publisher: host.publisher,
            name: Id::new(&self.server).map_err(|_| NpmError::Recipe)?,
            version: self.version.clone(),
            description: self.description.clone(),
            license: host.license,
            source: self.source.clone(),
            archive_url: Url::from_file_path(archive)
                .map_err(|_| NpmError::Recipe)?
                .into(),
            archive_digest: self.archive_sha256.clone(),
            entrypoint: self.entrypoint.clone(),
            arguments: vec![],
            configuration: host.configuration,
            operation: Id::new(operation).map_err(|_| NpmError::Recipe)?,
            schema_digest: ContentDigest::of_bytes(
                &canonical_json(&schema).map_err(|_| NpmError::Recipe)?,
            ),
            effect: host.effect,
            tool: host.tool,
            duration_ms: host.duration_ms,
        };
        recipe.documents().map_err(|_| NpmError::Recipe)?;
        Ok(recipe)
    }
}

#[cfg(all(test, unix))]
mod tests;
