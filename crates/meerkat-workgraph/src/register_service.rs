//! The register service: what a host binds and what a party may ask.
//!
//! A register input is the act of a party, so every one of them needs the
//! actor the HOST bound ([`WorkRegisterService::bound_to`]); no request
//! field can name it. What an input stands on beyond the register's own
//! records is asked of the host ([`WorkRegisterHostFacts`]) and held across
//! the commit: the seat of a named member, a party's decision grant, a
//! succession. An answer that changed since writes nothing, and a host that
//! answers nothing admits nothing that stands on an answer.
//!
//! Which input is legal, by whom, at which version and on which facts is
//! decided by two generated machines and nowhere else:
//! `WorkResponsibilityLifecycleMachine` for a responsibility (open,
//! delegate, name, record the decider, take over, and its version) and
//! `WorkRulingLifecycleMachine` for a proposal and the ruling on it. This
//! service states the request's shape, answers a replayed key, reads the
//! stored records and the WorkGraph, gives the machine the facts as they
//! came out, asks the host where the machine asks for an answer by name,
//! and commits the move the machine answers inside the host's hold of
//! every answer that move stands on. The item an open or a delegation
//! stands on being held is read again by the store, inside that commit
//! ([`WorkRegisterHeldWork`](crate::WorkRegisterHeldWork)): a claim that
//! moved since the service looked admits nothing.
//!
//! Who may do what:
//!
//! - **Open**: a party that holds the piece of work (its claim on the item).
//!   A mob member opens only as the seat the host seats NOW, on the host's
//!   answer held across the commit: the claim is held under the member's
//!   key, which names no seat, so a seat of the same name that the host
//!   does not seat opens nothing. What this does not exclude, because it
//!   is the item's own rule and not the register's: the claim records no
//!   seat, so the member's current seat holds what an earlier seat of the
//!   same key claimed, and may open the responsibility for it. No
//!   register fact passes to it that way: none existed.
//! - **Delegate, name a participant, record the decider**: the responsible
//!   party only. A delegated child is a child item of the responsibility's
//!   work, held by the party it was delegated to; the parent responsibility
//!   is left as it is, and the child names it for good. The decider is
//!   recorded only on the host's answer that the party holds a decision
//!   grant for that scope and work.
//! - **Propose and answer**: every party that takes part (responsible,
//!   decider, consulted, informed). A proposal and an answer are recorded
//!   with the first of those roles the party has, as its readback says it.
//!   An answer decides nothing.
//! - **Rule**: the decider the host bound, and nobody else: a consulted or
//!   an informed participant and the responsible party are refused
//!   `not_the_decider` and nothing is written. The proposal's scope must be
//!   covered by the scope the decider is bound for, and the host must still
//!   answer, held across the commit, that the decider holds a grant for it.
//!   A ruling that replaces an earlier one leaves that one in the register,
//!   marked superseded, in the same commit; its proposal covers the
//!   replaced ruling's scope and affected work.
//! - **Revoke, spend and delete**: the original decider, still bound
//!   and granted for that scope. Only a current one-time approval can
//!   be spent. Deletion retains all earlier steps for audit.
//! - **Take over**: the member the host seated on the responsibility. It
//!   becomes the responsible party; the earlier one is kept as its
//!   predecessor. It was in none of the responsibility's inputs, so it
//!   first reads what it must name, the id and the version, on the host's
//!   answer that it succeeds ([`WorkRegisterService::succession_for_work`]);
//!   the take-over then names that version, so a take-over and an input
//!   of the earlier seat made on one version commit exactly once. A party
//!   that does not succeed is answered `not_the_successor` whether or not
//!   a responsibility stands for the work, and the other side of an
//!   exchange is no party of the register here either.
//! - **Read**: a party that takes part reads the responsibility whole
//!   ([`WorkRegisterReadback`]); anybody else is answered as if there were
//!   none.
//!
//! A refused input writes nothing: no record, no key, no ledger entry.

#[cfg(not(target_arch = "wasm32"))]
#[path = "revision_bindings.rs"]
pub(crate) mod revision_bindings;

#[path = "register_audit.rs"]
mod register_audit;
pub use register_audit::{WorkRegisterAuditEntry, WorkRegisterAuditPage};

#[path = "member_instruction.rs"]
mod member_instruction;
pub use member_instruction::{WorkMemberInstructionPublisher, WorkMemberInstructionRequest};

#[path = "execution_decision.rs"]
mod execution_decision;
pub use execution_decision::{WorkExecutionCitation, WorkExecutionDecision, WorkExecutionReview};

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_core::lifecycle::TurnRequestContext;
use meerkat_core::{
    InstructionActiveRef, InstructionEffect, InstructionSlot, InstructionTargetOwner, Session,
    SessionId,
};

use crate::order::{
    WorkActor, WorkActorRecord, WorkActorSource, WorkMemberSeat, WorkOrderDesignation,
    WorkOrderParty,
};
use crate::order_service::{WorkOrderHoldAnswer, holds_item};
use crate::register::{
    WorkDeciderBinding, WorkDecisionGrant, WorkDecisionGrantAnswer, WorkDecisionScope,
    WorkDelegationRead, WorkParticipant, WorkParticipantRole, WorkProposal, WorkProposalAnswer,
    WorkProposalId, WorkProposalState, WorkRegisterError, WorkRegisterEvent, WorkRegisterInput,
    WorkRegisterOutcome, WorkRegisterReadback, WorkRegisterReceipt, WorkRegisterRefusal,
    WorkRegisterRequest, WorkRegisterRole, WorkRegisterSeatAnswer, WorkResponsibility,
    WorkResponsibilityId, WorkResponsibilityState, WorkResponsibilityTenure, WorkRuling,
    WorkRulingException, WorkRulingId, WorkRulingRead, WorkRulingRevocation, WorkRulingSpend,
    WorkRulingState, WorkSuccessionAnswer, WorkSuccessionRead, WorkSuccessionUseAnswer,
    WorkVerdict,
};
use crate::register_lifecycle::{
    self, BindingGrant, Carried, FactsNeeded, GrantAnswer, HolderRelation, PartyKind, Replaced,
    ResponsibilityAnswer, ResponsibilityFacts, ResponsibilityInput, RulingAnswer, RulingInput,
    RulingPhase, SeatFact, StandingFact, SuccessionFact, SuccessionUseFact, Withdrawal,
};
use crate::register_store::{
    WorkRegisterCommitHold, WorkRegisterHeldStepOutcome, WorkRegisterHeldWork,
    WorkRegisterStepCommit, WorkRegisterStepOutcome, WorkRegisterStore,
};
use crate::service::WorkGraphService;
use crate::types::{WorkAdmission, WorkEdgeKind, WorkItemId, WorkNamespace, WorkOwnerKey};
use crate::{WorkAdmissionKey, WorkGraphError, WorkOwnerKind, WorkProposalCommitment};

/// The answers about register inputs that only the host has.
///
/// Every method is required and none has a default: a reading that was not
/// made is never a negative fact, so a host that implements this trait, or
/// wraps another host's answers, says each answer itself. A host that
/// cannot read what an answer stands on says so by the answer's own
/// "not known" value, and the register refuses that input as not known,
/// with nothing written; it never answers "no" in its place.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkRegisterHostFacts: Send + Sync {
    /// The seat the local mob member named by `key` holds now.
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkRegisterSeatAnswer;

    /// Whether `party` holds a decision grant that covers `scope` for
    /// `work`, and which grant, from which source. The host answers from
    /// its own grants; the register never reads one.
    async fn decision_grant(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> WorkDecisionGrantAnswer;

    /// Whether the host seated `later` on the responsibility for `work`
    /// that `earlier` held. The host answers from its own record of seats
    /// and assignments, never from the two parties sharing a name.
    async fn succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> WorkSuccessionAnswer;

    /// Write, in the host's own record, that a take-over uses the
    /// succession of `later` to the responsibility for `work` that
    /// `earlier` held, by the host's row of `generation`: the generation
    /// this host answered in [`WorkSuccessionAnswer::Succeeds`].
    ///
    /// The register asks this once per take-over, after the host answered
    /// that the party succeeds and BEFORE anything of the take-over is
    /// written; a take-over is made only on
    /// [`WorkSuccessionUseAnswer::Written`]. The host's record decides:
    /// it refuses a row it does not hold at that generation, a row a
    /// take-over used already and a row whose release is owed. A host
    /// that serves no such write answers
    /// [`WorkSuccessionUseAnswer::NotServed`], and a host that cannot say
    /// whether the write stands answers
    /// [`WorkSuccessionUseAnswer::NotKnown`]: it never answers `Written`
    /// for a write it did not see end, and never a refusal for one it
    /// could not make.
    ///
    /// The host finds the row from its own record of the succession, not
    /// from a name the caller supplies. It is called outside the store's
    /// write boundary and may wait on the host's record.
    async fn use_succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
        generation: u64,
    ) -> WorkSuccessionUseAnswer;

    /// Invoke `commit` exactly once while this host would still give
    /// EVERY one of `answers`, and answer
    /// [`WorkOrderHoldAnswer::Held`]; or answer without invoking it:
    /// [`WorkOrderHoldAnswer::NotCurrent`] where one of them is no longer
    /// its answer, [`WorkOrderHoldAnswer::CouldNotHold`] where it could
    /// not hold them across the commit now and read no change of one.
    ///
    /// The store calls this inside its write boundary: do not call back
    /// into the register or the WorkGraph store here. Each answer that
    /// invokes nothing is a statement of this host ("an answer changed",
    /// "I could not hold them now"): a host that never holds its answers
    /// across a commit admits no input that stands on one of them, and
    /// says in its own implementation which of the two it answers.
    fn commit_while_current(
        &self,
        answers: &[WorkRegisterHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer;
}

/// What a host answered about one fact a register input stands on: a
/// value [`WorkRegisterHostFacts::commit_while_current`] is asked to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkRegisterHostAnswer {
    /// The member `key` sits in `seat`.
    #[non_exhaustive]
    Seat {
        /// The member's owner key.
        key: WorkOwnerKey,
        /// The seat the host answered.
        seat: WorkMemberSeat,
    },
    /// `party` holds `grant`, which covers `scope` for `work`.
    #[non_exhaustive]
    Grant {
        /// The party.
        party: WorkOrderParty,
        /// The work.
        work: WorkItemId,
        /// The scope asked about.
        scope: WorkDecisionScope,
        /// The grant the host answered.
        grant: WorkDecisionGrant,
    },
    /// The host seated `later` on the responsibility for `work` that
    /// `earlier` held, by its row of `generation`, and that row stands in
    /// its record as USED: a take-over is committed only after its use
    /// was written, so the answer it is held on is the used row and the
    /// later party's seat.
    #[non_exhaustive]
    Succession {
        /// The work.
        work: WorkItemId,
        /// The earlier responsible party.
        earlier: WorkOrderParty,
        /// The party the host seated on it.
        later: WorkOrderParty,
        /// The generation of the host's row that answered: a succession
        /// the host recorded again for the same work and parties is
        /// another generation, and does not hold this answer.
        generation: u64,
    },
}

/// The host's answers one register input stands on, held across its
/// commit.
struct HeldAnswers {
    facts: Arc<dyn WorkRegisterHostFacts>,
    answers: Vec<WorkRegisterHostAnswer>,
    publication: Option<Arc<dyn WorkRegisterCommitHold>>,
}

impl WorkRegisterCommitHold for HeldAnswers {
    fn commit_while_current(&self, commit: &mut dyn FnMut()) -> WorkOrderHoldAnswer {
        let Some(publication) = &self.publication else {
            return self.facts.commit_while_current(&self.answers, commit);
        };
        // Hold both facts inside the same store write, even on a blocking
        // store thread. A refusal by either leaves the key unconsumed.
        let mut inner = None;
        let outer = self.facts.commit_while_current(&self.answers, &mut || {
            inner = Some(publication.commit_while_current(commit));
        });
        inner.unwrap_or(outer)
    }
}

fn replay_outcome(recorded: WorkRegisterReceipt, digest: &str) -> WorkRegisterOutcome {
    if recorded.identity.request_digest == digest {
        WorkRegisterOutcome::Replayed { receipt: recorded }
    } else {
        WorkRegisterOutcome::Conflict {
            input_key: recorded.identity.key,
            step: recorded.step,
        }
    }
}

/// How often an input is given to its machine at most: once, and once
/// more for every fact the machine can ask for.
const STAGES: usize = 4;

/// Whether the register's own record of `responsibility` holds a take-over
/// made on the host's succession row of `generation`, from the party that
/// is responsible now to `later`: a closed tenure of the responsible party
/// that records that generation and that `later` followed.
///
/// A tenure with no recorded generation records no use, whatever the
/// generation asked about is.
pub(crate) fn taken_on(
    responsibility: &WorkResponsibility,
    later: &WorkOrderParty,
    generation: u64,
) -> bool {
    let tenures = &responsibility.predecessors;
    tenures.iter().enumerate().any(|(at, tenure)| {
        let followed_by = tenures
            .get(at + 1)
            .map_or(&responsibility.responsible, |next| &next.party);
        tenure.succession_generation == Some(generation)
            && tenure.party == responsibility.responsible
            && followed_by == later
    })
}

/// A party a request designates, as far as it is pinned.
struct Designated {
    kind: PartyKind,
    /// The host's answer about a named member's seat, once asked.
    seat: SeatFact,
    /// The pinned party: an owner that is no mob member from the start,
    /// a mob member once the host answered a seat.
    party: Option<WorkOrderParty>,
    /// The host's answer to hold across the commit.
    held: Option<WorkRegisterHostAnswer>,
}

/// What one input writes, before its receipt and ledger entry are made.
struct Writes {
    responsibility: WorkResponsibility,
    expected_version: Option<u64>,
    child: Option<WorkResponsibility>,
    proposal: Option<WorkProposal>,
    rulings: Vec<WorkRuling>,
    proposal_id: Option<WorkProposalId>,
    ruling_id: Option<WorkRulingId>,
    supersedes: Option<WorkRulingId>,
    held: Vec<WorkRegisterHostAnswer>,
    /// The work the input stands on being held, read inside the commit.
    held_work: Vec<WorkRegisterHeldWork>,
}

impl Writes {
    fn of(responsibility: WorkResponsibility, expected_version: Option<u64>) -> Self {
        Self {
            responsibility,
            expected_version,
            child: None,
            proposal: None,
            rulings: Vec::new(),
            proposal_id: None,
            ruling_id: None,
            supersedes: None,
            held: Vec::new(),
            held_work: Vec::new(),
        }
    }
}

/// What the host must verify against the original record. On a read,
/// `principal` is the current reader, who may differ from the proposer.
pub struct WorkInstructionOriginRequest<'a> {
    /// The host-bound party asking to propose or cite.
    pub principal: &'a WorkOwnerKey,
    /// The register realm.
    pub realm_id: &'a str,
    /// The register namespace within this realm.
    pub namespace: &'a WorkNamespace,
    /// The responsibility whose readers may see the proposed words.
    pub responsibility: &'a WorkResponsibilityId,
    /// Absent on proposal, present on citation.
    pub proposal: Option<&'a WorkProposalId>,
    /// The session whose owner has authorized this operation.
    pub session_id: &'a SessionId,
    /// The exact applied entry in that session.
    pub instruction: &'a InstructionActiveRef,
}

/// A host's evidence of who wrote this instruction, scoped to one local
/// session revision. The host retains the original. The register commits
/// a digest. Ordinary readers see the words in the proposal. The author
/// and original message metadata stay with the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkInstructionOrigin {
    /// The session named by the host's original binding.
    pub session_id: SessionId,
    /// The entry bound to the original message when it was recorded.
    pub instruction: InstructionActiveRef,
    /// The authenticated author, identified within this host.
    pub speaker: WorkOwnerKey,
    /// Stable channel identifier, qualified by the host.
    pub channel: String,
    /// Stable message identifier within the channel.
    pub message_id: String,
    /// Exact version of the original message.
    pub message_revision: String,
    /// Time the author sent this revision.
    pub authored_at: DateTime<Utc>,
    /// Verbatim text. The entire message must match the instruction.
    pub words: String,
}

impl WorkInstructionOrigin {
    fn valid_metadata(&self) -> bool {
        use crate::register::{WORK_REGISTER_REF_MAX_BYTES, canonical_text};
        self.speaker.kind == WorkOwnerKind::Principal
            && [
                &self.speaker.id,
                &self.channel,
                &self.message_id,
                &self.message_revision,
            ]
            .into_iter()
            .all(|field| {
                field.len() <= WORK_REGISTER_REF_MAX_BYTES
                    && canonical_text(
                        "instruction origin",
                        field.clone(),
                        WORK_REGISTER_REF_MAX_BYTES,
                    )
                    .is_ok()
            })
    }
}

impl WorkInstructionOriginRequest<'_> {
    fn resolve(
        &self,
        source: &dyn WorkInstructionSource,
        words: &str,
    ) -> Result<Option<WorkInstructionOrigin>, WorkInstructionCitationError> {
        use WorkInstructionCitationError::Unavailable;
        let Some(origin) = source.original_message(self) else {
            return Ok(None);
        };
        if &origin.session_id != self.session_id
            || &origin.instruction != self.instruction
            || origin.words != words
            || !origin.valid_metadata()
        {
            return Err(Unavailable);
        }
        Ok(Some(origin))
    }
}

/// A host's separately authorized archive of original messages. A host
/// that retains no such archive need not implement this interface. There
/// is no fallback to the current session or to matching text.
pub trait WorkInstructionHistory: Sync {
    /// Check disclosure for this principal and exact proposal now. Return
    /// only the independently retained record linked to that proposal.
    /// Return None if the record is gone or access cannot be established.
    fn original_for_history(
        &self,
        principal: &WorkOwnerKey,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Option<WorkInstructionOrigin>;
}

/// A host's current assessment of an exact instruction revision for
/// citation. This concerns the source only. It cannot change a ruling,
/// modify a session or confer permission to act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkInstructionValidity {
    /// The source owner confirms the entry with no additional time limit.
    Current,
    /// The source owner supplied an exclusive UTC deadline.
    Until(DateTime<Utc>),
    /// The owner explicitly withdrew this revision.
    Withdrawn,
    /// The owner cannot establish validity or disclose it to this reader.
    Unavailable,
}

/// The host's source for one session. Bind this to the session owner and
/// the current authenticated request, never to a caller-supplied document.
/// A register role is not session access. The owner must enforce its own
/// access rules and return `None` when it cannot provide a current,
/// authorized session for this exact principal and subject. Neither method
/// grants access. There is deliberately no implementation for `Session`.
///
/// The borrow is a snapshot. The host must keep the source and its access
/// current for the operation; the register cannot fence the session store.
pub trait WorkInstructionSource: Sync {
    /// The principal may share these words with the responsibility's readers
    /// in this decision scope. Merely being able to read them is not enough.
    fn for_proposal(
        &self,
        principal: &WorkOwnerKey,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        scope: &WorkDecisionScope,
        slot: &InstructionSlot,
    ) -> Option<&Session>;

    /// The principal may read the current source of this particular citation.
    fn for_citation(
        &self,
        principal: &WorkOwnerKey,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
        slot: &InstructionSlot,
    ) -> Option<&Session>;

    /// Check the owner's current validity record after the session,
    /// approval and source commitment have been verified. The default
    /// relies on the current entry supplied by [Self::for_citation].
    /// Hosts with deadlines or external withdrawals must consult their
    /// own record on each read, including after restart. Return
    /// [WorkInstructionValidity::Unavailable] if that record is missing.
    /// Never derive validity from an interpretation or the message text.
    fn citation_validity(
        &self,
        _request: &WorkInstructionOriginRequest<'_>,
    ) -> WorkInstructionValidity {
        WorkInstructionValidity::Current
    }

    /// Supply a verified original only from a binding the host recorded
    /// for this exact instruction revision. Independently authorize use
    /// of the source on proposal and disclosure to the current reader on
    /// citation. Never infer authorship from a requester or matching text.
    /// Keep this evidence current under the same guard as the session.
    ///
    /// Returning `None` permits an unattributed proposal. Once a message
    /// has been committed, missing evidence prevents citation.
    fn original_message(
        &self,
        _request: &WorkInstructionOriginRequest<'_>,
    ) -> Option<WorkInstructionOrigin> {
        None
    }
}

/// Obtain a fresh source for a service that outlives one request. The host
/// owns the mapping to a committed session. Do not accept caller-supplied
/// words, a session ID, or an actor. Return `None` if this principal's
/// access or the current session cannot be established. Keep the session
/// and authorization current until the returned guard is dropped. The
/// guard's [`WorkInstructionSource::for_citation`] also checks the exact
/// scoped read before handing the session to the register.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkInstructionReader: Send + Sync {
    /// Open one read for the server's host-bound principal.
    async fn open(
        &self,
        principal: &WorkOwnerKey,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
        slot: &InstructionSlot,
    ) -> Option<Arc<dyn WorkInstructionSource + Send>>;
}

/// The exact decision a host wants to reference in a foreground request.
/// The session is the intended destination. It never selects the source.
/// Supply the work and topic of the action being considered, independently
/// of the proposal the host is checking.
#[derive(Clone, Copy)]
pub struct WorkInstructionContextRequest<'a> {
    /// The session making the model request.
    pub session: &'a SessionId,
    /// The operator instruction already in that session.
    pub slot: &'a InstructionSlot,
    /// The responsibility under which it was proposed.
    pub responsibility: &'a WorkResponsibilityId,
    /// The proposal that recorded the source.
    pub proposal: &'a WorkProposalId,
    /// The particular approval the host intends to cite.
    pub ruling: &'a WorkRulingId,
    /// The action's work item.
    pub work: &'a WorkItemId,
    /// The action's topic.
    pub topic: &'a crate::WorkDecisionTopic,
}

/// Original authorship as recorded by the operator instruction itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkInstructionSpeaker {
    /// Session-owned instruction entries record no original speaker.
    Unavailable,
}

/// A host-attested operator instruction with an unconditional approval for
/// the responsibility's own work. A read at one point in time, not a grant:
/// resolve it again before relying on it after a change of session or ruling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkInstructionCitation {
    session_id: SessionId,
    instruction: InstructionActiveRef,
    proposal: WorkProposal,
    approval: WorkRuling,
    expires_at: Option<DateTime<Utc>>,
}

impl WorkInstructionCitation {
    /// The session whose own operator entry supplied the words.
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    /// The slot, revision, digest and byte count verified against that entry.
    pub fn instruction(&self) -> &InstructionActiveRef {
        &self.instruction
    }

    /// The exclusive deadline the source owner supplied at read time.
    /// None gives no assurance about future validity.
    pub fn expires_at(&self) -> Option<DateTime<Utc>> {
        self.expires_at
    }

    /// The exact instruction, not the decider's statement or an interpretation.
    pub fn words(&self) -> &str {
        &self.proposal.question
    }

    /// The session entry alone does not identify its author. For a
    /// separately verified message, use
    /// [`WorkRegisterService::cite_operator_instruction_with_origin`].
    pub const fn original_speaker(&self) -> WorkInstructionSpeaker {
        WorkInstructionSpeaker::Unavailable
    }

    /// The party that filed the proposal. The source speaker may differ.
    pub fn proposed_by(&self) -> &WorkActorRecord {
        &self.proposal.proposer
    }

    /// Participants' attributed interpretations. None is a decision.
    pub fn answers(&self) -> &[WorkProposalAnswer] {
        &self.proposal.answers
    }

    /// The operative decision, including the proposal, work, scope, decider
    /// and grant on which the decider ruled.
    pub fn approval(&self) -> &WorkRuling {
        &self.approval
    }
}

/// Why a host could not propose or cite a session instruction.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorkInstructionCitationError {
    /// Only a host-authenticated principal can propose or cite the source.
    #[error("proposing or citing an operator instruction requires a host principal")]
    HostPrincipalRequired,
    /// No applied, session-owned instruction matches the recorded target.
    #[error("the operator instruction is not available for citation")]
    Unavailable,
    /// The register clock reached the source owner's exclusive deadline.
    #[error("the operator instruction has expired")]
    Expired,
    /// The owner explicitly withdrew the verified revision.
    #[error("the operator instruction was withdrawn")]
    Withdrawn,
    /// The session could not validate its target or instruction entries.
    #[error(transparent)]
    InvalidSource(#[from] meerkat_core::InstructionStateError),
    /// The requested reference cannot be represented within the turn budget.
    #[error("the operator instruction reference exceeds the request context limit")]
    ContextTooLarge,
    /// No stored proposal receipt binds these words to this exact source,
    /// or the requested destination, work, topic or ruling does not match.
    #[error("the proposal does not attest to this operator instruction")]
    Unrelated,
    /// Silence, answers, a rejection, exceptions or a superseded ruling do
    /// not establish unconditional approval.
    #[error("the proposal has no operative unconditional approval")]
    NotApproved,
    /// The register refused the input or read, or the store failed.
    #[error(transparent)]
    Register(#[from] WorkRegisterError),
}

// Write into a fixed slice: a long or heavily escaped identifier must
// never allocate an unbounded prompt or result in a partial reference.
fn bounded_reference(
    value: &impl serde::Serialize,
) -> Result<TurnRequestContext, WorkInstructionCitationError> {
    use WorkInstructionCitationError::{ContextTooLarge, Unavailable};

    const LIMIT: usize = 2048;
    let mut buffer = vec![0; LIMIT];
    let mut remaining = buffer.as_mut_slice();
    serde_json::to_writer(&mut remaining, value).map_err(|e| {
        if e.is_io() {
            ContextTooLarge
        } else {
            Unavailable
        }
    })?;
    let written = LIMIT - remaining.len();
    buffer.truncate(written);
    let text = String::from_utf8(buffer).map_err(|_| Unavailable)?;
    TurnRequestContext::new(text).map_err(|_| Unavailable)
}

impl WorkRegisterReadback {
    /// Summarize the operative rulings for one action in this authorized
    /// snapshot. The host must separately authorize disclosure to the
    /// intended reader. Refresh the snapshot at run start or after compaction.
    /// This builds a reference only. It grants nothing and sends nothing.
    ///
    /// The JSON fits in 2048 UTF-8 bytes. Counts cover every matching row,
    /// even when only a prefix of whole references fits. Read the ruling
    /// with [Self::decision_trace_by_id] for the statement and exceptions.
    /// Neither a decider nor a proposer identifies the original speaker.
    /// No instruction body, deliberation or ruling prose is included.
    pub fn decision_digest_for_action(
        &self,
        work: &WorkItemId,
        topic: &crate::WorkDecisionTopic,
    ) -> Result<TurnRequestContext, WorkGraphError> {
        #[derive(serde::Serialize)]
        struct Reference<'a> {
            ruling_id: &'a WorkRulingId,
            inherited_from: Option<&'a WorkResponsibilityId>,
            verdict: WorkVerdict,
            exception_count: usize,
            decider: &'a WorkActorRecord,
            grant_at_commit: &'a WorkDecisionGrant,
            proposed_by: Option<&'a WorkActorRecord>,
        }

        #[derive(serde::Serialize)]
        struct Digest<'a> {
            origin: &'static str,
            original_speaker: &'static str,
            grants_permission: bool,
            responsibility_id: &'a WorkResponsibilityId,
            work_id: &'a WorkItemId,
            topic: &'a crate::WorkDecisionTopic,
            matched: usize,
            rejected: usize,
            with_exceptions: usize,
            omitted: usize,
            operative: Vec<Reference<'a>>,
        }

        let mut digest = Digest {
            origin: "workgraph_register_snapshot",
            original_speaker: "unavailable",
            grants_permission: false,
            responsibility_id: &self.responsibility.id,
            work_id: work,
            topic,
            matched: 0,
            rejected: 0,
            with_exceptions: 0,
            omitted: 0,
            operative: Vec::new(),
        };
        for row in self.operative_for_action(work, topic) {
            digest.matched += 1;
            digest.rejected += usize::from(row.ruling.verdict == WorkVerdict::Rejected);
            digest.with_exceptions += usize::from(!row.ruling.exceptions.is_empty());
        }

        // Encode the envelope too. A row can cost more after escaping.
        // Keep the last whole result and stop at the first omitted row.
        digest.omitted = digest.matched;
        let mut result = bounded_reference(&digest).map_err(|_| {
            WorkGraphError::InvalidInput(
                "cannot encode the decision digest header within the context limit".into(),
            )
        })?;
        for row in self.operative_for_action(work, topic) {
            let trace = self.decision_trace_by_id(&row.ruling.id).ok_or_else(|| {
                WorkGraphError::InvalidInput("ambiguous decision digest ruling ID".into())
            })?;
            let ruling = &trace.decision.ruling;
            digest.operative.push(Reference {
                ruling_id: &ruling.id,
                inherited_from: trace.decision.inherited_from.as_ref(),
                verdict: ruling.verdict,
                exception_count: ruling.exceptions.len(),
                decider: &ruling.decider,
                grant_at_commit: &ruling.grant,
                proposed_by: trace.proposal.map(|proposal| &proposal.proposer),
            });
            digest.omitted -= 1;
            match bounded_reference(&digest) {
                Ok(next) => result = next,
                Err(WorkInstructionCitationError::ContextTooLarge) => break,
                Err(_) => {
                    return Err(WorkGraphError::InvalidInput(
                        "cannot encode the decision digest".into(),
                    ));
                }
            }
        }
        Ok(result)
    }
}

#[test]
fn instruction_reference_counts_encoded_bytes_and_never_truncates() {
    // Two quotes around the string and two bytes for every escaped quote.
    let exact = "\"".repeat(1023);
    assert_eq!(
        bounded_reference(&exact).map(|c| c.as_str().len()).ok(),
        Some(2048)
    );
    assert!(matches!(
        bounded_reference(&format!("{exact}x")),
        Err(WorkInstructionCitationError::ContextTooLarge)
    ));
}

/// Require both the current target and the verified origin-local entry. A
/// pending replacement or revocation disqualifies the old entry even before
/// a fresh run has applied the change. Other slots may still be pending.
fn current_instruction(
    session: &Session,
    slot: &InstructionSlot,
) -> Result<(InstructionActiveRef, String), WorkInstructionCitationError> {
    use WorkInstructionCitationError::Unavailable;

    let target = session.instruction_target_state()?.ok_or(Unavailable)?;
    let recorded = target.slot(slot).ok_or(Unavailable)?;
    if target.owner() != &InstructionTargetOwner::Session
        || recorded.effect != InstructionEffect::Active
        || recorded.pending_body.is_some()
    {
        return Err(Unavailable);
    }
    let effective = session
        .effective_operator_instruction_set()
        .map_err(meerkat_core::InstructionStateError::MalformedHistory)?;
    let entry = effective.slot(slot).ok_or(Unavailable)?;
    let body = entry.body().ok_or(Unavailable)?;
    let digest = entry.content_sha256().ok_or(Unavailable)?;
    if entry.revision() != recorded.revision
        || recorded.content_sha256.as_ref() != Some(digest)
        || recorded.body_bytes != body.len() as u64
    {
        return Err(Unavailable);
    }
    Ok((
        InstructionActiveRef {
            namespace: slot.namespace.clone(),
            key: slot.key.clone(),
            revision: entry.revision(),
            content_sha256: digest.clone(),
            body_bytes: recorded.body_bytes,
        },
        body.to_owned(),
    ))
}

fn unconditional_approval(ruling: &WorkRuling) -> bool {
    ruling.verdict == WorkVerdict::Approved
        && ruling.superseded_by.is_none()
        && ruling.exceptions.is_empty()
}

fn host_proposal(proposal: &WorkProposal) -> bool {
    proposal.proposer.source == WorkActorSource::HostPrincipal
        && proposal
            .proposer
            .party
            .owner_key()
            .is_some_and(|key| key.kind == WorkOwnerKind::Principal)
}

// Count every ruling on the action before testing eligibility. A rejection,
// exception or inherited ruling can never be discarded to break a tie.
fn sole_instruction_approval<'a>(
    read: &'a WorkRegisterReadback,
    work: &WorkItemId,
    topic: &crate::WorkDecisionTopic,
) -> Result<&'a WorkRuling, WorkInstructionCitationError> {
    use WorkInstructionCitationError::NotApproved;

    let mut matches = read.operative_for_action(work, topic);
    let row = matches.next().ok_or(NotApproved)?;
    let ruling = &row.ruling;
    if matches.next().is_some()
        || row.inherited_from.is_some()
        || &read.responsibility.work != work
        || ruling.responsibility != read.responsibility.id
        || ruling.affects.as_slice() != std::slice::from_ref(work)
        || !unconditional_approval(ruling)
        || read.ruling_by_id(&ruling.id).is_none()
    {
        return Err(NotApproved);
    }
    let mut proposals = read.proposals.iter().filter(|p| p.id == ruling.proposal);
    let proposal = proposals.next().ok_or(NotApproved)?;
    if proposals.next().is_some()
        || !host_proposal(proposal)
        || proposal.ruling.as_ref() != Some(&ruling.id)
    {
        return Err(NotApproved);
    }
    Ok(ruling)
}

/// The responsibility register of one WorkGraph realm and namespace.
#[derive(Clone)]
pub struct WorkRegisterService {
    graph: WorkGraphService,
    store: Arc<dyn WorkRegisterStore>,
    actor: Option<WorkActor>,
    host: Option<Arc<dyn WorkRegisterHostFacts>>,
    always_hold: bool,
    instruction_reader: Option<Arc<dyn WorkInstructionReader>>,
    member_publisher: Option<Arc<dyn WorkMemberInstructionPublisher>>,
}

impl WorkRegisterService {
    /// The register of `graph`'s realm and namespace, kept in `store`.
    /// Bound to no actor and with no host answers: it admits nothing yet.
    pub fn new(graph: WorkGraphService, store: Arc<dyn WorkRegisterStore>) -> Self {
        Self {
            graph,
            store,
            actor: None,
            host: None,
            always_hold: false,
            instruction_reader: None,
            member_publisher: None,
        }
    }

    /// The same register, bound to the party the host established. Only
    /// host code calls this.
    #[must_use]
    pub fn bound_to(mut self, actor: WorkActor) -> Self {
        self.actor = Some(actor);
        self
    }

    /// Keep the paired store and pinned party, but judge items by the
    /// audience the surface resolved for this call.
    pub(crate) fn for_item_reader(&self, grant: &crate::WorkGraphAudienceGrant) -> Self {
        let mut bound = self.clone();
        bound.graph = bound.graph.with_audience_grant(grant.clone());
        bound
    }

    /// The same register, with the host's answers installed.
    #[must_use]
    pub fn with_host_facts(mut self, facts: Arc<dyn WorkRegisterHostFacts>) -> Self {
        self.host = Some(facts);
        self
    }

    /// Require the host to fence every new commit, even when it relies
    /// only on the caller's identity. The host must be installed and
    /// willing to hold the caller's authorization with an empty answer list.
    /// For a mob member, recheck the caller's seat before reading any
    /// register record and include that seat in the host's commit hold.
    #[must_use]
    pub fn with_commit_fence(mut self) -> Self {
        self.always_hold = true;
        self
    }

    fn actor(&self) -> Result<&WorkActor, WorkRegisterError> {
        self.actor
            .as_ref()
            .ok_or_else(|| WorkRegisterRefusal::ActorRequired.into())
    }

    fn scope(&self) -> Result<(String, WorkNamespace), WorkRegisterError> {
        Ok(self.graph.scope(None, None)?)
    }

    fn item_ref(&self, work: &WorkItemId) -> Result<crate::types::WorkItemRef, WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        Ok(crate::types::WorkItemRef {
            realm_id,
            namespace,
            item_id: work.clone(),
        })
    }

    /// Check the work named by a record without returning its id in a
    /// refusal to the caller that named only the record.
    async fn given_work(&self, work: &WorkItemId) -> Result<bool, WorkRegisterError> {
        Ok(self
            .graph
            .reader_is_given_after_reading(&self.item_ref(work)?)
            .await?)
    }

    async fn given_affected_work(&self, work: &[WorkItemId]) -> Result<bool, WorkRegisterError> {
        for id in work {
            if !self.given_work(id).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// All the work behind this answer must be visible together. The caller
    /// named a responsibility, so do not identify an item it cannot read.
    async fn require_answer_work(
        &self,
        owner: &WorkResponsibility,
        related: &BTreeSet<WorkItemId>,
    ) -> Result<(), WorkRegisterError> {
        let (realm, namespace) = self.scope()?;
        if self
            .graph
            .reader_is_given_work_together(&realm, &namespace, &owner.work, related)
            .await?
        {
            Ok(())
        } else {
            Err(WorkRegisterRefusal::ResponsibilityNotFound.into())
        }
    }

    /// A register role grants no item audience. For a limited reader,
    /// bracket the record read by the graph's judgment, just as a binding
    /// read is bracketed. No store error is treated as an absent row.
    async fn as_given(
        &self,
        row: Option<WorkResponsibility>,
    ) -> Result<Option<WorkResponsibility>, WorkRegisterError> {
        let Some(first) = row else { return Ok(None) };
        let work = self.item_ref(&first.work)?;
        if !self.graph.an_audience_could_hide(&work).await? {
            return Ok(Some(first));
        }
        if !self.graph.reader_is_given_after_reading(&work).await? {
            return Ok(None);
        }
        let Some(second) = self
            .store
            .responsibility(&work.realm_id, &work.namespace, &first.id)
            .await?
        else {
            return Ok(None);
        };
        if second.work != first.work || !self.graph.reader_is_given_after_reading(&work).await? {
            return Ok(None);
        }
        Ok(Some(second))
    }

    async fn by_work_as_given(
        &self,
        work: &WorkItemId,
    ) -> Result<Option<WorkResponsibility>, WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        let row = self
            .store
            .responsibility_for_work(&realm_id, &namespace, work)
            .await?;
        self.as_given(row).await
    }

    /// The responsibility `id` and the role the bound actor has in it. A
    /// party that takes no part is answered as if there were none.
    async fn load(
        &self,
        id: &WorkResponsibilityId,
    ) -> Result<(WorkResponsibility, WorkRegisterRole), WorkRegisterError> {
        let actor = self.actor()?;
        let Some(responsibility) = self.taken_part_in(id, actor).await? else {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        };
        let Some(role) = responsibility.role_of(actor.party()) else {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        };
        Ok((responsibility, role))
    }

    /// Whether the local owner `key` holds the item `work` now.
    async fn holds(
        &self,
        key: &WorkOwnerKey,
        work: &WorkItemId,
    ) -> Result<bool, WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        let item = match self
            .graph
            .get(Some(realm_id), Some(namespace), work.clone())
            .await
        {
            Ok(item) => item,
            // An absent item and an item this reader cannot see supply the same
            // holder fact. The register machine decides the refusal in either case.
            Err(WorkGraphError::NotFound { .. }) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let now = self.graph.store().get_store_time_utc().await?;
        Ok(holds_item(&item, key, now))
    }

    /// The work under `responsibility`: its own, and the work of every
    /// responsibility delegated under it, directly or further down.
    async fn work_under(
        &self,
        responsibility: &WorkResponsibility,
    ) -> Result<BTreeSet<WorkItemId>, WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        let mut work = BTreeSet::from([responsibility.work.clone()]);
        let mut seen = BTreeSet::from([responsibility.id.clone()]);
        let mut next = vec![responsibility.id.clone()];
        while let Some(parent) = next.pop() {
            for child in self
                .store
                .delegated_under(&realm_id, &namespace, &parent)
                .await?
            {
                if seen.insert(child.id.clone()) {
                    work.insert(child.work);
                    next.push(child.id);
                }
            }
        }
        Ok(work)
    }

    /// A duplicate key is a read of an immutable receipt, not another input.
    /// A later unrelated delegation need not be visible to read this receipt.
    async fn replay_in_seat(
        &self,
        receipt: WorkRegisterReceipt,
        digest: &str,
    ) -> Result<WorkRegisterOutcome, WorkRegisterError> {
        self.require_replay_reader(&receipt).await?;
        Ok(replay_outcome(receipt, digest))
    }

    /// Check the historical receipt, independently of any full readback.
    pub(crate) async fn require_replay_reader(
        &self,
        receipt: &WorkRegisterReceipt,
    ) -> Result<(), WorkRegisterError> {
        self.bound_seat_stands().await?;
        self.check_receipt_reader(receipt)
            .await
            .map_err(|error| match error {
                WorkRegisterError::Graph(WorkGraphError::NotFound { .. }) => {
                    WorkRegisterRefusal::ResponsibilityNotFound.into()
                }
                other => other,
            })?;
        self.bound_seat_stands().await
    }

    async fn check_receipt_reader(
        &self,
        receipt: &WorkRegisterReceipt,
    ) -> Result<(), WorkRegisterError> {
        let owner = &receipt.responsibility_id;
        let (realm, namespace) = self.scope()?;
        let names_other_records = receipt.child_id.is_some()
            || receipt.proposal_id.is_some()
            || receipt.ruling_id.is_some()
            || receipt.supersedes.is_some();
        let (first, _) = self.load(owner).await?;
        // An open receipt names only the owner. For other receipts the named
        // records must exist under that owner even in an unrestricted scope.
        if !names_other_records {
            return Ok(());
        }

        let mut related = BTreeSet::new();
        if let Some(id) = &receipt.child_id {
            let child = self
                .store
                .responsibility(&realm, &namespace, id)
                .await?
                .filter(|row| row.parent.as_ref() == Some(owner))
                .ok_or(WorkRegisterRefusal::ResponsibilityNotFound)?;
            related.insert(child.work);
        }
        if let Some(id) = &receipt.proposal_id {
            let proposal = self
                .store
                .proposal(&realm, &namespace, id)
                .await?
                .filter(|row| &row.responsibility == owner)
                .ok_or(WorkRegisterRefusal::ResponsibilityNotFound)?;
            related.extend(proposal.affects);
        }
        for id in receipt.ruling_id.iter().chain(&receipt.supersedes) {
            let ruling = self
                .store
                .ruling(&realm, &namespace, id)
                .await?
                .filter(|row| &row.responsibility == owner)
                .ok_or(WorkRegisterRefusal::ResponsibilityNotFound)?;
            related.extend(ruling_work(&ruling).cloned());
        }
        // The receipt describes an earlier write. Recheck current participation
        // and judge only that receipt's work together, not the current version
        // or every item in a full readback.
        let (current, _) = self.load(owner).await?;
        if current.work != first.work {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        }
        self.require_answer_work(&current, &related).await
    }

    fn instruction_principal(&self) -> Result<&WorkOwnerKey, WorkInstructionCitationError> {
        let actor = self.actor()?;
        actor
            .owner_key()
            .filter(|key| {
                actor.source() == WorkActorSource::HostPrincipal
                    && key.kind == WorkOwnerKind::Principal
            })
            .ok_or(WorkInstructionCitationError::HostPrincipalRequired)
    }

    /// Propose the exact words of an effective, session-owned instruction
    /// for this responsibility's own work. Only the host supplies `source`.
    /// The bound principal attests to this source, not to a decision. This
    /// uses ordinary proposal limits and visibility: every register reader
    /// will be able to read the words. The source owner must independently
    /// authorize sharing. Cite by responsibility and proposal IDs.
    pub async fn propose_operator_instruction(
        &self,
        key: WorkAdmissionKey,
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        scope: WorkDecisionScope,
        source: &dyn WorkInstructionSource,
        slot: &InstructionSlot,
    ) -> Result<WorkRegisterOutcome, WorkInstructionCitationError> {
        let principal = self.instruction_principal()?;
        let (realm, namespace) = self.scope()?;
        let session = source
            .for_proposal(principal, &realm, &namespace, &responsibility, &scope, slot)
            .ok_or(WorkInstructionCitationError::Unavailable)?;
        let (instruction, words) = current_instruction(session, slot)?;
        let origin = WorkInstructionOriginRequest {
            principal,
            realm_id: &realm,
            namespace: &namespace,
            responsibility: &responsibility,
            proposal: None,
            session_id: session.id(),
            instruction: &instruction,
        }
        .resolve(source, &words)?;
        let input = WorkRegisterInput::propose(responsibility, expected_version, scope, words);
        Ok(self
            .submit(
                WorkRegisterRequest::new(key, input),
                Some((session.id(), &instruction, origin.as_ref())),
                None,
            )
            .await?)
    }

    /// Make one keyed input to the register.
    pub async fn input(
        &self,
        request: WorkRegisterRequest,
    ) -> Result<WorkRegisterOutcome, WorkRegisterError> {
        self.submit(request, None, None).await
    }

    async fn submit(
        &self,
        request: WorkRegisterRequest,
        source: Option<(
            &SessionId,
            &InstructionActiveRef,
            Option<&WorkInstructionOrigin>,
        )>,
        publication: Option<Arc<dyn WorkRegisterCommitHold>>,
    ) -> Result<WorkRegisterOutcome, WorkRegisterError> {
        let actor = self.actor()?.clone();
        if self.always_hold {
            self.bound_seat_stands().await?;
        }
        request.input.validate()?;
        let (realm_id, namespace) = self.scope()?;
        let digest = request
            .input
            .scoped_digest(&realm_id, &namespace, actor.party(), source);
        if let Some(recorded) = self
            .store
            .register_input(&realm_id, &namespace, actor.party(), &request.key)
            .await?
        {
            return self.replay_in_seat(recorded, &digest).await;
        }
        let now = self.store.register_time_utc().await?;
        let step = request.input.step();
        let writes = match request.input {
            WorkRegisterInput::Open { work } => self.open(&actor, work, now).await?,
            WorkRegisterInput::Delegate {
                responsibility,
                expected_version,
                child_work,
                to,
            } => {
                self.delegate(
                    &actor,
                    &responsibility,
                    expected_version,
                    child_work,
                    &to,
                    now,
                )
                .await?
            }
            WorkRegisterInput::Name {
                responsibility,
                expected_version,
                participant,
                role,
            } => {
                self.name(
                    &actor,
                    &responsibility,
                    expected_version,
                    &participant,
                    role,
                    now,
                )
                .await?
            }
            WorkRegisterInput::BindDecider {
                responsibility,
                expected_version,
                decider,
                scope,
            } => {
                self.bind_decider(
                    &actor,
                    &responsibility,
                    expected_version,
                    &decider,
                    scope,
                    now,
                )
                .await?
            }
            WorkRegisterInput::Propose {
                responsibility,
                expected_version,
                scope,
                affects,
                question,
            } => {
                self.propose(
                    &actor,
                    &responsibility,
                    expected_version,
                    scope,
                    affects,
                    question,
                    now,
                )
                .await?
            }
            WorkRegisterInput::Answer {
                responsibility,
                expected_version,
                proposal,
                text,
                interpretation,
            } => {
                self.answer(
                    &actor,
                    &responsibility,
                    expected_version,
                    &proposal,
                    Answered {
                        text,
                        interpretation,
                    },
                    now,
                )
                .await?
            }
            WorkRegisterInput::Rule {
                responsibility,
                expected_version,
                proposal,
                verdict,
                statement,
                reason,
                exceptions,
                supersedes,
            } => {
                self.rule(
                    &actor,
                    &responsibility,
                    expected_version,
                    &proposal,
                    Ruled {
                        verdict,
                        statement,
                        reason,
                        exceptions,
                        supersedes,
                    },
                    now,
                )
                .await?
            }
            WorkRegisterInput::Revoke {
                responsibility,
                expected_version,
                ruling,
                reason,
            } => {
                self.withdraw(
                    &actor,
                    &responsibility,
                    expected_version,
                    &ruling,
                    Withdrawal::Revoke,
                    reason,
                    now,
                )
                .await?
            }
            WorkRegisterInput::Spend {
                responsibility,
                expected_version,
                ruling,
                action_id,
            } => {
                self.withdraw(
                    &actor,
                    &responsibility,
                    expected_version,
                    &ruling,
                    Withdrawal::Spend,
                    action_id,
                    now,
                )
                .await?
            }
            WorkRegisterInput::Delete {
                responsibility,
                expected_version,
                ruling,
                reason,
            } => {
                self.withdraw(
                    &actor,
                    &responsibility,
                    expected_version,
                    &ruling,
                    Withdrawal::Delete,
                    reason,
                    now,
                )
                .await?
            }
            WorkRegisterInput::TakeOver {
                work,
                expected_version,
            } => self.take_over(&actor, &work, expected_version, now).await?,
        };
        let receipt = WorkRegisterReceipt {
            responsibility_id: writes.responsibility.id.clone(),
            responsibility_version: writes.responsibility.version,
            step,
            child_id: writes.child.as_ref().map(|child| child.id.clone()),
            proposal_id: writes.proposal_id.clone(),
            ruling_id: writes.ruling_id.clone(),
            supersedes: writes.supersedes.clone(),
            identity: WorkAdmission {
                key: request.key,
                request_digest: digest.clone(),
            },
            at: now,
        };
        let event = WorkRegisterEvent {
            seq: 0,
            realm_id,
            namespace,
            responsibility_id: receipt.responsibility_id.clone(),
            responsibility_version: receipt.responsibility_version,
            step,
            actor: actor.record(),
            proposal_id: receipt.proposal_id.clone(),
            ruling_id: receipt.ruling_id.clone(),
            at: now,
        };
        let expected_version = writes.expected_version;
        let commit = WorkRegisterStepCommit {
            caller: actor.party().clone(),
            receipt: receipt.clone(),
            responsibility: writes.responsibility,
            expected_version,
            held_work: writes.held_work,
            item_reader: Some(self.graph.audience_grant().clone()),
            child: writes.child,
            proposal: writes.proposal,
            rulings: writes.rulings,
            event,
        };
        let mut answers = writes.held;
        if publication.is_some() || (self.always_hold && actor.party().seat().is_some()) {
            // The host must keep the same seat through a fenced input
            // or publication. Open and takeover can already require it.
            let seat = WorkRegisterHostAnswer::Seat {
                key: actor
                    .owner_key()
                    .ok_or(WorkRegisterRefusal::AuthorityNotLive)?
                    .clone(),
                seat: actor
                    .party()
                    .seat()
                    .ok_or(WorkRegisterRefusal::AuthorityNotLive)?,
            };
            if !answers.contains(&seat) {
                answers.push(seat);
            }
        }
        let hold = if answers.is_empty() && !self.always_hold {
            None
        } else {
            let Some(host) = &self.host else {
                return Err(WorkRegisterRefusal::AuthorityNotLive.into());
            };
            Some(Arc::new(HeldAnswers {
                facts: Arc::clone(host),
                answers,
                publication,
            }))
        };
        let outcome = self
            .store
            .commit_step_held(
                commit,
                hold.as_ref()
                    .map(|answers| Arc::clone(answers) as Arc<dyn WorkRegisterCommitHold>),
            )
            .await
            .map_err(|error| match error {
                // A step can discover an affected item through a responsibility,
                // proposal or ruling. Its id is not part of the caller's input.
                WorkGraphError::NotFound { .. } => {
                    WorkRegisterError::from(WorkRegisterRefusal::ResponsibilityNotFound)
                }
                other => WorkRegisterError::from(other),
            })?;
        match outcome {
            WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::Committed) => {
                Ok(WorkRegisterOutcome::Committed { receipt })
            }
            WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::KeyRecorded(recorded)) => {
                self.replay_in_seat(recorded, &digest).await
            }
            WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::VersionMoved(stored)) => {
                match (expected_version, stored) {
                    (Some(expected), Some(stored)) => {
                        // The store judged the version inside the hold. That
                        // succession is evidence only for its exact predecessor
                        // and only if this register has not taken it already.
                        let held_successor = step == crate::WorkRegisterStep::TakeOver
                            && hold.iter().flat_map(|held| &held.answers).any(|answer| matches!(answer,
                                WorkRegisterHostAnswer::Succession { work, earlier, later, generation }
                                    if work == &stored.work && earlier == &stored.responsible
                                        && later == actor.party() && !taken_on(&stored, later, *generation)
                            ));
                        if stored.role_of(actor.party()).is_none() && !held_successor {
                            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
                        }
                        Err(WorkRegisterRefusal::StaleRegisterVersion {
                            expected,
                            current: stored.version,
                        }
                        .into())
                    }
                    _ => Err(register_lifecycle::fault(
                        "the register store answered a version for a responsibility the step did not expect",
                    )),
                }
            }
            WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::WorkTaken(_)) => {
                Err(WorkRegisterRefusal::ResponsibilityExists.into())
            }
            // The item was held when the service looked and is not at the
            // commit: the answer the lifecycle gives a party that does not
            // hold the work.
            WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::WorkNotHeld(_)) => {
                Err(WorkRegisterRefusal::WorkNotHeld.into())
            }
            WorkRegisterHeldStepOutcome::NotCurrent => {
                Err(WorkRegisterRefusal::AuthorityNotLive.into())
            }
            WorkRegisterHeldStepOutcome::CouldNotHold => {
                Err(WorkRegisterRefusal::AuthorityNotKnown.into())
            }
        }
    }

    /// The party `designation` names, as far as it is pinned before the
    /// host is asked: an owner that is no mob member is the party it
    /// names; a mob member waits for the host's seat; the other side of
    /// an exchange is no party of the register, which the machine says.
    fn designated(designation: &WorkOrderDesignation) -> Result<Designated, WorkRegisterError> {
        let kind = register_lifecycle::kind_of_designation(designation);
        let party = match (kind, designation) {
            (PartyKind::Principal, WorkOrderDesignation::Local { key }) => {
                Some(WorkOrderParty::local(key.clone())?)
            }
            _ => None,
        };
        Ok(Designated {
            kind,
            seat: SeatFact::NotAsked,
            party,
            held: None,
        })
    }

    /// The host's answer about the seat of the member `designation`
    /// names, asked where the machine asked for it and once.
    async fn ask_seat(
        &self,
        designation: &WorkOrderDesignation,
        designated: &mut Designated,
    ) -> Result<(), WorkRegisterError> {
        let (Some(host), WorkOrderDesignation::Local { key }, SeatFact::NotAsked) =
            (&self.host, designation, designated.seat)
        else {
            return Err(register_lifecycle::fault(
                "the responsibility lifecycle asked for a seat that no host answers, of no member, or twice",
            ));
        };
        match host.member_seat(key).await {
            WorkRegisterSeatAnswer::Seated(seat) => {
                designated.seat = SeatFact::Seated;
                designated.party = Some(WorkOrderParty::mob_member(key.clone(), seat)?);
                designated.held = Some(WorkRegisterHostAnswer::Seat {
                    key: key.clone(),
                    seat,
                });
            }
            WorkRegisterSeatAnswer::NotSeated => designated.seat = SeatFact::NotSeated,
            WorkRegisterSeatAnswer::NotKnown => designated.seat = SeatFact::NotKnown,
        }
        Ok(())
    }

    async fn open(
        &self,
        actor: &WorkActor,
        work: WorkItemId,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        let holds_work = match actor.owner_key() {
            Some(key) => self.holds(key, &work).await?,
            None => false,
        };
        let stands = self.by_work_as_given(&work).await?;
        let state = register_lifecycle::standing_state_of(stands.as_ref())?;
        let actor_kind = register_lifecycle::kind_of_party(actor.party());
        // The opener's own seat as the host seats it now: asked where the
        // machine asks, held across the commit where it is the seat the
        // actor is bound in.
        let mut own_seat = StandingFact::NotAsked;
        let mut held = None;
        for _ in 0..STAGES {
            match register_lifecycle::apply_responsibility(
                &state,
                ResponsibilityInput::Open {
                    bound: true,
                    actor_kind,
                    host_answers_installed: self.host.is_some(),
                    standing: own_seat,
                    holds_work,
                },
            )? {
                ResponsibilityAnswer::Facts(ResponsibilityFacts::ActorSeat) => {
                    let (Some(host), Some(key), Some(bound_in), StandingFact::NotAsked) = (
                        &self.host,
                        actor.owner_key(),
                        actor.party().seat(),
                        own_seat,
                    ) else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle asked for the seat of an actor that has none, of no host, or twice",
                        ));
                    };
                    match host.member_seat(key).await {
                        WorkRegisterSeatAnswer::Seated(seat) if seat == bound_in => {
                            own_seat = StandingFact::Current;
                            held = Some(WorkRegisterHostAnswer::Seat {
                                key: key.clone(),
                                seat,
                            });
                        }
                        WorkRegisterSeatAnswer::Seated(_) | WorkRegisterSeatAnswer::NotSeated => {
                            own_seat = StandingFact::NotCurrent;
                        }
                        WorkRegisterSeatAnswer::NotKnown => own_seat = StandingFact::NotKnown,
                    }
                }
                ResponsibilityAnswer::Moved {
                    version,
                    carries: Carried::Nothing,
                } => {
                    // The machine admitted the open on the opener holding
                    // the work when the service looked; the commit reads
                    // the item again, inside its own write boundary.
                    let held_work = actor
                        .owner_key()
                        .map(|key| WorkRegisterHeldWork::new(work.clone(), key.clone()));
                    let mut writes = Writes::of(
                        WorkResponsibility {
                            id: WorkResponsibilityId::generated(),
                            realm_id,
                            namespace,
                            version,
                            work,
                            state: WorkResponsibilityState::Held,
                            responsible: actor.party().clone(),
                            predecessors: Vec::new(),
                            parent: None,
                            delegated_by: None,
                            participants: Vec::new(),
                            decider: None,
                            created_at: now,
                            updated_at: now,
                        },
                        None,
                    );
                    writes.held.extend(held);
                    writes.held_work.extend(held_work);
                    return Ok(writes);
                }
                other => {
                    return Err(register_lifecycle::responsibility_stop(
                        other, 0, 0, "an open",
                    ));
                }
            }
        }
        Err(register_lifecycle::fault(
            "the responsibility lifecycle kept asking for facts at an open",
        ))
    }

    async fn delegate(
        &self,
        actor: &WorkActor,
        id: &WorkResponsibilityId,
        expected_version: u64,
        child_work: WorkItemId,
        to: &WorkOrderDesignation,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        let stored = self.taken_part_in(id, actor).await?;
        let relation = register_lifecycle::holder_relation_of(stored.as_ref(), Some(actor.party()));
        let state = register_lifecycle::standing_state_of(stored.as_ref())?;
        let current = stored.as_ref().map_or(0, |stored| stored.version);
        let is_child = match &stored {
            Some(parent) if relation == HolderRelation::Responsible => self
                .graph
                .item_edges(&realm_id, &namespace, &parent.work)
                .await?
                .iter()
                .any(|edge| {
                    edge.kind == WorkEdgeKind::Parent
                        && edge.from_id == child_work
                        && edge.to_id == parent.work
                }),
            _ => false,
        };
        // Whether the child's own record can be created is that record's
        // answer: the version it would be created at, or none. Only the
        // responsible party delegates, so only for it is the record that
        // stands for the child work read: anybody else is answered about
        // the responsibility it named, and reads no other.
        let child_stands = if relation == HolderRelation::Responsible {
            // The caller names the child. No responsibility or holder
            // answer about it is made from the unfiltered register.
            self.graph
                .get(
                    Some(realm_id.clone()),
                    Some(namespace.clone()),
                    child_work.clone(),
                )
                .await?;
            self.by_work_as_given(&child_work).await?
        } else {
            None
        };
        let child_version = match register_lifecycle::apply_responsibility(
            &register_lifecycle::standing_state_of(child_stands.as_ref())?,
            ResponsibilityInput::OpenDelegated,
        )? {
            ResponsibilityAnswer::Moved {
                version,
                carries: Carried::Nothing,
            } => Some(version),
            ResponsibilityAnswer::Refused(_) => None,
            other => {
                return Err(register_lifecycle::responsibility_stop(
                    other,
                    expected_version,
                    current,
                    "a delegated child",
                ));
            }
        };
        let mut designated = Self::designated(to)?;
        for _ in 0..STAGES {
            let delegate_holds = match designated
                .party
                .as_ref()
                .and_then(WorkOrderParty::owner_key)
            {
                Some(key) if relation == HolderRelation::Responsible => {
                    self.holds(key, &child_work).await?
                }
                _ => false,
            };
            match register_lifecycle::apply_responsibility(
                &state,
                ResponsibilityInput::Delegate {
                    actor: relation,
                    expected_version,
                    is_child,
                    party_kind: designated.kind,
                    host_answers_installed: self.host.is_some(),
                    seat: designated.seat,
                    delegate_holds,
                    child_free: child_version.is_some(),
                },
            )? {
                ResponsibilityAnswer::Facts(ResponsibilityFacts::PartySeat) => {
                    self.ask_seat(to, &mut designated).await?;
                }
                ResponsibilityAnswer::Moved {
                    version,
                    carries: Carried::DelegatedChild,
                } => {
                    let (Some(mut parent), Some(party), Some(child_version)) =
                        (stored, designated.party, child_version)
                    else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle admitted a delegation with no parent, party or child",
                        ));
                    };
                    parent.version = version;
                    parent.updated_at = now;
                    let child = WorkResponsibility {
                        id: WorkResponsibilityId::generated(),
                        realm_id,
                        namespace,
                        version: child_version,
                        work: child_work,
                        state: WorkResponsibilityState::Held,
                        responsible: party,
                        predecessors: Vec::new(),
                        parent: Some(parent.id.clone()),
                        delegated_by: Some(actor.record()),
                        participants: Vec::new(),
                        decider: None,
                        created_at: now,
                        updated_at: now,
                    };
                    let mut writes = Writes::of(parent, Some(expected_version));
                    // The delegate held the child work when the service
                    // looked; the commit reads the item again.
                    writes.held_work.extend(
                        child
                            .responsible
                            .owner_key()
                            .map(|key| WorkRegisterHeldWork::new(child.work.clone(), key.clone())),
                    );
                    writes.child = Some(child);
                    writes.held.extend(designated.held);
                    return Ok(writes);
                }
                other => {
                    return Err(register_lifecycle::responsibility_stop(
                        other,
                        expected_version,
                        current,
                        "a delegation",
                    ));
                }
            }
        }
        Err(register_lifecycle::fault(
            "the responsibility lifecycle kept asking for facts at a delegation",
        ))
    }

    async fn name(
        &self,
        actor: &WorkActor,
        id: &WorkResponsibilityId,
        expected_version: u64,
        participant: &WorkOrderDesignation,
        role: WorkParticipantRole,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        let stored = self.taken_part_in(id, actor).await?;
        let relation = register_lifecycle::holder_relation_of(stored.as_ref(), Some(actor.party()));
        let state = register_lifecycle::standing_state_of(stored.as_ref())?;
        let current = stored.as_ref().map_or(0, |stored| stored.version);
        let mut designated = Self::designated(participant)?;
        for _ in 0..STAGES {
            let already_named = match (&stored, &designated.party) {
                (Some(stored), Some(party)) => stored
                    .participants
                    .iter()
                    .any(|named| named.role == role && &named.party == party),
                _ => false,
            };
            match register_lifecycle::apply_responsibility(
                &state,
                ResponsibilityInput::Name {
                    actor: relation,
                    expected_version,
                    party_kind: designated.kind,
                    host_answers_installed: self.host.is_some(),
                    seat: designated.seat,
                    already_named,
                },
            )? {
                ResponsibilityAnswer::Facts(ResponsibilityFacts::PartySeat) => {
                    self.ask_seat(participant, &mut designated).await?;
                }
                ResponsibilityAnswer::Moved {
                    version,
                    carries: Carried::Participant,
                } => {
                    let (Some(mut responsibility), Some(party)) = (stored, designated.party) else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle named a participant with no responsibility or party",
                        ));
                    };
                    responsibility.version = version;
                    responsibility.updated_at = now;
                    responsibility.participants.push(WorkParticipant {
                        party,
                        role,
                        named_by: actor.record(),
                        at: now,
                    });
                    let mut writes = Writes::of(responsibility, Some(expected_version));
                    writes.held.extend(designated.held);
                    return Ok(writes);
                }
                other => {
                    return Err(register_lifecycle::responsibility_stop(
                        other,
                        expected_version,
                        current,
                        "the naming of a participant",
                    ));
                }
            }
        }
        Err(register_lifecycle::fault(
            "the responsibility lifecycle kept asking for facts at the naming of a participant",
        ))
    }

    async fn bind_decider(
        &self,
        actor: &WorkActor,
        id: &WorkResponsibilityId,
        expected_version: u64,
        decider: &WorkOrderDesignation,
        scope: WorkDecisionScope,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        let stored = self.taken_part_in(id, actor).await?;
        let relation = register_lifecycle::holder_relation_of(stored.as_ref(), Some(actor.party()));
        let state = register_lifecycle::standing_state_of(stored.as_ref())?;
        let current = stored.as_ref().map_or(0, |stored| stored.version);
        let mut designated = Self::designated(decider)?;
        // The host's answer about the party's grant: asked where the
        // machine asks, after the party is pinned.
        let mut grant_fact = BindingGrant::NotAsked;
        let mut grant = None;
        for _ in 0..STAGES {
            match register_lifecycle::apply_responsibility(
                &state,
                ResponsibilityInput::BindDecider {
                    actor: relation,
                    expected_version,
                    party_kind: designated.kind,
                    host_answers_installed: self.host.is_some(),
                    seat: designated.seat,
                    grant: grant_fact,
                },
            )? {
                ResponsibilityAnswer::Facts(ResponsibilityFacts::PartySeat) => {
                    self.ask_seat(decider, &mut designated).await?;
                }
                ResponsibilityAnswer::Facts(ResponsibilityFacts::DecisionGrant) => {
                    let (Some(host), Some(responsibility), Some(party), BindingGrant::NotAsked) =
                        (&self.host, &stored, &designated.party, grant_fact)
                    else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle asked for a grant with no host, responsibility or party, or twice",
                        ));
                    };
                    match host
                        .decision_grant(party, &responsibility.work, &scope)
                        .await
                    {
                        WorkDecisionGrantAnswer::Granted(granted)
                            if !granted.authorizes_party_at(party, now) =>
                        {
                            grant_fact = BindingGrant::NotGranted;
                        }
                        WorkDecisionGrantAnswer::Granted(granted) => {
                            grant_fact = BindingGrant::Granted;
                            grant = Some(granted);
                        }
                        WorkDecisionGrantAnswer::NotGranted => {
                            grant_fact = BindingGrant::NotGranted;
                        }
                        WorkDecisionGrantAnswer::NotKnown => grant_fact = BindingGrant::NotKnown,
                    }
                }
                ResponsibilityAnswer::Moved {
                    version,
                    carries: Carried::Decider,
                } => {
                    let (Some(mut responsibility), Some(party), Some(grant)) =
                        (stored, designated.party, grant)
                    else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle recorded a decider with no responsibility, party or grant",
                        ));
                    };
                    let mut held: Vec<WorkRegisterHostAnswer> =
                        designated.held.into_iter().collect();
                    held.push(WorkRegisterHostAnswer::Grant {
                        party: party.clone(),
                        work: responsibility.work.clone(),
                        scope: scope.clone(),
                        grant: grant.clone(),
                    });
                    responsibility.version = version;
                    responsibility.updated_at = now;
                    responsibility.decider = Some(WorkDeciderBinding {
                        party,
                        scope,
                        grant,
                        bound_by: actor.record(),
                        at: now,
                    });
                    let mut writes = Writes::of(responsibility, Some(expected_version));
                    writes.held = held;
                    return Ok(writes);
                }
                other => {
                    return Err(register_lifecycle::responsibility_stop(
                        other,
                        expected_version,
                        current,
                        "the binding of a decider",
                    ));
                }
            }
        }
        Err(register_lifecycle::fault(
            "the responsibility lifecycle kept asking for facts at the binding of a decider",
        ))
    }

    /// The responsibility as `actor` takes part in it: none for a party
    /// that takes no part. The records an input names are looked up under
    /// it, so a caller with no part causes no read of a proposal or a
    /// ruling: what it names is none to it, as the responsibility is.
    fn as_party<'a>(
        stored: Option<&'a WorkResponsibility>,
        actor: &WorkActor,
    ) -> Option<&'a WorkResponsibility> {
        stored.filter(|responsibility| responsibility.role_of(actor.party()).is_some())
    }

    /// The stored responsibility `id` where `actor` takes part in it, and
    /// none otherwise: the owned form of [`Self::as_party`], for an input
    /// on the responsibility itself. A caller with no part is given
    /// nothing of the record, so its machine state is not rebuilt for it:
    /// the input is decided as if there were none, and a record that is no
    /// state of the lifecycle is a fault only to a party that takes part.
    async fn taken_part_in(
        &self,
        id: &WorkResponsibilityId,
        actor: &WorkActor,
    ) -> Result<Option<WorkResponsibility>, WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        let row = self
            .store
            .responsibility(&realm_id, &namespace, id)
            .await?
            .filter(|r| r.role_of(actor.party()).is_some());
        Ok(self
            .as_given(row)
            .await?
            .filter(|r| r.role_of(actor.party()).is_some()))
    }

    /// The stored proposal `id` with the ruling on it, where it is a
    /// proposal of `responsibility` (the one the caller takes part in:
    /// [`Self::as_party`]). A proposal of another responsibility is none
    /// here.
    async fn stored_proposal(
        &self,
        responsibility: Option<&WorkResponsibility>,
        id: &WorkProposalId,
    ) -> Result<Option<(WorkProposal, Option<WorkRuling>)>, WorkRegisterError> {
        let Some(responsibility) = responsibility else {
            return Ok(None);
        };
        let (realm_id, namespace) = self.scope()?;
        let Some(proposal) = self
            .store
            .proposal(&realm_id, &namespace, id)
            .await?
            .filter(|proposal| proposal.responsibility == responsibility.id)
        else {
            return Ok(None);
        };
        if !self.given_affected_work(&proposal.affects).await? {
            return Ok(None);
        }
        let ruling = match &proposal.ruling {
            Some(ruling) => self.store.ruling(&realm_id, &namespace, ruling).await?,
            None => None,
        };
        if let Some(record) = &ruling
            && !self.given_affected_work(&record.affects).await?
        {
            return Ok(None);
        }
        Ok(Some((proposal, ruling)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn propose(
        &self,
        actor: &WorkActor,
        id: &WorkResponsibilityId,
        expected_version: u64,
        scope: WorkDecisionScope,
        affects: Vec<WorkItemId>,
        question: String,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        let stored = self.taken_part_in(id, actor).await?;
        let relation = register_lifecycle::relation_of(stored.as_ref(), Some(actor.party()));
        let current = stored.as_ref().map_or(0, |stored| stored.version);
        let (affects, affects_under) = match &stored {
            Some(responsibility) => {
                let affects = if affects.is_empty() {
                    vec![responsibility.work.clone()]
                } else {
                    affects
                };
                // Visibility and delegation answer different questions. Do
                // not prune the delegation tree at an unreadable ancestor.
                if !self.given_affected_work(&affects).await? {
                    return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
                }
                let under = self.work_under(responsibility).await?;
                let all_under = affects.iter().all(|work| under.contains(work));
                (affects, all_under)
            }
            None => (affects, false),
        };
        match register_lifecycle::apply(
            &register_lifecycle::absent(),
            RulingInput::Propose {
                actor: relation,
                expected_version,
                responsibility_version: current,
                affects_under,
            },
        )? {
            RulingAnswer::Moved {
                to: RulingPhase::Proposed,
                replaced: false,
            } => {}
            RulingAnswer::Refused(refused) => {
                return Err(register_lifecycle::refusal(refused, expected_version, current).into());
            }
            other => return Err(register_lifecycle::unexpected(other, "a proposal")),
        }
        let (Some(mut responsibility), Some(role)) =
            (stored, register_lifecycle::role_of(relation))
        else {
            return Err(register_lifecycle::fault(
                "the ruling lifecycle admitted a proposal of no party on no responsibility",
            ));
        };
        responsibility.version = register_lifecycle::version_after_proposal_step(&responsibility)?;
        responsibility.updated_at = now;
        let proposal = WorkProposal {
            id: WorkProposalId::generated(),
            responsibility: responsibility.id.clone(),
            proposer: actor.record(),
            proposer_role: role,
            scope,
            affects,
            question,
            state: WorkProposalState::Open,
            answers: Vec::new(),
            ruling: None,
            created_at: now,
        };
        let mut writes = Writes::of(responsibility, Some(expected_version));
        writes.proposal_id = Some(proposal.id.clone());
        writes.proposal = Some(proposal);
        Ok(writes)
    }

    async fn answer(
        &self,
        actor: &WorkActor,
        id: &WorkResponsibilityId,
        expected_version: u64,
        proposal: &WorkProposalId,
        answer: Answered,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        let stored = self.taken_part_in(id, actor).await?;
        let relation = register_lifecycle::relation_of(stored.as_ref(), Some(actor.party()));
        let current = stored.as_ref().map_or(0, |stored| stored.version);
        let record = self
            .stored_proposal(Self::as_party(stored.as_ref(), actor), proposal)
            .await?;
        let state = match &record {
            Some((proposal, ruling)) => register_lifecycle::state_of(proposal, ruling.as_ref())?,
            None => register_lifecycle::absent(),
        };
        match register_lifecycle::apply(
            &state,
            RulingInput::Answer {
                actor: relation,
                expected_version,
                responsibility_version: current,
            },
        )? {
            RulingAnswer::Answered => {}
            RulingAnswer::Refused(refused) => {
                return Err(register_lifecycle::refusal(refused, expected_version, current).into());
            }
            other => return Err(register_lifecycle::unexpected(other, "an answer")),
        }
        let (Some(mut responsibility), Some(role), Some((mut proposal, _))) =
            (stored, register_lifecycle::role_of(relation), record)
        else {
            return Err(register_lifecycle::fault(
                "the ruling lifecycle recorded an answer of no party or to no proposal",
            ));
        };
        // The caller interprets the proposal. Only check that the quotation
        // is verbatim, after the ordinary participation and version checks.
        if let Some(reading) = &answer.interpretation
            && !proposal.question.contains(&reading.quote)
        {
            return Err(crate::WorkGraphError::InvalidInput(
                "interpretation.quote must be an exact passage from the proposal".into(),
            )
            .into());
        }
        proposal.answers.push(WorkProposalAnswer {
            by: actor.record(),
            role,
            text: answer.text,
            interpretation: answer.interpretation,
            at: now,
        });
        responsibility.version = register_lifecycle::version_after_proposal_step(&responsibility)?;
        responsibility.updated_at = now;
        let mut writes = Writes::of(responsibility, Some(expected_version));
        writes.proposal_id = Some(proposal.id.clone());
        writes.proposal = Some(proposal);
        Ok(writes)
    }

    /// Resolve only a local, visible ruling, under the caller's own
    /// responsibility. Its original proposal must agree with the record.
    async fn stored_ruling(
        &self,
        responsibility: Option<&WorkResponsibility>,
        id: &WorkRulingId,
    ) -> Result<(register_lifecycle::RulingMachineState, Option<WorkRuling>), WorkRegisterError>
    {
        let (realm_id, namespace) = self.scope()?;
        let ruling = match responsibility {
            Some(responsibility) => self
                .store
                .rulings_of(&realm_id, &namespace, &responsibility.id)
                .await?
                .into_iter()
                .find(|ruling| &ruling.id == id && ruling.responsibility == responsibility.id),
            None => None,
        };
        let ruling = match ruling {
            Some(ruling) if self.given_affected_work(&ruling.affects).await? => Some(ruling),
            _ => None,
        };
        let state = match &ruling {
            Some(ruling) => {
                let its_proposal = self
                    .store
                    .proposal(&realm_id, &namespace, &ruling.proposal)
                    .await?
                    .ok_or_else(|| {
                        register_lifecycle::fault(format!(
                            "the stored ruling {} has no proposal",
                            ruling.id
                        ))
                    })?;
                register_lifecycle::state_of(&its_proposal, Some(ruling))?
            }
            None => register_lifecycle::absent(),
        };
        Ok((state, ruling))
    }

    #[allow(clippy::too_many_arguments)]
    async fn withdraw(
        &self,
        actor: &WorkActor,
        id: &WorkResponsibilityId,
        expected_version: u64,
        ruling_id: &WorkRulingId,
        action: Withdrawal,
        detail: String,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        self.bound_seat_stands().await?;
        let stored = self.taken_part_in(id, actor).await?;
        let current = stored.as_ref().map_or(0, |stored| stored.version);
        let (state, ruling) = self.stored_ruling(stored.as_ref(), ruling_id).await?;
        let decider = actor.record();
        let facts = |grant| RulingInput::Withdraw {
            actor: register_lifecycle::ruling_relation_of(stored.as_ref(), Some(actor.party())),
            expected_version,
            responsibility_version: current,
            original_decider: ruling.as_ref().is_some_and(|r| r.decider == decider),
            scope_within_binding: stored
                .as_ref()
                .and_then(|r| r.decider.as_ref())
                .zip(ruling.as_ref())
                .is_some_and(|(binding, r)| binding.scope.covers(&r.scope)),
            action,
            spendable: ruling.as_ref().is_some_and(|r| r.can_spend_at(now)),
            grant,
        };
        let mut answer = register_lifecycle::apply(&state, facts(GrantAnswer::NotAsked))?;
        let mut held_grant = None;
        if answer == RulingAnswer::Facts(FactsNeeded::DecisionGrant) {
            let (Some(responsibility), Some(ruling)) = (&stored, &ruling) else {
                return Err(register_lifecycle::fault(
                    "grant requested for an absent ruling",
                ));
            };
            let host_answer = match &self.host {
                Some(host) => {
                    host.decision_grant(actor.party(), &responsibility.work, &ruling.scope)
                        .await
                }
                None => WorkDecisionGrantAnswer::NotGranted,
            };
            let grant = match host_answer {
                WorkDecisionGrantAnswer::Granted(grant)
                    if grant.authorizes_decider_at(&decider, now)
                        && grant.covers_prior(&decider, ruling) =>
                {
                    held_grant = Some(grant);
                    GrantAnswer::Granted
                }
                WorkDecisionGrantAnswer::NotKnown => GrantAnswer::NotKnown,
                _ => GrantAnswer::NotGranted,
            };
            answer = register_lifecycle::apply(&state, facts(grant))?;
        }
        let to = match answer {
            RulingAnswer::Moved {
                to,
                replaced: false,
            } => to,
            RulingAnswer::Refused(refused) => {
                return Err(register_lifecycle::refusal(refused, expected_version, current).into());
            }
            other => return Err(register_lifecycle::unexpected(other, "a withdrawal")),
        };
        let (Some(mut responsibility), Some(mut ruling), Some(grant)) =
            (stored, ruling, held_grant)
        else {
            return Err(register_lifecycle::fault(
                "withdrawal admitted without the ruling or grant",
            ));
        };
        let version = register_lifecycle::version_after_proposal_step(&responsibility)?;
        responsibility.version = version;
        responsibility.updated_at = now;
        let held = WorkRegisterHostAnswer::Grant {
            party: actor.party().clone(),
            work: responsibility.work.clone(),
            scope: ruling.scope.clone(),
            grant: grant.clone(),
        };
        match (action, to) {
            (Withdrawal::Revoke, RulingPhase::Revoked)
            | (Withdrawal::Delete, RulingPhase::Deleted) => {
                let record = WorkRulingRevocation {
                    actor: decider,
                    grant,
                    at: now,
                    responsibility_version: version,
                    reason: detail,
                };
                if to == RulingPhase::Deleted {
                    ruling.state = WorkRulingState::Deleted;
                    ruling.deletion = Some(record);
                } else {
                    ruling.state = WorkRulingState::Revoked;
                    ruling.revocation = Some(record);
                }
            }
            (Withdrawal::Spend, RulingPhase::Spent) => {
                ruling.state = WorkRulingState::Spent;
                ruling.spend = Some(WorkRulingSpend {
                    actor: decider,
                    grant,
                    at: now,
                    responsibility_version: version,
                    action_id: detail,
                });
            }
            _ => return Err(register_lifecycle::unexpected(answer, "a withdrawal")),
        }
        let mut writes = Writes::of(responsibility, Some(expected_version));
        writes.proposal_id = Some(ruling.proposal.clone());
        writes.ruling_id = Some(ruling.id.clone());
        if let (Some(key), Some(seat)) = (actor.owner_key(), actor.party().seat()) {
            writes.held.push(WorkRegisterHostAnswer::Seat {
                key: key.clone(),
                seat,
            });
        }
        writes.held.push(held);
        writes.rulings.push(ruling);
        Ok(writes)
    }

    /// What a ruling names as the one it replaces, as that ruling's own
    /// record answers the replacement: the fact, the ruling where it is
    /// operative on `responsibility`, and whether `proposal` covers its
    /// scope and affected work. `responsibility` is the one the caller
    /// takes part in ([`Self::as_party`]): for a caller with no part the
    /// named ruling is not read, and is none.
    ///
    /// The named ruling is looked up among the rulings of `responsibility`
    /// and nowhere else. A ruling of another responsibility is no record
    /// here: neither it nor its proposal is read, so a fault of a record
    /// the input was not made on is never this input's answer.
    async fn replaced_by(
        &self,
        earlier: Option<&WorkRulingId>,
        responsibility: Option<&WorkResponsibility>,
        proposal: Option<&WorkProposal>,
    ) -> Result<(Replaced, Option<WorkRuling>, bool), WorkRegisterError> {
        let Some(earlier) = earlier else {
            return Ok((Replaced::Nothing, None, false));
        };
        let (state, ruling) = self.stored_ruling(responsibility, earlier).await?;
        // True for every ruling found: it was looked up under this
        // responsibility. The fact is stated all the same, so the machine's
        // answer does not rest on how the record was looked up.
        let of_this_responsibility = match (&ruling, responsibility) {
            (Some(ruling), Some(responsibility)) => ruling.responsibility == responsibility.id,
            _ => false,
        };
        match register_lifecycle::apply(
            &state,
            RulingInput::Supersede {
                of_this_responsibility,
            },
        )? {
            RulingAnswer::Moved {
                to: RulingPhase::Superseded,
                replaced: false,
            } => {
                // A replacement decides at least what the replaced ruling
                // decided: every topic of its scope and every piece of
                // work it affects.
                let covers = match (proposal, &ruling) {
                    (Some(proposal), Some(ruling)) => {
                        proposal.scope.covers(&ruling.scope)
                            && ruling
                                .affects
                                .iter()
                                .all(|work| proposal.affects.contains(work))
                    }
                    _ => false,
                };
                Ok((Replaced::Operative, ruling, covers))
            }
            RulingAnswer::Refused(_) => Ok((Replaced::NotOperative, None, false)),
            other => Err(register_lifecycle::unexpected(other, "a replaced ruling")),
        }
    }

    async fn rule(
        &self,
        actor: &WorkActor,
        id: &WorkResponsibilityId,
        expected_version: u64,
        proposal: &WorkProposalId,
        ruled: Ruled,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        let stored = self.taken_part_in(id, actor).await?;
        let relation = register_lifecycle::ruling_relation_of(stored.as_ref(), Some(actor.party()));
        let current = stored.as_ref().map_or(0, |stored| stored.version);
        let taken_part_in = Self::as_party(stored.as_ref(), actor);
        let record = self.stored_proposal(taken_part_in, proposal).await?;
        let state = match &record {
            Some((proposal, ruling)) => register_lifecycle::state_of(proposal, ruling.as_ref())?,
            None => register_lifecycle::absent(),
        };
        let asked = record.as_ref().map(|(proposal, _)| proposal);
        // The comparisons of typed values the machine decides on.
        let scope_within_binding = match (
            stored.as_ref().and_then(|stored| stored.decider.as_ref()),
            asked,
        ) {
            (Some(binding), Some(proposal)) => binding.scope.covers(&proposal.scope),
            _ => false,
        };
        let exceptions_within = asked.is_some_and(|proposal| {
            ruled
                .exceptions
                .iter()
                .filter_map(|exception| exception.work.as_ref())
                .all(|work| proposal.affects.contains(work))
        });
        let (replaces, replaced, replacement_covers) = self
            .replaced_by(ruled.supersedes.as_ref(), taken_part_in, asked)
            .await?;
        let facts = |grant: GrantAnswer| RulingInput::Rule {
            actor: relation,
            expected_version,
            responsibility_version: current,
            scope_within_binding,
            exceptions_within,
            replaces,
            replacement_covers,
            host_answers_installed: self.host.is_some(),
            grant,
        };
        // The host last, and only where the machine asks for it: the
        // grant the ruling rests on is the one the host answers now, and
        // the commit runs only while it still does.
        let mut answer = register_lifecycle::apply(&state, facts(GrantAnswer::NotAsked))?;
        let mut grant = None;
        if answer == RulingAnswer::Facts(FactsNeeded::DecisionGrant) {
            let (Some(host), Some(responsibility), Some(proposal)) = (&self.host, &stored, asked)
            else {
                return Err(register_lifecycle::fault(
                    "the ruling lifecycle asked for a grant with no host, responsibility or proposal",
                ));
            };
            // A host answer must cover this actor and the entire subject
            // being replaced. An unqualified grant cannot shed prior terms.
            let host_answer = match host
                .decision_grant(actor.party(), &responsibility.work, &proposal.scope)
                .await
            {
                WorkDecisionGrantAnswer::Granted(grant)
                    if !grant.authorizes_decider_at(&actor.record(), now)
                        || replaced
                            .as_ref()
                            .is_some_and(|old| !grant.covers_prior(&actor.record(), old)) =>
                {
                    WorkDecisionGrantAnswer::NotGranted
                }
                answer => answer,
            };
            answer = register_lifecycle::apply(
                &state,
                facts(register_lifecycle::grant_fact(&host_answer)),
            )?;
            if let WorkDecisionGrantAnswer::Granted(granted) = host_answer {
                grant = Some(granted);
            }
        }
        let replaced_another = match answer {
            RulingAnswer::Moved {
                to: RulingPhase::Ruled,
                replaced,
            } => replaced,
            RulingAnswer::Refused(refused) => {
                return Err(register_lifecycle::refusal(refused, expected_version, current).into());
            }
            other => return Err(register_lifecycle::unexpected(other, "a ruling")),
        };
        let (Some(mut responsibility), Some((mut proposal, _)), Some(grant)) =
            (stored, record, grant)
        else {
            return Err(register_lifecycle::fault(
                "the ruling lifecycle admitted a ruling with no responsibility, proposal or grant",
            ));
        };
        if replaced_another != replaced.is_some() {
            return Err(register_lifecycle::fault(
                "the ruling lifecycle and the register service disagree on what the ruling replaces",
            ));
        }
        let ruling = WorkRuling {
            id: WorkRulingId::generated(),
            responsibility: responsibility.id.clone(),
            proposal: proposal.id.clone(),
            decider: actor.record(),
            grant: grant.clone(),
            scope: proposal.scope.clone(),
            affects: proposal.affects.clone(),
            verdict: ruled.verdict,
            statement: ruled.statement,
            reason: ruled.reason,
            exceptions: ruled.exceptions,
            supersedes: ruled.supersedes.clone(),
            superseded_by: None,
            state: WorkRulingState::Operative,
            ruled_at: now,
            revocation: None,
            spend: None,
            deletion: None,
        };
        proposal.state = WorkProposalState::Ruled;
        proposal.ruling = Some(ruling.id.clone());
        responsibility.version = register_lifecycle::version_after_proposal_step(&responsibility)?;
        responsibility.updated_at = now;
        let held = vec![WorkRegisterHostAnswer::Grant {
            party: actor.party().clone(),
            work: responsibility.work.clone(),
            scope: proposal.scope.clone(),
            grant,
        }];
        let mut writes = Writes::of(responsibility, Some(expected_version));
        writes.proposal_id = Some(proposal.id.clone());
        writes.ruling_id = Some(ruling.id.clone());
        writes.supersedes = ruled.supersedes;
        writes.proposal = Some(proposal);
        // The replaced ruling's own record moved to superseded (its
        // machine admitted that above): it is written again as it was
        // ruled, with that state and the ruling that replaced it.
        if let Some(mut replaced) = replaced {
            replaced.state = WorkRulingState::Superseded;
            replaced.superseded_by = Some(ruling.id.clone());
            writes.rulings.push(replaced);
        }
        writes.rulings.push(ruling);
        writes.held = held;
        Ok(writes)
    }

    async fn take_over(
        &self,
        actor: &WorkActor,
        work: &WorkItemId,
        expected_version: u64,
        now: DateTime<Utc>,
    ) -> Result<Writes, WorkRegisterError> {
        let stored = self.by_work_as_given(work).await?;
        let state = register_lifecycle::standing_state_of(stored.as_ref())?;
        let relation = register_lifecycle::holder_relation_of(stored.as_ref(), Some(actor.party()));
        let actor_kind = register_lifecycle::kind_of_party(actor.party());
        let current = stored.as_ref().map_or(0, |stored| stored.version);
        // The host's answer about the succession: asked where the machine
        // asks, which is never for a party of another graph, for the
        // responsible party itself or where no responsibility stands.
        let mut succession = SuccessionFact::NotAsked;
        // The host's answer to the use of that succession: asked where
        // the machine asks, which is only once the host answered that the
        // party succeeds and the input names the version that stands.
        let mut succession_use = SuccessionUseFact::NotAsked;
        // The generation of the host's row that answered: the use is
        // asked for it, the commit is held on it, and the tenure the
        // take-over closes records it.
        let mut answered_generation = None;
        // Whether this register's own record holds a take-over made on
        // that generation, from the party that is responsible now. Read
        // only with an answer that carries a generation.
        let mut generation_taken = false;
        for _ in 0..STAGES {
            match register_lifecycle::apply_responsibility(
                &state,
                ResponsibilityInput::TakeOver {
                    actor: relation,
                    actor_kind,
                    expected_version,
                    host_answers_installed: self.host.is_some(),
                    succession,
                    succession_use,
                    generation_taken,
                },
            )? {
                ResponsibilityAnswer::Facts(ResponsibilityFacts::Succession) => {
                    let (Some(host), Some(responsibility), SuccessionFact::NotAsked) =
                        (&self.host, &stored, succession)
                    else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle asked for a succession with no host or responsibility, or twice",
                        ));
                    };
                    succession = match host
                        .succession(work, &responsibility.responsible, actor.party())
                        .await
                    {
                        WorkSuccessionAnswer::Succeeds { generation } => {
                            answered_generation = Some(generation);
                            generation_taken = taken_on(responsibility, actor.party(), generation);
                            SuccessionFact::Succeeds
                        }
                        WorkSuccessionAnswer::Used { generation } => {
                            answered_generation = Some(generation);
                            generation_taken = taken_on(responsibility, actor.party(), generation);
                            SuccessionFact::Used
                        }
                        WorkSuccessionAnswer::DoesNotSucceed => SuccessionFact::DoesNotSucceed,
                        WorkSuccessionAnswer::NotKnown => SuccessionFact::NotKnown,
                    };
                }
                ResponsibilityAnswer::Facts(ResponsibilityFacts::SuccessionUse) => {
                    let (
                        Some(host),
                        Some(responsibility),
                        Some(generation),
                        SuccessionUseFact::NotAsked,
                    ) = (&self.host, &stored, answered_generation, succession_use)
                    else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle asked for the use of a succession with no host, responsibility or answered generation, or twice",
                        ));
                    };
                    // The use is the write of the host's record, and it
                    // comes before the take-over: nothing of this register
                    // is written unless the host answers that it is
                    // written.
                    succession_use = match host
                        .use_succession(
                            work,
                            &responsibility.responsible,
                            actor.party(),
                            generation,
                        )
                        .await
                    {
                        WorkSuccessionUseAnswer::Written => SuccessionUseFact::Written,
                        WorkSuccessionUseAnswer::Refused(_) => SuccessionUseFact::Refused,
                        WorkSuccessionUseAnswer::NotServed => SuccessionUseFact::NotServed,
                        WorkSuccessionUseAnswer::NotKnown => SuccessionUseFact::NotKnown,
                    };
                }
                ResponsibilityAnswer::Moved {
                    version,
                    carries: Carried::TakeOver,
                } => {
                    let Some(mut responsibility) = stored else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle admitted a take-over of no responsibility",
                        ));
                    };
                    let Some(generation) = answered_generation else {
                        return Err(register_lifecycle::fault(
                            "the responsibility lifecycle admitted a take-over on no answer of the host",
                        ));
                    };
                    let earlier = responsibility.responsible.clone();
                    // The tenure the take-over closes records the
                    // generation it was made on: that is what tells a
                    // later take-over on the same used row that this one
                    // was made.
                    responsibility.predecessors.push(WorkResponsibilityTenure {
                        party: earlier.clone(),
                        until: now,
                        succession_generation: Some(generation),
                    });
                    responsibility.responsible = actor.party().clone();
                    responsibility.version = version;
                    responsibility.updated_at = now;
                    let mut writes = Writes::of(responsibility, Some(expected_version));
                    // The commit is held on the later party's seat and on
                    // the host's row of that generation standing as USED.
                    writes.held = vec![WorkRegisterHostAnswer::Succession {
                        work: work.clone(),
                        earlier,
                        later: actor.party().clone(),
                        generation,
                    }];
                    return Ok(writes);
                }
                other => {
                    return Err(register_lifecycle::responsibility_stop(
                        other,
                        expected_version,
                        current,
                        "a take-over",
                    ));
                }
            }
        }
        Err(register_lifecycle::fault(
            "the responsibility lifecycle kept asking for facts at a take-over",
        ))
    }

    /// What the bound actor must name to take over the responsibility
    /// that stands for `work`: its id and its version.
    ///
    /// A member the host seated later on a responsibility was in none of
    /// its inputs, so it has no version to name; it reads it here, on the
    /// host's answer that it succeeds and on nothing else. A party that
    /// takes part reads the same two facts. Everybody else is answered as
    /// if no responsibility stood for the work, and the other side of an
    /// exchange is asked nothing about: it is no party of the register.
    ///
    /// Like every read, it is made for a member in the seat the host seats
    /// it in now: the bound member's seat is judged first, before any
    /// record is read, so a service kept from a seat the member has left
    /// reads neither the id nor the version (`responsibility_not_found`,
    /// as a party with no part), and while the host cannot read its roster
    /// a member is answered `authority_not_known` whatever the work is. A
    /// successful read checks that seat again after the host and store reads.
    ///
    /// A limit: the succession itself is asked of the host only where a
    /// responsibility stands, so while the host can read its roster and
    /// cannot read its record of successions (and for a bound principal,
    /// which has no seat), a caller that takes no part is answered
    /// `authority_not_known` where one stands and
    /// `responsibility_not_found` where none does. For that time the two
    /// answers tell such a caller that a responsibility stands for the
    /// work, and nothing else of it. A take-over has the same limit
    /// (`authority_not_known` against `not_the_successor`).
    pub async fn succession_for_work(
        &self,
        work: &WorkItemId,
    ) -> Result<WorkSuccessionRead, WorkRegisterError> {
        self.bound_seat_stands().await?;
        let actor = self.actor()?;
        let Some(responsibility) = self.by_work_as_given(work).await? else {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        };
        let takes_part = responsibility.role_of(actor.party()).is_some();
        let succeeds = match (&self.host, actor.owner_key()) {
            _ if takes_part => true,
            (Some(host), Some(_)) => {
                match host
                    .succession(work, &responsibility.responsible, actor.party())
                    .await
                {
                    WorkSuccessionAnswer::Succeeds { .. } => true,
                    // A used row whose take-over this register does not
                    // hold: the party completes it, and names the version
                    // it reads here. A used row whose take-over was made
                    // gives nothing.
                    WorkSuccessionAnswer::Used { generation } => {
                        !taken_on(&responsibility, actor.party(), generation)
                    }
                    WorkSuccessionAnswer::DoesNotSucceed => false,
                    WorkSuccessionAnswer::NotKnown => {
                        return Err(WorkRegisterRefusal::AuthorityNotKnown.into());
                    }
                }
            }
            _ => false,
        };
        if !succeeds {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        }
        // The register and the succession can each await a host or store.
        // Neither the id nor the version is for a seat the caller has left.
        self.bound_seat_stands().await?;
        Ok(WorkSuccessionRead {
            responsibility: responsibility.id,
            work: responsibility.work,
            version: responsibility.version,
        })
    }

    /// What the bound actor reads of the responsibility `id`.
    ///
    /// A read is made for the party the actor is bound as, and for a mob
    /// member that is the member in the seat the host seats it in NOW. The
    /// seat is judged at each call, before any record is read, so a service
    /// kept from a seat the member has left reads nothing through any
    /// surface: a member the
    /// host moved or seats nowhere, and a service with no host answers
    /// installed, read `responsibility_not_found`, exactly as a party with
    /// no part; a host that cannot read its roster answers
    /// `authority_not_known`.
    pub async fn readback(
        &self,
        id: &WorkResponsibilityId,
    ) -> Result<WorkRegisterReadback, WorkRegisterError> {
        self.bound_seat_stands().await?;
        let (responsibility, role) = self.load(id).await?;
        self.read(responsibility, role).await
    }

    /// What the bound actor reads of the responsibility that stands for
    /// `work`. The bound member's seat is judged first, as for
    /// [`Self::readback`].
    pub async fn readback_for_work(
        &self,
        work: &WorkItemId,
    ) -> Result<WorkRegisterReadback, WorkRegisterError> {
        self.bound_seat_stands().await?;
        let actor = self.actor()?;
        let Some(responsibility) = self.by_work_as_given(work).await? else {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        };
        let Some(role) = responsibility.role_of(actor.party()) else {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        };
        self.read(responsibility, role).await
    }

    /// Whether the bound actor is still the party it is bound as: for a
    /// mob member, whether the host seats that member NOW in the seat the
    /// actor is bound in. Asked of the host (its own read of its roster)
    /// before any record is read, so the answer says nothing about any
    /// responsibility:
    ///
    /// - the same seat: the actor stands;
    /// - another seat, no seat, or no host answers installed: the actor is
    ///   answered as a party with no part (`responsibility_not_found`), so
    ///   a member that moved cannot be told from one that never took part;
    /// - the host cannot read its roster now: `authority_not_known`, and
    ///   nothing is read.
    ///
    /// A party with no seat (a principal the host bound) is asked nothing.
    async fn bound_seat_stands(&self) -> Result<(), WorkRegisterError> {
        let actor = self.actor()?;
        let (Some(key), Some(bound_in)) = (actor.owner_key(), actor.party().seat()) else {
            return Ok(());
        };
        let Some(host) = &self.host else {
            return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
        };
        match host.member_seat(key).await {
            WorkRegisterSeatAnswer::Seated(seat) if seat == bound_in => Ok(()),
            WorkRegisterSeatAnswer::Seated(_) | WorkRegisterSeatAnswer::NotSeated => {
                Err(WorkRegisterRefusal::ResponsibilityNotFound.into())
            }
            WorkRegisterSeatAnswer::NotKnown => Err(WorkRegisterRefusal::AuthorityNotKnown.into()),
        }
    }

    /// [`Self::readback`] under the name that says what every read does:
    /// it is made only while the bound actor still sits in the seat it is
    /// bound in. The two names are one read; a surface that keeps one
    /// bound service across calls (a server) uses this one to say so.
    pub async fn readback_in_seat(
        &self,
        id: &WorkResponsibilityId,
    ) -> Result<WorkRegisterReadback, WorkRegisterError> {
        self.readback(id).await
    }

    /// [`Self::readback_for_work`] under the name that says what every
    /// read does (see [`Self::readback_in_seat`]).
    pub async fn readback_for_work_in_seat(
        &self,
        work: &WorkItemId,
    ) -> Result<WorkRegisterReadback, WorkRegisterError> {
        self.readback_for_work(work).await
    }

    /// Allow fresh instruction reads through a host-supplied source owner.
    /// No reader is installed by default. This grants no register role or
    /// right to share an instruction.
    #[must_use]
    pub fn with_instruction_reader(mut self, reader: Arc<dyn WorkInstructionReader>) -> Self {
        self.instruction_reader = Some(reader);
        self
    }

    /// Recheck the recorded instruction against the source owner for
    /// this request. Never turn the historical proposal alone into a
    /// citation, even if the decision is still operative.
    pub async fn cite_current_operator_instruction(
        &self,
        slot: &InstructionSlot,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Result<WorkInstructionCitation, WorkInstructionCitationError> {
        self.cite_current_operator_instruction_with_origin(slot, responsibility, proposal)
            .await
            .map(|(citation, _)| citation)
    }

    /// Reopen the committed session and check both the approved citation
    /// and its optional original message under one host guard. The host
    /// must authorize the current reader on every call, including after a
    /// restart. A missing committed original fails the read. Only proposals
    /// admitted without a message can return a citation with no origin.
    pub async fn cite_current_operator_instruction_with_origin(
        &self,
        slot: &InstructionSlot,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Result<
        (WorkInstructionCitation, Option<WorkInstructionOrigin>),
        WorkInstructionCitationError,
    > {
        let source = self
            .open_instruction_source(slot, responsibility, proposal)
            .await?;
        self.cite_operator_instruction_with_origin(source.as_ref(), slot, responsibility, proposal)
            .await
    }

    /// Prepare one [request-only reference](Self::operator_instruction_context)
    /// using the host's [reader](Self::with_instruction_reader). Each call
    /// reopens the source and keeps its guard through validation. The host
    /// selects the exact decision and separately authorizes sharing the
    /// identifiers with the model. Call again for each new turn.
    pub async fn current_operator_instruction_context(
        &self,
        request: &WorkInstructionContextRequest<'_>,
    ) -> Result<TurnRequestContext, WorkInstructionCitationError> {
        let source = self
            .open_instruction_source(request.slot, request.responsibility, request.proposal)
            .await?;
        self.operator_instruction_context(source.as_ref(), request)
            .await
    }

    /// Discover a request-only reference for an action with exactly one
    /// operative ruling. It must be a local, unconditional approval of an
    /// instruction for this work alone. A competing ruling prevents
    /// discovery even if only one proposal matches the instruction.
    ///
    /// The host must authorize sharing the discovered identifiers with the
    /// model for this session and action. The reference grants no permission.
    /// To check a particular ruling, use [Self::current_operator_instruction_context].
    pub async fn current_operator_instruction_context_for_action(
        &self,
        session: &SessionId,
        slot: &InstructionSlot,
        work: &WorkItemId,
        topic: &crate::WorkDecisionTopic,
    ) -> Result<TurnRequestContext, WorkInstructionCitationError> {
        let (citation, _) = self
            .cite_current_operator_instruction_for_action_with_origin(session, slot, work, topic)
            .await?;
        Self::instruction_context(&citation, work, topic)
    }

    /// Find the sole operative approval of an instruction for this action
    /// and verify it for the current host principal in the given session.
    /// A competing ruling, an inherited approval or an exception prevents
    /// discovery. The host authorizes the source on every read.
    ///
    /// As with [Self::cite_current_operator_instruction_with_origin], the
    /// original message is optional only if none was committed. Keep it
    /// with the authorized reader. For the bounded model reference use
    /// [Self::current_operator_instruction_context_for_action] instead.
    /// Neither read grants permission to act.
    pub async fn cite_current_operator_instruction_for_action_with_origin(
        &self,
        session: &SessionId,
        slot: &InstructionSlot,
        work: &WorkItemId,
        topic: &crate::WorkDecisionTopic,
    ) -> Result<
        (WorkInstructionCitation, Option<WorkInstructionOrigin>),
        WorkInstructionCitationError,
    > {
        self.instruction_principal()?;
        // Discover only the IDs needed to ask the host for one source.
        let (responsibility, proposal, ruling) = {
            let read = self.readback_for_work(work).await?;
            let approval = sole_instruction_approval(&read, work, topic)?;
            (
                approval.responsibility.clone(),
                approval.proposal.clone(),
                approval.id.clone(),
            )
        };
        let request = WorkInstructionContextRequest {
            session,
            slot,
            responsibility: &responsibility,
            proposal: &proposal,
            ruling: &ruling,
            work,
            topic,
        };
        let source = self
            .open_instruction_source(slot, &responsibility, &proposal)
            .await?;
        let (citation, origin) = self
            .verify_instruction(
                source.as_ref(),
                slot,
                &responsibility,
                &proposal,
                Some(&request),
            )
            .await?;
        Self::check_instruction_action(&citation, &request)?;
        Ok((citation, origin))
    }

    async fn open_instruction_source(
        &self,
        slot: &InstructionSlot,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Result<Arc<dyn WorkInstructionSource + Send>, WorkInstructionCitationError> {
        let principal = self.instruction_principal()?;
        let (realm, namespace) = self.scope()?;
        let reader = self
            .instruction_reader
            .as_ref()
            .ok_or(WorkInstructionCitationError::Unavailable)?;
        reader
            .open(
                principal,
                &realm,
                &namespace,
                responsibility,
                proposal,
                slot,
            )
            .await
            .ok_or(WorkInstructionCitationError::Unavailable)
    }

    /// Resolve a proposal on this responsibility for a participating host
    /// principal. Only the host provides `source`, not the reader. The IDs
    /// and slot only locate the records: the session the source owner lets
    /// this reader see must reproduce the original admission of the stored
    /// proposer. Only an operative approval without exceptions on the
    /// responsibility's own work qualifies. This read grants nothing.
    pub async fn cite_operator_instruction(
        &self,
        source: &dyn WorkInstructionSource,
        slot: &InstructionSlot,
        responsibility: &WorkResponsibilityId,
        proposal_id: &WorkProposalId,
    ) -> Result<WorkInstructionCitation, WorkInstructionCitationError> {
        self.cite_operator_instruction_with_origin(source, slot, responsibility, proposal_id)
            .await
            .map(|(citation, _)| citation)
    }

    async fn instruction_proposal(
        &self,
        responsibility: &WorkResponsibilityId,
        proposal_id: &WorkProposalId,
        discovered: Option<&WorkInstructionContextRequest<'_>>,
    ) -> Result<
        (WorkProposal, WorkProposalCommitment, Vec<WorkRulingRead>),
        WorkInstructionCitationError,
    > {
        use WorkInstructionCitationError::Unrelated;
        self.bound_seat_stands().await?;
        let (owner, role) = self.load(responsibility).await?;
        let (read, recorded) = self
            .read_with_commitment(owner, role, Some(proposal_id))
            .await?;
        // Opening the guard can race a new ruling. Check uniqueness against
        // the same read that supplied the proposal's admission commitment.
        if let Some(request) = discovered {
            let approval = sole_instruction_approval(&read, request.work, request.topic)?;
            if &approval.id != request.ruling || &approval.proposal != proposal_id {
                return Err(Unrelated);
            }
        }
        let recorded = recorded.ok_or(Unrelated)?;
        let proposal = read
            .proposals
            .into_iter()
            .find(|proposal| &proposal.id == proposal_id)
            .ok_or(Unrelated)?;
        if &read.responsibility.id != responsibility
            || &proposal.responsibility != responsibility
            || proposal.affects.as_slice() != std::slice::from_ref(&read.responsibility.work)
        {
            return Err(Unrelated);
        }
        Ok((proposal, recorded, read.operative))
    }

    fn original_instruction_input(
        proposal: &WorkProposal,
        recorded: &WorkProposalCommitment,
    ) -> Result<WorkRegisterInput, WorkInstructionCitationError> {
        use WorkInstructionCitationError::Unrelated;
        // RecordProposalStep advanced the version once. Rebuild the original
        // request (implicit own work), not the version after answers or rulings.
        Ok(WorkRegisterInput::propose(
            proposal.responsibility.clone(),
            recorded
                .responsibility_version
                .checked_sub(1)
                .ok_or(Unrelated)?,
            proposal.scope.clone(),
            proposal.question.clone(),
        ))
    }

    /// Verify the original message committed with a proposal, even after
    /// withdrawal or replacement. A principal must have current access to
    /// both the register record and the host's archive. This returns only
    /// historical evidence. It never produces a current citation, checks
    /// a verdict, or supplies context to a model.
    pub async fn historical_instruction_origin(
        &self,
        history: &dyn WorkInstructionHistory,
        responsibility: &WorkResponsibilityId,
        proposal_id: &WorkProposalId,
    ) -> Result<WorkInstructionOrigin, WorkInstructionCitationError> {
        use WorkInstructionCitationError::{Unavailable, Unrelated};
        let principal = self.instruction_principal()?;
        let (proposal, recorded, _) = self
            .instruction_proposal(responsibility, proposal_id, None)
            .await?;
        let (realm, namespace) = self.scope()?;
        let origin = history
            .original_for_history(principal, &realm, &namespace, responsibility, proposal_id)
            .ok_or(Unavailable)?;
        if origin.words != proposal.question || origin.speaker.kind != WorkOwnerKind::Principal {
            return Err(Unrelated);
        }
        let input = Self::original_instruction_input(&proposal, &recorded)?;
        let digest = input.scoped_digest(
            &realm,
            &namespace,
            &proposal.proposer.party,
            Some((&origin.session_id, &origin.instruction, Some(&origin))),
        );
        if recorded.request_digest != digest {
            return Err(Unrelated);
        }
        Ok(origin)
    }

    /// Recheck the citation and, when committed, its original message.
    /// An older proposal remains unattributed even if the host later
    /// supplies a message with identical text. The source is evidence
    /// of authorship only and conveys no grant or decision authority.
    pub async fn cite_operator_instruction_with_origin(
        &self,
        source: &dyn WorkInstructionSource,
        slot: &InstructionSlot,
        responsibility: &WorkResponsibilityId,
        proposal_id: &WorkProposalId,
    ) -> Result<
        (WorkInstructionCitation, Option<WorkInstructionOrigin>),
        WorkInstructionCitationError,
    > {
        self.verify_instruction(source, slot, responsibility, proposal_id, None)
            .await
    }

    async fn verify_instruction(
        &self,
        source: &dyn WorkInstructionSource,
        slot: &InstructionSlot,
        responsibility: &WorkResponsibilityId,
        proposal_id: &WorkProposalId,
        discovered: Option<&WorkInstructionContextRequest<'_>>,
    ) -> Result<
        (WorkInstructionCitation, Option<WorkInstructionOrigin>),
        WorkInstructionCitationError,
    > {
        use WorkInstructionCitationError::{NotApproved, Unavailable, Unrelated};

        let principal = self.instruction_principal()?;
        let (proposal, recorded, operative) = self
            .instruction_proposal(responsibility, proposal_id, discovered)
            .await?;
        // The source owner answers for the current reader, never the
        // recorded proposer or decider. A time-limited source or ruling
        // requires a further clock read under this guard.
        let (realm, namespace) = self.scope()?;
        let session = source
            .for_citation(
                principal,
                &realm,
                &namespace,
                responsibility,
                proposal_id,
                slot,
            )
            .ok_or(Unavailable)?;
        let (instruction, words) = current_instruction(session, slot)?;
        if proposal.question != words {
            return Err(Unrelated);
        }
        let input = Self::original_instruction_input(&proposal, &recorded)?;
        let digest = |origin: Option<&WorkInstructionOrigin>| {
            input.scoped_digest(
                &realm,
                &namespace,
                &proposal.proposer.party,
                Some((session.id(), &instruction, origin)),
            )
        };
        let request = WorkInstructionOriginRequest {
            principal,
            realm_id: &realm,
            namespace: &namespace,
            responsibility,
            proposal: Some(proposal_id),
            session_id: session.id(),
            instruction: &instruction,
        };
        let origin = if recorded.request_digest == digest(None) {
            None
        } else {
            let origin = request
                .resolve(source, &proposal.question)?
                .ok_or(Unrelated)?;
            if recorded.request_digest != digest(Some(&origin)) {
                return Err(Unrelated);
            }
            Some(origin)
        };
        let approval = operative
            .into_iter()
            .find(|row| {
                row.inherited_from.is_none() && Some(&row.ruling.id) == proposal.ruling.as_ref()
            })
            .ok_or(NotApproved)?
            .ruling;
        register_lifecycle::state_of(&proposal, Some(&approval))?;
        if approval.responsibility != proposal.responsibility
            || approval.scope != proposal.scope
            || approval.affects != proposal.affects
            || !unconditional_approval(&approval)
        {
            return Err(NotApproved);
        }
        let expires_at = match source.citation_validity(&request) {
            WorkInstructionValidity::Current => None,
            WorkInstructionValidity::Unavailable => return Err(Unavailable),
            WorkInstructionValidity::Withdrawn => {
                return Err(WorkInstructionCitationError::Withdrawn);
            }
            WorkInstructionValidity::Until(deadline) => Some(deadline),
        };
        let expires_at = expires_at
            .into_iter()
            .chain(
                approval
                    .grant
                    .terms()
                    .and_then(crate::WorkDecisionTerms::deadline),
            )
            .min();
        if let Some(deadline) = expires_at {
            let now = self
                .store
                .register_time_utc()
                .await
                .map_err(WorkRegisterError::from)?;
            if now >= deadline {
                return Err(WorkInstructionCitationError::Expired);
            }
        }
        Ok((
            WorkInstructionCitation {
                session_id: session.id().clone(),
                instruction,
                proposal,
                approval,
                expires_at,
            },
            origin,
        ))
    }

    /// Prepare a point-in-time reference for the source session's own turn.
    /// The host must separately permit sharing these identifiers with its
    /// model. Put the result in `RuntimeTurnMetadata::request_only_context`
    /// for that session only. Resolve again on each new or resumed turn and
    /// before relying on the decision. This grants no permission to act.
    ///
    /// The complete JSON reference fits in 2048 UTF-8 bytes or the call
    /// fails. It never copies instruction bodies, statements or answers into
    /// the request. A host without a current source cannot use a historical
    /// readback to reconstruct it.
    pub async fn operator_instruction_context(
        &self,
        source: &dyn WorkInstructionSource,
        request: &WorkInstructionContextRequest<'_>,
    ) -> Result<TurnRequestContext, WorkInstructionCitationError> {
        let citation = self
            .cite_operator_instruction(
                source,
                request.slot,
                request.responsibility,
                request.proposal,
            )
            .await?;
        Self::check_instruction_action(&citation, request)?;
        Self::instruction_context(&citation, request.work, request.topic)
    }

    fn check_instruction_action(
        citation: &WorkInstructionCitation,
        request: &WorkInstructionContextRequest<'_>,
    ) -> Result<(), WorkInstructionCitationError> {
        use WorkInstructionCitationError::Unrelated;

        let approval = citation.approval();
        if citation.session_id() != request.session
            || &approval.id != request.ruling
            || approval.affects.as_slice() != std::slice::from_ref(request.work)
            || !approval.scope.topics().any(|topic| topic == request.topic)
        {
            return Err(Unrelated);
        }

        Ok(())
    }

    fn instruction_context(
        citation: &WorkInstructionCitation,
        work: &WorkItemId,
        topic: &crate::WorkDecisionTopic,
    ) -> Result<TurnRequestContext, WorkInstructionCitationError> {
        let approval = citation.approval();
        // Only the operator entry supplies the instruction. In particular,
        // do not promote either the decider or the proposer to its author.
        #[derive(serde::Serialize)]
        struct Reference<'a> {
            origin: &'static str,
            original_speaker: &'static str,
            instruction: &'a InstructionActiveRef,
            responsibility_id: &'a WorkResponsibilityId,
            proposal_id: &'a WorkProposalId,
            ruling_id: &'a WorkRulingId,
            work_id: &'a WorkItemId,
            topic: &'a crate::WorkDecisionTopic,
            verdict_at_read: WorkVerdict,
            #[serde(skip_serializing_if = "Option::is_none")]
            expires_at: Option<DateTime<Utc>>,
            grants_permission: bool,
        }
        let reference = Reference {
            origin: "session_operator_instruction",
            original_speaker: match citation.original_speaker() {
                WorkInstructionSpeaker::Unavailable => "unavailable",
            },
            instruction: citation.instruction(),
            responsibility_id: &approval.responsibility,
            proposal_id: &approval.proposal,
            ruling_id: &approval.id,
            work_id: work,
            topic,
            verdict_at_read: approval.verdict,
            expires_at: citation.expires_at(),
            grants_permission: false,
        };
        bounded_reference(&reference)
    }

    async fn read(
        &self,
        responsibility: WorkResponsibility,
        reader_role: WorkRegisterRole,
    ) -> Result<WorkRegisterReadback, WorkRegisterError> {
        let (read, _) = self
            .read_with_commitment(responsibility, reader_role, None)
            .await?;
        Ok(read)
    }

    async fn read_with_commitment(
        &self,
        responsibility: WorkResponsibility,
        reader_role: WorkRegisterRole,
        lookup: Option<&WorkProposalId>,
    ) -> Result<(WorkRegisterReadback, Option<WorkProposalCommitment>), WorkRegisterError> {
        let (realm_id, namespace) = self.scope()?;
        let mut delegated = Vec::new();
        let mut related = BTreeSet::new();
        for child in self
            .store
            .delegated_under(&realm_id, &namespace, &responsibility.id)
            .await?
        {
            // A whole handoff cannot report a hidden delegation as no delegation.
            let child = self
                .as_given(Some(child))
                .await?
                .ok_or(WorkRegisterRefusal::ResponsibilityNotFound)?;
            related.insert(child.work.clone());
            delegated.push(WorkDelegationRead {
                responsibility: child.id,
                work: child.work,
                responsible: child.responsible,
            });
        }
        let mut rulings: Vec<WorkRulingRead> = self
            .store
            .rulings_of(&realm_id, &namespace, &responsibility.id)
            .await?
            .into_iter()
            .map(|ruling| WorkRulingRead {
                ruling,
                inherited_from: None,
            })
            .collect();
        // The rulings of the responsibilities this one was delegated
        // under that affect its work: a delegated child, and its
        // successor, find them here.
        let mut seen = BTreeSet::from([responsibility.id.clone()]);
        let mut parent = responsibility.parent.clone();
        while let Some(ancestor) = parent {
            if !seen.insert(ancestor.clone()) {
                break;
            }
            let source = self
                .store
                .responsibility(&realm_id, &namespace, &ancestor)
                .await?;
            let Some(source) = self.as_given(source).await? else {
                // A missing or unreadable ancestor is not evidence that
                // it passed down no governing ruling.
                return Err(WorkRegisterRefusal::ResponsibilityNotFound.into());
            };
            rulings.extend(
                self.store
                    .rulings_of(&realm_id, &namespace, &ancestor)
                    .await?
                    .into_iter()
                    .filter(|ruling| ruling.affects.contains(&responsibility.work))
                    .map(|ruling| WorkRulingRead {
                        ruling,
                        inherited_from: Some(ancestor.clone()),
                    }),
            );
            related.insert(source.work);
            parent = source.parent;
        }
        rulings.sort_by(|left, right| {
            (left.ruling.ruled_at, &left.ruling.id).cmp(&(right.ruling.ruled_at, &right.ruling.id))
        });
        for row in &rulings {
            related.extend(ruling_work(&row.ruling).cloned());
        }
        let proposals = self
            .store
            .proposals_of(&realm_id, &namespace, &responsibility.id)
            .await?;
        for proposal in &proposals {
            related.extend(proposal.affects.iter().cloned());
        }
        // The admission belongs to the recorded proposer, not the reader.
        // Finish this read before checking the version, audience and seat.
        let recorded = if let Some(id) = lookup
            && let Some(proposal) = proposals.iter().find(|p| &p.id == id)
            && proposal.responsibility == responsibility.id
            // A member can file an attested source too. Its admission
            // belongs to the actual filer. Only a matching origin digest
            // establishes linkage, never a role or a textual match.
            && (host_proposal(proposal)
                || (proposal.proposer.source == WorkActorSource::MobMember
                    && proposal.proposer.party.seat().is_some()))
        {
            self.store
                .proposal_commitment(
                    &realm_id,
                    &namespace,
                    &proposal.proposer.party,
                    &responsibility.id,
                    id,
                )
                .await?
        } else {
            None
        };
        // Read one effective instant for all timed rulings. Do this
        // before the final version, audience and seat checks, and keep
        // untimed snapshots independent of clock availability.
        let observed_at = if rulings.iter().any(|row| {
            row.ruling.state == WorkRulingState::Operative
                && row
                    .ruling
                    .grant
                    .terms()
                    .and_then(crate::WorkDecisionTerms::deadline)
                    .is_some()
        }) {
            Some(self.store.register_time_utc().await?)
        } else {
            None
        };
        // A takeover can change the reader's role, while a change to a
        // child's audience need not change this responsibility at all. Judge
        // the work in the assembled answer together, including ancestors.
        let (current, current_role) = self.load(&responsibility.id).await?;
        self.require_answer_work(&responsibility, &related).await?;
        self.bound_seat_stands().await?;
        if current.version != responsibility.version || current_role != reader_role {
            return Err(WorkGraphError::Conflict(
                "the responsibility changed during the read; read it again".to_string(),
            )
            .into());
        }
        // Preserve each original ruling for exact-ID history.
        let mut operative = Vec::new();
        let mut superseded = Vec::new();
        let mut lapsed = Vec::new();
        let mut revoked = Vec::new();
        let mut spent = Vec::new();
        let mut deleted = Vec::new();
        for row in rulings {
            register_lifecycle::ruling_phase(&row.ruling)?;
            match row.ruling.state {
                WorkRulingState::Operative => {
                    if !row
                        .ruling
                        .grant
                        .authorizes_decider_at(&row.ruling.decider, row.ruling.ruled_at)
                    {
                        return Err(register_lifecycle::fault("invalid decision authority"));
                    }
                    if observed_at.is_some_and(|now| row.ruling.expired_at(now)) {
                        lapsed.push(row);
                    } else {
                        operative.push(row);
                    }
                }
                WorkRulingState::Superseded => superseded.push(row),
                WorkRulingState::Revoked => revoked.push(row),
                WorkRulingState::Spent => spent.push(row),
                WorkRulingState::Deleted => deleted.push(row),
            }
        }
        Ok((
            WorkRegisterReadback {
                responsibility,
                reader_role,
                delegated,
                operative,
                superseded,
                lapsed,
                revoked,
                spent,
                deleted,
                proposals,
            },
            recorded,
        ))
    }
}

/// Work named by a ruling, including item-specific exceptions.
fn ruling_work(ruling: &WorkRuling) -> impl Iterator<Item = &WorkItemId> {
    ruling.affects.iter().chain(
        ruling
            .exceptions
            .iter()
            .filter_map(|exception| exception.work.as_ref()),
    )
}

/// What a ruling input states.
struct Ruled {
    verdict: WorkVerdict,
    statement: String,
    reason: Option<String>,
    exceptions: Vec<WorkRulingException>,
    supersedes: Option<WorkRulingId>,
}

struct Answered {
    text: String,
    interpretation: Option<crate::WorkDecisionInterpretation>,
}
