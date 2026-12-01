//! The optional delivery marks of a peer message.
//!
//! A peer message carries its marks as one member, so a mark a later release
//! adds becomes a member of [`PeerMessageMarks`] and the message types
//! themselves do not grow again. Every mark is optional and is omitted when
//! absent; a message without any mark omits the member altogether, so it keeps
//! the bytes of messages produced before the member existed.

use serde::{Deserialize, Serialize};

use super::{PeerAttachment, PeerBrief};

/// The optional delivery marks a peer message carries beside its content.
///
/// Marks are labels the sender puts on its own message. They travel signed in
/// the envelope and are never routing or authority.
///
/// Build one with [`PeerMessageMarks::default`] and the `with_` setters; the
/// type is open so a later release can add a mark.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PeerMessageMarks {
    /// The mark that makes this message a brief: the sender's latest word on
    /// a topic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<PeerBrief>,
    /// What the message attaches: typed references the receiver may read,
    /// each with its name, type and size, or the fact that one was too large
    /// to send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<PeerAttachment>>,
}

impl PeerMessageMarks {
    /// Whether the message carries no mark at all. An empty value is omitted
    /// wherever the member is serialized.
    pub fn is_empty(&self) -> bool {
        let Self { brief, attachments } = self;
        brief.is_none() && attachments.is_none()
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
}
