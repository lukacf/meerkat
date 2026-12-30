//! Saves of a long session over a host that declares segmented session
//! documents ([`SessionDocumentLayout::Segmented`]): a save sends the host
//! what it changed, not the document; every restart reads the documents back
//! byte for byte; a document that does not hold together on the host is
//! refused, never put together; a host that declares nothing keeps the whole
//! form; and a release that knows only whole documents reads the store again
//! once the declaration is withdrawn and every session was saved.

use meerkat_core::Session;
use meerkat_core::host_store::{HostStore, SessionDocumentLayout};
use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;
use meerkat_core::lifecycle::{RunBoundaryReceipt, RunId};
use meerkat_core::types::{Message, UserMessage};

use super::super::segments::SegmentedDocuments;
use super::scope_recovery::the_writer_is_back;
use super::writer_generation::{fast_host, interrupt_a_write, refused};
use super::*;
use crate::store::memory::journal::TouchScope;
use crate::store::memory::journal_image::ScopeExport;
use crate::store::{
    InMemoryRuntimeStore, PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalPromotion,
    PreparedWholeBlobProvisionalTail, SerializedSessionSnapshot, WholeBlobProvisionalTailAuthority,
    WholeBlobStoreAuthority,
};

// The way back to a release that knows only whole documents.
mod way_back;

/// The most head and row bytes one save of a long session may send in these
/// rows: a few segments, the manifest and the call's small entries. The
/// shortest document here is eight times as long.
const SAVE_BOUND: u64 = 256 * 1024;

/// `bytes` of text no part of which repeats, from a generator seeded with
/// `seed`: a document made of it shares no segment by accident.
fn unique_text(seed: u64, bytes: usize) -> String {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut text = String::with_capacity(bytes + 16);
    while text.len() < bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        for nibble in 0..16 {
            text.push(char::from(b'a' + ((state >> (nibble * 4)) & 0x0F) as u8));
        }
    }
    text.truncate(bytes);
    text
}

/// A session of `messages` messages of `message_bytes` each.
fn long_session(messages: u64, message_bytes: usize) -> Session {
    let mut session = Session::new();
    for index in 0..messages {
        session.push(Message::User(UserMessage::text(unique_text(
            index + 1,
            message_bytes,
        ))));
    }
    session
}

/// The document a save of `session` writes.
fn document(session: &Session) -> Vec<u8> {
    Vec::clone(
        &session
            .to_persisted_artifact()
            .expect("the session encodes")
            .bytes_arc(),
    )
}

/// A host that declares segmented session documents.
fn segmented_host() -> Arc<TestHost> {
    let host = Arc::new(TestHost::new());
    host.declare_segmented_documents(true);
    host
}

/// Commit `session` as its runtime's base document.
async fn commit_base(store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId, session: &Session) {
    store
        .commit_session_snapshot(
            runtime_id,
            SerializedSessionSnapshot {
                session_snapshot: Arc::new(document(session)),
            },
        )
        .await
        .expect("the base commits");
}

/// The last round commit of a run: its tail, and the facts its boundary
/// binds.
struct LastRound {
    authority: WholeBlobProvisionalTailAuthority,
    conversation_digest: String,
    message_count: u64,
}

/// One run's saves: its round commits (a provisional tail each) and its
/// boundary, which promotes the last of them.
struct Run {
    base: WholeBlobStoreAuthority,
    run_id: RunId,
    rounds: u64,
    last: Option<LastRound>,
}

impl Run {
    /// A run on the committed document of `runtime_id`.
    async fn start(store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId) -> Self {
        let base = store
            .load_whole_blob_store_authority(runtime_id)
            .await
            .expect("the base reads")
            .expect("a committed base");
        Self {
            base,
            run_id: RunId::new(),
            rounds: 0,
            last: None,
        }
    }

    /// One round commit: `session` as it stands is the run's candidate.
    async fn round(
        &mut self,
        store: &SpiRuntimeStore,
        runtime_id: &LogicalRuntimeId,
        session: &Session,
    ) -> Result<(), RuntimeStoreError> {
        let prepared = PreparedWholeBlobProvisionalTail::prepare_from_session(
            self.base.clone(),
            self.run_id.clone(),
            self.rounds + 1,
            session,
        )
        .expect("the candidate prepares");
        let conversation_digest = prepared.conversation_digest().to_string();
        let message_count = prepared.message_count();
        let authority = store
            .write_prepared_whole_blob_provisional_tail(runtime_id, prepared)
            .await?;
        self.rounds += 1;
        self.last = Some(LastRound {
            authority,
            conversation_digest,
            message_count,
        });
        Ok(())
    }

    /// The run's boundary: its last round commit becomes the committed
    /// document.
    async fn promote(self, store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId) {
        let last = self.last.expect("the run committed a round");
        let session_id = last.authority.session_id().clone();
        let checkpoint = meerkat_core::RunCheckpointReceipt::issued(
            meerkat_core::RunCheckpointAuthority::WholeBlob(last.authority),
            last.conversation_digest.clone(),
            last.message_count,
        )
        .expect("the checkpoint receipt");
        let promotion = PreparedWholeBlobProvisionalPromotion::prepare(checkpoint, &self.run_id)
            .expect("the promotion prepares");
        let receipt = RunBoundaryReceipt {
            run_id: self.run_id,
            boundary: RunApplyBoundary::Immediate,
            contributing_input_ids: Vec::new(),
            conversation_digest: Some(last.conversation_digest),
            message_count: usize::try_from(last.message_count).expect("a message count"),
            sequence: 1,
            owner_contributions: Vec::new(),
        };
        store
            .commit_prepared_session_boundary(
                runtime_id,
                PreparedRuntimeSessionCommit::promote_whole_blob_success(
                    promotion,
                    receipt,
                    Vec::new(),
                    session_id,
                )
                .expect("the boundary prepares"),
            )
            .await
            .expect("the boundary commits");
    }
}

/// Append one short message to `session`: what a round adds.
fn append_round(session: &mut Session, round: u64) {
    session.push(Message::User(UserMessage::text(format!(
        "round {round}: {}",
        unique_text(10_000 + round, 1024)
    ))));
}

/// The committed document of `runtime_id`, as the store answers it.
async fn committed_document(store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId) -> Vec<u8> {
    store
        .load_committed_whole_blob_snapshot(runtime_id)
        .await
        .expect("the committed document reads")
        .expect("a committed document")
        .bytes()
        .to_vec()
}

/// The candidate document of `runtime_id`'s provisional tail, when it has
/// one.
async fn candidate_document(
    store: &SpiRuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Option<Vec<u8>> {
    store
        .load_whole_blob_provisional_tail(runtime_id)
        .await
        .expect("the tail reads")
        .map(|tail| tail.candidate_bytes().to_vec())
}

/// The bytes of a chunk scope on the host.
fn chunk_bytes(host: &TestHost, name: &str) -> Vec<u8> {
    let scopes = host.scopes_of(ScopeKind::Record);
    let chunk = scopes.get(name).expect("the chunk is on the host");
    chunk.rows.values().flatten().copied().collect()
}

/// The row entries `runtime`'s scope holds on the host, each with its
/// value's length: its visible rows folded in order, a spill read from its
/// chunk.
fn host_row_entries(host: &TestHost, runtime: &LogicalRuntimeId) -> BTreeMap<String, u64> {
    fn apply(op: RowOp, entries: &mut BTreeMap<String, u64>) {
        match op {
            RowOp::Delete(key) => {
                entries.remove(&key);
            }
            RowOp::Put(key, value) => {
                entries.insert(key, value.len() as u64);
            }
            RowOp::PutChunk(key, chunk) => {
                entries.insert(key, chunk.len);
            }
            RowOp::Reset => entries.clear(),
            RowOp::Spill(_) => unreachable!("a spill holds no spill"),
        }
    }
    let window = host_window(host, runtime);
    let mut entries = BTreeMap::new();
    for index in window.start..window.end {
        let row = host
            .row_at(ScopeKind::Session, &window.name, index)
            .expect("a visible row");
        for op in codec::decode_row(&row).expect("the row decodes") {
            match op {
                RowOp::Spill(chunk) => {
                    let packed = chunk_bytes(host, chunk.name.as_str());
                    for inner in codec::unpack_rows(&packed).expect("the spill unpacks") {
                        for op in codec::decode_row(&inner).expect("the spilled row decodes") {
                            apply(op, &mut entries);
                        }
                    }
                }
                op => apply(op, &mut entries),
            }
        }
    }
    entries
}

/// How a runtime's two documents stand on the host: which of the whole
/// entries and of the manifests it holds, and how many segments.
#[derive(Debug, PartialEq, Eq)]
struct StoredForm {
    whole_session: bool,
    whole_candidate: bool,
    session_manifest: bool,
    candidate_manifest: bool,
    segments: usize,
}

fn stored_form(host: &TestHost, runtime: &LogicalRuntimeId) -> StoredForm {
    let entries = host_row_entries(host, runtime);
    StoredForm {
        whole_session: entries.contains_key("ss"),
        whole_candidate: entries.contains_key("wptb"),
        session_manifest: entries.contains_key("ssm"),
        candidate_manifest: entries.contains_key("wptm"),
        segments: entries.keys().filter(|key| key.starts_with("sg/")).count(),
    }
}

/// Everything the host holds, scope by scope: version, head and rows.
type HostImage = BTreeMap<(&'static str, String), (u64, Vec<u8>, u64, u64, BTreeMap<u64, Vec<u8>>)>;

fn host_image(host: &TestHost) -> HostImage {
    let mut image = BTreeMap::new();
    for (tag, kind) in [
        ("session", ScopeKind::Session),
        ("record", ScopeKind::Record),
    ] {
        for (name, scope) in host.scopes_of(kind) {
            image.insert(
                (tag, name),
                (
                    scope.version.get(),
                    scope.head,
                    scope.start,
                    scope.end,
                    scope.rows,
                ),
            );
        }
    }
    image
}

/// What `save` sent to the host: its answer, the head and row bytes of the
/// batches it landed, and how many batches.
async fn sent_by<T>(host: &TestHost, save: impl std::future::Future<Output = T>) -> (T, u64, u64) {
    let bytes = host.committed_bytes();
    let commits = host.commit_count();
    let answer = save.await;
    (
        answer,
        host.committed_bytes() - bytes,
        host.commit_count() - commits,
    )
}

// The outcome's own row. A session of 2 MiB and one of 4 MiB, each through a
// run of three rounds that append about 1 KiB, the run's boundary, and the
// next run's first round. Over a host that declares segmented documents every
// one of those saves is ONE batch whose bytes stay under a bound that is the
// same for both sessions and an eighth of the shorter document. With whole
// documents each round sends the document again (in chunk batches before the
// batch that names them), so its bytes grow with the session.
#[tokio::test]
async fn a_save_of_a_long_session_sends_what_it_changed_not_the_document() {
    for messages in [32_u64, 64] {
        let host = segmented_host();
        let opened = open(&host).await;
        let mut session = long_session(messages, 64 * 1024);
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let length = document(&session).len() as u64;
        assert!(length > 8 * SAVE_BOUND, "the document is long: {length}");
        let ((), first, _) = sent_by(&host, commit_base(&opened.1, &runtime_id, &session)).await;
        assert!(
            first >= length,
            "the first save of a document sends all of it: {first} of {length} bytes"
        );

        let mut run = Run::start(&opened.1, &runtime_id).await;
        for round in 0..3 {
            append_round(&mut session, round);
            let (saved, bytes, batches) =
                sent_by(&host, run.round(&opened.1, &runtime_id, &session)).await;
            saved.expect("the round commits");
            assert!(
                bytes <= SAVE_BOUND,
                "round {round} of a {length} byte session sent {bytes} bytes for about 1 KiB \
                 appended"
            );
            assert_eq!(batches, 1, "round {round} is one batch");
        }
        let ((), bytes, batches) = sent_by(&host, run.promote(&opened.1, &runtime_id)).await;
        assert!(
            bytes <= SAVE_BOUND,
            "the boundary of a {length} byte session sent {bytes} bytes"
        );
        assert_eq!(batches, 1, "the boundary is one batch");

        let mut next = Run::start(&opened.1, &runtime_id).await;
        append_round(&mut session, 3);
        let (saved, bytes, batches) =
            sent_by(&host, next.round(&opened.1, &runtime_id, &session)).await;
        saved.expect("the next run's first round commits");
        assert!(
            bytes <= SAVE_BOUND,
            "the next run's first round of a {length} byte session sent {bytes} bytes"
        );
        assert_eq!(batches, 1, "the next run's first round is one batch");
        assert_eq!(
            candidate_document(&opened.1, &runtime_id).await,
            Some(document(&session))
        );
    }
}

// Committed history survives every restart. The base, a run's two round
// commits, a restart in the middle of the run, a third round by the new
// process, the boundary, and a second restart: after each restart the
// committed document and the run's candidate come back from the host byte for
// byte, and the host holds them as manifests and segments, never whole.
#[tokio::test]
async fn a_segmented_session_reads_back_from_the_host_after_every_restart() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut session = long_session(12, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    let base = document(&session);
    commit_base(&opened.1, &runtime_id, &session).await;
    let mut run = Run::start(&opened.1, &runtime_id).await;
    for round in 0..2 {
        append_round(&mut session, round);
        run.round(&opened.1, &runtime_id, &session)
            .await
            .expect("the round commits");
    }
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.session_manifest && form.candidate_manifest && form.segments > 0,
        "the host holds both documents as manifests and segments: {form:?}"
    );
    assert!(
        !form.whole_session && !form.whole_candidate,
        "the host holds no whole document: {form:?}"
    );

    // A restart in the middle of the run.
    let reopened = reopen(&host, opened).await;
    assert_eq!(committed_document(&reopened.1, &runtime_id).await, base);
    assert_eq!(
        candidate_document(&reopened.1, &runtime_id).await,
        Some(document(&session)),
        "the run's candidate comes back from the host"
    );

    // The new process goes on with the run and ends it.
    append_round(&mut session, 2);
    run.round(&reopened.1, &runtime_id, &session)
        .await
        .expect("the round after the restart commits");
    run.promote(&reopened.1, &runtime_id).await;
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.session_manifest && !form.candidate_manifest && form.segments > 0,
        "the boundary leaves one document, as a manifest and its segments: {form:?}"
    );

    let restarted = reopen(&host, reopened).await;
    assert_eq!(
        committed_document(&restarted.1, &runtime_id).await,
        document(&session),
        "the committed history comes back from the host"
    );
    assert_eq!(candidate_document(&restarted.1, &runtime_id).await, None);
}

// A host that declares nothing behaves as the last release does: a long
// document and a short one are each ONE value under the entry the last
// release reads, and the host holds no manifest and no segment.
#[tokio::test]
async fn a_host_that_declares_nothing_keeps_whole_documents() {
    let host = Arc::new(TestHost::new());
    assert_eq!(
        host.session_document_layout(),
        SessionDocumentLayout::Whole,
        "nothing declared is the whole form"
    );
    let opened = open(&host).await;
    for messages in [1_u64, 12] {
        let mut session = long_session(messages, 64 * 1024);
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        commit_base(&opened.1, &runtime_id, &session).await;
        let mut run = Run::start(&opened.1, &runtime_id).await;
        append_round(&mut session, 0);
        run.round(&opened.1, &runtime_id, &session)
            .await
            .expect("the round commits");
        assert_eq!(
            stored_form(&host, &runtime_id),
            StoredForm {
                whole_session: true,
                whole_candidate: true,
                session_manifest: false,
                candidate_manifest: false,
                segments: 0,
            },
            "a session of {messages} messages"
        );
    }
}

// The declaration decides what a save writes, never what an open or a read
// does. A store written with whole documents, opened and read by a process
// whose host now declares segments, is byte for byte what it was; each
// document takes the declared form at its own next save. The same the other
// way round: with the declaration withdrawn, an open and a read write
// nothing, and each document goes back to the whole form at its next save,
// after which the host holds no manifest and no segment.
#[tokio::test]
async fn a_changed_declaration_takes_effect_at_each_documents_next_save() {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let mut session = long_session(12, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    let base = document(&session);
    commit_base(&opened.1, &runtime_id, &session).await;
    let mut run = Run::start(&opened.1, &runtime_id).await;
    append_round(&mut session, 0);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");

    // The host declares segments: the open and the reads change nothing.
    host.declare_segmented_documents(true);
    let before = host_image(&host);
    let opened = reopen(&host, opened).await;
    assert_eq!(committed_document(&opened.1, &runtime_id).await, base);
    assert_eq!(
        candidate_document(&opened.1, &runtime_id).await,
        Some(document(&session))
    );
    assert!(
        host_image(&host) == before,
        "an open and a read leave a store of whole documents as it was"
    );
    // The candidate is saved next: it alone takes the declared form.
    append_round(&mut session, 1);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.whole_session && !form.session_manifest,
        "the committed document was not saved yet: {form:?}"
    );
    assert!(
        form.candidate_manifest && !form.whole_candidate && form.segments > 0,
        "the candidate took the declared form: {form:?}"
    );
    run.promote(&opened.1, &runtime_id).await;
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.session_manifest && !form.whole_session && !form.candidate_manifest,
        "the boundary saved the committed document in the declared form: {form:?}"
    );

    // The declaration is withdrawn: the open and the reads change nothing.
    host.declare_segmented_documents(false);
    let committed = document(&session);
    let mut run = Run::start(&opened.1, &runtime_id).await;
    append_round(&mut session, 2);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");
    let before = host_image(&host);
    let opened = reopen(&host, opened).await;
    assert_eq!(committed_document(&opened.1, &runtime_id).await, committed);
    assert_eq!(
        candidate_document(&opened.1, &runtime_id).await,
        Some(document(&session))
    );
    assert!(
        host_image(&host) == before,
        "an open and a read leave a store of segmented documents as it was"
    );
    append_round(&mut session, 3);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.whole_candidate && !form.candidate_manifest,
        "the candidate went back to the whole form: {form:?}"
    );
    assert!(
        form.session_manifest && form.segments > 0,
        "the committed document keeps its segments until it is saved: {form:?}"
    );
    run.promote(&opened.1, &runtime_id).await;
    assert_eq!(
        stored_form(&host, &runtime_id),
        StoredForm {
            whole_session: true,
            whole_candidate: false,
            session_manifest: false,
            candidate_manifest: false,
            segments: 0,
        },
        "every document is whole again, and no segment is left"
    );
    let opened = reopen(&host, opened).await;
    assert_eq!(
        committed_document(&opened.1, &runtime_id).await,
        document(&session)
    );
}

// A save the host refuses changes nothing on the host: the runtime refuses
// from then on, as after any refused batch (its writer never stops in this
// row, so nothing recovers the scope), and the reopen reads the documents of
// the last save that landed.
#[tokio::test]
async fn a_refused_segmented_save_leaves_the_last_saved_documents() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut session = long_session(12, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    let base = document(&session);
    commit_base(&opened.1, &runtime_id, &session).await;
    let mut run = Run::start(&opened.1, &runtime_id).await;
    append_round(&mut session, 0);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");
    let landed = document(&session);
    let before = host_image(&host);

    append_round(&mut session, 1);
    host.faults.lock().unwrap().conflict = 1;
    let refused = run.round(&opened.1, &runtime_id, &session).await;
    assert!(
        matches!(refused, Err(RuntimeStoreError::WriteFailed(_))),
        "{refused:?}"
    );
    assert!(
        host_image(&host) == before,
        "the refused save changed nothing"
    );
    assert!(
        opened
            .1
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .is_err(),
        "the runtime refuses once its save was refused"
    );

    let reopened = reopen(&host, opened).await;
    assert_eq!(committed_document(&reopened.1, &runtime_id).await, base);
    assert_eq!(
        candidate_document(&reopened.1, &runtime_id).await,
        Some(landed),
        "the reopen reads the last candidate that landed"
    );
}

// The journal's checkpoint carries a segmented session like any other row
// entry. Rounds that each append about 1 KiB to a session of about 400 KiB
// (each resends the document's last segment, so the scope's rows grow much
// faster than its live entries) go on until the scope's rows start over: the
// checkpoint dropped every earlier row. The documents then read back from
// the host after a restart, and the run goes on.
#[tokio::test]
async fn a_checkpoint_carries_a_segmented_sessions_documents() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut session = long_session(6, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    let base = document(&session);
    commit_base(&opened.1, &runtime_id, &session).await;
    assert!(
        stored_form(&host, &runtime_id).segments > 0,
        "the host holds the base as segments"
    );
    let mut run = Run::start(&opened.1, &runtime_id).await;
    let mut round = 0_u64;
    while host_window(&host, &runtime_id).start == 0 {
        assert!(round < 400, "no checkpoint within 400 rounds");
        append_round(&mut session, round);
        run.round(&opened.1, &runtime_id, &session)
            .await
            .expect("the round commits");
        round += 1;
    }
    assert_eq!(
        candidate_document(&opened.1, &runtime_id).await,
        Some(document(&session))
    );

    let reopened = reopen(&host, opened).await;
    assert_eq!(committed_document(&reopened.1, &runtime_id).await, base);
    assert_eq!(
        candidate_document(&reopened.1, &runtime_id).await,
        Some(document(&session)),
        "the candidate comes back from the checkpointed scope"
    );
    append_round(&mut session, round);
    run.round(&reopened.1, &runtime_id, &session)
        .await
        .expect("the run goes on after the restart");
    run.promote(&reopened.1, &runtime_id).await;
    assert_eq!(
        committed_document(&reopened.1, &runtime_id).await,
        document(&session)
    );
}

// The check a host runs against its own store (20 MiB documents through a
// base commit, a round commit, a re-base after a compaction and two
// restarts) passes over a host that declares segmented documents, and the
// host holds those documents as segments.
#[tokio::test]
async fn the_large_document_check_passes_with_segmented_documents() {
    use std::sync::atomic::AtomicU64;

    use crate::store::spi::chapter::{HostStoreOpener, large_documents};

    struct Opener {
        host: Arc<TestHost>,
        opens: AtomicU64,
    }

    #[async_trait::async_trait]
    impl HostStoreOpener for Opener {
        async fn open(&self) -> Result<Arc<dyn HostStore>, HostStoreError> {
            if self.opens.fetch_add(1, Ordering::SeqCst) > 0 {
                self.host.expire_lease();
            }
            Ok(Arc::clone(&self.host) as Arc<dyn HostStore>)
        }
    }

    let opener = Opener {
        host: segmented_host(),
        opens: AtomicU64::new(0),
    };
    assert_eq!(large_documents(&opener).await, Ok(()));
    let sessions = opener.host.scopes_of(ScopeKind::Session);
    let name = sessions.keys().next().expect("the check's runtime");
    let key = name
        .strip_prefix("rt:r")
        .and_then(|rest| rest.split('~').next())
        .expect("a runtime scope's name holds its id");
    // The check's last step may commit the run it read back, so the host is
    // asked for the committed document only.
    let form = stored_form(&opener.host, &LogicalRuntimeId::new(key));
    assert!(
        form.session_manifest && form.segments > 0,
        "the check's documents are on the host as segments: {form:?}"
    );
    assert!(!form.whole_session && !form.whole_candidate, "{form:?}");
}

/// Rewrite the journal operations of `runtime`'s rows on the host behind
/// Core's back, as a fault inside the store would: `alter` gets each row's
/// operations and answers whether it changed them. Answers how many rows
/// changed.
fn alter_operations(
    host: &TestHost,
    runtime: &LogicalRuntimeId,
    mut alter: impl FnMut(&mut Vec<RowOp>) -> bool,
) -> usize {
    let mut changed = 0;
    host.alter_rows(
        ScopeKind::Session,
        &runtime_scope_prefix(runtime),
        |_, row| {
            let mut operations = codec::decode_row(row).expect("the row decodes");
            if alter(&mut operations) {
                let rows = codec::encode_rows(&operations).expect("the row encodes");
                let [encoded] = rows.as_slice() else {
                    unreachable!("the altered operations fit their row");
                };
                *row = encoded.as_bytes().to_vec();
                changed += 1;
            }
        },
    )
    .expect("the runtime's scope is on the host");
    changed
}

/// Alter the first segment a row writes: `with` gets its key and its bytes
/// and answers the operation that takes its place.
fn alter_first_segment(
    host: &TestHost,
    runtime: &LogicalRuntimeId,
    with: impl Fn(String, Arc<Vec<u8>>) -> RowOp,
) {
    let mut done = false;
    let rows = alter_operations(host, runtime, |operations| {
        if done {
            return false;
        }
        let Some(operation) = operations
            .iter_mut()
            .find(|operation| matches!(operation, RowOp::Put(key, _) if key.starts_with("sg/")))
        else {
            return false;
        };
        let RowOp::Put(key, bytes) = operation.clone() else {
            unreachable!("the operation found is a put");
        };
        *operation = with(key, bytes);
        done = true;
        true
    });
    assert_eq!(rows, 1, "one row was altered");
}

/// Alter the committed document's manifest.
fn alter_manifest(host: &TestHost, runtime: &LogicalRuntimeId, with: impl Fn(&mut Vec<u8>)) {
    let rows = alter_operations(host, runtime, |operations| {
        let Some(RowOp::Put(_, manifest)) = operations
            .iter_mut()
            .find(|operation| matches!(operation, RowOp::Put(key, _) if key == "ssm"))
        else {
            return false;
        };
        let mut bytes = manifest.to_vec();
        with(&mut bytes);
        *manifest = Arc::new(bytes);
        true
    });
    assert_eq!(rows, 1, "one row was altered");
}

/// The three answers a host asks of the realm as a whole: the session
/// listing, the delivery authority listing and the controller custody.
/// Answers how many sessions the listing names.
async fn realm_wide_answers(store: &SpiRuntimeStore) -> Result<usize, RuntimeStoreError> {
    let sessions = store
        .list_runtime_session_catalog_entries(meerkat_core::SessionFilter::default())
        .await?;
    store.list_runtime_delivery_authorities().await?;
    let claim = RuntimeStore::execution_custody(store)
        .expect("the store has an execution custody")
        .try_acquire_governed()
        .expect("the execution claim");
    RuntimeStore::try_controller_mutation_custody(store, &claim).map(drop)?;
    Ok(sessions.len())
}

/// A session is saved as segments and its process ends; then `alter` changes
/// its rows on the host. The next process opens the realm (nothing of an idle
/// session is read at open) and reads the session: the answer is typed, the
/// stored data is corrupt, and no document reaches the caller. A second read
/// reads the session's rows again and answers the same. Nothing of the
/// document reached memory, so the session's scope stays unloaded and is not
/// poisoned: the realm's session listing, its delivery authority listing and
/// its controller custody answer before the first read and after the second,
/// and another session of the realm is read, saved and read back. Answers the
/// refusal's text.
async fn refused_after(alter: impl FnOnce(&TestHost, &LogicalRuntimeId)) -> String {
    let host = segmented_host();
    let opened = open(&host).await;
    let session = long_session(6, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;
    let mut other = long_session(2, 64 * 1024);
    let other_id = LogicalRuntimeId::for_session(other.id());
    commit_base(&opened.1, &other_id, &other).await;
    drop(opened);
    alter(&host, &runtime_id);

    host.expire_lease();
    let reopened = open(&host).await;
    assert_eq!(
        realm_wide_answers(&reopened.1).await.expect(
            "the session listing, the delivery authority listing and the controller custody \
             answer before the altered session is read"
        ),
        2
    );
    let read = reopened
        .1
        .load_committed_whole_blob_snapshot(&runtime_id)
        .await
        .map(|document| document.is_some());
    let refusal = match read {
        Err(RuntimeStoreError::Corrupt(refusal)) => refusal,
        other => unreachable!("the altered session reads as corrupt data, not as {other:?}"),
    };
    assert!(
        !reopened.1.runtime_loaded_for_test(&runtime_id.0).await,
        "the session's scope is not loaded after the read"
    );
    let rows_read = host.rows_read_bytes();
    let again = reopened
        .1
        .load_committed_whole_blob_snapshot(&runtime_id)
        .await
        .map(|document| document.is_some());
    assert!(
        matches!(&again, Err(RuntimeStoreError::Corrupt(second)) if *second == refusal),
        "a second read answers the same: {again:?}"
    );
    assert!(
        host.rows_read_bytes() > rows_read,
        "the second read read the session's rows again"
    );
    assert!(
        !reopened.1.runtime_loaded_for_test(&runtime_id.0).await,
        "the session's scope stays unloaded"
    );
    assert!(
        !reopened.0.has_poisoned_scopes(),
        "the session's scope is not poisoned"
    );
    assert_eq!(
        realm_wide_answers(&reopened.1).await.expect(
            "the session listing, the delivery authority listing and the controller custody \
             answer after the reads"
        ),
        2
    );
    assert!(
        committed_document(&reopened.1, &other_id).await == document(&other),
        "another session of the realm is served"
    );
    append_round(&mut other, 0);
    commit_base(&reopened.1, &other_id, &other).await;
    assert!(
        committed_document(&reopened.1, &other_id).await == document(&other),
        "and saved, and read back"
    );
    refusal
}

// A manifest that names a segment the scope does not hold: the load refuses
// the session and puts nothing together.
#[tokio::test]
async fn a_manifest_that_names_a_segment_the_scope_lacks_is_refused() {
    let refusal = refused_after(|host, runtime| {
        alter_first_segment(host, runtime, |key, _| RowOp::Delete(key));
    })
    .await;
    assert!(
        refusal.contains("that its scope does not hold"),
        "{refusal}"
    );
}

// A segment whose bytes do not hash to its name: the load refuses the
// session and puts nothing together.
#[tokio::test]
async fn a_segment_whose_bytes_do_not_match_its_digest_is_refused() {
    let refusal = refused_after(|host, runtime| {
        alter_first_segment(host, runtime, |key, bytes| {
            let mut altered = Vec::clone(&bytes);
            altered[0] ^= 1;
            RowOp::Put(key, Arc::new(altered))
        });
    })
    .await;
    assert!(refusal.contains("differs from its digest"), "{refusal}");
}

// A manifest whose length does not match its segments: the load refuses the
// session and puts nothing together.
#[tokio::test]
async fn a_manifest_whose_length_does_not_match_its_segments_is_refused() {
    let refusal = refused_after(|host, runtime| {
        // The document's length follows the manifest's four byte magic.
        alter_manifest(host, runtime, |manifest| manifest[4] ^= 1);
    })
    .await;
    assert!(
        refusal.contains("do not add up to the document's length"),
        "{refusal}"
    );
}

// A manifest of a form this build does not know (a later release's): the
// load refuses the session typed, as it refuses any stored format it does
// not read.
#[tokio::test]
async fn a_manifest_of_a_later_form_is_refused() {
    let refusal = refused_after(|host, runtime| {
        alter_manifest(host, runtime, |manifest| manifest[3] = b'2');
    })
    .await;
    assert!(
        refusal.contains("its format is not one this build reads"),
        "{refusal}"
    );
}

// A session that recovery must act on is read when the realm opens. One
// whose segmented candidate does not hold together fails the open, as a body
// that does not import always has: the realm serves nothing rather than a
// document it could not verify.
#[tokio::test]
async fn a_segmented_session_that_does_not_hold_together_fails_the_open_that_reads_it() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut session = long_session(6, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;
    let mut run = Run::start(&opened.1, &runtime_id).await;
    append_round(&mut session, 0);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");
    drop(opened);
    alter_first_segment(&host, &runtime_id, |key, _| RowOp::Delete(key));

    host.expire_lease();
    let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
        .await
        .expect("the realm opens");
    let refused = SpiRuntimeStore::open(realm).await.map(|_| ());
    assert!(
        matches!(
            &refused,
            Err(SpiError::Corrupt(detail)) if detail.contains("that its scope does not hold")
        ),
        "{refused:?}"
    );
}

/// The rows `runtime`'s scope holds on the host, by index.
fn host_rows(host: &TestHost, runtime: &LogicalRuntimeId) -> BTreeMap<u64, Vec<u8>> {
    let prefix = runtime_scope_prefix(runtime);
    host.scopes_of(ScopeKind::Session)
        .into_iter()
        .find(|(name, _)| name.starts_with(&prefix))
        .map(|(_, scope)| scope.rows)
        .expect("the runtime's scope is on the host")
}

/// Put `rows` back as `runtime`'s rows on the host, behind Core's back.
fn restore_host_rows(host: &TestHost, runtime: &LogicalRuntimeId, rows: &BTreeMap<u64, Vec<u8>>) {
    host.alter_rows(
        ScopeKind::Session,
        &runtime_scope_prefix(runtime),
        |index, row| {
            if let Some(bytes) = rows.get(&index) {
                row.clone_from(bytes);
            }
        },
    )
    .expect("the runtime's scope is on the host");
    assert!(
        host_rows(host, runtime) == *rows,
        "the rows are as they were saved"
    );
}

// What answering corrupt without poisoning rests on: a load that does not
// hold together leaves nothing behind. A segmented session at rest loses a
// segment's row behind Core. The read answers corrupt. Memory then holds of
// the runtime exactly what it held before the read, and nothing of a
// document; the scope is not loaded, the adapter recorded no manifest for it
// and no scope is poisoned. Then the row is put back on the host, in the same
// process: the read answers the document, a save of the session lands in the
// declared form, and the document reads back, in this process and in the
// next.
#[tokio::test]
async fn a_load_that_answers_corrupt_leaves_nothing_in_memory_and_nothing_recorded() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut session = long_session(6, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;
    drop(opened);
    let saved = host_rows(&host, &runtime_id);
    alter_first_segment(&host, &runtime_id, |key, _| RowOp::Delete(key));

    host.expire_lease();
    let opened = open(&host).await;
    let before = opened.1.export_runtime_for_test(&runtime_id.0).await;
    assert!(
        !before.contains_key("ss"),
        "nothing of an idle session's document is read at open"
    );
    let read = opened
        .1
        .load_committed_whole_blob_snapshot(&runtime_id)
        .await
        .map(|document| document.is_some());
    assert!(
        matches!(
            &read,
            Err(RuntimeStoreError::Corrupt(refusal))
                if refusal.contains("that its scope does not hold")
        ),
        "{read:?}"
    );
    assert!(
        opened.1.export_runtime_for_test(&runtime_id.0).await == before,
        "memory holds of the runtime what it held before the read"
    );
    assert!(
        !opened.1.runtime_loaded_for_test(&runtime_id.0).await,
        "the scope is not loaded"
    );
    assert!(
        !opened.1.manifests_recorded_for_test(&runtime_id.0),
        "the adapter recorded no manifest for it"
    );
    assert!(!opened.0.has_poisoned_scopes(), "no scope is poisoned");

    restore_host_rows(&host, &runtime_id, &saved);
    assert!(
        committed_document(&opened.1, &runtime_id).await == document(&session),
        "with its row back, the same process reads the document"
    );
    assert!(
        opened.1.runtime_loaded_for_test(&runtime_id.0).await
            && opened.1.manifests_recorded_for_test(&runtime_id.0),
        "the load that held together is in memory, with its manifest recorded"
    );
    assert!(
        opened
            .1
            .export_runtime_for_test(&runtime_id.0)
            .await
            .contains_key("ss"),
        "memory holds the document"
    );

    append_round(&mut session, 0);
    commit_base(&opened.1, &runtime_id, &session).await;
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.session_manifest && form.segments > 0 && !form.whole_session,
        "the next save lands in the declared form: {form:?}"
    );
    assert!(
        committed_document(&opened.1, &runtime_id).await == document(&session),
        "and reads back"
    );
    let opened = reopen(&host, opened).await;
    assert!(
        committed_document(&opened.1, &runtime_id).await == document(&session),
        "in the next process too"
    );
    assert!(!opened.0.has_poisoned_scopes(), "no scope is poisoned");
}

// A recovery that reads the store and cannot import what it read recovers
// nothing, and is tried again. A recovery reads first, then drops what the
// process holds for the runtime, then installs what it read. Here the first
// segment of the committed document is gone from the host behind Core, so
// the reads answer and the install fails: the open answers the scope's
// refusal, the scope stays poisoned for its first cause, and the process
// holds nothing of the runtime's document any more, which it serves to
// nobody while the scope refuses. Nothing is remembered of the attempt: the
// next call that needs the scope reads the store again and fails the same
// way. With the segment back on the host, the next open recovers the scope
// in the same process, and the committed document reads back.
#[tokio::test(start_paused = true)]
async fn a_recovery_that_cannot_import_what_it_read_leaves_the_scope_refused_and_is_tried_again() {
    let host = fast_host();
    host.declare_segmented_documents(true);
    let opened = open(&host).await;
    let mut session = long_session(6, 64 * 1024);
    let base = document(&session);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;
    // A run in flight: recovery must act on the runtime, so a recovery of
    // its scope reads its body.
    let mut run = Run::start(&opened.1, &runtime_id).await;
    append_round(&mut session, 0);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");
    let held = opened.0.fence();
    interrupt_a_write(&host, &opened, &runtime_id, false).await;
    the_writer_is_back(&opened.0, held).await;
    let poisoned = opened.0.poisoned_scopes();
    assert!(
        opened
            .1
            .export_runtime_for_test(&runtime_id.0)
            .await
            .contains_key("ss"),
        "before the recovery the process holds the runtime's document"
    );

    let saved = host_rows(&host, &runtime_id);
    alter_first_segment(&host, &runtime_id, |key, _| RowOp::Delete(key));
    for attempt in ["the first open", "the next open"] {
        let reads = host.read_count();
        let answer = opened
            .1
            .open_runtime_generation(&runtime_id)
            .await
            .map(|handle| handle.is_some());
        assert!(
            refused(&answer),
            "{attempt}: a recovery that cannot import what it read answers the scope's refusal: \
             {answer:?}"
        );
        assert!(
            host.read_count() > reads,
            "{attempt}: the recovery read the store before it failed"
        );
        assert_eq!(
            opened.0.poisoned_scopes(),
            poisoned,
            "{attempt}: the scope stays poisoned for its first cause"
        );
        assert!(
            !opened
                .1
                .export_runtime_for_test(&runtime_id.0)
                .await
                .contains_key("ss"),
            "{attempt}: the process holds nothing of the runtime's document"
        );
    }

    restore_host_rows(&host, &runtime_id, &saved);
    let recovered = opened
        .1
        .open_runtime_generation(&runtime_id)
        .await
        .map(|handle| handle.is_some());
    assert!(
        matches!(recovered, Ok(true)),
        "with the segment back, the next open recovers the scope: {recovered:?}"
    );
    assert!(!opened.0.has_poisoned_scopes(), "no scope is poisoned");
    assert!(
        committed_document(&opened.1, &runtime_id).await == base,
        "the same process reads the committed document"
    );
}

// A recovery that meets a conflict in a chunk of the scope recovers nothing
// and records nothing. A host that declares no segments keeps each of the
// runtime's documents, the committed one and its run's candidate, as one
// value in a chunk of its own. After the writer's listing each chunk comes
// to hold two batches at one version, so the recovery's read of the
// runtime's body answers a typed conflict. A load would quarantine the chunk
// and its owner for that and take the chunk out of the writer's baseline. A
// recovery reads a scope that is poisoned and leaves what the realm knows of
// it as it is: the open answers the scope's refusal, the scope stays
// poisoned for its first cause, nothing is quarantined, and the process
// holds for the runtime what it held. A second open meets the same. With the
// chunks repaired in the store, the next open recovers the scope in the same
// process, and the committed document reads back.
#[tokio::test(start_paused = true)]
async fn a_recovery_that_meets_a_conflict_in_a_chunk_of_the_scope_records_nothing() {
    let host = fast_host();
    let opened = open(&host).await;
    let mut session = long_session(6, 64 * 1024);
    let base = document(&session);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;
    // A run in flight: recovery must act on the runtime, so a recovery of
    // its scope reads its body.
    let mut run = Run::start(&opened.1, &runtime_id).await;
    append_round(&mut session, 0);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");
    let token = opened.0.fence();
    interrupt_a_write(&host, &opened, &runtime_id, false).await;
    the_writer_is_back(&opened.0, token).await;
    let poisoned = opened.0.poisoned_scopes();
    let held = opened.1.export_runtime_for_test(&runtime_id.0).await;

    let chunks: Vec<String> = host
        .scopes_of(ScopeKind::Record)
        .into_keys()
        .filter(|name| name.starts_with("ch:"))
        .collect();
    assert!(
        !chunks.is_empty(),
        "the runtime's documents are kept in chunks"
    );
    for chunk in &chunks {
        host.conflict_scope_after_listing(ScopeKind::Record, chunk)
            .unwrap_or_else(|| panic!("the chunk {chunk} is conflicted; the chunks: {chunks:?}"));
    }

    for attempt in ["the first open", "the next open"] {
        let answer = opened
            .1
            .open_runtime_generation(&runtime_id)
            .await
            .map(|handle| handle.is_some());
        assert!(
            refused(&answer),
            "{attempt}: a recovery that meets a conflict in a chunk answers the scope's refusal: \
             {answer:?}"
        );
        assert_eq!(
            opened.0.poisoned_scopes(),
            poisoned,
            "{attempt}: the scope stays poisoned for its first cause"
        );
        assert!(
            opened.0.quarantined_scopes().is_empty(),
            "{attempt}: a recovery quarantines nothing: {:?}",
            opened.0.quarantined_scopes()
        );
        assert!(
            opened.1.export_runtime_for_test(&runtime_id.0).await == held,
            "{attempt}: the process holds for the runtime what it held"
        );
    }

    for chunk in &chunks {
        host.repair_conflict(ScopeKind::Record, chunk);
    }
    let recovered = opened
        .1
        .open_runtime_generation(&runtime_id)
        .await
        .map(|handle| handle.is_some());
    assert!(
        matches!(recovered, Ok(true)),
        "with the chunks repaired, the next open recovers the scope: {recovered:?}"
    );
    assert!(!opened.0.has_poisoned_scopes(), "no scope is poisoned");
    assert!(
        committed_document(&opened.1, &runtime_id).await == base,
        "the same process reads the committed document"
    );
}

// The same for a load that fails half way. A runtime that ended while a run's
// candidate was on the host keeps two documents as segments, and no open
// reads it. The candidate's manifest is altered behind Core, so the load puts
// the committed document together and then fails at the candidate. The read
// answers corrupt, and nothing of either document is in memory, the committed
// one included: memory holds of the runtime what it held before the read, the
// scope is not loaded, no manifest is recorded and no scope is poisoned, and
// the realm's session listing, its delivery authority listing and its
// controller custody answer. With the manifest as it was saved, the same
// process reads both documents, and so does the next.
#[tokio::test]
async fn a_load_that_fails_at_its_second_document_leaves_nothing_of_the_first() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut session = long_session(6, 64 * 1024);
    let base = document(&session);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;
    let mut run = Run::start(&opened.1, &runtime_id).await;
    append_round(&mut session, 0);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round commits");
    opened
        .1
        .commit_machine_lifecycle(
            &runtime_id,
            crate::store::recovery_obligation::scan_contract::ended_lifecycle(
                RuntimeState::Retired,
            ),
            &[],
        )
        .await
        .expect("the runtime ends");
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.session_manifest && form.candidate_manifest && form.segments > 0,
        "the scope holds both documents as segments: {form:?}"
    );
    drop(opened);
    let saved = host_rows(&host, &runtime_id);
    let altered = alter_operations(&host, &runtime_id, |operations| {
        let Some(RowOp::Put(_, manifest)) = operations
            .iter_mut()
            .find(|operation| matches!(operation, RowOp::Put(key, _) if key == "wptm"))
        else {
            return false;
        };
        // The document's length follows the manifest's four byte magic.
        let mut bytes = manifest.to_vec();
        bytes[4] ^= 1;
        *manifest = Arc::new(bytes);
        true
    });
    assert_eq!(altered, 1, "the candidate's manifest was altered");

    host.expire_lease();
    let opened = open(&host).await;
    let before = opened.1.export_runtime_for_test(&runtime_id.0).await;
    assert!(
        !before.contains_key("ss") && !before.contains_key("wptb"),
        "no document of a runtime that ended is read at open"
    );
    let read = opened
        .1
        .load_committed_whole_blob_snapshot(&runtime_id)
        .await
        .map(|document| document.is_some());
    assert!(
        matches!(
            &read,
            Err(RuntimeStoreError::Corrupt(refusal))
                if refusal.contains("do not add up to the document's length")
        ),
        "{read:?}"
    );
    assert!(
        opened.1.export_runtime_for_test(&runtime_id.0).await == before,
        "memory holds of the runtime what it held before the read: neither document"
    );
    assert!(
        !opened.1.runtime_loaded_for_test(&runtime_id.0).await,
        "the scope is not loaded"
    );
    assert!(
        !opened.1.manifests_recorded_for_test(&runtime_id.0),
        "the adapter recorded no manifest, the committed document's included"
    );
    assert!(!opened.0.has_poisoned_scopes(), "no scope is poisoned");
    realm_wide_answers(&opened.1).await.expect(
        "the session listing, the delivery authority listing and the controller custody answer",
    );

    restore_host_rows(&host, &runtime_id, &saved);
    assert!(
        committed_document(&opened.1, &runtime_id).await == base,
        "with the manifest as it was saved, the same process reads the committed document"
    );
    assert!(
        candidate_document(&opened.1, &runtime_id).await == Some(document(&session)),
        "and the candidate"
    );
    assert!(
        opened.1.manifests_recorded_for_test(&runtime_id.0),
        "the load that held together recorded the manifests"
    );
    let opened = reopen(&host, opened).await;
    assert!(
        committed_document(&opened.1, &runtime_id).await == base
            && candidate_document(&opened.1, &runtime_id).await == Some(document(&session)),
        "the next process reads both"
    );
    assert!(!opened.0.has_poisoned_scopes(), "no scope is poisoned");
}

// With nothing declared the adapter hands the journal exactly what a call
// exported, and the importer exactly what a load read: the same entries, in
// the same order, as the same allocations. Everything after that seam is the
// code a host store ran before this declaration existed.
#[tokio::test]
async fn nothing_declared_passes_a_calls_entries_through_untouched() {
    fn same(left: &[(String, Option<Arc<Vec<u8>>>)], right: &[(String, Option<Arc<Vec<u8>>>)]) {
        assert_eq!(left.len(), right.len());
        for ((key, value), (expected_key, expected)) in left.iter().zip(right) {
            assert_eq!(key, expected_key);
            match (value, expected) {
                (Some(value), Some(expected)) => {
                    assert!(Arc::ptr_eq(value, expected), "{key} is the same value");
                }
                (None, None) => {}
                _ => unreachable!("{key} is set on one side and removed on the other"),
            }
        }
    }
    fn listed(image: &BTreeMap<String, Arc<Vec<u8>>>) -> Vec<(String, Option<Arc<Vec<u8>>>)> {
        image
            .iter()
            .map(|(key, value)| (key.clone(), Some(Arc::clone(value))))
            .collect()
    }

    let host = Arc::new(TestHost::new());
    let (realm, _store) = open(&host).await;
    let cell = realm.cell(&ScopeId::new(super::super::RUNTIME_FAMILY, "untouched"));
    let state = cell.lock().await;
    let documents = SegmentedDocuments::new(SessionDocumentLayout::Whole);
    let session = Arc::new(unique_text(1, 300_000).into_bytes());
    let candidate = Arc::new(unique_text(2, 300_000).into_bytes());
    let small = Arc::new(b"a small entry".to_vec());

    // A call that changed both documents and other entries.
    let export = ScopeExport {
        whole: vec![
            ("ss", vec![("ss".to_string(), Arc::clone(&session))]),
            ("wpt", vec![("wpt".to_string(), Arc::clone(&small))]),
            ("wptb", vec![("wptb".to_string(), Arc::clone(&candidate))]),
        ],
        entries: vec![("is/one".to_string(), Some(Arc::clone(&small)))],
    };
    let changes = vec![
        ("is/one".to_string(), Some(Arc::clone(&small))),
        ("rc/gone".to_string(), None),
        ("ss".to_string(), Some(Arc::clone(&session))),
        ("wpt".to_string(), Some(Arc::clone(&small))),
        ("wptb".to_string(), Some(Arc::clone(&candidate))),
    ];
    let exported = documents
        .export_changes("untouched", &state, &export, changes.clone())
        .expect("the changes export");
    same(&exported, &changes);

    // A scope's complete image, and a body as a load read it.
    let image: BTreeMap<String, Arc<Vec<u8>>> = [
        ("cat", &small),
        ("is/one", &small),
        ("ss", &session),
        ("wpt", &small),
        ("wptb", &candidate),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), Arc::clone(value)))
    .collect();
    let exported = documents
        .export_image("untouched", image.clone())
        .expect("the image exports");
    same(&listed(&exported), &listed(&image));
    let imported = documents
        .import_body("untouched", image.clone())
        .expect("the body imports");
    same(&listed(&imported), &listed(&image));
}

/// Read `runtime_id`'s documents from the host the way a release that knows
/// only whole documents does: the realm's body load and the in-memory
/// store's importer, without the step that puts segmented documents
/// together. This change touches neither, so what they answer here is what
/// such a release answers. Answers the committed document and the
/// candidate, or the refusal's text.
async fn read_without_segments(
    host: &Arc<TestHost>,
    runtime_id: &LogicalRuntimeId,
) -> Result<(Option<Vec<u8>>, Option<Vec<u8>>), String> {
    host.expire_lease();
    let realm = SpiRealm::open(Arc::clone(host) as _, SpiRealmConfig::default())
        .await
        .expect("the realm opens");
    let memory = InMemoryRuntimeStore::new_journaled();
    let scope = TouchScope::Runtime(runtime_id.0.clone());
    for cell in realm
        .claim(super::super::RUNTIME_FAMILY)
        .expect("the runtimes are claimed")
    {
        let mut state = cell.lock().await;
        if state.id().key != runtime_id.0 {
            continue;
        }
        let pinned = realm
            .pinned_values(&mut state)
            .await
            .map_err(|error| error.to_string())?;
        let body = realm
            .load_body(&mut state)
            .await
            .map_err(|error| error.to_string())?;
        for entries in [&pinned, &body] {
            memory
                .journal_import(&scope, entries)
                .await
                .map_err(|error| error.to_string())?;
        }
    }
    let committed = RuntimeStore::load_committed_whole_blob_snapshot(&memory, runtime_id)
        .await
        .map_err(|error| error.to_string())?
        .map(|snapshot| snapshot.bytes().to_vec());
    let candidate = RuntimeStore::load_whole_blob_provisional_tail(&memory, runtime_id)
        .await
        .map_err(|error| error.to_string())?
        .map(|tail| tail.candidate_bytes().to_vec());
    Ok((committed, candidate))
}

// The way back to a release that knows only whole documents. Two sessions
// are saved as segments, one of them in the middle of a run: such a release
// refuses both, naming the entry group it does not know. The declaration is
// withdrawn and the first session is saved again (a round commit and its
// run's boundary): the release reads that session, and still refuses the
// one that was not saved since. Once that one is saved again too, the
// release reads every session of the store.
#[tokio::test]
async fn a_release_without_segments_reads_the_store_once_every_session_was_saved_whole_again() {
    fn refused(read: Result<(Option<Vec<u8>>, Option<Vec<u8>>), String>) {
        let refusal = read
            .map(|_| ())
            .expect_err("a segmented session is refused");
        assert!(
            refusal.contains("entry group sg is unknown"),
            "the refusal names the entry group: {refusal}"
        );
    }
    fn read(read: Result<(Option<Vec<u8>>, Option<Vec<u8>>), String>, session: &Session) {
        let (committed, candidate) = read.expect("a whole session is read");
        assert!(
            committed == Some(document(session)),
            "the committed document is the session's"
        );
        assert!(candidate.is_none(), "no run is in flight");
    }

    let host = segmented_host();
    let opened = open(&host).await;
    let mut first = long_session(6, 64 * 1024);
    let first_id = LogicalRuntimeId::for_session(first.id());
    let mut second = long_session(4, 64 * 1024);
    let second_id = LogicalRuntimeId::for_session(second.id());
    commit_base(&opened.1, &first_id, &first).await;
    commit_base(&opened.1, &second_id, &second).await;
    let mut run = Run::start(&opened.1, &first_id).await;
    append_round(&mut first, 0);
    run.round(&opened.1, &first_id, &first)
        .await
        .expect("the round commits");
    drop(opened);
    refused(read_without_segments(&host, &first_id).await);
    refused(read_without_segments(&host, &second_id).await);

    // The declaration is withdrawn; the first session is saved again.
    host.declare_segmented_documents(false);
    host.expire_lease();
    let opened = open(&host).await;
    append_round(&mut first, 1);
    run.round(&opened.1, &first_id, &first)
        .await
        .expect("the round commits");
    run.promote(&opened.1, &first_id).await;
    drop(opened);
    read(read_without_segments(&host, &first_id).await, &first);
    refused(read_without_segments(&host, &second_id).await);

    // The second session is saved again too.
    host.expire_lease();
    let opened = open(&host).await;
    let mut run = Run::start(&opened.1, &second_id).await;
    append_round(&mut second, 0);
    run.round(&opened.1, &second_id, &second)
        .await
        .expect("the round commits");
    run.promote(&opened.1, &second_id).await;
    drop(opened);
    read(read_without_segments(&host, &first_id).await, &first);
    read(read_without_segments(&host, &second_id).await, &second);
}

// Measurements for a change's description, not a check. For sessions of 4, 8
// and 16 MiB, in both forms: the head and row bytes, and the batches, of the
// first save, of three rounds that append about 1 KiB, of the run's boundary
// and of the next run's first round; and the row bytes a restart reads with
// that run in flight. For the segmented form then: how many more rounds pass
// until the journal's next commit is a checkpoint, what a restart reads just
// before it, what the checkpoint's own save sends, and what a restart reads
// just after it.
#[tokio::test]
#[ignore = "prints measurements for a change's description; takes minutes"]
async fn measure_the_saves_and_loads_of_long_sessions() {
    for mebibytes in [4_u64, 8, 16] {
        for segmented in [false, true] {
            let form = if segmented { "segmented" } else { "whole" };
            let label = format!("{form:>9} {mebibytes:>2} MiB");
            let host = Arc::new(TestHost::new());
            host.declare_segmented_documents(segmented);
            let mut opened = open(&host).await;
            let mut session = long_session(mebibytes * 16, 64 * 1024);
            let runtime_id = LogicalRuntimeId::for_session(session.id());
            let length = document(&session).len();
            let ((), bytes, batches) =
                sent_by(&host, commit_base(&opened.1, &runtime_id, &session)).await;
            println!("{label}: document {length} bytes");
            println!("{label}: first save {bytes} bytes in {batches} batches");
            let mut run = Run::start(&opened.1, &runtime_id).await;
            for round in 0..3 {
                append_round(&mut session, round);
                let (saved, bytes, batches) =
                    sent_by(&host, run.round(&opened.1, &runtime_id, &session)).await;
                saved.expect("the round commits");
                println!("{label}: round {round} {bytes} bytes in {batches} batches");
            }
            let ((), bytes, batches) = sent_by(&host, run.promote(&opened.1, &runtime_id)).await;
            println!("{label}: boundary {bytes} bytes in {batches} batches");
            let mut run = Run::start(&opened.1, &runtime_id).await;
            let mut round = 3_u64;
            append_round(&mut session, round);
            let (saved, bytes, batches) =
                sent_by(&host, run.round(&opened.1, &runtime_id, &session)).await;
            saved.expect("the round commits");
            round += 1;
            println!("{label}: next run's first round {bytes} bytes in {batches} batches");

            let read = host.rows_read_bytes();
            opened = reopen(&host, opened).await;
            assert!(
                candidate_document(&opened.1, &runtime_id).await == Some(document(&session)),
                "the candidate reads back"
            );
            println!(
                "{label}: a restart with the run in flight reads {} row bytes",
                host.rows_read_bytes() - read
            );
            if !segmented {
                continue;
            }

            // Rounds until the scope's next commit is a checkpoint.
            let rounds_before = round;
            let bytes_before = host.committed_bytes();
            loop {
                let window = host_window(&host, &runtime_id);
                if window.bytes > (CHECKPOINT_FACTOR * window.live).max(CHECKPOINT_MIN_BYTES) {
                    println!(
                        "{label}: the scope holds {} row bytes for {} live bytes",
                        window.bytes, window.live
                    );
                    break;
                }
                append_round(&mut session, round);
                run.round(&opened.1, &runtime_id, &session)
                    .await
                    .expect("the round commits");
                round += 1;
            }
            let rounds = round - rounds_before;
            println!(
                "{label}: {rounds} more rounds until a checkpoint is due, {} bytes a round on \
                 average",
                (host.committed_bytes() - bytes_before) / rounds.max(1)
            );
            let read = host.rows_read_bytes();
            opened = reopen(&host, opened).await;
            assert!(
                candidate_document(&opened.1, &runtime_id).await == Some(document(&session)),
                "the candidate reads back"
            );
            println!(
                "{label}: a restart just before the checkpoint reads {} row bytes",
                host.rows_read_bytes() - read
            );
            append_round(&mut session, round);
            let (saved, bytes, batches) =
                sent_by(&host, run.round(&opened.1, &runtime_id, &session)).await;
            saved.expect("the round commits");
            assert!(
                host_window(&host, &runtime_id).start > 0,
                "that round was the checkpoint"
            );
            println!("{label}: the checkpoint's round {bytes} bytes in {batches} batches");
            let read = host.rows_read_bytes();
            opened = reopen(&host, opened).await;
            assert!(
                candidate_document(&opened.1, &runtime_id).await == Some(document(&session)),
                "the candidate reads back"
            );
            println!(
                "{label}: a restart just after the checkpoint reads {} row bytes",
                host.rows_read_bytes() - read
            );
        }
    }
}
