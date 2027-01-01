//! Optional discovery before any operation, schema or grant exists.
//! The host owns the independent pin, trusted runtime, one-time approval
//! and custody of the disposable private directory through shutdown.
use super::{
    ContentDigest, InstalledReadError, download, installed_read,
    preview::{ArchiveContents, PreviewError, pinned_bytes},
};
use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};
use toolkit_package::{
    McpbManifest,
    local_artifacts::{PreparationLimits, materialize_inspection_zip},
};

/// Verified bytes retained for inspection and subsequent contract review.
pub struct Archive {
    file: File,
    expected: ContentDigest,
    contents: ArchiveContents,
}

impl Archive {
    /// Validate provenance even for an offline copy. Never fetch implicitly.
    pub fn check_location(url: &str, source: &str) -> Result<(), PreviewError> {
        if !crate::provisioning::proposal::BundleLead::valid_archive_url(url) {
            return Err(PreviewError::Lead);
        }
        download::archive_url(url).map_err(|_| PreviewError::Lead)?;
        crate::public_https::PublicUrl::parse(source).map_err(|_| PreviewError::Lead)?;
        Ok(())
    }

    /// Blocking. Reject configuration or trailing arguments before launch.
    pub fn inspect(mut file: File, expected: &ContentDigest) -> Result<Self, PreviewError> {
        let contents = ArchiveContents::read(&mut file, expected)?;
        let arguments = contents
            .imported
            .node_arguments(&BTreeMap::new())
            .map_err(|_| PreviewError::Contract)?;
        if !arguments.is_empty() || !contents.imported.manifest().user_config.is_empty() {
            return Err(PreviewError::Contract);
        }
        Ok(Self {
            file,
            expected: expected.clone(),
            contents,
        })
    }

    /// Apply the same catalog and recipe rules before offering to run code.
    /// Operation-specific checks still apply to the returned inventory.
    pub fn check_metadata(&self, tool: &str) -> Result<(), PreviewError> {
        use crate::provisioning::{Catalog, Id, recipe::Recipe};
        let m = self.manifest();
        if !Catalog::valid_metadata(&m.description, tool)
            || !Recipe::valid_entrypoint(&m.server.entry_point)
            || Id::new(&m.name).is_err()
            || toolkit_package::Revision::new(&m.version).is_err()
        {
            return Err(PreviewError::Contract);
        }
        Ok(())
    }

    pub fn manifest(&self) -> &McpbManifest {
        self.contents.imported.manifest()
    }

    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.contents
            .inventory
            .iter()
            .filter(|e| !e.directory)
            .map(|e| e.path.as_str())
    }

    pub fn minimum_node(&self) -> [u32; 3] {
        self.contents.minimum_node
    }

    /// Blocking. Recheck before extraction into a fresh host-owned root.
    /// The caller must dispose of this root after listing, including errors.
    pub fn prepare(mut self, root: &Path) -> Result<Listing, PreviewError> {
        #[cfg(windows)]
        let _pins =
            forge_windows::storage::private_directory(root).map_err(|_| PreviewError::File)?;
        let root = root.canonicalize().map_err(|_| PreviewError::File)?;
        let dir = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority())
            .map_err(|_| PreviewError::File)?;
        let raw = pinned_bytes(&mut self.file, &self.expected)?;
        materialize_inspection_zip(dir, &raw, &self.expected, &PreparationLimits::default())
            .map_err(|_| PreviewError::Bundle)?;
        let tree = root.join("tree");
        let entrypoint = tree.join(&self.manifest().server.entry_point);
        Ok(Listing {
            tree,
            entrypoint,
            minimum_node: self.minimum_node(),
            file: self.file,
        })
    }
}

/// An isolated launch whose only output is the server's untrusted contracts
/// and the original archive for separate installation review.
pub struct Listing {
    tree: PathBuf,
    entrypoint: PathBuf,
    minimum_node: [u32; 3],
    file: File,
}

impl Listing {
    /// Only after the host has approved running this exact software once.
    /// Runs unsandboxed as the host user. No tools are attached or called.
    pub async fn list_once(
        self,
        node: &Path,
        version: &str,
    ) -> Result<(File, BTreeMap<String, String>), InstalledReadError> {
        toolkit_package::check_mcpb_node_version(version, self.minimum_node)
            .map_err(|_| InstalledReadError::Node)?;
        let operations =
            installed_read::list_once(node, version, &self.entrypoint, &self.tree).await?;
        Ok((self.file, operations))
    }
}
