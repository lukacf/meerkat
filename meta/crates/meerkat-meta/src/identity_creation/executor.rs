//! The executor seam: commit this normalized request under this consent, as
//! this requester, in this mob.
//!
//! [`IdentityChangeExecutor::commit`] is the one place an identity change
//! reaches Core's change path. It takes the normalized request
//! ([`IdentityRequest`]), the operation it commits as ([`OperationId`]), who
//! asks as the transport attributed it ([`ChangeRequester`]), the consent it
//! commits under ([`ChangeConsent`]: the host's rule, a decision's execution
//! permit, or imported consent) and the mob (Core's handle to it), and
//! answers the typed outcome. It decides no policy: which consent a request
//! gets is its caller's, from the host's rules, and a held decision is its
//! holder's.
//!
//! Before Core is called the seam refuses, for every requester:
//! - a requester that is not the one the request records
//!   (`invalid_request`, of no field);
//! - a member private to a person (`private_requester`);
//! - a change, other than an adoption, of an agent its host configures
//!   (`owner_read_only`).
//!
//! An archive and a removal have one more refusal, made last, right before
//! Core is called: of an agent whose session still owns mobs the agent
//! created (`owns_mobs`), since those mobs end with the session's archive,
//! and both changes retire the agent's member. The launch says which mobs a
//! session owns ([`OwnedMobs`]).
//!
//! The first implementation, [`CoreChangeExecutor`], commits every change
//! through Core's handle. An update reads the agent's record from Core and
//! commits its spec whole, with what the update names replaced; an adoption
//! commits the spec the agent's host configures now. Both ask the launch
//! what Core does not hold ([`AgentSpecs`]): the spec a host configures for
//! an agent, and which label keys its policy declares authority fields.
//!
//! After a commit the seam calls the instruction step it was given
//! ([`InstructionStep`]), twice: after an update that changed an agent's
//! instructions text, whose answer is the update's instruction outcome, and
//! after a removal, so what the step holds for the agent ends with it. An
//! archive calls nothing: an archived agent keeps what the step holds, so
//! its unarchive resumes on its current instructions.
//!
//! Beside the changes, the seam settles the preparation of an agent that
//! awaits it ([`IdentityChangeExecutor::settle_preparation`]): one call of
//! Core's settle, by the host's operator.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::SessionId;
use meerkat_mob::{
    AdoptionSource, CreatedIdentityObservation, IdentityAddressability, IdentityAdoption,
    IdentityChangeEntryOutcome, IdentityChangeOutcome, IdentityChangeReceipt,
    IdentityChangeRefusal, IdentityGrantRequest, IdentityNameHolder, IdentityOperation,
    IdentityPolicyOutcome, MobError, MobHandle, MobId, OwnedEdgeAdmission, OwnedIdentityEdge,
    StoreOwnedIdentityUpdate,
};

use crate::identity_first::{AgentAddressability, DurableAgentSpec};

use super::approval::{ApprovalPlan, PlannedOutcome};
use super::digest::Sha256Digest;
use super::operation::OperationId;
use super::outcome::{
    AgentChangeState, AgentOutcome, AgentSeat, IdentityOutcome, InstructionOutcome,
    InstructionsChanged,
};
use super::policy::PreparationRule;
use super::refusal::{
    IdentityRefusal, IdentityRefusalKind, NameTakenBy, NotAdoptableReason, RequestProblem,
};
use super::request::{
    EdgeBasis, IdentityRequest, RequestAction, Requester, UpdatedSpec, core_member_name,
    identity_name_of_member,
};
use super::tool_overrides::{row_tool_overrides, set_row_tool_overrides};

mod core_commit;
mod preparation;

pub(crate) use core_commit::row_spec;
pub use preparation::PreparationSettle;

/// The consent a change commits under, as Core's commit takes it: the
/// host's rule committed it without a decision (`Policy`, `allow` or
/// `notify`), a decision's execution permit (`Decided`: Core refuses a
/// permit that binds another operation or request, or is past its deadline),
/// or consent decided outside Meerkat, which only a host operator's import
/// carries (`Imported`).
pub use meerkat_mob::IdentityChangeConsentInput as ChangeConsent;

/// The consent the approval plan `plan` gives without a decision: `allow`
/// and `notify` commit at once. `None` for a plan that holds a decision: its
/// consent is the decision's execution permit.
pub fn consent_of_plan(plan: &ApprovalPlan) -> Option<ChangeConsent<'static>> {
    consent_of_outcome(&plan.outcome)
}

/// [`consent_of_plan`] by the plan's outcome alone: a change of an agent's
/// tools alone has a plan of another type, which names no change class.
pub(crate) fn consent_of_outcome(outcome: &PlannedOutcome) -> Option<ChangeConsent<'static>> {
    match outcome {
        PlannedOutcome::Allow => Some(ChangeConsent::Policy(IdentityPolicyOutcome::Allow)),
        PlannedOutcome::Notify { .. } => Some(ChangeConsent::Policy(IdentityPolicyOutcome::Notify)),
        PlannedOutcome::Review { .. } | PlannedOutcome::RequireApproval { .. } => None,
    }
}

/// How an agent requester's change is admitted by its ordinary spawn grant.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AgentAdmission {
    /// By the live grant of the session its tool call ran in, as the
    /// dispatch that carries the call names it, never a value from the
    /// call's arguments.
    Session(SessionId),
    /// From the recorded requester identity: a change that waited for its
    /// decision, or is carried out after a restart. It reads no session and
    /// wakes nothing.
    Recorded,
}

/// Who asks for a change, as the transport attributed it: what the seam
/// commits "as". The request records the same requester
/// ([`Self::recorded`]); what is here besides is what only the transport
/// knows.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChangeRequester {
    /// A member agent of the mob.
    Agent {
        /// Its identity.
        identity: String,
        /// How its grant is read.
        admission: AgentAdmission,
        /// Whether it is a member private to a person. Such a member asks
        /// for no change: the seam refuses it `private_requester`.
        private: bool,
    },
    /// The host, on one of its surfaces.
    Host {
        /// The surface (`console` for the console).
        surface: String,
        /// Whether the caller is the host's operator: only an operator's
        /// change commits under imported consent. The console never is.
        operator: bool,
    },
    /// An authenticated human, through a host surface.
    Human {
        /// The human's principal key.
        principal: String,
    },
}

impl ChangeRequester {
    /// The member agent `identity`, by the session its tool call ran in.
    pub fn agent_session(identity: impl Into<String>, session: SessionId) -> Self {
        Self::Agent {
            identity: identity.into(),
            admission: AgentAdmission::Session(session),
            private: false,
        }
    }

    /// The member agent `identity`, by its recorded identity.
    pub fn agent_recorded(identity: impl Into<String>) -> Self {
        Self::Agent {
            identity: identity.into(),
            admission: AgentAdmission::Recorded,
            private: false,
        }
    }

    /// The host on `surface`, not its operator.
    pub fn host(surface: impl Into<String>) -> Self {
        Self::Host {
            surface: surface.into(),
            operator: false,
        }
    }

    /// The host's operator on `surface`.
    pub fn host_operator(surface: impl Into<String>) -> Self {
        Self::Host {
            surface: surface.into(),
            operator: true,
        }
    }

    /// The authenticated human `principal`.
    pub fn human(principal: impl Into<String>) -> Self {
        Self::Human {
            principal: principal.into(),
        }
    }

    /// The refusal of an agent's call that its surface attributed to
    /// another agent than the member of the session the call ran in, or
    /// that ran in a session no member of `mob` holds: `invalid_request`,
    /// naming no field (a defect of the surface). The policy judges the
    /// attributed identity, and Core reads the grant of the session's
    /// member and records that member as the requester, so the two are
    /// one agent; a session no member holds stands for no agent at all,
    /// and a change held for a person would later be carried out by the
    /// attributed identity's recorded grant, which reads no session.
    /// `None` for a call that is its session's member's, for an agent
    /// admitted by its recorded identity, and for the host and a human.
    /// The family asks it when it admits a change, a plan or a withdrawal,
    /// before anything is held, and the seam asks it again before Core is
    /// asked for a grant.
    pub(crate) async fn refused_by_its_session(&self, mob: &MobHandle) -> Option<IdentityRefusal> {
        let Self::Agent {
            identity,
            admission: AgentAdmission::Session(session),
            ..
        } = self
        else {
            return None;
        };
        match mob.member_of_session(session).await {
            Some((member, _)) if core_member_name(identity).as_ref() == Some(&member) => None,
            _ => Some(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Conflicting,
            })),
        }
    }

    /// This requester, marked a member private to a person when `private`
    /// (an agent requester only; the host and a human are no members).
    #[must_use]
    pub fn private_to_a_person(mut self, private: bool) -> Self {
        if let Self::Agent {
            private: recorded, ..
        } = &mut self
        {
            *recorded = private;
        }
        self
    }

    /// The requester as a request records it.
    pub fn recorded(&self) -> Requester {
        match self {
            Self::Agent { identity, .. } => Requester::Agent {
                identity: identity.clone(),
            },
            Self::Host { surface, .. } => Requester::Host {
                surface: surface.clone(),
            },
            Self::Human { principal } => Requester::Human {
                principal: principal.clone(),
            },
        }
    }

    /// Whether the requester is a member private to a person.
    pub fn is_private_member(&self) -> bool {
        matches!(self, Self::Agent { private: true, .. })
    }
}

/// One commit through the seam: the normalized request, the operation it
/// commits as, who asks, the consent, and the mob.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct ChangeCommit<'a> {
    /// The mob: Core's handle to it.
    pub mob: &'a MobHandle,
    /// The operation the change commits as ([`OperationId::for_request`]).
    pub operation_id: &'a OperationId,
    /// Who asks.
    pub requester: &'a ChangeRequester,
    /// The consent the change commits under.
    pub consent: ChangeConsent<'a>,
    /// The normalized request. Its digest is the operation's request
    /// digest, which a decision's permit binds.
    pub request: &'a IdentityRequest,
    /// Whether the agent the request changes is one its host configures: a
    /// run-time change of it, other than its adoption, is refused
    /// `owner_read_only` before Core is called. Never set for a create.
    pub configured_target: bool,
    /// How the host prepares an agent of each profile before its first use,
    /// by profile, from its policy (`IdentityCreationPolicy::preparations`).
    /// A create commits each agent with its profile's mode: an agent of a
    /// profile the host prepares is committed pending its preparation, has
    /// no member and is not usable until the host settles it, and the
    /// create answers `pending_preparation`. `None`, and a profile the map
    /// lacks, prepare nothing.
    pub preparations: Option<&'a BTreeMap<String, PreparationRule>>,
}

impl std::fmt::Debug for ChangeCommit<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ChangeCommit")
            .field("mob", &self.mob.mob_id())
            .field("operation_id", &self.operation_id)
            .field("requester", &self.requester)
            .field("consent", &self.consent)
            .field("request", &self.request)
            .field("configured_target", &self.configured_target)
            .field("preparations", &self.preparations)
            .finish()
    }
}

impl<'a> ChangeCommit<'a> {
    /// The commit of `request` as `operation_id`, by `requester`, under
    /// `consent`, in `mob`, of an agent its host does not configure.
    pub fn new(
        mob: &'a MobHandle,
        operation_id: &'a OperationId,
        requester: &'a ChangeRequester,
        consent: ChangeConsent<'a>,
        request: &'a IdentityRequest,
    ) -> Self {
        Self {
            mob,
            operation_id,
            requester,
            consent,
            request,
            configured_target: false,
            preparations: None,
        }
    }

    /// This commit, with how the host prepares an agent of each profile
    /// before its first use (`IdentityCreationPolicy::preparations`).
    #[must_use]
    pub fn with_preparations(
        mut self,
        preparations: &'a BTreeMap<String, PreparationRule>,
    ) -> Self {
        self.preparations = Some(preparations);
        self
    }

    /// This commit, of an agent its host configures when `configured`.
    #[must_use]
    pub fn of_configured_target(mut self, configured: bool) -> Self {
        self.configured_target = configured;
        self
    }
}

/// What the seam answers: the typed outcome, and whether the operation
/// had committed before (a replay writes nothing again).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChangeCommitted {
    /// The typed outcome.
    pub outcome: IdentityOutcome,
    /// Whether the operation committed before with the same request: Core
    /// answered its receipt and wrote nothing.
    pub replayed: bool,
}

impl ChangeCommitted {
    /// A change that committed now, or before when `replayed`.
    pub fn new(outcome: IdentityOutcome, replayed: bool) -> Self {
        Self { outcome, replayed }
    }

    /// A refused change: nothing was written.
    pub fn refused(refusal: IdentityRefusal) -> Self {
        Self::new(IdentityOutcome::Refused(refusal), false)
    }
}

/// A commit that ended with no typed outcome: the change may or may not
/// have committed. The same operation asked again replays it or commits it
/// once, so a caller that holds a decision's permit does not settle it on
/// this error.
#[derive(Debug)]
#[non_exhaustive]
pub enum ExecutorError {
    /// Core failed in a way that is no refusal.
    Core(Box<MobError>),
    /// The normalized request has no digest: it cannot be written as JSON.
    Request(serde_json::Error),
    /// Core's receipt names an entry outcome the family's changes do not
    /// have.
    UnexpectedOutcome(String),
}

impl std::fmt::Display for ExecutorError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Core(error) => {
                write!(
                    formatter,
                    "Core could not complete the identity change: {error}"
                )
            }
            Self::Request(error) => {
                write!(
                    formatter,
                    "the identity request cannot be digested: {error}"
                )
            }
            Self::UnexpectedOutcome(outcome) => write!(
                formatter,
                "Core answered an identity change with an outcome it cannot have: {outcome}"
            ),
        }
    }
}

impl std::error::Error for ExecutorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Core(error) => Some(error.as_ref()),
            Self::Request(error) => Some(error),
            Self::UnexpectedOutcome(_) => None,
        }
    }
}

/// What follows a committed change for an agent's instructions: the step
/// the seam calls after its commit. The store commit stands whatever the
/// step answers. The executor is given one
/// ([`CoreChangeExecutor::with_instruction_step`]); without one, an
/// update's outcome says nothing of its instructions change.
#[async_trait]
pub trait InstructionStep: Send + Sync {
    /// After the commit of an update that changed an agent's instructions
    /// text, in `mob`: bring the change to the agent, and answer what
    /// became of it. `change` names the agent, the text before and the
    /// text now.
    async fn after_update(
        &self,
        mob: &MobHandle,
        change: &InstructionsChanged,
    ) -> InstructionOutcome;

    /// After the commit of a removal of `identity`, in `mob`: end what the
    /// step holds for the agent. Called again for a replay of the removal,
    /// and never for an archive.
    async fn after_removal(&self, mob: &MobHandle, identity: &str);
}

/// The executor seam.
#[async_trait]
pub trait IdentityChangeExecutor: Send + Sync {
    /// Commit `commit.request` under `commit.consent`, as
    /// `commit.requester`, in `commit.mob`. A typed refusal is an outcome,
    /// with nothing written; an error is a commit that ended with no
    /// outcome ([`ExecutorError`]).
    async fn commit(&self, commit: ChangeCommit<'_>) -> Result<ChangeCommitted, ExecutorError>;

    /// Settle the preparation of the agent `settle.name` in `settle.mob`,
    /// as `settle.requester`: the agent, committed pending its preparation,
    /// is seated. Only the host's operator settles one (`change_denied`
    /// otherwise). A typed refusal is an outcome, with nothing written; an
    /// error is a settle that ended with no outcome. An executor that
    /// reaches no settle refuses it `unsupported`.
    async fn settle_preparation(
        &self,
        _settle: PreparationSettle<'_>,
    ) -> Result<ChangeCommitted, ExecutorError> {
        Ok(ChangeCommitted::refused(IdentityRefusal::new(
            IdentityRefusalKind::Unsupported {
                feature: "the settle of an agent's preparation".to_owned(),
            },
        )))
    }
}

/// What the seam asks its launch about the agents of the mob, beside what
/// Core holds: the spec an agent's host configures for it now, and which
/// label keys the launch's policy declares authority fields. The family's
/// implementation gives it ([`CoreChangeExecutor::with_agent_specs`]).
#[async_trait]
pub trait AgentSpecs: Send + Sync {
    /// The spec the host configures for the agent `name` of `mob` now;
    /// `None` when it configures no agent of that name.
    async fn configured_spec(&self, mob: &MobHandle, name: &str) -> Option<DurableAgentSpec>;

    /// Whether the label key `key` is an authority field of the launch's
    /// policy.
    fn is_authority_field(&self, key: &str) -> bool;

    /// Whether the launch's answer on agent memory for `profile` of the
    /// mob of `definition` is a bound: the host said no agent memory for
    /// the profile, or the profile is bound by reference and the host gave
    /// no answer. The write of an agent's row then takes no memory enable.
    /// A launch that says nothing of it bounds no profile.
    fn memory_bound(&self, definition: &meerkat_mob::MobDefinition, profile: &str) -> bool {
        let _ = (definition, profile);
        false
    }
}

/// What the seam asks its launch about the mobs an agent's session owns:
/// the mobs that end with the session's archive. An agent creates such a
/// mob with its own `mob_create`. An archive and a removal of the agent
/// both retire its member, which archives the session; at the host's next
/// start after that the mob is removed with its store, and an unarchive
/// does not bring it back. The seam refuses the archive and the removal of
/// an agent whose session owns one (`owns_mobs`), before Core is called.
/// The family's implementation gives it
/// ([`CoreChangeExecutor::with_owned_mobs`]); it answers from where the
/// mobs' owners are recorded and keeps nothing of its own.
#[async_trait]
pub trait OwnedMobs: Send + Sync {
    /// The mobs whose owner is the session `session` and that end with its
    /// archive: none for a session that owns none. Whether the session's
    /// agent can still destroy such a mob is not asked: a mob it can no
    /// longer manage counts all the same. The mob an agent's delegated
    /// helpers run in is not one of them: no agent tool destroys it, and it
    /// is made again when the agent next delegates. An error when the
    /// launch cannot say which mobs it hosts: the change is then not made.
    async fn ending_with_archive_of(&self, session: &SessionId) -> Result<Vec<MobId>, MobError>;

    /// What the launch read of the mobs the session `session` owns
    /// ([`OwnedMobsRead`]): the mobs [`Self::ending_with_archive_of`]
    /// answers that the session's agent can be told to destroy, and beside
    /// them the mobs that stand in the way of the change and that a destroy
    /// by the agent does not settle: the session's own mobs whose store is
    /// quarantined, and the mobs the launch knows whose owner it could not
    /// read, each with the cause. Such a mob is, or may be, the session's,
    /// so the seam does not make the change while there is one, and its
    /// answer names them. The seam asks this.
    ///
    /// A launch reads every mob it knows, also one it has not loaded, and
    /// loads none for the question. As provided, the read is
    /// [`Self::ending_with_archive_of`] with no mob left unread and none
    /// quarantined: a launch that implements only that method answers its
    /// error for a mob it cannot read.
    async fn read_ending_with_archive_of(
        &self,
        session: &SessionId,
    ) -> Result<OwnedMobsRead, MobError> {
        self.ending_with_archive_of(session)
            .await
            .map(OwnedMobsRead::all_read)
    }
}

/// What a launch read of the mobs an agent's session owns
/// ([`OwnedMobs::read_ending_with_archive_of`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnedMobsRead {
    /// The mobs whose owner is the session and that end with its archive,
    /// apart from the quarantined ones.
    pub ending_with_archive: Vec<MobId>,
    /// The mobs the launch knows whose owner it could not read: each may be
    /// the session's.
    pub not_known: Vec<OwnedMobNotKnown>,
    /// The mobs whose owner is the session and that end with its archive,
    /// whose store is quarantined, each with the class of its quarantine.
    /// The agent's own mob tools are answered the quarantine for such a
    /// mob, its destroy included, with one exception: a call of the agent's
    /// that names a mob whose store only could not serve
    /// (`store_unavailable`) has the store's restore tried again first. The
    /// seam tells the two apart ([`OwnedMobQuarantined::class`]): it tells
    /// the agent to destroy a mob of the second kind, and never one of the
    /// first.
    pub quarantined: Vec<OwnedMobQuarantined>,
}

impl OwnedMobsRead {
    /// A read that found `ending_with_archive` and could not read the owner
    /// of `not_known`.
    pub fn new(ending_with_archive: Vec<MobId>, not_known: Vec<OwnedMobNotKnown>) -> Self {
        Self {
            ending_with_archive,
            not_known,
            quarantined: Vec::new(),
        }
    }

    /// A read that read the owner of every mob the launch knows.
    pub fn all_read(ending_with_archive: Vec<MobId>) -> Self {
        Self::new(ending_with_archive, Vec::new())
    }

    /// This read, with `quarantined` as the session's own mobs whose store
    /// is quarantined.
    #[must_use]
    pub fn with_quarantined(mut self, quarantined: Vec<OwnedMobQuarantined>) -> Self {
        self.quarantined = quarantined;
        self
    }
}

/// One mob of an agent's session whose store is quarantined.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnedMobQuarantined {
    /// The mob.
    pub mob: MobId,
    /// The class of its quarantine. The restore of a store that only could
    /// not serve (`store_unavailable`) is tried again by a call of the
    /// agent's own that names the mob, a destroy included; any other class
    /// stays, for every caller, until an operator resolves the quarantine.
    pub class: meerkat_mob::MobQuarantineClass,
}

impl OwnedMobQuarantined {
    /// The session's own mob `mob`, whose store is quarantined as `class`.
    pub fn new(mob: MobId, class: meerkat_mob::MobQuarantineClass) -> Self {
        Self { mob, class }
    }
}

/// One mob a launch knows whose owner it could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnedMobNotKnown {
    /// The mob.
    pub mob: MobId,
    /// Why its owner could not be read.
    pub cause: OwnedMobNotKnownCause,
}

impl OwnedMobNotKnown {
    /// The mob `mob`, whose owner could not be read for `cause`.
    pub fn new(mob: MobId, cause: OwnedMobNotKnownCause) -> Self {
        Self { mob, cause }
    }
}

/// Why a launch could not read the owner of a mob it knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OwnedMobNotKnownCause {
    /// This session's create has yet to publish its mob or fail.
    Creating,
    /// The mob's store is quarantined and its owner could not be read from
    /// it. `class` is the quarantine's. A store that could not serve a read
    /// (`store_unavailable`) is tried again by the launch; any other class
    /// stays until an operator resolves the quarantine.
    Quarantined {
        class: meerkat_mob::MobQuarantineClass,
    },
    /// The mob's store is not one this build reads. It stays so until an
    /// operator replaces the file or the build.
    ForeignSchema,
    /// The mob's store could not be read now. The same request may pass
    /// when it is asked again; an operator looks at the store when it does
    /// not.
    ReadFailed,
}

/// Why a mob stands in the way of an archive or a removal without the
/// agent's own destroy settling it: its owner could not be read, or it is
/// the agent's own and its store is quarantined for a class the agent's own
/// call does not get past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InTheWay {
    /// The mob's owner could not be read.
    NotKnown(OwnedMobNotKnownCause),
    /// The mob is the agent's own, and its store is quarantined for a class
    /// that stays until an operator resolves it.
    OwnQuarantined(meerkat_mob::MobQuarantineClass),
}

impl InTheWay {
    /// The cause, as the refusal's sentence says it of one mob.
    fn of_one(self) -> String {
        match self {
            Self::NotKnown(OwnedMobNotKnownCause::Quarantined { class }) => {
                format!("its store is quarantined: {class}")
            }
            Self::NotKnown(OwnedMobNotKnownCause::ForeignSchema) => {
                "its store is not one this build reads".to_owned()
            }
            Self::NotKnown(OwnedMobNotKnownCause::Creating) => {
                "its creation is still in progress".to_owned()
            }
            Self::NotKnown(OwnedMobNotKnownCause::ReadFailed) => {
                "its store could not be read".to_owned()
            }
            Self::OwnQuarantined(class) => {
                format!("the agent's own, its store quarantined: {class}")
            }
        }
    }

    /// Whether the cause stays until an operator resolves it: asking the
    /// same request again does not help before that. An owner that could
    /// not be read is read again by every ask, from the store's file and
    /// whatever the store's quarantine: a store that only could not serve
    /// (`store_unavailable`) and a read that failed can pass so, without an
    /// operator. A store that is unreadable or refused, and one this build
    /// does not read, cannot. The agent's own mob is in the way only for a
    /// class that stays ([`judgement_of`]).
    fn needs_an_operator(self) -> bool {
        match self {
            Self::NotKnown(OwnedMobNotKnownCause::Quarantined { class }) => !class.is_retryable(),
            Self::NotKnown(OwnedMobNotKnownCause::ForeignSchema) | Self::OwnQuarantined(_) => true,
            Self::NotKnown(OwnedMobNotKnownCause::Creating | OwnedMobNotKnownCause::ReadFailed) => {
                false
            }
        }
    }
}

/// How many of the mobs in the way of a change the refusal names; the rest
/// are counted.
const NOT_KNOWN_MOBS_NAMED: usize = 5;

/// The refusal of an archive or a removal of the agent `member` of `mob`,
/// asked by `requester`, while the session its member runs on owns mobs
/// (`owned`): `owns_mobs`, about `name`, with how many they are. The mobs
/// are named to the host and to a person, and not to an agent that asks:
/// they are another agent's. An agent that asks is told no count and no
/// cause either of the mobs that could not be read or reached, and by an
/// `owns_mobs` not that there are any
/// ([`IdentityRefusal::without_mob_list`]). `None` for an
/// agent no member is seated for
/// (an archived one, one that waits for its host) and for one whose session
/// owns no such mob: the change is Core's to answer.
///
/// The answer is of the moment it is read. A create for this session
/// already holding its id can leave the answer unsettled until publication
/// or failure. A create admitted after the read, in a run still going when
/// the change commits, is not seen and ends as the mobs of any archived
/// session do.
///
/// A launch may know mobs that stand in the way of the change and that a
/// destroy by the agent does not settle: mobs whose owner it could not
/// read, any of which may be the session's, and the session's own mobs
/// whose store is quarantined for a class the agent's own call does not get
/// past. When the session owns a mob the agent can destroy, the answer is
/// still `owns_mobs`, of those mobs: one is enough to refuse, and the
/// caller can act on it. Its sentence then adds what the list does not cover
/// ([`InTheWaySaid`]). When the session owns no such mob, the answer is the
/// refusal of what stands in the way ([`owned_mobs_not_settled`]): the
/// change is never made on a read that left a mob out, and the agent is
/// never told to destroy a mob it cannot reach ([`judgement_of`]).
pub(crate) async fn refused_while_owning_mobs(
    owned: &dyn OwnedMobs,
    mob: &MobHandle,
    requester: &ChangeRequester,
    member: &meerkat_mob::AgentIdentity,
) -> Result<Option<IdentityRefusal>, MobError> {
    Ok(
        match judged_by_owned_mobs(owned, mob, requester, member).await? {
            OwnedMobsJudgement::Owns(refusal) | OwnedMobsJudgement::NotSettled(refusal) => {
                Some(refusal)
            }
            OwnedMobsJudgement::OwnsNone => None,
        },
    )
}

/// What the mobs an agent's session owns say of its archive or removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OwnedMobsJudgement {
    /// The agent is not seated, or its session owns no mob that ends with
    /// its archive, and the launch read the owner of every mob it knows.
    OwnsNone,
    /// The session owns mobs its agent can destroy: `owns_mobs`.
    Owns(IdentityRefusal),
    /// The session owns no mob its agent can destroy, and mobs stand in the
    /// way that a destroy by the agent does not settle
    /// ([`owned_mobs_not_settled`]).
    NotSettled(IdentityRefusal),
}

impl OwnedMobsJudgement {
    /// The judgement as `requester` is answered it: an agent that asks is
    /// given no mob's name, and no count and no cause of the mobs that
    /// could not be read or reached
    /// ([`IdentityRefusal::without_mob_list`]).
    fn shown_to(self, requester: &ChangeRequester) -> Self {
        let shown = |refusal: IdentityRefusal| match requester {
            ChangeRequester::Agent { .. } => refusal.without_mob_list(),
            _ => refusal,
        };
        match self {
            Self::OwnsNone => Self::OwnsNone,
            Self::Owns(refusal) => Self::Owns(shown(refusal)),
            Self::NotSettled(refusal) => Self::NotSettled(shown(refusal)),
        }
    }
}

/// [`refused_while_owning_mobs`], telling a session that owns a mob its
/// agent can destroy from one that owns none while other mobs stand in the
/// way.
async fn judged_by_owned_mobs(
    owned: &dyn OwnedMobs,
    mob: &MobHandle,
    requester: &ChangeRequester,
    member: &meerkat_mob::AgentIdentity,
) -> Result<OwnedMobsJudgement, MobError> {
    use meerkat_mob::{EntryStanding, IdentityEntryRead};

    let session = match mob.identity_entry(member)? {
        IdentityEntryRead::Entry(view) => match view.standing {
            EntryStanding::Seated(seated) | EntryStanding::Retiring(seated) => seated.session_id,
            _ => None,
        },
        _ => None,
    };
    let Some(session) = session else {
        return Ok(OwnedMobsJudgement::OwnsNone);
    };
    let read = owned.read_ending_with_archive_of(&session).await?;
    Ok(judgement_of(read).shown_to(requester))
}

/// What `read`, of the mobs an agent's session owns, says of the agent's
/// archive or removal, as a caller that is given lists is answered it.
///
/// The mobs the agent can be told to destroy are the session's mobs that
/// end with its archive and are served or can be: the ones that are not
/// quarantined, and the ones whose store only could not serve
/// (`store_unavailable`), whose restore the agent's own destroy tries again
/// before it answers. They are the `count` and the `mobs` of `owns_mobs`.
/// The destroy asks for that restore only while the agent still holds
/// authority over the mob. An agent that lost it (a profile without the mob
/// tools, a right to create mobs taken away, a mob a host created for its
/// session) cannot destroy a mob of its session that is served either: the
/// mob counts all the same, as every mob of the session does whether or not
/// the agent can still manage it, and the ways out are the host's.
/// A mob of the session's whose store is quarantined for any other class is
/// answered that quarantine whatever the agent calls: it is never among the
/// mobs the agent is told to destroy, and stands in the way as a cause an
/// operator resolves.
pub(crate) fn judgement_of(read: OwnedMobsRead) -> OwnedMobsJudgement {
    let (tried_again, out_of_reach): (Vec<OwnedMobQuarantined>, Vec<OwnedMobQuarantined>) = read
        .quarantined
        .into_iter()
        .partition(|own| own.class.is_retryable());
    let mut mobs: Vec<String> = read
        .ending_with_archive
        .iter()
        .chain(tried_again.iter().map(|own| &own.mob))
        .map(ToString::to_string)
        .collect();
    if mobs.is_empty() {
        return match owned_mobs_not_settled(&read.not_known, &out_of_reach) {
            None => OwnedMobsJudgement::OwnsNone,
            Some(refusal) => OwnedMobsJudgement::NotSettled(refusal),
        };
    }
    mobs.sort();
    mobs.dedup();
    let refusal = IdentityRefusal::new(IdentityRefusalKind::OwnsMobs {
        count: mobs.len() as u64,
        mobs: Some(mobs),
    })
    .at("name");
    OwnedMobsJudgement::Owns(match InTheWaySaid::of(&read.not_known, &out_of_reach) {
        None => refusal,
        // One mob the agent can destroy is enough to refuse. What stands in
        // the way beside it is said too: the list, and the count, are of
        // the mobs the agent can destroy, and a cause among the others
        // that stays until an operator resolves it is said as that.
        Some(in_the_way) => {
            let said = refusal.detail();
            let others = in_the_way.others();
            let operator = if in_the_way.needs_an_operator {
                format!(
                    " An operator must resolve {} before the request can pass.",
                    what_an_operator_resolves()
                )
            } else {
                String::new()
            };
            // "Does not cover", not "leaves out": a mob whose owner could
            // not be read may be nobody's of this session. A caller that is
            // not given lists reads none of this sentence: its `owns_mobs`
            // is the same whatever stands in the way beside the mobs the
            // agent can destroy ([`IdentityRefusal::without_mob_list`]).
            refusal.with_detail(format!(
                "{said} The list does not cover {others} that could not be read or \
                 reached: {}.{operator}",
                in_the_way.named
            ))
        }
    })
}

/// How a refusal says the mobs that stand in the way of a change without
/// the agent's own destroy settling them, to a caller that is given lists:
/// by name, each with its cause. A caller that is not given lists is told
/// none of it. No sentence holds where the host keeps a store.
struct InTheWaySaid {
    /// How many mobs they are.
    mobs: usize,
    /// Each mob with its cause, in mob order: the first
    /// [`NOT_KNOWN_MOBS_NAMED`] of them, and how many more there are.
    named: String,
    /// Whether a cause among them stays until an operator resolves it.
    needs_an_operator: bool,
}

impl InTheWaySaid {
    /// What is said of the mobs whose owner could not be read (`not_known`)
    /// and of the agent's own mobs whose store is quarantined
    /// (`quarantined`): `None` when there is none of either.
    fn of(not_known: &[OwnedMobNotKnown], quarantined: &[OwnedMobQuarantined]) -> Option<Self> {
        let mut in_the_way: Vec<(&MobId, InTheWay)> = not_known
            .iter()
            .map(|unread| (&unread.mob, InTheWay::NotKnown(unread.cause)))
            .chain(
                quarantined
                    .iter()
                    .map(|own| (&own.mob, InTheWay::OwnQuarantined(own.class))),
            )
            .collect();
        if in_the_way.is_empty() {
            return None;
        }
        in_the_way.sort_by(|left, right| left.0.cmp(right.0));
        let named = in_the_way
            .iter()
            .take(NOT_KNOWN_MOBS_NAMED)
            .map(|(mob, cause)| format!("the mob `{mob}` ({})", cause.of_one()))
            .collect::<Vec<_>>()
            .join("; ");
        let more = in_the_way.len().saturating_sub(NOT_KNOWN_MOBS_NAMED);
        let named = if more == 0 {
            named
        } else {
            format!("{named}; and {more} more")
        };
        Some(Self {
            mobs: in_the_way.len(),
            named,
            needs_an_operator: in_the_way
                .iter()
                .any(|(_, cause)| cause.needs_an_operator()),
        })
    }

    /// The mobs in the way, as a count beside the mobs the agent can
    /// destroy.
    fn others(&self) -> String {
        match self.mobs {
            1 => "1 other mob".to_owned(),
            mobs => format!("{mobs} other mobs"),
        }
    }
}

/// The refusal of an archive or a removal while mobs stand in the way that
/// a destroy by the agent does not settle, and the agent's session owns no
/// mob the agent can destroy: the mobs whose owner could not be read
/// (`not_known`), any of which may be the agent's, and the agent's own mobs
/// whose store is quarantined for a class that stays (`quarantined`), which
/// are out of its reach.
/// `None` when there is none of either. The change is not made
/// (`admission_unsettled`, correlation [`OWNED_MOBS_UNREAD`]). Its sentence
/// names each mob with the cause, the first [`NOT_KNOWN_MOBS_NAMED`] of
/// them, and says whether the same request can pass when it is asked again
/// or an operator must resolve the named stores first. The typed
/// `retryable` says the same: it is false when a cause among them stays
/// until an operator resolves it
/// ([`IdentityRefusal::needing_an_operator`]), and true when each of them
/// can pass by itself. A caller that is not given lists is told no mob, no
/// count and no cause: only that the change was not made, and, as
/// `retryable` says, whether to ask again or that an operator must act
/// ([`IdentityRefusal::without_mob_list`]). No sentence holds where the
/// host keeps a store.
pub(crate) fn owned_mobs_not_settled(
    not_known: &[OwnedMobNotKnown],
    quarantined: &[OwnedMobQuarantined],
) -> Option<IdentityRefusal> {
    const NOT_SETTLED: &str = "The mobs the agent owns could not all be read or reached, so the \
                               agent was not archived or removed: nothing was changed.";
    const ASK_AGAIN: &str = "Ask the same request again later; if it is refused so again, an \
                             operator must look at the stores.";
    let in_the_way = InTheWaySaid::of(not_known, quarantined)?;
    let (next, unlisted_next) = if in_the_way.needs_an_operator {
        (
            format!(
                "An operator must resolve {} before the request can pass: asking it again does \
                 not help until then.",
                what_an_operator_resolves()
            ),
            "An operator must act before the request can pass: asking it again does not help \
             until then.",
        )
    } else {
        (ASK_AGAIN.to_owned(), ASK_AGAIN)
    };
    let refusal = IdentityRefusal::new(IdentityRefusalKind::AdmissionUnsettled {
        correlation: OWNED_MOBS_UNREAD.to_owned(),
    })
    .with_detail(format!(
        "{NOT_SETTLED} In the way: {}. {next}",
        in_the_way.named
    ))
    .with_unlisted_detail(format!("{NOT_SETTLED} {unlisted_next}"));
    Some(if in_the_way.needs_an_operator {
        refusal.needing_an_operator()
    } else {
        refusal
    })
}

/// What an operator must resolve among the mobs in the way of a change, as
/// the refusals say it: the stores whose cause stays, and no store that can
/// pass by itself. A store quarantined because it only could not serve is
/// the one quarantine a restore tries again
/// ([`meerkat_mob::MobQuarantineClass::is_retryable`]); the sentence names
/// it as the one an operator need not resolve.
fn what_an_operator_resolves() -> String {
    format!(
        "the stores whose quarantine is other than {} and the stores this build does not read",
        meerkat_mob::MobQuarantineClass::StoreUnavailable
    )
}

/// The correlation of the `admission_unsettled` that answers an archive or
/// a removal while the launch cannot say which mobs it hosts.
pub(crate) const OWNED_MOBS_UNREAD: &str = "owned_mobs";

/// The refusal of an archive or a removal while the launch cannot say which
/// mobs it hosts: the change is not made, and the same request may be asked
/// again (`admission_unsettled`, retryable). Its sentence is the same for
/// every caller: the launch's own error can say where the host keeps its
/// mobs, so it goes to the host's log and to no answer.
pub(crate) fn owned_mobs_unread(error: &MobError) -> IdentityRefusal {
    tracing::error!(
        %error,
        "the mobs an agent owns could not be read: its archive or removal was not made"
    );
    IdentityRefusal::new(IdentityRefusalKind::AdmissionUnsettled {
        correlation: OWNED_MOBS_UNREAD.to_owned(),
    })
    .with_detail(
        "Which mobs the agent owns could not be read just now, so the agent was not archived or \
         removed: nothing was changed. Ask the same request again later.",
    )
}

/// The refusal an agent requester's grant answers a change of `member` as a
/// whole that `request` asks as `operation_id` in `mob`: what the seam
/// answers before it asks which mobs the agent owns. The family asks it
/// first, so that an agent whose grant does not admit the change is
/// answered by its grant and told nothing of the mobs. `None` when the
/// grant admits the change, and for the host and a person.
pub(crate) async fn whole_change_grant_refusal(
    mob: &MobHandle,
    operation_id: &OperationId,
    requester: &ChangeRequester,
    request: &IdentityRequest,
    member: &meerkat_mob::AgentIdentity,
) -> Result<Option<IdentityRefusal>, ExecutorError> {
    let digest = request.request_digest().map_err(ExecutorError::Request)?;
    let operation = IdentityOperation::new(operation_id.as_str(), digest.as_str());
    core_commit::whole_change_grant_refusal(mob, requester, &operation, member).await
}

/// The gate one write of an agent's record is handed to Core under: the
/// launch's gate `launch`, no wider than the write needs. A write that
/// leaves the record's tool choice as it is (`before`, `None` for a record
/// the write makes; `after`, the choice the write leaves) goes under the
/// closed gate; one that changes the single tools alone under the gate
/// for single tools; one that changes a family under the launch's own.
/// A launch whose gate is closed hands Core the closed gate for every
/// write. So Core refuses a write the family's judgment did not foresee,
/// whatever the launch's gate lets through at most.
pub(super) fn gate_for_write(
    launch: meerkat_mob::IdentityToolChoiceGate,
    before: Option<&meerkat_mob::IdentityToolOverrides>,
    after: &meerkat_mob::IdentityToolOverrides,
) -> meerkat_mob::IdentityToolChoiceGate {
    use meerkat_mob::IdentityToolChoiceGate as Gate;
    if launch.is_closed() || Gate::closed().admits(before, after) {
        Gate::closed()
    } else if Gate::single_tools().admits(before, after) {
        Gate::single_tools()
    } else {
        launch
    }
}

/// [`gate_for_write`] for the records one create makes, each with the
/// choice it is made with: the widest gate any of them needs.
pub(super) fn gate_for_created<'a>(
    launch: meerkat_mob::IdentityToolChoiceGate,
    created: impl IntoIterator<Item = &'a meerkat_mob::IdentityToolOverrides>,
) -> meerkat_mob::IdentityToolChoiceGate {
    use meerkat_mob::IdentityToolChoiceGate as Gate;
    let mut widest = Gate::closed();
    for choice in created {
        let needed = gate_for_write(launch, None, choice);
        if needed.is_closed() {
            continue;
        }
        if needed != Gate::single_tools() {
            return needed;
        }
        widest = needed;
    }
    widest
}

/// A trusted Console selection for one request only. The writer and the
/// original never enter the serialized request, approval or public outcome.
#[async_trait]
pub(super) trait InstructionCapture: Send + Sync {
    fn admits(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        call: &super::IdentityChangeCall,
    ) -> bool;

    async fn reserve(&self, update: &StoreOwnedIdentityUpdate) -> bool;

    async fn refused(&self);

    async fn committed(&self, receipt: &IdentityChangeReceipt) -> bool;
}

pub(super) fn capture_unavailable() -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::ValidationRefused {
        reason: "The original message cannot be verified for this instruction edit.".to_owned(),
    })
}

/// The executor over Core's change path: each change is one call of the
/// mob's handle (`create_store_owned_identities`,
/// `update_store_owned_identity`, `archive_identity`, `unarchive_identity`,
/// `remove_identity`, `adopt_identity`), which commits the agents' records,
/// their seats and the receipt in one store transaction.
#[derive(Clone, Default)]
pub struct CoreChangeExecutor {
    pub(super) capture: Option<Arc<dyn InstructionCapture>>,
    instructions: Option<Arc<dyn InstructionStep>>,
    specs: Option<Arc<dyn AgentSpecs>>,
    owned_mobs: Option<Arc<dyn OwnedMobs>>,
    /// The gate on tool choices of the launch this executor serves
    /// ([`Self::with_tool_choice_gate`]): closed unless the launch handed
    /// one in. The gateway's launch hands in the whole gate; every
    /// create and update is then handed to Core under a gate no wider than
    /// that write needs ([`gate_for_write`]), and an adoption under the
    /// closed one.
    tool_choice_gate: meerkat_mob::IdentityToolChoiceGate,
}

impl CoreChangeExecutor {
    /// The executor, with no instruction step.
    pub fn new() -> Self {
        Self::default()
    }

    /// This executor, calling `step` after an update that changed an
    /// agent's instructions text and after a removal.
    #[must_use]
    pub fn with_instruction_step(mut self, step: Arc<dyn InstructionStep>) -> Self {
        self.instructions = Some(step);
        self
    }

    /// This executor, asking `specs` about the mob's agents. Without it an
    /// adoption and an update of labels answer `unsupported`
    /// ([`AGENT_SPECS_NOT_GIVEN`]).
    #[must_use]
    pub fn with_agent_specs(mut self, specs: Arc<dyn AgentSpecs>) -> Self {
        self.specs = Some(specs);
        self
    }

    /// This executor, asking `owned` which mobs an agent's session owns
    /// before it archives or removes the agent: an archive and a removal of
    /// an agent whose session still owns mobs are refused `owns_mobs`.
    /// Without it neither is refused for the mobs an agent owns.
    #[must_use]
    pub fn with_owned_mobs(mut self, owned: Arc<dyn OwnedMobs>) -> Self {
        self.owned_mobs = Some(owned);
        self
    }

    /// This executor, serving a launch whose gate on tool choices is
    /// `gate` ([`meerkat_mob::IdentityToolChoiceGate`]): the widest gate a
    /// create or an update is handed to Core under, each write under no
    /// wider a gate than it needs (`gate_for_write`). Without it the
    /// gate is closed: Core refuses, `unsupported`
    /// ([`super::TOOL_CHOICES_NOT_TAKEN`]), a change that would give an
    /// agent's record a tool choice, change the one it holds or take it
    /// back, and writes nothing.
    #[must_use]
    pub fn with_tool_choice_gate(mut self, gate: meerkat_mob::IdentityToolChoiceGate) -> Self {
        self.tool_choice_gate = gate;
        self
    }

    /// The refusal of the archive or the removal of `member` this commit
    /// asks for, while the agent's session owns mobs
    /// ([`refused_while_owning_mobs`]). An operation that committed before
    /// is not judged again: Core answers it from its receipt and writes
    /// nothing. An executor that was given nothing to ask refuses neither.
    /// When the launch cannot say which mobs it hosts, or mobs stand in the
    /// way that a destroy by the agent does not settle while the agent owns
    /// no mob it can destroy ([`owned_mobs_not_settled`]), the commit ends
    /// with no outcome: nothing was written, and the same request asked
    /// again is judged again.
    pub(super) async fn refused_while_owning_mobs(
        &self,
        commit: &ChangeCommit<'_>,
        member: &meerkat_mob::AgentIdentity,
    ) -> Result<Option<IdentityRefusal>, ExecutorError> {
        let Some(owned) = &self.owned_mobs else {
            return Ok(None);
        };
        if committed_receipt(commit.mob, commit.operation_id)
            .await?
            .is_some()
        {
            return Ok(None);
        }
        match judged_by_owned_mobs(owned.as_ref(), commit.mob, commit.requester, member)
            .await
            .map_err(|error| ExecutorError::Core(Box::new(error)))?
        {
            OwnedMobsJudgement::OwnsNone => Ok(None),
            OwnedMobsJudgement::Owns(refusal) => Ok(Some(refusal)),
            // No outcome, as when the launch cannot say which mobs it hosts:
            // a change that was decided is not settled on what could not be
            // read or reached, and the sentence that names no mob is the
            // error's.
            OwnedMobsJudgement::NotSettled(refusal) => Err(ExecutorError::Core(Box::new(
                MobError::Internal(refusal.without_mob_list().detail()),
            ))),
        }
    }

    /// The instruction outcome of a committed update in `mob` that changed
    /// an agent's instructions text: the step's answer, or `None` when the
    /// executor has no step.
    pub(super) async fn after_update(
        &self,
        mob: &MobHandle,
        change: &InstructionsChanged,
    ) -> Option<InstructionOutcome> {
        match &self.instructions {
            Some(step) => Some(step.after_update(mob, change).await),
            None => None,
        }
    }

    /// Tell the step that `identity` in `mob` was removed.
    pub(super) async fn after_removal(&self, mob: &MobHandle, identity: &str) {
        if let Some(step) = &self.instructions {
            step.after_removal(mob, identity).await;
        }
    }
}

impl std::fmt::Debug for CoreChangeExecutor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CoreChangeExecutor")
            .field("instruction_step", &self.instructions.is_some())
            .field("agent_specs", &self.specs.is_some())
            .field("owned_mobs", &self.owned_mobs.is_some())
            .finish()
    }
}

#[async_trait]
impl IdentityChangeExecutor for CoreChangeExecutor {
    async fn commit(&self, commit: ChangeCommit<'_>) -> Result<ChangeCommitted, ExecutorError> {
        if let Some(refusal) = refused_before_core(&commit) {
            return Ok(ChangeCommitted::refused(refusal));
        }
        let digest = commit
            .request
            .request_digest()
            .map_err(ExecutorError::Request)?;
        let operation = IdentityOperation::new(commit.operation_id.as_str(), digest.as_str());
        match &commit.request.action {
            RequestAction::Create { identities } => {
                core_commit::create(self, &commit, operation, identities).await
            }
            RequestAction::Archive {
                identity,
                expected_spec_digest,
            } => {
                core_commit::entry_change(
                    self,
                    &commit,
                    operation,
                    core_commit::EntryChange::Archive,
                    identity,
                    expected_spec_digest,
                )
                .await
            }
            RequestAction::Unarchive {
                identity,
                expected_spec_digest,
            } => {
                core_commit::entry_change(
                    self,
                    &commit,
                    operation,
                    core_commit::EntryChange::Unarchive,
                    identity,
                    expected_spec_digest,
                )
                .await
            }
            RequestAction::Remove {
                identity,
                expected_spec_digest,
            } => {
                core_commit::entry_change(
                    self,
                    &commit,
                    operation,
                    core_commit::EntryChange::Remove,
                    identity,
                    expected_spec_digest,
                )
                .await
            }
            RequestAction::Update(update) => commit_update(self, &commit, operation, update).await,
            RequestAction::Adopt {
                identity,
                expected_spec_digest,
            } => commit_adopt(self, &commit, operation, identity, expected_spec_digest).await,
        }
    }

    async fn settle_preparation(
        &self,
        settle: PreparationSettle<'_>,
    ) -> Result<ChangeCommitted, ExecutorError> {
        preparation::settle(&settle).await
    }
}

/// What the seam refuses before Core is called, for every requester.
fn refused_before_core(commit: &ChangeCommit<'_>) -> Option<IdentityRefusal> {
    if commit.request.requester != commit.requester.recorded() {
        // The requester is no field of a request as written: a surface
        // that attributes another requester than the request records has
        // a defect, and the refusal names no field.
        return Some(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Conflicting,
        }));
    }
    if commit.requester.is_private_member() {
        return Some(IdentityRefusal::new(IdentityRefusalKind::PrivateRequester));
    }
    let adopts_or_creates = matches!(
        commit.request.action,
        RequestAction::Adopt { .. } | RequestAction::Create { .. }
    );
    if commit.configured_target && !adopts_or_creates {
        return Some(IdentityRefusal::new(IdentityRefusalKind::OwnerReadOnly).at("name"));
    }
    None
}

/// The `unsupported` feature of an update that would move an agent into a
/// profile whose agents the launch's policy says the host prepares.
pub const MOVE_INTO_PREPARED_PROFILE: &str = "move_into_prepared_profile";

/// The refusal of an update that would move an agent into a profile its
/// host prepares: one refusal, wherever the move is refused (when it is
/// asked, and again when it is carried out).
pub(crate) fn move_into_prepared_profile() -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::Unsupported {
        feature: MOVE_INTO_PREPARED_PROFILE.to_owned(),
    })
    .at("set.profile")
    .with_detail(
        "An agent is not moved into a profile its host prepares: the host prepares an agent of \
         that profile before its first use, and this agent was not. Create the agent in that \
         profile instead. Nothing was changed.",
    )
}

/// The feature an adoption, and an update of labels, answer through an
/// executor that was given nothing to read the mob's agents with
/// ([`CoreChangeExecutor::with_agent_specs`]).
pub const AGENT_SPECS_NOT_GIVEN: &str = "a change that reads what the launch knows of its agents";

/// A refused change, as a commit answers it.
fn refused(refusal: IdentityRefusal) -> Result<ChangeCommitted, ExecutorError> {
    Ok(ChangeCommitted::refused(refusal))
}

/// Commit an update. The agent's record is read from Core and the update
/// is applied to its spec whole: what the update names is replaced and
/// everything else stays, the half of the labels it does not name
/// included. Core commits the new spec against the digest the requester
/// read and refuses `stale_spec` when the record moved since. An agent
/// placed on a member host, bound to an external process or given a
/// backend is not changed through this surface.
///
/// After the commit, when the update named instructions and changed the
/// agent's text, the instruction step is asked and its answer is the
/// agent's instruction outcome; one that named the text the record held
/// before it answers `unchanged`. An update that names no instructions
/// answers none, and so does an operation Core replays: what became of the
/// change is part of the answer of the commit that made it, and the step is
/// not asked again. The step takes the agent's lifecycle lock itself: none
/// is held here. A refusal of Core's goes through [`refusal_of_error`], which
/// answers the retryable `admission_unsettled` for a member step in flight.
async fn commit_update(
    executor: &CoreChangeExecutor,
    commit: &ChangeCommit<'_>,
    operation: IdentityOperation,
    update: &UpdatedSpec,
) -> Result<ChangeCommitted, ExecutorError> {
    let member = match core_name(&update.identity, "name") {
        Ok(member) => member,
        Err(refusal) => return refused(refusal),
    };
    let unknown = || IdentityRefusal::new(IdentityRefusalKind::IdentityUnknown).at("name");
    let record = commit
        .mob
        .identity_record(&member)
        .await
        .map_err(|error| ExecutorError::Core(Box::new(error)))?;
    let Some(CreatedIdentityObservation::Created(record)) = record else {
        return refused(unknown());
    };
    let Some(current) = record.spec.clone() else {
        return refused(unknown());
    };
    for (set, feature) in [
        (
            current.placement.is_some(),
            "placement of an agent on a member host",
        ),
        (current.binding.is_some(), "a runtime binding of an agent"),
        (current.backend.is_some(), "a backend of an agent"),
    ] {
        if set {
            return refused(
                IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                    feature: feature.to_owned(),
                })
                .at("name"),
            );
        }
    }
    let mut spec = current.clone();
    if let Some(profile) = &update.profile {
        // The host prepares an agent of a prepared profile before its first
        // use, which a move cannot give an agent that exists already: it
        // would run on the profile unprepared. A move out of such a
        // profile, and every other update, asks for no preparation. The
        // family refuses such a move when it is asked; this is the same
        // refusal for a change that reaches the seam any other way (one
        // held under a launch whose policy prepared nothing, say).
        if profile.to != current.profile
            && core_commit::preparation_of(commit, profile.to.as_str())
                != meerkat_mob::IdentityPreparationMode::None
        {
            return refused(move_into_prepared_profile());
        }
        // A choice was authorized for the original profile alone. A role
        // migration takes the new profile's model, never the old choice.
        if profile.to != current.profile {
            spec.clear_model_override();
        }
        spec.profile = profile.to.clone();
    }
    if let Some(change) = &update.model {
        spec = change.apply(spec);
    }
    if let Some(addressability) = update.addressability {
        spec.addressability = match addressability {
            AgentAddressability::Addressable => IdentityAddressability::Addressable,
            AgentAddressability::InternalOnly => IdentityAddressability::InternalOnly,
        };
    }
    if let Some(runtime_mode) = update.runtime_mode_override {
        spec.runtime_mode_override = Some(runtime_mode);
    }
    if update.clear_presentation_group {
        spec.presentation_group = None;
    } else if let Some(group) = &update.presentation_group {
        spec.presentation_group = Some(group.clone());
    }
    if let Some(display_name) = &update.display_name {
        spec.display_name = Some(display_name.as_str().to_owned());
    }
    if let Some(instructions) = &update.additional_instructions {
        spec.additional_instructions = instructions.clone();
    }
    if let Some(context) = &update.context {
        spec.context = Some(context.clone());
    }
    if update.descriptive_labels.is_some() || update.authority_fields.is_some() {
        // Each half of the labels is replaced whole, and the half the
        // update does not name stays. Which key is an authority field is
        // the launch's policy's to say.
        let Some(specs) = executor.specs.as_ref() else {
            return refused(IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                feature: AGENT_SPECS_NOT_GIVEN.to_owned(),
            }));
        };
        spec.labels = update.labels_left(&current.labels, |key| specs.is_authority_field(key));
    }
    // The overrides are replaced whole in the row; every other update
    // leaves the row's as they are, since it edits the row's own spec.
    let memory_bound = executor
        .specs
        .as_ref()
        .is_some_and(|specs| specs.memory_bound(commit.mob.definition(), spec.profile.as_str()));
    // What the row holds as this write runs is no new write, unless the
    // update moves the agent: then every family is judged on the new
    // profile.
    let stored = (spec.profile == current.profile).then(|| row_tool_overrides(&current));
    if let Some(overrides) = &update.tool_overrides
        && let Err(refusal) = set_row_tool_overrides(
            &mut spec,
            overrides,
            commit.mob.definition(),
            memory_bound,
            stored.as_ref(),
            "set.tool_overrides",
        )
    {
        return refused(refusal);
    }
    let grant = matches!(commit.requester, ChangeRequester::Agent { .. })
        .then(|| IdentityGrantRequest::for_update(&current.profile, &spec));
    let requester = match core_commit::requester_input(commit, &operation, grant).await? {
        Ok(requester) => requester,
        Err(refusal) => return refused(refusal),
    };
    let mut peers_add = Vec::with_capacity(update.peers_add.len());
    for (peer, basis) in &update.peers_add {
        let EdgeBasis::Rule { id } = basis;
        let Ok(peer) = core_name(peer, "peers_add") else {
            return refused(IdentityRefusal::new(IdentityRefusalKind::PeerUnknown).at("peers_add"));
        };
        let Ok(rule) = OwnedEdgeAdmission::rule(id.as_str()) else {
            return refused(
                IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                    problem: RequestProblem::Malformed,
                })
                .at("peers_add"),
            );
        };
        peers_add.push(OwnedIdentityEdge::new(peer, rule));
    }
    let mut peers_remove = Vec::with_capacity(update.peers_remove.len());
    for peer in &update.peers_remove {
        match core_name(peer, "peers_remove") {
            Ok(peer) => peers_remove.push(peer),
            Err(refusal) => return refused(refusal),
        }
    }
    let previous = current.additional_instructions.clone();
    let now = spec.additional_instructions.clone();
    // An update asks no preparation: the host prepares an agent before its
    // first use, and Core refuses an update that names a mode. The update of
    // an agent that still awaits its preparation changes its record and
    // leaves it waiting.
    let tool_choice_gate = gate_for_write(
        executor.tool_choice_gate,
        Some(&current.tool_overrides),
        &spec.tool_overrides,
    );
    let build_changed = current.profile == spec.profile
        && (current.model_override() != spec.model_override()
            || current.tool_overrides != spec.tool_overrides);
    let mut change = StoreOwnedIdentityUpdate::new(
        operation,
        requester,
        spec,
        update.expected_spec_digest.as_str(),
    );
    change.peers_add = peers_add;
    change.peers_remove = peers_remove;
    change.tool_choice_gate = tool_choice_gate;
    // Require a durable reservation for this exact native write. It adds
    // no authority: the same requester and consent still go to Core.
    if let Some(capture) = executor.capture.as_deref()
        && !capture.reserve(&change).await
    {
        // A post-reservation check may have failed before submission.
        capture.refused().await;
        return refused(capture_unavailable());
    }
    let (mut committed, capture_receipt) = match commit
        .mob
        .update_store_owned_identity(change, commit.consent)
        .await
    {
        Ok(updated) => {
            let mut answer = core_commit::committed(commit, &updated.change)?;
            if build_changed && !answer.replayed {
                answer
                    .outcome
                    .record_build_release(&update.identity, updated.applied.as_ref());
            }
            // Neither a replay nor a receipt recovered below can
            // establish which request won the commit.
            let fresh = match (executor.capture.as_deref(), updated.change) {
                (Some(capture), IdentityChangeOutcome::Committed { receipt }) => {
                    Some((capture, Box::new(receipt)))
                }
                _ => None,
            };
            (answer, fresh)
        }
        // Core's receipt is read first: an update Core committed although
        // its call erred is answered as committed, and it has changed the
        // agent's instructions all the same, so the step runs for it too.
        Err(error) => {
            let answered = executor.after_core_error(commit, error).await?;
            if answered.outcome.refusal().is_some() {
                // Release this request's private copy only on a definite
                // refusal. A lost reply or a recovered commit is not one.
                if let Some(capture) = executor.capture.as_deref() {
                    capture.refused().await;
                }
                return Ok(answered);
            }
            (answered, None)
        }
    };
    // An update that names no instructions says nothing of them, and
    // neither does Core's replay of an operation that committed before
    // (the record holds its text by now, which is not `unchanged`); one
    // that names the text the record held leaves it unchanged.
    let instructions = match &update.additional_instructions {
        None => None,
        Some(_) if committed.replayed => None,
        Some(_) => match InstructionsChanged::between(update.identity.clone(), previous, now) {
            Some(changed) => executor.after_update(commit.mob, &changed).await,
            None => Some(InstructionOutcome::Unchanged),
        },
    };
    if let Some(instructions) = instructions {
        committed.outcome = committed
            .outcome
            .with_instruction_outcome(&update.identity, instructions);
    }
    // A private read may complete the link after application. Keep the
    // archive await after the normal instruction step so an interruption
    // cannot prevent delivery. Losing this evidence cannot undo the edit.
    if let Some((capture, receipt)) = capture_receipt
        && !capture.committed(&receipt).await
    {
        tracing::warn!("The instruction was saved without a verifiable source");
    }
    Ok(committed)
}

/// Commit an adoption. An adoption releases an agent from configuration:
/// from it on the agent is changed at run time and configuration no longer
/// declares it. The spec the agent's host configures now becomes its
/// record's spec, when it is the one whose digest the requester read
/// (`stale_spec` with the current digest otherwise); the agent keeps its
/// member, its session and its history.
async fn commit_adopt(
    executor: &CoreChangeExecutor,
    commit: &ChangeCommit<'_>,
    operation: IdentityOperation,
    identity: &str,
    expected_spec_digest: &Sha256Digest,
) -> Result<ChangeCommitted, ExecutorError> {
    let member = match core_name(identity, "name") {
        Ok(member) => member,
        Err(refusal) => return refused(refusal),
    };
    let Some(specs) = executor.specs.as_ref() else {
        return refused(IdentityRefusal::new(IdentityRefusalKind::Unsupported {
            feature: AGENT_SPECS_NOT_GIVEN.to_owned(),
        }));
    };
    let unknown = || IdentityRefusal::new(IdentityRefusalKind::IdentityUnknown).at("name");
    let Some(configured) = specs.configured_spec(commit.mob, identity).await else {
        return refused(unknown());
    };
    let Some(row) = row_spec(&configured) else {
        return refused(unknown());
    };
    let current_digest = row
        .spec_digest()
        .ok()
        .as_deref()
        .and_then(Sha256Digest::parse);
    let Some(current_digest) = current_digest else {
        return refused(unknown());
    };
    if &current_digest != expected_spec_digest {
        return refused(
            IdentityRefusal::new(IdentityRefusalKind::StaleSpec {
                current_digest,
                current_revision: None,
            })
            .at("expected_spec_digest"),
        );
    }
    let grant = matches!(commit.requester, ChangeRequester::Agent { .. })
        .then(|| IdentityGrantRequest::for_identity(row.profile.clone()));
    let requester = match core_commit::requester_input(commit, &operation, grant).await? {
        Ok(requester) => requester,
        Err(refusal) => return refused(refusal),
    };
    // The labels the adoption would record, read back should Core refuse
    // it its approval branches' reservation.
    let configured_labels = row.labels.clone();
    // An adoption writes the record of a roster's row, which holds no tool
    // choice: it is handed to Core under the closed gate, whatever the
    // launch's gate lets through, so a row that did carry a choice is
    // refused there and not written unjudged.
    match commit
        .mob
        .adopt_identity(
            IdentityAdoption::new(operation, requester, member, AdoptionSource::roster(row))
                .with_tool_choice_gate(meerkat_mob::IdentityToolChoiceGate::closed()),
            commit.consent,
        )
        .await
    {
        Ok(change) => core_commit::committed(commit, &change),
        Err(error) => match core_commit::adoption_reservation_refusal(&error, &configured_labels) {
            Some(refusal) => refused(refusal),
            None => executor.after_core_error(commit, error).await,
        },
    }
}

/// The outcome Core recorded for the operation `operation_id` in `mob`:
/// read from the receipt of the change that committed under it, which a
/// settlement after a crash reads first. `None` when none committed (never
/// asked, refused, or its decision still held): asking the operation again
/// commits it at most once.
pub async fn committed_outcome(
    mob: &MobHandle,
    operation_id: &OperationId,
) -> Result<Option<IdentityOutcome>, ExecutorError> {
    match committed_receipt(mob, operation_id).await? {
        Some(receipt) => outcome_of_receipt(mob, operation_id, &receipt).map(Some),
        None => Ok(None),
    }
}

/// Whether `request` itself committed as `operation_id` in `mob`: Core
/// holds a receipt for this request under the operation id, sealed with
/// the consent the decision's permit carried.
pub(super) async fn committed_as(
    mob: &MobHandle,
    operation_id: &OperationId,
    request: &IdentityRequest,
    consent: &meerkat_core::approval::decision::ConsentProvenance,
) -> Result<bool, ExecutorError> {
    // A cancelled caller may have left its write in the actor's queue.
    // Only an ordered read can establish absence for permit settlement.
    let digest = request.request_digest().map_err(ExecutorError::Request)?;
    let operation = IdentityOperation::new(operation_id.as_str(), digest.as_str());
    let receipt = mob
        .ordered_identity_receipt(operation)
        .await
        .map_err(|error| ExecutorError::Core(Box::new(error)))?;
    Ok(receipt.is_some_and(|row| row.matches_decided_consent(consent)))
}

/// Core's receipt of the change that committed as `operation_id` in `mob`,
/// `None` when none did.
pub(super) async fn committed_receipt(
    mob: &MobHandle,
    operation_id: &OperationId,
) -> Result<Option<IdentityChangeReceipt>, ExecutorError> {
    match mob.identity_operation(operation_id.as_str()).await {
        Ok(receipt) => Ok(receipt),
        // A storage composition that commits no change holds no receipt.
        Err(MobError::IdentityChangeRefused {
            refusal: IdentityChangeRefusal::StorageUnsupported,
        }) => Ok(None),
        Err(error) => Err(ExecutorError::Core(Box::new(error))),
    }
}

/// The typed outcome of the change `change` Core committed as
/// `operation_id`, now or before.
pub(super) fn outcome_of_change(
    mob: &MobHandle,
    operation_id: &OperationId,
    change: &IdentityChangeOutcome,
) -> Result<ChangeCommitted, ExecutorError> {
    let replayed = matches!(change, IdentityChangeOutcome::Replayed { .. });
    let outcome = outcome_of_receipt(mob, operation_id, change.receipt())?;
    Ok(ChangeCommitted::new(outcome, replayed))
}

/// The typed outcome a receipt records: each of its agents with what the
/// change did to it, `pending_preparation` when one of them waits for its
/// preparation and `done` otherwise. An agent's session is read from
/// Core's published entry, which wakes nothing.
///
/// An agent the receipt records as pending its preparation is read where
/// it stands now, as its session and its seat are: the receipt is of the
/// commit, and the host settles the preparation, or removes the agent,
/// afterwards. It is still `pending_preparation` while Core holds it for
/// its preparation, `committed` once it was settled (with its seat, on a
/// create), and `removed` once it was removed, with no spec digest, as a
/// removal answers. An entry Core's published state does not read stays as
/// the receipt says.
pub(super) fn outcome_of_receipt(
    mob: &MobHandle,
    operation_id: &OperationId,
    receipt: &IdentityChangeReceipt,
) -> Result<IdentityOutcome, ExecutorError> {
    use meerkat_mob::{EntryStanding, IdentityEntryRead, UnseatedEntryCause};

    let mut agents = Vec::with_capacity(receipt.identities.len());
    for entry in &receipt.identities {
        let (standing, removed) = match mob.identity_entry(&entry.identity) {
            Ok(IdentityEntryRead::Entry(view)) => (Some(view.standing), false),
            Ok(IdentityEntryRead::Removed) => (None, true),
            _ => (None, false),
        };
        let state = match entry.outcome {
            IdentityChangeEntryOutcome::Committed => AgentChangeState::Committed,
            IdentityChangeEntryOutcome::PendingPreparation => match (&standing, removed) {
                (Some(EntryStanding::Unseated(UnseatedEntryCause::PreparationPending)), _) => {
                    AgentChangeState::PendingPreparation
                }
                (Some(_), _) => AgentChangeState::Committed,
                (None, true) => AgentChangeState::Removed,
                (None, false) => AgentChangeState::PendingPreparation,
            },
            IdentityChangeEntryOutcome::Archiving => AgentChangeState::Archiving,
            IdentityChangeEntryOutcome::Archived => AgentChangeState::Archived,
            IdentityChangeEntryOutcome::Restored => AgentChangeState::Restored,
            IdentityChangeEntryOutcome::Retiring => AgentChangeState::Retiring,
            IdentityChangeEntryOutcome::Removed => AgentChangeState::Removed,
            other => {
                return Err(ExecutorError::UnexpectedOutcome(format!(
                    "{other:?} for '{}'",
                    entry.identity
                )));
            }
        };
        let mut agent = AgentOutcome::new(identity_name_of_member(&entry.identity), state);
        // An agent removed since it was committed pending has no spec any
        // more: its entry answers none, as a removal's does.
        let gone = entry.outcome == IdentityChangeEntryOutcome::PendingPreparation
            && state == AgentChangeState::Removed;
        if !gone {
            agent.spec_digest = entry.spec_digest.as_deref().and_then(Sha256Digest::parse);
            agent.spec_revision = entry.revision;
        }
        if let Some(EntryStanding::Seated(seated)) = &standing {
            agent.session_id = seated.session_id.as_ref().map(ToString::to_string);
        }
        // A create and the settle of a preparation both seat the agent they
        // commit: each says whether its seat stands.
        if matches!(
            receipt.change,
            meerkat_mob::IdentityChangeKind::Create
                | meerkat_mob::IdentityChangeKind::SettlePreparation
        ) && state == AgentChangeState::Committed
        {
            agent.seat = match standing {
                Some(EntryStanding::Seated(_)) => Some(AgentSeat::Seated),
                Some(EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)) => {
                    Some(AgentSeat::Owed)
                }
                _ => None,
            };
        }
        agents.push(agent);
    }
    let operation_id = operation_id.clone();
    Ok(
        if agents
            .iter()
            .any(|agent| agent.state == AgentChangeState::PendingPreparation)
        {
            IdentityOutcome::PendingPreparation {
                operation_id,
                agents,
            }
        } else {
            IdentityOutcome::Done {
                operation_id,
                agents,
            }
        },
    )
}

/// The correlation of an `admission_unsettled` that answers a member step
/// in flight.
const MEMBER_STEP: &str = "member_step";

/// The typed refusal of an error of Core's change path: a refusal of the
/// change under its own kind ([`refusal_of_core`]), and a member step in
/// flight as the retryable `admission_unsettled`. Any other error is no
/// refusal ([`ExecutorError::Core`]).
pub fn refusal_of_error(error: MobError) -> Result<IdentityRefusal, ExecutorError> {
    match error {
        MobError::IdentityChangeRefused { refusal } => Ok(refusal_of_core(&refusal)),
        // Core's sentence for the step in flight is Core's own and stays
        // off the wire: the correlation names what kind of step it is.
        MobError::LifecycleOperationPending { .. } => Ok(IdentityRefusal::new(
            IdentityRefusalKind::AdmissionUnsettled {
                correlation: MEMBER_STEP.to_owned(),
            },
        )),
        other => Err(ExecutorError::Core(Box::new(other))),
    }
}

/// A refusal of Core's change path in the closed vocabulary, under Core's
/// own kind token. Its detail is the kind's own sentence, for every kind:
/// Core's text may say where an agent's record lives, which no surface
/// does, so none of Core's words is written.
pub fn refusal_of_core(refusal: &IdentityChangeRefusal) -> IdentityRefusal {
    use IdentityChangeRefusal as Core;
    use IdentityRefusalKind as Kind;
    let kind = match refusal {
        // Core's words for what is malformed are Core's: they can say
        // where a record lives, so the kind's own sentence is answered.
        Core::InvalidRequest { .. } => Kind::InvalidRequest {
            problem: RequestProblem::Malformed,
        },
        Core::BatchTooLarge { max } => Kind::BatchTooLarge { max: *max as u64 },
        Core::ProfileUnknown { profile } => Kind::ProfileUnknown {
            profile: profile.as_str().to_owned(),
        },
        Core::ProfileNotAllowed { profile } => Kind::ProfileNotAllowed {
            profile: profile.as_str().to_owned(),
        },
        Core::PrivilegedField { field } => Kind::PrivilegedField {
            field: (*field).to_owned(),
        },
        Core::GrantRevoked => Kind::GrantRevoked,
        Core::NameTaken { by, .. } => Kind::NameTaken {
            by: match by {
                IdentityNameHolder::Removed => NameTakenBy::Removed,
                IdentityNameHolder::Worker => NameTakenBy::Worker,
                IdentityNameHolder::Unreadable => NameTakenBy::Unreadable,
                _ => NameTakenBy::Identity,
            },
        },
        Core::OperationReused { .. } => Kind::OperationReused,
        Core::ChangesHeld => Kind::ChangesHeld,
        Core::CandidateLaunch => Kind::CandidateLaunch,
        Core::StorageUnsupported => Kind::StorageUnsupported,
        Core::MobNotRunning => Kind::MobNotRunning,
        Core::SubjectWidened => Kind::SubjectWidened,
        Core::DecisionClosed { state } => Kind::DecisionClosed {
            state: (*state).to_owned(),
        },
        Core::ImportRefused => Kind::ImportRefused,
        Core::Unsupported { feature } => Kind::Unsupported {
            feature: feature.clone(),
        },
        Core::IdentityUnknown { .. } => Kind::IdentityUnknown,
        Core::NotArchived { .. } => Kind::NotArchived,
        Core::OwnerReadOnly { .. } => Kind::OwnerReadOnly,
        Core::StaleSpec {
            current_digest,
            current_revision,
            ..
        } => match Sha256Digest::parse(current_digest) {
            Some(current_digest) => Kind::StaleSpec {
                current_digest,
                current_revision: *current_revision,
            },
            None => Kind::Unsupported {
                feature: "a spec digest this build cannot read".to_owned(),
            },
        },
        Core::PreparationNotPending { .. } => Kind::PreparationNotPending,
        Core::PreparationMismatch { .. } => Kind::PreparationMismatch,
        Core::ConstructionOpen { .. } => Kind::ConstructionOpen,
        Core::StaleAttempt { current, .. } => Kind::StaleAttempt { current: *current },
        Core::NotConstructed { .. } => Kind::NotConstructed,
        Core::ConstructionRequired { .. } => Kind::ConstructionRequired,
        Core::ActivationPending { attempt, .. } => Kind::ActivationPending { attempt: *attempt },
        Core::ConstructionRefused { reason, .. } => Kind::ConstructionRefused {
            kind: reason.clone(),
        },
        Core::HostPreparationPending { .. } => Kind::HostPreparationPending,
        Core::PeerUnknown { .. } => Kind::PeerUnknown,
        Core::NotAdoptable { reason, .. } => Kind::NotAdoptable {
            reason: not_adoptable_reason(*reason),
        },
        Core::PredecessorMismatch { .. } => Kind::PredecessorMismatch,
        Core::AdmissionUnsettled { identity } => Kind::AdmissionUnsettled {
            correlation: identity_name_of_member(identity),
        },
        Core::DeclaredApplyOpen => Kind::DeclaredApplyOpen,
        Core::Purged => Kind::Purged,
        Core::PurgeRefused { reason } => Kind::PurgeRefused {
            reason: reason.as_str().to_owned(),
        },
        // Core and Meta release together, so every kind Core has is named
        // above; a kind a later Core adds is refused under its own token as
        // something this build does not support.
        other => Kind::Unsupported {
            feature: other.kind().to_owned(),
        },
    };
    IdentityRefusal::new(kind)
}

/// Core's reason an adoption takes no agent, without where its record
/// lives.
fn not_adoptable_reason(reason: meerkat_mob::NotAdoptableReason) -> NotAdoptableReason {
    use meerkat_mob::NotAdoptableReason as Core;
    match reason {
        Core::StoreOwned => NotAdoptableReason::NothingToAdopt,
        Core::Placed => NotAdoptableReason::Placed,
        Core::NoSession => NotAdoptableReason::NoSession,
        Core::HostedOnFirstUse => NotAdoptableReason::HostedOnFirstUse,
        Core::AwaitingHeldCreation => NotAdoptableReason::AwaitingHeldCreation,
        Core::AwaitingHostPreparation => NotAdoptableReason::AwaitingHostPreparation,
        Core::ProfileOverride => NotAdoptableReason::ProfileOverride,
        // The name is nothing the adoption named: no agent holds it, or
        // what holds it is not what the adoption took it for.
        _ => NotAdoptableReason::NotAnAgent,
    }
}

/// The names the request's identities have in Core's mob, or the refusal
/// of the first name the encoding does not admit.
pub(super) fn core_name(
    name: &str,
    field: &str,
) -> Result<meerkat_mob::AgentIdentity, IdentityRefusal> {
    core_member_name(name)
        .ok_or_else(|| IdentityRefusal::new(IdentityRefusalKind::InvalidName).at(field))
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod gate_for_write_rows {
    use meerkat_mob::{
        IdentityToolChoiceGate as Gate, IdentityToolFamily, IdentityToolOverrides,
        IdentityToolSwitch,
    };

    use super::{gate_for_created, gate_for_write};

    /// Each write goes to Core under a gate no wider than it needs, and
    /// never wider than the launch's: closed for a write that leaves the
    /// choice as it is, for single tools where only they change, the
    /// launch's own where a family changes; a closed launch hands Core the
    /// closed gate for every write.
    #[test]
    fn a_write_goes_to_core_under_no_wider_a_gate_than_it_needs() {
        let none = IdentityToolOverrides::default();
        let tool = IdentityToolOverrides::default().with_tools(["task_list"]);
        let shell = IdentityToolOverrides::from_families([(
            IdentityToolFamily::Shell,
            IdentityToolSwitch::Enable,
        )]);
        let whole = Gate::whole();
        assert_eq!(gate_for_write(whole, None, &none), Gate::closed());
        assert_eq!(gate_for_write(whole, Some(&tool), &tool), Gate::closed());
        assert_eq!(gate_for_write(whole, None, &tool), Gate::single_tools());
        assert_eq!(
            gate_for_write(whole, Some(&tool), &none),
            Gate::single_tools()
        );
        assert_eq!(gate_for_write(whole, None, &shell), whole);
        assert_eq!(gate_for_write(whole, Some(&shell), &none), whole);
        // A launch open for single tools hands Core that gate for a write
        // that changes a family, and Core refuses it.
        let single = Gate::single_tools();
        assert_eq!(gate_for_write(single, None, &shell), single);
        assert!(!gate_for_write(single, None, &shell).admits(None, &shell));
        for (before, after) in [(None, &tool), (None, &shell), (Some(&tool), &none)] {
            let handed = gate_for_write(Gate::closed(), before, after);
            assert!(handed.is_closed());
            assert!(!handed.admits(before, after), "Core refuses the write");
        }

        assert_eq!(gate_for_created(whole, [&none, &none]), Gate::closed());
        assert_eq!(
            gate_for_created(whole, [&none, &tool]),
            Gate::single_tools()
        );
        assert_eq!(gate_for_created(whole, [&tool, &shell, &none]), whole);
        assert!(gate_for_created(Gate::closed(), [&tool, &shell]).is_closed());
    }
}
