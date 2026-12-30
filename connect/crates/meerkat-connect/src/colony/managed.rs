//! Private copies of reviewed additions under the operator-owned state root.
//! The caller supplies a digest from review or the selected generation's pins.
//! A cached file on its own never selects a read.

use super::{ContentDigest, Result};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
};

#[cfg(unix)]
const LIMIT: u64 = 1024 * 1024;

// As for private releases, the host owns the state tree throughout the
// operation. Only the reads directory can be created here.
#[cfg(unix)]
fn entry(root: &Path, digest: &ContentDigest, create: bool) -> Result<(PathBuf, u32)> {
    let state = root.symlink_metadata()?;
    if !state.is_dir() {
        return Err("expected the host state directory".into());
    }
    let root = root.canonicalize()?;
    let dir = root.join("reads");
    if create
        && let Err(error) = fs::DirBuilder::new().mode(0o700).create(&dir)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != state.uid() || meta.mode() & 0o077 != 0 {
        return Err("expected a private reads directory".into());
    }
    Ok((dir.join(format!("{digest}.json")), state.uid()))
}

#[cfg(unix)]
pub(super) fn save(root: &Path, bytes: &[u8], digest: &ContentDigest) -> Result<PathBuf> {
    if bytes.len() as u64 > LIMIT || &ContentDigest::of_bytes(bytes) != digest {
        return Err("expected a reviewed addition of at most 1 MiB".into());
    }
    let (path, _) = entry(root, digest, true)?;
    match path.symlink_metadata() {
        Ok(_) => return verify(root, digest),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    // Never replace a file. A concurrent publication must pass exactly the
    // same verification as a file encountered on restart.
    if let Err(error) = super::draft::save_private(&path, bytes)
        && !error
            .downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
    {
        return Err(error);
    }
    let path = verify(root, digest)?;
    fs::File::open(root.join("reads"))?.sync_all()?;
    fs::File::open(root)?.sync_all()?;
    Ok(path)
}

#[cfg(unix)]
pub(super) fn verify(root: &Path, digest: &ContentDigest) -> Result<PathBuf> {
    let (path, owner) = entry(root, digest, false)?;
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || path.canonicalize()? != path {
        return Err("expected a regular addition file".into());
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(&path)?;
    let opened = file.metadata()?;
    if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino())
        || !opened.is_file()
        || opened.nlink() != 1
        || opened.uid() != owner
        || opened.mode() & 0o077 != 0
        || opened.len() > LIMIT
    {
        return Err("expected a private addition file of at most 1 MiB".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != opened.len() || &ContentDigest::of_bytes(&bytes) != digest {
        return Err("stored addition differs from the reviewed SHA-256".into());
    }
    Ok(path)
}

#[cfg(not(unix))]
pub(super) fn save(_: &Path, _: &[u8], _: &ContentDigest) -> Result<PathBuf> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
}

#[cfg(not(unix))]
pub(super) fn verify(_: &Path, _: &ContentDigest) -> Result<PathBuf> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
}

/// Recover only the files pinned in the existing selection. The runtime
/// must recheck this same selection and all pins under its state claim.
pub(super) async fn recover(options: &mut super::Options) -> Result<Option<super::TeamSelection>> {
    Ok(recover_selection(options)
        .await?
        .filter(|_| !options.add_reads.is_empty()))
}

pub(super) async fn recover_selection(
    options: &mut super::Options,
) -> Result<Option<super::TeamSelection>> {
    let root = options
        .state_dir
        .as_deref()
        .ok_or("Missing deployment directory")?;
    let team = ContentDigest::parse(options.approved_sha256.clone())?;
    let base = options
        .destination_sha256
        .clone()
        .map(ContentDigest::parse)
        .transpose()?;
    let Some((selection, pins)) = meerkat_connect::portable::local::pinned_additions(
        root,
        &options.project,
        &team,
        base.as_ref(),
    )
    .await?
    else {
        return Ok(None);
    };
    if pins.is_empty() {
        return Ok(Some(selection));
    }
    for pin in pins {
        let path = verify(root, &pin).map_err(|_| {
            format!(
                "Cannot restore approved read {pin}. Restore the original private file or supply all previously pinned files with --add-reads and --add-reads-sha256 in order."
            )
        })?;
        options.add_reads.push(path);
        options.add_reads_sha256.push(pin.as_str().to_owned());
    }
    eprintln!(
        "Checking {} previously reviewed read files against the selected team.",
        options.add_reads.len()
    );
    Ok(Some(selection))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const DATA: &[u8] = br#"{"project":"brief"}"#;

    #[test]
    fn saves_once_and_reopens_only_the_exact_reviewed_bytes() {
        let state = tempfile::tempdir().unwrap();
        let root = state.path();
        let digest = ContentDigest::of_bytes(DATA);
        assert!(verify(root, &digest).is_err());
        assert!(save(root, b"other", &digest).is_err());
        assert!(!root.join("reads").exists());
        let path = save(root, DATA, &digest).unwrap();
        assert_eq!(
            path,
            root.canonicalize()
                .unwrap()
                .join(format!("reads/{digest}.json"))
        );
        assert_eq!(fs::read(&path).unwrap(), DATA);
        let inode = path.metadata().unwrap().ino();
        assert_eq!(save(root, DATA, &digest).unwrap(), path);
        assert_eq!(path.metadata().unwrap().ino(), inode);
        assert_eq!(verify(root, &digest).unwrap(), path);

        let changed = vec![b'x'; DATA.len()];
        fs::write(&path, &changed).unwrap();
        assert!(verify(root, &digest).is_err());
        assert!(save(root, DATA, &digest).is_err());
        assert_eq!(fs::read(path).unwrap(), changed);
    }

    #[test]
    fn refuses_public_linked_and_nonregular_entries() {
        let state = tempfile::tempdir().unwrap();
        let root = state.path();
        let digest = ContentDigest::of_bytes(DATA);
        let path = save(root, DATA, &digest).unwrap();
        let reject = || {
            assert!(verify(root, &digest).is_err());
            assert!(save(root, DATA, &digest).is_err());
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        reject();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let other = root.join("copy");
        fs::hard_link(&path, &other).unwrap();
        reject();
        fs::remove_file(&path).unwrap();
        symlink(&other, &path).unwrap();
        reject();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        reject();
        assert_eq!(fs::read(other).unwrap(), DATA);
    }

    #[test]
    fn refuses_missing_state_and_redirected_or_public_directories() {
        let state = tempfile::tempdir().unwrap();
        let root = state.path();
        let digest = ContentDigest::of_bytes(DATA);
        let alias = root.join("alias");
        symlink(root, &alias).unwrap();
        assert!(save(&alias, DATA, &digest).is_err());
        assert!(!root.join("reads").exists());
        let other = root.join("elsewhere");
        assert!(save(&other, DATA, &digest).is_err());
        assert!(!other.exists());
        fs::DirBuilder::new().mode(0o700).create(&other).unwrap();
        let reads = root.join("reads");
        symlink(&other, &reads).unwrap();
        assert!(save(root, DATA, &digest).is_err());
        assert!(verify(root, &digest).is_err());
        assert!(other.read_dir().unwrap().next().is_none());
        fs::remove_file(&reads).unwrap();
        save(root, DATA, &digest).unwrap();
        fs::set_permissions(&reads, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(save(root, DATA, &digest).is_err());
        assert!(verify(root, &digest).is_err());
    }

    #[test]
    fn enforces_the_limit_on_save_and_recovery() {
        let state = tempfile::tempdir().unwrap();
        let root = state.path();
        let mut data = vec![b'x'; LIMIT as usize];
        save(root, &data, &ContentDigest::of_bytes(&data)).unwrap();
        data.push(b'x');
        let digest = ContentDigest::of_bytes(&data);
        assert!(save(root, &data, &digest).is_err());
        let path = root.join(format!("reads/{digest}.json"));
        assert!(!path.exists());
        fs::write(&path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(verify(root, &digest).is_err());
    }
}
