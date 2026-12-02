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
use crate::store::{
    AttentionBindingCreator, AttentionItemWriteMark, AttentionWriteAttribution, AttentionWriter,
    WorkGraphAdmissionFence, WorkItemAdmissionInsert, the_writers_sessions,
};
use crate::targets::{
    CreateWorkItemWithTargets, WorkGoalView, WorkGraphItemViewsResponse, WorkGraphSnapshotView,
    WorkItemTargets, WorkItemTargetsUpdate, WorkItemView,
};
use crate::types::{
    AttentionListRequest, CreateWorkItemRequest, GoalCreateRequest, GoalStatusRequest,
    ReadyWorkFilter, UpdateWorkItemRequest, WorkAdmissionKey, WorkAdmissionOutcome,
    WorkAttentionBinding, WorkAttentionBindingId, WorkAttentionStatus, WorkAttentionTarget,
    WorkGraphEvent, WorkGraphEventKind, WorkGraphSnapshotFilter, WorkItem, WorkItemFilter,
    WorkItemId, WorkItemRef, WorkNamespace, WorkOwnerKey, WorkOwnerKind,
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

impl WorkGraphService {
    /// The targets of each item, in the order given. One store read answers
    /// all of them. An item without a target, and every item of a store that
    /// keeps none, answers none.
    ///
    /// The items are ones the caller already holds, from a write's answer or
    /// an earlier read, and their targets are read now: an item whose target
    /// was set or cleared since is answered with the target it has at this
    /// read. The reads that answer an item and its targets from one store
    /// read are [`Self::get_view`], [`Self::goal_status_view`],
    /// [`Self::list_page_views`], [`Self::ready_page_views`] and
    /// [`Self::snapshot_views`].
    pub async fn item_targets(
        &self,
        items: &[WorkItem],
    ) -> Result<Vec<WorkItemTargets>, WorkGraphError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let refs: Vec<WorkItemRef> = items
            .iter()
            .map(|item| WorkItemRef {
                realm_id: item.realm_id.clone(),
                namespace: item.namespace.clone(),
                item_id: item.id.clone(),
            })
            .collect();
        let mut targets = self.store.read_item_targets(&refs).await?;
        targets.resize_with(items.len(), WorkItemTargets::none);
        Ok(targets)
    }

    /// `item`, which the caller already holds, with the targets it has now;
    /// see [`Self::item_targets`]. This is how a write that names no target
    /// answers its item: the item as the write left it, with its targets
    /// read after the write.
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
        let item = self
            .store
            .insert_item_with_targets(item, event, targets.clone())
            .await?;
        Ok(WorkItemView::new(item, targets))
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
        let inserted = self
            .store
            .insert_item_admitted_with_targets(item, event, admission, fence, targets)
            .await?;
        match inserted {
            WorkItemAdmissionInsert::Inserted(item) => Ok(WorkAdmissionOutcome::Created(item)),
            WorkItemAdmissionInsert::Existing {
                item: existing,
                admission: existing_admission,
            } => classify_existing_admission(
                existing,
                &existing_admission,
                admission_key,
                &request_digest,
            ),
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
    /// first turn at once. With no target the goal is `create_goal`'s and
    /// states no creator.
    pub async fn create_goal_with_targets(
        &self,
        request: GoalCreateRequest,
        targets: WorkItemTargets,
    ) -> Result<WorkGoalView, WorkGraphError> {
        if targets.is_none() {
            let created = self.create_goal(request).await?;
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
        let (item, attention) = match self.targets_goal_creator(&attention.target).await {
            Some(creator) => {
                self.store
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
                self.store
                    .insert_goal_with_targets(
                        item,
                        item_event,
                        attention,
                        attention_event,
                        targets.clone(),
                    )
                    .await?
            }
        };
        Ok(WorkGoalView::new(
            WorkItemView::new(item, targets),
            attention,
        ))
    }

    /// [`Self::update`] that also applies `targets` to the item's targets.
    ///
    /// The item and its targets are one store write under the item's
    /// revision check. A terminal item takes no update, so it refuses a set
    /// and a clear as it refuses every other member, and nothing is written;
    /// an item that became terminal after it was read fails the revision
    /// check inside the same write. With every target kept this is `update`.
    ///
    /// A value the host bound to a caller ([`Self::for_caller`]) names that
    /// caller as the writer of a set or a clear, so the write and what it
    /// owes the attention weighing ledger are one store write
    /// ([`crate::WorkGraphStore::update_item_with_targets_cas_written_by`]).
    /// With every target kept the write is `update`'s and names nobody.
    pub async fn update_with_targets(
        &self,
        request: UpdateWorkItemRequest,
        targets: WorkItemTargetsUpdate,
    ) -> Result<WorkItemView, WorkGraphError> {
        if targets.is_keep() {
            let item = self.update(request).await?;
            return self.item_view(item).await;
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
        let written_by = self.targets_write_mark(&item, now).await;
        let (item, event) = WorkGraphMachine::update_item(item, request, now)?;
        let (item, targets) = match written_by {
            Some(written_by) => {
                self.store
                    .update_item_with_targets_cas_written_by(
                        item,
                        expected_previous_revision,
                        event,
                        targets,
                        written_by,
                    )
                    .await?
            }
            None => {
                self.store
                    .update_item_with_targets_cas(item, expected_previous_revision, event, targets)
                    .await?
            }
        };
        Ok(WorkItemView::new(item, targets))
    }

    /// What a targets write of this service value carries for the attention
    /// weighing ledger, when the host bound the value to a caller
    /// ([`Self::for_caller`]): that caller as the writer, read at `now`,
    /// with the sessions the host says are the caller's own, so that a
    /// binding which names one of them is the writer's own record. A
    /// member's or a session's key names a member; a person's principal
    /// names the host's operator by that principal. `None` for a value
    /// bound to nobody: such a write names nobody and goes through the
    /// store's method without the suffix, as it did before.
    ///
    /// Nothing here refuses the write: what the host cannot say is left
    /// out ([`Self::sessions_the_host_says_are`]).
    async fn targets_write_mark(
        &self,
        item: &WorkItem,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Option<AttentionItemWriteMark> {
        let caller = self.caller()?;
        let writer = match caller.kind {
            WorkOwnerKind::Principal => AttentionWriter::HostOperator {
                principal: caller.id.clone(),
            },
            WorkOwnerKind::Agent
            | WorkOwnerKind::Session
            | WorkOwnerKind::Mob
            | WorkOwnerKind::Label => AttentionWriter::Member(caller.clone()),
        };
        let mark = AttentionItemWriteMark::new(
            AttentionWriteAttribution::AnotherThanAPursuer { writer },
            now,
        );
        let sessions = self.sessions_the_host_says_are(caller, item).await;
        Some(mark.with_the_writers_sessions(sessions))
    }

    /// The sessions the host's resolver answers with `caller`'s key, among
    /// the sessions that the bindings of `item` name which are neither
    /// stopped nor superseded. With no resolver installed nothing is read
    /// and no session is the caller's.
    ///
    /// The bindings are read before the write's own transaction, in one
    /// read of the namespace's bindings. A binding made in between is not
    /// in the answer. A session the resolver cannot answer for is left
    /// out, and so is every session when that read fails. Whatever is left
    /// out is nobody's own: on a host that opted in to the ledger the
    /// binding that names it is then another's for the write, so one more
    /// turn is owed, never one excused, and a member's own write can so
    /// owe its own session-bound record a turn while the host cannot
    /// answer. The write itself is never refused for it: a host that did
    /// not opt in is answered exactly as before.
    async fn sessions_the_host_says_are(
        &self,
        caller: &WorkOwnerKey,
        item: &WorkItem,
    ) -> Vec<WorkOwnerKey> {
        let Some(resolver) = self.attention_realm_resolver.as_deref() else {
            return Vec::new();
        };
        let bindings = match self
            .store
            .list_attention(AttentionListRequest {
                realm_id: Some(item.realm_id.clone()),
                namespace: Some(item.namespace.clone()),
                target: None,
                status: None,
            })
            .await
        {
            Ok(bindings) => bindings,
            Err(error) => {
                tracing::warn!(
                    item_id = %item.id,
                    error = %error,
                    "the attention bindings of a target write's item could not be read; no session is taken as the writer's own"
                );
                return Vec::new();
            }
        };
        let mut sessions: Vec<WorkOwnerKey> = Vec::new();
        for binding in bindings
            .iter()
            .filter(|binding| binding.work_ref.item_id == item.id)
            .filter(|binding| {
                !matches!(
                    binding.status,
                    WorkAttentionStatus::Stopped | WorkAttentionStatus::Superseded
                )
            })
        {
            match the_writers_sessions(Some(resolver), caller, None, std::slice::from_ref(binding))
                .await
            {
                Ok(own) => {
                    for session in own {
                        if !sessions.contains(&session) {
                            sessions.push(session);
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        item_id = %item.id,
                        binding_id = binding.binding_id.as_str(),
                        error = %error,
                        "the host could not say whose session a binding of a target write's item names; the session is left out"
                    );
                }
            }
        }
        sessions
    }

    /// Who made the binding of a goal created through this service value,
    /// when the host bound the value to a caller ([`Self::for_caller`]).
    /// The caller is the target when the target is known to be that caller:
    /// the target's owner key is of the caller's kind and equal to it, or
    /// the target is a session that the host's resolver says is the
    /// caller's. It is another than the target when the target is known to
    /// be somebody else: a key of the caller's kind that differs, a session
    /// the resolver says is another's, and a person against a member, in
    /// either direction (a principal's key is never a member's key). Where
    /// the target cannot be told (a session with no resolver here or one
    /// the resolver does not know, against a key of another kind; a
    /// member's key against a mob's or a label's), nothing is stated: a
    /// target that makes its own binding never owes itself a start for
    /// want of knowing.
    /// `None` for a value bound to nobody: the goal is then created through
    /// the store's method that states no creator, as it was before.
    ///
    /// The doubt is resolved the other way here than for a write's mark.
    /// A creator that is not stated owes nothing: on a host with no
    /// resolver a goal that a member hands to another member's session
    /// begins baselined and its first turn is not owed. A write through a
    /// session the host cannot tie to its writer is another's, and a turn
    /// is owed for it ([`Self::sessions_the_host_says_are`]).
    ///
    /// A resolver that fails is no case of its own here: the goal's
    /// creation asks the same resolver about the same session first, for
    /// the realm rule of its target, and refuses the goal when it cannot
    /// answer, so the resolver has answered for that session when this is
    /// asked.
    async fn targets_goal_creator(
        &self,
        target: &WorkAttentionTarget,
    ) -> Option<AttentionBindingCreator> {
        let caller: &WorkOwnerKey = self.caller()?;
        if let Ok(key) = target.owner_key()
            && key.kind == caller.kind
        {
            return Some(if &key == caller {
                AttentionBindingCreator::Target
            } else {
                AttentionBindingCreator::AnotherThanTheTarget
            });
        }
        // A person is never a member: a principal against a key that is
        // neither a principal nor a session is somebody else. A session is
        // left to the resolver below, since the host may know whose it is.
        if let Ok(key) = target.owner_key()
            && (caller.kind == WorkOwnerKind::Principal || key.kind == WorkOwnerKind::Principal)
            && caller.kind != WorkOwnerKind::Session
            && key.kind != WorkOwnerKind::Session
        {
            return Some(AttentionBindingCreator::AnotherThanTheTarget);
        }
        if let WorkAttentionTarget::Session { session_id } = target
            && let Some(resolver) = self.attention_realm_resolver.as_ref()
            && let Ok(Some(owner)) = resolver.member_owner_key_for_session(session_id).await
        {
            return Some(if &owner == caller {
                AttentionBindingCreator::Target
            } else {
                AttentionBindingCreator::AnotherThanTheTarget
            });
        }
        Some(AttentionBindingCreator::NotStated)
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
