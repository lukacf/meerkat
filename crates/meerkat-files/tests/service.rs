//! Exercise the public file service with its real store and grant journal.
#![allow(clippy::unwrap_used, clippy::panic)]

use meerkat_core::{
    artifact::{FileRevision, FileRight},
    auth::{PrincipalKind, PrincipalRef, TrustDomainId},
    connection::RealmId,
};
use meerkat_files::{
    FileCommand as C, FileError, FileLimits, FileReply, FileService, FileStatus, FileUsage,
    FileVersion, Upload, access::Grant,
};
use sha2::{Digest, Sha256};
use std::{path::Path, process::Command};
use uuid::Uuid;

fn principal(name: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::SharedAgent,
        name,
        TrustDomainId::new("team-1").unwrap(),
    )
    .unwrap()
}

fn open(dir: &Path) -> FileService {
    FileService::open(
        dir,
        RealmId::parse("home").unwrap(),
        principal("host"),
        FileLimits::default(),
    )
    .unwrap()
}

fn begin(operation_id: &str, size_bytes: u64, head: Option<&FileRevision>) -> C {
    C::Begin {
        operation_id: operation_id.into(),
        filename: "model.blend".into(),
        media_type: "application/octet-stream".into(),
        size_bytes,
        expected_head: head.cloned(),
        expires_at_ms: None,
    }
}

fn upload(service: &FileService, actor: &PrincipalRef, command: C) -> Upload {
    let FileReply::Upload(upload) = service.command(actor, command).unwrap() else {
        panic!("missing upload receipt");
    };
    upload
}

fn finalize(upload: &Upload, bytes: &[u8]) -> C {
    C::Finalize {
        upload_id: upload.upload_id.clone(),
        attempt: upload.attempt,
        size_bytes: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(bytes)),
    }
}

fn stage(
    service: &FileService,
    actor: &PrincipalRef,
    head: Option<&FileRevision>,
    bytes: &[u8],
) -> C {
    let mut pending = upload(
        service,
        actor,
        begin(&Uuid::new_v4().to_string(), bytes.len() as u64, head),
    );
    for chunk in bytes.chunks(4) {
        pending = service
            .append(
                actor,
                &pending.upload_id,
                pending.attempt,
                pending.offset,
                chunk,
            )
            .unwrap();
    }
    assert_eq!(pending.offset, bytes.len() as u64);
    finalize(&pending, bytes)
}

fn version(service: &FileService, actor: &PrincipalRef, command: C) -> FileVersion {
    let FileReply::Version(result) = service.command(actor, command).unwrap() else {
        panic!("missing file version");
    };
    *result
}

fn publish(
    service: &FileService,
    actor: &PrincipalRef,
    head: Option<&FileRevision>,
    bytes: &[u8],
) -> FileRevision {
    version(service, actor, stage(service, actor, head, bytes)).file
}

fn usage(service: &FileService, actor: &PrincipalRef) -> FileUsage {
    let FileReply::Usage(result) = service.command(actor, C::Usage {}).unwrap() else {
        panic!("missing usage");
    };
    result
}

fn share(file: &FileRevision, grantee: &PrincipalRef, operation_id: &str) -> C {
    C::Share {
        file: file.clone(),
        grantee: grantee.clone(),
        rights: vec![FileRight::Read],
        expires_at_ms: 4_102_444_800_000, // 2100-01-01 UTC
        operation_id: operation_id.into(),
    }
}

fn grant_read(
    service: &FileService,
    owner: &PrincipalRef,
    file: &FileRevision,
    grantee: &PrincipalRef,
) -> Grant {
    let FileReply::Grant(receipt) = service
        .command(owner, share(file, grantee, &Uuid::new_v4().to_string()))
        .unwrap()
    else {
        panic!("missing grant");
    };
    receipt
}

fn page(
    service: &FileService,
    actor: &PrincipalRef,
    command: C,
) -> (Vec<FileRevision>, Option<FileRevision>) {
    let FileReply::Page { files, next_cursor } = service.command(actor, command).unwrap() else {
        panic!("missing file page");
    };
    (files.into_iter().map(|v| v.file).collect(), next_cursor)
}

fn list(service: &FileService, actor: &PrincipalRef) -> Vec<FileRevision> {
    let (files, next) = page(
        service,
        actor,
        C::List {
            after: None,
            limit: None,
        },
    );
    assert!(next.is_none());
    files
}

fn hidden(service: &FileService, actor: &PrincipalRef, file: &FileRevision) {
    for cmd in [
        C::Stat { file: file.clone() },
        C::Versions {
            file: file.clone(),
            after: None,
            limit: None,
        },
        C::Grants { file: file.clone() },
    ] {
        assert_eq!(
            service.command(actor, cmd).unwrap_err(),
            FileError::NotFound
        );
    }
    assert_eq!(
        service.read_range(actor, file, 0, 1),
        Err(FileError::NotFound)
    );
}

#[test]
fn read_grant_survives_process_restart_and_revocation_invalidates_old_references() {
    const CHILD: &str = "MEERKAT_FILES_TEST_WRITER_DIR";
    let owner = principal("owner");
    let finance = principal("finance");
    let bytes = b"\0blend\xff!";
    if let Some(path) = std::env::var_os(CHILD) {
        let service = open(Path::new(&path));
        let file = publish(&service, &owner, None, bytes);
        grant_read(&service, &owner, &file, &finance);
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    #[allow(
        clippy::disallowed_methods,
        reason = "Only re-run this test binary to create a durable grant in a separate process"
    )]
    let writer = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "read_grant_survives_process_restart_and_revocation_invalidates_old_references",
        ])
        .env(CHILD, dir.path())
        .output()
        .unwrap();
    assert!(writer.status.success(), "grant writer failed: {writer:?}");

    let service = open(dir.path());
    let [file]: [FileRevision; 1] = list(&service, &finance).try_into().unwrap();
    let replacement = PrincipalRef::in_domain(
        PrincipalKind::SharedAgent,
        "finance",
        TrustDomainId::new("team-2").unwrap(),
    )
    .unwrap();
    assert!(list(&service, &replacement).is_empty());
    hidden(&service, &replacement, &file);

    let view = version(&service, &finance, C::Stat { file: file.clone() });
    assert_eq!(view.owner, owner);
    assert_eq!(view.rights, [FileRight::Read]);
    assert_eq!(view.filename, "model.blend");
    assert_eq!(view.sha256, format!("{:x}", Sha256::digest(bytes)));
    assert_eq!(view.media_type, "application/octet-stream");
    assert!(!view.can_delete && !view.can_manage_grants && !view.can_create_version);
    assert_eq!(
        service.read_range(&finance, &file, 2, 5).unwrap(),
        &bytes[2..7]
    );
    for (offset, length) in [(0, 0), (7, 2), (u64::MAX, 2)] {
        assert_eq!(
            service.read_range(&finance, &file, offset, length),
            Err(FileError::InvalidRange)
        );
    }

    let grants_cmd = C::Grants { file: file.clone() };
    let FileReply::Grants { grants } = service.command(&owner, grants_cmd.clone()).unwrap() else {
        panic!("missing grants");
    };
    let [grant]: [Grant; 1] = grants.try_into().unwrap();
    assert_eq!(grant.grantee, finance);
    assert_eq!(view.access_expires_at_ms, Some(grant.expires_at_ms));
    let revoke = C::Revoke {
        file: file.clone(),
        grant_id: grant.grant_id,
    };
    for cmd in [
        grants_cmd.clone(),
        revoke.clone(),
        C::Delete { file: file.clone() },
        begin(&Uuid::new_v4().to_string(), 1, Some(&file)),
        share(&file, &principal("other"), &Uuid::new_v4().to_string()),
    ] {
        assert_eq!(
            service.command(&finance, cmd).unwrap_err(),
            FileError::Denied
        );
    }
    assert!(matches!(
        service.command(&owner, revoke),
        Ok(FileReply::Revoked { revoked: true })
    ));
    hidden(&service, &finance, &file);
    drop(service);
    let service = open(dir.path());
    assert!(list(&service, &finance).is_empty());
    hidden(&service, &finance, &file);
    let FileReply::Grants { grants } = service.command(&owner, grants_cmd).unwrap() else {
        panic!("missing grants");
    };
    assert!(grants.is_empty());
    assert_eq!(service.read_range(&owner, &file, 0, 8).unwrap(), bytes);
}

#[test]
fn identical_content_keeps_separate_owners_grants_and_usage() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let a = principal("a");
    let b = principal("b");
    let viewer = principal("viewer");
    let first = publish(&service, &a, None, b"same");
    let second = publish(&service, &b, None, b"same");
    assert_ne!(first.artifact_id, second.artifact_id);
    hidden(&service, &a, &second);
    hidden(&service, &b, &first);
    let grant = grant_read(&service, &a, &first, &viewer);
    grant_read(&service, &b, &second, &viewer);
    assert_eq!(list(&service, &viewer).len(), 2);
    assert_eq!(
        usage(&service, &viewer),
        FileUsage {
            logical_bytes: 0,
            physical_bytes: 0,
            pending_bytes: 0,
            reclaimable_bytes: 0,
        }
    );
    assert!(matches!(
        service.command(
            &a,
            C::Revoke {
                file: first.clone(),
                grant_id: grant.grant_id
            }
        ),
        Ok(FileReply::Revoked { revoked: true })
    ));
    assert_eq!(list(&service, &viewer), std::slice::from_ref(&second));
    hidden(&service, &viewer, &first);
    assert_eq!(service.read_range(&viewer, &second, 0, 4).unwrap(), b"same");
    for (owner, file) in [(&a, &first), (&b, &second)] {
        assert_eq!(usage(&service, owner).logical_bytes, 4);
        assert!(matches!(
            service.command(owner, C::Delete { file: file.clone() }),
            Ok(FileReply::Deleted { deleted: true })
        ));
        hidden(&service, owner, file);
        hidden(&service, &viewer, file);
        assert_eq!(usage(&service, owner).logical_bytes, 0);
    }
    assert!(list(&service, &viewer).is_empty());
}

#[test]
fn versions_compare_heads_at_publication_and_pages_skip_private_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let owner = principal("owner");
    let reader = principal("reader");
    let one = publish(&service, &owner, None, b"v1");
    grant_read(&service, &owner, &one, &reader);
    let stale = stage(&service, &owner, Some(&one), b"race");
    let two = publish(&service, &owner, Some(&one), b"v2");
    assert_eq!(
        service.command(&owner, stale).unwrap_err(),
        FileError::Conflict
    );
    assert_eq!(
        service
            .command(&owner, begin(&Uuid::new_v4().to_string(), 1, Some(&one)))
            .unwrap_err(),
        FileError::Conflict
    );
    let three = publish(&service, &owner, Some(&two), b"v3");
    let unrelated = publish(&service, &owner, None, b"private");
    assert_eq!(one.artifact_id, three.artifact_id);
    assert_eq!(three.revision.get(), 3);
    assert_eq!(service.read_range(&reader, &one, 0, 2).unwrap(), b"v1");
    hidden(&service, &reader, &two);
    hidden(&service, &reader, &three);
    let versions = |after| C::Versions {
        file: one.clone(),
        after,
        limit: Some(1),
    };
    assert_eq!(
        page(&service, &reader, versions(None)),
        (vec![one.clone()], None)
    );
    grant_read(&service, &owner, &three, &reader);
    for request in [
        versions(None),
        C::List {
            after: None,
            limit: Some(1),
        },
    ] {
        assert_eq!(
            page(&service, &reader, request),
            (vec![one.clone()], Some(one.clone()))
        );
    }
    for request in [
        versions(Some(one.clone())),
        C::List {
            after: Some(one.clone()),
            limit: Some(1),
        },
    ] {
        assert_eq!(
            page(&service, &reader, request),
            (vec![three.clone()], None)
        );
    }
    assert_eq!(
        service
            .command(&owner, versions(Some(unrelated)))
            .unwrap_err(),
        FileError::InvalidRequest
    );
    let all = C::Versions {
        file: one.clone(),
        after: None,
        limit: None,
    };
    assert_eq!(page(&service, &owner, all), (vec![one, two, three], None));
}

#[test]
fn upload_receipts_and_attempts_belong_to_the_requesting_principal() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let owner = principal("owner");
    let other = principal("other");
    let request = begin(&Uuid::new_v4().to_string(), 4, None);
    let pending = upload(&service, &owner, request.clone());
    let separate = upload(&service, &other, request.clone());
    assert_ne!(pending.upload_id, separate.upload_id);
    let id = &pending.upload_id;
    let attempt = pending.attempt;
    let status = C::Status {
        upload_id: id.clone(),
    };
    let restart = C::Restart {
        upload_id: id.clone(),
        attempt,
    };
    let commit = finalize(&pending, b"data");
    let cancel = C::Cancel {
        upload_id: id.clone(),
        attempt,
    };
    for command in [status.clone(), restart.clone(), cancel, commit.clone()] {
        assert_eq!(
            service.command(&other, command).unwrap_err(),
            FileError::NotFound
        );
    }
    assert_eq!(
        service.append(&other, id, attempt, 0, b"data"),
        Err(FileError::NotFound)
    );
    let staged = service.append(&owner, id, attempt, 0, b"da").unwrap();
    assert_eq!(upload(&service, &owner, request), staged);
    assert!(list(&service, &owner).is_empty());
    assert_eq!(
        usage(&service, &owner),
        FileUsage {
            logical_bytes: 0,
            physical_bytes: 2,
            pending_bytes: 2,
            reclaimable_bytes: 0,
        }
    );
    let fresh = upload(&service, &owner, restart);
    assert_eq!(&fresh.upload_id, id);
    assert_ne!(fresh.attempt, attempt);
    assert_eq!(fresh.offset, 0);
    assert_eq!(
        service.command(&owner, commit).unwrap_err(),
        FileError::Conflict
    );
    service
        .append(&owner, id, fresh.attempt, 0, b"data")
        .unwrap();
    let commit = finalize(&fresh, b"data");
    let original = version(&service, &owner, commit.clone());
    drop(service);

    let service = open(dir.path());
    assert_eq!(
        service.command(&other, status.clone()).unwrap_err(),
        FileError::NotFound
    );
    let FileReply::Status(FileStatus::Committed { version: recovered }) =
        service.command(&owner, status).unwrap()
    else {
        panic!("missing commit receipt");
    };
    assert_eq!(recovered.file, original.file);
    assert_eq!(version(&service, &owner, commit).file, original.file);
    assert_eq!(list(&service, &owner), [original.file]);
    assert_eq!(usage(&service, &owner).pending_bytes, 0);
    assert!(matches!(
        service.command(
            &other,
            C::Cancel {
                upload_id: separate.upload_id,
                attempt: separate.attempt
            }
        ),
        Ok(FileReply::Cancelled { cancelled: true })
    ));
}

#[test]
fn malformed_ids_and_foreign_references_never_grant_access() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let owner = principal("owner");
    let reader = principal("reader");
    let file = publish(&service, &owner, None, b"file");
    for bad in [
        "bad-id",
        "12345678-1234-4234-8234-123456789ABC",
        "12345678-1234-7234-8234-123456789abc",
        "12345678-1234-4234-1234-123456789abc",
    ] {
        for command in [begin(bad, 1, None), share(&file, &reader, bad)] {
            assert_eq!(
                service.command(&owner, command).unwrap_err(),
                FileError::InvalidRequest,
                "{bad}"
            );
        }
    }
    for limit in [0, 101] {
        assert_eq!(
            service
                .command(
                    &owner,
                    C::List {
                        after: None,
                        limit: Some(limit)
                    }
                )
                .unwrap_err(),
            FileError::InvalidRequest
        );
    }
    let unqualified = PrincipalRef::new(PrincipalKind::SharedAgent, "owner").unwrap();
    assert_eq!(
        service
            .command(&unqualified, C::Stat { file: file.clone() })
            .unwrap_err(),
        FileError::Denied
    );
    let unsafe_number = FileRevision {
        revision: (1_u64 << 53).try_into().unwrap(),
        ..file.clone()
    };
    for command in [
        C::Stat {
            file: unsafe_number.clone(),
        },
        C::List {
            after: Some(unsafe_number),
            limit: None,
        },
    ] {
        assert_eq!(
            service.command(&owner, command).unwrap_err(),
            FileError::InvalidRequest
        );
    }
    assert_eq!(
        service.stat(&unqualified, &file).unwrap_err(),
        FileError::Denied
    );
    let foreign = FileRevision {
        realm: RealmId::parse("elsewhere").unwrap(),
        ..file.clone()
    };
    hidden(&service, &owner, &foreign);
    assert_eq!(
        service
            .command(
                &owner,
                share(&foreign, &reader, &Uuid::new_v4().to_string())
            )
            .unwrap_err(),
        FileError::NotFound
    );
    hidden(&service, &reader, &file);
    assert!(list(&service, &reader).is_empty());
}

#[test]
fn returning_a_report_to_the_human_requires_live_source_authority() {
    use meerkat_core::artifact::FileRight::{Deliver, Derive, Read, Reshare};
    use meerkat_files::FileResultRequest;

    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let domain = TrustDomainId::new("team-1").unwrap();
    let human = PrincipalRef::in_domain(PrincipalKind::Human, "user", domain.clone()).unwrap();
    let personal =
        PrincipalRef::in_domain(PrincipalKind::PersonalAgent, "personal", domain).unwrap();
    let bytes = b"department,amount\r\nTools,150\r\nTools,250\r\n";
    let transfer = upload(
        &service,
        &human,
        C::Begin {
            operation_id: Uuid::new_v4().to_string(),
            filename: "statement.csv".into(),
            media_type: "text/csv".into(),
            size_bytes: bytes.len() as u64,
            expected_head: None,
            expires_at_ms: None,
        },
    );
    service
        .append(&human, &transfer.upload_id, transfer.attempt, 0, bytes)
        .unwrap();
    let source = version(&service, &human, finalize(&transfer, bytes)).file;
    let expires = 4_102_444_800_000;
    let issue = C::Share {
        file: source.clone(),
        grantee: personal.clone(),
        rights: vec![Read, Derive, Reshare, Deliver],
        expires_at_ms: expires,
        operation_id: Uuid::new_v4().to_string(),
    };
    let FileReply::Grant(input) = service.command(&human, issue).unwrap() else {
        panic!("missing input grant");
    };
    let report_bytes = b"department,sum_minor\r\nTools,400\r\n";
    let request = FileResultRequest {
        file: source.clone(),
        operation_id: Uuid::new_v4().to_string(),
        filename: "totals.csv".into(),
        media_type: "text/csv".into(),
        size_bytes: report_bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(report_bytes)),
    };
    let FileReply::Version(report) = service
        .register_result(&personal, None, request, report_bytes.as_slice())
        .unwrap()
    else {
        panic!("missing report registration");
    };
    let file = &report.file;
    assert_eq!(report.owner, personal);
    assert_eq!(report.sources, std::slice::from_ref(&source));
    assert_eq!(report.sha256, format!("{:x}", Sha256::digest(report_bytes)));
    hidden(&service, &human, file);
    assert_eq!(service.stat(&human, &source).unwrap().derived, Some(vec![]));
    let id = Uuid::new_v4().to_string();
    assert_eq!(
        service.return_to_source(&personal, &source, expires, &id),
        Err(FileError::Denied)
    );
    assert_eq!(
        service.return_to_source(&principal("other"), file, expires, &id),
        Err(FileError::NotFound)
    );
    assert_eq!(
        service.return_to_source(&personal, file, expires + 1, &id),
        Err(FileError::Denied)
    );
    assert_eq!(
        service
            .command(&personal, begin(&id, 1, Some(file)))
            .unwrap_err(),
        FileError::Denied
    );
    assert_eq!(
        service.return_to_source(&personal, file, expires, "invalid"),
        Err(FileError::InvalidRequest)
    );
    hidden(&service, &human, file);

    let grant = service
        .return_to_source(&personal, file, expires, &id)
        .unwrap();
    assert_eq!(grant.grantee, human);
    assert_eq!(grant.rights, [Read, Deliver]);
    drop(service);

    let service = open(dir.path());
    assert_eq!(
        service
            .return_to_source(&personal, file, expires, &id)
            .unwrap(),
        grant
    );
    assert_eq!(
        service.return_to_source(&personal, file, expires - 1, &id),
        Err(FileError::Conflict)
    );
    let shared = service.stat(&human, file).unwrap();
    assert_eq!(shared.rights, [Read, Deliver]);
    assert_eq!(shared.access_expires_at_ms, Some(expires));
    assert_eq!(shared.sources, std::slice::from_ref(&source));
    assert_eq!(
        service.stat(&human, &source).unwrap().derived,
        Some(vec![file.clone()])
    );
    assert_eq!(
        service
            .read_range(&human, file, 0, shared.size_bytes)
            .unwrap(),
        report_bytes
    );
    service.authorize(&human, file, Deliver).unwrap();
    assert_eq!(
        service.authorize(&human, file, Reshare),
        Err(FileError::Denied)
    );
    hidden(&service, &principal("other"), file);

    let revoke = C::Revoke {
        file: source.clone(),
        grant_id: input.grant_id,
    };
    assert!(matches!(
        service.command(&human, revoke),
        Ok(FileReply::Revoked { revoked: true })
    ));
    hidden(&service, &human, file);
    hidden(&service, &personal, file);
    assert_eq!(
        service.authorize(&human, file, Deliver),
        Err(FileError::NotFound)
    );
    assert_eq!(
        service.return_to_source(&personal, file, expires, &id),
        Err(FileError::NotFound)
    );
    drop(service);
    let service = open(dir.path());
    hidden(&service, &human, file);
    assert_eq!(service.stat(&human, &source).unwrap().derived, Some(vec![]));
    assert_eq!(list(&service, &human), [source]);
}

#[test]
fn multi_source_results_require_every_input_before_and_after_publication() {
    for revoked in [0, 1] {
        let dir = tempfile::tempdir().unwrap();
        let service = open(dir.path());
        let owner = principal("owner");
        let analyst = principal("analyst");
        let sources = [
            publish(&service, &owner, None, b"one"),
            publish(&service, &owner, None, b"two"),
        ];
        let start = |sources| C::BeginResult {
            operation_id: Uuid::new_v4().to_string(),
            filename: "combined.bin".into(),
            media_type: "application/octet-stream".into(),
            size_bytes: 2,
            sources,
            expires_at_ms: None,
        };
        for invalid in [vec![], vec![sources[0].clone(); 2]] {
            assert_eq!(
                service.command(&owner, start(invalid)).unwrap_err(),
                FileError::InvalidRequest
            );
        }
        let mut grants = Vec::new();
        for source in &sources {
            assert_eq!(
                service
                    .command(&analyst, start(sources.to_vec()))
                    .unwrap_err(),
                FileError::NotFound
            );
            let share_source = C::Share {
                file: source.clone(),
                grantee: analyst.clone(),
                rights: vec![FileRight::Read, FileRight::Derive, FileRight::Reshare],
                expires_at_ms: 4_102_444_800_000,
                operation_id: Uuid::new_v4().to_string(),
            };
            let FileReply::Grant(grant) = service.command(&owner, share_source).unwrap() else {
                panic!("missing source grant");
            };
            grants.push(grant);
        }

        let stage_pair = || {
            let pair = upload(&service, &analyst, start(sources.to_vec()));
            service
                .append(&analyst, &pair.upload_id, pair.attempt, 0, b"12")
                .unwrap()
        };
        let first = stage_pair();
        let report = version(&service, &analyst, finalize(&first, b"12"));
        assert_eq!(report.sources, sources);
        grant_read(&service, &analyst, &report.file, &owner);
        let pending = stage_pair();
        drop(service);

        let service = open(dir.path());
        assert_eq!(
            service.read_range(&owner, &report.file, 0, 2).unwrap(),
            b"12"
        );
        let revoke = C::Revoke {
            file: sources[revoked].clone(),
            grant_id: grants[revoked].grant_id.clone(),
        };
        assert!(matches!(
            service.command(&owner, revoke),
            Ok(FileReply::Revoked { revoked: true })
        ));
        for command in [
            finalize(&pending, b"12"),
            finalize(&first, b"12"),
            C::Status {
                upload_id: first.upload_id,
            },
            C::Restart {
                upload_id: pending.upload_id.clone(),
                attempt: pending.attempt,
            },
        ] {
            assert_eq!(
                service.command(&analyst, command).unwrap_err(),
                FileError::NotFound
            );
        }
        assert_eq!(usage(&service, &analyst).logical_bytes, 2);
        hidden(&service, &owner, &report.file);
        hidden(&service, &analyst, &report.file);
        drop(service);

        let service = open(dir.path());
        hidden(&service, &owner, &report.file);
        hidden(&service, &analyst, &report.file);
        let remaining = &sources[1 - revoked];
        assert_eq!(list(&service, &analyst), std::slice::from_ref(remaining));
        assert_eq!(
            service.stat(&analyst, remaining).unwrap().derived,
            Some(vec![])
        );
        assert!(matches!(
            service.command(
                &analyst,
                C::Cancel {
                    upload_id: pending.upload_id,
                    attempt: pending.attempt
                }
            ),
            Ok(FileReply::Cancelled { cancelled: true })
        ));
        assert_eq!(usage(&service, &analyst).pending_bytes, 0);
    }
}

#[test]
fn content_free_access_observations_bind_denied_and_allowed_reads_to_the_same_pin() {
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let records = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let observations = Arc::clone(&records);
    let service = open(dir.path()).with_access_observer(move |event| {
        observations.lock().push(event.clone());
    });
    let owner = principal("private-owner");
    let other = principal("unrelated-reader");
    let file = publish(&service, &owner, None, b"private statement");
    assert_eq!(service.read_range(&owner, &file, 0, 7).unwrap(), b"private");
    assert_eq!(
        service.read_range(&other, &file, 0, 7),
        Err(FileError::NotFound)
    );
    let events = records.lock();
    let reads: Vec<_> = events
        .iter()
        .filter(|e| e.operation == "read_range")
        .collect();
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[0].decision, "allowed");
    assert_eq!(reads[1].decision, "not_found");
    assert_ne!(reads[0].subject, reads[1].subject);
    assert!(reads[0].revision.is_some());
    assert_eq!(reads[0].revision, reads[1].revision);
    assert!(reads.iter().all(|e| e.at_ms.is_some()));
    let trace = format!("{events:?}");
    for private in ["private", "model.blend", "unrelated-reader", "team-1"] {
        assert!(!trace.contains(private));
    }
}
