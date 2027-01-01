//! Read one operator-selected report afresh on each call. A producer should
//! publish complete files by atomic rename within its private directory.
//! No previous value is retained if the file or the clock becomes unavailable.

#[cfg(any(unix, windows))]
use crate::unique_json;
#[cfg(any(unix, windows))]
use meerkat_connect::embedded::SnapshotScope;
#[cfg(any(unix, windows))]
use serde_json::Value;
#[cfg(any(unix, windows))]
use std::path::Path;

use meerkat_connect::portable::destination::ReportSource;
use std::sync::Arc;

pub(super) fn source() -> Option<Arc<dyn ReportSource>> {
    #[cfg(any(unix, windows))]
    {
        Some(Arc::new(Files))
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

#[cfg(any(unix, windows))]
struct Files;

#[cfg(any(unix, windows))]
#[async_trait::async_trait]
impl ReportSource for Files {
    async fn read(
        &self,
        scope: &SnapshotScope,
        path: &Path,
        max_age_seconds: u64,
    ) -> Option<Value> {
        let scope = scope.clone();
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || read(&scope, &path, max_age_seconds))
            .await
            .ok()
            .flatten()
    }
}

#[cfg(any(unix, windows))]
const MAX_BYTES: u64 = 64 * 1024;

#[cfg(windows)]
pub(super) fn private_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use forge_windows::storage::{open_private_file, verify_private_file};
    use same_file::Handle;
    use std::{fs::OpenOptions, io::Read, os::windows::fs::OpenOptionsExt, path::Prefix};

    // Keep the reviewed spelling. Windows canonicalization adds a verbatim
    // prefix even when the caller supplied an ordinary absolute drive path.
    if !path.is_absolute() {
        return None;
    }
    let mut spelling = std::ffi::OsString::new();
    match path.components().next()? {
        std::path::Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(_) => spelling.push(r"\\?\"),
            Prefix::VerbatimDisk(_) => {}
            _ => return None,
        },
        _ => return None,
    }
    spelling.push(path);

    // Verify both opens through the private parent. Exclude writers and
    // deletion while reading, and keep the original handle live across the
    // second lookup so a changed name cannot supply a different file.
    const FILE_SHARE_READ: u32 = 1;
    let open = || {
        let mut options = OpenOptions::new();
        options.read(true).share_mode(FILE_SHARE_READ);
        Handle::from_file(open_private_file(path, &mut options)?)
    };
    let first = open().ok()?;
    if path.canonicalize().ok()?.as_os_str() != spelling.as_os_str() {
        return None;
    }
    let file = first.as_file();
    let len = file.metadata().ok()?.len();
    if !(1..=max_bytes).contains(&len) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(len.checked_add(1)?)
        .read_to_end(&mut bytes)
        .ok()?;
    verify_private_file(file).ok()?;
    if bytes.len() as u64 != len || first != open().ok()? {
        return None;
    }
    Some(bytes)
}

#[cfg(unix)]
pub(super) fn private_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use nix::{
        fcntl::{OFlag, open, openat},
        sys::stat::Mode,
        unistd::geteuid,
    };
    use std::{
        fs::{File, Metadata},
        io::Read,
        os::unix::fs::MetadataExt,
    };

    if !path.is_absolute() || path.canonicalize().ok()?.as_os_str() != path.as_os_str() {
        return None;
    }
    let owner = geteuid().as_raw();
    let parent = path.parent()?;
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
    let dir = File::from(open(parent, flags | OFlag::O_DIRECTORY, Mode::empty()).ok()?);
    let directory = dir.metadata().ok()?;
    if directory.uid() != owner || directory.mode() & 0o7777 != 0o700 {
        return None;
    }

    // Reject special files before open, then check the actual descriptor
    // against the name. A replacement during a read can wait for the next call.
    let valid = |meta: &Metadata| {
        meta.is_file()
            && meta.uid() == owner
            && meta.nlink() == 1
            && meta.mode() & 0o7077 == 0
            && meta.mode() & 0o400 != 0
            && (1..=max_bytes).contains(&meta.len())
    };
    let identity = |meta: &Metadata| (meta.dev(), meta.ino());
    let observed = path.symlink_metadata().ok()?;
    if !valid(&observed) {
        return None;
    }
    let file = File::from(openat(&dir, path.file_name()?, flags, Mode::empty()).ok()?);
    let opened = file.metadata().ok()?;
    if !valid(&opened) || identity(&observed) != identity(&opened) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes).ok()?;
    let current = path.symlink_metadata().ok()?;
    let current_dir = parent.symlink_metadata().ok()?;
    if !valid(&current)
        || identity(&current) != identity(&opened)
        || current.len() != opened.len()
        || current.len() != bytes.len() as u64
        || (current.ctime(), current.ctime_nsec()) != (opened.ctime(), opened.ctime_nsec())
        || identity(&current_dir) != identity(&directory)
        || current_dir.mode() != directory.mode()
        || current_dir.uid() != owner
    {
        return None;
    }
    Some(bytes)
}

#[cfg(any(unix, windows))]
fn envelope(scope: &SnapshotScope, bytes: &[u8], now: u64, max_age_seconds: u64) -> Option<Value> {
    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(deny_unknown_fields)]
    struct Report {
        operation: String,
        resource: String,
        purpose: String,
        as_of_unix: u64,
        data: std::collections::BTreeMap<String, Value>,
    }

    // Serde also accepts positional arrays for structs. Check the original
    // JSON shape and decoded key uniqueness before materializing any values.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    serde_json::from_slice::<unique_json::UniqueJson>(bytes).ok()?;
    let report: Report = serde_json::from_slice(bytes).ok()?;
    if report.operation != scope.access.operation.as_str()
        || report.resource != scope.access.resource.as_str()
        || report.purpose != scope.purpose.as_str()
        || now.checked_sub(report.as_of_unix)? > max_age_seconds
    {
        return None;
    }
    serde_json::to_value(report).ok()
}

#[cfg(any(unix, windows))]
fn read(scope: &SnapshotScope, path: &Path, max_age_seconds: u64) -> Option<Value> {
    use std::time::{SystemTime, UNIX_EPOCH};

    if !(1..=604_800).contains(&max_age_seconds) {
        return None;
    }
    let bytes = private_bytes(path, MAX_BYTES)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    envelope(scope, &bytes, now, max_age_seconds)
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use meerkat_connect::embedded::{Id, ServiceAccess};
    use serde_json::json;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn scope() -> SnapshotScope {
        SnapshotScope {
            project: Id::new("launch-brief").unwrap(),
            member: Id::new("researcher:main").unwrap(),
            access: ServiceAccess {
                operation: Id::new("messages.history").unwrap(),
                resource: Id::new("launch-channel").unwrap(),
            },
            purpose: Id::new("weekly-summary").unwrap(),
            operator_reviewed: true,
        }
    }

    fn report(time: u64) -> Value {
        json!({
            "operation": "messages.history", "resource": "launch-channel",
            "purpose": "weekly-summary", "as_of_unix": time,
            "data": {"messages": [{"text": "launch"}]}
        })
    }

    fn publish(path: &Path, bytes: &[u8]) {
        let temp = path.with_extension("tmp");
        #[cfg(unix)]
        {
            fs::write(&temp, bytes).unwrap();
            fs::set_permissions(&temp, fs::Permissions::from_mode(0o600)).unwrap();
        }
        #[cfg(windows)]
        {
            use std::io::Write;
            forge_windows::storage::open_private_file(
                &temp,
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true),
            )
            .unwrap()
            .write_all(bytes)
            .unwrap();
        }
        fs::rename(&temp, path).unwrap();
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, Value) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        #[cfg(unix)]
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        #[cfg(windows)]
        let dir = {
            let child = dir.join("reports");
            forge_windows::storage::create_private_dir(&child).unwrap();
            child
        };
        let path = dir.join("report.json");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let value = report(now);
        publish(&path, &serde_json::to_vec(&value).unwrap());
        (root, path, value)
    }

    #[test]
    fn each_read_observes_the_current_file_or_nothing() {
        let (_root, path, mut value) = fixture();
        let current = || read(&scope(), &path, 300);
        assert_eq!(current(), Some(value.clone()));
        value["data"]["messages"][0]["text"] = json!("changed");
        publish(&path, &serde_json::to_vec(&value).unwrap());
        assert_eq!(current(), Some(value.clone()));
        publish(&path, b"{");
        assert_eq!(current(), None);
        let mut bytes = serde_json::to_vec(&value).unwrap();
        bytes.resize(MAX_BYTES as usize, b' ');
        publish(&path, &bytes);
        assert_eq!(current(), Some(value));
        bytes.push(b' ');
        publish(&path, &bytes);
        assert_eq!(current(), None);
        fs::remove_file(&path).unwrap();
        assert_eq!(current(), None);
    }

    #[test]
    fn age_is_bounded_and_inclusive_without_accepting_future_dates() {
        let (_root, path, _) = fixture();
        assert!(read(&scope(), &path, 604_800).is_some());
        for limit in [0, 604_801, u64::MAX] {
            assert!(read(&scope(), &path, limit).is_none());
        }
        let check = |time| {
            envelope(
                &scope(),
                &serde_json::to_vec(&report(time)).unwrap(),
                100,
                10,
            )
        };
        assert_eq!(check(90), Some(report(90)));
        assert_eq!(check(100), Some(report(100)));
        for time in [89, 101, u64::MAX] {
            assert!(check(time).is_none());
        }
    }

    #[test]
    fn scope_and_envelope_are_exact_even_inside_arrays() {
        let reject = |bytes: &[u8]| assert!(envelope(&scope(), bytes, 100, 10).is_none());
        for (field, value) in [
            ("operation", json!("other")),
            ("resource", json!("other")),
            ("purpose", json!("other")),
            ("extra", json!(false)),
            ("as_of_unix", json!(100.0)),
            ("as_of_unix", json!("100")),
            ("data", json!([])),
            ("data", Value::Null),
        ] {
            let mut wrong = report(100);
            wrong[field] = value;
            reject(&serde_json::to_vec(&wrong).unwrap());
        }
        let text = report(100).to_string();
        reject(text.replacen('{', r#"{"as_of_unix":100,"#, 1).as_bytes());
        reject(
            text.replace(
                r#""text":"launch""#,
                r#""text":"launch","te\u0078t":"other""#,
            )
            .as_bytes(),
        );
        reject(br#"["messages.history","launch-channel","weekly-summary",100,{}]"#);
        reject(br#"{}"#);
    }

    #[cfg(windows)]
    #[test]
    fn windows_reports_require_a_private_stable_file_on_disk() {
        let (_root, path, value) = fixture();
        let ordinary = path.to_str().unwrap().strip_prefix(r"\\?\").unwrap();
        assert_eq!(read(&scope(), Path::new(ordinary), 300), Some(value));
        let name = Path::new(ordinary).parent().unwrap().join(r".\report.json");
        assert!(private_bytes(&name, MAX_BYTES).is_none());
        let writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
        assert!(private_bytes(&path, MAX_BYTES).is_none());
        drop(writer);
        let alias = path.with_extension("link");
        fs::hard_link(&path, &alias).unwrap();
        assert!(private_bytes(&path, MAX_BYTES).is_none());
        assert!(private_bytes(&alias, MAX_BYTES).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_public_paths_noncanonical_names_and_special_files() {
        let (_root, path, _) = fixture();
        let parent = path.parent().unwrap();
        let reject = |candidate: &Path| assert!(read(&scope(), candidate, 300).is_none());
        reject(Path::new("report.json"));
        reject(&parent.join("./report.json"));
        let alias = parent.join("alias");
        symlink(&path, &alias).unwrap();
        reject(&alias);
        fs::remove_file(&alias).unwrap();
        symlink(parent, &alias).unwrap();
        reject(&alias.join("report.json"));
        fs::remove_file(&alias).unwrap();
        fs::hard_link(&path, &alias).unwrap();
        reject(&path);
        fs::remove_file(&alias).unwrap();
        fs::set_permissions(parent, fs::Permissions::from_mode(0o755)).unwrap();
        reject(&path);
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        reject(&path);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(read(&scope(), &path, 300).is_some());
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        reject(&path);
        fs::remove_dir(&path).unwrap();
        nix::unistd::mkfifo(path.as_path(), nix::sys::stat::Mode::S_IRUSR).unwrap();
        reject(&path);
    }
}
