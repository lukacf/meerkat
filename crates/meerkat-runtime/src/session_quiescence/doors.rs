//! The counted write doors of the generated `MeerkatMachine` authority.
//!
//! The generated authority's state can be written through three doors: the
//! mutator's `apply`, a signal's `apply_signal`, and `restore_snapshot`. This
//! is the one module of shipped code in this crate that may call a door on an
//! authority a session entry shares; a source row
//! (`session_quiescence::door_row`) reads the crate and fails on any other
//! door call that is not listed there with its reason.
//!
//! Each helper performs exactly the door call and bumps the session entry's
//! quiescence counter. The caller passes the `&mut` authority it reached
//! through the shared authority's lock, so the bump is made inside the hold
//! of that lock, right after the door returns. A refused apply bumps too:
//! that only costs a reader one "unstable" answer.
//!
//! Observation only: the helpers return what the door returned and change
//! nothing else.

use super::SessionQuiescenceCounter;
use crate::meerkat_machine::dsl as mm_dsl;

/// `MeerkatMachineMutator::apply` on a session's shared authority, counted.
///
/// `authority` is the guard's target: the caller holds the shared
/// authority's lock. `counter` is the counter created with that authority.
pub(crate) fn counted_apply(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    counter: &SessionQuiescenceCounter,
    input: mm_dsl::MeerkatMachineInput,
) -> Result<mm_dsl::MeerkatMachineTransition, mm_dsl::MeerkatMachineTransitionError> {
    let applied = mm_dsl::MeerkatMachineMutator::apply(authority, input);
    counter.bump();
    applied
}

/// `apply_signal` on a session's shared authority, counted. See
/// [`counted_apply`].
pub(crate) fn counted_apply_signal(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    counter: &SessionQuiescenceCounter,
    signal: mm_dsl::MeerkatMachineSignal,
) -> Result<mm_dsl::MeerkatMachineTransition, mm_dsl::MeerkatMachineTransitionError> {
    let applied = authority.apply_signal(signal);
    counter.bump();
    applied
}

/// `restore_snapshot` on a session's shared authority, counted. See
/// [`counted_apply`].
pub(crate) fn counted_restore_snapshot(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    counter: &SessionQuiescenceCounter,
    snapshot: mm_dsl::MeerkatMachineAuthoritySnapshot,
) {
    authority.restore_snapshot(snapshot);
    counter.bump();
}

/// `MeerkatMachineMutator::apply` on an authority value that is kept under a
/// lock of its own and not under the session authority's (the operations
/// registry's authority), counted on the session's counter.
///
/// A quiescence read samples the counter under the session authority's lock
/// and such a fact under its own lock, so the counter could be read between
/// the change and one bump. Two increments, one before the change and one
/// after it, both inside the hold of the fact's own lock, close that: a
/// sample taken between them differs from the sample before and from the
/// sample after.
pub(crate) fn counted_apply_under_other_lock(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    counter: &SessionQuiescenceCounter,
    input: mm_dsl::MeerkatMachineInput,
) -> Result<mm_dsl::MeerkatMachineTransition, mm_dsl::MeerkatMachineTransitionError> {
    counter.bump();
    let applied = mm_dsl::MeerkatMachineMutator::apply(authority, input);
    counter.bump();
    applied
}

/// `restore_snapshot` on an authority value kept under a lock of its own,
/// counted with two increments. See [`counted_apply_under_other_lock`].
pub(crate) fn counted_restore_snapshot_under_other_lock(
    authority: &mut mm_dsl::MeerkatMachineAuthority,
    counter: &SessionQuiescenceCounter,
    snapshot: mm_dsl::MeerkatMachineAuthoritySnapshot,
) {
    counter.bump();
    authority.restore_snapshot(snapshot);
    counter.bump();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn initialized() -> mm_dsl::MeerkatMachineAuthority {
        crate::meerkat_machine::dsl_authority::new_initialized_authority(
            "counted door test authority must initialize",
        )
    }

    #[test]
    fn counted_apply_bumps_once_for_an_accepted_and_for_a_refused_input() {
        let counter = SessionQuiescenceCounter::new();
        let mut authority = initialized();
        let accepted = counted_apply(
            &mut authority,
            &counter,
            mm_dsl::MeerkatMachineInput::ClassifyTurnTerminality {},
        );
        assert!(accepted.is_ok(), "{accepted:?}");
        assert_eq!(counter.load(), 1);
        // No run is current: the machine refuses the commit, and the door
        // still counts.
        let refused = counted_apply(
            &mut authority,
            &counter,
            mm_dsl::MeerkatMachineInput::Fail {
                run_id: mm_dsl::RunId("no-such-run".to_string()),
            },
        );
        assert!(refused.is_err());
        assert_eq!(counter.load(), 2);
    }

    #[test]
    fn counted_apply_signal_and_restore_bump_once_each() {
        let counter = SessionQuiescenceCounter::new();
        let mut authority = mm_dsl::MeerkatMachineAuthority::new();
        let snapshot = authority.snapshot();
        let applied = counted_apply_signal(
            &mut authority,
            &counter,
            mm_dsl::MeerkatMachineSignal::Initialize,
        );
        assert!(applied.is_ok(), "{applied:?}");
        assert_eq!(counter.load(), 1);
        counted_restore_snapshot(&mut authority, &counter, snapshot.clone());
        assert_eq!(counter.load(), 2);
        assert_eq!(authority.state(), snapshot.state());
    }

    #[test]
    fn doors_under_another_lock_bump_before_and_after() {
        let counter = SessionQuiescenceCounter::new();
        let mut authority = initialized();
        let snapshot = authority.snapshot();
        let applied = counted_apply_under_other_lock(
            &mut authority,
            &counter,
            mm_dsl::MeerkatMachineInput::ClassifyTurnTerminality {},
        );
        assert!(applied.is_ok(), "{applied:?}");
        assert_eq!(counter.load(), 2);
        counted_restore_snapshot_under_other_lock(&mut authority, &counter, snapshot);
        assert_eq!(counter.load(), 4);
    }
}
