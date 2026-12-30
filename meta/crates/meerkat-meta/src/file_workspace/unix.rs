//! All relative operations use pinned directory descriptors. Never follow a
//! caller-selected link, replace an existing object, or block opening a FIFO.
use super::FileError;
use rustix::{
    fs::{self, AtFlags, Mode, OFlags, RenameFlags},
    io::Errno,
    process::geteuid,
};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};

const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW);
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOFOLLOW);

fn regular(file: File) -> Result<File, FileError> {
    let meta = file.metadata().map_err(|_| FileError::Unavailable)?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != geteuid().as_raw() {
        return Err(FileError::Denied);
    }
    Ok(file)
}

pub(super) fn open_policy(path: &Path) -> Result<File, FileError> {
    let file = regular(File::from(fs::open(path, READ, Mode::empty()).map_err(
        |err| {
            if err == Errno::NOENT {
                FileError::Unsupported
            } else {
                FileError::Unavailable
            }
        },
    )?))?;
    if file.metadata().map_err(|_| FileError::Unavailable)?.mode() & 0o022 != 0 {
        return Err(FileError::Unavailable);
    }
    Ok(file)
}

pub(super) fn overlaps(left: &Path, right: &Path) -> Result<bool, FileError> {
    // Compare inode identities too, including case aliases and bind mounts.
    if left.starts_with(right) || right.starts_with(left) {
        return Ok(true);
    }
    {
        let identity = |path: &Path| {
            path.symlink_metadata()
                .map(|m| (m.dev(), m.ino()))
                .map_err(|_| FileError::Unavailable)
        };
        let l = identity(left)?;
        let r = identity(right)?;
        for path in right.ancestors() {
            if identity(path)? == l {
                return Ok(true);
            }
        }
        for path in left.ancestors() {
            if identity(path)? == r {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) struct Directory(File);

impl Directory {
    fn private(dir: File) -> Result<Self, FileError> {
        let meta = dir.metadata().map_err(|_| FileError::Unavailable)?;
        if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != geteuid().as_raw() {
            return Err(FileError::Denied);
        }
        Ok(Self(dir))
    }

    pub(super) fn root(path: &Path) -> Result<Self, FileError> {
        let mut dir = fs::open("/", DIR, Mode::empty()).map_err(|_| FileError::Unavailable)?;
        for part in path.components() {
            if let Component::Normal(name) = part {
                dir = fs::openat(&dir, name, DIR, Mode::empty()).map_err(|_| FileError::Denied)?;
            }
        }
        Self::private(File::from(dir))
    }

    pub(super) fn sync(&self) -> Result<(), FileError> {
        self.0.sync_all().map_err(|_| FileError::Unavailable)
    }

    pub(super) fn same(&self, other: &Self) -> Result<bool, FileError> {
        let left = self.0.metadata().map_err(|_| FileError::Unavailable)?;
        let right = other.0.metadata().map_err(|_| FileError::Unavailable)?;
        Ok((left.dev(), left.ino()) == (right.dev(), right.ino()))
    }

    pub(super) fn child(&self, name: &str) -> Result<Option<Self>, FileError> {
        match fs::openat(&self.0, name, DIR, Mode::empty()) {
            Ok(fd) => Self::private(File::from(fd)).map(Some),
            Err(Errno::NOENT) => Ok(None),
            Err(_) => Err(FileError::Denied),
        }
    }

    pub(super) fn read(&self, name: &str) -> Result<File, FileError> {
        regular(File::from(
            fs::openat(&self.0, name, READ, Mode::empty()).map_err(|err| {
                if err == Errno::NOENT {
                    FileError::NotFound
                } else {
                    FileError::Denied
                }
            })?,
        ))
    }

    pub(super) fn stage(
        self: &std::sync::Arc<Self>,
        input: &str,
        name: &str,
    ) -> Result<Stage, FileError> {
        let folder = format!(".staging-{}", uuid::Uuid::new_v4());
        fs::mkdirat(&self.0, folder.as_str(), Mode::RWXU).map_err(|_| FileError::Unavailable)?;
        let outer = self.child(&folder)?.ok_or(FileError::Unavailable)?;
        let create = || -> Result<(Directory, File), FileError> {
            fs::mkdirat(&outer.0, input, Mode::RWXU).map_err(|_| FileError::Unavailable)?;
            let dir = outer.child(input)?.ok_or(FileError::Unavailable)?;
            let file = File::from(
                fs::openat(
                    &dir.0,
                    name,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::RUSR,
                )
                .map_err(|_| FileError::Unavailable)?,
            );
            Ok((dir, file))
        };
        let (dir, file) = create().inspect_err(|_| {
            let _ = fs::unlinkat(&outer.0, input, AtFlags::REMOVEDIR);
            let _ = fs::unlinkat(&self.0, folder.as_str(), AtFlags::REMOVEDIR);
        })?;
        Ok(Stage {
            root: std::sync::Arc::clone(self),
            outer,
            input: input.to_owned(),
            folder,
            name: name.to_owned(),
            dir,
            file,
            published: false,
        })
    }
}

pub(super) struct Stage {
    root: std::sync::Arc<Directory>,
    folder: String,
    outer: Directory,
    input: String,
    name: String,
    dir: Directory,
    file: File,
    published: bool,
}

impl Stage {
    pub(super) fn writer(&mut self) -> &mut File {
        &mut self.file
    }

    pub(super) fn sync(&self) -> Result<(), FileError> {
        fs::fchmod(&self.dir.0, Mode::RUSR | Mode::XUSR).map_err(|_| FileError::Unavailable)?;
        self.file
            .sync_all()
            .and_then(|()| self.dir.0.sync_all())
            .and_then(|()| self.outer.0.sync_all())
            .map_err(|_| FileError::Unavailable)
    }

    pub(super) fn publish(mut self, target: &str) -> Result<(), FileError> {
        fs::renameat_with(
            &self.root.0,
            self.folder.as_str(),
            &self.root.0,
            target,
            RenameFlags::NOREPLACE,
        )
        .map_err(|err| {
            if err == Errno::EXIST {
                FileError::Conflict
            } else {
                FileError::Unavailable
            }
        })?;
        self.published = true;
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::fchmod(&self.dir.0, Mode::RWXU);
            let _ = fs::unlinkat(&self.dir.0, self.name.as_str(), AtFlags::empty());
            let _ = fs::unlinkat(&self.outer.0, self.input.as_str(), AtFlags::REMOVEDIR);
            let _ = fs::unlinkat(&self.root.0, self.folder.as_str(), AtFlags::REMOVEDIR);
        }
    }
}
