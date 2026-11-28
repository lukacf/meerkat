//! Whether an owed attention turn may start.
//!
//! A binding's weighing record says whether a turn is owed for the item's
//! revision, which claim the record is bound to and how many turn starts were
//! committed for the binding. `WorkAttentionLifecycleMachine` owns every
//! verdict over it: this module hands the machine the record, the item's
//! revision and three raw observations (the item's claim in the binding's
//! target owner key, that claim's lease end, the store's clock) and mirrors
//! what the machine answers. It decides nothing itself.
//!
//! The record lives in the memory store only, beside the bindings and behind
//! the store's one lock, so the observation and the committed start are taken
//! at one instant. It is not part of a binding: no binding that leaves the
//! store carries it. Nothing calls this module yet, so no turn is started,
//! withheld or repeated by it.

use chrono::{DateTime, Utc};

use super::{MemoryWorkGraphState, MemoryWorkGraphStore, attention_key, item_key};
use crate::WorkGraphError;
use crate::machine::{datetime_to_millis, work_owner_key};
use crate::machines::work_attention_lifecycle as attention_dsl;
use crate::types::{
    WorkAttentionBinding, WorkAttentionBindingId, WorkItem, WorkNamespace, WorkOwner,
};

type WeighingKey = (String, WorkNamespace, WorkAttentionBindingId);
type WeighingRefusal = attention_dsl::WorkAttentionLifecycleMachineTransitionError;

/// One binding's weighing record: the four machine members that are not part
/// of the stored binding. The default is the machine's init: no record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AttentionWeighing {
    pub(crate) record: attention_dsl::AttentionWeighingRecord,
    pub(crate) weighed_item_revision: u64,
    /// The `claimed_at` of the claim the record is bound to; 0 = never bound.
    pub(crate) bound_claimed_at_utc_ms: u64,
    /// The turn starts committed for this binding.
    pub(crate) starts: u64,
}

/// What the machine answered when asked whether an owed turn may start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttentionTurnStartDecision {
    /// The start is committed; `starts` is the count after it.
    Started { starts: u64 },
    /// The record is weighed at the item's revision: no turn is owed.
    UpToDate,
    /// A start is outstanding, at the item's revision or behind it: no second
    /// turn is started until that start's completion.
    AlreadyStarted,
    /// The record is bound to a claim the target no longer holds.
    ClaimLost,
    /// The binding is not Active.
    NotActive,
    /// The binding has no record: it is never called owed.
    NoRecord,
    /// A turn is owed and the machine refused this start: the projection is
    /// behind the item, or the offer was made under a count the record has
    /// passed.
    Refused { refusal: WeighingRefusal },
}

/// What a start is offered under: the binding revision and the item revision
/// the hand-over was projected from, and the count of starts it was offered
/// under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttentionTurnStartOffer {
    pub(crate) expected_binding_revision: u64,
    pub(crate) projected_item_revision: u64,
    pub(crate) offered_starts: u64,
}

/// The three raw observations the machine compares. 0 stands for "none".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClaimObservation {
    claimed_at_utc_ms: u64,
    lease_expires_at_utc_ms: u64,
    now_utc_ms: u64,
}

/// Read the item's stored claim as the binding's target sees it: the claim's
/// time and lease end when the item is claimed under the target's owner key,
/// zeros otherwise. Whether that claim is live is the machine's to say.
fn observe_claim(
    item: &WorkItem,
    binding: &WorkAttentionBinding,
    now: DateTime<Utc>,
) -> Result<ClaimObservation, WorkGraphError> {
    let target_key = work_owner_key(&WorkOwner::new(binding.target.owner_key()?))?;
    let claimed_at_utc_ms = if item.machine_state.claim_owner_key.as_ref() == Some(&target_key) {
        item.machine_state.claimed_at_utc_ms.unwrap_or(0)
    } else {
        0
    };
    let lease_expires_at_utc_ms = if claimed_at_utc_ms == 0 {
        0
    } else {
        item.machine_state.lease_expires_at_utc_ms.unwrap_or(0)
    };
    Ok(ClaimObservation {
        claimed_at_utc_ms,
        lease_expires_at_utc_ms,
        now_utc_ms: datetime_to_millis(now),
    })
}

/// Recover the machine from the binding's stored state with the record's four
/// members filled in, apply one input, and read the record back from the
/// machine's next state.
fn apply_weighing(
    binding: &WorkAttentionBinding,
    weighing: AttentionWeighing,
    input: attention_dsl::WorkAttentionLifecycleInput,
) -> Result<
    (
        AttentionWeighing,
        attention_dsl::WorkAttentionLifecycleMachineTransition,
    ),
    WeighingRefusal,
> {
    let mut state = binding.machine_state.clone();
    state.weighing_record = weighing.record;
    state.weighed_item_revision = weighing.weighed_item_revision;
    state.bound_claimed_at_utc_ms = weighing.bound_claimed_at_utc_ms;
    state.weighing_starts = weighing.starts;
    let mut authority =
        attention_dsl::WorkAttentionLifecycleMachineAuthority::recover_from_state(state)?;
    let transition =
        attention_dsl::WorkAttentionLifecycleMachineMutator::apply(&mut authority, input)?;
    let next = authority.state();
    Ok((
        AttentionWeighing {
            record: next.weighing_record,
            weighed_item_revision: next.weighed_item_revision,
            bound_claimed_at_utc_ms: next.bound_claimed_at_utc_ms,
            starts: next.weighing_starts,
        },
        transition,
    ))
}

fn refused(
    binding: &WorkAttentionBinding,
    what: &str,
    refusal: &WeighingRefusal,
) -> WorkGraphError {
    WorkGraphError::InvalidTransition(format!(
        "attention binding {} refused {what}: {refusal:?}",
        binding.binding_id
    ))
}

/// Ask the machine for its verdict. Fails closed when the machine refuses to
/// classify or emits anything but exactly one verdict.
fn classify_weighing(
    binding: &WorkAttentionBinding,
    weighing: AttentionWeighing,
    item_revision: u64,
    observation: ClaimObservation,
) -> Result<attention_dsl::AttentionWeighingVerdict, WorkGraphError> {
    let (_, transition) = apply_weighing(
        binding,
        weighing,
        attention_dsl::WorkAttentionLifecycleInput::ClassifyAttentionWeighing {
            item_revision,
            claimed_at_utc_ms: observation.claimed_at_utc_ms,
            lease_expires_at_utc_ms: observation.lease_expires_at_utc_ms,
            now_utc_ms: observation.now_utc_ms,
        },
    )
    .map_err(|refusal| refused(binding, "the weighing classification", &refusal))?;
    let mut classified = None;
    for effect in transition.effects() {
        if let attention_dsl::WorkAttentionLifecycleEffect::AttentionWeighingClassified { verdict } =
            effect
            && classified.replace(*verdict).is_some()
        {
            return Err(WorkGraphError::Store(format!(
                "attention binding {} emitted multiple weighing verdicts",
                binding.binding_id
            )));
        }
    }
    classified.ok_or_else(|| {
        WorkGraphError::Store(format!(
            "attention binding {} emitted no weighing verdict",
            binding.binding_id
        ))
    })
}

impl MemoryWorkGraphState {
    fn weighing_binding(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<(WeighingKey, WorkAttentionBinding, AttentionWeighing), WorkGraphError> {
        let key = attention_key(realm_id, namespace, binding_id);
        let binding =
            self.attention
                .get(&key)
                .cloned()
                .ok_or_else(|| WorkGraphError::AttentionNotFound {
                    realm_id: realm_id.to_string(),
                    namespace: namespace.clone(),
                    binding_id: binding_id.clone(),
                })?;
        let weighing = self
            .attention_weighing
            .get(&key)
            .copied()
            .unwrap_or_default();
        Ok((key, binding, weighing))
    }

    fn weighing_item(&self, binding: &WorkAttentionBinding) -> Result<&WorkItem, WorkGraphError> {
        let work_ref = &binding.work_ref;
        self.items
            .get(&item_key(
                &work_ref.realm_id,
                &work_ref.namespace,
                &work_ref.item_id,
            ))
            .ok_or_else(|| WorkGraphError::NotFound {
                realm_id: work_ref.realm_id.clone(),
                namespace: work_ref.namespace.clone(),
                id: work_ref.item_id.clone(),
            })
    }

    /// The unweighed mark: brings a record into being, bound to the target's
    /// live claim when there is one. It reaches only the two mark arms, so it
    /// cannot record a start. The machine refuses it on a record at
    /// "started", and on a record weighed at the item's revision: a mark
    /// carries no actor and no reason, so it reopens nothing.
    fn mark_attention_unweighed(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<AttentionWeighing, WorkGraphError> {
        let (key, binding, weighing) = self.weighing_binding(realm_id, namespace, binding_id)?;
        let item = self.weighing_item(&binding)?;
        let item_revision = item.revision;
        let observation = observe_claim(item, &binding, now)?;
        let (marked, _) = apply_weighing(
            &binding,
            weighing,
            attention_dsl::WorkAttentionLifecycleInput::MarkAttentionUnweighed {
                expected_revision: expected_binding_revision,
                item_revision,
                claimed_at_utc_ms: observation.claimed_at_utc_ms,
                lease_expires_at_utc_ms: observation.lease_expires_at_utc_ms,
                now_utc_ms: observation.now_utc_ms,
            },
        )
        .map_err(|refusal| refused(&binding, "the unweighed mark", &refusal))?;
        self.attention_weighing.insert(key, marked);
        Ok(marked)
    }

    /// The decision, and the only writer of a start. The observation, the
    /// verdict and the committed start are taken from one reading of the
    /// binding, the item, the record and the clock. A start the machine
    /// refuses writes nothing; before it, the decision may have bound the
    /// record to a changed claim (the record's claim time changes then, its
    /// value and its count do not). A record at "started" answers
    /// `AlreadyStarted` whether or not the item has moved since: only the
    /// completion of that start ends it.
    fn decide_attention_turn_start(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: AttentionTurnStartOffer,
        now: DateTime<Utc>,
    ) -> Result<AttentionTurnStartDecision, WorkGraphError> {
        let (key, binding, mut weighing) =
            self.weighing_binding(realm_id, namespace, binding_id)?;
        let item = self.weighing_item(&binding)?;
        let item_revision = item.revision;
        let observation = observe_claim(item, &binding, now)?;
        let mut verdict = classify_weighing(&binding, weighing, item_revision, observation)?;
        if verdict == attention_dsl::AttentionWeighingVerdict::ClaimChanged {
            // A live claim in the target's key the record is not bound to:
            // the machine binds the record to it, and the verdict is taken
            // once more. What was owed stays owed.
            let (bound, _) = apply_weighing(
                &binding,
                weighing,
                attention_dsl::WorkAttentionLifecycleInput::BindAttentionClaim {
                    claimed_at_utc_ms: observation.claimed_at_utc_ms,
                    lease_expires_at_utc_ms: observation.lease_expires_at_utc_ms,
                    now_utc_ms: observation.now_utc_ms,
                },
            )
            .map_err(|refusal| refused(&binding, "the claim binding", &refusal))?;
            self.attention_weighing.insert(key.clone(), bound);
            weighing = bound;
            verdict = classify_weighing(&binding, weighing, item_revision, observation)?;
        }
        match verdict {
            attention_dsl::AttentionWeighingVerdict::Owed => {
                match apply_weighing(
                    &binding,
                    weighing,
                    attention_dsl::WorkAttentionLifecycleInput::RecordAttentionTurnStart {
                        expected_revision: offer.expected_binding_revision,
                        projected_item_revision: offer.projected_item_revision,
                        item_revision,
                        offered_starts: offer.offered_starts,
                        claimed_at_utc_ms: observation.claimed_at_utc_ms,
                        lease_expires_at_utc_ms: observation.lease_expires_at_utc_ms,
                        now_utc_ms: observation.now_utc_ms,
                    },
                ) {
                    Ok((started, _)) => {
                        self.attention_weighing.insert(key, started);
                        Ok(AttentionTurnStartDecision::Started {
                            starts: started.starts,
                        })
                    }
                    Err(refusal) => Ok(AttentionTurnStartDecision::Refused { refusal }),
                }
            }
            attention_dsl::AttentionWeighingVerdict::UpToDate => {
                Ok(AttentionTurnStartDecision::UpToDate)
            }
            attention_dsl::AttentionWeighingVerdict::Started => {
                Ok(AttentionTurnStartDecision::AlreadyStarted)
            }
            attention_dsl::AttentionWeighingVerdict::ClaimLost => {
                tracing::warn!(
                    binding_id = %binding.binding_id,
                    item_id = %binding.work_ref.item_id,
                    "attention weighing record is bound to a claim its target no longer holds; no turn is started"
                );
                Ok(AttentionTurnStartDecision::ClaimLost)
            }
            attention_dsl::AttentionWeighingVerdict::NotActive => {
                Ok(AttentionTurnStartDecision::NotActive)
            }
            attention_dsl::AttentionWeighingVerdict::NoRecord => {
                Ok(AttentionTurnStartDecision::NoRecord)
            }
            attention_dsl::AttentionWeighingVerdict::ClaimChanged => {
                Err(WorkGraphError::Store(format!(
                    "attention binding {} still reads a changed claim after binding it",
                    binding.binding_id
                )))
            }
        }
    }

    /// The completion of a started turn. It takes no observation and reaches
    /// only the completion arm, so it cannot record a start and never moves
    /// the count.
    fn complete_attention_turn(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, WorkGraphError> {
        let (key, binding, weighing) = self.weighing_binding(realm_id, namespace, binding_id)?;
        let (weighed, _) = apply_weighing(
            &binding,
            weighing,
            attention_dsl::WorkAttentionLifecycleInput::RecordAttentionTurnCompleted {
                expected_revision: expected_binding_revision,
                item_revision,
                offered_starts,
            },
        )
        .map_err(|refusal| refused(&binding, "the turn completion", &refusal))?;
        self.attention_weighing.insert(key, weighed);
        Ok(weighed)
    }
}

/// The store's clock is read under the store's lock, so the observation is
/// never older than the start it decides.
impl MemoryWorkGraphStore {
    pub(crate) async fn mark_attention_unweighed(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
    ) -> Result<AttentionWeighing, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let now = Utc::now();
        guard.mark_attention_unweighed(
            realm_id,
            namespace,
            binding_id,
            expected_binding_revision,
            now,
        )
    }

    pub(crate) async fn decide_attention_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: AttentionTurnStartOffer,
    ) -> Result<AttentionTurnStartDecision, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let now = Utc::now();
        guard.decide_attention_turn_start(realm_id, namespace, binding_id, offer, now)
    }

    pub(crate) async fn complete_attention_turn(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, WorkGraphError> {
        let mut guard = self.inner.write().await;
        guard.complete_attention_turn(
            realm_id,
            namespace,
            binding_id,
            expected_binding_revision,
            item_revision,
            offered_starts,
        )
    }

    pub(crate) async fn attention_weighing(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Option<AttentionWeighing> {
        let guard = self.inner.read().await;
        guard
            .attention_weighing
            .get(&attention_key(realm_id, namespace, binding_id))
            .copied()
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;

    use chrono::{DateTime, Duration, Utc};

    use super::{
        AttentionTurnStartDecision, AttentionTurnStartOffer, AttentionWeighing, WeighingRefusal,
        attention_dsl,
    };
    use crate::{
        AttentionBindingRequest, AttentionDelegatedAuthority, AttentionProjectionPolicy,
        BreakGlassAttentionReassignRequest, ClaimWorkItemRequest, GoalAttentionTarget,
        GoalCreateRequest, MemoryWorkGraphStore, ReleaseWorkItemRequest, UpdateWorkItemRequest,
        WorkAttentionBinding, WorkAttentionMode, WorkCompletionPolicy, WorkGraphError,
        WorkGraphService, WorkItem, WorkNamespace, WorkOwner, WorkOwnerKey,
    };

    /// One pursued item, its binding and the store both live in. The rows set
    /// the clock by calling the store's state with the reading they choose.
    struct Scene {
        store: Arc<MemoryWorkGraphStore>,
        service: WorkGraphService,
        item: WorkItem,
        binding: WorkAttentionBinding,
        /// The binding's target, as the owner of a claim.
        target: WorkOwner,
    }

    impl Scene {
        async fn new(title: &str) -> Self {
            let store = Arc::new(MemoryWorkGraphStore::new());
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            let goal = service
                .create_goal(GoalCreateRequest {
                    failed_child_join_policy: Default::default(),
                    cancelled_child_join_policy: Default::default(),
                    priority: Default::default(),
                    labels: Default::default(),
                    due_at: None,
                    finish_by: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                    evidence_refs: Vec::new(),
                    status: None,
                    realm_id: None,
                    namespace: None,
                    title: title.to_string(),
                    description: None,
                    target: GoalAttentionTarget::Session {
                        session_id: meerkat_core::SessionId::new(),
                    },
                    mode: WorkAttentionMode::Pursue,
                    completion_policy: WorkCompletionPolicy::SelfAttest,
                    delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                    projection_policy: AttentionProjectionPolicy::default(),
                })
                .await
                .expect("create goal");
            let target = WorkOwner::new(goal.attention.target.owner_key().expect("target key"));
            Self {
                store,
                service,
                item: goal.item,
                binding: goal.attention,
                target,
            }
        }

        fn binding_revision(&self) -> u64 {
            self.binding.machine_state.revision
        }

        fn offer(
            &self,
            projected_item_revision: u64,
            offered_starts: u64,
        ) -> AttentionTurnStartOffer {
            AttentionTurnStartOffer {
                expected_binding_revision: self.binding_revision(),
                projected_item_revision,
                offered_starts,
            }
        }

        /// Claim the item under `owner`, with a lease of `lease_seconds`.
        async fn claim(&mut self, owner: WorkOwner, lease_seconds: Option<u64>) {
            self.item = self
                .service
                .claim(ClaimWorkItemRequest {
                    id: self.item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: self.item.revision,
                    owner,
                    lease_seconds,
                    lease_expires_at: None,
                })
                .await
                .expect("claim");
        }

        async fn release(&mut self) {
            self.item = self
                .service
                .release(ReleaseWorkItemRequest {
                    id: self.item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: self.item.revision,
                })
                .await
                .expect("release");
        }

        /// A write that raises the item's revision and keeps its claim.
        async fn move_item(&mut self) {
            let before = self.item.revision;
            self.item = self
                .service
                .update(UpdateWorkItemRequest {
                    id: self.item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: self.item.revision,
                    title: Some(format!("{} (moved)", self.item.title)),
                    description: None,
                    priority: None,
                    completion_policy: None,
                    labels: None,
                    due_at: None,
                    finish_by: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                })
                .await
                .expect("update");
            assert!(self.item.revision > before, "the write raises the revision");
        }

        fn claimed_at(&self) -> DateTime<Utc> {
            self.item.claim.as_ref().expect("claim").claimed_at
        }

        async fn mark_at(&self, now: DateTime<Utc>) -> AttentionWeighing {
            self.try_mark_at(now).await.expect("mark")
        }

        /// The store's mark, with its refusal kept.
        async fn try_mark_at(
            &self,
            now: DateTime<Utc>,
        ) -> Result<AttentionWeighing, WorkGraphError> {
            self.store.inner.write().await.mark_attention_unweighed(
                &self.item.realm_id,
                &self.item.namespace,
                &self.binding.binding_id,
                self.binding_revision(),
                now,
            )
        }

        /// The mark input sent straight to the machine through the module's
        /// seam, nothing stored: what the machine itself answers for the
        /// stored record and the stored item at `now`.
        async fn mark_directly(
            &self,
            now: DateTime<Utc>,
        ) -> Result<AttentionWeighing, WeighingRefusal> {
            let state = self.store.inner.read().await;
            let (_, binding, weighing) = state
                .weighing_binding(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                )
                .expect("binding");
            let item = state.weighing_item(&binding).expect("item");
            let observation = super::observe_claim(item, &binding, now).expect("observation");
            super::apply_weighing(
                &binding,
                weighing,
                attention_dsl::WorkAttentionLifecycleInput::MarkAttentionUnweighed {
                    expected_revision: binding.machine_state.revision,
                    item_revision: item.revision,
                    claimed_at_utc_ms: observation.claimed_at_utc_ms,
                    lease_expires_at_utc_ms: observation.lease_expires_at_utc_ms,
                    now_utc_ms: observation.now_utc_ms,
                },
            )
            .map(|(marked, _)| marked)
        }

        async fn decide_at(
            &self,
            projected_item_revision: u64,
            offered_starts: u64,
            now: DateTime<Utc>,
        ) -> AttentionTurnStartDecision {
            self.store
                .inner
                .write()
                .await
                .decide_attention_turn_start(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                    self.offer(projected_item_revision, offered_starts),
                    now,
                )
                .expect("decision")
        }

        async fn complete(
            &self,
            item_revision: u64,
            offered_starts: u64,
        ) -> Result<AttentionWeighing, WorkGraphError> {
            self.store
                .complete_attention_turn(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                    self.binding_revision(),
                    item_revision,
                    offered_starts,
                )
                .await
        }

        async fn weighing(&self) -> AttentionWeighing {
            self.store
                .attention_weighing(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                )
                .await
                .expect("a record")
        }

        /// The start input sent straight to the machine through the module's
        /// seam, with no verdict asked first and nothing stored: what the
        /// machine itself answers for the stored record, the stored item and
        /// the claim observation a decision would read at `now`.
        async fn start_directly(
            &self,
            projected_item_revision: u64,
            offered_starts: u64,
            now: DateTime<Utc>,
        ) -> Result<AttentionWeighing, WeighingRefusal> {
            let state = self.store.inner.read().await;
            let (_, binding, weighing) = state
                .weighing_binding(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                )
                .expect("binding");
            let item = state.weighing_item(&binding).expect("item");
            let observation = super::observe_claim(item, &binding, now).expect("observation");
            super::apply_weighing(
                &binding,
                weighing,
                attention_dsl::WorkAttentionLifecycleInput::RecordAttentionTurnStart {
                    expected_revision: binding.machine_state.revision,
                    projected_item_revision,
                    item_revision: item.revision,
                    offered_starts,
                    claimed_at_utc_ms: observation.claimed_at_utc_ms,
                    lease_expires_at_utc_ms: observation.lease_expires_at_utc_ms,
                    now_utc_ms: observation.now_utc_ms,
                },
            )
            .map(|(started, _)| started)
        }

        /// The decision wrote nothing but the record: the stored binding and
        /// the stored item are what the row last saw.
        async fn assert_binding_and_item_untouched(&self) {
            let binding = self
                .service
                .attention_binding(AttentionBindingRequest {
                    binding_id: self.binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("binding")
                .attention;
            assert_eq!(binding, self.binding);
            let item = self
                .service
                .get(None, None, self.item.id.clone())
                .await
                .expect("item");
            assert_eq!(item, self.item);
        }
    }

    fn millis(at: DateTime<Utc>) -> u64 {
        u64::try_from(at.timestamp_millis()).expect("after the epoch")
    }

    fn assert_refused(decision: &AttentionTurnStartDecision) {
        assert!(
            matches!(
                decision,
                AttentionTurnStartDecision::Refused {
                    refusal: WeighingRefusal::GuardRejected { .. }
                }
            ),
            "expected the machine's guard refusal, got {decision:?}"
        );
    }

    /// The machine refused an input sent straight to it, on a guard.
    fn assert_machine_refused(case: &str, answer: &Result<AttentionWeighing, WeighingRefusal>) {
        assert!(
            matches!(answer, Err(WeighingRefusal::GuardRejected { .. })),
            "{case}: expected the machine's guard refusal, got {answer:?}"
        );
    }

    /// The machine accepted a start sent straight to it: started at
    /// `revision` with the count at `starts`.
    fn assert_start_accepted(
        case: &str,
        answer: &Result<AttentionWeighing, WeighingRefusal>,
        revision: u64,
        starts: u64,
    ) {
        assert!(
            answer.is_ok(),
            "{case}: expected the start to be accepted, got {answer:?}"
        );
        let started = answer.as_ref().expect("accepted");
        assert_eq!(
            started.record,
            attention_dsl::AttentionWeighingRecord::Started,
            "{case}"
        );
        assert_eq!(started.weighed_item_revision, revision, "{case}");
        assert_eq!(started.starts, starts, "{case}");
    }

    /// POSITIVE. A record marked unweighed and a live claim in the binding's
    /// target key: the start commits, bound to that claim, under count 1.
    #[tokio::test]
    async fn attention_turn_start_commits_under_a_live_claim_in_the_targets_key() {
        let mut scene = Scene::new("live claim").await;
        let marked = scene.mark_at(Utc::now()).await;
        assert_eq!(
            marked,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                ..Default::default()
            }
        );
        scene.claim(scene.target.clone(), Some(3600)).await;
        let now = scene.claimed_at() + Duration::seconds(1);

        let decision = scene.decide_at(scene.item.revision, 0, now).await;

        assert_eq!(decision, AttentionTurnStartDecision::Started { starts: 1 });
        assert_eq!(
            scene.weighing().await,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: scene.item.revision,
                bound_claimed_at_utc_ms: millis(scene.claimed_at()),
                starts: 1,
            }
        );
        scene.assert_binding_and_item_untouched().await;
    }

    /// EXPIRED. The record is bound to a leased claim; the clock reaches the
    /// lease end with no write. The claim is lost and nothing starts.
    #[tokio::test]
    async fn attention_turn_start_is_refused_when_the_claims_lease_has_lapsed() {
        let mut scene = Scene::new("lapsed lease").await;
        scene.claim(scene.target.clone(), Some(3600)).await;
        let marked = scene.mark_at(scene.claimed_at()).await;
        assert_eq!(marked.bound_claimed_at_utc_ms, millis(scene.claimed_at()));
        let lease_end = scene
            .item
            .claim
            .as_ref()
            .expect("claim")
            .lease_expires_at
            .expect("lease end");

        // At the lease end itself the lease has lapsed, as the item's own
        // lapse test has it.
        for now in [lease_end, lease_end + Duration::hours(1)] {
            let decision = scene.decide_at(scene.item.revision, 0, now).await;
            assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
            assert_eq!(scene.weighing().await, marked);
        }
        // Nobody observed the lapse: the item still carries the claim.
        scene.assert_binding_and_item_untouched().await;
        assert!(scene.item.claim.is_some());
    }

    /// NONE and REASSIGNED. The bound record's claim is released, then the
    /// item is claimed under another owner key: lost both times. Then the
    /// binding itself is superseded: not active.
    #[tokio::test]
    async fn attention_turn_start_is_refused_when_the_claim_is_held_under_another_key() {
        let mut scene = Scene::new("another key").await;
        scene.claim(scene.target.clone(), None).await;
        let marked = scene.mark_at(scene.claimed_at()).await;
        assert_eq!(marked.bound_claimed_at_utc_ms, millis(scene.claimed_at()));

        scene.release().await;
        assert!(scene.item.claim.is_none());
        let decision = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
        assert_eq!(scene.weighing().await, marked);

        let another = WorkOwner::new(WorkOwnerKey::agent("another").expect("owner key"));
        scene.claim(another, None).await;
        let decision = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
        assert_eq!(scene.weighing().await, marked);
        scene.assert_binding_and_item_untouched().await;

        let reassigned = scene
            .service
            .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                binding_id: scene.binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: scene.binding_revision(),
                target: GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::new(),
                },
                principal: "operator".to_string(),
                reason: "the row supersedes the binding".to_string(),
            })
            .await
            .expect("reassign");
        scene.binding = reassigned.previous;
        let decision = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_eq!(decision, AttentionTurnStartDecision::NotActive);
        assert_eq!(scene.weighing().await, marked);
    }

    /// TWICE-OFFERED. Two decisions under one count start one turn. After the
    /// item moves a start is still outstanding: neither the passed count nor
    /// the current one starts a second turn, and a mark does not reopen it.
    #[tokio::test]
    async fn attention_turn_start_offered_twice_under_one_count_starts_once() {
        let mut scene = Scene::new("twice offered").await;
        scene.claim(scene.target.clone(), Some(3600)).await;
        scene.mark_at(scene.claimed_at()).await;
        let now = scene.claimed_at() + Duration::seconds(1);

        let first = scene.decide_at(scene.item.revision, 0, now).await;
        assert_eq!(first, AttentionTurnStartDecision::Started { starts: 1 });
        let started = scene.weighing().await;
        let second = scene.decide_at(scene.item.revision, 0, now).await;
        assert_eq!(second, AttentionTurnStartDecision::AlreadyStarted);
        assert_eq!(scene.weighing().await, started);

        scene.move_item().await;
        for offered in [0, 1] {
            let decision = scene.decide_at(scene.item.revision, offered, now).await;
            assert_eq!(decision, AttentionTurnStartDecision::AlreadyStarted);
            assert_eq!(scene.weighing().await, started);
        }

        let marked = scene.try_mark_at(now).await;
        assert!(
            matches!(marked, Err(WorkGraphError::InvalidTransition(_))),
            "expected the mark on a started record to be refused, got {marked:?}"
        );
        assert_eq!(scene.weighing().await, started);
    }

    /// An unclaimed pursued item stands as it is: the start commits and the
    /// record stays unbound.
    #[tokio::test]
    async fn attention_turn_start_of_an_unclaimed_item_stands_unbound() {
        let scene = Scene::new("unclaimed").await;
        // Through the store itself, which reads its own clock under its lock.
        scene
            .store
            .mark_attention_unweighed(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                scene.binding_revision(),
            )
            .await
            .expect("mark");

        let decision = scene
            .store
            .decide_attention_turn_start(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                scene.offer(scene.item.revision, 0),
            )
            .await
            .expect("decision");

        assert_eq!(decision, AttentionTurnStartDecision::Started { starts: 1 });
        assert_eq!(
            scene.weighing().await,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: scene.item.revision,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
            }
        );
        scene.assert_binding_and_item_untouched().await;
    }

    /// A start weighs the item's current revision only, and a completion
    /// counts only for the revision its turn was started at.
    #[tokio::test]
    async fn attention_turn_start_weighs_only_the_current_revision() {
        // The completion first, then a newer revision.
        let mut scene = Scene::new("completion first").await;
        scene.mark_at(Utc::now()).await;
        scene.move_item().await;
        let behind = scene
            .decide_at(scene.item.revision - 1, 0, Utc::now())
            .await;
        assert_refused(&behind);
        let first_revision = scene.item.revision;
        let first = scene.decide_at(first_revision, 0, Utc::now()).await;
        assert_eq!(first, AttentionTurnStartDecision::Started { starts: 1 });
        let weighed = scene.complete(first_revision, 0).await.expect("completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Weighed,
                weighed_item_revision: first_revision,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
            }
        );
        let settled = scene.decide_at(first_revision, 1, Utc::now()).await;
        assert_eq!(settled, AttentionTurnStartDecision::UpToDate);
        scene.move_item().await;
        // Owed again with the count at 1: an offer under the passed count
        // starts nothing, the offer under the current count starts.
        let passed = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_refused(&passed);
        assert_eq!(scene.weighing().await, weighed);
        let second = scene.decide_at(scene.item.revision, 1, Utc::now()).await;
        assert_eq!(second, AttentionTurnStartDecision::Started { starts: 2 });

        // A write during the turn: a start is outstanding, so the newer
        // revision starts nothing until the turn's own completion.
        let mut scene = Scene::new("write during the turn").await;
        scene.mark_at(Utc::now()).await;
        let first_revision = scene.item.revision;
        let first = scene.decide_at(first_revision, 0, Utc::now()).await;
        assert_eq!(first, AttentionTurnStartDecision::Started { starts: 1 });
        let started = scene.weighing().await;
        scene.move_item().await;
        let second_revision = scene.item.revision;
        let during = scene.decide_at(second_revision, 1, Utc::now()).await;
        assert_eq!(during, AttentionTurnStartDecision::AlreadyStarted);
        assert_eq!(scene.weighing().await, started);

        // A completion that names the newer revision is refused: the record
        // was started at the older one. It writes nothing.
        let stale = scene.complete(second_revision, 0).await;
        assert!(
            matches!(stale, Err(WorkGraphError::InvalidTransition(_))),
            "expected a refusal, got {stale:?}"
        );
        assert_eq!(scene.weighing().await, started);

        // The turn's own completion, then the one start that weighs whatever
        // was written meanwhile.
        let weighed = scene.complete(first_revision, 0).await.expect("completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Weighed,
                ..started
            }
        );
        let after = scene.decide_at(second_revision, 1, Utc::now()).await;
        assert_eq!(after, AttentionTurnStartDecision::Started { starts: 2 });
        assert_eq!(
            scene.weighing().await,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: second_revision,
                starts: 2,
                ..started
            }
        );
    }

    /// DIRECT. The start input sent straight to the machine, with no verdict
    /// asked first: every refusal of a start is the machine's own, whatever a
    /// caller asked before it. A refusal does not name its guard, so each
    /// refused input but the first two has a twin that differs in the one
    /// value named and is accepted. These inputs store nothing.
    #[tokio::test]
    async fn attention_turn_start_is_refused_by_the_machine_whatever_the_caller_asked_first() {
        // a. A record started at the item's revision, the current count: the
        // same-revision second start.
        let scene = Scene::new("started at the item's revision").await;
        scene.mark_at(Utc::now()).await;
        let revision = scene.item.revision;
        scene.decide_at(revision, 0, Utc::now()).await;
        let again = scene.start_directly(revision, 1, Utc::now()).await;
        assert_machine_refused("a. started, the same revision, the current count", &again);
        let started = scene.weighing().await;
        assert_eq!(
            started,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: revision,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
            }
        );

        // b. A record started, the item moved since, the current count: a
        // start for a newer revision while one is outstanding.
        let mut scene = Scene::new("started and behind").await;
        scene.mark_at(Utc::now()).await;
        scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        scene.move_item().await;
        let behind = scene
            .start_directly(scene.item.revision, 1, Utc::now())
            .await;
        assert_machine_refused("b. started, the item moved, the current count", &behind);

        // c. An owed record and a projection one revision behind the item.
        // Twin: the item's own revision as the projection.
        let mut scene = Scene::new("stale projection").await;
        scene.mark_at(Utc::now()).await;
        scene.move_item().await;
        let revision = scene.item.revision;
        let stale = scene.start_directly(revision - 1, 0, Utc::now()).await;
        assert_machine_refused("c. owed, a projection one revision behind", &stale);
        let current = scene.start_directly(revision, 0, Utc::now()).await;
        assert_start_accepted("c. its twin, the item's revision", &current, revision, 1);

        // d. A record owed again after its completion, the count at 1, offered
        // the passed count 0. Twin: offered 1.
        let mut scene = Scene::new("passed count").await;
        scene.mark_at(Utc::now()).await;
        let first_revision = scene.item.revision;
        scene.decide_at(first_revision, 0, Utc::now()).await;
        scene.complete(first_revision, 0).await.expect("completion");
        scene.move_item().await;
        let revision = scene.item.revision;
        let passed = scene.start_directly(revision, 0, Utc::now()).await;
        assert_machine_refused("d. owed, the count at 1, offered 0", &passed);
        let offered = scene.start_directly(revision, 1, Utc::now()).await;
        assert_start_accepted("d. its twin, offered 1", &offered, revision, 2);

        // e. A record bound to a leased claim, read at the lease's end. Twin:
        // the same input read while the lease runs.
        let mut scene = Scene::new("lapsed lease, directly").await;
        scene.claim(scene.target.clone(), Some(3600)).await;
        scene.mark_at(scene.claimed_at()).await;
        let revision = scene.item.revision;
        let lease_end = scene
            .item
            .claim
            .as_ref()
            .expect("claim")
            .lease_expires_at
            .expect("lease end");
        let lapsed = scene.start_directly(revision, 0, lease_end).await;
        assert_machine_refused("e. bound, the lease lapsed", &lapsed);
        let live = scene
            .start_directly(revision, 0, scene.claimed_at() + Duration::seconds(1))
            .await;
        assert_start_accepted("e. its twin, the lease running", &live, revision, 1);

        // f. A binding that is not Active (superseded). Twin: the same record
        // on the binding while it is Active. A phase with no start arm at all
        // may answer that no transition matches; either way the machine
        // refuses.
        let mut scene = Scene::new("not active, directly").await;
        scene.mark_at(Utc::now()).await;
        let active = scene
            .start_directly(scene.item.revision, 0, Utc::now())
            .await;
        assert_start_accepted(
            "f. its twin, the Active binding",
            &active,
            scene.item.revision,
            1,
        );
        let reassigned = scene
            .service
            .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                binding_id: scene.binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: scene.binding_revision(),
                target: GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::new(),
                },
                principal: "operator".to_string(),
                reason: "the row supersedes the binding".to_string(),
            })
            .await
            .expect("reassign");
        scene.binding = reassigned.previous;
        scene.item = scene
            .service
            .get(None, None, scene.item.id.clone())
            .await
            .expect("item");
        let superseded = scene
            .start_directly(scene.item.revision, 0, Utc::now())
            .await;
        assert!(
            matches!(
                superseded,
                Err(WeighingRefusal::GuardRejected { .. }
                    | WeighingRefusal::NoMatchingTransition { .. })
            ),
            "f. a binding that is not Active: expected the machine's refusal, got {superseded:?}"
        );

        // g. A binding with no record. Twin: the same input after a mark.
        let scene = Scene::new("no record, directly").await;
        let revision = scene.item.revision;
        let unrecorded = scene.start_directly(revision, 0, Utc::now()).await;
        assert_machine_refused("g. no record", &unrecorded);
        scene.mark_at(Utc::now()).await;
        let marked = scene.start_directly(revision, 0, Utc::now()).await;
        assert_start_accepted("g. its twin, after a mark", &marked, revision, 1);

        // h. A record weighed at the item's current revision: up to date,
        // nothing is owed. Twin: the item moves, and the item's revision and
        // the projection move together with it.
        let mut scene = Scene::new("up to date, directly").await;
        scene.mark_at(Utc::now()).await;
        let first_revision = scene.item.revision;
        scene.decide_at(first_revision, 0, Utc::now()).await;
        scene.complete(first_revision, 0).await.expect("completion");
        let settled = scene.start_directly(first_revision, 1, Utc::now()).await;
        assert_machine_refused("h. weighed at the item's revision", &settled);
        scene.move_item().await;
        let moved = scene
            .start_directly(scene.item.revision, 1, Utc::now())
            .await;
        assert_start_accepted(
            "h. its twin, after the item moved",
            &moved,
            scene.item.revision,
            2,
        );
    }

    /// DIRECT, THE MARK. The mark input sent straight to the machine: it
    /// reopens nothing. A started record and a record weighed at the item's
    /// unchanged revision are refused; once the item has moved the same mark
    /// is accepted, and a binding with no record is marked as before.
    #[tokio::test]
    async fn attention_mark_is_refused_by_the_machine_on_a_started_or_up_to_date_record() {
        // m4. No record: the mark brings it into being.
        let mut scene = Scene::new("the mark, directly").await;
        let fresh = scene.mark_directly(Utc::now()).await;
        assert!(
            matches!(
                fresh,
                Ok(AttentionWeighing {
                    record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                    weighed_item_revision: 0,
                    starts: 0,
                    ..
                })
            ),
            "m4. no record: expected the mark to be accepted, got {fresh:?}"
        );
        scene.mark_at(Utc::now()).await;

        // m1. A started record: the mark is refused and the record stays.
        let revision = scene.item.revision;
        scene.decide_at(revision, 0, Utc::now()).await;
        let started = scene.weighing().await;
        assert_eq!(
            started.record,
            attention_dsl::AttentionWeighingRecord::Started
        );
        let on_started = scene.mark_directly(Utc::now()).await;
        assert_machine_refused("m1. a mark on a started record", &on_started);
        assert_eq!(scene.weighing().await, started);

        // m2. A record weighed at the item's unchanged revision: refused,
        // straight to the machine and through the store.
        let weighed = scene.complete(revision, 0).await.expect("completion");
        let unchanged = scene.mark_directly(Utc::now()).await;
        assert_machine_refused("m2. a mark at an unchanged revision", &unchanged);
        let through_the_store = scene.try_mark_at(Utc::now()).await;
        assert!(
            matches!(through_the_store, Err(WorkGraphError::InvalidTransition(_))),
            "m2. expected the store's mark to be refused, got {through_the_store:?}"
        );
        assert_eq!(scene.weighing().await, weighed);

        // m3. Its twin: the item moves, and the same mark is accepted. The
        // count is kept, and one start at the new revision then starts.
        scene.move_item().await;
        let moved = scene.mark_directly(Utc::now()).await;
        assert!(
            matches!(
                moved,
                Ok(AttentionWeighing {
                    record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                    weighed_item_revision: 0,
                    starts: 1,
                    ..
                })
            ),
            "m3. after the item moved: expected the mark to be accepted, got {moved:?}"
        );
        let marked = scene.mark_at(Utc::now()).await;
        assert_eq!(
            marked,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                weighed_item_revision: 0,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
            }
        );
        let next = scene.decide_at(scene.item.revision, 1, Utc::now()).await;
        assert_eq!(next, AttentionTurnStartDecision::Started { starts: 2 });
    }
}
