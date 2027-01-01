//! Only after the session's grants and router have closed can this
//! disposable host remove its sealed artifact directories.
use super::storage::TempDir;
#[cfg(unix)]
use cap_std::fs::Dir;
use std::io;
#[cfg(unix)]
use std::{fs::Permissions, os::unix::fs::PermissionsExt};

#[cfg(unix)]
fn release(dir: Dir) -> io::Result<()> {
    for entry in dir.entries()? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            release(dir.open_dir(entry.file_name())?)?;
        }
    }
    // Use the open directory handle, never a package-provided path.
    // A directory capability may be O_PATH on Linux. Open the directory
    // for reading before changing its mode.
    let handle = dir.open(".")?.into_std();
    if handle.metadata()?.permissions().mode() & 0o777 == 0o500 {
        handle.set_permissions(Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A listing may seal the extraction tree before returning an error. Unseal
/// it on every exit and let the ordinary session sweep retry if necessary.
pub(super) struct Scratch(pub(super) TempDir);

#[cfg(unix)]
impl Drop for Scratch {
    fn drop(&mut self) {
        if let Ok(dir) = Dir::open_ambient_dir(self.0.path(), cap_std::ambient_authority()) {
            let _ = release(dir);
        }
    }
}

#[cfg(windows)]
pub(super) fn remove(state: TempDir) -> io::Result<()> {
    state.close()
}

#[cfg(unix)]
pub(super) fn remove(state: TempDir) -> io::Result<()> {
    let root = Dir::open_ambient_dir(state.path(), cap_std::ambient_authority())?;
    for entry in root.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b"connector-") && entry.file_type()?.is_dir() {
            release(root.open_dir(name)?)?;
        }
    }
    drop(root);
    state.close()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn listing_scratch_is_removed_before_session_shutdown() -> io::Result<()> {
        let state = tempfile::tempdir()?;
        let scratch = Scratch(tempfile::tempdir_in(state.path())?);
        let tree = scratch.0.path().join("tree");
        std::fs::create_dir(&tree)?;
        std::fs::write(tree.join("server.mjs"), b"fixture")?;
        std::fs::set_permissions(&tree, Permissions::from_mode(0o500))?;
        drop(scratch);
        assert!(state.path().read_dir()?.next().is_none());
        Ok(())
    }

    #[test]
    fn removes_nested_sealed_slots_without_following_links() -> io::Result<()> {
        let state = tempfile::tempdir()?;
        let path = state.path().to_owned();
        let slot = path.join("connector-first");
        let nested = slot.join("subdir");
        let external = tempfile::tempdir()?;
        std::fs::create_dir_all(&nested)?;
        std::fs::write(nested.join("fixture"), b"data")?;
        symlink(external.path(), nested.join("other"))?;
        for dir in [&slot, &nested, external.path()] {
            std::fs::set_permissions(dir, Permissions::from_mode(0o500))?;
        }
        remove(state)?;
        assert!(!path.exists());
        assert_eq!(
            external.path().metadata()?.permissions().mode() & 0o777,
            0o500
        );
        Ok(())
    }
}
