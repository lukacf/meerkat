//! Record the host's explicit citation in the same private event as a new
//! binding. This is evidence of what the host cited, never launch authority.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    WorkDecisionTopic, WorkExecutionBinding, WorkExecutionBindingId, WorkExecutionBridge,
    WorkExecutionTransition, WorkGraphError, WorkGraphEventKind, WorkRegisterError,
    WorkRegisterService, WorkRulingId, WorkRulingRead, WorkRulingState, WorkVerdict,
};

/// An explicit citation for one attempt, supplied by the launching host.
/// The host pairs its graph with its own register bound to the current party.
/// The host still checks the operation and all exceptions before launch.
#[derive(Clone, Copy)]
pub struct WorkExecutionCitation<'a> {
    pub register: &'a WorkRegisterService,
    pub topic: &'a WorkDecisionTopic,
    pub ruling: &'a WorkRulingId,
}

/// The exact attempt and the decision the host cited. The decision's
/// decider, reason and grant describe the ruling. The binding identifies
/// the admitted execution. Neither alone demonstrates a successful run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkExecutionDecision {
    pub binding: WorkExecutionBinding,
    pub topic: WorkDecisionTopic,
    pub ruling: WorkRulingRead,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DecisionReference {
    topic: WorkDecisionTopic,
    ruling: WorkRulingId,
    // Commit to the original decision, including its source responsibility,
    // without copying restricted register content to execution events.
    original_sha256: String,
}

fn mismatch() -> WorkGraphError {
    WorkGraphError::Conflict("execution decision reference does not match".into())
}

fn register_error(error: WorkRegisterError) -> WorkGraphError {
    match error {
        WorkRegisterError::Graph(error) => error,
        WorkRegisterError::Refused(_) => mismatch(),
    }
}

impl DecisionReference {
    fn new(topic: &WorkDecisionTopic, row: &WorkRulingRead) -> Result<Self, WorkGraphError> {
        // Supersession changes only these two fields on the original row.
        let mut original = row.ruling.clone();
        original.state = WorkRulingState::Operative;
        original.superseded_by = None;
        let bytes = serde_json::to_vec(&original).map_err(|_| mismatch())?;
        Ok(Self {
            topic: topic.clone(),
            ruling: original.id,
            original_sha256: format!("{:x}", Sha256::digest(bytes)),
        })
    }
}

impl WorkExecutionBridge {
    fn check_pair(
        &self,
        binding: &WorkExecutionBinding,
        register: &WorkRegisterService,
    ) -> Result<(), WorkGraphError> {
        if !Arc::ptr_eq(self.store(), register.graph.store())
            || binding.work_ref.realm_id != register.graph.default_realm_id()
            || &binding.work_ref.namespace != register.graph.default_namespace()
        {
            return Err(mismatch());
        }
        Ok(())
    }

    /// Bind an attempt with an explicit reference to an approval observed
    /// just before binding. The register snapshot and execution commit are
    /// separate. No claim about continuing authority is made. A retry with
    /// a new binding must select its own decision.
    pub async fn bind_execution_citing(
        &self,
        binding: WorkExecutionBinding,
        expected_item_revision: u64,
        citation: WorkExecutionCitation<'_>,
    ) -> Result<WorkExecutionTransition, WorkGraphError> {
        self.check_pair(&binding, citation.register)?;
        // Also check support before writing to an external store.
        if self.store().execution_bind_event(&binding).await?.is_some() {
            self.check_execution_citation(&binding, citation).await?;
            return self.bind_execution(binding, expected_item_revision).await;
        }
        let work = &binding.work_ref.item_id;
        let snapshot = citation
            .register
            .readback_for_work(work)
            .await
            .map_err(register_error)?;
        let row = snapshot
            .ruling_by_id(citation.ruling)
            .ok_or_else(mismatch)?;
        if row.ruling.verdict != WorkVerdict::Approved
            || row.ruling.state != WorkRulingState::Operative
            || !snapshot
                .operative_for_action(work, citation.topic)
                .any(|r| r == row)
        {
            return Err(mismatch());
        }
        let reference = DecisionReference::new(citation.topic, row)?;
        let recorded = serde_json::to_value(reference).map_err(|_| mismatch())?;
        let transition = self
            .bind_with_reference(binding, expected_item_revision, Some(recorded))
            .await?;
        // A concurrent insert of the same immutable specification may have
        // won. Its event is definitive and must never be relabelled.
        self.check_execution_citation(&transition.binding, citation)
            .await?;
        Ok(transition)
    }

    /// Compare a replay against the historical citation before driving an
    /// existing attempt. This cannot add, replace or renew an approval.
    pub async fn check_execution_citation(
        &self,
        binding: &WorkExecutionBinding,
        citation: WorkExecutionCitation<'_>,
    ) -> Result<(), WorkGraphError> {
        self.check_pair(binding, citation.register)?;
        let decision = citation
            .register
            .execution_decision(&binding.binding_id)
            .await
            .map_err(register_error)?
            .ok_or_else(mismatch)?;
        if !decision.binding.has_same_immutable_spec(binding)
            || &decision.topic != citation.topic
            || &decision.ruling.ruling.id != citation.ruling
        {
            return Err(mismatch());
        }
        Ok(())
    }
}

impl WorkRegisterService {
    /// Follow the original binding event to its explicit citation, with
    /// current item, seat and register access. An uncited attempt returns
    /// None. Never infer a decision from a nearby ruling or follow its
    /// replacement. Inspect the returned ruling's current state separately.
    pub async fn execution_decision(
        &self,
        id: &WorkExecutionBindingId,
    ) -> Result<Option<WorkExecutionDecision>, WorkRegisterError> {
        self.bound_seat_stands().await?;
        let binding = self.graph.execution_binding(None, None, id.clone()).await?;
        let work = &binding.work_ref;
        let event = self
            .graph
            .store()
            .execution_bind_event(&binding)
            .await?
            .ok_or_else(mismatch)?;
        let original: WorkExecutionBinding =
            serde_json::from_value(event.payload["execution_binding"].clone())
                .map_err(|_| mismatch())?;
        if event.kind != WorkGraphEventKind::ExecutionBound
            || event.realm_id != work.realm_id
            || event.namespace != work.namespace
            || event.item_id.as_ref() != Some(&work.item_id)
            || !binding.has_same_immutable_spec(&original)
        {
            return Err(mismatch().into());
        }
        let snapshot = self.readback_for_work(&work.item_id).await?;
        let Some(value) = event.payload.get("decision_reference") else {
            return Ok(None);
        };
        let reference: DecisionReference =
            serde_json::from_value(value.clone()).map_err(|_| mismatch())?;
        let row = snapshot
            .ruling_by_id(&reference.ruling)
            .ok_or_else(mismatch)?;
        if row.ruling.verdict != WorkVerdict::Approved
            || !row.ruling.affects.contains(&work.item_id)
            || !row.ruling.scope.topics().any(|t| t == &reference.topic)
            || DecisionReference::new(&reference.topic, row)? != reference
        {
            return Err(mismatch().into());
        }
        Ok(Some(WorkExecutionDecision {
            binding,
            topic: reference.topic,
            ruling: row.clone(),
        }))
    }
}
