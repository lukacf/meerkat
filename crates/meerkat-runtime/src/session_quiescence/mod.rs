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
use std::sync::atomic::{AtomicU64, Ordering};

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
    // Called by the counted door helpers; they arrive with the bump places.
    #[allow(dead_code)]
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

#[cfg(test)]
mod tests {
    use super::*;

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
