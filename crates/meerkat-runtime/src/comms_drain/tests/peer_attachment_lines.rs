//! What the receiving agent is shown of a peer message's attachments.
//!
//! The drain derives one line for each attachment from the typed marks of
//! the message's claim and attaches the lines to the message's input as host
//! context, which the runtime shows before the message's own notice. The
//! lines are this host's, never the sender's text.
//!
//! A reference to a stored blob is checked against the blob store this host
//! has. A blob it holds is named. A blob it does not hold and a blob it
//! cannot read are shown in the same words, with no blob id, and logged in
//! the same line: the receiver learns nothing about a store it may not read.

use super::peer_message_marks::{
    accept_one_marked_message, accept_one_marked_message_as, marks_with_two_attachments, row,
};
use super::*;
use meerkat_core::PeerIngressSenderAuthentication;
use meerkat_core::blob::{BlobId, BlobPayload, BlobRef, BlobStore, BlobStoreError};
use meerkat_core::comms::{PeerAttachment, PeerMessageMarks};
use meerkat_core::types::ContentInput;
use std::sync::Mutex as StdMutex;

/// How a host's blob store answers a read of a blob it does not hold.
#[derive(Debug, Clone, Copy)]
enum OtherReads {
    /// The store does not hold the blob.
    NotFound,
    /// The store cannot be read.
    Fail,
}

/// The blob store of a receiving host. It holds `held` and answers the read
/// of any other blob as `other_reads` says.
struct HostBlobStore {
    held: Option<BlobId>,
    other_reads: OtherReads,
}

#[async_trait::async_trait]
impl BlobStore for HostBlobStore {
    async fn put_image(&self, _media_type: &str, _data: &str) -> Result<BlobRef, BlobStoreError> {
        Err(BlobStoreError::Unsupported(
            "a row's blob store takes no write".to_string(),
        ))
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        if self.held.as_ref() == Some(blob_id) {
            return Ok(BlobPayload {
                blob_id: blob_id.clone(),
                media_type: "application/pdf".to_string(),
                data: "JVBERi0=".to_string(),
            });
        }
        match self.other_reads {
            OtherReads::NotFound => Err(BlobStoreError::NotFound(blob_id.clone())),
            OtherReads::Fail => Err(BlobStoreError::ReadFailed(
                "the store's volume is gone".to_string(),
            )),
        }
    }

    async fn delete(&self, _blob_id: &BlobId) -> Result<(), BlobStoreError> {
        Err(BlobStoreError::Unsupported(
            "a row's blob store takes no delete".to_string(),
        ))
    }

    fn is_persistent(&self) -> bool {
        true
    }
}

/// A machine over its own runtime store whose blob store is `blob_store`.
fn machine_with_blob_store(blob_store: impl BlobStore + 'static) -> Arc<MeerkatMachine> {
    Arc::new(
        MeerkatMachine::persistent(
            Arc::new(crate::store::InMemoryRuntimeStore::new()),
            Arc::new(blob_store),
        )
        .expect("persistent machine"),
    )
}

/// The first line of the host context: whose statement the lines are, and
/// that a name in them is the sender's word.
const HEAD_LINE: &str = "Attachments of the peer message that follows, stated by this host (a name in quotes is the sender's own word):";

/// A blob store that holds `held` as a large blob and counts every read of
/// a blob whole. Asked for a blob within a size, it answers that `held` is
/// larger without reading it, as a store on disk does from the file's size.
struct LargeBlobStore {
    held: BlobId,
    whole_reads: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl BlobStore for LargeBlobStore {
    async fn put_image(&self, _media_type: &str, _data: &str) -> Result<BlobRef, BlobStoreError> {
        Err(BlobStoreError::Unsupported(
            "a row's blob store takes no write".to_string(),
        ))
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        self.whole_reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if &self.held == blob_id {
            return Ok(BlobPayload {
                blob_id: blob_id.clone(),
                media_type: "application/pdf".to_string(),
                data: "JVBERi0=".to_string(),
            });
        }
        Err(BlobStoreError::NotFound(blob_id.clone()))
    }

    async fn get_with_encoded_limit(
        &self,
        blob_id: &BlobId,
        max_encoded_bytes: usize,
    ) -> Result<BlobPayload, BlobStoreError> {
        if &self.held == blob_id {
            return Err(BlobStoreError::ReadLimitExceeded {
                blob_id: blob_id.clone(),
                max_encoded_bytes,
                actual_encoded_bytes: None,
            });
        }
        Err(BlobStoreError::NotFound(blob_id.clone()))
    }

    async fn delete(&self, _blob_id: &BlobId) -> Result<(), BlobStoreError> {
        Err(BlobStoreError::Unsupported(
            "a row's blob store takes no delete".to_string(),
        ))
    }

    fn is_persistent(&self) -> bool {
        true
    }
}

/// The host context the runtime shows before the message's own notice: the
/// text entries its input carries.
fn shown_before_the_message(row: &crate::input_state::StoredInputState) -> Vec<String> {
    let Some(crate::input::Input::Peer(peer)) = row.state.persisted_input.as_ref() else {
        panic!("the queued message keeps its peer input");
    };
    peer.injected_context
        .iter()
        .map(|entry| match entry {
            ContentInput::Text(text) => text.clone(),
            ContentInput::Blocks(_) => panic!("the host's attachment lines are text"),
        })
        .collect()
}

/// `adapter`'s session takes the verified peer message with two attachments
/// (a stored blob and one left out as too large) and returns what the host
/// shows before it.
async fn shown_for_the_two_attachments(adapter: &Arc<MeerkatMachine>) -> Vec<String> {
    shown_for(adapter, marks_with_two_attachments()).await
}

/// `adapter`'s session takes a verified peer message with `marks` and
/// returns what the host shows before it.
async fn shown_for(adapter: &Arc<MeerkatMachine>, marks: PeerMessageMarks) -> Vec<String> {
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let input_id = accept_one_marked_message(
        adapter,
        &session_id,
        PeerIngressSenderAuthentication::SignatureVerified,
        marks,
    )
    .await;
    shown_before_the_message(&row(adapter, &session_id, &input_id).await)
}

/// The marks of a message that references each of `blobs`, by the name
/// given, as a document of five bytes.
fn marks_referencing(blobs: &[(&str, &BlobId)]) -> PeerMessageMarks {
    PeerMessageMarks::default().with_attachments(
        blobs
            .iter()
            .map(|(name, blob_id)| {
                PeerAttachment::blob(
                    Some((*name).to_string()),
                    "application/pdf",
                    5,
                    (*blob_id).clone(),
                )
            })
            .collect(),
    )
}

/// The line of a referenced document named `name`: with the id of the blob
/// the host's store holds, or as not readable here.
fn reference_line(name: &str, held: Option<&BlobId>) -> String {
    match held {
        Some(blob_id) => format!(
            "[attachment: \"{name}\", application/pdf, 5 bytes, stored as blob {}]",
            blob_id.as_str()
        ),
        None => format!("[attachment: \"{name}\", application/pdf, 5 bytes, not readable here]"),
    }
}

/// A blob id of the canonical form that no store of a row has written.
fn canonical_blob_id(pair_of_hex_digits: &str) -> BlobId {
    BlobId::new(format!("sha256:{}", pair_of_hex_digits.repeat(32)))
}

/// The check against the stores a host really has: the disk store and the
/// memory store.
///
/// Each names a blob it holds, also an empty one, and shows a blob it does
/// not hold as not readable here. On disk, a small file that is not a
/// stored blob is read, does not parse, and is not readable here. A file
/// over 64 KiB that is not a stored blob is named: the store answers for a
/// file of that size from its size alone, without reading it. The host says
/// whether its store holds a blob of that id; it does not vouch for what
/// the blob holds.
#[tokio::test]
async fn the_disk_store_and_the_memory_store_answer_whether_they_hold_a_blob() {
    let absent = canonical_blob_id("ab");

    let root = tempfile::tempdir().expect("blob root");
    let disk = meerkat_store::FsBlobStore::new(root.path().to_path_buf());
    let held = disk
        .put_image("application/pdf", "JVBERi0=")
        .await
        .expect("the disk store takes a blob")
        .blob_id;
    let empty = disk
        .put_image("application/pdf", "")
        .await
        .expect("the disk store takes an empty blob")
        .blob_id;
    let small_file = canonical_blob_id("cd");
    let large_file = canonical_blob_id("ef");
    for (blob_id, bytes) in [
        (&small_file, b"{not a stored blob".to_vec()),
        (&large_file, vec![b'x'; 64 * 1024 + 2]),
    ] {
        let key = blob_id.as_str().trim_start_matches("sha256:");
        let shard = root.path().join(&key[..2]);
        std::fs::create_dir_all(&shard).expect("the shard directory");
        std::fs::write(shard.join(format!("{key}.json")), bytes)
            .expect("a file at a blob's place that is not a stored blob");
    }

    let shown = shown_for(
        &machine_with_blob_store(disk),
        marks_referencing(&[
            ("held.pdf", &held),
            ("empty.pdf", &empty),
            ("absent.pdf", &absent),
            ("small-file.pdf", &small_file),
            ("large-file.pdf", &large_file),
        ]),
    )
    .await;
    assert_eq!(
        shown,
        vec![
            [
                HEAD_LINE.to_string(),
                reference_line("held.pdf", Some(&held)),
                reference_line("empty.pdf", Some(&empty)),
                reference_line("absent.pdf", None),
                reference_line("small-file.pdf", None),
                reference_line("large-file.pdf", Some(&large_file)),
            ]
            .join("\n")
        ],
        "the disk store"
    );

    let memory = meerkat_store::MemoryBlobStore::new();
    let held = memory
        .put_image("application/pdf", "JVBERi0=")
        .await
        .expect("the memory store takes a blob")
        .blob_id;
    let empty = memory
        .put_image("application/pdf", "")
        .await
        .expect("the memory store takes an empty blob")
        .blob_id;

    let shown = shown_for(
        &machine_with_blob_store(memory),
        marks_referencing(&[
            ("held.pdf", &held),
            ("empty.pdf", &empty),
            ("absent.pdf", &absent),
        ]),
    )
    .await;
    assert_eq!(
        shown,
        vec![
            [
                HEAD_LINE.to_string(),
                reference_line("held.pdf", Some(&held)),
                reference_line("empty.pdf", Some(&empty)),
                reference_line("absent.pdf", None),
            ]
            .join("\n")
        ],
        "the memory store"
    );
}

const LEFT_OUT_LINE: &str = "[attachment left out, too large: \"capture.mov\", video/quicktime, 9000000 bytes; a message to you carries at most 1048576 bytes]";

/// The receiving agent is shown one line for each attachment, before the
/// message, as host context: the blob this host holds is named, and the
/// attachment that was left out is shown with its size and the limit.
#[tokio::test]
async fn the_receiving_agent_is_shown_one_line_for_each_attachment_before_the_message() {
    let adapter = machine_with_blob_store(HostBlobStore {
        held: Some(BlobId::new("sha256:report")),
        other_reads: OtherReads::NotFound,
    });

    let shown = shown_for_the_two_attachments(&adapter).await;

    assert_eq!(
        shown,
        vec![format!(
            "{HEAD_LINE}\n\
             [attachment: \"report.pdf\", application/pdf, 48213 bytes, stored as blob sha256:report]\n\
             {LEFT_OUT_LINE}"
        )]
    );
}

/// The host asks its store for a referenced blob within a size of nothing,
/// and never for the blob whole. A store that knows what it holds without
/// reading it, as the stand-in here does, is so never made to read a blob
/// at a sender's word. What a real store then reads is its own answer to
/// that ask (the row of the disk store and the memory store).
#[tokio::test]
async fn the_host_asks_its_store_for_a_blob_within_no_size_and_never_for_it_whole() {
    let whole_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let adapter = machine_with_blob_store(LargeBlobStore {
        held: BlobId::new("sha256:report"),
        whole_reads: Arc::clone(&whole_reads),
    });

    let shown = shown_for_the_two_attachments(&adapter).await;

    assert_eq!(
        whole_reads.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the host asked for no blob whole"
    );
    assert!(
        shown.iter().any(|text| text.contains(
            "[attachment: \"report.pdf\", application/pdf, 48213 bytes, stored as blob sha256:report]"
        )),
        "the blob the host holds is named: {shown:?}"
    );
}

/// A message without marks is shown with no host context of this kind.
#[tokio::test]
async fn a_peer_message_without_attachments_is_shown_with_no_attachment_lines() {
    let adapter = machine_with_blob_store(HostBlobStore {
        held: None,
        other_reads: OtherReads::NotFound,
    });
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");

    let input_id = accept_one_marked_message(
        &adapter,
        &session_id,
        PeerIngressSenderAuthentication::SignatureVerified,
        meerkat_core::comms::PeerMessageMarks::default(),
    )
    .await;

    assert_eq!(
        shown_before_the_message(&row(&adapter, &session_id, &input_id).await),
        Vec::<String>::new()
    );
}

/// A steered message that names attachments is accepted as any steered
/// message is, its row holds them as typed facts, and no line is shown: the
/// runtime refuses host context on a steered peer input, so the host
/// attaches none.
#[tokio::test]
async fn a_steered_message_keeps_its_attachments_on_its_row_and_is_shown_no_lines() {
    let adapter = machine_with_blob_store(HostBlobStore {
        held: Some(BlobId::new("sha256:report")),
        other_reads: OtherReads::NotFound,
    });
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");

    let input_id = accept_one_marked_message_as(
        &adapter,
        &session_id,
        PeerIngressSenderAuthentication::SignatureVerified,
        marks_with_two_attachments(),
        HandlingMode::Steer,
    )
    .await;

    let row = row(&adapter, &session_id, &input_id).await;
    assert_eq!(row.state.message_marks(), &marks_with_two_attachments());
    assert_eq!(shown_before_the_message(&row), Vec::<String>::new());
}

/// A writer that keeps what a subscriber prints.
#[derive(Clone)]
struct SharedBuf(Arc<StdMutex<Vec<u8>>>);

impl std::io::Write for SharedBuf {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("log buffer lock")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Capture this thread's log lines from debug upward, without their times.
pub(super) fn capture_logs() -> (
    Arc<StdMutex<Vec<u8>>>,
    (tracing::subscriber::DefaultGuard, tracing::Dispatch),
) {
    let buf = Arc::new(StdMutex::new(Vec::new()));
    let subscriber = |writer_buf: SharedBuf| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .without_time()
            .with_writer(move || writer_buf.clone())
            .finish()
    };
    // Keep a second subscriber of the same type registered through capture,
    // including when another thread reaches a shared callsite without one.
    let anchor = tracing::Dispatch::new(subscriber(SharedBuf(Arc::new(StdMutex::new(Vec::new())))));
    let guard = tracing::subscriber::set_default(subscriber(SharedBuf(Arc::clone(&buf))));
    (buf, (guard, anchor))
}

/// The captured log lines that speak of a peer attachment.
fn attachment_log_lines(buf: &Arc<StdMutex<Vec<u8>>>) -> Vec<String> {
    String::from_utf8(buf.lock().expect("log buffer lock").clone())
        .expect("captured logs are utf8")
        .lines()
        .filter(|line| line.contains("peer attachment"))
        .map(str::to_string)
        .collect()
}

#[test]
fn debug_capture_survives_registration_on_an_unsubscribed_thread() {
    fn emit(origin: &str) {
        tracing::debug!(origin, "peer attachment capture control");
    }

    let (buf, _capture) = capture_logs();
    std::thread::spawn(|| {
        tracing::dispatcher::with_default(&tracing::Dispatch::none(), || {
            emit("outside capture");
            tracing::callsite::rebuild_interest_cache();
        });
    })
    .join()
    .expect("the unsubscribed emitter ends");
    emit("inside capture");
    let logged = attachment_log_lines(&buf);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].contains("inside capture"), "{logged:?}");
    assert!(!logged[0].contains("outside capture"), "{logged:?}");
}

/// A blob this host's store does not hold, a blob its store cannot read, a
/// host whose blob store is unavailable and a host with no blob store at all
/// show the receiving agent the same line, which names no blob id, and write
/// the same log line. The line of the attachment that was left out does not
/// depend on any store.
#[tokio::test]
async fn a_blob_this_host_does_not_hold_and_one_it_cannot_read_are_shown_and_logged_alike() {
    let hosts: Vec<(&str, Arc<MeerkatMachine>)> = vec![
        (
            "the store does not hold the blob",
            machine_with_blob_store(HostBlobStore {
                held: None,
                other_reads: OtherReads::NotFound,
            }),
        ),
        (
            "the store cannot be read",
            machine_with_blob_store(HostBlobStore {
                held: None,
                other_reads: OtherReads::Fail,
            }),
        ),
        (
            "the blob store is unavailable",
            Arc::new(
                MeerkatMachine::persistent_without_blobs(Arc::new(
                    crate::store::InMemoryRuntimeStore::new(),
                ))
                .expect("persistent machine"),
            ),
        ),
        (
            "the host has no blob store",
            Arc::new(MeerkatMachine::ephemeral()),
        ),
    ];

    let mut seen: Vec<(&str, Vec<String>, Vec<String>)> = Vec::new();
    for (case, adapter) in &hosts {
        let (logs, guard) = capture_logs();
        let shown = shown_for_the_two_attachments(adapter).await;
        drop(guard);
        seen.push((case, shown, attachment_log_lines(&logs)));
    }

    let (_, first_shown, first_logged) = &seen[0];
    assert_eq!(
        first_shown,
        &vec![format!(
            "{HEAD_LINE}\n\
             [attachment: \"report.pdf\", application/pdf, 48213 bytes, not readable here]\n\
             {LEFT_OUT_LINE}"
        )],
        "{}",
        seen[0].0
    );
    assert_eq!(
        first_logged.len(),
        1,
        "one log line for the one blob that is not readable: {first_logged:?}"
    );
    assert!(
        !first_logged[0].contains("sha256:report"),
        "the log line names no blob id: {first_logged:?}"
    );
    for (case, shown, logged) in &seen[1..] {
        assert_eq!(shown, first_shown, "shown alike: {case}");
        assert_eq!(logged, first_logged, "logged alike: {case}");
    }
}

#[tokio::test]
async fn the_drain_rechecks_current_rights_and_shows_only_receiver_metadata() {
    use meerkat_core::artifact::{FileRevision, FileRight};
    use meerkat_core::comms::{PeerFileAccess, PeerFileMetadata, PeerFileRefusal, PeerId};

    struct Host {
        revoked: bool,
    }

    #[async_trait::async_trait]
    impl PeerFileAccess for Host {
        async fn stat(
            &self,
            peer: &PeerId,
            file: &FileRevision,
        ) -> Result<PeerFileMetadata, PeerFileRefusal> {
            let recipient = *peer == PeerId(uuid::Uuid::from_u128(77));
            if self.revoked && recipient || file.revision.get() != 4 {
                return Err(PeerFileRefusal::NotReadable);
            }
            Ok(PeerFileMetadata {
                filename: "private.csv".into(),
                media_type: "text/csv".into(),
                size_bytes: 100 << 20,
                rights: if recipient {
                    vec![FileRight::Read]
                } else {
                    vec![FileRight::Read, FileRight::Reshare]
                },
            })
        }
    }

    let pin: FileRevision = serde_json::from_value(serde_json::json!({
        "realm": "team", "artifact_id": "report", "revision": 4
    }))
    .unwrap();
    let marks = PeerMessageMarks::default().with_files(vec![pin.clone()]);
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::new(
            crate::store::InMemoryRuntimeStore::new(),
        ))
        .unwrap(),
    );
    for (revoked, auth, shown) in [
        (false, PeerIngressSenderAuthentication::InProcess, true),
        (true, PeerIngressSenderAuthentication::InProcess, false),
        (
            false,
            PeerIngressSenderAuthentication::SignatureVerified,
            false,
        ),
    ] {
        let host: Arc<dyn PeerFileAccess> = Arc::new(Host { revoked });
        machine.set_peer_file_access(Arc::downgrade(&host));
        let session = SessionId::new();
        machine.register_session(session.clone()).await.unwrap();
        let id = accept_one_marked_message(&machine, &session, auth, marks.clone()).await;
        let accepted = row(&machine, &session, &id).await;
        let lines = shown_before_the_message(&accepted);
        if shown {
            assert_eq!(lines.len(), 1);
            let projection: serde_json::Value = serde_json::from_str(
                lines[0]
                    .strip_prefix("Peer file (untrusted labels): ")
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                projection,
                serde_json::json!({
                    "file":pin, "metadata": {
                        "filename":"private.csv", "media_type":"text/csv", "size_bytes":104857600, "rights":["read"]
                    }
                })
            );
        } else {
            assert_eq!(lines, ["[required peer file unavailable]"]);
        }
    }
}
