#[cfg(feature = "jsonl")]
use crate::JsonlStore;
#[cfg(feature = "memory")]
use crate::MemoryStore;
#[cfg(feature = "sqlite")]
use crate::SqliteSessionStore;
use crate::{SessionStore, StoreError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant};
use uuid::Uuid;

/// Persistent backend for a realm.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RealmBackend {
    #[cfg(feature = "jsonl")]
    Jsonl,
    #[cfg(feature = "memory")]
    Memory,
    #[cfg(feature = "sqlite")]
    Sqlite,
}

impl RealmBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            #[cfg(feature = "jsonl")]
            Self::Jsonl => "jsonl",
            #[cfg(feature = "memory")]
            Self::Memory => "memory",
            #[cfg(feature = "sqlite")]
            Self::Sqlite => "sqlite",
        }
    }
}

/// Realm creation origin metadata.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RealmOrigin {
    Generated,
    Workspace,
    Explicit,
    #[default]
    LegacyUnknown,
}

impl RealmOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Generated => "generated",
            Self::Workspace => "workspace",
            Self::Explicit => "explicit",
            Self::LegacyUnknown => "legacy_unknown",
        }
    }
}

/// Realm-scoped manifest pinned at creation time.
///
/// Wave-c C-12 / C-1 follow-up: `realm_id: String` retyped to
/// `realm: RealmId` (matching the C-1 `AuthBindingRef` rename).
/// Serde-renamed to `"realm_id"` on-wire so existing persisted
/// manifests on disk remain readable byte-identical — the retype is
/// purely a domain-side typing improvement; the serialization
/// contract is unchanged.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RealmManifest {
    #[serde(rename = "realm_id")]
    pub realm: meerkat_core::RealmId,
    pub backend: RealmBackend,
    #[serde(default)]
    pub origin: RealmOrigin,
    pub created_at: String,
    /// Manifest format version. 1 (implicit, not serialized) is the
    /// original shape; 2 adds `provider` / `ephemeral_domains`. Readers
    /// refuse formats newer than [`SUPPORTED_MANIFEST_FORMAT`] typed
    /// ([`StoreError::ManifestFromTheFuture`]) instead of silently ignoring
    /// fields they do not understand.
    #[serde(
        default = "default_manifest_format",
        skip_serializing_if = "is_default_manifest_format"
    )]
    pub manifest_format: u32,
    /// External storage-provider discriminator. `None` = the built-in disk
    /// backends. Written together with an `external:<name>` backend string
    /// so pre-v2 binaries reject the realm typed
    /// (`UnsupportedRealmBackend`) rather than opening a renamed-away path
    /// and creating an empty twin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Storage domains this realm explicitly declares ephemeral. A durable
    /// slot resolving to a non-persistent store without its domain listed
    /// here is a startup error (fail-closed durability).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ephemeral_domains: Vec<String>,
    /// Governance posture the operator selected for this realm with
    /// [`govern_realm_in`]. `None` is an ungoverned realm. Only format
    /// [`GOVERNED_MANIFEST_FORMAT`] manifests carry it, so a binary that
    /// predates the field refuses the realm typed instead of opening it
    /// ungoverned. See [`RealmGovernance`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub governance: Option<RealmGovernance>,
}

/// Newest manifest format this binary understands.
pub const SUPPORTED_MANIFEST_FORMAT: u32 = 3;

/// The manifest format that carries a realm's governance posture. Readers
/// from rkat 0.8.4 on refuse newer formats typed
/// ([`StoreError::ManifestFromTheFuture`]), so they refuse a governed realm
/// rather than open it ungoverned. Binaries older than 0.8.4 do not check
/// the format and are outside this guarantee.
pub const GOVERNED_MANIFEST_FORMAT: u32 = 3;

/// A realm's durable governance posture.
///
/// It is selected only by the operator or trusted host through
/// [`govern_realm_in`], persisted in the realm manifest, and read back by
/// every opener. It is never inferred from the presence or absence of a
/// grant-owner store, never set by a run option, and never downgraded by an
/// opener: this crate offers no operation that removes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RealmGovernance {
    /// Every opener must compose the realm under native governance. An
    /// opener that cannot do so refuses; it never falls back to ungoverned
    /// work.
    Governed,
}

/// What a realm's manifest says about its posture, read without creating
/// or repairing anything ([`read_realm_posture_in`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealmPosture {
    /// No manifest exists yet: the realm has not been materialized, so no
    /// posture has been selected for it.
    NotMaterialized,
    /// The manifest selects no governance.
    Ungoverned,
    /// The manifest selects [`RealmGovernance::Governed`].
    Governed,
}

fn default_manifest_format() -> u32 {
    1
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde skip_serializing_if signature
fn is_default_manifest_format(format: &u32) -> bool {
    *format == 1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedRealmManifest {
    pub realm_id: String,
    pub backend: String,
    #[serde(default)]
    pub origin: RealmOrigin,
    pub created_at: String,
    #[serde(default = "default_manifest_format")]
    pub manifest_format: u32,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub ephemeral_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub governance: Option<RealmGovernance>,
}

#[derive(Debug, Clone)]
pub struct RealmPaths {
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    pub config_path: PathBuf,
    pub sessions_sqlite_path: PathBuf,
    pub sessions_jsonl_dir: PathBuf,
    pub runtime_sqlite_path: PathBuf,
    pub jobs_sqlite_path: PathBuf,
}

/// Directory, under the realm root, of the per-session hosting lock files.
pub const SESSION_HOSTING_LOCK_DIR: &str = "hosting";
/// Directory, under the realm root, of the delivery coordination files (the
/// cold-delivery owner lock).
pub const DELIVERY_COORDINATION_DIR: &str = "delivery";

impl RealmPaths {
    /// Directory of the per-session hosting lock files: one OS-locked file
    /// per session runtime, held by the process that hosts the session.
    ///
    /// These are derived runtime files, not durable state. They are never
    /// unlinked while the realm is online: removing a lock file another
    /// process holds and re-creating it would admit two holders.
    pub fn session_hosting_lock_dir(&self) -> PathBuf {
        self.root.join(SESSION_HOSTING_LOCK_DIR)
    }

    /// Directory of the delivery coordination files.
    pub fn delivery_coordination_dir(&self) -> PathBuf {
        self.root.join(DELIVERY_COORDINATION_DIR)
    }

    /// The OS-locked file whose holder is this realm's single cold-delivery
    /// owner: the one process that applies deliveries for sessions no
    /// process hosts.
    pub fn cold_delivery_lock_path(&self) -> PathBuf {
        self.delivery_coordination_dir().join("cold-delivery.lock")
    }
}

pub const REALM_LEASE_HEARTBEAT_SECS: u64 = 5;
pub const REALM_LEASE_STALE_TTL_SECS: u64 = 30;
pub(crate) const MANIFEST_LOCK_STALE_AFTER: Duration = Duration::from_secs(30);
const MANIFEST_LOCK_RETRY_DELAY: Duration = Duration::from_millis(20);
const MANIFEST_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// One active lease heartbeat record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RealmLeaseRecord {
    pub realm_id: String,
    pub instance_id: String,
    pub surface: String,
    pub pid: u32,
    pub started_at: u64,
    pub heartbeat_at: u64,
}

#[derive(Debug, Clone, Default)]
pub struct RealmLeaseStatus {
    pub active: Vec<RealmLeaseRecord>,
    pub stale: Vec<RealmLeaseRecord>,
    /// Corrupt-but-present lease files that failed to parse. Their liveness
    /// cannot be ruled out, so they are recorded here and NEVER auto-deleted.
    pub unparseable: Vec<PathBuf>,
}

impl RealmLeaseStatus {
    /// True when any lease is live OR cannot be ruled out as live.
    ///
    /// A corrupt lease is an unknown-state datum (e.g. a still-live instance's
    /// heartbeat caught mid-write), not proof of absence, so its presence must
    /// block destructive prune just like a live lease does.
    pub fn blocks_destructive_prune(&self) -> bool {
        !self.active.is_empty() || !self.unparseable.is_empty()
    }
}

pub struct RealmLeaseGuard {
    instance_id: String,
    lease_path: PathBuf,
    stop_tx: Option<oneshot::Sender<()>>,
    join: Option<JoinHandle<()>>,
    end: Arc<LeaseEnd>,
    /// How long this guard's end waits for a publish step that is running:
    /// [`LEASE_END_PUBLISH_WAIT`]. A field so that a row which holds a
    /// publish step open can take the bound out of its way.
    end_wait: Duration,
}

/// How long a lease guard's end waits for a publish step of its heartbeat
/// that is running, see [`LeaseEnd::end`].
const LEASE_END_PUBLISH_WAIT: Duration = Duration::from_secs(2);

/// The order between a lease guard's end and the publish steps of its
/// heartbeat. The guard and its heartbeat task share one.
///
/// A guard that ends removes its lease record. A publish step (the rename
/// of a full record onto it, or the mark that empties it) that landed after
/// that removal would leave a record nothing removes again: the runtime of
/// a server at an ordinary end is dropped right after the guard and never
/// polls the heartbeat task again, while a blocking step that has started
/// still runs to its end. So a publish step runs only between
/// [`LeaseEnd::publish`], which refuses once the guard has ended, and the
/// drop of what that returns. If a running publisher outlives the wait,
/// it must check for an ended guard inside the same critical section as
/// the rename or mark and clean up the record it owns.
#[derive(Default)]
struct LeaseEnd {
    // Keep the actual file open. Reusing a name or even identical record
    // bytes cannot transfer ownership to a superseded writer.
    holder: std::sync::Mutex<Option<same_file::Handle>>,
    state: std::sync::Mutex<LeaseEndState>,
    /// Signalled when a publish step finishes.
    published: std::sync::Condvar,
}

#[derive(Default)]
struct LeaseEndState {
    /// The guard has ended: no publish step starts any more.
    ended: bool,
    /// A publish step is running. A lease has one heartbeat task, so at
    /// most one is.
    publishing: bool,
}

/// A publish step that is running. It finishes when this is dropped.
struct LeasePublish<'a>(&'a LeaseEnd);

impl LeaseEnd {
    fn holding(file: same_file::Handle) -> Self {
        Self {
            holder: std::sync::Mutex::new(Some(file)),
            ..Self::default()
        }
    }

    // Requires the directory mutation lock. A heartbeat that renamed a
    // temporary file also moves the witness before releasing that lock.
    fn owns(&self, path: &Path) -> bool {
        let Ok(current) = same_file::Handle::from_path(path) else {
            return false;
        };
        self.holder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            == Some(&current)
    }

    fn remove_owned(&self, path: &Path) -> std::io::Result<()> {
        let ours = self.owns(path);
        // Do not keep a deleted Windows pathname pending in a delayed task.
        self.holder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if ours {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    fn state(&self) -> std::sync::MutexGuard<'_, LeaseEndState> {
        // Two flags, each written in one statement: whatever a thread that
        // panicked left is a state to go on from.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Start a publish step, unless the guard has ended.
    fn publish(&self) -> Option<LeasePublish<'_>> {
        let mut state = self.state();
        if state.ended {
            return None;
        }
        state.publishing = true;
        Some(LeasePublish(self))
    }

    /// End: no publish step starts after this, and one that is running is
    /// waited for, for `wait` at most. Returns whether none is running any
    /// more; after `true` nothing publishes the record again.
    ///
    /// The wait has a bound because a guard ends in its destructor. What it
    /// waits for is one rename (and, when that fails, one unlink and one
    /// open that truncates) in the lease directory, the kind of call the
    /// guard's own removal makes there. `false` means that step was still
    /// running at the bound. The publisher also checks for an ended
    /// guard before releasing the mutation lock.
    fn end(&self, wait: Duration) -> bool {
        let mut state = self.state();
        state.ended = true;
        let (state, _) = self
            .published
            .wait_timeout_while(state, wait, |state| state.publishing)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !state.publishing
    }
}

impl Drop for LeasePublish<'_> {
    fn drop(&mut self) {
        self.0.state().publishing = false;
        self.0.published.notify_all();
    }
}

/// Serialize ownership checks and mutations across cooperating processes.
/// Never lock the removable record itself. A replacement has another inode.
/// No async suspension is permitted inside the critical section.
fn realm_mutation_lock(directory: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        std::fs::File::open(directory)
    }
    #[cfg(not(unix))]
    {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(".realm-mutations"))
    }
}

fn with_realm_mutation<T>(
    directory: &Path,
    op: impl FnOnce() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let _guard = acquire_realm_mutation(directory)?;
    op()
}

// Contention alone must never strand a destructor or bypass the outer
// acquisition deadline. A failed attempt leaves the record in place.
fn acquire_realm_mutation(directory: &Path) -> std::io::Result<std::fs::File> {
    let lock = realm_mutation_lock(directory)?;
    let until = std::time::Instant::now() + Duration::from_millis(200);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

struct ManifestLockGuard {
    _marker: OwnedMarker,
}

/// The bytes include a fresh generation even for two acquisitions by the
/// same process in one second. Keep no open handle that could delay a
/// stale takeover on Windows.
struct OwnedMarker {
    path: PathBuf,
    payload: Vec<u8>,
}

impl OwnedMarker {
    async fn create(path: &Path, payload: Vec<u8>) -> std::io::Result<Self> {
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || {
            use std::io::Write;

            // No stale taker can replace the new file before failed-write
            // cleanup. Cancellation drops the returned guard even if the
            // caller stopped polling during the write.
            with_realm_mutation(path.parent().unwrap_or(Path::new(".")), || {
                let mut file = std::fs::File::create_new(&path)?;
                let result = file.write_all(&payload).and_then(|()| file.sync_all());
                drop(file);
                if result.is_err() {
                    let _ = std::fs::remove_file(&path);
                }
                result
            })?;
            Ok(Self { path, payload })
        })
        .await
        .map_err(std::io::Error::other)?
    }

    /// Check the *current* file and remove it in the same critical section.
    /// This also handles old markers that carry no generation.
    async fn remove_stale(
        path: &Path,
        windows: bool,
        stale: fn(&Path) -> std::io::Result<bool>,
    ) -> Result<bool, StoreError> {
        let path = path.to_owned();
        let result = tokio::task::spawn_blocking(move || {
            with_realm_mutation(path.parent().unwrap_or(Path::new(".")), || {
                if !stale(&path)? {
                    return Ok(false);
                }
                std::fs::remove_file(&path)?;
                Ok(true)
            })
        })
        .await?;
        match result {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) if classify_lock_file_error(err.kind(), windows) == LockFileError::Held => {
                Ok(false)
            }
            result => result.map_err(StoreError::Io),
        }
    }
}

impl Drop for OwnedMarker {
    fn drop(&mut self) {
        // Release synchronously even when the caller immediately ends its
        // runtime. Never unlink a successor after a stale takeover.
        let directory = self.path.parent().unwrap_or(Path::new("."));
        let _ = with_realm_mutation(directory, || {
            use std::io::Read;
            let mut observed = Vec::new();
            std::fs::File::open(&self.path)?
                .take(self.payload.len() as u64 + 1)
                .read_to_end(&mut observed)?;
            if observed == self.payload {
                std::fs::remove_file(&self.path)?;
            }
            Ok(())
        });
    }
}

fn stale_marker_mtime(path: &Path) -> std::io::Result<bool> {
    let modified = std::fs::metadata(path)?.modified()?;
    let age = SystemTime::now()
        .duration_since(modified)
        .unwrap_or_default();
    Ok(age > MANIFEST_LOCK_STALE_AFTER)
}

/// What an error on a lock file's own name means to a caller that wants the
/// lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockFileError {
    /// Somebody else has the lock: wait and try again, inside the caller's
    /// deadline.
    Held,
    /// The lock cannot be taken: the error is returned.
    Fatal,
}

/// Classify an error from creating or probing a lock file. `windows` is the
/// platform the answer is for (`cfg!(windows)` in the product).
///
/// A holder gives a lock back by removing its file. On Windows the file
/// keeps its name until the removal completes, and a create or an open of
/// the name is refused with "Access is denied" in that moment: the lock is
/// still held. A lock file that really cannot be created gives the same
/// answer there, so the caller's deadline is what ends that wait. On every
/// other platform a refused permission is a real one.
fn classify_lock_file_error(kind: std::io::ErrorKind, windows: bool) -> LockFileError {
    match kind {
        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::WouldBlock => LockFileError::Held,
        std::io::ErrorKind::PermissionDenied if windows => LockFileError::Held,
        _ => LockFileError::Fatal,
    }
}

impl ManifestLockGuard {
    async fn create(path: &Path) -> std::io::Result<Self> {
        let payload = format!("realm-manifest-lock {}", Uuid::now_v7()).into_bytes();
        let marker = OwnedMarker::create(path, payload).await?;
        Ok(Self { _marker: marker })
    }

    async fn acquire(path: &Path, realm_id: &str) -> Result<Self, StoreError> {
        Self::acquire_with(path, realm_id, cfg!(windows), || Self::create(path)).await
    }

    /// [`Self::acquire`] with the step that creates the lock file, and the
    /// platform its errors are read for, passed in.
    async fn acquire_with<F, Fut>(
        path: &Path,
        realm_id: &str,
        windows: bool,
        mut create: F,
    ) -> Result<Self, StoreError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = std::io::Result<Self>>,
    {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(StoreError::Io)?;
        }

        let deadline = Instant::now() + MANIFEST_LOCK_TIMEOUT;
        loop {
            if Instant::now() >= deadline {
                return Err(StoreError::RealmManifestLockTimeout {
                    realm_id: realm_id.to_string(),
                });
            }

            match create().await {
                Ok(guard) => return Ok(guard),
                Err(err) => match classify_lock_file_error(err.kind(), windows) {
                    LockFileError::Held => {
                        OwnedMarker::remove_stale(path, windows, stale_marker_mtime).await?;
                        tokio::time::sleep(MANIFEST_LOCK_RETRY_DELAY).await;
                    }
                    LockFileError::Fatal => return Err(StoreError::Io(err)),
                },
            }
        }
    }
}

impl RealmLeaseGuard {
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn lease_path(&self) -> &Path {
        &self.lease_path
    }

    pub async fn shutdown(mut self) {
        if let Some(stop) = self.stop_tx.take() {
            let _ = stop.send(());
        }
        // The task's handle stays in the guard while this waits for it: a
        // caller that stops waiting drops the guard with the handle still
        // in it, and the guard's drop then ends the lease.
        if let Some(join) = self.join.as_mut() {
            let _ = join.await;
        }
        self.join = None;
    }

    /// End the lease on disk, synchronously: stop its heartbeat from
    /// publishing (see [`LeaseEnd`]) and remove its record.
    fn end_record(&self) {
        let finished = self.end.end(self.end_wait);
        let path = &self.lease_path;
        let result = lease_record_directory(path).and_then(|directory| {
            if finished {
                with_realm_mutation(directory, || self.end.remove_owned(path))
            } else {
                // A blocked publisher may itself hold the directory lock.
                // Never wait for that same operation again after the deadline.
                // It also tests ended before leaving its critical section.
                realm_mutation_lock(directory).and_then(|lock| match lock.try_lock() {
                    Ok(()) => self.end.remove_owned(path),
                    Err(std::fs::TryLockError::WouldBlock) => Ok(()),
                    Err(std::fs::TryLockError::Error(e)) => Err(e),
                })
            }
        });
        if let Err(error) = result {
            tracing::warn!(lease = %path.display(), %error, "could not release realm lease");
        }
    }
}

impl Drop for RealmLeaseGuard {
    fn drop(&mut self) {
        if let Some(stop) = self.stop_tx.take() {
            let _ = stop.send(());
        }
        if let Some(join) = self.join.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                // The heartbeat task removes the record as its last step,
                // but only if the runtime polls it again: a runtime dropped
                // right after this guard (a server at an ordinary end)
                // never does, and the record would read as a live lease
                // until it went stale. So the record is removed here too,
                // synchronously; the task's own removal then finds nothing.
                self.end_record();
                std::mem::drop(handle.spawn(async move {
                    let _ = join.await;
                }));
            } else {
                join.abort();
                self.end_record();
            }
        }
    }
}

/// Write `payload` to `file`, which this caller just created at `path`, and
/// sync it. On a failure the file is removed again, so a failed write leaves
/// neither an empty file under a name that means something (a lock, a
/// marker) nor a temporary file.
///
/// tokio's `File` hands a write to the blocking pool and returns before it
/// ran, and `sync_all` waits for that write but keeps its error for the next
/// write or flush instead of returning it. The flush is what reports a write
/// refused by a file size limit, a quota, a full filesystem or an I/O error:
/// without it the sync of the empty file succeeds, and a caller that renames
/// the file replaces its target with an empty one.
async fn write_created_file(
    mut file: tokio::fs::File,
    path: &Path,
    payload: &[u8],
) -> Result<(), std::io::Error> {
    let written = async {
        file.write_all(payload).await?;
        file.flush().await?;
        file.sync_all().await
    }
    .await;
    drop(file);
    if written.is_err() {
        let _ = tokio::fs::remove_file(path).await;
    }
    written
}

fn default_realms_root() -> PathBuf {
    meerkat_core::default_state_root()
}

/// Sanitize a realm id into its on-disk directory name.
/// (Canonical copy lives in `meerkat_core::runtime_bootstrap`; re-exported
/// here for compatibility.)
pub use meerkat_core::sanitize_realm_id;

/// Location of a realm's durable grant-owner store, relative to the realm
/// root. The realm's grant owner is restored from it when the trusted host
/// selects governance; its presence never selects a posture. It is never
/// re-issued from configuration at boot, and its absence or a failed restore
/// never selects an ungoverned fallback.
pub const GRANT_OWNER_STORE_RELATIVE_PATH: &str = "authorization/grant-owner.jsonl";

/// The durable grant-owner store of the realm rooted at `realm_root`.
pub fn grant_owner_store_path(realm_root: &Path) -> PathBuf {
    realm_root.join(GRANT_OWNER_STORE_RELATIVE_PATH)
}

pub fn realm_paths_in(realms_root: &Path, realm_id: &str) -> RealmPaths {
    let safe = sanitize_realm_id(realm_id);
    let root = realms_root.join(safe);
    RealmPaths {
        manifest_path: root.join("realm_manifest.json"),
        config_path: root.join("config.toml"),
        sessions_sqlite_path: root.join("sessions.sqlite3"),
        sessions_jsonl_dir: root.join("sessions_jsonl"),
        runtime_sqlite_path: root.join("runtime.sqlite3"),
        jobs_sqlite_path: root.join("jobs.sqlite3"),
        root,
    }
}

#[deprecated(
    since = "0.8.4",
    note = "ambient state-root resolution is deprecated; use the `_in` variant with an explicit root (see meerkat_core::StorageLayout)"
)]
pub fn realm_paths(realm_id: &str) -> RealmPaths {
    realm_paths_in(&default_realms_root(), realm_id)
}

pub fn realm_lease_dir(paths: &RealmPaths) -> PathBuf {
    paths.root.join("leases")
}

fn sanitize_instance_id(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// The temporary file and mutation lock must use the record's own directory.
fn lease_record_directory(path: &Path) -> std::io::Result<&Path> {
    path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "realm lease record has no parent directory",
        )
    })
}

fn with_lease_mutation<T>(
    path: &Path,
    op: impl FnOnce() -> std::io::Result<T>,
) -> std::io::Result<T> {
    with_realm_mutation(lease_record_directory(path)?, op)
}

/// Write `record` to a fresh temporary file beside the lease record at
/// `path` and return that file's path. Nothing is published: the record at
/// `path` changes only when the temporary file is renamed onto it.
fn write_lease_temporary(path: &Path, record: &RealmLeaseRecord) -> Result<PathBuf, StoreError> {
    use std::io::Write;
    let payload = serde_json::to_vec_pretty(record).map_err(StoreError::Serialization)?;
    let parent = lease_record_directory(path)?;
    let tmp = parent.join(format!(".lease.tmp.{}", Uuid::now_v7()));
    let mut file = std::fs::File::create_new(&tmp).map_err(StoreError::Io)?;
    if let Err(error) = file.write_all(&payload).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(StoreError::Io(error));
    }
    Ok(tmp)
}

/// The record itself is the liveness witness. A stalled heartbeat does
/// not authorize a sweep while its holder still has the file open and
/// locked. Crashed processes release this lock automatically.
fn live_lease_handle(path: &Path) -> std::io::Result<same_file::Handle> {
    let file = std::fs::File::open(path)?;
    file.try_lock_shared().map_err(std::io::Error::from)?;
    same_file::Handle::from_file(file)
}

struct PreparedLease(PathBuf);

impl Drop for PreparedLease {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn write_lease_record(
    path: &Path,
    record: &RealmLeaseRecord,
) -> Result<same_file::Handle, StoreError> {
    tokio::fs::create_dir_all(lease_record_directory(path)?)
        .await
        .map_err(StoreError::Io)?;
    let target = path.to_owned();
    let initial = record.clone();
    // No await between publishing and handing the witness to the caller.
    // If preparation is cancelled, its result owns the temporary file.
    let (tmp, holder, _guard) = tokio::task::spawn_blocking(move || {
        let tmp = PreparedLease(write_lease_temporary(&target, &initial)?);
        let holder = live_lease_handle(&tmp.0)?;
        let lock = acquire_realm_mutation(lease_record_directory(&target)?)?;
        Ok::<_, StoreError>((tmp, holder, lock))
    })
    .await??;
    std::fs::rename(&tmp.0, path).map_err(StoreError::Io)?;
    Ok(holder)
}

/// One heartbeat of a lease holder: replace the record at `path` with one
/// that carries the current time.
///
/// A heartbeat that cannot replace the record (a full disk refuses the
/// write, or the temporary file cannot be created or renamed) leaves the
/// last good record in place, and that record goes stale after
/// [`REALM_LEASE_STALE_TTL_SECS`] although its holder is alive: `rkat realm
/// delete` and `rkat realm prune`, the commands an operator reaches for on a
/// full disk, would then remove the realm under the holder. So the holder
/// marks its own record instead, see [`mark_lease_record_not_current`].
///
/// The heartbeat has two parts: the write of a temporary file, which
/// changes nothing a reader sees, and the publish step
/// ([`publish_lease_heartbeat`]), which is the only part that changes the
/// record and asks `end` first whether the lease's guard has ended. The
/// publish step runs as one blocking step. `at` runs on that step's thread
/// at each [`LeaseHeartbeatPoint`]: the product passes a step that does
/// nothing, and the rows on a guard's end pass one that holds the heartbeat
/// at one of the points.
async fn heartbeat_lease_record(
    path: &Path,
    record: &mut RealmLeaseRecord,
    end: &Arc<LeaseEnd>,
    at: impl Fn(LeaseHeartbeatPoint) + Send + 'static,
) {
    record.heartbeat_at = now_unix_secs();
    let record = record.clone();
    let path = path.to_path_buf();
    let end = Arc::clone(end);
    let _ = tokio::task::spawn_blocking(move || {
        // Preparation and publication belong to the same blocking job.
        // Cancelling the async waiter cannot strand a prepared file.
        let temporary = write_lease_temporary(&path, &record).ok();
        at(LeaseHeartbeatPoint::BeforePublish);
        publish_lease_heartbeat(temporary.as_deref(), &path, &end, || {
            at(LeaseHeartbeatPoint::Publishing);
        });
    })
    .await;
}

/// A point of a heartbeat at which it runs the step passed to it, see
/// [`heartbeat_lease_record`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeaseHeartbeatPoint {
    /// The temporary file is written, and the publish step has not asked
    /// yet whether the guard has ended.
    BeforePublish,
    /// The publish step has started, so a guard that ends now waits for
    /// it, and has not changed the record yet.
    Publishing,
}

/// The publish step of a heartbeat: rename the temporary file onto the
/// record at `path`, or, when there is none (its write was refused) or the
/// rename fails, mark the record.
///
/// A step that finds the guard ended or the file replaced discards its
/// temporary file. If the guard ends during the mutation, the publisher
/// also cleans up inside the lock before any successor can take over.
///
/// `publishing` runs once the step has started and before it changes the
/// record ([`LeaseHeartbeatPoint::Publishing`]).
fn publish_lease_heartbeat(
    temporary: Option<&Path>,
    path: &Path,
    end: &LeaseEnd,
    publishing: impl FnOnce(),
) {
    let Some(permit) = end.publish() else {
        if let Some(temporary) = temporary {
            let _ = std::fs::remove_file(temporary);
        }
        return;
    };
    let mut consumed = false;
    let result = with_lease_mutation(path, || {
        if !end.state().ended && end.owns(path) {
            // The actual mutation is now admitted. Tests can hold it even
            // beyond the destructor budget to exercise publisher cleanup.
            publishing();
            if let Some(tmp) = temporary
                && let Ok(next) = live_lease_handle(tmp)
                && std::fs::rename(tmp, path).is_ok()
            {
                *end.holder
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(next);
                consumed = true;
            } else {
                mark_lease_record_not_current(path);
            }
        }
        // A timeout during rename or truncate hands cleanup to this
        // publisher. Finish the permit before the final check so a later
        // guard end always takes the normal, serialized cleanup path.
        drop(permit);
        if end.state().ended {
            end.remove_owned(path)?;
        }
        Ok(())
    });
    if let Err(error) = result {
        tracing::warn!(lease = %path.display(), %error, "could not publish realm heartbeat");
    }
    if !consumed && let Some(tmp) = temporary {
        let _ = std::fs::remove_file(tmp);
    }
}

/// The mark of a holder that is alive but could not write its heartbeat:
/// its own lease record, emptied in place.
///
/// An empty record does not parse, and [`inspect_realm_leases_in`] counts
/// an unparseable record as a lease that may be live: it blocks destructive
/// operations ([`RealmLeaseStatus::blocks_destructive_prune`]) and is never
/// cleaned up as stale. Emptying a file needs no free space (it gives some
/// back), so it works exactly when the heartbeat write does not. The next
/// heartbeat that succeeds renames a full record over it; shutdown removes
/// it with the record's name, as it removes the record.
///
/// Best effort: when even this fails (an I/O error, a read-only
/// filesystem) the last good record stays and goes stale, as before.
fn mark_lease_record_not_current(path: &Path) {
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path);
}

#[deprecated(
    since = "0.8.4",
    note = "ambient state-root resolution is deprecated; use the `_in` variant with an explicit root (see meerkat_core::StorageLayout)"
)]
pub async fn start_realm_lease(
    realm_id: &str,
    instance_id: Option<&str>,
    surface: &str,
) -> Result<RealmLeaseGuard, StoreError> {
    start_realm_lease_in(&default_realms_root(), realm_id, instance_id, surface).await
}

pub async fn start_realm_lease_in(
    realms_root: &Path,
    realm_id: &str,
    instance_id: Option<&str>,
    surface: &str,
) -> Result<RealmLeaseGuard, StoreError> {
    let paths = realm_paths_in(realms_root, realm_id);
    let lease_dir = realm_lease_dir(&paths);
    tokio::fs::create_dir_all(&lease_dir)
        .await
        .map_err(StoreError::Io)?;

    let pid = std::process::id();
    let resolved_instance =
        instance_id.map_or_else(|| format!("instance-{}", Uuid::now_v7()), ToOwned::to_owned);
    let lease_name = format!("{}.json", sanitize_instance_id(&resolved_instance));
    let lease_path = lease_dir.join(lease_name);

    let now = now_unix_secs();
    let record = RealmLeaseRecord {
        realm_id: realm_id.to_string(),
        instance_id: resolved_instance.clone(),
        surface: surface.to_string(),
        pid,
        started_at: now,
        heartbeat_at: now,
    };
    let owner = write_lease_record(&lease_path, &record).await?;

    Ok(hold_realm_lease(
        resolved_instance,
        lease_path,
        owner,
        record,
        |_| {},
    ))
}

/// The guard of a lease whose first record is written at `lease_path`:
/// start the heartbeat task that keeps `record` current there.
///
/// `at` is passed to every heartbeat, see [`heartbeat_lease_record`].
fn hold_realm_lease(
    instance_id: String,
    lease_path: PathBuf,
    owner: same_file::Handle,
    mut record: RealmLeaseRecord,
    at: impl Fn(LeaseHeartbeatPoint) + Clone + Send + 'static,
) -> RealmLeaseGuard {
    let (stop_tx, mut stop_rx) = oneshot::channel();
    let heartbeat_path = lease_path.clone();
    let end = Arc::new(LeaseEnd::holding(owner));
    let heartbeat_end = Arc::clone(&end);
    let join = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(REALM_LEASE_HEARTBEAT_SECS));
        loop {
            tokio::select! {
                _ = &mut stop_rx => {
                    break;
                }
                _ = interval.tick() => {
                    heartbeat_lease_record(
                        &heartbeat_path,
                        &mut record,
                        &heartbeat_end,
                        at.clone(),
                    )
                    .await;
                }
            }
        }
        let _ = tokio::task::spawn_blocking(move || {
            with_lease_mutation(&heartbeat_path, || {
                heartbeat_end.remove_owned(&heartbeat_path)
            })
        })
        .await;
    });

    RealmLeaseGuard {
        instance_id,
        lease_path,
        stop_tx: Some(stop_tx),
        join: Some(join),
        end,
        end_wait: LEASE_END_PUBLISH_WAIT,
    }
}

#[deprecated(
    since = "0.8.4",
    note = "ambient state-root resolution is deprecated; use the `_in` variant with an explicit root (see meerkat_core::StorageLayout)"
)]
pub async fn inspect_realm_leases(
    realm_id: &str,
    cleanup_stale: bool,
) -> Result<RealmLeaseStatus, StoreError> {
    inspect_realm_leases_in(&default_realms_root(), realm_id, cleanup_stale).await
}

enum LeaseObservation {
    Active(RealmLeaseRecord),
    Stale(RealmLeaseRecord),
    Unparseable(PathBuf),
}

pub async fn inspect_realm_leases_in(
    realms_root: &Path,
    realm_id: &str,
    cleanup_stale: bool,
) -> Result<RealmLeaseStatus, StoreError> {
    let paths = realm_paths_in(realms_root, realm_id);
    let lease_dir = realm_lease_dir(&paths);
    if !tokio::fs::try_exists(&lease_dir)
        .await
        .map_err(StoreError::Io)?
    {
        return Ok(RealmLeaseStatus::default());
    }

    let mut status = RealmLeaseStatus::default();
    let mut entries = tokio::fs::read_dir(&lease_dir)
        .await
        .map_err(StoreError::Io)?;
    let now = now_unix_secs();
    while let Some(entry) = entries.next_entry().await.map_err(StoreError::Io)? {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let dir = lease_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            with_realm_mutation(&dir, || {
                let bytes = std::fs::read(&path)?;
                let Ok(record) = serde_json::from_slice::<RealmLeaseRecord>(&bytes) else {
                    // An empty record can be a live failed writer.
                    return Ok(LeaseObservation::Unparseable(path));
                };
                if now.saturating_sub(record.heartbeat_at) <= REALM_LEASE_STALE_TTL_SECS {
                    return Ok(LeaseObservation::Active(record));
                }
                // Check and reap under the same lock as creation, renewal
                // and cleanup. A live, delayed writer takes precedence over age.
                let file = std::fs::File::open(&path)?;
                match file.try_lock() {
                    Ok(()) => {
                        drop(file);
                        if cleanup_stale {
                            std::fs::remove_file(&path)?;
                        }
                        Ok(LeaseObservation::Stale(record))
                    }
                    Err(std::fs::TryLockError::WouldBlock) => Ok(LeaseObservation::Active(record)),
                    Err(std::fs::TryLockError::Error(error)) => Err(error),
                }
            })
        })
        .await?;
        match result {
            Ok(LeaseObservation::Active(r)) => status.active.push(r),
            Ok(LeaseObservation::Stale(r)) => status.stale.push(r),
            Ok(LeaseObservation::Unparseable(p)) => status.unparseable.push(p),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(StoreError::Io(err)),
        }
    }
    Ok(status)
}

#[derive(Debug, Clone)]
pub struct RealmManifestEntry {
    pub manifest: RealmManifest,
    pub root: PathBuf,
}

pub async fn list_realm_manifests_in(
    realms_root: &Path,
) -> Result<Vec<RealmManifestEntry>, StoreError> {
    // Scan on a blocking worker instead of scheduling a stat and a read
    // separately for every small file. Stop at a racing manifest so the
    // normal async retry does not tie up the worker or reorder errors.
    let root = realms_root.to_owned();
    let mut entries = None;
    let mut manifests = Vec::new();
    loop {
        let root = root.clone();
        let retry;
        (entries, manifests, retry) = tokio::task::spawn_blocking(move || {
            let mut dir = match entries {
                Some(dir) => dir,
                None if !root.try_exists()? => return Ok((None, manifests, None)),
                None => std::fs::read_dir(root)?,
            };
            for entry in dir.by_ref() {
                let path = entry?.path();
                let manifest_path = path.join("realm_manifest.json");
                if !path.is_dir() || !manifest_path.try_exists()? {
                    continue;
                }
                let result = std::fs::read(&manifest_path)
                    .map_err(StoreError::Io)
                    .and_then(|bytes| parse_manifest_bytes(&bytes));
                let manifest = match result {
                    Ok(manifest) => manifest,
                    Err(StoreError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                        return Ok((Some(dir), manifests, Some(path)));
                    }
                    Err(err) if manifest_parse_error_may_be_transient(&err) => {
                        return Ok((Some(dir), manifests, Some(path)));
                    }
                    Err(err) => return Err(err),
                };
                manifests.push(RealmManifestEntry {
                    manifest,
                    root: path,
                });
            }
            Ok((None, manifests, None))
        })
        .await??;
        let Some(root) = retry else {
            break;
        };
        let manifest = read_existing_manifest(&root.join("realm_manifest.json")).await?;
        manifests.push(RealmManifestEntry { manifest, root });
    }
    manifests.sort_by(|a, b| a.manifest.realm.cmp(&b.manifest.realm));
    Ok(manifests)
}

#[deprecated(
    since = "0.8.4",
    note = "ambient state-root resolution is deprecated; use the `_in` variant with an explicit root (see meerkat_core::StorageLayout)"
)]
pub async fn ensure_realm_manifest(
    realm_id: &str,
    backend_hint: Option<RealmBackend>,
    origin_hint: Option<RealmOrigin>,
) -> Result<RealmManifest, StoreError> {
    ensure_realm_manifest_in(&default_realms_root(), realm_id, backend_hint, origin_hint).await
}

pub async fn ensure_realm_manifest_in(
    realms_root: &Path,
    realm_id: &str,
    backend_hint: Option<RealmBackend>,
    origin_hint: Option<RealmOrigin>,
) -> Result<RealmManifest, StoreError> {
    // Parse the requested realm identity into the typed `RealmId` atom
    // BEFORE deriving any filesystem path. The on-disk path is a lossy
    // sanitization (`.` -> `_`, etc.), so two distinct realm slugs can
    // alias one manifest directory (e.g. raw `a.b` and `a_b` both
    // sanitize to `a_b`). Parsing first lets every existing-manifest
    // branch fail closed on identity inequality instead of silently
    // handing back another realm's manifest.
    let requested_realm = meerkat_core::RealmId::parse(realm_id)
        .map_err(|_| StoreError::InvalidRealmSlug(realm_id.to_string()))?;

    let paths = realm_paths_in(realms_root, realm_id);
    tokio::fs::create_dir_all(&paths.root)
        .await
        .map_err(StoreError::Io)?;

    if tokio::fs::try_exists(&paths.manifest_path)
        .await
        .map_err(StoreError::Io)?
    {
        let existing = read_existing_manifest(&paths.manifest_path).await?;
        validate_realm_identity(&requested_realm, &existing)?;
        validate_backend_hint(&existing, backend_hint)?;
        return Ok(existing);
    }

    let lock_path = paths.root.join(".realm_manifest.lock");
    let _lock = ManifestLockGuard::acquire(&lock_path, realm_id).await?;
    create_or_read_manifest_under_lock(&paths, &requested_realm, backend_hint, origin_hint).await
}

/// Provider-aware manifest ensure: the entry point for
/// [`RealmStorageProvider`](https://docs.rkat.ai)-composed opens.
///
/// `provider = None` is the built-in disk composition (identical to
/// [`ensure_realm_manifest_in`], returned as a Builtin pin — external pins
/// refuse typed). `provider = Some(name)` accepts exactly realms pinned to
/// that provider: an existing manifest pinned elsewhere (builtin backend or
/// a different provider) is a typed
/// [`StoreError::RealmProviderMismatch`]; a fresh realm writes a format-2
/// manifest pinned to the provider (with the `external:<name>` backend
/// string pre-v2 binaries reject typed instead of reopening a relocated
/// realm as an empty twin).
pub async fn ensure_realm_manifest_pin_in(
    realms_root: &Path,
    realm_id: &str,
    provider: Option<&str>,
    backend_hint: Option<RealmBackend>,
    origin_hint: Option<RealmOrigin>,
) -> Result<RealmManifestPin, StoreError> {
    let Some(provider) = provider else {
        return Ok(RealmManifestPin::Builtin(
            ensure_realm_manifest_in(realms_root, realm_id, backend_hint, origin_hint).await?,
        ));
    };

    let requested_realm = meerkat_core::RealmId::parse(realm_id)
        .map_err(|_| StoreError::InvalidRealmSlug(realm_id.to_string()))?;
    let paths = realm_paths_in(realms_root, realm_id);
    tokio::fs::create_dir_all(&paths.root)
        .await
        .map_err(StoreError::Io)?;

    let read_pin = |bytes: &[u8]| parse_manifest_pin_bytes(bytes);
    let existing = match tokio::fs::read(&paths.manifest_path).await {
        Ok(bytes) => Some(read_pin(&bytes)?),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(StoreError::Io(err)),
    };
    if let Some(pin) = existing {
        if *pin.realm() != requested_realm {
            return Err(StoreError::RealmIdentityMismatch {
                requested: requested_realm.as_str().to_string(),
                existing: pin.realm().as_str().to_string(),
            });
        }
        return match pin.provider_name() {
            Some(found) if found == provider => Ok(pin),
            found => Err(StoreError::RealmProviderMismatch {
                realm_id: realm_id.to_string(),
                expected: provider.to_string(),
                found: found.unwrap_or("built-in disk backend").to_string(),
            }),
        };
    }

    let lock_path = paths.root.join(".realm_manifest.lock");
    let _lock = ManifestLockGuard::acquire(&lock_path, realm_id).await?;
    // Re-check under the lock (another creator may have won the race).
    if let Ok(bytes) = tokio::fs::read(&paths.manifest_path).await {
        let pin = read_pin(&bytes)?;
        if *pin.realm() != requested_realm {
            return Err(StoreError::RealmIdentityMismatch {
                requested: requested_realm.as_str().to_string(),
                existing: pin.realm().as_str().to_string(),
            });
        }
        return match pin.provider_name() {
            Some(found) if found == provider => Ok(pin),
            found => Err(StoreError::RealmProviderMismatch {
                realm_id: realm_id.to_string(),
                expected: provider.to_string(),
                found: found.unwrap_or("built-in disk backend").to_string(),
            }),
        };
    }
    let manifest = ExternalRealmManifest {
        realm: requested_realm,
        provider: provider.to_string(),
        // Provider pins need format 2; governance is selected separately.
        manifest_format: 2,
        ephemeral_domains: Vec::new(),
        governance: None,
        created_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .to_string(),
    };
    let persisted = PersistedRealmManifest {
        realm_id: manifest.realm.as_str().to_string(),
        backend: format!("external:{provider}"),
        origin: origin_hint.unwrap_or(RealmOrigin::Explicit),
        created_at: manifest.created_at.clone(),
        manifest_format: manifest.manifest_format,
        provider: Some(provider.to_string()),
        ephemeral_domains: manifest.ephemeral_domains.clone(),
        governance: None,
    };
    write_persisted_manifest_atomically(&paths, &persisted).await?;
    Ok(RealmManifestPin::External(manifest))
}

/// Errors from the cross-candidate first-start reservation
/// ([`ensure_realm_manifest_pin_with_candidates`]).
#[derive(Debug, thiserror::Error)]
pub enum RealmFirstStartError {
    #[error(transparent)]
    Store(#[from] StoreError),
    /// While this open was first-starting the realm under `requested_root`,
    /// a concurrent first-start materialized it under a different candidate
    /// root. Re-resolve: the realm now exists, and dual-root resolution
    /// routes to it where it lies instead of creating a twin.
    #[error(
        "realm '{realm_id}' was concurrently materialized under '{}' while this \
         surface was opening it under '{}'; re-resolve the realm root \
         (resolution now routes to the existing copy)",
        .existing_root.display(), .requested_root.display()
    )]
    MaterializedElsewhere {
        realm_id: String,
        requested_root: PathBuf,
        existing_root: PathBuf,
    },
    /// The first-start reservation stayed contended past the bounded wait
    /// without any candidate producing a manifest (e.g. the reservation
    /// holder is still mid-first-start, or crashed recently enough that its
    /// markers have not aged out yet).
    #[error(
        "realm '{realm_id}' first-start reservation is contended and no manifest \
         appeared under any candidate root within the bounded wait; retry once \
         the concurrent first start completes (crashed markers age out after \
         {} seconds)",
        MANIFEST_LOCK_STALE_AFTER.as_secs()
    )]
    Contention { realm_id: String },
}

/// On-disk payload of a first-start reservation marker. The embedded
/// timestamp drives staleness (mtime is only the fallback for a torn
/// write), so a crashed first start ages out deterministically.
#[derive(Debug, Serialize, Deserialize)]
struct FirstStartMarker {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generation: Option<Uuid>,
    realm_id: String,
    pid: u32,
    created_at_unix: u64,
}

fn first_start_marker_path(candidate_root: &Path, realm_id: &str) -> PathBuf {
    candidate_root.join(format!(
        ".realm-first-start.{}.lock",
        sanitize_realm_id(realm_id)
    ))
}

async fn create_first_start_marker(path: &Path, realm_id: &str) -> std::io::Result<OwnedMarker> {
    let payload = serde_json::to_vec(&FirstStartMarker {
        generation: Some(Uuid::now_v7()),
        realm_id: realm_id.to_string(),
        pid: std::process::id(),
        created_at_unix: now_unix_secs(),
    })
    .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    OwnedMarker::create(path, payload).await
}

/// Age-based takeover uses the payload timestamp first and mtime for a torn write.
fn first_start_marker_is_stale(path: &Path) -> std::io::Result<bool> {
    let bytes = std::fs::read(path)?;
    if let Ok(marker) = serde_json::from_slice::<FirstStartMarker>(&bytes) {
        let age = now_unix_secs().saturating_sub(marker.created_at_unix);
        return Ok(age > MANIFEST_LOCK_STALE_AFTER.as_secs());
    }
    stale_marker_mtime(path)
}

/// Cross-candidate first-start reservation: `create_new` markers in every
/// candidate root serialize the FIRST materialization of a realm across
/// roots, so two surfaces with different default roots cannot each
/// manufacture a manifest for the same realm.
struct FirstStartReservation {
    markers: Vec<OwnedMarker>,
}

impl FirstStartReservation {
    /// Acquire markers in every candidate root (deterministic sorted order,
    /// so exactly one contender leads). `Ok(None)` = live contention.
    async fn try_acquire(
        candidates: &[PathBuf],
        realm_id: &str,
    ) -> Result<Option<Self>, StoreError> {
        Self::try_acquire_with(
            candidates,
            realm_id,
            cfg!(windows),
            |marker_path| async move { create_first_start_marker(&marker_path, realm_id).await },
        )
        .await
    }

    /// [`Self::try_acquire`] with the step that creates a marker, and the
    /// platform its errors are read for, passed in.
    async fn try_acquire_with<F, Fut>(
        candidates: &[PathBuf],
        realm_id: &str,
        windows: bool,
        mut create: F,
    ) -> Result<Option<Self>, StoreError>
    where
        F: FnMut(PathBuf) -> Fut,
        Fut: Future<Output = std::io::Result<OwnedMarker>>,
    {
        let mut acquired = Self {
            markers: Vec::new(),
        };
        for candidate in candidates {
            tokio::fs::create_dir_all(candidate)
                .await
                .map_err(StoreError::Io)?;
            let marker_path = first_start_marker_path(candidate, realm_id);
            // One stale-takeover retry per candidate: markers left by a
            // crashed first start must not brick the realm.
            let mut takeover_attempted = false;
            loop {
                match create(marker_path.clone()).await {
                    Ok(marker) => {
                        acquired.markers.push(marker);
                        break;
                    }
                    Err(err) => match classify_lock_file_error(err.kind(), windows) {
                        LockFileError::Held => {
                            if !takeover_attempted
                                && OwnedMarker::remove_stale(
                                    &marker_path,
                                    windows,
                                    first_start_marker_is_stale,
                                )
                                .await?
                            {
                                takeover_attempted = true;
                                continue;
                            }
                            acquired.release().await;
                            return Ok(None);
                        }
                        LockFileError::Fatal => {
                            acquired.release().await;
                            return Err(StoreError::Io(err));
                        }
                    },
                }
            }
        }
        Ok(Some(acquired))
    }

    async fn release(&mut self) {
        // Explicit release runs off the async worker. On error or
        // cancellation the reservation itself drops its remaining guards.
        let markers = std::mem::take(&mut self.markers);
        let _ = tokio::task::spawn_blocking(move || drop(markers)).await;
    }
}

/// True when `root` holds a manifest pinning exactly `realm`. A manifest
/// for a *different* identity aliasing the same sanitized directory is not
/// this realm (resolution refuses that collision before opening); a
/// present-but-unreadable manifest propagates typed.
async fn manifest_present_for(
    root: &Path,
    realm: &meerkat_core::RealmId,
) -> Result<bool, StoreError> {
    let manifest_path = realm_paths_in(root, realm.as_str()).manifest_path;
    let bytes = match tokio::fs::read(&manifest_path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(StoreError::Io(err)),
    };
    let pin = parse_manifest_pin_bytes(&bytes)?;
    Ok(pin.realm() == realm)
}

/// [`ensure_realm_manifest_pin_in`] guarded by the cross-candidate
/// first-start reservation. `candidate_roots` are every state-root
/// candidate resolution probed
/// ([`meerkat_core::StorageLayout::realm_root_candidates`]); `realms_root`
/// is the chosen root, where materialization lands. With zero or one
/// distinct candidate the reservation is skipped entirely (the single-root
/// path is unchanged).
///
/// First-materialization protocol:
/// 1. reserve: `create_new` a marker in EVERY candidate root (sorted order;
///    stale markers from crashed first starts age out);
/// 2. re-probe every candidate for the realm's manifest under reservation —
///    a realm that appeared under a *different* candidate is a typed
///    [`RealmFirstStartError::MaterializedElsewhere`] refusal, never a twin;
/// 3. materialize under the existing per-root manifest lock, then release
///    the markers.
///
/// On reservation contention the loser bounded-waits re-probing (the
/// winner's manifest will appear) and fails typed
/// ([`RealmFirstStartError::Contention`]) if the reservation stays
/// ambiguous.
pub async fn ensure_realm_manifest_pin_with_candidates(
    realms_root: &Path,
    candidate_roots: &[PathBuf],
    realm_id: &str,
    provider: Option<&str>,
    backend_hint: Option<RealmBackend>,
    origin_hint: Option<RealmOrigin>,
) -> Result<RealmManifestPin, RealmFirstStartError> {
    let mut candidates: Vec<PathBuf> = candidate_roots.to_vec();
    if !candidates.iter().any(|root| root == realms_root) {
        candidates.push(realms_root.to_path_buf());
    }
    candidates.sort();
    candidates.dedup();
    if candidates.len() <= 1 {
        return ensure_realm_manifest_pin_in(
            realms_root,
            realm_id,
            provider,
            backend_hint,
            origin_hint,
        )
        .await
        .map_err(Into::into);
    }
    let requested_realm = meerkat_core::RealmId::parse(realm_id)
        .map_err(|_| StoreError::InvalidRealmSlug(realm_id.to_string()))?;
    let other_roots: Vec<PathBuf> = candidates
        .iter()
        .filter(|root| root.as_path() != realms_root)
        .cloned()
        .collect();

    let materialized_elsewhere =
        |existing_root: PathBuf| RealmFirstStartError::MaterializedElsewhere {
            realm_id: realm_id.to_string(),
            requested_root: realms_root.to_path_buf(),
            existing_root,
        };

    let deadline = Instant::now() + MANIFEST_LOCK_TIMEOUT;
    loop {
        // A manifest under the chosen root: open it (the per-root ensure
        // path validates identity/backend); under another candidate: typed
        // refusal instead of manufacturing a twin.
        if manifest_present_for(realms_root, &requested_realm).await? {
            return ensure_realm_manifest_pin_in(
                realms_root,
                realm_id,
                provider,
                backend_hint,
                origin_hint,
            )
            .await
            .map_err(Into::into);
        }
        for other in &other_roots {
            if manifest_present_for(other, &requested_realm).await? {
                return Err(materialized_elsewhere(other.clone()));
            }
        }
        match FirstStartReservation::try_acquire(&candidates, realm_id).await? {
            Some(mut reservation) => {
                // Re-probe under reservation: a winner may have completed
                // between the probes above and marker acquisition.
                let mut existing_elsewhere = None;
                for other in &other_roots {
                    if manifest_present_for(other, &requested_realm).await? {
                        existing_elsewhere = Some(other.clone());
                        break;
                    }
                }
                if let Some(existing_root) = existing_elsewhere {
                    reservation.release().await;
                    return Err(materialized_elsewhere(existing_root));
                }
                let result = ensure_realm_manifest_pin_in(
                    realms_root,
                    realm_id,
                    provider,
                    backend_hint,
                    origin_hint,
                )
                .await;
                reservation.release().await;
                return result.map_err(Into::into);
            }
            None => {
                if Instant::now() >= deadline {
                    return Err(RealmFirstStartError::Contention {
                        realm_id: realm_id.to_string(),
                    });
                }
                tokio::time::sleep(MANIFEST_LOCK_RETRY_DELAY).await;
            }
        }
    }
}

fn default_backend() -> Result<RealmBackend, StoreError> {
    #[cfg(feature = "sqlite")]
    {
        Ok(RealmBackend::Sqlite)
    }
    #[cfg(all(not(feature = "sqlite"), feature = "jsonl"))]
    {
        Ok(RealmBackend::Jsonl)
    }
    #[cfg(all(not(feature = "sqlite"), not(feature = "jsonl")))]
    {
        Err(StoreError::Internal(
            "realm support requires at least one persistent backend".to_string(),
        ))
    }
}

/// Reject a path-aliased open where the requested realm identity differs
/// from the identity the existing manifest pins. Two raw slugs that
/// sanitize to the same directory (e.g. `a.b` and `a_b`) must never
/// silently share one manifest; fail closed on inequality before any
/// backend-hint validation.
fn validate_realm_identity(
    requested: &meerkat_core::RealmId,
    manifest: &RealmManifest,
) -> Result<(), StoreError> {
    if *requested != manifest.realm {
        return Err(StoreError::RealmIdentityMismatch {
            requested: requested.as_str().to_string(),
            existing: manifest.realm.as_str().to_string(),
        });
    }
    Ok(())
}

fn validate_backend_hint(
    manifest: &RealmManifest,
    backend_hint: Option<RealmBackend>,
) -> Result<(), StoreError> {
    if let Some(requested) = backend_hint
        && requested != manifest.backend
    {
        return Err(StoreError::RealmBackendMismatch {
            realm_id: manifest.realm.as_str().to_owned(),
            requested: requested.as_str().to_string(),
            existing: manifest.backend.as_str().to_string(),
        });
    }
    Ok(())
}

async fn create_or_read_manifest_under_lock(
    paths: &RealmPaths,
    requested_realm: &meerkat_core::RealmId,
    backend_hint: Option<RealmBackend>,
    origin_hint: Option<RealmOrigin>,
) -> Result<RealmManifest, StoreError> {
    if tokio::fs::try_exists(&paths.manifest_path)
        .await
        .map_err(StoreError::Io)?
    {
        let existing = read_existing_manifest(&paths.manifest_path).await?;
        validate_realm_identity(requested_realm, &existing)?;
        validate_backend_hint(&existing, backend_hint)?;
        return Ok(existing);
    }

    let backend = match backend_hint {
        Some(backend) => backend,
        None => default_backend()?,
    };
    let origin = origin_hint.unwrap_or(RealmOrigin::Explicit);
    // Wave-c C-12: the realm-id argument is already the typed `RealmId`
    // atom, parsed at the `ensure_realm_manifest_in` boundary before any
    // filesystem path was derived. Upstream callers (surface bootstrap,
    // cli, etc.) must have already validated the slug via
    // `meerkat_core::RealmConfig::selection_from_inputs` /
    // `validate_explicit_realm_id`; the store-layer boundary parses
    // defensively — a failure there means an upstream caller bypassed
    // its validator.
    let manifest = RealmManifest {
        realm: requested_realm.clone(),
        backend,
        origin,
        created_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .to_string(),
        manifest_format: default_manifest_format(),
        provider: None,
        ephemeral_domains: Vec::new(),
        governance: None,
    };

    write_manifest_atomically(paths, &manifest).await?;
    Ok(manifest)
}

async fn write_persisted_manifest_atomically(
    paths: &RealmPaths,
    persisted: &PersistedRealmManifest,
) -> Result<(), StoreError> {
    let payload = serde_json::to_vec_pretty(persisted).map_err(StoreError::Serialization)?;
    write_manifest_payload_atomically(paths, payload).await
}

async fn write_manifest_atomically(
    paths: &RealmPaths,
    manifest: &RealmManifest,
) -> Result<(), StoreError> {
    let payload = serde_json::to_vec_pretty(manifest).map_err(StoreError::Serialization)?;
    write_manifest_payload_atomically(paths, payload).await
}

async fn write_manifest_payload_atomically(
    paths: &RealmPaths,
    payload: Vec<u8>,
) -> Result<(), StoreError> {
    let tmp_name = format!(".realm_manifest.tmp.{}", Uuid::now_v7());
    let tmp_path = paths.root.join(tmp_name);

    let tmp = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .await
        .map_err(StoreError::Io)?;
    write_created_file(tmp, &tmp_path, &payload)
        .await
        .map_err(StoreError::Io)?;

    if let Err(err) = tokio::fs::rename(&tmp_path, &paths.manifest_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(StoreError::Io(err));
    }
    sync_dir(&paths.root).await?;
    Ok(())
}

/// Fsync the directory `path` so a completed rename into it survives a crash
/// (unix; directory handles are not fsyncable elsewhere, and Windows refuses
/// to open a directory as a file at all).
async fn sync_dir(path: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || -> Result<(), std::io::Error> {
            let file = std::fs::File::open(path)?;
            file.sync_all()
        })
        .await
        .map_err(StoreError::Join)?
        .map_err(StoreError::Io)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

async fn read_existing_manifest(path: &Path) -> Result<RealmManifest, StoreError> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match tokio::fs::read(path).await {
            Ok(bytes) => match parse_manifest_bytes(&bytes) {
                Ok(manifest) => return Ok(manifest),
                Err(err)
                    if manifest_parse_error_may_be_transient(&err) && Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
                Err(err) => return Err(err),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            Err(err) => return Err(StoreError::Io(err)),
        }
    }
}

fn manifest_parse_error_may_be_transient(err: &StoreError) -> bool {
    matches!(err, StoreError::Serialization(_))
}

/// A parsed realm manifest: either a built-in disk backend or a realm
/// pinned to an external storage provider. The disk composition refuses
/// external pins typed; provider-aware opens
/// ([`ensure_realm_manifest_pin_in`]) accept exactly their own provider.
#[derive(Debug, Clone)]
pub enum RealmManifestPin {
    Builtin(RealmManifest),
    External(ExternalRealmManifest),
}

/// Manifest of a realm pinned to an external storage provider (persisted
/// with the `external:<name>` backend string pre-v2 binaries reject typed).
#[derive(Debug, Clone)]
pub struct ExternalRealmManifest {
    pub realm: meerkat_core::RealmId,
    pub provider: String,
    pub manifest_format: u32,
    pub ephemeral_domains: Vec<String>,
    pub created_at: String,
    /// See [`RealmManifest::governance`].
    pub governance: Option<RealmGovernance>,
}

impl RealmManifestPin {
    pub fn realm(&self) -> &meerkat_core::RealmId {
        match self {
            Self::Builtin(manifest) => &manifest.realm,
            Self::External(manifest) => &manifest.realm,
        }
    }

    pub fn ephemeral_domains(&self) -> &[String] {
        match self {
            Self::Builtin(manifest) => &manifest.ephemeral_domains,
            Self::External(manifest) => &manifest.ephemeral_domains,
        }
    }

    pub fn provider_name(&self) -> Option<&str> {
        match self {
            Self::Builtin(_) => None,
            Self::External(manifest) => Some(&manifest.provider),
        }
    }

    /// The operator-selected governance posture, if any.
    pub fn governance(&self) -> Option<RealmGovernance> {
        match self {
            Self::Builtin(manifest) => manifest.governance,
            Self::External(manifest) => manifest.governance,
        }
    }

    pub fn as_builtin(&self) -> Option<&RealmManifest> {
        match self {
            Self::Builtin(manifest) => Some(manifest),
            Self::External(_) => None,
        }
    }
}

/// Read and validate an existing realm manifest without creating or updating
/// any realm state.
///
/// This is the synchronous, read-only counterpart used by offline maintenance
/// while the caller already holds the realm fence. It preserves provider pins
/// and the future-format refusal instead of reinterpreting them as built-in
/// disk manifests.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_realm_manifest_pin(path: &Path) -> Result<RealmManifestPin, StoreError> {
    let bytes = std::fs::read(path).map_err(StoreError::Io)?;
    parse_manifest_pin_bytes(&bytes)
}

/// Provider-aware manifest parse: external pins are returned, not refused.
fn parse_manifest_pin_bytes(bytes: &[u8]) -> Result<RealmManifestPin, StoreError> {
    let persisted: PersistedRealmManifest =
        serde_json::from_slice(bytes).map_err(StoreError::Serialization)?;
    if persisted.manifest_format > SUPPORTED_MANIFEST_FORMAT {
        // Refuse rather than ignore: an unknown future format may have
        // relocated storage this binary would otherwise recreate empty.
        return Err(StoreError::ManifestFromTheFuture {
            realm_id: persisted.realm_id.clone(),
            found: persisted.manifest_format,
            supported: SUPPORTED_MANIFEST_FORMAT,
        });
    }
    // Governance and its format travel together: a governed manifest of an
    // older format, or a governed-format manifest without a posture, is
    // inconsistent and refused rather than read as either posture.
    match (
        persisted.governance,
        persisted.manifest_format >= GOVERNED_MANIFEST_FORMAT,
    ) {
        (Some(_), true) | (None, false) => {}
        (Some(_), false) => {
            return Err(StoreError::InvalidRealmGovernance {
                realm_id: persisted.realm_id.clone(),
                detail: format!(
                    "governance is recorded in a format {} manifest",
                    persisted.manifest_format
                ),
            });
        }
        (None, true) => {
            return Err(StoreError::InvalidRealmGovernance {
                realm_id: persisted.realm_id.clone(),
                detail: format!(
                    "format {} manifest records no governance",
                    persisted.manifest_format
                ),
            });
        }
    }
    let realm = meerkat_core::RealmId::parse(&persisted.realm_id)
        .map_err(|_| StoreError::InvalidRealmSlug(persisted.realm_id.clone()))?;
    if let Some(provider) = persisted
        .provider
        .clone()
        .or_else(|| externals_backend_provider(&persisted.backend))
    {
        return Ok(RealmManifestPin::External(ExternalRealmManifest {
            realm,
            provider,
            manifest_format: persisted.manifest_format,
            ephemeral_domains: persisted.ephemeral_domains,
            created_at: persisted.created_at,
            governance: persisted.governance,
        }));
    }
    let backend = parse_realm_backend(&persisted.realm_id, &persisted.backend)?;
    Ok(RealmManifestPin::Builtin(RealmManifest {
        realm,
        backend,
        origin: persisted.origin,
        created_at: persisted.created_at,
        manifest_format: persisted.manifest_format,
        provider: None,
        ephemeral_domains: persisted.ephemeral_domains,
        governance: persisted.governance,
    }))
}

/// Read a realm's governance posture from its manifest without creating,
/// repairing or rewriting anything.
///
/// Fail closed: only an absent manifest is [`RealmPosture::NotMaterialized`].
/// An unreadable, corrupt, future-format or inconsistent manifest is an
/// error, never an ungoverned answer. A manifest pinned to an external
/// storage provider still reports its posture.
#[cfg(not(target_arch = "wasm32"))]
pub async fn read_realm_posture_in(
    realms_root: &Path,
    realm_id: &str,
) -> Result<RealmPosture, StoreError> {
    let requested_realm = meerkat_core::RealmId::parse(realm_id)
        .map_err(|_| StoreError::InvalidRealmSlug(realm_id.to_string()))?;
    let paths = realm_paths_in(realms_root, realm_id);
    let bytes = match tokio::fs::read(&paths.manifest_path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RealmPosture::NotMaterialized);
        }
        Err(err) => return Err(StoreError::Io(err)),
    };
    let pin = parse_manifest_pin_bytes(&bytes)?;
    if *pin.realm() != requested_realm {
        return Err(StoreError::RealmIdentityMismatch {
            requested: requested_realm.as_str().to_string(),
            existing: pin.realm().as_str().to_string(),
        });
    }
    Ok(match pin.governance() {
        Some(RealmGovernance::Governed) => RealmPosture::Governed,
        None => RealmPosture::Ungoverned,
    })
}

/// Select governance for an existing realm. This is the explicit operator
/// or trusted-host act; nothing else writes the posture.
///
/// Under the realm's manifest lock it rereads the manifest, keeps every other
/// field (backend, provider pin, origin, creation time, ephemeral domains),
/// records [`RealmGovernance::Governed`] at [`GOVERNED_MANIFEST_FORMAT`],
/// and replaces the file atomically (synced file, rename, synced directory).
/// Selecting it again is a no-op. A realm that has not been materialized is
/// refused ([`StoreError::RealmNotMaterialized`]); an unreadable manifest is
/// refused unchanged.
///
/// This writes only the manifest. Idle custody, the realm lease and grant
/// owner provisioning are the caller's; whichever order it chooses, the
/// posture is never inferred from the grant-owner store, so a crash between
/// the steps leaves either a governed realm without an owner (which refuses
/// work) or an ungoverned realm with an unused store.
#[cfg(not(target_arch = "wasm32"))]
pub async fn govern_realm_in(
    realms_root: &Path,
    realm_id: &str,
) -> Result<RealmManifestPin, StoreError> {
    let requested_realm = meerkat_core::RealmId::parse(realm_id)
        .map_err(|_| StoreError::InvalidRealmSlug(realm_id.to_string()))?;
    let paths = realm_paths_in(realms_root, realm_id);
    if !tokio::fs::try_exists(&paths.manifest_path)
        .await
        .map_err(StoreError::Io)?
    {
        return Err(StoreError::RealmNotMaterialized {
            realm_id: realm_id.to_string(),
        });
    }
    let lock_path = paths.root.join(".realm_manifest.lock");
    let _lock = ManifestLockGuard::acquire(&lock_path, realm_id).await?;
    let bytes = match tokio::fs::read(&paths.manifest_path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(StoreError::RealmNotMaterialized {
                realm_id: realm_id.to_string(),
            });
        }
        Err(err) => return Err(StoreError::Io(err)),
    };
    // Validate fully (format ceiling, identity, governance consistency)
    // before rewriting the raw record.
    let pin = parse_manifest_pin_bytes(&bytes)?;
    if *pin.realm() != requested_realm {
        return Err(StoreError::RealmIdentityMismatch {
            requested: requested_realm.as_str().to_string(),
            existing: pin.realm().as_str().to_string(),
        });
    }
    if pin.governance() == Some(RealmGovernance::Governed) {
        return Ok(pin);
    }
    let mut persisted: PersistedRealmManifest =
        serde_json::from_slice(&bytes).map_err(StoreError::Serialization)?;
    persisted.governance = Some(RealmGovernance::Governed);
    persisted.manifest_format = persisted.manifest_format.max(GOVERNED_MANIFEST_FORMAT);
    let payload = serde_json::to_vec_pretty(&persisted).map_err(StoreError::Serialization)?;
    let governed = parse_manifest_pin_bytes(&payload)?;
    write_manifest_payload_atomically(&paths, payload).await?;
    Ok(governed)
}

fn parse_manifest_bytes(bytes: &[u8]) -> Result<RealmManifest, StoreError> {
    match parse_manifest_pin_bytes(bytes)? {
        RealmManifestPin::Builtin(manifest) => Ok(manifest),
        // Realm pinned to an external provider: the built-in disk
        // composition must not open (or re-materialize) it.
        RealmManifestPin::External(manifest) => Err(StoreError::ExternalProviderRealm {
            realm_id: manifest.realm.as_str().to_string(),
            provider: manifest.provider,
        }),
    }
}

/// `external:<name>` backend strings mark provider-pinned realms; pre-v2
/// binaries reject them via `UnsupportedRealmBackend`.
fn externals_backend_provider(backend: &str) -> Option<String> {
    backend
        .strip_prefix("external:")
        .map(|name| name.to_string())
}

fn parse_realm_backend(realm_id: &str, backend: &str) -> Result<RealmBackend, StoreError> {
    match backend {
        #[cfg(feature = "jsonl")]
        "jsonl" => Ok(RealmBackend::Jsonl),
        #[cfg(feature = "memory")]
        "memory" => Ok(RealmBackend::Memory),
        #[cfg(feature = "sqlite")]
        "sqlite" => Ok(RealmBackend::Sqlite),
        _ => Err(StoreError::UnsupportedRealmBackend {
            realm_id: realm_id.to_string(),
            backend: backend.to_string(),
        }),
    }
}

#[deprecated(
    since = "0.8.4",
    note = "ambient state-root resolution is deprecated; use the `_in` variant with an explicit root (see meerkat_core::StorageLayout)"
)]
pub async fn open_realm_session_store(
    realm_id: &str,
    backend_hint: Option<RealmBackend>,
    origin_hint: Option<RealmOrigin>,
) -> Result<(RealmManifest, Arc<dyn SessionStore>), StoreError> {
    open_realm_session_store_in(&default_realms_root(), realm_id, backend_hint, origin_hint).await
}

pub async fn open_realm_session_store_in(
    realms_root: &Path,
    realm_id: &str,
    backend_hint: Option<RealmBackend>,
    origin_hint: Option<RealmOrigin>,
) -> Result<(RealmManifest, Arc<dyn SessionStore>), StoreError> {
    #[cfg(not(any(feature = "jsonl", feature = "memory", feature = "sqlite")))]
    {
        let _ = (realms_root, realm_id, backend_hint, origin_hint);
        Err(StoreError::Internal(
            "realm support requires at least one backend".to_string(),
        ))
    }

    #[cfg(any(feature = "jsonl", feature = "memory", feature = "sqlite"))]
    {
        let manifest =
            ensure_realm_manifest_in(realms_root, realm_id, backend_hint, origin_hint).await?;
        // Only the jsonl/sqlite backends consume realm paths; the memory backend
        // is path-free, so binding `paths` under a memory-only build would be dead.
        #[cfg(any(feature = "jsonl", feature = "sqlite"))]
        let paths = realm_paths_in(realms_root, realm_id);

        #[cfg(feature = "jsonl")]
        if manifest.backend == RealmBackend::Jsonl {
            return Ok((
                manifest,
                Arc::new(JsonlStore::new(paths.sessions_jsonl_dir)),
            ));
        }

        #[cfg(feature = "sqlite")]
        if manifest.backend == RealmBackend::Sqlite {
            let sqlite_store = SqliteSessionStore::open(paths.sessions_sqlite_path)?;
            return Ok((manifest, Arc::new(sqlite_store)));
        }

        #[cfg(feature = "memory")]
        if manifest.backend == RealmBackend::Memory {
            return Ok((manifest, Arc::new(MemoryStore::new())));
        }

        Err(StoreError::Internal(
            "realm manifest resolved to a backend that is not compiled into this build".to_string(),
        ))
    }
}

/// Realm-identity derivation helpers. (Canonical copies live in
/// `meerkat_core::runtime_bootstrap`; re-exported here for compatibility —
/// the previous local `generate_realm_id` used `Uuid::now_v7()` directly,
/// core's uses the time-compat shim; both mint `realm-<uuidv7>`.)
pub use meerkat_core::{derive_workspace_realm_id, fnv1a64_hex, generate_realm_id};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn manifest_drop_preserves_successor_after_stale_takeover() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(".realm_manifest.lock");
        let old = ManifestLockGuard::acquire(&path, "team").await.unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
        let new = ManifestLockGuard::acquire(&path, "team").await.unwrap();
        let expected = std::fs::read(&path).unwrap();
        drop(old);
        assert_eq!(std::fs::read(&path).expect("successor lock"), expected);
        drop(new);
        assert!(!path.exists());
    }

    async fn check_first_start_takeover(explicit: bool) {
        let root = tempfile::tempdir().unwrap();
        let candidates = [root.path().to_path_buf()];
        let path = first_start_marker_path(root.path(), "team");
        let mut old = FirstStartReservation::try_acquire(&candidates, "team")
            .await
            .unwrap()
            .unwrap();
        let mut marker: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        marker["created_at_unix"] = serde_json::json!(1);
        std::fs::write(&path, serde_json::to_vec(&marker).unwrap()).unwrap();
        let new = FirstStartReservation::try_acquire(&candidates, "team")
            .await
            .unwrap()
            .unwrap();
        let expected = std::fs::read(&path).unwrap();
        if explicit {
            old.release().await;
        }
        drop(old);
        assert_eq!(std::fs::read(&path).expect("successor marker"), expected);
        drop(new);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn first_start_drop_preserves_successor_after_stale_takeover() {
        check_first_start_takeover(false).await;
    }

    #[tokio::test]
    async fn first_start_release_preserves_successor_after_stale_takeover() {
        check_first_start_takeover(true).await;
    }

    #[test]
    fn manifest_v1_shape_is_preserved_on_write() {
        let manifest = RealmManifest {
            realm: meerkat_core::RealmId::parse("team").expect("realm id"),
            backend: supported_backend(),
            origin: RealmOrigin::Explicit,
            created_at: "0".to_string(),
            manifest_format: 1,
            provider: None,
            ephemeral_domains: Vec::new(),
            governance: None,
        };
        let json = serde_json::to_value(&manifest).expect("serialize");
        let object = json.as_object().expect("object");
        // v1 realms keep byte-compatible manifests: no v2 keys serialized.
        assert!(!object.contains_key("manifest_format"), "{json}");
        assert!(!object.contains_key("provider"), "{json}");
        assert!(!object.contains_key("ephemeral_domains"), "{json}");
        assert!(!object.contains_key("governance"), "{json}");
    }

    #[test]
    fn manifest_from_the_future_is_refused_typed() {
        let bytes = serde_json::json!({
            "realm_id": "team",
            "backend": "sqlite",
            "created_at": "0",
            "manifest_format": SUPPORTED_MANIFEST_FORMAT + 1,
        })
        .to_string();
        let err = parse_manifest_bytes(bytes.as_bytes()).expect_err("must refuse");
        assert!(
            matches!(err, StoreError::ManifestFromTheFuture { found, .. } if found == SUPPORTED_MANIFEST_FORMAT + 1),
            "{err}"
        );
    }

    #[test]
    fn external_provider_realm_is_refused_typed() {
        for manifest in [
            serde_json::json!({
                "realm_id": "team",
                "backend": "external:bigquery",
                "created_at": "0",
            }),
            serde_json::json!({
                "realm_id": "team",
                "backend": "sqlite",
                "created_at": "0",
                "manifest_format": 2,
                "provider": "bigquery",
            }),
        ] {
            let bytes = manifest.to_string();
            let err = parse_manifest_bytes(bytes.as_bytes()).expect_err("must refuse");
            assert!(
                matches!(
                    &err,
                    StoreError::ExternalProviderRealm { provider, .. } if provider == "bigquery"
                ),
                "{err}"
            );
        }
    }

    #[test]
    fn ephemeral_domains_round_trip() {
        // Feature-aware backend string: this lane may build without the
        // sqlite feature, and unknown backend values reject typed.
        let backend = serde_json::to_value(supported_backend()).expect("backend string");
        let bytes = serde_json::json!({
            "realm_id": "team",
            "backend": backend,
            "created_at": "0",
            "manifest_format": 2,
            "ephemeral_domains": ["blobs"],
        })
        .to_string();
        let manifest = parse_manifest_bytes(bytes.as_bytes()).expect("parse");
        assert_eq!(manifest.ephemeral_domains, vec!["blobs".to_string()]);
        assert_eq!(manifest.manifest_format, 2);
    }

    fn supported_backend() -> RealmBackend {
        #[cfg(feature = "sqlite")]
        {
            RealmBackend::Sqlite
        }
        #[cfg(all(not(feature = "sqlite"), feature = "jsonl"))]
        {
            RealmBackend::Jsonl
        }
    }

    #[tokio::test]
    async fn list_realm_manifests_resumes_after_a_partial_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut repairs = Vec::new();
        for id in ["one", "two", "three"] {
            let manifest = ensure_realm_manifest_in(root, id, Some(supported_backend()), None)
                .await
                .unwrap();
            let path = realm_paths_in(root, id).manifest_path;
            std::fs::write(&path, b"{").unwrap();
            repairs.push((path, serde_json::to_vec(&manifest).unwrap()));
        }
        let (listed, ()) = tokio::join!(list_realm_manifests_in(root), async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            for (path, bytes) in repairs {
                std::fs::write(path, bytes).unwrap();
            }
        });
        let entries = listed.unwrap();
        let ids: Vec<_> = entries.iter().map(|e| e.manifest.realm.as_str()).collect();
        assert_eq!(ids, ["one", "three", "two"]);
    }

    #[tokio::test]
    async fn list_realm_manifests_sorts_and_refuses_future_formats() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        assert!(list_realm_manifests_in(&root).await.unwrap().is_empty());
        for id in ["zulu", "alpha"] {
            ensure_realm_manifest_in(&root, id, Some(supported_backend()), None)
                .await
                .unwrap();
        }
        std::fs::create_dir(root.join("unrelated")).unwrap();
        std::fs::write(root.join("file"), b"").unwrap();
        let entries = list_realm_manifests_in(&root).await.unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].manifest.realm.as_str(), "alpha");
        assert_eq!(entries[1].manifest.realm.as_str(), "zulu");
        let mut future = entries[0].manifest.clone();
        future.manifest_format = SUPPORTED_MANIFEST_FORMAT + 1;
        std::fs::write(
            entries[0].root.join("realm_manifest.json"),
            serde_json::to_vec(&future).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            list_realm_manifests_in(&root).await,
            Err(StoreError::ManifestFromTheFuture { .. })
        ));
    }

    #[tokio::test]
    async fn ensure_realm_manifest_concurrent_create_is_consistent() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "race-test";

        let mut handles = Vec::new();
        for idx in 0..32 {
            let root = realms_root.clone();
            handles.push(tokio::spawn(async move {
                let _ = idx;
                let backend_hint = Some(supported_backend());
                ensure_realm_manifest_in(
                    &root,
                    realm_id,
                    backend_hint,
                    Some(RealmOrigin::Generated),
                )
                .await
                .unwrap()
            }));
        }

        let mut manifests = Vec::new();
        for handle in handles {
            manifests.push(handle.await.unwrap());
        }

        let first_backend = manifests[0].backend;
        for manifest in manifests {
            assert_eq!(manifest.realm.as_str(), realm_id);
            assert_eq!(manifest.backend, first_backend);
        }

        let on_disk =
            tokio::fs::read_to_string(realm_paths_in(&realms_root, realm_id).manifest_path)
                .await
                .unwrap();
        let parsed: RealmManifest = serde_json::from_str(&on_disk).unwrap();
        assert_eq!(parsed.realm.as_str(), realm_id);
        assert_eq!(parsed.backend, first_backend);
    }

    /// What an error on a lock file's own name means to a caller that wants
    /// the lock, and what taking the manifest lock does with it. The platform
    /// is a parameter of the code under test, so both platforms' answers are
    /// checked on every host.
    mod lock_file_errors {
        use super::*;
        use std::io::ErrorKind;

        const WINDOWS: bool = true;
        const NOT_WINDOWS: bool = false;

        #[test]
        fn a_refused_permission_is_a_holder_on_windows() {
            assert_eq!(
                classify_lock_file_error(ErrorKind::PermissionDenied, WINDOWS),
                LockFileError::Held,
                "a lock file that is being removed refuses a create or an open of its name"
            );
        }

        #[test]
        fn a_refused_permission_is_an_error_off_windows() {
            assert_eq!(
                classify_lock_file_error(ErrorKind::PermissionDenied, NOT_WINDOWS),
                LockFileError::Fatal
            );
        }

        #[test]
        fn an_existing_lock_file_is_a_holder_on_every_platform() {
            for windows in [WINDOWS, NOT_WINDOWS] {
                assert_eq!(
                    classify_lock_file_error(ErrorKind::AlreadyExists, windows),
                    LockFileError::Held,
                    "windows: {windows}"
                );
            }
        }

        #[test]
        fn any_other_error_is_an_error_on_every_platform() {
            for kind in [
                ErrorKind::NotFound,
                ErrorKind::InvalidInput,
                ErrorKind::StorageFull,
                ErrorKind::ReadOnlyFilesystem,
                ErrorKind::ResourceBusy,
                ErrorKind::TimedOut,
                ErrorKind::Interrupted,
                ErrorKind::Other,
            ] {
                for windows in [WINDOWS, NOT_WINDOWS] {
                    assert_eq!(
                        classify_lock_file_error(kind, windows),
                        LockFileError::Fatal,
                        "{kind:?}, windows: {windows}"
                    );
                }
            }
        }

        fn refused() -> std::io::Error {
            std::io::Error::from(ErrorKind::PermissionDenied)
        }

        // Paused clock in the three rows below: the waits between two takes
        // elapse virtually.

        #[tokio::test(start_paused = true)]
        async fn taking_the_lock_on_windows_waits_out_refused_creates_and_then_takes_it() {
            let temp = tempfile::tempdir().unwrap();
            let lock_path = temp.path().join(".realm_manifest.lock");
            let lock_path = lock_path.as_path();
            let started = Instant::now();
            let mut creates = 0u32;
            let taken = ManifestLockGuard::acquire_with(lock_path, "team", WINDOWS, || {
                creates += 1;
                let refuse = creates <= 3;
                async move {
                    if refuse {
                        Err(refused())
                    } else {
                        ManifestLockGuard::create(lock_path).await
                    }
                }
            })
            .await;
            assert!(
                taken.is_ok(),
                "creates refused while the lock is given back are waited out: {:?}",
                taken.as_ref().err()
            );
            assert_eq!(creates, 4, "three refused creates, then the one that took");
            assert!(lock_path.exists(), "the lock is held: its file exists");
            let waited = started.elapsed();
            assert!(
                waited >= MANIFEST_LOCK_RETRY_DELAY * 3 && waited < MANIFEST_LOCK_TIMEOUT,
                "one retry delay per refused create, inside the deadline: {waited:?}"
            );
        }

        #[tokio::test(start_paused = true)]
        async fn taking_the_lock_on_windows_times_out_when_creates_stay_refused() {
            let temp = tempfile::tempdir().unwrap();
            let lock_path = temp.path().join(".realm_manifest.lock");
            let started = Instant::now();
            let mut creates = 0u32;
            let taken = ManifestLockGuard::acquire_with(&lock_path, "team", WINDOWS, || {
                creates += 1;
                async { Err(refused()) }
            })
            .await;
            assert!(
                matches!(
                    taken.as_ref().err(),
                    Some(StoreError::RealmManifestLockTimeout { realm_id }) if realm_id == "team"
                ),
                "a permission that stays refused ends in the lock timeout: {:?}",
                taken.as_ref().err()
            );
            assert!(creates > 1, "the create was tried again: {creates}");
            let waited = started.elapsed();
            assert!(
                waited >= MANIFEST_LOCK_TIMEOUT
                    && waited < MANIFEST_LOCK_TIMEOUT + MANIFEST_LOCK_RETRY_DELAY * 2,
                "the wait ends at the existing deadline: {waited:?}"
            );
            assert!(!lock_path.exists(), "no lock file is left behind");
        }

        #[tokio::test(start_paused = true)]
        async fn taking_the_lock_off_windows_fails_at_once_on_a_refused_create() {
            let temp = tempfile::tempdir().unwrap();
            let lock_path = temp.path().join(".realm_manifest.lock");
            let started = Instant::now();
            let mut creates = 0u32;
            let taken = ManifestLockGuard::acquire_with(&lock_path, "team", NOT_WINDOWS, || {
                creates += 1;
                async { Err(refused()) }
            })
            .await;
            assert!(
                matches!(
                    taken.as_ref().err(),
                    Some(StoreError::Io(err)) if err.kind() == ErrorKind::PermissionDenied
                ),
                "a refused permission is returned as it is: {:?}",
                taken.as_ref().err()
            );
            assert_eq!(creates, 1, "the create is not tried again");
            assert_eq!(started.elapsed(), Duration::ZERO, "nothing is waited for");
        }
    }

    /// The first open of a realm nobody has opened before creates it: the
    /// call succeeds, the manifest on disk is the one it returned, and no
    /// temporary file is left. It runs on every platform; where a directory
    /// cannot be opened as a file (Windows answers "Access is denied"), it
    /// is the proof that writing the manifest does not try to.
    #[tokio::test]
    async fn the_first_open_of_a_fresh_realm_succeeds_and_writes_the_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "first-open";
        let paths = realm_paths_in(&realms_root, realm_id);
        assert!(!paths.root.exists(), "the realm does not exist yet");

        let created = ensure_realm_manifest_in(
            &realms_root,
            realm_id,
            Some(supported_backend()),
            Some(RealmOrigin::Generated),
        )
        .await
        .expect("the first open of a fresh realm succeeds");

        let on_disk = tokio::fs::read(&paths.manifest_path)
            .await
            .expect("the manifest is written");
        let written = parse_manifest_bytes(&on_disk).expect("the written manifest parses");
        assert_eq!(written.realm.as_str(), realm_id);
        assert_eq!(written.realm, created.realm);
        assert_eq!(written.backend, created.backend);
        assert_eq!(written.created_at, created.created_at);
        let leftovers: Vec<String> = std::fs::read_dir(&paths.root)
            .expect("the realm directory")
            .map(|entry| {
                entry
                    .expect("a directory entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.starts_with(".realm_manifest.tmp."))
            .collect();
        assert!(leftovers.is_empty(), "no temporary manifest: {leftovers:?}");

        let reopened = ensure_realm_manifest_in(&realms_root, realm_id, None, None)
            .await
            .expect("the second open reads the manifest");
        assert_eq!(reopened.created_at, created.created_at);
    }

    /// The lines that open a file inside the functions of `source` whose
    /// first line starts with `signature`: each line's number and whether it
    /// stands under `#[cfg(unix)]`. Rustfmt's indentation is the structure
    /// read here: what encloses a line is the nearest line above it with
    /// less indentation, and an attribute is the line above what it governs.
    fn file_opens_in(source: &str, signature: &str) -> Vec<(usize, bool)> {
        let lines: Vec<&str> = source.lines().collect();
        let indent = |line: &str| line.len() - line.trim_start().len();
        let is_code = |line: &str| {
            let text = line.trim_start();
            !text.is_empty() && !text.starts_with("//")
        };
        let mut opens = Vec::new();
        for (start, first) in lines.iter().enumerate() {
            // A declaration without a body (a trait's) opens nothing.
            if !first.trim_start().starts_with(signature) || first.trim_end().ends_with(';') {
                continue;
            }
            let closing = format!("{}}}", &first[..indent(first)]);
            let end = lines[start..]
                .iter()
                .position(|line| *line == closing)
                .map_or(lines.len(), |offset| start + offset);
            for at in start..end {
                if !is_code(lines[at]) || !lines[at].contains("File::open(") {
                    continue;
                }
                let mut level = indent(lines[at]);
                let mut under_unix = false;
                for above in (0..=at).rev() {
                    let line = lines[above];
                    if !is_code(line) || (above != at && indent(line) >= level) {
                        continue;
                    }
                    level = indent(line);
                    if above > 0 && lines[above - 1].trim() == "#[cfg(unix)]" {
                        under_unix = true;
                        break;
                    }
                }
                opens.push((at + 1, under_unix));
            }
        }
        opens
    }

    /// Making a rename durable means opening the directory and syncing it,
    /// which only Unix offers: Windows refuses to open a directory as a file
    /// ("Access is denied"). Every helper of this crate that does it opens
    /// the directory under `#[cfg(unix)]` only, so no other platform fails a
    /// write it has already made. A helper added here is added to this list.
    #[test]
    fn directory_sync_helpers_open_a_directory_only_under_a_unix_cfg() {
        let helpers = [
            (
                "realm.rs",
                include_str!("realm.rs"),
                "async fn sync_dir(path: &Path)",
            ),
            (
                "blob.rs",
                include_str!("blob.rs"),
                "async fn sync_parent_dir(&self, path: &Path)",
            ),
            (
                "migrate.rs",
                include_str!("migrate.rs"),
                "fn sync_parent_dir_reported(path: &Path",
            ),
            (
                "approval_file_store.rs",
                include_str!("approval_file_store.rs"),
                "fn sync_dir(&self, dir: &Path)",
            ),
            (
                "approval_file_store.rs",
                include_str!("approval_file_store.rs"),
                "fn open_dir(&self, dir: &Path)",
            ),
        ];
        for (file, source, signature) in helpers {
            let opens = file_opens_in(source, signature);
            assert!(
                !opens.is_empty(),
                "{file}: `{signature}` opens no directory; has the helper moved?"
            );
            let unguarded: Vec<usize> = opens
                .iter()
                .filter(|(_, under_unix)| !under_unix)
                .map(|(line, _)| *line)
                .collect();
            assert!(
                unguarded.is_empty(),
                "{file}: `{signature}` opens a directory outside `#[cfg(unix)]` at line(s) \
                 {unguarded:?}"
            );
        }
    }

    #[tokio::test]
    async fn backend_hint_conflict_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "backend-conflict";

        let created = ensure_realm_manifest_in(
            &realms_root,
            realm_id,
            Some(supported_backend()),
            Some(RealmOrigin::Explicit),
        )
        .await
        .unwrap();
        assert_eq!(created.backend, supported_backend());

        #[cfg(all(feature = "jsonl", feature = "sqlite"))]
        {
            let err = ensure_realm_manifest_in(
                &realms_root,
                realm_id,
                Some(RealmBackend::Jsonl),
                Some(RealmOrigin::Explicit),
            )
            .await
            .unwrap_err();
            assert!(matches!(err, StoreError::RealmBackendMismatch { .. }));
        }
    }

    #[tokio::test]
    async fn concurrent_conflicting_hints_pin_single_backend() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "conflict-race";

        #[cfg(all(feature = "jsonl", feature = "sqlite"))]
        let mut handles = Vec::new();
        #[cfg(all(feature = "jsonl", feature = "sqlite"))]
        for idx in 0..32 {
            let root = realms_root.clone();
            handles.push(tokio::spawn(async move {
                let backend_hint = if idx % 2 == 0 {
                    Some(RealmBackend::Sqlite)
                } else {
                    Some(RealmBackend::Jsonl)
                };
                ensure_realm_manifest_in(
                    &root,
                    realm_id,
                    backend_hint,
                    Some(RealmOrigin::Generated),
                )
                .await
            }));
        }

        #[cfg(all(feature = "jsonl", feature = "sqlite"))]
        {
            let mut pinned_backend: Option<RealmBackend> = None;
            for handle in handles {
                match handle.await.unwrap() {
                    Ok(manifest) => {
                        pinned_backend = Some(manifest.backend);
                    }
                    Err(StoreError::RealmBackendMismatch { existing, .. }) => {
                        if let Some(pinned) = pinned_backend {
                            assert_eq!(existing, pinned.as_str());
                        }
                    }
                    Err(err) => panic!("unexpected error: {err}"),
                }
            }

            let manifest = ensure_realm_manifest_in(&realms_root, realm_id, None, None)
                .await
                .unwrap();
            assert_eq!(pinned_backend, Some(manifest.backend));
        }

        #[cfg(not(all(feature = "jsonl", feature = "sqlite")))]
        {
            let manifest = ensure_realm_manifest_in(&realms_root, realm_id, None, None)
                .await
                .unwrap();
            assert_eq!(manifest.backend, supported_backend());
        }
    }

    #[tokio::test]
    async fn path_aliased_realm_identity_is_rejected() {
        // `a.b` and `a_b` are two distinct realm identities (both parse as
        // valid `RealmId` slugs — `.` is allowed by the grammar) but they
        // sanitize to the same on-disk directory (`a_b`). Opening the
        // second one must NOT silently hand back the first realm's
        // manifest; it must fail closed with a typed identity mismatch.
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");

        let created = ensure_realm_manifest_in(
            &realms_root,
            "a.b",
            Some(supported_backend()),
            Some(RealmOrigin::Explicit),
        )
        .await
        .unwrap();
        assert_eq!(created.realm.as_str(), "a.b");

        // Sanity: both raw slugs must resolve to the same manifest path,
        // otherwise the aliasing premise of the test does not hold.
        assert_eq!(
            realm_paths_in(&realms_root, "a.b").manifest_path,
            realm_paths_in(&realms_root, "a_b").manifest_path,
        );

        let err = ensure_realm_manifest_in(&realms_root, "a_b", Some(supported_backend()), None)
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                StoreError::RealmIdentityMismatch { ref requested, ref existing }
                    if requested == "a_b" && existing == "a.b"
            ),
            "expected typed identity mismatch, got: {err:?}"
        );

        // The original realm's manifest must still be intact and openable.
        let reopened = ensure_realm_manifest_in(&realms_root, "a.b", None, None)
            .await
            .unwrap();
        assert_eq!(reopened.realm.as_str(), "a.b");
    }

    #[tokio::test]
    async fn legacy_manifest_without_origin_maps_to_unknown() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "legacy-origin";
        let paths = realm_paths_in(&realms_root, realm_id);
        tokio::fs::create_dir_all(&paths.root).await.unwrap();
        let legacy = serde_json::json!({
            "realm_id": realm_id,
            "backend": supported_backend().as_str(),
            "created_at": "1234567890"
        });
        tokio::fs::write(
            &paths.manifest_path,
            serde_json::to_vec_pretty(&legacy).unwrap(),
        )
        .await
        .unwrap();

        let manifest = ensure_realm_manifest_in(&realms_root, realm_id, None, None)
            .await
            .unwrap();
        assert_eq!(manifest.origin, RealmOrigin::LegacyUnknown);
    }

    #[tokio::test]
    async fn unsupported_manifest_backend_is_rejected_before_store_open() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "unsupported-backend";
        let paths = realm_paths_in(&realms_root, realm_id);
        tokio::fs::create_dir_all(&paths.root).await.unwrap();
        let manifest = serde_json::json!({
            "realm_id": realm_id,
            "backend": "unsupported_backend",
            "created_at": "1234567890"
        });
        tokio::fs::write(
            &paths.manifest_path,
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .await
        .unwrap();

        let err = match open_realm_session_store_in(&realms_root, realm_id, None, None).await {
            Ok(_) => panic!("unsupported manifest backend should fail before opening a store"),
            Err(err) => err,
        };
        assert!(matches!(
            err,
            StoreError::UnsupportedRealmBackend { ref realm_id, ref backend }
                if realm_id == "unsupported-backend" && backend == "unsupported_backend"
        ));
    }

    #[tokio::test]
    async fn manifest_is_never_observed_partially_written() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "atomic-visibility";
        let paths = realm_paths_in(&realms_root, realm_id);

        let create = tokio::spawn({
            let root = realms_root.clone();
            async move {
                ensure_realm_manifest_in(
                    &root,
                    realm_id,
                    Some(supported_backend()),
                    Some(RealmOrigin::Generated),
                )
                .await
                .unwrap();
            }
        });

        let observe = tokio::spawn(async move {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                match tokio::fs::read(&paths.manifest_path).await {
                    Ok(bytes) => {
                        let parsed = serde_json::from_slice::<RealmManifest>(&bytes);
                        assert!(parsed.is_ok(), "manifest should always be valid JSON");
                        return;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        tokio::time::sleep(Duration::from_millis(2)).await;
                    }
                    Err(err) => assert!(
                        err.kind() == std::io::ErrorKind::NotFound,
                        "unexpected io error: {err}"
                    ),
                }
            }
            assert!(
                Instant::now() < deadline,
                "manifest was not created before deadline"
            );
        });

        create.await.unwrap();
        observe.await.unwrap();
    }

    /// The manifest writer removes its temporary file when the rename onto
    /// the manifest fails, and returns the rename's error. The rename is
    /// made to fail while writes work: the manifest path is a directory that
    /// is not empty. The lease, credential, task file and export writers
    /// have the same branch in the same shape; this row stands for it.
    #[tokio::test]
    async fn a_failed_rename_removes_the_temporary_manifest_and_returns_the_error() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let paths = realm_paths_in(dir.path(), "team");
        let occupant = paths.manifest_path.join("occupant");
        std::fs::create_dir_all(&occupant).expect("a directory in the manifest's place");

        let written = write_manifest_payload_atomically(&paths, b"{}".to_vec()).await;

        assert!(
            matches!(written, Err(StoreError::Io(_))),
            "the failed rename is returned: {written:?}"
        );
        let mut left: Vec<String> = std::fs::read_dir(&paths.root)
            .expect("the realm directory")
            .map(|entry| {
                entry
                    .expect("a directory entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["realm_manifest.json"],
            "the temporary manifest is removed"
        );
        assert!(
            occupant.is_dir(),
            "what stood in the manifest's place is untouched"
        );
    }

    /// The realm manifest lock is one file in the realm's directory. A
    /// holder that has returned has released it: its lock file is gone, so
    /// the next taker acquires without waiting, even when the holder's
    /// runtime (its process) ends right after it returned.
    ///
    /// RED before, for the four rows about a holder that has returned: the
    /// guard removed its file on a task it spawned at drop and did not
    /// await. A current-thread runtime polls that task only once the caller
    /// awaits again, so the file was still there when the holder returned;
    /// a runtime dropped at that point never polled it, the file stayed,
    /// and the next taker waited its five seconds and failed with
    /// `RealmManifestLockTimeout` until the file was thirty seconds old.
    ///
    /// The three controls hold before and after: a held lock and a leftover
    /// file younger than the takeover age make a taker wait and time out,
    /// and a leftover file older than that age is taken over.
    mod manifest_lock {
        use super::*;

        const REALM: &str = "lab";

        fn lock_path(realms_root: &Path) -> PathBuf {
            realm_paths_in(realms_root, REALM)
                .root
                .join(".realm_manifest.lock")
        }

        /// A current-thread runtime with a paused clock: a taker's bounded
        /// wait elapses virtually, and a taker that did not wait leaves the
        /// clock where it was.
        pub(super) fn paused_runtime() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .start_paused(true)
                .build()
                .expect("a runtime")
        }

        pub(super) fn runtime() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime")
        }

        /// Materialize the realm, in a runtime of its own that is driven
        /// until the manifest lock of that first open is gone.
        fn materialized_realm(realms_root: &Path) {
            runtime().block_on(async {
                ensure_realm_manifest_in(
                    realms_root,
                    REALM,
                    Some(supported_backend()),
                    Some(RealmOrigin::Explicit),
                )
                .await
                .expect("the realm");
                let lock = lock_path(realms_root);
                let deadline = Instant::now() + Duration::from_secs(5);
                while lock.exists() && Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert!(!lock.exists(), "the first open's lock is released");
            });
        }

        /// The next taker after a holder: governing takes the manifest lock
        /// whether or not the realm is governed already. It must acquire on
        /// its first attempt: on the paused clock, no retry delay elapsed.
        async fn the_next_taker_acquires_at_once(realms_root: &Path) {
            let started = Instant::now();
            let governed = govern_realm_in(realms_root, REALM).await;
            assert!(
                governed.is_ok(),
                "the next taker acquires the manifest lock: {governed:?}"
            );
            assert_eq!(
                started.elapsed(),
                Duration::ZERO,
                "the next taker did not wait for the manifest lock"
            );
        }

        #[test]
        fn a_first_open_that_has_returned_leaves_no_manifest_lock_file() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let lock = lock_path(&realms_root);
            paused_runtime().block_on(async {
                ensure_realm_manifest_in(
                    &realms_root,
                    REALM,
                    Some(supported_backend()),
                    Some(RealmOrigin::Explicit),
                )
                .await
                .expect("the first open");
                // Nothing is awaited between the holder's return and this.
                assert!(
                    !lock.exists(),
                    "the first open released the manifest lock before it returned"
                );
                the_next_taker_acquires_at_once(&realms_root).await;
            });
        }

        #[test]
        fn a_provider_first_open_that_has_returned_leaves_no_manifest_lock_file() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let lock = lock_path(&realms_root);
            paused_runtime().block_on(async {
                ensure_realm_manifest_pin_in(&realms_root, REALM, Some("bigquery"), None, None)
                    .await
                    .expect("the first open of a provider realm");
                // Nothing is awaited between the holder's return and this.
                assert!(
                    !lock.exists(),
                    "the first open released the manifest lock before it returned"
                );
                the_next_taker_acquires_at_once(&realms_root).await;
            });
        }

        #[test]
        fn a_governing_that_has_returned_leaves_no_manifest_lock_file() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            materialized_realm(&realms_root);
            let lock = lock_path(&realms_root);
            paused_runtime().block_on(async {
                govern_realm_in(&realms_root, REALM)
                    .await
                    .expect("the selection");
                // Nothing is awaited between the holder's return and this.
                assert!(
                    !lock.exists(),
                    "governing released the manifest lock before it returned"
                );
                the_next_taker_acquires_at_once(&realms_root).await;
            });
        }

        /// What a command line does: one command runs to its end and its
        /// runtime is dropped, then the next command starts in a runtime of
        /// its own.
        #[test]
        fn a_holder_whose_runtime_ends_at_once_leaves_no_manifest_lock_file() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let first_command = runtime();
            first_command
                .block_on(ensure_realm_manifest_in(
                    &realms_root,
                    REALM,
                    Some(supported_backend()),
                    Some(RealmOrigin::Explicit),
                ))
                .expect("the first command creates the realm");
            drop(first_command);

            paused_runtime().block_on(the_next_taker_acquires_at_once(&realms_root));
            assert!(
                !lock_path(&realms_root).exists(),
                "no command left a manifest lock file"
            );
            assert_eq!(
                runtime()
                    .block_on(read_realm_posture_in(&realms_root, REALM))
                    .expect("the posture"),
                RealmPosture::Governed
            );
        }

        #[test]
        fn a_held_manifest_lock_makes_a_taker_wait_and_time_out() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            materialized_realm(&realms_root);
            let lock = lock_path(&realms_root);
            paused_runtime().block_on(async {
                let held = ManifestLockGuard::acquire(&lock, REALM)
                    .await
                    .expect("the holder");
                let started = Instant::now();
                let refused = govern_realm_in(&realms_root, REALM).await;
                assert!(
                    matches!(
                        refused,
                        Err(StoreError::RealmManifestLockTimeout { ref realm_id }) if realm_id == REALM
                    ),
                    "a taker times out behind a held manifest lock: {refused:?}"
                );
                assert!(
                    started.elapsed() >= MANIFEST_LOCK_TIMEOUT,
                    "the taker waited its whole bounded wait: {:?}",
                    started.elapsed()
                );
                assert!(lock.exists(), "the taker left the holder's lock file");
                assert_eq!(
                    read_realm_posture_in(&realms_root, REALM)
                        .await
                        .expect("the posture"),
                    RealmPosture::Ungoverned,
                    "the refused taker changed nothing"
                );

                drop(held);
                govern_realm_in(&realms_root, REALM)
                    .await
                    .expect("the taker acquires once the holder has released");
            });
        }

        /// What a killed holder leaves: a lock file nobody holds. Until it
        /// reaches the takeover age it refuses takers like a held lock.
        #[test]
        fn a_leftover_manifest_lock_younger_than_the_takeover_age_still_blocks() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            materialized_realm(&realms_root);
            let lock = lock_path(&realms_root);
            std::fs::write(&lock, b"realm-manifest-lock").expect("a leftover lock file");
            paused_runtime().block_on(async {
                let refused = govern_realm_in(&realms_root, REALM).await;
                assert!(
                    matches!(
                        refused,
                        Err(StoreError::RealmManifestLockTimeout { ref realm_id }) if realm_id == REALM
                    ),
                    "a taker times out behind a young leftover lock file: {refused:?}"
                );
            });
            assert!(lock.exists(), "the young leftover lock file is not removed");
        }

        #[test]
        fn a_leftover_manifest_lock_older_than_the_takeover_age_is_taken_over() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            materialized_realm(&realms_root);
            let lock = lock_path(&realms_root);
            std::fs::write(&lock, b"realm-manifest-lock").expect("a leftover lock file");
            let leftover = std::fs::OpenOptions::new()
                .write(true)
                .open(&lock)
                .expect("the leftover lock file");
            leftover
                .set_times(std::fs::FileTimes::new().set_modified(
                    SystemTime::now() - MANIFEST_LOCK_STALE_AFTER - Duration::from_secs(5),
                ))
                .expect("an old modification time");
            drop(leftover);
            runtime().block_on(async {
                let governed = govern_realm_in(&realms_root, REALM)
                    .await
                    .expect("a taker takes an old leftover lock file over");
                assert_eq!(governed.governance(), Some(RealmGovernance::Governed));
                let deadline = Instant::now() + Duration::from_secs(5);
                while lock.exists() && Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert!(!lock.exists(), "the taker released the lock it took over");
            });
        }
    }

    /// A realm lease is one record file per holder. A holder whose guard
    /// has dropped has released the lease: its record is gone, so the realm
    /// no longer reads as active, even when the holder's runtime (its
    /// process) ends right after the drop.
    ///
    /// RED before, for the two rows about a dropped guard: inside a runtime
    /// the guard only signalled its heartbeat task and spawned a wait for
    /// it; removing the record was that task's last step. A current-thread
    /// runtime polls the task only once the caller awaits again, so the
    /// record was still there when the guard had dropped; a runtime dropped
    /// at that point never polled it, the record stayed and read as a live
    /// lease until thirty seconds after its last heartbeat.
    ///
    /// The control holds before and after: the record a killed holder
    /// leaves reads active until that age and blocks, and reads stale after.
    mod lease_release {
        use super::manifest_lock::runtime;
        use super::*;

        const REALM: &str = "lab";

        #[test]
        fn a_dropped_lease_guard_has_removed_its_lease_record() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            runtime().block_on(async {
                let guard = start_realm_lease_in(&realms_root, REALM, Some("server"), "rest")
                    .await
                    .expect("the lease");
                let record = guard.lease_path().to_path_buf();
                assert!(record.exists(), "a held lease has its record");
                drop(guard);
                // Nothing is awaited between the guard's drop and this.
                assert!(
                    !record.exists(),
                    "the dropped guard removed its lease record"
                );
            });
        }

        /// What a server does at an ordinary end: its state, and the lease
        /// guard in it, drops as its main future returns, and the runtime
        /// is dropped next. Then another command asks whether the realm is
        /// active.
        #[test]
        fn a_lease_guard_dropped_as_its_runtime_ends_leaves_no_lease_record() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let server = runtime();
            let record = server.block_on(async {
                let guard = start_realm_lease_in(&realms_root, REALM, Some("server"), "rest")
                    .await
                    .expect("the lease");
                let record = guard.lease_path().to_path_buf();
                drop(guard);
                record
            });
            drop(server);

            let status = runtime()
                .block_on(inspect_realm_leases_in(&realms_root, REALM, false))
                .expect("the lease status");
            assert!(
                !status.blocks_destructive_prune(),
                "the ended holder's realm does not read as active: {status:?}"
            );
            assert!(status.stale.is_empty(), "no record is left: {status:?}");
            assert!(!record.exists(), "the ended holder left no lease record");
        }

        /// What a killed holder leaves: its last record, which nobody
        /// removes. It reads as a live lease until it is older than the
        /// stale age, and as a stale one after.
        #[test]
        fn a_killed_holders_lease_record_reads_active_until_the_stale_age_and_blocks() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let record_path =
                realm_lease_dir(&realm_paths_in(&realms_root, REALM)).join("server.json");
            let record = |heartbeat_at: u64| RealmLeaseRecord {
                realm_id: REALM.to_string(),
                instance_id: "server".to_string(),
                surface: "rest".to_string(),
                pid: 7,
                started_at: 1,
                heartbeat_at,
            };
            let runtime = runtime();

            runtime
                .block_on(write_lease_record(&record_path, &record(now_unix_secs())))
                .expect("the record of a holder killed just now");
            let status = runtime
                .block_on(inspect_realm_leases_in(&realms_root, REALM, true))
                .expect("the lease status");
            assert_eq!(status.active.len(), 1, "a young record is live: {status:?}");
            assert!(status.blocks_destructive_prune());
            assert!(record_path.exists(), "a live record is not cleaned up");

            let old = now_unix_secs() - REALM_LEASE_STALE_TTL_SECS - 5;
            runtime
                .block_on(write_lease_record(&record_path, &record(old)))
                .expect("the record of a holder killed a while ago");
            let status = runtime
                .block_on(inspect_realm_leases_in(&realms_root, REALM, false))
                .expect("the lease status");
            assert_eq!(status.stale.len(), 1, "an old record is stale: {status:?}");
            assert!(!status.blocks_destructive_prune());
        }
    }

    /// A lease guard's end against a heartbeat of the same lease that is
    /// under way.
    ///
    /// A heartbeat writes a temporary file and then publishes it in one
    /// blocking step: the rename onto the record or, after a refused write,
    /// the mark that empties the record. A guard that ends removes the
    /// record. The rows hold a heartbeat between its temporary file and its
    /// publish step (with the step every heartbeat runs there, see
    /// `heartbeat_lease_record`), end the guard, and then let the heartbeat
    /// go on. The order is injected: no row waits for a race.
    ///
    /// RED before, for the rows that say so: the publish step asked nothing
    /// about the guard. A runtime that is dropped waits for a blocking step
    /// that has started and never polls the heartbeat task again, so the
    /// task's own removal at its end did not run: a rename that landed
    /// after the guard's removal left the record back, and a mark left an
    /// empty record that nothing removes.
    mod lease_heartbeat_at_a_guards_end {
        use super::manifest_lock::runtime;
        use super::*;

        const REALM: &str = "lab";

        /// The row's side of a heartbeat that is held at one of its points.
        struct HeldHeartbeat {
            reached: tokio::sync::mpsc::UnboundedReceiver<()>,
            release: std::sync::mpsc::Sender<()>,
        }

        impl HeldHeartbeat {
            /// Wait until a heartbeat is past the write of its temporary
            /// file and held at the point.
            async fn reached(&mut self) {
                self.reached
                    .recv()
                    .await
                    .expect("a heartbeat reached the point it is held at");
            }

            /// Let the held heartbeat go on.
            fn release(self) {
                let _ = self.release.send(());
            }
        }

        /// The step to pass as a lease's `at`, and the row's side of it.
        /// The step holds a heartbeat at `point` until the row releases it;
        /// a row that fails first drops its side, which releases it too, so
        /// no blocking step is left waiting.
        fn held_heartbeat_at(
            point: LeaseHeartbeatPoint,
        ) -> (
            impl Fn(LeaseHeartbeatPoint) + Clone + Send + 'static,
            HeldHeartbeat,
        ) {
            let (reached_tx, reached) = tokio::sync::mpsc::unbounded_channel();
            let (release, released) = std::sync::mpsc::channel::<()>();
            let released = Arc::new(std::sync::Mutex::new(released));
            let step = move |at: LeaseHeartbeatPoint| {
                if at != point {
                    return;
                }
                let _ = reached_tx.send(());
                if let Ok(released) = released.lock() {
                    let _ = released.recv();
                }
            };
            (step, HeldHeartbeat { reached, release })
        }

        /// [`held_heartbeat_at`] the point between the temporary file and
        /// the publish step.
        fn held_heartbeat() -> (
            impl Fn(LeaseHeartbeatPoint) + Clone + Send + 'static,
            HeldHeartbeat,
        ) {
            held_heartbeat_at(LeaseHeartbeatPoint::BeforePublish)
        }

        fn lease_path(realms_root: &Path) -> PathBuf {
            realm_lease_dir(&realm_paths_in(realms_root, REALM)).join("server.json")
        }

        fn record() -> RealmLeaseRecord {
            let now = now_unix_secs();
            RealmLeaseRecord {
                realm_id: REALM.to_string(),
                instance_id: "server".to_string(),
                surface: "rest".to_string(),
                pid: std::process::id(),
                started_at: now,
                heartbeat_at: now,
            }
        }

        /// A held lease as `start_realm_lease_in` makes one (its first
        /// record written, its heartbeat task started), with `at` as the
        /// step of its heartbeats.
        async fn lease(
            realms_root: &Path,
            at: impl Fn(LeaseHeartbeatPoint) + Clone + Send + 'static,
        ) -> RealmLeaseGuard {
            let path = lease_path(realms_root);
            let record = record();
            let owner = write_lease_record(&path, &record)
                .await
                .expect("the first lease record");
            hold_realm_lease("server".to_string(), path, owner, record, at)
        }

        #[test]
        fn a_missing_lease_directory_refuses_creation_and_mutation() {
            let path = Path::new("");
            assert!(matches!(
                runtime().block_on(write_lease_record(path, &record())),
                Err(StoreError::Io(error)) if error.kind() == std::io::ErrorKind::InvalidInput
            ));
            let result: std::io::Result<()> = with_lease_mutation(path, || panic!("no mutation"));
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        }

        #[test]
        fn lease_publish_preserves_successor_after_stale_takeover() {
            let temp = tempfile::tempdir().unwrap();
            let server = runtime();
            let old = server.block_on(async { lease(temp.path(), |_| {}).await });
            let path = old.lease_path();
            let mut other = record();
            other.surface = "other".to_string();
            let tmp = write_lease_temporary(path, &other).unwrap();
            let new = server.block_on(async { lease(temp.path(), |_| {}).await });
            let expected = std::fs::read(path).unwrap();
            publish_lease_heartbeat(Some(&tmp), path, &old.end, || {});
            assert_eq!(
                std::fs::read(path).unwrap(),
                expected,
                "old rename replaced successor"
            );
            assert!(!tmp.exists());
            publish_lease_heartbeat(None, path, &old.end, || {});
            assert_eq!(
                std::fs::read(path).unwrap(),
                expected,
                "old mark emptied successor"
            );
            drop(old);
            drop(new);
        }

        #[test]
        fn paused_live_holder_survives_stale_sweep_then_renews() {
            let temp = tempfile::tempdir().unwrap();
            let server = runtime();
            let path = lease_path(temp.path());
            let mut old = record();
            old.heartbeat_at = 1;
            let file = server.block_on(write_lease_record(&path, &old)).unwrap();
            let held = LeaseEnd::holding(file);
            let status = server
                .block_on(inspect_realm_leases_in(temp.path(), REALM, true))
                .unwrap();
            assert!(status.blocks_destructive_prune());
            assert!(path.exists());
            let tmp = write_lease_temporary(&path, &record()).unwrap();
            publish_lease_heartbeat(Some(&tmp), &path, &held, || {});
            let current: RealmLeaseRecord =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_ne!(current.heartbeat_at, 1);
        }

        #[test]
        fn mutation_contention_returns_before_guard_budget() {
            let temp = tempfile::tempdir().unwrap();
            let held = realm_mutation_lock(temp.path()).unwrap();
            held.lock().unwrap();
            let dir = temp.path().to_path_buf();
            let (tx, rx) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                tx.send(with_realm_mutation(&dir, || Ok(()))).unwrap();
            });
            let result = rx.recv_timeout(LEASE_END_PUBLISH_WAIT);
            drop(held);
            worker.join().unwrap();
            assert_eq!(
                result.unwrap().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            with_realm_mutation(temp.path(), || Ok(())).unwrap();
        }

        fn after_wait_expired(refused: bool) {
            let temp = tempfile::tempdir().unwrap();
            let server = runtime();
            let path = lease_path(temp.path());
            let guard = server.block_on(async { lease(temp.path(), |_| {}).await });
            let end = Arc::clone(&guard.end);
            let prepared = if refused {
                None
            } else {
                Some(write_lease_temporary(&path, &record()).unwrap())
            };
            // The blocking publisher has been admitted. Drop the owner before
            // the actual rename or failed-write mark, without polling the task.
            publish_lease_heartbeat(prepared.as_deref(), &path, &end, || drop(guard));
            assert!(!path.exists(), "a late publisher recreated the ended lease");
            assert!(lease_files(temp.path()).is_empty());
        }

        #[test]
        fn late_lease_publish_after_guard_timeout() {
            after_wait_expired(false);
        }

        #[test]
        fn late_lease_mark_after_guard_timeout() {
            after_wait_expired(true);
        }

        #[test]
        fn lease_drop_preserves_successor_after_stale_takeover() {
            let temp = tempfile::tempdir().unwrap();
            let server = runtime();
            server.block_on(async {
                let old = lease(temp.path(), |_| {}).await;
                let new = lease(temp.path(), |_| {}).await;
                let expected = std::fs::read(new.lease_path()).unwrap();
                drop(old);
                assert_eq!(
                    std::fs::read(new.lease_path()).expect("successor lease"),
                    expected
                );
                drop(new);
                assert!(!lease_path(temp.path()).exists());
            });
        }

        #[test]
        fn lease_shutdown_preserves_successor_after_stale_takeover() {
            let temp = tempfile::tempdir().unwrap();
            let server = runtime();
            server.block_on(async {
                let old = lease(temp.path(), |_| {}).await;
                let new = lease(temp.path(), |_| {}).await;
                old.shutdown().await;
                assert!(new.lease_path().exists(), "successor must survive old task");
                new.shutdown().await;
                assert!(!lease_path(temp.path()).exists());
            });
        }

        /// The names of the files in the realm's lease directory, sorted:
        /// lease records and temporary files alike.
        fn lease_files(realms_root: &Path) -> Vec<String> {
            let lease_dir = realm_lease_dir(&realm_paths_in(realms_root, REALM));
            let mut names: Vec<String> = std::fs::read_dir(lease_dir)
                .expect("the lease directory")
                .map(|entry| {
                    entry
                        .expect("a directory entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .filter(|name| cfg!(unix) || name != ".realm-mutations")
                .collect();
            names.sort();
            names
        }

        /// What a server does at an ordinary end, with a heartbeat under
        /// way: its state, and the lease guard in it, drops inside the
        /// runtime, and the runtime is dropped next.
        ///
        /// RED before: the lease directory held `server.json` again, a full
        /// record with a fresh heartbeat, live for thirty seconds.
        #[test]
        fn a_heartbeat_write_under_way_at_its_guards_drop_puts_no_record_back() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let server = runtime();
            let held = server.block_on(async {
                let (before_publish, mut held) = held_heartbeat();
                let guard = lease(&realms_root, before_publish).await;
                held.reached().await;
                drop(guard);
                assert!(
                    !lease_path(&realms_root).exists(),
                    "the dropped guard removed its lease record"
                );
                held
            });
            // The heartbeat goes on to its publish step, and the server's
            // runtime ends, which waits for that step.
            held.release();
            drop(server);
            assert_eq!(
                lease_files(&realms_root),
                Vec::<String>::new(),
                "no lease record and no temporary file is left"
            );
        }

        /// The same for a guard that is dropped outside any runtime, which
        /// aborts the heartbeat task: a publish step that has started is
        /// not a thing an abort stops.
        ///
        /// RED before: the lease directory held `server.json` again.
        #[test]
        fn a_heartbeat_write_under_way_at_a_drop_outside_a_runtime_puts_no_record_back() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let server = runtime();
            let (guard, held) = server.block_on(async {
                let (before_publish, mut held) = held_heartbeat();
                let guard = lease(&realms_root, before_publish).await;
                held.reached().await;
                (guard, held)
            });
            drop(guard);
            assert!(
                !lease_path(&realms_root).exists(),
                "the dropped guard removed its lease record"
            );
            held.release();
            drop(server);
            assert_eq!(
                lease_files(&realms_root),
                Vec::<String>::new(),
                "no lease record and no temporary file is left"
            );
        }

        /// The heartbeat whose write the operating system refuses publishes
        /// the mark: its record, emptied in place, which a reader counts as
        /// a lease that may be live and never cleans up.
        ///
        /// RED before: the mark, landing after the guard's removal, created
        /// `server.json` empty, and delete and prune then refuse the realm
        /// with no time limit.
        #[cfg(unix)]
        #[test]
        fn a_refused_heartbeat_write_under_way_at_its_guards_drop_leaves_no_empty_record() {
            use crate::refused_writes_test_support::with_writes_refused;

            with_writes_refused(
                module_path!(),
                "a_refused_heartbeat_write_under_way_at_its_guards_drop_leaves_no_empty_record",
                |root| {
                    runtime()
                        .block_on(write_lease_record(&lease_path(root), &record()))
                        .expect("the holder's first lease record");
                },
                |root| {
                    let server = runtime();
                    let held = server.block_on(async {
                        let (before_publish, mut held) = held_heartbeat();
                        let guard = hold_realm_lease(
                            "server".to_string(),
                            lease_path(root),
                            same_file::Handle::from_path(lease_path(root)).unwrap(),
                            record(),
                            before_publish,
                        );
                        held.reached().await;
                        assert_eq!(
                            lease_files(root),
                            ["server.json"],
                            "the refused heartbeat write left no temporary file"
                        );
                        drop(guard);
                        assert!(
                            !lease_path(root).exists(),
                            "the dropped guard removed its lease record"
                        );
                        held
                    });
                    held.release();
                    drop(server);
                    assert_eq!(
                        lease_files(root),
                        Vec::<String>::new(),
                        "no emptied lease record is left"
                    );
                },
                |root, ()| {
                    assert_eq!(lease_files(root), Vec::<String>::new());
                },
            );
        }

        /// Control, green before and after: a guard's drop returns while a
        /// heartbeat of its lease is stuck before its publish step, and has
        /// removed the record. The drop runs on a thread of its own so that
        /// a drop that waited would fail this row instead of hanging it.
        #[test]
        fn a_lease_guards_drop_does_not_wait_for_a_heartbeat_that_is_stuck() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let server = runtime();
            let (guard, held) = server.block_on(async {
                let (before_publish, mut held) = held_heartbeat();
                let guard = lease(&realms_root, before_publish).await;
                held.reached().await;
                (guard, held)
            });

            let in_runtime = server.handle().clone();
            let (dropped_tx, dropped) = std::sync::mpsc::channel();
            let dropping = std::thread::spawn(move || {
                let _in_runtime = in_runtime.enter();
                drop(guard);
                let _ = dropped_tx.send(());
            });
            assert!(
                dropped.recv_timeout(Duration::from_mins(1)).is_ok(),
                "the guard's drop returned while the heartbeat was still stuck"
            );
            dropping.join().expect("the dropping thread");
            assert!(
                !lease_path(&realms_root).exists(),
                "the dropped guard removed its lease record"
            );

            held.release();
            drop(server);
        }

        /// `shutdown()` waits for the heartbeat task, which removes the
        /// record at its end. A caller that stops waiting (its future is
        /// dropped) has still ended the lease.
        ///
        /// RED before: the shutdown had taken the task's handle out of the
        /// guard before it waited, the guard's drop then found nothing to
        /// do, and the record stayed until the task was polled again.
        #[test]
        fn a_shutdown_that_its_caller_stops_waiting_for_has_removed_the_lease_record() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let server = runtime();
            let held = server.block_on(async {
                let (before_publish, mut held) = held_heartbeat();
                let guard = lease(&realms_root, before_publish).await;
                held.reached().await;

                // The heartbeat task cannot end while its heartbeat is
                // held, so the shutdown waits for it.
                let mut shutdown = Box::pin(guard.shutdown());
                let waiting = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(shutdown.as_mut().poll(cx).is_pending())
                })
                .await;
                assert!(waiting, "the shutdown waits for the heartbeat task");
                drop(shutdown);
                assert!(
                    !lease_path(&realms_root).exists(),
                    "the shutdown that was given up has removed the lease record"
                );
                held
            });
            held.release();
            drop(server);
            assert_eq!(
                lease_files(&realms_root),
                Vec::<String>::new(),
                "no lease record and no temporary file is left"
            );
        }

        /// The order itself: once a guard has ended, no publish step
        /// starts.
        #[test]
        fn no_publish_step_starts_after_a_guards_end() {
            let end = LeaseEnd::default();
            assert!(
                end.publish().is_some(),
                "a publish step runs while the guard holds the lease"
            );
            assert!(end.end(Duration::ZERO), "no publish step is running");
            assert!(
                end.publish().is_none(),
                "no publish step starts after the end"
            );
        }

        /// A publish step that is running when the guard ends is waited
        /// for, so the guard's removal comes after it.
        #[test]
        fn a_guards_end_waits_for_a_publish_step_that_is_running() {
            let end = Arc::new(LeaseEnd::default());
            let publishing = end.publish().expect("a publish step");

            let (ended_tx, ended) = std::sync::mpsc::channel();
            let ending = std::thread::spawn({
                let end = Arc::clone(&end);
                move || {
                    let _ = ended_tx.send(end.end(Duration::from_mins(1)));
                }
            });
            assert!(
                ended.recv_timeout(Duration::from_millis(200)).is_err(),
                "the end does not return while the publish step runs"
            );
            drop(publishing);
            assert_eq!(
                ended.recv_timeout(Duration::from_mins(1)),
                Ok(true),
                "the end returned once the publish step had finished"
            );
            ending.join().expect("the ending thread");
            assert!(end.publish().is_none());
        }

        /// The wait has a bound, and the end says that a step was still
        /// running at it.
        #[test]
        fn a_guards_end_stops_waiting_for_a_publish_step_at_its_bound() {
            let end = LeaseEnd::default();
            let _publishing = end.publish().expect("a publish step");
            let bound = Duration::from_millis(50);
            let started = std::time::Instant::now();
            assert!(
                !end.end(bound),
                "the end reports the publish step that is still running"
            );
            assert!(started.elapsed() >= bound, "the end waited for its bound");
            assert!(
                end.publish().is_none(),
                "no publish step starts after the end"
            );
        }

        /// A guard whose heartbeat is stuck inside its publish step (a
        /// filesystem that stalls) does not hang in its drop: it waits for
        /// the bound, removes the record and returns. The drop runs on a
        /// thread of its own so that a drop that hung would fail this row.
        #[test]
        fn a_lease_guards_drop_returns_at_its_bound_when_a_publish_step_is_stuck() {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let server = runtime();
            let guard = server.block_on(lease(&realms_root, |_| {}));
            let end = Arc::clone(&guard.end);
            let stuck = end.publish().expect("a publish step");

            let (dropped_tx, dropped) = std::sync::mpsc::channel();
            let started = std::time::Instant::now();
            let dropping = std::thread::spawn(move || {
                drop(guard);
                let _ = dropped_tx.send(());
            });
            assert!(
                dropped.recv_timeout(Duration::from_mins(1)).is_ok(),
                "the guard's drop returned while the publish step was still stuck"
            );
            assert!(
                started.elapsed() >= LEASE_END_PUBLISH_WAIT,
                "the drop waited for its bound first"
            );
            dropping.join().expect("the dropping thread");
            assert!(
                !lease_path(&realms_root).exists(),
                "the dropped guard removed its lease record"
            );
            drop(stuck);
        }

        /// The order through the real guard, with a heartbeat held inside
        /// its publish step: the step has started, so the guard's order
        /// counts it as running, and it has not renamed yet. The guard's
        /// drop waits for it and removes the record only after it, so the
        /// record that the rename then puts in place is removed too.
        ///
        /// Nothing here is a delay. The row waits for an event, the drop
        /// having begun its end (a flag of the order), and takes the
        /// guard's bound out of the way.
        ///
        /// It fails on both one-line ways to break the order: a publish
        /// step that gives its marker back before it renames (the first
        /// assertion), and an end that removes the record before it waits
        /// (the record is gone while the step still runs, and is back at
        /// the end).
        #[test]
        fn a_lease_guards_drop_waits_for_a_publish_step_under_way_and_removes_the_record_after_it()
        {
            let temp = tempfile::tempdir().unwrap();
            let realms_root = temp.path().join("realms");
            let server = runtime();
            let (mut guard, held) = server.block_on(async {
                let (at, mut held) = held_heartbeat_at(LeaseHeartbeatPoint::Publishing);
                let guard = lease(&realms_root, at).await;
                held.reached().await;
                (guard, held)
            });
            let end = Arc::clone(&guard.end);
            assert!(
                end.state().publishing,
                "a publish step that has not renamed yet counts as running"
            );

            // The row holds the publish step open for as long as it likes.
            guard.end_wait = Duration::from_hours(1);
            let in_runtime = server.handle().clone();
            let (dropped_tx, dropped) = std::sync::mpsc::channel();
            let dropping = std::thread::spawn(move || {
                let _in_runtime = in_runtime.enter();
                drop(guard);
                let _ = dropped_tx.send(());
            });
            let deadline = std::time::Instant::now() + Duration::from_mins(1);
            while !end.state().ended {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the guard's drop began its end"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(
                lease_path(&realms_root).exists(),
                "the record is not removed while the publish step runs"
            );
            assert!(
                dropped.try_recv().is_err(),
                "the drop does not return while the publish step runs"
            );

            held.release();
            assert!(
                dropped.recv_timeout(Duration::from_mins(1)).is_ok(),
                "the drop returned once the publish step had finished"
            );
            dropping.join().expect("the dropping thread");
            drop(server);
            assert_eq!(
                lease_files(&realms_root),
                Vec::<String>::new(),
                "the record that the publish step put in place is removed after it"
            );
        }
    }

    mod first_start_reservation {
        use super::manifest_lock::{paused_runtime, runtime};
        use super::*;

        fn candidates(a: &Path, b: &Path) -> Vec<PathBuf> {
            vec![a.to_path_buf(), b.to_path_buf()]
        }

        fn refused() -> std::io::Error {
            std::io::Error::from(std::io::ErrorKind::PermissionDenied)
        }

        fn marker_files(root: &Path) -> Vec<String> {
            let Ok(entries) = std::fs::read_dir(root) else {
                return Vec::new();
            };
            entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| cfg!(unix) || name != ".realm-mutations")
                .collect()
        }

        /// A marker that is being removed refuses a create of its name on
        /// Windows: that is a first start still under way, so the caller
        /// waits for the manifest as it does when the marker exists. The
        /// platform is a parameter, so the row runs on every host.
        #[tokio::test]
        async fn a_refused_marker_create_on_windows_is_contention_and_releases_what_was_taken() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            let mut creates = 0u32;
            let reserved = FirstStartReservation::try_acquire_with(
                &candidates(&root_a, &root_b),
                "team",
                true,
                |marker_path| {
                    creates += 1;
                    let refuse = creates > 1;
                    async move {
                        if refuse {
                            Err(refused())
                        } else {
                            create_first_start_marker(&marker_path, "team").await
                        }
                    }
                },
            )
            .await;
            assert!(
                matches!(reserved, Ok(None)),
                "a refused create is contention: {:?}",
                reserved.as_ref().err()
            );
            assert_eq!(
                creates, 2,
                "the first root's marker was taken, the second refused"
            );
            assert_eq!(
                marker_files(&root_a),
                Vec::<String>::new(),
                "the marker taken in the first root is released"
            );
            assert_eq!(marker_files(&root_b), Vec::<String>::new());
        }

        #[tokio::test]
        async fn a_refused_marker_create_off_windows_is_an_error() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            let reserved = FirstStartReservation::try_acquire_with(
                &candidates(&root_a, &root_b),
                "team",
                false,
                |_marker_path| async { Err(refused()) },
            )
            .await;
            assert!(
                matches!(
                    reserved.as_ref().err(),
                    Some(StoreError::Io(err)) if err.kind() == std::io::ErrorKind::PermissionDenied
                ),
                "a refused permission is returned as it is: {:?}",
                reserved.as_ref().err()
            );
        }

        #[tokio::test]
        async fn single_candidate_skips_reservation_entirely() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("realms");
            let pin = ensure_realm_manifest_pin_with_candidates(
                &root,
                std::slice::from_ref(&root),
                "team",
                None,
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            )
            .await
            .unwrap();
            assert_eq!(pin.realm().as_str(), "team");
            assert!(
                !tokio::fs::try_exists(&first_start_marker_path(&root, "team"))
                    .await
                    .unwrap(),
                "single-root path must not create reservation markers"
            );
        }

        #[tokio::test]
        async fn first_start_materializes_in_chosen_root_and_cleans_markers() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            let pin = ensure_realm_manifest_pin_with_candidates(
                &root_a,
                &candidates(&root_a, &root_b),
                "team",
                None,
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            )
            .await
            .unwrap();
            assert_eq!(pin.realm().as_str(), "team");
            assert!(
                tokio::fs::try_exists(&realm_paths_in(&root_a, "team").manifest_path)
                    .await
                    .unwrap()
            );
            assert!(
                !tokio::fs::try_exists(&realm_paths_in(&root_b, "team").manifest_path)
                    .await
                    .unwrap(),
                "the non-chosen candidate must not gain a manifest"
            );
            for root in [&root_a, &root_b] {
                assert!(
                    !tokio::fs::try_exists(&first_start_marker_path(root, "team"))
                        .await
                        .unwrap(),
                    "markers must be released after materialization"
                );
            }
        }

        #[tokio::test]
        async fn realm_materialized_under_other_candidate_is_a_typed_refusal() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            // Simulate the race: after this surface resolved root_a, a
            // concurrent first start materialized the realm under root_b.
            ensure_realm_manifest_in(
                &root_b,
                "team",
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            )
            .await
            .unwrap();
            let err = ensure_realm_manifest_pin_with_candidates(
                &root_a,
                &candidates(&root_a, &root_b),
                "team",
                None,
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            )
            .await
            .unwrap_err();
            match &err {
                RealmFirstStartError::MaterializedElsewhere {
                    realm_id,
                    requested_root,
                    existing_root,
                } => {
                    assert_eq!(realm_id, "team");
                    assert_eq!(requested_root, &root_a);
                    assert_eq!(existing_root, &root_b);
                }
                other => panic!("wrong error: {other}"),
            }
            assert!(
                !tokio::fs::try_exists(&realm_paths_in(&root_a, "team").manifest_path)
                    .await
                    .unwrap(),
                "the refusal must not manufacture a twin"
            );
        }

        #[tokio::test]
        async fn concurrent_first_starts_with_different_defaults_converge_on_one_root() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            let mut handles = Vec::new();
            for idx in 0..16 {
                let (chosen, other) = if idx % 2 == 0 {
                    (root_a.clone(), root_b.clone())
                } else {
                    (root_b.clone(), root_a.clone())
                };
                handles.push(tokio::spawn(async move {
                    ensure_realm_manifest_pin_with_candidates(
                        &chosen,
                        &[chosen.clone(), other],
                        "team",
                        None,
                        Some(supported_backend()),
                        Some(RealmOrigin::Explicit),
                    )
                    .await
                }));
            }
            let mut ok = 0usize;
            for handle in handles {
                match handle.await.unwrap() {
                    Ok(pin) => {
                        assert_eq!(pin.realm().as_str(), "team");
                        ok += 1;
                    }
                    Err(RealmFirstStartError::MaterializedElsewhere { .. }) => {}
                    // Bounded-wait contention is a legal (rare) outcome when
                    // the scheduler starves a loser past the deadline.
                    Err(RealmFirstStartError::Contention { .. }) => {}
                    Err(other) => panic!("unexpected error: {other}"),
                }
            }
            assert!(ok >= 1, "at least the winner must open the realm");
            let in_a = tokio::fs::try_exists(&realm_paths_in(&root_a, "team").manifest_path)
                .await
                .unwrap();
            let in_b = tokio::fs::try_exists(&realm_paths_in(&root_b, "team").manifest_path)
                .await
                .unwrap();
            assert!(
                in_a != in_b,
                "exactly one candidate root may materialize the realm (a: {in_a}, b: {in_b})"
            );
        }

        #[tokio::test]
        async fn stale_marker_from_crashed_first_start_is_taken_over() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            tokio::fs::create_dir_all(&root_b).await.unwrap();
            // A crashed first start left a marker older than the stale TTL.
            let stale = FirstStartMarker {
                generation: None,
                realm_id: "team".to_string(),
                pid: 0,
                created_at_unix: now_unix_secs()
                    .saturating_sub(MANIFEST_LOCK_STALE_AFTER.as_secs() + 5),
            };
            tokio::fs::write(
                first_start_marker_path(&root_b, "team"),
                serde_json::to_vec(&stale).unwrap(),
            )
            .await
            .unwrap();
            let pin = ensure_realm_manifest_pin_with_candidates(
                &root_a,
                &candidates(&root_a, &root_b),
                "team",
                None,
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            )
            .await
            .expect("stale markers must not brick the realm");
            assert_eq!(pin.realm().as_str(), "team");
            assert!(
                !tokio::fs::try_exists(&first_start_marker_path(&root_b, "team"))
                    .await
                    .unwrap(),
                "the stale marker must be gone after takeover"
            );
        }

        // Paused clock: the bounded wait elapses virtually instead of
        // stalling the lane for the full 5s reservation timeout.
        #[tokio::test(start_paused = true)]
        async fn fresh_foreign_marker_bounded_waits_then_fails_typed() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            tokio::fs::create_dir_all(&root_b).await.unwrap();
            // A live (fresh) reservation held by someone who never
            // materializes: the loser must fail typed, not guess a root.
            let fresh = FirstStartMarker {
                generation: None,
                realm_id: "team".to_string(),
                pid: 0,
                created_at_unix: now_unix_secs(),
            };
            tokio::fs::write(
                first_start_marker_path(&root_b, "team"),
                serde_json::to_vec(&fresh).unwrap(),
            )
            .await
            .unwrap();
            let err = ensure_realm_manifest_pin_with_candidates(
                &root_a,
                &candidates(&root_a, &root_b),
                "team",
                None,
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            )
            .await
            .unwrap_err();
            assert!(
                matches!(err, RealmFirstStartError::Contention { ref realm_id } if realm_id == "team"),
                "expected typed contention, got: {err}"
            );
            assert!(
                !tokio::fs::try_exists(&realm_paths_in(&root_a, "team").manifest_path)
                    .await
                    .unwrap(),
                "an ambiguous reservation must not materialize"
            );
        }

        #[tokio::test]
        async fn foreign_identity_directory_in_other_candidate_does_not_block() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            // root_b holds realm `a.b`, whose directory aliases `a_b`'s.
            ensure_realm_manifest_in(
                &root_b,
                "a.b",
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            )
            .await
            .unwrap();
            // First-starting `a_b` under root_a is a different realm: the
            // aliased directory in the other candidate is not "materialized
            // elsewhere" (identity-colliding *routing* is refused earlier,
            // at resolution).
            let pin = ensure_realm_manifest_pin_with_candidates(
                &root_a,
                &candidates(&root_a, &root_b),
                "a_b",
                None,
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            )
            .await
            .unwrap();
            assert_eq!(pin.realm().as_str(), "a_b");
        }

        fn markers_left(roots: &[&Path], realm_id: &str) -> Vec<PathBuf> {
            roots
                .iter()
                .map(|root| first_start_marker_path(root, realm_id))
                .filter(|marker| marker.exists())
                .collect()
        }

        /// The next command's first start, in a runtime of its own with a
        /// paused clock: it must reserve on its first attempt (no retry
        /// delay elapsed) and materialize the realm.
        fn the_next_first_start_reserves_at_once(root_a: &Path, root_b: &Path) {
            paused_runtime().block_on(async {
                let started = Instant::now();
                let opened = ensure_realm_manifest_pin_with_candidates(
                    root_a,
                    &candidates(root_a, root_b),
                    "team",
                    None,
                    Some(supported_backend()),
                    Some(RealmOrigin::Explicit),
                )
                .await;
                assert!(
                    opened.is_ok(),
                    "the next first start reserves and materializes: {opened:?}"
                );
                assert_eq!(
                    started.elapsed(),
                    Duration::ZERO,
                    "the next first start did not wait for the reservation"
                );
            });
            assert_eq!(
                markers_left(&[root_a, root_b], "team"),
                Vec::<PathBuf>::new(),
                "no first start left a marker"
            );
        }

        /// A first start that fails while it holds markers (here: the
        /// second candidate root cannot be created, after the first root's
        /// marker was written) has released them when it returns, also when
        /// its runtime is dropped right after, as a command's is.
        ///
        /// RED before: the reservation removed the markers of such an early
        /// return on tasks it spawned at drop and did not await. The dropped
        /// runtime never polled them, the marker stayed, and the next first
        /// start of the realm failed with `Contention` until the marker was
        /// thirty seconds old.
        #[cfg(unix)]
        #[test]
        fn a_first_start_that_failed_under_its_reservation_leaves_no_marker() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            // A dangling link in the second candidate's place: nothing is
            // found under it, and it cannot be created as a directory.
            std::os::unix::fs::symlink(temp.path().join("absent"), &root_b)
                .expect("a dangling link");

            let first_command = runtime();
            let failed = first_command.block_on(ensure_realm_manifest_pin_with_candidates(
                &root_a,
                &candidates(&root_a, &root_b),
                "team",
                None,
                Some(supported_backend()),
                Some(RealmOrigin::Explicit),
            ));
            assert!(
                matches!(failed, Err(RealmFirstStartError::Store(StoreError::Io(_)))),
                "the first start fails on the second candidate root: {failed:?}"
            );
            drop(first_command);

            // The operator repairs the second candidate root and runs the
            // next command.
            std::fs::remove_file(&root_b).expect("the dangling link is removed");
            the_next_first_start_reserves_at_once(&root_a, &root_b);
        }

        /// A first start that is cancelled while it holds its markers (here:
        /// a caller's timeout fires while it waits behind a manifest lock
        /// file a killed process left) has released them, also when its
        /// runtime is dropped right after.
        ///
        /// RED before, for the same reason as the row above.
        #[test]
        fn a_cancelled_first_start_leaves_no_marker() {
            let temp = tempfile::tempdir().unwrap();
            let root_a = temp.path().join("a");
            let root_b = temp.path().join("b");
            let leftover_lock = realm_paths_in(&root_a, "team")
                .root
                .join(".realm_manifest.lock");
            std::fs::create_dir_all(leftover_lock.parent().expect("the realm directory"))
                .expect("the realm directory");
            std::fs::write(&leftover_lock, b"realm-manifest-lock").expect("a leftover lock file");

            let first_command = paused_runtime();
            let cancelled = first_command.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(1),
                    ensure_realm_manifest_pin_with_candidates(
                        &root_a,
                        &candidates(&root_a, &root_b),
                        "team",
                        None,
                        Some(supported_backend()),
                        Some(RealmOrigin::Explicit),
                    ),
                )
                .await
            });
            assert!(
                cancelled.is_err(),
                "the caller's timeout cancels the first start while it holds its markers"
            );
            drop(first_command);

            // The leftover manifest lock is gone (aged out, or removed), and
            // the next command runs.
            std::fs::remove_file(&leftover_lock).expect("the leftover lock file is removed");
            the_next_first_start_reserves_at_once(&root_a, &root_b);
        }
    }

    #[test]
    fn global_realm_config_doc_routes_to_the_injected_global_doc() {
        // Empty catalog: path routing does not consult model data.
        let catalog = meerkat_core::ModelCatalog {
            entries: &[],
            capabilities: &[],
            provider_defaults: &[],
            image_generation_models: &[],
            providers: &[],
            default_models: &[],
            image_generation_defaults: &[],
            global_default_model: "",
            provider_priority: &[],
        };
        let source = FilesystemRealmConfigSource::new(
            "/state/realms",
            "/home/user/.rkat/config.toml",
            catalog,
        );
        let global = meerkat_core::connection::RealmId::global();
        assert_eq!(
            source.config_doc_path(&global),
            PathBuf::from("/home/user/.rkat/config.toml"),
            "the reserved global realm's doc must resolve through the \
             user-global root regardless of the state root"
        );
        let team = meerkat_core::connection::RealmId::parse("team").unwrap();
        assert_eq!(
            source.config_doc_path(&team),
            realm_paths_in(Path::new("/state/realms"), "team").config_path,
        );
    }

    #[test]
    fn realm_paths_own_the_canonical_jobs_database() {
        let paths = realm_paths_in(Path::new("/state/realms"), "team");
        assert_eq!(
            paths.jobs_sqlite_path,
            PathBuf::from("/state/realms/team/jobs.sqlite3")
        );
    }

    #[tokio::test]
    async fn lease_stale_records_are_cleaned_up() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "lease-stale";
        let paths = realm_paths_in(&realms_root, realm_id);
        let lease_dir = realm_lease_dir(&paths);
        tokio::fs::create_dir_all(&lease_dir).await.unwrap();

        let stale = RealmLeaseRecord {
            realm_id: realm_id.to_string(),
            instance_id: "stale-instance".to_string(),
            surface: "rpc".to_string(),
            pid: 1,
            started_at: 1,
            heartbeat_at: now_unix_secs().saturating_sub(REALM_LEASE_STALE_TTL_SECS + 1),
        };
        let stale_path = lease_dir.join("stale-instance.json");
        write_lease_record(&stale_path, &stale).await.unwrap();

        let status = inspect_realm_leases_in(&realms_root, realm_id, true)
            .await
            .unwrap();
        assert!(status.active.is_empty());
        assert_eq!(status.stale.len(), 1);
        assert!(status.unparseable.is_empty());
        assert!(!tokio::fs::try_exists(&stale_path).await.unwrap());
    }

    #[tokio::test]
    async fn lease_unparseable_is_recorded_and_not_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "lease-corrupt";
        let paths = realm_paths_in(&realms_root, realm_id);
        let lease_dir = realm_lease_dir(&paths);
        tokio::fs::create_dir_all(&lease_dir).await.unwrap();

        // A corrupt lease (e.g. a heartbeat write caught mid-rename) is an
        // unknown-state datum -- not proof of absence.
        let corrupt_path = lease_dir.join("corrupt-instance.json");
        tokio::fs::write(&corrupt_path, b"{ not json")
            .await
            .unwrap();

        // cleanup_stale=true is what every destructive/listing caller passes.
        let status = inspect_realm_leases_in(&realms_root, realm_id, true)
            .await
            .unwrap();
        assert!(status.active.is_empty());
        assert!(status.stale.is_empty());
        assert_eq!(status.unparseable.len(), 1);
        // The corrupt file must NOT be auto-deleted even under cleanup_stale=true.
        assert!(tokio::fs::try_exists(&corrupt_path).await.unwrap());
        assert!(status.blocks_destructive_prune());
    }

    #[test]
    fn blocks_destructive_prune_true_when_only_unparseable() {
        let status = RealmLeaseStatus {
            active: Vec::new(),
            stale: Vec::new(),
            unparseable: vec![PathBuf::from("/tmp/corrupt.json")],
        };
        assert!(status.blocks_destructive_prune());

        let empty = RealmLeaseStatus::default();
        assert!(!empty.blocks_destructive_prune());
    }

    #[tokio::test]
    async fn lease_guard_heartbeats_and_shutdown_clears() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "lease-live";

        let guard = start_realm_lease_in(&realms_root, realm_id, Some("live"), "rpc")
            .await
            .unwrap();
        let status = inspect_realm_leases_in(&realms_root, realm_id, true)
            .await
            .unwrap();
        assert_eq!(status.active.len(), 1);
        assert_eq!(status.active[0].instance_id, "live");

        guard.shutdown().await;
        tokio::time::sleep(Duration::from_millis(20)).await;

        let after = inspect_realm_leases_in(&realms_root, realm_id, true)
            .await
            .unwrap();
        assert!(after.active.is_empty());
    }

    #[tokio::test]
    async fn lease_guard_drop_cleans_up_without_explicit_shutdown() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "lease-drop";

        let guard = start_realm_lease_in(&realms_root, realm_id, Some("drop"), "rpc")
            .await
            .unwrap();
        let lease_path = guard.lease_path().to_path_buf();
        drop(guard);

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if !tokio::fs::try_exists(&lease_path).await.unwrap() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "lease file remained after guard drop: {}",
            lease_path.display()
        );
    }

    async fn raw_manifest(realms_root: &Path, realm_id: &str) -> serde_json::Value {
        let bytes = tokio::fs::read(realm_paths_in(realms_root, realm_id).manifest_path)
            .await
            .expect("manifest");
        serde_json::from_slice(&bytes).expect("json")
    }

    #[tokio::test]
    async fn governance_is_selected_explicitly_and_read_back_by_every_reader() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "governed";

        assert_eq!(
            read_realm_posture_in(&realms_root, realm_id).await.unwrap(),
            RealmPosture::NotMaterialized
        );
        assert!(matches!(
            govern_realm_in(&realms_root, realm_id).await,
            Err(StoreError::RealmNotMaterialized { .. })
        ));
        assert!(
            !tokio::fs::try_exists(realm_paths_in(&realms_root, realm_id).manifest_path)
                .await
                .unwrap(),
            "selecting governance never creates a realm"
        );

        let created = ensure_realm_manifest_in(
            &realms_root,
            realm_id,
            Some(supported_backend()),
            Some(RealmOrigin::Explicit),
        )
        .await
        .unwrap();
        assert_eq!(created.governance, None);
        assert_eq!(
            read_realm_posture_in(&realms_root, realm_id).await.unwrap(),
            RealmPosture::Ungoverned
        );
        // A grant-owner store never selects a posture.
        let store = realm_paths_in(&realms_root, realm_id)
            .root
            .join("authorization/grant-owner.jsonl");
        tokio::fs::create_dir_all(store.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&store, b"{}\n").await.unwrap();
        assert_eq!(
            read_realm_posture_in(&realms_root, realm_id).await.unwrap(),
            RealmPosture::Ungoverned
        );

        let governed = govern_realm_in(&realms_root, realm_id).await.unwrap();
        assert_eq!(governed.governance(), Some(RealmGovernance::Governed));
        let raw = raw_manifest(&realms_root, realm_id).await;
        assert_eq!(raw["governance"], "governed");
        assert_eq!(raw["manifest_format"], GOVERNED_MANIFEST_FORMAT);
        assert_eq!(raw["backend"], supported_backend().as_str());
        assert_eq!(raw["created_at"], created.created_at.as_str());

        // Every reader carries it; reopening never downgrades it.
        assert_eq!(
            read_realm_posture_in(&realms_root, realm_id).await.unwrap(),
            RealmPosture::Governed
        );
        let reopened = ensure_realm_manifest_in(&realms_root, realm_id, None, None)
            .await
            .unwrap();
        assert_eq!(reopened.governance, Some(RealmGovernance::Governed));
        assert_eq!(reopened.backend, created.backend);
        assert_eq!(
            read_realm_manifest_pin(&realm_paths_in(&realms_root, realm_id).manifest_path)
                .unwrap()
                .governance(),
            Some(RealmGovernance::Governed)
        );
        assert_eq!(
            raw_manifest(&realms_root, realm_id).await,
            raw,
            "opening rewrites nothing"
        );

        // Selecting it again is a no-op.
        govern_realm_in(&realms_root, realm_id).await.unwrap();
        assert_eq!(raw_manifest(&realms_root, realm_id).await, raw);
    }

    #[tokio::test]
    async fn an_older_reader_refuses_a_governed_realm_typed() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "older-reader";
        ensure_realm_manifest_in(&realms_root, realm_id, Some(supported_backend()), None)
            .await
            .unwrap();
        govern_realm_in(&realms_root, realm_id).await.unwrap();
        // A format-2 reader (the previous SUPPORTED_MANIFEST_FORMAT) applies
        // the same ceiling check every reader since rkat 0.8.4 has.
        let raw = raw_manifest(&realms_root, realm_id).await;
        let found = raw["manifest_format"].as_u64().unwrap();
        assert!(found > 2, "a format-2 reader refuses format {found}");
    }

    #[tokio::test]
    async fn unknown_or_inconsistent_posture_is_refused_never_ungoverned() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "refused";
        let paths = realm_paths_in(&realms_root, realm_id);
        tokio::fs::create_dir_all(&paths.root).await.unwrap();
        let write = |value: serde_json::Value| {
            let path = paths.manifest_path.clone();
            async move { tokio::fs::write(path, value.to_string()).await.unwrap() }
        };

        write(serde_json::json!({
            "realm_id": realm_id, "backend": "sqlite", "created_at": "0",
            "manifest_format": 3, "governance": "something_newer",
        }))
        .await;
        assert!(matches!(
            read_realm_posture_in(&realms_root, realm_id).await,
            Err(StoreError::Serialization(_))
        ));
        write(serde_json::json!({
            "realm_id": realm_id, "backend": "sqlite", "created_at": "0",
            "manifest_format": 2, "governance": "governed",
        }))
        .await;
        assert!(matches!(
            read_realm_posture_in(&realms_root, realm_id).await,
            Err(StoreError::InvalidRealmGovernance { .. })
        ));
        write(serde_json::json!({
            "realm_id": realm_id, "backend": "sqlite", "created_at": "0",
            "manifest_format": 3,
        }))
        .await;
        assert!(matches!(
            read_realm_posture_in(&realms_root, realm_id).await,
            Err(StoreError::InvalidRealmGovernance { .. })
        ));
        write(serde_json::json!({
            "realm_id": realm_id, "backend": "sqlite", "created_at": "0",
            "manifest_format": SUPPORTED_MANIFEST_FORMAT + 1, "governance": "governed",
        }))
        .await;
        assert!(matches!(
            read_realm_posture_in(&realms_root, realm_id).await,
            Err(StoreError::ManifestFromTheFuture { .. })
        ));
        assert!(matches!(
            govern_realm_in(&realms_root, realm_id).await,
            Err(StoreError::ManifestFromTheFuture { .. })
        ));
        tokio::fs::write(&paths.manifest_path, b"{ not json")
            .await
            .unwrap();
        assert!(read_realm_posture_in(&realms_root, realm_id).await.is_err());
        assert!(govern_realm_in(&realms_root, realm_id).await.is_err());
        assert_eq!(
            tokio::fs::read(&paths.manifest_path).await.unwrap(),
            b"{ not json",
            "a refused selection leaves the manifest unchanged"
        );
    }

    #[tokio::test]
    async fn an_external_provider_realm_keeps_its_pin_when_governed() {
        let temp = tempfile::tempdir().unwrap();
        let realms_root = temp.path().join("realms");
        let realm_id = "provider-governed";
        let pin =
            ensure_realm_manifest_pin_in(&realms_root, realm_id, Some("bigquery"), None, None)
                .await
                .unwrap();
        assert_eq!(pin.governance(), None);
        let governed = govern_realm_in(&realms_root, realm_id).await.unwrap();
        assert_eq!(governed.provider_name(), Some("bigquery"));
        assert_eq!(governed.governance(), Some(RealmGovernance::Governed));
        let reopened =
            ensure_realm_manifest_pin_in(&realms_root, realm_id, Some("bigquery"), None, None)
                .await
                .unwrap();
        assert_eq!(reopened.governance(), Some(RealmGovernance::Governed));
        assert_eq!(
            read_realm_posture_in(&realms_root, realm_id).await.unwrap(),
            RealmPosture::Governed
        );
        let raw = raw_manifest(&realms_root, realm_id).await;
        assert_eq!(raw["backend"], "external:bigquery");
    }

    /// A realm file write the operating system refuses (a file size limit, a
    /// quota, a full filesystem that allocates at write time, an I/O error)
    /// fails, and publishes nothing: the file it would replace stays as it
    /// was, and the failed call leaves no file of its own behind.
    ///
    /// RED before, for every row: the writers wrote through tokio's `File`
    /// and synced without a flush. `sync_all` waits for the write but keeps
    /// its error for the next write or flush, so the refused write went
    /// unseen and the call returned `Ok` with an EMPTY file in place.
    #[cfg(unix)]
    mod refused_writes {
        use super::*;
        use crate::refused_writes_test_support::{files_under, runtime, with_writes_refused};

        const REALM: &str = "team";

        /// Run `future` to its end, then wait (bounded) until the manifest
        /// lock of the realm under `root` is gone. A lock guard removes its
        /// file when it drops, so the lock is gone when `future` returns
        /// and the wait ends at once; the rows below list the realm's
        /// files and must not see a lock file.
        fn settled<T>(root: &Path, future: impl std::future::Future<Output = T>) -> T {
            runtime().block_on(async {
                let output = future.await;
                let lock = realm_paths_in(root, REALM)
                    .root
                    .join(".realm_manifest.lock");
                let deadline = Instant::now() + Duration::from_secs(5);
                while lock.exists() && Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                output
            })
        }

        fn lease(heartbeat_at: u64) -> RealmLeaseRecord {
            RealmLeaseRecord {
                realm_id: REALM.to_string(),
                instance_id: "instance".to_string(),
                surface: "rpc".to_string(),
                pid: 7,
                started_at: 1,
                heartbeat_at,
            }
        }

        #[test]
        fn a_refused_write_fails_the_manifest_replace_and_keeps_the_manifest() {
            with_writes_refused(
                module_path!(),
                "a_refused_write_fails_the_manifest_replace_and_keeps_the_manifest",
                |root| {
                    settled(root, ensure_realm_manifest_in(root, REALM, None, None))
                        .expect("the realm");
                    std::fs::read(realm_paths_in(root, REALM).manifest_path).expect("the manifest")
                },
                |root| {
                    let paths = realm_paths_in(root, REALM);
                    let replaced = runtime().block_on(write_manifest_payload_atomically(
                        &paths,
                        b"{\"replacement\":true}".to_vec(),
                    ));
                    assert!(
                        matches!(replaced, Err(StoreError::Io(_))),
                        "the refused write fails the replace: {replaced:?}"
                    );
                    assert_eq!(
                        files_under(&paths.root),
                        ["realm_manifest.json"],
                        "the failed replace leaves no temporary file"
                    );
                },
                |root, before| {
                    let paths = realm_paths_in(root, REALM);
                    assert_eq!(
                        std::fs::read(&paths.manifest_path).expect("the manifest"),
                        before,
                        "the manifest is byte-identical"
                    );
                    assert_eq!(files_under(&paths.root), ["realm_manifest.json"]);
                },
            );
        }

        /// The realm is not left unreadable: no manifest is published, so the
        /// next open, once writes work, creates it.
        #[test]
        fn a_refused_write_fails_the_first_open_and_publishes_no_manifest() {
            with_writes_refused(
                module_path!(),
                "a_refused_write_fails_the_first_open_and_publishes_no_manifest",
                |_root| (),
                |root| {
                    let opened = settled(root, ensure_realm_manifest_in(root, REALM, None, None));
                    assert!(
                        matches!(opened, Err(StoreError::Io(_))),
                        "the refused write fails the first open: {opened:?}"
                    );
                    assert_eq!(
                        files_under(&realm_paths_in(root, REALM).root),
                        Vec::<String>::new(),
                        "no manifest, no temporary file and no lock file"
                    );
                },
                |root, ()| {
                    assert_eq!(
                        files_under(&realm_paths_in(root, REALM).root),
                        Vec::<String>::new()
                    );
                    let manifest = runtime()
                        .block_on(ensure_realm_manifest_in(root, REALM, None, None))
                        .expect("the realm opens once writes work");
                    assert_eq!(manifest.realm.as_str(), REALM);
                },
            );
        }

        #[test]
        fn a_refused_write_fails_governing_a_realm_and_keeps_its_manifest() {
            with_writes_refused(
                module_path!(),
                "a_refused_write_fails_governing_a_realm_and_keeps_its_manifest",
                |root| {
                    settled(root, ensure_realm_manifest_in(root, REALM, None, None))
                        .expect("the realm");
                    std::fs::read(realm_paths_in(root, REALM).manifest_path).expect("the manifest")
                },
                |root| {
                    let governed = settled(root, govern_realm_in(root, REALM));
                    assert!(
                        matches!(governed, Err(StoreError::Io(_))),
                        "the refused write fails the selection: {governed:?}"
                    );
                    assert_eq!(
                        files_under(&realm_paths_in(root, REALM).root),
                        ["realm_manifest.json"]
                    );
                },
                |root, before| {
                    let paths = realm_paths_in(root, REALM);
                    assert_eq!(
                        std::fs::read(&paths.manifest_path).expect("the manifest"),
                        before,
                        "the manifest is byte-identical"
                    );
                    let runtime = runtime();
                    assert_eq!(
                        runtime
                            .block_on(read_realm_posture_in(root, REALM))
                            .expect("the posture"),
                        RealmPosture::Ungoverned
                    );
                    runtime
                        .block_on(govern_realm_in(root, REALM))
                        .expect("the selection once writes work");
                },
            );
        }

        #[test]
        fn a_refused_write_fails_the_lease_write_and_keeps_the_lease_record() {
            fn lease_path(root: &Path) -> PathBuf {
                realm_lease_dir(&realm_paths_in(root, REALM)).join("instance.json")
            }
            with_writes_refused(
                module_path!(),
                "a_refused_write_fails_the_lease_write_and_keeps_the_lease_record",
                |root| {
                    runtime()
                        .block_on(write_lease_record(&lease_path(root), &lease(100)))
                        .expect("the first lease record");
                    std::fs::read(lease_path(root)).expect("the lease record")
                },
                |root| {
                    let written =
                        runtime().block_on(write_lease_record(&lease_path(root), &lease(200)));
                    assert!(
                        matches!(written, Err(StoreError::Io(_))),
                        "the refused write fails the lease write: {written:?}"
                    );
                    assert_eq!(
                        files_under(&realm_lease_dir(&realm_paths_in(root, REALM))),
                        ["instance.json"],
                        "the failed write leaves no temporary file"
                    );
                },
                |root, before| {
                    assert_eq!(
                        std::fs::read(lease_path(root)).expect("the lease record"),
                        before,
                        "the lease record is byte-identical"
                    );
                    assert_eq!(
                        files_under(&realm_lease_dir(&realm_paths_in(root, REALM))),
                        ["instance.json"]
                    );
                },
            );
        }

        #[test]
        fn a_refused_write_fails_the_lease_start_and_publishes_no_lease() {
            with_writes_refused(
                module_path!(),
                "a_refused_write_fails_the_lease_start_and_publishes_no_lease",
                |_root| (),
                |root| {
                    let runtime = runtime();
                    let started = runtime.block_on(start_realm_lease_in(
                        root,
                        REALM,
                        Some("instance"),
                        "rpc",
                    ));
                    let error = started.as_ref().err().map(ToString::to_string);
                    if let Ok(guard) = started {
                        runtime.block_on(guard.shutdown());
                    }
                    assert!(error.is_some(), "the refused write fails the lease start");
                    assert_eq!(
                        files_under(&realm_lease_dir(&realm_paths_in(root, REALM))),
                        Vec::<String>::new(),
                        "no lease record and no temporary file"
                    );
                },
                |root, ()| {
                    assert_eq!(
                        files_under(&realm_lease_dir(&realm_paths_in(root, REALM))),
                        Vec::<String>::new()
                    );
                },
            );
        }

        /// A holder that is alive, on a filesystem that refuses its
        /// heartbeat writes (a full disk), must not come to look gone: its
        /// last good record goes stale after the TTL, and `rkat realm
        /// delete` and `rkat realm prune`, the natural commands on a full
        /// disk, would then remove the realm under it without `--force`.
        ///
        /// The record the holder is left with here already carries a
        /// heartbeat older than the TTL: what a record reads like once the
        /// refused heartbeats have gone on for that long. Delete and prune
        /// ask exactly what `verify` asks, the lease status with stale
        /// records cleaned up, and remove the realm unless it blocks.
        #[test]
        fn a_refused_write_at_a_heartbeat_keeps_the_lease_blocking_delete_and_prune() {
            fn lease_path(root: &Path) -> PathBuf {
                realm_lease_dir(&realm_paths_in(root, REALM)).join("instance.json")
            }
            with_writes_refused(
                module_path!(),
                "a_refused_write_at_a_heartbeat_keeps_the_lease_blocking_delete_and_prune",
                |root| {
                    runtime()
                        .block_on(write_lease_record(&lease_path(root), &lease(100)))
                        .expect("the holder's last good lease record");
                },
                |root| {
                    let mut record = lease(100);
                    runtime().block_on(heartbeat_lease_record(
                        &lease_path(root),
                        &mut record,
                        &Arc::new(LeaseEnd::holding(
                            same_file::Handle::from_path(lease_path(root)).unwrap(),
                        )),
                        |_| {},
                    ));
                    assert_eq!(
                        files_under(&realm_lease_dir(&realm_paths_in(root, REALM))),
                        ["instance.json"],
                        "the refused heartbeat leaves the holder's record and no temporary file"
                    );
                },
                |root, ()| {
                    let runtime = runtime();
                    // Asked twice: the first answer must not rest on a record
                    // that the asking itself cleans up.
                    for _ in 0..2 {
                        let status = runtime
                            .block_on(inspect_realm_leases_in(root, REALM, true))
                            .expect("the lease status");
                        assert!(
                            status.blocks_destructive_prune(),
                            "a live holder whose heartbeat write was refused still blocks \
                             delete and prune: {status:?}"
                        );
                    }
                    assert!(
                        lease_path(root).exists(),
                        "the holder's record is never cleaned up as stale"
                    );

                    // The next heartbeat that succeeds restores the record.
                    let mut record = lease(100);
                    runtime.block_on(heartbeat_lease_record(
                        &lease_path(root),
                        &mut record,
                        &Arc::new(LeaseEnd::holding(
                            same_file::Handle::from_path(lease_path(root)).unwrap(),
                        )),
                        |_| {},
                    ));
                    let status = runtime
                        .block_on(inspect_realm_leases_in(root, REALM, false))
                        .expect("the lease status");
                    assert_eq!(
                        status.active.len(),
                        1,
                        "the restored record is live: {status:?}"
                    );
                    assert!(status.stale.is_empty() && status.unparseable.is_empty());
                },
            );
        }

        #[test]
        fn a_refused_write_fails_the_manifest_lock_and_leaves_no_lock_file() {
            with_writes_refused(
                module_path!(),
                "a_refused_write_fails_the_manifest_lock_and_leaves_no_lock_file",
                |_root| (),
                |root| {
                    let lock_path = root.join(".realm_manifest.lock");
                    let runtime = runtime();
                    let acquired = runtime.block_on(ManifestLockGuard::acquire(&lock_path, REALM));
                    let error = acquired.as_ref().err().map(ToString::to_string);
                    // A guard that was acquired removes its file here.
                    drop(acquired);
                    assert!(
                        error.is_some(),
                        "the refused write fails the lock acquisition"
                    );
                    assert!(
                        !lock_path.exists(),
                        "the failed acquisition leaves no lock file behind"
                    );
                },
                |root, ()| {
                    assert_eq!(files_under(root), Vec::<String>::new());
                },
            );
        }

        #[test]
        fn a_refused_write_fails_the_first_start_reservation_and_leaves_no_marker() {
            with_writes_refused(
                module_path!(),
                "a_refused_write_fails_the_first_start_reservation_and_leaves_no_marker",
                |_root| (),
                |root| {
                    let candidates = [root.join("a"), root.join("b")];
                    let opened = runtime().block_on(ensure_realm_manifest_pin_with_candidates(
                        &candidates[0],
                        &candidates,
                        REALM,
                        None,
                        None,
                        None,
                    ));
                    assert!(
                        matches!(opened, Err(RealmFirstStartError::Store(StoreError::Io(_)))),
                        "the refused write fails the first start: {opened:?}"
                    );
                    assert_eq!(
                        files_under(root),
                        Vec::<String>::new(),
                        "no marker in any candidate root, and no manifest"
                    );
                },
                |root, ()| {
                    assert_eq!(files_under(root), Vec::<String>::new());
                    let candidates = [root.join("a"), root.join("b")];
                    runtime()
                        .block_on(ensure_realm_manifest_pin_with_candidates(
                            &candidates[0],
                            &candidates,
                            REALM,
                            None,
                            None,
                            None,
                        ))
                        .expect("the first start once writes work");
                },
            );
        }
    }
}

/// Filesystem-backed [`meerkat_core::RealmConfigSource`] shared by every
/// runtime-backed surface (CLI, REST, RPC, MCP). It is the single owner of the
/// realm→config-document filesystem projection: the reserved `global` realm maps
/// to a home-rooted document (`global_doc`), every other realm to its per-realm
/// `<state_root>/<realm>/config.toml`. Returns `None` for an absent document so
/// composition never folds a `Config::default()` clobber. Surfaces inject this
/// rather than each re-deriving the mapping.
#[cfg(not(target_arch = "wasm32"))]
pub struct FilesystemRealmConfigSource {
    state_root: PathBuf,
    global_doc: PathBuf,
    catalog: meerkat_core::ModelCatalog,
}

#[cfg(not(target_arch = "wasm32"))]
impl FilesystemRealmConfigSource {
    pub fn new(
        state_root: impl Into<PathBuf>,
        global_doc: impl Into<PathBuf>,
        catalog: meerkat_core::ModelCatalog,
    ) -> Self {
        Self {
            state_root: state_root.into(),
            global_doc: global_doc.into(),
            catalog,
        }
    }

    /// The config document a realm resolves to: the reserved `global` realm
    /// maps to the injected home-rooted global doc **regardless of which
    /// state root materialized the realm**, every other realm to its
    /// per-realm `<state_root>/<realm>/config.toml`.
    ///
    /// Writers must route through this too: writing the reserved realm's
    /// doc at `<state_root>/global/config.toml` would shadow the user-global
    /// document that child realms actually inherit from.
    pub fn config_doc_path(&self, realm: &meerkat_core::connection::RealmId) -> PathBuf {
        if realm.is_global() {
            self.global_doc.clone()
        } else {
            realm_paths_in(&self.state_root, realm.as_str()).config_path
        }
    }

    /// File store for `realm`'s document when it exists, `None` when absent.
    async fn present_doc_store(
        &self,
        realm: &meerkat_core::connection::RealmId,
    ) -> Result<Option<meerkat_core::FileConfigStore>, meerkat_core::config::ConfigError> {
        let path = self.config_doc_path(realm);
        // Fail closed on an undeterminable existence probe (EACCES/ELOOP/ENOTDIR
        // on the path or an ancestor): a present-but-unstat-able config doc must
        // NOT silently drop its inherited credentials/limits from the fold — only
        // a confirmed `Ok(false)` means the doc is genuinely absent.
        match tokio::fs::try_exists(&path).await {
            Ok(true) => Ok(Some(meerkat_core::FileConfigStore::new(path, self.catalog))),
            Ok(false) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl meerkat_core::RealmConfigSource for FilesystemRealmConfigSource {
    async fn config_for_realm(
        &self,
        realm: &meerkat_core::connection::RealmId,
    ) -> Result<Option<meerkat_core::Config>, meerkat_core::config::ConfigError> {
        use meerkat_core::ConfigStore;
        // FileConfigStore::get parses the toml (logging any load warning); the
        // existence check means a present-but-absent doc never collapses to
        // Config::default().
        match self.present_doc_store(realm).await? {
            Some(store) => store.get().await.map(Some),
            None => Ok(None),
        }
    }

    async fn config_for_realm_with_warnings(
        &self,
        realm: &meerkat_core::connection::RealmId,
    ) -> Result<
        Option<(meerkat_core::Config, Vec<meerkat_core::ConfigWarning>)>,
        meerkat_core::config::ConfigError,
    > {
        use meerkat_core::ConfigStore;
        match self.present_doc_store(realm).await? {
            Some(store) => store.get_with_warnings().await.map(Some),
            None => Ok(None),
        }
    }

    async fn raw_config_for_realm(
        &self,
        realm: &meerkat_core::connection::RealmId,
    ) -> Result<Option<toml::Value>, meerkat_core::config::ConfigError> {
        // Same path resolution as `config_for_realm`; return the parsed raw TOML
        // so composition can honor presence (a child explicitly setting a scalar
        // to its struct default still wins). Absent doc -> None.
        let path = self.config_doc_path(realm);
        // Fail closed on an undeterminable existence probe (see config_for_realm):
        // only a confirmed `Ok(false)` means absent; an IO fault propagates so a
        // present-but-unreadable doc cannot silently drop its inherited presence.
        match tokio::fs::try_exists(&path).await {
            Ok(true) => {}
            Ok(false) => return Ok(None),
            Err(err) => return Err(err.into()),
        }
        let bytes = tokio::fs::read(&path).await?;
        let text = String::from_utf8(bytes)?;
        let value: toml::Value = toml::from_str(&text)?;
        Ok(Some(value))
    }

    /// `<state_root>/.realm-config.lock`: every guarded store over this
    /// state root's documents (the user document's included) holds it
    /// across its read, check and write. A host on another state root takes
    /// another lock; a write to the user document also composes each realm
    /// it states as if that realm had no document, so none of its checks
    /// depends on a document only another state root holds.
    fn composition_lock_path(&self) -> Option<PathBuf> {
        Some(self.state_root.join(REALM_CONFIG_LOCK_FILE))
    }
}

/// The composition lock file at the root of a realm state root
/// ([`meerkat_core::RealmConfigSource::composition_lock_path`]).
#[cfg(not(target_arch = "wasm32"))]
const REALM_CONFIG_LOCK_FILE: &str = ".realm-config.lock";
