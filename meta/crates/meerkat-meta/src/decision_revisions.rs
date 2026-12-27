//! Native owner adapters for private register citations. The host checks
//! this reader's access to each record before deriving a revision. None
//! of these references carries the underlying prose or authorizes action.

use async_trait::async_trait;
use meerkat::{
    Occurrence, Schedule, ScheduleConditionHost, ScheduleConditionName, ScheduleConditionVerdict,
    SchedulePhase, ScheduleService, WorkDecisionRevision, WorkDecisionRevisionReader,
    WorkDecisionSubjectId, WorkRegisterService,
};
use meerkat_core::PrincipalRef;
use sha2::{Digest, Sha256};
use std::sync::Arc;

use crate::MobRuntime;
use crate::identity_first::runtime::instruction_origin::{
    InstructionOriginArchive, InstructionOriginLink, verified_instruction_origin,
};
use crate::memory::records::{RecordStatus, WholeMemoryRecord};

/// Use the store's record ID and active revision ID, retaining the
/// qualified memory scope without copying its human-readable identifiers.
pub fn active_memory_revision(
    realm: &str,
    saved: &WholeMemoryRecord,
) -> Option<WorkDecisionRevision> {
    if saved.record.scope.realm() != realm || saved.record.status != RecordStatus::Active {
        return None;
    }
    let scope = serde_json::to_vec(&saved.record.scope).ok()?;
    Some(WorkDecisionRevision::Memory {
        scope_sha256: Sha256::digest(scope).into(),
        record: WorkDecisionSubjectId::new(saved.record_id.clone()).ok()?,
        revision: WorkDecisionSubjectId::new(saved.record.id.clone()).ok()?,
    })
}

/// Reopen the durable change receipt, native spec section, delivered mob
/// slot and session target generation before checking the archive's exact
/// reader and original. Only the reference leaves this private read.
pub async fn verified_mob_instruction_revision(
    runtime: &MobRuntime,
    reader: &PrincipalRef,
    link: &InstructionOriginLink,
    archive: &dyn InstructionOriginArchive,
) -> Option<WorkDecisionRevision> {
    let original = verified_instruction_origin(runtime, reader, link, archive).await?;
    let edit = &link.edit;
    Some(WorkDecisionRevision::MobInstruction {
        session: edit.session_id.clone(),
        applied: edit.applied.clone(),
        generation: edit.target_generation,
        spec_revision: edit.spec_revision,
        section_sha256: Sha256::digest(original.words.as_bytes()).into(),
        // Include the edit's mob incarnation, identity life, spec and
        // completed receipt without exporting the private archive link.
        receipt_sha256: Sha256::digest(serde_json::to_vec(link).ok()?).into(),
    })
}

/// The cursor and planned occurrences are mutable within a definition.
pub fn active_schedule_revision(schedule: &Schedule) -> Option<WorkDecisionRevision> {
    (schedule.phase == SchedulePhase::Active && schedule.validate_machine_projection().is_ok())
        .then_some(WorkDecisionRevision::Schedule {
            schedule_id: schedule.schedule_id.0,
            revision: schedule.revision.0,
        })
}

/// Compose with an independent delivery condition. Attach this wrapper
/// as the schedule service's condition host, keeping its Arc alive. Only
/// the designated condition additionally requires the register. The host
/// binds its scheduled reader independently of the schedule's creator.
pub struct DecisionScheduleCondition {
    pub name: ScheduleConditionName,
    pub schedules: ScheduleService,
    pub policy: Arc<dyn ScheduleConditionHost>,
    pub register: WorkRegisterService,
    pub reader: Arc<dyn WorkDecisionRevisionReader>,
}

#[async_trait]
impl ScheduleConditionHost for DecisionScheduleCondition {
    fn is_registered(&self, name: &ScheduleConditionName) -> bool {
        self.policy.is_registered(name)
    }

    async fn check(
        &self,
        name: &ScheduleConditionName,
        occurrence: &Occurrence,
    ) -> ScheduleConditionVerdict {
        use ScheduleConditionVerdict::{Met, NotMet, Unavailable};
        let verdict = self.policy.check(name, occurrence).await;
        if verdict != Met || name != &self.name {
            return verdict;
        }
        let Ok(current) = self.schedules.get(&occurrence.schedule_id).await else {
            return Unavailable;
        };
        let expected = WorkDecisionRevision::Schedule {
            schedule_id: occurrence.schedule_id.0,
            revision: occurrence.schedule_revision.0,
        };
        if current.condition() != Some(name)
            || active_schedule_revision(&current) != Some(expected)
            || occurrence.superseded_by_revision.is_some()
        {
            return NotMet;
        }
        match self
            .register
            .check_schedule_fire(
                occurrence.schedule_id.0,
                occurrence.schedule_revision.0,
                self.reader.as_ref(),
            )
            .await
        {
            Ok(_) => Met,
            Err(meerkat::WorkRegisterError::Graph(meerkat::WorkGraphError::Conflict(_))) => NotMet,
            Err(_) => Unavailable,
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[path = "decision_revisions_tests.rs"]
mod tests;
