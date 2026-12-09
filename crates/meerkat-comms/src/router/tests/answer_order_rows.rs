//! The order in which a sender treats the answer to an envelope it handed
//! over: where it authenticates its peers, the answer's signature, its
//! sender and its addressee come first, and the answer's `kind` is decoded
//! into its typed form only for an answer that passed them. The answer to a
//! send status read is treated in the same order.

use super::*;
use crate::identity::{Keypair, Signature};
use crate::transport::codec::{EnvelopeFrame, typed_decode_probe};
use crate::transport::send_status_frame::{SendStatusBody, SendStatusFrame};
use crate::types::{Envelope, MessageKind, SendStatusAnswer};
use meerkat_core::PeerSendUnanswered;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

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

/// An acknowledgement of `sent_id` from `from` to `to`, signed by `signer`
/// when one is given, as the bytes of its frame's payload.
fn acknowledgement(sent_id: Uuid, from: &Keypair, to: PubKey, signer: Option<&Keypair>) -> Vec<u8> {
    let mut envelope = Envelope {
        id: Uuid::new_v4(),
        from: from.public_key(),
        to,
        kind: MessageKind::Ack {
            in_reply_to: sent_id,
        },
        sig: Signature::new([0u8; 64]),
    };
    if let Some(signer) = signer {
        envelope.sign(signer);
    }
    let mut payload = Vec::new();
    ciborium::into_writer(&envelope, &mut payload).expect("the acknowledgement encodes");
    payload
}

/// A router that authenticates its peers, with its keypair.
fn authenticating_router() -> (Router, Keypair) {
    let keypair = Keypair::generate();
    let (_inbox, inbox_sender) = Inbox::new_transport_only();
    let router = Router::new(
        Keypair::from_secret(keypair.secret_bytes()),
        CommsConfig::default(),
        inbox_sender,
        true,
    );
    (router, keypair)
}

/// Hands one message for `peer` over on an in-memory connection whose far
/// end reads it and answers with the frame `answer` makes from the id of
/// what was sent. Answers the hand-over's outcome and the answer's payload.
async fn handed_over(
    router: &Router,
    router_keypair: &Keypair,
    peer: PubKey,
    answer: impl FnOnce(Uuid) -> Vec<u8>,
) -> (HandOver, Vec<u8>) {
    let mut envelope = Envelope {
        id: Uuid::new_v4(),
        from: router_keypair.public_key(),
        to: peer,
        kind: message("a hand-over"),
        sig: Signature::new([0u8; 64]),
    };
    envelope.sign(router_keypair);
    let answer_payload = answer(envelope.id);
    let answer_frame = typed_decode_probe::framed(&answer_payload);

    let (mut near, mut far) = tokio::io::duplex(64 * 1024);
    let far_end = tokio::spawn(async move {
        let mut length = [0u8; 4];
        far.read_exact(&mut length)
            .await
            .expect("the hand-over's length arrives");
        let mut sent = vec![0u8; u32::from_be_bytes(length) as usize];
        far.read_exact(&mut sent)
            .await
            .expect("the hand-over arrives");
        far.write_all(&answer_frame)
            .await
            .expect("the answer is written");
        far
    });
    let mut took = None;
    let outcome = router
        .hand_over_on_stream(
            &mut near,
            EnvelopeFrame::from_envelope(envelope),
            true,
            &mut took,
        )
        .await
        .expect("the hand-over itself does not fail");
    drop(far_end.await.expect("the far end ran"));
    (outcome, answer_payload)
}

#[tokio::test]
async fn an_answer_with_a_bad_signature_is_refused_before_its_kind_is_decoded() {
    let (router, router_keypair) = authenticating_router();
    let peer = Keypair::generate();

    // A well-formed acknowledgement that names the peer and is not signed.
    let (outcome, payload) = handed_over(&router, &router_keypair, peer.public_key(), |sent| {
        acknowledgement(sent, &peer, router_keypair.public_key(), None)
    })
    .await;
    assert!(matches!(outcome, HandOver::AnsweredOtherwise));
    assert!(
        !typed_decode_probe::attempted(&payload),
        "an answer that fails its signature is not decoded into its typed form"
    );

    // The same with a kind the typed decode would refuse: the answer counts
    // as one that does not acknowledge, not as none at all.
    let (outcome, payload) = handed_over(&router, &router_keypair, peer.public_key(), |_| {
        typed_decode_probe::unknown_kind_payload(
            Uuid::new_v4(),
            &peer.public_key(),
            &router_keypair.public_key(),
            &Signature::new([0u8; 64]),
        )
    })
    .await;
    assert!(matches!(outcome, HandOver::AnsweredOtherwise));
    assert!(!typed_decode_probe::attempted(&payload));
}

#[tokio::test]
async fn an_answer_from_another_key_is_refused_before_its_kind_is_decoded() {
    let (router, router_keypair) = authenticating_router();
    let peer = Keypair::generate();
    let another = Keypair::generate();

    // Correctly signed, by a key that is not the one the envelope went to.
    let (outcome, payload) = handed_over(&router, &router_keypair, peer.public_key(), |sent| {
        acknowledgement(sent, &another, router_keypair.public_key(), Some(&another))
    })
    .await;
    assert!(matches!(outcome, HandOver::AnsweredOtherwise));
    assert!(
        !typed_decode_probe::attempted(&payload),
        "an answer from another key is not decoded into its typed form"
    );

    // Correctly signed by the peer, addressed to somebody else.
    let (outcome, payload) = handed_over(&router, &router_keypair, peer.public_key(), |sent| {
        acknowledgement(sent, &peer, another.public_key(), Some(&peer))
    })
    .await;
    assert!(matches!(outcome, HandOver::AnsweredOtherwise));
    assert!(!typed_decode_probe::attempted(&payload));
}

#[tokio::test]
async fn a_verified_acknowledgement_is_decoded_and_accepted() {
    let (router, router_keypair) = authenticating_router();
    let peer = Keypair::generate();

    let (outcome, payload) = handed_over(&router, &router_keypair, peer.public_key(), |sent| {
        acknowledgement(sent, &peer, router_keypair.public_key(), Some(&peer))
    })
    .await;
    assert!(matches!(outcome, HandOver::Acknowledged(_)));
    assert!(typed_decode_probe::attempted(&payload));
}

/// Asks `peer` what became of an input, on an in-memory connection whose
/// far end reads the question and answers with the frame `answer` makes of
/// it. Answers what the asker read and the answer's payload.
async fn asked(
    router: &Router,
    peer: PubKey,
    answer: impl FnOnce(&SendStatusFrame) -> SendStatusFrame + Send + 'static,
) -> (Result<SendStatusAnswer, PeerSendUnanswered>, Vec<u8>) {
    let (near, mut far) = tokio::io::duplex(64 * 1024);
    let far_end = tokio::spawn(async move {
        let mut length = [0u8; 4];
        far.read_exact(&mut length)
            .await
            .expect("the question's length arrives");
        let mut sent = vec![0u8; u32::from_be_bytes(length) as usize];
        far.read_exact(&mut sent)
            .await
            .expect("the question arrives");
        let question: SendStatusFrame =
            ciborium::from_reader(sent.as_slice()).expect("the question decodes");
        let mut payload = Vec::new();
        ciborium::into_writer(&answer(&question), &mut payload).expect("the answer encodes");
        far.write_all(&typed_decode_probe::framed(&payload))
            .await
            .expect("the answer is written");
        (far, payload)
    });
    let read = router
        .ask_send_status_on_stream(near, peer, Uuid::new_v4())
        .await;
    let (far, payload) = far_end.await.expect("the far end ran");
    drop(far);
    (read, payload)
}

/// The body of an answer to `question`.
fn not_known(question: &SendStatusFrame) -> SendStatusBody {
    SendStatusBody::Answer {
        in_reply_to: question.id,
        answer: SendStatusAnswer::NotKnown,
    }
}

#[tokio::test]
async fn a_status_answer_is_checked_before_it_is_decoded() {
    let (router, router_keypair) = authenticating_router();
    let asker = router_keypair.public_key();
    let peer = Keypair::generate();
    let peer_key = peer.public_key();
    let another = Keypair::generate();

    // Names the peer and is not signed.
    let (read, payload) = asked(&router, peer_key, move |question| {
        SendStatusFrame::unsigned(peer_key, asker, not_known(question))
    })
    .await;
    assert!(matches!(read, Err(PeerSendUnanswered::PeerCannotAnswer)));
    assert!(
        !typed_decode_probe::attempted(&payload),
        "an answer that fails its signature is not decoded into its typed form"
    );

    // Correctly signed, by a key that is not the one the question went to.
    let (read, payload) = asked(&router, peer_key, move |question| {
        SendStatusFrame::signed(&another, asker, not_known(question))
    })
    .await;
    assert!(matches!(read, Err(PeerSendUnanswered::PeerCannotAnswer)));
    assert!(
        !typed_decode_probe::attempted(&payload),
        "an answer from another key is not decoded into its typed form"
    );

    // Correctly signed by the peer, addressed to somebody else.
    let elsewhere = Keypair::generate().public_key();
    let signer = Keypair::from_secret(peer.secret_bytes());
    let (read, payload) = asked(&router, peer_key, move |question| {
        SendStatusFrame::signed(&signer, elsewhere, not_known(question))
    })
    .await;
    assert!(matches!(read, Err(PeerSendUnanswered::PeerCannotAnswer)));
    assert!(!typed_decode_probe::attempted(&payload));

    // Correctly signed by the peer, for this asker: decoded and taken.
    let (read, payload) = asked(&router, peer_key, move |question| {
        SendStatusFrame::signed(&peer, asker, not_known(question))
    })
    .await;
    assert!(matches!(read, Ok(SendStatusAnswer::NotKnown)));
    assert!(typed_decode_probe::attempted(&payload));
}
