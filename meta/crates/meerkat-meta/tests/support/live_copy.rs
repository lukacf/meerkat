//! A copy of a state directory taken while its launch is up.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// Every file under `directory`, by its path from `root`, with its size and
/// modification time; `None` when the directory changed under the reading.
fn listing(
    root: &Path,
    directory: &Path,
    found: &mut BTreeMap<String, (u64, std::time::SystemTime)>,
) -> Option<()> {
    for entry in std::fs::read_dir(directory).ok()? {
        let entry = entry.ok()?;
        let kind = entry.file_type().ok()?;
        if kind.is_dir() {
            listing(root, &entry.path(), found)?;
        } else if kind.is_file() {
            let metadata = entry.metadata().ok()?;
            found.insert(
                entry
                    .path()
                    .strip_prefix(root)
                    .ok()?
                    .to_string_lossy()
                    .into_owned(),
                (metadata.len(), metadata.modified().ok()?),
            );
        }
    }
    Some(())
}

/// Copy `from` to `to`, file by file; an error when a file went away.
fn copy_files(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_files(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Copy a whole state directory while its launch is up. The launch makes and
/// removes files of its own accord (a store's `-wal` and `-shm` files most
/// of all), so the copy is taken again until the directory is the same
/// before and after it: every file under its name with its size and its
/// modification time.
pub fn copy_live_state(from: &Path, to: &Path) {
    for _ in 0..400 {
        let mut before = BTreeMap::new();
        let held_still = listing(from, from, &mut before).is_some() && {
            let _ = std::fs::remove_dir_all(to);
            let copied = copy_files(from, to).is_ok();
            let mut after = BTreeMap::new();
            copied && listing(from, from, &mut after).is_some() && before == after
        };
        if held_still {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!(
        "the state directory {} did not hold still for a copy",
        from.display()
    );
}
