//! Actor-slot handoff. The generated owner lives behind the entry's
//! existing mutex. All evidence, including feedback from Drop, names the
//! original claim. Paths that also need the session lock take it first.
//! No machine lock crosses an await and no session is looked up here.

use crate::ActorClaimId as ClaimId;
use crate::tokio::sync::Notify;
use std::sync::Arc;

meerkat_machine_schema::actor_materialization_dsl!("meerkat-runtime", "actor_materialization");

/// What the binding carries to Begin. A direct binding can be cloned.
/// Acquiring the slot still requires a successful generated transition.
#[derive(Clone, Copy)]
pub(crate) enum ActorBinding {
    Exact(ClaimId),
    Direct(u64),
    Observer,
}

impl ActorBinding {
    pub(crate) fn claim_id(self) -> Option<ClaimId> {
        match self {
            Self::Exact(id) => Some(id),
            Self::Direct(_) | Self::Observer => None,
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
            slot.owner
                .apply(ClaimInput::Reserve { id, inserted: true })
                .ok()?;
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

    pub(crate) fn reserve(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::Reserve {
            id,
            inserted: false,
        })
    }

    pub(crate) fn recover(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::Recover { id })
    }

    pub(crate) fn stage(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::Stage { id })
    }

    pub(crate) fn begin(&mut self, binding: ActorBinding) -> Option<ClaimId> {
        let input = match binding {
            ActorBinding::Observer => return None,
            ActorBinding::Exact(id) => ClaimInput::Begin { id },
            ActorBinding::Direct(generation) => ClaimInput::BeginDirect {
                id: ClaimId(uuid::Uuid::new_v4()),
                generation,
            },
        };
        let step = self.owner.apply(input).ok()?;
        let [ClaimEffect::Build { id }] = step.effects() else {
            return None;
        };
        Some(*id)
    }

    pub(crate) fn created(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::Created { id })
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
    pub(crate) fn rollback_required(&mut self, id: ClaimId) -> Option<bool> {
        let step = self.owner.apply(ClaimInput::PlanCleanup { id }).ok()?;
        let [ClaimEffect::Cleanup { rollback }] = step.effects() else {
            return None;
        };
        Some(*rollback)
    }

    pub(crate) fn cleanup_finished(&mut self, id: ClaimId) -> bool {
        self.apply(ClaimInput::CleanupFinished { id })
    }

    pub(crate) fn end_preparation(&mut self, id: ClaimId) {
        self.apply(ClaimInput::EndPreparation { id });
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

    pub(crate) fn direct_binding(&self) -> ActorBinding {
        if self.is_vacant() {
            ActorBinding::Direct(self.owner.state().generation)
        } else {
            ActorBinding::Observer
        }
    }

    pub(crate) fn owns(&self, id: ClaimId) -> bool {
        self.owner.state().current == Some(id)
    }

    pub(crate) fn is_unserved(&self, id: ClaimId) -> bool {
        self.owns(id) && self.owner.unserved()
    }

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
    }

    fn alphabet() -> Vec<ClaimInput> {
        use ClaimInput::*;
        let mut events = vec![Closing, Discard, Remove, Attach { expected: None }];
        for id in [
            ClaimId(uuid::Uuid::from_u128(1)),
            ClaimId(uuid::Uuid::from_u128(2)),
        ] {
            events.extend([
                Reserve { id, inserted: true },
                Reserve {
                    id,
                    inserted: false,
                },
                Recover { id },
                Stage { id },
                Begin { id },
                Created { id },
                BuildLost { id },
                Retain { id },
                EndRecovery { id },
                CommitComposition { id },
                Abort { id },
                PlanCleanup { id },
                CleanupFinished { id },
                EndPreparation { id },
                Attach { expected: Some(id) },
            ]);
            for generation in 0..=2 {
                events.push(BeginDirect { id, generation });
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
                let Ok(step) = result else {
                    assert_eq!(before, after, "{event:?} changed a refused claim");
                    continue;
                };
                accepted.insert(event.variant());
                assert_ne!(before.phase(), ClaimPhase::Removed);
                if let Some(current) = before.current {
                    match event {
                        ClaimInput::Closing | ClaimInput::Remove | ClaimInput::Discard => {}
                        ClaimInput::Attach { expected } => assert_eq!(*expected, Some(current)),
                        ClaimInput::Reserve { id, .. }
                        | ClaimInput::Recover { id }
                        | ClaimInput::BeginDirect { id, .. }
                        | ClaimInput::Stage { id }
                        | ClaimInput::Begin { id }
                        | ClaimInput::Created { id }
                        | ClaimInput::BuildLost { id }
                        | ClaimInput::Retain { id }
                        | ClaimInput::EndRecovery { id }
                        | ClaimInput::CommitComposition { id }
                        | ClaimInput::Abort { id }
                        | ClaimInput::PlanCleanup { id }
                        | ClaimInput::CleanupFinished { id }
                        | ClaimInput::EndPreparation { id } => {
                            assert_eq!(*id, current, "a second claimant changed {before:?}");
                        }
                    }
                }
                if let ClaimInput::BeginDirect { generation, .. } = event {
                    assert_eq!(*generation, before.generation);
                }
                if before.phase() == ClaimPhase::Aborting {
                    assert!(!matches!(
                        event,
                        ClaimInput::Created { .. }
                            | ClaimInput::BuildLost { .. }
                            | ClaimInput::Attach { .. }
                            | ClaimInput::Retain { .. }
                    ));
                }
                if before.current.is_some() && after.current.is_none() {
                    assert_eq!(step.effects(), &[ClaimEffect::Wake]);
                }
                match event {
                    ClaimInput::Begin { id } | ClaimInput::BeginDirect { id, .. } => {
                        assert_eq!(step.effects(), &[ClaimEffect::Build { id: *id }]);
                        let mut lost = next.fork();
                        lost.apply(ClaimInput::BuildLost { id: *id })
                            .expect("return a lost build");
                        assert_eq!(lost.state(), before);
                    }
                    ClaimInput::PlanCleanup { .. } => {
                        assert!(!before.recovery);
                        assert_eq!(
                            step.effects(),
                            &[ClaimEffect::Cleanup {
                                rollback: before.rollback
                            }]
                        );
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
    fn failed_build_returns_the_staged_slot_and_rollback_survives_until_removal() {
        let id = ClaimId(uuid::Uuid::from_u128(1));
        let mut slot = Slot::for_insertion(Some(id)).expect("inserted");
        assert!(slot.reserve(id));
        assert!(slot.stage(id));
        assert_eq!(slot.begin(ActorBinding::Exact(id)), Some(id));
        slot.build_lost(id);
        assert!(!slot.stage(id));
        assert_eq!(slot.begin(ActorBinding::Exact(id)), Some(id));
        assert!(slot.abort(id));
        assert_eq!(slot.rollback_required(id), Some(true));
        assert!(!slot.created(id));
        slot.build_lost(id);
        assert!(!slot.cleanup_finished(id));
        assert_eq!(slot.rollback_required(id), Some(true));
        slot.remove();
        assert!(!slot.reserve(id));
        assert!(!slot.attach(None));
    }

    #[test]
    fn recovery_returns_the_borrowed_slot_and_old_feedback_cannot_release_a_successor() {
        let first = ClaimId(uuid::Uuid::from_u128(1));
        let second = ClaimId(uuid::Uuid::from_u128(2));
        let mut slot = Slot::new();
        let stale = slot.direct_binding();
        assert!(slot.attach(None));
        assert_eq!(slot.begin(stale), None);
        assert!(slot.recover(first));
        assert!(!slot.abort(first));
        slot.end_recovery(first);
        assert!(slot.is_vacant());
        assert!(slot.recover(second));
        assert_eq!(slot.begin(ActorBinding::Exact(second)), Some(second));
        slot.end_recovery(first);
        assert!(slot.created(second));
        slot.end_recovery(second);
        assert!(slot.is_retained());
        assert!(slot.recover(first));
        slot.end_recovery(first);
        assert!(slot.is_retained());
    }
}
