//! The delivery marks of a peer message on the runtime's row.
//!
//! The comms queue hands the drain a claim that holds the marks an
//! authenticated sender put on its message (what it attaches, its brief). The
//! drain takes them from the claim and the runtime keeps them on the input's
//! row, so a typed reader has them while the message is queued, after a
//! restart over the same store, and after the payload retired. A claim whose
//! sender was not established holds none, and so does its row.
//!
//! The stored row keeps them under one more key. A reader with the member
//! list of the released stored form reads past that key.

use super::*;
use crate::service_ext::SessionServiceRuntimeExt;
use meerkat_core::PeerIngressSenderAuthentication;
use meerkat_core::blob::BlobId;
use meerkat_core::comms::{PeerAttachment, PeerMessageMarks};
use meerkat_core::interaction::PeerIngressClaimTerminalOutcome as Terminal;
use meerkat_core::lifecycle::InputId;

const BOUND: Duration = Duration::from_secs(30);

/// A comms runtime that serves a fixed queue.
struct QueueRuntime {
    notify: Arc<tokio::sync::Notify>,
    queue: Arc<TestPeerIngressQueue>,
    peer_handle: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
}

#[async_trait::async_trait]
impl CommsRuntime for QueueRuntime {
    fn peer_id(&self) -> Option<PeerId> {
        Some(PeerId(uuid::Uuid::from_u128(77)))
    }

    fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
        self.notify.clone()
    }

    fn peer_interaction_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::handles::PeerInteractionHandle>> {
        Some(self.peer_handle.clone())
    }

    fn peer_request_response_authority_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::handles::PeerInteractionHandle>> {
        Some(self.peer_handle.clone())
    }

    async fn claim_classified_inbox_interaction(
        &self,
    ) -> Result<Option<PeerIngressQueueClaim>, meerkat_core::agent::CommsCapabilityError> {
        Ok(self.queue.claim())
    }
}

/// What a message attaches: one stored blob and one attachment that was left
/// out as too large.
pub(super) fn marks_with_two_attachments() -> PeerMessageMarks {
    PeerMessageMarks::default().with_attachments(vec![
        PeerAttachment::blob(
            Some("report.pdf".to_string()),
            "application/pdf",
            48_213,
            BlobId::new("sha256:report"),
        ),
        PeerAttachment::too_large(
            Some("capture.mov".to_string()),
            "video/quicktime",
            9_000_000,
            1_048_576,
        ),
    ])
}

/// The drain of `adapter`'s session takes one queued peer message whose
/// envelope carried `marks`, from a sender the transport established as
/// `authentication` says. The session has no executor, so the message stays
/// queued. Returns the input the runtime accepted it as.
pub(super) async fn accept_one_marked_message(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    authentication: PeerIngressSenderAuthentication,
    marks: PeerMessageMarks,
) -> InputId {
    accept_one_marked_message_as(
        adapter,
        session_id,
        authentication,
        marks,
        HandlingMode::Queue,
    )
    .await
}

/// [`accept_one_marked_message`] for a message its sender sent with
/// `handling_mode`.
pub(super) async fn accept_one_marked_message_as(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    authentication: PeerIngressSenderAuthentication,
    marks: PeerMessageMarks,
    handling_mode: HandlingMode,
) -> InputId {
    let peer_handle = Arc::clone(
        adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("the session's bindings")
            .peer_interaction(),
    );
    let mut message = actionable_message_candidate(1);
    message.interaction.handling_mode = handling_mode;
    let queue = TestPeerIngressQueue::new([message.clone()]);
    queue.authenticate_senders(authentication);
    queue.carry_marks(message.interaction.id, marks);
    let runtime = Arc::new(QueueRuntime {
        notify: Arc::new(tokio::sync::Notify::new()),
        queue: Arc::clone(&queue),
        peer_handle,
    });
    // The drain holds its comms runtime weakly: this function keeps it alive
    // until the claim is committed.
    let drain = spawn_authorized_test_comms_drain(
        Arc::clone(adapter),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    let accepted = tokio::time::timeout(BOUND, async {
        loop {
            if let Some(outcome) = queue.committed_outcomes().into_iter().next() {
                return outcome;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the drain commits the message's claim");
    drain.abort();
    drop(runtime);
    match accepted {
        Some(Terminal::RuntimeAccepted { input_id }) => input_id,
        other => panic!("the runtime accepts the message: {other:?}"),
    }
}

/// The row of `input_id` as the machine reads it.
pub(super) async fn row(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    input_id: &InputId,
) -> crate::input_state::StoredInputState {
    adapter
        .input_state(session_id, input_id)
        .await
        .expect("read the row")
        .expect("the accepted message has a row")
}

/// A peer message whose sender the listener verified carries two
/// attachments. Its row holds them as typed facts while it is queued, the
/// store holds them, and a second machine over the same store reads them
/// after the first one stopped.
#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn the_attachments_of_a_verified_peer_message_are_on_its_row_and_survive_a_restart() {
    let dir = tempfile::tempdir().expect("store dir");
    let store: Arc<dyn crate::store::RuntimeStore> = Arc::new(
        crate::store::sqlite::SqliteRuntimeStore::new(dir.path().join("runtime.sqlite"))
            .expect("sqlite runtime store"),
    );
    let first = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let session_id = SessionId::new();
    first
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let pin = serde_json::from_value(serde_json::json!({
        "realm": "team", "artifact_id": "statement", "revision": 19,
    }))
    .expect("an exact revision");
    let marks = marks_with_two_attachments().with_files(vec![pin]);

    let input_id = accept_one_marked_message(
        &first,
        &session_id,
        PeerIngressSenderAuthentication::SignatureVerified,
        marks.clone(),
    )
    .await;

    assert_eq!(
        row(&first, &session_id, &input_id)
            .await
            .state
            .message_marks(),
        &marks,
        "the queued message's row holds what the message attaches"
    );
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let stored = store
        .load_input_state(&runtime_id, &input_id)
        .await
        .expect("load the stored row")
        .expect("the row is stored");
    assert_eq!(
        stored.state.message_marks(),
        &marks,
        "the stored row holds what the message attaches"
    );

    // The process stops with the message queued; the store keeps its row.
    std::mem::forget(first);
    let restarted = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    restarted
        .register_session(session_id.clone())
        .await
        .expect("register the session again");
    assert_eq!(
        row(&restarted, &session_id, &input_id)
            .await
            .state
            .message_marks(),
        &marks,
        "the row holds what the message attaches after a restart"
    );
}

/// The claim of a message whose sender the transport did not establish holds
/// no marks, whatever its envelope carried, and neither does its row.
#[tokio::test]
async fn a_peer_message_whose_sender_was_not_established_has_no_marks_on_its_row() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");

    let input_id = accept_one_marked_message(
        &adapter,
        &session_id,
        PeerIngressSenderAuthentication::Unverified,
        marks_with_two_attachments(),
    )
    .await;

    assert!(
        row(&adapter, &session_id, &input_id)
            .await
            .state
            .message_marks()
            .is_empty(),
        "an unestablished sender's marks never reach the row"
    );
}

/// The member list of the runtime's stored input row as 0.9.19 released it
/// (`InputStateSerde`, crates/meerkat-runtime/src/input_state.rs lines 2650
/// to 2716 at the tag v0.9.19), with the same required and optional members.
/// Each member is read as plain data. `$strict` adds what the released form
/// does not have: a refusal of a member it does not know.
macro_rules! stored_row_as_released {
    ($name:ident $(, $strict:meta)?) => {
        #[derive(Debug, serde::Deserialize)]
        $(#[$strict])?
        // The row reads the members; only two of them are compared.
        #[allow(dead_code)]
        struct $name {
            #[serde(default)]
            authorization_audit: Option<serde_json::Value>,
            #[serde(default)]
            authority_contributors: Vec<serde_json::Value>,
            #[serde(default)]
            retained_resume: Option<serde_json::Value>,
            stored_input_state_version: u32,
            input_id: serde_json::Value,
            current_state: serde_json::Value,
            policy: Option<serde_json::Value>,
            #[serde(default)]
            runtime_semantics: Option<serde_json::Value>,
            #[serde(default)]
            directed_run_started_attribution: Option<serde_json::Value>,
            terminal_outcome: Option<serde_json::Value>,
            durability: Option<serde_json::Value>,
            idempotency_key: Option<serde_json::Value>,
            #[serde(default)]
            requester: Option<serde_json::Value>,
            #[serde(default)]
            prompt_replay_identity: Option<serde_json::Value>,
            #[serde(default)]
            external_event_replay_identity: Option<serde_json::Value>,
            #[serde(default)]
            attempt_count: u32,
            #[serde(default)]
            recovery_count: u32,
            #[serde(default)]
            history: Vec<serde_json::Value>,
            reconstruction_source: Option<serde_json::Value>,
            #[serde(default)]
            terminal_completion: Option<serde_json::Value>,
            #[serde(default)]
            terminal_completion_unavailable: bool,
            #[serde(default)]
            interaction_terminal_outbox: Option<serde_json::Value>,
            #[serde(default)]
            scoped_destination: Option<serde_json::Value>,
            #[serde(default)]
            persisted_input: Option<serde_json::Value>,
            #[serde(default)]
            stop_requeue: Option<serde_json::Value>,
            #[serde(default)]
            last_run_id: Option<serde_json::Value>,
            #[serde(default)]
            last_boundary_sequence: Option<u64>,
            #[serde(default)]
            admission_sequence: Option<u64>,
            #[serde(default)]
            recovery_lane: Option<serde_json::Value>,
            created_at: serde_json::Value,
            updated_at: serde_json::Value,
        }
    };
}

stored_row_as_released!(StoredRowAsReleased);
stored_row_as_released!(StoredRowAsReleasedButStrict, serde(deny_unknown_fields));

/// A stored row with marks differs from one without by exactly one key,
/// `message_marks`. A reader with the released form's member list reads the
/// row and passes over that key, as the released reader does: it has no
/// refusal of a member it does not know. (The same member list with such a
/// refusal accepts the row without marks, so the list is whole, and refuses
/// the row with them by naming the key.) Read again by this release, the row
/// holds the marks.
#[test]
fn a_reader_of_the_released_stored_form_reads_past_the_marks_and_this_release_keeps_them() {
    let input_id = InputId::new();
    let plain = crate::input_state::StoredInputState::new_accepted(input_id.clone());
    let mut marked = plain.clone();
    marked.state.message_marks = marks_with_two_attachments();

    let plain_row = serde_json::to_value(&plain).expect("encode the row without marks");
    let marked_row = serde_json::to_value(&marked).expect("encode the row with marks");
    let keys = |row: &serde_json::Value| -> Vec<String> {
        row.as_object()
            .expect("a stored row is a map")
            .keys()
            .cloned()
            .collect()
    };
    let added: Vec<String> = keys(&marked_row)
        .into_iter()
        .filter(|key| !keys(&plain_row).contains(key))
        .collect();
    assert_eq!(
        added,
        vec!["message_marks".to_string()],
        "the marks are stored under one more key"
    );
    assert_eq!(
        marked_row["message_marks"],
        serde_json::to_value(marks_with_two_attachments()).expect("encode the marks"),
        "the key holds the marks as they are"
    );

    let released: StoredRowAsReleased =
        serde_json::from_value(marked_row.clone()).expect("the released form reads the row");
    assert_eq!(
        released.input_id,
        serde_json::to_value(&input_id).expect("encode the input id")
    );
    assert_eq!(released.stored_input_state_version, {
        let plain: StoredRowAsReleased =
            serde_json::from_value(plain_row.clone()).expect("the released form reads the row");
        plain.stored_input_state_version
    });

    serde_json::from_value::<StoredRowAsReleasedButStrict>(plain_row)
        .expect("the member list is the released one: a strict reader of it reads an old row");
    let refusal = serde_json::from_value::<StoredRowAsReleasedButStrict>(marked_row.clone())
        .expect_err("a reader that refused unknown members would refuse the row")
        .to_string();
    assert!(
        refusal.contains("message_marks"),
        "the only member such a reader would not know: {refusal}"
    );

    let read_again: crate::input_state::StoredInputState =
        serde_json::from_value(marked_row).expect("this release reads its own row");
    assert_eq!(
        read_again.state.message_marks(),
        &marks_with_two_attachments()
    );
}
