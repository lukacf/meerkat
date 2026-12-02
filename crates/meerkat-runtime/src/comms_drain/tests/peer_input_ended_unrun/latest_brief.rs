//! A brief at the receiving session: a peer message its sender marked as its
//! latest word on a topic takes the place of the same sender's earlier brief
//! on that topic while that one is unread.
//!
//! The mark is what the transport carried beside the item; the queue claim
//! keeps it only for a sender whose authentication is established. The drain
//! keys the input by that sender and the topic, and the machine's admission
//! decides the supersede. The rows read the session's inputs as typed rows
//! without content: the replaced brief is still there, ended as superseded
//! by the one that replaced it.

use super::*;
use meerkat_core::PeerIngressSenderAuthentication;
use meerkat_core::comms::{PeerBrief, PeerBriefTopic, PeerMessageMarks};

fn brief(topic: &str) -> PeerMessageMarks {
    PeerMessageMarks::default().with_brief(PeerBrief::new(
        PeerBriefTopic::parse(topic).expect("a topic"),
    ))
}

/// One message from `sender` queued behind the current ones, with the marks
/// the transport carried beside it, if any. Its interaction id.
fn deliver(
    runtime: &AnsweringRuntime,
    sender: PeerId,
    label: &str,
    marks: Option<PeerMessageMarks>,
) -> InteractionId {
    let id = InteractionId(Uuid::new_v4());
    if let Some(marks) = marks {
        runtime.queue.carry_marks(id, marks);
    }
    runtime.queue.push(message_under(id, sender, label));
    runtime.notify.notify_one();
    id
}

/// The session's inputs in the order they were admitted, as typed rows
/// without content: the phase of each and, for one that ended superseded,
/// the place in this list of the input that took its place.
async fn inputs_in_order(adapter: &Arc<MeerkatMachine>, session_id: &SessionId) -> Vec<String> {
    let read =
        <MeerkatMachine as crate::service_ext::SessionServiceRuntimeExt>::list_session_inputs(
            adapter,
            session_id,
            crate::session_inputs::SESSION_INPUTS_ENDED_TAIL_MAX,
        )
        .await
        .expect("the session's inputs are read");
    let mut rows: Vec<_> = read
        .waiting
        .into_iter()
        .chain(read.running)
        .chain(read.ended_tail)
        .collect();
    rows.sort_by_key(|row| row.admission_sequence);
    let place = |input_id: &meerkat_core::lifecycle::InputId| {
        rows.iter()
            .position(|row| &row.input_id == input_id)
            .map_or_else(|| "an input not listed".to_string(), |at| format!("#{at}"))
    };
    rows.iter()
        .map(|row| match &row.terminal_outcome {
            Some(crate::input_state::InputTerminalOutcome::Superseded { superseded_by }) => {
                format!("{:?} by {}", row.phase, place(superseded_by))
            }
            Some(other) => format!("{:?} ({other:?})", row.phase),
            None => format!("{:?}", row.phase),
        })
        .collect()
}

async fn idle_session_and_runtime(
    authentication: PeerIngressSenderAuthentication,
) -> (
    Arc<MeerkatMachine>,
    SessionId,
    Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
    Arc<AnsweringRuntime>,
    tokio::task::JoinHandle<()>,
) {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let handle = peer_handle(&adapter, &session_id).await;
    let runtime = AnsweringRuntime::new([], handle.clone());
    runtime.queue.authenticate_senders(authentication);
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    (adapter, session_id, handle, runtime, drain)
}

/// THE LATEST BRIEF TAKES THE PLACE OF AN UNREAD ONE. An authenticated
/// sender's second brief on a topic arrives while its first is still queued.
///
/// - The first ends superseded by the second and stays readable as ended;
///   it is not answered to its sender, and nothing stays owed for it.
/// - Another sender's brief on the same topic replaces nothing and is not
///   replaced: a key names its sender.
/// - The same sender's brief on another topic, and its message without a
///   mark, replace nothing.
/// - The retire that follows ends the four that are still queued, each
///   answered once; the replaced brief is answered to nobody.
#[tokio::test]
async fn a_later_brief_takes_the_place_of_the_same_senders_unread_brief_on_the_topic() {
    for authentication in [
        PeerIngressSenderAuthentication::SignatureVerified,
        PeerIngressSenderAuthentication::InProcess,
    ] {
        let (adapter, session_id, handle, runtime, drain) =
            idle_session_and_runtime(authentication).await;
        let (one, other) = (PeerId::new(), PeerId::new());

        let first = deliver(&runtime, one, "one", Some(brief("status")));
        let second = deliver(&runtime, one, "one", Some(brief("status")));
        let of_the_other = deliver(&runtime, other, "other", Some(brief("status")));
        let another_topic = deliver(&runtime, one, "one", Some(brief("plan")));
        let unmarked = deliver(&runtime, one, "one", None);
        until("the drain admitted the five inputs", async || {
            admitted_inputs(&adapter, &session_id).await == 5
        })
        .await;

        assert_eq!(
            (
                inputs_in_order(&adapter, &session_id).await,
                handle.end_answer_owed(meerkat_core::PeerCorrelationId::from_uuid(first.0)),
                runtime.answers(),
            ),
            (
                vec![
                    "Superseded by #1".to_string(),
                    "Queued".to_string(),
                    "Queued".to_string(),
                    "Queued".to_string(),
                    "Queued".to_string(),
                ],
                None,
                Vec::new(),
            ),
            "{authentication:?}: (the inputs in admission order, the answer owed for the \
             replaced brief, answers sent)"
        );

        // What each input replaced and what took its place, by typed ids.
        let ids = input_ids_in_order(&adapter, &session_id).await;
        let cause = async |at: usize| {
            <MeerkatMachine as crate::service_ext::SessionServiceRuntimeExt>::session_input_cause(
                &adapter,
                &session_id,
                &ids[at],
            )
            .await
            .expect("the cause is read")
            .expect("the session holds the input's row")
        };
        let (replaced, latest, of_another_sender) =
            (cause(0).await, cause(1).await, cause(2).await);
        assert_eq!(
            (
                (replaced.replaces, replaced.replaced_by),
                (latest.replaces, latest.replaced_by),
                (of_another_sender.replaces, of_another_sender.replaced_by),
                latest.replaces_is_complete,
                latest.answers,
            ),
            (
                (Vec::new(), Some(ids[1].clone())),
                (vec![ids[0].clone()], None),
                (Vec::new(), None),
                true,
                None,
            ),
            "{authentication:?}: (the replaced brief's cause, the latest one's, another \
             sender's, whether the latest one's is complete, what it answers)"
        );

        let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
        let retired = crate::traits::RuntimeControlPlane::retire(adapter.as_ref(), &runtime_id)
            .await
            .expect("retire");
        assert_eq!(retired.inputs_abandoned, 4, "{authentication:?}");
        until("the four answers were sent", async || {
            runtime.answers().len() == 4
        })
        .await;
        let mut answered: Vec<InteractionId> = runtime
            .answers()
            .into_iter()
            .map(|(interaction, _, _)| interaction)
            .collect();
        answered.sort_by_key(|interaction| interaction.0);
        let mut still_queued = vec![second, of_the_other, another_topic, unmarked];
        still_queued.sort_by_key(|interaction| interaction.0);
        assert_eq!(
            answered, still_queued,
            "{authentication:?}: the replaced brief is answered to nobody"
        );
        drain.abort();
    }
}

/// A SENDER THAT IS NOT AUTHENTICATED HAS NO MARK AND SO NO KEY. The same
/// two briefs arrive through a transport that established no sender: the
/// claim keeps no mark, and both messages stay queued as ordinary messages.
#[tokio::test]
async fn two_briefs_of_a_sender_that_is_not_authenticated_both_arrive() {
    let (adapter, session_id, _handle, runtime, drain) =
        idle_session_and_runtime(PeerIngressSenderAuthentication::Unverified).await;
    let sender = PeerId::new();

    deliver(&runtime, sender, "one", Some(brief("status")));
    deliver(&runtime, sender, "one", Some(brief("status")));
    until("the drain admitted both inputs", async || {
        admitted_inputs(&adapter, &session_id).await == 2
    })
    .await;

    assert_eq!(
        inputs_in_order(&adapter, &session_id).await,
        vec!["Queued".to_string(), "Queued".to_string()]
    );
    drain.abort();
}

/// A BRIEF A RUN HAS TAKEN IS NOT REPLACED. A run takes the first brief and
/// holds it; the same sender's second brief on the topic arrives. The first
/// stays with its run and the second waits behind it: neither ends.
#[tokio::test]
async fn a_brief_a_run_has_taken_is_not_replaced_by_a_later_one() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let taken = Arc::new(std::sync::Mutex::new(0));
    adapter
        .register_session_with_executor(
            session_id.clone(),
            Box::new(HoldingExecutor {
                gate: Arc::clone(&gate),
                taken: Arc::clone(&taken),
            }),
        )
        .await
        .expect("register the session with its executor");
    let handle = peer_handle(&adapter, &session_id).await;
    let runtime = AnsweringRuntime::new([], handle.clone());
    runtime
        .queue
        .authenticate_senders(PeerIngressSenderAuthentication::SignatureVerified);
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    let sender = PeerId::new();

    deliver(&runtime, sender, "one", Some(brief("status")));
    until("a run took the first brief", async || {
        *taken.lock().expect("taken mutex") == 1
    })
    .await;
    deliver(&runtime, sender, "one", Some(brief("status")));
    until("the drain admitted the second brief", async || {
        admitted_inputs(&adapter, &session_id).await == 2
    })
    .await;

    let rows = inputs_in_order(&adapter, &session_id).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows.iter().all(|row| !row.starts_with("Superseded")),
        "neither brief ended superseded: {rows:?}"
    );
    assert_eq!(rows[1], "Queued", "{rows:?}");
    assert_eq!(runtime.answers(), Vec::new());
    gate.close();
    drain.abort();
}

/// The ids of the session's inputs in the order they were admitted.
async fn input_ids_in_order(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Vec<meerkat_core::lifecycle::InputId> {
    let read =
        <MeerkatMachine as crate::service_ext::SessionServiceRuntimeExt>::list_session_inputs(
            adapter,
            session_id,
            crate::session_inputs::SESSION_INPUTS_ENDED_TAIL_MAX,
        )
        .await
        .expect("the session's inputs are read");
    let mut rows: Vec<_> = read
        .waiting
        .into_iter()
        .chain(read.running)
        .chain(read.ended_tail)
        .collect();
    rows.sort_by_key(|row| row.admission_sequence);
    rows.into_iter().map(|row| row.input_id).collect()
}

/// WHAT A MESSAGE ANSWERS. A peer message that names the delivery it
/// answers (its sender's signed `in_reply_to`) is read back with that id as
/// what it answers; it replaced nothing. An input the session does not hold
/// has no cause.
#[tokio::test]
async fn the_cause_of_a_reply_names_the_delivery_it_answers() {
    let (adapter, session_id, _handle, runtime, drain) =
        idle_session_and_runtime(PeerIngressSenderAuthentication::SignatureVerified).await;
    let answered = InteractionId(Uuid::new_v4());
    let mut reply = message_under(InteractionId(Uuid::new_v4()), PeerId::new(), "one");
    reply.interaction.content = InteractionContent::Message {
        body: "from one".to_string(),
        blocks: None,
        in_reply_to: Some(answered),
    };
    runtime.queue.push(reply);
    runtime.notify.notify_one();
    until("the drain admitted the reply", async || {
        admitted_inputs(&adapter, &session_id).await == 1
    })
    .await;

    let ids = input_ids_in_order(&adapter, &session_id).await;
    let cause =
        <MeerkatMachine as crate::service_ext::SessionServiceRuntimeExt>::session_input_cause(
            &adapter,
            &session_id,
            &ids[0],
        )
        .await
        .expect("the cause is read")
        .expect("the session holds the input's row");
    assert_eq!(
        (cause.answers, cause.replaces, cause.replaced_by),
        (Some(answered), Vec::new(), None)
    );

    let unknown = meerkat_core::lifecycle::InputId::new();
    assert_eq!(
        <MeerkatMachine as crate::service_ext::SessionServiceRuntimeExt>::session_input_cause(
            &adapter,
            &session_id,
            &unknown,
        )
        .await
        .expect("the cause is read"),
        None
    );
    drain.abort();
}

fn brief_with(topic: &str, attached: &str) -> PeerMessageMarks {
    brief(topic).with_attachments(vec![meerkat_core::comms::PeerAttachment::too_large(
        Some(attached.to_string()),
        "application/pdf",
        7_000_000,
        1_048_576,
    )])
}

/// The host context held to show before the peer message of `row`: the text
/// entries its input carries, the attachment lines among them.
fn held_to_show_before(row: &crate::input_state::StoredInputState) -> Vec<String> {
    let Some(crate::input::Input::Peer(peer)) = row.state.persisted_input.as_ref() else {
        return Vec::new();
    };
    peer.injected_context
        .iter()
        .filter_map(|entry| match entry {
            meerkat_core::types::ContentInput::Text(text) => Some(text.clone()),
            meerkat_core::types::ContentInput::Blocks(_) => None,
        })
        .collect()
}

/// A BRIEF THAT CARRIES ATTACHMENTS. An authenticated sender's two briefs on
/// one topic each attach a file; the second arrives while the first is still
/// queued. One read of the claim's marks gives the drain both the key and
/// the attachment lines.
///
/// - The key is the sender and the topic alone: the two briefs attach
///   different files and the later one still takes the earlier one's place.
/// - What waits for a run is the later brief alone, and the lines held to
///   show before it are its own: the earlier brief's file is named in none
///   of them.
/// - Each row keeps the marks its message carried, the replaced one as an
///   ended row.
#[tokio::test]
async fn a_later_brief_with_attachments_takes_the_place_of_the_earlier_one_and_only_its_lines_wait()
{
    let (adapter, session_id, _handle, runtime, drain) =
        idle_session_and_runtime(PeerIngressSenderAuthentication::SignatureVerified).await;
    let one = PeerId::new();

    deliver(
        &runtime,
        one,
        "one",
        Some(brief_with("report", "first.pdf")),
    );
    deliver(
        &runtime,
        one,
        "one",
        Some(brief_with("report", "second.pdf")),
    );
    until("the drain admitted the two inputs", async || {
        admitted_inputs(&adapter, &session_id).await == 2
    })
    .await;

    assert_eq!(
        inputs_in_order(&adapter, &session_id).await,
        vec!["Superseded by #1".to_string(), "Queued".to_string()]
    );

    let ids = input_ids_in_order(&adapter, &session_id).await;
    let row = async |at: usize| {
        <MeerkatMachine as crate::service_ext::SessionServiceRuntimeExt>::input_state(
            &adapter,
            &session_id,
            &ids[at],
        )
        .await
        .expect("the input's row is read")
        .expect("the session holds the input's row")
    };
    let (replaced, latest) = (row(0).await, row(1).await);
    assert_eq!(
        (replaced.state.message_marks(), latest.state.message_marks()),
        (
            &brief_with("report", "first.pdf"),
            &brief_with("report", "second.pdf")
        ),
        "(the replaced brief's marks, the latest one's)"
    );

    let read =
        <MeerkatMachine as crate::service_ext::SessionServiceRuntimeExt>::list_session_inputs(
            &adapter,
            &session_id,
            crate::session_inputs::SESSION_INPUTS_ENDED_TAIL_MAX,
        )
        .await
        .expect("the session's inputs are read");
    let waiting: Vec<_> = read
        .waiting
        .iter()
        .map(|row| row.input_id.clone())
        .collect();
    assert_eq!(
        waiting,
        vec![ids[1].clone()],
        "the later brief alone waits for a run"
    );
    let lines = held_to_show_before(&latest);
    assert!(
        lines.iter().any(|line| line.contains("second.pdf")),
        "the later brief's attachment is named before it: {lines:?}"
    );
    assert!(
        lines.iter().all(|line| !line.contains("first.pdf")),
        "the replaced brief's attachment is named nowhere before it: {lines:?}"
    );
    drain.abort();
}
