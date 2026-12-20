use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use crate::WorkGraphError;
use crate::machines::{
    work_attention_lifecycle as attention_dsl, work_item_admission as admission_dsl,
    workgraph_lifecycle as wg_dsl,
};
use crate::types::{
    AddEvidenceRequest, AttentionDelegatedAuthority, CancelledChildJoinPolicy,
    ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest, FailedChildJoinPolicy,
    ObserveLeaseExpiryRequest, ObserveReadinessRequest, PolicyEscalateRequest,
    ProjectedAttentionAuthority, ReleaseWorkItemRequest, UpdateWorkItemRequest, WorkAdmissionKey,
    WorkAttentionBinding, WorkAttentionMode, WorkAttentionStatus, WorkClaim, WorkCompletionPolicy,
    WorkEdge, WorkEdgeKind, WorkEvidenceRef, WorkGraphEvent, WorkGraphEventKind,
    WorkGraphMachineState, WorkItem, WorkItemAdmissionState, WorkItemId, WorkNamespace, WorkStatus,
};

/// Machine-owned public error classification surfaced to REST/RPC callers.
///
/// Re-exported from the canonical `WorkGraphLifecycleMachine` DSL: the machine
/// is the sole authority for the variant->class POLICY (see
/// `WorkGraphMachine::public_error_class`). Surfaces mirror the emitted class.
pub use wg_dsl::WorkGraphPublicErrorClass;

/// Machine-owned public-confirmation admission verdict surfaced to the
/// public-confirm surface.
///
/// Re-exported from the canonical `WorkGraphLifecycleMachine` DSL: the machine
/// is the sole authority for the trust-scoped eligibility (see
/// `WorkGraphMachine::classify_public_confirmation_admission`). The surface
/// mirrors the emitted verdict.
pub use wg_dsl::WorkPublicConfirmationAdmissionKind;

/// Machine-owned admission verdict for a requested mutation of a work item's
/// `completion_policy`.
///
/// Re-exported from the canonical `WorkGraphLifecycleMachine` DSL: the machine is
/// the sole authority for the invariant "a work item's completion policy is
/// fixed at creation, monotonically tightenable, and never update-writable" (see
/// `WorkGraphMachine::classify_completion_policy_mutation_admission`). The shell
/// mirrors the emitted verdict.
pub use wg_dsl::WorkCompletionPolicyMutationAdmissionKind;
pub use wg_dsl::WorkPolicyEscalationAdmissionKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildJoinDisposition {
    Waiting,
    Satisfied,
    PropagateFailure,
    PropagateCancellation,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WorkAttentionMachine;

impl WorkAttentionMachine {
    pub fn pause(
        mut binding: WorkAttentionBinding,
        expected_revision: u64,
        until: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        let input = attention_dsl::WorkAttentionLifecycleInput::Pause {
            expected_revision,
            until_utc_ms: until.map(datetime_to_millis),
        };
        binding.machine_state = apply_attention_dsl(&binding, input, Some(expected_revision))?;
        sync_attention_from_machine_state(&mut binding);
        binding.updated_at = now;
        Ok(binding)
    }

    pub fn resume(
        mut binding: WorkAttentionBinding,
        expected_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        let input = attention_dsl::WorkAttentionLifecycleInput::Resume { expected_revision };
        binding.machine_state = apply_attention_dsl(&binding, input, Some(expected_revision))?;
        sync_attention_from_machine_state(&mut binding);
        binding.updated_at = now;
        Ok(binding)
    }

    pub fn stop(
        mut binding: WorkAttentionBinding,
        expected_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        let input = attention_dsl::WorkAttentionLifecycleInput::Stop {
            expected_revision,
            at_utc_ms: datetime_to_millis(now),
        };
        binding.machine_state = apply_attention_dsl(&binding, input, Some(expected_revision))?;
        sync_attention_from_machine_state(&mut binding);
        binding.updated_at = now;
        Ok(binding)
    }

    pub fn supersede(
        mut binding: WorkAttentionBinding,
        expected_revision: u64,
        superseded_by_binding_id: &crate::types::WorkAttentionBindingId,
        now: DateTime<Utc>,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        let input = attention_dsl::WorkAttentionLifecycleInput::Supersede {
            expected_revision,
            superseded_by_binding_key: attention_dsl::WorkAttentionBindingKey(
                superseded_by_binding_id.as_str().to_string(),
            ),
            at_utc_ms: datetime_to_millis(now),
        };
        binding.machine_state = apply_attention_dsl(&binding, input, Some(expected_revision))?;
        sync_attention_from_machine_state(&mut binding);
        binding.updated_at = now;
        Ok(binding)
    }

    /// Resolve attention-projection eligibility for the binding at `now`.
    ///
    /// The shell extracts only the raw wall-clock `now` (a pure observation) and
    /// drives the canonical `WorkAttentionLifecycleMachine`'s
    /// `ClassifyAttentionEligibility` input over the recovered binding state. The
    /// machine owns the eligibility POLICY — including the Paused deadline-elapsed
    /// rule (`paused_until <= now`) — and emits the verdict; this function only
    /// mirrors the emitted `AttentionEligibilityClassified.eligible`. It fails
    /// closed (returns `Err`) if the machine refuses to classify or emits no
    /// verdict; it decides nothing.
    pub fn classify_eligibility_at(
        binding: &WorkAttentionBinding,
        now: DateTime<Utc>,
    ) -> Result<bool, WorkGraphError> {
        let mut dsl_auth =
            attention_dsl::WorkAttentionLifecycleMachineAuthority::recover_from_state(
                binding.machine_state.clone(),
            )
            .map_err(|error| {
                WorkGraphError::InvalidTransition(format!(
                    "attention binding {} refused eligibility recovery: {error:?}",
                    binding.binding_id
                ))
            })?;
        let transition = attention_dsl::WorkAttentionLifecycleMachineMutator::apply(
            &mut dsl_auth,
            attention_dsl::WorkAttentionLifecycleInput::ClassifyAttentionEligibility {
                now_utc_ms: datetime_to_millis(now),
            },
        )
        .map_err(|error| {
            WorkGraphError::InvalidTransition(format!(
                "attention binding {} refused eligibility classification: {error:?}",
                binding.binding_id
            ))
        })?;

        let mut classified = None;
        for effect in transition.effects() {
            if let attention_dsl::WorkAttentionLifecycleEffect::AttentionEligibilityClassified {
                eligible,
            } = effect
                && classified.replace(*eligible).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "attention binding {} emitted multiple eligibility verdicts",
                    binding.binding_id
                )));
            }
        }

        classified.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "attention binding {} emitted no eligibility verdict",
                binding.binding_id
            ))
        })
    }

    /// Match the public status-filter contract at one store-observed time.
    ///
    /// `Active` is an eligibility projection, not a persisted-phase equality:
    /// an Active binding and a Paused binding whose deadline has elapsed both
    /// match. `Paused` means a Paused binding whose deadline has not elapsed.
    /// Terminal filters remain exact typed lifecycle observations. Keeping this
    /// composition beside the machine classifier lets stores apply an honest
    /// bound after status classification without re-deriving lifecycle policy.
    pub fn matches_status_filter_at(
        binding: &WorkAttentionBinding,
        filter: &WorkAttentionStatus,
        now: DateTime<Utc>,
    ) -> Result<bool, WorkGraphError> {
        Ok(match filter {
            WorkAttentionStatus::Active => Self::classify_eligibility_at(binding, now)?,
            WorkAttentionStatus::Paused { .. } => {
                matches!(binding.status, WorkAttentionStatus::Paused { .. })
                    && !Self::classify_eligibility_at(binding, now)?
            }
            WorkAttentionStatus::Superseded => {
                matches!(binding.status, WorkAttentionStatus::Superseded)
            }
            WorkAttentionStatus::Stopped => {
                matches!(binding.status, WorkAttentionStatus::Stopped)
            }
        })
    }

    /// Resolve the projected attention authority for the binding.
    ///
    /// The shell extracts only the raw binding facts (`mode`,
    /// `delegated_authority`) and drives the canonical
    /// `WorkAttentionLifecycleMachine`'s `ClassifyAttentionAuthority` input over
    /// the recovered binding state. The machine owns the COMPLETE per-stance
    /// tool-admission POLICY (which stances may read, add evidence, release,
    /// update, block, create, link, close their own review item, or
    /// close-if-policy-allows) and emits the capability verdict; this function
    /// mirrors the emitted `AttentionAuthorityClassified` capability bits. Fails
    /// closed.
    pub fn classify_authority(
        binding: &WorkAttentionBinding,
    ) -> Result<ProjectedAttentionAuthority, WorkGraphError> {
        let mode = attention_mode_to_dsl(binding.mode);
        let delegated_authority = attention_delegated_authority_to_dsl(binding.delegated_authority);
        let mut dsl_auth =
            attention_dsl::WorkAttentionLifecycleMachineAuthority::recover_from_state(
                binding.machine_state.clone(),
            )
            .map_err(|error| {
                WorkGraphError::InvalidTransition(format!(
                    "attention binding {} refused authority recovery: {error:?}",
                    binding.binding_id
                ))
            })?;
        let transition = attention_dsl::WorkAttentionLifecycleMachineMutator::apply(
            &mut dsl_auth,
            attention_dsl::WorkAttentionLifecycleInput::ClassifyAttentionAuthority {
                mode,
                delegated_authority,
            },
        )
        .map_err(|error| {
            WorkGraphError::InvalidTransition(format!(
                "attention binding {} refused authority classification: {error:?}",
                binding.binding_id
            ))
        })?;

        let mut classified = None;
        for effect in transition.effects() {
            if let attention_dsl::WorkAttentionLifecycleEffect::AttentionAuthorityClassified {
                can_get,
                can_add_evidence,
                can_release,
                can_update,
                can_block,
                can_create,
                can_link,
                can_link_parent,
                can_link_related,
                can_link_derived_from,
                can_close_own_review_item,
                can_close_if_policy_allows,
            } = effect
            {
                let verdict = ProjectedAttentionAuthority {
                    can_get: *can_get,
                    can_add_evidence: *can_add_evidence,
                    can_release: *can_release,
                    can_update: *can_update,
                    can_block: *can_block,
                    can_create: *can_create,
                    can_link: *can_link,
                    can_link_parent: *can_link_parent,
                    can_link_related: *can_link_related,
                    can_link_derived_from: *can_link_derived_from,
                    can_close_own_review_item: *can_close_own_review_item,
                    can_close_if_policy_allows: *can_close_if_policy_allows,
                };
                if classified.replace(verdict).is_some() {
                    return Err(WorkGraphError::Store(format!(
                        "attention binding {} emitted multiple authority verdicts",
                        binding.binding_id
                    )));
                }
            }
        }

        classified.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "attention binding {} emitted no authority verdict",
                binding.binding_id
            ))
        })
    }
}

fn attention_mode_to_dsl(mode: WorkAttentionMode) -> attention_dsl::WorkAttentionMode {
    match mode {
        WorkAttentionMode::Pursue => attention_dsl::WorkAttentionMode::Pursue,
        WorkAttentionMode::Coordinate => attention_dsl::WorkAttentionMode::Coordinate,
        WorkAttentionMode::Review => attention_dsl::WorkAttentionMode::Review,
        WorkAttentionMode::Falsify => attention_dsl::WorkAttentionMode::Falsify,
        WorkAttentionMode::Judge => attention_dsl::WorkAttentionMode::Judge,
        WorkAttentionMode::Observe => attention_dsl::WorkAttentionMode::Observe,
    }
}

fn attention_delegated_authority_to_dsl(
    authority: AttentionDelegatedAuthority,
) -> attention_dsl::AttentionDelegatedAuthority {
    match authority {
        AttentionDelegatedAuthority::AddEvidence => {
            attention_dsl::AttentionDelegatedAuthority::AddEvidence
        }
        AttentionDelegatedAuthority::CloseOwnReviewItem => {
            attention_dsl::AttentionDelegatedAuthority::CloseOwnReviewItem
        }
        AttentionDelegatedAuthority::RequestClosure => {
            attention_dsl::AttentionDelegatedAuthority::RequestClosure
        }
        AttentionDelegatedAuthority::CloseIfPolicyAllows => {
            attention_dsl::AttentionDelegatedAuthority::CloseIfPolicyAllows
        }
    }
}

/// A terminal outcome witnessed by the lifecycle machine. A requested
/// close target uses the same vocabulary but cannot attest that an item
/// has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkItemEnd {
    Completed,
    Cancelled,
    Failed,
}

impl WorkItemEnd {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WorkGraphMachine;

impl WorkGraphMachine {
    /// Read the actual end of an item. Only a generated live verdict
    /// produces None. A refused projection is never evidence of liveness.
    pub fn terminal_outcome(item: &WorkItem) -> Result<Option<WorkItemEnd>, WorkGraphError> {
        if !Self::classify_terminality(item)? {
            return Ok(None);
        }
        // The generated verdict witnesses the end. Project its precise
        // kind from the same checkpoint that produced the verdict.
        Ok(Some(match item.machine_state.lifecycle_phase {
            wg_dsl::WorkLifecycleState::Completed => WorkItemEnd::Completed,
            wg_dsl::WorkLifecycleState::Failed => WorkItemEnd::Failed,
            wg_dsl::WorkLifecycleState::Cancelled => WorkItemEnd::Cancelled,
            _ => {
                return Err(WorkGraphError::Store(format!(
                    "work item {} has an unrepresentable terminal outcome",
                    item.id
                )));
            }
        }))
    }

    /// The generated close-status admission shared by the write path and
    /// surfaces that validate a request before reading the item.
    pub fn close_target(status: WorkStatus) -> Result<Option<WorkItemEnd>, WorkGraphError> {
        use wg_dsl::WorkCloseStatusAdmissionKind as Verdict;
        Ok(match classify_close_status_admission(status)? {
            Verdict::AdmittedCompleted => Some(WorkItemEnd::Completed),
            Verdict::AdmittedCancelled => Some(WorkItemEnd::Cancelled),
            Verdict::AdmittedFailed => Some(WorkItemEnd::Failed),
            Verdict::DeniedNonTerminal => None,
        })
    }

    /// A page and a worker checking for outstanding claims need the
    /// same complete selection. Filter independent facts first. A refused
    /// candidate must reach the caller before it can cut a page or
    /// conclude that the worker has no open claim.
    pub(crate) fn matches_work_set(
        item: &WorkItem,
        statuses: &[WorkStatus],
        labels: &[String],
        include_terminal: bool,
    ) -> Result<bool, WorkGraphError> {
        if !labels.iter().all(|label| item.labels.contains(label)) {
            return Ok(false);
        }
        if !include_terminal {
            if Self::classify_terminality(item)? {
                return Ok(false);
            }
        } else if !statuses.is_empty() {
            Self::validate_item_projection(item)?;
        }
        Ok(statuses.is_empty() || statuses.contains(&item.status))
    }

    /// Both graph indexes count the same typed observations. The owner
    /// still decides the join under the parent's own policy.
    pub(crate) fn child_join_for<'a>(
        item: &WorkItem,
        children: impl Iterator<Item = Option<&'a WorkItem>>,
    ) -> Result<ChildJoinDisposition, WorkGraphError> {
        let mut active = 0u64;
        let mut failed = 0u64;
        let mut cancelled = 0u64;
        for child in children {
            // Every incoming parent edge needs a witness. Omitting its
            // endpoint would count it exactly like a completed child.
            let child = child.ok_or_else(|| {
                WorkGraphError::Store(format!(
                    "work item {} has an incomplete child observation",
                    item.id
                ))
            })?;
            match Self::terminal_outcome(child)? {
                Some(WorkItemEnd::Completed) => {}
                Some(WorkItemEnd::Failed) => failed = failed.saturating_add(1),
                Some(WorkItemEnd::Cancelled) => cancelled = cancelled.saturating_add(1),
                None => active = active.saturating_add(1),
            }
        }
        Self::classify_child_join(item, active, failed, cancelled)
    }

    /// Mechanically assert that a `WorkItem`'s projected lifecycle fields agree
    /// with its machine-owned `machine_state` authority.
    ///
    /// This is a *pure structural check*: it borrows `item` immutably and can
    /// only return `Ok(())` (every projection matches the machine state) or an
    /// `Err` rejecting the drift. It never synthesizes, repairs, or derives any
    /// lifecycle/revision field — the canonical truth lives in
    /// `WorkGraphMachineState`, and this guard merely rejects projections that
    /// disagree with it.
    pub fn validate_item_projection(item: &WorkItem) -> Result<(), WorkGraphError> {
        validate_item_machine_projection(item)
    }

    /// Resolve the public error class for a `WorkGraphError`.
    ///
    /// The shell performs only a pure typed extraction of the error variant
    /// into a `WorkGraphErrorKind` discriminant (one kind per variant, no
    /// grouping). The variant->class POLICY is owned by the canonical
    /// `WorkGraphLifecycleMachine`: this drives the machine's
    /// `ClassifyWorkGraphPublicError` input and mirrors the emitted
    /// `WorkGraphPublicErrorClassified` effect. The shell decides nothing.
    pub fn public_error_class(
        error: &WorkGraphError,
    ) -> Result<WorkGraphPublicErrorClass, WorkGraphError> {
        let kind = work_graph_error_kind(error);
        let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::new();
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::ClassifyWorkGraphPublicError { kind },
        )
        .map_err(|transition_error| {
            WorkGraphError::Store(format!(
                "generated WorkGraph public error classification refused kind {kind:?}: {transition_error:?}"
            ))
        })?;

        let mut classified = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::WorkGraphPublicErrorClassified {
                kind: emitted_kind,
                public_class,
            } = effect
            {
                if *emitted_kind != kind {
                    return Err(WorkGraphError::Store(format!(
                        "generated WorkGraph public error classification emitted kind {emitted_kind:?} while classifying {kind:?}"
                    )));
                }
                if classified.replace(*public_class).is_some() {
                    return Err(WorkGraphError::Store(format!(
                        "generated WorkGraph public error classification emitted multiple classes for kind {kind:?}"
                    )));
                }
            }
        }

        classified.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "generated WorkGraph public error classification did not emit a class for kind {kind:?}"
            ))
        })
    }

    /// Resolve whether an untrusted PUBLIC caller may confirm an item with the
    /// given machine-owned completion policy.
    ///
    /// The trust-scoped eligibility "only a self-attested completion policy may
    /// be confirmed by a public caller; every other policy requires trusted
    /// in-process host authority" is owned by the canonical
    /// `WorkGraphLifecycleMachine`, not the public-confirm surface. The shell
    /// performs only a pure typed extraction of the machine-owned
    /// `completion_policy` into the DSL observation, drives the machine's
    /// `ClassifyPublicConfirmationAdmission` input, and mirrors the emitted
    /// `PublicConfirmationAdmissionClassified` verdict. The shell decides
    /// nothing and fails closed if the machine refuses or emits no verdict.
    pub fn classify_public_confirmation_admission(
        completion_policy: &crate::types::WorkCompletionPolicy,
    ) -> Result<wg_dsl::WorkPublicConfirmationAdmissionKind, WorkGraphError> {
        let policy = completion_policy.to_machine();
        let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::new();
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::ClassifyPublicConfirmationAdmission {
                completion_policy: policy,
            },
        )
        .map_err(|error| {
            WorkGraphError::InvalidInput(format!(
                "WorkGraphLifecycle refused public-confirmation admission for {policy:?}: {error:?}"
            ))
        })?;

        let mut admission = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::PublicConfirmationAdmissionClassified {
                admission: emitted,
            } = effect
                && admission.replace(*emitted).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "WorkGraphLifecycle public-confirmation admission emitted multiple verdicts for {policy:?}"
                )));
            }
        }

        admission.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "WorkGraphLifecycle public-confirmation admission emitted no verdict for {policy:?}"
            ))
        })
    }

    /// Classify a keyed create that found an existing item already admitted
    /// under the same realm/namespace admission key.
    ///
    /// The store returns the existing item's recorded admission identity
    /// without judging it; `WorkItemAdmissionMachine` compares the requested
    /// key and the owner-computed request digest against that recovered
    /// identity. The shell mirrors the verdict and fails closed on anything
    /// other than exactly one.
    pub fn classify_admission_replay(
        existing_item_id: &WorkItemId,
        existing_admission: &WorkItemAdmissionState,
        admission_key: &WorkAdmissionKey,
        request_digest: &str,
    ) -> Result<admission_dsl::WorkAdmissionReplayKind, WorkGraphError> {
        let mut dsl_auth = admission_dsl::WorkItemAdmissionMachineAuthority::recover_from_state(
            existing_admission.clone(),
        )
        .map_err(|error| {
            WorkGraphError::Store(format!(
                "work item {existing_item_id} has an invalid recorded admission identity: {error:?}"
            ))
        })?;
        let transition = admission_dsl::WorkItemAdmissionMachineMutator::apply(
            &mut dsl_auth,
            admission_dsl::WorkItemAdmissionInput::ClassifyAdmissionReplay {
                requested_admission_key: wg_dsl::WorkAdmissionKeyRef::from(admission_key.as_str()),
                requested_request_digest: wg_dsl::WorkAdmissionDigestRef::from(request_digest),
            },
        )
        .map_err(|error| {
            WorkGraphError::Store(format!(
                "WorkItemAdmission refused admission replay classification for work item {existing_item_id}: {error:?}"
            ))
        })?;

        let mut admission = None;
        for effect in transition.effects() {
            if let admission_dsl::WorkItemAdmissionEffect::AdmissionReplayClassified {
                admission: emitted,
            } = effect
                && admission.replace(*emitted).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "WorkItemAdmission emitted multiple admission replay verdicts for work item {existing_item_id}"
                )));
            }
        }

        admission.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "WorkItemAdmission emitted no admission replay verdict for work item {existing_item_id}"
            ))
        })
    }

    /// Resolve whether a requested completion policy is admissible at CREATE for
    /// a non-goal work item.
    ///
    /// The creation policy "non-goal work items must use the self-attest
    /// completion policy" is owned by the canonical `WorkGraphLifecycleMachine`,
    /// not the create shell. The shell performs only a pure typed extraction of
    /// the requested completion policy into the DSL observation, drives the
    /// machine's `ClassifyCreateCompletionPolicyAdmission` input over a fresh
    /// authority, and mirrors the emitted
    /// `CreateCompletionPolicyAdmissionClassified` verdict. The shell decides
    /// nothing and fails closed if the machine refuses or emits no verdict.
    pub fn classify_create_completion_policy_admission(
        completion_policy: &crate::types::WorkCompletionPolicy,
    ) -> Result<wg_dsl::WorkCreateCompletionPolicyAdmissionKind, WorkGraphError> {
        let policy = completion_policy.to_machine();
        let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::new();
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::ClassifyCreateCompletionPolicyAdmission {
                completion_policy: policy,
            },
        )
        .map_err(|error| {
            WorkGraphError::InvalidInput(format!(
                "WorkGraphLifecycle refused create completion-policy admission for {policy:?}: {error:?}"
            ))
        })?;

        let mut admission = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::CreateCompletionPolicyAdmissionClassified {
                admission: emitted,
            } = effect
                && admission.replace(*emitted).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "WorkGraphLifecycle create completion-policy admission emitted multiple verdicts for {policy:?}"
                )));
            }
        }

        admission.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "WorkGraphLifecycle create completion-policy admission emitted no verdict for {policy:?}"
            ))
        })
    }

    /// Resolve whether a requested completion-policy mutation is admissible.
    ///
    /// The invariant "a work item's completion policy is fixed at creation,
    /// monotonically tightenable, and never update-writable" is owned by the
    /// canonical `WorkGraphLifecycleMachine`, not the shell. The shell performs only a pure
    /// typed extraction of the requested completion policy into the DSL
    /// observation (variant plus supervisor owner key plus reviewer quorum
    /// threshold), drives the machine's `ClassifyCompletionPolicyMutationAdmission`
    /// input over the item's recovered machine state, and mirrors the emitted
    /// `CompletionPolicyMutationAdmissionClassified` verdict. The machine compares
    /// the requested policy — in full — against its own machine-owned completion
    /// policy; this function decides nothing and fails closed if the machine
    /// refuses or emits no verdict.
    pub fn classify_completion_policy_mutation_admission(
        item: &WorkItem,
        requested: &crate::types::WorkCompletionPolicy,
    ) -> Result<wg_dsl::WorkCompletionPolicyMutationAdmissionKind, WorkGraphError> {
        validate_item_machine_projection(item)?;
        let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::recover_from_state(
            item.machine_state.clone(),
        )
        .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::ClassifyCompletionPolicyMutationAdmission {
                requested_completion_policy: requested.to_machine(),
                requested_completion_supervisor_owner_key: requested.supervisor_owner_key(),
                requested_completion_reviewer_quorum_threshold: requested
                    .reviewer_quorum_threshold(),
            },
        )
        .map_err(|error| {
            WorkGraphError::InvalidTransition(format!(
                "work item {} refused completion-policy mutation classification: {error:?}",
                item.id
            ))
        })?;

        let mut admission = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::CompletionPolicyMutationAdmissionClassified {
                admission: emitted,
            } = effect
                && admission.replace(*emitted).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "work item {} emitted multiple completion-policy mutation verdicts",
                    item.id
                )));
            }
        }

        admission.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "work item {} emitted no completion-policy mutation verdict",
                item.id
            ))
        })
    }

    /// Resolve whether a trusted-path goal confirmation is admissible for a work
    /// item's machine-owned completion policy.
    ///
    /// The eligibility "is this confirming principal + supplied evidence kind
    /// admissible for this completion policy" is owned by the canonical
    /// `WorkGraphLifecycleMachine`, not the goal-confirm shell. The shell
    /// performs only pure typed extraction of the observations (the machine-owned
    /// completion policy + its supervisor owner key, the requested confirming
    /// principal owner key + kind, and the typed evidence-kind observation
    /// projected from the evidence's typed confirmation classification), drives
    /// the machine's
    /// `ClassifyConfirmationAdmission` input, and mirrors the emitted
    /// `ConfirmationAdmissionClassified` verdict. This function decides nothing
    /// and fails closed if the machine refuses or emits no verdict.
    pub fn classify_confirmation_admission(
        completion_policy: &crate::types::WorkCompletionPolicy,
        requested_principal: Option<&crate::types::WorkOwnerKey>,
        supplied_evidence_kind: wg_dsl::WorkConfirmationEvidenceObservation,
    ) -> Result<wg_dsl::WorkConfirmationAdmissionKind, WorkGraphError> {
        let policy = completion_policy.to_machine();
        let requested_principal_owner_key =
            requested_principal.map(crate::types::work_owner_key_to_machine);
        let requested_principal_kind = requested_principal
            .map(|principal| crate::types::work_owner_kind_to_machine(principal.kind));
        let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::new();
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::ClassifyConfirmationAdmission {
                completion_policy: policy,
                completion_supervisor_owner_key: completion_policy.supervisor_owner_key(),
                requested_principal_owner_key,
                requested_principal_kind,
                supplied_evidence_kind,
            },
        )
        .map_err(|error| {
            WorkGraphError::Store(format!(
                "WorkGraphLifecycle refused confirmation admission for {policy:?}: {error:?}"
            ))
        })?;

        let mut admission = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::ConfirmationAdmissionClassified {
                admission: emitted,
            } = effect
                && admission.replace(*emitted).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "WorkGraphLifecycle confirmation admission emitted multiple verdicts for {policy:?}"
                )));
            }
        }

        admission.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "WorkGraphLifecycle confirmation admission emitted no verdict for {policy:?}"
            ))
        })
    }

    /// Resolve whether a work item is terminal.
    ///
    /// The shell extracts no fact: it drives the canonical
    /// `WorkGraphLifecycleMachine`'s `ClassifyTerminality` input over the item's
    /// recovered machine state. The machine owns the lifecycle_phase and the
    /// terminality verdict (which phases are terminal); this function mirrors the
    /// emitted `WorkItemTerminalityClassified.terminal`, failing closed if the
    /// machine refuses or emits no verdict. It decides nothing.
    pub fn classify_terminality(item: &WorkItem) -> Result<bool, WorkGraphError> {
        validate_item_machine_projection(item)?;
        let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::recover_from_state(
            item.machine_state.clone(),
        )
        .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::ClassifyTerminality {},
        )
        .map_err(|error| {
            WorkGraphError::InvalidTransition(format!(
                "work item {} refused terminality classification: {error:?}",
                item.id
            ))
        })?;

        let mut classified = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::WorkItemTerminalityClassified { terminal } =
                effect
                && classified.replace(*terminal).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "work item {} emitted multiple terminality verdicts",
                    item.id
                )));
            }
        }

        classified.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "work item {} emitted no terminality verdict",
                item.id
            ))
        })
    }

    /// Resolve whether a single blocking edge is satisfied.
    ///
    /// The shell extracts only the raw blocker lifecycle phase (a pure
    /// observation projected from the blocker's own machine state) and whether
    /// the blocker was resolvable at all, then drives the canonical
    /// `WorkGraphLifecycleMachine`'s `ClassifyBlockerSatisfied` input over the
    /// gated item's recovered state. The machine owns the satisfaction POLICY (a
    /// blocking edge is satisfied iff its blocker reached terminal SUCCESS,
    /// `Completed`) and emits the verdict; this function mirrors it. The caller
    /// mechanically fans-in (counts) the unsatisfied edges. Fails closed.
    pub fn classify_blocker_satisfied(
        gated_item: &WorkItem,
        blocker: Option<&WorkItem>,
    ) -> Result<bool, WorkGraphError> {
        validate_item_machine_projection(gated_item)?;
        let blocker_lifecycle_phase = match blocker {
            Some(blocker) => blocker.machine_state.lifecycle_phase,
            None => wg_dsl::WorkLifecycleState::Absent,
        };
        let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::recover_from_state(
            gated_item.machine_state.clone(),
        )
        .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::ClassifyBlockerSatisfied {
                blocker_present: blocker.is_some(),
                blocker_lifecycle_phase,
            },
        )
        .map_err(|error| {
            WorkGraphError::InvalidTransition(format!(
                "work item {} refused blocker satisfaction classification: {error:?}",
                gated_item.id
            ))
        })?;

        let mut classified = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::BlockerSatisfactionClassified { satisfied } =
                effect
                && classified.replace(*satisfied).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "work item {} emitted multiple blocker satisfaction verdicts",
                    gated_item.id
                )));
            }
        }

        classified.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "work item {} emitted no blocker satisfaction verdict",
                gated_item.id
            ))
        })
    }

    pub fn create_item(
        request: CreateWorkItemRequest,
        realm_id: String,
        namespace: WorkNamespace,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        Self::create_item_with_admission(request, realm_id, namespace, now, None)
            .map(|(item, event, _)| (item, event))
    }

    /// Create a work item and bind its admission identity.
    ///
    /// `admission` is the caller's key plus the owner-computed digest of the
    /// exact request; `None` creates an ordinary unkeyed item. The lifecycle
    /// machine carries the identity on its `Created` effect, and this shell
    /// realizes the composition route `work_item_create_binds_admission` by
    /// driving `WorkItemAdmissionMachine::Bind` with exactly those fields. The
    /// returned admission state is `Admitted` for a keyed create and
    /// `Unkeyed` otherwise; the caller persists it in the same store
    /// transaction as the item.
    pub fn create_item_with_admission(
        request: CreateWorkItemRequest,
        realm_id: String,
        namespace: WorkNamespace,
        now: DateTime<Utc>,
        admission: Option<(&WorkAdmissionKey, &str)>,
    ) -> Result<(WorkItem, WorkGraphEvent, WorkItemAdmissionState), WorkGraphError> {
        let admission_key =
            admission.map(|(key, _)| wg_dsl::WorkAdmissionKeyRef::from(key.as_str()));
        let admission_request_digest =
            admission.map(|(_, digest)| wg_dsl::WorkAdmissionDigestRef::from(digest));
        let title = validate_title(request.title)?;
        for (position, evidence) in request.evidence_refs.iter().enumerate() {
            validate_evidence_withdrawals(&request.evidence_refs[..position], evidence)?;
        }
        let status = request.status.unwrap_or_default();
        // The creation policy "a new work item may only start open or blocked"
        // is owned by WorkGraphLifecycleMachine, not this shell. We extract the
        // requested status as a pure typed observation, drive the machine's
        // admission classifier, and mirror the verdict: AdmittedOpen ->
        // CreateOpen, AdmittedBlocked -> CreateBlocked, Denied -> the same
        // InvalidTransition rejection. Fails closed.
        let input = match classify_create_status_admission(status)? {
            wg_dsl::WorkCreateStatusAdmissionKind::AdmittedOpen => {
                wg_dsl::WorkGraphLifecycleInput::CreateOpen {
                    due_at_utc_ms: request.due_at.map(datetime_to_millis),
                    not_before_utc_ms: request.not_before.map(datetime_to_millis),
                    snoozed_until_utc_ms: request.snoozed_until.map(datetime_to_millis),
                    completion_policy: request.completion_policy.clone().to_machine(),
                    completion_supervisor_owner_key: request
                        .completion_policy
                        .supervisor_owner_key(),
                    completion_reviewer_quorum_threshold: request
                        .completion_policy
                        .reviewer_quorum_threshold(),
                    unresolved_blocker_count: 0,
                    failed_child_join_policy: failed_child_join_policy_to_dsl(
                        request.failed_child_join_policy,
                    ),
                    cancelled_child_join_policy: cancelled_child_join_policy_to_dsl(
                        request.cancelled_child_join_policy,
                    ),
                    admission_key,
                    admission_request_digest,
                }
            }
            wg_dsl::WorkCreateStatusAdmissionKind::AdmittedBlocked => {
                wg_dsl::WorkGraphLifecycleInput::CreateBlocked {
                    due_at_utc_ms: request.due_at.map(datetime_to_millis),
                    not_before_utc_ms: request.not_before.map(datetime_to_millis),
                    snoozed_until_utc_ms: request.snoozed_until.map(datetime_to_millis),
                    completion_policy: request.completion_policy.clone().to_machine(),
                    completion_supervisor_owner_key: request
                        .completion_policy
                        .supervisor_owner_key(),
                    completion_reviewer_quorum_threshold: request
                        .completion_policy
                        .reviewer_quorum_threshold(),
                    unresolved_blocker_count: 0,
                    failed_child_join_policy: failed_child_join_policy_to_dsl(
                        request.failed_child_join_policy,
                    ),
                    cancelled_child_join_policy: cancelled_child_join_policy_to_dsl(
                        request.cancelled_child_join_policy,
                    ),
                    admission_key,
                    admission_request_digest,
                }
            }
            wg_dsl::WorkCreateStatusAdmissionKind::Denied => {
                return Err(WorkGraphError::InvalidTransition(
                    "new work items may only start open or blocked".to_string(),
                ));
            }
        };
        let (dsl_state, created) = apply_new_item_dsl_created(input)?;
        let admission_state = bind_item_admission(created)?;
        let mut item = WorkItem {
            id: WorkItemId::generated(),
            realm_id,
            namespace,
            title,
            description: request.description,
            status: work_status_from_dsl(dsl_state.lifecycle_phase)?,
            completion_policy: request.completion_policy,
            failed_child_join_policy: request.failed_child_join_policy,
            cancelled_child_join_policy: request.cancelled_child_join_policy,
            priority: request.priority,
            labels: normalize_labels(request.labels)?,
            owner: None,
            claim: None,
            machine_state: dsl_state.clone(),
            revision: dsl_state.revision,
            due_at: dsl_state.due_at_utc_ms.and_then(millis_to_datetime),
            not_before: dsl_state.not_before_utc_ms.and_then(millis_to_datetime),
            snoozed_until: dsl_state.snoozed_until_utc_ms.and_then(millis_to_datetime),
            created_at: now,
            updated_at: now,
            terminal_at: dsl_state.terminal_at_utc_ms.and_then(millis_to_datetime),
            external_refs: request.external_refs,
            evidence_refs: request.evidence_refs,
        };
        sync_item_from_machine_state(&mut item)?;
        let event = item_event(&item, WorkGraphEventKind::Created, now)?;
        Ok((item, event, admission_state))
    }

    pub fn update_item(
        mut item: WorkItem,
        request: UpdateWorkItemRequest,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let due_at = request.due_at.or(item.due_at);
        let not_before = request.not_before.or(item.not_before);
        let snoozed_until = request.snoozed_until.or(item.snoozed_until);
        let completion_policy = request
            .completion_policy
            .unwrap_or_else(|| item.completion_policy.clone());
        let dsl_state = apply_item_dsl(
            &item,
            item.machine_state.unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::Update {
                expected_revision: request.expected_revision,
                due_at_utc_ms: due_at.map(datetime_to_millis),
                not_before_utc_ms: not_before.map(datetime_to_millis),
                snoozed_until_utc_ms: snoozed_until.map(datetime_to_millis),
                completion_policy: completion_policy.clone().to_machine(),
                completion_supervisor_owner_key: completion_policy.supervisor_owner_key(),
                completion_reviewer_quorum_threshold: completion_policy.reviewer_quorum_threshold(),
                unresolved_blocker_count: item.machine_state.unresolved_blocker_count,
            },
            Some(request.expected_revision),
        )?;

        if let Some(title) = request.title {
            item.title = validate_title(title)?;
        }
        if let Some(description) = request.description {
            item.description = Some(description);
        }
        if let Some(priority) = request.priority {
            item.priority = priority;
        }
        if let Some(labels) = request.labels {
            item.labels = normalize_labels(labels)?;
        }
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        if !request.external_refs.is_empty() {
            item.external_refs = request.external_refs;
        }
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Updated, now)?;
        Ok((item, event))
    }

    pub fn escalate_policy(
        mut item: WorkItem,
        request: PolicyEscalateRequest,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        validate_item_machine_projection(&item)?;
        let mut state = item.machine_state.clone();
        state.unresolved_blocker_count = item.machine_state.unresolved_blocker_count;
        let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::recover_from_state(state)
            .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::PolicyEscalate {
                expected_revision: request.expected_revision,
                requested_completion_policy: request.completion_policy.to_machine(),
                requested_completion_supervisor_owner_key: request
                    .completion_policy
                    .supervisor_owner_key(),
                requested_completion_reviewer_quorum_threshold: request
                    .completion_policy
                    .reviewer_quorum_threshold(),
            },
        )
        .map_err(|error| {
            if item.revision != request.expected_revision {
                return WorkGraphError::StaleRevision {
                    id: item.id.clone(),
                    expected: request.expected_revision,
                    actual: item.revision,
                };
            }
            WorkGraphError::InvalidTransition(format!("{error:?}"))
        })?;

        let mut admission = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::PolicyEscalationAdmissionClassified {
                admission: emitted,
            } = effect
                && admission.replace(*emitted).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "work item {} emitted multiple policy escalation verdicts",
                    item.id
                )));
            }
        }
        match admission.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "work item {} emitted no policy escalation verdict",
                item.id
            ))
        })? {
            WorkPolicyEscalationAdmissionKind::Admitted => {}
            WorkPolicyEscalationAdmissionKind::Denied => {
                return Err(WorkGraphError::InvalidInput(format!(
                    "completion policy for work item {} can only be monotonically tightened",
                    item.id
                )));
            }
        }

        item.machine_state = dsl_auth.state().clone();
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Updated, now)?;
        Ok((item, event))
    }

    pub fn claim_item(
        item: WorkItem,
        request: ClaimWorkItemRequest,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        Self::claim_ready_item(item, request, now)
    }

    pub fn claim_ready_item(
        item: WorkItem,
        request: ClaimWorkItemRequest,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        Self::claim_item_with_unresolved_blockers(
            item.clone(),
            item.machine_state.unresolved_blocker_count,
            true,
            request,
            now,
        )
    }

    pub fn refresh_eligibility(
        mut item: WorkItem,
        unresolved_blocker_count: u64,
        now: DateTime<Utc>,
    ) -> Result<Option<(WorkItem, WorkGraphEvent)>, WorkGraphError> {
        if item.machine_state.unresolved_blocker_count == unresolved_blocker_count {
            return Ok(None);
        }
        let dsl_state = apply_item_dsl(
            &item,
            unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::RefreshEligibility {
                unresolved_blocker_count,
            },
            None,
        )?;
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Updated, now)?;
        Ok(Some((item, event)))
    }

    pub(crate) fn claim_item_with_unresolved_blockers(
        mut item: WorkItem,
        unresolved_blocker_count: u64,
        child_join_satisfied: bool,
        request: ClaimWorkItemRequest,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let lease_expires_at = normalize_claim_lease(&request, &now)?;
        let owner_key = work_owner_key(&request.owner)?;
        let dsl_state = apply_item_dsl(
            &item,
            unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::Claim {
                expected_revision: request.expected_revision,
                owner_key,
                now_utc_ms: datetime_to_millis(now),
                lease_expires_at_utc_ms: lease_expires_at.map(datetime_to_millis),
                child_join_satisfied,
            },
            Some(request.expected_revision),
        )?;
        item.owner = Some(request.owner.clone());
        item.claim = Some(WorkClaim {
            owner: request.owner,
            claim_revision: Some(dsl_state.revision),
            claimed_at: now,
            lease_expires_at,
            expiry_observed_at: None,
        });
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Claimed, now)?;
        Ok((item, event))
    }

    /// Validate request-carried claim authority before any alternate durable
    /// outcome (such as child-failure propagation) is selected. The Claim DSL
    /// transition remains final authority when a claim is actually admitted.
    pub(crate) fn validate_claim_request(
        request: &ClaimWorkItemRequest,
        now: &DateTime<Utc>,
    ) -> Result<(), WorkGraphError> {
        normalize_claim_lease(request, now)?;
        work_owner_key(&request.owner)?;
        Ok(())
    }

    pub fn release_item(
        mut item: WorkItem,
        request: ReleaseWorkItemRequest,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let dsl_state = apply_item_dsl(
            &item,
            item.machine_state.unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::Release {
                expected_revision: request.expected_revision,
            },
            Some(request.expected_revision),
        )?;
        item.claim = None;
        item.owner = None;
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Released, now)?;
        Ok((item, event))
    }

    pub fn observe_lease_expiry(
        mut item: WorkItem,
        request: ObserveLeaseExpiryRequest,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let state = apply_item_dsl(
            &item,
            item.machine_state.unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::ObserveLeaseExpiry {
                expected_revision: request.expected_revision,
                observed_at_utc_ms: datetime_to_millis(request.observed_at),
            },
            Some(request.expected_revision),
        )?;
        item.claim = None;
        item.owner = None;
        item.machine_state = state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = request.observed_at;
        let event = item_event(&item, WorkGraphEventKind::Released, request.observed_at)?;
        Ok((item, event))
    }

    pub fn observe_readiness(
        mut item: WorkItem,
        request: ObserveReadinessRequest,
        unresolved_blocker_count: u64,
        child_join_satisfied: bool,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let state = apply_item_dsl(
            &item,
            unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::ObserveReadiness {
                expected_revision: request.expected_revision,
                observed_at_utc_ms: datetime_to_millis(request.observed_at),
                child_join_satisfied,
            },
            Some(request.expected_revision),
        )?;
        item.machine_state = state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = request.observed_at;
        let event = item_event(
            &item,
            WorkGraphEventKind::ReadinessObserved,
            request.observed_at,
        )?;
        Ok((item, event))
    }

    pub fn block_item(
        mut item: WorkItem,
        expected_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let dsl_state = apply_item_dsl(
            &item,
            item.machine_state.unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::Block { expected_revision },
            Some(expected_revision),
        )?;
        item.claim = None;
        item.owner = None;
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Blocked, now)?;
        Ok((item, event))
    }

    /// Lift an explicit block at the observed revision. A worker must
    /// still claim the open item through the ordinary eligibility checks.
    pub fn unblock_item(
        mut item: WorkItem,
        expected_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let dsl_state = apply_item_dsl(
            &item,
            item.machine_state.unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::Unblock { expected_revision },
            Some(expected_revision),
        )?;
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Unblocked, now)?;
        Ok((item, event))
    }

    /// Set or clear the item's audience: the machine's `SetAudience`, bound
    /// to the revision the writer read. Nothing else of the item changes.
    /// Whether the writer may set this audience is the host's grant, which
    /// the service checks before it calls this.
    pub fn set_audience(
        mut item: WorkItem,
        expected_revision: u64,
        audience: Option<&crate::WorkAudience>,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let dsl_state = apply_item_dsl(
            &item,
            item.machine_state.unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::SetAudience {
                expected_revision,
                audience: audience.map(crate::WorkAudience::to_machine),
            },
            Some(expected_revision),
        )?;
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Updated, now)?;
        Ok((item, event))
    }

    /// Create a work item that is confidential to `audience` from its first
    /// stored row: the machine's create and its `SetAudience`, before
    /// anything is stored. One `Created` event carries the item as it is
    /// stored, so no row and no event of the item exists without its
    /// audience.
    pub fn create_item_in_audience(
        request: CreateWorkItemRequest,
        realm_id: String,
        namespace: WorkNamespace,
        now: DateTime<Utc>,
        audience: &crate::WorkAudience,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        let (item, _) = Self::create_item(request, realm_id, namespace, now)?;
        let revision = item.revision;
        let (item, _) = Self::set_audience(item, revision, Some(audience), now)?;
        let event = item_event(&item, WorkGraphEventKind::Created, now)?;
        Ok((item, event))
    }

    pub fn close_item(
        mut item: WorkItem,
        request: CloseWorkItemRequest,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        // The lifecycle-class fact "close requires a terminal status" is owned
        // by WorkGraphLifecycleMachine, not this shell. We extract the requested
        // target status as a pure typed observation, drive the machine's
        // admission classifier, and mirror the verdict: AdmittedCompleted ->
        // CloseCompleted, AdmittedCancelled -> CloseCancelled, AdmittedFailed ->
        // CloseFailed, DeniedNonTerminal -> the exact same InvalidTransition
        // rejection. Fails closed.
        let dsl_input = match Self::close_target(request.status)? {
            Some(WorkItemEnd::Completed) => wg_dsl::WorkGraphLifecycleInput::CloseCompleted {
                expected_revision: request.expected_revision,
                at_utc_ms: datetime_to_millis(now),
            },
            Some(WorkItemEnd::Cancelled) => wg_dsl::WorkGraphLifecycleInput::CloseCancelled {
                expected_revision: request.expected_revision,
                at_utc_ms: datetime_to_millis(now),
            },
            Some(WorkItemEnd::Failed) => wg_dsl::WorkGraphLifecycleInput::CloseFailed {
                expected_revision: request.expected_revision,
                at_utc_ms: datetime_to_millis(now),
            },
            None => {
                return Err(WorkGraphError::InvalidTransition(
                    "close requires a terminal status".to_string(),
                ));
            }
        };
        let dsl_state = apply_item_dsl(
            &item,
            item.machine_state.unresolved_blocker_count,
            dsl_input,
            Some(request.expected_revision),
        )?;
        item.claim = None;
        item.owner = None;
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::Closed, now)?;
        Ok((item, event))
    }

    /// Append one evidence ref to the item.
    ///
    /// A ref that withdraws earlier evidence is checked against the item's
    /// current refs before anything changes. The check sees the ref as its
    /// producer stamped it, so goal-confirm evidence is checked with its
    /// confirmation classification.
    pub fn add_evidence(
        mut item: WorkItem,
        request: AddEvidenceRequest,
        now: DateTime<Utc>,
    ) -> Result<(WorkItem, WorkGraphEvent), WorkGraphError> {
        validate_evidence_withdrawals(&item.evidence_refs, &request.evidence)?;
        let evidence_kind = request
            .evidence
            .confirmation_kind
            .unwrap_or(crate::types::WorkEvidenceKind::SelfAttest)
            .to_machine();
        let confirming_owner_key = request
            .evidence
            .confirming_owner_key
            .as_ref()
            .map(crate::types::work_owner_key_to_machine);
        let dsl_state = apply_item_dsl(
            &item,
            item.machine_state.unresolved_blocker_count,
            wg_dsl::WorkGraphLifecycleInput::AddEvidence {
                expected_revision: request.expected_revision,
                evidence_kind,
                confirming_owner_key,
            },
            Some(request.expected_revision),
        )?;
        item.evidence_refs.push(request.evidence);
        item.machine_state = dsl_state;
        sync_item_from_machine_state(&mut item)?;
        item.updated_at = now;
        let event = item_event(&item, WorkGraphEventKind::EvidenceAdded, now)?;
        Ok((item, event))
    }

    /// Classify whether a work item is ready to claim at `now`.
    ///
    /// The shell extracts only the raw wall-clock `now` (a pure observation) and
    /// drives the canonical `WorkGraphLifecycleMachine`'s `ClassifyReadiness`
    /// input over the item's recovered machine state. The machine owns the
    /// readiness POLICY — reproducing exactly the `Claim` transition guards
    /// (`ClaimOpen` / `ClaimExpiredInProgress`) — and emits the verdict; this
    /// function mirrors the emitted `WorkItemReadinessClassified.ready`, failing
    /// closed if the machine refuses or emits no verdict. It decides nothing.
    pub fn classify_readiness(item: &WorkItem, now: DateTime<Utc>) -> Result<bool, WorkGraphError> {
        Self::classify_readiness_with_child_join(item, now, true)
    }

    pub fn classify_readiness_with_child_join(
        item: &WorkItem,
        now: DateTime<Utc>,
        child_join_satisfied: bool,
    ) -> Result<bool, WorkGraphError> {
        Self::classify_readiness_from_observation(
            item,
            now,
            item.machine_state.unresolved_blocker_count,
            child_join_satisfied,
        )
    }

    /// Classify readiness from one graph observation without persisting a
    /// cached blocker count. Admission callers must make the observation and
    /// mutation under one store transaction.
    pub fn classify_readiness_from_observation(
        item: &WorkItem,
        now: DateTime<Utc>,
        unresolved_blocker_count: u64,
        child_join_satisfied: bool,
    ) -> Result<bool, WorkGraphError> {
        validate_item_machine_projection(item)?;
        let mut observed_state = item.machine_state.clone();
        observed_state.unresolved_blocker_count = unresolved_blocker_count;
        let mut dsl_auth =
            wg_dsl::WorkGraphLifecycleMachineAuthority::recover_from_state(observed_state)
                .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut dsl_auth,
            wg_dsl::WorkGraphLifecycleInput::ClassifyReadiness {
                now_utc_ms: datetime_to_millis(now),
                child_join_satisfied,
            },
        )
        .map_err(|error| {
            WorkGraphError::InvalidTransition(format!(
                "work item {} refused readiness classification: {error:?}",
                item.id
            ))
        })?;

        let mut classified = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::WorkItemReadinessClassified { ready } = effect
                && classified.replace(*ready).is_some()
            {
                return Err(WorkGraphError::Store(format!(
                    "work item {} emitted multiple readiness verdicts",
                    item.id
                )));
            }
        }

        classified.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "work item {} emitted no readiness verdict",
                item.id
            ))
        })
    }

    pub fn classify_child_join(
        item: &WorkItem,
        active_child_count: u64,
        failed_child_count: u64,
        cancelled_child_count: u64,
    ) -> Result<ChildJoinDisposition, WorkGraphError> {
        validate_item_machine_projection(item)?;
        let mut authority = wg_dsl::WorkGraphLifecycleMachineAuthority::recover_from_state(
            item.machine_state.clone(),
        )
        .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
        let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
            &mut authority,
            wg_dsl::WorkGraphLifecycleInput::ClassifyChildJoin {
                active_child_count,
                failed_child_count,
                cancelled_child_count,
            },
        )
        .map_err(|error| {
            WorkGraphError::InvalidTransition(format!(
                "work item {} refused child-join classification: {error:?}",
                item.id
            ))
        })?;
        let mut disposition = None;
        for effect in transition.effects() {
            if let wg_dsl::WorkGraphLifecycleEffect::ChildJoinClassified {
                disposition: emitted,
            } = effect
            {
                let mapped = match emitted {
                    wg_dsl::ChildJoinDisposition::Waiting => ChildJoinDisposition::Waiting,
                    wg_dsl::ChildJoinDisposition::Satisfied => ChildJoinDisposition::Satisfied,
                    wg_dsl::ChildJoinDisposition::PropagateFailure => {
                        ChildJoinDisposition::PropagateFailure
                    }
                    wg_dsl::ChildJoinDisposition::PropagateCancellation => {
                        ChildJoinDisposition::PropagateCancellation
                    }
                };
                if disposition.replace(mapped).is_some() {
                    return Err(WorkGraphError::Store(format!(
                        "work item {} emitted multiple child-join verdicts",
                        item.id
                    )));
                }
            }
        }
        disposition.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "work item {} emitted no child-join verdict",
                item.id
            ))
        })
    }

    /// Mirror the machine-owned readiness verdict as a `bool`, failing closed.
    ///
    /// The readiness verdict belongs to the canonical
    /// `WorkGraphLifecycleMachine` (see
    /// [`WorkGraphMachine::classify_readiness`]). This filter-facing projection
    /// mirrors the machine bool; if the machine refuses to classify, it fails
    /// closed by treating the item as NOT ready so an unclassifiable item is
    /// never offered as claimable work.
    pub fn is_ready(item: &WorkItem, now: DateTime<Utc>) -> bool {
        Self::classify_readiness(item, now).unwrap_or(false)
    }

    pub fn ready_items(items: Vec<WorkItem>, now: DateTime<Utc>) -> Vec<WorkItem> {
        items
            .into_iter()
            .filter(|item| Self::is_ready(item, now))
            .collect()
    }

    pub fn validate_link(
        edge: &WorkEdge,
        existing_items: &[WorkItem],
        existing_edges: &[WorkEdge],
    ) -> Result<(), WorkGraphError> {
        let topology_state = topology_state(existing_items, existing_edges, &edge.to_id);
        apply_link_validation_dsl(
            topology_state,
            wg_dsl::WorkGraphLifecycleInput::ValidateLink {
                kind: dsl_edge_kind(edge.kind),
                from_item_key: work_item_key(&edge.from_id),
                to_item_key: work_item_key(&edge.to_id),
                edge_key: work_edge_key(edge.kind, &edge.from_id, &edge.to_id),
                reverse_path_key: dependency_path_key(edge.kind, &edge.to_id, &edge.from_id),
            },
        )?;
        Ok(())
    }
}

/// Pure typed extraction of a `WorkGraphError` into the machine's typed
/// error-kind discriminant. This is a 1:1 variant->kind map with NO grouping;
/// the many-to-one variant->public-class POLICY lives in the canonical
/// `WorkGraphLifecycleMachine`, not here.
fn work_graph_error_kind(error: &WorkGraphError) -> wg_dsl::WorkGraphErrorKind {
    match error {
        WorkGraphError::NotFound { .. } => wg_dsl::WorkGraphErrorKind::NotFound,
        WorkGraphError::AttentionNotFound { .. } => wg_dsl::WorkGraphErrorKind::AttentionNotFound,
        WorkGraphError::StaleRevision { .. } => wg_dsl::WorkGraphErrorKind::StaleRevision,
        WorkGraphError::Conflict(_) => wg_dsl::WorkGraphErrorKind::Conflict,
        WorkGraphError::InvalidTransition(_) => wg_dsl::WorkGraphErrorKind::InvalidTransition,
        WorkGraphError::InvalidInput(_) => wg_dsl::WorkGraphErrorKind::InvalidInput,
        WorkGraphError::InvalidTimestampMillis { .. } => {
            wg_dsl::WorkGraphErrorKind::InvalidTimestampMillis
        }
        WorkGraphError::Store(_) => wg_dsl::WorkGraphErrorKind::Store,
        WorkGraphError::BackingStoreUnavailable { .. } => {
            wg_dsl::WorkGraphErrorKind::BackingStoreUnavailable
        }
        WorkGraphError::NamespaceAssignmentRequired { .. } => {
            wg_dsl::WorkGraphErrorKind::NamespaceAssignmentRequired
        }
        WorkGraphError::UnsupportedBackend(_) => wg_dsl::WorkGraphErrorKind::UnsupportedBackend,
        WorkGraphError::AttentionTargetRealmMismatch { .. } => {
            wg_dsl::WorkGraphErrorKind::AttentionTargetRealmMismatch
        }
        WorkGraphError::UnpairedAdmissionIdentity { .. } => {
            wg_dsl::WorkGraphErrorKind::UnpairedAdmissionIdentity
        }
        WorkGraphError::SchemaMismatch { .. } => wg_dsl::WorkGraphErrorKind::SchemaMismatch,
        WorkGraphError::AttentionMarkNotMade { .. } => {
            wg_dsl::WorkGraphErrorKind::AttentionMarkNotMade
        }
        WorkGraphError::CommitNotKnown { .. } => wg_dsl::WorkGraphErrorKind::CommitNotKnown,
    }
}

pub(crate) fn completion_policy_name(policy: &WorkCompletionPolicy) -> &'static str {
    match policy {
        WorkCompletionPolicy::SelfAttest => "self_attest",
        WorkCompletionPolicy::HostConfirmed => "host_confirmed",
        WorkCompletionPolicy::PrincipalConfirmed => "principal_confirmed",
        WorkCompletionPolicy::Supervisor { .. } => "supervisor",
        WorkCompletionPolicy::ReviewerQuorum { .. } => "reviewer_quorum",
    }
}

fn validate_title(title: String) -> Result<String, WorkGraphError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(WorkGraphError::InvalidInput(
            "work item title must not be empty".to_string(),
        ));
    }
    Ok(title.to_string())
}

fn normalize_labels(labels: BTreeSet<String>) -> Result<BTreeSet<String>, WorkGraphError> {
    let mut normalized = BTreeSet::new();
    for label in labels {
        let label = label.trim();
        if label.is_empty() {
            return Err(WorkGraphError::InvalidInput(
                "work item labels must not be empty".to_string(),
            ));
        }
        normalized.insert(label.to_string());
    }
    Ok(normalized)
}

/// Admission rules of a typed evidence withdrawal, checked against `prior`,
/// the evidence that precedes `evidence` on its item: the item's refs for an
/// addition, the earlier refs of the request for a create.
///
/// A ref withdraws earlier evidence by listing ids in `withdraws`, and a ref
/// is withdrawn when a later ref on the item lists its id. Every listed id
/// must name at least one earlier ref and never the withdrawing ref's own
/// id; every earlier ref with that id must be ordinary evidence that itself
/// withdraws nothing (a withdrawal covers every earlier ref with the id).
/// Withdrawing an id again is allowed.
///
/// Confirmation evidence and execution evidence cannot be withdrawn, and a
/// withdrawing ref carries neither classification. These two rules keep a
/// withdrawal out of every machine decision: completion-policy accounting
/// and the execution bridge never read a withdrawn ref, so "withdrawn" stays
/// derived data over append-only refs, not a lifecycle fact. Withdrawing
/// confirmation or execution evidence would be a lifecycle change and
/// belongs to the machines.
fn validate_evidence_withdrawals(
    prior: &[WorkEvidenceRef],
    evidence: &WorkEvidenceRef,
) -> Result<(), WorkGraphError> {
    if evidence.withdraws.is_empty() {
        return Ok(());
    }
    if evidence.confirmation_classification().is_some() {
        return Err(WorkGraphError::InvalidInput(format!(
            "evidence {} withdraws earlier evidence, so it cannot carry a confirmation classification",
            evidence.id
        )));
    }
    if evidence.execution_binding_id.is_some() {
        return Err(WorkGraphError::InvalidInput(format!(
            "evidence {} withdraws earlier evidence, so it cannot carry execution provenance",
            evidence.id
        )));
    }
    for target in &evidence.withdraws {
        if *target == evidence.id {
            return Err(WorkGraphError::InvalidInput(format!(
                "evidence {target} cannot withdraw itself"
            )));
        }
        let mut named = false;
        for earlier in prior.iter().filter(|earlier| earlier.id == *target) {
            named = true;
            if earlier.confirmation_classification().is_some() {
                return Err(WorkGraphError::InvalidInput(format!(
                    "evidence {target} is confirmation evidence and cannot be withdrawn"
                )));
            }
            if earlier.execution_binding_id.is_some() {
                return Err(WorkGraphError::InvalidInput(format!(
                    "evidence {target} is execution evidence and cannot be withdrawn"
                )));
            }
            if !earlier.withdraws.is_empty() {
                return Err(WorkGraphError::InvalidInput(format!(
                    "evidence {target} is itself a withdrawal and cannot be withdrawn"
                )));
            }
        }
        if !named {
            return Err(WorkGraphError::InvalidInput(format!(
                "evidence {} withdraws {target}, but no earlier evidence on this item has that id",
                evidence.id
            )));
        }
    }
    Ok(())
}

/// Apply a create input and return the new lifecycle state together with the
/// admission identity its `Created` effect carries (exactly one such effect is
/// required).
pub(crate) fn apply_new_item_dsl_created(
    input: wg_dsl::WorkGraphLifecycleInput,
) -> Result<
    (
        wg_dsl::WorkGraphLifecycleMachineState,
        (
            Option<wg_dsl::WorkAdmissionKeyRef>,
            Option<wg_dsl::WorkAdmissionDigestRef>,
        ),
    ),
    WorkGraphError,
> {
    // Pure typed extraction for the refusal's payload; the machine decides
    // whether the identity is refused.
    let (admission_key_present, request_digest_present) = match &input {
        wg_dsl::WorkGraphLifecycleInput::CreateOpen {
            admission_key,
            admission_request_digest,
            ..
        }
        | wg_dsl::WorkGraphLifecycleInput::CreateBlocked {
            admission_key,
            admission_request_digest,
            ..
        } => (admission_key.is_some(), admission_request_digest.is_some()),
        _ => (false, false),
    };
    let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::new();
    let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(&mut dsl_auth, input)
        .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
    if transition.effects().iter().any(|effect| {
        matches!(
            effect,
            wg_dsl::WorkGraphLifecycleEffect::UnpairedAdmissionIdentityRejected
        )
    }) {
        return Err(WorkGraphError::UnpairedAdmissionIdentity {
            admission_key_present,
            request_digest_present,
        });
    }
    let mut created = None;
    for effect in transition.effects() {
        if let wg_dsl::WorkGraphLifecycleEffect::Created {
            admission_key,
            admission_request_digest,
        } = effect
            && created
                .replace((admission_key.clone(), admission_request_digest.clone()))
                .is_some()
        {
            return Err(WorkGraphError::Store(
                "WorkGraphLifecycle create emitted multiple Created effects".to_string(),
            ));
        }
    }
    let created = created.ok_or_else(|| {
        WorkGraphError::Store("WorkGraphLifecycle create emitted no Created effect".to_string())
    })?;
    Ok((dsl_auth.state().clone(), created))
}

/// Realize the `work_item_create_binds_admission` route: drive a fresh
/// `WorkItemAdmissionMachine` with the identity the lifecycle `Created` effect
/// carried. Exactly one `Bound` effect is required.
fn bind_item_admission(
    (admission_key, request_digest): (
        Option<wg_dsl::WorkAdmissionKeyRef>,
        Option<wg_dsl::WorkAdmissionDigestRef>,
    ),
) -> Result<WorkItemAdmissionState, WorkGraphError> {
    let mut dsl_auth = admission_dsl::WorkItemAdmissionMachineAuthority::new();
    let transition = admission_dsl::WorkItemAdmissionMachineMutator::apply(
        &mut dsl_auth,
        admission_dsl::WorkItemAdmissionInput::Bind {
            admission_key,
            request_digest,
        },
    )
    .map_err(|error| WorkGraphError::InvalidInput(format!("{error:?}")))?;
    let bound = transition
        .effects()
        .iter()
        .filter(|effect| matches!(effect, admission_dsl::WorkItemAdmissionEffect::Bound { .. }))
        .count();
    if bound != 1 {
        return Err(WorkGraphError::Store(format!(
            "WorkItemAdmission bind emitted {bound} Bound effects"
        )));
    }
    Ok(dsl_auth.state().clone())
}

/// Resolve whether a requested INITIAL work status is an admissible creation
/// state.
///
/// The shell performs only a pure typed extraction of the requested
/// `WorkStatus` into the machine's `WorkLifecycleState` observation. The
/// creation POLICY "a new work item may only start open or blocked" is owned by
/// the canonical `WorkGraphLifecycleMachine`: this drives its
/// `ClassifyCreateStatusAdmission` input over a fresh authority and mirrors the
/// emitted `CreateStatusAdmissionClassified` verdict. The shell decides nothing
/// and fails closed if the machine refuses or emits no verdict.
fn classify_create_status_admission(
    status: WorkStatus,
) -> Result<wg_dsl::WorkCreateStatusAdmissionKind, WorkGraphError> {
    let requested_status = crate::types::work_lifecycle_state_from_status(status);
    let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::new();
    let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
        &mut dsl_auth,
        wg_dsl::WorkGraphLifecycleInput::ClassifyCreateStatusAdmission { requested_status },
    )
    .map_err(|error| {
        WorkGraphError::InvalidTransition(format!(
            "WorkGraphLifecycle refused create-status admission for {requested_status:?}: {error:?}"
        ))
    })?;

    let mut admission = None;
    for effect in transition.effects() {
        if let wg_dsl::WorkGraphLifecycleEffect::CreateStatusAdmissionClassified {
            admission: emitted,
        } = effect
            && admission.replace(*emitted).is_some()
        {
            return Err(WorkGraphError::Store(format!(
                "WorkGraphLifecycle create-status admission emitted multiple verdicts for {requested_status:?}"
            )));
        }
    }

    admission.ok_or_else(|| {
        WorkGraphError::Store(format!(
            "WorkGraphLifecycle create-status admission emitted no verdict for {requested_status:?}"
        ))
    })
}

/// Resolve whether a requested target lifecycle status is an admissible CLOSE
/// target.
///
/// The shell performs only a pure typed extraction of the requested
/// `WorkStatus` into the machine's `WorkLifecycleState` observation. The
/// lifecycle-class fact "close requires a terminal status" is owned by the
/// canonical `WorkGraphLifecycleMachine`: this drives its
/// `ClassifyCloseStatusAdmission` input over a fresh authority and mirrors the
/// emitted `CloseStatusAdmissionClassified` verdict. The shell decides nothing
/// and fails closed if the machine refuses or emits no verdict.
fn classify_close_status_admission(
    status: WorkStatus,
) -> Result<wg_dsl::WorkCloseStatusAdmissionKind, WorkGraphError> {
    let requested_status = crate::types::work_lifecycle_state_from_status(status);
    let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::new();
    let transition = wg_dsl::WorkGraphLifecycleMachineMutator::apply(
        &mut dsl_auth,
        wg_dsl::WorkGraphLifecycleInput::ClassifyCloseStatusAdmission { requested_status },
    )
    .map_err(|error| {
        WorkGraphError::InvalidTransition(format!(
            "WorkGraphLifecycle refused close-status admission for {requested_status:?}: {error:?}"
        ))
    })?;

    let mut admission = None;
    for effect in transition.effects() {
        if let wg_dsl::WorkGraphLifecycleEffect::CloseStatusAdmissionClassified {
            admission: emitted,
        } = effect
            && admission.replace(*emitted).is_some()
        {
            return Err(WorkGraphError::Store(format!(
                "WorkGraphLifecycle close-status admission emitted multiple verdicts for {requested_status:?}"
            )));
        }
    }

    admission.ok_or_else(|| {
        WorkGraphError::Store(format!(
            "WorkGraphLifecycle close-status admission emitted no verdict for {requested_status:?}"
        ))
    })
}

fn apply_link_validation_dsl(
    state: WorkGraphMachineState,
    input: wg_dsl::WorkGraphLifecycleInput,
) -> Result<(), WorkGraphError> {
    let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::recover_from_state(state)
        .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
    wg_dsl::WorkGraphLifecycleMachineMutator::apply(&mut dsl_auth, input)
        .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
    Ok(())
}

fn apply_attention_dsl(
    binding: &WorkAttentionBinding,
    input: attention_dsl::WorkAttentionLifecycleInput,
    expected_revision: Option<u64>,
) -> Result<attention_dsl::WorkAttentionLifecycleMachineState, WorkGraphError> {
    let mut dsl_auth = attention_dsl::WorkAttentionLifecycleMachineAuthority::recover_from_state(
        binding.machine_state.clone(),
    )
    .map_err(|error| {
        WorkGraphError::InvalidTransition(format!(
            "attention binding {} refused recovery: {error:?}",
            binding.binding_id
        ))
    })?;
    attention_dsl::WorkAttentionLifecycleMachineMutator::apply(&mut dsl_auth, input).map_err(
        |error| {
            if let Some(expected) = expected_revision
                && binding.machine_state.revision != expected
            {
                return WorkGraphError::StaleRevision {
                    id: binding.work_ref.item_id.clone(),
                    expected,
                    actual: binding.machine_state.revision,
                };
            }
            WorkGraphError::InvalidTransition(format!(
                "attention binding {} refused transition: {error:?}",
                binding.binding_id
            ))
        },
    )?;
    Ok(dsl_auth.state().clone())
}

fn apply_item_dsl(
    item: &WorkItem,
    unresolved_blocker_count: u64,
    input: wg_dsl::WorkGraphLifecycleInput,
    expected_revision: Option<u64>,
) -> Result<WorkGraphMachineState, WorkGraphError> {
    validate_item_machine_projection(item)?;
    let mut state = item.machine_state.clone();
    state.unresolved_blocker_count = unresolved_blocker_count;
    let mut dsl_auth = wg_dsl::WorkGraphLifecycleMachineAuthority::recover_from_state(state)
        .map_err(|error| WorkGraphError::InvalidTransition(format!("{error:?}")))?;
    wg_dsl::WorkGraphLifecycleMachineMutator::apply(&mut dsl_auth, input).map_err(|error| {
        if let Some(expected) = expected_revision
            && item.revision != expected
        {
            return WorkGraphError::StaleRevision {
                id: item.id.clone(),
                expected,
                actual: item.revision,
            };
        }
        WorkGraphError::InvalidTransition(format!("{error:?}"))
    })?;
    Ok(dsl_auth.state().clone())
}

fn sync_attention_from_machine_state(binding: &mut WorkAttentionBinding) {
    binding.status = match binding.machine_state.lifecycle_phase {
        attention_dsl::WorkAttentionLifecycleState::Active => WorkAttentionStatus::Active,
        attention_dsl::WorkAttentionLifecycleState::Paused => WorkAttentionStatus::Paused {
            until: binding
                .machine_state
                .paused_until_utc_ms
                .and_then(millis_to_datetime),
        },
        attention_dsl::WorkAttentionLifecycleState::Superseded => WorkAttentionStatus::Superseded,
        attention_dsl::WorkAttentionLifecycleState::Stopped => WorkAttentionStatus::Stopped,
    };
}

fn work_status_from_dsl(status: wg_dsl::WorkLifecycleState) -> Result<WorkStatus, WorkGraphError> {
    match status {
        wg_dsl::WorkLifecycleState::Open => Ok(WorkStatus::Open),
        wg_dsl::WorkLifecycleState::InProgress => Ok(WorkStatus::InProgress),
        wg_dsl::WorkLifecycleState::Blocked => Ok(WorkStatus::Blocked),
        wg_dsl::WorkLifecycleState::Completed => Ok(WorkStatus::Completed),
        wg_dsl::WorkLifecycleState::Cancelled => Ok(WorkStatus::Cancelled),
        wg_dsl::WorkLifecycleState::Failed => Ok(WorkStatus::Failed),
        wg_dsl::WorkLifecycleState::Absent => Err(WorkGraphError::InvalidTransition(
            "work item lifecycle state is absent".to_string(),
        )),
    }
}

fn sync_item_from_machine_state(item: &mut WorkItem) -> Result<(), WorkGraphError> {
    item.status = work_status_from_dsl(item.machine_state.lifecycle_phase)?;
    item.revision = item.machine_state.revision;
    item.due_at = item
        .machine_state
        .due_at_utc_ms
        .and_then(millis_to_datetime);
    item.not_before = item
        .machine_state
        .not_before_utc_ms
        .and_then(millis_to_datetime);
    item.snoozed_until = item
        .machine_state
        .snoozed_until_utc_ms
        .and_then(millis_to_datetime);
    item.completion_policy = crate::types::WorkCompletionPolicy::from_machine(
        item.machine_state.completion_policy,
        item.machine_state.completion_supervisor_owner_key.clone(),
        item.machine_state.completion_reviewer_quorum_threshold,
    );
    item.failed_child_join_policy =
        failed_child_join_policy_from_dsl(item.machine_state.failed_child_join_policy);
    item.cancelled_child_join_policy =
        cancelled_child_join_policy_from_dsl(item.machine_state.cancelled_child_join_policy);
    item.terminal_at = item
        .machine_state
        .terminal_at_utc_ms
        .and_then(millis_to_datetime);
    Ok(())
}

fn validate_item_machine_projection(item: &WorkItem) -> Result<(), WorkGraphError> {
    let status = work_status_from_dsl(item.machine_state.lifecycle_phase)?;
    if item.status != status {
        return Err(WorkGraphError::Store(format!(
            "work item {} status projection {:?} does not match machine state {:?}",
            item.id, item.status, status
        )));
    }
    if item.revision != item.machine_state.revision {
        return Err(WorkGraphError::Store(format!(
            "work item {} revision projection {} does not match machine state {}",
            item.id, item.revision, item.machine_state.revision
        )));
    }
    if item.due_at.map(datetime_to_millis) != item.machine_state.due_at_utc_ms {
        return Err(WorkGraphError::Store(format!(
            "work item {} due_at projection does not match machine state",
            item.id
        )));
    }
    if item.not_before.map(datetime_to_millis) != item.machine_state.not_before_utc_ms {
        return Err(WorkGraphError::Store(format!(
            "work item {} not_before projection does not match machine state",
            item.id
        )));
    }
    if item.snoozed_until.map(datetime_to_millis) != item.machine_state.snoozed_until_utc_ms {
        return Err(WorkGraphError::Store(format!(
            "work item {} snoozed_until projection does not match machine state",
            item.id
        )));
    }
    if item.completion_policy
        != crate::types::WorkCompletionPolicy::from_machine(
            item.machine_state.completion_policy,
            item.machine_state.completion_supervisor_owner_key.clone(),
            item.machine_state.completion_reviewer_quorum_threshold,
        )
    {
        return Err(WorkGraphError::Store(format!(
            "work item {} completion_policy projection does not match machine state",
            item.id
        )));
    }
    if item.failed_child_join_policy
        != failed_child_join_policy_from_dsl(item.machine_state.failed_child_join_policy)
    {
        return Err(WorkGraphError::Store(format!(
            "work item {} failed_child_join_policy projection does not match machine state",
            item.id
        )));
    }
    if item.cancelled_child_join_policy
        != cancelled_child_join_policy_from_dsl(item.machine_state.cancelled_child_join_policy)
    {
        return Err(WorkGraphError::Store(format!(
            "work item {} cancelled_child_join_policy projection does not match machine state",
            item.id
        )));
    }
    if item.terminal_at.map(datetime_to_millis) != item.machine_state.terminal_at_utc_ms {
        return Err(WorkGraphError::Store(format!(
            "work item {} terminal_at projection does not match machine state",
            item.id
        )));
    }
    if let Some(claim) = &item.claim {
        let claim_owner_key = work_owner_key(&claim.owner)?;
        if item.machine_state.claim_owner_key.as_ref() != Some(&claim_owner_key) {
            return Err(WorkGraphError::Store(format!(
                "work item {} claim owner projection does not match machine state",
                item.id
            )));
        }
        if item.machine_state.claimed_at_utc_ms != Some(datetime_to_millis(claim.claimed_at)) {
            return Err(WorkGraphError::Store(format!(
                "work item {} claim time projection does not match machine state",
                item.id
            )));
        }
        if item.machine_state.lease_expires_at_utc_ms
            != claim.lease_expires_at.map(datetime_to_millis)
        {
            return Err(WorkGraphError::Store(format!(
                "work item {} claim lease projection does not match machine state",
                item.id
            )));
        }
    } else if item.machine_state.claim_owner_key.is_some()
        || item.machine_state.claimed_at_utc_ms.is_some()
        || item.machine_state.lease_expires_at_utc_ms.is_some()
    {
        return Err(WorkGraphError::Store(format!(
            "work item {} machine state has a claim without a claim projection",
            item.id
        )));
    }
    Ok(())
}

pub(crate) fn work_owner_key(
    owner: &crate::types::WorkOwner,
) -> Result<wg_dsl::WorkOwnerKey, WorkGraphError> {
    let kind = match owner.key.kind {
        crate::types::WorkOwnerKind::Principal => wg_dsl::WorkOwnerKind::Principal,
        crate::types::WorkOwnerKind::Agent => wg_dsl::WorkOwnerKind::Agent,
        crate::types::WorkOwnerKind::Session => wg_dsl::WorkOwnerKind::Session,
        crate::types::WorkOwnerKind::Mob => wg_dsl::WorkOwnerKind::Mob,
        crate::types::WorkOwnerKind::Label => wg_dsl::WorkOwnerKind::Label,
    };
    Ok(wg_dsl::WorkOwnerKey {
        kind,
        id: owner.key.id.clone(),
    })
}

fn failed_child_join_policy_to_dsl(policy: FailedChildJoinPolicy) -> wg_dsl::FailedChildJoinPolicy {
    match policy {
        FailedChildJoinPolicy::RequireSuccess => wg_dsl::FailedChildJoinPolicy::RequireSuccess,
        FailedChildJoinPolicy::Propagate => wg_dsl::FailedChildJoinPolicy::Propagate,
        FailedChildJoinPolicy::Accept => wg_dsl::FailedChildJoinPolicy::Accept,
    }
}

fn failed_child_join_policy_from_dsl(
    policy: wg_dsl::FailedChildJoinPolicy,
) -> FailedChildJoinPolicy {
    match policy {
        wg_dsl::FailedChildJoinPolicy::RequireSuccess => FailedChildJoinPolicy::RequireSuccess,
        wg_dsl::FailedChildJoinPolicy::Propagate => FailedChildJoinPolicy::Propagate,
        wg_dsl::FailedChildJoinPolicy::Accept => FailedChildJoinPolicy::Accept,
    }
}

fn cancelled_child_join_policy_to_dsl(
    policy: CancelledChildJoinPolicy,
) -> wg_dsl::CancelledChildJoinPolicy {
    match policy {
        CancelledChildJoinPolicy::RequireSuccess => {
            wg_dsl::CancelledChildJoinPolicy::RequireSuccess
        }
        CancelledChildJoinPolicy::Propagate => wg_dsl::CancelledChildJoinPolicy::Propagate,
        CancelledChildJoinPolicy::Accept => wg_dsl::CancelledChildJoinPolicy::Accept,
    }
}

fn cancelled_child_join_policy_from_dsl(
    policy: wg_dsl::CancelledChildJoinPolicy,
) -> CancelledChildJoinPolicy {
    match policy {
        wg_dsl::CancelledChildJoinPolicy::RequireSuccess => {
            CancelledChildJoinPolicy::RequireSuccess
        }
        wg_dsl::CancelledChildJoinPolicy::Propagate => CancelledChildJoinPolicy::Propagate,
        wg_dsl::CancelledChildJoinPolicy::Accept => CancelledChildJoinPolicy::Accept,
    }
}

fn topology_state(
    existing_items: &[WorkItem],
    existing_edges: &[WorkEdge],
    start: &WorkItemId,
) -> WorkGraphMachineState {
    // Both dependency kinds point from prerequisite to dependent. A path
    // may alternate between them. Project the paths from the proposed
    // target into each guard's key space, leaving admission to ValidateLink.
    let reachable = dependency_reachability(existing_edges, start);
    let paths = |kind| {
        reachable
            .iter()
            .map(|target| dependency_path_key(kind, start, target))
            .collect()
    };
    WorkGraphMachineState {
        topology_item_keys: existing_items
            .iter()
            .map(|item| work_item_key(&item.id))
            .collect(),
        topology_edge_keys: existing_edges
            .iter()
            .map(|edge| work_edge_key(edge.kind, &edge.from_id, &edge.to_id))
            .collect(),
        blocks_reachability: paths(WorkEdgeKind::Blocks),
        parent_reachability: paths(WorkEdgeKind::Parent),
        ..Default::default()
    }
}

fn dependency_reachability<'a>(
    edges: &'a [WorkEdge],
    start: &WorkItemId,
) -> BTreeSet<&'a WorkItemId> {
    let mut adjacency = BTreeMap::<&WorkItemId, Vec<&WorkItemId>>::new();
    for edge in edges {
        if matches!(edge.kind, WorkEdgeKind::Blocks | WorkEdgeKind::Parent) {
            adjacency
                .entry(&edge.from_id)
                .or_default()
                .push(&edge.to_id);
        }
    }
    let mut seen = BTreeSet::new();
    let mut stack = adjacency.remove(start).unwrap_or_default();
    while let Some(current) = stack.pop() {
        if seen.insert(current)
            && let Some(targets) = adjacency.remove(current)
        {
            stack.extend(targets);
        }
    }
    seen
}

fn work_item_key(id: &WorkItemId) -> wg_dsl::WorkItemKey {
    wg_dsl::WorkItemKey(id.as_str().to_string())
}

fn work_edge_key(
    kind: WorkEdgeKind,
    from_id: &WorkItemId,
    to_id: &WorkItemId,
) -> wg_dsl::WorkEdgeKey {
    wg_dsl::WorkEdgeKey(format!(
        "{}:{}:{}",
        edge_kind_key(kind),
        from_id.as_str(),
        to_id.as_str()
    ))
}

fn dependency_path_key(
    kind: WorkEdgeKind,
    from_id: &WorkItemId,
    to_id: &WorkItemId,
) -> wg_dsl::WorkDependencyPathKey {
    wg_dsl::WorkDependencyPathKey(format!(
        "{}:{}:{}",
        edge_kind_key(kind),
        from_id.as_str(),
        to_id.as_str()
    ))
}

fn dsl_edge_kind(kind: WorkEdgeKind) -> wg_dsl::WorkEdgeKind {
    match kind {
        WorkEdgeKind::Blocks => wg_dsl::WorkEdgeKind::Blocks,
        WorkEdgeKind::Parent => wg_dsl::WorkEdgeKind::Parent,
        WorkEdgeKind::Related => wg_dsl::WorkEdgeKind::Related,
        WorkEdgeKind::Supersedes => wg_dsl::WorkEdgeKind::Supersedes,
        WorkEdgeKind::DerivedFrom => wg_dsl::WorkEdgeKind::DerivedFrom,
    }
}

fn edge_kind_key(kind: WorkEdgeKind) -> &'static str {
    match kind {
        WorkEdgeKind::Blocks => "blocks",
        WorkEdgeKind::Parent => "parent",
        WorkEdgeKind::Related => "related",
        WorkEdgeKind::Supersedes => "supersedes",
        WorkEdgeKind::DerivedFrom => "derived_from",
    }
}

pub(crate) fn datetime_to_millis(dt: DateTime<Utc>) -> u64 {
    u64::try_from(dt.timestamp_millis()).unwrap_or(0)
}

fn millis_to_datetime(ms: u64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(i64::try_from(ms).ok()?)
}

fn item_event(
    item: &WorkItem,
    kind: WorkGraphEventKind,
    at: DateTime<Utc>,
) -> Result<WorkGraphEvent, WorkGraphError> {
    Ok(WorkGraphEvent::item(
        item.realm_id.clone(),
        item.namespace.clone(),
        item.id.clone(),
        kind,
        at,
        json!({ "item": item }),
    ))
}

fn normalize_claim_lease(
    request: &ClaimWorkItemRequest,
    now: &DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, WorkGraphError> {
    match (request.lease_seconds, request.lease_expires_at) {
        (Some(_), Some(_)) => Err(WorkGraphError::InvalidInput(
            "claim lease_seconds and lease_expires_at are mutually exclusive".to_string(),
        )),
        (Some(seconds), None) => {
            if seconds == 0 || seconds > crate::types::MAX_WORK_CLAIM_LEASE_SECONDS {
                return Err(WorkGraphError::InvalidInput(format!(
                    "claim lease_seconds must be between 1 and {}",
                    crate::types::MAX_WORK_CLAIM_LEASE_SECONDS
                )));
            }
            let seconds = i64::try_from(seconds).map_err(|_| {
                WorkGraphError::InvalidInput(
                    "claim lease_seconds exceeds the representable duration range".to_string(),
                )
            })?;
            now.checked_add_signed(Duration::seconds(seconds))
                .map(Some)
                .ok_or_else(|| {
                    WorkGraphError::InvalidInput(
                        "claim lease_seconds exceeds the representable timestamp range".to_string(),
                    )
                })
        }
        (None, Some(expires_at)) if expires_at <= *now => Err(WorkGraphError::InvalidInput(
            "claim lease_expires_at must be strictly later than the claim observation time"
                .to_string(),
        )),
        (None, lease_expires_at) => Ok(lease_expires_at),
    }
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::redundant_clone
)]
mod tests {
    use super::*;
    use crate::types::{
        AddEvidenceRequest, ClaimWorkItemRequest, CloseWorkItemRequest, UpdateWorkItemRequest,
        WorkEvidenceKind, WorkEvidenceRef, WorkOwner, WorkOwnerKey,
    };

    fn create(title: &str, now: DateTime<Utc>) -> WorkItem {
        create_with_policy(title, WorkCompletionPolicy::SelfAttest, now)
    }

    fn create_with_policy(
        title: &str,
        completion_policy: WorkCompletionPolicy,
        now: DateTime<Utc>,
    ) -> WorkItem {
        WorkGraphMachine::create_item(
            CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: title.to_string(),
                description: None,
                priority: Default::default(),
                completion_policy,
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            },
            "realm".to_string(),
            WorkNamespace::default(),
            now,
        )
        .expect("create")
        .0
    }

    fn owner(id: &str) -> WorkOwner {
        WorkOwner::new(WorkOwnerKey::label(id).expect("owner key"))
    }

    fn create_with_status(
        status: Option<WorkStatus>,
        now: DateTime<Utc>,
    ) -> Result<WorkItem, WorkGraphError> {
        WorkGraphMachine::create_item(
            CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "status-create".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: WorkCompletionPolicy::SelfAttest,
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status,
            },
            "realm".to_string(),
            WorkNamespace::default(),
            now,
        )
        .map(|(item, _)| item)
    }

    #[test]
    fn create_status_admission_is_decided_by_machine() {
        use wg_dsl::WorkCreateStatusAdmissionKind as Admission;
        // The machine owns the "only open or blocked" creation policy.
        assert_eq!(
            classify_create_status_admission(WorkStatus::Open).expect("classify open"),
            Admission::AdmittedOpen
        );
        assert_eq!(
            classify_create_status_admission(WorkStatus::Blocked).expect("classify blocked"),
            Admission::AdmittedBlocked
        );
        for status in [
            WorkStatus::InProgress,
            WorkStatus::Completed,
            WorkStatus::Cancelled,
            WorkStatus::Failed,
        ] {
            assert_eq!(
                classify_create_status_admission(status)
                    .unwrap_or_else(|error| panic!("classify {status:?}: {error:?}")),
                Admission::Denied,
                "requested status {status:?} must be denied as a creation state"
            );
        }
    }

    #[test]
    fn create_item_admits_open_and_blocked_and_rejects_the_rest() {
        let now = Utc::now();
        assert_eq!(
            create_with_status(Some(WorkStatus::Open), now)
                .expect("open admitted")
                .status,
            WorkStatus::Open
        );
        assert_eq!(
            create_with_status(Some(WorkStatus::Blocked), now)
                .expect("blocked admitted")
                .status,
            WorkStatus::Blocked
        );
        // Default (None) resolves to Open and must be admitted.
        assert_eq!(
            create_with_status(None, now)
                .expect("default admitted")
                .status,
            WorkStatus::Open
        );
        for status in [
            WorkStatus::InProgress,
            WorkStatus::Completed,
            WorkStatus::Cancelled,
            WorkStatus::Failed,
        ] {
            let error = create_with_status(Some(status), now)
                .expect_err("non-open/blocked create status must be rejected");
            match error {
                WorkGraphError::InvalidTransition(message) => assert_eq!(
                    message, "new work items may only start open or blocked",
                    "rejection message preserved for {status:?}"
                ),
                other => panic!("expected InvalidTransition for {status:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn public_confirmation_admission_is_decided_by_machine() {
        use wg_dsl::WorkPublicConfirmationAdmissionKind as Admission;
        // The machine owns the trust-scoped eligibility: only SelfAttest is
        // publicly confirmable; every other policy requires trusted host.
        assert_eq!(
            WorkGraphMachine::classify_public_confirmation_admission(
                &WorkCompletionPolicy::SelfAttest
            )
            .expect("self-attest admission"),
            Admission::Admitted
        );
        let owner_key = WorkOwnerKey::label("supervisor").expect("owner key");
        let denied = [
            WorkCompletionPolicy::HostConfirmed,
            WorkCompletionPolicy::PrincipalConfirmed,
            WorkCompletionPolicy::Supervisor {
                owner_key: owner_key.clone(),
            },
            WorkCompletionPolicy::ReviewerQuorum { threshold: 2 },
        ];
        for policy in denied {
            assert_eq!(
                WorkGraphMachine::classify_public_confirmation_admission(&policy)
                    .unwrap_or_else(|error| panic!("classify {policy:?}: {error:?}")),
                Admission::DeniedRequiresTrustedHost,
                "policy {policy:?} must require trusted host for public confirmation"
            );
        }
    }

    #[test]
    fn create_completion_policy_admission_is_decided_by_machine() {
        use wg_dsl::WorkCreateCompletionPolicyAdmissionKind as Admission;
        // The machine owns the "non-goal work items must use self_attest"
        // creation policy.
        assert_eq!(
            WorkGraphMachine::classify_create_completion_policy_admission(
                &WorkCompletionPolicy::SelfAttest
            )
            .expect("self-attest admission"),
            Admission::Admitted
        );
        let owner_key = WorkOwnerKey::label("supervisor").expect("owner key");
        let denied = [
            WorkCompletionPolicy::HostConfirmed,
            WorkCompletionPolicy::PrincipalConfirmed,
            WorkCompletionPolicy::Supervisor { owner_key },
            WorkCompletionPolicy::ReviewerQuorum { threshold: 2 },
        ];
        for policy in denied {
            assert_eq!(
                WorkGraphMachine::classify_create_completion_policy_admission(&policy)
                    .unwrap_or_else(|error| panic!("classify {policy:?}: {error:?}")),
                Admission::DeniedNonSelfAttest,
                "policy {policy:?} must be denied at create for a non-goal work item"
            );
        }
    }

    #[test]
    fn close_status_admission_is_decided_by_machine() {
        use wg_dsl::WorkCloseStatusAdmissionKind as Admission;
        // The machine owns the "close requires a terminal status" lifecycle
        // class fact.
        assert_eq!(
            classify_close_status_admission(WorkStatus::Completed).expect("classify completed"),
            Admission::AdmittedCompleted
        );
        assert_eq!(
            classify_close_status_admission(WorkStatus::Cancelled).expect("classify cancelled"),
            Admission::AdmittedCancelled
        );
        assert_eq!(
            classify_close_status_admission(WorkStatus::Failed).expect("classify failed"),
            Admission::AdmittedFailed
        );
        for status in [
            WorkStatus::Open,
            WorkStatus::InProgress,
            WorkStatus::Blocked,
        ] {
            assert_eq!(
                classify_close_status_admission(status)
                    .unwrap_or_else(|error| panic!("classify {status:?}: {error:?}")),
                Admission::DeniedNonTerminal,
                "requested close status {status:?} must be denied as a non-terminal target"
            );
        }
    }

    #[test]
    fn close_item_rejects_non_terminal_status_with_preserved_message() {
        let now = Utc::now();
        for status in [
            WorkStatus::Open,
            WorkStatus::InProgress,
            WorkStatus::Blocked,
        ] {
            let item = create("close-target", now);
            let error = WorkGraphMachine::close_item(
                item.clone(),
                CloseWorkItemRequest {
                    id: item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    status,
                },
                now,
            )
            .expect_err("non-terminal close status must be rejected");
            match error {
                WorkGraphError::InvalidTransition(message) => assert_eq!(
                    message, "close requires a terminal status",
                    "rejection message preserved for {status:?}"
                ),
                other => panic!("expected InvalidTransition for {status:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn blocked_items_are_never_ready() {
        let now = Utc::now();
        let item = create("blocked", now);
        let (item, _) = WorkGraphMachine::block_item(item, 1, now).expect("block");
        assert!(WorkGraphMachine::ready_items(vec![item], now).is_empty());
    }

    #[test]
    fn future_due_items_are_not_ready() {
        let now = Utc::now();
        let item = create("future", now);
        let (item, _) = WorkGraphMachine::update_item(
            item,
            UpdateWorkItemRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 1,
                title: None,
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: Some(now + Duration::hours(1)),
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            },
            now,
        )
        .expect("update due");

        assert!(WorkGraphMachine::ready_items(vec![item], now).is_empty());
    }

    #[test]
    fn readiness_is_decided_by_machine_matching_claim_guards() {
        let now = Utc::now();

        // A fresh open item with no blockers and no time windows is ready —
        // exactly what the `ClaimOpen` guard accepts.
        let open = create("ready-open", now);
        assert_eq!(open.status, WorkStatus::Open);
        assert!(
            WorkGraphMachine::classify_readiness(&open, now).expect("classify open"),
            "an unblocked, due-eligible open item must be machine-classified ready"
        );
        assert!(WorkGraphMachine::is_ready(&open, now));

        // A future-due open item is not ready (mirrors `due_eligible` guard).
        let (future, _) = WorkGraphMachine::update_item(
            open,
            UpdateWorkItemRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 1,
                title: None,
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: Some(now + Duration::hours(1)),
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            },
            now,
        )
        .expect("update future due");
        assert!(
            !WorkGraphMachine::classify_readiness(&future, now).expect("classify future"),
            "a future-due open item must be machine-classified not ready"
        );
        assert!(!WorkGraphMachine::is_ready(&future, now));

        // A claimed (InProgress) item with a live lease is NOT ready; once the
        // lease expires it becomes ready (mirrors `ClaimExpiredInProgress`).
        let claimable = create("reclaim", now);
        let (claimed, _) = WorkGraphMachine::claim_item(
            claimable,
            ClaimWorkItemRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 1,
                owner: owner("worker"),
                lease_seconds: Some(30),
                lease_expires_at: None,
            },
            now,
        )
        .expect("claim");
        assert_eq!(claimed.status, WorkStatus::InProgress);
        assert!(
            !WorkGraphMachine::classify_readiness(&claimed, now).expect("classify live lease"),
            "an in-progress item with a live lease must not be machine-classified ready"
        );
        let after_lease = now + Duration::seconds(31);
        assert!(
            WorkGraphMachine::classify_readiness(&claimed, after_lease)
                .expect("classify expired lease"),
            "an in-progress item with an expired lease must be machine-classified ready"
        );
        assert!(WorkGraphMachine::is_ready(&claimed, after_lease));
    }

    #[test]
    fn claim_lease_inputs_are_bounded_unambiguous_and_future() {
        let now = Utc::now();
        let request = |lease_seconds, lease_expires_at| ClaimWorkItemRequest {
            id: WorkItemId::generated(),
            realm_id: None,
            namespace: None,
            expected_revision: 1,
            owner: owner("worker"),
            lease_seconds,
            lease_expires_at,
        };

        assert!(
            normalize_claim_lease(&request(Some(60), Some(now + Duration::minutes(1))), &now)
                .is_err(),
            "relative and absolute lease representations must be mutually exclusive"
        );
        assert!(
            normalize_claim_lease(&request(None, Some(now)), &now).is_err(),
            "an absolute lease must be strictly later than its observation"
        );
        assert!(
            normalize_claim_lease(
                &request(Some(crate::types::MAX_WORK_CLAIM_LEASE_SECONDS + 1), None),
                &now,
            )
            .is_err(),
            "relative leases must remain within the public bound"
        );
        assert_eq!(
            normalize_claim_lease(&request(Some(60), None), &now).unwrap(),
            Some(now + Duration::minutes(1))
        );
    }

    #[test]
    fn actual_and_requested_work_ends_have_distinct_witnesses() {
        let now = Utc::now();
        for (status, end) in [
            (WorkStatus::Completed, WorkItemEnd::Completed),
            (WorkStatus::Cancelled, WorkItemEnd::Cancelled),
            (WorkStatus::Failed, WorkItemEnd::Failed),
        ] {
            let item = create("subject", now);
            assert_eq!(WorkGraphMachine::terminal_outcome(&item).unwrap(), None);
            assert_eq!(WorkGraphMachine::close_target(status).unwrap(), Some(end));
            let close = CloseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status,
            };
            let (mut closed, _) = WorkGraphMachine::close_item(item, close, now).unwrap();
            assert_eq!(
                WorkGraphMachine::terminal_outcome(&closed).unwrap(),
                Some(end)
            );
            closed.status = WorkStatus::Open;
            assert!(WorkGraphMachine::terminal_outcome(&closed).is_err());
            assert!(
                WorkGraphMachine::child_join_for(
                    &create("parent", now),
                    [Some(&closed)].into_iter()
                )
                .is_err()
            );
        }
        // A missing child does not count as a completed child.
        assert!(matches!(
            WorkGraphMachine::child_join_for(&create("parent", now), [None].into_iter()),
            Err(WorkGraphError::Store(_))
        ));
        for status in [
            WorkStatus::Open,
            WorkStatus::Blocked,
            WorkStatus::InProgress,
        ] {
            assert_eq!(WorkGraphMachine::close_target(status).unwrap(), None);
        }
    }

    #[test]
    fn terminal_items_cannot_be_claimed() {
        let now = Utc::now();
        let item = create("done", now);
        let (item, _) = WorkGraphMachine::close_item(
            item,
            CloseWorkItemRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 1,
                status: WorkStatus::Completed,
            },
            now,
        )
        .expect("close");
        let error = WorkGraphMachine::claim_item(
            item,
            ClaimWorkItemRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 2,
                owner: owner("worker"),
                lease_seconds: None,
                lease_expires_at: None,
            },
            now,
        )
        .expect_err("terminal claim should fail");
        assert!(matches!(error, WorkGraphError::InvalidTransition(_)));
    }

    #[test]
    fn manually_blocked_items_cannot_be_claimed_and_an_update_keeps_them_blocked() {
        // Claim is admitted only from Open (`ClaimOpen`) or from InProgress with an
        // expired lease (`ClaimExpiredInProgress`). Only an explicit unblock
        // returns a blocked item to Open. Editing its title cannot lift the hold.
        let now = Utc::now();
        let item = create("parked", now);
        let (item, _) = WorkGraphMachine::block_item(item, 1, now).expect("block");
        assert_eq!(item.status, WorkStatus::Blocked);
        let claim = |item: WorkItem, revision: u64| {
            WorkGraphMachine::claim_item(
                item,
                ClaimWorkItemRequest {
                    id: WorkItemId::generated(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: revision,
                    owner: owner("worker"),
                    lease_seconds: None,
                    lease_expires_at: None,
                },
                now,
            )
        };
        let error = claim(item.clone(), 2).expect_err("a blocked item is not claimable");
        assert!(matches!(error, WorkGraphError::InvalidTransition(_)));

        let (updated, _) = WorkGraphMachine::update_item(
            item,
            UpdateWorkItemRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 2,
                title: Some("still parked".to_string()),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            },
            now,
        )
        .expect("update a blocked item");
        assert_eq!(updated.status, WorkStatus::Blocked);
        assert!(!WorkGraphMachine::is_ready(&updated, now));
        let error = claim(updated.clone(), 3).expect_err("still not claimable after an update");
        assert!(matches!(error, WorkGraphError::InvalidTransition(_)));
        WorkGraphMachine::unblock_item(updated.clone(), 2, now).expect_err("stale unblock");
        let (open, event) = WorkGraphMachine::unblock_item(updated, 3, now).expect("unblock");
        assert_eq!(event.kind, WorkGraphEventKind::Unblocked);
        assert_eq!(open.status, WorkStatus::Open);
        assert_eq!(open.revision, 4);
        assert!(open.claim.is_none());
        WorkGraphMachine::unblock_item(open.clone(), 4, now).expect_err("already open");
        let (claimed, _) = claim(open, 4).expect("fresh claim");
        WorkGraphMachine::unblock_item(claimed, 5, now).expect_err("cannot evict a claim");
    }

    #[test]
    fn completed_close_is_completion_policy_gated_by_machine() {
        let now = Utc::now();
        let item = create_with_policy(
            "needs host confirmation",
            WorkCompletionPolicy::HostConfirmed,
            now,
        );

        // The machine's completion_policy_satisfied guard refuses the
        // CloseCompleted transition while no host confirmation evidence has
        // been recorded.
        let error = WorkGraphMachine::close_item(
            item.clone(),
            CloseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: 1,
                status: WorkStatus::Completed,
            },
            now,
        )
        .expect_err("machine must reject completed close without policy evidence");
        assert!(matches!(error, WorkGraphError::InvalidTransition(_)));

        // Once typed host-confirmation evidence is recorded, the machine's
        // owned host_confirmation_count satisfies the policy and the close
        // transition is admitted.
        let (item, _) = WorkGraphMachine::add_evidence(
            item,
            AddEvidenceRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 1,
                evidence: WorkEvidenceRef {
                    kind: "host_confirmation".to_string(),
                    id: "acceptance".to_string(),
                    label: None,
                    summary: None,
                    confirmation_kind: Some(WorkEvidenceKind::HostConfirmation),
                    confirming_owner_key: None,
                    execution_binding_id: None,
                    withdraws: BTreeSet::new(),
                },
            },
            now,
        )
        .expect("record host confirmation evidence");

        let (closed, _) = WorkGraphMachine::close_item(
            item.clone(),
            CloseWorkItemRequest {
                id: item.id,
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status: WorkStatus::Completed,
            },
            now,
        )
        .expect("machine admits close once host confirmation is satisfied");
        assert_eq!(closed.status, WorkStatus::Completed);
    }

    #[test]
    fn reviewer_quorum_close_requires_distinct_reviewers() {
        let now = Utc::now();
        let item = create_with_policy(
            "needs two reviewers",
            WorkCompletionPolicy::ReviewerQuorum { threshold: 2 },
            now,
        );

        let reviewer_evidence = |reviewer: &str| WorkEvidenceRef {
            kind: "reviewer_confirmation".to_string(),
            id: reviewer.to_string(),
            label: Some(reviewer.to_string()),
            summary: None,
            confirmation_kind: Some(WorkEvidenceKind::ReviewerConfirmation),
            confirming_owner_key: Some(
                WorkOwnerKey::principal(reviewer).expect("reviewer principal"),
            ),
            execution_binding_id: None,
            withdraws: BTreeSet::new(),
        };

        // One distinct reviewer is short of the quorum: machine refuses close.
        let (item, _) = WorkGraphMachine::add_evidence(
            item,
            AddEvidenceRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 1,
                evidence: reviewer_evidence("alice"),
            },
            now,
        )
        .expect("record first reviewer");

        let error = WorkGraphMachine::close_item(
            item.clone(),
            CloseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status: WorkStatus::Completed,
            },
            now,
        )
        .expect_err("single reviewer must not satisfy a quorum of two");
        assert!(matches!(error, WorkGraphError::InvalidTransition(_)));

        // A duplicate confirmation from the same reviewer does not advance the
        // distinct-reviewer count; the machine still refuses.
        let expected_revision = item.revision;
        let (item, _) = WorkGraphMachine::add_evidence(
            item,
            AddEvidenceRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision,
                evidence: reviewer_evidence("alice"),
            },
            now,
        )
        .expect("record duplicate reviewer");

        let error = WorkGraphMachine::close_item(
            item.clone(),
            CloseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status: WorkStatus::Completed,
            },
            now,
        )
        .expect_err("duplicate reviewer must not satisfy a quorum of two");
        assert!(matches!(error, WorkGraphError::InvalidTransition(_)));

        // A second distinct reviewer reaches the quorum; machine admits close.
        let expected_revision = item.revision;
        let (item, _) = WorkGraphMachine::add_evidence(
            item,
            AddEvidenceRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision,
                evidence: reviewer_evidence("bob"),
            },
            now,
        )
        .expect("record second reviewer");

        let (closed, _) = WorkGraphMachine::close_item(
            item.clone(),
            CloseWorkItemRequest {
                id: item.id,
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status: WorkStatus::Completed,
            },
            now,
        )
        .expect("two distinct reviewers satisfy the quorum");
        assert_eq!(closed.status, WorkStatus::Completed);
    }

    #[test]
    fn stale_revisions_fail() {
        let now = Utc::now();
        let item = create("stale", now);
        let error =
            WorkGraphMachine::block_item(item, 7, now).expect_err("stale transition should fail");
        assert!(matches!(error, WorkGraphError::StaleRevision { .. }));
    }

    #[test]
    fn public_error_class_is_machine_owned() {
        use crate::types::{WorkAttentionBindingId, WorkNamespace};

        let cases: &[(WorkGraphError, WorkGraphPublicErrorClass)] = &[
            (
                WorkGraphError::not_found(
                    "realm".to_string(),
                    WorkNamespace::default(),
                    WorkItemId::generated(),
                ),
                WorkGraphPublicErrorClass::NotFound,
            ),
            (
                WorkGraphError::attention_not_found(
                    "realm".to_string(),
                    WorkNamespace::default(),
                    WorkAttentionBindingId::generated(),
                ),
                WorkGraphPublicErrorClass::NotFound,
            ),
            (
                WorkGraphError::StaleRevision {
                    id: WorkItemId::generated(),
                    expected: 1,
                    actual: 2,
                },
                WorkGraphPublicErrorClass::Conflict,
            ),
            (
                WorkGraphError::Conflict("conflict".to_string()),
                WorkGraphPublicErrorClass::Conflict,
            ),
            (
                WorkGraphError::InvalidTransition("bad".to_string()),
                WorkGraphPublicErrorClass::InvalidTransition,
            ),
            (
                WorkGraphError::UnpairedAdmissionIdentity {
                    admission_key_present: true,
                    request_digest_present: false,
                },
                WorkGraphPublicErrorClass::InvalidArguments,
            ),
            (
                WorkGraphError::SchemaMismatch {
                    version: 4,
                    missing_objects: vec!["table:workgraph_item_admissions".to_string()],
                    unexpected_objects: Vec::new(),
                    changed_objects: Vec::new(),
                },
                WorkGraphPublicErrorClass::StoreError,
            ),
            (
                WorkGraphError::InvalidInput("bad".to_string()),
                WorkGraphPublicErrorClass::InvalidArguments,
            ),
            (
                WorkGraphError::InvalidTimestampMillis {
                    field: "due_at",
                    millis: -1,
                },
                WorkGraphPublicErrorClass::InvalidArguments,
            ),
            (
                WorkGraphError::Store("store".to_string()),
                WorkGraphPublicErrorClass::StoreError,
            ),
            (
                WorkGraphError::BackingStoreUnavailable {
                    backend: "sqlite".to_string(),
                    reason: "missing backing file".to_string(),
                },
                WorkGraphPublicErrorClass::StoreError,
            ),
            (
                WorkGraphError::NamespaceAssignmentRequired {
                    backend: "sqlite".to_string(),
                    tables: vec!["workgraph_items".to_string()],
                },
                WorkGraphPublicErrorClass::StoreError,
            ),
            (
                WorkGraphError::UnsupportedBackend("backend".to_string()),
                WorkGraphPublicErrorClass::CapabilityUnavailable,
            ),
            (
                WorkGraphError::AttentionMarkNotMade {
                    binding_id: Some("binding".to_string()),
                    detail: "the record does not read".to_string(),
                },
                WorkGraphPublicErrorClass::StoreError,
            ),
            (
                WorkGraphError::CommitNotKnown {
                    detail: "the commit call failed".to_string(),
                },
                WorkGraphPublicErrorClass::StoreError,
            ),
        ];

        for (error, expected) in cases {
            let class = WorkGraphMachine::public_error_class(error)
                .expect("machine must classify every WorkGraphError variant");
            assert_eq!(class, *expected, "unexpected public class for {error:?}");
        }
    }

    #[test]
    fn only_one_active_claim_can_exist() {
        let now = Utc::now();
        let item = create("claim", now);
        let (claimed, _) = WorkGraphMachine::claim_item(
            item,
            ClaimWorkItemRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 1,
                owner: owner("worker"),
                lease_seconds: Some(60),
                lease_expires_at: None,
            },
            now,
        )
        .expect("claim");
        let error = WorkGraphMachine::claim_item(
            claimed,
            ClaimWorkItemRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision: 2,
                owner: owner("worker-2"),
                lease_seconds: Some(60),
                lease_expires_at: None,
            },
            now,
        )
        .expect_err("double claim should fail");
        assert!(matches!(error, WorkGraphError::InvalidTransition(_)));
    }

    #[test]
    fn validate_item_projection_only_rejects_never_derives() {
        let now = Utc::now();

        // A freshly machine-built item agrees with its machine_state authority.
        let clean = create("projection-guard", now);
        WorkGraphMachine::validate_item_projection(&clean)
            .expect("a machine-built projection must agree with its machine state");

        // Tampering the projected status away from the machine-owned lifecycle
        // phase is rejected — the guard does not silently re-derive `status`
        // from the machine state, it fails closed on the drift.
        let mut status_drift = clean.clone();
        status_drift.status = WorkStatus::Completed;
        let err = WorkGraphMachine::validate_item_projection(&status_drift)
            .expect_err("status projection drift must be rejected, never repaired");
        assert!(
            matches!(&err, WorkGraphError::Store(message) if message.contains("status projection")),
            "rejection must cite the status projection drift, got: {err:?}"
        );

        // Likewise for the revision projection: the machine_state.revision is
        // canonical, and a divergent projected revision is rejected rather than
        // synthesized back into agreement.
        let mut revision_drift = clean.clone();
        revision_drift.revision = revision_drift.revision.wrapping_add(1);
        let err = WorkGraphMachine::validate_item_projection(&revision_drift)
            .expect_err("revision projection drift must be rejected, never repaired");
        assert!(
            matches!(&err, WorkGraphError::Store(message) if message.contains("revision projection")),
            "rejection must cite the revision projection drift, got: {err:?}"
        );
    }

    // ------------------------------------------------------------------
    // Evidence withdrawal. These rows build evidence from its wire form, so
    // they also compile against a `WorkEvidenceRef` without `withdraws`
    // (serde then drops the relation and every withdrawal is admitted).
    // ------------------------------------------------------------------

    fn wire_evidence(value: serde_json::Value) -> WorkEvidenceRef {
        serde_json::from_value(value).expect("evidence ref from its wire form")
    }

    fn wire_refs(item: &WorkItem) -> serde_json::Value {
        serde_json::to_value(&item.evidence_refs).expect("evidence refs serialize")
    }

    fn add_wire_evidence(
        item: WorkItem,
        evidence: serde_json::Value,
        now: DateTime<Utc>,
    ) -> Result<WorkItem, WorkGraphError> {
        let expected_revision = item.revision;
        WorkGraphMachine::add_evidence(
            item,
            AddEvidenceRequest {
                id: WorkItemId::generated(),
                realm_id: None,
                namespace: None,
                expected_revision,
                evidence: wire_evidence(evidence),
            },
            now,
        )
        .map(|(item, _)| item)
    }

    /// Add each ref of the JSON array `evidence`, in order.
    fn with_wire_evidence(
        item: WorkItem,
        evidence: serde_json::Value,
        now: DateTime<Utc>,
    ) -> WorkItem {
        let serde_json::Value::Array(evidence) = evidence else {
            panic!("evidence must be a JSON array");
        };
        evidence.into_iter().fold(item, |item, evidence| {
            add_wire_evidence(item, evidence, now).expect("evidence is admitted")
        })
    }

    /// The message of the invalid-input refusal of adding `evidence`.
    fn refused_withdrawal(
        item: WorkItem,
        evidence: serde_json::Value,
        now: DateTime<Utc>,
    ) -> String {
        match add_wire_evidence(item, evidence, now) {
            Err(WorkGraphError::InvalidInput(message)) => message,
            other => panic!("expected an invalid-input refusal, got {other:?}"),
        }
    }

    fn create_with_wire_evidence(
        evidence_refs: serde_json::Value,
        now: DateTime<Utc>,
    ) -> Result<WorkItem, WorkGraphError> {
        WorkGraphMachine::create_item(
            CreateWorkItemRequest {
                title: "create-time withdrawal".to_string(),
                evidence_refs: serde_json::from_value(evidence_refs)
                    .expect("evidence refs from their wire form"),
                ..Default::default()
            },
            "realm".to_string(),
            WorkNamespace::default(),
            now,
        )
        .map(|(item, _)| item)
    }

    #[test]
    fn a_withdrawal_is_recorded_on_the_withdrawing_ref() {
        let now = Utc::now();
        let item = with_wire_evidence(
            create("withdrawal", now),
            serde_json::json!([
                { "kind": "finding", "id": "e1" },
                { "kind": "finding", "id": "e2", "withdraws": ["e1"] },
                // Withdrawing the same id again is admitted too.
                { "kind": "finding", "id": "e3", "withdraws": ["e1"] }
            ]),
            now,
        );
        let refs = wire_refs(&item);
        assert_eq!(refs[1]["withdraws"], serde_json::json!(["e1"]), "{refs}");
        assert_eq!(refs[2]["withdraws"], serde_json::json!(["e1"]), "{refs}");
        assert_eq!(
            refs[0],
            serde_json::json!({ "kind": "finding", "id": "e1" }),
            "the withdrawn ref itself is unchanged"
        );
    }

    #[test]
    fn a_withdrawal_of_an_unknown_id_is_refused() {
        let now = Utc::now();
        let item = with_wire_evidence(
            create("unknown target", now),
            serde_json::json!([{ "kind": "finding", "id": "e1" }]),
            now,
        );
        let message = refused_withdrawal(
            item,
            serde_json::json!({ "kind": "finding", "id": "e2", "withdraws": ["e9"] }),
            now,
        );
        assert!(message.contains("no earlier evidence"), "{message}");
    }

    #[test]
    fn a_withdrawal_of_its_own_id_is_refused() {
        // `e1` also names earlier evidence, so only the self rule refuses it.
        let now = Utc::now();
        let item = with_wire_evidence(
            create("self target", now),
            serde_json::json!([{ "kind": "finding", "id": "e1" }]),
            now,
        );
        let message = refused_withdrawal(
            item,
            serde_json::json!({ "kind": "finding", "id": "e1", "withdraws": ["e1"] }),
            now,
        );
        assert!(message.contains("cannot withdraw itself"), "{message}");
    }

    #[test]
    fn a_withdrawal_of_a_withdrawal_is_refused() {
        let now = Utc::now();
        let item = with_wire_evidence(
            create("nested target", now),
            serde_json::json!([
                { "kind": "finding", "id": "e1" },
                { "kind": "finding", "id": "e2", "withdraws": ["e1"] }
            ]),
            now,
        );
        let message = refused_withdrawal(
            item,
            serde_json::json!({ "kind": "finding", "id": "e3", "withdraws": ["e2"] }),
            now,
        );
        assert!(message.contains("is itself a withdrawal"), "{message}");
    }

    #[test]
    fn a_withdrawal_of_confirmation_evidence_is_refused() {
        // Both carriers classify a confirmation: the typed field and the
        // reserved `kind` literal. An id shared by ordinary evidence and a
        // confirmation still names the confirmation.
        let now = Utc::now();
        for earlier in [
            serde_json::json!([
                { "kind": "acceptance", "id": "c1", "confirmation_kind": "host_confirmation" }
            ]),
            serde_json::json!([{ "kind": "host_confirmation", "id": "c1" }]),
            serde_json::json!([
                { "kind": "finding", "id": "c1" },
                { "kind": "host_confirmation", "id": "c1" }
            ]),
        ] {
            let item = with_wire_evidence(
                create_with_policy(
                    "confirmation target",
                    WorkCompletionPolicy::HostConfirmed,
                    now,
                ),
                earlier,
                now,
            );
            let message = refused_withdrawal(
                item,
                serde_json::json!({ "kind": "finding", "id": "e2", "withdraws": ["c1"] }),
                now,
            );
            assert!(message.contains("is confirmation evidence"), "{message}");
        }
    }

    #[test]
    fn a_withdrawal_of_execution_evidence_is_refused() {
        let now = Utc::now();
        let item = with_wire_evidence(
            create("execution target", now),
            serde_json::json!([{
                "kind": "mob_flow_run_completed",
                "id": "x1",
                "execution_binding_id": "binding-1"
            }]),
            now,
        );
        let message = refused_withdrawal(
            item,
            serde_json::json!({ "kind": "finding", "id": "e2", "withdraws": ["x1"] }),
            now,
        );
        assert!(message.contains("is execution evidence"), "{message}");
    }

    #[test]
    fn a_withdrawing_ref_cannot_carry_a_confirmation_classification() {
        let now = Utc::now();
        for withdrawal in [
            serde_json::json!({
                "kind": "acceptance",
                "id": "c1",
                "confirmation_kind": "host_confirmation",
                "withdraws": ["e1"]
            }),
            serde_json::json!({ "kind": "host_confirmation", "id": "c1", "withdraws": ["e1"] }),
        ] {
            let item = with_wire_evidence(
                create_with_policy(
                    "confirming withdrawal",
                    WorkCompletionPolicy::HostConfirmed,
                    now,
                ),
                serde_json::json!([{ "kind": "finding", "id": "e1" }]),
                now,
            );
            let message = refused_withdrawal(item, withdrawal, now);
            assert!(
                message.contains("cannot carry a confirmation classification"),
                "{message}"
            );
        }
    }

    #[test]
    fn a_withdrawing_ref_cannot_carry_execution_provenance() {
        let now = Utc::now();
        let item = with_wire_evidence(
            create("executing withdrawal", now),
            serde_json::json!([{ "kind": "finding", "id": "e1" }]),
            now,
        );
        let message = refused_withdrawal(
            item,
            serde_json::json!({
                "kind": "mob_flow_run_completed",
                "id": "x1",
                "execution_binding_id": "binding-1",
                "withdraws": ["e1"]
            }),
            now,
        );
        assert!(
            message.contains("cannot carry execution provenance"),
            "{message}"
        );
    }

    #[test]
    fn a_create_admits_only_withdrawals_of_earlier_refs_in_the_request() {
        let now = Utc::now();
        match create_with_wire_evidence(
            serde_json::json!([
                { "kind": "finding", "id": "e2", "withdraws": ["e1"] },
                { "kind": "finding", "id": "e1" }
            ]),
            now,
        ) {
            Err(WorkGraphError::InvalidInput(message)) => {
                assert!(message.contains("no earlier evidence"), "{message}");
            }
            other => panic!("a withdrawal of a later ref must be refused, got {other:?}"),
        }
        let created = create_with_wire_evidence(
            serde_json::json!([
                { "kind": "finding", "id": "e1" },
                { "kind": "finding", "id": "e2", "withdraws": ["e1"] }
            ]),
            now,
        )
        .expect("a withdrawal of an earlier ref in the request is admitted");
        assert_eq!(
            wire_refs(&created)[1]["withdraws"],
            serde_json::json!(["e1"])
        );
    }

    /// Guard: "withdrawn" is derived data. An accepted withdrawal moves the
    /// machine state exactly as any evidence addition does (revision and
    /// evidence count) and nothing else: no lifecycle phase, terminal fact or
    /// confirmation accounting.
    #[test]
    fn an_accepted_withdrawal_moves_only_the_revision_and_the_evidence_count() {
        let now = Utc::now();
        let assert_counted_only = |before: &WorkItem, after: &WorkItem| {
            let mut expected = before.machine_state.clone();
            expected.revision += 1;
            expected.evidence_count += 1;
            assert_eq!(after.machine_state, expected);
            assert_eq!(after.status, before.status);
            assert_eq!(after.terminal_at, before.terminal_at);
        };

        // A completed item accepts a withdrawal and stays completed.
        let item = with_wire_evidence(
            create("withdrawal after close", now),
            serde_json::json!([{ "kind": "finding", "id": "e1" }]),
            now,
        );
        let (closed, _) = WorkGraphMachine::close_item(
            item.clone(),
            CloseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status: WorkStatus::Completed,
            },
            now,
        )
        .expect("close completed");
        let withdrawn = add_wire_evidence(
            closed.clone(),
            serde_json::json!({ "kind": "finding", "id": "e2", "withdraws": ["e1"] }),
            now,
        )
        .expect("a withdrawal after close is admitted");
        assert_counted_only(&closed, &withdrawn);
        assert_eq!(withdrawn.status, WorkStatus::Completed);

        // A host-confirmed item keeps its confirmation through an unrelated
        // withdrawal and still closes completed.
        let item = with_wire_evidence(
            create_with_policy(
                "withdrawal beside a confirmation",
                WorkCompletionPolicy::HostConfirmed,
                now,
            ),
            serde_json::json!([
                { "kind": "acceptance", "id": "c1", "confirmation_kind": "host_confirmation" },
                { "kind": "finding", "id": "e1" }
            ]),
            now,
        );
        let withdrawn = add_wire_evidence(
            item.clone(),
            serde_json::json!({ "kind": "finding", "id": "e2", "withdraws": ["e1"] }),
            now,
        )
        .expect("an unrelated withdrawal is admitted");
        assert_counted_only(&item, &withdrawn);
        let (closed, _) = WorkGraphMachine::close_item(
            withdrawn.clone(),
            CloseWorkItemRequest {
                id: withdrawn.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: withdrawn.revision,
                status: WorkStatus::Completed,
            },
            now,
        )
        .expect("the confirmation still satisfies the completion policy");
        assert_eq!(closed.status, WorkStatus::Completed);
    }
}
