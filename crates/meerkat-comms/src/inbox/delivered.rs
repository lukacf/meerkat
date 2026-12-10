//! What a peer ingress queue keeps of the items it handed off.
//!
//! Typed state of the queue, written at the exact hand-off and nowhere else:
//! a row per hand-off (who sent it, what it was, both clocks, how it left,
//! none of the content).
//!
//! The rows are kept so that how much one sender sends takes nothing from
//! what is kept of another:
//!
//! - each sender has its own entry, with its own bounded list of its most
//!   recent rows; however much one sender sends, only its own oldest rows
//!   leave;
//! - an item that names no sender peer has a bounded list of its own;
//! - a peer lifecycle notice is about another peer than the one that carried
//!   it, so it has a bounded list of its own and is no sender's row;
//! - an entry is made only for a sender the queue's trust held when the item
//!   was admitted; any other sender's hand-off is counted in one counter,
//!   without a row and without a name.
//!
//! Everything here is bounded. An entry exists only while it holds a row,
//! and at most [`PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED`] senders have
//! one: when one more sender hands off, the entry of the sender whose own
//! last hand-off is the oldest goes whole. How much a sender sends never
//! decides that: only how many different senders hand off. So whether a
//! sender has an entry can depend on other senders, and nothing is counted
//! over a sender's whole life: a reader that must not learn of other
//! senders is told nothing of an entry.

use std::collections::{BTreeMap, HashMap, VecDeque};

use meerkat_core::comms::{PeerId, PeerName};
use meerkat_core::interaction::PeerInputClass;
use meerkat_core::{
    PEER_INGRESS_RECENT_DELIVERED_CAPACITY, PEER_INGRESS_RECENT_DELIVERED_PER_SENDER,
    PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED, PeerIngressDeliveredSnapshot,
    PeerIngressSenderDelivered,
};

/// One sender's entry. It holds at least one row.
#[derive(Debug)]
struct SenderDelivered {
    /// The display name the sender's most recent item carried, if any.
    display_name: Option<PeerName>,
    /// The sender's most recent hand-offs, oldest first.
    recent: VecDeque<PeerIngressDeliveredSnapshot>,
    /// The place of this sender's most recent hand-off among all the
    /// hand-offs recorded for senders: its key in `by_last_handoff`.
    last_handoff: u64,
}

/// The hand-offs a queue keeps.
#[derive(Debug, Default)]
pub(super) struct DeliveredRecord {
    without_sender: VecDeque<PeerIngressDeliveredSnapshot>,
    lifecycle: VecDeque<PeerIngressDeliveredSnapshot>,
    /// Each sender's entry, by its peer id.
    by_sender: HashMap<PeerId, SenderDelivered>,
    /// The senders that have an entry, by the place of their last hand-off:
    /// the first is the sender whose last hand-off is the oldest.
    by_last_handoff: BTreeMap<u64, PeerId>,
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
        if !trusted_at_admission && !self.by_sender.contains_key(&sender) {
            self.from_uncounted_senders = self.from_uncounted_senders.saturating_add(1);
            return;
        }
        self.sender_handoffs = self.sender_handoffs.saturating_add(1);
        let handoff = self.sender_handoffs;
        let entry = self
            .by_sender
            .entry(sender)
            .or_insert_with(|| SenderDelivered {
                display_name: None,
                recent: VecDeque::new(),
                last_handoff: handoff,
            });
        // This hand-off is now the sender's most recent one.
        self.by_last_handoff.remove(&entry.last_handoff);
        entry.last_handoff = handoff;
        self.by_last_handoff.insert(handoff, sender);
        if let Some(name) = row.display_name.clone() {
            entry.display_name = Some(name);
        }
        if entry.recent.len() >= PEER_INGRESS_RECENT_DELIVERED_PER_SENDER {
            entry.recent.pop_front();
        }
        entry.recent.push_back(row);
        self.bound_senders();
    }

    /// Keep the senders that have an entry within their bound: while there
    /// are more, the entry of the sender whose own last hand-off is the
    /// oldest goes whole. The sender that handed off last is never that one.
    fn bound_senders(&mut self) {
        while self.by_sender.len() > PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED {
            let Some((_, oldest)) = self.by_last_handoff.pop_first() else {
                return;
            };
            self.by_sender.remove(&oldest);
        }
    }

    pub(super) fn without_sender(&self) -> Vec<PeerIngressDeliveredSnapshot> {
        self.without_sender.iter().cloned().collect()
    }

    pub(super) fn lifecycle(&self) -> Vec<PeerIngressDeliveredSnapshot> {
        self.lifecycle.iter().cloned().collect()
    }

    /// Every sender's entry, the sender whose last hand-off is the oldest
    /// first.
    pub(super) fn by_sender(&self) -> Vec<PeerIngressSenderDelivered> {
        self.by_last_handoff
            .values()
            .filter_map(|sender| {
                let entry = self.by_sender.get(sender)?;
                let mut said = PeerIngressSenderDelivered::new(*sender);
                said.display_name = entry.display_name.clone();
                said.recent = entry.recent.iter().cloned().collect();
                Some(said)
            })
            .collect()
    }

    /// How many hand-offs were of senders outside the queue's trust.
    pub(super) const fn uncounted_handoffs(&self) -> u64 {
        self.from_uncounted_senders
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::interaction::{InteractionId, PeerIngressTerminalOutcomeKind};
    use meerkat_core::time_compat::SystemTime;
    use meerkat_core::{PeerIngressDeliveredOutcome, PeerIngressKind};

    fn row(sender: Option<PeerId>, class: PeerInputClass) -> PeerIngressDeliveredSnapshot {
        let now = SystemTime::now();
        let mut row = PeerIngressDeliveredSnapshot::new(
            InteractionId(uuid::Uuid::new_v4()),
            class,
            PeerIngressKind::Message,
            now,
            now,
            PeerIngressDeliveredOutcome::Runtime(PeerIngressTerminalOutcomeKind::Accepted),
        );
        row.canonical_peer_id = sender;
        row
    }

    fn message(sender: PeerId) -> PeerIngressDeliveredSnapshot {
        row(Some(sender), PeerInputClass::ActionableMessage)
    }

    fn peers(count: usize) -> Vec<PeerId> {
        (0..count).map(|_| PeerId(uuid::Uuid::new_v4())).collect()
    }

    /// The rows the record keeps of `sender`: `None` when it has no entry.
    fn kept_of(record: &DeliveredRecord, sender: PeerId) -> Option<usize> {
        record
            .by_sender()
            .iter()
            .find(|entry| entry.canonical_peer_id == sender)
            .map(|entry| entry.recent.len())
    }

    /// However much one sender sends, another sender's rows are exactly what
    /// they were: a sender's bound on its rows is its own.
    #[test]
    fn one_senders_traffic_takes_no_row_from_another_sender() {
        let quiet = PeerId(uuid::Uuid::new_v4());
        let heavy = PeerId(uuid::Uuid::new_v4());
        let mut record = DeliveredRecord::default();
        for _ in 0..3 {
            record.record(message(quiet), true);
        }
        let entry_of = |record: &DeliveredRecord, sender: PeerId| {
            record
                .by_sender()
                .into_iter()
                .find(|entry| entry.canonical_peer_id == sender)
        };
        let before = entry_of(&record, quiet).expect("the quiet sender has an entry");
        let many = PEER_INGRESS_RECENT_DELIVERED_PER_SENDER * 10
            + PEER_INGRESS_RECENT_DELIVERED_CAPACITY
            + PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED;
        for _ in 0..many {
            record.record(message(heavy), true);
        }
        assert_eq!(entry_of(&record, quiet), Some(before));
        assert_eq!(
            kept_of(&record, heavy),
            Some(PEER_INGRESS_RECENT_DELIVERED_PER_SENDER)
        );
        assert_eq!(record.by_sender().len(), 2);
    }

    /// At most a fixed number of senders have an entry. One more sender's
    /// first hand-off takes the whole entry of the sender whose own last
    /// hand-off is the oldest: nothing is kept of that sender, no row and no
    /// count, so the record never holds more entries than the bound however
    /// many different senders hand off. A sender that has an entry takes
    /// nobody's, however much it sends.
    #[test]
    fn at_the_bound_of_senders_the_oldest_senders_entry_goes_whole() {
        let bound = PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED;
        let senders = peers(bound + 1);
        let mut record = DeliveredRecord::default();
        for sender in &senders[..bound] {
            record.record(message(*sender), true);
        }
        // The second sender sends much more: it keeps its entry, and takes
        // nobody's.
        for _ in 0..bound * 2 {
            record.record(message(senders[1]), true);
        }
        assert_eq!(record.by_sender().len(), bound);

        // One more sender: the first sender's hand-off is the oldest.
        record.record(message(senders[bound]), true);
        assert_eq!(
            record.by_sender().len(),
            bound,
            "no more entries than the bound"
        );
        assert_eq!(
            kept_of(&record, senders[0]),
            None,
            "nothing is kept of the oldest sender"
        );
        assert_eq!(kept_of(&record, senders[bound]), Some(1));

        // The first sender hands off again: it has an entry again, with that
        // one row, and the sender whose last hand-off is now the oldest is
        // the third (the second sent later).
        record.record(message(senders[0]), true);
        assert_eq!(record.by_sender().len(), bound);
        assert_eq!(kept_of(&record, senders[0]), Some(1));
        assert_eq!(
            kept_of(&record, senders[1]),
            Some(PEER_INGRESS_RECENT_DELIVERED_PER_SENDER)
        );
        assert_eq!(kept_of(&record, senders[2]), None);

        // Many times the bound of different senders, each handing off once:
        // the record holds the bound's number of entries and no more.
        for sender in peers(bound * 10) {
            record.record(message(sender), true);
        }
        assert_eq!(record.by_sender().len(), bound);
        assert!(
            record
                .by_sender()
                .iter()
                .all(|entry| !entry.recent.is_empty()),
            "every entry holds a row"
        );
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
            record.uncounted_handoffs(),
            PEER_INGRESS_RECENT_DELIVERED_CAPACITY as u64 + 5
        );
    }
}
