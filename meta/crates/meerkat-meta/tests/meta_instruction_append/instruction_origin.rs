//! The archive is a test host. Meta writes, persists and reads both the
//! saved edit and the applied instruction using the gateway's own stores.

use std::path::PathBuf;

use async_trait::async_trait;
use meerkat_core::{
    InstructionContentDigest, InstructionKey, InstructionRevision, PrincipalKind, PrincipalRef,
    TrustDomainId,
};
use meerkat_meta::identity_creation::Sha256Digest;
use meerkat_meta::identity_first::runtime::instruction_origin::{
    InstructionDisclosure, InstructionEdit, InstructionMessageRef, InstructionOriginArchive,
    InstructionOriginLink, InstructionOriginWriter, InstructionOriginal, begin_instruction_edit,
    verified_instruction_origin,
};
use meerkat_mob::{IdentityChangeOutcome, StoreOwnedIdentityUpdate};
use tokio::io::AsyncWriteExt;

use super::{
    CREATED, Rig, allow, body_of, boot, configured_spec, created_spec, fresh_mob_id, host,
    operation,
};

const WORDS: &str = "  Retain café receipts.\n\nSend the draft for review.  ";

fn person(domain: &str, subject: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::Human,
        subject,
        TrustDomainId::new(domain).unwrap(),
    )
    .unwrap()
}

// The retained grant and original are independent of the link under test.
// Returning the wrong grant exercises the verifier's own comparison.
struct Archive {
    reader: PrincipalRef,
    reservation: InstructionEdit,
    grant: InstructionOriginLink,
    original: Option<InstructionOriginal>,
    allowed: bool,
}

impl InstructionOriginArchive for Archive {
    fn disclose(
        &self,
        _reader: &PrincipalRef,
        _link: &InstructionOriginLink,
    ) -> Option<InstructionDisclosure<'_>> {
        self.allowed.then_some(InstructionDisclosure {
            reader: &self.reader,
            reservation: &self.reservation,
            link: &self.grant,
            original: self.original.as_ref()?,
        })
    }
}

impl Archive {
    async fn reopen(rig: &Rig) -> Self {
        let directory = rig.state.join("private-archive");
        let reservation = tokio::fs::read(directory.join("pending")).await.unwrap();
        let link = tokio::fs::read(directory.join("completed")).await.unwrap();
        let message = tokio::fs::read(directory.join("message")).await.unwrap();
        let (source, words) = serde_json::from_slice(&message).unwrap();
        Self {
            reader: person("readers.example", "reviewer"),
            reservation: serde_json::from_slice(&reservation).unwrap(),
            grant: serde_json::from_slice(&link).unwrap(),
            original: Some(InstructionOriginal { source, words }),
            allowed: true,
        }
    }

    async fn read(&self, rig: &Rig) -> Option<&InstructionOriginal> {
        verified_instruction_origin(rig.runtime.mob_runtime(), &self.reader, &self.grant, self)
            .await
    }
}

struct Writer {
    original: InstructionOriginal,
    allowed: bool,
    directory: PathBuf,
}

impl Writer {
    async fn persist(&self, name: &str, record: &impl serde::Serialize) -> bool {
        let Ok(mut file) = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.directory.join(name))
            .await
        else {
            return false;
        };
        file.write_all(&serde_json::to_vec(record).unwrap())
            .await
            .unwrap();
        file.sync_all().await.unwrap();
        true
    }
}

#[async_trait]
impl InstructionOriginWriter for Writer {
    fn original_for_edit(&self, _: &InstructionEdit) -> Option<&InstructionOriginal> {
        self.allowed.then_some(&self.original)
    }

    async fn reserve(&self, edit: &InstructionEdit) -> bool {
        self.allowed && self.persist("pending", edit).await
    }

    async fn complete(&self, link: &InstructionOriginLink) -> bool {
        let Ok(bytes) = tokio::fs::read(self.directory.join("pending")).await else {
            return false;
        };
        self.allowed
            && serde_json::from_slice::<InstructionEdit>(&bytes).unwrap() == link.edit
            && self.persist("completed", link).await
    }
}

fn update(name: &str, previous: &[&str], sections: &[&str]) -> StoreOwnedIdentityUpdate {
    StoreOwnedIdentityUpdate::new(
        operation(name),
        host(),
        created_spec(sections),
        created_spec(previous).spec_digest().unwrap(),
    )
}

async fn save(rig: &mut Rig) -> Archive {
    let source = InstructionMessageRef {
        speaker: person("writers.example", "author"),
        channel: "writers.example/desk".into(),
        message_id: "msg-17".into(),
        message_revision: "rev-B".into(),
        authored_at: "2026-05-02T08:11:21.137Z".parse().unwrap(),
        content_sha256: InstructionContentDigest::for_body(WORDS),
        body_bytes: WORDS.len() as u64,
    };
    let mut writer = Writer {
        original: InstructionOriginal {
            source: source.clone(),
            words: WORDS.into(),
        },
        allowed: false,
        directory: rig.state.join("private-archive"),
    };
    tokio::fs::create_dir(&writer.directory).await.unwrap();
    assert!(writer.persist("message", &(&source, WORDS)).await);
    rig.create(&["First text"]).await;
    rig.turn(CREATED, "INITIAL").await;
    let change = update("save-standing-edit", &["First text"], &[WORDS]);
    let runtime = rig.runtime.mob_runtime();
    assert!(
        begin_instruction_edit(runtime, &change, &source, &writer)
            .await
            .is_none(),
        "denied at edit"
    );
    writer.allowed = true;
    let stale = update("stale", &["another"], &[WORDS]);
    assert!(
        begin_instruction_edit(runtime, &stale, &source, &writer)
            .await
            .is_none()
    );
    let mut other = source.clone();
    other.message_revision.push('2');
    assert!(
        begin_instruction_edit(runtime, &change, &other, &writer)
            .await
            .is_none()
    );
    let translated = update("paraphrase", &["First text"], &["Save every invoice."]);
    assert!(
        begin_instruction_edit(runtime, &translated, &source, &writer)
            .await
            .is_none()
    );
    let pending = begin_instruction_edit(runtime, &change, &source, &writer)
        .await
        .expect("reserved");
    let mob = rig.mob();
    let outcome = mob
        .update_store_owned_identity(change.clone(), allow())
        .await
        .unwrap()
        .change;
    assert!(matches!(outcome, IdentityChangeOutcome::Committed { .. }));
    assert!(
        begin_instruction_edit(runtime, &change, &source, &writer)
            .await
            .is_none(),
        "retrospective capture"
    );
    let replay = mob
        .update_store_owned_identity(change, allow())
        .await
        .unwrap()
        .change;
    assert!(matches!(replay, IdentityChangeOutcome::Replayed { .. }));
    rig.after_update(&["First text"], &[WORDS]).await;
    rig.recorded(CREATED).await;
    assert!(
        pending.complete(runtime, &outcome, &writer).await.is_none(),
        "pending application"
    );
    rig.turn(CREATED, "APPLY").await;
    let runtime = rig.runtime.mob_runtime();
    assert!(
        pending.complete(runtime, &replay, &writer).await.is_none(),
        "replay"
    );
    writer.allowed = false;
    assert!(
        pending.complete(runtime, &outcome, &writer).await.is_none(),
        "authorization withdrawn"
    );
    writer.allowed = true;
    let elsewhere = tempfile::tempdir().unwrap();
    let directory = std::mem::replace(&mut writer.directory, elsewhere.path().to_owned());
    assert!(
        pending.complete(runtime, &outcome, &writer).await.is_none(),
        "no reservation"
    );
    writer.directory = directory;
    let completed = pending
        .complete(runtime, &outcome, &writer)
        .await
        .expect("applied and authorized");
    assert!(
        pending.complete(runtime, &outcome, &writer).await.is_none(),
        "completed twice"
    );
    let archive = Archive::reopen(rig).await;
    assert!(completed == archive.grant);
    archive
}

#[tokio::test(flavor = "multi_thread")]
async fn origin_follows_the_applied_edit_across_reopen_and_rechecks_disclosure() {
    let state = tempfile::tempdir().unwrap();
    let id = fresh_mob_id();
    let mut rig = boot(state.path(), &id, vec![configured_spec(&[])]).await;
    let archive = save(&mut rig).await;
    let original = archive.read(&rig).await.expect("the applied source");
    assert_eq!(original.words.as_bytes(), WORDS.as_bytes());
    assert_ne!(original.words, body_of(&[WORDS]));
    assert_ne!(
        original.source.content_sha256,
        archive.grant.edit.applied.content_sha256
    );
    assert!(
        !serde_json::to_string(&rig.request_messages("APPLY"))
            .unwrap()
            .contains("writers.example")
    );
    drop(archive);
    rig.shutdown_for_reopen().await;

    let rig = boot(state.path(), &id, vec![configured_spec(&[])]).await;
    let mut archive = Archive::reopen(&rig).await;
    assert_eq!(
        archive.read(&rig).await.expect("reopened source").words,
        WORDS
    );
    let other = person("other.example", "reviewer");
    assert!(
        verified_instruction_origin(rig.runtime.mob_runtime(), &other, &archive.grant, &archive)
            .await
            .is_none(),
        "same subject in a different domain"
    );
    let requested = archive.grant.clone();
    archive.grant.edit.spec_revision += 1;
    assert!(
        verified_instruction_origin(
            rig.runtime.mob_runtime(),
            &archive.reader,
            &requested,
            &archive
        )
        .await
        .is_none(),
        "grant names another edit"
    );
    archive.grant = requested;
    archive.allowed = false;
    assert!(archive.read(&rig).await.is_none(), "access revoked");
    archive.allowed = true;
    archive.original = None;
    assert!(archive.read(&rig).await.is_none(), "lost original");
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn origin_requires_the_bound_message_seat_and_slot() {
    let state = tempfile::tempdir().unwrap();
    let mut rig = boot(state.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    let mut archive = save(&mut rig).await;
    assert!(archive.read(&rig).await.is_some());

    let saved = archive.grant.clone();
    // Only the independent reservation retains the digest of the prior row.
    archive.grant.edit.previous_spec_digest = Sha256Digest::of(b"other prior row");
    assert!(archive.read(&rig).await.is_none(), "different prior spec");
    archive.grant = saved.clone();

    // The archive agrees with the requested link throughout these cases.
    // Each mismatch must be detected by the native records or original.
    let changes: &[fn(&mut InstructionEdit)] = &[
        |l| l.operation_id.push('2'),
        |l| l.request_digest.push('2'),
        |l| l.previous_spec_revision += 1,
        |l| l.incarnation = meerkat_core::service::MobIncarnationId::mint(),
        |l| l.source.message_revision.push('2'),
        |l| l.source.message_id.push('2'),
        |l| l.source.channel.push('2'),
        |l| l.source.authored_at += chrono::Duration::seconds(1),
        |l| l.source.speaker = person("other.example", "author"),
        |l| l.source.body_bytes += 1,
        |l| l.spec_revision += 1,
        |l| l.spec_digest = Sha256Digest::of(b"another spec"),
        |l| l.life.push('2'),
        |l| l.member.generation = l.member.generation.next().unwrap(),
        |l| l.member.identity = Rig::member("another"),
        |l| l.session_id = meerkat_core::SessionId::new(),
        |l| l.target_generation += 1,
        |l| l.applied.key = InstructionKey::new("another").unwrap(),
        |l| l.applied.revision = InstructionRevision::new(l.applied.revision.get() + 1).unwrap(),
        |l| l.applied.body_bytes += 1,
        |l| l.applied.content_sha256 = l.source.content_sha256.clone(),
    ];
    for (index, change) in changes.iter().enumerate() {
        change(&mut archive.grant.edit);
        archive.reservation = archive.grant.edit.clone();
        assert!(archive.read(&rig).await.is_none(), "substitution {index}");
        archive.grant = saved.clone();
    }
    // Even matching archive records cannot turn a service into a human.
    archive.grant.edit.source.speaker.kind = PrincipalKind::ServiceAccount;
    archive.reservation = archive.grant.edit.clone();
    archive.original.as_mut().unwrap().source = archive.grant.edit.source.clone();
    assert!(archive.read(&rig).await.is_none(), "service speaker");
    archive.original.as_mut().unwrap().source = saved.edit.source.clone();
    archive.reservation = saved.edit.clone();
    archive.grant = saved.clone();
    archive.grant.receipt_digest = Sha256Digest::of(b"wrong receipt");
    assert!(archive.read(&rig).await.is_none());
    archive.grant = saved;
    archive.original.as_mut().unwrap().words.push(' ');
    assert!(archive.read(&rig).await.is_none());
    archive.original.as_mut().unwrap().words.pop();
    archive.reader = PrincipalRef::new(PrincipalKind::Human, "reviewer").unwrap();
    assert!(archive.read(&rig).await.is_none());
    archive.reader = person("readers.example", "reviewer");
    assert!(archive.read(&rig).await.is_some());
    rig.reset(CREATED).await;
    assert!(archive.read(&rig).await.is_none(), "replacement life");
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn origin_rejects_two_sections_even_when_the_applied_bytes_match() {
    let state = tempfile::tempdir().unwrap();
    let mut rig = boot(state.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    let archive = save(&mut rig).await;
    assert!(archive.read(&rig).await.is_some());
    let split = ["  Retain café receipts.", "Send the draft for review.  "];
    assert_eq!(body_of(&[WORDS]), body_of(&split));
    let dir = tempfile::tempdir().unwrap();
    let writer = Writer {
        original: archive.original.unwrap(),
        directory: dir.path().to_owned(),
        allowed: true,
    };
    let requested = update("split", &[WORDS], &split);
    let source = &writer.original.source;
    assert!(
        begin_instruction_edit(rig.runtime.mob_runtime(), &requested, source, &writer)
            .await
            .is_none(),
        "two sections"
    );
    rig.update("split", &[WORDS], &split).await;
    rig.after_update(&[WORDS], &split).await;
    // A later attempt to join the two sections would reuse the same
    // rendered entry. It cannot receive a fresh attribution.
    let join = update("join", &split, &[WORDS]);
    assert!(
        begin_instruction_edit(rig.runtime.mob_runtime(), &join, source, &writer)
            .await
            .is_none(),
        "unchanged render"
    );
    let archive = Archive {
        original: Some(writer.original),
        ..archive
    };
    assert!(archive.read(&rig).await.is_none(), "old edit");
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn origin_for_a_second_edit_needs_its_own_receipt_and_reader_grant() {
    let state = tempfile::tempdir().unwrap();
    let mut rig = boot(state.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    let first = save(&mut rig).await;
    let words = "Keep the original draft.";
    let source = InstructionMessageRef {
        message_revision: "rev-C".into(),
        authored_at: "2026-05-02T08:17:02Z".parse().unwrap(),
        content_sha256: InstructionContentDigest::for_body(words),
        body_bytes: words.len() as u64,
        ..first.grant.edit.source.clone()
    };
    let dir = tempfile::tempdir().unwrap();
    let writer = Writer {
        original: InstructionOriginal {
            source: source.clone(),
            words: words.into(),
        },
        directory: dir.path().to_owned(),
        allowed: true,
    };
    let change = update("second-edit", &[WORDS], &[words]);
    let pending = begin_instruction_edit(rig.runtime.mob_runtime(), &change, &source, &writer)
        .await
        .expect("second reservation");
    let outcome = rig
        .mob()
        .update_store_owned_identity(change, allow())
        .await
        .unwrap()
        .change;
    rig.after_update(&[WORDS], &[words]).await;
    rig.recorded(CREATED).await;
    assert!(
        first.read(&rig).await.is_none(),
        "old source during delivery"
    );
    rig.turn(CREATED, "SECOND-APPLICATION").await;
    let runtime = rig.runtime.mob_runtime();
    let link = pending
        .complete(runtime, &outcome, &writer)
        .await
        .expect("second application");
    assert_eq!(
        link.edit.applied.revision.get(),
        first.grant.edit.applied.revision.get() + 1
    );
    assert!(
        verified_instruction_origin(runtime, &first.reader, &link, &first)
            .await
            .is_none()
    );
    let second = Archive {
        reader: first.reader,
        reservation: serde_json::from_slice(
            &tokio::fs::read(dir.path().join("pending")).await.unwrap(),
        )
        .unwrap(),
        grant: link,
        original: Some(writer.original),
        allowed: true,
    };
    assert_eq!(
        second.read(&rig).await.expect("authorized revision").words,
        words
    );
    rig.shutdown().await;
}
