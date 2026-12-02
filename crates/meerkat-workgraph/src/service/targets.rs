//! The service's verbs for a work item's targets ([`WorkItemTargets`]).
//!
//! They stand beside the released verbs and leave them as they are:
//! `create`, `create_idempotent`, `create_goal` and `update` mean "no
//! target" and "keep the targets the item has". The verbs here take the
//! released request with the targets beside it and commit both in one store
//! write, and the readers answer an item together with its targets.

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

impl WorkGraphService {
    /// The targets of each item, in the order given. One store read answers
    /// all of them. An item without a target, and every item of a store that
    /// keeps none, answers none.
    ///
    /// The targets are read after the items were. An item that changed
    /// between the two reads is answered with the targets it has at this
    /// read.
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

    /// `item` with its targets.
    pub async fn item_view(&self, item: WorkItem) -> Result<WorkItemView, WorkGraphError> {
        let targets = self
            .item_targets(std::slice::from_ref(&item))
            .await?
            .pop()
            .unwrap_or_default();
        Ok(WorkItemView::new(item, targets))
    }

    /// Each item with its targets, in the order given.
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

    /// [`Self::get`] with the item's targets.
    pub async fn get_view(
        &self,
        realm_id: Option<String>,
        namespace: Option<WorkNamespace>,
        id: WorkItemId,
    ) -> Result<WorkItemView, WorkGraphError> {
        let item = self.get(realm_id, namespace, id).await?;
        self.item_view(item).await
    }

    /// A goal verb's item, with its targets, and its attention binding.
    pub async fn goal_view(
        &self,
        item: WorkItem,
        attention: WorkAttentionBinding,
    ) -> Result<WorkGoalView, WorkGraphError> {
        Ok(WorkGoalView::new(self.item_view(item).await?, attention))
    }

    /// [`Self::goal_status`] with the item's targets.
    pub async fn goal_status_view(
        &self,
        request: GoalStatusRequest,
    ) -> Result<WorkGoalView, WorkGraphError> {
        let status = self.goal_status(request).await?;
        self.goal_view(status.item, status.attention).await
    }

    /// [`Self::list_page`] with each item's targets.
    pub async fn list_page_views(
        &self,
        filter: WorkItemFilter,
    ) -> Result<WorkGraphItemViewsResponse, WorkGraphError> {
        let page = self.list_page(filter).await?;
        let targets = self.item_targets(&page.items).await?;
        Ok(WorkGraphItemViewsResponse::new(page, targets))
    }

    /// [`Self::ready_page`] with each item's targets.
    pub async fn ready_page_views(
        &self,
        filter: ReadyWorkFilter,
    ) -> Result<WorkGraphItemViewsResponse, WorkGraphError> {
        let page = self.ready_page(filter).await?;
        let targets = self.item_targets(&page.items).await?;
        Ok(WorkGraphItemViewsResponse::new(page, targets))
    }

    /// [`Self::snapshot`] with each item's targets.
    pub async fn snapshot_views(
        &self,
        filter: WorkGraphSnapshotFilter,
    ) -> Result<WorkGraphSnapshotView, WorkGraphError> {
        let snapshot = self.snapshot(filter).await?;
        let targets = self.item_targets(&snapshot.items).await?;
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
        let (item, attention) = self
            .store
            .insert_goal_with_targets(
                item,
                item_event,
                attention,
                attention_event,
                targets.clone(),
            )
            .await?;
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
        let (item, event) = WorkGraphMachine::update_item(item, request, now)?;
        let (item, targets) = self
            .store
            .update_item_with_targets_cas(item, expected_previous_revision, event, targets)
            .await?;
        Ok(WorkItemView::new(item, targets))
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
