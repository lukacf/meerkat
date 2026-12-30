//! The responsibility register: who answers for a piece of work, what was
//! delegated to whom, who is consulted or informed, who may decide, and
//! what was decided.
//!
//! **Unstable.** The register is being built. Its lifecycle machines and
//! its storage inside the WorkGraph's own store exist; until a caller's
//! surface does, every name and shape exported from here may change in
//! any release without a note under Breaking.
//!
//! The register is typed state of the WorkGraph, kept apart from grants. A
//! grant says what a party MAY do; the register says who answers for which
//! work and what stands decided about it. It holds three kinds of record:
//!
//! - a [`WorkResponsibility`], one per piece of work (a work item) at a
//!   time: the responsible party, the responsibility it was delegated under
//!   (a delegated child keeps its parent), the consulted and the informed
//!   participants, and the decider with the scope and the grant the host
//!   bound for it;
//! - a [`WorkProposal`]: a question put to the decider, with the answers of
//!   the participants. An answer tells; it decides nothing;
//! - a [`WorkRuling`]: the decider's verdict on one proposal. It names its
//!   decider, the grant it rests on and that grant's source, its scope, the
//!   work it affects, its exceptions, and the ruling it supersedes. A
//!   superseded ruling stays in the register as it was ruled, marked with
//!   the ruling that replaced it. Revocation and one-time spend keep the
//!   original verdict together with the actor and grant of the final step.
//!
//! Decided once (the simplest sound choices):
//!
//! - **A party is its key and its seat**, as for a work order
//!   ([`WorkOrderParty`]). A later seat of the same member name is another
//!   party and has no role here by its name.
//! - **Succession is the host's fact and the register's record.** A member
//!   the host seated later on the same responsibility takes it over with
//!   one input, admitted on the host's answer held across the commit. From
//!   then on it is the responsible party, the earlier one is kept as its
//!   predecessor, and it reads the operative rulings and their exceptions
//!   from the register ([`WorkRegisterReadback`]), with no transcript.
//! - **No right from a name.** Who decides is recorded only where the host
//!   answers that the party holds a decision grant for that scope, and a
//!   ruling commits only while the host still gives that answer. A request
//!   names parties by designation; the commit pins them.
//! - **Participants interpret the words.** The register checks a quotation
//!   against the proposal and records the participant's reading. It infers
//!   no meaning or authority from prose. Only the decider rules.

use std::collections::BTreeSet;
use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::WorkGraphError;
use crate::order::{WorkActorRecord, WorkOrderDesignation, WorkOrderParty};
use crate::types::{WorkAdmission, WorkAdmissionKey, WorkItemId, WorkNamespace, WorkOwnerKey};

/// Largest proposal question, interpretation quote or ruling statement, in bytes.
pub const WORK_REGISTER_STATEMENT_MAX_BYTES: usize = 16 * 1024;

/// Largest answer, interpretation context, ruling reason or exception, in bytes.
pub const WORK_REGISTER_NOTE_MAX_BYTES: usize = 4096;

/// Largest id, grant reference and scope topic, in bytes.
pub const WORK_REGISTER_REF_MAX_BYTES: usize = 256;

/// Most topics one decision scope names.
pub const WORK_REGISTER_SCOPE_MAX_TOPICS: usize = 32;

/// Most work items one proposal affects, and most exceptions of one ruling.
pub const WORK_REGISTER_LIST_MAX: usize = 64;

/// Domain separator of a register input's digest.
pub const WORK_REGISTER_INPUT_DIGEST_DOMAIN: &str = "meerkat-workgraph.register-input.v1";

fn invalid(what: impl Into<String>) -> WorkGraphError {
    WorkGraphError::InvalidInput(what.into())
}

/// Canonical text: not empty, no surrounding whitespace, no control
/// character, within `max_bytes`. It is refused, never trimmed.
pub(crate) fn canonical_text(
    label: &str,
    value: String,
    max_bytes: usize,
) -> Result<String, WorkGraphError> {
    if value.is_empty() {
        return Err(invalid(format!("{label} must not be empty")));
    }
    if value.len() > max_bytes {
        return Err(invalid(format!("{label} exceeds {max_bytes} bytes")));
    }
    if value.trim() != value {
        return Err(invalid(format!(
            "{label} must not start or end with whitespace"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid(format!(
            "{label} must not contain control characters"
        )));
    }
    Ok(value)
}

/// Text for a reader: not blank, within `max_bytes`. Line breaks are kept.
fn reader_text(label: &str, value: &str, max_bytes: usize) -> Result<(), WorkGraphError> {
    if value.trim().is_empty() {
        return Err(invalid(format!("{label} must not be blank")));
    }
    if value.len() > max_bytes {
        return Err(invalid(format!("{label} exceeds {max_bytes} bytes")));
    }
    Ok(())
}

macro_rules! register_text_newtype {
    ($(#[$meta:meta])* $name:ident, $label:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(try_from = "String", into = "String")]
        #[non_exhaustive]
        pub struct $name(String);

        impl $name {
            /// Validate and wrap `value`. The text must already be
            /// canonical: it is refused, never trimmed or rewritten.
            pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
                canonical_text($label, value.into(), WORK_REGISTER_REF_MAX_BYTES).map(Self)
            }

            /// The validated text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = WorkGraphError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

register_text_newtype!(
    /// Identity of one responsibility within its realm and namespace.
    /// Minted by the service when the responsibility is opened or
    /// delegated; a caller never chooses it.
    WorkResponsibilityId,
    "work responsibility id"
);

impl WorkResponsibilityId {
    /// Mint a fresh id (`resp_` followed by a time-ordered UUID).
    pub fn generated() -> Self {
        Self(format!("resp_{}", Uuid::now_v7()))
    }
}

register_text_newtype!(
    /// An opaque selector issued by a host for an instruction nomination.
    /// Possession of a handle conveys no right to read or publish anything.
    WorkInstructionSourceHandle,
    "instruction source handle"
);

register_text_newtype!(
    /// Identity of one proposal within its realm and namespace. Minted by
    /// the service when the proposal commits.
    WorkProposalId,
    "work proposal id"
);

impl WorkProposalId {
    /// Mint a fresh id (`proposal_` followed by a time-ordered UUID).
    pub fn generated() -> Self {
        Self(format!("proposal_{}", Uuid::now_v7()))
    }
}

register_text_newtype!(
    /// Identity of one ruling within its realm and namespace. Minted by the
    /// service when the ruling commits.
    WorkRulingId,
    "work ruling id"
);

impl WorkRulingId {
    /// Mint a fresh id (`ruling_` followed by a time-ordered UUID).
    pub fn generated() -> Self {
        Self(format!("ruling_{}", Uuid::now_v7()))
    }
}

register_text_newtype!(
    /// One topic a decision can be about, as the host names it. Core
    /// compares topics for equality and never reads a meaning from one.
    WorkDecisionTopic,
    "work decision topic"
);

register_text_newtype!(
    /// The host's own name for a decision grant. Core records it and never
    /// interprets it.
    WorkGrantRef,
    "work grant reference"
);

/// What a decision may be about: a set of topics.
///
/// A decider is bound with a scope and a proposal states one; the decider
/// may rule on a proposal only where its bound scope covers the proposal's,
/// which is set inclusion and nothing else.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "Vec<WorkDecisionTopic>", into = "Vec<WorkDecisionTopic>")]
#[non_exhaustive]
pub struct WorkDecisionScope(BTreeSet<WorkDecisionTopic>);

impl WorkDecisionScope {
    /// The scope of `topics`: at least one, at most
    /// [`WORK_REGISTER_SCOPE_MAX_TOPICS`]. A topic named twice counts once.
    pub fn new(
        topics: impl IntoIterator<Item = WorkDecisionTopic>,
    ) -> Result<Self, WorkGraphError> {
        let topics: BTreeSet<WorkDecisionTopic> = topics.into_iter().collect();
        if topics.is_empty() {
            return Err(invalid("a decision scope names at least one topic"));
        }
        if topics.len() > WORK_REGISTER_SCOPE_MAX_TOPICS {
            return Err(invalid(format!(
                "a decision scope names at most {WORK_REGISTER_SCOPE_MAX_TOPICS} topics"
            )));
        }
        Ok(Self(topics))
    }

    /// The topics, in order.
    pub fn topics(&self) -> impl Iterator<Item = &WorkDecisionTopic> {
        self.0.iter()
    }

    /// Whether every topic of `other` is a topic of this scope.
    pub fn covers(&self, other: &Self) -> bool {
        other.0.is_subset(&self.0)
    }
}

impl TryFrom<Vec<WorkDecisionTopic>> for WorkDecisionScope {
    type Error = WorkGraphError;

    fn try_from(topics: Vec<WorkDecisionTopic>) -> Result<Self, Self::Error> {
        Self::new(topics)
    }
}

impl From<WorkDecisionScope> for Vec<WorkDecisionTopic> {
    fn from(scope: WorkDecisionScope) -> Self {
        scope.0.into_iter().collect()
    }
}

register_text_newtype!(
    /// A lasting host identity within the register's realm and namespace.
    WorkDecisionSubjectId,
    "decision subject id"
);

/// Where a decision grant comes from, as the host states it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkGrantSource {
    /// The host's own declaration (its configuration, a mob definition, an
    /// access rule). `reference` is the host's name for it.
    #[non_exhaustive]
    HostDeclaration {
        /// The host's opaque reference.
        reference: String,
    },
    /// A principal the host authenticated issued the grant.
    #[non_exhaustive]
    Principal {
        /// The principal's owner key.
        key: WorkOwnerKey,
    },
    /// A host declaration carrying mandatory decision terms. A distinct
    /// tag prevents older readers from silently discarding the limits.
    #[non_exhaustive]
    HostDeclarationWithTerms {
        /// The host's opaque reference.
        reference: String,
        /// Terms for the party, work and scope of this grant.
        terms: Box<crate::WorkDecisionTerms>,
    },
    /// A principal's grant carrying mandatory decision terms.
    #[non_exhaustive]
    PrincipalWithTerms {
        /// The grant issuer, independent of the decider.
        key: WorkOwnerKey,
        /// Terms for the party, work and scope of this grant.
        terms: Box<crate::WorkDecisionTerms>,
    },
}

impl WorkGrantSource {
    /// The host's own declaration named `reference`.
    pub fn host_declaration(reference: impl Into<String>) -> Result<Self, WorkGraphError> {
        Ok(Self::HostDeclaration {
            reference: canonical_text(
                "work grant source reference",
                reference.into(),
                WORK_REGISTER_REF_MAX_BYTES,
            )?,
        })
    }

    /// A grant issued by the principal `key`.
    pub const fn principal(key: WorkOwnerKey) -> Self {
        Self::Principal { key }
    }
}

/// The grant a decision right rests on, with its source. Only a host
/// answer produces one ([`WorkDecisionGrantAnswer::Granted`]); no request
/// carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkDecisionGrant {
    /// The host's name for the grant.
    pub reference: WorkGrantRef,
    /// Where the grant comes from.
    pub source: WorkGrantSource,
}

impl WorkDecisionGrant {
    /// The grant `reference` from `source`.
    pub const fn new(reference: WorkGrantRef, source: WorkGrantSource) -> Self {
        Self { reference, source }
    }
}

/// What a host answers about a party's right to decide.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDecisionGrantAnswer {
    /// The party holds this grant, and it covers the scope asked about for
    /// the work asked about.
    Granted(WorkDecisionGrant),
    /// The host read its grants, and none gives the party that right.
    NotGranted,
    /// The host could not read what the answer stands on. Nothing is
    /// decided on it: the input writes nothing and can be made again.
    NotKnown,
}

/// What a host answers about the seat of a local mob member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkRegisterSeatAnswer {
    /// The member sits in this seat now.
    Seated(crate::order::WorkMemberSeat),
    /// The host seats no such member now.
    NotSeated,
    /// The host could not read its roster now.
    NotKnown,
}

/// What a host answers about a succession: whether it seated one party on
/// the responsibility another party held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkSuccessionAnswer {
    /// The host seated the later party on the responsibility the earlier
    /// one held: the earlier seat ended, or the host moved the work.
    Succeeds {
        /// The generation of the host's row that says so: the mark that
        /// tells this succession from one the host records later for the
        /// same work and the same two parties, as a grant's reference
        /// tells a grant from one declared again under its name. The
        /// input's commit is held on exactly this generation.
        generation: u64,
    },
    /// The host read its record, and it did not.
    DoesNotSucceed,
    /// The host could not read what the answer stands on.
    NotKnown,
    /// The host seated the later party on that responsibility by a row
    /// that a take-over has USED: the use is written in the host's
    /// record. A used row is not a withdrawn row: it gives its later
    /// party the one take-over its use was written for until that
    /// take-over is made, and asks no second use. The register reads from
    /// its own record whether that take-over was made: where it was not
    /// (its answer was lost, or its commit did not stand), the same party
    /// completes it; where it was, the succession is spent. A host that
    /// takes a succession back, used or not, withdraws it.
    Used {
        /// The generation of the used row.
        generation: u64,
    },
}

/// What a host answers to the use of a succession: the write of its own
/// record that marks the succession's row as used, asked by a take-over
/// BEFORE it is made ([`crate::WorkRegisterHostFacts::use_succession`]).
/// A take-over is made only on `Written`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkSuccessionUseAnswer {
    /// The use is written: the host's record holds the row as used.
    Written,
    /// The host's record refused the use. Nothing was written.
    Refused(WorkSuccessionUseRefusal),
    /// The host serves no use of a succession (it has no record of
    /// declared rows, or its launch speaks for no composition): a
    /// statement of the host, not an unread fact. No take-over is made
    /// on a succession of such a host.
    NotServed,
    /// The host cannot say that the use is written, and did not refuse
    /// it: the write of its record is under way, ended with no known
    /// outcome or did not write; its record could not be read; or it
    /// could not read whether its launch speaks. Nothing is taken over;
    /// the same input is made again.
    NotKnown,
}

/// Why a host's record refused the use of a succession.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkSuccessionUseRefusal {
    /// The host holds no row of that generation in force for the
    /// succession: its record does not hold one (it was withdrawn,
    /// replaced or released, or never stood), or the seat the row is
    /// pinned to does not stand. The host's record decides the first,
    /// whatever a load's table said.
    NoSuchRow,
    /// A take-over used the row already.
    AlreadyUsed,
    /// The release of the row is owed: it is in force for nobody.
    ReleaseOwed,
}

/// How a party takes part in a responsibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkRegisterRole {
    /// Answers for the work.
    Responsible,
    /// May rule on proposals within the scope the host bound.
    Decider,
    /// Is asked before a decision. Can be told and can answer; cannot
    /// decide.
    Consulted,
    /// Is told of decisions. Can be told and can answer; cannot decide.
    Informed,
}

impl WorkRegisterRole {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Responsible => "responsible",
            Self::Decider => "decider",
            Self::Consulted => "consulted",
            Self::Informed => "informed",
        }
    }
}

/// The two roles a responsible party can name a participant in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkParticipantRole {
    /// Asked before a decision.
    Consulted,
    /// Told of decisions.
    Informed,
}

impl WorkParticipantRole {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Consulted => "consulted",
            Self::Informed => "informed",
        }
    }

    /// The same role among all register roles.
    pub const fn role(self) -> WorkRegisterRole {
        match self {
            Self::Consulted => WorkRegisterRole::Consulted,
            Self::Informed => WorkRegisterRole::Informed,
        }
    }
}

/// A consulted or informed participant of a responsibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkParticipant {
    /// The participant, pinned by the commit that named it.
    pub party: WorkOrderParty,
    /// Its role.
    pub role: WorkParticipantRole,
    /// Who named it.
    pub named_by: WorkActorRecord,
    /// When.
    pub at: DateTime<Utc>,
}

/// The authorized scoped decider of a responsibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkDeciderBinding {
    /// The decider, pinned by the commit that bound it.
    pub party: WorkOrderParty,
    /// What it may decide.
    pub scope: WorkDecisionScope,
    /// The grant the host answered that right rests on, with its source.
    pub grant: WorkDecisionGrant,
    /// Who asked for the binding to be recorded.
    pub bound_by: WorkActorRecord,
    /// When.
    pub at: DateTime<Utc>,
}

/// An earlier responsible party of a responsibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkResponsibilityTenure {
    /// The party that was responsible.
    pub party: WorkOrderParty,
    /// When its successor took the responsibility over.
    pub until: DateTime<Utc>,
    /// The generation of the host's succession row the take-over that
    /// closed this tenure was made on. It tells whose use a used row was:
    /// a take-over that meets a used row of this generation, from this
    /// party to the party that followed it, was made already. Absent on a tenure written before
    /// take-overs recorded it, and that means "no use recorded", never
    /// generation 0: a generation is at least 1. Left out of the stored
    /// form when absent, so such a tenure is stored as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub succession_generation: Option<u64>,
}

/// The state of a responsibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkResponsibilityState {
    /// A party answers for the work.
    Held,
}

impl WorkResponsibilityState {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Held => "held",
        }
    }
}

/// Who answers for one piece of work, and who else takes part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkResponsibility {
    /// Its id.
    pub id: WorkResponsibilityId,
    /// Its realm.
    pub realm_id: String,
    /// Its namespace.
    pub namespace: WorkNamespace,
    /// Counts the committed inputs on this responsibility, its proposals
    /// and its rulings; an input names the version it was made on.
    pub version: u64,
    /// The piece of work.
    pub work: WorkItemId,
    /// Its state.
    pub state: WorkResponsibilityState,
    /// The responsible party.
    pub responsible: WorkOrderParty,
    /// The earlier responsible parties, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub predecessors: Vec<WorkResponsibilityTenure>,
    /// For a delegated child: the responsibility it was delegated under.
    /// It is kept for the child's whole life, whatever becomes of the
    /// parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<WorkResponsibilityId>,
    /// For a delegated child: who delegated it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_by: Option<WorkActorRecord>,
    /// The consulted and the informed participants, in the order named.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<WorkParticipant>,
    /// The authorized scoped decider, once the host bound one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decider: Option<WorkDeciderBinding>,
    /// When it was opened or delegated.
    pub created_at: DateTime<Utc>,
    /// When it last changed.
    pub updated_at: DateTime<Utc>,
}

impl WorkResponsibility {
    /// The role `party` has here, the strongest first: responsible, then
    /// decider, then consulted, then informed. `None` for a party that
    /// takes no part.
    pub fn role_of(&self, party: &WorkOrderParty) -> Option<WorkRegisterRole> {
        if &self.responsible == party {
            return Some(WorkRegisterRole::Responsible);
        }
        if self
            .decider
            .as_ref()
            .is_some_and(|decider| &decider.party == party)
        {
            return Some(WorkRegisterRole::Decider);
        }
        let named = |role: WorkParticipantRole| {
            self.participants
                .iter()
                .any(|participant| participant.role == role && &participant.party == party)
        };
        if named(WorkParticipantRole::Consulted) {
            return Some(WorkRegisterRole::Consulted);
        }
        if named(WorkParticipantRole::Informed) {
            return Some(WorkRegisterRole::Informed);
        }
        None
    }

    /// Whether `party` is the decider the host bound.
    pub fn is_decider(&self, party: &WorkOrderParty) -> bool {
        self.decider
            .as_ref()
            .is_some_and(|decider| &decider.party == party)
    }
}

/// The state of a proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkProposalState {
    /// Put to the decider; answers are taken.
    Open,
    /// The decider ruled on it.
    Ruled,
}

impl WorkProposalState {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Ruled => "ruled",
        }
    }
}

/// How the participant understands the force of the quoted words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkDecisionStrength {
    /// The speaker favors an outcome.
    Preference,
    /// The speaker asks for an action.
    Request,
    /// The speaker says an action is required.
    Requirement,
    /// The speaker says an action is forbidden.
    Prohibition,
    /// The speaker allows an action. This reading grants no authority.
    Permission,
    /// The force of the words is unclear.
    Uncertain,
}

impl WorkDecisionStrength {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preference => "preference",
            Self::Request => "request",
            Self::Requirement => "requirement",
            Self::Prohibition => "prohibition",
            Self::Permission => "permission",
            Self::Uncertain => "uncertain",
        }
    }
}

/// The participant's confidence in this interpretation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkDecisionCertainty {
    /// The participant is confident in this reading.
    High,
    /// The participant sees plausible alternatives.
    Medium,
    /// The participant has little confidence in this reading.
    Low,
}

impl WorkDecisionCertainty {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// How long a decision applies. On an interpretation this is the
/// participant's reading only. A host grant must specify once or standing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkDecisionDuration {
    /// For this occasion only.
    Once,
    /// For this and future occasions.
    Standing,
    /// The duration is unclear or unstated.
    Unspecified,
}

impl WorkDecisionDuration {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Standing => "standing",
            Self::Unspecified => "unspecified",
        }
    }
}

/// A participant's reading of a proposal. The answer records who supplied
/// this interpretation. It confers no authority and decides nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WorkDecisionInterpretation {
    /// The exact words quoted from the proposal's question.
    pub quote: String,
    /// How the participant understands those words.
    pub strength: WorkDecisionStrength,
    /// How confident the participant is in that reading.
    pub certainty: WorkDecisionCertainty,
    /// When the participant thinks the words apply.
    pub duration: WorkDecisionDuration,
    /// The circumstances that informed the participant's reading.
    pub context: String,
}

/// What a participant said about a proposal. It tells; it decides nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkProposalAnswer {
    /// Who answered.
    pub by: WorkActorRecord,
    /// The role it answered in.
    pub role: WorkRegisterRole,
    /// What it said, for a reader.
    pub text: String,
    /// The participant's interpretation, when supplied with the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interpretation: Option<WorkDecisionInterpretation>,
    /// When.
    pub at: DateTime<Utc>,
}

/// A question put to the decider of a responsibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkProposal {
    /// Its id.
    pub id: WorkProposalId,
    /// The responsibility it was made on.
    pub responsibility: WorkResponsibilityId,
    /// Who made it, and in which role.
    pub proposer: WorkActorRecord,
    /// The role the proposer made it in.
    pub proposer_role: WorkRegisterRole,
    /// What the decision is about.
    pub scope: WorkDecisionScope,
    /// The work a ruling on it affects: the responsibility's own work, or
    /// work delegated under it.
    pub affects: Vec<WorkItemId>,
    /// The question, for a reader.
    pub question: String,
    /// Its state.
    pub state: WorkProposalState,
    /// The answers of the participants, in the order given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<WorkProposalAnswer>,
    /// The ruling on it, once ruled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruling: Option<WorkRulingId>,
    /// When it was made.
    pub created_at: DateTime<Utc>,
}

/// What a ruling says to its proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkVerdict {
    /// What was proposed stands, with the ruling's exceptions.
    Approved,
    /// What was proposed does not stand.
    Rejected,
}

impl WorkVerdict {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }
}

/// Something a ruling does not cover, stated by its decider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRulingException {
    /// The piece of work the exception is about, where it is about one:
    /// work the ruling affects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<WorkItemId>,
    /// The exception, for a reader.
    pub text: String,
}

impl WorkRulingException {
    /// An exception about the ruling as a whole.
    pub fn general(text: impl Into<String>) -> Self {
        Self {
            work: None,
            text: text.into(),
        }
    }

    /// An exception about one affected piece of work.
    pub fn about(work: WorkItemId, text: impl Into<String>) -> Self {
        Self {
            work: Some(work),
            text: text.into(),
        }
    }
}

/// The state of a ruling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkRulingState {
    /// The ruling stands.
    Operative,
    /// A later ruling replaced it. It is kept as it was ruled.
    Superseded,
    /// Its original decider revoked it.
    Revoked,
    /// The host recorded the one use of this approval.
    Spent,
    /// Soft-deleted. The audit record and earlier history are retained.
    Deleted,
}

impl WorkRulingState {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Operative => "operative",
            Self::Superseded => "superseded",
            Self::Revoked => "revoked",
            Self::Spent => "spent",
            Self::Deleted => "deleted",
        }
    }
}

/// Revocation of a ruling, separate from the original decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRulingRevocation {
    /// The original decider, bound again by the host.
    pub actor: WorkActorRecord,
    /// The grant the host held across this commit.
    pub grant: WorkDecisionGrant,
    /// The decider’s reason for withdrawing this ruling.
    pub reason: String,
    /// Time of the commit.
    pub at: DateTime<Utc>,
    /// Responsibility version after this step.
    pub responsibility_version: u64,
}

/// A soft deletion has the same audit fields as a revocation.
pub type WorkRulingDeletion = WorkRulingRevocation;

/// The single recorded use of a one-time approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRulingSpend {
    /// The original decider, bound again by the host.
    pub actor: WorkActorRecord,
    /// The grant the host held across this commit.
    pub grant: WorkDecisionGrant,
    /// The host’s identifier for the action that used the approval.
    pub action_id: String,
    /// Time of the commit.
    pub at: DateTime<Utc>,
    /// Responsibility version after this step.
    pub responsibility_version: u64,
}

/// The decider's verdict on one proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRuling {
    /// Its id.
    pub id: WorkRulingId,
    /// The responsibility it was made on.
    pub responsibility: WorkResponsibilityId,
    /// The proposal it answers.
    pub proposal: WorkProposalId,
    /// The decider that ruled.
    pub decider: WorkActorRecord,
    /// The grant the decider's right rested on at the commit, with its
    /// source, as the host answered and held it.
    pub grant: WorkDecisionGrant,
    /// What the ruling is about: the proposal's scope.
    pub scope: WorkDecisionScope,
    /// The work it affects: the proposal's.
    pub affects: Vec<WorkItemId>,
    /// The verdict.
    pub verdict: WorkVerdict,
    /// The ruling's statement, for a reader.
    pub statement: String,
    /// Why the decider reached this verdict, in the decider's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What the ruling does not cover.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<WorkRulingException>,
    /// The ruling this one replaced, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<WorkRulingId>,
    /// The ruling that replaced this one, once one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<WorkRulingId>,
    /// Its state.
    pub state: WorkRulingState,
    /// When it was ruled.
    pub ruled_at: DateTime<Utc>,
    /// Original revocation, retained after soft deletion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revocation: Option<WorkRulingRevocation>,
    /// Original spend, retained after soft deletion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend: Option<WorkRulingSpend>,
    /// Present exactly when the ruling has been soft-deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletion: Option<WorkRulingDeletion>,
}

/// One input to the register.
///
/// Every input but `open` names the responsibility or its work and the version
/// it was made on. A request names parties by designation; the commit pins
/// them from the host's answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WorkRegisterInput {
    /// Open the responsibility for a piece of work the caller holds.
    #[non_exhaustive]
    Open {
        /// The piece of work: an item the caller holds.
        #[serde(rename = "work_id")]
        work: WorkItemId,
    },
    /// Record that the responsible party delegated a child piece of work.
    /// The child item is a child of the responsibility's work and is held
    /// by the party it was delegated to. The parent stays as it is.
    #[non_exhaustive]
    Delegate {
        /// The parent responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// The child piece of work.
        #[serde(rename = "child_work_id")]
        child_work: WorkItemId,
        /// Who it was delegated to.
        to: WorkOrderDesignation,
    },
    /// Name a consulted or an informed participant.
    #[non_exhaustive]
    Name {
        /// The responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// The participant.
        participant: WorkOrderDesignation,
        /// Its role.
        role: WorkParticipantRole,
    },
    /// Record the decider the host bound for a scope. Admitted only on the
    /// host's answer that the party holds a decision grant for it.
    #[non_exhaustive]
    BindDecider {
        /// The responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// The decider.
        decider: WorkOrderDesignation,
        /// What it may decide.
        scope: WorkDecisionScope,
    },
    /// Put a question to the decider.
    #[non_exhaustive]
    Propose {
        /// The responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// What the decision is about.
        scope: WorkDecisionScope,
        /// The work a ruling on it affects; empty for the responsibility's
        /// own work.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        affects: Vec<WorkItemId>,
        /// The question, for a reader.
        question: String,
    },
    /// Answer an open proposal. It tells; it decides nothing.
    #[non_exhaustive]
    Answer {
        /// The responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// The proposal.
        #[serde(rename = "proposal_id")]
        proposal: WorkProposalId,
        /// The answer, for a reader.
        text: String,
        /// The answering participant's reading of the proposal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interpretation: Option<WorkDecisionInterpretation>,
    },
    /// Rule on an open proposal. Only the decider the host bound may, and
    /// only within its scope.
    #[non_exhaustive]
    Rule {
        /// The responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// The proposal.
        #[serde(rename = "proposal_id")]
        proposal: WorkProposalId,
        /// The verdict.
        verdict: WorkVerdict,
        /// The ruling's statement, for a reader.
        statement: String,
        /// Why the decider reached this verdict.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// What the ruling does not cover.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        exceptions: Vec<WorkRulingException>,
        /// An operative ruling of this responsibility that this one
        /// replaces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        supersedes: Option<WorkRulingId>,
    },
    /// Take over the responsibility for a piece of work as the member the
    /// host seated on it.
    #[non_exhaustive]
    TakeOver {
        /// The piece of work.
        #[serde(rename = "work_id")]
        work: WorkItemId,
        /// The version of its responsibility the input was made on.
        expected_version: u64,
    },
    /// Revoke an operative ruling without replacing it.
    #[non_exhaustive]
    Revoke {
        /// The ruling's responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// The ruling to revoke.
        #[serde(rename = "ruling_id")]
        ruling: WorkRulingId,
        /// Why the decider withdrew the ruling.
        reason: String,
    },
    /// Soft-delete a ruling, retaining its entire audit history.
    #[non_exhaustive]
    Delete {
        /// The ruling's responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// The ruling to delete.
        #[serde(rename = "ruling_id")]
        ruling: WorkRulingId,
        /// Why the decider deleted the ruling.
        reason: String,
    },
    /// Record the single use of an operative one-time approval.
    #[non_exhaustive]
    Spend {
        /// The ruling's responsibility.
        #[serde(rename = "responsibility_id")]
        responsibility: WorkResponsibilityId,
        /// The version the input was made on.
        expected_version: u64,
        /// The ruling to spend.
        #[serde(rename = "ruling_id")]
        ruling: WorkRulingId,
        /// Canonical identifier of the action using this approval.
        action_id: String,
    },
}

impl WorkRegisterInput {
    /// Open the responsibility for `work`.
    pub const fn open(work: WorkItemId) -> Self {
        Self::Open { work }
    }

    /// Record the delegation of `child_work` to `to` under
    /// `responsibility`.
    pub const fn delegate(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        child_work: WorkItemId,
        to: WorkOrderDesignation,
    ) -> Self {
        Self::Delegate {
            responsibility,
            expected_version,
            child_work,
            to,
        }
    }

    /// Name `participant` in `role`.
    pub const fn name(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        participant: WorkOrderDesignation,
        role: WorkParticipantRole,
    ) -> Self {
        Self::Name {
            responsibility,
            expected_version,
            participant,
            role,
        }
    }

    /// Record `decider` as the decider for `scope`.
    pub const fn bind_decider(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        decider: WorkOrderDesignation,
        scope: WorkDecisionScope,
    ) -> Self {
        Self::BindDecider {
            responsibility,
            expected_version,
            decider,
            scope,
        }
    }

    /// Put `question` about `scope` to the decider, for the
    /// responsibility's own work.
    pub fn propose(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        scope: WorkDecisionScope,
        question: impl Into<String>,
    ) -> Self {
        Self::Propose {
            responsibility,
            expected_version,
            scope,
            affects: Vec::new(),
            question: question.into(),
        }
    }

    /// The same proposal, about `affects`.
    #[must_use]
    pub fn affecting(mut self, work: Vec<WorkItemId>) -> Self {
        if let Self::Propose { affects, .. } = &mut self {
            *affects = work;
        }
        self
    }

    /// Answer `proposal` with `text`.
    pub fn answer(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        proposal: WorkProposalId,
        text: impl Into<String>,
    ) -> Self {
        Self::Answer {
            responsibility,
            expected_version,
            proposal,
            text: text.into(),
            interpretation: None,
        }
    }

    /// Attach the participant's reading of the proposal to this answer.
    #[must_use]
    pub fn with_interpretation(mut self, interpretation: WorkDecisionInterpretation) -> Self {
        if let Self::Answer {
            interpretation: reading,
            ..
        } = &mut self
        {
            *reading = Some(interpretation);
        }
        self
    }

    /// Rule `verdict` on `proposal` with `statement`.
    pub fn rule(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        proposal: WorkProposalId,
        verdict: WorkVerdict,
        statement: impl Into<String>,
    ) -> Self {
        Self::Rule {
            responsibility,
            expected_version,
            proposal,
            verdict,
            statement: statement.into(),
            reason: None,
            exceptions: Vec::new(),
            supersedes: None,
        }
    }

    /// Attach the decider's reason to this ruling.
    #[must_use]
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        if let Self::Rule {
            reason: explanation,
            ..
        } = &mut self
        {
            *explanation = Some(reason.into());
        }
        self
    }

    /// The same ruling, with `exception`.
    #[must_use]
    pub fn with_exception(mut self, exception: WorkRulingException) -> Self {
        if let Self::Rule { exceptions, .. } = &mut self {
            exceptions.push(exception);
        }
        self
    }

    /// The same ruling, replacing the operative ruling `ruling`.
    #[must_use]
    pub fn superseding(mut self, ruling: WorkRulingId) -> Self {
        if let Self::Rule { supersedes, .. } = &mut self {
            *supersedes = Some(ruling);
        }
        self
    }

    /// Revoke an operative ruling without replacing it.
    pub fn revoke(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        ruling: WorkRulingId,
        reason: impl Into<String>,
    ) -> Self {
        Self::Revoke {
            responsibility,
            expected_version,
            ruling,
            reason: reason.into(),
        }
    }

    /// Soft-delete a ruling, retaining its entire audit history.
    pub fn delete(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        ruling: WorkRulingId,
        reason: impl Into<String>,
    ) -> Self {
        Self::Delete {
            responsibility,
            expected_version,
            ruling,
            reason: reason.into(),
        }
    }

    /// Record the single use of an operative one-time approval.
    pub fn spend(
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        ruling: WorkRulingId,
        action_id: impl Into<String>,
    ) -> Self {
        Self::Spend {
            responsibility,
            expected_version,
            ruling,
            action_id: action_id.into(),
        }
    }

    /// Take over the responsibility for `work`.
    pub const fn take_over(work: WorkItemId, expected_version: u64) -> Self {
        Self::TakeOver {
            work,
            expected_version,
        }
    }

    /// The step this input takes.
    pub const fn step(&self) -> WorkRegisterStep {
        match self {
            Self::Open { .. } => WorkRegisterStep::Open,
            Self::Delegate { .. } => WorkRegisterStep::Delegate,
            Self::Name { .. } => WorkRegisterStep::Name,
            Self::BindDecider { .. } => WorkRegisterStep::BindDecider,
            Self::Propose { .. } => WorkRegisterStep::Propose,
            Self::Answer { .. } => WorkRegisterStep::Answer,
            Self::Rule { .. } => WorkRegisterStep::Rule,
            Self::Revoke { .. } => WorkRegisterStep::Revoke,
            Self::Delete { .. } => WorkRegisterStep::Delete,
            Self::Spend { .. } => WorkRegisterStep::Spend,
            Self::TakeOver { .. } => WorkRegisterStep::TakeOver,
        }
    }

    /// Check the request's own shape: its texts and its lists. Nothing of
    /// the register is read.
    pub fn validate(&self) -> Result<(), WorkGraphError> {
        match self {
            Self::Open { .. }
            | Self::Delegate { .. }
            | Self::Name { .. }
            | Self::BindDecider { .. }
            | Self::TakeOver { .. } => Ok(()),
            Self::Delete { reason, .. } => {
                reader_text("a deletion's reason", reason, WORK_REGISTER_NOTE_MAX_BYTES)
            }
            Self::Revoke { reason, .. } => reader_text(
                "a revocation's reason",
                reason,
                WORK_REGISTER_NOTE_MAX_BYTES,
            ),
            Self::Spend { action_id, .. } => canonical_text(
                "a spend's action id",
                action_id.clone(),
                WORK_REGISTER_REF_MAX_BYTES,
            )
            .map(drop),
            Self::Propose {
                affects, question, ..
            } => {
                reader_text(
                    "a proposal's question",
                    question,
                    WORK_REGISTER_STATEMENT_MAX_BYTES,
                )?;
                if affects.len() > WORK_REGISTER_LIST_MAX {
                    return Err(invalid(format!(
                        "a proposal affects at most {WORK_REGISTER_LIST_MAX} work items"
                    )));
                }
                let distinct: BTreeSet<&WorkItemId> = affects.iter().collect();
                if distinct.len() != affects.len() {
                    return Err(invalid("a proposal names each affected work item once"));
                }
                Ok(())
            }
            Self::Answer {
                text,
                interpretation,
                ..
            } => {
                reader_text("an answer", text, WORK_REGISTER_NOTE_MAX_BYTES)?;
                if let Some(reading) = interpretation {
                    reader_text(
                        "an interpretation's quote",
                        &reading.quote,
                        WORK_REGISTER_STATEMENT_MAX_BYTES,
                    )?;
                    reader_text(
                        "an interpretation's context",
                        &reading.context,
                        WORK_REGISTER_NOTE_MAX_BYTES,
                    )?;
                }
                Ok(())
            }
            Self::Rule {
                statement,
                reason,
                exceptions,
                ..
            } => {
                reader_text(
                    "a ruling's statement",
                    statement,
                    WORK_REGISTER_STATEMENT_MAX_BYTES,
                )?;
                if let Some(reason) = reason {
                    reader_text("a ruling's reason", reason, WORK_REGISTER_NOTE_MAX_BYTES)?;
                }
                if exceptions.len() > WORK_REGISTER_LIST_MAX {
                    return Err(invalid(format!(
                        "a ruling has at most {WORK_REGISTER_LIST_MAX} exceptions"
                    )));
                }
                for exception in exceptions {
                    reader_text(
                        "a ruling's exception",
                        &exception.text,
                        WORK_REGISTER_NOTE_MAX_BYTES,
                    )?;
                }
                Ok(())
            }
        }
    }

    /// The parts the input's digest hashes, in a fixed order, each a
    /// label and a value.
    fn digest_parts(&self) -> Vec<(&'static str, String)> {
        let mut parts = vec![("step", self.step().as_str().to_string())];
        match self {
            Self::Open { work } => parts.push(("work", work.as_str().to_string())),
            Self::Delegate {
                responsibility,
                expected_version,
                child_work,
                to,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                parts.push(("child_work", child_work.as_str().to_string()));
                parts.push(("to", to.canonical()));
            }
            Self::Name {
                responsibility,
                expected_version,
                participant,
                role,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                parts.push(("participant", participant.canonical()));
                parts.push(("role", role.as_str().to_string()));
            }
            Self::BindDecider {
                responsibility,
                expected_version,
                decider,
                scope,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                parts.push(("decider", decider.canonical()));
                for topic in scope.topics() {
                    parts.push(("topic", topic.to_string()));
                }
            }
            Self::Propose {
                responsibility,
                expected_version,
                scope,
                affects,
                question,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                for topic in scope.topics() {
                    parts.push(("topic", topic.to_string()));
                }
                for work in affects {
                    parts.push(("affects", work.as_str().to_string()));
                }
                parts.push(("question", question.clone()));
            }
            Self::Answer {
                responsibility,
                expected_version,
                proposal,
                text,
                interpretation,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                parts.push(("proposal", proposal.to_string()));
                parts.push(("text", text.clone()));
                if let Some(reading) = interpretation {
                    parts.push(("quote", reading.quote.clone()));
                    parts.push(("strength", reading.strength.as_str().to_string()));
                    parts.push(("certainty", reading.certainty.as_str().to_string()));
                    parts.push(("duration", reading.duration.as_str().to_string()));
                    parts.push(("context", reading.context.clone()));
                }
            }
            Self::Rule {
                responsibility,
                expected_version,
                proposal,
                verdict,
                statement,
                reason,
                exceptions,
                supersedes,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                parts.push(("proposal", proposal.to_string()));
                parts.push(("verdict", verdict.as_str().to_string()));
                parts.push(("statement", statement.clone()));
                if let Some(reason) = reason {
                    parts.push(("reason", reason.clone()));
                }
                for exception in exceptions {
                    parts.push((
                        "exception_work",
                        exception
                            .work
                            .as_ref()
                            .map(|work| work.as_str().to_string())
                            .unwrap_or_default(),
                    ));
                    parts.push(("exception_text", exception.text.clone()));
                }
                if let Some(ruling) = supersedes {
                    parts.push(("supersedes", ruling.to_string()));
                }
            }
            Self::Revoke {
                responsibility,
                expected_version,
                ruling,
                reason,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                parts.push(("ruling", ruling.to_string()));
                parts.push(("reason", reason.clone()));
            }
            Self::Delete {
                responsibility,
                expected_version,
                ruling,
                reason,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                parts.push(("ruling", ruling.to_string()));
                parts.push(("reason", reason.clone()));
            }
            Self::Spend {
                responsibility,
                expected_version,
                ruling,
                action_id,
            } => {
                parts.push(("responsibility", responsibility.to_string()));
                parts.push(("version", expected_version.to_string()));
                parts.push(("ruling", ruling.to_string()));
                parts.push(("action_id", action_id.clone()));
            }
            Self::TakeOver {
                work,
                expected_version,
            } => {
                parts.push(("work", work.as_str().to_string()));
                parts.push(("version", expected_version.to_string()));
            }
        }
        parts
    }

    /// The digest of this input as made by `caller` in `realm_id` and
    /// `namespace`: SHA-256 over the domain and the length-prefixed parts.
    /// A replay of a key is the same input only where this is equal.
    pub fn digest(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
    ) -> String {
        self.scoped_digest(realm_id, namespace, caller, None)
    }

    /// Only a host-attested proposal supplies a source. A plain proposal of
    /// the very same words is a different input, including on a key replay.
    /// A recorded message origin has its own domain so an earlier proposal
    /// cannot acquire a speaker on replay.
    pub(crate) fn scoped_digest(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        source: Option<(
            &meerkat_core::SessionId,
            &meerkat_core::InstructionActiveRef,
            Option<&crate::WorkInstructionOrigin>,
        )>,
    ) -> String {
        let mut hasher = Sha256::new();
        let mut put = |label: &str, value: &str| {
            hasher.update((label.len() as u64).to_le_bytes());
            hasher.update(label.as_bytes());
            hasher.update((value.len() as u64).to_le_bytes());
            hasher.update(value.as_bytes());
        };
        if let Some((session, instruction, origin)) = source {
            put(
                "domain",
                if origin.is_some() {
                    "meerkat-workgraph.register-operator-instruction-origin.v1"
                } else {
                    "meerkat-workgraph.register-operator-instruction.v1"
                },
            );
            put("session", &session.to_string());
            put("instruction_namespace", instruction.namespace.as_str());
            put("instruction_key", instruction.key.as_str());
            put("revision", &instruction.revision.get().to_string());
            put("content_sha256", instruction.content_sha256.as_str());
            put("body_bytes", &instruction.body_bytes.to_string());
            if let Some(origin) = origin {
                put("speaker", &origin.speaker.canonical());
                put("channel", &origin.channel);
                put("message_id", &origin.message_id);
                put("message_revision", &origin.message_revision);
                put(
                    "authored_at",
                    &origin
                        .authored_at
                        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                );
            }
        } else {
            put("domain", WORK_REGISTER_INPUT_DIGEST_DOMAIN);
        }
        put("realm", realm_id);
        put("namespace", namespace.as_str());
        put("caller", &caller.canonical());
        for (label, value) in self.digest_parts() {
            put(label, &value);
        }
        format!("v1:sha256:{:x}", hasher.finalize())
    }
}

/// One keyed input to the register.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkRegisterRequest {
    /// The caller's key for this input. Reusing it writes nothing. The same
    /// input returns its first receipt if the caller can still read it.
    pub key: WorkAdmissionKey,
    /// The input.
    pub input: WorkRegisterInput,
}

impl WorkRegisterRequest {
    /// `input` under `key`.
    pub const fn new(key: WorkAdmissionKey, input: WorkRegisterInput) -> Self {
        Self { key, input }
    }
}

/// The step a register input takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkRegisterStep {
    /// A responsibility was opened.
    Open,
    /// A child was delegated.
    Delegate,
    /// A participant was named.
    Name,
    /// The decider was recorded.
    BindDecider,
    /// A proposal was made.
    Propose,
    /// A proposal was answered.
    Answer,
    /// A proposal was ruled on.
    Rule,
    /// The responsibility was taken over.
    TakeOver,
    /// Revoke an operative ruling without replacing it.
    Revoke,
    /// Soft-delete a ruling, retaining its entire audit history.
    Delete,
    /// Record the single use of an operative one-time approval.
    Spend,
}

impl WorkRegisterStep {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Delegate => "delegate",
            Self::Name => "name",
            Self::BindDecider => "bind_decider",
            Self::Propose => "propose",
            Self::Answer => "answer",
            Self::Rule => "rule",
            Self::Revoke => "revoke",
            Self::Delete => "delete",
            Self::Spend => "spend",
            Self::TakeOver => "take_over",
        }
    }
}

/// What a committed register input wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRegisterReceipt {
    /// The responsibility the input acted on (for an open, the one it
    /// created).
    pub responsibility_id: WorkResponsibilityId,
    /// That responsibility's version after the commit.
    pub responsibility_version: u64,
    /// The step the input took.
    pub step: WorkRegisterStep,
    /// For a delegation: the child responsibility it created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_id: Option<WorkResponsibilityId>,
    /// For a proposal, an answer and a ruling: the proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<WorkProposalId>,
    /// The ruling made, revoked, deleted or spent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruling_id: Option<WorkRulingId>,
    /// For a ruling that replaced an earlier one: that ruling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<WorkRulingId>,
    /// The input's key and digest.
    pub identity: WorkAdmission,
    /// When the commit happened.
    pub at: DateTime<Utc>,
}

/// Result of a keyed register input that was not refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkRegisterOutcome {
    /// The key was new and the input committed.
    #[non_exhaustive]
    Committed {
        /// The receipt of the commit.
        receipt: WorkRegisterReceipt,
    },
    /// The key was already recorded with the same input. Nothing was
    /// written; this is the first receipt.
    #[non_exhaustive]
    Replayed {
        /// The receipt of the original commit.
        receipt: WorkRegisterReceipt,
    },
    /// The key was already recorded with another input. Nothing was
    /// written.
    #[non_exhaustive]
    Conflict {
        /// The key both inputs used.
        input_key: WorkAdmissionKey,
        /// The step that owns the key.
        step: WorkRegisterStep,
    },
}

impl WorkRegisterOutcome {
    /// The receipt for `Committed` and `Replayed`; `None` for a conflict.
    pub const fn receipt(&self) -> Option<&WorkRegisterReceipt> {
        match self {
            Self::Committed { receipt } | Self::Replayed { receipt } => Some(receipt),
            Self::Conflict { .. } => None,
        }
    }
}

/// One entry of the register's ledger: a committed step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRegisterEvent {
    /// Its place in the ledger, set by the store.
    pub seq: u64,
    /// The realm.
    pub realm_id: String,
    /// The namespace.
    pub namespace: WorkNamespace,
    /// The responsibility the step acted on.
    pub responsibility_id: WorkResponsibilityId,
    /// That responsibility's version after the step.
    pub responsibility_version: u64,
    /// The step.
    pub step: WorkRegisterStep,
    /// Who made it.
    pub actor: WorkActorRecord,
    /// The proposal it concerns, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<WorkProposalId>,
    /// The ruling made, revoked, deleted or spent, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruling_id: Option<WorkRulingId>,
    /// When.
    pub at: DateTime<Utc>,
}

/// Every register refusal code, in declaration order.
pub const WORK_REGISTER_REFUSAL_CODES: &[&str] = &[
    "actor_required",
    "responsibility_not_found",
    "responsibility_exists",
    "work_not_held",
    "not_a_child",
    "not_responsible",
    "participant_not_seated",
    "participant_exists",
    "proposal_not_found",
    "proposal_not_open",
    "not_the_decider",
    "outside_decider_scope",
    "work_not_under_responsibility",
    "ruling_not_operative",
    "stale_register_version",
    "not_the_successor",
    "authority_not_live",
    "authority_not_known",
    "replacement_too_narrow",
];

/// Why a register input was refused. Nothing was written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WorkRegisterRefusal {
    /// The service is bound to no actor: a register input is the act of a
    /// party the host bound.
    #[error("a register input needs the actor the host bound")]
    ActorRequired,
    /// There is no such responsibility for this caller: none stands for
    /// that id or work, or the caller takes no part in it.
    #[error("no such responsibility for this caller")]
    ResponsibilityNotFound,
    /// A responsibility already stands for that piece of work.
    #[error("a responsibility already stands for that work")]
    ResponsibilityExists,
    /// The party that would answer for the work does not hold it.
    #[error("the work is not held by the party that would answer for it")]
    WorkNotHeld,
    /// The delegated work is not a child of the responsibility's work.
    #[error("the delegated work is not a child of the responsibility's work")]
    NotAChild,
    /// Only the responsible party makes this input.
    #[error("only the responsible party makes this input")]
    NotResponsible,
    /// The named member sits in no seat now.
    #[error("the named member sits in no seat now")]
    ParticipantNotSeated,
    /// The party is already named in that role.
    #[error("the party is already named in that role")]
    ParticipantExists,
    /// There is no such proposal on this responsibility.
    #[error("no such proposal on this responsibility")]
    ProposalNotFound,
    /// The proposal was already ruled on.
    #[error("the proposal is not open")]
    ProposalNotOpen,
    /// The caller is not the decider the host bound for this
    /// responsibility. A consulted or an informed participant, and the
    /// responsible party itself, can answer a proposal; they cannot rule.
    #[error("the caller is not the decider bound for this responsibility")]
    NotTheDecider,
    /// The proposal is about more than the decider's bound scope covers.
    #[error("the proposal is outside the scope the decider is bound for")]
    OutsideDeciderScope,
    /// A named piece of work is neither the responsibility's own nor
    /// delegated under it.
    #[error("the work is not under this responsibility")]
    WorkNotUnderResponsibility,
    /// The named ruling is unavailable for this step on this responsibility.
    #[error("the ruling is not operative for this step on this responsibility")]
    RulingNotOperative,
    /// The responsibility moved since the version the input was made on.
    #[error("the responsibility is at version {current}, the input was made on {expected}")]
    #[non_exhaustive]
    StaleRegisterVersion {
        /// The version the input named.
        expected: u64,
        /// The version the responsibility is at.
        current: u64,
    },
    /// The host did not seat the caller on this responsibility.
    #[error("the host did not seat the caller on this responsibility")]
    NotTheSuccessor,
    /// What the input stands on is not the host's answer, or no longer is.
    #[error("the authority this input stands on is not live")]
    AuthorityNotLive,
    /// The host could not read, or could not hold across the write, what
    /// the input stands on. Nothing was written; make it again.
    #[error(
        "the host could not read, or could not hold across the write, what this input stands on; nothing was written, make it again"
    )]
    AuthorityNotKnown,
    /// A ruling that replaces another must decide at least what that one
    /// decided: its proposal's scope covers the replaced ruling's scope
    /// and the work it affects includes all the work the replaced ruling
    /// affects. Otherwise the replacement would take a ruling out of force
    /// for a topic or a piece of work it does not decide.
    #[error("the replacement does not cover the replaced ruling's scope and affected work")]
    ReplacementTooNarrow,
}

impl WorkRegisterRefusal {
    /// The stable wire code, one of [`WORK_REGISTER_REFUSAL_CODES`].
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ActorRequired => "actor_required",
            Self::ResponsibilityNotFound => "responsibility_not_found",
            Self::ResponsibilityExists => "responsibility_exists",
            Self::WorkNotHeld => "work_not_held",
            Self::NotAChild => "not_a_child",
            Self::NotResponsible => "not_responsible",
            Self::ParticipantNotSeated => "participant_not_seated",
            Self::ParticipantExists => "participant_exists",
            Self::ProposalNotFound => "proposal_not_found",
            Self::ProposalNotOpen => "proposal_not_open",
            Self::NotTheDecider => "not_the_decider",
            Self::OutsideDeciderScope => "outside_decider_scope",
            Self::WorkNotUnderResponsibility => "work_not_under_responsibility",
            Self::RulingNotOperative => "ruling_not_operative",
            Self::StaleRegisterVersion { .. } => "stale_register_version",
            Self::NotTheSuccessor => "not_the_successor",
            Self::AuthorityNotLive => "authority_not_live",
            Self::AuthorityNotKnown => "authority_not_known",
            Self::ReplacementTooNarrow => "replacement_too_narrow",
        }
    }
}

/// Why a register operation did not complete.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorkRegisterError {
    /// A typed refusal. Nothing was written.
    #[error(transparent)]
    Refused(#[from] WorkRegisterRefusal),
    /// A WorkGraph error: malformed input or a store failure.
    #[error(transparent)]
    Graph(#[from] WorkGraphError),
}

/// A ruling as a reader of one responsibility finds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRulingRead {
    /// The ruling, as ruled.
    pub ruling: WorkRuling,
    /// For a ruling made on a responsibility this one was delegated under
    /// that affects this one's work: that responsibility. `None` for a
    /// ruling made on this responsibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited_from: Option<WorkResponsibilityId>,
}

/// One decision and the proposal it answers, as visible to this reader.
/// The grant records the source of the decider's authority at commit.
/// A participant's interpretation stays on its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct WorkDecisionTrace<'a> {
    /// The exact ruling requested, including its inheritance and recorded state.
    pub decision: &'a WorkRulingRead,
    /// True where the recorded ruling has lapsed at the time of this read.
    /// A lapsed ruling retains its original state for audit.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lapsed: bool,
    /// Only a uniquely linked proposal of this responsibility. Inherited
    /// rulings do not expose the parent responsibility's deliberations.
    pub proposal: Option<&'a WorkProposal>,
}

/// A piece of work delegated under a responsibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkDelegationRead {
    /// The child responsibility.
    pub responsibility: WorkResponsibilityId,
    /// Its work.
    pub work: WorkItemId,
    /// Who answers for it now.
    pub responsible: WorkOrderParty,
}

/// What a member the host seated on a responsibility reads of it before
/// it takes over: what its take-over must name, and nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkSuccessionRead {
    /// The responsibility that stands for the work.
    pub responsibility: WorkResponsibilityId,
    /// The piece of work.
    pub work: WorkItemId,
    /// The responsibility's version: the one a take-over names.
    pub version: u64,
}

/// What a party that takes part in a responsibility reads of it: the whole
/// of what stands, from the register alone.
///
/// A member that took the responsibility over reads exactly this: who took
/// part, what was delegated, every operative ruling with its exceptions,
/// and every superseded ruling with the one that replaced it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRegisterReadback {
    /// The responsibility, with its parties.
    pub responsibility: WorkResponsibility,
    /// The role the reader has in it.
    pub reader_role: WorkRegisterRole,
    /// The work delegated under it, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delegated: Vec<WorkDelegationRead>,
    /// The rulings that stand, oldest first: its own, and those of the
    /// responsibilities it was delegated under that affect its work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operative: Vec<WorkRulingRead>,
    /// The rulings a later ruling replaced, oldest first, each as it was
    /// ruled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded: Vec<WorkRulingRead>,
    /// Decisions past a host deadline at the time of this read. Their
    /// original records remain intact for historical citation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lapsed: Vec<WorkRulingRead>,
    /// Decisions the decider withdrew.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revoked: Vec<WorkRulingRead>,
    /// One-time decisions already used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spent: Vec<WorkRulingRead>,
    /// Decisions removed from active use but retained for audit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<WorkRulingRead>,
    /// The proposals, oldest first, with their answers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposals: Vec<WorkProposal>,
}

impl WorkRegisterReadback {
    /// The exact ruling visible in this snapshot, including inherited,
    /// rejected and superseded rulings. Returns `None` if the id is missing
    /// or appears more than once across the lists.
    ///
    /// This never follows a replacement. The recorded decider and grant
    /// describe the commit and confer no permission to act.
    pub fn ruling_by_id(&self, id: &WorkRulingId) -> Option<&WorkRulingRead> {
        let mut matches = self
            .operative
            .iter()
            .chain(&self.superseded)
            .chain(&self.lapsed)
            .chain(&self.revoked)
            .chain(&self.spent)
            .chain(&self.deleted)
            .filter(|row| &row.ruling.id == id);
        let ruling = matches.next()?;
        matches.next().is_none().then_some(ruling)
    }

    /// Trace the exact ruling and its local proposal in this snapshot.
    /// Missing or ambiguous rulings have no trace. An absent or inconsistent
    /// proposal leaves the recorded decision intact. This never follows a
    /// replacement, resolves another responsibility or grants authority.
    pub fn decision_trace_by_id(&self, id: &WorkRulingId) -> Option<WorkDecisionTrace<'_>> {
        let decision = self.ruling_by_id(id)?;
        let ruling = &decision.ruling;
        let mut candidates = self.proposals.iter().filter(|p| p.id == ruling.proposal);
        let proposal = candidates.next().filter(|p| {
            decision.inherited_from.is_none()
                && ruling.responsibility == self.responsibility.id
                && p.responsibility == ruling.responsibility
                && p.state == WorkProposalState::Ruled
                && p.ruling.as_ref() == Some(id)
                && candidates.next().is_none()
        });
        Some(WorkDecisionTrace {
            decision,
            lapsed: self.lapsed.iter().any(|row| &row.ruling.id == id),
            proposal,
        })
    }

    /// The operative rulings that explicitly affect `work` and name `topic`,
    /// in readback order. Each row keeps its exceptions and inheritance.
    /// A ruling can reject the action. An empty result grants no permission.
    ///
    /// This filters a snapshot. Read again through the authorized
    /// [register service](crate::WorkRegisterService::readback_for_work)
    /// before relying on it.
    pub fn operative_for_action(
        &self,
        work: &WorkItemId,
        topic: &WorkDecisionTopic,
    ) -> impl Iterator<Item = &WorkRulingRead> {
        self.operative.iter().filter(move |row| {
            row.ruling.affects.contains(work)
                && row
                    .ruling
                    .scope
                    .topics()
                    .any(|candidate| candidate == topic)
        })
    }

    /// The exceptions of the rulings that stand, each with its ruling.
    pub fn operative_exceptions(
        &self,
    ) -> impl Iterator<Item = (&WorkRulingId, &WorkRulingException)> {
        self.operative.iter().flat_map(|read| {
            read.ruling
                .exceptions
                .iter()
                .map(move |exception| (&read.ruling.id, exception))
        })
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn answer_and_ruling_digests_keep_v1_bytes_and_bind_optional_fields() {
    let id = WorkResponsibilityId::new("resp_1").unwrap();
    let proposal = WorkProposalId::new("proposal_1").unwrap();
    let caller = WorkOrderParty::local(WorkOwnerKey::principal("proposer").unwrap()).unwrap();
    let digest =
        |input: &WorkRegisterInput| input.digest("realm-a", &WorkNamespace::default(), &caller);
    let answer = WorkRegisterInput::answer(id.clone(), 3, proposal.clone(), "I agree.");
    let rule = WorkRegisterInput::rule(id, 4, proposal, WorkVerdict::Approved, "Check labels.");
    assert_eq!(
        digest(&answer),
        "v1:sha256:456f7c14adfb8022837b94f39f637060316f8b082d9cf546d997fa6a804b7b7f"
    );
    assert_eq!(
        digest(&rule),
        "v1:sha256:14f40dcd861747ac1612123ad0293a9e9c43c0fcb99958172826ecf9c3d7845a"
    );

    let mut fields = serde_json::json!({
        "quote": "Check café labels.",
        "strength": "request",
        "certainty": "medium",
        "duration": "once",
        "context": "For the Friday release."
    });
    let reading = serde_json::from_value::<WorkDecisionInterpretation>(fields.clone()).unwrap();
    assert_eq!(serde_json::to_value(&reading).unwrap(), fields);
    fields["verdict"] = "approved".into();
    assert!(serde_json::from_value::<WorkDecisionInterpretation>(fields).is_err());
    assert_eq!(
        digest(&answer.with_interpretation(reading)),
        "v1:sha256:3b0dd32d4dfe275c9f6ea1af549be592d2fffad3aaee8dd1a2720e367ca45a4d"
    );
    assert_eq!(
        digest(&rule.with_reason("Labels changed.")),
        "v1:sha256:106807d111592eefc77413d118f1d3072f60237a9a222b7690de3e71c2f461d4"
    );
}

#[test]
fn interpretation_and_reason_require_nonblank_text_within_byte_limits() {
    let id = WorkResponsibilityId::generated();
    let proposal = WorkProposalId::generated();
    let answer = WorkRegisterInput::answer(id.clone(), 3, proposal.clone(), "I agree.");
    let rule = WorkRegisterInput::rule(id, 4, proposal, WorkVerdict::Approved, "Check labels.");
    let reading = WorkDecisionInterpretation {
        quote: "é".repeat(WORK_REGISTER_STATEMENT_MAX_BYTES / 2),
        strength: WorkDecisionStrength::Uncertain,
        certainty: WorkDecisionCertainty::Low,
        duration: WorkDecisionDuration::Unspecified,
        context: "é".repeat(WORK_REGISTER_NOTE_MAX_BYTES / 2),
    };
    let check = |value| answer.clone().with_interpretation(value).validate();
    assert!(check(reading.clone()).is_ok());
    assert!(
        rule.clone()
            .with_reason(&reading.context)
            .validate()
            .is_ok()
    );
    for quote in [" \n".to_owned(), format!("{}x", reading.quote)] {
        assert!(
            check(WorkDecisionInterpretation {
                quote,
                ..reading.clone()
            })
            .is_err()
        );
    }
    for context in [" \n".to_owned(), format!("{}x", reading.context)] {
        assert!(rule.clone().with_reason(&context).validate().is_err());
        assert!(
            check(WorkDecisionInterpretation {
                context,
                ..reading.clone()
            })
            .is_err()
        );
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn proposal_digests_without_a_message_origin_keep_their_v1_bytes() {
    use meerkat_core::{
        InstructionActiveRef, InstructionContentDigest, InstructionKey, InstructionNamespace,
        InstructionRevision, SessionId,
    };

    let words = "Check café labels.";
    let proposal = WorkRegisterInput::propose(
        WorkResponsibilityId::new("resp_1").unwrap(),
        2,
        WorkDecisionScope::new([WorkDecisionTopic::new("release").unwrap()]).unwrap(),
        words,
    );
    let caller = WorkOrderParty::local(WorkOwnerKey::principal("proposer").unwrap()).unwrap();
    let namespace = WorkNamespace::default();
    let session = SessionId::from_uuid(Uuid::nil());
    let instruction = InstructionActiveRef {
        namespace: InstructionNamespace::new("app.example").unwrap(),
        key: InstructionKey::new("labels").unwrap(),
        revision: InstructionRevision::new(3).unwrap(),
        content_sha256: InstructionContentDigest::for_body(words),
        body_bytes: words.len() as u64,
    };
    assert_eq!(
        proposal.digest("realm-a", &namespace, &caller),
        "v1:sha256:9118257affa2cd4b377e50f945819c8510357bde9acfdf1ec2ad24609177800d"
    );
    assert_eq!(
        proposal.scoped_digest(
            "realm-a",
            &namespace,
            &caller,
            Some((&session, &instruction, None))
        ),
        "v1:sha256:70591b0b2bc2a5695e6c2a495912a038f4d30f2b966c0db1c2182c1be1e64be2"
    );
}
