//! Actor-slot handoff. The generated owner lives behind the entry's
//! existing mutex. All evidence, including feedback from Drop, names the
//! original claim. Paths that also need the session lock take it first.
//! No machine lock crosses an await and no session is looked up here.

#![allow(
    clippy::assign_op_pattern,
    reason = "The DSL emits complete assignments for generated counters"
)]

use crate::ActorClaimId as ClaimId;
use crate::meerkat_machine::dsl::{MeerkatPhase, RegistrationPhase};
use crate::tokio::sync::Notify;
use std::sync::Arc;

meerkat_machine_schema::actor_materialization_dsl!("meerkat-runtime", "actor_materialization");

/// Taken while holding the registration's machine lock. No copy of
/// either fact survives the synchronous handoff.
#[derive(Clone, Copy)]
pub(crate) struct RegistrationRead {
    pub(crate) session: MeerkatPhase,
    pub(crate) registration: RegistrationPhase,
}

#[derive(Clone, Copy)]
pub(crate) enum BuildRoute {
    Ordinary,
    Revival,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RevivalStep {
    ResetSession,
    AlreadyIdle,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MissingLiveStep {
    Normalize,
    NotReady,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CleanupPlan {
    RollbackRegistration,
    ReleaseHandles,
}

/// What the binding carries to Begin. A direct binding can be cloned.
/// Acquiring the slot still requires a successful generated transition.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ActorBinding(Binding);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Binding {
    Exact(ClaimId),
    Direct(u64),
    Observer,
}

impl ActorBinding {
    pub(crate) fn claim_id(self) -> Option<ClaimId> {
        match self.0 {
            Binding::Exact(id) => Some(id),
            Binding::Direct(_) | Binding::Observer => None,
        }
    }
}

pub(crate) struct RuntimeActorMaterializationClaimState {
    owner: ActorMaterializationAuthority,
    changed: Arc<Notify>,
}

impl RuntimeActorMaterializationClaimState {
    pub(crate) fn new() -> Self {
        Self {
            owner: ActorMaterializationAuthority::new(),
            changed: Arc::new(Notify::new()),
        }
    }

    pub(crate) fn for_insertion(id: Option<ClaimId>) -> Option<Self> {
        let mut slot = Self::new();
        if let Some(id) = id {
            slot.owner.apply(ClaimInput::Insert { id }).ok()?;
        }
        Some(slot)
    }

    // Synchronous transitions. Wake is fire-and-forget. The wait loops
    // register and then re-read the slot before sleeping. Only Begin and
    // PlanCleanup can issue semantic work, consumed by their methods below.
    fn apply(&mut self, input: ClaimInput) -> bool {
        let Ok(step) = self.owner.apply(input) else {
            return false;
        };
        match step.effects() {
            [] => {}
            [ClaimEffect::Wake] => self.changed.notify_waiters(),
            _ => return false,
        }
        true
    }

    pub(crate) fn bind(
        &mut self,
        requested: Option<ClaimId>,
        attached: bool,
        cleanup: bool,
    ) -> Option<ActorBinding> {
        self.binding(ClaimInput::Bind {
            requested,
            attached,
            cleanup,
        })
    }

    pub(crate) fn recover(&mut self, id: ClaimId) -> Option<ActorBinding> {
        self.binding(ClaimInput::Recover { id })
    }

    fn binding(&mut self, command: ClaimInput) -> Option<ActorBinding> {
        let step = self.owner.apply(command).ok()?;
        Some(ActorBinding(match step.effects() {
            [ClaimEffect::Bound] => Binding::Exact(self.owner.state().current?),
            [ClaimEffect::Direct { generation }] => Binding::Direct(*generation),
            [ClaimEffect::Observe] => Binding::Observer,
            [ClaimEffect::Observe, ClaimEffect::Wake] => {
                self.changed.notify_waiters();
                Binding::Observer
            }
            _ => return None,
        }))
    }

    pub(crate) fn stage(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::Stage { id })
    }

    pub(crate) fn offer_revival(&mut self, id: ClaimId) -> bool {
        let Ok(step) = self.owner.apply(ClaimInput::OfferRevival { id }) else {
            return false;
        };
        matches!(step.effects(), [ClaimEffect::RevivalOffered { id: offered }] if *offered == id)
    }

    pub(crate) fn begin(
        &mut self,
        binding: ActorBinding,
        route: BuildRoute,
        read: RegistrationRead,
    ) -> Option<ClaimId> {
        let RegistrationRead {
            session,
            registration,
        } = read;
        let revival = matches!(route, BuildRoute::Revival);
        let input = match binding.0 {
            Binding::Observer => return None,
            Binding::Exact(id) => ClaimInput::Begin {
                id,
                revival,
                session,
                registration,
            },
            Binding::Direct(generation) => ClaimInput::BeginDirect {
                id: ClaimId(uuid::Uuid::new_v4()),
                generation,
                revival,
                session,
                registration,
            },
        };
        let step = self.owner.apply(input).ok()?;
        let [ClaimEffect::Build { id }] = step.effects() else {
            return None;
        };
        Some(*id)
    }

    pub(crate) fn created(&mut self, id: ClaimId, read: RegistrationRead) -> bool {
        self.apply(ClaimInput::Created {
            id,
            session: read.session,
            registration: read.registration,
        })
    }

    pub(crate) fn check_missing_live(
        &mut self,
        id: ClaimId,
        read: RegistrationRead,
        has_run: bool,
        stop_deferred: bool,
    ) -> Option<MissingLiveStep> {
        let step = self
            .owner
            .apply(ClaimInput::CheckMissingLive {
                id,
                session: read.session,
                registration: read.registration,
                has_run,
                stop_deferred,
            })
            .ok()?;
        match step.effects() {
            [ClaimEffect::MissingLiveChecked { ready: true }] => Some(MissingLiveStep::Normalize),
            [ClaimEffect::MissingLiveChecked { ready: false }] => Some(MissingLiveStep::NotReady),
            _ => None,
        }
    }

    pub(crate) fn check_revival(
        &mut self,
        id: ClaimId,
        read: RegistrationRead,
    ) -> Option<RevivalStep> {
        let step = self
            .owner
            .apply(ClaimInput::CheckRevival {
                id,
                session: read.session,
                registration: read.registration,
            })
            .ok()?;
        match step.effects() {
            [ClaimEffect::RevivalChecked { needs_reset: true }] => Some(RevivalStep::ResetSession),
            [ClaimEffect::RevivalChecked { needs_reset: false }] => Some(RevivalStep::AlreadyIdle),
            _ => None,
        }
    }

    pub(crate) fn build_lost(&mut self, id: ClaimId) {
        self.apply(ClaimInput::BuildLost { id });
    }

    pub(crate) fn retain(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::Retain { id })
    }

    pub(crate) fn end_recovery(&mut self, id: ClaimId) {
        self.apply(ClaimInput::EndRecovery { id });
    }

    pub(crate) fn commit_composition(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::CommitComposition { id })
    }

    pub(crate) fn abort(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::Abort { id })
    }

    pub(crate) fn closing(&mut self) {
        self.apply(ClaimInput::Closing);
    }

    /// The registration rollback closes by removal. Otherwise the caller
    /// releases the claim after the provisional handles have been cleaned up.
    /// The physical cleanup gate and unregister saga both join an outstanding
    /// request. The slot issues Cleanup once, then reports its existing plan.
    pub(crate) fn plan_cleanup(&mut self, id: ClaimId) -> Option<CleanupPlan> {
        let step = self.owner.apply(ClaimInput::PlanCleanup { id }).ok()?;
        match step.effects() {
            [
                ClaimEffect::Cleanup {
                    id: owner,
                    rollback,
                }
                | ClaimEffect::CleanupPending {
                    id: owner,
                    rollback,
                },
            ] if *owner == id => Some(if *rollback {
                CleanupPlan::RollbackRegistration
            } else {
                CleanupPlan::ReleaseHandles
            }),
            _ => None,
        }
    }

    /// The live caller released the mutation gate to acquire the lifecycle
    /// lease. Check the existing instruction without authorizing new work.
    #[cfg(any(test, feature = "live"))]
    pub(crate) fn rollback_pending(&self, id: ClaimId) -> bool {
        self.owner.fork().apply(ClaimInput::PlanCleanup { id }).is_ok_and(|step| {
            matches!(step.effects(), [ClaimEffect::CleanupPending { id: owner, rollback: true }] if *owner == id)
        })
    }

    pub(crate) fn cleanup_finished(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::CleanupFinished { id })
    }

    pub(crate) fn attach(&mut self, expected: Option<ClaimId>) -> bool {
        self.apply(ClaimInput::Attach { expected })
    }

    pub(crate) fn discard(&mut self) {
        self.apply(ClaimInput::Discard);
    }

    pub(crate) fn remove(&mut self) {
        self.apply(ClaimInput::Remove);
    }

    // Lock-scoped projections. No snapshot returned here can authorize a
    // later mutation. Attachment checks the same predicate again at commit.
    pub(crate) fn can_attach(&self, expected: Option<ClaimId>) -> bool {
        // A slot is a fixed-size record. Preview only this transition,
        // never clone the session or keep the prospective state.
        self.owner
            .fork()
            .apply(ClaimInput::Attach { expected })
            .is_ok()
    }

    pub(crate) fn changed(&self) -> &Arc<Notify> {
        &self.changed
    }

    pub(crate) fn owns(&self, id: ClaimId) -> bool {
        self.owner.state().current == Some(id)
    }

    pub(crate) fn is_unserved(&self, id: ClaimId) -> bool {
        self.owns(id) && self.owner.unserved()
    }

    #[cfg(test)]
    pub(crate) fn is_prepared(&self, id: ClaimId) -> bool {
        self.owns(id) && self.owner.state().lifecycle_phase == ClaimPhase::Prepared
    }

    pub(crate) fn is_built(&self, id: ClaimId) -> bool {
        self.owns(id) && self.owner.state().lifecycle_phase == ClaimPhase::Built
    }

    pub(crate) fn is_unclaimed(&self) -> bool {
        self.owner.unclaimed()
    }

    pub(crate) fn is_vacant(&self) -> bool {
        self.owner.state().lifecycle_phase == ClaimPhase::Vacant
    }

    pub(crate) fn is_releasable(&self) -> bool {
        self.owner.releasable()
    }

    pub(crate) fn is_retained(&self) -> bool {
        self.owner.state().lifecycle_phase == ClaimPhase::Retained
    }

    #[cfg(test)]
    pub(crate) fn is_aborting(&self) -> bool {
        self.owner.state().lifecycle_phase == ClaimPhase::Aborting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashSet, VecDeque};

    type Slot = RuntimeActorMaterializationClaimState;

    #[test]
    fn production_transition_relation_is_the_catalog_relation() {
        let catalog =
            meerkat_machine_schema::catalog::dsl::actor_materialization_production_schema();
        let runtime = meerkat_machine_schema::catalog::dsl::actor_materialization_schema_metadata()
            .attach_to(ActorMaterializationState::schema());
        runtime.validate().expect("validate the runtime handoff");
        assert_eq!(catalog, runtime);
        // Build and cleanup need a return through the slot. Wake only notifies waiters.
        for effect in &runtime.effect_dispositions {
            let name = effect.effect_variant.as_str();
            assert_eq!(
                effect.seam_classification
                    == meerkat_machine_schema::SeamClassification::OwnerRealizationPlusFeedback,
                matches!(name, "Build" | "Cleanup"),
                "{name}",
            );
        }
    }

    const IDLE: RegistrationRead = RegistrationRead {
        session: MeerkatPhase::Idle,
        registration: RegistrationPhase::Active,
    };

    fn alphabet() -> Vec<ClaimInput> {
        use ClaimInput::*;
        let mut events = vec![Closing, Discard, Remove, Attach { expected: None }];
        for id in [
            ClaimId(uuid::Uuid::from_u128(1)),
            ClaimId(uuid::Uuid::from_u128(2)),
        ] {
            events.extend([
                Insert { id },
                Recover { id },
                Stage { id },
                OfferRevival { id },
                BuildLost { id },
                Retain { id },
                EndRecovery { id },
                CommitComposition { id },
                Abort { id },
                PlanCleanup { id },
                CleanupFinished { id },
                Attach { expected: Some(id) },
            ]);
            for requested in [None, Some(id)] {
                for attached in [false, true] {
                    for cleanup in [false, true] {
                        events.push(Bind {
                            requested,
                            attached,
                            cleanup,
                        });
                    }
                }
            }
            for session in [
                MeerkatPhase::Initializing,
                MeerkatPhase::Idle,
                MeerkatPhase::Attached,
                MeerkatPhase::Running,
                MeerkatPhase::Retired,
                MeerkatPhase::Stopped,
                MeerkatPhase::Destroyed,
            ] {
                for registration in [
                    RegistrationPhase::Queuing,
                    RegistrationPhase::Active,
                    RegistrationPhase::Draining,
                ] {
                    events.extend([
                        Begin {
                            id,
                            session,
                            registration,
                            revival: false,
                        },
                        Begin {
                            id,
                            session,
                            registration,
                            revival: true,
                        },
                        Created {
                            id,
                            session,
                            registration,
                        },
                        CheckRevival {
                            id,
                            session,
                            registration,
                        },
                    ]);
                    for has_run in [false, true] {
                        for stop_deferred in [false, true] {
                            events.push(CheckMissingLive {
                                id,
                                session,
                                registration,
                                has_run,
                                stop_deferred,
                            });
                        }
                    }
                    for generation in 0..=2 {
                        for revival in [false, true] {
                            events.push(BeginDirect {
                                id,
                                generation,
                                revival,
                                session,
                                registration,
                            });
                        }
                    }
                }
            }
        }
        events
    }

    // Explore the actual expanded production machine to a fixed point with
    // two different claimants and two successive executor replacements.
    // Every edge starts at a state reached from init. No test seeds phases.
    #[test]
    fn every_reachable_slot_rejects_stale_feedback_and_preserves_its_obligations() {
        let mut seen = Vec::new();
        let mut phases = HashSet::new();
        let mut accepted = BTreeSet::new();
        let events = alphabet();
        let mut queue = VecDeque::from([ActorMaterializationAuthority::new()]);
        while let Some(owner) = queue.pop_front() {
            let before = owner.state();
            if before.generation > 2 || seen.contains(before) {
                continue;
            }
            seen.push(before.clone());
            phases.insert(before.phase());
            let slot = Slot {
                owner: owner.fork(),
                changed: Arc::new(Notify::new()),
            };
            for event in &events {
                let mut next = owner.fork();
                let result = next.apply(event.clone());
                let after = next.state();
                if let ClaimInput::Attach { expected } = event {
                    assert_eq!(slot.can_attach(*expected), result.is_ok());
                }
                let step = match result {
                    Ok(step) => step,
                    Err(
                        ActorMaterializationTransitionError::GuardRejected { .. }
                        | ActorMaterializationTransitionError::NoMatchingTransition { .. },
                    ) => {
                        assert_eq!(before, after, "{event:?} changed a refused claim");
                        continue;
                    }
                    Err(error) => panic!("invalid slot on {event:?}: {error}"),
                };
                accepted.insert(event.variant());
                assert_ne!(before.phase(), ClaimPhase::Removed);
                if let Some(current) = before.current {
                    match event {
                        ClaimInput::Closing | ClaimInput::Remove | ClaimInput::Discard => {}
                        ClaimInput::Attach { expected } => assert_eq!(*expected, Some(current)),
                        ClaimInput::Bind { requested, .. } => {
                            if before != after || matches!(step.effects(), [ClaimEffect::Bound]) {
                                assert_eq!(*requested, Some(current));
                            }
                        }
                        ClaimInput::Insert { id }
                        | ClaimInput::Recover { id }
                        | ClaimInput::BeginDirect { id, .. }
                        | ClaimInput::Stage { id }
                        | ClaimInput::CheckMissingLive { id, .. }
                        | ClaimInput::OfferRevival { id }
                        | ClaimInput::CheckRevival { id, .. }
                        | ClaimInput::Begin { id, .. }
                        | ClaimInput::Created { id, .. }
                        | ClaimInput::BuildLost { id }
                        | ClaimInput::Retain { id }
                        | ClaimInput::EndRecovery { id }
                        | ClaimInput::CommitComposition { id }
                        | ClaimInput::Abort { id }
                        | ClaimInput::PlanCleanup { id }
                        | ClaimInput::CleanupFinished { id } => {
                            assert_eq!(*id, current, "a second claimant changed {before:?}");
                        }
                    }
                }
                match event {
                    ClaimInput::BeginDirect {
                        generation,
                        revival,
                        ..
                    } => {
                        assert_eq!(*generation, before.generation);
                        assert!(!revival);
                    }
                    ClaimInput::Begin { revival, .. } => assert_eq!(*revival, before.revival),
                    ClaimInput::CheckRevival { .. } => assert!(before.revival),
                    _ => {}
                }
                if let ClaimInput::Begin {
                    session,
                    registration,
                    ..
                }
                | ClaimInput::BeginDirect {
                    session,
                    registration,
                    ..
                }
                | ClaimInput::Created {
                    session,
                    registration,
                    ..
                }
                | ClaimInput::CheckRevival {
                    session,
                    registration,
                    ..
                } = event
                {
                    assert_ne!(*registration, RegistrationPhase::Draining);
                    assert!(!matches!(
                        session,
                        MeerkatPhase::Stopped | MeerkatPhase::Destroyed
                    ));
                    if before.revival {
                        assert!(matches!(
                            session,
                            MeerkatPhase::Retired | MeerkatPhase::Idle
                        ));
                    } else {
                        assert_ne!(*session, MeerkatPhase::Retired);
                    }
                }
                if matches!(before.phase(), ClaimPhase::Aborting | ClaimPhase::Cleaning) {
                    assert!(!matches!(
                        event,
                        ClaimInput::Created { .. }
                            | ClaimInput::BuildLost { .. }
                            | ClaimInput::Attach { .. }
                            | ClaimInput::Retain { .. }
                    ));
                }
                if before.phase() == ClaimPhase::Cleaning
                    && matches!(
                        event,
                        ClaimInput::Abort { .. }
                            | ClaimInput::Closing
                            | ClaimInput::PlanCleanup { .. }
                    )
                {
                    assert_eq!(before, after, "{event:?} reopened an outstanding cleanup");
                }
                if before.current.is_some() && after.current.is_none() {
                    assert_eq!(step.effects().last(), Some(&ClaimEffect::Wake));
                }
                match event {
                    ClaimInput::Bind {
                        requested,
                        attached,
                        cleanup,
                    } => match step.effects() {
                        [ClaimEffect::Bound] => {
                            assert!(!attached && !cleanup);
                            assert!(requested.is_some());
                            assert_eq!(after.current, *requested);
                        }
                        [ClaimEffect::Direct { generation }] => {
                            assert!(!attached && !cleanup && requested.is_none());
                            assert_eq!(before.phase(), ClaimPhase::Vacant);
                            assert_eq!(*generation, before.generation);
                            assert_eq!(before, after);
                        }
                        [ClaimEffect::Observe] => {
                            assert!(*attached || *cleanup || requested.is_none());
                            assert_eq!(before, after);
                        }
                        [ClaimEffect::Observe, ClaimEffect::Wake] => {
                            assert!(*cleanup && before.current.is_some());
                            assert_eq!(after.phase(), ClaimPhase::Vacant);
                        }
                        other => panic!("unexpected binding effects {other:?}"),
                    },
                    ClaimInput::Recover { id } => {
                        assert_eq!(step.effects(), &[ClaimEffect::Bound]);
                        assert_eq!(after.current, Some(*id));
                    }
                    ClaimInput::OfferRevival { id } => {
                        assert_eq!(step.effects(), &[ClaimEffect::RevivalOffered { id: *id }]);
                        assert!(!before.revival && after.revival);
                    }
                    ClaimInput::CheckMissingLive {
                        session,
                        registration,
                        has_run,
                        stop_deferred,
                        ..
                    } => {
                        assert_eq!(before, after);
                        assert_eq!(before.phase(), ClaimPhase::Prepared);
                        assert!(!before.revival && !before.recovery);
                        assert_eq!(
                            step.effects(),
                            &[ClaimEffect::MissingLiveChecked {
                                ready: matches!(
                                    session,
                                    MeerkatPhase::Idle | MeerkatPhase::Attached
                                ) && !matches!(registration, RegistrationPhase::Draining)
                                    && !has_run
                                    && !stop_deferred
                            }]
                        );
                    }
                    ClaimInput::CheckRevival { session, .. } => {
                        assert_eq!(before, after);
                        assert_eq!(
                            step.effects(),
                            &[ClaimEffect::RevivalChecked {
                                needs_reset: *session == MeerkatPhase::Retired
                            }]
                        );
                    }
                    ClaimInput::Begin { id, .. } | ClaimInput::BeginDirect { id, .. } => {
                        assert_eq!(step.effects(), &[ClaimEffect::Build { id: *id }]);
                        let mut lost = next.fork();
                        lost.apply(ClaimInput::BuildLost { id: *id })
                            .expect("return a lost build");
                        if before.revival {
                            assert_eq!(lost.state().phase(), ClaimPhase::Aborting);
                            assert!(lost.apply(event.clone()).is_err());
                        } else {
                            assert_eq!(lost.state(), before);
                        }
                    }
                    ClaimInput::PlanCleanup { id } => {
                        assert!(!before.recovery);
                        assert_eq!(after.phase(), ClaimPhase::Cleaning);
                        let expected = match before.phase() {
                            ClaimPhase::Aborting => ClaimEffect::Cleanup {
                                id: *id,
                                rollback: before.rollback,
                            },
                            ClaimPhase::Cleaning => ClaimEffect::CleanupPending {
                                id: *id,
                                rollback: before.rollback,
                            },
                            phase => panic!("cleanup issued from {phase:?}"),
                        };
                        assert_eq!(step.effects(), &[expected]);
                    }
                    ClaimInput::CleanupFinished { .. } => {
                        assert_eq!(before.phase(), ClaimPhase::Cleaning);
                        assert!(!before.rollback);
                        assert_eq!(after.phase(), ClaimPhase::Vacant);
                    }
                    ClaimInput::Attach { .. } => {
                        assert_eq!(after.generation, before.generation + 1);
                        assert!(!after.rollback);
                    }
                    _ => assert!(matches!(step.effects(), [] | [ClaimEffect::Wake])),
                }
                queue.push_back(next);
            }
        }
        assert_eq!(
            accepted,
            ClaimInput::variant_manifest().iter().copied().collect()
        );
        assert_eq!(
            phases.len(),
            ActorMaterializationState::schema()
                .state
                .phase
                .variants
                .len()
        );
    }

    #[test]
    fn missing_live_observations_do_not_survive_withdrawal_or_issue_a_build() {
        let id = ClaimId(uuid::Uuid::from_u128(1));
        let other = ClaimId(uuid::Uuid::from_u128(2));
        let mut slot = Slot::new();
        let _binding = slot.bind(Some(id), false, false).unwrap();
        assert_eq!(slot.check_missing_live(other, IDLE, false, false), None);
        assert_eq!(
            slot.check_missing_live(id, IDLE, false, false),
            Some(MissingLiveStep::Normalize)
        );
        assert_eq!(
            slot.check_missing_live(id, IDLE, true, false),
            Some(MissingLiveStep::NotReady)
        );
        assert_eq!(
            slot.check_missing_live(id, IDLE, false, true),
            Some(MissingLiveStep::NotReady)
        );
        assert!(slot.is_prepared(id));
        assert!(slot.abort(id));
        assert_eq!(slot.check_missing_live(id, IDLE, false, false), None);
    }

    #[test]
    fn only_a_binding_effect_offers_a_builder() {
        let id = ClaimId(uuid::Uuid::from_u128(1));
        for requested in [None, Some(id)] {
            for (attached, cleanup) in [(true, false), (false, true), (true, true)] {
                let mut slot = Slot::for_insertion(requested).unwrap();
                let observation = slot.bind(requested, attached, cleanup).unwrap();
                assert_eq!(observation.claim_id(), None);
                assert_eq!(slot.begin(observation, BuildRoute::Ordinary, IDLE), None);
                if cleanup || requested.is_none() {
                    assert!(slot.is_vacant());
                } else {
                    assert!(slot.is_prepared(id));
                }
            }
        }
        let mut slot = Slot::new();
        let direct = slot.bind(None, false, false).unwrap();
        let builder = slot.bind(Some(id), false, false).unwrap();
        assert_eq!(slot.begin(direct, BuildRoute::Ordinary, IDLE), None);
        let observer = slot.bind(None, false, false).unwrap();
        assert_eq!(slot.begin(observer, BuildRoute::Ordinary, IDLE), None);
        assert_eq!(slot.begin(builder, BuildRoute::Ordinary, IDLE), Some(id));
    }

    #[test]
    fn failed_build_returns_the_staged_slot_and_rollback_survives_until_removal() {
        let id = ClaimId(uuid::Uuid::from_u128(1));
        let mut slot = Slot::for_insertion(Some(id)).expect("inserted");
        let binding = slot.bind(Some(id), false, false).unwrap();
        assert!(slot.stage(id));
        assert_eq!(slot.begin(binding, BuildRoute::Ordinary, IDLE), Some(id));
        slot.build_lost(id);
        assert!(!slot.stage(id));
        assert_eq!(slot.begin(binding, BuildRoute::Ordinary, IDLE), Some(id));
        assert!(slot.abort(id));
        assert_eq!(
            slot.plan_cleanup(id),
            Some(CleanupPlan::RollbackRegistration)
        );
        assert!(!slot.created(id, IDLE));
        slot.build_lost(id);
        assert!(!slot.cleanup_finished(id));
        assert_eq!(
            slot.plan_cleanup(id),
            Some(CleanupPlan::RollbackRegistration)
        );
        assert!(slot.rollback_pending(id));
        slot.remove();
        assert!(!slot.rollback_pending(id));
        assert!(slot.bind(Some(id), false, false).is_none());
        assert!(!slot.attach(None));
    }

    #[test]
    fn cancellation_cannot_attest_cleanup_and_retry_joins_the_same_obligation() {
        let id = ClaimId(uuid::Uuid::from_u128(1));
        let other = ClaimId(uuid::Uuid::from_u128(2));
        for inserted in [true, false] {
            let mut slot = Slot::for_insertion(inserted.then_some(id)).unwrap();
            slot.bind(Some(id), false, false).unwrap();
            assert!(slot.abort(id));
            assert!(!slot.cleanup_finished(id));
            assert!(!slot.rollback_pending(id));
            assert_eq!(slot.plan_cleanup(other), None);
            let plan = slot.plan_cleanup(id).expect("the owner orders cleanup");
            assert_eq!(slot.rollback_pending(id), inserted);
            assert!(!slot.rollback_pending(other));
            slot.closing();
            assert!(slot.abort(id));
            assert!(!slot.cleanup_finished(other));
            assert_eq!(slot.plan_cleanup(id), Some(plan));
            assert_eq!(slot.cleanup_finished(id), !inserted);
            if inserted {
                assert!(slot.rollback_pending(id));
                slot.remove();
            }
            assert!(!slot.cleanup_finished(id));
            assert_eq!(slot.plan_cleanup(id), None);
        }
    }

    #[test]
    fn revival_is_one_shot_and_rechecks_registration_at_every_handoff() {
        let id = ClaimId(uuid::Uuid::from_u128(1));
        let retired = RegistrationRead {
            session: MeerkatPhase::Retired,
            ..IDLE
        };
        let draining = RegistrationRead {
            registration: RegistrationPhase::Draining,
            ..IDLE
        };
        for staged in [false, true] {
            let mut slot = Slot::for_insertion(Some(id)).unwrap();
            let binding = slot.bind(Some(id), false, false).unwrap();
            if staged {
                assert!(slot.stage(id));
            }
            assert_eq!(slot.begin(binding, BuildRoute::Ordinary, retired), None);
            assert_eq!(slot.begin(binding, BuildRoute::Revival, retired), None);
            assert!(slot.offer_revival(id));
            assert!(!slot.offer_revival(id));
            assert_eq!(slot.begin(binding, BuildRoute::Ordinary, IDLE), None);
            assert_eq!(slot.begin(binding, BuildRoute::Revival, draining), None);
            assert_eq!(slot.begin(binding, BuildRoute::Revival, retired), Some(id));
            assert!(!slot.created(id, draining));
            assert_eq!(slot.check_revival(id, retired), None);
            assert!(slot.created(id, retired));
            assert_eq!(slot.check_revival(id, draining), None);
            assert_eq!(
                slot.check_revival(id, retired),
                Some(RevivalStep::ResetSession)
            );
            assert_eq!(slot.check_revival(id, IDLE), Some(RevivalStep::AlreadyIdle));
            assert!(slot.attach(Some(id)));
            assert_eq!(slot.check_revival(id, IDLE), None);
            let binding = slot.bind(Some(id), false, false).unwrap();
            assert!(slot.offer_revival(id));
            assert_eq!(slot.begin(binding, BuildRoute::Revival, IDLE), Some(id));
            slot.build_lost(id);
            assert!(slot.is_aborting());
            assert!(!slot.offer_revival(id));
            assert_eq!(slot.begin(binding, BuildRoute::Revival, IDLE), None);
            assert!(!slot.cleanup_finished(id));
            assert_eq!(slot.plan_cleanup(id), Some(CleanupPlan::ReleaseHandles));
            assert!(slot.cleanup_finished(id));
        }
    }

    #[test]
    fn recovery_returns_the_borrowed_slot_and_old_feedback_cannot_release_a_successor() {
        let first = ClaimId(uuid::Uuid::from_u128(1));
        let second = ClaimId(uuid::Uuid::from_u128(2));
        let mut slot = Slot::new();
        let stale = slot.bind(None, false, false).unwrap();
        assert!(slot.attach(None));
        assert_eq!(slot.begin(stale, BuildRoute::Ordinary, IDLE), None);
        assert_eq!(slot.recover(first).unwrap().claim_id(), Some(first));
        assert!(!slot.abort(first));
        slot.end_recovery(first);
        assert!(slot.is_vacant());
        let binding = slot.recover(second).unwrap();
        assert_eq!(
            slot.begin(binding, BuildRoute::Ordinary, IDLE),
            Some(second)
        );
        slot.end_recovery(first);
        assert!(slot.created(second, IDLE));
        slot.end_recovery(second);
        assert!(slot.is_retained());
        assert_eq!(slot.recover(first).unwrap().claim_id(), Some(first));
        slot.end_recovery(first);
        assert!(slot.is_retained());
    }
}
