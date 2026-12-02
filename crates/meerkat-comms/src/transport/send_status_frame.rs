//! The signed frame of a sender's read of its own send.
//!
//! A status question and its answer are not messages and are not envelopes.
//! They travel as frames of their own type: a [`SendStatusFrame`] is a CBOR
//! map with the members `id`, `from`, `to`, `send_status` and `sig`,
//! length-prefixed on a connection exactly like an envelope. It has no
//! `kind` member, so a receiver that reads only envelopes cannot decode it
//! and ends the connection at that frame, before anything is verified,
//! resolved or admitted. Every release before this read does that, and its
//! asker reads "cannot answer".
//!
//! The signature covers the canonical CBOR of
//! `[SIGNING_DOMAIN, id, from, to, send_status]`. The leading text makes the
//! signed array five long, never equal to an envelope's four
//! (`[id, from, to, kind]`), so neither signature verifies as the other.

use std::io;
use std::sync::Arc;

use bytes::{Bytes, BytesMut};
use ciborium::value::Value;
use serde::{Deserialize, Serialize};
use tokio_util::codec::{Decoder, Encoder};
use uuid::Uuid;

use super::MAX_PAYLOAD_SIZE;
use super::codec::{
    EnvelopeFrame, TransportCodec, put_cbor_frame, split_raw_frame, verify_received_members,
};
use crate::identity::{Keypair, PubKey, Signature};
use crate::types::{Envelope, SendStatusAnswer, canonical_cbor_bytes};

/// The first element of the array a status frame's signature covers.
const SIGNING_DOMAIN: &str = "meerkat.send_status.v1";

/// What a status frame carries: the question or its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum SendStatusBody {
    /// A sender asks what became of the input it sent this peer earlier:
    /// `envelope_id` is the id that send returned.
    Query { envelope_id: Uuid },
    /// The receiver's answer: `in_reply_to` is the id of the question's
    /// frame. Only ever read on the connection that carried the question.
    Answer {
        in_reply_to: Uuid,
        answer: SendStatusAnswer,
    },
}

/// One signed frame of a send status read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SendStatusFrame {
    /// This frame's own id.
    pub(crate) id: Uuid,
    /// The key of the side that wrote it.
    pub(crate) from: PubKey,
    /// The key it is addressed to.
    pub(crate) to: PubKey,
    pub(crate) send_status: SendStatusBody,
    /// Ed25519 signature over the canonical CBOR of
    /// `[SIGNING_DOMAIN, id, from, to, send_status]`.
    pub(crate) sig: Signature,
}

impl SendStatusFrame {
    /// A frame with a new id and no signature.
    pub(crate) fn unsigned(from: PubKey, to: PubKey, send_status: SendStatusBody) -> Self {
        Self {
            id: Uuid::new_v4(),
            from,
            to,
            send_status,
            sig: Signature::new([0u8; 64]),
        }
    }

    /// A frame with a new id, written and signed by `keypair`.
    pub(crate) fn signed(keypair: &Keypair, to: PubKey, send_status: SendStatusBody) -> Self {
        let mut frame = Self::unsigned(keypair.public_key(), to, send_status);
        frame.sign(keypair);
        frame
    }

    fn signable_bytes(&self) -> Vec<u8> {
        let signable = (
            SIGNING_DOMAIN,
            &self.id,
            &self.from,
            &self.to,
            &self.send_status,
        );
        match Value::serialized(&signable) {
            Ok(value) => canonical_cbor_bytes(value),
            Err(_) => Vec::new(),
        }
    }

    /// Sign the frame with `keypair`, replacing its signature.
    pub(crate) fn sign(&mut self, keypair: &Keypair) {
        let bytes = self.signable_bytes();
        self.sig = if bytes.is_empty() {
            Signature::new([0u8; 64])
        } else {
            keypair.sign(&bytes)
        };
    }
}

/// A status frame as it was received, with the bytes it was decoded from.
#[derive(Debug, Clone)]
pub(crate) struct ReceivedSendStatusFrame {
    pub(crate) frame: SendStatusFrame,
    raw: Arc<Bytes>,
}

impl ReceivedSendStatusFrame {
    /// Verify the frame's signature over the bytes as received, by the rule
    /// the envelope's own check applies
    /// ([`verify_received_members`]): every entry of `send_status` is
    /// covered, including one this build does not know, and a map keyed by
    /// anything but a text string, or holding the same key twice, is
    /// refused.
    pub(crate) fn verify_signature(&self) -> bool {
        verify_received_members(
            self.raw.as_ref().as_ref(),
            Some(SIGNING_DOMAIN),
            ["id", "from", "to", "send_status"],
            &self.frame.from,
            &self.frame.sig,
        )
    }
}

/// One frame read off a peer connection: an envelope, or a frame of a send
/// status read.
#[derive(Debug, Clone)]
pub(crate) enum PeerFrame {
    Envelope(EnvelopeFrame),
    SendStatus(ReceivedSendStatusFrame),
}

/// The codec of a connection that carries envelopes and status frames.
///
/// A frame is read as an envelope first, so every envelope decodes exactly
/// as the envelope codec decodes it; only a frame that is no envelope is
/// tried as a status frame. A frame that is neither fails with the
/// envelope codec's own error.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PeerFrameCodec {
    envelopes: TransportCodec,
    max_payload_size: u32,
}

impl PeerFrameCodec {
    pub(crate) fn new(max_payload_size: u32) -> Self {
        Self {
            envelopes: TransportCodec::new(max_payload_size),
            max_payload_size: max_payload_size.min(MAX_PAYLOAD_SIZE),
        }
    }
}

impl Decoder for PeerFrameCodec {
    type Item = PeerFrame;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        let Some(raw) = split_raw_frame(src, self.max_payload_size)? else {
            return Ok(None);
        };
        let not_an_envelope = match ciborium::from_reader::<Envelope, _>(raw.as_ref().as_ref()) {
            Ok(envelope) => return Ok(Some(PeerFrame::Envelope(EnvelopeFrame { envelope, raw }))),
            Err(error) => error,
        };
        match ciborium::from_reader::<SendStatusFrame, _>(raw.as_ref().as_ref()) {
            Ok(frame) => Ok(Some(PeerFrame::SendStatus(ReceivedSendStatusFrame {
                frame,
                raw,
            }))),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("CBOR decode error: {not_an_envelope}"),
            )),
        }
    }
}

impl Encoder<EnvelopeFrame> for PeerFrameCodec {
    type Error = io::Error;

    fn encode(&mut self, item: EnvelopeFrame, dst: &mut BytesMut) -> Result<(), Self::Error> {
        self.envelopes.encode(item, dst)
    }
}

impl Encoder<SendStatusFrame> for PeerFrameCodec {
    type Error = io::Error;

    fn encode(&mut self, item: SendStatusFrame, dst: &mut BytesMut) -> Result<(), Self::Error> {
        put_cbor_frame(&item, dst, self.max_payload_size)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::codec::test_frames::{frame_bytes, text};
    use super::*;
    use crate::types::MessageKind;

    fn question(from: &Keypair, to: PubKey) -> SendStatusFrame {
        SendStatusFrame::signed(
            from,
            to,
            SendStatusBody::Query {
                envelope_id: Uuid::new_v4(),
            },
        )
    }

    fn encoded(frame: SendStatusFrame) -> BytesMut {
        let mut bytes = BytesMut::new();
        PeerFrameCodec::new(MAX_PAYLOAD_SIZE)
            .encode(frame, &mut bytes)
            .expect("the frame encodes");
        bytes
    }

    fn received(mut bytes: BytesMut) -> ReceivedSendStatusFrame {
        match PeerFrameCodec::new(MAX_PAYLOAD_SIZE)
            .decode(&mut bytes)
            .expect("the frame decodes")
            .expect("one whole frame")
        {
            PeerFrame::SendStatus(received) => received,
            PeerFrame::Envelope(frame) => panic!("read as an envelope: {:?}", frame.envelope),
        }
    }

    /// A question and each answer survive the wire and verify as received.
    #[test]
    fn a_status_frame_round_trips_and_verifies_as_received() {
        let asker = Keypair::generate();
        let peer = Keypair::generate();
        let asked = question(&asker, peer.public_key());
        let read = received(encoded(asked.clone()));
        assert_eq!(read.frame, asked);
        assert!(read.verify_signature());

        for answer in [
            SendStatusAnswer::Known {
                status: meerkat_core::ReceivedPeerInputStatus {
                    state: meerkat_core::PeerSendState::Queued,
                    queued_for_ms: Some(1_500),
                },
            },
            SendStatusAnswer::NotKnown,
            SendStatusAnswer::CannotAnswer,
        ] {
            let reply = SendStatusFrame::signed(
                &peer,
                asker.public_key(),
                SendStatusBody::Answer {
                    in_reply_to: asked.id,
                    answer,
                },
            );
            let read = received(encoded(reply.clone()));
            assert_eq!(read.frame, reply);
            assert!(read.verify_signature());
        }
    }

    /// The codec of every earlier release, which reads only envelopes,
    /// fails a status frame; the either-frame codec still reads an envelope
    /// as an envelope.
    #[test]
    fn the_envelope_codec_fails_a_status_frame_and_an_envelope_stays_an_envelope() {
        let asker = Keypair::generate();
        let peer = Keypair::generate().public_key();
        let mut bytes = encoded(question(&asker, peer));
        let failed = TransportCodec::new(MAX_PAYLOAD_SIZE)
            .decode(&mut bytes)
            .expect_err("a status frame is no envelope");
        assert_eq!(failed.kind(), io::ErrorKind::InvalidData);

        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: asker.public_key(),
            to: peer,
            kind: MessageKind::Ack {
                in_reply_to: Uuid::new_v4(),
            },
            sig: Signature::new([0u8; 64]),
        };
        envelope.sign(&asker);
        let mut bytes = BytesMut::new();
        TransportCodec::new(MAX_PAYLOAD_SIZE)
            .encode(EnvelopeFrame::from_envelope(envelope.clone()), &mut bytes)
            .expect("the envelope encodes");
        match PeerFrameCodec::new(MAX_PAYLOAD_SIZE)
            .decode(&mut bytes)
            .expect("the envelope decodes")
            .expect("one whole frame")
        {
            PeerFrame::Envelope(frame) => {
                assert_eq!(frame.envelope, envelope);
                assert!(frame.verify_signature());
            }
            PeerFrame::SendStatus(read) => panic!("read as a status frame: {:?}", read.frame),
        }
    }

    /// The signature covers the body, the two keys and the frame's id, and
    /// it is not an envelope's signature over the same members.
    #[test]
    fn a_status_frames_signature_covers_every_member_and_is_no_envelope_signature() {
        let asker = Keypair::generate();
        let peer = Keypair::generate().public_key();
        let asked = question(&asker, peer);

        let mut other_id = asked.clone();
        other_id.id = Uuid::new_v4();
        let mut other_addressee = asked.clone();
        other_addressee.to = Keypair::generate().public_key();
        let mut other_signer = asked.clone();
        other_signer.from = Keypair::generate().public_key();
        let mut other_body = asked.clone();
        other_body.send_status = SendStatusBody::Query {
            envelope_id: Uuid::new_v4(),
        };
        for (case, altered) in [
            ("another frame id", other_id),
            ("another addressee", other_addressee),
            ("another signer's key", other_signer),
            ("another asked id", other_body),
        ] {
            assert!(
                !received(encoded(altered)).verify_signature(),
                "{case} under the first frame's signature does not verify"
            );
        }
        let unsigned = SendStatusFrame::unsigned(asker.public_key(), peer, asked.send_status);
        assert!(!received(encoded(unsigned)).verify_signature());

        // The same four members signed the way an envelope signs them are
        // not this frame's signature: the signed array differs in length
        // and in its first element.
        let as_an_envelope_signs = canonical_cbor_bytes(
            Value::serialized(&(&asked.id, &asked.from, &asked.to, &asked.send_status))
                .expect("the members serialize"),
        );
        let mut cross_signed = asked;
        cross_signed.sig = asker.sign(&as_an_envelope_signs);
        assert!(!received(encoded(cross_signed)).verify_signature());
    }

    /// The status frame map `sender` writes to `to`: signed over
    /// `signed_body` exactly as given, with `sent_body` on the wire.
    fn signed_status_map(
        sender: &Keypair,
        to: &PubKey,
        signed_body: Value,
        sent_body: Value,
    ) -> Vec<(Value, Value)> {
        let id = Value::serialized(&Uuid::new_v4()).expect("id encodes");
        let from = Value::serialized(&sender.public_key()).expect("sender key encodes");
        let to = Value::serialized(to).expect("recipient key encodes");
        let signable = canonical_cbor_bytes(Value::Array(vec![
            text(SIGNING_DOMAIN),
            id.clone(),
            from.clone(),
            to.clone(),
            signed_body,
        ]));
        let sig = Value::serialized(&sender.sign(&signable)).expect("signature encodes");
        vec![
            (text("id"), id),
            (text("from"), from),
            (text("to"), to),
            (text("send_status"), sent_body),
            (text("sig"), sig),
        ]
    }

    /// A question's body followed by `extra`, in order.
    fn query_body(extra: Vec<(Value, Value)>) -> Value {
        let mut entries = vec![
            (text("type"), text("query")),
            (
                text("envelope_id"),
                Value::serialized(&Uuid::new_v4()).expect("id encodes"),
            ),
        ];
        entries.extend(extra);
        Value::Map(entries)
    }

    fn decode_raw(entries: Vec<(Value, Value)>) -> io::Result<Option<PeerFrame>> {
        let mut bytes = BytesMut::from(frame_bytes(entries).as_slice());
        PeerFrameCodec::new(MAX_PAYLOAD_SIZE).decode(&mut bytes)
    }

    /// The signature is checked over the frame as received: a signed member
    /// of the body that this build does not know is covered, and the same
    /// member altered after signing does not verify.
    #[test]
    fn a_signed_body_member_this_build_does_not_know_is_covered_as_received() {
        let asker = Keypair::generate();
        let peer = Keypair::generate().public_key();
        let body = query_body(vec![(text("future_member"), text("kept"))]);
        let kept = signed_status_map(&asker, &peer, body.clone(), body);
        match decode_raw(kept).expect("the frame decodes") {
            Some(PeerFrame::SendStatus(read)) => {
                assert!(matches!(
                    read.frame.send_status,
                    SendStatusBody::Query { .. }
                ));
                assert!(
                    read.verify_signature(),
                    "the signature covers the member as received"
                );
            }
            other => panic!("not a status frame: {other:?}"),
        }

        let altered = signed_status_map(
            &asker,
            &peer,
            query_body(vec![(text("future_member"), text("kept"))]),
            query_body(vec![(text("future_member"), text("altered"))]),
        );
        match decode_raw(altered).expect("the frame decodes") {
            Some(PeerFrame::SendStatus(read)) => assert!(!read.verify_signature()),
            other => panic!("not a status frame: {other:?}"),
        }
    }

    /// A body that holds the same key twice is refused: at the typed decode
    /// or, where that takes it, at the signature check.
    #[test]
    fn a_repeated_key_in_a_status_body_is_refused() {
        let asker = Keypair::generate();
        let peer = Keypair::generate().public_key();
        let body = query_body(vec![
            (text("future_member"), text("one")),
            (text("future_member"), text("two")),
        ]);
        let entries = signed_status_map(&asker, &peer, body.clone(), body);
        match decode_raw(entries) {
            Ok(Some(PeerFrame::SendStatus(read))) => assert!(!read.verify_signature()),
            Ok(other) => panic!("read as something else: {other:?}"),
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::InvalidData),
        }
    }

    /// A map that carries a `kind` is an envelope, whatever else it
    /// carries: the envelope is tried first, so a status member beside a
    /// kind is an unknown member of an envelope and nothing more.
    #[test]
    fn a_map_with_a_kind_and_a_status_member_is_read_as_an_envelope() {
        let sender = Keypair::generate();
        let peer = Keypair::generate().public_key();
        let mut entries = signed_status_map(&sender, &peer, query_body(vec![]), query_body(vec![]));
        entries.push((
            text("kind"),
            Value::Map(vec![
                (text("type"), text("ack")),
                (
                    text("in_reply_to"),
                    Value::serialized(&Uuid::new_v4()).expect("id encodes"),
                ),
            ]),
        ));
        match decode_raw(entries).expect("the frame decodes") {
            Some(PeerFrame::Envelope(frame)) => {
                assert!(matches!(frame.envelope.kind, MessageKind::Ack { .. }));
                assert!(
                    !frame.verify_signature(),
                    "a status frame's signature is not an envelope's"
                );
            }
            other => panic!("not an envelope: {other:?}"),
        }
    }

    /// A frame that is neither an envelope nor a status frame fails with the
    /// envelope codec's own error.
    #[test]
    fn a_frame_that_is_neither_fails_as_the_envelope_codec_fails_it() {
        let bytes = frame_bytes(vec![(text("hello"), text("world"))]);
        let by_the_envelope_codec = TransportCodec::new(MAX_PAYLOAD_SIZE)
            .decode(&mut BytesMut::from(bytes.as_slice()))
            .expect_err("no envelope");
        let by_this_codec = PeerFrameCodec::new(MAX_PAYLOAD_SIZE)
            .decode(&mut BytesMut::from(bytes.as_slice()))
            .expect_err("neither frame");
        assert_eq!(by_this_codec.kind(), by_the_envelope_codec.kind());
        assert_eq!(by_this_codec.to_string(), by_the_envelope_codec.to_string());
    }

    /// The names on the wire.
    #[test]
    fn the_wire_members_of_a_status_frame() {
        let asker = Keypair::generate();
        let peer = Keypair::generate().public_key();
        let asked = question(&asker, peer);
        let Value::Map(entries) = Value::serialized(&asked).expect("the frame serializes") else {
            panic!("a status frame is a map");
        };
        let mut members: Vec<String> = entries
            .iter()
            .map(|(key, _)| key.as_text().expect("text keys").to_string())
            .collect();
        members.sort_unstable();
        assert_eq!(members, ["from", "id", "send_status", "sig", "to"]);

        let SendStatusBody::Query { envelope_id } = asked.send_status else {
            panic!("a question");
        };
        assert_eq!(
            serde_json::to_value(asked.send_status).expect("json"),
            serde_json::json!({ "type": "query", "envelope_id": envelope_id })
        );
        let question_id = Uuid::new_v4();
        let answer = |answer| {
            serde_json::to_value(SendStatusBody::Answer {
                in_reply_to: question_id,
                answer,
            })
            .expect("json")
        };
        assert_eq!(
            answer(SendStatusAnswer::Known {
                status: meerkat_core::ReceivedPeerInputStatus {
                    state: meerkat_core::PeerSendState::Queued,
                    queued_for_ms: Some(1_500),
                },
            }),
            serde_json::json!({
                "type": "answer",
                "in_reply_to": question_id,
                "answer": {
                    "kind": "known",
                    "status": { "state": "queued", "queued_for_ms": 1_500 },
                },
            })
        );
        assert_eq!(
            answer(SendStatusAnswer::Known {
                status: meerkat_core::ReceivedPeerInputStatus {
                    state: meerkat_core::PeerSendState::RunFailed,
                    queued_for_ms: None,
                },
            })["answer"],
            serde_json::json!({ "kind": "known", "status": { "state": "run_failed" } })
        );
        assert_eq!(
            answer(SendStatusAnswer::NotKnown),
            serde_json::json!({
                "type": "answer",
                "in_reply_to": question_id,
                "answer": { "kind": "not_known" },
            })
        );
        assert_eq!(
            answer(SendStatusAnswer::CannotAnswer),
            serde_json::json!({
                "type": "answer",
                "in_reply_to": question_id,
                "answer": { "kind": "cannot_answer" },
            })
        );
    }
}
