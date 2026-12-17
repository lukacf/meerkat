//! A pinned, immutable list of installed entries explicitly selected by this
//! operator. Never derive the list or a receipt pin from directory contents.
use super::{ContentDigest, Entry, Result, check_dir, read_private};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

const LIMIT: usize = 1024 * 1024;
const INVALID: &str =
    "Cannot verify the retained library. Check its directory and independent SHA-256";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    version: u8,
    entries: Vec<Item>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    directory: String,
    receipt: ContentDigest,
}

fn valid(name: &str) -> bool {
    name.strip_prefix("installed-").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 64
            && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
    })
}

fn path(root: &Path, pin: &ContentDigest) -> PathBuf {
    root.join(format!("library-{pin}.json"))
}

pub(in super::super) fn open(
    root: &Path,
    uid: u32,
    digest: &str,
) -> Result<Vec<(PathBuf, String)>> {
    check_dir(root, uid)?;
    let pin = ContentDigest::parse(digest).map_err(|_| INVALID)?;
    let bytes = read_private(&path(root, &pin), uid, LIMIT).map_err(|_| INVALID)?;
    if ContentDigest::of_bytes(&bytes) != pin {
        return Err(INVALID.into());
    }
    let library: Library = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if library.version != 1
        || library.entries.is_empty()
        || toolkit_package::canonical_json(&library)? != bytes
        || !library.entries.iter().all(|row| valid(&row.directory))
    {
        return Err(INVALID.into());
    }
    Ok(library
        .entries
        .into_iter()
        .map(|row| (root.join(row.directory), row.receipt.to_string()))
        .collect())
}

pub(in super::super) fn save<'a>(
    root: &Path,
    uid: u32,
    entries: impl Iterator<Item = &'a Entry>,
) -> Result<()> {
    if !root.try_exists()? {
        return Ok(());
    }
    check_dir(root, uid)?;
    let root = root.canonicalize()?;
    let mut rows = Vec::new();
    for entry in entries {
        if entry.path.parent() != Some(root.as_path()) {
            continue;
        }
        let directory = entry
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| valid(s))
            .ok_or(INVALID)?;
        rows.push(Item {
            directory: directory.into(),
            receipt: entry.pin.clone().ok_or(INVALID)?,
        });
    }
    if rows.is_empty() {
        return Ok(());
    }
    let count = rows.len();
    let bytes = toolkit_package::canonical_json(&Library {
        version: 1,
        entries: rows,
    })?;
    if bytes.len() > LIMIT {
        return Err("Library too large. Use individual entry pins.".into());
    }
    let digest = ContentDigest::of_bytes(&bytes);
    let target = path(&root, &digest);
    if !target.try_exists()? {
        let mut tmp = tempfile::NamedTempFile::new_in(&root)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&target)?;
        File::open(&root)?.sync_all()?;
    }
    if read_private(&target, uid, LIMIT).map_err(|_| INVALID)? != bytes {
        return Err(INVALID.into());
    }
    eprintln!("Retained library SHA-256 {digest}");
    eprintln!(
        "For {count} installed tools in this session use --library {root:?} {digest} with --node in a new session."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn index_accepts_only_generated_slot_names() {
        let root = tempfile::tempdir().unwrap();
        let uid = std::os::unix::fs::MetadataExt::uid(&root.path().metadata().unwrap());
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        for name in [
            "../installed-x",
            "installed-../x",
            "installed-",
            "installed-x/y",
            "/tmp/a",
            "installed-aL1",
        ] {
            let bytes = toolkit_package::canonical_json(&Library {
                version: 1,
                entries: vec![Item {
                    directory: name.into(),
                    receipt: ContentDigest::of_bytes(b"one"),
                }],
            })
            .unwrap();
            let pin = ContentDigest::of_bytes(&bytes);
            let target = path(root.path(), &pin);
            fs::write(&target, &bytes).unwrap();
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(
                open(root.path(), uid, pin.as_str()).is_ok(),
                name == "installed-aL1"
            );
        }
    }
}
