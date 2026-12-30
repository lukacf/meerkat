//! Optional local custody for one installed connector. The operator holds
//! the independent receipt pin. Only explicit entries can enter discovery.
//! This module never stores session state, requests, grants or accounts.
pub(super) mod library;
use super::{Installation, Result, Software};
use meerkat_connect::provisioning::{ContentDigest, acquisition::ReviewedBundle};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const PRIVATE: &str = "Use an absolute, private installation directory owned by this user (0700)";
const INVALID: &str =
    "Cannot verify the retained installation. Check the entry and original receipt SHA-256";

fn check_dir(path: &Path, uid: u32) -> Result<()> {
    let meta = path.symlink_metadata()?;
    if !path.is_absolute() || !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
        return Err(PRIVATE.into());
    }
    Ok(())
}

pub(super) struct Entry {
    path: PathBuf,
    // Keep an exclusive lock through shutdown of this session's router.
    directory: File,
    pin: Option<ContentDigest>,
    launch: Option<File>,
}

impl Entry {
    fn claim(path: &Path, uid: u32) -> Result<Self> {
        check_dir(path, uid)?;
        let path = path.canonicalize()?;
        let directory = File::open(&path)?;
        directory
            .try_lock()
            .map_err(|_| "This connector is already in use or exclusive custody is unavailable")?;
        check_dir(&path.join("artifact"), uid)?;
        match path.join("launch-unconfirmed").symlink_metadata() {
            Err(err) if err.kind()==io::ErrorKind::NotFound => (),
            _ => return Err("Previous launch unconfirmed. Check the retained entry and its process before reuse.".into()),
        }
        Ok(Self {
            path,
            directory,
            pin: None,
            launch: None,
        })
    }

    pub(super) fn new(root: &Path, uid: u32) -> Result<Self> {
        if !root.is_absolute() {
            return Err(PRIVATE.into());
        }
        if let Err(err) = fs::DirBuilder::new().mode(0o700).create(root)
            && err.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(err.into());
        }
        check_dir(root, uid)?;
        let entry = tempfile::Builder::new()
            .prefix("installed-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(entry.path().join("artifact"))?;
        let claimed = Self::claim(entry.path(), uid)?;
        let _ = entry.keep();
        eprintln!(
            "Staging in {:?}. If installation fails, inspect this incomplete entry.",
            claimed.path
        );
        File::open(root)?.sync_all()?;
        Ok(claimed)
    }

    pub(super) fn artifact(&self) -> PathBuf {
        self.path.join("artifact")
    }

    // A dropped process lock alone cannot confirm the child exited. Mark
    // uncertain use before launch and clear it only on Core settlement.
    pub(super) fn before_launch(&mut self) -> Result<()> {
        let mark = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.path.join("launch-unconfirmed"))?;
        mark.sync_all()?;
        self.directory.sync_all()?;
        self.launch = Some(mark);
        Ok(())
    }

    pub(super) fn settled(&self) -> Result<()> {
        if let Some(mark) = &self.launch {
            let path = self.path.join("launch-unconfirmed");
            let (opened, current) = (mark.metadata()?, path.symlink_metadata()?);
            if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
                return Err("Retained launch marker changed. Inspect this entry.".into());
            }
            fs::remove_file(path)?;
            self.directory.sync_all()?;
        }
        Ok(())
    }

    pub(super) fn save(
        &mut self,
        software: &ReviewedBundle,
        installation: &Installation,
    ) -> Result<()> {
        let bytes = software.receipt(installation)?;
        let pin = ContentDigest::of_bytes(&bytes);
        let mut tmp = tempfile::NamedTempFile::new_in(&self.path)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(self.path.join("receipt.json"))?;
        self.directory.sync_all()?;
        self.pin = Some(pin.clone());
        eprintln!("Retained {} receipt SHA-256 {pin}", software.offer().server);
        eprintln!(
            "Entry directory {:?}. Keep the digest separately for --installed. No access is saved.",
            self.path
        );
        Ok(())
    }

    pub(super) fn reopen(
        path: &Path,
        uid: u32,
        pin: &str,
        node: &Path,
    ) -> Result<(Self, Software, Installation)> {
        let expected = ContentDigest::parse(pin).map_err(|_| INVALID)?;
        let mut entry = Self::claim(path, uid)?;
        let bytes = read_private(
            &entry.path.join("receipt.json"),
            uid,
            ReviewedBundle::MAX_RECEIPT_BYTES,
        )?;
        entry.pin = Some(expected.clone());
        let (bundle, installation) =
            ReviewedBundle::reopen_receipt(&bytes, &expected, &entry.artifact(), node)
                .map_err(|_| INVALID)?;
        Ok((entry, Software::new(bundle), installation))
    }
}

pub(super) fn read_private(path: &Path, uid: u32, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let meta = input.metadata()?;
    if !meta.is_file() || meta.uid() != uid || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(INVALID.into());
    }
    input.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(INVALID.into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn an_unconfirmed_launch_outlives_the_directory_lock() {
        let root = tempfile::tempdir().unwrap();
        let uid = root.path().metadata().unwrap().uid();
        let mut entry = Entry::new(&root.path().join("store"), uid).unwrap();
        let path = entry.path.clone();
        entry.before_launch().unwrap();
        entry.settled().unwrap();
        drop(entry);
        let mut recovered = Entry::claim(&path, uid).unwrap();
        recovered.before_launch().unwrap();
        drop(recovered);
        assert!(Entry::claim(&path, uid).is_err());
    }

    #[test]
    fn a_retained_entry_is_private_explicit_and_exclusive() {
        let root = tempfile::tempdir().unwrap();
        let uid = root.path().metadata().unwrap().uid();
        let library = root.path().join("store");
        let entry = Entry::new(&library, uid).unwrap();
        let path = entry.path.clone();
        assert!(Entry::claim(&path, uid).is_err());
        drop(entry);
        drop(Entry::claim(&path, uid).unwrap());
        let link = root.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(Entry::claim(&link, uid).is_err());
        assert!(Entry::claim(&path, uid.wrapping_add(1)).is_err());
        fs::set_permissions(path.join("artifact"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Entry::claim(&path, uid).is_err());
        fs::set_permissions(&library, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Entry::new(&library, uid).is_err());
        assert!(Entry::new(Path::new("relative"), uid).is_err());
    }
}
