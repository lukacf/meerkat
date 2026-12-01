//! The signed entries a peer envelope's kind carries beside its typed
//! members, on the wire: what a peer on the released form does with them,
//! what this build does with an envelope written in the released form, and
//! what the check of a frame as received covers.
//!
//! The released form is shown with a frozen copy of the signed kind and of
//! the envelope as they stood at v0.9.19. The copy holds every variant and
//! member of `MessageKind` and `Envelope` at that tag, in their order and
//! with their serde attributes; only the names are prefixed and the comments
//! left out. A row here must never be made to pass by editing the copy.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use bytes::BytesMut;
use ciborium::value::Value;
use meerkat_core::comms::{
    PeerAttachment, PeerBrief, PeerBriefTopic, PeerLifecycleKind, PeerMessageMarks,
    PeerMessageMember, SenderContentTaint,
};
use meerkat_core::types::{ContentBlock, HandlingMode};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use tokio_util::codec::{Decoder, Encoder};
use uuid::Uuid;

use super::SignedKindExtras;
use crate::identity::{Keypair, PubKey, Signature};
use crate::transport::codec::{EnvelopeFrame, TransportCodec};
use crate::types::{Envelope, MessageKind, Status, canonical_cbor_bytes};

/// `MessageKind` as released in 0.9.19.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ReleasedMessageKind {
    Message {
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_taint: Option<SenderContentTaint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handling_mode: Option<HandlingMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<Uuid>,
    },
    #[serde(rename = "incarnation_fenced_message")]
    IncarnationFencedMessage {
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_taint: Option<SenderContentTaint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handling_mode: Option<HandlingMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
        expected_recipient: meerkat_core::comms::PeerRecipientIncarnation,
    },
    Request {
        intent: String,
        params: JsonValue,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_endpoint: Option<meerkat_core::comms::PeerAddress>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_taint: Option<SenderContentTaint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handling_mode: Option<HandlingMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
    },
    Lifecycle {
        kind: PeerLifecycleKind,
        params: JsonValue,
    },
    Response {
        in_reply_to: Uuid,
        status: Status,
        result: JsonValue,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_taint: Option<SenderContentTaint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handling_mode: Option<HandlingMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objective_id: Option<meerkat_core::interaction::ObjectiveId>,
    },
    Ack {
        in_reply_to: Uuid,
    },
}

/// `Envelope` as released in 0.9.19, with its signing and its own check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ReleasedEnvelope {
    id: Uuid,
    from: PubKey,
    to: PubKey,
    kind: ReleasedMessageKind,
    sig: Signature,
}

impl ReleasedEnvelope {
    fn signable_bytes(&self) -> Vec<u8> {
        let signable = (&self.id, &self.from, &self.to, &self.kind);
        match Value::serialized(&signable) {
            Ok(value) => canonical_cbor_bytes(value),
            Err(_) => Vec::new(),
        }
    }

    fn sign(&mut self, keypair: &Keypair) {
        self.sig = keypair.sign(&self.signable_bytes());
    }

    fn verify(&self) -> bool {
        let bytes = self.signable_bytes();
        !bytes.is_empty() && self.from.verify(&bytes, &self.sig)
    }
}

fn wire_bytes<T: Serialize>(envelope: &T) -> Vec<u8> {
    let mut encoded = Vec::new();
    ciborium::into_writer(envelope, &mut encoded).expect("the envelope encodes");
    encoded
}

/// The frame a receiver holds for `bytes`: the typed envelope and the bytes
/// as received.
fn received_frame(bytes: &[u8]) -> EnvelopeFrame {
    EnvelopeFrame {
        envelope: ciborium::from_reader(bytes).expect("this build decodes the envelope"),
        raw: Arc::new(bytes::Bytes::copy_from_slice(bytes)),
    }
}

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

fn unsigned(sender: &Keypair, kind: MessageKind) -> Envelope {
    Envelope {
        id: Uuid::new_v4(),
        from: sender.public_key(),
        to: PubKey::new([2u8; 32]),
        kind,
        sig: Signature::new([0u8; 64]),
    }
}

fn message(body: &str) -> MessageKind {
    MessageKind::Message {
        body: body.to_string(),
        blocks: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
        in_reply_to: None,
    }
}

fn recipient() -> meerkat_core::comms::PeerRecipientIncarnation {
    meerkat_core::comms::PeerRecipientIncarnation {
        mob_id: "mob".to_string(),
        agent_identity: "worker".to_string(),
        host_id: "host".to_string(),
        binding_generation: 1,
        member_session_id: "session".to_string(),
        generation: 1,
        fence_token: 7,
    }
}

fn fenced_message(body: &str) -> MessageKind {
    MessageKind::IncarnationFencedMessage {
        body: body.to_string(),
        blocks: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
        expected_recipient: recipient(),
    }
}

/// The bytes a sender of this build puts on the wire for `kind` with
/// `extras`, signed by `sender`.
fn sent_bytes(sender: &Keypair, kind: MessageKind, extras: &SignedKindExtras) -> (Uuid, Vec<u8>) {
    let frame = extras
        .frame(unsigned(sender, kind), Some(sender))
        .expect("the extras ride this kind");
    (frame.envelope.id, frame.raw.as_ref().to_vec())
}

/// The bytes of an envelope whose signer put `key` with `value` into the
/// kind's map beside the typed members of `kind`, and signed it so.
fn signed_with_kind_entry(sender: &Keypair, kind: MessageKind, key: &str, value: Value) -> Vec<u8> {
    let envelope = unsigned(sender, kind);
    let Value::Map(mut kind_map) = Value::serialized(&envelope.kind).expect("kind encodes") else {
        panic!("the kind is a map");
    };
    kind_map.push((Value::Text(key.to_string()), value));
    let id = Value::serialized(&envelope.id).expect("id encodes");
    let from = Value::serialized(&envelope.from).expect("key encodes");
    let to = Value::serialized(&envelope.to).expect("key encodes");
    let signable = canonical_cbor_bytes(Value::Array(vec![
        id.clone(),
        from.clone(),
        to.clone(),
        Value::Map(kind_map.clone()),
    ]));
    let sig = Value::serialized(&sender.sign(&signable)).expect("signature encodes");
    wire_bytes(&Value::Map(vec![
        (Value::Text("id".to_string()), id),
        (Value::Text("from".to_string()), from),
        (Value::Text("to".to_string()), to),
        (Value::Text("kind".to_string()), Value::Map(kind_map)),
        (Value::Text("sig".to_string()), sig),
    ]))
}

/// The envelope map of `bytes`, with its kind's entries handed to `edit`.
fn with_kind_edited(bytes: &[u8], edit: impl FnOnce(&mut Vec<(Value, Value)>)) -> Vec<u8> {
    let Value::Map(mut entries) = ciborium::from_reader::<Value, _>(bytes).expect("a CBOR map")
    else {
        panic!("the envelope is a map");
    };
    let Some(Value::Map(kind)) = entries
        .iter_mut()
        .find_map(|(key, value)| (key.as_text() == Some("kind")).then_some(value))
    else {
        panic!("the kind is a map");
    };
    edit(kind);
    wire_bytes(&Value::Map(entries))
}

/// A marked message of this build, plain or fenced, read by a released peer:
/// it decodes without an error into the same message without the marks; the
/// frame as received verifies, which is what a released receiver checks; and
/// the typed envelope's own check, the released one and this build's, which
/// rebuilds the signed bytes from the typed kind, answers false, because the
/// signature covers the marks.
#[test]
fn a_released_reader_takes_a_marked_message_as_an_ordinary_one() {
    let sender = Keypair::generate();
    for (label, kind, expected) in [
        (
            "a message",
            message("status: all done"),
            ReleasedMessageKind::Message {
                body: "status: all done".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
                in_reply_to: None,
            },
        ),
        (
            "a fenced message",
            fenced_message("status: all done"),
            ReleasedMessageKind::IncarnationFencedMessage {
                body: "status: all done".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
                expected_recipient: recipient(),
            },
        ),
    ] {
        let (id, bytes) = sent_bytes(&sender, kind, &SignedKindExtras::marks(both_marks()));

        let released: ReleasedEnvelope = ciborium::from_reader(bytes.as_slice())
            .expect("a released reader decodes the envelope");
        assert_eq!(released.kind, expected, "{label}");
        assert_eq!(released.id, id, "{label}");
        let received = received_frame(&bytes);
        assert!(
            received.verify_signature(),
            "{label}: the frame as received verifies"
        );
        assert!(
            !released.verify(),
            "{label}: the released typed envelope cannot rebuild the signed bytes"
        );
        assert!(
            !received.envelope.verify(),
            "{label}: nor can this build's typed envelope"
        );
        assert_eq!(
            SignedKindExtras::of_received(&received),
            SignedKindExtras::marks(both_marks()),
            "{label}: this build reads the marks back from the received bytes"
        );
    }
}

/// An acknowledgement of this build that names what it took, read by a
/// released peer: it decodes into the same acknowledgement without the
/// entry, and the frame as received verifies.
#[test]
fn a_released_reader_takes_an_acknowledgement_that_names_marks_as_an_ordinary_one() {
    let receiver = Keypair::generate();
    let answered = Uuid::new_v4();
    let took = SignedKindExtras::took(Some(vec![
        PeerMessageMember::Brief,
        PeerMessageMember::Attachments,
    ]));
    let (_, bytes) = sent_bytes(
        &receiver,
        MessageKind::Ack {
            in_reply_to: answered,
        },
        &took,
    );

    let released: ReleasedEnvelope =
        ciborium::from_reader(bytes.as_slice()).expect("a released reader decodes the envelope");
    assert_eq!(
        released.kind,
        ReleasedMessageKind::Ack {
            in_reply_to: answered
        }
    );
    let received = received_frame(&bytes);
    assert!(
        received.verify_signature(),
        "the frame as received verifies"
    );
    assert!(!released.verify());
    assert_eq!(SignedKindExtras::of_received(&received), took);
}

/// A message and an acknowledgement written by a released peer, read by
/// this build: the message has no mark, the acknowledgement names nothing,
/// both verify as received and by the typed envelope, and this build signs
/// and writes the same bytes for them.
#[test]
fn this_build_reads_a_released_writers_message_and_acknowledgement_unchanged() {
    let sender = Keypair::generate();
    let answered = Uuid::new_v4();
    for (label, released_kind, expected) in [
        (
            "a message",
            ReleasedMessageKind::Message {
                body: "hello".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: Some(HandlingMode::Queue),
                objective_id: None,
                in_reply_to: Some(answered),
            },
            MessageKind::Message {
                body: "hello".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: Some(HandlingMode::Queue),
                objective_id: None,
                in_reply_to: Some(answered),
            },
        ),
        (
            "an acknowledgement",
            ReleasedMessageKind::Ack {
                in_reply_to: answered,
            },
            MessageKind::Ack {
                in_reply_to: answered,
            },
        ),
    ] {
        let mut released = ReleasedEnvelope {
            id: Uuid::new_v4(),
            from: sender.public_key(),
            to: PubKey::new([2u8; 32]),
            kind: released_kind,
            sig: Signature::new([0u8; 64]),
        };
        released.sign(&sender);
        assert!(
            released.verify(),
            "{label}: the released writer's own check"
        );
        let bytes = wire_bytes(&released);

        let frame = received_frame(&bytes);
        assert_eq!(frame.envelope.kind, expected, "{label}: read as released");
        assert!(frame.verify_signature(), "{label}: verifies as received");
        assert!(
            frame.envelope.verify(),
            "{label}: verifies by the typed envelope"
        );
        assert!(
            SignedKindExtras::of_received(&frame).is_empty(),
            "{label}: carries no mark and names none"
        );
        assert_eq!(
            frame.envelope.signable_bytes(),
            released.signable_bytes(),
            "{label}: this build signs the released bytes"
        );
        assert_eq!(
            wire_bytes(&frame.envelope),
            bytes,
            "{label}: this build writes the released bytes"
        );
    }
}

/// A received marked envelope written again from its typed form has lost
/// the marks its signature covers: it does not verify as received, so a
/// receiver that authenticates refuses it and never delivers it unmarked.
#[test]
fn a_marked_envelope_written_again_from_its_typed_form_does_not_verify() {
    let sender = Keypair::generate();
    let (_, bytes) = sent_bytes(
        &sender,
        message("status: all done"),
        &SignedKindExtras::marks(both_marks()),
    );
    let received = received_frame(&bytes);
    assert!(received.verify_signature());

    let rewritten = wire_bytes(&received.envelope);
    assert_ne!(rewritten, bytes);
    let again = received_frame(&rewritten);
    assert!(SignedKindExtras::of_received(&again).is_empty());
    assert!(
        !again.verify_signature(),
        "the envelope without its signed marks does not verify"
    );
}

/// Marks changed, removed or added after signing fail the check of the
/// frame as received.
#[test]
fn marks_changed_removed_or_added_after_signing_fail_the_check_as_received() {
    let sender = Keypair::generate();
    let (_, marked) = sent_bytes(
        &sender,
        message("status: all done"),
        &SignedKindExtras::marks(both_marks()),
    );
    assert!(received_frame(&marked).verify_signature());

    let other_marks = Value::serialized(&PeerMessageMarks::default().with_brief(PeerBrief::new(
        PeerBriefTopic::parse("another topic").expect("a topic"),
    )))
    .expect("marks encode");
    let changed = with_kind_edited(&marked, |kind| {
        for (key, value) in kind.iter_mut() {
            if key.as_text() == Some("marks") {
                *value = other_marks.clone();
            }
        }
    });
    let changed = received_frame(&changed);
    assert!(
        !SignedKindExtras::of_received(&changed).marks.is_empty(),
        "the changed marks are readable, so only the check refuses them"
    );
    assert!(!changed.verify_signature(), "changed marks");

    let removed = with_kind_edited(&marked, |kind| {
        kind.retain(|(key, _)| key.as_text() != Some("marks"));
    });
    assert!(
        !received_frame(&removed).verify_signature(),
        "removed marks"
    );

    let mut plain = unsigned(&sender, message("status: all done"));
    plain.sign(&sender);
    let plain = wire_bytes(&plain);
    assert!(received_frame(&plain).verify_signature());
    let added = with_kind_edited(&plain, |kind| {
        kind.push((Value::Text("marks".to_string()), other_marks.clone()));
    });
    let added = received_frame(&added);
    assert!(!SignedKindExtras::of_received(&added).marks.is_empty());
    assert!(!added.verify_signature(), "added marks");

    let ack_sender = Keypair::generate();
    let mut ack = unsigned(
        &ack_sender,
        MessageKind::Ack {
            in_reply_to: Uuid::new_v4(),
        },
    );
    ack.sign(&ack_sender);
    let ack = wire_bytes(&ack);
    let naming = with_kind_edited(&ack, |kind| {
        kind.push((
            Value::Text("took".to_string()),
            Value::serialized(&Some(vec![PeerMessageMember::Brief])).expect("members encode"),
        ));
    });
    assert!(
        !received_frame(&naming).verify_signature(),
        "an acknowledgement given taken marks after signing"
    );
}

/// The marks ride a peer message, plain or fenced, and the taken marks an
/// acknowledgement: no frame is built for another kind, so a request, a
/// response or a lifecycle notice cannot be sent with marks, and an entry on
/// a kind it does not ride is read as nothing.
#[test]
fn the_extras_ride_only_the_kinds_they_belong_to() {
    let sender = Keypair::generate();
    let marks = SignedKindExtras::marks(both_marks());
    let took = SignedKindExtras::took(Some(vec![
        PeerMessageMember::Brief,
        PeerMessageMember::Attachments,
    ]));
    let request = MessageKind::Request {
        intent: "review".to_string(),
        params: serde_json::json!({}),
        blocks: None,
        reply_endpoint: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
    };
    let response = MessageKind::Response {
        in_reply_to: Uuid::new_v4(),
        status: Status::Completed,
        result: serde_json::json!({}),
        blocks: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
    };
    let lifecycle = MessageKind::Lifecycle {
        kind: PeerLifecycleKind::PeerAdded,
        params: serde_json::json!({}),
    };
    let ack = MessageKind::Ack {
        in_reply_to: Uuid::new_v4(),
    };
    for kind in [&request, &response, &lifecycle, &ack] {
        assert!(!marks.fits(kind), "{kind:?}");
        assert!(
            marks
                .frame(unsigned(&sender, kind.clone()), Some(&sender))
                .is_none(),
            "{kind:?}"
        );
    }
    for kind in [
        &request,
        &response,
        &lifecycle,
        &message("hello"),
        &fenced_message("hello"),
    ] {
        assert!(!took.fits(kind), "{kind:?}");
        assert!(
            took.frame(unsigned(&sender, kind.clone()), Some(&sender))
                .is_none(),
            "{kind:?}"
        );
    }

    // A request whose kind map was given marks by its signer, and a message
    // given taken marks: signed, verified, and read as nothing.
    let marks_value = Value::serialized(&both_marks()).expect("marks encode");
    let took_value = Value::serialized(&Some(vec![
        PeerMessageMember::Brief,
        PeerMessageMember::Attachments,
    ]))
    .expect("members encode");
    for (kind, key, value) in [
        (request, "marks", marks_value),
        (message("hello"), "took", took_value),
    ] {
        let bytes = signed_with_kind_entry(&sender, kind, key, value);
        let received = received_frame(&bytes);
        assert!(received.verify_signature(), "{key}");
        assert!(
            SignedKindExtras::of_received(&received).is_empty(),
            "{key} on a kind it does not ride is nothing"
        );
    }
}

/// Reading is tolerant: a marks entry of another shape is no mark, a mark
/// that does not read is absent while the mark beside it is read, and a mark
/// of a name this build does not know is passed over. None makes the frame
/// fail: the message is the ordinary message it also is.
#[test]
fn a_mark_that_does_not_read_is_absent_and_the_frame_still_verifies() {
    let sender = Keypair::generate();
    let attachments = Value::serialized(&both_marks().attachments).expect("attachments encode");
    let empty_topic = Value::Map(vec![(
        Value::Text("topic".to_string()),
        Value::Text(String::new()),
    )]);
    let cases: Vec<(&str, Value, PeerMessageMarks)> = vec![
        (
            "marks as a number",
            Value::Integer(7.into()),
            PeerMessageMarks::default(),
        ),
        (
            "marks as a list",
            Value::Array(vec![Value::Text("status".to_string())]),
            PeerMessageMarks::default(),
        ),
        (
            "a brief this build refuses beside attachments it reads",
            Value::Map(vec![
                (Value::Text("brief".to_string()), empty_topic),
                (Value::Text("attachments".to_string()), attachments),
            ]),
            PeerMessageMarks::default().with_attachments(
                both_marks()
                    .attachments
                    .expect("the attachments of both marks"),
            ),
        ),
        (
            "a mark of another name beside a brief",
            Value::Map(vec![
                (
                    Value::Text("a_later_mark".to_string()),
                    Value::Bytes(vec![1, 2, 3]),
                ),
                (
                    Value::Text("brief".to_string()),
                    Value::Map(vec![(
                        Value::Text("topic".to_string()),
                        Value::Text("status".to_string()),
                    )]),
                ),
            ]),
            PeerMessageMarks::default().with_brief(PeerBrief::new(
                PeerBriefTopic::parse("status").expect("a topic"),
            )),
        ),
    ];
    for (label, marks_value, expected) in cases {
        let bytes =
            signed_with_kind_entry(&sender, message("status: all done"), "marks", marks_value);

        let received = received_frame(&bytes);
        assert_eq!(
            received.envelope.kind,
            message("status: all done"),
            "{label}: the message is read"
        );
        assert!(received.verify_signature(), "{label}: the frame verifies");
        assert_eq!(
            SignedKindExtras::of_received(&received).marks,
            expected,
            "{label}"
        );
    }
}

/// The frame size limit counts the marks: a message that fits the limit
/// without them and exceeds it with them is refused by the sender's encoder
/// and by a receiver's decoder.
#[test]
fn the_frame_size_limit_counts_the_marks() {
    let sender = Keypair::generate();
    let limit = 1024u32;
    let mut plain = unsigned(&sender, message("status: all done"));
    plain.sign(&sender);
    let mut written = BytesMut::new();
    TransportCodec::new(limit)
        .encode(EnvelopeFrame::from_envelope(plain), &mut written)
        .expect("the message without marks fits the limit");

    let large = PeerMessageMarks::default().with_attachments(vec![PeerAttachment::too_large(
        Some("n".repeat(2048)),
        "application/pdf",
        7_000_000,
        1_048_576,
    )]);
    let marked = SignedKindExtras::marks(large)
        .frame(
            unsigned(&sender, message("status: all done")),
            Some(&sender),
        )
        .expect("the marks ride a message");
    assert!(marked.raw.len() > limit as usize);
    let marked_bytes = marked.raw.as_ref().to_vec();
    let mut refused = BytesMut::new();
    let error = TransportCodec::new(limit)
        .encode(marked, &mut refused)
        .expect_err("the marked frame exceeds the limit");
    assert!(error.to_string().contains("message too large"), "{error}");
    assert!(refused.is_empty(), "nothing is written");

    let mut arriving = BytesMut::new();
    arriving.extend_from_slice(
        &u32::try_from(marked_bytes.len())
            .expect("length fits")
            .to_be_bytes(),
    );
    arriving.extend_from_slice(&marked_bytes);
    let error = TransportCodec::new(limit)
        .decode(&mut arriving)
        .expect_err("a receiver with the limit refuses the frame");
    assert!(error.to_string().contains("message too large"), "{error}");
}

/// Without a keypair the frame is written unsigned, as the released path
/// leaves an envelope when peers are not authenticated; with no extras there
/// is nothing to add; and a frame built in this process, which has no
/// received bytes, carries none.
#[test]
fn a_frame_without_received_bytes_carries_no_extras() {
    let sender = Keypair::generate();
    assert!(SignedKindExtras::default().is_empty());
    assert!(SignedKindExtras::marks(PeerMessageMarks::default()).is_empty());
    assert!(SignedKindExtras::took(None).is_empty());

    let unsigned_frame = SignedKindExtras::marks(both_marks())
        .frame(unsigned(&sender, message("hello")), None)
        .expect("the marks ride a message");
    assert_eq!(unsigned_frame.envelope.sig, Signature::new([0u8; 64]));
    assert!(!received_frame(&unsigned_frame.raw[..]).verify_signature());

    let mut built = unsigned(&sender, message("hello"));
    built.sign(&sender);
    assert!(SignedKindExtras::of_received(&EnvelopeFrame::from_envelope(built)).is_empty());
}
