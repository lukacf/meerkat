//! Private temporary directories for the Windows hosts. Create the directory
//! with its final ACL, and keep it open against rename while it is in use.
use crate::storage;
use std::{
    fs::{self, File},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, GetFileInformationByHandle, READ_CONTROL,
};

/// Hold an existing private directory against deletion and renaming.
pub fn hold_directory(path: &Path) -> io::Result<File> {
    let _parents = storage::private_directory(path)?;
    let file = File::options()
        .access_mode(
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | READ_CONTROL,
        )
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    storage::private_dir_path(&file)?;
    Ok(file)
}

/// A directory owned by this session. Dropping it attempts cleanup. Prefer
/// close when the caller needs to report a failure to the operator.
#[derive(Debug)]
pub struct TempDir {
    path: PathBuf,
    handle: Option<File>,
    _parents: Vec<File>,
}

impl TempDir {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Relinquish automatic cleanup of an installation or diagnostic tree.
    pub fn keep(mut self) -> PathBuf {
        drop(self.handle.take());
        std::mem::take(&mut self.path)
    }

    /// Move this private directory under a fresh name in the same parent.
    /// Release only the leaf for the move. On failure, reclaim that exact
    /// directory for cleanup, never another object now bearing its name.
    pub fn publish_directory(mut self, destination: &Path) -> io::Result<()> {
        let original = directory_id(self.handle.as_ref().expect("active directory"))?;
        drop(self.handle.take());
        if let Err(error) = storage::publish_directory(&self.path, destination) {
            if let Ok(directory) = hold_directory(&self.path)
                && directory_id(&directory).is_ok_and(|id| id == original)
            {
                self.handle = Some(directory);
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn close(mut self) -> io::Result<()> {
        self.remove()
    }

    fn remove(&mut self) -> io::Result<()> {
        if let Some(root) = self.handle.take() {
            let path = storage::private_dir_path(&root)?;
            unseal(&root, &path)?;
            drop(root);
            fs::remove_dir_all(path)?;
        }
        Ok(())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}

fn directory_id(directory: &File) -> io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The borrowed handle stays open throughout this synchronous
    // query and the output is initialized, writable Win32 storage.
    if unsafe { GetFileInformationByHandle(directory.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

// Only alter a read-only attribute through the verified, open handle.
// No linked or reparse-point target may be modified during cleanup.
fn clear_readonly(file: &File) -> io::Result<()> {
    let mut permissions = file.metadata()?.permissions();
    if permissions.readonly() {
        permissions.set_readonly(false);
        file.set_permissions(permissions)?;
    }
    Ok(())
}

fn unseal(directory: &File, path: &Path) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            continue;
        }
        let child = entry.path();
        if metadata.is_dir() {
            let subdirectory = hold_directory(&child)?;
            unseal(&subdirectory, &child)?;
        } else if metadata.permissions().readonly() {
            let file = storage::open_private_file(
                &child,
                File::options()
                    .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | READ_CONTROL)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE),
            )?;
            clear_readonly(&file)?;
        }
    }
    clear_readonly(directory)
}

/// Create an owner-only child of the supplied directory or the system temp
/// directory. The prefix is a name fragment, never part of a path.
pub fn private_tempdir(prefix: &str, parent: Option<&Path>) -> io::Result<TempDir> {
    if !prefix
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid temporary directory prefix",
        ));
    }
    let parent = parent.map_or_else(std::env::temp_dir, Path::to_owned);
    let parents = storage::directories(&parent)?;
    for _ in 0..16 {
        let path = parent.join(format!("{prefix}{}", uuid::Uuid::new_v4().simple()));
        match storage::create_private_dir(&path) {
            Ok(()) => {
                let handle = hold_directory(&path)?;
                let path = storage::private_dir_path(&handle)?;
                return Ok(TempDir {
                    path,
                    handle: Some(handle),
                    _parents: parents,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Cannot allocate a private directory",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_releases_only_the_leaf_and_cleans_an_unsuccessful_attempt() -> io::Result<()> {
        let root = private_tempdir("root-", None)?;
        let pending = private_tempdir("pending-", Some(root.path()))?;
        let live = root.path().join("live");
        assert!(fs::rename(pending.path(), &live).is_err());
        pending.publish_directory(&live)?;
        let retry = private_tempdir("retry-", Some(root.path()))?;
        let previous = retry.path().to_owned();
        assert!(retry.publish_directory(&live).is_err());
        assert!(!previous.try_exists()?);
        storage::verify_private_dir(&live)?;
        root.close()
    }

    #[test]
    fn private_scratch_cleans_readonly_contents_and_can_be_retained() -> io::Result<()> {
        let root = private_tempdir("root-", None)?;
        assert!(private_tempdir("../nested-", Some(root.path())).is_err());
        let child = private_tempdir("child-", Some(root.path()))?;
        let path = child.path().to_owned();
        let item = path.join("member.js");
        let file = storage::open_private_file(&item, File::options().create_new(true).write(true))?;
        drop(file);
        for target in [&item, &path] {
            let mut perms = target.metadata()?.permissions();
            perms.set_readonly(true);
            fs::set_permissions(target, perms)?;
        }
        child.close()?;
        assert!(!path.try_exists()?);
        let retained = private_tempdir("kept-", Some(root.path()))?.keep();
        storage::verify_private_dir(&retained)?;
        root.close()
    }
}
