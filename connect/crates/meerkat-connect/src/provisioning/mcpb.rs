//! Offline staging of a host-selected self-contained Node MCPB.
//! The host owns review, directory custody, Node compatibility and any later launch.

use cap_std::fs::Dir;
use meerkat_core::{
    McpServerConfig,
    mcp_config::{McpServerAccess, reject_realm_server_env_references},
};
use std::{
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use toolkit_package::{
    ActivationManifest, ContentDigest, Id, IntegrationPackage, McpbInstallPlan, ValidationError,
    local_artifacts::{
        LocalArtifactInputs, LocalArtifactLayout, LocalArtifactPreparer, PreparationError,
        PreparationLimits,
    },
    strict_mcpb_json,
};

/// Each document pairs its original bytes with the raw SHA-256 from the host's
/// independent review. The selected component pins the archive digest.
pub struct McpbInputs<'a> {
    pub package: (&'a [u8], &'a ContentDigest),
    pub activation: (&'a [u8], &'a ContentDigest),
    /// Public string settings only. These may appear in process arguments.
    pub configuration: (&'a [u8], &'a ContentDigest),
    pub component: &'a Id,
    pub archive: File,
    /// Absolute, empty directory with mode 0700 dedicated to this attempt.
    pub root: &'a Path,
    /// Absolute path to a trusted Node executable. Staging never runs it.
    pub node: &'a Path,
}

/// Verified software and its proposed Core configuration. The host must keep
/// the root and runtime under its exclusive control through any later use.
pub struct StagedMcpb {
    verification: std::sync::Arc<Verification>,
    plan: McpbInstallPlan,
    server: McpServerConfig,
}

struct Verification {
    root: PathBuf,
    selected: toolkit_package::ValidatedManifest,
    evidence: toolkit_package::local_artifacts::PreparedArtifactEvidence,
}

impl Verification {
    fn recheck(&self) -> Result<(), StageError> {
        let dir = Dir::open_ambient_dir(&self.root, cap_std::ambient_authority())
            .map_err(|_| StageError::Root)?;
        let metadata = dir.dir_metadata().map_err(|_| StageError::Root)?;
        if cap_std::fs::MetadataExt::mode(&metadata) & 0o777 != 0o700 {
            return Err(StageError::Root);
        }
        LocalArtifactPreparer::new(dir).reopen_verified(
            &self.selected,
            &self.selected.manifest().portable_mcp_entries[0].component,
            &LocalArtifactLayout::Zip,
            &self.evidence,
            &PreparationLimits::default(),
        )?;
        Ok(())
    }
}

impl StagedMcpb {
    /// Reopen and verify all staged files against the pinned archive. This
    /// blocking check cannot replace exclusive directory custody through use.
    pub fn recheck(&self) -> Result<(), StageError> {
        self.verification.recheck()
    }

    #[cfg(feature = "local-live")]
    pub(super) async fn ready_for_launch(&self) -> bool {
        let verification = self.verification.clone();
        matches!(
            tokio::task::spawn_blocking(move || verification.recheck()).await,
            Ok(Ok(()))
        )
    }

    #[cfg(feature = "local-live")]
    pub(super) fn schema(&self, raw: &str) -> Option<&ContentDigest> {
        let manifest = self.verification.selected.manifest();
        let mapping = manifest.portable_mcp_entries[0].operation_tools.as_ref()?;
        let (operation, _) = mapping.iter().find(|(_, name)| name.as_str() == raw)?;
        manifest.exports.iter().find_map(|export| match export {
            toolkit_package::Export::ServiceConnector(service) => service
                .operations
                .iter()
                .find(|op| &op.id == operation)
                .map(|op| &op.schema_digest),
            _ => None,
        })
    }

    pub fn plan(&self) -> &McpbInstallPlan {
        &self.plan
    }

    /// Raw operations are restricted to the reviewed portable mapping.
    /// Resource policy, effects, grants and launch approval remain host decisions.
    pub fn server(&self) -> &McpServerConfig {
        &self.server
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StageError {
    #[error("MCPB {0} exceeds the 1 MiB document limit")]
    TooLarge(&'static str),
    #[error("MCPB {0} differs from the reviewed bytes")]
    DigestMismatch(&'static str),
    #[error("invalid MCPB {0} document")]
    Document(&'static str),
    #[error("invalid MCPB selection or launch declaration")]
    Selection(#[from] ValidationError),
    #[error("MCPB staging requires an explicit operation_tools mapping")]
    MissingOperations,
    #[error("expected a private, empty, absolute staging directory")]
    Root,
    #[error("expected an absolute path to an executable Node file")]
    Node,
    #[error("MCPB artifact preparation failed")]
    Preparation(#[from] PreparationError),
    #[error("invalid MCPB launch configuration")]
    Launch,
}

fn document<T: serde::de::DeserializeOwned>(
    name: &'static str,
    bytes: &[u8],
) -> Result<T, StageError> {
    let json = strict_mcpb_json(bytes).map_err(|_| StageError::Document(name))?;
    serde_json::from_value(json).map_err(|_| StageError::Document(name))
}

fn private_root(path: &Path) -> Result<(PathBuf, Dir), StageError> {
    if !path.is_absolute() || !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(StageError::Root);
    }
    let path = path.canonicalize().map_err(|_| StageError::Root)?;
    let dir =
        Dir::open_ambient_dir(&path, cap_std::ambient_authority()).map_err(|_| StageError::Root)?;
    let metadata = dir.dir_metadata().map_err(|_| StageError::Root)?;
    if path.to_str().is_none()
        || cap_std::fs::MetadataExt::mode(&metadata) & 0o777 != 0o700
        || dir
            .entries()
            .map_err(|_| StageError::Root)?
            .next()
            .is_some()
    {
        return Err(StageError::Root);
    }
    Ok((path, dir))
}

/// Stage one previously approved selection in a fresh host-owned directory.
/// This blocking operation performs local I/O only. On error the directory
/// can contain partial or fully prepared files. Retain it for reconciliation.
/// Before attaching the server, check the selected Node version against
/// [`McpbInstallPlan::check_node_version`] and apply the host's runtime policy.
pub fn stage(inputs: McpbInputs<'_>) -> Result<StagedMcpb, StageError> {
    for (name, (bytes, expected)) in [
        ("package", inputs.package),
        ("activation", inputs.activation),
        ("configuration", inputs.configuration),
    ] {
        if bytes.len() > 1024 * 1024 {
            return Err(StageError::TooLarge(name));
        }
        if ContentDigest::of_bytes(bytes) != *expected {
            return Err(StageError::DigestMismatch(name));
        }
    }
    let package: IntegrationPackage = document("package", inputs.package.0)?;
    let activation: ActivationManifest = document("activation", inputs.activation.0)?;
    let selected = activation.validate(&package)?;
    McpbInstallPlan::validate_selection(&package, &selected, inputs.component)?;
    McpbInstallPlan::validate_configuration(&selected, inputs.configuration.0)?;
    // The validated MCPB profile has one independent portable service.
    let operations = selected.manifest().portable_mcp_entries[0]
        .operation_tools
        .as_ref()
        .ok_or(StageError::MissingOperations)?;

    if !inputs.node.is_absolute() {
        return Err(StageError::Node);
    }
    let node = inputs.node.canonicalize().map_err(|_| StageError::Node)?;
    let metadata = fs::metadata(&node).map_err(|_| StageError::Node)?;
    if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
        return Err(StageError::Node);
    }
    let command = node.to_str().ok_or(StageError::Node)?;
    let (root, directory) = private_root(inputs.root)?;
    let owner = LocalArtifactPreparer::new(directory);
    let prepared = owner.prepare(
        &selected,
        inputs.component,
        LocalArtifactLayout::Zip,
        LocalArtifactInputs {
            artifact: inputs.archive,
            pinned_dependencies: Default::default(),
        },
        &PreparationLimits::default(),
    )?;
    let plan = McpbInstallPlan::new(
        &package,
        &selected,
        inputs.component,
        &prepared,
        inputs.configuration.0,
    )?;
    let tree = root.join(prepared.evidence().locator()).join("tree");
    let script = tree.join(&plan.entrypoint.executable);
    let mut args = vec![script.to_str().ok_or(StageError::Launch)?.to_owned()];
    args.extend(plan.entrypoint.arguments.iter().cloned());
    let mut server =
        McpServerConfig::stdio(plan.mcp_name.as_str(), command, args, Default::default())
            .with_cwd(tree.to_str().ok_or(StageError::Launch)?)
            .map_err(|_| StageError::Launch)?;
    server.access = Some(McpServerAccess::allowing(operations.values().cloned()));
    server.validate_access().map_err(|_| StageError::Launch)?;
    reject_realm_server_env_references(std::slice::from_ref(&server))
        .map_err(|_| StageError::Launch)?;
    let verification = std::sync::Arc::new(Verification {
        root,
        selected,
        evidence: prepared.evidence().clone(),
    });
    Ok(StagedMcpb {
        plan,
        server,
        verification,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::os::unix::fs::{PermissionsExt, symlink};

    const PACKAGE: &[u8] =
        include_bytes!("../../../toolkit-package/tests/fixtures/node-install/package.json");
    const CONFIGURATION: &[u8] = b"{}";

    #[test]
    fn every_document_requires_its_own_raw_digest_before_deserialization() {
        let root = tempfile::tempdir().unwrap();
        let expected = ContentDigest::of_bytes(b"{}");
        let changed = ContentDigest::of_bytes(b"{}\n");
        for name in ["package", "activation", "configuration"] {
            let pin = |field| if name == field { &changed } else { &expected };
            let result = stage(McpbInputs {
                package: (b"{}", pin("package")),
                activation: (b"{}", pin("activation")),
                configuration: (b"{}", pin("configuration")),
                component: &Id::new("node-server").unwrap(),
                archive: tempfile::tempfile().unwrap(),
                root: root.path(),
                node: Path::new("node"),
            });
            assert!(matches!(result, Err(StageError::DigestMismatch(field)) if field == name));
        }
        assert!(root.path().read_dir().unwrap().next().is_none());
    }

    #[test]
    fn restricted_selection_and_operation_mapping_are_required_before_preparation() {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut selection: Value = serde_json::from_slice(include_bytes!(
            "../../../toolkit-package/tests/fixtures/node-install/activation.json"
        ))
        .unwrap();
        selection["configuration"]["content_digest"] =
            json!(ContentDigest::of_bytes(CONFIGURATION));
        let attempt = |selection: &Value, node: &Path| {
            let activation = serde_json::to_vec(selection).unwrap();
            stage(McpbInputs {
                package: (PACKAGE, &ContentDigest::of_bytes(PACKAGE)),
                activation: (&activation, &ContentDigest::of_bytes(&activation)),
                configuration: (CONFIGURATION, &ContentDigest::of_bytes(CONFIGURATION)),
                component: &Id::new("node-server").unwrap(),
                archive: tempfile::tempfile().unwrap(),
                root: root.path(),
                node,
            })
        };
        let relative = Path::new("node");
        assert!(matches!(
            attempt(&selection, relative),
            Err(StageError::Selection(_))
        ));
        selection["components"][0]["source"]["dependencies"] = json!({"kind":"self_contained"});
        assert!(matches!(
            attempt(&selection, relative),
            Err(StageError::MissingOperations)
        ));
        selection["portable_mcp_entries"][0]["operation_tools"] = json!({"fixture-read":"read"});
        assert!(matches!(
            attempt(&selection, relative),
            Err(StageError::Node)
        ));
        assert!(root.path().read_dir().unwrap().next().is_none());

        // The test executable stands in for a host-selected path. Nothing is launched.
        let executable = std::env::current_exe().unwrap();
        assert!(matches!(
            attempt(&selection, &executable),
            Err(StageError::Preparation(PreparationError::DigestMismatch))
        ));
        assert!(!root.path().join("prepared").exists());
        assert!(matches!(
            attempt(&selection, &executable),
            Err(StageError::Root)
        ));
    }

    #[test]
    fn staging_refuses_shared_directories_and_symlinks() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(private_root(&root), Err(StageError::Root)));
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let alias = parent.path().join("alias");
        symlink(&root, &alias).unwrap();
        assert!(matches!(private_root(&alias), Err(StageError::Root)));
        assert!(private_root(&root).is_ok());
    }
}
