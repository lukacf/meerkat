//! What a peer ingress queue keeps of the items it handed off.
//!
//! Typed state of the queue, written at the exact hand-off and nowhere else:
//! a row per hand-off (who sent it, what it was, both clocks, how it left,
//! none of the content) and a count per sender.
//!
//! The rows are kept so that what one sender sends takes nothing from what
//! is kept of another:
//!
//! - each sender has its own entry, with its own counts and its own bounded
//!   list of its most recent rows; however much one sender sends, only its
//!   own oldest rows leave;
//! - an item that names no sender peer has a bounded list of its own;
//! - a peer lifecycle notice is about another peer than the one that carried
//!   it, so it has a bounded list of its own and is no sender's row or count;
//! - an entry is made only for a sender the queue's trust held when the item
//!   was admitted; any other sender's hand-off is counted, without a row and
//!   without a name.
//!
//! Memory is bounded all the same: at most
//! [`PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED`] senders keep rows. When one
//! more sender hands off its first item, the sender whose own last hand-off
//! is the oldest gives up its rows and keeps its counts. How much a sender
//! sends never decides that: only how many different senders hand off.

use std::collections::VecDeque;

use meerkat_core::interaction::{PeerIngressTerminalOutcomeKind, PeerInputClass};
use meerkat_core::{
    PEER_INGRESS_RECENT_DELIVERED_CAPACITY, PEER_INGRESS_RECENT_DELIVERED_PER_SENDER,
    PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED, PeerIngressDeliveredOutcome,
    PeerIngressDeliveredSnapshot, PeerIngressSenderDeliveryCounts,
};

/// One sender's entry.
#[derive(Debug)]
struct SenderDelivered {
    counts: PeerIngressSenderDeliveryCounts,
    /// The place of this sender's most recent hand-off among all the
    /// hand-offs recorded for senders: which sender's is the oldest.
    last_handoff: u64,
}

/// The hand-offs a queue keeps.
#[derive(Debug, Default)]
pub(super) struct DeliveredRecord {
    without_sender: VecDeque<PeerIngressDeliveredSnapshot>,
    lifecycle: VecDeque<PeerIngressDeliveredSnapshot>,
    /// In the order the senders were first seen.
    by_sender: Vec<SenderDelivered>,
    from_uncounted_senders: u64,
    /// How many hand-offs were recorded for senders so far.
    sender_handoffs: u64,
}

/// Keep `row` as the newest of a list bounded by
/// [`PEER_INGRESS_RECENT_DELIVERED_CAPACITY`], dropping the oldest at the
/// bound.
fn keep_bounded(
    list: &mut VecDeque<PeerIngressDeliveredSnapshot>,
    row: PeerIngressDeliveredSnapshot,
) {
    if list.len() >= PEER_INGRESS_RECENT_DELIVERED_CAPACITY {
        list.pop_front();
    }
    list.push_back(row);
}

impl DeliveredRecord {
    /// Record one hand-off. `trusted_at_admission`: the queue's trust held
    /// the item's sender when the item was admitted.
    pub(super) fn record(&mut self, row: PeerIngressDeliveredSnapshot, trusted_at_admission: bool) {
        if matches!(
            row.class,
            PeerInputClass::PeerLifecycleAdded
                | PeerInputClass::PeerLifecycleRetired
                | PeerInputClass::PeerLifecycleUnwired
        ) {
            keep_bounded(&mut self.lifecycle, row);
            return;
        }
        let Some(sender) = row.canonical_peer_id else {
            keep_bounded(&mut self.without_sender, row);
            return;
        };
        let known = self
            .by_sender
            .iter()
            .position(|entry| entry.counts.canonical_peer_id == sender);
        let position = match known {
            Some(position) => position,
            None if trusted_at_admission => {
                self.by_sender.push(SenderDelivered {
                    counts: PeerIngressSenderDeliveryCounts {
                        canonical_peer_id: sender,
                        display_name: None,
                        accepted: 0,
                        deduplicated: 0,
                        rejected: 0,
                        volatile_handed_off: 0,
                        recent: Vec::new(),
                    },
                    last_handoff: 0,
                });
                self.by_sender.len().saturating_sub(1)
            }
            None => {
                self.from_uncounted_senders = self.from_uncounted_senders.saturating_add(1);
                return;
            }
        };
        self.sender_handoffs = self.sender_handoffs.saturating_add(1);
        let handoff = self.sender_handoffs;
        let Some(entry) = self.by_sender.get_mut(position) else {
            return;
        };
        entry.last_handoff = handoff;
        if let Some(name) = row.display_name.clone() {
            entry.counts.display_name = Some(name);
        }
        let count = match row.outcome {
            PeerIngressDeliveredOutcome::Runtime(PeerIngressTerminalOutcomeKind::Accepted) => {
                &mut entry.counts.accepted
            }
            PeerIngressDeliveredOutcome::Runtime(PeerIngressTerminalOutcomeKind::Deduplicated) => {
                &mut entry.counts.deduplicated
            }
            PeerIngressDeliveredOutcome::Runtime(PeerIngressTerminalOutcomeKind::Rejected) => {
                &mut entry.counts.rejected
            }
            PeerIngressDeliveredOutcome::VolatileHandedOff => &mut entry.counts.volatile_handed_off,
        };
        *count = count.saturating_add(1);
        let keeps_rows = !entry.counts.recent.is_empty();
        if entry.counts.recent.len() >= PEER_INGRESS_RECENT_DELIVERED_PER_SENDER {
            entry.counts.recent.remove(0);
        }
        entry.counts.recent.push(row);
        if !keeps_rows {
            self.bound_senders_with_rows(position);
        }
    }

    /// Keep the senders that hold rows within their bound. Called when the
    /// sender at `newest` handed off an item while it held no row: if more
    /// senders hold rows now than the bound allows, the sender whose own last
    /// hand-off is the oldest gives up its rows and keeps its counts.
    fn bound_senders_with_rows(&mut self, newest: usize) {
        let with_rows = self
            .by_sender
            .iter()
            .filter(|entry| !entry.counts.recent.is_empty())
            .count();
        if with_rows <= PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED {
            return;
        }
        let oldest = self
            .by_sender
            .iter_mut()
            .enumerate()
            .filter(|(position, entry)| *position != newest && !entry.counts.recent.is_empty())
            .min_by_key(|(_, entry)| entry.last_handoff)
            .map(|(_, entry)| entry);
        if let Some(entry) = oldest {
            entry.counts.recent = Vec::new();
        }
    }

    pub(super) fn without_sender(&self) -> Vec<PeerIngressDeliveredSnapshot> {
        self.without_sender.iter().cloned().collect()
    }

    pub(super) fn lifecycle(&self) -> Vec<PeerIngressDeliveredSnapshot> {
        self.lifecycle.iter().cloned().collect()
    }

    pub(super) fn by_sender(&self) -> Vec<PeerIngressSenderDeliveryCounts> {
        self.by_sender
            .iter()
            .map(|entry| entry.counts.clone())
            .collect()
    }

    pub(super) const fn from_uncounted_senders(&self) -> u64 {
        self.from_uncounted_senders
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::PeerIngressKind;
    use meerkat_core::comms::PeerId;
    use meerkat_core::interaction::InteractionId;
    use meerkat_core::time_compat::SystemTime;

    fn row(sender: Option<PeerId>, class: PeerInputClass) -> PeerIngressDeliveredSnapshot {
        let now = SystemTime::now();
        PeerIngressDeliveredSnapshot {
            raw_item_id: InteractionId(uuid::Uuid::new_v4()),
            interaction_id: None,
            class,
            kind: PeerIngressKind::Message,
            canonical_peer_id: sender,
            display_name: None,
            runtime_input_id: None,
            enqueued_at: now,
            delivered_at: now,
            outcome: PeerIngressDeliveredOutcome::Runtime(PeerIngressTerminalOutcomeKind::Accepted),
        }
    }

    fn message(sender: PeerId) -> PeerIngressDeliveredSnapshot {
        row(Some(sender), PeerInputClass::ActionableMessage)
    }

    fn peers(count: usize) -> Vec<PeerId> {
        (0..count).map(|_| PeerId(uuid::Uuid::new_v4())).collect()
    }

    /// However much one sender sends, another sender's rows and counts are
    /// exactly what they were: a sender's bound is its own.
    #[test]
    fn one_senders_traffic_takes_no_row_and_no_count_from_another_sender() {
        let quiet = PeerId(uuid::Uuid::new_v4());
        let heavy = PeerId(uuid::Uuid::new_v4());
        let mut record = DeliveredRecord::default();
        for _ in 0..3 {
            record.record(message(quiet), true);
        }
        let before = record.by_sender()[0].clone();
        let many = PEER_INGRESS_RECENT_DELIVERED_PER_SENDER * 10
            + PEER_INGRESS_RECENT_DELIVERED_CAPACITY
            + PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED;
        for _ in 0..many {
            record.record(message(heavy), true);
        }
        let after = record.by_sender();
        assert_eq!(after[0], before);
        assert_eq!(after[1].canonical_peer_id, heavy);
        assert_eq!(after[1].total(), many as u64);
        assert_eq!(
            after[1].recent.len(),
            PEER_INGRESS_RECENT_DELIVERED_PER_SENDER
        );
    }

    /// At most a fixed number of senders keep rows. One more sender's first
    /// hand-off takes the rows of the sender whose own last hand-off is the
    /// oldest, and that sender keeps its counts. A sender that keeps rows
    /// takes nobody's, however much it sends.
    #[test]
    fn at_the_bound_of_senders_with_rows_the_oldest_senders_rows_go_and_its_counts_stay() {
        let bound = PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED;
        let senders = peers(bound + 1);
        let mut record = DeliveredRecord::default();
        let with_rows = |record: &DeliveredRecord| {
            record
                .by_sender()
                .iter()
                .filter(|entry| !entry.recent.is_empty())
                .count()
        };
        for sender in &senders[..bound] {
            record.record(message(*sender), true);
        }
        // The second sender sends much more: it keeps rows, and takes nobody's.
        for _ in 0..bound * 2 {
            record.record(message(senders[1]), true);
        }
        assert_eq!(with_rows(&record), bound);

        // One more sender: the first sender's hand-off is the oldest.
        record.record(message(senders[bound]), true);
        let entries = record.by_sender();
        assert_eq!(entries.len(), bound + 1, "every sender keeps its entry");
        assert_eq!(with_rows(&record), bound);
        assert!(
            entries[0].recent.is_empty(),
            "the oldest sender's rows went"
        );
        assert_eq!(entries[0].total(), 1, "and its counts stayed");
        assert_eq!(entries[bound].recent.len(), 1);

        // The first sender hands off again: it keeps rows again, and the
        // sender whose last hand-off is now the oldest is the third (the
        // second sent later).
        record.record(message(senders[0]), true);
        let entries = record.by_sender();
        assert_eq!(with_rows(&record), bound);
        assert_eq!(entries[0].recent.len(), 1);
        assert_eq!(entries[0].total(), 2);
        assert!(!entries[1].recent.is_empty());
        assert!(entries[2].recent.is_empty());
        assert_eq!(entries[2].total(), 1);
    }

    /// A lifecycle notice, an item without a sender and an item of a sender
    /// the queue did not trust at admission are no sender's rows: each goes
    /// to its own place, and no sender's entry changes.
    #[test]
    fn a_notice_an_item_without_a_sender_and_an_untrusted_senders_item_are_no_senders_rows() {
        let sender = PeerId(uuid::Uuid::new_v4());
        let stranger = PeerId(uuid::Uuid::new_v4());
        let mut record = DeliveredRecord::default();
        record.record(message(sender), true);
        let before = record.by_sender();

        for _ in 0..PEER_INGRESS_RECENT_DELIVERED_CAPACITY + 5 {
            record.record(row(Some(sender), PeerInputClass::PeerLifecycleAdded), true);
            record.record(row(None, PeerInputClass::PlainEvent), false);
            record.record(message(stranger), false);
        }

        assert_eq!(record.by_sender(), before);
        assert_eq!(
            record.lifecycle().len(),
            PEER_INGRESS_RECENT_DELIVERED_CAPACITY
        );
        assert_eq!(
            record.without_sender().len(),
            PEER_INGRESS_RECENT_DELIVERED_CAPACITY
        );
        assert_eq!(
            record.from_uncounted_senders(),
            PEER_INGRESS_RECENT_DELIVERED_CAPACITY as u64 + 5
        );
    }
}
