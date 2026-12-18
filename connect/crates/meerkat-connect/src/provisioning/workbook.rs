//! A local, account-free Excel writer from the sources shipped with Connect.
//! Building a package neither starts a server nor authorizes writing a report.

use super::{ContentDigest, DeclaredEffect, Id, recipe::Recipe};
use std::{collections::BTreeMap, os::unix::fs::MetadataExt, path::Path};
use toolkit_package::{canonical_json, local_artifacts::pack_node_mcpb};
use url::Url;

const SOURCE: &str = "https://github.com/lukacf/meerkat/tree/integration/connect-forge/connect/crates/meerkat-connect/examples/workbook";
const MANIFEST: &[u8] = include_bytes!("../../examples/workbook/manifest.json");
const TOOL: &[u8] = include_bytes!("../../examples/workbook/tool.json");

#[derive(Debug, thiserror::Error)]
pub enum WorkbookError {
    #[error("Expected absolute, canonical paths to the private output directory and local mirror")]
    Path,
    #[error(
        "Choose a private output directory owned by the mirror owner with no existing report.xlsx"
    )]
    Output,
    #[error("Invalid built-in workbook package")]
    Package,
}

/// Build inert archive bytes and a host-specific recipe. The caller chooses
/// the private output directory and its own mirror that will hold SHA256.mcpb.
/// Do not take either path from the agent. Only the catalog offer is public.
pub fn package(output: &Path, mirror: &Path) -> Result<(Recipe, Vec<u8>), WorkbookError> {
    for path in [output, mirror] {
        if !path.is_absolute()
            || path
                .to_str()
                .is_none_or(|s| s.chars().any(char::is_control))
            || path
                .canonicalize()
                .map_err(|_| WorkbookError::Path)?
                .as_os_str()
                != path.as_os_str()
            || !path.is_dir()
        {
            return Err(WorkbookError::Path);
        }
    }
    let meta = output.metadata().map_err(|_| WorkbookError::Path)?;
    if meta.uid() != mirror.metadata().map_err(|_| WorkbookError::Path)?.uid()
        || meta.mode() & 0o077 != 0
        || !matches!(output.join("report.xlsx").symlink_metadata(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(WorkbookError::Output);
    }
    let output = output.to_str().ok_or(WorkbookError::Path)?.to_owned();
    let invalid = |_| WorkbookError::Package;
    let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).map_err(invalid)?;
    let tool: serde_json::Value = serde_json::from_slice(TOOL).map_err(invalid)?;
    let mut script = b"const tool = ".to_vec();
    script.extend(canonical_json(&tool).map_err(invalid)?);
    script.extend_from_slice(
        concat!(
            ";\n",
            include_str!("../../examples/workbook/xlsx.mjs"),
            "\n",
            include_str!("../../examples/workbook/save.mjs"),
            "\n",
            include_str!("../../examples/workbook/stdio.mjs"),
        )
        .as_bytes(),
    );
    let archive = pack_node_mcpb(&canonical_json(&manifest).map_err(invalid)?, &script)
        .map_err(|_| WorkbookError::Package)?;
    let archive_digest = ContentDigest::of_bytes(&archive);
    let archive_url = Url::from_file_path(mirror.join(format!("{archive_digest}.mcpb")))
        .map_err(|_| WorkbookError::Path)?;
    let operation = Id::new(tool["name"].as_str().ok_or(WorkbookError::Package)?)
        .map_err(|_| WorkbookError::Package)?;
    let field = |key: &str| {
        manifest[key]
            .as_str()
            .map(str::to_owned)
            .ok_or(WorkbookError::Package)
    };
    let recipe = Recipe {
        publisher: Id::new("meerkat").map_err(|_| WorkbookError::Package)?,
        name: Id::new(field("name")?).map_err(|_| WorkbookError::Package)?,
        version: field("version")?,
        description: field("description")?,
        license: "MIT OR Apache-2.0".into(),
        source: SOURCE.into(),
        archive_url: archive_url.into(),
        archive_digest,
        entrypoint: "server.mjs".into(),
        arguments: vec![output.clone()],
        configuration: BTreeMap::from([("output".to_owned(), output)]),
        tool: format!("excel_{operation}"),
        operation,
        schema_digest: ContentDigest::of_bytes(
            &canonical_json(&tool["inputSchema"]).map_err(invalid)?,
        ),
        effect: DeclaredEffect::Write,
        duration_ms: 600_000,
    };
    Ok((recipe, archive))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn only_the_recipe_depends_on_the_output_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let output = root.join("private report");
        std::fs::create_dir(&output).unwrap();
        for path in [&output, &root] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let (a, bytes) = package(&output, &root).unwrap();
        let (b, second) = package(&root, &root).unwrap();
        assert_eq!(bytes, second);
        assert_eq!(a.archive_digest, ContentDigest::of_bytes(&bytes));
        assert_ne!(
            a.documents().unwrap().offer.id(),
            b.documents().unwrap().offer.id()
        );
        assert!(a.requires_mirror());
        assert!(package(Path::new("relative"), &root).is_err());
        assert!(package(&root.join("missing"), &root).is_err());
    }

    #[test]
    fn reject_shared_alias_or_occupied_destination() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let output = root.join("output");
        std::fs::create_dir(&output).unwrap();
        std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            package(&output, &root),
            Err(WorkbookError::Output)
        ));
        std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o700)).unwrap();
        let alias = root.join("alias");
        symlink(&output, &alias).unwrap();
        assert!(matches!(package(&alias, &root), Err(WorkbookError::Path)));
        assert!(package(&output.join("."), &root).is_err());
        let file = output.join("report.xlsx");
        symlink("missing", &file).unwrap();
        assert!(matches!(
            package(&output, &root),
            Err(WorkbookError::Output)
        ));
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, b"original").unwrap();
        assert!(matches!(
            package(&output, &root),
            Err(WorkbookError::Output)
        ));
        assert_eq!(std::fs::read(&file).unwrap(), b"original");
    }
}
