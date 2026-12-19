//! The destination operator owns the state directory and Node installation
//! through launch. A software approval permits running code as that OS user.
//! The reviewed destination separately pins the call and Core controls access.

use super::{ContentDigest, Result, draft, report};
use meerkat_connect::{
    embedded::SnapshotScope,
    portable::destination::{InstalledRead, InstalledReadSource},
    provisioning::{
        Connector, DeclaredEffect,
        acquisition::{Installation, PreparedArtifactEvidence, ReviewedBundle},
        proposal::BundleLead,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

// The receipt is embedded verbatim. Allow room for the escaped runtime path.
const MAX_ENVELOPE: u64 =
    (ReviewedBundle::MAX_RECEIPT_BYTES + BundleLead::MAX_SCHEMA_BYTES + 64 * 1024) as u64;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Runtime {
    node: PathBuf,
    sha256: ContentDigest,
    version: String,
}

impl Runtime {
    /// The host supplies the version from a separate trusted Node probe.
    /// This check is inert. Dispatch verifies the version again before use.
    pub(super) fn checked(node: &Path, version: &str) -> Result<Self> {
        let mut parts = version.strip_prefix('v').unwrap_or_default().split('.');
        if !node.is_absolute()
            || parts.clone().count() != 3
            || !parts.all(|s| {
                (1..=9).contains(&s.len())
                    && s.bytes().all(|b| b.is_ascii_digit())
                    && (s.len() == 1 || !s.starts_with('0'))
            })
        {
            return Err("Expected an absolute Node executable and a version like v22.2.0".into());
        }
        let node = node.canonicalize()?;
        let sha256 = Self::checked_digest(&node)?;
        Ok(Self {
            node,
            sha256,
            version: version.to_owned(),
        })
    }

    /// Check the canonical host path before probing Node for its version.
    pub(super) fn checked_digest(node: &Path) -> Result<ContentDigest> {
        if !node.is_absolute() || node.canonicalize()?.as_os_str() != node.as_os_str() {
            return Err("Expected a canonical absolute Node executable".into());
        }
        let observed = node.symlink_metadata()?;
        if node
            .to_str()
            .is_none_or(|p| p.contains('=') || p.chars().any(char::is_control))
            || !observed.is_file()
            || ![0, nix::unistd::geteuid().as_raw()].contains(&observed.uid())
            || observed.mode() & 0o6022 != 0
            || observed.mode() & 0o111 == 0
            || observed.len() == 0
        {
            return Err("Expected a trusted Node executable".into());
        }
        let file = File::options()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(node)?;
        let identity = |m: &Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
        let mut hash = Sha256::new();
        if identity(&observed) != identity(&file.metadata()?)
            || io::copy(&mut file.take(observed.len() + 1), &mut hash)? != observed.len()
            || identity(&observed) != identity(&node.symlink_metadata()?)
        {
            return Err("Node changed during verification".into());
        }
        Ok(ContentDigest::parse(format!("{:x}", hash.finalize()))?)
    }

    pub(super) fn node(&self) -> &Path {
        &self.node
    }

    pub(super) fn digest(&self) -> &ContentDigest {
        &self.sha256
    }

    pub(super) fn version(&self) -> &str {
        &self.version
    }

    pub(super) fn review(&self, software: &ReviewedBundle) -> Value {
        let recipe = software.recipe();
        json!({
            "publisher": recipe.publisher, "name": recipe.name, "version": recipe.version,
            "source": recipe.source,
            "archive_url": (!recipe.requires_mirror()).then_some(&recipe.archive_url),
            "archive_sha256": recipe.archive_digest, "entrypoint": recipe.entrypoint,
            "node_sha256": self.digest(), "node_version": self.version(),
            "raw_operation": recipe.operation, "schema_sha256": recipe.schema_digest,
        })
    }

    pub(super) fn recheck(&self) -> Result<()> {
        if Self::checked(&self.node, &self.version)? != *self {
            return Err("The approved Node runtime changed".into());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    schema_version: u8,
    runtime: Runtime,
    input_schema: Value,
    receipt_sha256: ContentDigest,
    #[serde(borrow)]
    receipt: &'a RawValue,
}

fn check_recipe(software: &ReviewedBundle, schema: &Value) -> Result<jsonschema::Validator> {
    let recipe = software.recipe();
    if recipe.effect != DeclaredEffect::Read
        || !recipe.arguments.is_empty()
        || !recipe.configuration.is_empty()
    {
        return Err("Expected a read without extra launch arguments or configuration".into());
    }
    let bytes = toolkit_package::canonical_json(schema)?;
    if bytes.len() > BundleLead::MAX_SCHEMA_BYTES
        || schema.get("type").and_then(Value::as_str) != Some("object")
        || ContentDigest::of_bytes(&bytes) != recipe.schema_digest
    {
        return Err("Expected the exact reviewed input schema".into());
    }
    jsonschema::validator_for(schema).map_err(|_| "Invalid reviewed input schema".into())
}

fn check_offer(offer: &Connector, read: &InstalledRead) -> Result<()> {
    if offer.operation != read.raw_operation || offer.tool != read.tool {
        return Err("The approved operation or tool differs from the requested read".into());
    }
    Ok(())
}

// Approval survives a removed bundle or runtime upgrade so that optional
// read failures don't prevent starting the colony or revoking the grant.
struct Approval {
    runtime: Runtime,
    software: ReviewedBundle,
    evidence: PreparedArtifactEvidence,
    validator: jsonschema::Validator,
    bundle: PathBuf,
}

impl Approval {
    fn reopen(&self) -> Result<Installation> {
        self.runtime.recheck()?;
        private_dir(&self.bundle)?;
        Ok(self
            .software
            .clone()
            .reopen(&self.bundle, &self.runtime.node, &self.evidence)?)
    }
}

fn private_dir(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    if !meta.is_dir()
        || meta.uid() != nix::unistd::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o700
    {
        return Err("Expected a private host directory".into());
    }
    Ok(())
}

// Toolkit seals its directories read-only. Allow TempDir to discard an
// unpublished attempt, including a duplicate of an existing installation.
pub(super) fn unseal_attempt(path: &Path) -> io::Result<()> {
    File::options()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(path)?
        .set_permissions(fs::Permissions::from_mode(0o700))?;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            unseal_attempt(&entry.path())?;
        }
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct Store {
    state: PathBuf,
}

impl Store {
    pub(super) fn new(state_dir: &Path) -> Self {
        Self {
            state: state_dir.to_owned(),
        }
    }

    fn root(&self, create: bool) -> Result<PathBuf> {
        private_dir(&self.state)?;
        let state = self.state.canonicalize()?;
        let root = state.join("installed");
        if create
            && let Err(error) = fs::DirBuilder::new().mode(0o700).create(&root)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        private_dir(&root)?;
        Ok(root)
    }

    /// Call only after independent host approval, while the team is stopped.
    /// Installation neither launches software nor grants access.
    pub(super) async fn stage(
        &self,
        software: ReviewedBundle,
        archive: File,
        runtime: Runtime,
        schema: Value,
    ) -> Result<ContentDigest> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            check_recipe(&software, &schema)?;
            runtime.recheck()?;
            let root = store.root(true)?;
            let attempt = tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(&root)?;
            let result = store.publish(attempt.path(), software, archive, runtime, schema);
            if attempt.path().exists() {
                unseal_attempt(attempt.path())?;
            }
            result
        })
        .await?
    }

    fn publish(
        &self,
        attempt: &Path,
        software: ReviewedBundle,
        archive: File,
        runtime: Runtime,
        schema: Value,
    ) -> Result<ContentDigest> {
        let bundle = attempt.join("bundle");
        fs::DirBuilder::new().mode(0o700).create(&bundle)?;
        let installed = software.clone().stage(archive, &bundle, &runtime.node)?;
        installed.check_fixed_read(runtime.version(), &json!({}))?;
        let receipt = software.receipt(&installed)?;
        let bytes = serde_json::to_vec(&Envelope {
            schema_version: 2,
            runtime,
            input_schema: schema,
            receipt_sha256: ContentDigest::of_bytes(&receipt),
            receipt: serde_json::from_slice(&receipt)?,
        })?;
        if bytes.len() as u64 > MAX_ENVELOPE {
            return Err("Installation receipt exceeds its size limit".into());
        }
        let pin = ContentDigest::of_bytes(&bytes);
        draft::save_private(&attempt.join("receipt.json"), &bytes)?;
        File::open(attempt)?.sync_all()?;

        // Publish the entire directory at once. Serialize host publishers,
        // never replace an old entry and verify even on an identical retry.
        let root = self.root(false)?;
        let guard = File::open(&root)?;
        guard.try_lock()?;
        let destination = root.join(pin.as_str());
        match destination.symlink_metadata() {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::rename(attempt, destination)?
            }
            Err(error) => return Err(error.into()),
        }
        guard.sync_all()?;
        File::open(&self.state)?.sync_all()?;
        self.approval(&pin)?.reopen()?;
        Ok(pin)
    }

    fn approval(&self, pin: &ContentDigest) -> Result<Approval> {
        let dir = self.root(false)?.join(pin.as_str());
        private_dir(&dir)?;
        let bytes = report::private_bytes(&dir.join("receipt.json"), MAX_ENVELOPE)
            .filter(|bytes| ContentDigest::of_bytes(bytes) == *pin)
            .ok_or("The approved installation receipt is unavailable")?;
        let envelope: Envelope<'_> = serde_json::from_slice(&bytes)?;
        if envelope.schema_version != 2 || serde_json::to_vec(&envelope)? != bytes {
            return Err("Invalid installation receipt".into());
        }
        let (software, evidence) = ReviewedBundle::check_receipt(
            envelope.receipt.get().as_bytes(),
            &envelope.receipt_sha256,
        )?;
        let validator = check_recipe(&software, &envelope.input_schema)?;
        Ok(Approval {
            runtime: envelope.runtime,
            software,
            evidence,
            validator,
            bundle: dir.join("bundle"),
        })
    }

    pub(super) fn review(&self, pin: &ContentDigest) -> Result<Value> {
        let approval = self.approval(pin)?;
        approval.reopen()?;
        Ok(approval.runtime.review(&approval.software))
    }

    fn approved_read(
        &self,
        scope: &SnapshotScope,
        read: &InstalledRead,
    ) -> Result<(Approval, Value)> {
        if !scope.operator_reviewed
            || scope.member != read.member
            || scope.access.operation != read.operation
            || scope.access.resource != read.resource
            || scope.purpose != read.purpose
        {
            return Err("Expected the reviewed optional read".into());
        }
        let approval = self.approval(&read.receipt_sha256)?;
        check_offer(approval.software.offer(), read)?;
        let arguments = serde_json::to_value(&read.public_arguments)?;
        if !approval.validator.is_valid(&arguments) {
            return Err("The fixed arguments do not match the approved input schema".into());
        }
        Ok((approval, arguments))
    }

    /// Use the same inert checks for an operator inspection and dispatch.
    /// Only dispatch can proceed to read_fixed, always after a fresh check.
    async fn reopen_read(
        &self,
        scope: &SnapshotScope,
        read: &InstalledRead,
    ) -> Option<(Installation, String, Value)> {
        let (store, scope, read) = (self.clone(), scope.clone(), read.clone());
        tokio::task::spawn_blocking(move || store.checked_read(&scope, &read))
            .await
            .ok()?
            .ok()
    }

    pub(super) async fn verifies(&self, scope: &SnapshotScope, read: &InstalledRead) -> bool {
        self.reopen_read(scope, read).await.is_some()
    }

    fn checked_read(
        &self,
        scope: &SnapshotScope,
        read: &InstalledRead,
    ) -> Result<(Installation, String, Value)> {
        let (approval, arguments) = self.approved_read(scope, read)?;
        let installed = approval.reopen()?;
        check_offer(installed.offer(), read)?;
        installed.check_fixed_read(approval.runtime.version(), &arguments)?;
        Ok((installed, approval.runtime.version, arguments))
    }
}

#[async_trait::async_trait]
impl InstalledReadSource for Store {
    fn accepts(&self, scope: &SnapshotScope, read: &InstalledRead) -> bool {
        self.approved_read(scope, read).is_ok()
    }

    async fn read(&self, scope: &SnapshotScope, read: &InstalledRead) -> Option<Value> {
        let (installed, version, arguments) = self.reopen_read(scope, read).await?;
        installed.read_fixed(&version, arguments).await.ok()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::{test_archive, unseal_test_dir};
