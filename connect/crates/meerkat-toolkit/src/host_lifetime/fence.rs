//! Shared physical entry fence for bounded local operations.
//! No database transaction or async wait is held through this file lock.

use super::control::HostLifetimeError;
use std::fs::{File, OpenOptions};
use std::path::PathBuf;

#[derive(Clone)]
pub(crate) struct LocalFence {
    path: PathBuf,
}

/// Each reservation has its own open file description. A concurrent child
/// launch can keep a copy of its descriptor until exec. Explicitly unlock
/// when the bounded operation ends so that copy cannot prolong the lock.
#[must_use]
pub(super) struct Reservation(File);

impl Drop for Reservation {
    fn drop(&mut self) {
        // If unlocking fails, closing the final descriptor still releases it.
        let _ = self.0.unlock();
    }
}

impl LocalFence {
    pub(crate) fn open(path: PathBuf) -> Result<Self, HostLifetimeError> {
        let parent = path
            .parent()
            .ok_or(HostLifetimeError::InvalidSelection)?
            .canonicalize()
            .map_err(|_| HostLifetimeError::Unavailable)?;
        let name = path
            .file_name()
            .ok_or(HostLifetimeError::InvalidSelection)?;
        let path = parent.join(name);
        let result = Self { path };
        let _ = result.file()?;
        Ok(result)
    }

    fn file(&self) -> Result<File, HostLifetimeError> {
        // Exclusive creation cannot follow a dangling sidecar symlink and
        // create a file elsewhere. Existing names are opened without create,
        // then compared with the no-follow directory entry before locking.
        let file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&self.path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.path)
                .map_err(|_| HostLifetimeError::Unavailable)?,
            Err(_) => return Err(HostLifetimeError::Unavailable),
        };
        let named =
            std::fs::symlink_metadata(&self.path).map_err(|_| HostLifetimeError::Unavailable)?;
        let opened = file
            .metadata()
            .map_err(|_| HostLifetimeError::Unavailable)?;
        if !named.is_file() || !opened.is_file() || !same_identity(&named, &opened) {
            return Err(HostLifetimeError::InvalidSelection);
        }
        Ok(file)
    }

    pub(super) fn shared(&self) -> Result<Reservation, HostLifetimeError> {
        let file = self.file()?;
        file.try_lock_shared()
            .map_err(|_| HostLifetimeError::Unavailable)?;
        Ok(Reservation(file))
    }

    pub(super) fn exclusive(&self) -> Result<Reservation, HostLifetimeError> {
        let file = self.file()?;
        file.try_lock()
            .map_err(|_| HostLifetimeError::Unavailable)?;
        Ok(Reservation(file))
    }
}

#[cfg(unix)]
fn same_identity(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev() && left.ino() == right.ino() && left.nlink() == 1
}
#[cfg(not(unix))]
fn same_identity(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    // The current Python/native adapter composes POSIX flock on inherited
    // local process authority. Other physical profiles need their own adapter.
    false
}

#[cfg(all(test, unix))]
#[test]
#[allow(clippy::unwrap_used)]
fn incidental_descriptor_copies_do_not_extend_a_reservation() {
    let directory = tempfile::tempdir().unwrap();
    let fence = LocalFence::open(directory.path().join("deny.lock")).unwrap();
    let first = fence.shared().unwrap();
    let second = fence.shared().unwrap();
    // Model a concurrent process launch retaining a copy until exec.
    let reader_copy = first.0.try_clone().unwrap();
    assert!(fence.exclusive().is_err());
    drop(first);
    assert!(
        fence.exclusive().is_err(),
        "the other reader still holds its own lock"
    );
    drop(second);
    let writer = fence.exclusive().unwrap();
    let writer_copy = writer.0.try_clone().unwrap();
    assert!(fence.shared().is_err());
    drop(writer);
    let next = fence.shared().unwrap();
    drop((reader_copy, writer_copy, next));
}
