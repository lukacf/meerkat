//! Optional local custody for one installed connector. The operator holds
//! the independent receipt pin. Only explicit entries can enter discovery.
//! This module never stores session state, requests, grants or accounts.
pub(super) mod library;
use super::{Installation, Result, Software, storage};
#[cfg(windows)]
use forge_windows::storage as private;
use meerkat_connect::provisioning::{ContentDigest, acquisition::ReviewedBundle};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use storage::Owner;

#[cfg(unix)]
const PRIVATE: &str = "Use an absolute, private installation directory owned by this user (0700)";
#[cfg(windows)]
const PRIVATE: &str = "Use an absolute, private installation directory owned by this Windows user";
const INVALID: &str =
    "Cannot verify the retained installation. Check the entry and original receipt SHA-256";

#[cfg(windows)]
fn check_dir(path: &Path, owner: &Owner) -> Result<()> {
    storage::verify_owner(owner)?;
    if !path.is_absolute() || private::verify_private_dir(path).is_err() {
        return Err(PRIVATE.into());
    }
    Ok(())
}

#[cfg(unix)]
fn check_dir(path: &Path, owner: &Owner) -> Result<()> {
    let meta = path.symlink_metadata()?;
    if !path.is_absolute() || !meta.is_dir() || meta.uid() != *owner || meta.mode() & 0o777 != 0o700
    {
        return Err(PRIVATE.into());
    }
    Ok(())
}

pub(super) struct Entry {
    path: PathBuf,
    // Keep an exclusive lock through shutdown of this session's router.
    #[cfg(unix)]
    directory: File,
    #[cfg(windows)]
    _lease: File,
    #[cfg(windows)]
    _directories: Vec<File>,
    pin: Option<ContentDigest>,
    launch: Option<File>,
}

impl Entry {
    fn claim(path: &Path, owner: &Owner) -> Result<Self> {
        check_dir(path, owner)?;
        let path = path.canonicalize()?;
        #[cfg(unix)]
        let directory = File::open(&path)?;
        #[cfg(unix)]
        let lease = &directory;
        #[cfg(windows)]
        let directories = private::private_directory(&path)?;
        // Windows locks byte ranges on files, not directories. Hold
        // the directory against rename and lock a persistent private
        // file within it for the same lifetime as the Unix flock.
        #[cfg(windows)]
        let lease = {
            use std::os::windows::fs::OpenOptionsExt;
            let lock = path.join(".connect-custody");
            private::open_private_file(
                &lock,
                File::options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .share_mode(0),
            )?
        };
        lease
            .try_lock()
            .map_err(|_| "This connector is already in use or exclusive custody is unavailable")?;
        check_dir(&path.join("artifact"), owner)?;
        match path.join("launch-unconfirmed").symlink_metadata() {
            Err(err) if err.kind()==io::ErrorKind::NotFound => (),
            _ => return Err("Previous launch unconfirmed. Check the retained entry and its process before reuse.".into()),
        }
        Ok(Self {
            path,
            #[cfg(unix)]
            directory,
            #[cfg(windows)]
            _directories: directories,
            #[cfg(windows)]
            _lease: lease,
            pin: None,
            launch: None,
        })
    }

    pub(super) fn new(root: &Path, owner: &Owner) -> Result<Self> {
        if !root.is_absolute() {
            return Err(PRIVATE.into());
        }
        if let Err(err) = storage::create_private_dir(root)
            && err.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(err.into());
        }
        check_dir(root, owner)?;
        let entry = storage::private_tempdir("installed-", Some(root))?;
        storage::create_private_dir(&entry.path().join("artifact"))?;
        let claimed = Self::claim(entry.path(), owner)?;
        let _ = entry.keep();
        eprintln!(
            "Staging in {:?}. If installation fails, inspect this incomplete entry.",
            claimed.path
        );
        #[cfg(unix)]
        File::open(root)?.sync_all()?;
        Ok(claimed)
    }

    pub(super) fn artifact(&self) -> PathBuf {
        self.path.join("artifact")
    }

    // A dropped process lock alone cannot confirm the child exited. Mark
    // uncertain use before launch and clear it only on Core settlement.
    pub(super) fn before_launch(&mut self) -> Result<()> {
        let mark = storage::create_private(&self.path.join("launch-unconfirmed"))?;
        // Windows has no directory fsync. Flush actual marker data
        // through the newly created handle before authorizing launch.
        #[cfg(windows)]
        (&mark).write_all(b"unconfirmed\n")?;
        mark.sync_all()?;
        #[cfg(unix)]
        self.directory.sync_all()?;
        self.launch = Some(mark);
        Ok(())
    }

    pub(super) fn settled(&self) -> Result<()> {
        if let Some(mark) = &self.launch {
            let path = self.path.join("launch-unconfirmed");
            #[cfg(unix)]
            let unchanged = {
                let (opened, current) = (mark.metadata()?, path.symlink_metadata()?);
                (opened.dev(), opened.ino()) == (current.dev(), current.ino())
            };
            #[cfg(windows)]
            let unchanged = {
                let current = private::open_private_file(&path, File::options().read(true))?;
                same_file::Handle::from_file(mark.try_clone()?)?
                    == same_file::Handle::from_file(current)?
            };
            if !unchanged {
                return Err("Retained launch marker changed. Inspect this entry.".into());
            }
            fs::remove_file(path)?;
            #[cfg(unix)]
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
        publish(&self.path, &self.path.join("receipt.json"), &bytes)?;
        #[cfg(unix)]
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
        owner: &Owner,
        pin: &str,
        node: &Path,
    ) -> Result<(Self, Software, Installation)> {
        let expected = ContentDigest::parse(pin).map_err(|_| INVALID)?;
        let mut entry = Self::claim(path, owner)?;
        let bytes = read_private(
            &entry.path.join("receipt.json"),
            owner,
            ReviewedBundle::MAX_RECEIPT_BYTES,
        )?;
        entry.pin = Some(expected.clone());
        let (bundle, installation) =
            ReviewedBundle::reopen_receipt(&bytes, &expected, &entry.artifact(), node)
                .map_err(|_| INVALID)?;
        Ok((entry, Software::new(bundle), installation))
    }
}

fn publish(root: &Path, target: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    #[cfg(windows)]
    private::verify_private_file(tmp.as_file())?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    let published = tmp.persist_noclobber(target)?;
    #[cfg(windows)]
    {
        private::verify_private_file(&published)?;
        published.sync_all()?;
    }
    drop(published);
    Ok(())
}

pub(super) fn read_private(path: &Path, owner: &Owner, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    #[cfg(unix)]
    let input = {
        let file = storage::open_regular(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.uid() != *owner || meta.mode() & 0o077 != 0 || meta.nlink() != 1
        {
            return Err(INVALID.into());
        }
        file
    };
    #[cfg(windows)]
    let input = {
        storage::verify_owner(owner)?;
        private::open_private_file(path, File::options().read(true))?
    };
    input.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(INVALID.into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn an_unconfirmed_launch_outlives_the_directory_lock() {
        let root = storage::private_tempdir("retained-", None).unwrap();
        let uid = storage::owner(root.path()).unwrap();
        let mut entry = Entry::new(&root.path().join("store"), &uid).unwrap();
        let path = entry.path.clone();
        assert!(Entry::claim(&path, &uid).is_err());
        entry.before_launch().unwrap();
        entry.settled().unwrap();
        drop(entry);
        let mut recovered = Entry::claim(&path, &uid).unwrap();
        recovered.before_launch().unwrap();
        drop(recovered);
        assert!(Entry::claim(&path, &uid).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_retention_checks_sid_links_and_launch_identity() -> Result<()> {
        let root = storage::private_tempdir("retained-", None)?;
        let owner = storage::owner(root.path())?;
        let other = format!("{owner}-other");
        let mut entry = Entry::new(&root.path().join("library"), &owner)?;
        let path = entry.path.clone();
        let receipt = path.join("receipt.json");
        publish(&path, &receipt, b"approved")?;
        assert!(publish(&path, &receipt, b"changed").is_err());
        assert_eq!(read_private(&receipt, &owner, 8)?, b"approved");
        assert!(read_private(&receipt, &other, 8).is_err());
        assert!(read_private(&receipt, &owner, 7).is_err());
        let alias = path.join("alias");
        fs::hard_link(&receipt, &alias)?;
        assert!(read_private(&receipt, &owner, 8).is_err());
        fs::remove_file(alias)?;
        entry.before_launch()?;
        let mark = path.join("launch-unconfirmed");
        fs::rename(&mark, path.join("original"))?;
        storage::create_private(&mark)?.write_all(b"replacement")?;
        assert!(entry.settled().is_err());
        assert_eq!(fs::read(mark)?, b"replacement");
        drop(entry);
        assert!(Entry::claim(&path, &owner).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_retained_entry_is_private_explicit_and_exclusive() {
        let root = storage::private_tempdir("retained-", None).unwrap();
        let uid = storage::owner(root.path()).unwrap();
        let library = root.path().join("store");
        let entry = Entry::new(&library, &uid).unwrap();
        let path = entry.path.clone();
        assert!(Entry::claim(&path, &uid).is_err());
        drop(entry);
        drop(Entry::claim(&path, &uid).unwrap());
        let link = root.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(Entry::claim(&link, &uid).is_err());
        assert!(Entry::claim(&path, &uid.wrapping_add(1)).is_err());
        fs::set_permissions(path.join("artifact"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Entry::claim(&path, &uid).is_err());
        fs::set_permissions(&library, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Entry::new(&library, &uid).is_err());
        assert!(Entry::new(Path::new("relative"), &uid).is_err());
    }
}
