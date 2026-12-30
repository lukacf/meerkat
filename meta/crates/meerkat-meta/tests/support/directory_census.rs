//! What a stopped installation's state directory holds, for a comparison
//! before and after a launch.
//!
//! A row that asserts that a launch left a state directory as it found it
//! reads the directory twice with [`state_census`] and lists what differs
//! with [`census_changes`]. Every reading is of a copy ([`copy_state`]), so
//! the reading itself opens nothing in the directory.

use std::collections::BTreeMap;
use std::path::Path;

/// Copy a stopped installation's whole state directory, as a host that
/// keeps generations of it does.
pub fn copy_state(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_state(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// What a stopped installation's state directory holds. Every file is read
/// under its path from the directory: a SQLite database as its
/// `user_version`, its schema objects and the rows of each table, any other
/// file as its bytes, a directory as itself. A database's `-wal` and `-shm`
/// files are no entries of their own: what they hold is read through their
/// database. The reading is of a copy, so it opens nothing in the directory
/// itself.
pub fn state_census(state: &Path) -> BTreeMap<String, String> {
    let copy = tempfile::tempdir().unwrap();
    copy_state(state, copy.path());
    let mut census = BTreeMap::new();
    census_directory(copy.path(), copy.path(), &mut census);
    census
}

fn census_directory(root: &Path, directory: &Path, census: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if entry.file_type().unwrap().is_dir() {
            census.insert(format!("{name}/"), "a directory".into());
            census_directory(root, &path, census);
        } else if !(name.ends_with("-wal") || name.ends_with("-shm")) {
            let bytes = std::fs::read(&path).unwrap();
            if bytes.starts_with(b"SQLite format 3\0") {
                census_database(&name, &path, census);
            } else {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::hash::DefaultHasher::new();
                bytes.hash(&mut hasher);
                census.insert(
                    name,
                    format!("{} bytes, hash {:016x}", bytes.len(), hasher.finish()),
                );
            }
        }
    }
}

fn census_database(name: &str, path: &Path, census: &mut BTreeMap<String, String>) {
    let connection = rusqlite::Connection::open(path).unwrap();
    let user_version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    census.insert(format!("{name}: user_version"), user_version.to_string());
    let objects: Vec<(String, String, String)> = connection
        .prepare("SELECT type, name, COALESCE(sql, '') FROM sqlite_master ORDER BY type, name")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(|object| object.unwrap())
        .collect();
    for (kind, object, sql) in objects {
        census.insert(format!("{name}: {kind} {object}"), sql);
        if kind != "table" {
            continue;
        }
        let mut statement = connection
            .prepare(&format!(
                "SELECT * FROM \"{}\"",
                object.replace('"', "\"\"")
            ))
            .unwrap();
        let columns = statement.column_count();
        let mut rows: Vec<String> = statement
            .query_map([], |row| {
                (0..columns)
                    .map(|column| {
                        row.get::<_, rusqlite::types::Value>(column)
                            .map(|value| format!("{value:?}"))
                    })
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map(|values| values.join(" | "))
            })
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        rows.sort();
        census.insert(format!("{name}: rows of {object}"), rows.join("\n"));
    }
}

/// What differs between two readings of a state directory
/// ([`state_census`]): each entry made, removed or changed, a changed one
/// with the first lines that only one of its two readings holds.
pub fn census_changes(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Vec<String> {
    fn only_in(one: &str, other: &str) -> Vec<String> {
        let other: std::collections::BTreeSet<&str> = other.lines().collect();
        one.lines()
            .filter(|line| !other.contains(line))
            .take(3)
            .map(|line| line.chars().take(300).collect())
            .collect()
    }
    let mut changes = Vec::new();
    for (entry, was) in before {
        match after.get(entry) {
            None => changes.push(format!("removed: {entry}")),
            Some(is) if is != was => changes.push(format!(
                "changed: {entry}; only before: {:?}; only after: {:?}",
                only_in(was, is),
                only_in(is, was)
            )),
            Some(_) => {}
        }
    }
    changes.extend(
        after
            .keys()
            .filter(|entry| !before.contains_key(*entry))
            .map(|entry| format!("made: {entry}")),
    );
    changes
}
