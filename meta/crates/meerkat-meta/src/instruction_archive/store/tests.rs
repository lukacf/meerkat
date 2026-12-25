#![allow(clippy::unwrap_used)]

use super::*;
use crate::identity_first::runtime::instruction_origin::InstructionMessageRef;
use meerkat_core::{
    InstructionActiveRef, InstructionContentDigest, InstructionKey, InstructionNamespace,
    InstructionRevision, PrincipalKind, SessionId, TrustDomainId, service::MobIncarnationId,
};
use meerkat_mob::{AgentRuntimeId, IdentityChangeRequester};

const WORDS: &str = "  Check the café receipts.\r\n";

fn person(domain: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::Human,
        "author",
        TrustDomainId::new(domain).unwrap(),
    )
    .unwrap()
}

fn observation() -> InstructionOriginLink {
    let source = InstructionMessageRef {
        speaker: person("console.example"),
        channel: "console.example/editor".to_owned(),
        message_id: "517f9df5-d1c9-42e8-8627-142a1845b2fc".to_owned(),
        message_revision: "1".to_owned(),
        authored_at: Utc::now(),
        content_sha256: InstructionContentDigest::for_body(WORDS),
        body_bytes: WORDS.len() as u64,
    };
    let edit = InstructionEdit {
        source,
        operation_id: "save-1".to_owned(),
        request_digest: Sha256Digest::of(b"update").as_str().to_owned(),
        requester: IdentityChangeRequester::Human {
            principal: "author".to_owned(),
        },
        previous_spec_revision: 1,
        previous_spec_digest: Sha256Digest::of(b"old"),
        mob_id: MobId::from("finance"),
        incarnation: MobIncarnationId::mint(),
        member: AgentRuntimeId::initial(AgentIdentity::from("assistant")),
        life: "first".to_owned(),
        session_id: SessionId::new(),
        spec_revision: 2,
        spec_digest: Sha256Digest::of(b"new"),
        target_generation: 1,
        applied: InstructionActiveRef {
            namespace: InstructionNamespace::new("example").unwrap(),
            key: InstructionKey::new("assistant").unwrap(),
            revision: InstructionRevision::new(1).unwrap(),
            content_sha256: InstructionContentDigest::for_body(WORDS),
            body_bytes: WORDS.len() as u64,
        },
    };
    InstructionOriginLink {
        edit,
        receipt_digest: Sha256Digest::of(b"receipt"),
    }
}

async fn acknowledge(store: &Store, link: &InstructionOriginLink) -> bool {
    let edit = &link.edit;
    store
        .committed(
            &edit.source.message_id,
            &edit.source.speaker,
            &edit.operation_id,
            link.receipt_digest.as_str(),
        )
        .await
}

#[tokio::test]
async fn refusal_releases_only_its_own_uncommitted_message() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private");
    let store = Store::open(path.clone(), 3600).await.unwrap();
    let mut link = observation();
    let first = link.edit.clone();
    let expires = first.source.authored_at.timestamp_millis() + 3_600_000;
    link.edit.source.message_id.push('2');
    assert!(store.reserve(&first, WORDS, expires).await);
    assert!(store.discard_uncommitted(&link.edit.source).await);
    assert!(!store.reserve(&link.edit, WORDS, expires).await);
    assert!(store.discard_uncommitted(&first.source).await);
    drop(store);
    let store = Store::open(path, 3600).await.unwrap();
    assert!(store.reserve(&link.edit, WORDS, expires).await);
    assert!(store.discard_uncommitted(&first.source).await);
    assert!(acknowledge(&store, &link).await);
    assert!(store.discard_uncommitted(&link.edit.source).await);
    assert!(store.complete(&link).await);
}

#[tokio::test]
async fn only_a_matching_fresh_commit_can_complete_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private");
    let store = Store::open(path.clone(), 3600).await.unwrap();
    let link = observation();
    let edit = &link.edit;
    let author = &edit.source.speaker;
    let id = &edit.source.message_id;
    let expires = edit.source.authored_at.timestamp_millis() + 3_600_000;
    let other = person("other.example");
    let (first, second) = tokio::join!(
        store.reserve(edit, WORDS, expires),
        store.reserve(edit, WORDS, expires)
    );
    assert_ne!(first, second);
    let mut collision = edit.clone();
    collision.source.message_id.push('2');
    assert!(!store.reserve(&collision, WORDS, expires).await);
    collision = edit.clone();
    collision.operation_id.push('2');
    assert!(!store.reserve(&collision, WORDS, expires).await);
    assert!(store.pending(id, author).await.is_none());
    assert!(!store.complete(&link).await);
    assert!(
        !store
            .committed(id, &other, &edit.operation_id, link.receipt_digest.as_str())
            .await
    );
    assert!(
        !store
            .committed(id, author, "another", link.receipt_digest.as_str())
            .await
    );
    assert!(acknowledge(&store, &link).await);
    assert!(!acknowledge(&store, &link).await);
    drop(store);
    let store = Store::open(path, 3600).await.unwrap();
    assert!(store.load(id, author).await.is_none());
    assert!(store.pending(id, &other).await.is_none());
    let (saved, words, digest, expiry) = store.pending(id, author).await.unwrap();
    assert!(
        saved == *edit
            && words == WORDS
            && digest == link.receipt_digest.as_str()
            && expiry == expires
    );
    let mut mismatch = link.clone();
    mismatch.edit.previous_spec_revision += 1;
    assert!(!store.complete(&mismatch).await);
    mismatch = link.clone();
    mismatch.receipt_digest = Sha256Digest::of(b"unrelated");
    assert!(!store.complete(&mismatch).await);
    assert!(store.complete(&link).await);
    assert!(!store.complete(&link).await);
    assert!(store.pending(id, author).await.is_none());
    assert!(store.load(id, &other).await.is_none());
    let (saved, completed, words, expiry) = store.load(id, author).await.unwrap();
    assert!(saved == *edit && completed == link && words == WORDS && expiry == expires);
}

#[tokio::test]
async fn withdrawal_erases_content_blocks_late_completion_and_preserves_uniqueness() {
    for completed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private");
        let store = Store::open(path.clone(), 3600).await.unwrap();
        let link = observation();
        let edit = &link.edit;
        let id = &edit.source.message_id;
        let author = &edit.source.speaker;
        let mob = &edit.mob_id;
        let member = &edit.member.identity;
        let expires = edit.source.authored_at.timestamp_millis() + 3_600_000;
        assert!(store.reserve(edit, WORDS, expires).await);
        assert!(acknowledge(&store, &link).await);
        if completed {
            assert!(store.complete(&link).await);
        }
        assert!(
            !store
                .withdraw(id, &person("other.example"), mob, member)
                .await
        );
        assert!(
            !store
                .withdraw(id, author, &MobId::from("other"), member)
                .await
        );
        assert!(
            !store
                .withdraw(id, author, mob, &AgentIdentity::from("other"))
                .await
        );
        assert!(store.withdraw(id, author, mob, member).await);
        let reopened = Store::open(path, 3600).await.unwrap();
        assert!(!reopened.complete(&link).await);
        assert!(reopened.pending(id, author).await.is_none());
        assert!(reopened.load(id, author).await.is_none());
        assert!(!reopened.reserve(edit, WORDS, expires).await);
        assert_eq!(
            reopened
                .transaction(false, |tx, _| {
                    tx.query_row(
                        "SELECT count(*) FROM instruction_originals
                          WHERE words IS NULL AND receipt IS NULL
                          AND reservation IS NULL AND completion IS NULL",
                        [],
                        |row| row.get::<_, i64>(0),
                    )
                    .ok()
                })
                .await,
            Some(1)
        );
    }
}

#[tokio::test]
async fn shorter_retention_clamps_existing_deadlines_without_reviving_old_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private");
    let mut link = observation();
    link.edit.source.authored_at -= chrono::Duration::minutes(5);
    let edit = &link.edit;
    let author = &edit.source.speaker;
    let id = &edit.source.message_id;
    let start = edit.source.authored_at.timestamp_millis();
    let store = Store::open(path.clone(), 3600).await.unwrap();
    assert!(!store.reserve(edit, WORDS, start + 3_600_001).await);
    assert!(!store.reserve(edit, WORDS, start + 1).await);
    assert!(!store.reserve(edit, WORDS.trim(), start + 3_600_000).await);
    assert!(store.reserve(edit, WORDS, start + 3_600_000).await);
    assert!(acknowledge(&store, &link).await);
    assert!(store.complete(&link).await);
    Store::open(path.clone(), 1800).await.unwrap();
    let longer = Store::open(path.clone(), 7200).await.unwrap();
    assert_eq!(longer.load(id, author).await.unwrap().3, start + 1_800_000);
    Store::open(path.clone(), 60).await.unwrap();
    assert!(store.load(id, author).await.is_none());
    let reopened = Store::open(path, 7200).await.unwrap();
    assert!(reopened.load(id, author).await.is_none());
    assert_eq!(
        reopened
            .transaction(false, |tx, _| {
                tx.query_row("SELECT count(*) FROM instruction_originals", [], |row| {
                    row.get::<_, i64>(0)
                })
                .ok()
            })
            .await,
        Some(0)
    );
}

#[tokio::test]
async fn capacity_is_bounded_and_an_expired_row_cannot_be_seen_before_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("private"), 3600).await.unwrap();
    let link = observation();
    let edit = &link.edit;
    let expires = edit.source.authored_at.timestamp_millis() + 3_600_000;
    store
        .transaction(false, |tx, now| {
            tx.execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < ?1)
             INSERT INTO instruction_originals (message, operation, authored_ms, expires_ms)
             SELECT CAST(i AS BLOB), CAST(i AS BLOB), ?2, ?3 FROM n",
                params![MAX_ROWS, now, now + 3_600_000],
            )
            .ok()
        })
        .await
        .unwrap();
    assert!(!store.reserve(edit, WORDS, expires).await);
    store
        .transaction(false, |tx, _| {
            tx.execute("UPDATE instruction_originals SET expires_ms = 1", [])
                .ok()
        })
        .await
        .unwrap();
    assert!(store.reserve(edit, WORDS, expires).await);
    assert!(acknowledge(&store, &link).await);
    assert!(store.complete(&link).await);
    store
        .transaction(false, |tx, _| {
            tx.execute("UPDATE instruction_originals SET expires_ms = 1", [])
                .ok()
        })
        .await
        .unwrap();
    assert!(
        store
            .load(&edit.source.message_id, &edit.source.speaker)
            .await
            .is_none()
    );
    assert!(store.purge().await);
}

#[tokio::test]
async fn a_future_schema_and_a_maintenance_fence_deny_access() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private");
    let store = Store::open(path.clone(), 3600).await.unwrap();
    let fence = meerkat_sqlite::ExclusiveFence::try_acquire(&store.path)
        .unwrap()
        .unwrap();
    assert!(!store.purge().await);
    drop(fence);
    assert!(store.purge().await);
    store
        .transaction(false, |tx, _| {
            tx.execute("UPDATE meerkat_schema SET version = 2", []).ok()
        })
        .await
        .unwrap();
    assert!(!store.purge().await);
    assert!(Store::open(path, 3600).await.is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn a_public_directory_and_a_replaced_database_are_refused() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Store::open(path.clone(), 3600).await.is_none());
    assert!(!path.join(DATABASE).exists());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::open(path.clone(), 3600).await.unwrap();
    std::fs::set_permissions(&store.path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!store.purge().await);
    std::fs::set_permissions(&store.path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(store.purge().await);
    let moved = dir.path().join("moved");
    std::fs::rename(&store.path, &moved).unwrap();
    symlink(moved, &store.path).unwrap();
    assert!(!store.purge().await);
    assert!(Store::open(path, 3600).await.is_none());
}
