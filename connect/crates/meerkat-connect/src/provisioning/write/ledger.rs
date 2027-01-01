//! A claim is durable before asking Core to spend the grant. A process that
//! stops at any later await leaves an uncertain receipt, never a pending job.
//! No member text, tool arguments, credentials or service responses are logged.

use super::{
    ContentDigest, Id, Result, ToolAudience, ToolDef, WriteAuthority, WriteDestination, WriteError,
    WriteProposal, WriteReceipt, WriteRoute, WriteRouteReview, WriteStatus, canonical_json,
};
#[cfg(windows)]
use forge_windows::storage as private;
use meerkat_mcp::McpAuthResolver;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::time::timeout;

const MAX_ROUTES: usize = 128;
const MAX_ROW: u64 = 32 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRoute {
    review: WriteRouteReview,
    audience: ToolAudience,
}

impl StoredRoute {
    fn restore(self) -> Result<Arc<WriteRoute>> {
        let review = self.review;
        let definition = ToolDef::new(
            review.destination.raw_operation.as_str(),
            &review.provider_description,
            review.input_schema.clone(),
        )
        .with_audience(self.audience);
        let route = WriteRoute::new(review.destination.clone(), &definition)?;
        if route.review() != &review {
            return Err(WriteError::Storage);
        }
        Ok(route)
    }
}

fn route_name(destination: &WriteDestination) -> Result<String> {
    let bytes = canonical_json(&(
        &destination.project,
        &destination.member,
        &destination.operation,
        &destination.resource,
        &destination.purpose,
    ))
    .map_err(|_| WriteError::Storage)?;
    Ok(format!("route-{}.json", ContentDigest::of_bytes(&bytes)))
}

fn receipt_name(request_id: &Id) -> String {
    // Reusing a durable step ID with *different* arguments must still collide.
    format!(
        "receipt-{}.json",
        ContentDigest::of_bytes(request_id.as_str().as_bytes())
    )
}

fn storage<T>(_: T) -> WriteError {
    WriteError::Storage
}

/// Host-owned, per-deployment storage. Never stage in a temporary directory
/// or reset this directory while the deployment's steps can be replayed.
#[derive(Clone)]
pub struct WriteLedger {
    root: PathBuf,
    // Keep the ledger and all ancestors from being moved during use.
    #[cfg(windows)]
    _pins: Arc<Vec<File>>,
}

impl WriteLedger {
    /// The parent is the trusted deployment's existing private state root.
    pub fn open(root: &Path) -> Result<Self> {
        #[cfg(windows)]
        let parent = std::path::absolute(root).map_err(storage)?;
        #[cfg(not(windows))]
        let parent = root.canonicalize().map_err(storage)?;
        let root = parent.join("connect-write-ledger");
        #[cfg(windows)]
        let pins = {
            match private::create_private_dir(&root) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(_) => return Err(WriteError::Storage),
            }
            private::private_directory(&root).map_err(storage)?
        };
        #[cfg(not(windows))]
        {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&root) {
                Ok(()) => File::open(&parent)
                    .and_then(|dir| dir.sync_all())
                    .map_err(storage)?,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(_) => return Err(WriteError::Storage),
            }
            let metadata = root.symlink_metadata().map_err(storage)?;
            if !metadata.is_dir() {
                return Err(WriteError::Storage);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.mode() & 0o7777 != 0o700
                    || metadata.uid() != parent.metadata().map_err(storage)?.uid()
                {
                    return Err(WriteError::Storage);
                }
            }
        }
        Ok(Self {
            root,
            #[cfg(windows)]
            _pins: Arc::new(pins),
        })
    }

    fn read<T: DeserializeOwned + Serialize>(&self, name: &str) -> Result<Option<T>> {
        let path = self.root.join(name);
        let metadata = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(WriteError::Storage),
        };
        if !metadata.is_file() || metadata.len() > MAX_ROW {
            return Err(WriteError::Storage);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.mode() & 0o7077 != 0
                || metadata.nlink() != 1
                || metadata.uid() != self.root.metadata().map_err(storage)?.uid()
            {
                return Err(WriteError::Storage);
            }
        }
        #[cfg(windows)]
        let file =
            private::open_private_file(&path, File::options().read(true)).map_err(storage)?;
        #[cfg(not(windows))]
        let file = File::open(path).map_err(storage)?;
        let mut bytes = Vec::new();
        file.take(MAX_ROW + 1)
            .read_to_end(&mut bytes)
            .map_err(storage)?;
        let value = serde_json::from_slice::<T>(&bytes).map_err(storage)?;
        if bytes.len() as u64 > MAX_ROW || canonical_json(&value).map_err(storage)? != bytes {
            return Err(WriteError::Storage);
        }
        Ok(Some(value))
    }

    // Only the unique holder of an already persisted claim may replace it
    // with a terminal receipt. No path through this owner removes a claim.
    fn store(&self, name: &str, row: &impl Serialize, replace: bool) -> Result<()> {
        let bytes = canonical_json(row).map_err(storage)?;
        if bytes.len() as u64 > MAX_ROW {
            return Err(WriteError::Storage);
        }
        #[cfg(windows)]
        let mut temp = tempfile::Builder::new()
            .make_in(&self.root, |path| {
                private::open_private_file(
                    path,
                    File::options().read(true).write(true).create_new(true),
                )
            })
            .map_err(storage)?;
        #[cfg(not(windows))]
        let mut temp = tempfile::NamedTempFile::new_in(&self.root).map_err(storage)?;
        temp.write_all(&bytes).map_err(storage)?;
        temp.as_file().sync_all().map_err(storage)?;
        let path = self.root.join(name);
        #[cfg(windows)]
        {
            // File data is already flushed. Publish in the same private directory
            // with a write-through move and no replacement for a fresh claim.
            let mut source = temp.into_temp_path();
            private::publish_file(&source, &path, replace).map_err(|error| {
                if !replace && error.kind() == ErrorKind::AlreadyExists {
                    WriteError::Decided
                } else {
                    WriteError::Storage
                }
            })?;
            source.disable_cleanup(true);
            Ok(())
        }
        #[cfg(not(windows))]
        {
            if replace {
                temp.persist(path).map_err(storage)?;
            } else {
                temp.persist_noclobber(path).map_err(|error| {
                    if error.error.kind() == ErrorKind::AlreadyExists {
                        WriteError::Decided
                    } else {
                        WriteError::Storage
                    }
                })?;
            }
            File::open(&self.root)
                .and_then(|dir| dir.sync_all())
                .map_err(storage)
        }
    }

    pub fn routes(&self) -> Result<Vec<Arc<WriteRoute>>> {
        let mut routes: Vec<Arc<WriteRoute>> = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(storage)? {
            let name = entry.map_err(storage)?.file_name();
            let name = name.to_str().ok_or(WriteError::Storage)?;
            if !name.starts_with("route-") {
                continue;
            }
            if routes.len() == MAX_ROUTES {
                return Err(WriteError::Storage);
            }
            let route = self
                .read::<StoredRoute>(name)?
                .ok_or(WriteError::Storage)?
                .restore()?;
            if name != route_name(route.destination())?
                || routes
                    .iter()
                    .any(|old| old.destination().tool == route.destination().tool)
            {
                return Err(WriteError::Storage);
            }
            routes.push(route);
        }
        routes.sort_unstable_by(|a, b| a.destination().tool.cmp(&b.destination().tool));
        Ok(routes)
    }

    /// Only after the operator approves the entire route review. Registration
    /// is immutable and authorizes no service call.
    pub fn register(&self, route: Arc<WriteRoute>) -> Result<()> {
        // Windows byte-range locks require a regular file. Keep one stable
        // lock target across registrations, independent of all published rows.
        #[cfg(windows)]
        let guard = {
            use std::os::windows::fs::OpenOptionsExt;
            const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
            private::open_private_file(
                &self.root.join("registration.lock"),
                File::options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .share_mode(SHARE_READ_WRITE),
            )
            .map_err(storage)?
        };
        #[cfg(not(windows))]
        let guard = File::open(&self.root).map_err(storage)?;
        guard.try_lock().map_err(storage)?;
        let existing = self.routes()?;
        if existing.len() >= MAX_ROUTES
            || existing
                .iter()
                .any(|old| old.destination().tool == route.destination().tool)
        {
            return Err(WriteError::Review);
        }
        self.store(
            &route_name(route.destination())?,
            &StoredRoute {
                review: route.review.clone(),
                audience: route.audience,
            },
            false,
        )
    }

    pub fn status(&self, request_id: &Id) -> Result<Option<WriteReceipt>> {
        let row = self.read::<WriteReceipt>(&receipt_name(request_id))?;
        if row.as_ref().is_some_and(|r| r.request_id != *request_id) {
            return Err(WriteError::Storage);
        }
        Ok(row)
    }

    fn checked(
        &self,
        proposal: &WriteProposal,
        expected: &ContentDigest,
    ) -> Result<Arc<WriteRoute>> {
        if expected != proposal.digest() {
            return Err(WriteError::Review);
        }
        if self.status(proposal.request_id())?.is_some() {
            return Err(WriteError::Decided);
        }
        let route = self
            .read::<StoredRoute>(&route_name(proposal.destination())?)?
            .ok_or(WriteError::Review)?
            .restore()?;
        if route.review() != &proposal.review.route
            || !route.validator.is_valid(&proposal.review.arguments)
        {
            return Err(WriteError::Review);
        }
        Ok(route)
    }

    fn claim(&self, proposal: &WriteProposal, status: WriteStatus) -> Result<WriteReceipt> {
        let receipt = WriteReceipt {
            request_id: proposal.request_id().clone(),
            digest: proposal.digest().clone(),
            status,
        };
        self.store(&receipt_name(&receipt.request_id), &receipt, false)?;
        Ok(receipt)
    }

    pub fn reject(
        &self,
        proposal: &WriteProposal,
        expected: &ContentDigest,
    ) -> Result<WriteReceipt> {
        self.checked(proposal, expected)?;
        self.claim(proposal, WriteStatus::Rejected)
    }

    /// The operator confirmed the exact digest from the held review. Re-list
    /// on the same private Core connection used for dispatch. Stored sign-in
    /// only. No fallback from an unavailable account to public access.
    /// Check the host's deployment and current revision after inspection and
    /// again after Core admission immediately before the transport handoff.
    pub async fn execute_checked(
        &self,
        proposal: &WriteProposal,
        expected: &ContentDigest,
        resolver: Option<Arc<dyn McpAuthResolver>>,
        authority: &dyn WriteAuthority,
        current: impl Fn() -> bool,
    ) -> Result<WriteReceipt> {
        let route = self.checked(proposal, expected)?;
        let mut router = super::transport::open(proposal, resolver)?;
        let result = async {
            if !matches!(
                timeout(Duration::from_secs(25), router.connect()).await,
                Ok(Ok(()))
            ) {
                return Err(WriteError::Inspection);
            }
            if !route.matches(router.tools()) {
                return Err(WriteError::Definition);
            }
            let mut receipt = self.claim(proposal, WriteStatus::Uncertain)?;
            // The exclusive durable claim owns the only attempt. Cancellation
            // or a failed settlement leaves it consumed, including on restart.
            receipt.status =
                if !current() || authority.consume(proposal).await.is_err() || !current() {
                    WriteStatus::Refused
                } else if matches!(
                    timeout(Duration::from_secs(30), router.call_acknowledged()).await,
                    Ok(true)
                ) {
                    WriteStatus::Acknowledged
                } else {
                    return Ok(receipt);
                };
            if self
                .store(&receipt_name(&receipt.request_id), &receipt, true)
                .is_err()
            {
                receipt.status = WriteStatus::Uncertain;
            }
            Ok(receipt)
        }
        .await;
        router.close().await;
        result
    }
}
