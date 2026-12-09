use std::io;
use std::sync::Arc;

use bytes::{Buf, BufMut, Bytes, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

use ciborium::value::Value;

use crate::identity::{PubKey, Signature};
use crate::types::Envelope;

use super::MAX_PAYLOAD_SIZE;

/// Test support: which received frames were handed to a typed decode, the
/// step that builds an envelope's `kind` with everything in it, or a status
/// frame's body. A row asks for its own frame by the frame's payload bytes.
#[cfg(test)]
#[allow(clippy::expect_used)]
pub(crate) mod typed_decode_probe {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock, PoisonError};

    use ciborium::value::Value;

    use crate::identity::{PubKey, Signature};

    fn attempted_frames() -> &'static Mutex<HashSet<Vec<u8>>> {
        static ATTEMPTED: OnceLock<Mutex<HashSet<Vec<u8>>>> = OnceLock::new();
        ATTEMPTED.get_or_init(|| Mutex::new(HashSet::new()))
    }

    /// Called by every typed decode of a received frame, first thing.
    pub(crate) fn record(raw: &[u8]) {
        attempted_frames()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(raw.to_vec());
    }

    /// Whether the frame with this payload was handed to the typed decode.
    pub(crate) fn attempted(raw: &[u8]) -> bool {
        attempted_frames()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(raw)
    }

    /// A `kind` no build knows.
    fn unknown_kind() -> Value {
        Value::Map(vec![(
            Value::Text("type".to_string()),
            Value::Text("a_kind_no_build_knows".to_string()),
        )])
    }

    /// The payload of a frame that has an envelope's five members and a
    /// `kind` no build knows, so the typed decode refuses it.
    pub(crate) fn unknown_kind_payload(
        id: uuid::Uuid,
        from: &PubKey,
        to: &PubKey,
        sig: &Signature,
    ) -> Vec<u8> {
        let text = |text: &str| Value::Text(text.to_string());
        let tree = Value::Map(vec![
            (text("id"), Value::serialized(&id).expect("id encodes")),
            (text("from"), Value::serialized(from).expect("key encodes")),
            (text("to"), Value::serialized(to).expect("key encodes")),
            (text("kind"), unknown_kind()),
            (
                text("sig"),
                Value::serialized(sig).expect("signature encodes"),
            ),
        ]);
        let mut payload = Vec::new();
        ciborium::into_writer(&tree, &mut payload).expect("the tree encodes");
        payload
    }

    /// The bytes a sender signs for the frame [`unknown_kind_payload`] makes
    /// of the same id and keys.
    pub(crate) fn unknown_kind_signable(id: uuid::Uuid, from: &PubKey, to: &PubKey) -> Vec<u8> {
        crate::types::canonical_cbor_bytes(Value::Array(vec![
            Value::serialized(&id).expect("id encodes"),
            Value::serialized(from).expect("key encodes"),
            Value::serialized(to).expect("key encodes"),
            unknown_kind(),
        ]))
    }

    /// `payload` behind its four byte length, as it travels.
    pub(crate) fn framed(payload: &[u8]) -> Vec<u8> {
        let length = u32::try_from(payload.len()).expect("a test frame is short");
        let mut bytes = length.to_be_bytes().to_vec();
        bytes.extend_from_slice(payload);
        bytes
    }
}

#[derive(Debug, Clone)]
pub struct EnvelopeFrame {
    pub envelope: Envelope,
    pub raw: Arc<Bytes>,
}

impl EnvelopeFrame {
    pub fn from_envelope(envelope: Envelope) -> Self {
        Self {
            envelope,
            raw: Arc::new(Bytes::new()),
        }
    }

    /// Verify the envelope's signature over the frame as received.
    ///
    /// The signed tuple `[id, from, to, kind]` is rebuilt from the received
    /// CBOR map, so every entry of `kind` is covered, including entries the
    /// typed kind does not name: a sender may add an optional entry to a
    /// signed kind. The typed `envelope` comes from the same bytes and holds
    /// no such entry. The entries this build knows beside the typed members
    /// (the delivery marks of a peer message, and on an acknowledgement the
    /// marks its sender took) are read from these bytes after this check, by
    /// `crate::signed_extras` alone; any other entry reaches no behaviour. A map
    /// keyed by anything but a text string, or holding the same key twice, at
    /// any depth, is refused before canonicalization; otherwise a frame could
    /// verify one entry while the typed decode acts on the other. The bytes
    /// were already bounded by the codec's payload limit, and the value decode
    /// keeps the nesting limit of the codec's typed decode. A frame built
    /// locally has no received bytes and does not verify.
    pub fn verify_signature(&self) -> bool {
        verify_received_members(
            self.raw.as_ref().as_ref(),
            None,
            ["id", "from", "to", "kind"],
            &self.envelope.from,
            &self.envelope.sig,
        )
    }
}

/// Verify `sig` by `from` over a signed frame as received.
///
/// The signed array is `domain`, where the frame's type has one, followed
/// by the values of `members` in that order, each taken as it stands in the
/// received CBOR map `raw`: every entry inside a member is covered,
/// including one this build does not know. A map keyed by anything but a
/// text string, or holding the same key twice, at any depth, is refused
/// before canonicalization, and so is a frame that lacks a member.
pub(crate) fn verify_received_members(
    raw: &[u8],
    domain: Option<&str>,
    members: [&str; 4],
    from: &PubKey,
    sig: &Signature,
) -> bool {
    let Ok(received) = ciborium::from_reader::<Value, _>(raw) else {
        return false;
    };
    verify_received_tree(received, domain, members, from, sig)
}

/// [`verify_received_members`] for a frame whose CBOR tree is already read.
fn verify_received_tree(
    received: Value,
    domain: Option<&str>,
    members: [&str; 4],
    from: &PubKey,
    sig: &Signature,
) -> bool {
    if has_ambiguous_map_key(&received) {
        return false;
    }
    let Value::Map(entries) = received else {
        return false;
    };
    let mut found: [Option<Value>; 4] = [None, None, None, None];
    for (key, value) in entries {
        let Some(key) = key.as_text() else {
            continue;
        };
        if let Some(slot) = members.iter().position(|member| *member == key) {
            found[slot] = Some(value);
        }
    }
    let mut signable = Vec::with_capacity(members.len() + 1);
    if let Some(domain) = domain {
        signable.push(Value::Text(domain.to_string()));
    }
    for value in found {
        let Some(value) = value else {
            return false;
        };
        signable.push(value);
    }
    let signable = crate::types::canonical_cbor_bytes(Value::Array(signable));
    !signable.is_empty() && from.verify(&signable, sig)
}

/// Whether any CBOR map in `value`, at any depth, has a key that is not a
/// plain text string, or the same key twice.
///
/// The typed decode names a field by more than its text: it skips a key's
/// tags, reads a byte string as the field's name and, inside a message kind,
/// can read an integer as the field's position. Every map this protocol
/// signs is keyed by text (struct fields, enum tags and JSON objects), so any
/// other key is refused rather than compared.
fn has_ambiguous_map_key(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(has_ambiguous_map_key),
        Value::Map(entries) => {
            let mut keys = Vec::with_capacity(entries.len());
            for (key, value) in entries {
                let Value::Text(key) = key else {
                    return true;
                };
                if has_ambiguous_map_key(value) {
                    return true;
                }
                keys.push(key.as_str());
            }
            keys.sort_unstable();
            keys.windows(2).any(|pair| pair[0] == pair[1])
        }
        Value::Tag(_, inner) => has_ambiguous_map_key(inner),
        _ => false,
    }
}

/// The type of an envelope's kind, by the name it has on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KindType {
    Message,
    IncarnationFencedMessage,
    Request,
    Lifecycle,
    Response,
    Ack,
}

impl KindType {
    /// The type a kind's `type` entry names, when this build reads it.
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "message" => Self::Message,
            "incarnation_fenced_message" => Self::IncarnationFencedMessage,
            "request" => Self::Request,
            "lifecycle" => Self::Lifecycle,
            "response" => Self::Response,
            "ack" => Self::Ack,
            _ => return None,
        })
    }
}

/// What a received frame says about itself before it is decoded into a typed
/// form: its id, who wrote it, to whom and under which signature. For an
/// envelope it also holds the type of the kind, when this build reads that
/// type, and the intent a request names.
#[derive(Debug, Clone)]
pub(crate) struct FrameHeader {
    pub(crate) id: uuid::Uuid,
    pub(crate) from: PubKey,
    pub(crate) to: PubKey,
    sig: Signature,
    kind_type: Option<KindType>,
    request_intent: Option<String>,
}

impl FrameHeader {
    /// The type of an envelope's kind. `None`: the frame is no envelope, or
    /// its kind is not a map whose `type` this build reads.
    pub(crate) fn kind_type(&self) -> Option<KindType> {
        self.kind_type
    }

    /// The intent of an envelope's kind, when the kind is a request.
    pub(crate) fn request_intent(&self) -> Option<&str> {
        self.request_intent.as_deref()
    }

    /// Whether a decoded frame's id, keys and signature are this header's.
    pub(crate) fn names(&self, id: uuid::Uuid, from: PubKey, to: PubKey, sig: Signature) -> bool {
        self.id == id && self.from == from && self.to == to && self.sig == sig
    }
}

/// A frame as it was received: its payload and the CBOR tree read from it.
///
/// This is everything a connection that authenticates its peer reads of a
/// frame before the frame is authenticated, and what bounds it:
///
/// - the frame's four byte length: a length above the frame limit (1 MiB,
///   [`MAX_PAYLOAD_SIZE`]) is refused before any payload is awaited
///   ([`split_raw_frame`]);
/// - the payload as a generic CBOR tree ([`Self::read`]), with nothing
///   decoded into a typed form: at most the frame limit in size, and at most
///   256 levels deep, the CBOR reader's own limit (a frame one level deeper
///   is refused);
/// - from that tree, by text key, the header ([`FrameHeader`]): `id`,
///   `from`, `to` and `sig`, and of an envelope's `kind` only its `type` and
///   a request's `intent`, each as the text it is;
/// - the signature check over the tree ([`Self::verify_envelope`]): the walk
///   that refuses a map key that is no text or that is repeated, the
///   canonical re-encoding of the signed members, and the signature itself.
///
/// The frame is decoded into its typed form only after the signature held
/// and the addressed inbox took its sender. The rows
/// `the_frame_reader_takes_a_frame_of_the_limit_and_refuses_one_byte_more`
/// and `the_checks_before_decode_of_the_deepest_frame_fit_a_small_stack` pin
/// the two limits, each at the limit and one past it.
#[derive(Debug)]
pub(crate) struct ReceivedFrame {
    raw: Arc<Bytes>,
    tree: Value,
}

impl ReceivedFrame {
    /// Read the CBOR tree of one frame's payload.
    pub(crate) fn read(raw: Arc<Bytes>) -> io::Result<Self> {
        let tree = ciborium::from_reader::<Value, _>(raw.as_ref().as_ref()).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("CBOR decode error: {e}"),
            )
        })?;
        Ok(Self { raw, tree })
    }

    /// A member of the frame's map, by its text key.
    pub(crate) fn member(&self, name: &str) -> Option<&Value> {
        let Value::Map(entries) = &self.tree else {
            return None;
        };
        entries
            .iter()
            .find_map(|(key, value)| (key.as_text() == Some(name)).then_some(value))
    }

    /// The four members every signed frame has, with what the caller read of
    /// the frame's kind.
    pub(crate) fn header(
        &self,
        kind_type: Option<KindType>,
        request_intent: Option<String>,
    ) -> Option<FrameHeader> {
        Some(FrameHeader {
            id: self.member("id")?.deserialized().ok()?,
            from: self.member("from")?.deserialized().ok()?,
            to: self.member("to")?.deserialized().ok()?,
            sig: self.member("sig")?.deserialized().ok()?,
            kind_type,
            request_intent,
        })
    }

    /// The header of the frame's envelope, when the frame has an envelope's
    /// members: a map that carries a `kind` is an envelope, whatever else it
    /// carries. Of the kind, only the `type` and a request's `intent` are
    /// read, each as the text it is.
    pub(crate) fn envelope_header(&self) -> Option<FrameHeader> {
        let (kind_type, request_intent) = match self.member("kind")? {
            Value::Map(kind) => {
                let text = |name: &str| {
                    kind.iter().find_map(|(key, value)| {
                        (key.as_text() == Some(name))
                            .then(|| value.as_text())
                            .flatten()
                    })
                };
                let kind_type = text("type").and_then(KindType::named);
                let request_intent = (kind_type == Some(KindType::Request))
                    .then(|| text("intent").map(str::to_owned))
                    .flatten();
                (kind_type, request_intent)
            }
            _ => (None, None),
        };
        self.header(kind_type, request_intent)
    }

    /// Check `header`'s signature over `domain` and `members` of the frame as
    /// received, by the rule of [`verify_received_members`]. The tree ends
    /// here: of a frame whose signature holds the payload is left, to be
    /// decoded; of any other frame, nothing.
    pub(crate) fn into_verified_payload(
        self,
        header: &FrameHeader,
        domain: Option<&str>,
        members: [&str; 4],
    ) -> Option<Arc<Bytes>> {
        let Self { raw, tree } = self;
        verify_received_tree(tree, domain, members, &header.from, &header.sig).then_some(raw)
    }

    /// Check the envelope's signature over the frame as received, as
    /// [`EnvelopeFrame::verify_signature`] does, before the envelope is
    /// decoded.
    pub(crate) fn verify_envelope(self, header: FrameHeader) -> Option<VerifiedEnvelope> {
        let raw = self.into_verified_payload(&header, None, ["id", "from", "to", "kind"])?;
        Some(VerifiedEnvelope { raw, header })
    }
}

/// A received envelope whose signature held, not yet decoded.
#[derive(Debug)]
pub(crate) struct VerifiedEnvelope {
    raw: Arc<Bytes>,
    header: FrameHeader,
}

impl VerifiedEnvelope {
    pub(crate) fn header(&self) -> &FrameHeader {
        &self.header
    }

    /// Decode the envelope into its typed form. The decoded envelope carries
    /// the id, keys and signature the check was made on, or it is refused.
    pub(crate) fn decode(self) -> io::Result<EnvelopeFrame> {
        let frame = decode_envelope_frame(self.raw)?;
        let envelope = &frame.envelope;
        if !self
            .header
            .names(envelope.id, envelope.from, envelope.to, envelope.sig)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "CBOR decode error: the decoded envelope is not the one that was verified",
            ));
        }
        Ok(frame)
    }
}

/// Decode one frame's payload into its typed envelope.
pub(crate) fn decode_envelope_frame(raw: Arc<Bytes>) -> io::Result<EnvelopeFrame> {
    #[cfg(test)]
    typed_decode_probe::record(raw.as_ref().as_ref());
    let envelope: Envelope = ciborium::from_reader(raw.as_ref().as_ref()).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("CBOR decode error: {e}"),
        )
    })?;
    Ok(EnvelopeFrame { envelope, raw })
}

/// The codec of a connection that checks a frame before it decodes it: it
/// takes whole frames off the stream as their payloads and decodes nothing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RawFrameCodec {
    max_payload_size: u32,
}

impl RawFrameCodec {
    pub(crate) fn new(max_payload_size: u32) -> Self {
        Self {
            max_payload_size: max_payload_size.min(MAX_PAYLOAD_SIZE),
        }
    }

    pub(crate) fn max_payload_size(&self) -> u32 {
        self.max_payload_size
    }
}

impl Decoder for RawFrameCodec {
    type Item = Arc<Bytes>;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        split_raw_frame(src, self.max_payload_size)
    }
}

impl Encoder<EnvelopeFrame> for RawFrameCodec {
    type Error = io::Error;

    fn encode(&mut self, item: EnvelopeFrame, dst: &mut BytesMut) -> Result<(), Self::Error> {
        TransportCodec::new(self.max_payload_size).encode(item, dst)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TransportCodec {
    max_payload_size: u32,
}

impl Default for TransportCodec {
    fn default() -> Self {
        Self {
            max_payload_size: MAX_PAYLOAD_SIZE,
        }
    }
}

impl TransportCodec {
    pub fn new(max_payload_size: u32) -> Self {
        Self {
            max_payload_size: max_payload_size.min(MAX_PAYLOAD_SIZE),
        }
    }
}

impl Decoder for TransportCodec {
    type Item = EnvelopeFrame;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        let Some(raw) = split_raw_frame(src, self.max_payload_size)? else {
            return Ok(None);
        };
        decode_envelope_frame(raw).map(Some)
    }
}

/// Take one length-prefixed frame's payload off `src`, once it is complete.
///
/// `Ok(None)`: the frame is not complete yet and `src` is untouched. A
/// declared length above `max_payload_size` is refused before any payload is
/// awaited.
pub(crate) fn split_raw_frame(
    src: &mut BytesMut,
    max_payload_size: u32,
) -> io::Result<Option<Arc<Bytes>>> {
    if src.len() < 4 {
        return Ok(None);
    }

    let len = u32::from_be_bytes([src[0], src[1], src[2], src[3]]);
    if len > max_payload_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message too large: {len} bytes (max {max_payload_size})"),
        ));
    }

    let frame_len = 4usize + len as usize;
    if src.len() < frame_len {
        return Ok(None);
    }

    src.advance(4);
    Ok(Some(Arc::new(src.split_to(len as usize).freeze())))
}

/// Append `item` to `dst` as one length-prefixed CBOR frame. On any error
/// `dst` is left as it was.
pub(crate) fn put_cbor_frame<T: serde::Serialize>(
    item: &T,
    dst: &mut BytesMut,
    max_payload_size: u32,
) -> io::Result<()> {
    let frame_start = dst.len();
    dst.reserve(4);
    dst.put_u32(0);
    let payload_start = dst.len();

    let encode_result = {
        let mut writer = dst.writer();
        ciborium::into_writer(item, &mut writer)
    };

    if let Err(err) = encode_result {
        dst.truncate(frame_start);
        return Err(io::Error::other(format!("CBOR encode error: {err}")));
    }

    let payload_len = dst.len().saturating_sub(payload_start);
    let len: u32 = payload_len.try_into().map_err(|_| {
        dst.truncate(frame_start);
        io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large to length-prefix",
        )
    })?;

    if len > max_payload_size {
        dst.truncate(frame_start);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message too large: {len} bytes (max {max_payload_size})"),
        ));
    }

    dst[frame_start..frame_start + 4].copy_from_slice(&len.to_be_bytes());
    Ok(())
}

impl Encoder<EnvelopeFrame> for TransportCodec {
    type Error = io::Error;

    fn encode(&mut self, item: EnvelopeFrame, dst: &mut BytesMut) -> Result<(), Self::Error> {
        if !item.raw.is_empty() {
            let len: u32 = item.raw.len().try_into().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "message too large to length-prefix",
                )
            })?;

            if len > self.max_payload_size {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "message too large: {len} bytes (max {})",
                        self.max_payload_size
                    ),
                ));
            }

            dst.reserve(4 + item.raw.len());
            dst.put_u32(len);
            dst.put_slice(item.raw.as_ref());
            return Ok(());
        }

        put_cbor_frame(&item.envelope, dst, self.max_payload_size)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
pub(crate) mod test_frames {
    //! Raw signed frames: kinds this build may not know, repeated keys, and
    //! fields altered after signing.
    use ciborium::value::Value;
    use uuid::Uuid;

    use crate::identity::{Keypair, PubKey};

    pub(crate) fn text(value: &str) -> Value {
        Value::Text(value.to_string())
    }

    /// A `message` kind with body "hello" followed by `extra`, in order.
    pub(crate) fn message_kind(extra: Vec<(Value, Value)>) -> Value {
        let mut entries = vec![
            (text("type"), text("message")),
            (text("body"), text("hello")),
        ];
        entries.extend(extra);
        Value::Map(entries)
    }

    /// The envelope map `sender` writes to `to`: `[id, from, to, signed_kind]`
    /// signed canonically, exactly as given, with `sent_kind` on the wire.
    pub(crate) fn signed_map(
        sender: &Keypair,
        to: &PubKey,
        signed_kind: Value,
        sent_kind: Value,
    ) -> (Uuid, Vec<(Value, Value)>) {
        let id = Uuid::new_v4();
        let id_value = Value::serialized(&id).expect("id encodes");
        let from = Value::serialized(&sender.public_key()).expect("sender key encodes");
        let to = Value::serialized(to).expect("recipient key encodes");
        let signable = crate::types::canonical_cbor_bytes(Value::Array(vec![
            id_value.clone(),
            from.clone(),
            to.clone(),
            signed_kind,
        ]));
        let sig = Value::serialized(&sender.sign(&signable)).expect("signature encodes");
        (
            id,
            vec![
                (text("id"), id_value),
                (text("from"), from),
                (text("to"), to),
                (text("kind"), sent_kind),
                (text("sig"), sig),
            ],
        )
    }

    /// One length-prefixed frame holding `entries` as a CBOR map.
    pub(crate) fn frame_bytes(entries: Vec<(Value, Value)>) -> Vec<u8> {
        let mut payload = Vec::new();
        ciborium::into_writer(&Value::Map(entries), &mut payload).expect("frame encodes");
        let mut bytes = u32::try_from(payload.len())
            .expect("frame length fits")
            .to_be_bytes()
            .to_vec();
        bytes.extend_from_slice(&payload);
        bytes
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::test_frames::{frame_bytes, message_kind, signed_map, text};
    use super::*;
    use crate::identity::{Keypair, PubKey, Signature};
    use crate::types::{MessageKind, Status};
    use uuid::Uuid;

    fn decode_bytes(bytes: &[u8]) -> io::Result<Option<EnvelopeFrame>> {
        let mut buf = BytesMut::from(bytes);
        TransportCodec::default().decode(&mut buf)
    }

    fn decode_frame(entries: Vec<(Value, Value)>) -> EnvelopeFrame {
        decode_bytes(&frame_bytes(entries))
            .expect("the frame decodes")
            .expect("one whole frame")
    }

    fn recipient() -> PubKey {
        Keypair::generate().public_key()
    }

    /// The frame `entries` would make if the codec's typed decode were
    /// skipped: only the received bytes, the sender's key and the signature in
    /// `entries` decide whether it verifies.
    fn forced_frame(sender: &Keypair, entries: Vec<(Value, Value)>) -> EnvelopeFrame {
        let sig = entries
            .iter()
            .find(|(key, _)| key.as_text() == Some("sig"))
            .and_then(|(_, sig)| sig.deserialized::<Signature>().ok())
            .expect("the frame carries the sender's signature");
        let bytes = frame_bytes(entries);
        EnvelopeFrame {
            envelope: Envelope {
                id: Uuid::new_v4(),
                from: sender.public_key(),
                to: recipient(),
                kind: MessageKind::Ack {
                    in_reply_to: Uuid::new_v4(),
                },
                sig,
            },
            raw: Arc::new(Bytes::copy_from_slice(&bytes[4..])),
        }
    }

    #[test]
    fn a_signed_field_this_build_does_not_know_verifies_over_the_received_frame() {
        let sender = Keypair::generate();
        let kind = message_kind(vec![(text("future_field"), text("kept"))]);
        let (_, entries) = signed_map(&sender, &recipient(), kind.clone(), kind);
        let frame = decode_frame(entries);
        assert!(
            frame.verify_signature(),
            "the signature covers the field as received"
        );
        assert!(
            !frame.envelope.verify(),
            "the typed envelope dropped the field, so it alone cannot verify"
        );
        assert!(
            matches!(&frame.envelope.kind, MessageKind::Message { body, .. } if body == "hello")
        );
    }

    #[test]
    fn a_signed_field_altered_after_signing_does_not_verify() {
        let sender = Keypair::generate();
        let (_, entries) = signed_map(
            &sender,
            &recipient(),
            message_kind(vec![(text("future_field"), text("kept"))]),
            message_kind(vec![(text("future_field"), text("altered"))]),
        );
        assert!(!decode_frame(entries).verify_signature());
    }

    fn every_kind() -> Vec<MessageKind> {
        vec![
            MessageKind::Message {
                body: "hello".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
                in_reply_to: Some(Uuid::new_v4()),
            },
            MessageKind::IncarnationFencedMessage {
                body: "fenced".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
                expected_recipient: meerkat_core::comms::PeerRecipientIncarnation {
                    mob_id: "mob".to_string(),
                    agent_identity: "worker".to_string(),
                    host_id: "host".to_string(),
                    binding_generation: 1,
                    member_session_id: "session".to_string(),
                    generation: 2,
                    fence_token: 3,
                },
            },
            MessageKind::Request {
                intent: "probe".to_string(),
                params: serde_json::json!({ "nested": { "list": [1, 2.5, "three", null] } }),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
            },
            MessageKind::Lifecycle {
                kind: meerkat_core::comms::PeerLifecycleKind::PeerAdded,
                params: serde_json::json!({ "peer": "added" }),
            },
            MessageKind::Response {
                in_reply_to: Uuid::new_v4(),
                status: Status::Completed,
                result: serde_json::json!({ "ok": true }),
                blocks: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
            },
            MessageKind::Ack {
                in_reply_to: Uuid::new_v4(),
            },
        ]
    }

    #[test]
    fn frame_verification_equals_typed_verification_for_every_message_kind() {
        let mut variants = std::collections::BTreeSet::new();
        for kind in every_kind() {
            // A new variant fails to compile here until it has a fixture.
            variants.insert(match &kind {
                MessageKind::Message { .. } => "message",
                MessageKind::IncarnationFencedMessage { .. } => "incarnation_fenced_message",
                MessageKind::Request { .. } => "request",
                MessageKind::Lifecycle { .. } => "lifecycle",
                MessageKind::Response { .. } => "response",
                MessageKind::Ack { .. } => "ack",
            });
            let sender = Keypair::generate();
            let mut envelope = Envelope {
                id: Uuid::new_v4(),
                from: sender.public_key(),
                to: recipient(),
                kind,
                sig: Signature::new([0u8; 64]),
            };
            envelope.sign(&sender);
            let forged = Envelope {
                sig: Signature::new([7u8; 64]),
                ..envelope.clone()
            };
            for (signed, candidate) in [(true, envelope), (false, forged)] {
                let mut buf = BytesMut::new();
                TransportCodec::default()
                    .encode(EnvelopeFrame::from_envelope(candidate.clone()), &mut buf)
                    .expect("the frame encodes");
                let frame = TransportCodec::default()
                    .decode(&mut buf)
                    .expect("the frame decodes")
                    .expect("one whole frame");
                assert_eq!(frame.verify_signature(), candidate.verify());
                assert_eq!(frame.verify_signature(), signed);
            }
        }
        assert_eq!(variants.len(), 6, "every MessageKind variant has a fixture");
    }

    /// The payload of the frame `envelope` travels as.
    fn payload_of(envelope: &Envelope) -> Arc<Bytes> {
        let mut buf = BytesMut::new();
        TransportCodec::default()
            .encode(EnvelopeFrame::from_envelope(envelope.clone()), &mut buf)
            .expect("the frame encodes");
        RawFrameCodec::new(MAX_PAYLOAD_SIZE)
            .decode(&mut buf)
            .expect("the frame splits")
            .expect("one whole frame")
    }

    /// The header read from a received frame names what the typed decode of
    /// the same frame yields, for every kind: the id, both keys, the
    /// signature, the type of the kind and a request's intent. A frame
    /// checked from its header and decoded afterwards is the envelope that
    /// was sent.
    #[test]
    fn the_header_of_a_received_frame_names_what_its_typed_decode_yields() {
        for kind in every_kind() {
            // A new variant fails to compile here until its type has a name.
            let (kind_type, intent) = match &kind {
                MessageKind::Message { .. } => (KindType::Message, None),
                MessageKind::IncarnationFencedMessage { .. } => {
                    (KindType::IncarnationFencedMessage, None)
                }
                MessageKind::Request { intent, .. } => (KindType::Request, Some(intent.clone())),
                MessageKind::Lifecycle { .. } => (KindType::Lifecycle, None),
                MessageKind::Response { .. } => (KindType::Response, None),
                MessageKind::Ack { .. } => (KindType::Ack, None),
            };
            let sender = Keypair::generate();
            let mut envelope = Envelope {
                id: Uuid::new_v4(),
                from: sender.public_key(),
                to: recipient(),
                kind,
                sig: Signature::new([0u8; 64]),
            };
            envelope.sign(&sender);

            let received = ReceivedFrame::read(payload_of(&envelope)).expect("the tree reads");
            let header = received.envelope_header().expect("an envelope's header");
            assert!(header.names(envelope.id, envelope.from, envelope.to, envelope.sig));
            assert_eq!(header.kind_type(), Some(kind_type));
            assert_eq!(header.request_intent(), intent.as_deref());

            let verified = received
                .verify_envelope(header)
                .expect("the signature holds over the frame as received");
            let frame = verified.decode().expect("the envelope decodes");
            assert_eq!(frame.envelope, envelope);
            assert!(frame.verify_signature());
        }
    }

    /// A frame whose signature does not hold leaves nothing to decode. A
    /// kind that is not a map with a `type` this build reads has a header
    /// without a kind type, whoever signed it.
    #[test]
    fn a_frame_that_does_not_verify_leaves_nothing_to_decode() {
        let sender = Keypair::generate();
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender.public_key(),
            to: recipient(),
            kind: MessageKind::Ack {
                in_reply_to: Uuid::new_v4(),
            },
            sig: Signature::new([0u8; 64]),
        };
        envelope.sign(&sender);
        let forged = Envelope {
            sig: Signature::new([7u8; 64]),
            ..envelope.clone()
        };
        let another_signer = Envelope {
            from: Keypair::generate().public_key(),
            ..envelope
        };
        for (case, candidate) in [
            ("another signature", forged),
            ("another key", another_signer),
        ] {
            let received = ReceivedFrame::read(payload_of(&candidate)).expect("the tree reads");
            let header = received.envelope_header().expect("an envelope's header");
            assert!(received.verify_envelope(header).is_none(), "{case}");
        }

        let payload = typed_decode_probe::unknown_kind_payload(
            Uuid::new_v4(),
            &sender.public_key(),
            &recipient(),
            &Signature::new([0u8; 64]),
        );
        let received = ReceivedFrame::read(Arc::new(Bytes::from(payload))).expect("the tree reads");
        let header = received
            .envelope_header()
            .expect("a map that carries a kind is an envelope");
        assert_eq!(header.kind_type(), None);
        assert_eq!(header.request_intent(), None);
    }

    #[test]
    fn a_repeated_key_at_the_top_of_the_envelope_is_refused_at_decode() {
        let sender = Keypair::generate();
        let kind = message_kind(Vec::new());
        let (_, mut entries) = signed_map(&sender, &recipient(), kind.clone(), kind);
        entries.push((
            text("kind"),
            Value::Map(vec![
                (text("type"), text("message")),
                (text("body"), text("other")),
            ]),
        ));
        assert!(decode_bytes(&frame_bytes(entries)).is_err());
    }

    #[test]
    fn a_repeated_unknown_key_inside_the_kind_is_refused_even_when_signed() {
        let sender = Keypair::generate();
        // The sender signs both entries; the typed decode ignores the key.
        let kind = message_kind(vec![
            (text("future_field"), text("a")),
            (text("future_field"), text("b")),
        ]);
        let (_, entries) = signed_map(&sender, &recipient(), kind.clone(), kind);
        assert!(!decode_frame(entries).verify_signature());
    }

    #[test]
    fn a_repeated_known_field_inside_the_kind_never_verifies() {
        let sender = Keypair::generate();
        let kind = message_kind(vec![(text("body"), text("other"))]);
        let (_, entries) = signed_map(&sender, &recipient(), kind.clone(), kind);
        match decode_bytes(&frame_bytes(entries)) {
            Err(_) => {}
            Ok(Some(frame)) => assert!(!frame.verify_signature()),
            Ok(None) => panic!("a whole frame was written"),
        }
    }

    #[test]
    fn a_repeated_key_inside_an_opaque_map_field_is_refused_even_when_signed() {
        let sender = Keypair::generate();
        let params = Value::Map(vec![
            (text("a"), Value::Integer(1.into())),
            (text("a"), Value::Integer(2.into())),
        ]);
        let kind = Value::Map(vec![
            (text("type"), text("request")),
            (text("intent"), text("probe")),
            (text("params"), params),
        ]);
        let (_, entries) = signed_map(&sender, &recipient(), kind.clone(), kind);
        let frame = decode_frame(entries);
        assert!(
            matches!(frame.envelope.kind, MessageKind::Request { .. }),
            "the typed decode keeps one of the entries"
        );
        assert!(!frame.verify_signature());
    }

    #[test]
    fn a_second_kind_under_a_byte_string_or_tagged_key_is_refused_even_when_signed() {
        let sender = Keypair::generate();
        let kind = message_kind(Vec::new());
        let (_, entries) = signed_map(&sender, &recipient(), kind.clone(), kind);
        assert!(
            forced_frame(&sender, entries.clone()).verify_signature(),
            "control: the frame as signed verifies"
        );
        let other = Value::Map(vec![
            (text("type"), text("message")),
            (text("body"), text("other")),
        ]);
        // The typed decode reads both keys as `kind`.
        for key in [
            Value::Bytes(b"kind".to_vec()),
            Value::Tag(32, Box::new(text("kind"))),
        ] {
            let mut appended = entries.clone();
            appended.push((key, other.clone()));
            match decode_bytes(&frame_bytes(appended.clone())) {
                Err(_) => {}
                Ok(Some(frame)) => assert!(!frame.verify_signature()),
                Ok(None) => panic!("a whole frame was written"),
            }
            // The typed decode refuses a repeated field today; the frame check
            // refuses the key without it.
            assert!(!forced_frame(&sender, appended).verify_signature());
        }
    }

    #[test]
    fn a_kind_keyed_by_anything_but_text_does_not_verify_even_when_signed() {
        let sender = Keypair::generate();
        // The sender signs both entries; the typed decode reads both as the
        // unknown field `future` and ignores it.
        let kind = message_kind(vec![
            (text("future"), text("a")),
            (Value::Bytes(b"future".to_vec()), text("b")),
        ]);
        let (_, entries) = signed_map(&sender, &recipient(), kind.clone(), kind);
        let frame = decode_frame(entries);
        assert!(
            matches!(&frame.envelope.kind, MessageKind::Message { body, .. } if body == "hello"),
            "the typed decode accepts the frame"
        );
        assert!(!frame.verify_signature());
    }

    /// A request signed by `sender` whose params nest `depth` arrays deep.
    fn nested_request(sender: &Keypair, depth: usize) -> Vec<(Value, Value)> {
        let mut nested = Value::Integer(0.into());
        for _ in 0..depth {
            nested = Value::Array(vec![nested]);
        }
        let kind = Value::Map(vec![
            (text("type"), text("request")),
            (text("intent"), text("probe")),
            (text("params"), nested),
        ]);
        signed_map(sender, &recipient(), kind.clone(), kind).1
    }

    #[test]
    fn a_frame_nested_past_the_codec_limit_is_refused_before_any_verification() {
        let sender = Keypair::generate();
        // Control: at a depth both decodes accept, the request verifies through
        // the codec and forced in as received bytes alike.
        let shallow = nested_request(&sender, 200);
        assert!(decode_frame(shallow.clone()).verify_signature());
        assert!(forced_frame(&sender, shallow).verify_signature());

        let deep = nested_request(&sender, 300);
        assert!(
            decode_bytes(&frame_bytes(deep.clone())).is_err(),
            "the codec refuses the frame"
        );
        assert!(
            !forced_frame(&sender, deep).verify_signature(),
            "the value decode keeps the codec's nesting limit, so the sender's own signature does not verify it"
        );
    }

    /// The checks a connection makes before it decodes a frame go as deep as
    /// the frame reader's own limit and no deeper: the reader takes 256
    /// levels and refuses the frame that has one more. For the deepest frame
    /// it takes, in the shape that needs the most stack for a level (a tag
    /// in a tag), reading the tree, reading the header and checking the
    /// signature over the tree fit a thread stack of `STACK` bytes.
    #[test]
    fn the_checks_before_decode_of_the_deepest_frame_fit_a_small_stack() {
        /// The envelope and its kind are two of the reader's 256 levels.
        const DEEPEST: usize = 254;
        const STACK: usize = 2 * 1024 * 1024;
        let sender = Keypair::generate();
        let payload_nested = |levels: usize| {
            let mut nested = Value::Integer(0.into());
            for _ in 0..levels {
                nested = Value::Tag(7, Box::new(nested));
            }
            let kind = Value::Map(vec![
                (text("type"), text("request")),
                (text("intent"), text("probe")),
                (text("params"), nested),
            ]);
            let bytes = frame_bytes(signed_map(&sender, &recipient(), kind.clone(), kind).1);
            Arc::new(Bytes::copy_from_slice(&bytes[4..]))
        };

        let one_level_more = payload_nested(DEEPEST + 1);
        let deepest = payload_nested(DEEPEST);
        let verified = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || {
                assert!(
                    ReceivedFrame::read(one_level_more).is_err(),
                    "the reader refuses a frame one level deeper"
                );
                let received = ReceivedFrame::read(deepest).expect("the tree reads");
                let header = received.envelope_header().expect("an envelope's header");
                received.verify_envelope(header).is_some()
            })
            .expect("the thread starts")
            .join()
            .expect("the checks ran on the small stack");
        assert!(verified, "the sender's own signature holds over the frame");
    }

    /// The length a frame may declare: a frame of exactly the limit is
    /// awaited and taken whole, and a length one byte above it is refused
    /// from the length alone, before any payload is awaited.
    #[test]
    fn the_frame_reader_takes_a_frame_of_the_limit_and_refuses_one_byte_more() {
        let mut codec = RawFrameCodec::new(MAX_PAYLOAD_SIZE);

        let mut at_the_limit = BytesMut::new();
        at_the_limit.put_u32(MAX_PAYLOAD_SIZE);
        assert!(
            codec
                .decode(&mut at_the_limit)
                .expect("a length of the limit is taken")
                .is_none(),
            "the payload is awaited"
        );
        at_the_limit.extend_from_slice(&vec![0u8; MAX_PAYLOAD_SIZE as usize]);
        let payload = codec
            .decode(&mut at_the_limit)
            .expect("a frame of the limit is taken")
            .expect("one whole frame");
        assert_eq!(payload.len(), MAX_PAYLOAD_SIZE as usize);

        let mut one_byte_more = BytesMut::new();
        one_byte_more.put_u32(MAX_PAYLOAD_SIZE + 1);
        let refused = codec
            .decode(&mut one_byte_more)
            .expect_err("a length above the limit is refused without its payload");
        assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_frame_built_locally_has_no_received_bytes_and_does_not_verify() {
        let sender = Keypair::generate();
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender.public_key(),
            to: recipient(),
            kind: MessageKind::Ack {
                in_reply_to: Uuid::new_v4(),
            },
            sig: Signature::new([0u8; 64]),
        };
        envelope.sign(&sender);
        assert!(envelope.verify());
        assert!(!EnvelopeFrame::from_envelope(envelope).verify_signature());
    }
}
