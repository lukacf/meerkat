//! What the sending agent is told of the marks its message carried.
//!
//! A send that carries a delivery mark answers `marks_delivery` beside the
//! released result. For a message with attachments the three answers a model
//! can tell apart are: the receiver named the attachments as taken
//! (`{"taken": ["attachments"]}`), it named marks and not the attachments
//! (`{"taken": []}`), and it named nothing (`{}`), which is the answer of a
//! receiver that does not authenticate its peers and of one on a release
//! that reads no marks. The result names no blob and says nothing of why.

use super::super::send_size_tests::sender_and_listening_receiver_that_does_not_authenticate;
use super::*;
use crate::mcp::tools::{RuntimeCommsCommandHandle, ToolContext};
use meerkat_core::comms::PeerMessageMember;

/// The one attachment the rows send: a reference to the stored document.
fn one_reference() -> Value {
    json!({ "attachments": [{ "blob_id": DOCUMENT, "name": "report.pdf" }] })
}

/// A receiver that authenticates its sender names the attachments as taken,
/// over a socket and in one process alike; a message that attaches nothing
/// answers the released result, with no such key.
#[tokio::test]
async fn the_sender_is_told_that_its_receiver_took_the_attachments() {
    for pair in [
        sender_and_listening_receiver(Some(senders_store())).await,
        sender_and_receiver_of_one_process(Some(senders_store())).await,
    ] {
        let received = receive(&pair);
        let sent = send(&pair, "the report is attached", one_reference())
            .await
            .expect("the message is sent");
        let (marks, ..) = taken(received).await;
        assert!(
            marks.attachments.is_some(),
            "the receiver took the reference"
        );
        assert_eq!(sent["status"], "sent");
        assert_eq!(
            sent["marks_delivery"],
            json!({ "taken": ["attachments"] }),
            "{sent}"
        );

        let received = receive(&pair);
        let sent = send(&pair, "nothing is attached", json!({}))
            .await
            .expect("the message is sent");
        taken(received).await;
        assert_eq!(sent.get("marks_delivery"), None, "{sent}");
    }
}

/// A receiver whose listener does not authenticate its peers reads no mark:
/// the message arrives without its attachments and the acknowledgement names
/// nothing. The sending agent's result says so, as the empty value, and
/// names no blob; a message that attaches nothing reads as it always did.
#[tokio::test]
async fn the_sender_is_told_when_a_receiver_that_does_not_authenticate_names_nothing() {
    let pair =
        sender_and_listening_receiver_that_does_not_authenticate(Some(senders_store())).await;

    let received = receive(&pair);
    let sent = send(&pair, "the report is attached", one_reference())
        .await
        .expect("the message is sent");
    let (marks, body, _) = taken(received).await;
    assert_eq!(body, "the report is attached");
    assert!(marks.is_empty(), "the receiver read no mark: {marks:?}");
    assert_eq!(sent["status"], "sent");
    assert_eq!(sent["marks_delivery"], json!({}), "{sent}");
    assert!(
        !sent.to_string().contains(DOCUMENT),
        "the result names no blob: {sent}"
    );

    let received = receive(&pair);
    let sent = send(&pair, "nothing is attached", json!({}))
        .await
        .expect("the message is sent");
    taken(received).await;
    assert_eq!(sent.get("marks_delivery"), None, "{sent}");
}

/// The sender's result for a message with one reference sent to a peer that
/// is not a runtime of this build: a listener that reads the one message
/// and answers an acknowledgement naming `named` as taken (`None`: the
/// released acknowledgement, which names no mark).
async fn sent_to_a_peer_whose_acknowledgement_names(
    named: Option<Vec<PeerMessageMember>>,
) -> Value {
    use crate::transport::codec::{EnvelopeFrame, TransportCodec};
    use futures::{SinkExt, StreamExt};
    use tokio_util::codec::Framed;

    let suffix = Uuid::new_v4().simple().to_string();
    let mut sender = CommsRuntime::inproc_only(&format!("marks-delivery-sender-{suffix}"))
        .expect("sender runtime");
    sender.set_blob_store(senders_store());
    let peer = crate::identity::Keypair::generate();
    let peer_key = peer.public_key();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the peer's listener");
    let address = listener.local_addr().expect("the peer's address");
    add_trusted_peer_with_generated_authority(
        &sender,
        trusted_descriptor(
            &format!("marks-delivery-peer-{suffix}"),
            peer_key,
            &format!("tcp://{address}"),
        ),
    )
    .await;
    let sender = Arc::new(sender);
    let sender_key = sender.public_key();
    let context = ToolContext {
        router: sender.router_arc(),
        trusted_peers: sender.trusted_peers_shared(),
        runtime: Some(RuntimeCommsCommandHandle::new(sender.clone())),
    };

    let peer_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("the sender dials the peer");
        let mut framed = Framed::new(
            stream,
            TransportCodec::new(crate::DEFAULT_MAX_MESSAGE_BYTES),
        );
        let incoming = framed
            .next()
            .await
            .expect("the message arrives")
            .expect("the message decodes");
        let mut ack = crate::types::Envelope {
            id: Uuid::new_v4(),
            from: peer_key,
            to: sender_key,
            kind: crate::types::MessageKind::Ack {
                in_reply_to: incoming.envelope.id,
            },
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        let frame = match named {
            Some(named) => crate::signed_extras::SignedKindExtras::took(Some(named))
                .frame(ack, Some(&peer))
                .expect("the acknowledgement carries what it names"),
            None => {
                ack.sign(&peer);
                EnvelopeFrame::from_envelope(ack)
            }
        };
        framed.send(frame).await.expect("the peer answers");
    });

    let mut args = json!({
        "peer_id": crate::router::peer_id_from_pubkey(&peer_key).to_string(),
        "body": "the report is attached",
        "handling_mode": "queue",
    });
    args["attachments"] = one_reference()["attachments"].clone();
    let sent = handle_tools_call_with_context(
        &context,
        "send_message",
        &args,
        &ToolDispatchContext::default(),
    )
    .await
    .expect("the message is sent");
    timeout(Duration::from_secs(30), peer_task)
        .await
        .expect("the peer reads the message")
        .expect("the peer's task ends");
    sent
}

/// What the sender's result says follows what the acknowledgement names:
/// the attachments when it names them; an empty list when it names another
/// mark and not the attachments (of the marks sent, none was taken); the
/// empty value when it is the released acknowledgement, which names none, as
/// a receiver on a release that reads no mark answers.
#[tokio::test]
async fn the_sender_is_told_what_the_acknowledgement_says_of_its_attachments() {
    let sent =
        sent_to_a_peer_whose_acknowledgement_names(Some(vec![PeerMessageMember::Attachments]))
            .await;
    assert_eq!(sent["status"], "sent");
    assert_eq!(
        sent["marks_delivery"],
        json!({ "taken": ["attachments"] }),
        "{sent}"
    );

    let sent =
        sent_to_a_peer_whose_acknowledgement_names(Some(vec![PeerMessageMember::Brief])).await;
    assert_eq!(sent["status"], "sent");
    assert_eq!(sent["marks_delivery"], json!({ "taken": [] }), "{sent}");

    let sent = sent_to_a_peer_whose_acknowledgement_names(None).await;
    assert_eq!(sent["status"], "sent");
    assert_eq!(sent["marks_delivery"], json!({}), "{sent}");
    assert!(
        !sent.to_string().contains(DOCUMENT),
        "the result names no blob: {sent}"
    );
}

/// A reply is a marked message too: its result says what the receiver took
/// of its attachments, as a send's does.
#[tokio::test]
async fn a_reply_that_carries_attachments_is_told_what_its_receiver_took() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let received = receive(&pair);
    let sent = reply(
        &pair,
        json!({
            "body": "the report you asked for",
            "handling_mode": "queue",
            "attachments": [{ "blob_id": DOCUMENT, "name": "report.pdf" }],
        }),
    )
    .await
    .expect("the reply is sent");
    let (marks, ..) = taken(received).await;

    assert!(
        marks.attachments.is_some(),
        "the receiver took the reference"
    );
    assert_eq!(sent["status"], "sent");
    assert_eq!(
        sent["marks_delivery"],
        json!({ "taken": ["attachments"] }),
        "{sent}"
    );
}

/// An inline image that fits travels in the message itself and is no mark:
/// a message whose only attachment is one answers the released result, with
/// no `marks_delivery`. An inline image that is left out as too large
/// travels as a typed fact, which is a mark: the result names the
/// attachments as taken beside `attachments_left_out`.
#[tokio::test]
async fn an_inline_image_that_fits_is_no_mark_and_one_that_is_left_out_is_a_mark() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let received = receive(&pair);
    let sent = send(
        &pair,
        "here is the small capture",
        json!({ "attachments": [{ "blob_id": SMALL_IMAGE, "inline": true }] }),
    )
    .await
    .expect("the message is sent with its image");
    let (marks, _body, image) = taken(received).await;
    assert!(image.is_some(), "the image travels in the message");
    assert!(marks.is_empty(), "an inline image is no mark: {marks:?}");
    assert_eq!(sent["status"], "sent");
    assert_eq!(sent.get("marks_delivery"), None, "{sent}");

    let received = receive(&pair);
    let sent = send(
        &pair,
        "here is the big capture",
        json!({ "attachments": [{ "blob_id": BIG_IMAGE, "name": "capture.png", "inline": true }] }),
    )
    .await
    .expect("the message is sent without the image");
    let (marks, _body, image) = taken(received).await;
    assert_eq!(image, None, "the image is left out");
    assert!(
        marks.attachments.is_some(),
        "the fact that it was left out is a mark"
    );
    assert_eq!(
        sent["marks_delivery"],
        json!({ "taken": ["attachments"] }),
        "{sent}"
    );
    assert!(sent.get("attachments_left_out").is_some(), "{sent}");
}
