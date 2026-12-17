#![allow(clippy::unwrap_used)]

use super::*;
use meerkat_core::auth::{PrincipalKind, TrustDomainId};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

fn principal(id: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::Human,
        id,
        TrustDomainId::new("local").unwrap(),
    )
    .unwrap()
}

fn store(root: &TempDir, limits: FileLimits) -> FileStore {
    FileStore::open(
        &root.path().join("files.sqlite"),
        RealmId::parse("test").unwrap(),
        limits,
    )
    .unwrap()
}

fn intent(size_bytes: u64) -> UploadIntent {
    UploadIntent {
        operation_id: Uuid::new_v4().to_string(),
        filename: "data.blend".into(),
        media_type: "application/octet-stream".into(),
        size_bytes,
        expected_head: None,
        detected_media_type: None,
        expires_at_ms: None,
        sources: Vec::new(),
        origin: "direct".into(),
        result: None,
    }
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn stage(store: &FileStore, owner: &PrincipalRef, request: &UploadIntent, data: &[u8]) -> Upload {
    let upload = store.begin(owner, request, 0).unwrap();
    store
        .append(owner, &upload.upload_id, upload.attempt, 0, data, 1)
        .unwrap()
}

fn finish(
    store: &FileStore,
    owner: &PrincipalRef,
    upload: &Upload,
    data: &[u8],
) -> Result<StoredVersion> {
    store.finalize(
        owner,
        &upload.upload_id,
        upload.attempt,
        data.len() as u64,
        &digest(data),
        2,
    )
}

#[test]
fn frozen_and_published_attempts_recover_the_same_revision() {
    let dir = tempfile::tempdir().unwrap();
    let owner = principal("a");
    let first = store(&dir, FileLimits::default());
    let request = intent(3);
    let transfer = stage(&first, &owner, &request, b"abc");
    let id = &transfer.upload_id;
    let proof = digest(b"abc");
    first
        .freeze(
            &owner,
            id,
            Finalization {
                attempt: 1,
                size_bytes: 3,
                sha256: &proof,
            },
            1,
        )
        .unwrap();
    drop(first);
    let second = store(&dir, FileLimits::default());
    assert_eq!(
        second.status(&owner, id, 1).unwrap(),
        UploadStatus::Verifying
    );
    assert_eq!(second.begin(&owner, &request, 1).unwrap(), transfer);
    assert_eq!(
        second.restart(&owner, id, 1, 1),
        Err(StorageError::Conflict)
    );
    assert!(second.list(None, 10, 1).unwrap().is_empty());
    assert_eq!(
        finish(&second, &owner, &transfer, b"bad"),
        Err(StorageError::Conflict)
    );
    let version = finish(&second, &owner, &transfer, b"abc").unwrap();
    drop(second);
    let third = store(&dir, FileLimits::default());
    assert_eq!(
        third.operation_id(&version.file).unwrap(),
        request.operation_id
    );
    assert_eq!(third.begin(&owner, &request, 3).unwrap(), transfer);
    assert_eq!(third.intent(&owner, id).unwrap(), request);
    assert_eq!(
        third.finalize(&owner, id, 1, 3, &proof, 4).unwrap(),
        version
    );
    assert_eq!(
        third.finalize(&owner, id, 1, 3, &digest(b"bad"), 4),
        Err(StorageError::Conflict)
    );
    assert_eq!(third.list(None, 10, 4).unwrap(), vec![version]);
    assert_eq!(third.usage(&owner, 4).unwrap().logical_bytes, 3);
}

#[test]
fn attempts_bind_principal_and_destination_and_interrupt_restarts_at_zero() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir, FileLimits::default());
    let owner = principal("a");
    let other = principal("b");
    let mut request = intent(5);
    let transfer = stage(&store, &owner, &request, b"ab");
    let id = &transfer.upload_id;
    assert_eq!(store.status(&other, id, 1), Err(StorageError::NotFound));
    assert_eq!(store.intent(&other, id), Err(StorageError::NotFound));
    assert_eq!(
        store.append(&other, id, 1, 2, b"c", 1),
        Err(StorageError::NotFound)
    );
    assert_eq!(store.cancel(&other, id, 1, 1), Err(StorageError::NotFound));
    assert_eq!(
        store.append(&owner, id, 1, 2, b"cdef", 1),
        Err(StorageError::TooLarge)
    );
    assert_eq!(
        store.append(&owner, id, 1, 0, b"xy", 1),
        Err(StorageError::Conflict)
    );
    assert_eq!(
        store.append(&owner, id, 1, 2, b"", 1),
        Err(StorageError::InvalidRequest)
    );
    assert_eq!(
        store.finalize(&owner, id, 1, 5, &digest(b"abcde"), 1),
        Err(StorageError::Integrity)
    );
    request.origin = "different".into();
    assert_eq!(
        store.begin(&owner, &request, 1),
        Err(StorageError::Conflict)
    );
    let retry = store.restart(&owner, id, 1, 2).unwrap();
    assert_eq!((retry.attempt, retry.offset), (2, 0));
    assert_eq!(
        store.append(&owner, id, 1, 0, b"stale", 2),
        Err(StorageError::Conflict)
    );
    assert_eq!(store.cancel(&owner, id, 1, 2), Err(StorageError::Conflict));
    store.append(&owner, id, 2, 0, b"fresh", 2).unwrap();
    let version = finish(&store, &owner, &retry, b"fresh").unwrap();
    assert_eq!(store.read_range(&version.file, 0, 5, 3).unwrap(), b"fresh");
    assert_eq!(store.cancel(&owner, id, 2, 3), Err(StorageError::Conflict));
    assert_eq!(
        store.read_range(&version.file, u64::MAX, 1, 3),
        Err(StorageError::InvalidRange)
    );
    assert_eq!(
        store.read_range(&version.file, 0, 0, 3),
        Err(StorageError::InvalidRange)
    );
    assert_eq!(
        store.read_range(&version.file, 2, 4, 3),
        Err(StorageError::InvalidRange)
    );
    assert_eq!(
        store.read_range(&version.file, 0, MAX_CHUNK + 1, 3),
        Err(StorageError::InvalidRange)
    );
}

#[test]
fn cancellation_and_mismatch_never_publish_or_leak_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let owner = principal("a");
    let store = store(
        &dir,
        FileLimits {
            max_total_bytes: 3,
            ..FileLimits::default()
        },
    );
    let first = stage(&store, &owner, &intent(3), b"abc");
    assert_eq!(
        finish(&store, &owner, &first, b"xyz"),
        Err(StorageError::Integrity)
    );
    assert_eq!(
        store.status(&owner, &first.upload_id, 2).unwrap(),
        UploadStatus::Cancelled
    );
    let second = stage(&store, &owner, &intent(3), b"abc");
    let command = Finalization {
        attempt: 1,
        size_bytes: 3,
        sha256: &digest(b"abc"),
    };
    store.freeze(&owner, &second.upload_id, command, 2).unwrap();
    let observed = store
        .observe_bytes(&owner, &second.upload_id, command, 2)
        .unwrap();
    store.cancel(&owner, &second.upload_id, 1, 3).unwrap();
    store.cancel(&owner, &second.upload_id, 1, 4).unwrap();
    assert_eq!(
        store.publish(&owner, &second.upload_id, command, &observed, 4),
        Err(StorageError::Conflict)
    );
    assert_eq!(store.usage(&owner, 4).unwrap().physical_bytes, 0);
    assert!(store.list(None, 10, 4).unwrap().is_empty());
    let empty = store.begin(&owner, &intent(0), 4).unwrap();
    assert_eq!(finish(&store, &owner, &empty, b"").unwrap().size_bytes, 0);
}

#[test]
fn old_revisions_survive_head_races_and_owners_never_share_identity() {
    let dir = tempfile::tempdir().unwrap();
    let a = principal("a");
    let b = principal("b");
    let store = store(&dir, FileLimits::default());
    let first = intent(1);
    let a1 = finish(&store, &a, &stage(&store, &a, &first, b"a"), b"a").unwrap();
    let b1 = finish(&store, &b, &stage(&store, &b, &first, b"a"), b"a").unwrap();
    assert_ne!(a1.file, b1.file);
    let next = UploadIntent {
        expected_head: Some(a1.file.clone()),
        ..intent(1)
    };
    assert_eq!(store.begin(&b, &next, 3), Err(StorageError::NotFound));
    let left = stage(&store, &a, &next, b"x");
    let right = stage(
        &store,
        &a,
        &UploadIntent {
            expected_head: Some(a1.file.clone()),
            ..intent(1)
        },
        b"y",
    );
    let a2 = finish(&store, &a, &right, b"y").unwrap();
    assert_eq!(finish(&store, &a, &left, b"x"), Err(StorageError::Conflict));
    assert_eq!(a2.file.revision.get(), 2);
    assert_eq!(a1.file.artifact_id, a2.file.artifact_id);
    assert_eq!(store.read_range(&a1.file, 0, 1, 3).unwrap(), b"a");
    let mut sorted = store.list(None, 3, 3).unwrap();
    assert_eq!(sorted.len(), 3);
    let page = store.list(None, 1, 3).unwrap();
    assert_eq!(page[0], sorted.remove(0));
    assert_eq!(store.list(Some(&page[0].file), 2, 3).unwrap(), sorted);
    store.delete(&a2.file, 4).unwrap();
    assert_eq!(store.stat(&a2.file, 5), Err(StorageError::NotFound));
    assert_eq!(
        store.begin(
            &a,
            &UploadIntent {
                expected_head: Some(a1.file.clone()),
                ..intent(1)
            },
            5
        ),
        Err(StorageError::NotFound)
    );
    store.delete(&a1.file, 6).unwrap();
    assert_eq!(store.read_range(&b1.file, 0, 1, 7).unwrap(), b"a");
    let other_realm = FileStore::open(
        &store.path,
        RealmId::parse("other").unwrap(),
        FileLimits::default(),
    )
    .unwrap();
    assert!(other_realm.list(None, 1, 8).unwrap().is_empty());
    assert_eq!(other_realm.stat(&b1.file, 8), Err(StorageError::NotFound));
}

#[test]
fn deadline_denies_before_reaper_and_releases_quota_once() {
    let dir = tempfile::tempdir().unwrap();
    let owner = principal("a");
    let store = store(
        &dir,
        FileLimits {
            max_total_bytes: 6,
            ..FileLimits::default()
        },
    );
    let mut req = intent(3);
    req.expires_at_ms = Some(10_000);
    let one = stage(&store, &owner, &req, b"abc");
    let version = finish(&store, &owner, &one, b"abc").unwrap();
    let two = stage(&store, &owner, &intent(3), b"ab");
    assert_eq!(
        store.usage(&owner, 9).unwrap(),
        FileUsage {
            logical_bytes: 3,
            physical_bytes: 5,
            pending_bytes: 2,
            reclaimable_bytes: 0
        }
    );
    assert_eq!(store.usage(&owner, 10_000).unwrap().reclaimable_bytes, 3);
    assert_eq!(
        store.status(&owner, &one.upload_id, 10_000).unwrap(),
        UploadStatus::Expired
    );
    assert!(store.list(None, 4, 10_000).unwrap().is_empty());
    assert_eq!(
        store.read_range(&version.file, 0, 1, 10_000),
        Err(StorageError::NotFound)
    );
    assert_eq!(store.expire(10_000).unwrap(), 1);
    assert_eq!(store.expire(10_000).unwrap(), 0);
    assert_eq!(
        store.append(&owner, &two.upload_id, 1, 2, b"c", STAGING_TTL_MS),
        Err(StorageError::Expired)
    );
    store.begin(&owner, &intent(6), STAGING_TTL_MS).unwrap();
    assert_eq!(
        store.usage(&owner, STAGING_TTL_MS).unwrap().physical_bytes,
        0
    );
    assert_eq!(
        store.append(&owner, &two.upload_id, 1, 2, b"c", STAGING_TTL_MS + 1),
        Err(StorageError::Expired)
    );
    assert_eq!(store.expire(2 * STAGING_TTL_MS).unwrap(), 1);
    assert_eq!(
        store
            .status(&owner, &two.upload_id, 2 * STAGING_TTL_MS)
            .unwrap(),
        UploadStatus::Expired
    );
}

#[test]
fn owner_and_aggregate_quota_are_atomic_under_parallel_open() {
    let dir = tempfile::tempdir().unwrap();
    let owner = principal("a");
    let other = principal("b");
    let store = store(
        &dir,
        FileLimits {
            max_chunk_bytes: 3,
            max_file_bytes: 6,
            max_owner_bytes: 6,
            max_total_bytes: 8,
        },
    );
    assert_eq!(
        store.begin(&owner, &intent(7), 0),
        Err(StorageError::TooLarge)
    );
    let start = Arc::new(Barrier::new(8));
    let threads = (0..8)
        .map(|_| {
            let db = store.clone();
            let barrier = Arc::clone(&start);
            let a = owner.clone();
            std::thread::spawn(move || {
                barrier.wait();
                db.begin(&a, &intent(6), 0)
            })
        })
        .collect::<Vec<_>>();
    let results = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        results.iter().filter(|result| result.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert_eq!(
        results
            .iter()
            .filter(|result| **result == Err(StorageError::OwnerQuota))
            .count(),
        7
    );
    let upload = results.into_iter().find_map(Result::ok).unwrap();
    assert_eq!(
        store.begin(&other, &intent(3), 0),
        Err(StorageError::TotalQuota)
    );
    assert_eq!(
        store.append(&owner, &upload.upload_id, 1, 0, b"four", 1),
        Err(StorageError::TooLarge)
    );
    store.cancel(&owner, &upload.upload_id, 1, 1).unwrap();
    store.begin(&other, &intent(6), 1).unwrap();
}

#[test]
fn result_provenance_is_private_immutable_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let owner = principal("a");
    let first = store(&dir, FileLimits::default());
    let source = finish(
        &first,
        &owner,
        &stage(&first, &owner, &intent(1), b"a"),
        b"a",
    )
    .unwrap();
    let mut req = intent(2);
    req.sources.push(source.file);
    req.result = Some(ResultProvenance {
        request_sha256: digest(b"request"),
        work_order_id: Some("order-1".into()),
    });
    let upload = stage(&first, &owner, &req, b"ok");
    let hash = digest(b"ok");
    // Lose the byte proof before taking final work custody, then recover
    // using the exact original request after reopening the database.
    drop(
        first
            .verify_result_bytes(&owner, &upload, 2, &hash, 3)
            .unwrap(),
    );
    drop(first);
    let first = store(&dir, FileLimits::default());
    assert_eq!(
        first.status(&owner, &upload.upload_id, 4).unwrap(),
        UploadStatus::Verifying
    );
    let mut altered = req.clone();
    altered.result.as_mut().unwrap().request_sha256 = digest(b"changed request");
    assert_eq!(
        first.begin(&owner, &altered, 4),
        Err(StorageError::Conflict)
    );
    let verified = first
        .verify_result_bytes(&owner, &upload, 2, &hash, 4)
        .unwrap();
    assert_eq!(
        first.publish_result(&principal("b"), verified, 5),
        Err(StorageError::NotFound)
    );
    let verified = first
        .verify_result_bytes(&owner, &upload, 2, &hash, 5)
        .unwrap();
    let result = first.publish_result(&owner, verified, 6).unwrap();
    let replay = first
        .verify_result_bytes(&owner, &upload, 2, &hash, 7)
        .unwrap();
    assert_eq!(first.publish_result(&owner, replay, 7).unwrap(), result);
    assert_eq!(result.sources, req.sources);
    assert_eq!(
        first.result_order_id(&result.file, 3).unwrap().as_deref(),
        Some("order-1")
    );
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains("request_sha256")
    );
    let second = store(&dir, FileLimits::default());
    let (saved, status) = second
        .by_operation(&owner, &req.operation_id, 3)
        .unwrap()
        .unwrap();
    assert_eq!(saved, req);
    assert_eq!(status, UploadStatus::Committed { version: result });
    assert!(
        second
            .by_operation(&principal("b"), &req.operation_id, 3)
            .unwrap()
            .is_none()
    );
    req.result = None;
    assert_eq!(second.begin(&owner, &req, 4), Err(StorageError::Conflict));
}

fn exercise_stream(size: u64, media_type: &str) {
    let dir = tempfile::tempdir().unwrap();
    let owner = principal("a");
    let store = store(&dir, FileLimits::default());
    let mut req = intent(size);
    req.media_type = media_type.into();
    let block = if media_type == "text/csv" {
        req.filename = "statement.csv".into();
        b"a,1\n".repeat(65536)
    } else {
        (0..=255_u8).collect::<Vec<_>>().repeat(1024)
    };
    let mut upload = store.begin(&owner, &req, 0).unwrap();
    let mut digest = Sha256::new();
    while upload.offset < size {
        let count = usize::try_from((size - upload.offset).min(MAX_CHUNK)).unwrap();
        digest.update(&block[..count]);
        upload = store
            .append(
                &owner,
                &upload.upload_id,
                1,
                upload.offset,
                &block[..count],
                1,
            )
            .unwrap();
    }
    let expected = format!("{:x}", digest.finalize());
    let version = store
        .finalize(&owner, &upload.upload_id, 1, size, &expected, 2)
        .unwrap();
    let file = &version.file;
    let edge = 65536;
    for offset in [0, size - edge, MAX_CHUNK - 1] {
        let bytes = store.read_range(file, offset, edge, 3).unwrap();
        for (n, actual) in bytes.iter().enumerate() {
            assert_eq!(
                *actual,
                block[(usize::try_from(offset).unwrap() + n) % block.len()]
            );
        }
    }
    assert_eq!(store.read_bytes(), 3 * edge);
    let mut read_hash = Sha256::new();
    let mut offset = 0;
    while offset < size {
        let chunk = store
            .read_range(file, offset, MAX_CHUNK.min(size - offset), 4)
            .unwrap();
        read_hash.update(&chunk);
        offset += chunk.len() as u64;
    }
    assert_eq!(format!("{:x}", read_hash.finalize()), expected);
}

#[test]
fn opaque_round_trip_copies_only_requested_range() {
    exercise_stream(4 * MAX_CHUNK + 3, "application/octet-stream");
}

#[test]
#[ignore = "100 MiB streaming acceptance, run explicitly on a disk-backed lane"]
fn csv_100_mib_round_trip_copies_only_requested_range() {
    exercise_stream(100 * 1024 * 1024, "text/csv");
}

#[test]
fn unknown_phase_cannot_mint_quota() {
    let dir = tempfile::tempdir().unwrap();
    let owner = principal("a");
    let db = store(
        &dir,
        FileLimits {
            max_total_bytes: 2,
            ..FileLimits::default()
        },
    );
    let request = stage(&db, &owner, &intent(2), b"aa");
    db.write(|tx| {
        tx.execute("UPDATE file_uploads SET snapshot=json_set(snapshot,'$.phase','future') WHERE upload_id=?1",[request.upload_id])?;
        Ok(())
    }).unwrap();
    assert_eq!(
        db.begin(&principal("b"), &intent(2), 2),
        Err(StorageError::Unavailable)
    );
}

#[test]
fn bounded_children_pin_source_and_successor_must_keep_all_parents() {
    let dir = tempfile::tempdir().unwrap();
    let db = store(&dir, FileLimits::default());
    let owner = principal("a");
    let a = finish(&db, &owner, &stage(&db, &owner, &intent(1), b"a"), b"a")
        .unwrap()
        .file;
    let b = finish(&db, &owner, &stage(&db, &owner, &intent(1), b"b"), b"b")
        .unwrap()
        .file;
    let mut req = intent(1);
    req.sources = vec![a.clone(), b.clone()];
    let one = finish(&db, &owner, &stage(&db, &owner, &req, b"1"), b"1").unwrap();
    let mut revised = UploadIntent {
        expected_head: Some(one.file.clone()),
        ..intent(1)
    };
    revised.sources = vec![a.clone()];
    assert_eq!(db.begin(&owner, &revised, 3), Err(StorageError::Conflict));
    revised.sources.push(b.clone());
    let two = finish(&db, &owner, &stage(&db, &owner, &revised, b"2"), b"2").unwrap();
    assert_eq!(db.children(&a, None, 1, 4).unwrap(), vec![one.clone()]);
    assert_eq!(
        db.children(&a, Some(&one.file), 1, 4).unwrap(),
        vec![two.clone()]
    );
    assert_eq!(
        db.children(&b, None, 10, 4).unwrap(),
        vec![one.clone(), two.clone()]
    );
    assert!(db.children(&two.file, None, 10, 4).unwrap().is_empty());
    db.delete(&one.file, 5).unwrap();
    assert_eq!(db.children(&b, None, 10, 6).unwrap(), vec![two]);
}

#[test]
fn a_stale_publication_in_a_damaged_verification_cannot_supply_a_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let db = store(&dir, FileLimits::default());
    let owner = principal("a");
    let transfer = stage(&db, &owner, &intent(1), b"x");
    let version = finish(&db, &owner, &transfer, b"x").unwrap();
    db.write(|tx| {
        tx.execute("UPDATE file_uploads SET snapshot=json_set(snapshot,'$.phase','verifying','$.deadline_ms',100) WHERE upload_id=?1",[&transfer.upload_id])?;
        Ok(())
    }).unwrap();
    assert_eq!(db.stat(&version.file, 3), Err(StorageError::Unavailable));
    assert_eq!(
        finish(&db, &owner, &transfer, b"x"),
        Err(StorageError::Unavailable)
    );
}

#[test]
fn competing_finalizers_publish_one_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let db = store(&dir, FileLimits::default());
    let owner = principal("a");
    let transfer = stage(&db, &owner, &intent(1), b"1");
    let barrier = Barrier::new(4);
    std::thread::scope(|scope| {
        let threads = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    finish(&db, &owner, &transfer, b"1")
                })
            })
            .collect::<Vec<_>>();
        let results = threads
            .into_iter()
            .map(|thread| thread.join().unwrap().unwrap())
            .collect::<Vec<_>>();
        assert!(results.iter().all(|r| r == &results[0]));
        assert_eq!(db.list(None, 10, 4).unwrap(), vec![results[0].clone()]);
    });
    assert_eq!(db.usage(&owner, 5).unwrap().logical_bytes, 1);
}

#[test]
fn deleting_an_ancestor_while_verifying_blocks_publication() {
    let dir = tempfile::tempdir().unwrap();
    let db = store(&dir, FileLimits::default());
    let owner = principal("a");
    let a = finish(&db, &owner, &stage(&db, &owner, &intent(1), b"a"), b"a")
        .unwrap()
        .file;
    let req = UploadIntent {
        sources: vec![a.clone()],
        ..intent(1)
    };
    let b = finish(&db, &owner, &stage(&db, &owner, &req, b"b"), b"b")
        .unwrap()
        .file;
    let req = UploadIntent {
        sources: vec![b],
        ..intent(1)
    };
    let c = stage(&db, &owner, &req, b"c");
    let proof = digest(b"c");
    let command = Finalization {
        attempt: 1,
        size_bytes: 1,
        sha256: &proof,
    };
    db.freeze(&owner, &c.upload_id, command, 3).unwrap();
    db.delete(&a, 4).unwrap();
    assert_eq!(
        db.finalize(&owner, &c.upload_id, 1, 1, &proof, 5),
        Err(StorageError::NotFound)
    );
    assert_eq!(
        db.status(&owner, &c.upload_id, 6).unwrap(),
        UploadStatus::Cancelled
    );
}

#[test]
fn validate_operations_and_wire_bounds_before_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let db = store(&dir, FileLimits::default());
    let owner = principal("a");
    let invalid_owner = PrincipalRef::new(PrincipalKind::Human, "a").unwrap();
    assert_eq!(
        db.begin(&invalid_owner, &intent(1), 0),
        Err(StorageError::InvalidRequest)
    );
    for key in [
        "not-an-id",
        "12345678-1234-4234-1234-123456789abc",
        "12345678-1234-4234-8234-123456789ABC",
    ] {
        let request = UploadIntent {
            operation_id: key.into(),
            ..intent(1)
        };
        assert_eq!(
            db.begin(&owner, &request, 0),
            Err(StorageError::InvalidRequest)
        );
    }
    let file = FileRevision {
        realm: db.realm.clone(),
        artifact_id: ArtifactId::new("unknown").unwrap(),
        revision: NonZeroU64::MAX,
    };
    assert_eq!(db.stat(&file, 0), Err(StorageError::InvalidRequest));
    assert_eq!(
        db.list(Some(&file), 10, 0),
        Err(StorageError::InvalidRequest)
    );
    assert_eq!(
        db.children(&file, None, 10, 0),
        Err(StorageError::InvalidRequest)
    );
    assert_eq!(db.usage(&owner, 1).unwrap().physical_bytes, 0);
}

#[test]
fn a_derived_upload_freezes_its_digest_and_accepts_only_current_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let owner = principal("a");
    let db = store(&dir, FileLimits::default());
    let source = finish(&db, &owner, &stage(&db, &owner, &intent(1), b"s"), b"s").unwrap();
    let req = UploadIntent {
        sources: vec![source.file.clone()],
        origin: "derived".into(),
        ..intent(2)
    };
    let upload = stage(&db, &owner, &req, b"ok");
    let proof = db
        .verify_result_bytes(&owner, &upload, 2, &digest(b"ok"), 3)
        .unwrap();
    assert!(matches!(
        db.verify_result_bytes(&owner, &upload, 2, &digest(b"xx"), 4),
        Err(StorageError::Conflict)
    ));
    db.delete(&source.file, 4).unwrap();
    assert_eq!(
        db.publish_result(&owner, proof, 5),
        Err(StorageError::NotFound)
    );
    assert_eq!(db.usage(&owner, 5).unwrap().physical_bytes, 0);
    assert!(db.list(None, 1, 5).unwrap().is_empty());
}
