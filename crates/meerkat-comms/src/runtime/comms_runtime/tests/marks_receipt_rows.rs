//! What the receipt of a marked send says of the marks its receiver took,
//! over a socket: absent when the receiver's acknowledgement names none (a
//! peer on a release that does not know marks), present with exactly the
//! marks named when it names some, and never a mark that was not sent.

use super::*;
use crate::signed_extras::SignedKindExtras;
use crate::transport::codec::{EnvelopeFrame, TransportCodec};
use crate::types::{Envelope, MessageKind};
use futures::{SinkExt, StreamExt};
use meerkat_core::comms::{
    PeerAttachment, PeerBrief, PeerBriefTopic, PeerMessageMarks, PeerMessageMember,
};
use tokio_util::codec::Framed;

fn brief_only() -> PeerMessageMarks {
    PeerMessageMarks::default().with_brief(PeerBrief::new(
        PeerBriefTopic::parse("status").expect("a topic"),
    ))
}

fn both_marks() -> PeerMessageMarks {
    brief_only().with_attachments(vec![PeerAttachment::too_large(
        Some("report.pdf".to_string()),
        "application/pdf",
        7_000_000,
        1_048_576,
    )])
}

/// A peer on a TCP listener that reads one frame and acknowledges it: with
/// the released acknowledgement when `took` is `None`, else with one that
/// names `took`. Returns its address and the frame it received.
async fn answering_peer(
    peer: Keypair,
    took: Option<Vec<PeerMessageMember>>,
) -> (String, tokio::task::JoinHandle<EnvelopeFrame>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the peer's listener");
    let address = format!("tcp://{}", listener.local_addr().expect("listener address"));
    let received = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept the connection");
        let mut framed = Framed::new(
            stream,
            TransportCodec::new(crate::transport::MAX_PAYLOAD_SIZE),
        );
        let incoming = framed
            .next()
            .await
            .expect("the peer receives a frame")
            .expect("the frame decodes");
        let mut ack = Envelope {
            id: Uuid::new_v4(),
            from: peer.public_key(),
            to: incoming.envelope.from,
            kind: MessageKind::Ack {
                in_reply_to: incoming.envelope.id,
            },
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        let frame = match took {
            Some(took) => SignedKindExtras::took(Some(took))
                .frame(ack, Some(&peer))
                .expect("the taken marks ride an acknowledgement"),
            None => {
                ack.sign(&peer);
                EnvelopeFrame::from_envelope(ack)
            }
        };
        framed.send(frame).await.expect("the peer acknowledges");
        incoming
    });
    (address, received)
}

/// The same kind of marked send to three peers. One answers as a peer on a
/// release that does not know marks does, with the released acknowledgement:
/// the receipt names nothing as taken and the sender cannot tell. One answers
/// as a current receiver that read one of the two marks: the receipt names
/// exactly that one, so the other is known not to be taken. One names more
/// than it was sent, a mark the message did not carry and a word of a later
/// release: the receipt holds only the mark that was sent.
#[tokio::test]
async fn the_receipt_of_a_marked_send_says_what_was_taken_or_that_the_sender_cannot_tell() {
    let cases = [
        ("a released acknowledgement", both_marks(), None, None),
        (
            "an acknowledgement naming one of the two marks",
            both_marks(),
            Some(vec![PeerMessageMember::Attachments]),
            Some(vec![PeerMessageMember::Attachments]),
        ),
        (
            "an acknowledgement naming more than was sent",
            brief_only(),
            Some(vec![
                PeerMessageMember::Brief,
                PeerMessageMember::Attachments,
                PeerMessageMember::Unknown("later".to_string()),
            ]),
            Some(vec![PeerMessageMember::Brief]),
        ),
    ];
    for (label, sent, took, expected) in cases {
        let suffix = Uuid::new_v4().simple().to_string();
        let sender =
            Arc::new(CommsRuntime::inproc_only(&format!("marks-receipt-sender-{suffix}")).unwrap());
        let peer = Keypair::generate();
        let peer_key = peer.public_key();
        let peer_name = format!("marks-receipt-peer-{suffix}");
        let (address, received) = answering_peer(peer, took).await;
        add_trusted_peer_with_generated_authority(
            sender.as_ref(),
            trusted_descriptor(&peer_name, peer_key, &address),
        )
        .await;

        let marked = CoreCommsRuntime::send_marked(
            sender.as_ref(),
            CommsCommand::PeerMessage {
                to: peer_route(&peer_name, peer_key),
                body: "status: all done".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                objective_id: None,
                in_reply_to: None,
            },
            sent.clone(),
            None,
        )
        .await
        .expect("the marked message is sent and acknowledged");

        assert!(
            matches!(
                marked.receipt,
                SendReceipt::PeerMessageSent {
                    delivery: meerkat_core::comms::PeerDeliveryOutcome::Acked,
                    ..
                }
            ),
            "{label}: {:?}",
            marked.receipt
        );
        assert_eq!(marked.marks_delivery.taken, expected, "{label}");
        let brief = marked.marks_delivery.took(&PeerMessageMember::Brief);
        let attachments = marked.marks_delivery.took(&PeerMessageMember::Attachments);
        match expected.as_deref() {
            None => {
                assert_eq!((brief, attachments), (None, None), "{label}");
                assert!(marked.marks_delivery.is_empty(), "{label}");
            }
            Some([PeerMessageMember::Attachments]) => {
                assert_eq!((brief, attachments), (Some(false), Some(true)), "{label}");
            }
            Some(_) => {
                // The attachments this receiver named were never sent: they
                // are not recorded as taken.
                assert_eq!((brief, attachments), (Some(true), Some(false)), "{label}");
            }
        }

        // Each peer was sent the signed frame with the marks of its send.
        let frame = received.await.expect("peer task");
        assert!(frame.verify_signature(), "{label}");
        assert_eq!(SignedKindExtras::of_received(&frame).marks, sent, "{label}");
    }
}
