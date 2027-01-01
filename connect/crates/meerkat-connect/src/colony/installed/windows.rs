//! Windows host bindings for the installed-read store.
use super::*;
use forge_windows::storage::{open_private_file, trusted_executable_with_parents};
use std::{
    fs::OpenOptions,
    os::windows::fs::OpenOptionsExt,
    path::{Component, Prefix},
};

// Desktop shortcuts use ordinary drive paths. Rust canonicalization adds
// a verbatim prefix. Accept precisely that change, never a different target.
pub(crate) fn canonical_node(path: &Path) -> io::Result<PathBuf> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(invalid());
    };
    let spelling = path.to_str().ok_or_else(invalid)?;
    if !path.is_absolute()
        || !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || spelling.contains('=')
        || spelling.chars().any(char::is_control)
        || spelling.matches(':').count() != 1
        || !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(invalid());
    }
    let canonical = path.canonicalize()?;
    let expected = canonical.to_str().ok_or_else(invalid)?;
    if (spelling != expected && Some(spelling) != expected.strip_prefix(r"\\?\"))
        || !canonical.is_file()
    {
        return Err(invalid());
    }
    Ok(canonical)
}

impl Runtime {
    pub(crate) fn checked_digest(node: &Path) -> Result<(ContentDigest, RuntimeGuard)> {
        let (file, parents) = trusted_executable_with_parents(node)?;
        if canonical_node(node)?.as_os_str() != node.as_os_str() {
            return Err("Expected a canonical absolute Node executable".into());
        }
        let length = file.metadata()?.len();
        let mut hash = Sha256::new();
        if length == 0 || io::copy(&mut (&file).take(length + 1), &mut hash)? != length {
            return Err("Expected a stable Node executable".into());
        }
        Ok((
            ContentDigest::parse(format!("{:x}", hash.finalize()))?,
            (file, parents),
        ))
    }
}

pub(super) fn publication_lock(root: &Path) -> io::Result<File> {
    // LockFileEx needs a regular file. The file stays put across retries.
    open_private_file(
        &root.join(".publish.lock"),
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .share_mode(3),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn image_is_pinned_through_launch_and_rechecked_before_reuse() -> Result<()> {
        let root = private_tempdir(None)?;
        let directory = root.path().join("bin");
        create_private_dir(&directory)?;
        let node = directory.join("node.exe");
        fs::write(&node, b"inert fixture")?;
        let runtime = Runtime::checked(&node, "v22.2.0")?;
        assert_eq!(runtime.digest(), &ContentDigest::of_bytes(b"inert fixture"));
        assert!(Runtime::checked(&node, "v22.02.0").is_err());
        let guard = runtime.recheck()?;
        assert!(fs::write(&node, b"different").is_err());
        assert!(fs::remove_file(&node).is_err());
        assert!(fs::rename(&directory, directory.with_extension("moved")).is_err());
        drop(guard);
        fs::write(&node, b"different")?;
        assert!(runtime.recheck().is_err());
        Ok(())
    }

    #[test]
    fn sealed_scratch_is_discarded_without_replacing_an_existing_directory() -> Result<()> {
        let root = private_tempdir(None)?;
        let attempt = private_tempdir(Some(root.path()))?;
        let path = attempt.path().to_owned();
        let leaf = path.join("fixture");
        fs::write(&leaf, b"private")?;
        let mut permissions = leaf.metadata()?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&leaf, permissions)?;
        let destination = root.path().join("published");
        create_private_dir(&destination)?;
        assert!(attempt.publish_directory(&destination).is_err());
        assert!(!path.exists());
        assert!(destination.is_dir());
        Ok(())
    }
}
