//! Saves of a long session over a host that declares segmented session
//! documents ([`SessionDocumentLayout::Segmented`]): a save sends the host
//! what it changed, not the document; every restart reads the documents back
//! byte for byte; and a host that declares nothing keeps the whole form.

use meerkat_core::Session;
use meerkat_core::host_store::{HostStore, SessionDocumentLayout};
use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;
use meerkat_core::lifecycle::{RunBoundaryReceipt, RunId};
use meerkat_core::types::{Message, UserMessage};

use super::*;
use crate::store::{
    PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalPromotion,
    PreparedWholeBlobProvisionalTail, SerializedSessionSnapshot, WholeBlobProvisionalTailAuthority,
    WholeBlobStoreAuthority,
};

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
// until the realm is reopened, as after any refused batch, and the reopen
// reads the documents of the last save that landed.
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
        "the runtime refuses until the realm is reopened"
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
    let form = stored_form(&opener.host, &LogicalRuntimeId::new(key));
    assert!(
        form.session_manifest && form.candidate_manifest && form.segments > 0,
        "the check's documents are on the host as segments: {form:?}"
    );
    assert!(!form.whole_session && !form.whole_candidate, "{form:?}");
}
