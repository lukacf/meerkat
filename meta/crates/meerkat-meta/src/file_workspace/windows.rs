//! Local Windows volumes. The host protects the policy and each agent's
//! workspace with ACLs. Pin each ancestor without write/delete sharing and
//! inspect the handle opened on the reparse point itself. Only one validated
//! component is ever appended to such a pinned path.
use super::{FileError, tool_root::windows_leaf as leaf};
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf, Prefix},
};
use tempfile::NamedTempFile;
use winapi_util::file::{information, typ};

const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_DELETE: u32 = 4;
const FILE_ATTRIBUTE_REPARSE_POINT: u64 = 0x400;

type Identity = (u64, u64);

fn inspect(file: &File, directory: bool) -> Result<Identity, FileError> {
    let stat = information(file).map_err(|_| FileError::Unavailable)?;
    let kind = file.metadata().map_err(|_| FileError::Unavailable)?;
    if !typ(file).map_err(|_| FileError::Unavailable)?.is_disk()
        || stat.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (directory && !kind.is_dir())
        || (!directory && (!kind.is_file() || stat.number_of_links() != 1))
    {
        return Err(FileError::Denied);
    }
    Ok((stat.volume_serial_number(), stat.file_index()))
}

fn open(path: &Path, directory: bool) -> Result<(File, Identity), FileError> {
    let mut opts = OpenOptions::new();
    opts.read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    let file = opts.open(path).map_err(|err| match err.kind() {
        ErrorKind::NotFound => FileError::NotFound,
        _ => FileError::Denied,
    })?;
    let identity = inspect(&file, directory)?;
    Ok((file, identity))
}

pub(super) fn open_policy(path: &Path) -> Result<File, FileError> {
    let path = std::path::absolute(path).map_err(|_| FileError::Unavailable)?;
    let dir = Directory::root(path.parent().ok_or(FileError::Denied)?)?;
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(FileError::Denied)?;
    dir.read(name).map_err(|err| {
        if err == FileError::NotFound {
            FileError::Unsupported
        } else {
            err
        }
    })
}

/// Include short names, case aliases and already canonicalized drive paths.
pub(super) fn overlaps(a: &Path, b: &Path) -> Result<bool, FileError> {
    let left = Directory::root(a)?;
    let right = Directory::root(b)?;
    Ok(left.contains(right.id) || right.contains(left.id))
}

pub(super) struct Directory {
    path: PathBuf,
    id: Identity,
    _handle: File,
    parent: Option<Box<Directory>>,
}

impl Directory {
    fn pin(path: PathBuf, parent: Option<Box<Self>>) -> Result<Self, FileError> {
        let (handle, id) = open(&path, true)?;
        Ok(Self {
            path,
            id,
            _handle: handle,
            parent,
        })
    }

    fn contains(&self, id: Identity) -> bool {
        let mut current = Some(self);
        while let Some(dir) = current {
            if dir.id == id {
                return true;
            }
            current = dir.parent.as_deref();
        }
        false
    }

    pub(super) fn root(path: &Path) -> Result<Self, FileError> {
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(FileError::Denied);
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            || parts.next() != Some(Component::RootDir)
        {
            return Err(FileError::Denied);
        }
        let mut volume = prefix.as_os_str().to_owned();
        volume.push(r"\");
        let mut dir = Self::pin(volume.into(), None)?;
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(FileError::Denied);
            };
            let path = dir
                .path
                .join(leaf(name.to_str().ok_or(FileError::Denied)?)?);
            dir = Self::pin(path, Some(Box::new(dir)))?;
        }
        Ok(dir)
    }

    pub(super) fn sync(&self) -> Result<(), FileError> {
        // The pinned read-only handle cannot flush directories.
        Ok(())
    }

    pub(super) fn same(&self, other: &Self) -> Result<bool, FileError> {
        Ok(self.id == other.id)
    }

    pub(super) fn child(&self, name: &str) -> Result<Option<Self>, FileError> {
        // Reopen the complete path so the child holds every pin even when
        // the caller drops its parent.
        match Self::root(&self.path.join(leaf(name)?)) {
            Ok(dir) => Ok(Some(dir)),
            Err(FileError::NotFound) => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn create(&self, name: &str) -> Result<Self, FileError> {
        fs::create_dir(self.path.join(leaf(name)?)).map_err(|err| match err.kind() {
            ErrorKind::AlreadyExists => FileError::Conflict,
            _ => FileError::Unavailable,
        })?;
        self.child(name)?.ok_or(FileError::Unavailable)
    }

    pub(super) fn read(&self, name: &str) -> Result<File, FileError> {
        Ok(open(&self.path.join(leaf(name)?), false)?.0)
    }

    pub(super) fn stage(
        self: &std::sync::Arc<Self>,
        input: &str,
        name: &str,
    ) -> Result<Stage, FileError> {
        Ok(Stage {
            root: std::sync::Arc::clone(self),
            input: leaf(input)?.to_owned(),
            name: leaf(name)?.to_owned(),
            // Permit the no-clobber move, but no readers or writers of
            // the unfinished file, including through a second file name.
            file: tempfile::Builder::new()
                .make_in(&self.path, |path| {
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .share_mode(FILE_SHARE_DELETE)
                        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                        .open(path)
                })
                .map_err(|_| FileError::Unavailable)?,
        })
    }
}

pub(super) struct Stage {
    root: std::sync::Arc<Directory>,
    input: String,
    name: String,
    file: NamedTempFile,
}

impl Stage {
    pub(super) fn writer(&mut self) -> &mut File {
        self.file.as_file_mut()
    }

    pub(super) fn sync(&self) -> Result<(), FileError> {
        self.file
            .as_file()
            .sync_all()
            .map_err(|_| FileError::Unavailable)
    }

    pub(super) fn publish(self, target: &str) -> Result<(), FileError> {
        // Reserve both directories exclusively. An interrupted publication
        // can leave empty directories, never a partially written input.
        let checkout = self.root.create(target)?;
        let input = checkout.create(&self.input)?;
        let id = inspect(self.file.as_file(), false)?;
        let file = self
            .file
            .persist_noclobber(input.path.join(&self.name))
            .map_err(|_| FileError::Unavailable)?;
        let mut permissions = file
            .metadata()
            .map_err(|_| FileError::Unavailable)?
            .permissions();
        permissions.set_readonly(true);
        file.set_permissions(permissions)
            .map_err(|_| FileError::Unavailable)?;
        drop(file);
        if inspect(&input.read(&self.name)?, false)? != id {
            return Err(FileError::Conflict);
        }
        Ok(())
    }
}
