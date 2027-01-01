//! Filesystem operations for a trusted local terminal. Windows checks the
//! user's SID and access list on opened files. A read-only bit is not a
//! substitute for private storage.
#[cfg(unix)]
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

#[cfg(unix)]
pub(super) type Owner = u32;
#[cfg(unix)]
pub(super) type TempDir = tempfile::TempDir;

#[cfg(unix)]
pub(super) fn owner(path: &Path) -> io::Result<Owner> {
    Ok(path.metadata()?.uid())
}

#[cfg(unix)]
pub(super) fn private_tempdir(prefix: &str, parent: Option<&Path>) -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder
        .prefix(prefix)
        .permissions(fs::Permissions::from_mode(0o700));
    match parent {
        Some(dir) => builder.tempdir_in(dir),
        None => builder.tempdir(),
    }
}

#[cfg(unix)]
pub(super) fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(unix)]
pub(super) fn create_private(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

#[cfg(unix)]
pub(super) fn open_regular(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
}

#[cfg(unix)]
pub(super) fn executable(path: &Path) -> bool {
    use nix::unistd::{AccessFlags, access};
    access(path, AccessFlags::X_OK).is_ok()
}

#[cfg(windows)]
pub(super) use forge_windows::temp::{TempDir, private_tempdir};
#[cfg(windows)]
pub(super) use win::*;

#[cfg(windows)]
mod win {
    use forge_windows::storage as private;
    use std::{
        fs::{File, OpenOptions},
        io,
        path::Path,
    };

    pub(in super::super) type Owner = String;

    pub(in super::super) fn owner(path: &Path) -> io::Result<Owner> {
        private::verify_private_dir(path)?;
        private::current_user_sid()
    }

    pub(in super::super) fn verify_owner(expected: &Owner) -> io::Result<()> {
        if private::current_user_sid()? != *expected {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Session owner changed",
            ));
        }
        Ok(())
    }

    pub(in super::super) fn create_private_dir(path: &Path) -> io::Result<()> {
        private::create_private_dir(path)
    }

    pub(in super::super) fn create_private(path: &Path) -> io::Result<File> {
        private::open_private_file(
            path,
            OpenOptions::new().create_new(true).read(true).write(true),
        )
    }

    pub(in super::super) fn executable(path: &Path) -> bool {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            && private::trusted_executable(path).is_ok()
    }

    pub(in super::super) fn open_regular(path: &Path) -> io::Result<File> {
        crate::agent::review_input(path)
    }
}
