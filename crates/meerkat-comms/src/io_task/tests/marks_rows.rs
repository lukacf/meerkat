//! The delivery marks of a peer message over a socket: a receiver that
//! authenticates its peers reads them from the verified frame into the queue
//! entry and the claim, and names what it took on the acknowledgement; a
//! listener that does not authenticate reads none; a frame whose marks do
//! not read, or that lost them, is handled as the rows below state.

use super::*;
use crate::signed_extras::SignedKindExtras;
use crate::transport::codec::test_frames::{frame_bytes, message_kind, signed_map, text};
use ciborium::value::Value;
use meerkat_core::comms::{PeerAttachment, PeerBrief, PeerBriefTopic};

fn both_marks() -> PeerMessageMarks {
    PeerMessageMarks::default()
        .with_brief(PeerBrief::new(
            PeerBriefTopic::parse("status").expect("a topic"),
        ))
        .with_attachments(vec![PeerAttachment::too_large(
            Some("report.pdf".to_string()),
            "application/pdf",
            7_000_000,
            1_048_576,
        )])
}

fn message(body: &str) -> MessageKind {
    MessageKind::Message {
        objective_id: None,
        content_taint: None,
        blocks: None,
        body: body.to_string(),
        handling_mode: None,
        in_reply_to: None,
    }
}

fn length_prefixed(payload: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(payload.len())
        .expect("frame length fits")
        .to_be_bytes()
        .to_vec();
    bytes.extend_from_slice(payload);
    bytes
}

/// The frame a sender of this build writes for `kind` with `marks`.
fn marked_frame(
    sender: &Keypair,
    to: PubKey,
    kind: MessageKind,
    marks: PeerMessageMarks,
) -> EnvelopeFrame {
    SignedKindExtras::marks(marks)
        .frame(
            Envelope {
                id: Uuid::new_v4(),
                from: sender.public_key(),
                to,
                kind,
                sig: Signature::new([0u8; 64]),
            },
            Some(sender),
        )
        .expect("the marks ride a peer message")
}

/// What the receiver's next queue entry and the claim built from it hold,
/// then the candidate the runtime finalizes from that claim.
struct Claimed {
    entry_marks: PeerMessageMarks,
    claim_marks: PeerMessageMarks,
    candidate: meerkat_core::interaction::PeerInputCandidate,
}

fn spawn_claim_marks(
    inbox: Arc<Inbox>,
    finalizer: meerkat_runtime::TestPeerIngressRuntimeFinalizer,
) -> tokio::task::JoinHandle<Claimed> {
    tokio::spawn(async move {
        let claimed = loop {
            if let Some(claimed) = inbox.try_claim_one_classified() {
                break claimed;
            }
            tokio::task::yield_now().await;
        };
        let entry_marks = claimed.entry.message_marks.clone();
        let claim = crate::runtime::comms_runtime::test_peer_ingress_queue_claim(claimed);
        let claim_marks = claim.message_marks().clone();
        let candidate = finalizer
            .finalize(claim)
            .await
            .expect("real test MeerkatMachine must durably finalize the exact claim");
        Claimed {
            entry_marks,
            claim_marks,
            candidate,
        }
    })
}

/// The acknowledgement a sender reads, as the frame it arrived as.
async fn read_one_frame<R>(reader: &mut R) -> EnvelopeFrame
where
    R: tokio::io::AsyncRead + Unpin,
{
    FramedRead::new(
        reader,
        TransportCodec::new(crate::transport::MAX_PAYLOAD_SIZE),
    )
    .next()
    .await
    .expect("an acknowledgement arrives")
    .expect("the acknowledgement decodes")
}

/// One connection that carries `bytes` to a receiver that trusts `sender`:
/// the handler's result, what the receiver claimed, and the acknowledgement.
async fn deliver(
    sender: &Keypair,
    receiver: Keypair,
    require_peer_auth: bool,
    bytes: Vec<u8>,
) -> (Claimed, EnvelopeFrame) {
    let trusted = make_trusted_peers(&sender.public_key());
    let (inbox, inbox_sender, finalizer) =
        classified_inbox_for_trust_with_runtime(&trusted, require_peer_auth);
    let claim = spawn_claim_marks(Arc::new(inbox), finalizer);

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (mut client_read, mut client_write) = tokio::io::split(client);
    tokio::spawn(async move {
        client_write.write_all(&bytes).await.unwrap();
    });
    let handle = tokio::spawn(async move {
        handle_connection(server, require_peer_auth, &receiver, &inbox_sender).await
    });
    let ack = read_one_frame(&mut client_read).await;
    handle
        .await
        .unwrap()
        .expect("the connection is handled without an error");
    (claim.await.unwrap(), ack)
}

/// The released acknowledgement: it names nothing, the typed envelope's own
/// check holds, and its bytes are the typed envelope's bytes.
fn assert_released_ack(ack: &EnvelopeFrame, receiver: &PubKey, in_reply_to: Uuid) {
    assert!(
        matches!(ack.envelope.kind, MessageKind::Ack { in_reply_to: id } if id == in_reply_to),
        "{:?}",
        ack.envelope.kind
    );
    assert_eq!(&ack.envelope.from, receiver);
    assert!(SignedKindExtras::of_received(ack).is_empty());
    assert!(ack.verify_signature());
    assert!(ack.envelope.verify());
    let mut typed = Vec::new();
    ciborium::into_writer(&ack.envelope, &mut typed).unwrap();
    assert_eq!(ack.raw.as_ref().to_vec(), typed);
}

/// A marked message from an authenticated sender: both marks reach the queue
/// entry and the claim, the message is the ordinary message, and the signed
/// acknowledgement names both marks as taken.
#[tokio::test]
async fn a_marked_message_reaches_the_claim_and_its_acknowledgement_names_what_was_taken() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let frame = marked_frame(
        &sender,
        receiver_key,
        message("status: all done"),
        both_marks(),
    );
    let sent_id = frame.envelope.id;

    let (claimed, ack) = deliver(&sender, receiver, true, length_prefixed(&frame.raw)).await;

    assert_eq!(claimed.entry_marks, both_marks());
    assert_eq!(claimed.claim_marks, both_marks());
    assert_eq!(claimed.candidate.interaction.id.0, sent_id);
    assert!(
        matches!(
            &claimed.candidate.interaction.content,
            meerkat_core::InteractionContent::Message { body, .. } if body == "status: all done"
        ),
        "{:?}",
        claimed.candidate.interaction.content
    );
    assert!(
        matches!(ack.envelope.kind, MessageKind::Ack { in_reply_to } if in_reply_to == sent_id)
    );
    assert_eq!(ack.envelope.from, receiver_key);
    assert!(
        ack.verify_signature(),
        "the naming acknowledgement is signed"
    );
    assert_eq!(
        SignedKindExtras::of_received(&ack).took,
        Some(vec![
            PeerMessageMember::Brief,
            PeerMessageMember::Attachments
        ])
    );
}

/// A fenced message carries its marks as a plain one does: its receiver,
/// placed as the member the fence names, admits it with both marks on the
/// entry and the claim, and the signed acknowledgement names both as taken.
#[tokio::test]
async fn a_marked_fenced_message_is_admitted_with_its_marks_and_acknowledged_with_what_was_taken() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let trusted = make_trusted_peers(&sender.public_key());
    let (inbox, inbox_sender, finalizer) = classified_inbox_for_trust_with_runtime(&trusted, true);
    let expected_recipient = finalizer
        .place_test_member()
        .await
        .expect("the receiving session is placed as a member");
    let frame = marked_frame(
        &sender,
        receiver_key,
        MessageKind::IncarnationFencedMessage {
            objective_id: None,
            content_taint: None,
            blocks: None,
            body: "fenced work".to_string(),
            handling_mode: None,
            expected_recipient,
        },
        both_marks(),
    );
    let sent_id = frame.envelope.id;
    let bytes = length_prefixed(&frame.raw);
    let claim = spawn_claim_marks(Arc::new(inbox), finalizer);

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (mut client_read, mut client_write) = tokio::io::split(client);
    tokio::spawn(async move {
        client_write.write_all(&bytes).await.unwrap();
    });
    let handle =
        tokio::spawn(
            async move { handle_connection(server, true, &receiver, &inbox_sender).await },
        );
    let ack = read_one_frame(&mut client_read).await;
    handle
        .await
        .unwrap()
        .expect("the fenced message is admitted");

    let claimed = claim.await.unwrap();
    assert_eq!(claimed.entry_marks, both_marks());
    assert_eq!(claimed.claim_marks, both_marks());
    assert_eq!(claimed.candidate.interaction.id.0, sent_id);
    assert!(matches!(
        claimed.candidate.interaction.content,
        meerkat_core::InteractionContent::IncarnationFencedMessage { .. }
    ));
    assert!(
        matches!(ack.envelope.kind, MessageKind::Ack { in_reply_to } if in_reply_to == sent_id)
    );
    assert_eq!(ack.envelope.from, receiver_key);
    assert!(
        ack.verify_signature(),
        "the naming acknowledgement is signed"
    );
    assert_eq!(
        SignedKindExtras::of_received(&ack).took,
        Some(vec![
            PeerMessageMember::Brief,
            PeerMessageMember::Attachments
        ])
    );
}

/// A fenced message whose fence does not hold is not acknowledged; the claim
/// the receiver refused it from was built with its marks.
#[tokio::test]
async fn a_marked_fenced_message_reaches_the_claim_with_its_marks() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&sender.public_key());
    let (inbox, inbox_sender, finalizer) = classified_inbox_for_trust_with_runtime(&trusted, true);
    let inbox = Arc::new(inbox);
    let frame = marked_frame(
        &sender,
        receiver.public_key(),
        MessageKind::IncarnationFencedMessage {
            objective_id: None,
            content_taint: None,
            blocks: None,
            body: "fenced work".to_string(),
            handling_mode: None,
            expected_recipient: meerkat_core::comms::PeerRecipientIncarnation {
                mob_id: "mob".to_string(),
                agent_identity: "worker".to_string(),
                host_id: "host".to_string(),
                binding_generation: 1,
                member_session_id: "different-session".to_string(),
                generation: 1,
                fence_token: 7,
            },
        },
        both_marks(),
    );
    let bytes = length_prefixed(&frame.raw);
    let claim = spawn_claim_marks(inbox, finalizer);

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (_client_read, mut client_write) = tokio::io::split(client);
    tokio::spawn(async move {
        client_write.write_all(&bytes).await.unwrap();
    });
    // The fence of this fixture does not hold, so the handler ends with the
    // durable rejection; the claim was built with the marks before it.
    let _ = handle_connection(server, true, &receiver, &inbox_sender).await;

    let claimed = claim.await.unwrap();
    assert_eq!(claimed.entry_marks, both_marks());
    assert_eq!(claimed.claim_marks, both_marks());
    assert!(matches!(
        claimed.candidate.interaction.content,
        meerkat_core::InteractionContent::IncarnationFencedMessage { .. }
    ));
}

/// A message without a mark is acknowledged with the released
/// acknowledgement, byte for byte the typed one.
#[tokio::test]
async fn an_unmarked_message_is_acknowledged_with_the_released_acknowledgement() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let envelope = make_signed_envelope(&sender, receiver_key, message("hello"));
    let sent_id = envelope.id;
    let bytes = envelope_to_bytes(&envelope).await;

    let (claimed, ack) = deliver(&sender, receiver, true, bytes).await;

    assert!(claimed.entry_marks.is_empty());
    assert!(claimed.claim_marks.is_empty());
    assert_released_ack(&ack, &receiver_key, sent_id);
}

/// A received marked envelope written again from its typed form has lost
/// the marks its signature covers: a receiver that authenticates refuses it
/// and nothing is queued. It is never delivered as an unmarked message.
#[tokio::test]
async fn a_marked_envelope_written_again_from_its_typed_form_is_refused_and_never_delivered() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&sender.public_key());
    let (inbox, inbox_sender, _finalizer) = classified_inbox_for_trust_with_runtime(&trusted, true);
    let frame = marked_frame(
        &sender,
        receiver.public_key(),
        message("status: all done"),
        both_marks(),
    );
    let sent_id = frame.envelope.id;
    let bytes = envelope_to_bytes(&frame.envelope).await;

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (_client_read, mut client_write) = tokio::io::split(client);
    tokio::spawn(async move {
        client_write.write_all(&bytes).await.unwrap();
    });
    let result = handle_connection(server, true, &receiver, &inbox_sender).await;

    assert!(
        matches!(result, Err(IoTaskError::InvalidSignature { envelope_id }) if envelope_id == sent_id),
        "{result:?}"
    );
    assert!(
        inbox.try_claim_one_classified().is_none(),
        "nothing is queued"
    );
}

/// A signed marks entry that is no marks value at all: the message is
/// delivered as the ordinary message it also is, no mark reaches the entry,
/// and the acknowledgement is the released one.
#[tokio::test]
async fn a_marked_frame_whose_marks_do_not_read_is_delivered_and_acknowledged_as_ordinary() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let kind = message_kind(vec![(text("marks"), Value::Integer(7.into()))]);
    let (sent_id, entries) = signed_map(&sender, &receiver_key, kind.clone(), kind);

    let (claimed, ack) = deliver(&sender, receiver, true, frame_bytes(entries)).await;

    assert_eq!(claimed.candidate.interaction.id.0, sent_id);
    assert!(
        matches!(
            &claimed.candidate.interaction.content,
            meerkat_core::InteractionContent::Message { body, .. } if body == "hello"
        ),
        "{:?}",
        claimed.candidate.interaction.content
    );
    assert!(claimed.entry_marks.is_empty(), "{:?}", claimed.entry_marks);
    assert!(claimed.claim_marks.is_empty());
    assert_released_ack(&ack, &receiver_key, sent_id);
}

/// One mark that does not read beside one that does: the message is
/// delivered, the readable mark reaches the claim, and the acknowledgement
/// names only that one, so the sender learns the other was not taken.
#[tokio::test]
async fn a_mark_that_does_not_read_is_absent_and_the_acknowledgement_names_only_what_was_taken() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let attachments = both_marks()
        .attachments
        .expect("the attachments of both marks");
    let marks = Value::Map(vec![
        (text("brief"), Value::Map(vec![(text("topic"), text(""))])),
        (
            text("attachments"),
            Value::serialized(&attachments).expect("attachments encode"),
        ),
    ]);
    let kind = message_kind(vec![(text("marks"), marks)]);
    let (sent_id, entries) = signed_map(&sender, &receiver_key, kind.clone(), kind);

    let (claimed, ack) = deliver(&sender, receiver, true, frame_bytes(entries)).await;

    assert_eq!(claimed.candidate.interaction.id.0, sent_id);
    let taken = PeerMessageMarks::default().with_attachments(attachments);
    assert_eq!(claimed.entry_marks, taken);
    assert_eq!(claimed.claim_marks, taken);
    assert!(ack.verify_signature());
    assert_eq!(
        SignedKindExtras::of_received(&ack).took,
        Some(vec![PeerMessageMember::Attachments])
    );
}

/// A listener that does not authenticate its peers reads no mark, whatever
/// the frame holds and however it is signed: the message is delivered, the
/// entry and the claim hold none, and the acknowledgement names nothing.
#[tokio::test]
async fn a_marked_message_on_a_listener_that_does_not_authenticate_leaves_no_mark() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let frame = marked_frame(
        &sender,
        receiver_key,
        message("status: all done"),
        both_marks(),
    );
    let sent_id = frame.envelope.id;

    let (claimed, ack) = deliver(&sender, receiver, false, length_prefixed(&frame.raw)).await;

    assert_eq!(claimed.candidate.interaction.id.0, sent_id);
    assert!(claimed.entry_marks.is_empty(), "{:?}", claimed.entry_marks);
    assert!(claimed.claim_marks.is_empty());
    assert!(
        matches!(ack.envelope.kind, MessageKind::Ack { in_reply_to } if in_reply_to == sent_id)
    );
    assert!(SignedKindExtras::of_received(&ack).is_empty());
    let mut typed = Vec::new();
    ciborium::into_writer(&ack.envelope, &mut typed).unwrap();
    assert_eq!(ack.raw.as_ref().to_vec(), typed, "the released bytes");
}

/// The queue entry itself keeps marks only for an authenticated sender:
/// marks handed to the inbox with an envelope of an unverified sender are
/// dropped where the entry is built, and kept for a verified one.
#[tokio::test]
async fn the_queue_entry_of_an_unverified_sender_holds_no_mark() {
    for (require_peer_auth, expected) in
        [(false, PeerMessageMarks::default()), (true, both_marks())]
    {
        let sender = make_keypair();
        let receiver = make_keypair();
        let trusted = make_trusted_peers(&sender.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, require_peer_auth);
        let claim = spawn_claim_marks(Arc::new(inbox), finalizer);
        let envelope = make_signed_envelope(&sender, receiver.public_key(), message("hello"));

        let outcome = inbox_sender
            .send_connection_ingress_for_delivery(envelope, require_peer_auth, both_marks())
            .await;

        assert!(
            matches!(
                outcome,
                crate::inbox::IngressDeliveryOutcome::DurablyResolved(_)
            ),
            "{outcome:?}"
        );
        let claimed = claim.await.unwrap();
        assert_eq!(
            claimed.entry_marks, expected,
            "authenticated: {require_peer_auth}"
        );
        assert_eq!(claimed.claim_marks, expected);
    }
}

/// The body of the sends judged against a frame limit: long enough that a
/// limit of the message's own size also admits the acknowledgement the
/// sender reads back, which is a frame under the same limit.
fn sized_body() -> String {
    "status: all done. ".repeat(24)
}

/// One send of [`sized_body`] over TCP, from a router whose frame limit
/// is `limit`, to a receiver that authenticates: the router's answer, and
/// whether the send opened a connection to the receiver's listener.
///
/// The listener stays with this function. A connection that arrives while
/// the send runs is served. After a send that was served nothing, the
/// listener is asked once more: a dial the send had completed is in the
/// listener's queue by then, so that accept returns it; only a send that
/// opened no connection lets the accept run out.
async fn send_under_frame_limit(
    limit: u64,
    marks: PeerMessageMarks,
) -> (
    Result<(crate::router::SendOutcome, Option<Vec<PeerMessageMember>>), crate::router::SendError>,
    bool,
) {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let trusted = make_trusted_peers(&sender.public_key());
    let (inbox, inbox_sender, finalizer) = classified_inbox_for_trust_with_runtime(&trusted, true);
    let claim = spawn_claim_marks(Arc::new(inbox), finalizer);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the receiver's listener");
    let address = format!("tcp://{}", listener.local_addr().expect("listener address"));
    let mut receiving_side = Some((receiver, inbox_sender));

    let peers = Arc::new(RwLock::new(TrustStore::new()));
    let (_sender_inbox, sender_inbox_sender) = Inbox::new_transport_only();
    let router = crate::router::Router::with_shared_peers(
        sender,
        peers.clone(),
        crate::router::CommsConfig {
            max_message_bytes: u32::try_from(limit).expect("the limit fits"),
            ..crate::router::CommsConfig::default()
        },
        sender_inbox_sender,
        true,
    );
    peers
        .write()
        .insert(test_trust_entry("receiver", &receiver_key, &address))
        .expect("the receiver's trust entry inserts");

    let send = router.send_with_extras(
        receiver_key.to_peer_id(),
        Uuid::new_v4(),
        message(&sized_body()),
        None,
        None,
        SignedKindExtras::marks(marks),
    );
    tokio::pin!(send);
    let mut serving = None;
    let answer = loop {
        tokio::select! {
            answer = &mut send => break answer,
            accepted = listener.accept(), if serving.is_none() => {
                let (stream, _) = accepted.expect("accept the connection");
                let (receiver, inbox_sender) = receiving_side
                    .take()
                    .expect("one connection is served");
                serving = Some(tokio::spawn(async move {
                    handle_connection(stream, true, &receiver, &inbox_sender).await
                }));
            }
        }
    };
    let connected = match serving {
        Some(serving) if answer.is_ok() => {
            serving
                .await
                .unwrap()
                .expect("the receiver handles the connection");
            claim.await.unwrap();
            true
        }
        Some(serving) => {
            serving.abort();
            claim.abort();
            true
        }
        None => {
            assert!(answer.is_err(), "a sent message was served: {answer:?}");
            claim.abort();
            tokio::time::timeout(std::time::Duration::from_millis(250), listener.accept())
                .await
                .is_ok()
        }
    };
    (answer, connected)
}

/// The size judgement of a send counts the frame as it is written: a marked
/// message is judged with its marks. A marked message that fits the frame
/// limit only without its marks is refused as too large, with the marked
/// frame's size, before any connection; its unmarked twin of the same body
/// is sent. At the boundary a marked frame of exactly the limit is sent, and
/// a limit one byte smaller refuses it.
#[tokio::test]
async fn a_marked_message_is_judged_against_the_frame_limit_with_its_marks() {
    let probe = make_keypair();
    let to = make_keypair().public_key();
    let unmarked_bytes = {
        let envelope = make_signed_envelope(&probe, to, message(&sized_body()));
        let mut encoded = Vec::new();
        ciborium::into_writer(&envelope, &mut encoded).unwrap();
        u64::try_from(encoded.len()).unwrap()
    };
    let marked_bytes = u64::try_from(
        marked_frame(&probe, to, message(&sized_body()), both_marks())
            .raw
            .len(),
    )
    .unwrap();
    assert!(unmarked_bytes < marked_bytes);

    // The limit is the unmarked message's own size.
    let (answer, connected) = send_under_frame_limit(unmarked_bytes, both_marks()).await;
    assert!(
        matches!(
            &answer,
            Err(crate::router::SendError::MessageTooLarge {
                limit_bytes,
                actual_bytes,
                ..
            }) if *limit_bytes == unmarked_bytes && *actual_bytes == marked_bytes
        ),
        "the marked message is refused with the marked frame's size: {answer:?}"
    );
    assert!(!connected, "nothing was connected or written");

    let (answer, connected) =
        send_under_frame_limit(unmarked_bytes, PeerMessageMarks::default()).await;
    let (outcome, took) = answer.expect("the unmarked twin of the same body is sent");
    assert_eq!(
        outcome.delivery,
        meerkat_core::comms::PeerDeliveryOutcome::Acked
    );
    assert_eq!(took, None);
    assert!(connected);

    // The boundary: a marked frame of exactly the limit is sent.
    let (answer, _) = send_under_frame_limit(marked_bytes, both_marks()).await;
    let (outcome, took) = answer.expect("a marked frame of exactly the limit is sent");
    assert_eq!(
        outcome.delivery,
        meerkat_core::comms::PeerDeliveryOutcome::Acked
    );
    assert_eq!(
        took,
        Some(vec![
            PeerMessageMember::Brief,
            PeerMessageMember::Attachments
        ])
    );

    // One byte over the limit is refused.
    let (answer, connected) = send_under_frame_limit(marked_bytes - 1, both_marks()).await;
    assert!(
        matches!(
            &answer,
            Err(crate::router::SendError::MessageTooLarge {
                limit_bytes,
                actual_bytes,
                ..
            }) if *limit_bytes == marked_bytes - 1 && *actual_bytes == marked_bytes
        ),
        "{answer:?}"
    );
    assert!(!connected);
}

/// A sender's router and a receiver's listener, both authenticating, over a
/// TCP connection: the marks sent reach the receiver's claim, and the send
/// returns the marks the receiver named as taken.
#[tokio::test]
async fn a_marked_send_over_a_socket_returns_the_marks_its_receiver_took() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let trusted = make_trusted_peers(&sender.public_key());
    let (inbox, inbox_sender, finalizer) = classified_inbox_for_trust_with_runtime(&trusted, true);
    let claim = spawn_claim_marks(Arc::new(inbox), finalizer);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the receiver's listener");
    let address = format!("tcp://{}", listener.local_addr().expect("listener address"));
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept the connection");
        handle_connection(stream, true, &receiver, &inbox_sender).await
    });

    let peers = Arc::new(RwLock::new(TrustStore::new()));
    let (_sender_inbox, sender_inbox_sender) = Inbox::new_transport_only();
    let router = crate::router::Router::with_shared_peers(
        sender,
        peers.clone(),
        crate::router::CommsConfig::default(),
        sender_inbox_sender,
        true,
    );
    peers
        .write()
        .insert(test_trust_entry("receiver", &receiver_key, &address))
        .expect("the receiver's trust entry inserts");

    let (outcome, took) = router
        .send_with_extras(
            receiver_key.to_peer_id(),
            Uuid::new_v4(),
            message("status: all done"),
            None,
            None,
            SignedKindExtras::marks(both_marks()),
        )
        .await
        .expect("the marked message is sent and acknowledged");

    assert_eq!(
        outcome.delivery,
        meerkat_core::comms::PeerDeliveryOutcome::Acked
    );
    assert_eq!(
        took,
        Some(vec![
            PeerMessageMember::Brief,
            PeerMessageMember::Attachments
        ])
    );
    serving
        .await
        .unwrap()
        .expect("the receiver handles the connection");
    let claimed = claim.await.unwrap();
    assert_eq!(claimed.entry_marks, both_marks());
    assert_eq!(claimed.claim_marks, both_marks());
    assert_eq!(claimed.candidate.interaction.id.0, outcome.envelope_id);

    // A request is not a kind marks ride: the send is refused before any
    // connection, it is never sent without them.
    let refused = router
        .send_with_extras(
            receiver_key.to_peer_id(),
            Uuid::new_v4(),
            MessageKind::Request {
                intent: "review".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
            },
            None,
            None,
            SignedKindExtras::marks(both_marks()),
        )
        .await;
    assert!(
        matches!(
            &refused,
            Err(crate::router::SendError::Io(error))
                if error.kind() == std::io::ErrorKind::InvalidInput
        ),
        "{refused:?}"
    );
}

/// A RECEIVER THAT READS NO MARK. Two briefs on one topic go to a receiver
/// that reads only the typed envelope and answers the released
/// acknowledgement, as a receiver that knows no delivery marks does. Both
/// arrive as ordinary messages, and each send says of its marks that the
/// sender cannot tell: the receiver named nothing as taken.
#[tokio::test]
async fn two_briefs_to_a_receiver_that_reads_no_mark_both_arrive_and_the_sender_cannot_tell() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let receiver_key = receiver.public_key();
    let brief = PeerMessageMarks::default().with_brief(PeerBrief::new(
        PeerBriefTopic::parse("status").expect("a topic"),
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the receiver's listener");
    let address = format!("tcp://{}", listener.local_addr().expect("listener address"));
    let receiving = tokio::spawn(async move {
        let mut bodies = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.expect("accept a connection");
            let (mut read, mut write) = stream.split();
            let frame = read_one_frame(&mut read).await;
            assert!(frame.verify_signature(), "the frame as received verifies");
            let MessageKind::Message { body, .. } = &frame.envelope.kind else {
                panic!("an ordinary message: {:?}", frame.envelope.kind);
            };
            bodies.push(body.clone());
            // The released acknowledgement: the typed envelope's own bytes.
            let ack = create_ack(&frame.envelope, &receiver, None).envelope;
            assert!(ack.verify(), "the typed acknowledgement verifies");
            let mut typed = Vec::new();
            ciborium::into_writer(&ack, &mut typed).expect("the acknowledgement encodes");
            write
                .write_all(&length_prefixed(&typed))
                .await
                .expect("the released acknowledgement is written");
        }
        bodies
    });

    let peers = Arc::new(RwLock::new(TrustStore::new()));
    let (_sender_inbox, sender_inbox_sender) = Inbox::new_transport_only();
    let router = crate::router::Router::with_shared_peers(
        sender,
        peers.clone(),
        crate::router::CommsConfig::default(),
        sender_inbox_sender,
        true,
    );
    peers
        .write()
        .insert(test_trust_entry("receiver", &receiver_key, &address))
        .expect("the receiver's trust entry inserts");

    for body in ["status: half done", "status: all done"] {
        let (outcome, took) = router
            .send_with_extras(
                receiver_key.to_peer_id(),
                Uuid::new_v4(),
                message(body),
                None,
                None,
                SignedKindExtras::marks(brief.clone()),
            )
            .await
            .expect("the brief is sent and acknowledged");
        assert_eq!(
            outcome.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Acked
        );
        let delivery = meerkat_core::comms::PeerMessageMarksDelivery::of_sent(&brief, took);
        assert_eq!(delivery.took(&PeerMessageMember::Brief), None);
        assert_eq!(
            serde_json::to_value(&delivery).expect("the delivery serializes"),
            serde_json::json!({}),
            "the answer names nothing as taken"
        );
    }
    assert_eq!(
        receiving.await.expect("the receiver's task"),
        ["status: half done", "status: all done"]
    );
}
