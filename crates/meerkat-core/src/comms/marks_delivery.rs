//! What became of the delivery marks of a sent peer message.
//!
//! A marked send returns this beside the receipt every send returns, so the
//! fact about a mark a later release adds becomes a member of
//! [`PeerMessageMarksDelivery`] and no receipt type grows again. It says what
//! the receiver took, not what was sent: the marks themselves are
//! [`PeerMessageMarks`](super::PeerMessageMarks).

use serde::{Deserialize, Serialize};

use super::SendReceipt;

/// For each delivery mark of a sent peer message, what the sender knows of
/// its delivery. Every fact is optional and absent for a mark the message did
/// not carry; a message without any mark has an empty value.
///
/// Build one with [`PeerMessageMarksDelivery::default`]; the type is open so
/// a later release can add a fact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PeerMessageMarksDelivery {}

impl PeerMessageMarksDelivery {
    /// Whether no fact is recorded.
    pub fn is_empty(&self) -> bool {
        let Self {} = self;
        true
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
}
