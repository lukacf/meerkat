//! Signed members of a peer envelope's kind that the typed kind does not name.
//!
//! The typed [`MessageKind`] and [`Envelope`] keep their released members.
//! The optional delivery marks of a peer message, and on an acknowledgement
//! the marks of the acknowledged message that the receiver took, travel as
//! further entries of the kind's map on the wire:
//!
//! - they are inside the signed region: the sender signs the canonical bytes
//!   of `[id, from, to, kind]` with these entries in `kind`, and a receiver
//!   verifies the frame as received, so every entry is covered;
//! - a receiver that does not know them (a released one) decodes the typed
//!   kind from the same bytes and reads past them: the message arrives as an
//!   ordinary message, the acknowledgement as an ordinary acknowledgement;
//! - this module is the one writer and the one reader of these entries. The
//!   reader takes them from the bytes a frame arrived as, after the frame's
//!   signature check, and reads each on its own: an entry that does not read
//!   is absent, and never makes the frame fail.
//!
//! In process no frame is written: the same value rides beside the envelope
//! to the receiver's queue entry. A build without socket transports (the
//! browser target) has only that route, so the writer and the reader of
//! frames are not part of it.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use bytes::Bytes;
#[cfg(not(target_arch = "wasm32"))]
use ciborium::value::Value;
use meerkat_core::comms::{PeerMessageMarks, PeerMessageMember};

#[cfg(not(target_arch = "wasm32"))]
use crate::identity::Keypair;
#[cfg(not(target_arch = "wasm32"))]
use crate::transport::codec::EnvelopeFrame;
use crate::types::MessageKind;
#[cfg(not(target_arch = "wasm32"))]
use crate::types::{Envelope, canonical_cbor_bytes};

/// The key of a peer message's delivery marks in the kind's map.
#[cfg(not(target_arch = "wasm32"))]
const MARKS_KEY: &str = "marks";
/// The key, on an acknowledgement, of the marks the receiver took.
#[cfg(not(target_arch = "wasm32"))]
const TOOK_KEY: &str = "took";

/// What rides beside an envelope delivered in process, to the receiver's
/// queue entry: facts of the send that are never written into the envelope.
#[derive(Debug, Clone, Default)]
pub(crate) struct BesideEnvelope {
    /// The governed work the envelope was sent under, if any.
    pub(crate) governed_origin: Option<meerkat_core::GovernedSendOrigin>,
    /// The delivery marks of a peer message.
    pub(crate) marks: PeerMessageMarks,
    /// In-process compatibility check against the actual destination's host.
    /// This handle is never persisted or transmitted.
    pub(crate) file_host: Option<std::sync::Weak<dyn meerkat_core::comms::PeerFileAccess>>,
}

impl From<Option<meerkat_core::GovernedSendOrigin>> for BesideEnvelope {
    /// An envelope with its governed origin and no delivery mark.
    fn from(governed_origin: Option<meerkat_core::GovernedSendOrigin>) -> Self {
        Self {
            governed_origin,
            marks: PeerMessageMarks::default(),
            file_host: None,
        }
    }
}

/// The signed entries of one envelope's kind beside its typed members.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SignedKindExtras {
    /// The delivery marks of a peer message, plain or fenced.
    pub(crate) marks: PeerMessageMarks,
    /// On an acknowledgement: the marks of the acknowledged message that the
    /// receiver took.
    pub(crate) took: Option<Vec<PeerMessageMember>>,
}

impl SignedKindExtras {
    /// The extras of a peer message that carries `marks`.
    pub(crate) fn marks(marks: PeerMessageMarks) -> Self {
        Self { marks, took: None }
    }

    /// The extras of an acknowledgement that names what its sender took.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn took(took: Option<Vec<PeerMessageMember>>) -> Self {
        Self {
            marks: PeerMessageMarks::default(),
            took,
        }
    }

    /// Whether there is nothing to add to the kind's map. An envelope
    /// without extras is signed and written by the released path, so its
    /// bytes are the released bytes.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_empty(&self) -> bool {
        self.marks.is_empty() && self.took.is_none()
    }

    /// Whether `kind` is a kind these extras ride: marks on a peer message
    /// or a fenced peer message, the taken members on an acknowledgement.
    pub(crate) fn fits(&self, kind: &MessageKind) -> bool {
        let marks_fit = self.marks.is_empty()
            || matches!(
                kind,
                MessageKind::Message { .. } | MessageKind::IncarnationFencedMessage { .. }
            );
        let took_fits = self.took.is_none() || matches!(kind, MessageKind::Ack { .. });
        marks_fit && took_fits
    }

    /// The entries these extras add to the kind's map, or nothing when one
    /// of them does not encode.
    #[cfg(not(target_arch = "wasm32"))]
    fn entries(&self) -> Option<Vec<(Value, Value)>> {
        let mut entries = Vec::new();
        if !self.marks.is_empty() {
            entries.push((
                Value::Text(MARKS_KEY.to_string()),
                Value::serialized(&self.marks).ok()?,
            ));
        }
        if let Some(took) = &self.took {
            entries.push((
                Value::Text(TOOK_KEY.to_string()),
                Value::serialized(took).ok()?,
            ));
        }
        Some(entries)
    }

    /// The frame that carries `envelope` with these extras in its kind's
    /// map, signed by `keypair` over the canonical bytes of the signed tuple
    /// with them (unsigned, as the released path leaves it, without a
    /// keypair). The frame's typed envelope holds the signature; its bytes
    /// hold the extras. Nothing when the extras do not ride this kind or a
    /// value does not encode: the caller refuses the send, it never sends
    /// the envelope without them.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn frame(
        &self,
        mut envelope: Envelope,
        keypair: Option<&Keypair>,
    ) -> Option<EnvelopeFrame> {
        if !self.fits(&envelope.kind) {
            return None;
        }
        let extra = self.entries()?;
        let mut kind = match Value::serialized(&envelope.kind).ok()? {
            Value::Map(entries) => entries,
            _ => return None,
        };
        // The typed kind names none of these keys; a key written twice would
        // be refused by every receiver.
        if kind.iter().any(|(key, _)| {
            extra
                .iter()
                .any(|(added, _)| added.as_text() == key.as_text())
        }) {
            return None;
        }
        kind.extend(extra);
        let kind = Value::Map(kind);

        let id = Value::serialized(&envelope.id).ok()?;
        let from = Value::serialized(&envelope.from).ok()?;
        let to = Value::serialized(&envelope.to).ok()?;
        if let Some(keypair) = keypair {
            let signable = canonical_cbor_bytes(Value::Array(vec![
                id.clone(),
                from.clone(),
                to.clone(),
                kind.clone(),
            ]));
            if signable.is_empty() {
                return None;
            }
            envelope.sig = keypair.sign(&signable);
        }
        let sig = Value::serialized(&envelope.sig).ok()?;

        let wire = Value::Map(vec![
            (Value::Text("id".to_string()), id),
            (Value::Text("from".to_string()), from),
            (Value::Text("to".to_string()), to),
            (Value::Text("kind".to_string()), kind),
            (Value::Text("sig".to_string()), sig),
        ]);
        let mut raw = Vec::new();
        ciborium::into_writer(&wire, &mut raw).ok()?;
        Some(EnvelopeFrame {
            envelope,
            raw: Arc::new(Bytes::from(raw)),
        })
    }

    /// The extras a received frame carries beside its typed kind. Call it
    /// only after the frame's signature check: the entries are read from the
    /// bytes that check covered.
    ///
    /// Reading is tolerant: an entry that is absent, of another shape, or on
    /// a kind it does not ride is nothing, and a mark that does not read is
    /// absent while the marks beside it are read. A frame built in this
    /// process has no received bytes and carries none.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn of_received(frame: &EnvelopeFrame) -> Self {
        let mut extras = Self::default();
        let Ok(Value::Map(entries)) =
            ciborium::from_reader::<Value, _>(frame.raw.as_ref().as_ref())
        else {
            return extras;
        };
        let Some(Value::Map(kind)) = entries
            .into_iter()
            .find_map(|(key, value)| (key.as_text() == Some("kind")).then_some(value))
        else {
            return extras;
        };
        for (key, value) in kind {
            match (key.as_text(), &frame.envelope.kind) {
                (
                    Some(MARKS_KEY),
                    MessageKind::Message { .. } | MessageKind::IncarnationFencedMessage { .. },
                ) => {
                    extras.marks = value.deserialized::<PeerMessageMarks>().unwrap_or_default();
                }
                (Some(TOOK_KEY), MessageKind::Ack { .. }) => {
                    extras.took = value.deserialized::<Vec<PeerMessageMember>>().ok();
                }
                _ => {}
            }
        }
        extras
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod rows;
