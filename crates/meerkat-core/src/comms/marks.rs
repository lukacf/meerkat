//! The optional delivery marks of a peer message.
//!
//! A peer message carries its marks as one value beside its content, so a
//! mark a later release adds becomes a member of [`PeerMessageMarks`] and no
//! message type grows for it. Every mark is optional and is omitted when
//! absent.
//!
//! Unknown and malformed optional marks are ignored independently so
//! older messages remain readable. Required file pins are strict and their
//! local route must prove support before dispatch. A malformed required pin
//! is never interpreted as a request to send the text alone.

use serde::de::{Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use super::{PeerAttachment, PeerBrief};

/// The optional delivery marks a peer message carries beside its content.
///
/// Marks are labels the sender puts on its own message. A runtime that
/// carries them sends them signed in the envelope; they are never routing or
/// authority.
///
/// Build one with [`PeerMessageMarks::default`] and the `with_` setters; the
/// type is open so a later release can add a mark.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PeerMessageMarks {
    /// The mark that makes this message a brief: the sender's latest word on
    /// a topic.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brief: Option<PeerBrief>,
    /// What the message attaches: typed references the receiver may read,
    /// each with its name, type and size, or the fact that one was too large
    /// to send.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<PeerAttachment>>,
    /// Required file pins. No sender-declared metadata, grants or bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<crate::artifact::FileRevision>>,
}

impl<'de> Deserialize<'de> for PeerMessageMarks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// The marks as they arrived, each known one with its value kept as
        /// it was sent; a mark of another name is passed over.
        #[derive(Deserialize)]
        struct ArrivedMarks {
            #[serde(default)]
            brief: Option<Arrived>,
            #[serde(default)]
            attachments: Option<Arrived>,
            #[serde(default)]
            files: Option<Vec<crate::artifact::FileRevision>>,
        }

        let arrived = ArrivedMarks::deserialize(deserializer)?;
        Ok(Self {
            brief: arrived.brief.and_then(Arrived::read_map),
            attachments: arrived.attachments.and_then(Arrived::read_list_of_maps),
            files: arrived.files,
        })
    }
}

/// One mark's value as it arrived: kept whole when it is plain data, and only
/// the fact that it arrived when it holds what no mark holds (a byte string,
/// a key that is not text, a number no mark can state).
enum Arrived {
    Plain(serde_json::Value),
    Unreadable,
}

impl Arrived {
    /// The mark this value states when the mark is one map of named
    /// members, or nothing when this release cannot read it as that mark. A
    /// value of another shape is not read by position: a later release may
    /// give the mark another form.
    fn read_map<T: serde::de::DeserializeOwned>(self) -> Option<T> {
        match self {
            Self::Plain(value @ serde_json::Value::Object(_)) => serde_json::from_value(value).ok(),
            Self::Plain(_) | Self::Unreadable => None,
        }
    }

    /// The mark this value states when the mark is a list of such maps.
    fn read_list_of_maps<T: serde::de::DeserializeOwned>(self) -> Option<Vec<T>> {
        match self {
            Self::Plain(serde_json::Value::Array(items))
                if items.iter().all(serde_json::Value::is_object) =>
            {
                serde_json::from_value(serde_json::Value::Array(items)).ok()
            }
            Self::Plain(_) | Self::Unreadable => None,
        }
    }
}

impl<'de> Deserialize<'de> for Arrived {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ArrivedVisitor)
    }
}

struct ArrivedVisitor;

impl<'de> Visitor<'de> for ArrivedVisitor {
    type Value = Arrived;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the value of a delivery mark")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Arrived, E> {
        Ok(Arrived::Plain(value.into()))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Arrived, E> {
        Ok(Arrived::Plain(value.into()))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Arrived, E> {
        Ok(Arrived::Plain(value.into()))
    }

    fn visit_i128<E>(self, _value: i128) -> Result<Arrived, E> {
        Ok(Arrived::Unreadable)
    }

    fn visit_u128<E>(self, _value: u128) -> Result<Arrived, E> {
        Ok(Arrived::Unreadable)
    }

    fn visit_f64<E>(self, value: f64) -> Result<Arrived, E> {
        Ok(serde_json::Number::from_f64(value)
            .map_or(Arrived::Unreadable, |number| Arrived::Plain(number.into())))
    }

    fn visit_str<E>(self, value: &str) -> Result<Arrived, E> {
        Ok(Arrived::Plain(value.into()))
    }

    fn visit_string<E>(self, value: String) -> Result<Arrived, E> {
        Ok(Arrived::Plain(value.into()))
    }

    fn visit_bytes<E>(self, _value: &[u8]) -> Result<Arrived, E> {
        Ok(Arrived::Unreadable)
    }

    fn visit_byte_buf<E>(self, _value: Vec<u8>) -> Result<Arrived, E> {
        Ok(Arrived::Unreadable)
    }

    fn visit_none<E>(self) -> Result<Arrived, E> {
        Ok(Arrived::Plain(serde_json::Value::Null))
    }

    fn visit_unit<E>(self) -> Result<Arrived, E> {
        Ok(Arrived::Plain(serde_json::Value::Null))
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Arrived, D::Error> {
        Arrived::deserialize(deserializer)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Arrived, D::Error> {
        Arrived::deserialize(deserializer)
    }

    // Every entry is taken off the input even after one did not read, so the
    // values after this mark are read from the right place.
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Arrived, A::Error> {
        let mut items = Vec::new();
        let mut readable = true;
        while let Some(item) = seq.next_element::<Arrived>()? {
            match item {
                Arrived::Plain(value) => items.push(value),
                Arrived::Unreadable => readable = false,
            }
        }
        Ok(if readable {
            Arrived::Plain(serde_json::Value::Array(items))
        } else {
            Arrived::Unreadable
        })
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Arrived, A::Error> {
        let mut entries = serde_json::Map::new();
        let mut readable = true;
        while let Some(key) = map.next_key::<Arrived>()? {
            match (key, map.next_value::<Arrived>()?) {
                (Arrived::Plain(serde_json::Value::String(key)), Arrived::Plain(value)) => {
                    entries.insert(key, value);
                }
                _ => readable = false,
            }
        }
        Ok(if readable {
            Arrived::Plain(serde_json::Value::Object(entries))
        } else {
            Arrived::Unreadable
        })
    }
}

impl PeerMessageMarks {
    /// Whether the message carries no mark at all. An empty value is omitted
    /// wherever the member is serialized.
    pub fn is_empty(&self) -> bool {
        let Self {
            brief,
            attachments,
            files,
        } = self;
        brief.is_none() && attachments.is_none() && files.is_none()
    }

    /// The same marks with required file pins set.
    #[must_use]
    pub fn with_files(mut self, files: Vec<crate::artifact::FileRevision>) -> Self {
        self.files = Some(files);
        self
    }

    /// The same marks with the brief mark set.
    #[must_use]
    pub fn with_brief(mut self, brief: PeerBrief) -> Self {
        self.brief = Some(brief);
        self
    }

    /// The same marks with the attachments set.
    #[must_use]
    pub fn with_attachments(mut self, attachments: Vec<PeerAttachment>) -> Self {
        self.attachments = Some(attachments);
        self
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::comms::{PeerAttachmentContent, PeerBriefTopic};

    fn brief() -> PeerBrief {
        PeerBrief {
            topic: PeerBriefTopic::parse("status").unwrap(),
        }
    }

    fn attachment() -> PeerAttachment {
        PeerAttachment {
            name: Some("notes.txt".to_string()),
            media_type: "text/plain".to_string(),
            size_bytes: 12,
            content: PeerAttachmentContent::TooLarge { limit_bytes: 8 },
        }
    }

    #[test]
    fn peer_message_marks_without_a_mark_are_empty_and_serialize_no_member() {
        let marks = PeerMessageMarks::default();
        assert!(marks.is_empty());
        assert_eq!(serde_json::to_value(&marks).unwrap(), serde_json::json!({}));
        let read: PeerMessageMarks = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(read, marks);
    }

    #[test]
    fn peer_message_marks_carry_each_mark_and_read_it_back() {
        let only_brief = PeerMessageMarks::default().with_brief(brief());
        assert!(!only_brief.is_empty());
        assert_eq!(
            serde_json::to_value(&only_brief).unwrap(),
            serde_json::json!({ "brief": { "topic": "status" } })
        );

        let only_attachments = PeerMessageMarks::default().with_attachments(vec![attachment()]);
        assert!(!only_attachments.is_empty());
        assert!(only_attachments.brief.is_none());

        let both = PeerMessageMarks::default()
            .with_brief(brief())
            .with_attachments(vec![attachment()]);
        let value = serde_json::to_value(&both).unwrap();
        let read: PeerMessageMarks = serde_json::from_value(value).unwrap();
        assert_eq!(read, both);
        assert_eq!(read.brief, Some(brief()));
        assert_eq!(read.attachments, Some(vec![attachment()]));
    }

    #[test]
    fn peer_message_marks_ignore_a_mark_this_release_does_not_know() {
        let read: PeerMessageMarks = serde_json::from_value(serde_json::json!({
            "brief": { "topic": "status" },
            "a_later_mark": { "any": 1 }
        }))
        .unwrap();
        assert_eq!(read, PeerMessageMarks::default().with_brief(brief()));
    }

    /// Each mark is read on its own: a mark whose value this release does
    /// not accept is absent, and the marks beside it are read as they are.
    /// The whole value still reads, so a message that carries it arrives.
    #[test]
    fn peer_message_marks_read_a_mark_that_does_not_read_as_absent() {
        let attachment_value = serde_json::to_value(attachment()).unwrap();

        // A topic a later release may allow: longer than this one accepts.
        let wide_topic = "t".repeat(crate::comms::brief::PEER_BRIEF_TOPIC_MAX_BYTES + 1);
        let read: PeerMessageMarks = serde_json::from_value(serde_json::json!({
            "brief": { "topic": wide_topic },
            "attachments": [attachment_value]
        }))
        .expect("the marks read although the brief does not");
        assert_eq!(read.brief, None);
        assert_eq!(read.attachments, Some(vec![attachment()]));

        // A brief of another shape altogether.
        let read: PeerMessageMarks =
            serde_json::from_value(serde_json::json!({ "brief": "status" }))
                .expect("the marks read although the brief does not");
        assert!(read.is_empty());

        // An attachment list one of whose entries does not read is absent
        // as a whole; the brief beside it is read.
        let read: PeerMessageMarks = serde_json::from_value(serde_json::json!({
            "brief": { "topic": "status" },
            "attachments": [attachment_value, { "media_type": 7 }]
        }))
        .expect("the marks read although the attachments do not");
        assert_eq!(read.brief, Some(brief()));
        assert_eq!(read.attachments, None);
    }

    /// A mark is read by its members' names, never by position: a brief or
    /// an attachment written as a list of values is absent.
    #[test]
    fn peer_message_marks_read_no_mark_from_a_value_of_another_shape() {
        let read: PeerMessageMarks = serde_json::from_value(serde_json::json!({
            "brief": ["status"],
            "attachments": [[null, "text/plain", 12, { "kind": "too_large", "limit_bytes": 8 }]]
        }))
        .expect("the marks read although neither mark does");
        assert!(read.is_empty(), "{read:?}");
    }

    /// Writing stays closed: a topic this release does not accept cannot be
    /// built, so this release never writes a mark it would not read.
    #[test]
    fn peer_message_marks_cannot_be_built_with_a_topic_this_release_refuses() {
        let wide_topic = "t".repeat(crate::comms::brief::PEER_BRIEF_TOPIC_MAX_BYTES + 1);
        assert!(PeerBriefTopic::parse(wide_topic).is_err());
    }
}
