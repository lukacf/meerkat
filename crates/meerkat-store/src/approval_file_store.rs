//! File-backed approval store.

use meerkat_core::{ApprovalId, ApprovalRecord, ApprovalStore, ApprovalStoreError};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, serde::Serialize, serde::Deserialize, Default)]
struct ApprovalStoreFile {
    approvals: Vec<ApprovalRecord>,
}

/// Small JSON-file approval store for realm-backed runtimes.
///
/// This store owns persistence mechanics only. `ApprovalService` remains the
/// owner of status transitions and writes complete records through this store.
/// Every write holds an exclusive OS lock on a stable sidecar (`<path>.lock`)
/// for its read, compare and replace, so every instance and process on the
/// same path shares one conditional commit domain. A held lock is reported as
/// contention and never waited for (the lock proves no waiting on another
/// owner, not bounded filesystem latency); the file is replaced by rename, so
/// a reader never sees a partial write.
///
/// Write outcomes are classified by what is known about commitment: any
/// failure before the rename (lock, read, compare, serialize, temporary
/// file and its fsync) committed nothing; a failed rename, or a failed
/// fsync of the parent directory after it, is reported as an unknown
/// commit, because the replacement may or may not be durable.
///
/// Durability (Unix): the temporary file is fsynced before the rename and the
/// parent directory after it, so a returned success survives a crash. Before
/// the rename a commit leaves an on-disk marker (`<path>.unsynced`) that only
/// a completed barrier removes. Every read takes the shared store lock
/// without waiting (a held lock is contention), except that the first
/// `load_all` after open serves the history read under the open lock (any
/// `get` or write first discards it). Every
/// read, write and open by any instance or process that finds the marker
/// first re-establishes both barriers or reports the store unavailable, so
/// visible but unsynced bytes are never served as committed. Opening a
/// store that holds a record runs the barriers before accepting its history,
/// which also covers a crash between the rename and its directory sync. On
/// platforms without a directory barrier the store refuses to open rather
/// than claim durability. A failed first create can leave an empty store
/// file, which holds no approval.
///
/// The path (Unix): the entries that lead to the store are made durable by
/// a walk from the filesystem root down, at the open that creates the store
/// and at every open of a store that holds a record or has a marker beside
/// it. A store file that holds no record and has no marker owes no barrier:
/// it was published behind a walk and both barriers when it was created,
/// and a record is only ever added or replaced, never removed, so it does
/// not stand for a store that held records. Such a store is opened without
/// a sync call. Its open still resolves the path and opens every directory
/// of it, so a path this process cannot use is reported when the store is
/// opened. Its instance then makes the walk once, before its first commit
/// and before the first record or unfinished commit of another owner that
/// it serves or settles: no record is acknowledged or served by an instance
/// that has not made its own path to the store durable.
///
/// Privacy (Unix): the store creates every file owner-only (0600), which no
/// process umask widens, for consumers that require private files. A commit
/// creates its temporary file and its marker new, never reusing a leftover,
/// so the store file its rename publishes is private, and a store file an
/// older version left readable by others is replaced by a private one on
/// the next commit. An existing lock file is tightened on its own inode,
/// never replaced, since its holders lock that inode.
#[derive(Debug)]
pub struct FileApprovalStore {
    path: PathBuf,
    lock_path: PathBuf,
    marker_path: PathBuf,
    sync: Arc<dyn DurableSync>,
    /// The history read under the open lock. The first `load_all` serves it
    /// as a read taken at open, so constructing a service right after open
    /// never contends with another owner's commit; this instance's own write
    /// discards it. Every later read is a locked read.
    opened: std::sync::Mutex<Option<Vec<ApprovalRecord>>>,
    /// Whether this instance has made the path to the store durable: at its
    /// open, unless the store was settled without a record then, or before
    /// the first record it commits, serves or settles.
    chain_established: std::sync::atomic::AtomicBool,
}

/// The durability barriers of the store. Production uses the filesystem;
/// tests substitute a counted or failing fake.
trait DurableSync: Send + Sync + std::fmt::Debug {
    /// Whether this platform has a directory barrier at all. Every open
    /// asks, also the open of a store that owes no barrier then, so that a
    /// store that could never make a record durable refuses to open.
    fn directory_barrier(&self) -> std::io::Result<()> {
        Ok(())
    }
    /// Open a directory of the path without syncing it. An open that owes
    /// no barrier still does this for every directory of the path, so that
    /// a path this process cannot use is reported when the store is opened.
    fn open_dir(&self, _dir: &Path) -> std::io::Result<()> {
        Ok(())
    }
    /// Flush the written temporary file's data and metadata.
    fn sync_file(&self, file: &File) -> std::io::Result<()>;
    /// Make the rename into this directory durable.
    fn sync_dir(&self, dir: &Path) -> std::io::Result<()>;
}

#[derive(Debug)]
struct FilesystemSync;

impl DurableSync for FilesystemSync {
    /// Directory handles cannot be fsynced through the standard library on
    /// this platform, so the barrier is unavailable rather than assumed.
    #[cfg(not(unix))]
    fn directory_barrier(&self) -> std::io::Result<()> {
        Err(directory_barrier_unavailable())
    }

    #[cfg(unix)]
    fn open_dir(&self, dir: &Path) -> std::io::Result<()> {
        File::open(dir).map(drop)
    }

    #[cfg(not(unix))]
    fn open_dir(&self, _dir: &Path) -> std::io::Result<()> {
        Err(directory_barrier_unavailable())
    }

    fn sync_file(&self, file: &File) -> std::io::Result<()> {
        file.sync_all()
    }

    #[cfg(unix)]
    fn sync_dir(&self, dir: &Path) -> std::io::Result<()> {
        File::open(dir)?.sync_all()
    }

    #[cfg(not(unix))]
    fn sync_dir(&self, _dir: &Path) -> std::io::Result<()> {
        Err(directory_barrier_unavailable())
    }
}

#[cfg(not(unix))]
fn directory_barrier_unavailable() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "directory durability barrier is unavailable on this platform",
    )
}

/// Exclusive hold on the store's lock sidecar; released on drop.
struct StoreLock(File);

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Owner-only permission bits of every file the store creates (Unix).
#[cfg(unix)]
const PRIVATE_MODE: u32 = 0o600;

/// Open the lock sidecar, created owner-only on Unix whatever the umask.
/// An existing lock file keeps the mode it was created with (an older
/// version took the umask's), so it is tightened on the same inode: owners
/// already holding the lock hold that inode, and a replacement would end
/// their mutual exclusion with this store. The lock carries no data and
/// its mutual exclusion does not depend on its mode, so a tightening the
/// filesystem refuses (another user's lock file) fails open: the lock is
/// used as it is and the store stays available.
#[cfg(unix)]
fn open_lock_file(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(PRIVATE_MODE)
        .open(path)?;
    if let Err(error) = make_private_in_place(&lock) {
        tracing::warn!(
            path = %path.display(),
            error = %error,
            "approval file store lock file keeps group or other permissions"
        );
    }
    Ok(lock)
}

/// Open the lock sidecar, as the platform creates files.
#[cfg(not(unix))]
fn open_lock_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

/// Make an open file owner-only, on its own inode, when it grants group or
/// other any permission.
#[cfg(unix)]
fn make_private_in_place(file: &File) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        file.set_permissions(std::fs::Permissions::from_mode(PRIVATE_MODE))?;
    }
    Ok(())
}

/// Create a file of one commit (its temporary file or its marker) new and
/// owner-only on Unix whatever the umask. A leftover of an earlier commit
/// (a crash, a failed commit, or an older version) would keep its own mode
/// and links if it were reopened, so it is removed first and the file is
/// created exclusively: what the rename publishes is always this commit's
/// own private file. Callers hold the exclusive store lock, so no reader
/// observes the name in between.
#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_MODE)
        .open(path)
}

/// Create a file of one commit, as the platform creates files.
#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<File> {
    File::create(path)
}

impl FileApprovalStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, ApprovalStoreError> {
        Self::open_with_sync(path.into(), Arc::new(FilesystemSync))
    }

    fn open_with_sync(
        path: PathBuf,
        sync: Arc<dyn DurableSync>,
    ) -> Result<Self, ApprovalStoreError> {
        let mut lock_name = path.clone().into_os_string();
        lock_name.push(".lock");
        let mut marker_name = path.clone().into_os_string();
        marker_name.push(".unsynced");
        let store = Self {
            path,
            lock_path: PathBuf::from(lock_name),
            marker_path: PathBuf::from(marker_name),
            sync,
            opened: std::sync::Mutex::new(None),
            chain_established: std::sync::atomic::AtomicBool::new(false),
        };
        // A platform that cannot make a directory entry durable opens no
        // store, also one that owes no barrier at this open.
        store.sync.directory_barrier().map_err(io_error)?;
        std::fs::create_dir_all(store.parent_dir()).map_err(io_error)?;
        // Every open resolves the path and opens each directory of it, so a
        // path this process cannot use is reported when the store is opened.
        // The barriers are owed unless the store is visibly settled without
        // a record; what this open owes is decided again under the lock.
        // Both are done before the lock is taken, so that no other owner of
        // the store meets a held lock for as long as they take.
        if store.visibly_settled_without_a_record() {
            store.open_parent_chain()?;
        } else {
            store.establish_parent_chain()?;
        }
        // Creation and acceptance are decided under the lock, so a
        // concurrent first write by another owner is never replaced by an
        // empty file. Opening is not a commit, so it may wait for one.
        let lock = store.lock_file()?;
        lock.lock().map_err(io_error)?;
        let _held = StoreLock(lock);
        // The store file itself must not be a symlink (dangling or not): its
        // referent's ancestry is outside the chain the walk proves.
        let existing = match std::fs::symlink_metadata(&store.path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(ApprovalStoreError::NotCommitted(format!(
                    "approval file store path {} is a symlink; use the real file path",
                    store.path.display()
                )));
            }
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(io_error(error)),
        };
        // What this open owes, by what it finds:
        //
        // - No store file: the path may be as new as the store. The walk,
        //   then an empty store published behind both barriers.
        // - A store file that holds no record, with no marker beside it: no
        //   barrier. It was published behind a walk and both barriers, and a
        //   record is only ever added or replaced, never removed, so it does
        //   not stand for a store that held records. Its path was resolved
        //   and every directory of it opened above; the instance makes the
        //   walk before the first record it commits, serves or settles.
        // - A record, a marker, or bytes that cannot be read: the walk and
        //   both barriers before the history is accepted, at every open.
        //
        // The crash points, by what the next open finds:
        //
        // - while the store is created: no store file (the next open walks
        //   and publishes it) or the empty one with its marker (the next
        //   open walks and runs both barriers).
        // - with the empty store settled: a store file is seen without its
        //   marker only past its barriers, or read back from the disk after
        //   a power loss that took the marker alone. Nothing is owed.
        // - in the walk before a first record, committed or served: nothing
        //   was written; the store is as it was.
        // - after a first record's rename, before its directory barrier: the
        //   record, the marker or both are on disk, and each of them makes
        //   the next open walk and run both barriers before the history is
        //   accepted. With neither, the store is the settled empty one and
        //   no record was acknowledged.
        // - after a record was acknowledged: the record is on disk, and
        //   every open of a store that holds one walks and runs both
        //   barriers. An instance that served it without having stored it
        //   had made its own path durable first.
        let history = if existing {
            // One read under the lock serves the decision and the history:
            // no other owner writes the store while the lock is held.
            let read = store.read_all_records();
            let settled =
                !store.marker_path.exists() && matches!(&read, Ok(records) if records.is_empty());
            if !settled {
                store.ensure_parent_chain()?;
                // Existing history is accepted only once it is durable.
                store.establish_durability_locked()?;
            }
            read?
        } else {
            store.ensure_parent_chain()?;
            store.create_empty_store()?;
            store.read_all_records()?
        };
        *store.opened.lock().map_err(|_| poisoned())? = Some(history);
        Ok(store)
    }

    /// The store's parent directory, as a path the barrier can open.
    fn parent_dir(&self) -> &Path {
        match self.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        }
    }

    /// The real directories that hold an entry of the store's path, each
    /// once, from the filesystem root down, in the order the path meets
    /// them. Symlinks are resolved component by component, so both a
    /// symlink's own entry and every entry of the path it leads to are
    /// covered, not only the lexical or the final canonical chain.
    fn resolve_parent_chain(&self) -> Result<Vec<PathBuf>, ApprovalStoreError> {
        /// Bound on symlinks followed, like the kernel's own resolution limit.
        const MAX_SYMLINK_HOPS: usize = 40;
        let absolute = std::path::absolute(self.parent_dir()).map_err(io_error)?;
        let mut pending: std::collections::VecDeque<std::path::PathBuf> = absolute
            .components()
            .map(|component| PathBuf::from(component.as_os_str()))
            .collect();
        let mut current = PathBuf::new();
        let mut hops = 0;
        let mut directories: Vec<PathBuf> = Vec::new();
        while let Some(component) = pending.pop_front() {
            match component.components().next() {
                Some(std::path::Component::RootDir | std::path::Component::Prefix(_)) => {
                    current = component;
                }
                Some(std::path::Component::CurDir) | None => {}
                Some(std::path::Component::ParentDir) => {
                    current.pop();
                }
                Some(std::path::Component::Normal(name)) => {
                    // The entry `name` lives in the real directory `current`.
                    if !directories.contains(&current) {
                        directories.push(current.clone());
                    }
                    let next = current.join(name);
                    let metadata = std::fs::symlink_metadata(&next).map_err(io_error)?;
                    if metadata.file_type().is_symlink() {
                        hops += 1;
                        if hops > MAX_SYMLINK_HOPS {
                            return Err(ApprovalStoreError::NotCommitted(format!(
                                "approval file store path {} has too many symlinks",
                                self.path.display()
                            )));
                        }
                        let target = std::fs::read_link(&next).map_err(io_error)?;
                        for component in target.components().rev() {
                            pending.push_front(PathBuf::from(component.as_os_str()));
                        }
                    } else {
                        current = next;
                    }
                }
            }
        }
        Ok(directories)
    }

    /// Make every directory entry the store's path actually traverses
    /// durable in its real parent, up to the filesystem root. This needs
    /// read access to every directory traversed; a barrier that cannot be
    /// performed fails the walk, and with it the open, the commit or the
    /// read that owes it.
    ///
    /// A visible directory is not proof of a durable entry (a creation whose
    /// barrier failed leaves it behind), so the walk trusts nothing that
    /// already exists: every open that owes it repeats it, and so does every
    /// attempt at a first commit or a first served record until one walk has
    /// succeeded.
    ///
    /// The directory barriers are issued together, a bounded number in
    /// flight at once: the walk does not wait for one before it issues the
    /// next. Every one is issued, also after another has failed, and the
    /// walk succeeds only when every one of them has.
    fn establish_parent_chain(&self) -> Result<(), ApprovalStoreError> {
        let directories = self.resolve_parent_chain()?;
        self.sync_directories_together(&directories)?;
        self.chain_established
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// The reading half of the walk: resolve the path and open every
    /// directory of it, the store's own included, without a barrier. An
    /// open that owes no barrier makes it, so that a directory this process
    /// cannot open is reported by the open and not by the first record.
    fn open_parent_chain(&self) -> Result<(), ApprovalStoreError> {
        for directory in self.resolve_parent_chain()? {
            self.sync.open_dir(&directory).map_err(io_error)?;
        }
        self.sync.open_dir(self.parent_dir()).map_err(io_error)
    }

    /// One barrier per directory of `directories`, each on a thread of its
    /// own, at most `MAX_IN_FLIGHT` of them in flight at once. Every
    /// barrier is issued, also after one has failed and also in a later
    /// group; a barrier that panics on its thread counts as failed; the
    /// failure returned is the first in the order of `directories`. Where
    /// no thread can be had, the barrier is made on the caller's.
    fn sync_directories_together(&self, directories: &[PathBuf]) -> Result<(), ApprovalStoreError> {
        /// Barriers in flight at once.
        const MAX_IN_FLIGHT: usize = 16;
        let sync = self.sync.as_ref();
        let mut first_failure: Option<std::io::Error> = None;
        for group in directories.chunks(MAX_IN_FLIGHT) {
            let results: Vec<std::io::Result<()>> = std::thread::scope(|scope| {
                let issued: Vec<_> = group
                    .iter()
                    .map(|directory| {
                        std::thread::Builder::new()
                            .spawn_scoped(scope, move || sync.sync_dir(directory))
                            .map_err(|_| directory)
                    })
                    .collect();
                issued
                    .into_iter()
                    .map(|barrier| match barrier {
                        Ok(thread) => thread.join().unwrap_or_else(|_| {
                            Err(std::io::Error::other("a directory barrier panicked"))
                        }),
                        // No thread to be had: the barrier is made here.
                        Err(directory) => sync.sync_dir(directory),
                    })
                    .collect()
            });
            for result in results {
                if let Err(error) = result
                    && first_failure.is_none()
                {
                    first_failure = Some(error);
                }
            }
        }
        first_failure.map_or(Ok(()), |error| Err(io_error(error)))
    }

    /// The walk, once for this instance: made before the first record an
    /// instance whose open owed none commits, and under the open's lock
    /// where the store changed between the open's first look and its lock.
    fn ensure_parent_chain(&self) -> Result<(), ApprovalStoreError> {
        if self.chain_is_established() {
            return Ok(());
        }
        self.establish_parent_chain()
    }

    fn chain_is_established(&self) -> bool {
        self.chain_established
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Whether the store, looked at without its lock, is settled without a
    /// record: the store file is there, holds no record, and has no marker
    /// of an unfinished commit beside it. A missing store file and bytes
    /// that cannot be read are not settled. A store file too long to be one
    /// without a record is taken to hold one and is not read for this.
    fn visibly_settled_without_a_record(&self) -> bool {
        /// Longer than any store file that holds no record.
        const NO_RECORD_MAX_LEN: u64 = 256;
        !self.marker_path.exists()
            && std::fs::metadata(&self.path)
                .is_ok_and(|metadata| metadata.len() <= NO_RECORD_MAX_LEN)
            && matches!(self.read_all_records(), Ok(records) if records.is_empty())
    }

    /// Under the exclusive store lock: make the visible store file and its
    /// directory entry durable, then remove the marker. Nothing else is
    /// written; a failure keeps the marker, so the store stays unavailable
    /// instead of treating visible bytes as committed.
    fn establish_durability_locked(&self) -> Result<(), ApprovalStoreError> {
        let barrier = (|| {
            self.sync.sync_file(&File::open(&self.path)?)?;
            self.sync.sync_dir(self.parent_dir())
        })();
        barrier.map_err(|error| {
            ApprovalStoreError::NotCommitted(format!(
                "approval file store durability is not established: {error}"
            ))
        })?;
        // A marker that survives a failed removal only costs a later barrier.
        let _ = std::fs::remove_file(&self.marker_path);
        Ok(())
    }

    /// Read every row for a caller of this instance.
    ///
    /// An instance whose open owed no walk serves no record, and settles no
    /// other owner's unfinished commit, before it has made its own path to
    /// the store durable: the owner that committed made its own path
    /// durable, which need not be this one's. A store that still holds no
    /// record is answered as it is. The walk is made without the lock, and
    /// once made it stays made.
    fn read_locked(&self) -> Result<Vec<ApprovalRecord>, ApprovalStoreError> {
        if !self.chain_is_established() {
            if let Some(no_record) = self.read_settled_without_a_record()? {
                return Ok(no_record);
            }
            self.establish_parent_chain()?;
        }
        self.read_settling_locked()
    }

    /// Under the shared store lock, taken without waiting: the rows of a
    /// store that holds no record and has no marker beside it, which are
    /// none; `None` where it holds a record or a marker.
    fn read_settled_without_a_record(
        &self,
    ) -> Result<Option<Vec<ApprovalRecord>>, ApprovalStoreError> {
        let lock = self.lock_file()?;
        match lock.try_lock_shared() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(ApprovalStoreError::Contended),
            Err(TryLockError::Error(error)) => return Err(io_error(error)),
        }
        let _shared = StoreLock(lock);
        if self.marker_path.exists() {
            return Ok(None);
        }
        let records = self.read_all_records()?;
        Ok(records.is_empty().then_some(records))
    }

    /// Read every row under the shared store lock, taken without waiting
    /// like the commit lock: an in-flight commit by any owner holds the
    /// exclusive lock until its barrier result is known, so a read in that
    /// window is contention, never its bytes. A marker left by an unknown
    /// commit is resolved here first, or the read is unavailable. The
    /// caller has made this instance's walk.
    fn read_settling_locked(&self) -> Result<Vec<ApprovalRecord>, ApprovalStoreError> {
        let lock = self.lock_file()?;
        match lock.try_lock_shared() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(ApprovalStoreError::Contended),
            Err(TryLockError::Error(error)) => return Err(io_error(error)),
        }
        let shared = StoreLock(lock);
        if !self.marker_path.exists() {
            return self.read_all_records();
        }
        drop(shared);
        let _exclusive = self.try_lock()?;
        if self.marker_path.exists() {
            self.establish_durability_locked()?;
        }
        self.read_all_records()
    }

    fn lock_file(&self) -> Result<File, ApprovalStoreError> {
        open_lock_file(&self.lock_path).map_err(io_error)
    }

    /// Take the commit lock without waiting: another owner holding it is
    /// contention, never a wait.
    fn try_lock(&self) -> Result<StoreLock, ApprovalStoreError> {
        let lock = self.lock_file()?;
        match lock.try_lock() {
            Ok(()) => Ok(StoreLock(lock)),
            Err(TryLockError::WouldBlock) => Err(ApprovalStoreError::Contended),
            Err(TryLockError::Error(error)) => Err(io_error(error)),
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_all_records(&self) -> Result<Vec<ApprovalRecord>, ApprovalStoreError> {
        let bytes = std::fs::read(&self.path).map_err(io_error)?;
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        let file: ApprovalStoreFile =
            serde_json::from_slice(&bytes).map_err(serialization_error)?;
        Ok(file.approvals)
    }

    fn read_all_map_for_write(
        &self,
    ) -> Result<BTreeMap<ApprovalId, ApprovalRecord>, ApprovalStoreError> {
        let mut records_by_id = BTreeMap::new();
        for record in self.read_all_records()? {
            if records_by_id
                .insert(record.approval_id.clone(), record)
                .is_some()
            {
                return Err(ApprovalStoreError::NotCommitted(
                    "approval file store contains duplicate approval ids; refusing to choose a durable row"
                        .to_string(),
                ));
            }
        }
        Ok(records_by_id)
    }

    /// The first of the store file's two writers: an empty store, published
    /// by the open where no store file exists. It refuses to stand in for a
    /// file that is there, so it never replaces a store that holds a record.
    fn create_empty_store(&self) -> Result<(), ApprovalStoreError> {
        match std::fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(ApprovalStoreError::NotCommitted(
                    "approval file store never replaces a store file with an empty store"
                        .to_string(),
                ));
            }
            Err(error) => return Err(io_error(error)),
        }
        self.publish(&BTreeMap::new())
    }

    /// The second: the records the put has read under the lock, with one
    /// added or replaced. It refuses a store with no record, so a store
    /// that holds a record never goes back to none.
    fn write_all(
        &self,
        records: &BTreeMap<ApprovalId, ApprovalRecord>,
    ) -> Result<(), ApprovalStoreError> {
        if records.is_empty() {
            return Err(ApprovalStoreError::NotCommitted(
                "approval file store never replaces its records with an empty store".to_string(),
            ));
        }
        self.publish(records)
    }

    /// Publish `records` as the whole store, under the exclusive store lock.
    fn publish(
        &self,
        records: &BTreeMap<ApprovalId, ApprovalRecord>,
    ) -> Result<(), ApprovalStoreError> {
        let file = ApprovalStoreFile {
            approvals: records.values().cloned().collect(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(serialization_error)?;
        let tmp = self.path.with_extension("json.tmp");
        // Before the rename nothing is committed: a failed write or fsync of
        // the temporary file leaves the store unchanged.
        let mut written = create_private(&tmp).map_err(io_error)?;
        written.write_all(&bytes).map_err(io_error)?;
        self.sync.sync_file(&written).map_err(io_error)?;
        drop(written);
        // Mark the window in which the replacement may be visible but not
        // durable. Other instances and processes honour the marker; a crash
        // in the window is covered by the barrier every open runs.
        create_private(&self.marker_path).map_err(io_error)?;
        std::fs::rename(&tmp, &self.path).map_err(|error| {
            ApprovalStoreError::CommitUnknown(format!("approval file store rename: {error}"))
        })?;
        // After the rename the replacement may already be visible; without a
        // durable directory entry its survival is unknown, never denied, and
        // the marker keeps its bytes from being served as committed.
        self.sync.sync_dir(self.parent_dir()).map_err(|error| {
            ApprovalStoreError::CommitUnknown(format!(
                "approval file store directory sync: {error}"
            ))
        })?;
        let _ = std::fs::remove_file(&self.marker_path);
        Ok(())
    }
}

impl ApprovalStore for FileApprovalStore {
    fn load_all(&self) -> Result<Vec<ApprovalRecord>, ApprovalStoreError> {
        if let Some(history) = self.opened.lock().map_err(|_| poisoned())?.take() {
            return Ok(history);
        }
        self.read_locked()
    }

    /// One stored row, refusing an ambiguous (duplicated) id.
    fn get(&self, approval_id: &ApprovalId) -> Result<Option<ApprovalRecord>, ApprovalStoreError> {
        // A locked read is newer than the open history; a later load must
        // not serve the older snapshot after it.
        self.opened.lock().map_err(|_| poisoned())?.take();
        let mut rows = self
            .read_locked()?
            .into_iter()
            .filter(|record| record.approval_id == *approval_id);
        let row = rows.next();
        if rows.next().is_some() {
            return Err(ApprovalStoreError::NotCommitted(
                "approval file store contains duplicate approval ids".to_string(),
            ));
        }
        Ok(row)
    }

    fn put_if_current(
        &self,
        expected: Option<&ApprovalRecord>,
        record: &ApprovalRecord,
    ) -> Result<(), ApprovalStoreError> {
        // No record is acknowledged by an instance that has not made the
        // path to the store durable. An instance whose open walked has; one
        // whose open found a settled store without a record walks here,
        // before it takes the lock, and again at its next commit if the
        // walk fails.
        self.ensure_parent_chain()?;
        let _held = self.try_lock()?;
        // A write supersedes the history read at open.
        self.opened.lock().map_err(|_| poisoned())?.take();
        if self.marker_path.exists() {
            self.establish_durability_locked()?;
        }
        let mut records = self.read_all_map_for_write()?;
        if records.get(&record.approval_id) != expected {
            return Err(ApprovalStoreError::Conflict);
        }
        records.insert(record.approval_id.clone(), record.clone());
        self.write_all(&records)
    }

    fn is_persistent(&self) -> bool {
        true
    }
}

/// An I/O failure before the commit point: nothing was written.
fn poisoned() -> ApprovalStoreError {
    ApprovalStoreError::NotCommitted("approval file store state is poisoned".to_string())
}

fn io_error(error: std::io::Error) -> ApprovalStoreError {
    ApprovalStoreError::NotCommitted(format!("approval file store IO error: {error}"))
}

fn serialization_error(error: serde_json::Error) -> ApprovalStoreError {
    ApprovalStoreError::NotCommitted(format!("approval file store serialization error: {error}"))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use chrono::Utc;
    use meerkat_core::{
        ApprovalActionKind, ApprovalDecision, ApprovalOwnerRef, ApprovalPrincipalId,
        ApprovalProposedAction, ApprovalRequest, ApprovalResourceId, ApprovalResourceKind,
        ApprovalResourceRef, ApprovalRisk, ApprovalService, ApprovalStore, SurfaceMetadata,
    };
    use std::collections::BTreeSet;
    use std::sync::Arc;

    fn request() -> ApprovalRequest {
        ApprovalRequest {
            requester: ApprovalPrincipalId::new("human:alice").expect("principal"),
            owner: ApprovalOwnerRef::Runtime,
            resource: ApprovalResourceRef {
                kind: ApprovalResourceKind::Runtime,
                id: ApprovalResourceId::new("local"),
            },
            proposed_action: ApprovalProposedAction {
                kind: ApprovalActionKind::Other,
                summary: "manual gate".to_string(),
                body: None,
            },
            risk: ApprovalRisk::Medium,
            request_body: None,
            allowed_decisions: BTreeSet::from([ApprovalDecision::Approve, ApprovalDecision::Deny]),
            expires_at: Some(Utc::now() + chrono::Duration::minutes(5)),
            metadata: SurfaceMetadata::default(),
            request_provenance: None,
        }
    }

    /// The approval file store reopens as truthful history. The complete
    /// records and the approval file's content are taken once the first
    /// owner has settled them and before a second store opens the file: an
    /// ordinary approval and the consent history (consumed, withdrawn,
    /// denied and approved-but-unspent rows) reopen complete and unchanged.
    /// The reopened service issued none of them and holds no candidate, so
    /// an attempt on the unspent approval reports its owner unavailable and
    /// a spent one never enters again; the records and the approval file's
    /// content are unchanged by the reopen, its reads and those attempts.
    /// This is a second store over the same file in one process, not a
    /// process restart, and it recovers no attempt.
    #[tokio::test]
    async fn approval_service_reopens_file_store_and_gets_record() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");

        let first = ApprovalService::with_store(Arc::new(
            FileApprovalStore::open(&path).expect("open approval store"),
        ))
        .expect("approval service");
        assert!(first.is_persistent());
        let record = first.request(request()).expect("request approval");

        // Consent the first service's live owner issued and holds.
        let live = consent::World::new(first.clone());
        let consumed = live.request("call-consumed").await;
        let withdrawn = live.request("call-withdrawn").await;
        let denied = live.request("call-denied").await;
        let unspent = live.request("call-unspent").await;
        live.decide(&consumed, ApprovalDecision::Approve);
        live.attempt(&consumed)
            .await
            .expect("the live owner's attempt enters");
        live.revoke("call-withdrawn");
        // A read leaves a held decision its own check refuses as it is; the
        // approval decides it afresh, and the owner's refusal withdraws it.
        assert!(
            matches!(
                live.try_decide(&withdrawn, ApprovalDecision::Approve),
                Err(meerkat_core::ApprovalError::ConsentUnavailable { .. })
            ),
            "the approval finds the revoked call and withdraws its candidate"
        );
        live.decide(&denied, ApprovalDecision::Deny);
        live.decide(&unspent, ApprovalDecision::Approve);
        assert_eq!(live.entered(), 1);

        // The first owner's settled records, complete, and the approval
        // file's content, before a second store opens the file.
        let ids = [
            record.approval_id.clone(),
            consumed.clone(),
            withdrawn.clone(),
            denied.clone(),
            unspent.clone(),
        ];
        let settled: Vec<_> = ids
            .iter()
            .map(|id| first.get(id).expect("settled record"))
            .collect();
        let bytes = std::fs::read(&path).expect("store bytes");

        let reopened = ApprovalService::with_store(Arc::new(
            FileApprovalStore::open(&path).expect("reopen approval store"),
        ))
        .expect("reopened approval service");
        let records = || {
            ids.iter()
                .map(|id| reopened.get(id).expect("reopened record"))
                .collect::<Vec<_>>()
        };
        assert_eq!(records(), settled, "complete records reopen unchanged");
        let loaded = reopened.get(&record.approval_id).expect("load approval");
        assert_eq!(loaded.approval_id, record.approval_id);
        assert_eq!(loaded.status, record.status);

        let history = |id: &meerkat_core::ApprovalId| {
            let row = reopened.get(id).expect("consent history");
            (row.status, row.consent.expect("consent record"))
        };
        let (status, facts) = history(&consumed);
        assert_eq!(status, meerkat_core::ApprovalStatus::Approved);
        assert!(facts.consumed_at.is_some(), "consumed");
        assert!(facts.withdrawal.is_none());
        let (status, facts) = history(&withdrawn);
        assert_eq!(
            status,
            meerkat_core::ApprovalStatus::Cancelled,
            "withdrawn, never a denial"
        );
        assert!(facts.withdrawal.is_some() && facts.consumed_at.is_none());
        assert_eq!(history(&denied).0, meerkat_core::ApprovalStatus::Denied);
        let (status, facts) = history(&unspent);
        assert_eq!(status, meerkat_core::ApprovalStatus::Approved);
        assert!(
            facts.consumed_at.is_none() && facts.withdrawal.is_none(),
            "approved and unspent"
        );

        let reader = consent::World::new(reopened.clone());
        assert_eq!(
            reader.attempt(&unspent).await.err(),
            Some(meerkat_core::ToolError::ReviewUnavailable {
                kind: meerkat_core::ReviewUnavailableKind::OwnerUnavailable,
            }),
            "the reopened service holds no candidate: owner unavailable, not missing consent"
        );
        assert!(
            reader.attempt(&consumed).await.is_err(),
            "spent history never enters again"
        );
        assert_eq!(reader.entered(), 0, "the reopened service enters nothing");
        assert_eq!(records(), settled, "the attempts change no record");
        assert_eq!(
            std::fs::read(&path).expect("store bytes"),
            bytes,
            "the approval file's content is unchanged"
        );
    }

    /// A backup taken between human approval and effect entry keeps the
    /// authenticated decision. It cannot restore the live owner's candidate,
    /// even though the backup predates the only spend.
    #[tokio::test]
    async fn restoring_a_pre_spend_snapshot_cannot_repeat_the_approved_effect() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let backup = temp.path().join("backup.json");
        let first = ApprovalService::with_store(Arc::new(
            FileApprovalStore::open(&path).expect("open approval store"),
        ))
        .expect("approval service");
        let live = consent::World::new(first.clone());
        let id = live.request("call-once").await;
        live.decide(&id, ApprovalDecision::Approve);
        let approved = first.get(&id).expect("approved decision");
        assert_eq!(approved.status, meerkat_core::ApprovalStatus::Approved);
        assert!(
            approved
                .consent
                .as_ref()
                .expect("consent")
                .consumed_at
                .is_none()
        );
        std::fs::copy(&path, &backup).expect("copy the approved snapshot");

        live.attempt(&id).await.expect("live effect enters");
        let spent = first.get(&id).expect("spent decision");
        assert!(
            spent
                .consent
                .as_ref()
                .expect("consent")
                .consumed_at
                .is_some()
        );
        assert_eq!(live.entered(), 1);
        drop(live);
        drop(first);

        let restored = ApprovalService::with_store(Arc::new(
            FileApprovalStore::open(&backup).expect("open the earlier snapshot"),
        ))
        .expect("restored approval service");
        let reader = consent::World::new(restored.clone());
        assert_eq!(restored.get(&id).expect("restored decision"), approved);
        assert_eq!(
            reader.attempt(&id).await.err(),
            Some(meerkat_core::ToolError::ReviewUnavailable {
                kind: meerkat_core::ReviewUnavailableKind::OwnerUnavailable,
            })
        );
        assert_eq!(reader.entered(), 0);
        assert_eq!(restored.get(&id).expect("unchanged decision"), approved);
    }

    /// Native human consent through the public fenced tool entry, for the
    /// reopen test: one R3 tool, a team route where `lead-1` decides,
    /// and an effect that spends its consent at entry.
    mod consent {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use meerkat_core::approval::consent::{
            AuthenticatedApprover, AuthenticatedConsentDecision, ConsentEligibility,
            ConsentIneligible, ConsentNotice, ConsentNoticeKind, ConsentPresentation,
            ConsentPresentationCandidate, ConsentRouteUnavailable, HumanConsentRoute,
        };
        use meerkat_core::approval::review::{
            BoundOperationReview, OperationReviewer, ReviewCandidate, ReviewEntrySupport,
            ReviewVerdict, ReviewerFailure,
        };
        use meerkat_core::authorization::ReviewOperationContextResolution;
        use meerkat_core::{
            AgentToolDispatcher, ApprovalDecision, ApprovalId, ApprovalService,
            AuthorizationOperation, OperationAuthorizationError, OperationRefusalKind,
            OperationRefused, OperationReviewTier, PreparedAuthorizationBinding,
            PreparedOperationAuthorization, ToolCallView, ToolDef, ToolDispatchContext,
            ToolDispatchOutcome, ToolError, WorkAuthorization, WorkAuthorizationContext,
        };

        /// R3 work: every prepared decision requires human consent and
        /// names no review material; a revoked call is no longer permitted.
        #[derive(Default)]
        struct Work {
            revoked: std::sync::Mutex<Vec<String>>,
        }

        struct SharedWork(Arc<Work>);

        struct Decision(Arc<Work>);

        impl PreparedOperationAuthorization for Decision {
            fn review_tier(&self) -> OperationReviewTier {
                OperationReviewTier::R3
            }

            fn check_current(
                &self,
                binding: &PreparedAuthorizationBinding,
            ) -> Result<(), OperationAuthorizationError> {
                let AuthorizationOperation::Tool(tool) = &binding.facts().operation else {
                    return Ok(());
                };
                if self
                    .0
                    .revoked
                    .lock()
                    .expect("revoked calls")
                    .iter()
                    .any(|revoked| **revoked == *tool.call_id)
                {
                    return Err(OperationRefused::new(OperationRefusalKind::Denied).into());
                }
                Ok(())
            }

            fn spend_at_entry(&self) -> Result<(), meerkat_core::OperationAuthorizationError> {
                Ok(())
            }
        }

        impl WorkAuthorization for SharedWork {
            fn prepare(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<Arc<dyn PreparedOperationAuthorization>, OperationAuthorizationError>
            {
                Ok(Arc::new(Decision(Arc::clone(&self.0))))
            }

            fn review_operation_context(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<ReviewOperationContextResolution, OperationAuthorizationError> {
                Ok(ReviewOperationContextResolution::NotApplicable)
            }
        }

        /// R3 is never model-reviewed.
        struct NoModelReview;

        #[async_trait::async_trait]
        impl OperationReviewer for NoModelReview {
            async fn review(
                &self,
                _candidate: &ReviewCandidate<'_>,
            ) -> Result<ReviewVerdict, ReviewerFailure> {
                Err(ReviewerFailure::Unavailable)
            }
        }

        /// `lead-1` is the only eligible approver, and stays eligible.
        struct Eligible;

        impl ConsentEligibility for Eligible {
            fn check_current(&self) -> Result<(), ConsentIneligible> {
                Ok(())
            }
        }

        #[derive(Default)]
        struct TeamRoute {
            notices: std::sync::Mutex<Vec<(ApprovalId, ConsentNoticeKind)>>,
        }

        impl HumanConsentRoute for TeamRoute {
            fn present(
                &self,
                _candidate: &ConsentPresentationCandidate<'_>,
            ) -> Result<ConsentPresentation, ConsentRouteUnavailable> {
                Ok(ConsentPresentation {
                    requester: meerkat_core::ApprovalPrincipalId::new("human:child")
                        .expect("principal"),
                    risk: meerkat_core::ApprovalRisk::High,
                    metadata: meerkat_core::SurfaceMetadata::default(),
                })
            }

            fn eligibility(
                &self,
                approver: &AuthenticatedApprover,
                _approval: &meerkat_core::ApprovalRecord,
            ) -> Result<Arc<dyn ConsentEligibility>, ConsentIneligible> {
                if approver.principal().id.as_str() == "lead-1" {
                    Ok(Arc::new(Eligible))
                } else {
                    Err(ConsentIneligible)
                }
            }

            fn notice(&self, notice: ConsentNotice) {
                self.notices
                    .lock()
                    .expect("notices")
                    .push((notice.approval_id, notice.kind));
            }
        }

        /// The consented effect: spends its consent once at entry, then
        /// counts its body.
        #[derive(Default)]
        struct Effect {
            entered: AtomicUsize,
        }

        #[async_trait::async_trait]
        impl AgentToolDispatcher for Effect {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                Arc::from([Arc::new(ToolDef::new(
                    "write_record",
                    "fixture record write",
                    serde_json::json!({"type": "object"}),
                ))])
            }

            fn review_entry_support(&self, _tool_name: &str) -> ReviewEntrySupport {
                ReviewEntrySupport::ConsumesAtEntry
            }

            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<ToolDispatchOutcome, ToolError> {
                self.dispatch_with_context(call, &ToolDispatchContext::default())
                    .await
            }

            async fn dispatch_with_context(
                &self,
                call: ToolCallView<'_>,
                context: &ToolDispatchContext,
            ) -> Result<ToolDispatchOutcome, ToolError> {
                let _entered = context.enter_reviewed_effect(call, None)?;
                self.entered.fetch_add(1, Ordering::SeqCst);
                Ok(meerkat_core::ToolResult::new(call.id.into(), "written".into(), false).into())
            }
        }

        /// One service's consent owner: its review composition, work and
        /// effect.
        pub(super) struct World {
            approvals: ApprovalService,
            work: Arc<Work>,
            route: Arc<TeamRoute>,
            effect: Arc<Effect>,
            context: ToolDispatchContext,
        }

        impl World {
            pub(super) fn new(approvals: ApprovalService) -> Self {
                let work = Arc::new(Work::default());
                let route = Arc::new(TeamRoute::default());
                let review = Arc::new(
                    BoundOperationReview::new(
                        Arc::new(NoModelReview),
                        approvals.clone(),
                        std::time::Duration::from_secs(30),
                    )
                    .with_human_consent(route.clone(), std::time::Duration::from_hours(4)),
                );
                let context = ToolDispatchContext::default()
                    .with_work_authorization(Some(WorkAuthorizationContext::new(
                        Arc::new(SharedWork(Arc::clone(&work))),
                        meerkat_core::OperationExecutionScope::Domain,
                    )))
                    .with_operation_review(Some(review));
                Self {
                    approvals,
                    work,
                    route,
                    effect: Arc::new(Effect::default()),
                    context,
                }
            }

            /// The R3 call `call_id` settles locally with its one consent
            /// approval, which the host learns from the route's notice.
            pub(super) async fn request(&self, call_id: &str) -> ApprovalId {
                let args = serde_json::value::RawValue::from_string(
                    r#"{"namespace":"private"}"#.to_string(),
                )
                .expect("args");
                let call = ToolCallView {
                    id: call_id,
                    name: "write_record",
                    args: &args,
                };
                let plan = meerkat_core::resolve_tool_execution_plan_fenced(
                    &self.effect,
                    call,
                    &self.context,
                    &meerkat_core::ToolExecutionResolutionContext::new(
                        meerkat_core::ToolDeadlineChain::new(vec![
                            meerkat_core::ToolDeadlineContributor::finite(
                                meerkat_core::ToolDeadlineOwner::DirectCaller,
                                std::time::Duration::from_mins(10),
                            ),
                        ])
                        .expect("finite caller deadline"),
                    ),
                )
                .expect("plan");
                let settled = meerkat_core::dispatch_tool_execution_plan_fenced(
                    &self.effect,
                    call,
                    &self.context,
                    &plan,
                )
                .await;
                let (approval_id, kind) = self
                    .route
                    .notices
                    .lock()
                    .expect("notices")
                    .last()
                    .cloned()
                    .expect("a requested notice");
                assert_eq!(kind, ConsentNoticeKind::Requested);
                assert_eq!(
                    settled.err(),
                    Some(ToolError::ReviewUnsatisfied {
                        kind: meerkat_core::ReviewUnsatisfiedKind::HumanConsentRequired,
                        approval_id: Some(approval_id.clone()),
                    })
                );
                approval_id
            }

            /// An authenticated, eligible human decision; it executes nothing.
            pub(super) fn decide(&self, approval_id: &ApprovalId, decision: ApprovalDecision) {
                self.try_decide(approval_id, decision)
                    .expect("recorded decision");
            }

            /// One authenticated decision of `lead-1`, as the owner answers it.
            pub(super) fn try_decide(
                &self,
                approval_id: &ApprovalId,
                decision: ApprovalDecision,
            ) -> Result<meerkat_core::ApprovalRecord, meerkat_core::ApprovalError> {
                let approver = AuthenticatedApprover::new(
                    meerkat_core::PrincipalRef::in_domain(
                        meerkat_core::PrincipalKind::Human,
                        "lead-1",
                        meerkat_core::TrustDomainId::new("team").expect("domain"),
                    )
                    .expect("principal"),
                    meerkat_core::ApprovalAssurance::PersonAuthenticated,
                )
                .expect("qualified approver");
                self.approvals.decide_consent(
                    approval_id,
                    AuthenticatedConsentDecision {
                        approver,
                        decision,
                        reason: None,
                    },
                )
            }

            /// One explicit attempt of the retained candidate.
            pub(super) async fn attempt(
                &self,
                approval_id: &ApprovalId,
            ) -> Result<ToolDispatchOutcome, ToolError> {
                meerkat_core::dispatch_retained_consent_attempt(
                    &self.effect,
                    &self.context,
                    approval_id,
                )
                .await
            }

            /// The owner no longer permits the call `call_id`.
            pub(super) fn revoke(&self, call_id: &str) {
                self.work
                    .revoked
                    .lock()
                    .expect("revoked calls")
                    .push(call_id.to_string());
            }

            pub(super) fn entered(&self) -> usize {
                self.effect.entered.load(Ordering::SeqCst)
            }
        }
    }

    #[test]
    fn duplicate_persisted_records_reach_generated_restore_authority() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        let file = ApprovalStoreFile {
            approvals: vec![record.clone(), record],
        };
        let bytes = serde_json::to_vec_pretty(&file).expect("serialize approvals");
        std::fs::write(&path, bytes).expect("write duplicate approvals");

        let store = FileApprovalStore::open(&path).expect("open approval store");
        let loaded = store.load_all().expect("raw approval rows");
        assert_eq!(loaded.len(), 2);

        let restored = ApprovalService::with_store(Arc::new(store));
        assert!(matches!(
            restored,
            Err(meerkat_core::ApprovalError::InvalidStoredRecord { .. })
        ));
    }

    #[test]
    fn put_refuses_to_rewrite_duplicate_durable_rows() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        let file = ApprovalStoreFile {
            approvals: vec![record.clone(), record.clone()],
        };
        let bytes = serde_json::to_vec_pretty(&file).expect("serialize approvals");
        std::fs::write(&path, bytes).expect("write duplicate approvals");

        let store = FileApprovalStore::open(&path).expect("open approval store");
        let err = store
            .put_if_current(Some(&record), &record)
            .expect_err("store should fail closed instead of deduping");
        assert!(matches!(err, ApprovalStoreError::NotCommitted(_)));
        assert!(err.to_string().contains("duplicate approval ids"));
        assert!(
            store.get(&record.approval_id).is_err(),
            "an ambiguous row is never read as one"
        );
    }

    /// Two owners of one path share one commit domain: a write conditional
    /// on a row another owner already replaced commits nothing.
    #[test]
    fn a_stale_owner_cannot_overwrite_another_owners_commit() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let first = FileApprovalStore::open(&path).expect("first owner");
        let second = FileApprovalStore::open(&path).expect("second owner");
        let pending = ApprovalService::new()
            .request(request())
            .expect("request approval");
        first
            .put_if_current(None, &pending)
            .expect("first insert commits");
        assert_eq!(
            second.put_if_current(None, &pending),
            Err(ApprovalStoreError::Conflict),
            "an insert never replaces an existing row"
        );

        let mut decided = pending.clone();
        decided.status = meerkat_core::ApprovalStatus::Denied;
        second
            .put_if_current(Some(&pending), &decided)
            .expect("the current row is replaced");
        let mut stale = pending.clone();
        stale.status = meerkat_core::ApprovalStatus::Approved;
        assert_eq!(
            first.put_if_current(Some(&pending), &stale),
            Err(ApprovalStoreError::Conflict),
            "a write checked against a replaced row commits nothing"
        );
        assert_eq!(
            first.load_all().expect("rows"),
            vec![decided],
            "the other owner's commit survives"
        );
    }

    /// A failed rename may have replaced the file, so it is an unknown
    /// commit; failures before it (here an unwritable temporary file)
    /// committed nothing.
    #[cfg(unix)]
    #[test]
    fn write_failures_are_classified_by_the_commit_point() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let store = FileApprovalStore::open(&path).expect("open approval store");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");

        // The temporary file path is a directory: the write fails first.
        let tmp = path.with_extension("json.tmp");
        std::fs::create_dir(&tmp).expect("block the temporary file");
        assert!(matches!(
            store.put_if_current(None, &record),
            Err(ApprovalStoreError::NotCommitted(_))
        ));
        std::fs::remove_dir(&tmp).expect("unblock");

        // The destination is a non-empty directory: the rename fails.
        let blocked = temp.path().join("blocked.json");
        std::fs::create_dir(&blocked).expect("destination directory");
        std::fs::write(blocked.join("keep"), b"x").expect("non-empty");
        let rename_blocked = FileApprovalStore {
            path: blocked,
            lock_path: temp.path().join("blocked.json.lock"),
            marker_path: temp.path().join("blocked.json.unsynced"),
            sync: Arc::new(FilesystemSync),
            opened: std::sync::Mutex::new(None),
            chain_established: std::sync::atomic::AtomicBool::new(true),
        };
        // A store with a record: what a put publishes.
        assert!(matches!(
            rename_blocked.write_all(&BTreeMap::from([(record.approval_id.clone(), record)])),
            Err(ApprovalStoreError::CommitUnknown(_))
        ));
    }

    /// A platform that has no directory barrier: the standard library can
    /// sync no directory there.
    #[derive(Debug, Default)]
    struct NoDirectoryBarrier {
        calls: std::sync::atomic::AtomicUsize,
    }

    impl DurableSync for NoDirectoryBarrier {
        fn directory_barrier(&self) -> std::io::Result<()> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "directory durability barrier is unavailable on this platform",
            ))
        }

        fn sync_file(&self, _file: &File) -> std::io::Result<()> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        fn sync_dir(&self, _dir: &Path) -> std::io::Result<()> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "directory durability barrier is unavailable on this platform",
            ))
        }
    }

    /// On a platform without a directory barrier the store refuses to open,
    /// also where the open owes no barrier: a store that could never make a
    /// record durable is not opened. Nothing is created and nothing synced.
    #[test]
    fn a_platform_without_a_directory_barrier_refuses_the_open() {
        let temp = tempfile::tempdir().expect("tempdir");
        let sync = Arc::new(NoDirectoryBarrier::default());

        let missing = temp.path().join("new-realm").join("approvals.json");
        let refused = FileApprovalStore::open_with_sync(missing.clone(), sync.clone());
        assert!(
            matches!(&refused, Err(ApprovalStoreError::NotCommitted(_))),
            "no store without a directory barrier: {refused:?}"
        );
        assert!(
            !missing.parent().expect("the store's directory").exists(),
            "the refused open created nothing"
        );

        let settled = temp.path().join("realm").join("approvals.json");
        let empty = settled_empty_store(&settled);
        let refused = FileApprovalStore::open_with_sync(settled.clone(), sync.clone());
        assert!(
            matches!(&refused, Err(ApprovalStoreError::NotCommitted(_))),
            "a settled store without a record is refused as well: {refused:?}"
        );
        assert_eq!(std::fs::read(&settled).expect("store bytes"), empty);
        assert_eq!(sync.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// The look an open takes before its lock reads only a store file short
    /// enough to be one without a record. A longer file is taken to hold a
    /// record there, so a store that holds records is read once per open,
    /// under the lock. Where a long file holds none after all, the look errs
    /// on the side of the walk, and the decision under the lock stands.
    #[test]
    fn a_long_store_file_is_not_read_before_the_lock() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realm");
        let path = directory.join("approvals.json");
        let mut padded = settled_empty_store(&path);
        padded.extend(std::iter::repeat_n(b' ', 1024));
        std::fs::write(&path, &padded).expect("an empty store, padded");

        let sync = Arc::new(CountedSync::default());
        let store = FileApprovalStore::open_with_sync(path.clone(), sync.clone())
            .expect("open the padded store");
        let calls = std::mem::take(&mut *sync.calls.lock().expect("calls"));
        assert!(
            !calls.is_empty() && calls.iter().all(|call| *call == "dir"),
            "the walk, and no barrier for a store that holds no record: {calls:?}"
        );
        let synced = std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"));
        assert!(
            !synced.contains(&directory),
            "the store's own directory owes no barrier: {synced:?}"
        );
        assert!(store.load_all().expect("history read at open").is_empty());
        assert_eq!(std::fs::read(&path).expect("store bytes"), padded);
    }

    /// The writer of the empty store refuses to stand in for a store file
    /// that is there, whether it holds a record or not.
    #[test]
    fn the_empty_store_is_published_only_where_no_store_file_exists() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let store = FileApprovalStore::open(&path).expect("open approval store");
        for held in ["an empty store", "a store that holds a record"] {
            let bytes = std::fs::read(&path).expect("store bytes");
            assert!(
                matches!(
                    store.create_empty_store(),
                    Err(ApprovalStoreError::NotCommitted(_))
                ),
                "{held} is not replaced by an empty one"
            );
            assert_eq!(std::fs::read(&path).expect("store bytes"), bytes);
            assert!(!marker_beside(&path).exists());
            if store.load_all().expect("rows").is_empty() {
                let record = ApprovalService::new()
                    .request(request())
                    .expect("request approval");
                store.put_if_current(None, &record).expect("a record");
            }
        }
        assert_eq!(store.load_all().expect("rows").len(), 1);
    }

    /// A held commit lock is contention, reported at once: the store never
    /// waits for another owner and writes nothing.
    #[test]
    fn a_held_commit_lock_is_contention_not_a_wait() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let store = FileApprovalStore::open(&path).expect("open approval store");
        // The first load serves the history read at open; drain it so the
        // reads below are the locked ones.
        assert!(store.load_all().expect("open history").is_empty());
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        let foreign = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("json.lock"))
            .expect("open lock sidecar");
        foreign.try_lock().expect("foreign exclusive lock");

        assert_eq!(
            store.put_if_current(None, &record),
            Err(ApprovalStoreError::Contended)
        );
        assert_eq!(
            store.load_all(),
            Err(ApprovalStoreError::Contended),
            "a read never waits for another owner either"
        );

        foreign.unlock().expect("release");
        assert!(store.load_all().expect("rows").is_empty());
        store
            .put_if_current(None, &record)
            .expect("free lock commits");
    }

    /// Records each durability barrier; can fail the file or directory sync.
    /// Directories opened without a barrier are recorded apart.
    #[derive(Debug, Default)]
    struct CountedSync {
        calls: std::sync::Mutex<Vec<&'static str>>,
        fail_file: std::sync::atomic::AtomicBool,
        fail_dir: std::sync::atomic::AtomicBool,
        dir_paths: std::sync::Mutex<Vec<PathBuf>>,
        fail_dir_path: std::sync::Mutex<Option<PathBuf>>,
        opened_paths: std::sync::Mutex<Vec<PathBuf>>,
    }

    impl DurableSync for CountedSync {
        fn open_dir(&self, dir: &Path) -> std::io::Result<()> {
            self.opened_paths
                .lock()
                .expect("opened directories")
                .push(dir.to_path_buf());
            Ok(())
        }

        fn sync_file(&self, _file: &File) -> std::io::Result<()> {
            self.calls.lock().expect("calls").push("file");
            if self.fail_file.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(std::io::Error::other("file sync refused"));
            }
            Ok(())
        }

        fn sync_dir(&self, dir: &Path) -> std::io::Result<()> {
            self.calls.lock().expect("calls").push("dir");
            self.dir_paths
                .lock()
                .expect("directory paths")
                .push(dir.to_path_buf());
            if self.fail_dir.load(std::sync::atomic::Ordering::SeqCst)
                || self
                    .fail_dir_path
                    .lock()
                    .expect("failing directory")
                    .as_deref()
                    == Some(dir)
            {
                return Err(std::io::Error::other("directory sync refused"));
            }
            Ok(())
        }
    }

    /// Every commit fsyncs the temporary file before the rename and the
    /// parent directory after it. A failed file sync committed nothing; a
    /// failed directory sync is an unknown commit, never a refusal.
    #[test]
    fn every_commit_syncs_the_file_then_the_directory() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let sync = Arc::new(CountedSync::default());
        let store =
            FileApprovalStore::open_with_sync(path, sync.clone()).expect("open approval store");
        let opened = std::mem::take(&mut *sync.calls.lock().expect("calls"));
        assert!(
            opened.ends_with(&["file", "dir"])
                && opened[..opened.len() - 2].iter().all(|call| *call == "dir"),
            "opening proves the parent chain, then creates the empty store durably: {opened:?}"
        );
        let service = ApprovalService::new();
        let first = service.request(request()).expect("request approval");
        store.put_if_current(None, &first).expect("durable commit");
        assert_eq!(
            std::mem::take(&mut *sync.calls.lock().expect("calls")),
            vec!["file", "dir"]
        );

        sync.fail_file
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let second = service.request(request()).expect("request approval");
        assert!(matches!(
            store.put_if_current(None, &second),
            Err(ApprovalStoreError::NotCommitted(_))
        ));
        assert_eq!(
            store.load_all().expect("rows"),
            vec![first],
            "nothing renamed after a failed file sync"
        );
        sync.fail_file
            .store(false, std::sync::atomic::Ordering::SeqCst);

        sync.fail_dir
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(
            store.put_if_current(None, &second),
            Err(ApprovalStoreError::CommitUnknown(_))
        ));
        assert_eq!(
            std::mem::take(&mut *sync.calls.lock().expect("calls")),
            vec!["file", "file", "dir"]
        );
        // The unknown commit was truthful: the replacement is on disk, and
        // once the barrier completes it is served as the durable row.
        assert!(
            store
                .read_all_records()
                .expect("visible file")
                .contains(&second)
        );
        sync.fail_dir
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(store.load_all().expect("durable rows").contains(&second));
        assert_eq!(
            std::mem::take(&mut *sync.calls.lock().expect("calls")),
            vec!["file", "dir"],
            "the read re-established both barriers"
        );
    }

    /// Visible directories left by a failed creation barrier are not proof
    /// that their entries became durable in their respective parents.
    #[test]
    fn reopening_after_failed_ancestor_creation_retries_its_parent_barrier() {
        let temp = tempfile::tempdir().expect("tempdir");
        let ancestor = temp.path().join("new-ancestor");
        let parent = ancestor.join("store-parent");
        let path = parent.join("approvals.json");
        // The store syncs each entry in its real parent: on macOS the
        // tempdir is reached through the /var -> /private/var symlink.
        let required_barrier = std::fs::canonicalize(temp.path()).expect("real temp root");
        let sync = Arc::new(CountedSync::default());
        // Only the barrier publishing new-ancestor fails. The different
        // store-parent barrier may succeed and must not substitute for it.
        *sync.fail_dir_path.lock().expect("failing directory") = Some(required_barrier.clone());
        let first = FileApprovalStore::open_with_sync(path.clone(), sync.clone());
        assert!(matches!(first, Err(ApprovalStoreError::NotCommitted(_))));
        assert!(
            ancestor.is_dir() && parent.is_dir(),
            "creation became visible"
        );
        assert!(!path.exists(), "the first failure preceded store creation");
        assert!(
            sync.dir_paths
                .lock()
                .expect("directory paths")
                .contains(&required_barrier)
        );
        sync.dir_paths.lock().expect("directory paths").clear();

        let retry = FileApprovalStore::open_with_sync(path.clone(), sync.clone());
        assert!(
            matches!(&retry, Err(ApprovalStoreError::NotCommitted(_))),
            "visible ancestors must not bypass their failed parent barrier: {retry:?}"
        );
        assert!(
            sync.dir_paths
                .lock()
                .expect("directory paths")
                .contains(&required_barrier)
        );

        *sync.fail_dir_path.lock().expect("failing directory") = None;
        sync.dir_paths.lock().expect("directory paths").clear();
        let recovered = FileApprovalStore::open_with_sync(path, sync.clone())
            .expect("all required barriers now succeed");
        assert!(
            sync.dir_paths
                .lock()
                .expect("directory paths")
                .contains(&required_barrier)
        );
        assert!(
            recovered
                .load_all()
                .expect("durable empty store")
                .is_empty()
        );
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        recovered
            .put_if_current(None, &record)
            .expect("durable insert");
        assert_eq!(
            recovered.get(&record.approval_id).expect("durable row"),
            Some(record)
        );
    }

    /// The directories whose entries the path to `directory` traverses: the
    /// filesystem root and every directory between it and `directory`,
    /// `directory` itself left out. `directory` holds no symlink.
    fn ancestors_of(directory: &Path) -> Vec<PathBuf> {
        directory.ancestors().skip(1).map(PathBuf::from).collect()
    }

    /// The empty store an open publishes where it finds no store file, laid
    /// down as an earlier process left it: settled, no marker beside it.
    fn settled_empty_store(path: &Path) -> Vec<u8> {
        std::fs::create_dir_all(path.parent().expect("the store's directory"))
            .expect("the store's directory");
        let bytes =
            serde_json::to_vec_pretty(&ApprovalStoreFile::default()).expect("serialize approvals");
        std::fs::write(path, &bytes).expect("an empty store");
        bytes
    }

    /// The path of the marker a commit leaves beside the store at `path`.
    fn marker_beside(path: &Path) -> PathBuf {
        let mut marker = path.to_path_buf().into_os_string();
        marker.push(".unsynced");
        PathBuf::from(marker)
    }

    /// Whether `calls` are the barriers of an instance that settles another
    /// owner's unfinished commit before it has made its own walk: the walk,
    /// one directory barrier per level and at least one, then the
    /// settlement's two.
    fn is_a_walk_then_a_settlement(calls: &[&'static str]) -> bool {
        matches!(
            calls.split_last_chunk::<2>(),
            Some((walk, ["file", "dir"]))
                if !walk.is_empty() && walk.iter().all(|call| *call == "dir")
        )
    }

    /// The open of a settled store without a record still resolves its path
    /// and opens every directory of it, the store's own last, and makes no
    /// barrier on any of them.
    #[test]
    fn an_open_of_a_settled_store_without_a_record_opens_every_level_and_syncs_none() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realm");
        let path = directory.join("approvals.json");
        settled_empty_store(&path);
        let sync = Arc::new(CountedSync::default());
        let store = FileApprovalStore::open_with_sync(path, sync.clone())
            .expect("the open of a settled store");
        assert!(
            sync.calls.lock().expect("calls").is_empty(),
            "no barrier is owed at this open"
        );
        let opened = std::mem::take(&mut *sync.opened_paths.lock().expect("opened directories"));
        let mut expected = ancestors_of(&directory);
        expected.reverse();
        expected.push(directory);
        assert_eq!(
            opened, expected,
            "every directory of the path from the root down, then the store's own"
        );
        assert!(store.load_all().expect("no record").is_empty());
    }

    /// An ancestor of a settled store without a record that can be searched
    /// but no longer opened is reported by the open, not by the first
    /// record: a host says at its start that its approval store is
    /// unavailable.
    #[cfg(unix)]
    #[test]
    fn an_unopenable_ancestor_of_a_settled_store_is_reported_at_the_open() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().expect("tempdir");
        let ancestor = temp.path().join("ancestor");
        let path = ancestor.join("realm").join("approvals.json");
        settled_empty_store(&path);
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        // Searchable, not readable: every entry below still resolves, the
        // directory itself cannot be opened.
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o311))
            .expect("make the ancestor unopenable");
        if File::open(&ancestor).is_ok() {
            // This user is not bound by the mode (a privileged run): the
            // case cannot be made here.
            std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o755))
                .expect("restore the ancestor");
            return;
        }
        let opened = FileApprovalStore::open(&path);
        let first_record = opened
            .as_ref()
            .ok()
            .map(|store| store.put_if_current(None, &record));
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o755))
            .expect("restore the ancestor");
        assert!(
            matches!(opened, Err(ApprovalStoreError::NotCommitted(_))),
            "the open did not report an ancestor that cannot be opened; the first record \
             stored through it then answered {first_record:?}"
        );
    }

    /// An instance that opened a settled store without a record has synced
    /// every level of its own path by the time it serves a record another
    /// owner committed: that owner made its own path durable, not this one's.
    #[test]
    fn an_instance_makes_its_path_durable_before_the_first_record_it_serves() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realm");
        let path = directory.join("approvals.json");
        settled_empty_store(&path);
        let reader_sync = Arc::new(CountedSync::default());
        let reader = FileApprovalStore::open_with_sync(path.clone(), reader_sync.clone())
            .expect("the reader opens the settled store");
        assert!(reader.load_all().expect("history read at open").is_empty());
        assert!(
            reader.load_all().expect("a read of no record").is_empty(),
            "a store without a record is read without a walk"
        );
        assert!(
            reader_sync.calls.lock().expect("calls").is_empty(),
            "no barrier is owed for a read that serves no record"
        );

        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        FileApprovalStore::open(&path)
            .expect("another owner")
            .put_if_current(None, &record)
            .expect("another owner's record");

        assert_eq!(
            reader.get(&record.approval_id).expect("the served row"),
            Some(record)
        );
        let synced = std::mem::take(&mut *reader_sync.dir_paths.lock().expect("directory paths"));
        let missing: Vec<PathBuf> = ancestors_of(&directory)
            .into_iter()
            .filter(|ancestor| !synced.contains(ancestor))
            .collect();
        assert!(
            missing.is_empty(),
            "the reader served a record without having synced {} of the {} levels of its \
             path; it synced {synced:?}",
            missing.len(),
            ancestors_of(&directory).len()
        );
    }

    /// The same for another owner's unfinished commit: an instance whose
    /// open owed no walk makes its own path durable before it settles the
    /// marker and serves what the commit left.
    #[test]
    fn an_instance_makes_its_path_durable_before_it_settles_another_owners_commit() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realm");
        let path = directory.join("approvals.json");
        settled_empty_store(&path);
        let reader_sync = Arc::new(CountedSync::default());
        let reader = FileApprovalStore::open_with_sync(path.clone(), reader_sync.clone())
            .expect("the reader opens the settled store");
        assert!(reader.load_all().expect("history read at open").is_empty());

        // Another owner stores one record, then a second whose directory
        // barrier fails: its bytes are visible and its marker stays.
        let service = ApprovalService::new();
        let first = service.request(request()).expect("request approval");
        let second = service.request(request()).expect("request approval");
        let writer_sync = Arc::new(CountedSync::default());
        let writer = FileApprovalStore::open_with_sync(path.clone(), writer_sync.clone())
            .expect("another owner");
        writer
            .put_if_current(None, &first)
            .expect("another owner's record");
        writer_sync
            .fail_dir
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(
            writer.put_if_current(None, &second),
            Err(ApprovalStoreError::CommitUnknown(_))
        ));
        assert!(marker_beside(&path).exists(), "the unfinished commit");

        let served = reader.load_all().expect("the settled history");
        assert!(served.contains(&first) && served.contains(&second));
        let calls = std::mem::take(&mut *reader_sync.calls.lock().expect("calls"));
        let synced = std::mem::take(&mut *reader_sync.dir_paths.lock().expect("directory paths"));
        for level in ancestors_of(&directory) {
            assert!(
                synced.contains(&level),
                "the reader settled another owner's commit without a barrier on {}: {synced:?}",
                level.display()
            );
        }
        assert!(
            is_a_walk_then_a_settlement(&calls),
            "the walk, then the settlement's two barriers: {calls:?}"
        );
        assert!(!marker_beside(&path).exists(), "the commit is settled");
    }

    /// A caller that has returned from the open that created the store
    /// finds every level of the path behind its barrier, and the store's
    /// own directory behind the one that published the empty store.
    #[test]
    fn the_creating_open_returns_with_every_level_durable() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realms").join("realm");
        let path = directory.join("approvals.json");
        let sync = Arc::new(CountedSync::default());
        let store = FileApprovalStore::open_with_sync(path.clone(), sync.clone())
            .expect("the creating open");
        let synced = std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"));
        for level in ancestors_of(&directory) {
            assert!(
                synced.contains(&level),
                "the creating open returned without a barrier on {}: {synced:?}",
                level.display()
            );
        }
        assert!(
            synced.contains(&directory),
            "the store's own directory, for the published empty store: {synced:?}"
        );
        assert!(path.exists() && !marker_beside(&path).exists());
        assert!(store.load_all().expect("no record").is_empty());
    }

    /// Every barrier of a walk is issued, also after one has failed and
    /// also on a path of more levels than are in flight at once; the walk
    /// then fails.
    #[test]
    fn a_failed_barrier_does_not_keep_the_rest_of_a_long_walk_from_being_issued() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let mut directory = real_root.clone();
        for level in 0..20 {
            directory.push(format!("level-{level}"));
        }
        let path = directory.join("approvals.json");
        let sync = Arc::new(CountedSync::default());
        // The barrier on the temporary root is among the first of the walk.
        *sync.fail_dir_path.lock().expect("failing directory") = Some(real_root);
        let opened = FileApprovalStore::open_with_sync(path.clone(), sync.clone());
        assert!(matches!(opened, Err(ApprovalStoreError::NotCommitted(_))));
        assert!(!path.exists(), "nothing is created behind a failed walk");
        let synced = std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"));
        let levels = ancestors_of(&directory);
        assert!(levels.len() > 16, "more levels than are in flight at once");
        let missing: Vec<&PathBuf> = levels
            .iter()
            .filter(|level| !synced.contains(level))
            .collect();
        assert!(
            missing.is_empty(),
            "{} of {} barriers were never issued after one failed: {missing:?}",
            missing.len(),
            levels.len()
        );
    }

    /// A barrier that panics is a failed barrier: the walk refuses and the
    /// caller is not unwound.
    #[test]
    fn a_barrier_that_panics_fails_the_walk() {
        #[derive(Debug)]
        struct PanickingBarrier {
            at: PathBuf,
        }

        impl DurableSync for PanickingBarrier {
            fn sync_file(&self, _file: &File) -> std::io::Result<()> {
                Ok(())
            }

            fn sync_dir(&self, dir: &Path) -> std::io::Result<()> {
                assert_ne!(dir, self.at.as_path(), "this barrier panics");
                Ok(())
            }
        }

        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let path = real_root.join("realm").join("approvals.json");
        // The last level of the walk: the directory that holds the store's
        // own directory.
        let sync = Arc::new(PanickingBarrier { at: real_root });
        let opened = FileApprovalStore::open_with_sync(path.clone(), sync);
        assert!(
            matches!(opened, Err(ApprovalStoreError::NotCommitted(_))),
            "a panicking barrier fails the walk: {opened:?}"
        );
        assert!(!path.exists(), "nothing is created behind a failed walk");
    }

    /// A store file that holds no record, with no marker of an unfinished
    /// commit beside it, owes no barrier: opening it issues no sync, however
    /// often, and leaves its bytes as they are. Its reads answer no row. A
    /// store file of no length holds no record either.
    #[test]
    fn an_open_of_a_settled_store_without_a_record_issues_no_barrier() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("realm").join("approvals.json");
        let sync = Arc::new(CountedSync::default());
        let absent = ApprovalService::new()
            .request(request())
            .expect("request approval")
            .approval_id;

        for bytes in [settled_empty_store(&path), Vec::new()] {
            std::fs::write(&path, &bytes).expect("a store without a record");
            for open in ["the first open", "the second open"] {
                let store = FileApprovalStore::open_with_sync(path.clone(), sync.clone())
                    .expect("open a settled store without a record");
                assert!(store.load_all().expect("history read at open").is_empty());
                assert!(store.load_all().expect("locked read").is_empty());
                assert_eq!(store.get(&absent).expect("locked read of one row"), None);
                assert!(
                    sync.calls.lock().expect("calls").is_empty(),
                    "{open}: no barrier for a settled store without a record: {:?}",
                    sync.calls.lock().expect("calls")
                );
                assert_eq!(
                    std::fs::read(&path).expect("store bytes"),
                    bytes,
                    "{open} leaves the store as it found it"
                );
            }
        }
    }

    /// An instance whose open owed no walk makes it before its first commit:
    /// every directory from the filesystem root down to the one that holds
    /// the store's directory is synced before the commit's own two barriers.
    /// A later record pays those two only.
    #[test]
    fn the_first_record_after_an_open_without_a_walk_makes_the_whole_path_durable() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realm");
        let path = directory.join("approvals.json");
        settled_empty_store(&path);
        let sync = Arc::new(CountedSync::default());
        let store =
            FileApprovalStore::open_with_sync(path, sync.clone()).expect("open approval store");
        assert!(
            sync.calls.lock().expect("calls").is_empty(),
            "the open issued no barrier: {:?}",
            sync.calls.lock().expect("calls")
        );

        let service = ApprovalService::new();
        let first = service.request(request()).expect("request approval");
        store.put_if_current(None, &first).expect("first record");
        let calls = std::mem::take(&mut *sync.calls.lock().expect("calls"));
        assert!(
            calls.ends_with(&["file", "dir"])
                && calls[..calls.len() - 2].iter().all(|call| *call == "dir"),
            "the walk's directory barriers, then the commit's file and directory: {calls:?}"
        );
        let mut synced = std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"));
        assert_eq!(
            synced.pop().as_deref(),
            Some(directory.as_path()),
            "the commit's own directory barrier comes last"
        );
        for ancestor in ancestors_of(&directory) {
            assert!(
                synced.contains(&ancestor),
                "the walk synced {}: {synced:?}",
                ancestor.display()
            );
        }
        assert_eq!(
            synced.len(),
            ancestors_of(&directory).len(),
            "one barrier per directory: {synced:?}"
        );

        let second = service.request(request()).expect("request approval");
        store.put_if_current(None, &second).expect("second record");
        assert_eq!(
            std::mem::take(&mut *sync.calls.lock().expect("calls")),
            vec!["file", "dir"],
            "a later record pays its own two barriers only"
        );
        let rows = store.load_all().expect("rows");
        assert!(rows.len() == 2 && rows.contains(&first) && rows.contains(&second));
    }

    /// A walk that meets a failing barrier refuses the first record with
    /// nothing written, and the next attempt makes the walk again: a
    /// directory that is visible is not proof that its entry is durable.
    #[test]
    fn a_failed_ancestor_barrier_refuses_the_first_record_until_it_succeeds() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realm");
        let path = directory.join("approvals.json");
        let empty = settled_empty_store(&path);
        let sync = Arc::new(CountedSync::default());
        // Only the barrier that publishes `realm` in its parent fails.
        *sync.fail_dir_path.lock().expect("failing directory") = Some(real_root.clone());
        let store = FileApprovalStore::open_with_sync(path.clone(), sync.clone())
            .expect("an open that owes no barrier meets no failing one");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");

        for attempt in ["the first attempt", "the retry"] {
            let refused = store.put_if_current(None, &record);
            assert!(
                matches!(refused, Err(ApprovalStoreError::NotCommitted(_))),
                "{attempt}: no record past a failed barrier of the walk: {refused:?}"
            );
            assert!(
                std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"))
                    .contains(&real_root),
                "{attempt} made the failing barrier"
            );
            assert!(
                !std::mem::take(&mut *sync.calls.lock().expect("calls")).contains(&"file"),
                "{attempt}: no commit was begun"
            );
            assert_eq!(
                std::fs::read(&path).expect("store bytes"),
                empty,
                "{attempt}: nothing was written"
            );
            assert!(!marker_beside(&path).exists(), "{attempt}: no marker");
        }

        *sync.fail_dir_path.lock().expect("failing directory") = None;
        store
            .put_if_current(None, &record)
            .expect("the walk succeeds, the record commits");
        assert!(
            sync.dir_paths
                .lock()
                .expect("directory paths")
                .contains(&real_root),
            "the walk was made again"
        );
        assert_eq!(
            store.get(&record.approval_id).expect("durable row"),
            Some(record)
        );
    }

    /// A store that holds a record is opened as before: every open repeats
    /// the walk and both barriers before the history is accepted, and an
    /// open whose walk meets a failing barrier is refused, whatever earlier
    /// opens proved.
    #[test]
    fn a_store_that_holds_a_record_repeats_the_walk_at_every_open() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realm");
        let path = directory.join("approvals.json");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        FileApprovalStore::open(&path)
            .expect("first instance")
            .put_if_current(None, &record)
            .expect("committed row");

        for open in ["the first reopen", "the second reopen"] {
            let sync = Arc::new(CountedSync::default());
            let store = FileApprovalStore::open_with_sync(path.clone(), sync.clone())
                .expect("reopen a store that holds a record");
            let calls = std::mem::take(&mut *sync.calls.lock().expect("calls"));
            assert!(
                calls.ends_with(&["file", "dir"])
                    && calls[..calls.len() - 2].iter().all(|call| *call == "dir"),
                "{open}: the walk, then the store file and its directory: {calls:?}"
            );
            let synced = std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"));
            for ancestor in ancestors_of(&directory) {
                assert!(
                    synced.contains(&ancestor),
                    "{open} synced {}: {synced:?}",
                    ancestor.display()
                );
            }
            assert_eq!(
                store.load_all().expect("accepted history"),
                vec![record.clone()]
            );
            // The walk of the open stands for this instance's commits.
            let mut decided = record.clone();
            decided.status = meerkat_core::ApprovalStatus::Denied;
            store
                .put_if_current(Some(&record), &decided)
                .expect("commit after the open");
            assert_eq!(
                std::mem::take(&mut *sync.calls.lock().expect("calls")),
                vec!["file", "dir"],
                "{open}: a commit after it pays its own two barriers only"
            );
            store
                .put_if_current(Some(&decided), &record)
                .expect("restore the row for the next open");
        }

        let failing = Arc::new(CountedSync::default());
        *failing.fail_dir_path.lock().expect("failing directory") = Some(real_root.clone());
        for attempt in ["the first attempt", "the retry"] {
            assert!(
                matches!(
                    FileApprovalStore::open_with_sync(path.clone(), failing.clone()),
                    Err(ApprovalStoreError::NotCommitted(_))
                ),
                "{attempt}: a record is not accepted past a failed barrier of the walk"
            );
            assert!(
                std::mem::take(&mut *failing.dir_paths.lock().expect("directory paths"))
                    .contains(&real_root),
                "{attempt} made the failing barrier"
            );
        }
        *failing.fail_dir_path.lock().expect("failing directory") = None;
        let recovered = FileApprovalStore::open_with_sync(path, failing)
            .expect("all required barriers now succeed");
        assert_eq!(recovered.load_all().expect("durable row"), vec![record]);
    }

    /// A marker beside a store file that holds no record is an unfinished
    /// commit, not a settled store: the open walks and runs both barriers
    /// before it accepts the history, and the marker goes.
    #[test]
    fn a_marker_beside_a_store_without_a_record_keeps_the_barriers() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let directory = real_root.join("realm");
        let path = directory.join("approvals.json");
        let empty = settled_empty_store(&path);
        let marker = marker_beside(&path);
        std::fs::write(&marker, b"").expect("the marker of an unfinished commit");

        let sync = Arc::new(CountedSync::default());
        let store = FileApprovalStore::open_with_sync(path.clone(), sync.clone())
            .expect("open beside the marker");
        let calls = std::mem::take(&mut *sync.calls.lock().expect("calls"));
        assert!(
            calls.ends_with(&["file", "dir"])
                && calls[..calls.len() - 2].iter().all(|call| *call == "dir"),
            "the walk, then the store file and its directory: {calls:?}"
        );
        let synced = std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"));
        for ancestor in ancestors_of(&directory) {
            assert!(
                synced.contains(&ancestor),
                "the open synced {}: {synced:?}",
                ancestor.display()
            );
        }
        assert!(!marker.exists(), "the barriers settled the marker");
        assert!(store.load_all().expect("accepted history").is_empty());
        assert_eq!(std::fs::read(&path).expect("store bytes"), empty);
    }

    /// Directory barriers that tell whether two of them were ever in flight
    /// at once: the first one made waits, for a bounded time, for a second.
    #[derive(Debug, Default)]
    struct OverlapSync {
        /// The barriers in flight, and whether two ever were at once.
        in_flight: std::sync::Mutex<(usize, bool)>,
        second: std::sync::Condvar,
        waited: std::sync::atomic::AtomicBool,
        directories: std::sync::atomic::AtomicUsize,
    }

    impl OverlapSync {
        fn overlapped(&self) -> bool {
            self.in_flight.lock().expect("barriers in flight").1
        }
    }

    impl DurableSync for OverlapSync {
        fn sync_file(&self, _file: &File) -> std::io::Result<()> {
            Ok(())
        }

        fn sync_dir(&self, _dir: &Path) -> std::io::Result<()> {
            use std::sync::atomic::Ordering;
            self.directories.fetch_add(1, Ordering::SeqCst);
            let mut in_flight = self.in_flight.lock().expect("barriers in flight");
            in_flight.0 += 1;
            if in_flight.0 > 1 {
                in_flight.1 = true;
                self.second.notify_all();
            } else if !self.waited.swap(true, Ordering::SeqCst) {
                let (waiting, _timed_out) = self
                    .second
                    .wait_timeout_while(in_flight, std::time::Duration::from_secs(2), |seen| {
                        !seen.1
                    })
                    .expect("barriers in flight");
                in_flight = waiting;
            }
            in_flight.0 -= 1;
            Ok(())
        }
    }

    /// The walk issues its directory barriers together: it does not wait
    /// for one before it issues the next, and what follows it goes on only
    /// when every one of them has succeeded.
    #[test]
    fn the_walk_issues_its_directory_barriers_together() {
        use std::sync::atomic::Ordering;

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp
            .path()
            .join("one")
            .join("two")
            .join("three")
            .join("approvals.json");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        FileApprovalStore::open(&path)
            .expect("first instance")
            .put_if_current(None, &record)
            .expect("committed row");

        let sync = Arc::new(OverlapSync::default());
        let store = FileApprovalStore::open_with_sync(path, sync.clone())
            .expect("open a store that holds a record");
        assert!(
            sync.directories.load(Ordering::SeqCst) > 4,
            "the walk covers every level of the path"
        );
        assert!(
            sync.overlapped(),
            "two directory barriers of the walk were in flight at once"
        );
        assert_eq!(store.load_all().expect("accepted history"), vec![record]);
    }

    /// Tells, for each directory barrier, whether the store's lock was free
    /// when it was made: the walk's barriers apart from the one a commit
    /// (or the open) makes for the store's own directory.
    #[derive(Debug)]
    struct LockProbeSync {
        lock_path: PathBuf,
        directory: PathBuf,
        /// One probe at a time: the walk's barriers, made together, must not
        /// meet each other's probe.
        probing: std::sync::Mutex<()>,
        walk: std::sync::Mutex<Vec<bool>>,
        own: std::sync::Mutex<Vec<bool>>,
    }

    impl LockProbeSync {
        fn beside(path: &Path) -> Arc<Self> {
            let mut lock = path.to_path_buf().into_os_string();
            lock.push(".lock");
            Arc::new(Self {
                lock_path: PathBuf::from(lock),
                directory: path.parent().expect("the store's directory").to_path_buf(),
                probing: std::sync::Mutex::new(()),
                walk: std::sync::Mutex::new(Vec::new()),
                own: std::sync::Mutex::new(Vec::new()),
            })
        }

        /// Whether no owner holds the store's lock, shared or exclusive. The
        /// probe asks for the exclusive lock, which a reader's shared hold
        /// refuses as a writer's does, and gives it back when it ends.
        fn lock_is_free(&self) -> std::io::Result<bool> {
            let _one_at_a_time = self.probing.lock().expect("one probe at a time");
            let probe = match OpenOptions::new().read(true).open(&self.lock_path) {
                Ok(probe) => probe,
                // No sidecar yet: nobody can hold it.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
                Err(error) => return Err(error),
            };
            match probe.try_lock() {
                Ok(()) => Ok(true),
                Err(TryLockError::WouldBlock) => Ok(false),
                Err(TryLockError::Error(error)) => Err(error),
            }
        }

        fn take(&self) -> (Vec<bool>, Vec<bool>) {
            (
                std::mem::take(&mut *self.walk.lock().expect("walk barriers")),
                std::mem::take(&mut *self.own.lock().expect("own barriers")),
            )
        }
    }

    impl DurableSync for LockProbeSync {
        fn sync_file(&self, _file: &File) -> std::io::Result<()> {
            Ok(())
        }

        fn sync_dir(&self, dir: &Path) -> std::io::Result<()> {
            let free = self.lock_is_free()?;
            let seen = if dir == self.directory {
                &self.own
            } else {
                &self.walk
            };
            seen.lock().expect("barriers").push(free);
            Ok(())
        }
    }

    /// The walk is made while the store's lock is free, at an open, before
    /// a first commit and before a first served record alike, so no other
    /// owner of the store meets a held lock for as long as the walk takes.
    /// The barrier for the store's own directory is made under the lock,
    /// which the probe sees as held.
    #[test]
    fn the_walk_is_made_without_the_store_lock() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let path = real_root.join("realm").join("approvals.json");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");

        // An open that finds no store file: the walk, then the empty store.
        let sync = LockProbeSync::beside(&path);
        let created = FileApprovalStore::open_with_sync(path.clone(), sync.clone())
            .expect("create the store");
        let (walk, own) = sync.take();
        assert!(
            !walk.is_empty() && walk.iter().all(|free| *free),
            "the creating open walked with the lock free: {walk:?}"
        );
        assert_eq!(
            own,
            vec![false],
            "the empty store's directory barrier is made under the lock"
        );
        drop(created);

        // The first record of an instance whose open owed no walk. A second
        // such instance is opened beside it, to serve that record below.
        let sync = LockProbeSync::beside(&path);
        let store = FileApprovalStore::open_with_sync(path.clone(), sync.clone())
            .expect("open the settled store");
        let reader_sync = LockProbeSync::beside(&path);
        let reader = FileApprovalStore::open_with_sync(path.clone(), reader_sync.clone())
            .expect("a second open of the settled store");
        sync.take();
        store.put_if_current(None, &record).expect("first record");
        let (walk, own) = sync.take();
        assert!(
            !walk.is_empty() && walk.iter().all(|free| *free),
            "the first record's walk is made before the commit lock is taken: {walk:?}"
        );
        assert_eq!(
            own,
            vec![false],
            "the commit's directory barrier is made under the lock"
        );
        drop(store);

        // The first record of another owner that an instance serves: its
        // walk is made between its two looks at the store, with no lock
        // held, its own shared one included.
        assert_eq!(reader_sync.take(), (Vec::new(), Vec::new()));
        assert_eq!(
            reader.get(&record.approval_id).expect("the served row"),
            Some(record.clone())
        );
        let (walk, own) = reader_sync.take();
        assert!(
            !walk.is_empty() && walk.iter().all(|free| *free),
            "the walk before a served record is made with the lock free: {walk:?}"
        );
        assert!(
            own.is_empty(),
            "a read that settles nothing makes no barrier of its own: {own:?}"
        );
        drop(reader);

        // An open of a store that holds a record.
        let sync = LockProbeSync::beside(&path);
        let reopened = FileApprovalStore::open_with_sync(path, sync.clone())
            .expect("reopen a store that holds a record");
        let (walk, own) = sync.take();
        assert!(
            !walk.is_empty() && walk.iter().all(|free| *free),
            "the reopening walk is made with the lock free: {walk:?}"
        );
        assert_eq!(
            own,
            vec![false],
            "the history's directory barrier is made under the lock"
        );
        assert_eq!(reopened.load_all().expect("accepted history"), vec![record]);
    }

    /// What an open without a barrier rests on: no writer removes a record
    /// or replaces a store that holds one with an empty one. The store file
    /// is published from two places: the open, where no store file exists,
    /// and the put, which has read every record under the lock and adds or
    /// replaces one. The put's writer refuses a store with no record, every
    /// record a store held before a commit is in the store after it, and an
    /// open leaves a store that holds a record as it found it.
    #[test]
    fn no_writer_removes_a_record_or_empties_a_store() {
        // The store file's writers, in the source outside the tests.
        let source = include_str!("approval_file_store.rs");
        let production = source
            .split("#[cfg(test)]")
            .next()
            .expect("the source before its tests");
        let calls = |call: &str| production.matches(call).count();
        assert_eq!(
            (calls("self.publish("), calls("store.publish(")),
            (2, 0),
            "the store file is published by its two guarded writers only"
        );
        assert_eq!(
            (
                calls("store.create_empty_store("),
                calls("self.create_empty_store(")
            ),
            (1, 0),
            "an empty store is published from one place, the open"
        );
        assert_eq!(
            (calls("self.write_all("), calls("store.write_all(")),
            (1, 0),
            "records are published from one place, the put"
        );
        for other_writer in [
            "remove_file(&self.path)",
            "remove_file(&store.path)",
            "File::create(&self.path)",
            "fs::write(&self.path",
            "set_len(",
        ] {
            assert!(
                !production.contains(other_writer),
                "nothing but the writers touches the store file: {other_writer}"
            );
        }

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let store = FileApprovalStore::open(&path).expect("open approval store");
        let service = ApprovalService::new();
        let first = service.request(request()).expect("request approval");
        let second = service.request(request()).expect("request approval");
        store.put_if_current(None, &first).expect("first record");
        store.put_if_current(None, &second).expect("second record");
        let mut decided = first.clone();
        decided.status = meerkat_core::ApprovalStatus::Denied;
        store
            .put_if_current(Some(&first), &decided)
            .expect("replace the first record");
        let stored = store.load_all().expect("rows");
        assert!(
            stored.len() == 2 && stored.contains(&decided) && stored.contains(&second),
            "an insert and a replacement keep every other record: {stored:?}"
        );

        // The put's writer refuses to publish a store with no record.
        let bytes = std::fs::read(&path).expect("store bytes");
        assert!(matches!(
            store.write_all(&BTreeMap::new()),
            Err(ApprovalStoreError::NotCommitted(_))
        ));
        assert_eq!(
            std::fs::read(&path).expect("store bytes"),
            bytes,
            "the refused write left the store as it was"
        );
        assert!(!marker_beside(&path).exists());

        // An open rewrites nothing of a store that holds a record, also
        // when it finds the marker of an unfinished commit beside it.
        drop(store);
        drop(FileApprovalStore::open(&path).expect("reopen"));
        assert_eq!(std::fs::read(&path).expect("store bytes"), bytes);
        std::fs::write(marker_beside(&path), b"").expect("the marker of an unfinished commit");
        let settled = FileApprovalStore::open(&path).expect("reopen beside the marker");
        assert_eq!(std::fs::read(&path).expect("store bytes"), bytes);
        assert!(!marker_beside(&path).exists());
        let stored = settled.load_all().expect("rows");
        assert!(stored.len() == 2 && stored.contains(&decided) && stored.contains(&second));
    }

    /// Visible replacement bytes do not resolve a failed durability barrier.
    /// Recovery acknowledges the same decision; it never repeats the decision.
    #[test]
    fn reconciliation_waits_for_directory_durability() {
        use meerkat_core::{ApprovalError, ApprovalStatus};

        let temp = tempfile::tempdir().expect("tempdir");
        let sync = Arc::new(CountedSync::default());
        let store = Arc::new(
            FileApprovalStore::open_with_sync(temp.path().join("approvals.json"), sync.clone())
                .expect("open approval store"),
        );
        let service = ApprovalService::with_store(store.clone()).expect("service");
        let pending = service
            .request(request())
            .expect("durable pending approval");
        let id = pending.approval_id;
        sync.fail_dir
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            service.decide(
                &id,
                ApprovalDecision::Approve,
                ApprovalPrincipalId::new("human:bob").expect("principal"),
                None,
                None,
            ),
            Err(ApprovalError::StoreCommitUnknown {
                approval_id: id.clone(),
            })
        );

        // Inspect raw visibility without invoking the recovery API under test.
        let mut visible_rows = store.read_all_records().expect("visible file");
        assert_eq!(visible_rows.len(), 1);
        let visible = visible_rows.pop().expect("visible decision");
        assert_eq!(visible.approval_id, id);
        assert_eq!(visible.status, ApprovalStatus::Approved);
        assert_eq!(
            visible.decision.as_ref().map(|decision| decision.decision),
            Some(ApprovalDecision::Approve)
        );
        let visible_bytes = std::fs::read(store.path()).expect("visible replacement bytes");

        let unresolved = service.reconcile(&id);
        sync.fail_dir
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(
            matches!(unresolved, Err(ApprovalError::StoreUnavailable(_))),
            "readable bytes must not clear unknown durability: {unresolved:?}"
        );

        let reconciled = service
            .reconcile(&id)
            .expect("durability is available again");
        assert_eq!(
            reconciled, visible,
            "recovery preserves the exact decision record"
        );
        assert_eq!(service.get(&id).expect("reconciled row"), reconciled);
        assert_eq!(
            service.decide(
                &id,
                ApprovalDecision::Deny,
                ApprovalPrincipalId::new("human:bob").expect("principal"),
                None,
                None,
            ),
            Err(ApprovalError::AlreadyDecided { approval_id: id })
        );
        assert_eq!(
            std::fs::read(store.path()).expect("unchanged decision bytes"),
            visible_bytes,
            "recovery must not repeat or replace the decision"
        );
    }

    /// A second instance opened before another instance's unknown commit
    /// never serves the visible but unsynced bytes: it resolves the on-disk
    /// marker with its own barriers, or is unavailable. Its open owed no
    /// walk (the store held no record then), so its own walk comes first.
    #[test]
    fn another_instance_honours_the_unknown_commit_marker() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let writer_sync = Arc::new(CountedSync::default());
        let writer = FileApprovalStore::open_with_sync(path.clone(), writer_sync.clone())
            .expect("writer instance");
        let reader_sync = Arc::new(CountedSync::default());
        let reader = FileApprovalStore::open_with_sync(path, reader_sync.clone())
            .expect("reader instance opened before the failure");
        assert!(reader.load_all().expect("open history").is_empty());
        std::mem::take(&mut *reader_sync.calls.lock().expect("calls"));

        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        writer_sync
            .fail_dir
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(
            writer.put_if_current(None, &record),
            Err(ApprovalStoreError::CommitUnknown(_))
        ));
        assert!(
            writer.marker_path.exists(),
            "the unknown commit is marked on disk"
        );

        reader_sync
            .fail_dir
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(
            matches!(reader.load_all(), Err(ApprovalStoreError::NotCommitted(_))),
            "a failed barrier keeps the other instance unavailable"
        );
        assert!(matches!(
            reader.get(&record.approval_id),
            Err(ApprovalStoreError::NotCommitted(_))
        ));
        assert!(
            reader.marker_path.exists(),
            "an instance whose barriers fail settles nothing"
        );
        reader_sync
            .fail_dir
            .store(false, std::sync::atomic::Ordering::SeqCst);
        std::mem::take(&mut *reader_sync.calls.lock().expect("calls"));
        assert_eq!(reader.load_all().expect("durable rows"), vec![record]);
        let calls = std::mem::take(&mut *reader_sync.calls.lock().expect("calls"));
        assert!(
            is_a_walk_then_a_settlement(&calls),
            "the other instance made its path durable and established durability before \
             serving: {calls:?}"
        );
        assert!(!reader.marker_path.exists());

        // The walk is made once: a later settlement by the same instance
        // makes the settlement's two barriers alone.
        let second = ApprovalService::new()
            .request(request())
            .expect("request approval");
        assert!(matches!(
            writer.put_if_current(None, &second),
            Err(ApprovalStoreError::CommitUnknown(_))
        ));
        assert!(reader.load_all().expect("durable rows").contains(&second));
        assert_eq!(
            std::mem::take(&mut *reader_sync.calls.lock().expect("calls")),
            vec!["file", "dir"],
            "an instance that has walked settles with the two barriers alone"
        );
    }

    /// Holds the writer inside its post-rename directory sync, then fails it.
    #[derive(Debug)]
    struct HeldDirSync {
        entered: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl DurableSync for HeldDirSync {
        fn sync_file(&self, _file: &File) -> std::io::Result<()> {
            Ok(())
        }

        fn sync_dir(&self, _dir: &Path) -> std::io::Result<()> {
            let Some(entered) = self.entered.lock().expect("entered").take() else {
                return Ok(());
            };
            entered.send(()).expect("announce the window");
            self.release
                .lock()
                .expect("release")
                .recv()
                .expect("release the window");
            Err(std::io::Error::other("directory sync refused"))
        }
    }

    /// A read racing the window between the rename and its directory sync
    /// is contention; once the commit reports an unknown outcome, the read
    /// resolves the marker before serving the bytes.
    #[test]
    fn a_read_in_the_rename_to_sync_window_never_serves_unsynced_bytes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let held = Arc::new(HeldDirSync {
            entered: std::sync::Mutex::new(None),
            release: std::sync::Mutex::new(release_rx),
        });
        let writer = Arc::new(
            FileApprovalStore::open_with_sync(path.clone(), held.clone()).expect("writer instance"),
        );
        let reader_sync = Arc::new(CountedSync::default());
        let reader = Arc::new(
            FileApprovalStore::open_with_sync(path, reader_sync.clone()).expect("reader instance"),
        );
        assert!(reader.load_all().expect("open history").is_empty());
        std::mem::take(&mut *reader_sync.calls.lock().expect("calls"));

        // Hold only the commit's post-rename directory sync.
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *held.entered.lock().expect("entered") = Some(entered_tx);
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        let commit = {
            let writer = Arc::clone(&writer);
            let record = record.clone();
            std::thread::spawn(move || writer.put_if_current(None, &record))
        };
        entered_rx.recv().expect("the commit is inside the window");
        assert!(
            writer
                .read_all_records()
                .expect("visible file")
                .contains(&record),
            "the replacement is already visible"
        );

        assert_eq!(
            reader.load_all(),
            Err(ApprovalStoreError::Contended),
            "a read in the window is contention, never the visible bytes"
        );
        release_tx.send(()).expect("release the commit");
        assert!(matches!(
            commit.join().expect("commit thread"),
            Err(ApprovalStoreError::CommitUnknown(_))
        ));
        assert_eq!(reader.load_all().expect("durable rows"), vec![record]);
        // The reader's open owed no walk (the store held no record then),
        // so its own walk precedes the settlement's two barriers.
        let calls = std::mem::take(&mut *reader_sync.calls.lock().expect("calls"));
        assert!(
            is_a_walk_then_a_settlement(&calls),
            "the read made its path durable and established durability before serving the \
             bytes: {calls:?}"
        );
    }

    /// A service built right after open loads the history read under the
    /// open lock, so another owner's commit in between cannot make the
    /// service unavailable for its lifetime. Later reads are locked, and
    /// this instance's own write supersedes the open snapshot.
    #[test]
    fn service_construction_uses_the_history_read_under_the_open_lock() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        FileApprovalStore::open(&path)
            .expect("first instance")
            .put_if_current(None, &record)
            .expect("committed row");

        let store = Arc::new(FileApprovalStore::open(&path).expect("second instance"));
        let foreign = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("json.lock"))
            .expect("open lock sidecar");
        foreign.try_lock().expect("another owner commits");
        let service = ApprovalService::with_store(store.clone())
            .expect("constructed from the history read at open");
        assert_eq!(
            service.get(&record.approval_id).expect("loaded row"),
            record
        );
        assert_eq!(
            store.load_all(),
            Err(ApprovalStoreError::Contended),
            "later reads are locked"
        );
        foreign.unlock().expect("release");

        let next = ApprovalService::new()
            .request(request())
            .expect("request approval");
        let fresh = FileApprovalStore::open(&path).expect("third instance");
        fresh.put_if_current(None, &next).expect("own write");
        assert_eq!(
            fresh.load_all().expect("rows").len(),
            2,
            "an instance's own write supersedes its open snapshot"
        );
    }

    /// A symlinked ancestor does not hide the real parent entry: the walk
    /// syncs the symlink's own entry and the real directory the new parent
    /// lives in, and a failure on that real directory fails the open.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_ancestor_requires_its_real_parent_entries() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real_root = std::fs::canonicalize(temp.path()).expect("real temp root");
        let base = real_root.join("base");
        let other = real_root.join("other");
        std::fs::create_dir(&base).expect("base");
        std::fs::create_dir(&other).expect("other");
        std::os::unix::fs::symlink(&other, base.join("link")).expect("symlinked ancestor");
        let path = base.join("link").join("new-parent").join("approvals.json");

        let sync = Arc::new(CountedSync::default());
        // Only the real directory holding `new-parent` fails.
        *sync.fail_dir_path.lock().expect("failing directory") = Some(other.clone());
        assert!(matches!(
            FileApprovalStore::open_with_sync(path.clone(), sync.clone()),
            Err(ApprovalStoreError::NotCommitted(_))
        ));
        let walked = std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"));
        assert!(
            walked.contains(&base),
            "the symlink's own entry: {walked:?}"
        );
        assert!(walked.contains(&other), "the real parent entry: {walked:?}");

        *sync.fail_dir_path.lock().expect("failing directory") = None;
        let store = FileApprovalStore::open_with_sync(path, sync.clone())
            .expect("every traversed entry is durable");
        let walked = std::mem::take(&mut *sync.dir_paths.lock().expect("directory paths"));
        assert!(
            walked.contains(&base.join("link").join("new-parent")),
            "creating the store syncs its own directory: {walked:?}"
        );
        assert!(store.load_all().expect("empty store").is_empty());
    }

    /// A store path that is itself a symlink, dangling or not, is refused:
    /// the referent's ancestry is not the chain the open proves.
    #[cfg(unix)]
    #[test]
    fn a_final_symlink_store_path_is_refused() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real = temp.path().join("other").join("data.json");
        let link = temp.path().join("approvals.json");
        std::fs::create_dir(temp.path().join("other")).expect("other");
        std::os::unix::fs::symlink(&real, &link).expect("dangling final symlink");
        assert!(matches!(
            FileApprovalStore::open(&link),
            Err(ApprovalStoreError::NotCommitted(_))
        ));
        assert!(!real.exists(), "nothing was created through the symlink");

        FileApprovalStore::open(&real).expect("real store");
        assert!(matches!(
            FileApprovalStore::open(&link),
            Err(ApprovalStoreError::NotCommitted(_))
        ));
    }

    /// A `get` discards the open history, so a later load is a locked read
    /// that is never older than the `get`.
    #[test]
    fn a_get_after_open_supersedes_the_open_history() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("approvals.json");
        let reader = FileApprovalStore::open(&path).expect("reader opened on an empty store");
        let record = ApprovalService::new()
            .request(request())
            .expect("request approval");
        FileApprovalStore::open(&path)
            .expect("writer")
            .put_if_current(None, &record)
            .expect("committed row");
        assert_eq!(
            reader.get(&record.approval_id).expect("locked read"),
            Some(record.clone())
        );
        assert_eq!(reader.load_all().expect("locked read"), vec![record]);
    }

    /// The store's files are owner-only on Unix whatever the process umask,
    /// as a consumer that requires private files checks them.
    #[cfg(unix)]
    mod private_modes {
        use super::*;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        /// The umasks every scenario runs under: the common default, a
        /// shared-group default, and the private one.
        const UMASKS: [&str; 3] = ["022", "002", "077"];
        /// Set to its umask in the child process a scenario runs in.
        const UMASK_CHILD: &str = "MEERKAT_STORE_TEST_UMASK_CHILD";
        /// Printed by that child, with its umask, once the scenario passed.
        const UMASK_CHILD_DONE: &str = "approval file store scenario passed under umask";

        /// Run `scenario`, the body of this module's test `test`, under each
        /// of `UMASKS`. The umask is process-wide, so the shared test process
        /// never changes it: each run is a child process of this test binary,
        /// started by a shell that sets the umask before exec, that runs
        /// `test` alone.
        fn under_each_umask(test: &str, scenario: impl FnOnce()) {
            if let Some(umask) = std::env::var_os(UMASK_CHILD) {
                scenario();
                println!("\n{UMASK_CHILD_DONE} {}", umask.to_string_lossy());
                return;
            }
            let binary = std::env::current_exe().expect("the test binary");
            let (_, module) = module_path!()
                .split_once("::")
                .expect("a module path within the crate");
            let test_path = format!("{module}::{test}");
            for umask in UMASKS {
                #[allow(clippy::disallowed_methods)] // the test re-runs its own binary
                let output = std::process::Command::new("/bin/sh")
                    .args([
                        "-c",
                        "umask \"$1\" && shift && exec \"$@\"",
                        "approval-store-umask",
                        umask,
                    ])
                    .arg(binary.as_os_str())
                    .args([
                        "--exact",
                        test_path.as_str(),
                        "--nocapture",
                        "--test-threads=1",
                    ])
                    .env(UMASK_CHILD, umask)
                    .output()
                    .expect("start the test under a umask");
                let stdout = String::from_utf8_lossy(&output.stdout);
                let done = format!("{UMASK_CHILD_DONE} {umask}");
                assert!(
                    output.status.success() && stdout.contains(done.as_str()),
                    "{test} failed under umask {umask} ({}):\n{stdout}\n{}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }

        /// The check of a consumer that requires private files: a regular
        /// file with one link, owned by the user the test runs as (the owner
        /// of the directory it created), with no group or other permission
        /// bits.
        fn assert_private(path: &Path) {
            let metadata = std::fs::symlink_metadata(path).expect("file metadata");
            assert_eq!(
                metadata.permissions().mode() & 0o077,
                0,
                "{} is private (mode {:o})",
                path.display(),
                metadata.permissions().mode() & 0o777
            );
            let directory = path.parent().expect("the file's directory");
            let owner = std::fs::metadata(directory)
                .expect("directory metadata")
                .uid();
            assert!(
                metadata.is_file() && metadata.nlink() == 1 && metadata.uid() == owner,
                "{} is a regular file with one link, owned by the test's user: {metadata:?}",
                path.display()
            );
        }

        /// The permission bits of `path`.
        fn mode_bits(path: &Path) -> u32 {
            std::fs::metadata(path)
                .expect("file metadata")
                .permissions()
                .mode()
                & 0o777
        }

        /// Give `path` the permission bits `mode`, as an older version under
        /// a permissive umask left them.
        fn set_mode(path: &Path, mode: u32) {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                .expect("set the file's mode");
        }

        /// The inode `path` names.
        fn inode(path: &Path) -> (u64, u64) {
            let metadata = std::fs::metadata(path).expect("file metadata");
            (metadata.dev(), metadata.ino())
        }

        /// The sidecar `suffix` of the store at `path`, named as the store
        /// names it.
        fn sidecar(path: &Path, suffix: &str) -> PathBuf {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        }

        /// Barriers whose directory sync of `dir` fails: a commit there
        /// ends unknown after its rename and keeps its marker.
        fn failing_dir_sync(dir: &Path) -> Arc<CountedSync> {
            let sync = Arc::new(CountedSync::default());
            *sync.fail_dir_path.lock().expect("failing directory") = Some(dir.to_path_buf());
            sync
        }

        /// A new store is private under any umask: the store file and the
        /// lock file it creates, and the marker of a creation whose commit
        /// ends unknown.
        #[test]
        fn a_new_store_is_private_under_any_umask() {
            under_each_umask("a_new_store_is_private_under_any_umask", || {
                let temp = tempfile::tempdir().expect("tempdir");
                let path = temp.path().join("approvals.json");
                FileApprovalStore::open(&path).expect("open approval store");
                assert_private(&path);
                assert_private(&sidecar(&path, ".lock"));

                let unknown = temp.path().join("unknown.json");
                assert!(matches!(
                    FileApprovalStore::open_with_sync(
                        unknown.clone(),
                        failing_dir_sync(temp.path())
                    ),
                    Err(ApprovalStoreError::CommitUnknown(_))
                ));
                assert_private(&unknown);
                assert_private(&sidecar(&unknown, ".unsynced"));
                assert_private(&sidecar(&unknown, ".lock"));
            });
        }

        /// A commit makes the store file private under any umask, also over
        /// a store file an older version left readable by others: the rename
        /// publishes the commit's own private temporary file.
        #[test]
        fn a_commit_makes_the_store_file_private_under_any_umask() {
            under_each_umask(
                "a_commit_makes_the_store_file_private_under_any_umask",
                || {
                    let temp = tempfile::tempdir().expect("tempdir");
                    let path = temp.path().join("approvals.json");
                    // A store file an older version wrote under the common umask.
                    let older = serde_json::to_vec_pretty(&ApprovalStoreFile::default())
                        .expect("serialize approvals");
                    std::fs::write(&path, older).expect("older store file");
                    set_mode(&path, 0o644);
                    let store = FileApprovalStore::open(&path).expect("open approval store");
                    let service = ApprovalService::new();
                    let first = service.request(request()).expect("request approval");
                    store
                        .put_if_current(None, &first)
                        .expect("commit over the older file");
                    assert_private(&path);
                    let second = service.request(request()).expect("request approval");
                    store
                        .put_if_current(None, &second)
                        .expect("commit over the private file");
                    assert_private(&path);
                    assert_eq!(store.load_all().expect("rows").len(), 2);
                },
            );
        }

        /// A reopened store stays private under any umask, and its commits
        /// keep the lock file the first open created.
        #[test]
        fn a_reopened_store_stays_private_under_any_umask() {
            under_each_umask("a_reopened_store_stays_private_under_any_umask", || {
                let temp = tempfile::tempdir().expect("tempdir");
                let path = temp.path().join("approvals.json");
                let lock = sidecar(&path, ".lock");
                let pending = ApprovalService::new()
                    .request(request())
                    .expect("request approval");
                FileApprovalStore::open(&path)
                    .expect("first open")
                    .put_if_current(None, &pending)
                    .expect("commit");
                let lock_inode = inode(&lock);

                let reopened = FileApprovalStore::open(&path).expect("reopen");
                assert_private(&path);
                assert_private(&lock);
                let mut decided = pending.clone();
                decided.status = meerkat_core::ApprovalStatus::Denied;
                reopened
                    .put_if_current(Some(&pending), &decided)
                    .expect("commit after the reopen");
                assert_private(&path);
                assert_eq!(inode(&lock), lock_inode, "the lock file is never replaced");
                assert_eq!(reopened.load_all().expect("rows"), vec![decided]);
            });
        }

        /// Leftovers readable and writable by everyone never make the store
        /// permissive, under any umask: the temporary file, marker and lock
        /// file of a crashed creation before the store opens, and before a
        /// commit a marker and a temporary file linked to another file. A
        /// commit publishes a temporary file it created new, never a
        /// leftover, and the lock file is tightened on its own inode.
        #[test]
        fn leftover_files_never_make_the_store_permissive_under_any_umask() {
            under_each_umask(
                "leftover_files_never_make_the_store_permissive_under_any_umask",
                || {
                    let temp = tempfile::tempdir().expect("tempdir");
                    let path = temp.path().join("approvals.json");
                    let tmp = path.with_extension("json.tmp");
                    let marker = sidecar(&path, ".unsynced");
                    let lock = sidecar(&path, ".lock");
                    for leftover in [&tmp, &marker, &lock] {
                        std::fs::write(leftover, b"leftover").expect("leftover file");
                        set_mode(leftover, 0o666);
                    }
                    let lock_inode = inode(&lock);

                    // The creation commit ends unknown, so its marker stays.
                    assert!(matches!(
                        FileApprovalStore::open_with_sync(
                            path.clone(),
                            failing_dir_sync(temp.path())
                        ),
                        Err(ApprovalStoreError::CommitUnknown(_))
                    ));
                    assert_private(&path);
                    assert_private(&marker);
                    assert_private(&lock);
                    assert_eq!(
                        inode(&lock),
                        lock_inode,
                        "tightened in place, never replaced"
                    );

                    // The next open's barrier settles the creation. A commit
                    // then finds a marker, and a temporary file that is a link
                    // to another file.
                    let store = FileApprovalStore::open(&path).expect("open approval store");
                    let other = temp.path().join("other");
                    std::fs::write(&other, b"other").expect("other file");
                    set_mode(&other, 0o666);
                    std::fs::hard_link(&other, &tmp).expect("leftover linked to the other file");
                    std::fs::write(&marker, b"leftover").expect("leftover marker");
                    set_mode(&marker, 0o666);
                    let record = ApprovalService::new()
                        .request(request())
                        .expect("request approval");
                    store.put_if_current(None, &record).expect("commit");
                    assert_private(&path);
                    assert_eq!(
                        (
                            std::fs::read(&other).expect("other file"),
                            mode_bits(&other)
                        ),
                        (b"other".to_vec(), 0o666),
                        "the other file is untouched"
                    );
                    assert_eq!(inode(&lock), lock_inode);
                    assert_eq!(store.load_all().expect("rows"), vec![record]);
                },
            );
        }

        /// A lock file another owner holds is tightened on its own inode,
        /// never replaced, under any umask: the holder and the store share
        /// one commit domain across an open, a commit and a reopen.
        #[test]
        fn a_held_lock_file_is_tightened_in_place_under_any_umask() {
            under_each_umask(
                "a_held_lock_file_is_tightened_in_place_under_any_umask",
                || {
                    let temp = tempfile::tempdir().expect("tempdir");
                    let path = temp.path().join("approvals.json");
                    let lock = sidecar(&path, ".lock");
                    // An older version's owner created the lock file readable and
                    // writable by everyone, and holds it open.
                    let holder = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create(true)
                        .truncate(false)
                        .open(&lock)
                        .expect("the other owner's lock file");
                    set_mode(&lock, 0o666);
                    let lock_inode = inode(&lock);

                    let store = FileApprovalStore::open(&path).expect("open approval store");
                    assert_private(&lock);
                    assert_eq!(inode(&lock), lock_inode, "the held inode, never replaced");
                    assert_eq!(
                        holder
                            .metadata()
                            .expect("held lock metadata")
                            .permissions()
                            .mode()
                            & 0o077,
                        0,
                        "the holder's own inode is the tightened one"
                    );

                    let record = ApprovalService::new()
                        .request(request())
                        .expect("request approval");
                    holder
                        .try_lock()
                        .expect("the other owner takes the commit lock");
                    assert_eq!(
                        store.put_if_current(None, &record),
                        Err(ApprovalStoreError::Contended),
                        "the holder's lock still excludes the store's commit"
                    );
                    holder.unlock().expect("release");
                    store.put_if_current(None, &record).expect("commit");
                    drop(store);
                    FileApprovalStore::open(&path).expect("reopen");
                    assert_eq!(inode(&lock), lock_inode, "a reopen keeps the inode");
                    assert_private(&lock);
                    assert_private(&path);
                },
            );
        }
    }
}
