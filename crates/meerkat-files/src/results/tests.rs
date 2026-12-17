#![allow(clippy::unwrap_used)]

use super::*;
use crate::{FileCommand, FileLimits};
use meerkat_core::{
    artifact::FileRevision,
    auth::{PrincipalKind, TrustDomainId},
    connection::RealmId,
};

const OUTPUT: &[u8] = b"\x00\xffreport\r\n0123456789";

fn principal(name: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::SharedAgent,
        name,
        TrustDomainId::new("team").unwrap(),
    )
    .unwrap()
}

fn open(dir: &tempfile::TempDir) -> FileService {
    FileService::open(
        dir.path(),
        RealmId::parse("local").unwrap(),
        principal("host"),
        FileLimits {
            max_chunk_bytes: 5,
            ..FileLimits::default()
        },
    )
    .unwrap()
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn source(service: &FileService, owner: &PrincipalRef) -> FileRevision {
    let bytes = b"input";
    let FileReply::Upload(upload) = service
        .command(
            owner,
            FileCommand::Begin {
                operation_id: Uuid::new_v4().to_string(),
                filename: "input.dat".into(),
                media_type: "application/octet-stream".into(),
                size_bytes: bytes.len() as u64,
                expected_head: None,
                expires_at_ms: Some(now_ms().unwrap() + 600_000),
            },
        )
        .unwrap()
    else {
        unreachable!()
    };
    service
        .append(owner, &upload.upload_id, upload.attempt, 0, bytes)
        .unwrap();
    let FileReply::Version(record) = service
        .command(
            owner,
            FileCommand::Finalize {
                upload_id: upload.upload_id,
                attempt: upload.attempt,
                size_bytes: bytes.len() as u64,
                sha256: digest(bytes),
            },
        )
        .unwrap()
    else {
        unreachable!()
    };
    record.file
}

fn request(file: &FileRevision) -> FileResultRequest {
    FileResultRequest {
        file: file.clone(),
        operation_id: Uuid::new_v4().to_string(),
        filename: "result.bin".into(),
        media_type: "application/octet-stream".into(),
        size_bytes: OUTPUT.len() as u64,
        sha256: digest(OUTPUT),
    }
}

fn work<'a>(
    owner: &'a PrincipalRef,
    holder: &'a PrincipalRef,
    file: &'a FileRevision,
) -> FileWork<'a> {
    FileWork {
        holder,
        initiator: owner,
        order_id: "order_a",
        inputs: std::slice::from_ref(file),
        rights: &[FileRight::Read, FileRight::Derive],
        expires_at_ms: now_ms().unwrap() + 60_000,
        holder_lease_expires_at_ms: None,
        grant_temporary: true,
    }
}

fn read(service: &FileService, owner: &PrincipalRef, file: &FileRevision) -> Vec<u8> {
    let record = service.stat(owner, file).unwrap();
    let mut data = Vec::new();
    while (data.len() as u64) < record.size_bytes {
        let offset = data.len() as u64;
        let length = (record.size_bytes - offset).min(service.limits().max_chunk_bytes);
        data.extend(service.read_range(owner, file, offset, length).unwrap());
    }
    data
}

#[test]
fn delegated_result_is_pinned_once_and_remains_with_initiator_after_closure() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("personal");
    let holder = principal("finance");
    let input = source(&service, &owner);
    let order = work(&owner, &holder, &input);
    let grant = service.share_for_work(&input, &order).unwrap();
    let req = request(&input);
    let submit =
        |actor, w: &FileWork<'_>| service.register_result(actor, Some(w), req.clone(), OUTPUT);
    assert!(submit(&owner, &order).is_err());
    assert!(
        submit(
            &holder,
            &FileWork {
                holder_lease_expires_at_ms: Some(1),
                ..order
            }
        )
        .is_err()
    );
    assert!(
        submit(
            &holder,
            &FileWork {
                rights: &[FileRight::Read],
                ..order
            }
        )
        .is_err()
    );
    assert!(
        submit(
            &holder,
            &FileWork {
                inputs: &[],
                ..order
            }
        )
        .is_err()
    );
    assert_eq!(service.store.read_bytes(), 0);
    let FileReply::WorkResult {
        file,
        operation_id,
        order_id,
    } = submit(&holder, &order).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(operation_id.to_string(), req.operation_id);
    assert_eq!(order_id, order.order_id);
    assert!(service.stat(&holder, &file).is_err());
    drop(service);
    let service = open(&dir);
    let renewed = FileWork {
        holder_lease_expires_at_ms: Some(now_ms().unwrap() + 30_000),
        ..order
    };
    let FileReply::WorkResult { file: replayed, .. } = service
        .register_result(&holder, Some(&renewed), req.clone(), io::empty())
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(replayed, file);
    service
        .verify_result(&owner, &file, order.inputs, operation_id, &order_id)
        .unwrap();
    assert!(
        service
            .verify_result(&owner, &file, order.inputs, operation_id, "wrong")
            .is_err()
    );
    assert!(
        service
            .verify_result(&owner, &file, order.inputs, Uuid::new_v4(), &order_id)
            .is_err()
    );
    assert!(
        service
            .verify_result(&owner, &file, &[], operation_id, &order_id)
            .is_err()
    );
    assert_eq!(
        service
            .register_result(&owner, None, req.clone(), OUTPUT)
            .unwrap_err(),
        FileError::Conflict
    );
    service
        .command(
            &owner,
            FileCommand::Revoke {
                file: input.clone(),
                grant_id: grant.grant_id,
            },
        )
        .unwrap();
    assert!(
        service
            .register_result(&holder, Some(&order), req, OUTPUT)
            .is_err()
    );
    assert!(service.stat(&holder, &file).is_err());
    let report = service.stat(&owner, &file).unwrap();
    assert_eq!(report.owner, owner);
    assert_eq!(report.sources, std::slice::from_ref(&input));
    assert_eq!(report.work_order_id, Some(order_id));
    assert_eq!(
        report.expires_at_ms,
        service.stat(&owner, &input).unwrap().expires_at_ms
    );
    assert_eq!(read(&service, &owner, &file), OUTPUT);
}

#[test]
fn replay_rejects_different_source_digest_or_name_and_never_reopens_committed_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let req = request(&source(&service, &owner));
    let submit = |r| service.register_result(&owner, None, r, OUTPUT);
    let FileReply::Version(version) = submit(req.clone()).unwrap() else {
        unreachable!()
    };
    assert_eq!(version.sha256, req.sha256);
    let FileReply::Version(replay) = service
        .register_result(&owner, None, req.clone(), io::empty())
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(replay.file, version.file);
    for changed in [
        FileResultRequest {
            file: source(&service, &owner),
            ..req.clone()
        },
        FileResultRequest {
            sha256: digest(b"other"),
            ..req.clone()
        },
        FileResultRequest {
            filename: "other".into(),
            ..req.clone()
        },
        FileResultRequest {
            media_type: "text/plain".into(),
            ..req.clone()
        },
    ] {
        assert_eq!(submit(changed).unwrap_err(), FileError::Conflict);
    }
    assert_eq!(
        service.stat(&owner, &req.file).unwrap().derived.unwrap(),
        std::slice::from_ref(&version.file)
    );
    assert_eq!(service.store.read_bytes(), 0);
}

#[test]
fn interrupted_registration_restarts_safely_and_rejects_raw_upload_commands() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let req = request(&source(&service, &owner));
    assert_eq!(
        service
            .register_result(&owner, None, req.clone(), &OUTPUT[..7])
            .unwrap_err(),
        FileError::Integrity
    );
    let Some((_, UploadStatus::Uploading { upload })) = service
        .store
        .by_operation(&owner, &req.operation_id, now_ms().unwrap())
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(upload.offset, 5);
    assert_eq!(
        service
            .append(
                &owner,
                &upload.upload_id,
                upload.attempt,
                upload.offset,
                b"other"
            )
            .unwrap_err(),
        FileError::NotFound
    );
    for command in [
        FileCommand::Restart {
            upload_id: upload.upload_id.clone(),
            attempt: upload.attempt,
        },
        FileCommand::Status {
            upload_id: upload.upload_id.clone(),
        },
        FileCommand::Finalize {
            upload_id: upload.upload_id.clone(),
            attempt: upload.attempt,
            size_bytes: upload.offset,
            sha256: digest(&OUTPUT[..5]),
        },
        FileCommand::Cancel {
            upload_id: upload.upload_id,
            attempt: upload.attempt,
        },
    ] {
        assert_eq!(
            service.command(&owner, command).unwrap_err(),
            FileError::NotFound
        );
    }
    drop(service);
    let service = open(&dir);
    let FileReply::Version(result) = service.register_result(&owner, None, req, OUTPUT).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(read(&service, &owner, &result.file), OUTPUT);
}

#[test]
fn corrupt_excess_or_unverified_bytes_never_publish() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let input = source(&service, &owner);
    let mut wrong = request(&input);
    wrong.sha256 = digest(b"wrong");
    assert_eq!(
        service
            .register_result(&owner, None, wrong, OUTPUT)
            .unwrap_err(),
        FileError::Integrity
    );
    assert_eq!(
        service
            .register_result(&owner, None, request(&input), OUTPUT.chain(&b"more"[..]))
            .unwrap_err(),
        FileError::Integrity
    );
    let mut invalid = request(&input);
    invalid.sha256 = "invalid".into();
    assert_eq!(
        service
            .register_result(&owner, None, invalid, OUTPUT)
            .unwrap_err(),
        FileError::InvalidRequest
    );
    assert!(
        service
            .stat(&owner, &input)
            .unwrap()
            .derived
            .unwrap()
            .is_empty()
    );
    assert_eq!(read(&service, &owner, &input), b"input");
}

#[test]
fn losing_the_source_denies_the_last_publication_check_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let actor = principal("analyst");
    let input = source(&service, &owner);
    let FileReply::Grant(grant) = service
        .command(
            &owner,
            FileCommand::Share {
                file: input.clone(),
                grantee: actor.clone(),
                rights: vec![FileRight::Read, FileRight::Derive],
                expires_at_ms: now_ms().unwrap() + 60_000,
                operation_id: Uuid::new_v4().to_string(),
            },
        )
        .unwrap()
    else {
        unreachable!()
    };
    let req = request(&input);
    let FileReply::Version(result) = service
        .register_result(&actor, None, req.clone(), OUTPUT)
        .unwrap()
    else {
        unreachable!()
    };
    assert!(!result.rights.contains(&FileRight::Deliver));
    assert!(!result.rights.contains(&FileRight::Reshare));
    struct AtEof<F>(F);
    impl<F: Fn()> Read for AtEof<F> {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            self.0();
            Ok(0)
        }
    }
    let revoke = AtEof(|| {
        service
            .command(
                &owner,
                FileCommand::Revoke {
                    file: input.clone(),
                    grant_id: grant.grant_id.clone(),
                },
            )
            .unwrap();
    });
    let later = request(&input);
    assert!(
        service
            .register_result(&actor, None, later.clone(), OUTPUT.chain(revoke))
            .is_err()
    );
    assert!(!matches!(
        service
            .store
            .by_operation(&actor, &later.operation_id, now_ms().unwrap())
            .unwrap(),
        Some((_, UploadStatus::Committed { .. }))
    ));
    assert!(service.register_result(&actor, None, req, OUTPUT).is_err());
    assert!(service.stat(&actor, &result.file).is_err());
}

#[test]
fn order_binds_all_inputs_and_revocation_of_either_denies_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let initiator = principal("personal");
    let holder = principal("specialist");
    let first = source(&service, &owner);
    let second = source(&service, &initiator);
    let inputs = [first.clone(), second.clone()];
    let order = FileWork {
        inputs: &inputs,
        ..work(&initiator, &holder, &second)
    };
    let req = request(&second);
    assert!(
        service
            .register_result(&holder, Some(&order), req.clone(), OUTPUT)
            .is_err()
    );
    let FileReply::Grants { grants } = service
        .command(
            &initiator,
            FileCommand::Grants {
                file: second.clone(),
            },
        )
        .unwrap()
    else {
        unreachable!()
    };
    assert!(grants.is_empty());
    let FileReply::Grant(grant) = service
        .command(
            &owner,
            FileCommand::Share {
                file: first.clone(),
                grantee: initiator.clone(),
                rights: vec![FileRight::Read, FileRight::Derive, FileRight::Reshare],
                expires_at_ms: now_ms().unwrap() + 120_000,
                operation_id: Uuid::new_v4().to_string(),
            },
        )
        .unwrap()
    else {
        unreachable!()
    };
    let FileReply::WorkResult {
        file,
        order_id,
        operation_id,
    } = service
        .register_result(&holder, Some(&order), req, OUTPUT)
        .unwrap()
    else {
        unreachable!()
    };
    let record = service.stat(&initiator, &file).unwrap();
    assert_eq!(record.sources, inputs);
    assert_eq!(
        record.expires_at_ms,
        service.stat(&owner, &first).unwrap().expires_at_ms
    );
    service
        .verify_result(&initiator, &file, &inputs, operation_id, &order_id)
        .unwrap();
    assert!(
        service
            .verify_result(
                &initiator,
                &file,
                std::slice::from_ref(&second),
                operation_id,
                &order_id
            )
            .is_err()
    );
    drop(service);
    let service = open(&dir);
    service
        .command(
            &owner,
            FileCommand::Revoke {
                file: first,
                grant_id: grant.grant_id,
            },
        )
        .unwrap();
    assert!(service.stat(&initiator, &second).is_ok());
    assert!(service.read_range(&initiator, &file, 0, 1).is_err());
    assert!(
        service
            .verify_result(&initiator, &file, &inputs, operation_id, &order_id)
            .is_err()
    );
}

#[test]
fn frozen_result_finishes_after_restart_without_reading_a_new_body() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let req = request(&source(&service, &owner));
    let mut pending = service.begin_result(&owner, None, req.clone()).unwrap();
    for chunk in OUTPUT.chunks(5) {
        pending = service.append_result(&owner, None, pending, chunk).unwrap();
    }
    drop(service.verify_pending_result(pending).unwrap());
    drop(service);
    let service = open(&dir);
    let FileReply::Version(result) = service
        .register_result(&owner, None, req, io::empty())
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(read(&service, &owner, &result.file), OUTPUT);
}

#[test]
fn result_size_is_governed_by_host_limits_and_one_bounded_chunk() {
    struct Pattern {
        remaining: u64,
        max_chunk: u64,
    }
    impl Read for Pattern {
        fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
            assert!(dst.len() as u64 <= self.max_chunk);
            let count = (dst.len() as u64).min(self.remaining);
            self.remaining -= count;
            dst[..count as usize].fill(0xab);
            Ok(count as usize)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let service = FileService::open(
        dir.path(),
        RealmId::parse("local").unwrap(),
        principal("host"),
        FileLimits::default(),
    )
    .unwrap();
    let owner = principal("owner");
    let input = source(&service, &owner);
    let mut req = request(&input);
    req.size_bytes = 17 << 20;
    req.sha256 = "a2a4453ddc296383fb9c202a81fd9160cdb842045dde64761f4b426a69a6a1ec".into();
    let mut body = Pattern {
        remaining: req.size_bytes,
        max_chunk: service.limits().max_chunk_bytes,
    };
    let FileReply::Version(version) = service
        .register_result(&owner, None, req.clone(), &mut body)
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(body.remaining, 0);
    assert_eq!(version.size_bytes, req.size_bytes);
    assert_eq!(version.sha256, req.sha256);
    assert_eq!(
        service
            .read_range(&owner, &version.file, req.size_bytes - 32, 32)
            .unwrap(),
        [0xab; 32]
    );
    req.size_bytes = service.limits().max_file_bytes + 1;
    req.operation_id = Uuid::new_v4().to_string();
    assert_eq!(
        service
            .register_result(&owner, None, req, io::empty())
            .unwrap_err(),
        FileError::TooLarge
    );
}

#[test]
fn a_restarted_attempt_fences_stale_reader_feedback() {
    struct Superseded<F> {
        on_read: Option<F>,
    }
    impl<F: FnOnce()> Read for Superseded<F> {
        fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
            if let Some(retry) = self.on_read.take() {
                retry();
            }
            dst.fill(0x55);
            Ok(dst.len())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let req = request(&source(&service, &owner));
    let stale = Superseded {
        on_read: Some(|| {
            service
                .register_result(&owner, None, req.clone(), OUTPUT)
                .unwrap();
        }),
    };
    assert_eq!(
        service
            .register_result(&owner, None, req.clone(), stale)
            .unwrap_err(),
        FileError::Conflict
    );
    let FileReply::Version(replay) = service
        .register_result(&owner, None, req, io::empty())
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(read(&service, &owner, &replay.file), OUTPUT);
}

#[test]
fn segmented_registration_requires_fresh_lease_and_exact_order_at_each_step() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let actor = principal("worker");
    let input = source(&service, &owner);
    let order = work(&owner, &actor, &input);
    let expired = FileWork {
        holder_lease_expires_at_ms: Some(1),
        ..order
    };
    let renewed = FileWork {
        holder_lease_expires_at_ms: Some(now_ms().unwrap() + 45_000),
        ..order
    };
    let req = request(&input);
    let begin = || {
        service
            .begin_result(&actor, Some(&order), req.clone())
            .unwrap()
    };
    let pending = begin();
    assert!(pending.needs_stream());
    assert!(matches!(
        service.append_result(&actor, Some(&expired), pending, &OUTPUT[..5]),
        Err(FileError::Denied)
    ));
    assert!(matches!(
        service.append_result(&owner, None, begin(), &OUTPUT[..5]),
        Err(FileError::Denied)
    ));
    let mut pending = begin();
    for chunk in OUTPUT.chunks(5) {
        pending = service
            .append_result(&actor, Some(&renewed), pending, chunk)
            .unwrap();
    }
    assert_eq!(pending.offset(), req.size_bytes);
    let proof = service.verify_pending_result(pending).unwrap();
    assert_eq!(
        service
            .publish_result(&actor, Some(&expired), proof)
            .unwrap_err(),
        FileError::Denied
    );
    let frozen = || {
        let current = begin();
        assert!(!current.needs_stream());
        service.verify_pending_result(current).unwrap()
    };
    let different = FileWork {
        order_id: "order_b",
        ..renewed
    };
    assert_eq!(
        service
            .publish_result(&actor, Some(&different), frozen())
            .unwrap_err(),
        FileError::Denied
    );
    assert_eq!(
        service.publish_result(&owner, None, frozen()).unwrap_err(),
        FileError::Denied
    );
    assert!(
        service
            .stat(&owner, &input)
            .unwrap()
            .derived
            .unwrap()
            .is_empty()
    );
    let FileReply::WorkResult { file, .. } = service
        .publish_result(&actor, Some(&renewed), frozen())
        .unwrap()
    else {
        unreachable!()
    };
    let FileReply::WorkResult { file: again, .. } = service
        .publish_result(&actor, Some(&renewed), frozen())
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(again, file);
    assert_eq!(read(&service, &owner, &file), OUTPUT);
}

#[test]
fn revoking_scoped_access_stops_both_staging_and_publication_of_verified_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let owner = principal("owner");
    let actor = principal("worker");
    let input = source(&service, &owner);
    let order = work(&owner, &actor, &input);
    let grant = service.share_for_work(&input, &order).unwrap();
    let begin = || {
        service
            .begin_result(&actor, Some(&order), request(&input))
            .unwrap()
    };
    let append = |p, chunk: &[u8]| {
        service
            .append_result(&actor, Some(&order), p, chunk)
            .unwrap()
    };
    let partial = append(begin(), &OUTPUT[..5]);
    let mut complete = begin();
    for chunk in OUTPUT.chunks(5) {
        complete = append(complete, chunk);
    }
    let verified = service.verify_pending_result(complete).unwrap();
    service
        .command(
            &owner,
            FileCommand::Revoke {
                file: input.clone(),
                grant_id: grant.grant_id,
            },
        )
        .unwrap();
    assert!(
        service
            .append_result(&actor, Some(&order), partial, &OUTPUT[5..10])
            .is_err()
    );
    assert!(
        service
            .publish_result(&actor, Some(&order), verified)
            .is_err()
    );
    assert!(
        service
            .stat(&owner, &input)
            .unwrap()
            .derived
            .unwrap()
            .is_empty()
    );
}

#[test]
fn only_explicit_return_exposes_the_work_link_to_the_source_owner() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(&dir);
    let original = principal("sender");
    let personal = principal("personal");
    let specialist = principal("specialist");
    let input = source(&service, &original);
    let expires = now_ms().unwrap() + 300_000;
    let share = |actor: &PrincipalRef,
                 file: &FileRevision,
                 grantee: &PrincipalRef,
                 rights: Vec<FileRight>| {
        service
            .command(
                actor,
                FileCommand::Share {
                    file: file.clone(),
                    grantee: grantee.clone(),
                    rights,
                    expires_at_ms: expires,
                    operation_id: Uuid::new_v4().to_string(),
                },
            )
            .unwrap()
    };
    let FileReply::Grant(parent) = share(
        &original,
        &input,
        &personal,
        vec![
            FileRight::Read,
            FileRight::Derive,
            FileRight::Reshare,
            FileRight::Deliver,
        ],
    ) else {
        unreachable!()
    };
    let order = work(&personal, &specialist, &input);
    let FileReply::WorkResult { file, .. } = service
        .register_result(&specialist, Some(&order), request(&input), OUTPUT)
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(
        service.stat(&original, &file).unwrap_err(),
        FileError::NotFound
    );
    share(&personal, &file, &original, vec![FileRight::Read]);
    assert!(
        service
            .stat(&original, &file)
            .unwrap()
            .work_order_id
            .is_none()
    );
    service
        .return_to_source(&personal, &file, expires - 1, &Uuid::new_v4().to_string())
        .unwrap();
    let projection = service.stat(&original, &file).unwrap();
    assert_eq!(projection.work_order_id.as_deref(), Some(order.order_id));
    assert!(!projection.can_manage_grants);
    service
        .command(
            &original,
            FileCommand::Revoke {
                file: input,
                grant_id: parent.grant_id,
            },
        )
        .unwrap();
    assert_eq!(
        service.stat(&original, &file).unwrap_err(),
        FileError::NotFound
    );
}
