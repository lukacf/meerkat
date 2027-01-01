//! Offline staging of a host-selected self-contained Node MCPB.
//! The host owns review, directory custody, Node compatibility and any later launch.

use cap_std::fs::Dir;
use meerkat_core::{
    McpServerConfig,
    mcp_config::{McpServerAccess, reject_realm_server_env_references},
};
use std::{
    ffi::OsStr,
    fs::File,
    path::{Path, PathBuf},
};
#[cfg(unix)]
use std::{fs, os::unix::fs::MetadataExt};
use toolkit_package::{
    ActivationManifest, ContentDigest, Id, IntegrationPackage, McpbInstallPlan, ValidatedManifest,
    ValidationError,
    local_artifacts::{
        LocalArtifactInputs, LocalArtifactLayout, LocalArtifactPreparer, PreparationError,
        PreparationLimits, PreparedArtifactEvidence, PreparedLocalArtifact,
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
    /// Absolute, empty private directory dedicated to this attempt (0700 on Unix).
    pub root: &'a Path,
    /// Absolute path to a trusted Node executable. Staging never runs it.
    pub node: &'a Path,
}

/// Host-retained inputs for a previously staged selection. Supply the same
/// reviewed bytes, pins, component and paths used for [`stage`]. The host
/// keeps its evidence independently of the files in the staging directory.
pub struct McpbReopen<'a> {
    pub package: (&'a [u8], &'a ContentDigest),
    pub activation: (&'a [u8], &'a ContentDigest),
    pub configuration: (&'a [u8], &'a ContentDigest),
    pub component: &'a Id,
    pub root: &'a Path,
    pub node: &'a Path,
    pub evidence: &'a PreparedArtifactEvidence,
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
    selected: ValidatedManifest,
    evidence: PreparedArtifactEvidence,
}

impl Verification {
    fn recheck(&self) -> Result<(), StageError> {
        let (root, _) = reopen_artifact(
            &self.root,
            &self.selected,
            &self.selected.manifest().portable_mcp_entries[0].component,
            &self.evidence,
        )?;
        if root != self.root {
            return Err(StageError::Root);
        }
        Ok(())
    }
}

impl StagedMcpb {
    /// Retain this observation with the original host inputs for [`reopen`].
    /// It conveys no installation or launch authority.
    pub fn evidence(&self) -> &PreparedArtifactEvidence {
        &self.verification.evidence
    }

    /// Reopen and verify all staged files against the pinned archive. This
    /// blocking check cannot replace exclusive directory custody through use.
    pub fn recheck(&self) -> Result<(), StageError> {
        self.verification.recheck()
    }

    /// Check the same account-free transport policy used by live attachment
    /// before asking for a grant. This does not authorize a later launch.
    #[cfg(feature = "local-live")]
    pub fn check_account_free(&self) -> Result<(), StageError> {
        account_free(self.server.clone()).map(drop)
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
    #[error("expected a private absolute staging directory with the selected contents")]
    Root,
    #[error("expected an absolute path to an executable Node file")]
    Node,
    #[error("MCPB artifact preparation failed")]
    Preparation(#[from] PreparationError),
    #[error("invalid MCPB launch configuration")]
    Launch,
}

/// Use the same empty process environment for discovery and every
/// account-free launch. This does not restrict filesystem or network access.
#[cfg(all(feature = "local-live", unix))]
pub(super) fn account_free(mut config: McpServerConfig) -> Result<McpServerConfig, StageError> {
    use meerkat_core::{McpAccountDeclaration, mcp_config::McpTransportConfig};
    let McpTransportConfig::Stdio(stdio) = &mut config.transport else {
        return Err(StageError::Launch);
    };
    if config.connector.is_some() || !stdio.env.is_empty() || !stdio.secret_env.is_empty() {
        return Err(StageError::Launch);
    }
    // Core's trusted-host stdio transport inherits the process environment.
    // Clear it before exec. An '=' could turn the Node path into an env
    // assignment and leave the script in command position.
    if !Path::new(&stdio.command).is_absolute() || stdio.command.contains('=') {
        return Err(StageError::Node);
    }
    let node = std::mem::replace(&mut stdio.command, "/usr/bin/env".into());
    stdio.args.splice(..0, ["-i".into(), node]);
    config.account = Some(McpAccountDeclaration::NoAccount);
    Ok(config)
}

// The Windows trusted-host transport currently inherits the host environment.
// Do not claim a no-account launch until Core can clear it before spawning.
#[cfg(all(feature = "local-live", windows))]
pub(super) fn account_free(_config: McpServerConfig) -> Result<McpServerConfig, StageError> {
    Err(StageError::Launch)
}

fn document<T: serde::de::DeserializeOwned>(
    name: &'static str,
    bytes: &[u8],
) -> Result<T, StageError> {
    let json = strict_mcpb_json(bytes).map_err(|_| StageError::Document(name))?;
    serde_json::from_value(json).map_err(|_| StageError::Document(name))
}

fn private_root(path: &Path, expected_child: Option<&str>) -> Result<(PathBuf, Dir), StageError> {
    if !path.is_absolute() || !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(StageError::Root);
    }
    #[cfg(windows)]
    let _pinned = forge_windows::storage::private_directory(path).map_err(|_| StageError::Root)?;
    let path = path.canonicalize().map_err(|_| StageError::Root)?;
    if path.to_str().is_none() {
        return Err(StageError::Root);
    }
    let dir =
        Dir::open_ambient_dir(&path, cap_std::ambient_authority()).map_err(|_| StageError::Root)?;
    #[cfg(unix)]
    let metadata = dir.dir_metadata().map_err(|_| StageError::Root)?;
    #[cfg(unix)]
    if cap_std::fs::MetadataExt::mode(&metadata) & 0o777 != 0o700 {
        return Err(StageError::Root);
    }
    let mut entries = dir.entries().map_err(|_| StageError::Root)?;
    let first = entries
        .next()
        .transpose()
        .map_err(|_| StageError::Root)?
        .map(|entry| entry.file_name());
    if first.as_deref() != expected_child.map(OsStr::new) || entries.next().is_some() {
        return Err(StageError::Root);
    }
    Ok((path, dir))
}

fn reopen_artifact(
    root: &Path,
    selected: &ValidatedManifest,
    component: &Id,
    evidence: &PreparedArtifactEvidence,
) -> Result<(PathBuf, PreparedLocalArtifact), StageError> {
    let (root, directory) = private_root(root, Some(evidence.locator()))?;
    let prepared = LocalArtifactPreparer::new(directory).reopen_verified(
        selected,
        component,
        &LocalArtifactLayout::Zip,
        evidence,
        &PreparationLimits::default(),
    )?;
    Ok((root, prepared))
}

/// Stage one previously approved selection in a fresh host-owned directory.
/// This blocking operation performs local I/O only. On error the directory
/// can contain partial or fully prepared files. Retain it for reconciliation.
/// Before attaching the server, check the selected Node version against
/// [`McpbInstallPlan::check_node_version`] and apply the host's runtime policy.
pub fn stage(inputs: McpbInputs<'_>) -> Result<StagedMcpb, StageError> {
    let review = Review::validate(
        inputs.package,
        inputs.activation,
        inputs.configuration,
        inputs.component,
        inputs.node,
    )?;
    let (root, directory) = private_root(inputs.root, None)?;
    let prepared = LocalArtifactPreparer::new(directory).prepare(
        &review.selected,
        inputs.component,
        LocalArtifactLayout::Zip,
        LocalArtifactInputs {
            artifact: inputs.archive,
            pinned_dependencies: Default::default(),
        },
        &PreparationLimits::default(),
    )?;
    review.project(root, prepared)
}

/// Recover a staged connector using its retained payload and the host's
/// original evidence. This blocking check verifies the full tree in place
/// and rebuilds the launch plan. It never extracts, repairs or starts it.
/// The host still owns the Node binary, its compatibility and all approvals.
pub fn reopen(inputs: McpbReopen<'_>) -> Result<StagedMcpb, StageError> {
    let review = Review::validate(
        inputs.package,
        inputs.activation,
        inputs.configuration,
        inputs.component,
        inputs.node,
    )?;
    let (root, prepared) = reopen_artifact(
        inputs.root,
        &review.selected,
        inputs.component,
        inputs.evidence,
    )?;
    review.project(root, prepared)
}

struct Review<'a> {
    package: IntegrationPackage,
    selected: ValidatedManifest,
    component: &'a Id,
    configuration: &'a [u8],
    command: String,
    access: McpServerAccess,
}

impl<'a> Review<'a> {
    fn validate(
        package: (&[u8], &ContentDigest),
        activation: (&[u8], &ContentDigest),
        configuration: (&'a [u8], &ContentDigest),
        component: &'a Id,
        node: &Path,
    ) -> Result<Self, StageError> {
        for (name, (bytes, expected)) in [
            ("package", package),
            ("activation", activation),
            ("configuration", configuration),
        ] {
            if bytes.len() > 1024 * 1024 {
                return Err(StageError::TooLarge(name));
            }
            if ContentDigest::of_bytes(bytes) != *expected {
                return Err(StageError::DigestMismatch(name));
            }
        }
        let package: IntegrationPackage = document("package", package.0)?;
        let activation: ActivationManifest = document("activation", activation.0)?;
        let selected = activation.validate(&package)?;
        McpbInstallPlan::validate_selection(&package, &selected, component)?;
        McpbInstallPlan::validate_configuration(&selected, configuration.0)?;
        // The validated MCPB profile has one independent portable service.
        let operations = selected.manifest().portable_mcp_entries[0]
            .operation_tools
            .as_ref()
            .ok_or(StageError::MissingOperations)?;

        let access = McpServerAccess::allowing(operations.values().cloned());
        if !node.is_absolute() {
            return Err(StageError::Node);
        }
        #[cfg(windows)]
        let _runtime = forge_windows::storage::trusted_executable_with_parents(node)
            .map_err(|_| StageError::Node)?;
        let node = node.canonicalize().map_err(|_| StageError::Node)?;
        if node.as_os_str().as_encoded_bytes().contains(&b'=') {
            return Err(StageError::Node);
        }
        #[cfg(windows)]
        if !node
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(StageError::Node);
        }
        #[cfg(unix)]
        let metadata = fs::metadata(&node).map_err(|_| StageError::Node)?;
        #[cfg(unix)]
        if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
            return Err(StageError::Node);
        }
        let command = node
            .into_os_string()
            .into_string()
            .map_err(|_| StageError::Node)?;
        Ok(Self {
            package,
            selected,
            component,
            configuration: configuration.0,
            command,
            access,
        })
    }

    fn project(
        self,
        root: PathBuf,
        prepared: PreparedLocalArtifact,
    ) -> Result<StagedMcpb, StageError> {
        let plan = McpbInstallPlan::new(
            &self.package,
            &self.selected,
            self.component,
            &prepared,
            self.configuration,
        )?;
        let tree = root.join(prepared.evidence().locator()).join("tree");
        let script = tree.join(&plan.entrypoint.executable);
        let mut args = vec![script.to_str().ok_or(StageError::Launch)?.to_owned()];
        args.extend(plan.entrypoint.arguments.iter().cloned());
        let mut server = McpServerConfig::stdio(
            plan.mcp_name.as_str(),
            self.command,
            args,
            Default::default(),
        )
        .with_cwd(tree.to_str().ok_or(StageError::Launch)?)
        .map_err(|_| StageError::Launch)?;
        server.access = Some(self.access);
        server.validate_access().map_err(|_| StageError::Launch)?;
        reject_realm_server_env_references(std::slice::from_ref(&server))
            .map_err(|_| StageError::Launch)?;
        let verification = std::sync::Arc::new(Verification {
            root,
            selected: self.selected,
            evidence: prepared.evidence().clone(),
        });
        Ok(StagedMcpb {
            plan,
            server,
            verification,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    const PACKAGE: &[u8] =
        include_bytes!("../../../toolkit-package/tests/fixtures/node-install/package.json");
    const CONFIGURATION: &[u8] = b"{}";

    #[cfg(all(feature = "local-live", windows))]
    #[test]
    fn account_free_requires_pre_spawn_environment_clearing() {
        let server = McpServerConfig::stdio(
            "research",
            r"C:\Program Files\nodejs\node.exe",
            vec![r"C:\team\main.js".into()],
            Default::default(),
        );
        assert!(matches!(account_free(server), Err(StageError::Launch)));
    }

    #[cfg(all(feature = "local-live", unix))]
    #[test]
    fn account_free_launch_keeps_arguments_and_discards_the_ambient_environment() {
        use meerkat_core::{McpAccountDeclaration, mcp_config::McpTransportConfig};
        let config = |node: &str| {
            McpServerConfig::stdio(
                "research",
                node,
                vec!["/opt/team tool/main.js".into(), "tag=public".into()],
                Default::default(),
            )
        };
        let command = account_free(config("/opt/runtime/node")).unwrap();
        assert_eq!(command.account, Some(McpAccountDeclaration::NoAccount));
        let McpTransportConfig::Stdio(stdio) = command.transport else {
            panic!()
        };
        assert_eq!(stdio.command, "/usr/bin/env");
        assert_eq!(
            stdio.args,
            [
                "-i",
                "/opt/runtime/node",
                "/opt/team tool/main.js",
                "tag=public"
            ]
        );
        for path in ["node", "/opt/node=alias"] {
            assert!(matches!(account_free(config(path)), Err(StageError::Node)));
        }
    }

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

    fn attempt_root(parent: &Path) -> PathBuf {
        let root = parent.join("attempt");
        #[cfg(unix)]
        {
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(windows)]
        forge_windows::storage::create_private_dir(&root).unwrap();
        root
    }

    #[test]
    fn restricted_selection_and_operation_mapping_are_required_before_preparation() {
        let parent = tempfile::tempdir().unwrap();
        let root = attempt_root(parent.path());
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
                root: &root,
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
        assert!(root.read_dir().unwrap().next().is_none());

        // The test executable stands in for a host-selected path. Nothing is launched.
        #[cfg(unix)]
        let executable = std::env::current_exe().unwrap();
        #[cfg(windows)]
        let executable = {
            // The build's test executable can have multiple hard links.
            let runtime = parent.path().join("runtime");
            forge_windows::storage::create_private_dir(&runtime).unwrap();
            let node = runtime.join("node.exe");
            std::fs::write(&node, b"inert fixture").unwrap();
            node
        };
        assert!(matches!(
            attempt(&selection, &executable),
            Err(StageError::Preparation(PreparationError::DigestMismatch))
        ));
        assert!(!root.join("prepared").exists());
        assert!(matches!(
            attempt(&selection, &executable),
            Err(StageError::Root)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn staging_refuses_shared_directories_and_symlinks() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(private_root(&root, None), Err(StageError::Root)));
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let alias = parent.path().join("alias");
        symlink(&root, &alias).unwrap();
        assert!(matches!(private_root(&alias, None), Err(StageError::Root)));
        assert!(private_root(&root, None).is_ok());
    }

    #[test]
    fn recovery_requires_the_original_prepared_directory_alone() {
        let parent = tempfile::tempdir().unwrap();
        let root = attempt_root(parent.path());
        let recover = || private_root(&root, Some("prepared"));
        assert!(matches!(recover(), Err(StageError::Root)));
        std::fs::create_dir(root.join("prepared")).unwrap();
        assert!(recover().is_ok());
        assert!(matches!(private_root(&root, None), Err(StageError::Root)));
        std::fs::create_dir(root.join("incomplete")).unwrap();
        assert!(matches!(recover(), Err(StageError::Root)));
    }
}
