//! Windows storage for the common frozen-byte, inventory and receipt checks.
//! Work only below the supplied private directory handle. The caller retains
//! exclusive custody throughout, including the same-user rename boundary.

use super::{DIRECTORY_MODE, PreparationError, Result, portable_path};
use forge_windows::storage;
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_SHARE_READ_WRITE: u32 = 0x3;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
const READ_CONTROL: u32 = 0x0002_0000;

fn child(parent: &File, name: &str) -> Result<PathBuf> {
    if portable_path(name, 4096)?.len() != 1 {
        return Err(PreparationError::Invalid("expected one artifact name"));
    }
    Ok(storage::private_dir_path(parent)?.join(name))
}

pub(super) fn check_regular(file: &File, mode: Option<u32>) -> Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(PreparationError::Invalid("expected regular file"));
    }
    // Input handles can belong to the caller. Every stored image must also be
    // private, single-linked and sealed. Executability is bound by the raw
    // inventory and host intent, never inferred from a Windows file suffix.
    if mode.is_some() {
        storage::verify_private_file(file)?;
        if !meta.permissions().readonly() {
            return Err(PreparationError::Invalid("unsealed artifact file"));
        }
    }
    Ok(())
}

pub(super) fn check_directory(file: &File, mode: u32) -> Result<()> {
    storage::private_dir_path(file)?;
    if file.metadata()?.permissions().readonly() != (mode == DIRECTORY_MODE) {
        return Err(PreparationError::Invalid("unexpected directory seal"));
    }
    Ok(())
}

pub(super) fn open_directory(parent: &File, name: &str) -> Result<File> {
    if name == "." {
        storage::private_dir_path(parent)?;
        return Ok(parent.try_clone()?);
    }
    let path = child(parent, name)?;
    let _pinned = storage::private_directory(&path)?;
    let file = OpenOptions::new()
        .share_mode(FILE_SHARE_READ_WRITE)
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    storage::private_dir_path(&file)?;
    Ok(file)
}

pub(super) fn open_file(parent: &File, name: &str) -> Result<File> {
    let path = child(parent, name)?;
    Ok(storage::open_private_file(
        &path,
        OpenOptions::new().read(true),
    )?)
}

pub(super) fn create_directory(parent: &File, name: &str) -> Result<File> {
    storage::create_private_dir(&child(parent, name)?)?;
    open_directory(parent, name)
}

pub(super) fn create_file(parent: &File, name: &str) -> Result<File> {
    let path = child(parent, name)?;
    Ok(storage::open_private_file(
        &path,
        OpenOptions::new().read(true).write(true).create_new(true),
    )?)
}

fn set_readonly(file: &File) -> Result<()> {
    let mut permissions = file.metadata()?.permissions();
    permissions.set_readonly(true);
    file.set_permissions(permissions)?;
    Ok(())
}

pub(super) fn seal_file(file: &File, _executable: bool) -> Result<()> {
    storage::verify_private_file(file)?;
    set_readonly(file)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn seal_directory(file: &File) -> Result<()> {
    // A Windows directory's read-only attribute records the seal. Its private
    // ACL, not that attribute, controls access. Publication uses write-through.
    storage::private_dir_path(file)?;
    set_readonly(file)
}

pub(super) fn names(directory: &File, maximum: usize) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(storage::private_dir_path(directory)?)? {
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| PreparationError::Invalid("non-UTF8 stored path"))?;
        names.insert(name);
        if names.len() > maximum {
            return Err(PreparationError::Limit("directory entries"));
        }
    }
    Ok(names)
}

pub(super) fn publish(root: &File, incomplete: &str, locator: &str) -> Result<()> {
    storage::publish_directory(&child(root, incomplete)?, &child(root, locator)?)?;
    Ok(())
}
