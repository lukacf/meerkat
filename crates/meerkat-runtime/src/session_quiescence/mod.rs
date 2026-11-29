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

use crate::meerkat_machine::dsl as mm_dsl;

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

/// Forward-only count of the live opens admitted for one session entry
/// incarnation.
///
/// The session entry owns it, so it survives a driver recycle inside the
/// entry and starts at zero with a new entry. It is bumped where the live
/// open admission is applied to the session authority, inside the hold of
/// the authority's lock, for every admission the machine resolved as
/// admitted: also for a channel no mob actor dispatched. It never goes back,
/// not when the channel closes either.
///
/// Observation only: nothing decides on it.
#[derive(Debug, Default)]
pub(crate) struct SessionLiveOpensAdmitted(AtomicU64);

impl SessionLiveOpensAdmitted {
    /// A count of its own, starting at zero.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Count every live open the effects of one transition report as
    /// admitted. The caller holds the session authority's lock.
    pub(crate) fn count_admitted(&self, effects: &[mm_dsl::MeerkatMachineEffect]) {
        for effect in effects {
            if matches!(
                effect,
                mm_dsl::MeerkatMachineEffect::LiveOpenAdmissionResolved { admitted: true, .. }
            ) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    /// The current count.
    pub(crate) fn load(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// What [`crate::meerkat_machine::MeerkatMachine::session_quiescence`]
/// answers for one session.
///
/// Provisional: an observation-only read for a host's idle observation. Not a
/// stable contract; it may change or be removed in any release.
#[doc(hidden)]
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionQuiescenceRead {
    /// The evidence could not be read without waiting, or it is not
    /// complete. Never read this as "nothing unfinished".
    Unavailable(SessionQuiescenceUnavailable),
    /// The runtime's map of sessions was read and holds no entry for the
    /// session. Whether the session holds durable work is another read.
    NotRegistered,
    /// The session is registered; this is what its evidence shows.
    Registered(SessionQuiescence),
}

/// Why a quiescence read has no answer.
///
/// Provisional: an observation-only read for a host's idle observation. Not a
/// stable contract; it may change or be removed in any release.
#[doc(hidden)]
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionQuiescenceUnavailable {
    /// The runtime's map of sessions is write-held (a registration or an
    /// executor claim is under way): the read does not wait for it.
    SessionMapBusy,
    /// The session's drain slot does not hold the comms runtime the caller
    /// passed: no drain task serves that runtime's inbox for this entry, so
    /// the drain's in-flight marker says nothing about that inbox.
    DrainRuntimeMismatch,
    /// The operations registry's lock is write-held (a terminal transition
    /// may be persisting under it): the read does not wait for it.
    OperationsRegistryBusy,
    /// The entry's durability health or the pending degraded settlements
    /// could not be read.
    DurabilityUnreadable,
    /// The authority's terminality function refused the phase the authority
    /// holds for this input (or the input's key is not an input id). Such an
    /// entry is not counted active; the read says so instead of answering.
    InputTerminalityRefused {
        /// The input's key in the authority's state, for a log line.
        input_id: String,
    },
}

/// One member seated under a session: an operation of kind `MobMemberChild`
/// in status `Running` in the session's operations registry. A mob registers
/// each member it seats as such an operation, in the registry of the session
/// that owns the member, and the operation stays `Running` from the member's
/// spawn to its retirement. It says "a member is seated here" and nothing
/// about work: the member's work is in the member's own session.
///
/// Provisional: an observation-only read for a host's idle observation. Not a
/// stable contract; it may change or be removed in any release.
#[doc(hidden)]
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandingMemberOperation {
    /// The operation's id in the session's operations registry.
    pub operation_id: meerkat_core::ops::OperationId,
    /// The child the operation names, as the registry's authority holds it
    /// (`op_sources`): the child's session for a local member, the peer for
    /// a placed one. `None` when the authority holds no source for the
    /// operation, or holds one it cannot read as a source.
    pub source: Option<meerkat_core::ops_lifecycle::OperationSource>,
}

/// What a registered session's authority holds of the replay a live
/// channel's close detaches (see [`SessionQuiescence::live_close_replay`]).
///
/// A close can leave rows the member's held turn boundary deferred. The
/// close's host realization replays them after the close is recorded, on a
/// task of its own, with no bound on its wait. The session machine holds that
/// replay as a fact: begun while the channel is still bound, before the close
/// is recorded (`BeginLiveCloseReplay`), and ended once by the replay's owner
/// (`EndLiveCloseReplay`), whatever the way it ended.
///
/// The values are ordered as the read decides them: an open channel first,
/// then a running replay, then how the last one ended.
///
/// Provisional: an observation-only read for a host's idle observation. Not a
/// stable contract; it may change or be removed in any release.
#[doc(hidden)]
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLiveCloseReplay {
    /// No live open was ever admitted for this entry incarnation, and its
    /// authority holds no replay. A new entry of a session (a restart, a
    /// registration anew) reads this: the replay of an earlier incarnation
    /// held its rows in memory only and belongs to no entry any more.
    NeverOpened,
    /// A live channel is open now ([`SessionQuiescence::live_channel_open`]).
    /// A replay of an earlier close may still be running beside it; it is
    /// read again once the channel is closed.
    ChannelOpen,
    /// No channel is open, and the replay of at least one close has not
    /// ended: rows of a closed channel are still to be written on this
    /// session.
    Running,
    /// No channel is open, no replay is running, and no replay has ended
    /// since the last admitted open: the channel went away on a path that
    /// detaches no replay (the provider's own close, a failed open).
    NoneBegun,
    /// No channel is open, no replay is running, and the replay that ended
    /// last ended cleanly: every row it held was applied, or its close
    /// detached none.
    EndedCleanly,
    /// No channel is open, no replay is running, and the replay that ended
    /// last did not end cleanly. Nothing of it runs any more.
    EndedOtherwise(SessionLiveCloseReplayEnd),
}

/// How a close's replay ended when it did not end cleanly.
///
/// Provisional: an observation-only read for a host's idle observation. Not a
/// stable contract; it may change or be removed in any release.
#[doc(hidden)]
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLiveCloseReplayEnd {
    /// The replay ran to its end and the session refused at least one row:
    /// that row is not in the transcript (a runtime notice names it).
    RowsUnrecorded,
    /// The replay's owner went away before it reported an end: its task was
    /// cancelled or panicked, or the close's realization failed after the
    /// close was recorded. Whether every row landed is not known.
    Interrupted,
}

impl SessionLiveCloseReplay {
    /// The value for one sample of the session authority's state. `state` is
    /// read inside the hold of the authority's lock; `live_opens_admitted` is
    /// the entry's count, sampled in the same hold.
    pub(crate) fn sample(
        state: &mm_dsl::MeerkatMachineState,
        session_key: &str,
        live_opens_admitted: u64,
    ) -> Self {
        if state
            .live_active_channel_by_session
            .contains_key(session_key)
        {
            return Self::ChannelOpen;
        }
        if !state.live_close_replay_running_channels.is_empty() {
            return Self::Running;
        }
        match state.live_close_replay_last_outcome {
            Some(mm_dsl::LiveCloseReplayOutcome::Clean) => Self::EndedCleanly,
            Some(mm_dsl::LiveCloseReplayOutcome::RowsUnrecorded) => {
                Self::EndedOtherwise(SessionLiveCloseReplayEnd::RowsUnrecorded)
            }
            Some(mm_dsl::LiveCloseReplayOutcome::Interrupted) => {
                Self::EndedOtherwise(SessionLiveCloseReplayEnd::Interrupted)
            }
            None if live_opens_admitted == 0 => Self::NeverOpened,
            None => Self::NoneBegun,
        }
    }
}

/// The quiescence evidence of one registered session, read at one instant
/// without waiting.
///
/// `generation` is forward-only: every change of a fact below moves it. Two
/// reads with the same `registration` and the same `generation` are reads
/// of an unchanged session; the phase, the run, the active inputs, the live
/// channel and `generation` are sampled inside one hold of the session
/// authority's lock.
///
/// Provisional: an observation-only read for a host's idle observation. Not a
/// stable contract; it may change or be removed in any release.
#[doc(hidden)]
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionQuiescence {
    /// The entry incarnation that was read (the value
    /// `current_session_registration_witness` answers). Comparable.
    pub registration: crate::meerkat_machine::RuntimeSessionRegistrationWitness,
    /// The entry's quiescence counter, sampled with the facts below.
    pub generation: u64,
    /// Inputs the session authority holds in a phase that is not terminal.
    pub active_inputs: usize,
    /// A run is current, or the phase is `Running`.
    pub run_in_flight: bool,
    /// The session has an active live channel.
    pub live_channel_open: bool,
    /// A closed live channel of the session still owes its deferred
    /// close-time settlement (the machine's
    /// `live_close_settlement_deferred_channels` holds a channel): late
    /// writes on this session are still to come.
    pub live_close_settlement_deferred: bool,
    /// How many live opens were admitted for this entry incarnation, ever:
    /// forward-only, not lowered by a close, zero for a new entry. It does
    /// NOT make [`Self::is_quiet`] false. The work a live channel's close
    /// detaches (a replay of rows) is read as [`Self::live_close_replay`].
    pub live_opens_admitted: u64,
    /// The replay a live channel's close detaches, as the session authority
    /// holds it, sampled in the same hold of the authority's lock as the
    /// facts above. [`SessionLiveCloseReplay::Running`] makes
    /// [`Self::is_quiet`] false: rows of a closed channel are still to be
    /// written on this session. An ended replay is history and does not; a
    /// caller that must not say "idle" after a replay that did not end
    /// cleanly turns [`SessionLiveCloseReplay::EndedOtherwise`] into a cause
    /// of its own.
    pub live_close_replay: SessionLiveCloseReplay,
    /// Operations in a status that is not terminal (`Provisioning`,
    /// `Running`, `Retiring`), except an operation of kind `MobMemberChild`
    /// in `Running`: that is a seated member, listed in
    /// `standing_member_operations`. A member's operation in `Provisioning`
    /// (a spawn in flight) or `Retiring` (a retirement in flight) counts
    /// here, and every other kind counts in each of the three statuses.
    pub operations_open: usize,
    /// The members seated under this session, of any mob: every operation of
    /// kind `MobMemberChild` in `Running` in the session's registry, by its
    /// id and the child it names, in operation id order, taken in the same
    /// try of the registry's lock as `operations_open`. It does NOT make
    /// [`Self::is_quiet`] false: a seated member is not unfinished work of
    /// this session, and its own work is read from its own session. A caller
    /// matches these identities against the members it knows; one it cannot
    /// match names a member whose work it has not read.
    pub standing_member_operations: Vec<StandingMemberOperation>,
    /// A drain task holds an item it popped from the inbox and the runtime
    /// has not accepted yet.
    pub drain_item_in_hand: bool,
    /// The entry's durability health is not ready, or a degraded settlement
    /// of its gate is pending. A registered entry's health is published
    /// ready before the entry enters the runtime's map, so "not ready" here
    /// is a real degradation. A degraded entry never becomes ready again: it
    /// reads degraded, with nothing running, until its registration is
    /// replaced, which is a new entry with another registration witness.
    pub degraded: bool,
}

impl SessionQuiescence {
    /// Whether nothing is unfinished: every count of unfinished work zero,
    /// every flag down and no close's replay running. `live_opens_admitted`
    /// and an ended replay are history, not unfinished work, and do not
    /// enter; neither do the seated members of `standing_member_operations`.
    /// It says nothing about the session's inbox, which is not this read's.
    ///
    /// Provisional: an observation-only read for a host's idle observation.
    /// Not a stable contract; it may change or be removed in any release.
    #[doc(hidden)]
    #[must_use]
    pub fn is_quiet(&self) -> bool {
        self.active_inputs == 0
            && !self.run_in_flight
            && !self.live_channel_open
            && !self.live_close_settlement_deferred
            && self.live_close_replay != SessionLiveCloseReplay::Running
            && self.operations_open == 0
            && !self.drain_item_in_hand
            && !self.degraded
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
