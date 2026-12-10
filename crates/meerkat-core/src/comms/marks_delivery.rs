//! What became of the delivery marks of a sent peer message.
//!
//! A marked send returns this beside the receipt every send returns, so the
//! fact about a mark a later release adds becomes a member of
//! [`PeerMessageMarksDelivery`] and no receipt type grows again. It says what
//! the receiver took, not what was sent: the marks themselves are
//! [`PeerMessageMarks`](super::PeerMessageMarks).

use serde::{Deserialize, Serialize};

use super::{PeerMessageMarks, PeerMessageMember, SendReceipt};

/// What the sender of a marked peer message knows of the delivery of its
/// marks. A message without any mark has an empty value.
///
/// Build one with [`PeerMessageMarksDelivery::of_sent`]; the type is open so
/// a later release can add a fact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PeerMessageMarksDelivery {
    /// The marks of the sent message that its receiver named as taken. It
    /// holds only marks the message carried: a receiver is never recorded as
    /// having taken a mark the sender did not send.
    ///
    /// Present: of the marks sent, exactly these were taken, so a mark that
    /// was sent and is not listed was not taken. Absent: the receiver named
    /// none and the sender cannot tell. That is the answer of a receiver on
    /// a release that does not know marks, of a receiver that read no mark,
    /// and of a delivery on which sender or receiver does not authenticate
    /// the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<Vec<PeerMessageMember>>,
}

impl PeerMessageMarksDelivery {
    /// What the sender of a message that carried `sent` knows when its
    /// receiver named `named` as taken (`None`: it named nothing).
    ///
    /// Only the marks that were sent are kept, in their one fixed order: a
    /// name outside them is dropped. A message that carried no mark has the
    /// empty value whatever its receiver named.
    pub fn of_sent(sent: &PeerMessageMarks, named: Option<Vec<PeerMessageMember>>) -> Self {
        let Some(sent) = PeerMessageMember::taken(sent) else {
            return Self::default();
        };
        Self {
            taken: named.map(|named| {
                sent.into_iter()
                    .filter(|member| named.contains(member))
                    .collect()
            }),
        }
    }

    /// Whether no fact is recorded.
    pub fn is_empty(&self) -> bool {
        let Self { taken } = self;
        taken.is_none()
    }

    /// Whether the receiver took `member`, a mark the message carried:
    /// `Some(true)` when it named it, `Some(false)` when it named marks and
    /// not this one, `None` when it named none and the sender cannot tell.
    pub fn took(&self, member: &PeerMessageMember) -> Option<bool> {
        self.taken.as_ref().map(|taken| taken.contains(member))
    }
}

/// The receipt of a send that was given delivery marks: the receipt every
/// send returns and, for each mark, what the sender knows of its delivery.
///
/// Returned by [`CommsRuntime::send_marked`](crate::agent::CommsRuntime::send_marked).
/// The type is open so a later release can add a fact.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MarkedSendReceipt {
    /// The receipt of the send itself.
    pub receipt: SendReceipt,
    /// What the sender knows of the delivery of each mark the message
    /// carried. Empty for a message without a mark.
    pub marks_delivery: PeerMessageMarksDelivery,
}

impl MarkedSendReceipt {
    /// The receipt of a marked send.
    pub fn new(receipt: SendReceipt, marks_delivery: PeerMessageMarksDelivery) -> Self {
        Self {
            receipt,
            marks_delivery,
        }
    }

    /// The receipt of a send that carried no mark.
    pub fn unmarked(receipt: SendReceipt) -> Self {
        Self::new(receipt, PeerMessageMarksDelivery::default())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn peer_message_marks_delivery_is_empty_by_default_and_serializes_no_member() {
        let delivery = PeerMessageMarksDelivery::default();
        assert!(delivery.is_empty());
        assert_eq!(
            serde_json::to_value(&delivery).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn peer_message_marks_delivery_ignores_a_fact_this_release_does_not_know() {
        let read: PeerMessageMarksDelivery =
            serde_json::from_value(serde_json::json!({ "a_later_fact": "taken" })).unwrap();
        assert_eq!(read, PeerMessageMarksDelivery::default());
    }

    #[test]
    fn peer_message_marks_delivery_says_taken_not_taken_or_cannot_tell() {
        use crate::comms::{PeerAttachment, PeerBrief, PeerBriefTopic};
        let brief = PeerBrief::new(PeerBriefTopic::parse("status").unwrap());
        let attachments = vec![PeerAttachment::too_large(None, "text/plain", 2, 1)];
        let both = PeerMessageMarks::default()
            .with_brief(brief)
            .with_attachments(attachments);

        // The receiver named one of the two marks sent.
        let named =
            PeerMessageMarksDelivery::of_sent(&both, Some(vec![PeerMessageMember::Attachments]));
        assert!(!named.is_empty());
        assert_eq!(named.took(&PeerMessageMember::Attachments), Some(true));
        assert_eq!(named.took(&PeerMessageMember::Brief), Some(false));
        assert_eq!(
            serde_json::to_value(&named).unwrap(),
            serde_json::json!({ "taken": ["attachments"] })
        );
        let read: PeerMessageMarksDelivery =
            serde_json::from_value(serde_json::json!({ "taken": ["attachments", "later"] }))
                .unwrap();
        assert_eq!(read.took(&PeerMessageMember::Attachments), Some(true));
        assert_eq!(read.took(&PeerMessageMember::Brief), Some(false));

        // The receiver named nothing: the sender cannot tell.
        let unnamed = PeerMessageMarksDelivery::of_sent(&both, None);
        assert!(unnamed.is_empty());
        assert_eq!(unnamed.took(&PeerMessageMember::Brief), None);
    }

    #[test]
    fn peer_message_marks_delivery_holds_only_marks_that_were_sent() {
        use crate::comms::{PeerBrief, PeerBriefTopic};
        let brief_only = PeerMessageMarks::default()
            .with_brief(PeerBrief::new(PeerBriefTopic::parse("status").unwrap()));

        // A receiver that names a mark the message did not carry, and a word
        // of a later release: neither is recorded as taken.
        let named = PeerMessageMarksDelivery::of_sent(
            &brief_only,
            Some(vec![
                PeerMessageMember::Attachments,
                PeerMessageMember::Unknown("later".to_string()),
                PeerMessageMember::Brief,
            ]),
        );
        assert_eq!(named.taken, Some(vec![PeerMessageMember::Brief]));
        assert_eq!(named.took(&PeerMessageMember::Attachments), Some(false));

        // It named marks, and none of those sent: the mark sent was not taken.
        let none_of_mine = PeerMessageMarksDelivery::of_sent(
            &brief_only,
            Some(vec![PeerMessageMember::Attachments]),
        );
        assert_eq!(none_of_mine.taken, Some(Vec::new()));
        assert_eq!(none_of_mine.took(&PeerMessageMember::Brief), Some(false));

        // A message without a mark has the empty value whatever was named.
        let unmarked = PeerMessageMarksDelivery::of_sent(
            &PeerMessageMarks::default(),
            Some(vec![PeerMessageMember::Brief]),
        );
        assert_eq!(unmarked, PeerMessageMarksDelivery::default());
    }
}
