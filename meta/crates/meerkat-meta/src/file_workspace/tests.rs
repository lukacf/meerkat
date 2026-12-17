//! Exercise the actual workspace boundary with a real file store.
#![allow(clippy::unwrap_used, clippy::panic)]

use super::*;
use meerkat_core::{PrincipalKind, RealmId, TrustDomainId};
use meerkat_files::{FileCommand, FileLimits, FileReply};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

struct Fixture {
    actor: PrincipalRef,
    policy: PathBuf,
    volume: PathBuf,
    service: FileService,
    _root: tempfile::TempDir,
}

fn uuid() -> String {
    Uuid::new_v4().to_string()
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let state = path.join("state");
        let policy = state.join("file-workspaces.json");
        let volume = path.join("private");
        fs::create_dir(&volume).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&volume, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let actor = PrincipalRef::in_domain(
            PrincipalKind::SharedAgent,
            "worker",
            TrustDomainId::new("mob-1:seat-7").unwrap(),
        )
        .unwrap();
        let service = FileService::open(
            &state,
            RealmId::parse("home").unwrap(),
            actor.clone(),
            FileLimits::default(),
        )
        .unwrap();
        let case = Self {
            actor,
            policy,
            volume,
            service,
            _root: root,
        };
        case.bind(json!([{"principal":case.actor,"host_root":case.volume}]));
        case
    }

    fn bind(&self, policy: Value) {
        fs::write(&self.policy, serde_json::to_vec(&policy).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.policy, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    fn source(&self, name: &str, data: &[u8]) -> FileRevision {
        let FileReply::Upload(mut upload) = self
            .service
            .command(
                &self.actor,
                FileCommand::Begin {
                    operation_id: uuid(),
                    filename: name.into(),
                    media_type: "application/octet-stream".into(),
                    size_bytes: data.len() as u64,
                    expected_head: None,
                    expires_at_ms: None,
                },
            )
            .unwrap()
        else {
            panic!("missing upload")
        };
        for chunk in data.chunks(meerkat_files::MAX_CHUNK_BYTES) {
            upload = self
                .service
                .append(
                    &self.actor,
                    &upload.upload_id,
                    upload.attempt,
                    upload.offset,
                    chunk,
                )
                .unwrap();
        }
        let FileReply::Version(record) = self
            .service
            .command(
                &self.actor,
                FileCommand::Finalize {
                    upload_id: upload.upload_id,
                    attempt: upload.attempt,
                    size_bytes: upload.offset,
                    sha256: format!("{:x}", Sha256::digest(data)),
                },
            )
            .unwrap()
        else {
            panic!("missing revision")
        };
        record.file
    }

    fn checkout(&self, file: &FileRevision, id: &str) -> Result<Value, FileError> {
        Checkout {
            file: file.clone(),
            operation_id: id.to_owned(),
        }
        .execute_at(&self.service, &self.actor, &self.policy)
    }

    fn register(
        &self,
        file: &FileRevision,
        checkout_id: &str,
        filename: &str,
        operation_id: &str,
    ) -> Result<Value, FileError> {
        RegisterResult {
            file: file.clone(),
            operation_id: operation_id.into(),
            checkout_id: checkout_id.into(),
            filename: filename.into(),
            media_type: "application/octet-stream".into(),
        }
        .execute_at(&self.service, &self.actor, &self.policy)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Directory write permission is required to remove staged inputs.
            for dir in fs::read_dir(&self.volume).unwrap().flatten() {
                if !dir.file_type().unwrap().is_dir() {
                    continue;
                }
                for item in fs::read_dir(dir.path()).unwrap().flatten() {
                    if item.file_type().unwrap().is_dir() {
                        fs::set_permissions(item.path(), fs::Permissions::from_mode(0o700))
                            .unwrap();
                    }
                }
            }
        }
    }
}

#[test]
fn mapped_paths_keep_checked_bytes_out_of_tool_feedback_and_bind_retries() {
    let f = Fixture::new();
    let data = vec![0x81; 2 * meerkat_files::MAX_CHUNK_BYTES + 1];
    let file = f.source("artist model.blend", &data);
    let other = f.source("other.blend", &data);
    let tool_root = f.volume.with_file_name("mounted");
    f.bind(json!([{"principal":f.actor,"host_root":f.volume,"tool_root":tool_root}]));
    let id = uuid();
    let copy = f.checkout(&file, &id).unwrap();
    assert!(!copy.to_string().contains(f.volume.to_str().unwrap()));
    assert_eq!(copy["checkout_id"], id);
    let host_path = |key: &str| {
        f.volume.join(
            Path::new(copy[key].as_str().unwrap())
                .strip_prefix(&tool_root)
                .unwrap(),
        )
    };
    let input = host_path("path");
    let output = host_path("output_dir");
    assert_eq!(input.file_name().unwrap(), "input.blend");
    assert_eq!(input.parent().unwrap().parent().unwrap(), output);
    assert_eq!(fs::read(&input).unwrap(), data);
    assert!(input.metadata().unwrap().permissions().readonly());
    assert_eq!(f.checkout(&file, &id).unwrap(), copy);
    assert_eq!(f.checkout(&other, &id), Err(FileError::Conflict));
    fs::write(output.join("edited.blend"), [0, 1, 2, 255]).unwrap();
    let op = uuid();
    let report = f.register(&file, &id, "edited.blend", &op).unwrap();
    assert_eq!(report["sources"], json!([file]));
    assert_eq!(f.register(&file, &id, "edited.blend", &op).unwrap(), report);
    assert_eq!(
        f.register(&other, &id, "edited.blend", &op),
        Err(FileError::Conflict)
    );
    fs::write(output.join("edited.blend"), [1, 2, 3]).unwrap();
    assert_eq!(
        f.register(&file, &id, "edited.blend", &op),
        Err(FileError::Conflict)
    );
    f.bind(json!([]));
    assert_eq!(
        f.register(&file, &id, "edited.blend", &uuid()),
        Err(FileError::Unsupported)
    );
    assert_eq!(f.checkout(&file, &id), Err(FileError::Unsupported));
}

#[test]
fn session_names_cannot_select_a_volume_and_overlap_is_refused() {
    let f = Fixture::new();
    let file = f.source("data", b"abc");
    let replacement = PrincipalRef::in_domain(
        PrincipalKind::SharedAgent,
        "worker",
        TrustDomainId::new("mob-1:seat-8").unwrap(),
    )
    .unwrap();
    f.bind(json!([{"principal":replacement,"host_root":f.volume}]));
    assert_eq!(f.checkout(&file, &uuid()), Err(FileError::Unsupported));
    f.bind(json!([{"principal":f.actor,"host_root":f.volume},{"principal":replacement,"host_root":f.volume}]));
    assert_eq!(f.checkout(&file, &uuid()), Err(FileError::Denied));
    f.bind(json!([{"principal":f.actor,"host_root":f.policy.parent()}]));
    assert_eq!(f.checkout(&file, &uuid()), Err(FileError::Denied));
    assert!(fs::read_dir(&f.volume).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn links_and_replaced_checkout_do_not_supply_bytes() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let file = f.source("name.we!rd", b"source");
    let id = uuid();
    let receipt = f.checkout(&file, &id).unwrap();
    let path = Path::new(receipt["path"].as_str().unwrap());
    assert_eq!(path.file_name().unwrap(), "input");
    let output = Path::new(receipt["output_dir"].as_str().unwrap());
    let outside = f.volume.with_file_name("outside");
    fs::write(&outside, b"other file").unwrap();
    symlink(&outside, output.join("link")).unwrap();
    fs::hard_link(&outside, output.join("same")).unwrap();
    for name in ["link", "same"] {
        assert_eq!(
            f.register(&file, &id, name, &uuid()),
            Err(FileError::Denied)
        );
    }
    for name in [".", "..", "../../outside", "/inside", "a\\b"] {
        assert_eq!(
            f.register(&file, &id, name, &uuid()),
            Err(FileError::InvalidRequest)
        );
    }
    let moved = f.volume.join("old");
    fs::rename(output, &moved).unwrap();
    symlink(&moved, output).unwrap();
    assert_eq!(f.checkout(&file, &id), Err(FileError::Denied));
    assert_eq!(
        f.register(&file, &id, "link", &uuid()),
        Err(FileError::Denied)
    );
}

#[cfg(windows)]
#[test]
fn windows_rejects_ambiguous_names_and_checks_open_objects() {
    let f = Fixture::new();
    let file = f.source("test.bin", b"source");
    let id = uuid();
    let copy = f.checkout(&file, &id).unwrap();
    let output = Path::new(copy["output_dir"].as_str().unwrap());
    let outside = f.volume.with_file_name("outside");
    fs::write(&outside, b"other file").unwrap();
    fs::hard_link(&outside, output.join("alias.bin")).unwrap();
    for name in [
        "alias.bin",
        "LPT1.txt",
        "NUL",
        "name:stream",
        "trailing.",
        "con .txt",
    ] {
        assert_eq!(
            f.register(&file, &id, name, &uuid()),
            Err(FileError::Denied)
        );
    }
    let ordinary = f
        .volume
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_owned();
    assert!(windows::overlaps(Path::new(&ordinary), &f.volume).unwrap());
    assert!(windows::overlaps(&f.volume, output).unwrap());
    let pinned = windows::Directory::root(output).unwrap();
    assert!(fs::rename(output, f.volume.join("moved")).is_err());
    drop(pinned);
}

#[cfg(unix)]
#[test]
fn an_interrupted_or_conflicting_publication_leaves_no_partial_input() {
    use std::io::Write;
    let f = Fixture::new();
    let root = std::sync::Arc::new(unix::Directory::root(&f.volume).unwrap());
    {
        let mut stage = root.stage("source", "input").unwrap();
        stage.writer().write_all(b"partial").unwrap();
        stage.sync().unwrap();
    }
    assert!(fs::read_dir(&f.volume).unwrap().next().is_none());

    let mut second = root.stage("source", "input").unwrap();
    second.writer().write_all(b"changed").unwrap();
    second.sync().unwrap();
    fs::create_dir(f.volume.join("existing")).unwrap();
    assert_eq!(second.publish("existing"), Err(FileError::Conflict));
    assert_eq!(fs::read_dir(&f.volume).unwrap().count(), 1);
    assert!(
        fs::read_dir(f.volume.join("existing"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[cfg(unix)]
#[test]
fn changed_input_and_world_readable_workspace_fail_before_registration() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let file = f.source("AGENTS.md", b"ordinary");
    let id = uuid();
    fs::set_permissions(&f.volume, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(f.checkout(&file, &id), Err(FileError::Denied));
    fs::set_permissions(&f.volume, fs::Permissions::from_mode(0o700)).unwrap();
    let receipt = f.checkout(&file, &id).unwrap();
    let path = Path::new(receipt["path"].as_str().unwrap());
    assert_eq!(path.file_name().unwrap(), "input.md");
    assert_eq!(
        fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o222,
        0
    );
    let output = Path::new(receipt["output_dir"].as_str().unwrap());
    fs::write(output.join("answer"), b"result").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(path, b"replaced").unwrap();
    assert_eq!(f.checkout(&file, &id), Err(FileError::Conflict));
    assert_eq!(
        f.register(&file, &id, "answer", &uuid()),
        Err(FileError::Conflict)
    );
}

#[test]
fn explicit_tool_mount_uses_the_tool_platform_on_either_host() {
    let f = Fixture::new();
    let file = f.source("scene.blend", b"sample");
    let id = uuid();
    for (mount, prefix, sep) in [
        (
            json!({"windows":r"W:\Mounted Files\"}),
            r"W:\Mounted Files",
            '\\',
        ),
        (json!({"posix":"/mnt/private/"}), "/mnt/private", '/'),
    ] {
        f.bind(json!([{"principal":f.actor,"host_root":f.volume,"tool_root":mount}]));
        let copy = f.checkout(&file, &id).unwrap();
        let output = format!("{prefix}{sep}checkout-{id}");
        assert_eq!(copy["output_dir"], output);
        let input = copy["path"].as_str().unwrap();
        assert!(input.starts_with(&format!("{output}{sep}input-")));
        assert!(input.ends_with(&format!("{sep}input.blend")));
        assert!(!input.contains(f.volume.to_str().unwrap()));
    }
    for mount in [
        json!({"windows":r"W:relative"}),
        json!({"windows":r"W:\Team\..\Other"}),
        json!({"windows":r"C:\NUL"}),
        json!({"posix":"team"}),
        json!({"posix":"/work/../other"}),
        json!({"windows":r"C:\Work","posix":"/work"}),
    ] {
        f.bind(json!([{"principal":f.actor,"host_root":f.volume,"tool_root":mount}]));
        assert!(f.checkout(&file, &id).is_err());
    }
}
