//! The process-local handoff of one registration's actor slot.
//!
//! The enclosing MeerkatMachine owns registration, runtime and executor
//! lifecycle. A slot never admits a session or attests that its executor is
//! serving. It owns which builder, if any, can publish the actor, what the
//! builder must return on loss, and who still owes the registration rollback.
//! No claim survives removal or crosses a restart.

use super::meerkat_machine::{MeerkatPhase, RegistrationPhase};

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
                    revival: bool,
                    restore_retained: bool,
                    generation: u64,
                }
                init(Vacant) {
                    current = None,
                    rollback = false,
                    recovery = false,
                    revival = false,
                    restore_retained = false,
                    generation = 0,
                }
                terminal [Removed]

                // The creating phases remember where the builder returns
                // the slot if it fails. No permit stores a return address.
                phase ClaimPhase {
                    Vacant, Prepared, Staged, CreatingPrepared, CreatingStaged,
                    CreatingDirect, Built, Retained, Aborting, Cleaning, Removed,
                }

                input ClaimInput {
                    Insert { id: ClaimId },
                    Bind { requested: Option<ClaimId>, attached: bool, cleanup: bool },
                    Recover { id: ClaimId },
                    Stage { id: ClaimId },
                    CheckMissingLive { id: ClaimId, session: MeerkatPhase, registration: RegistrationPhase, has_run: bool, stop_deferred: bool },
                    OfferRevival { id: ClaimId },
                    Begin { id: ClaimId, revival: bool, session: MeerkatPhase, registration: RegistrationPhase },
                    BeginDirect { id: ClaimId, generation: u64, revival: bool, session: MeerkatPhase, registration: RegistrationPhase },
                    Created { id: ClaimId, session: MeerkatPhase, registration: RegistrationPhase },
                    CheckRevival { id: ClaimId, session: MeerkatPhase, registration: RegistrationPhase },
                    BuildLost { id: ClaimId },
                    Retain { id: ClaimId },
                    EndRecovery { id: ClaimId },
                    CommitComposition { id: ClaimId },
                    Abort { id: ClaimId },
                    Closing,
                    PlanCleanup { id: ClaimId },
                    CleanupFinished { id: ClaimId },
                    Attach { expected: Option<ClaimId> },
                    Discard,
                    Remove,
                }

                effect ClaimEffect {
                    Bound,
                    Direct { generation: u64 },
                    Observe,
                    RevivalOffered { id: ClaimId },
                    Build { id: ClaimId },
                    MissingLiveChecked { ready: bool },
                    RevivalChecked { needs_reset: bool },
                    Cleanup { id: ClaimId, rollback: bool },
                    CleanupPending { id: ClaimId, rollback: bool },
                    Wake,
                }

                // The exact preparation can offer one revival. Its non-clone
                // handoff returns via Begin, or the preparation aborts.
                // MissingLiveChecked and RevivalChecked classify fresh reads
                // under both locks. The session owner alone performs a reset.
                // Build returns through Created / BuildLost under the same id.
                // Abort supersedes that permit. Cleanup closes on the original
                // entry via CleanupFinished or registration removal. Discard /
                // Remove abandon any unfinished step at teardown. Wake is a
                // local broadcast with no semantic feedback.
                // Bind and Recover issue a binding, never permission to build.
                // Begin checks the claim or the generation again at use.
                disposition Bound => local seam SurfaceResultAlignment,
                disposition Direct => local seam SurfaceResultAlignment,
                disposition Observe => local seam SurfaceResultAlignment,
                disposition RevivalOffered => local seam SurfaceResultAlignment,
                disposition MissingLiveChecked => local seam SurfaceResultAlignment,
                disposition RevivalChecked => local seam SurfaceResultAlignment,
                disposition Build => local seam OwnerRealizationPlusFeedback,
                disposition Cleanup => local seam OwnerRealizationPlusFeedback,
                disposition CleanupPending => local seam SurfaceResultAlignment,
                disposition Wake => local seam OwnerRealizationOnly,

                invariant exact_owner {
                    self.current.is_none() == (self.lifecycle_phase == Phase::Vacant
                        || self.lifecycle_phase == Phase::Retained
                        || self.lifecycle_phase == Phase::Removed)
                }
                invariant no_recovery_cleanup {
                    self.lifecycle_phase != Phase::Cleaning || !self.recovery
                }
                invariant recovery_has_owner {
                    !self.recovery || (self.current.is_some() && !self.rollback)
                }
                invariant revival_has_preparation {
                    !self.revival || (self.current.is_some() && !self.recovery
                        && self.lifecycle_phase != Phase::CreatingDirect)
                }
                invariant return_belongs_to_recovery {
                    !self.restore_retained || self.recovery
                }
                invariant rollback_ends_on_publication {
                    !self.rollback || (self.generation == 0 && self.lifecycle_phase != Phase::Retained
                        && self.lifecycle_phase != Phase::Removed)
                }

                // The session supplies these facts under its lock. They are
                // never saved on the slot. Apply the same rule to the grant,
                // to the builder's return, and to the post-build handoff.
                helper permits_build(session: MeerkatPhase, registration: RegistrationPhase, revival: bool) -> bool {
                    (registration == RegistrationPhase::Queuing || registration == RegistrationPhase::Active)
                    && ((revival && (session == MeerkatPhase::Retired || session == MeerkatPhase::Idle))
                        || (!revival && (session == MeerkatPhase::Initializing || session == MeerkatPhase::Idle
                            || session == MeerkatPhase::Attached || session == MeerkatPhase::Running)))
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
                helper returning_preparation(requested: Option<ClaimId>, cleanup: bool, current: Option<ClaimId>, recovery: bool) -> bool {
                    cleanup && requested.is_some() && current == requested && !recovery
                }

                transition Insert {
                    on input Insert { id }
                    guard { self.lifecycle_phase == Phase::Vacant && self.generation == 0 }
                    update {
                        self.current = Some(id);
                        self.rollback = true;
                    }
                    to Prepared
                }
                transition Reserve {
                    on input Bind { requested, attached, cleanup }
                    guard { !attached && !cleanup && requested.is_some() && self.lifecycle_phase == Phase::Vacant }
                    update { self.current = requested; }
                    to Prepared
                    emit Bound
                }
                transition ConfirmReservation {
                    on input Bind { requested, attached, cleanup }
                    guard { !attached && !cleanup && requested.is_some() }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == requested && !self.recovery }
                    to Prepared
                    emit Bound
                }
                transition DirectBinding {
                    on input Bind { requested, attached, cleanup }
                    guard { !attached && !cleanup && requested.is_none() && self.lifecycle_phase == Phase::Vacant }
                    to Vacant
                    emit Direct { generation: self.generation }
                }
                transition EndPreparation {
                    on input Bind { requested, attached, cleanup }
                    guard { self.lifecycle_phase == Phase::Prepared && returning_preparation(requested, cleanup, self.current, self.recovery) }
                    update { self.current = None; self.revival = false; }
                    to Vacant
                    emit Observe
                    emit Wake
                }
                transition ObserveVacant {
                    on input Bind { requested, attached, cleanup }
                    guard { self.lifecycle_phase == Phase::Vacant && (attached || cleanup) }
                    to Vacant
                    emit Observe
                }
                transition ObservePrepared {
                    on input Bind { requested, attached, cleanup }
                    guard { self.lifecycle_phase == Phase::Prepared }
                    guard { attached || cleanup || requested.is_none() }
                    guard { !returning_preparation(requested, cleanup, self.current, self.recovery) }
                    to Prepared
                    emit Observe
                }
                transition ObserveBusy {
                    per_phase [Staged, CreatingPrepared, CreatingStaged, CreatingDirect, Built, Retained, Aborting, Cleaning]
                    on input Bind { requested, attached, cleanup }
                    guard { attached || cleanup || requested.is_none() }
                    to Staged
                    emit Observe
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
                    emit Bound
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
                    emit Bound
                }
                transition Stage {
                    on input Stage { id }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == Some(id) }
                    to Staged
                }
                // A missing executor can be normalized only for the exact
                // ordinary preparation. Neither the preflight nor the second
                // observation changes or stores the session's state.
                transition CheckMissingLive {
                    on input CheckMissingLive { id, session, registration, has_run, stop_deferred }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == Some(id)
                        && !self.recovery && !self.revival }
                    to Prepared
                    emit MissingLiveChecked {
                        ready: permits_build(session, registration, false)
                            && (session == MeerkatPhase::Idle || session == MeerkatPhase::Attached)
                            && !has_run && !stop_deferred
                    }
                }
                transition OfferRevival {
                    per_phase [Prepared, Staged]
                    on input OfferRevival { id }
                    guard { self.current == Some(id) && !self.recovery && !self.revival }
                    update { self.revival = true; }
                    to Prepared
                    emit RevivalOffered { id: id }
                }
                transition BeginPrepared {
                    on input Begin { id, revival, session, registration }
                    guard { self.revival == revival && permits_build(session, registration, revival) }
                    guard { self.lifecycle_phase == Phase::Prepared && self.current == Some(id) }
                    to CreatingPrepared
                    emit Build { id: id }
                }
                transition BeginStaged {
                    on input Begin { id, revival, session, registration }
                    guard { self.revival == revival && permits_build(session, registration, revival) }
                    guard { self.lifecycle_phase == Phase::Staged && self.current == Some(id) }
                    to CreatingStaged
                    emit Build { id: id }
                }
                transition BeginDirect {
                    on input BeginDirect { id, generation, revival, session, registration }
                    guard { !revival && permits_build(session, registration, revival) }
                    guard { self.lifecycle_phase == Phase::Vacant && generation == self.generation }
                    update { self.current = Some(id); }
                    to CreatingDirect
                    emit Build { id: id }
                }
                transition PublishBuild {
                    on input Created { id, session, registration }
                    guard { permits_build(session, registration, self.revival) }
                    guard { (self.lifecycle_phase == Phase::CreatingPrepared
                        || self.lifecycle_phase == Phase::CreatingStaged) && self.current == Some(id) }
                    update { self.restore_retained = self.recovery; }
                    to Built
                }
                transition PublishDirect {
                    on input Created { id, session, registration }
                    guard { permits_build(session, registration, self.revival) }
                    guard { self.lifecycle_phase == Phase::CreatingDirect && self.current == Some(id) }
                    update { self.current = None; self.rollback = false; }
                    to Retained
                    emit Wake
                }
                transition CheckRevival {
                    on input CheckRevival { id, session, registration }
                    guard { self.lifecycle_phase == Phase::Built && self.current == Some(id) }
                    guard { self.revival && permits_build(session, registration, true) }
                    to Built
                    emit RevivalChecked { needs_reset: session == MeerkatPhase::Retired }
                }
                transition ReturnPrepared {
                    on input BuildLost { id }
                    guard { self.lifecycle_phase == Phase::CreatingPrepared && self.current == Some(id) && !self.revival }
                    to Prepared
                }
                transition ReturnStaged {
                    on input BuildLost { id }
                    guard { self.lifecycle_phase == Phase::CreatingStaged && self.current == Some(id) && !self.revival }
                    to Staged
                }
                // Ordinary preparations can retry. A lost revival consumed
                // its one offer, so only compensation remains.
                transition RevivalLost {
                    on input BuildLost { id }
                    guard { (self.lifecycle_phase == Phase::CreatingPrepared
                        || self.lifecycle_phase == Phase::CreatingStaged)
                        && self.current == Some(id) && self.revival }
                    to Aborting
                    emit Wake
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
                        self.revival = false;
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
                        && !self.recovery && !self.revival }
                    update { self.current = None; self.rollback = false; }
                    to Vacant
                    emit Wake
                }
                transition Abort {
                    on input Abort { id }
                    guard { self.current == Some(id) && !self.recovery
                        && self.lifecycle_phase != Phase::Cleaning }
                    to Aborting
                    emit Wake
                }
                transition Closing {
                    on input Closing
                    guard { self.current.is_some() && self.lifecycle_phase != Phase::Cleaning }
                    to Aborting
                }

                // Aborting revokes a builder. Only PlanCleanup asks the
                // existing cleanup gate or unregister saga to realize the
                // obligation. Losing a waiter leaves that same obligation
                // open until receipt or removal, including across a retry.
                transition PlanCleanup {
                    on input PlanCleanup { id }
                    guard { self.lifecycle_phase == Phase::Aborting && self.current == Some(id)
                        && !self.recovery }
                    to Cleaning
                    emit Cleanup { id: id, rollback: self.rollback }
                }
                transition AbortingDuringCleanup {
                    on input Abort { id }
                    guard { self.lifecycle_phase == Phase::Cleaning && self.current == Some(id) }
                    to Cleaning
                }
                transition ClosingDuringCleanup {
                    on input Closing
                    guard { self.lifecycle_phase == Phase::Cleaning }
                    to Cleaning
                }
                transition JoinCleanup {
                    on input PlanCleanup { id }
                    guard { self.lifecycle_phase == Phase::Cleaning && self.current == Some(id) }
                    to Cleaning
                    emit CleanupPending { id: id, rollback: self.rollback }
                }
                transition CleanupFinished {
                    on input CleanupFinished { id }
                    guard { self.lifecycle_phase == Phase::Cleaning && self.current == Some(id)
                        && !self.rollback }
                    update { self.current = None; self.revival = false; }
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
                        self.revival = false;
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
                        self.revival = false;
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
                        self.revival = false;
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
