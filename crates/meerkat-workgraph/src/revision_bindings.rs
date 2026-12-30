//! A private index in the register store. The first citation of an exact
//! revision is permanent. Edits and replacement rulings never move it.
//! A binding records evidence only. Neither the bind nor a subsequent
//! read authorizes a domain operation or grants access to its contents.

use super::{HeldAnswers, execution_decision::original_sha256};
use crate::{
    WorkActorRecord, WorkDecisionSubject, WorkDecisionSubjectId, WorkDecisionTopic,
    WorkGraphAudienceGrant, WorkGraphError, WorkItemId, WorkNamespace, WorkRegisterCommitHold,
    WorkRegisterError, WorkRegisterHostAnswer, WorkRegisterReadback, WorkRegisterRefusal,
    WorkRegisterService, WorkResponsibility, WorkResponsibilityId, WorkRuling, WorkRulingId,
    WorkRulingState, WorkVerdict,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_core::{
    ApprovalId, ApprovalRecord, InstructionActiveRef, InstructionSlot, MemoryRecord, Session,
    SessionId,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

fn stale() -> WorkGraphError {
    WorkGraphError::Conflict("decision citation is stale or does not match".into())
}

fn digest<T: Serialize>(record: &T) -> Result<[u8; 32], WorkGraphError> {
    // Approval records may contain host-supplied JSON maps. Reordering
    // object keys on a round trip must not create a new revision.
    let mut value = serde_json::to_value(record).map_err(|_| stale())?;
    value.sort_all_objects();
    let bytes = serde_json::to_vec(&value).map_err(|_| stale())?;
    Ok(Sha256::digest(bytes).into())
}

/// A locator only. No words, private originals, decision payloads or keys.
/// The register adds its own realm and namespace to every lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "domain", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WorkDecisionRevision {
    /// The complete saved approval, including status and decision.
    Approval {
        id: ApprovalId,
        updated_at: DateTime<Utc>,
        sha256: [u8; 32],
    },
    /// A compaction memory and its source metadata.
    SessionMemory {
        session: SessionId,
        sha256: [u8; 32],
    },
    /// Stable record and exact native revision in one memory scope.
    Memory {
        scope_sha256: [u8; 32],
        record: WorkDecisionSubjectId,
        revision: WorkDecisionSubjectId,
    },
    /// The native schedule definition revision, independent of its cursor.
    Schedule { schedule_id: Uuid, revision: u64 },
    /// The applied instruction in its owning session.
    Instruction {
        session: SessionId,
        applied: InstructionActiveRef,
        generation: u64,
    },
    /// A verified native mob edit. The host verifies the committed spec
    /// and section separately from the slot's rendered body and generation.
    MobInstruction {
        session: SessionId,
        applied: InstructionActiveRef,
        generation: u64,
        spec_revision: u64,
        section_sha256: [u8; 32],
        receipt_sha256: [u8; 32],
    },
}

impl WorkDecisionRevision {
    /// Derive from an independently authorized, freshly loaded approval.
    pub fn approval(record: &ApprovalRecord) -> Result<Self, WorkGraphError> {
        Ok(Self::Approval {
            id: record.approval_id.clone(),
            updated_at: record.updated_at,
            sha256: digest(record)?,
        })
    }

    /// Include indexing time and range so repeated words in separate
    /// compactions do not meet. The host must refuse ambiguous matches.
    pub fn session_memory(record: &MemoryRecord) -> Result<Self, WorkGraphError> {
        Ok(Self::SessionMemory {
            session: record.metadata.session_id.clone(),
            sha256: digest(&(&record.metadata, &record.content))?,
        })
    }

    /// Only the owning session's fully applied target qualifies here.
    /// Mob edits use the native host's independently verified receipt.
    pub fn instruction(session: &Session, slot: &InstructionSlot) -> Option<Self> {
        let (applied, _) = super::current_instruction(session, slot).ok()?;
        let generation = session
            .instruction_target_state()
            .ok()??
            .target_generation();
        (generation
            == session
                .effective_operator_instruction_set()
                .ok()?
                .last_target_generation())
        .then(|| Self::Instruction {
            session: session.id().clone(),
            applied,
            generation,
        })
    }

    fn valid(&self) -> bool {
        match self {
            Self::Schedule {
                schedule_id,
                revision,
            } => !schedule_id.is_nil() && *revision != 0,
            Self::Instruction { generation, .. } => *generation != 0,
            Self::MobInstruction {
                generation,
                spec_revision,
                ..
            } => *generation != 0 && *spec_revision != 0,
            Self::Approval { id, .. } => !id.0.is_nil(),
            Self::SessionMemory { .. } | Self::Memory { .. } => true,
        }
    }
}

/// Explicit, exact pair. The subject and topic must be attested by both
/// the native owner and the cited ruling's grant and scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkRevisionCitation {
    pub responsibility: WorkResponsibilityId,
    pub ruling: WorkRulingId,
    pub subject: WorkDecisionSubject,
    pub topic: WorkDecisionTopic,
    pub revision: WorkDecisionRevision,
}

/// The host checks separately for disclosure, recording or schedule fire.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkRevisionPurpose {
    Bind,
    Read,
    ScheduleFire,
}

/// Supplied by the participant-bound register. A schedule occurrence is
/// never an authenticated human instruction.
pub struct WorkRevisionRequest<'a> {
    pub realm_id: &'a str,
    pub namespace: &'a WorkNamespace,
    pub reader: &'a WorkActorRecord,
    pub citation: &'a WorkRevisionCitation,
    pub purpose: WorkRevisionPurpose,
}

/// The native owner's independent answer. A withdrawn record may still
/// have authorized history (`current` is then absent).
pub struct WorkRevisionObservation {
    pub subject: WorkDecisionSubject,
    pub topic: WorkDecisionTopic,
    pub current: Option<WorkDecisionRevision>,
    /// Mandatory for Bind. Hold this reader's domain write access and
    /// the exact native revision across the register store's commit.
    pub hold: Option<Arc<dyn WorkRegisterCommitHold>>,
}

/// Trusted domain owner, supplied by the embedding host, never a tool or
/// request field. Resolve the current record, subject and topic from the
/// native store. Do not echo the query as evidence of any of these.
#[async_trait]
pub trait WorkDecisionRevisionReader: Send + Sync {
    /// Check access to this exact historical revision and purpose. Return
    /// None for denied or uncertain disclosure, including on deletion.
    async fn observe(&self, request: WorkRevisionRequest<'_>) -> Option<WorkRevisionObservation>;
}

/// Permanent, scoped evidence. Only the digest of the original ruling is
/// copied, so this index cannot bypass register text access.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkDecisionBinding {
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub citation: WorkRevisionCitation,
    pub recorded_by: WorkActorRecord,
    pub recorded_at: DateTime<Utc>,
    pub responsibility_version: u64,
    original_sha256: String,
}

/// Authorized history with fresh, independent status at each end.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkRevisionReview {
    pub binding: WorkDecisionBinding,
    pub ruling_state: WorkRulingState,
    pub verdict: WorkVerdict,
    /// False also for a lapsed ruling with no terminal step.
    pub ruling_operative: bool,
    pub revision_current: bool,
    /// A fact about this responsibility only. No operation is authorized.
    pub sole_standing_approval: bool,
}

/// Private store query. A caller of the raw store owns authorization.
pub enum WorkBindingLookup {
    Revision(WorkDecisionRevision),
    Ruling(WorkRulingId),
}

impl WorkBindingLookup {
    pub(crate) fn matches(&self, citation: &WorkRevisionCitation) -> bool {
        match self {
            Self::Revision(revision) => revision == &citation.revision,
            Self::Ruling(ruling) => ruling == &citation.ruling,
        }
    }
}

impl WorkDecisionBinding {
    fn verify(
        &self,
        responsibility: &WorkResponsibility,
        ruling: &WorkRuling,
    ) -> Result<(), WorkGraphError> {
        let c = &self.citation;
        if self.realm_id != responsibility.realm_id
            || self.namespace != responsibility.namespace
            || responsibility.id != c.responsibility
            || ruling.responsibility != c.responsibility
            || ruling.id != c.ruling
            || !c.revision.valid()
            || ruling.grant.terms().is_none_or(|t| t.subject != c.subject)
            || !ruling.scope.topics().any(|topic| topic == &c.topic)
            || original_sha256(ruling)? != self.original_sha256
        {
            return Err(stale());
        }
        Ok(())
    }

    /// Check under the same lock as the insert, after acquiring the holds.
    pub fn check_commit(
        &self,
        responsibility: &WorkResponsibility,
        ruling: &WorkRuling,
        now: DateTime<Utc>,
        audience: &WorkGraphAudienceGrant,
        mut gives: impl FnMut(&WorkItemId, &WorkGraphAudienceGrant) -> Result<bool, WorkGraphError>,
    ) -> Result<(), WorkGraphError> {
        self.verify(responsibility, ruling)?;
        if responsibility.version != self.responsibility_version
            || responsibility.role_of(&self.recorded_by.party).is_none()
            || ruling.state != WorkRulingState::Operative
            || ruling.expired_at(now)
        {
            return Err(stale());
        }
        for work in std::iter::once(&responsibility.work).chain(super::ruling_work(ruling)) {
            if !gives(work, audience)? {
                return Err(stale());
            }
        }
        Ok(())
    }

    pub(crate) fn same_citation(&self, other: &Self) -> bool {
        self.realm_id == other.realm_id
            && self.namespace == other.namespace
            && self.citation == other.citation
            && self.original_sha256 == other.original_sha256
    }
}

/// A refused hold must never write. A completed insert wins over a
/// subsequent refusal from a buggy host callback.
pub(crate) fn held_insert(
    hold: &dyn WorkRegisterCommitHold,
    write: impl FnOnce() -> Result<WorkDecisionBinding, WorkGraphError>,
) -> Result<WorkDecisionBinding, WorkGraphError> {
    let mut pending = Some(write);
    let mut answer = None;
    hold.commit_while_current(&mut || {
        if let Some(write) = pending.take() {
            answer = Some(write());
        }
    });
    answer.unwrap_or_else(|| Err(stale()))
}

impl WorkRegisterService {
    async fn observe_revision(
        &self,
        host: &dyn WorkDecisionRevisionReader,
        citation: &WorkRevisionCitation,
        purpose: WorkRevisionPurpose,
    ) -> Result<Option<WorkRevisionObservation>, WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        let reader = self.actor()?.record();
        let observation = host
            .observe(WorkRevisionRequest {
                realm_id: &realm_id,
                namespace: &namespace,
                reader: &reader,
                citation,
                purpose,
            })
            .await;
        Ok(observation.filter(|o| o.subject == citation.subject && o.topic == citation.topic))
    }

    /// Record an explicit citation once. Same-pair retries preserve the
    /// first actor and instant. No operative verdict implies permission.
    pub async fn bind_revision(
        &self,
        citation: WorkRevisionCitation,
        host: &dyn WorkDecisionRevisionReader,
    ) -> Result<WorkDecisionBinding, WorkRegisterError> {
        self.readback(&citation.responsibility).await?;
        let observation = self
            .observe_revision(host, &citation, WorkRevisionPurpose::Bind)
            .await?
            .ok_or(WorkRegisterRefusal::ResponsibilityNotFound)?;
        if observation.current.as_ref() != Some(&citation.revision) {
            return Err(stale().into());
        }
        let domain = observation
            .hold
            .ok_or(WorkRegisterRefusal::AuthorityNotLive)?;
        let snapshot = self.readback(&citation.responsibility).await?;
        let row = snapshot.ruling_by_id(&citation.ruling).ok_or_else(stale)?;
        if !snapshot
            .operative_for_subject(&citation.subject, &citation.topic)
            .any(|candidate| candidate == row)
        {
            return Err(stale().into());
        }
        let actor = self.actor()?;
        let (realm_id, namespace) = self.scope()?;
        let binding = WorkDecisionBinding {
            realm_id,
            namespace,
            citation,
            recorded_by: actor.record(),
            recorded_at: self.store.register_time_utc().await?,
            responsibility_version: snapshot.responsibility.version,
            original_sha256: original_sha256(&row.ruling)?,
        };
        binding.verify(&snapshot.responsibility, &row.ruling)?;
        let answers = actor
            .owner_key()
            .zip(actor.party().seat())
            .map(|(key, seat)| WorkRegisterHostAnswer::Seat {
                key: key.clone(),
                seat,
            })
            .into_iter()
            .collect::<Vec<_>>();
        let hold: Arc<dyn WorkRegisterCommitHold> = if !answers.is_empty() || self.always_hold {
            Arc::new(HeldAnswers {
                facts: self
                    .host
                    .clone()
                    .ok_or(WorkRegisterRefusal::AuthorityNotLive)?,
                answers,
                publication: Some(domain),
            })
        } else {
            domain
        };
        let stored = self
            .store
            .record_decision_binding(binding.clone(), self.graph.audience_grant().clone(), hold)
            .await?;
        if !stored.same_citation(&binding) {
            return Err(stale().into());
        }
        Ok(stored)
    }

    /// Follow an exact native revision back to its original ruling.
    /// Missing and undisclosable history have the same answer.
    pub async fn binding_for_revision(
        &self,
        revision: &WorkDecisionRevision,
        host: &dyn WorkDecisionRevisionReader,
    ) -> Result<WorkRevisionReview, WorkRegisterError> {
        self.read_revision(revision, host, WorkRevisionPurpose::Read)
            .await
    }

    async fn read_revision(
        &self,
        revision: &WorkDecisionRevision,
        host: &dyn WorkDecisionRevisionReader,
        purpose: WorkRevisionPurpose,
    ) -> Result<WorkRevisionReview, WorkRegisterError> {
        self.bound_seat_stands().await?;
        let (realm_id, namespace) = self.scope()?;
        let mut rows = self
            .store
            .decision_bindings(
                &realm_id,
                &namespace,
                WorkBindingLookup::Revision(revision.clone()),
            )
            .await?;
        let Some(binding) = rows.pop() else {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        };
        if !rows.is_empty()
            || binding.realm_id != realm_id
            || binding.namespace != namespace
            || &binding.citation.revision != revision
        {
            return Err(stale().into());
        }
        let id = &binding.citation.responsibility;
        self.readback(id).await?;
        let observation = self
            .observe_revision(host, &binding.citation, purpose)
            .await?
            .ok_or(WorkRegisterRefusal::ResponsibilityNotFound)?;
        let snapshot = self.readback(id).await?;
        review(&snapshot, binding, observation)
    }

    /// Authorized forward index. Hidden revisions contribute no entry or
    /// count. The final read rechecks the participant after domain reads.
    pub async fn bindings_for_ruling(
        &self,
        responsibility: &WorkResponsibilityId,
        ruling: &WorkRulingId,
        host: &dyn WorkDecisionRevisionReader,
    ) -> Result<Vec<WorkRevisionReview>, WorkRegisterError> {
        let snapshot = self.readback(responsibility).await?;
        if snapshot
            .ruling_by_id(ruling)
            .is_none_or(|r| r.ruling.responsibility != *responsibility)
        {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        }
        let (realm_id, namespace) = self.scope()?;
        let mut visible = Vec::new();
        for binding in self
            .store
            .decision_bindings(
                &realm_id,
                &namespace,
                WorkBindingLookup::Ruling(ruling.clone()),
            )
            .await?
        {
            if &binding.citation.ruling != ruling
                || &binding.citation.responsibility != responsibility
                || binding.realm_id != realm_id
                || binding.namespace != namespace
            {
                return Err(stale().into());
            }
            if let Some(observation) = self
                .observe_revision(host, &binding.citation, WorkRevisionPurpose::Read)
                .await?
            {
                visible.push((binding, observation));
            }
        }
        let snapshot = self.readback(responsibility).await?;
        visible
            .into_iter()
            .map(|(binding, observation)| review(&snapshot, binding, observation))
            .collect()
    }

    /// Resolve the firing occurrence's exact definition, never the newest
    /// revision of a schedule with that ID. This check is an additional
    /// condition only. It never supplies a speaker or a delivery grant.
    pub async fn check_schedule_fire(
        &self,
        schedule_id: Uuid,
        revision: u64,
        host: &dyn WorkDecisionRevisionReader,
    ) -> Result<WorkRevisionReview, WorkRegisterError> {
        let checked = self
            .read_revision(
                &WorkDecisionRevision::Schedule {
                    schedule_id,
                    revision,
                },
                host,
                WorkRevisionPurpose::ScheduleFire,
            )
            .await?;
        if !checked.revision_current || !checked.sole_standing_approval {
            return Err(stale().into());
        }
        Ok(checked)
    }

    /// Require the same pair at both ends now. A rejection can still be
    /// operative. Check verdict, exceptions, competing rulings and native
    /// permissions independently before any action.
    pub async fn check_revision(
        &self,
        citation: &WorkRevisionCitation,
        host: &dyn WorkDecisionRevisionReader,
    ) -> Result<WorkRevisionReview, WorkRegisterError> {
        let checked = self
            .read_revision(&citation.revision, host, WorkRevisionPurpose::Read)
            .await?;
        if !checked.ruling_operative
            || !checked.revision_current
            || &checked.binding.citation != citation
        {
            return Err(stale().into());
        }
        Ok(checked)
    }
}

fn review(
    snapshot: &WorkRegisterReadback,
    binding: WorkDecisionBinding,
    observation: WorkRevisionObservation,
) -> Result<WorkRevisionReview, WorkRegisterError> {
    let c = &binding.citation;
    let row = snapshot.ruling_by_id(&c.ruling).ok_or_else(stale)?;
    binding.verify(&snapshot.responsibility, &row.ruling)?;
    let ruling_operative = snapshot
        .operative_for_subject(&c.subject, &c.topic)
        .any(|candidate| candidate == row);
    let sole_standing_approval = ruling_operative
        && row.ruling.verdict == WorkVerdict::Approved
        && row.ruling.exceptions.is_empty()
        && row
            .ruling
            .grant
            .terms()
            .is_some_and(|t| t.duration == crate::WorkDecisionDuration::Standing)
        && snapshot.operative_for_subject(&c.subject, &c.topic).count() == 1;
    Ok(WorkRevisionReview {
        sole_standing_approval,
        ruling_state: row.ruling.state,
        verdict: row.ruling.verdict,
        ruling_operative,
        revision_current: observation.current.as_ref() == Some(&c.revision),
        binding,
    })
}
