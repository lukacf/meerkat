//! A brief: a peer message its sender marks as its latest word on a topic.
//!
//! A sender's later brief on a topic replaces that sender's earlier brief on
//! the same topic at the same receiver while the earlier one is still unread.
//! The earlier one ends typed as superseded; nothing is dropped without a
//! record. A brief a run has already taken is not replaced: the later one
//! names it as the delivery it follows.
//!
//! The mark travels signed in the envelope and is optional there: a message
//! without it signs the bytes it signed before the mark existed. A receiver
//! that does not know the mark takes a brief as an ordinary message, which
//! is why the sender's answer to the send says whether the receiver
//! confirmed it ([`PeerBriefDelivery`]).
//!
//! The mark is a label on the sender's own messages. It never routes, and
//! it grants nothing: the receiver keys a brief by the sender its signed
//! envelope proved, never by a name.

use serde::{Deserialize, Serialize};

use crate::interaction::InteractionId;

/// Longest topic of a brief, in bytes.
pub const PEER_BRIEF_TOPIC_MAX_BYTES: usize = 128;

/// The topic of a brief: the sender's own name for the subject its latest
/// brief speaks for. Compared byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct PeerBriefTopic(String);

/// Why a text is no topic of a brief.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PeerBriefTopicError {
    #[error("a brief's topic is empty")]
    Empty,
    #[error("a brief's topic is {bytes} bytes; the limit is {PEER_BRIEF_TOPIC_MAX_BYTES}")]
    TooLong { bytes: usize },
    #[error("a brief's topic holds a control character")]
    ControlCharacter,
    #[error("a brief's topic starts or ends with white space")]
    SurroundingWhitespace,
}

impl PeerBriefTopic {
    /// Reads `topic` as the topic of a brief.
    ///
    /// # Errors
    /// [`PeerBriefTopicError`] when the text is empty, longer than
    /// [`PEER_BRIEF_TOPIC_MAX_BYTES`], holds a control character, or starts
    /// or ends with white space.
    pub fn parse(topic: impl Into<String>) -> Result<Self, PeerBriefTopicError> {
        let topic = topic.into();
        if topic.is_empty() {
            return Err(PeerBriefTopicError::Empty);
        }
        if topic.len() > PEER_BRIEF_TOPIC_MAX_BYTES {
            return Err(PeerBriefTopicError::TooLong { bytes: topic.len() });
        }
        if topic.chars().any(char::is_control) {
            return Err(PeerBriefTopicError::ControlCharacter);
        }
        if topic.trim() != topic {
            return Err(PeerBriefTopicError::SurroundingWhitespace);
        }
        Ok(Self(topic))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PeerBriefTopic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PeerBriefTopic {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::parse(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// The mark that makes a peer message a brief. Build one with
/// [`PeerBrief::new`]; the type is open so a later release can add a member.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PeerBrief {
    pub topic: PeerBriefTopic,
}

impl PeerBrief {
    /// A brief on `topic`.
    pub fn new(topic: PeerBriefTopic) -> Self {
        Self { topic }
    }
}

/// What a brief did to the same sender's earlier brief on its topic, as the
/// receiving session recorded it when it admitted the brief. Each names the
/// earlier brief by its delivery id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PeerBriefCause {
    /// The earlier brief was still unread: it ended superseded by this one.
    Replaces(InteractionId),
    /// A run had already taken the earlier brief: it stays, and this one
    /// comes after it.
    Follows(InteractionId),
}

/// Whether the receiver confirmed that it took a message as a brief.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PeerBriefDelivery {
    /// The receiver took the message as a brief.
    Honored,
    /// The receiver acknowledged the message without confirming the mark: a
    /// receiver that does not know briefs delivers it as an ordinary
    /// message, which replaces nothing.
    Unconfirmed,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_is_read_or_refused_typed() {
        assert_eq!(PeerBriefTopic::parse("status").unwrap().as_str(), "status");
        assert_eq!(
            PeerBriefTopic::parse("release 0.9 plan").unwrap().as_str(),
            "release 0.9 plan"
        );
        assert_eq!(PeerBriefTopic::parse(""), Err(PeerBriefTopicError::Empty));
        assert_eq!(
            PeerBriefTopic::parse("x".repeat(PEER_BRIEF_TOPIC_MAX_BYTES + 1)),
            Err(PeerBriefTopicError::TooLong {
                bytes: PEER_BRIEF_TOPIC_MAX_BYTES + 1
            })
        );
        assert!(PeerBriefTopic::parse("x".repeat(PEER_BRIEF_TOPIC_MAX_BYTES)).is_ok());
        assert_eq!(
            PeerBriefTopic::parse("sta\ntus"),
            Err(PeerBriefTopicError::ControlCharacter)
        );
        assert_eq!(
            PeerBriefTopic::parse(" status"),
            Err(PeerBriefTopicError::SurroundingWhitespace)
        );
        assert_eq!(
            PeerBriefTopic::parse("status "),
            Err(PeerBriefTopicError::SurroundingWhitespace)
        );
    }

    #[test]
    fn a_topic_that_is_refused_does_not_decode() {
        assert_eq!(
            serde_json::from_str::<PeerBrief>(r#"{"topic":"status"}"#).unwrap(),
            PeerBrief {
                topic: PeerBriefTopic::parse("status").unwrap()
            }
        );
        assert!(serde_json::from_str::<PeerBrief>(r#"{"topic":""}"#).is_err());
        assert!(serde_json::from_str::<PeerBrief>(r#"{"topic":" status"}"#).is_err());
    }

    #[test]
    fn the_typed_words_keep_their_wire_form() {
        let delivery = InteractionId(uuid::Uuid::from_u128(7));
        assert_eq!(
            serde_json::to_value(PeerBriefCause::Replaces(delivery)).unwrap(),
            serde_json::json!({"replaces": "00000000-0000-0000-0000-000000000007"})
        );
        assert_eq!(
            serde_json::to_value(PeerBriefCause::Follows(delivery)).unwrap(),
            serde_json::json!({"follows": "00000000-0000-0000-0000-000000000007"})
        );
        assert_eq!(
            serde_json::to_value(PeerBriefDelivery::Honored).unwrap(),
            serde_json::json!("honored")
        );
        assert_eq!(
            serde_json::to_value(PeerBriefDelivery::Unconfirmed).unwrap(),
            serde_json::json!("unconfirmed")
        );
    }
}
