//! Observation-only quiescence evidence for one runtime session entry.
//!
//! A host that wants to say "this session is idle" needs more than one read
//! of the session's state: it reads the state twice and must know that
//! nothing moved in between. This module holds the forward-only counter that
//! makes two such reads comparable. Nothing here decides anything: the
//! generated `MeerkatMachine` authority stays the only owner of session
//! lifecycle truth, and no value of this module is stored, persisted or fed
//! back into a transition.
//!
//! Local prototype. Nothing in this module is a stable contract.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub(crate) mod doors;

#[cfg(test)]
mod door_row;

/// Forward-only change counter of one session entry incarnation.
///
/// Created together with the entry's shared `MeerkatMachine` authority and
/// handed, by value, to everything that authority is handed to (the entry,
/// its driver, its session-owned handles, its operations registry). It is
/// never found by comparing addresses.
///
/// The counter only ever grows. Every line that can change what a quiescence
/// read samples from the session authority bumps it while it holds the
/// authority's lock, so a reader that samples the state and the counter under
/// that same lock always sees a counter that belongs to the state it read.
/// Facts kept under another lock (the operations registry, the comms drain's
/// in-flight marker) bump twice, once before and once after their change, so
/// a sample taken between the two differs from the one before and the one
/// after.
///
/// Clones share one count.
#[derive(Clone, Debug, Default)]
pub(crate) struct SessionQuiescenceCounter(Arc<AtomicU64>);

impl SessionQuiescenceCounter {
    /// A counter of its own, starting at zero.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Advance the counter by one. It never goes back.
    pub(crate) fn bump(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    /// The current count.
    // Read by the quiescence read and its rows.
    #[allow(dead_code)]
    pub(crate) fn load(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// In-flight marker of a session's comms drain: whether a drain task holds
/// an item it took out of the inbox and the runtime has not accepted yet.
///
/// A volatile inbox item (a lifecycle notice among them) is popped before it
/// is accepted and is then held only by the drain task: for that stretch the
/// inbox is empty and the runtime knows no input. The marker covers it. The
/// session entry owns the marker and hands it to every drain task of the
/// session; a task raises it BEFORE the volatile hand-off and lowers it
/// after the item was accepted, so no instant shows the inbox and the marker
/// both empty while an item is on its way.
///
/// The marker is an atomic and not a fact of the session authority, so each
/// raise and each lower bumps the entry's counter twice, before and after
/// the change (see [`SessionQuiescenceCounter`]).
///
/// Clones share one marker. Observation only: nothing decides on it.
#[derive(Clone, Debug)]
pub(crate) struct SessionDrainInFlightMarker {
    in_hand: Arc<AtomicUsize>,
    counter: SessionQuiescenceCounter,
}

impl SessionDrainInFlightMarker {
    /// A lowered marker that counts on `counter`, the session entry's.
    pub(crate) fn new(counter: SessionQuiescenceCounter) -> Self {
        Self {
            in_hand: Arc::new(AtomicUsize::new(0)),
            counter,
        }
    }

    /// Raise the marker for one item the caller is about to take out of the
    /// inbox. The marker stays raised until the returned guard is dropped:
    /// after the item was accepted, or when the holding task is aborted.
    pub(crate) fn raise(&self) -> SessionDrainItemInHand {
        self.counter.bump();
        self.in_hand.fetch_add(1, Ordering::SeqCst);
        self.counter.bump();
        SessionDrainItemInHand {
            marker: self.clone(),
        }
    }

    /// Whether a drain task holds an item now.
    // Read by the quiescence read and its rows.
    #[allow(dead_code)]
    pub(crate) fn is_raised(&self) -> bool {
        self.in_hand.load(Ordering::SeqCst) > 0
    }
}

/// One item in a drain task's hand. Not clonable: one raise, one lower.
/// Dropping it lowers the marker, on every way out of the task's step and
/// when the task is aborted.
#[derive(Debug)]
pub(crate) struct SessionDrainItemInHand {
    marker: SessionDrainInFlightMarker,
}

impl Drop for SessionDrainItemInHand {
    fn drop(&mut self) {
        self.marker.counter.bump();
        self.marker.in_hand.fetch_sub(1, Ordering::SeqCst);
        self.marker.counter.bump();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drain_marker_raises_and_lowers_with_two_bumps_each() {
        let counter = SessionQuiescenceCounter::new();
        let marker = SessionDrainInFlightMarker::new(counter.clone());
        assert!(!marker.is_raised());
        assert_eq!(counter.load(), 0);

        let first = marker.raise();
        assert!(marker.is_raised());
        assert_eq!(counter.load(), 2, "a raise bumps before and after");

        // A second holder (a replacement task that overlaps the old one)
        // keeps the marker raised until both are gone.
        let second = marker.clone().raise();
        assert_eq!(counter.load(), 4);
        drop(first);
        assert!(marker.is_raised());
        assert_eq!(counter.load(), 6, "a lower bumps before and after");
        drop(second);
        assert!(!marker.is_raised());
        assert_eq!(counter.load(), 8);
    }

    #[tokio::test]
    async fn an_aborted_task_lowers_the_drain_marker_it_raised() {
        let counter = SessionQuiescenceCounter::new();
        let marker = SessionDrainInFlightMarker::new(counter.clone());
        let (raised_tx, raised_rx) = tokio::sync::oneshot::channel();
        let task_marker = marker.clone();
        let task = tokio::spawn(async move {
            let _item = task_marker.raise();
            let _ = raised_tx.send(());
            std::future::pending::<()>().await;
        });
        raised_rx.await.unwrap_or(());
        assert!(marker.is_raised());
        task.abort();
        assert!(task.await.is_err_and(|error| error.is_cancelled()));
        assert!(!marker.is_raised(), "the abort dropped the guard");
        assert_eq!(counter.load(), 4);
    }

    #[test]
    fn session_quiescence_counter_clones_share_one_forward_count() {
        let counter = SessionQuiescenceCounter::new();
        let clone = counter.clone();
        assert_eq!(counter.load(), 0);
        clone.bump();
        assert_eq!(counter.load(), 1);
        counter.bump();
        assert_eq!(clone.load(), 2);
        let other = SessionQuiescenceCounter::new();
        assert_eq!(other.load(), 0, "a new counter is its own count");
    }
}
