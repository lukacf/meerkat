//! The optional members of a peer message that a receiver says it took.
//!
//! A peer message can carry optional signed members (a brief's mark,
//! attachments). A receiver that verifies the envelope as received but does
//! not know such a member drops it and delivers the rest. So that a sender
//! can tell, a receiver that knows a member names it in its signed
//! acknowledgement. An acknowledgement that names none is the
//! acknowledgement of a receiver that took none: it signs the bytes an
//! acknowledgement signed before any optional member existed.

use serde::{Deserialize, Serialize};

use super::PeerMessageMarks;

/// One optional member of a peer message, as a receiver's acknowledgement
/// names it. The vocabulary may grow: a word this build does not know is
/// kept as it was sent and never read as a member this build knows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PeerMessageMember {
    /// The mark that makes the message a brief.
    Brief,
    /// The message's attachments.
    Attachments,
    /// Exact file revision pins, without grants or content.
    Files,
    /// A member a later build names.
    Unknown(String),
}

impl PeerMessageMember {
    /// The word an acknowledgement writes for this member.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Brief => "brief",
            Self::Attachments => "attachments",
            Self::Files => "files",
            Self::Unknown(word) => word,
        }
    }

    /// What a receiver of this build writes in its acknowledgement of a
    /// message from which it read `marks`: the marks present, each once, in
    /// one fixed order, or `None` when it read none, so that every other
    /// acknowledgement keeps the bytes it always signed.
    pub fn taken(marks: &PeerMessageMarks) -> Option<Vec<Self>> {
        // Every mark is named here: a mark added to the marks does not
        // compile until this says what an acknowledgement calls it.
        let PeerMessageMarks {
            brief,
            attachments,
            files,
        } = marks;
        let members: Vec<Self> = [
            brief.as_ref().map(|_| Self::Brief),
            attachments.as_ref().map(|_| Self::Attachments),
            files.as_ref().map(|_| Self::Files),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!members.is_empty()).then_some(members)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for PeerMessageMember {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PeerMessageMember".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <String as schemars::JsonSchema>::json_schema(generator)
    }
}

impl Serialize for PeerMessageMember {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PeerMessageMember {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let word = String::deserialize(deserializer)?;
        Ok(match word.as_str() {
            "brief" => Self::Brief,
            "attachments" => Self::Attachments,
            "files" => Self::Files,
            _ => Self::Unknown(word),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::comms::{PeerAttachment, PeerBrief, PeerBriefTopic};

    #[test]
    fn a_receiver_names_what_it_took_in_one_order_or_nothing() {
        let brief = PeerBrief::new(PeerBriefTopic::parse("status").unwrap());
        let attachments = vec![PeerAttachment::too_large(None, "text/plain", 2, 1)];
        assert_eq!(PeerMessageMember::taken(&PeerMessageMarks::default()), None);
        assert_eq!(
            PeerMessageMember::taken(&PeerMessageMarks::default().with_brief(brief.clone())),
            Some(vec![PeerMessageMember::Brief])
        );
        assert_eq!(
            PeerMessageMember::taken(
                &PeerMessageMarks::default().with_attachments(attachments.clone())
            ),
            Some(vec![PeerMessageMember::Attachments])
        );
        assert_eq!(
            PeerMessageMember::taken(
                &PeerMessageMarks::default()
                    .with_attachments(attachments)
                    .with_brief(brief)
            ),
            Some(vec![
                PeerMessageMember::Brief,
                PeerMessageMember::Attachments
            ])
        );
    }

    #[test]
    fn a_word_this_build_does_not_know_is_kept_as_sent() {
        let read: Vec<PeerMessageMember> =
            serde_json::from_str(r#"["brief","attachments","later"]"#).unwrap();
        assert_eq!(
            read,
            vec![
                PeerMessageMember::Brief,
                PeerMessageMember::Attachments,
                PeerMessageMember::Unknown("later".to_string())
            ]
        );
        assert_eq!(
            serde_json::to_string(&read).unwrap(),
            r#"["brief","attachments","later"]"#
        );
    }
}
