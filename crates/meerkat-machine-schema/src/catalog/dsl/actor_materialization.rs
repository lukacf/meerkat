//! The process-local handoff of one registration's actor slot.
//!
//! The enclosing MeerkatMachine owns registration, runtime and executor
//! lifecycle. A slot never admits a session or attests that its executor is
//! serving. It owns which builder, if any, can publish the actor, what the
//! builder must return on loss, and who still owes the registration rollback.
//! No claim survives removal or crosses a restart.

/// One declaration for the catalog and the private runtime expansion.
#[macro_export]
macro_rules! actor_materialization_dsl {
    ($rust_crate:literal, $rust_module:literal) => {
        meerkat_machine_dsl::machine! {
            machine ActorMaterialization {
                version: 1,
                rust: $rust_crate / $rust_module,

                state {
                    lifecycle_phase: ClaimPhase,
                    current: Option<ClaimId>,
                    rollback: bool,
                    recovery: bool,
                    restore_retained: bool,
                    generation: u64,
                }
                init(Vacant) {
                    current = None,
                    rollback = false,
                    recovery = false,
                    restore_retained = false,
                    generation = 0,
                }
                terminal [Removed]

                // The creating phases remember where the builder returns
                // the slot if it fails. No permit stores a return address.
                phase ClaimPhase {
                    Vacant, Prepared, Staged, CreatingPrepared, CreatingStaged,
                    CreatingDirect, Built, Retained, Aborting, Removed,
                }

                input ClaimInput {
                    Reserve { id: ClaimId, inserted: bool },
                    Recover { id: ClaimId },
                    Stage { id: ClaimId },
                    Begin { id: ClaimId },
                    BeginDirect { id: ClaimId, generation: u64 },
                    Created { id: ClaimId },
                    BuildLost { id: ClaimId },
                    Retain { id: ClaimId },
                    EndRecovery { id: ClaimId },
                    CommitComposition { id: ClaimId },
                    Abort { id: ClaimId },
                    Closing,
                    PlanCleanup { id: ClaimId },
                    CleanupFinished { id: ClaimId },
                    EndPreparation { id: ClaimId },
                    Attach { expected: Option<ClaimId> },
                    Discard,
                    Remove,
                }

                effect ClaimEffect {
                    Build { id: ClaimId },
                    Cleanup { rollback: bool },
                    Wake,
                }

                // Build returns through Created / BuildLost under the same id.
                // Abort supersedes that permit. Cleanup closes on the original
                // entry via CleanupFinished or registration removal. Discard /
                // Remove abandon any unfinished step at teardown. Wake is a
                // local broadcast with no semantic feedback.
                disposition Build => local seam SurfaceResultAlignment,
                disposition Cleanup => local seam SurfaceResultAlignment,
                disposition Wake => local seam NoOwnerRealization,

                invariant exact_owner {
                    self.current.is_none() == (self.lifecycle_phase == Phase::Vacant
                        || self.lifecycle_phase == Phase::Retained
                        || self.lifecycle_phase == Phase::Removed)
                }
                invariant recovery_has_owner {
                    !self.recovery || (self.current.is_some() && !self.rollback)
                }
                invariant return_belongs_to_recovery {
                    !self.restore_retained || self.recovery
                }
                invariant rollback_ends_on_publication {
                    !self.rollback || (self.generation == 0 && self.lifecycle_phase != Phase::Retained
                        && self.lifecycle_phase != Phase::Removed)
                }

                // Read-only projections, scoped to the locked slot.
                helper unserved() -> bool {
                    self.lifecycle_phase == Phase::Prepared || self.lifecycle_phase == Phase::Staged
                }
                helper unclaimed() -> bool {
                    self.lifecycle_phase == Phase::Vacant || self.lifecycle_phase == Phase::Retained
                }
                helper releasable() -> bool {
                    self.lifecycle_phase == Phase::Vacant && !self.rollback
                }

                // A new unique registration owns rollback from birth. A
                // builder taking a pre-existing slot inherits only what the
                // entry still owes. Replay of the same preparation is inert.
                transition Reserve {
                    on input Reserve { id, inserted }
                    guard { self.lifecycle_phase == Phase::Vacant }
                    guard { !inserted || self.generation == 0 }
                    update {
                        self.current = Some(id);
                        self.rollback = self.rollback || inserted;
                    }
                    to Prepared
                }
                transition ConfirmReservation {
                    on input Reserve { id, inserted }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == Some(id)
                        && !inserted && !self.recovery }
                    to Prepared
                }
                transition RecoverVacant {
                    on input Recover { id }
                    guard { self.lifecycle_phase == Phase::Vacant && !self.rollback }
                    update {
                        self.current = Some(id);
                        self.recovery = true;
                        self.restore_retained = false;
                    }
                    to Prepared
                }
                transition RecoverRetained {
                    on input Recover { id }
                    guard { self.lifecycle_phase == Phase::Retained && !self.rollback }
                    update {
                        self.current = Some(id);
                        self.recovery = true;
                        self.restore_retained = true;
                    }
                    to Prepared
                }
                transition Stage {
                    on input Stage { id }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == Some(id) }
                    to Staged
                }
                transition BeginPrepared {
                    on input Begin { id }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == Some(id) }
                    to CreatingPrepared
                    emit Build { id: id }
                }
                transition BeginStaged {
                    on input Begin { id }
                    guard { self.lifecycle_phase == Phase::Staged && self.current == Some(id) }
                    to CreatingStaged
                    emit Build { id: id }
                }
                transition BeginDirect {
                    on input BeginDirect { id, generation }
                    guard { self.lifecycle_phase == Phase::Vacant && generation == self.generation }
                    update { self.current = Some(id); }
                    to CreatingDirect
                    emit Build { id: id }
                }
                transition PublishBuild {
                    on input Created { id }
                    guard { (self.lifecycle_phase == Phase::CreatingPrepared
                        || self.lifecycle_phase == Phase::CreatingStaged) && self.current == Some(id) }
                    update { self.restore_retained = self.recovery; }
                    to Built
                }
                transition PublishDirect {
                    on input Created { id }
                    guard { self.lifecycle_phase == Phase::CreatingDirect && self.current == Some(id) }
                    update { self.current = None; self.rollback = false; }
                    to Retained
                    emit Wake
                }
                transition ReturnPrepared {
                    on input BuildLost { id }
                    guard { self.lifecycle_phase == Phase::CreatingPrepared && self.current == Some(id) }
                    to Prepared
                }
                transition ReturnStaged {
                    on input BuildLost { id }
                    guard { self.lifecycle_phase == Phase::CreatingStaged && self.current == Some(id) }
                    to Staged
                }
                transition ReleaseDirect {
                    on input BuildLost { id }
                    guard { self.lifecycle_phase == Phase::CreatingDirect && self.current == Some(id) }
                    update { self.current = None; }
                    to Vacant
                    emit Wake
                }
                transition Retain {
                    on input Retain { id }
                    guard { self.lifecycle_phase == Phase::Built && self.current == Some(id) }
                    update {
                        self.current = None;
                        self.rollback = false;
                        self.recovery = false;
                        self.restore_retained = false;
                    }
                    to Retained
                    emit Wake
                }
                // A recovered actor that already exists outlives its lease.
                // Before publication return the exact slot we borrowed.
                transition EndRecoveryRetained {
                    on input EndRecovery { id }
                    guard { self.recovery && self.current == Some(id)
                        && self.restore_retained }
                    update {
                        self.current = None;
                        self.recovery = false;
                        self.restore_retained = false;
                    }
                    to Retained
                    emit Wake
                }
                transition EndRecoveryVacant {
                    on input EndRecovery { id }
                    guard { self.recovery && self.current == Some(id)
                        && !self.restore_retained }
                    update { self.current = None; self.recovery = false; }
                    to Vacant
                    emit Wake
                }
                transition CommitComposition {
                    on input CommitComposition { id }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == Some(id)
                        && !self.recovery }
                    update { self.current = None; self.rollback = false; }
                    to Vacant
                    emit Wake
                }
                transition Abort {
                    on input Abort { id }
                    guard { self.current == Some(id) && !self.recovery }
                    to Aborting
                    emit Wake
                }
                transition Closing {
                    on input Closing
                    guard { self.current.is_some() }
                    to Aborting
                }
                transition PlanCleanup {
                    on input PlanCleanup { id }
                    guard { self.lifecycle_phase == Phase::Aborting && self.current == Some(id)
                        && !self.recovery }
                    to Aborting
                    emit Cleanup { rollback: self.rollback }
                }
                transition CleanupFinished {
                    on input CleanupFinished { id }
                    guard { self.lifecycle_phase == Phase::Aborting && self.current == Some(id)
                        && !self.rollback && !self.recovery }
                    update { self.current = None; }
                    to Vacant
                    emit Wake
                }
                transition EndPreparation {
                    on input EndPreparation { id }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == Some(id) && !self.recovery }
                    update { self.current = None; }
                    to Vacant
                    emit Wake
                }
                transition Attach {
                    on input Attach { expected }
                    guard { self.lifecycle_phase == Phase::Vacant
                        || self.lifecycle_phase == Phase::Retained
                        || self.lifecycle_phase == Phase::Built }
                    guard { self.current == expected && self.generation < u64::MAX }
                    update {
                        self.current = None;
                        self.rollback = false;
                        self.recovery = false;
                        self.restore_retained = false;
                        self.generation = self.generation + 1;
                    }
                    to Vacant
                    emit Wake
                }
                transition Discard {
                    on input Discard
                    guard { self.lifecycle_phase != Phase::Removed }
                    update {
                        self.current = None;
                        self.rollback = false;
                        self.recovery = false;
                        self.restore_retained = false;
                    }
                    to Vacant
                    emit Wake
                }
                transition Remove {
                    on input Remove
                    guard { self.lifecycle_phase != Phase::Removed }
                    update {
                        self.current = None;
                        self.rollback = false;
                        self.recovery = false;
                        self.restore_retained = false;
                    }
                    to Removed
                    emit Wake
                }
            }
        }
    };
}

/// An actor handoff within one runtime registration.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ClaimId(pub uuid::Uuid);

crate::actor_materialization_dsl!("self", "catalog::dsl::actor_materialization");
