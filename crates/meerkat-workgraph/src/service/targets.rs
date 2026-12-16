//! The service's verbs for a work item's targets ([`WorkItemTargets`]).
//!
//! They stand beside the released verbs and leave them as they are:
//! `create`, `create_idempotent`, `create_goal` and `update` mean "no
//! target" and "keep the targets the item has". The verbs here take the
//! released request with the targets beside it and commit both in one store
//! write, and the readers answer an item together with its targets.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;

use super::{
    WorkGraphService, classify_existing_admission, item_admission_request_digest,
    reject_reserved_evidence_refs, validate_completion_policy,
};
use crate::WorkGraphError;
use crate::machine::WorkGraphMachine;
use crate::machines::workgraph_lifecycle as wg_dsl;
use crate::store::{WorkGraphAdmissionFence, WorkItemAdmissionInsert};
use crate::targets::{
    CreateWorkItemWithTargets, WorkGoalView, WorkGraphItemViewsResponse, WorkGraphSnapshotView,
    WorkItemTargets, WorkItemTargetsUpdate, WorkItemView,
};
use crate::types::{
    CreateWorkItemRequest, GoalCreateRequest, GoalStatusRequest, ReadyWorkFilter,
    UpdateWorkItemRequest, WorkAdmissionKey, WorkAdmissionOutcome, WorkAttentionBinding,
    WorkAttentionBindingId, WorkAttentionStatus, WorkGraphEvent, WorkGraphEventKind,
    WorkGraphSnapshotFilter, WorkItem, WorkItemFilter, WorkItemId, WorkItemRef, WorkNamespace,
};

/// Whether an item read also answers the targets of its items, from the same
/// store read ([`crate::WorkGraphStore::get_item_with_targets`] and the
/// three reads beside it). The released verbs leave them unread; the views
/// below ask for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ItemTargetsRead {
    Unread,
    WithItems,
}

/// The targets one store read answered beside its items, by item, so that
/// they follow each item through the service's order and its cut.
#[derive(Default)]
pub(super) struct ReadTargets(BTreeMap<(String, WorkNamespace, WorkItemId), WorkItemTargets>);

impl ReadTargets {
    /// `targets` as a store read answered them: one per item of `items`, in
    /// the items' order.
    pub(super) fn beside(items: &[WorkItem], targets: Vec<WorkItemTargets>) -> Self {
        Self(
            items
                .iter()
                .zip(targets)
                .filter(|(_, targets)| !targets.is_none())
                .map(|(item, targets)| (Self::key(item), targets))
                .collect(),
        )
    }

    /// The targets of each item, in the order given. No read answered any:
    /// no entry, which every reader of the list takes as no target.
    pub(super) fn of(&self, items: &[WorkItem]) -> Vec<WorkItemTargets> {
        if self.0.is_empty() {
            return Vec::new();
        }
        items
            .iter()
            .map(|item| self.0.get(&Self::key(item)).cloned().unwrap_or_default())
            .collect()
    }

    fn key(item: &WorkItem) -> (String, WorkNamespace, WorkItemId) {
        (
            item.realm_id.clone(),
            item.namespace.clone(),
            item.id.clone(),
        )
    }
}

/// What a reader an audience could hide something from is judged over in
/// one read of a namespace, with the targets that read answered: the
/// read's items and parent edges and, where the targets were not read with
/// the items at once, the items and parent edges of a read made after the
/// targets were read.
pub(super) struct JudgedRead {
    pub(super) items: Vec<WorkItem>,
    pub(super) edges: Vec<crate::types::WorkEdge>,
    pub(super) targets: ReadTargets,
    pub(super) later: Option<(Vec<WorkItem>, Vec<crate::types::WorkEdge>)>,
}

/// One reader's judgment of the rows of a read: over the read's own items
/// and parent edges and, where the read has a later one, over that read's
/// too. A read has a later one where what it answers is not of one moment
/// with what the reader is judged by: targets not read with the items at
/// once, or bindings read after the namespace was observed. A row is the
/// reader's when each of them gives it: an item hidden before the rest was
/// read is not given by the later read, and one shown after its rows were
/// read is not given by the earlier one.
pub(super) struct RowsJudgment<'a> {
    on_the_read: crate::audience::AudienceIndex<'a>,
    on_a_later_read: Option<crate::audience::AudienceIndex<'a>>,
}

impl<'a> RowsJudgment<'a> {
    pub(super) fn new(
        grant: &'a crate::WorkGraphAudienceGrant,
        items: &'a [WorkItem],
        edges: &'a [crate::types::WorkEdge],
        later: Option<&'a (Vec<WorkItem>, Vec<crate::types::WorkEdge>)>,
    ) -> Self {
        Self {
            on_the_read: crate::audience::AudienceIndex::new(grant, items, edges),
            on_a_later_read: later
                .map(|(items, edges)| crate::audience::AudienceIndex::new(grant, items, edges)),
        }
    }

    pub(super) fn reads(&self, id: &WorkItemId) -> bool {
        self.on_the_read.reads(id)
            && self
                .on_a_later_read
                .as_ref()
                .is_none_or(|later| later.reads(id))
    }
}

impl WorkGraphService {
    /// The targets of each item, in the order given. One store read answers
    /// all of them (a second, of the items that hold a target, for a reader
    /// a named audience could hide something from). An item without a
    /// target, and every item of a store that keeps none, answers none.
    ///
    /// The items are ones the caller already holds, from a write's answer or
    /// an earlier read, and their targets are read now: an item whose target
    /// was set or cleared since is answered with the target it has at this
    /// read. The reads that answer an item and its targets from one store
    /// read are [`Self::get_view`], [`Self::goal_status_view`],
    /// [`Self::list_page_views`], [`Self::ready_page_views`] and
    /// [`Self::snapshot_views`].
    ///
    /// An item value is the caller's word, not a read. A reader a named
    /// audience could hide something from is answered the targets of the
    /// items it is given, and the store decides that from each item's id,
    /// never from the value handed in, before the read that is answered
    /// and again after it: an item it is not given at either answers no
    /// target, as an item the store does not hold does. Decided only
    /// afterwards, an item given another target and then shown inside that
    /// window would be answered the target it held hidden.
    pub async fn item_targets(
        &self,
        items: &[WorkItem],
    ) -> Result<Vec<WorkItemTargets>, WorkGraphError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let ref_of = |item: &WorkItem| WorkItemRef {
            realm_id: item.realm_id.clone(),
            namespace: item.namespace.clone(),
            item_id: item.id.clone(),
        };
        let refs: Vec<WorkItemRef> = items.iter().map(ref_of).collect();
        let mut targets = self.store.read_item_targets(&refs).await?;
        targets.resize_with(items.len(), WorkItemTargets::none);
        if self.reader_grant().reads_every_audience() {
            return Ok(targets);
        }
        // Asked after the read of the targets: a realm and namespace that
        // never held an audience hides nothing, and what was read is the
        // answer. An item value of another realm or namespace is not
        // cleared by it.
        if items
            .iter()
            .all(|item| self.serves_the_scope_of(&item.realm_id, &item.namespace))
            && self.store_never_held_an_audience().await?
        {
            return Ok(targets);
        }
        // Only an item that has a target is judged: one with none answers
        // none either way and costs no read. For those that have one this
        // first read says no more than that. Each is judged, the targets of
        // the items the reader is given are read again, and each of those
        // is judged again: what is answered is of that second read.
        let mut given: Vec<(usize, &WorkItem)> = Vec::new();
        for (at, (item, held)) in items.iter().zip(targets.iter_mut()).enumerate() {
            if held.is_none() {
                continue;
            }
            *held = WorkItemTargets::none();
            if self
                .reader_is_given_id(&item.realm_id, &item.namespace, &item.id)
                .await?
            {
                given.push((at, item));
            }
        }
        if given.is_empty() {
            return Ok(targets);
        }
        let refs: Vec<WorkItemRef> = given.iter().map(|(_, item)| ref_of(item)).collect();
        let mut read = self.store.read_item_targets(&refs).await?;
        read.resize_with(given.len(), WorkItemTargets::none);
        for ((at, item), held) in given.into_iter().zip(read) {
            if !held.is_none()
                && self
                    .reader_is_given_id(&item.realm_id, &item.namespace, &item.id)
                    .await?
                && let Some(answered) = targets.get_mut(at)
            {
                *answered = held;
            }
        }
        Ok(targets)
    }

    /// `item`, which the caller already holds, with the targets it has now;
    /// see [`Self::item_targets`]. This is how a write that is no create and
    /// no update answers its item: the item as the write left it, with its
    /// targets read after the write, and judged for the caller around that
    /// read. A create and an update answer from their own write and do not
    /// come here.
    pub async fn item_view(&self, item: WorkItem) -> Result<WorkItemView, WorkGraphError> {
        let targets = self
            .item_targets(std::slice::from_ref(&item))
            .await?
            .pop()
            .unwrap_or_default();
        Ok(WorkItemView::new(item, targets))
    }

    /// Each item, which the caller already holds, with the targets it has
    /// now, in the order given; see [`Self::item_targets`].
    pub async fn item_views(
        &self,
        items: Vec<WorkItem>,
    ) -> Result<Vec<WorkItemView>, WorkGraphError> {
        let targets = self.item_targets(&items).await?;
        Ok(items
            .into_iter()
            .zip(targets)
            .map(|(item, targets)| WorkItemView::new(item, targets))
            .collect())
    }

    /// [`Self::get`] with the item's targets, from the same store read.
    pub async fn get_view(
        &self,
        realm_id: Option<String>,
        namespace: Option<WorkNamespace>,
        id: WorkItemId,
    ) -> Result<WorkItemView, WorkGraphError> {
        let (item, targets) = self
            .read_item(realm_id, namespace, id, ItemTargetsRead::WithItems)
            .await?;
        Ok(WorkItemView::new(item, targets))
    }

    /// A goal verb's item, which the caller already holds, with the targets
    /// it has now, and its attention binding; see [`Self::item_targets`].
    pub async fn goal_view(
        &self,
        item: WorkItem,
        attention: WorkAttentionBinding,
    ) -> Result<WorkGoalView, WorkGraphError> {
        Ok(WorkGoalView::new(self.item_view(item).await?, attention))
    }

    /// [`Self::goal_status`] with the item's targets, from the same store
    /// read as the item.
    pub async fn goal_status_view(
        &self,
        request: GoalStatusRequest,
    ) -> Result<WorkGoalView, WorkGraphError> {
        let (status, targets) = self
            .read_goal_status(request, ItemTargetsRead::WithItems)
            .await?;
        Ok(WorkGoalView::new(
            WorkItemView::new(status.item, targets),
            status.attention,
        ))
    }

    /// [`Self::list_page`] with each item's targets, from the same store
    /// read.
    pub async fn list_page_views(
        &self,
        filter: WorkItemFilter,
    ) -> Result<WorkGraphItemViewsResponse, WorkGraphError> {
        let (page, targets) = self
            .read_list_page(filter, ItemTargetsRead::WithItems)
            .await?;
        Ok(WorkGraphItemViewsResponse::new(page, targets))
    }

    /// [`Self::ready_page`] with each item's targets, from the same
    /// namespace observation.
    pub async fn ready_page_views(
        &self,
        filter: ReadyWorkFilter,
    ) -> Result<WorkGraphItemViewsResponse, WorkGraphError> {
        let (page, targets) = self
            .read_ready_page(filter, ItemTargetsRead::WithItems)
            .await?;
        Ok(WorkGraphItemViewsResponse::new(page, targets))
    }

    /// [`Self::snapshot`] with each item's targets, from the same namespace
    /// observation.
    pub async fn snapshot_views(
        &self,
        filter: WorkGraphSnapshotFilter,
    ) -> Result<WorkGraphSnapshotView, WorkGraphError> {
        let (snapshot, targets) = self
            .read_snapshot(filter, ItemTargetsRead::WithItems)
            .await?;
        Ok(WorkGraphSnapshotView::new(snapshot, targets))
    }

    /// [`Self::create`] with the targets the new item starts with.
    ///
    /// The item, its event and its targets are one store write: no read sees
    /// the item without them. With no target this is `create`. A store that
    /// keeps no targets refuses a target with its unsupported-backend
    /// refusal and creates nothing.
    pub async fn create_with_targets(
        &self,
        request: CreateWorkItemRequest,
        targets: WorkItemTargets,
    ) -> Result<WorkItemView, WorkGraphError> {
        if targets.is_none() {
            return self
                .create(request)
                .await
                .map(WorkItemView::without_targets);
        }
        let now = self.store.get_store_time_utc().await?;
        validate_completion_policy(&request.completion_policy)?;
        match WorkGraphMachine::classify_create_completion_policy_admission(
            &request.completion_policy,
        )? {
            wg_dsl::WorkCreateCompletionPolicyAdmissionKind::Admitted => {}
            wg_dsl::WorkCreateCompletionPolicyAdmissionKind::DeniedNonSelfAttest => {
                return Err(WorkGraphError::InvalidInput(
                    "non-goal work items must use self_attest completion policy".to_string(),
                ));
            }
        }
        reject_reserved_evidence_refs(&request.evidence_refs)?;
        let (realm_id, namespace) =
            self.scope(request.realm_id.clone(), request.namespace.clone())?;
        let (item, event) = WorkGraphMachine::create_item(request, realm_id, namespace, now)?;
        self.unit(|service| async move {
            let item = service
                .store
                .insert_item_with_targets(item, event, targets.clone())
                .await?;
            service.notify_item(&item);
            Ok(WorkItemView::new(item, targets))
        })
        .await
    }

    /// [`Self::create_idempotent`] with the targets the new item starts with.
    ///
    /// The targets are part of the admitted request: the same key with the
    /// same request and other targets (changed, added or removed) is a
    /// [`WorkAdmissionOutcome::Conflict`] and writes nothing. With no target
    /// the admission identity is exactly `create_idempotent`'s.
    pub async fn create_idempotent_with_targets(
        &self,
        admission_key: WorkAdmissionKey,
        request: CreateWorkItemRequest,
        targets: WorkItemTargets,
    ) -> Result<WorkAdmissionOutcome, WorkGraphError> {
        self.admit_idempotent_with_targets(admission_key, request, targets, None)
            .await
    }

    /// [`Self::create_idempotent_with_fence`] with the targets the new item
    /// starts with; see [`Self::create_idempotent_with_targets`].
    pub async fn create_idempotent_with_targets_and_fence(
        &self,
        admission_key: WorkAdmissionKey,
        request: CreateWorkItemRequest,
        targets: WorkItemTargets,
        fence: Arc<dyn WorkGraphAdmissionFence>,
    ) -> Result<WorkAdmissionOutcome, WorkGraphError> {
        self.admit_idempotent_with_targets(admission_key, request, targets, Some(fence))
            .await
    }

    async fn admit_idempotent_with_targets(
        &self,
        admission_key: WorkAdmissionKey,
        request: CreateWorkItemRequest,
        targets: WorkItemTargets,
        fence: Option<Arc<dyn WorkGraphAdmissionFence>>,
    ) -> Result<WorkAdmissionOutcome, WorkGraphError> {
        if targets.is_none() {
            return match fence {
                Some(fence) => {
                    self.create_idempotent_with_fence(admission_key, request, fence)
                        .await
                }
                None => self.create_idempotent(admission_key, request).await,
            };
        }
        let (realm_id, namespace, scoped, _) = self.scoped_admission_request(request)?;
        let request_digest = item_admission_digest_with_targets(&scoped, &targets)?;
        let now = self.store.get_store_time_utc().await?;
        let (item, event, admission) = WorkGraphMachine::create_item_with_admission(
            scoped,
            realm_id,
            namespace,
            now,
            Some((&admission_key, request_digest.as_str())),
        )?;
        let fenced = fence.is_some();
        // The insert and the notice of an item it made are one unit. What is
        // read of an item the key had admitted before stays this caller's.
        let inserted = self
            .unit(|service| async move {
                let inserted = service
                    .store
                    .insert_item_admitted_with_targets(item, event, admission, fence, targets)
                    .await?;
                if let WorkItemAdmissionInsert::Inserted(item) = &inserted {
                    service.notify_item(item);
                }
                Ok::<_, WorkGraphError>(inserted)
            })
            .await?;
        match inserted {
            WorkItemAdmissionInsert::Inserted(item) => Ok(WorkAdmissionOutcome::Created(item)),
            WorkItemAdmissionInsert::Existing {
                item: existing,
                admission: existing_admission,
            } => {
                // As the keyed create without a target answers it: the key
                // is taken by an item this caller is not given. Nothing was
                // created, and neither the item nor its id is answered; the
                // caller learns only that the key it named is not free.
                let Some(existing) = self.existing_item_as_given(existing, fenced).await? else {
                    return Err(WorkGraphError::Conflict(format!(
                        "work item admission key `{admission_key}` is already used"
                    )));
                };
                classify_existing_admission(
                    existing,
                    &existing_admission,
                    admission_key,
                    &request_digest,
                )
            }
        }
    }

    /// [`Self::create_goal`] with the targets the goal's item starts with, in
    /// the same store write as the item and its attention binding. With no
    /// target this is `create_goal`.
    ///
    /// A value the host bound to a caller ([`Self::for_caller`]) states who
    /// made the binding
    /// ([`crate::WorkGraphStore::insert_goal_with_targets_created_by`]): in
    /// a store that keeps the attention weighing ledger, a binding that
    /// pursues its item and was made by another than its target owes its
    /// first turn at once. With no target the goal is `create_goal`'s,
    /// which states its creator in the same way.
    pub async fn create_goal_with_targets(
        &self,
        request: GoalCreateRequest,
        targets: WorkItemTargets,
    ) -> Result<WorkGoalView, WorkGraphError> {
        self.create_goal_with_targets_as(request, targets, false)
            .await
    }

    /// [`Self::recreate_goal`] with the targets the goal's item starts with,
    /// in the same store write as the item and its attention binding
    /// ([`crate::WorkGraphStore::insert_goal_with_targets_recreated`]). With
    /// no target this is `recreate_goal`. Where the store keeps an attention
    /// weighing ledger the new binding's first record is unresolved, as for
    /// every re-creation, and no creator is stated for it.
    pub async fn recreate_goal_with_targets(
        &self,
        request: GoalCreateRequest,
        targets: WorkItemTargets,
    ) -> Result<WorkGoalView, WorkGraphError> {
        self.create_goal_with_targets_as(request, targets, true)
            .await
    }

    async fn create_goal_with_targets_as(
        &self,
        request: GoalCreateRequest,
        targets: WorkItemTargets,
        recreated: bool,
    ) -> Result<WorkGoalView, WorkGraphError> {
        if targets.is_none() {
            let created = if recreated {
                self.recreate_goal(request).await?
            } else {
                self.create_goal(request).await?
            };
            return Ok(WorkGoalView::new(
                WorkItemView::without_targets(created.item),
                created.attention,
            ));
        }
        let now = self.store.get_store_time_utc().await?;
        validate_completion_policy(&request.completion_policy)?;
        let (realm_id, namespace) =
            self.scope(request.realm_id.clone(), request.namespace.clone())?;
        self.validate_attention_target_realm(&request.target, &realm_id)
            .await?;
        let create_request = CreateWorkItemRequest {
            realm_id: Some(realm_id.clone()),
            namespace: Some(namespace.clone()),
            title: request.title,
            description: request.description,
            completion_policy: request.completion_policy,
            failed_child_join_policy: request.failed_child_join_policy,
            cancelled_child_join_policy: request.cancelled_child_join_policy,
            priority: request.priority,
            labels: request.labels,
            due_at: request.due_at,
            not_before: request.not_before,
            snoozed_until: request.snoozed_until,
            external_refs: request.external_refs,
            evidence_refs: request.evidence_refs,
            status: request.status,
        };
        let (item, item_event) = WorkGraphMachine::create_item(
            create_request,
            realm_id.clone(),
            namespace.clone(),
            now,
        )?;
        let attention = WorkAttentionBinding {
            binding_id: WorkAttentionBindingId::generated(),
            work_ref: WorkItemRef {
                realm_id: realm_id.clone(),
                namespace: namespace.clone(),
                item_id: item.id.clone(),
            },
            target: request.target.to_attention_target(),
            mode: request.mode,
            status: WorkAttentionStatus::Active,
            machine_state: Default::default(),
            delegated_authority: request.delegated_authority,
            projection_policy: request.projection_policy,
            created_at: now,
            updated_at: now,
        };
        let attention_event = WorkGraphEvent::graph(
            realm_id,
            namespace,
            WorkGraphEventKind::AttentionCreated,
            now,
            json!({ "attention": attention }),
        );
        // Who makes the binding is read before the write. A re-creation is
        // unresolved whoever makes it: no creator is stated for it.
        let creator = if recreated {
            None
        } else {
            self.binding_creator(&attention.target, None).await
        };
        self.unit(move |service| async move {
            let (item, attention) = if recreated {
                service
                    .store
                    .insert_goal_with_targets_recreated(
                        item,
                        item_event,
                        attention,
                        attention_event,
                        targets.clone(),
                    )
                    .await?
            } else {
                match creator {
                    Some(creator) => {
                        service
                            .store
                            .insert_goal_with_targets_created_by(
                                item,
                                item_event,
                                attention,
                                attention_event,
                                targets.clone(),
                                creator,
                            )
                            .await?
                    }
                    None => {
                        service
                            .store
                            .insert_goal_with_targets(
                                item,
                                item_event,
                                attention,
                                attention_event,
                                targets.clone(),
                            )
                            .await?
                    }
                }
            };
            service.notify_item(&item);
            service.notify_binding(&attention);
            Ok(WorkGoalView::new(
                WorkItemView::new(item, targets),
                attention,
            ))
        })
        .await
    }

    /// [`Self::update`] that also applies `targets` to the item's targets.
    ///
    /// The item and its targets are one store write under the item's
    /// revision check. A terminal item takes no update, so it refuses a set
    /// and a clear as it refuses every other member, and nothing is written;
    /// an item that became terminal after it was read fails the revision
    /// check inside the same write.
    ///
    /// The answer is taken from that write: the item and the targets it
    /// then has. With every target kept it writes what `update` writes,
    /// with the same refusals, and leaves the targets as they were; nothing
    /// is read after the commit, so a write that happened is never answered
    /// as a failure of a later read. A store that keeps no targets has none
    /// to answer: with every target kept this is `update` there, answered
    /// with the item alone.
    ///
    /// A value the host bound to a caller ([`Self::for_caller`]) names that
    /// caller as the writer of a set, a clear and a keep that reaches the
    /// store, so the write and what it owes the attention weighing ledger
    /// are one store write
    /// ([`crate::WorkGraphStore::update_item_with_targets_cas_written_by`]):
    /// a keep writes the item's next revision and carries that write's
    /// mark. On a store that keeps no targets a keep is `update`'s write,
    /// which names its writer in the same way.
    pub async fn update_with_targets(
        &self,
        request: UpdateWorkItemRequest,
        targets: WorkItemTargetsUpdate,
    ) -> Result<WorkItemView, WorkGraphError> {
        if targets.is_keep() && !self.store.keeps_item_targets() {
            // Such a store refuses the write that carries targets, and
            // reads none: the released update, and no target to answer.
            let item = self.update(request).await?;
            return Ok(WorkItemView::without_targets(item));
        }
        let now = self.store.get_store_time_utc().await?;
        let item = self
            .get(
                request.realm_id.clone(),
                request.namespace.clone(),
                request.id.clone(),
            )
            .await?;
        if let Some(requested) = request.completion_policy.as_ref() {
            match WorkGraphMachine::classify_completion_policy_mutation_admission(&item, requested)?
            {
                crate::machine::WorkCompletionPolicyMutationAdmissionKind::Admitted => {}
                crate::machine::WorkCompletionPolicyMutationAdmissionKind::Denied => {
                    return Err(WorkGraphError::InvalidInput(format!(
                        "completion policy for work item {} cannot be changed by update",
                        item.id
                    )));
                }
            }
        }
        let expected_previous_revision = item.revision;
        let written_by = self
            .item_write_mark(&item.realm_id, &item.namespace, &item.id, now)
            .await;
        let (item, event) = WorkGraphMachine::update_item(item, request, now)?;
        self.commit_item_targets(item, expected_previous_revision, event, targets, written_by)
            .await
    }

    /// Record the ordinary manual block and its instructions in a single
    /// revision. A timed wait instead uses an update with a snooze deadline.
    pub async fn block_with_note(
        &self,
        realm_id: Option<String>,
        namespace: Option<crate::WorkNamespace>,
        id: crate::WorkItemId,
        expected_revision: u64,
        note: crate::WorkWaitNote,
    ) -> Result<WorkItemView, WorkGraphError> {
        let now = self.store.get_store_time_utc().await?;
        let item = self.get(realm_id, namespace, id).await?;
        let written_by = self
            .item_write_mark(&item.realm_id, &item.namespace, &item.id, now)
            .await;
        let (item, event) = WorkGraphMachine::block_item(item, expected_revision, now)?;
        let mut targets = WorkItemTargetsUpdate::keep();
        targets.wait_note = Some(crate::WorkWaitNoteUpdate::Set { value: note });
        self.commit_item_targets(item, expected_revision, event, targets, written_by)
            .await
    }

    async fn commit_item_targets(
        &self,
        item: crate::WorkItem,
        expected_previous_revision: u64,
        event: crate::WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
        written_by: Option<crate::store::AttentionItemWriteMark>,
    ) -> Result<WorkItemView, WorkGraphError> {
        self.unit(move |service| async move {
            let (item, targets) = match written_by {
                Some(written_by) => {
                    let (realm_id, namespace) = (item.realm_id.clone(), item.namespace.clone());
                    let written = service
                        .store
                        .update_item_with_targets_cas_written_by(
                            item,
                            expected_previous_revision,
                            event,
                            targets,
                            written_by,
                        )
                        .await;
                    service
                        .answer_of_a_marked_write(&realm_id, &namespace, written)
                        .await?
                }
                None => {
                    service
                        .store
                        .update_item_with_targets_cas(
                            item,
                            expected_previous_revision,
                            event,
                            targets,
                        )
                        .await?
                }
            };
            service.notify_item(&item);
            Ok(WorkItemView::new(item, targets))
        })
        .await
    }
}

/// The admission digest of a keyed create that carries targets: the digest
/// of the scope-resolved request with the targets beside it, under the same
/// domain as [`item_admission_request_digest`]. With no target it is that
/// digest itself.
fn item_admission_digest_with_targets(
    scoped: &CreateWorkItemRequest,
    targets: &WorkItemTargets,
) -> Result<String, WorkGraphError> {
    use sha2::{Digest, Sha256};
    if targets.is_none() {
        return item_admission_request_digest(scoped);
    }
    let encoded = serde_json::to_vec(&CreateWorkItemWithTargets::new(
        scoped.clone(),
        targets.clone(),
    ))
    .map_err(|err| {
        WorkGraphError::InvalidInput(format!(
            "work item admission request is not encodable: {err}"
        ))
    })?;
    let mut hasher = Sha256::new();
    hasher.update(b"meerkat-workgraph.item-admission.v1\0");
    hasher.update(&encoded);
    Ok(format!("sha256:{:x}", hasher.finalize()))
}
