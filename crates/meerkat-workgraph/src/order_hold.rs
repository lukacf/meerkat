//! Holding a host's answer across the commit it admits.
//!
//! Some order steps are admitted on a fact only the host has (who stands
//! behind a designation, whether an apply names a seat). The service takes
//! that answer before the store's write boundary, so the answer alone does
//! not admit: the store runs the step inside a hold, and the hold runs it
//! only while the answer still stands. An answer that changed between the
//! question and the commit therefore writes nothing.

use crate::order_store::WorkOrderStepOutcome;

/// A host's answer, held across one order step.
///
/// A store calls [`Self::commit_if_current`] inside its write boundary,
/// handing it the whole step as `commit`, on the thread it runs its write
/// on. A store that is handed an owned hold
/// ([`crate::WorkGraphStore::commit_order_step_held`]) may run its write,
/// and with it this call, on another thread than its caller's.
///
/// A hold's panic is not caught for it. It is raised in the store's caller,
/// which is answered nothing, and a step the hold had already run stands as
/// committed all the same.
pub trait WorkOrderCommitHold: Send + Sync {
    /// Invoke `commit` exactly once while the held answer still stands and
    /// return `true`; or return `false` without invoking it.
    ///
    /// A store calls this ONCE for one step. The caller of the store may
    /// read what the hold answered beside the step's outcome, and a second
    /// call would answer for another moment than the one the step ran, or
    /// did not run, in.
    fn commit_if_current(&self, commit: &mut dyn FnMut()) -> bool;
}

/// What a store answered to a step committed inside a hold.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum WorkOrderHeldStepOutcome {
    /// The hold ran the step; this is the step's own outcome.
    Step(WorkOrderStepOutcome),
    /// The held answer no longer stands. The step did not run and nothing
    /// was written.
    NotCurrent,
    /// The store cannot run a hold inside its write boundary. Nothing was
    /// written.
    Unsupported,
}
