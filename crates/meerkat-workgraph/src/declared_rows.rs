//! The shell of the declared rows lifecycle machine.
//!
//! A host declares which member of a mob may decide about which work (a
//! decision grant) and which member succeeds which party on a responsibility
//! (a succession). Each declaration is a row of the host's own record,
//! pinned to the seat its member sat in when the host declared it. Which
//! rows that record holds and at which generation, what a declaration, a
//! withdrawal, a take-over's use of a succession and a release with a mob
//! do to it, the three ends of a write of it, which rows a write of no
//! known outcome left open, which releases are owed, and the image of the
//! record that the loads of the host's mobs answer from is decided by
//! the generated `WorkDeclaredRowsLifecycleMachine`
//! (`crate::machines::work_declared_rows_lifecycle`) and nowhere else. This
//! module is the mechanical shell between the owner of a host's record and
//! that kernel: [`WorkDeclaredRows`] holds one machine for one host realm
//! for the length of a run, hands it typed values as the raw facts it takes,
//! and turns its answers into typed values again.
//!
//! It decides nothing and stores nothing. The owner reads and writes the
//! record and reads the mobs; the shell says what was read and reports what
//! the machine answered. A refusal is the machine's
//! ([`WorkDeclaredRowsRefusal`]); an input the machine answers as no input
//! of its lifecycle is a fault of the caller
//! ([`WorkDeclaredRowsFault::Invalid`]).
//!
//! The machine holds a row as a reference and reads nothing out of it. The
//! shell keeps the typed row of each reference the machine holds, beside
//! the machine, and hands a typed row out wherever the machine names a
//! reference. It reads one thing out of a row for the machine: the texts
//! the machine compares (its slot, its mob, the mob incarnation of its
//! seat, and its authority).
//!
//! The image is a value only this shell makes
//! ([`WorkDeclaredImage`]), and only from an answer of the machine. A host
//! brings the loads of its mobs to it; nothing else says which rows a load
//! answers from.
//!
//! Every type the shell answers with is the shell's own and may grow: the
//! machine's own words (a refusal, a fault) are mirrored here variant for
//! variant and are not handed out as the machine's enums.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use meerkat_core::service::MobIncarnationId;

use crate::WorkDecisionTerms;
use crate::error::WorkGraphError;
use crate::machines::work_declared_rows_lifecycle as kernel;
use crate::order::{WorkMemberSeat, WorkOrderParty, WorkSeatEndFact};
use crate::register::{
    WORK_REGISTER_REF_MAX_BYTES, WorkDecisionScope, WorkGrantRef, WorkRegisterSeatAnswer,
    WorkSuccessionUseAnswer, WorkSuccessionUseRefusal,
};
use crate::types::{WorkItemId, WorkOwnerKey};

use kernel::WorkDeclaredRowsLifecycleEffect as Effect;
use kernel::WorkDeclaredRowsLifecycleInput as Input;
use kernel::WorkDeclaredRowsLifecycleMachineState as State;
use kernel::WorkDeclaredRowsLifecyclePhase as Phase;

/// The longest name a declared grant may have, in bytes. The reference the
/// register records for the grant is the name, `@` and the row's generation
/// ([`WorkDeclaredGrant::reference_at`]), and that reference is within
/// [`WORK_REGISTER_REF_MAX_BYTES`] for every generation.
///
/// This is the bound of the reference's own format. A host's door may admit
/// a narrower name (a shorter one, or one without certain characters): every
/// name such a door admits is a name this type takes, at every generation.
/// A name may itself hold `@`: the generation is what follows the last `@`
/// of a reference.
pub const WORK_DECLARED_GRANT_NAME_MAX_BYTES: usize = WORK_REGISTER_REF_MAX_BYTES - 21;

// ----------------------------------------------------------------------
// The machine's words, as types of the shell's own
//
// Each of these mirrors one enum of the machine, variant for variant. The
// shell answers with its own type and never with the machine's, so that a
// word the machine gains is a variant of a type that says it may grow. The
// conversions match the machine's enum in full: a variant the machine gains
// stops this module's build until its mirror has it.
// ----------------------------------------------------------------------

/// Why an input was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkDeclaredRowsRefusal {
    /// The launch speaks for no composition: it changes no row.
    CandidateLaunch,
    /// The latest read of the record did not state whether the launch
    /// speaks ([`WorkDeclaredSpeaking::NotRead`]): no row is changed until
    /// a read states it.
    SpeakingNotRead,
    /// The host's records keep no document, so a row would be gone at the
    /// next launch.
    RecordsKeepNothing,
    /// The record could not be read: nothing is changed over it.
    RecordNotReadable,
    /// The mob seats no such member now.
    MemberNotSeated,
    /// The roster could not be read.
    SeatNotKnown,
    /// The succession rests on the earlier seat's end, and the mob does not
    /// say that seat ended: it stands, or the mob cannot tell.
    EarlierSeatNotEnded,
    /// The slot holds a row of another authority whose seat is not known
    /// to have ended.
    NameInUse,
    /// The record holds as many rows of the kind as it may.
    TooManyRows,
    /// The slot holds no row of the generation the use names: that
    /// generation was withdrawn, replaced or released, or never stood.
    NoSuchRow,
    /// A take-over used the row already.
    AlreadyUsed,
    /// The release of the row is owed
    /// ([`WorkDeclaredRows::owed_releases`]): it is in force for nobody
    /// until a release that reads the standing settles it. No take-over
    /// is admitted on it, and the same declaration again is not answered
    /// as the row that stands.
    ReleaseOwed,
}

impl WorkDeclaredRowsRefusal {
    fn from_machine(word: kernel::WorkDeclaredRowsLifecycleRefusal) -> Self {
        match word {
            kernel::WorkDeclaredRowsLifecycleRefusal::CandidateLaunch => Self::CandidateLaunch,
            kernel::WorkDeclaredRowsLifecycleRefusal::SpeakingNotRead => Self::SpeakingNotRead,
            kernel::WorkDeclaredRowsLifecycleRefusal::RecordsKeepNothing => {
                Self::RecordsKeepNothing
            }
            kernel::WorkDeclaredRowsLifecycleRefusal::RecordNotReadable => Self::RecordNotReadable,
            kernel::WorkDeclaredRowsLifecycleRefusal::MemberNotSeated => Self::MemberNotSeated,
            kernel::WorkDeclaredRowsLifecycleRefusal::SeatNotKnown => Self::SeatNotKnown,
            kernel::WorkDeclaredRowsLifecycleRefusal::EarlierSeatNotEnded => {
                Self::EarlierSeatNotEnded
            }
            kernel::WorkDeclaredRowsLifecycleRefusal::NameInUse => Self::NameInUse,
            kernel::WorkDeclaredRowsLifecycleRefusal::TooManyRows => Self::TooManyRows,
            kernel::WorkDeclaredRowsLifecycleRefusal::NoSuchRow => Self::NoSuchRow,
            kernel::WorkDeclaredRowsLifecycleRefusal::AlreadyUsed => Self::AlreadyUsed,
            kernel::WorkDeclaredRowsLifecycleRefusal::ReleaseOwed => Self::ReleaseOwed,
        }
    }
}

/// Why an input is no input of the lifecycle at all: a fault of the caller
/// that gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkDeclaredRowsInvalid {
    /// The input was given outside its place in the order of inputs.
    OutOfOrder,
    /// The run is opened once.
    AlreadyOpened,
    /// The reference for a new row already names a row.
    RowReference,
    /// A use names a row that is no succession.
    NotASuccession,
}

impl WorkDeclaredRowsInvalid {
    fn from_machine(word: kernel::WorkDeclaredRowsLifecycleInvalid) -> Self {
        match word {
            kernel::WorkDeclaredRowsLifecycleInvalid::OutOfOrder => Self::OutOfOrder,
            kernel::WorkDeclaredRowsLifecycleInvalid::AlreadyOpened => Self::AlreadyOpened,
            kernel::WorkDeclaredRowsLifecycleInvalid::RowReference => Self::RowReference,
            kernel::WorkDeclaredRowsLifecycleInvalid::NotASuccession => Self::NotASuccession,
        }
    }
}

/// What a read of the record states of the launch: whether it speaks for
/// its composition. A launch that speaks for no composition (a candidate)
/// changes no row and is stated an image of no row.
///
/// The fact is read for each read of the record and for no other
/// ([`WorkDeclaredRows::adopt_record`]): the machine keeps the answer from
/// the end of that read to the begin of the next, and nothing keeps it
/// longer. Which form a host hands in:
///
/// - `Speaks` and `DoesNotSpeak` where its reading ANSWERED: the mob said
///   that the launch speaks for its composition, or that it does not;
/// - `NotRead` where the reading gave no fact about the launch: it could
///   not be made at all (the host holds nothing to ask at that moment), or
///   it was made and REFUSED to the host (a mob that does not let the
///   handle the host holds read its composition authority). A refusal is
///   no answer: "does not speak" from it would state an image of no row
///   and empty every load's table. Nothing is then held of the launch: no
///   image is stated, so no load may answer from the rows it held before
///   (a load brought to that image answers "not known"), and a change is
///   refused ([`WorkDeclaredRowsRefusal::SpeakingNotRead`]). The next read
///   that states the fact is taken as any read is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkDeclaredSpeaking {
    /// The launch speaks for its composition.
    Speaks,
    /// The launch does not speak for its composition: the mob answered
    /// so.
    DoesNotSpeak,
    /// The reading gave no fact: it could not be made, or it was refused
    /// to the host.
    NotRead,
}

impl WorkDeclaredSpeaking {
    const fn to_machine(self) -> kernel::WorkDeclaredSpeaking {
        match self {
            Self::Speaks => kernel::WorkDeclaredSpeaking::Speaks,
            Self::DoesNotSpeak => kernel::WorkDeclaredSpeaking::DoesNotSpeak,
            Self::NotRead => kernel::WorkDeclaredSpeaking::NotRead,
        }
    }

    const fn from_machine(word: kernel::WorkDeclaredSpeaking) -> Self {
        match word {
            kernel::WorkDeclaredSpeaking::Speaks => Self::Speaks,
            kernel::WorkDeclaredSpeaking::DoesNotSpeak => Self::DoesNotSpeak,
            kernel::WorkDeclaredSpeaking::NotRead => Self::NotRead,
        }
    }
}

/// The machine's refusal of an input, as the shell answers it.
fn refused<T>(reason: kernel::WorkDeclaredRowsLifecycleRefusal) -> WorkDeclaredRowsOutcome<T> {
    Ok(Err(WorkDeclaredRowsRefusal::from_machine(reason)))
}

/// What went wrong between the shell's caller and the machine. Never a
/// refusal: a refusal is an answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WorkDeclaredRowsFault {
    /// The machine answered that the input is no input of its lifecycle:
    /// it was given out of its order, or it is no value of its kind.
    #[error("no input of the declared rows lifecycle: {0:?}")]
    Invalid(WorkDeclaredRowsInvalid),
    /// The machine has no arm for the input.
    #[error("the declared rows lifecycle machine has no arm for an input: {0}")]
    NoArm(String),
    /// The machine answered the input with an answer the shell does not
    /// read for it.
    #[error("the declared rows lifecycle machine answered `{input}` with {answer}")]
    Answer {
        /// The input, by the name of the shell's call.
        input: &'static str,
        /// The answer, as the machine prints it.
        answer: String,
    },
    /// The machine holds a value the shell cannot read back as its typed
    /// value, or a typed value has no text the machine can hold.
    #[error("the declared rows lifecycle machine holds {0}")]
    State(String),
}

/// What an input the machine may refuse is answered: the fault of the call,
/// or else the machine's answer or its refusal.
pub type WorkDeclaredRowsOutcome<T> =
    Result<Result<T, WorkDeclaredRowsRefusal>, WorkDeclaredRowsFault>;

// ----------------------------------------------------------------------
// Rows
// ----------------------------------------------------------------------

/// The mob and the seat of a party that is a mob member pinned to a seat.
fn seated_member(party: &WorkOrderParty) -> Result<(String, WorkMemberSeat), WorkGraphError> {
    let member = party.owner_key().and_then(WorkOwnerKey::as_mob_agent);
    match (member, party.seat()) {
        (Some(member), Some(seat)) => Ok((member.mob_id.to_string(), seat)),
        _ => Err(WorkGraphError::InvalidInput(
            "a declared row is held by a mob member in a seat".to_string(),
        )),
    }
}

/// The mob of a key that names a mob member.
fn member_mob(key: &WorkOwnerKey) -> Result<String, WorkGraphError> {
    key.as_mob_agent()
        .map(|member| member.mob_id.to_string())
        .ok_or_else(|| {
            WorkGraphError::InvalidInput(
                "a declaration names a mob member (kind agent, id mob/<mob_id>/agent/<identity>)"
                    .to_string(),
            )
        })
}

/// A grant's name, within what its reference can hold.
fn grant_name(name: WorkGrantRef) -> Result<WorkGrantRef, WorkGraphError> {
    if name.as_str().len() > WORK_DECLARED_GRANT_NAME_MAX_BYTES {
        return Err(WorkGraphError::InvalidInput(format!(
            "the name of a declared grant exceeds {WORK_DECLARED_GRANT_NAME_MAX_BYTES} bytes"
        )));
    }
    Ok(name)
}

/// A declared decision grant: the member in the seat that holds it may
/// decide about the topics of `scope` for the work item `work`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkDeclaredGrant {
    mob: String,
    name: WorkGrantRef,
    holder: WorkOrderParty,
    seat: WorkMemberSeat,
    work: WorkItemId,
    scope: WorkDecisionScope,
    terms: Option<Box<WorkDecisionTerms>>,
}

impl WorkDeclaredGrant {
    /// The grant `name`, held by `holder`: a mob member pinned to a seat.
    ///
    /// # Errors
    /// Where `holder` is no mob member in a seat, and where `name` is
    /// longer than [`WORK_DECLARED_GRANT_NAME_MAX_BYTES`].
    pub fn new(
        name: WorkGrantRef,
        holder: WorkOrderParty,
        work: WorkItemId,
        scope: WorkDecisionScope,
    ) -> Result<Self, WorkGraphError> {
        let (mob, seat) = seated_member(&holder)?;
        Ok(Self {
            mob,
            name: grant_name(name)?,
            holder,
            seat,
            work,
            scope,
            terms: None,
        })
    }

    /// Restore the host's finite agent terms, including historical terms.
    /// The mob checks their deadline whenever it answers or holds a grant.
    pub fn with_terms(mut self, terms: WorkDecisionTerms) -> Result<Self, WorkGraphError> {
        terms.validate_member_terms()?;
        self.terms = Some(Box::new(terms));
        Ok(self)
    }

    /// The optional conditions declared for this seat.
    pub fn terms(&self) -> Option<&WorkDecisionTerms> {
        self.terms.as_deref()
    }

    /// Another named grant must never make a restricted topic available
    /// through a different route. Older declarations without terms keep
    /// their existing ordering by grant name.
    pub fn conflicts_with(&self, other: &Self) -> bool {
        kernel::grants_conflict(
            self.terms.is_some(),
            other.terms.is_some(),
            self.name == other.name,
            self.holder == other.holder,
            self.work == other.work,
            self.scope
                .topics()
                .any(|topic| other.scope.topics().any(|candidate| topic == candidate)),
        )
    }

    /// The host's name for the grant.
    pub fn name(&self) -> &WorkGrantRef {
        &self.name
    }

    /// The member that holds it, in the seat the host declared it for.
    pub fn holder(&self) -> &WorkOrderParty {
        &self.holder
    }

    /// The work item the grant is for.
    pub fn work(&self) -> &WorkItemId {
        &self.work
    }

    /// What the holder may decide about.
    pub fn scope(&self) -> &WorkDecisionScope {
        &self.scope
    }

    /// The reference the register records for this grant where its row has
    /// `generation`: the name, `@` and the generation. A grant declared
    /// again under its name after it was withdrawn or replaced is another
    /// row, of another generation, and so another reference.
    ///
    /// # Errors
    /// Where the text is no grant reference; a name within
    /// [`WORK_DECLARED_GRANT_NAME_MAX_BYTES`] always gives one.
    pub fn reference_at(&self, generation: u64) -> Result<WorkGrantRef, WorkGraphError> {
        WorkGrantRef::new(format!("{}@{generation}", self.name.as_str()))
    }
}

/// What a succession rests on, as the host states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkDeclaredSuccessionBasis {
    /// The earlier party's seat has ended.
    SeatEnded,
    /// The host moved the work to the later member.
    WorkMoved,
}

impl WorkDeclaredSuccessionBasis {
    const fn text(self) -> &'static str {
        match self {
            Self::SeatEnded => "seat_ended",
            Self::WorkMoved => "work_moved",
        }
    }
}

/// A declared succession: the later party, a mob member in the seat the
/// host recorded it for, succeeds the earlier party on the responsibility
/// for the work item `work`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkDeclaredSuccession {
    mob: String,
    work: WorkItemId,
    earlier: WorkOrderParty,
    later: WorkOrderParty,
    seat: WorkMemberSeat,
    basis: WorkDeclaredSuccessionBasis,
}

impl WorkDeclaredSuccession {
    /// The succession of `earlier` by `later`: a mob member pinned to a
    /// seat.
    ///
    /// # Errors
    /// Where `later` is no mob member in a seat.
    pub fn new(
        work: WorkItemId,
        earlier: WorkOrderParty,
        later: WorkOrderParty,
        basis: WorkDeclaredSuccessionBasis,
    ) -> Result<Self, WorkGraphError> {
        let (mob, seat) = seated_member(&later)?;
        Ok(Self {
            mob,
            work,
            earlier,
            later,
            seat,
            basis,
        })
    }

    /// The work item of the responsibility.
    pub fn work(&self) -> &WorkItemId {
        &self.work
    }

    /// The party that held the responsibility.
    pub fn earlier(&self) -> &WorkOrderParty {
        &self.earlier
    }

    /// The member that succeeds it, in the seat the host recorded.
    pub fn later(&self) -> &WorkOrderParty {
        &self.later
    }

    /// What the succession rests on.
    pub fn basis(&self) -> WorkDeclaredSuccessionBasis {
        self.basis
    }
}

/// What a row declares.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredContent {
    /// A decision grant.
    Grant(WorkDeclaredGrant),
    /// A succession.
    Succession(WorkDeclaredSuccession),
}

impl WorkDeclaredContent {
    /// The id of the mob the row is declared for.
    pub fn mob(&self) -> &str {
        match self {
            Self::Grant(grant) => &grant.mob,
            Self::Succession(succession) => &succession.mob,
        }
    }

    /// The seat the row is pinned to.
    pub fn seat(&self) -> WorkMemberSeat {
        match self {
            Self::Grant(grant) => grant.seat,
            Self::Succession(succession) => succession.seat,
        }
    }

    /// The member the row is declared for, in the seat it is pinned to.
    pub fn member(&self) -> &WorkOrderParty {
        match self {
            Self::Grant(grant) => &grant.holder,
            Self::Succession(succession) => &succession.later,
        }
    }

    /// The slot the row stands in.
    ///
    /// # Errors
    /// Never for a row this module made: the member of a row is a mob
    /// member.
    pub fn slot(&self) -> Result<WorkDeclaredSlot, WorkGraphError> {
        let member = self.member().owner_key().cloned().ok_or_else(|| {
            WorkGraphError::InvalidInput("a declared row is held by a mob member".to_string())
        })?;
        Ok(match self {
            Self::Grant(grant) => WorkDeclaredSlot::Grant {
                mob: grant.mob.clone(),
                name: grant.name.clone(),
            },
            Self::Succession(succession) => WorkDeclaredSlot::Succession {
                mob: succession.mob.clone(),
                work: succession.work.clone(),
                earlier: succession.earlier.clone(),
                later: member,
            },
        })
    }

    const fn kind(&self) -> kernel::WorkDeclaredRowKind {
        match self {
            Self::Grant(_) => kernel::WorkDeclaredRowKind::Grant,
            Self::Succession(_) => kernel::WorkDeclaredRowKind::Succession,
        }
    }
}

/// What a second declaration would stand in the place of: for a grant its
/// mob and the host's name for it; for a succession its mob, its work, its
/// earlier party and its later member.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkDeclaredSlot {
    /// The slot of a grant.
    Grant {
        /// The mob's id.
        mob: String,
        /// The host's name for the grant.
        name: WorkGrantRef,
    },
    /// The slot of a succession.
    Succession {
        /// The mob's id.
        mob: String,
        /// The work item of the responsibility.
        work: WorkItemId,
        /// The party that held the responsibility.
        earlier: WorkOrderParty,
        /// The member that succeeds it.
        later: WorkOwnerKey,
    },
}

impl WorkDeclaredSlot {
    /// The slot of the grant `name` of `mob`.
    pub fn grant(mob: impl Into<String>, name: WorkGrantRef) -> Self {
        Self::Grant {
            mob: mob.into(),
            name,
        }
    }

    /// The slot of the succession of `earlier` by the member `later` of
    /// `mob` on the responsibility for `work`.
    pub fn succession(
        mob: impl Into<String>,
        work: WorkItemId,
        earlier: WorkOrderParty,
        later: WorkOwnerKey,
    ) -> Self {
        Self::Succession {
            mob: mob.into(),
            work,
            earlier,
            later,
        }
    }
}

/// One row of the record: what it declares, its generation (the record's
/// revision at the write that made it), and whether a take-over used it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkDeclaredRow {
    /// What the row declares.
    pub content: WorkDeclaredContent,
    /// Its generation.
    pub generation: u64,
    /// Whether a take-over used the row ([`WorkDeclaredRows::use_succession`]).
    /// Only a succession is used. A used row stays in the record until it
    /// is withdrawn, replaced or released; it is in no image, admits no
    /// second take-over, and the same declaration again makes a new row.
    pub used: bool,
}

impl WorkDeclaredRow {
    /// A row no take-over used.
    pub const fn new(content: WorkDeclaredContent, generation: u64) -> Self {
        Self {
            content,
            generation,
            used: false,
        }
    }

    /// A row a take-over used, as a record holds it.
    pub const fn new_used(content: WorkDeclaredContent, generation: u64) -> Self {
        Self {
            content,
            generation,
            used: true,
        }
    }
}

/// What a realm's record holds: its revision and its rows. Rows are in one
/// fixed order where the shell makes the value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct WorkDeclaredRecord {
    /// Moved by every write that changes a row; 0 while none did.
    pub revision: u64,
    /// The rows.
    pub rows: Vec<WorkDeclaredRow>,
}

impl WorkDeclaredRecord {
    /// A record.
    pub const fn new(revision: u64, rows: Vec<WorkDeclaredRow>) -> Self {
        Self { revision, rows }
    }
}

/// What the owner read of the realm's record.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredRecordRead {
    /// The record holds this document.
    Document(WorkDeclaredRecord),
    /// The record holds no document: no row was ever written.
    NoDocument,
    /// The read failed, or the record holds a document this release does
    /// not read.
    NotReadable,
}

/// What a host declares, before the seat it is pinned to is read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkDeclaration {
    mob: String,
    what: Declared,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Declared {
    Grant {
        name: WorkGrantRef,
        member: WorkOwnerKey,
        work: WorkItemId,
        scope: WorkDecisionScope,
        terms: Option<Box<WorkDecisionTerms>>,
    },
    Succession {
        work: WorkItemId,
        earlier: WorkOrderParty,
        later: WorkOwnerKey,
        basis: WorkDeclaredSuccessionBasis,
    },
}

impl WorkDeclaration {
    /// The grant `name`: the mob member `member` may decide about `scope`
    /// for `work`.
    ///
    /// # Errors
    /// Where `member` names no mob member, and where `name` is longer than
    /// [`WORK_DECLARED_GRANT_NAME_MAX_BYTES`].
    pub fn grant(
        name: WorkGrantRef,
        member: WorkOwnerKey,
        work: WorkItemId,
        scope: WorkDecisionScope,
    ) -> Result<Self, WorkGraphError> {
        Ok(Self {
            mob: member_mob(&member)?,
            what: Declared::Grant {
                name: grant_name(name)?,
                member,
                work,
                scope,
                terms: None,
            },
        })
    }

    /// Restrict this member grant to explicit agent terms. A succession
    /// cannot confer a decision grant.
    pub fn with_terms(mut self, terms: WorkDecisionTerms) -> Result<Self, WorkGraphError> {
        terms.validate_member_terms()?;
        let Declared::Grant { terms: current, .. } = &mut self.what else {
            return Err(WorkGraphError::InvalidInput(
                "a succession cannot carry decision terms".into(),
            ));
        };
        *current = Some(Box::new(terms));
        Ok(self)
    }

    /// The succession: the mob member `later` succeeds `earlier` on the
    /// responsibility for `work`.
    ///
    /// # Errors
    /// Where `later` names no mob member.
    pub fn succession(
        work: WorkItemId,
        earlier: WorkOrderParty,
        later: WorkOwnerKey,
        basis: WorkDeclaredSuccessionBasis,
    ) -> Result<Self, WorkGraphError> {
        Ok(Self {
            mob: member_mob(&later)?,
            what: Declared::Succession {
                work,
                earlier,
                later,
                basis,
            },
        })
    }

    /// The id of the mob the declaration is for.
    pub fn mob(&self) -> &str {
        &self.mob
    }

    /// The member the declaration names: the one whose seat the owner
    /// reads.
    pub fn member(&self) -> &WorkOwnerKey {
        match &self.what {
            Declared::Grant { member, .. } => member,
            Declared::Succession { later, .. } => later,
        }
    }

    /// The slot the declaration stands in.
    pub fn slot(&self) -> WorkDeclaredSlot {
        match &self.what {
            Declared::Grant { name, .. } => WorkDeclaredSlot::Grant {
                mob: self.mob.clone(),
                name: name.clone(),
            },
            Declared::Succession {
                work,
                earlier,
                later,
                ..
            } => WorkDeclaredSlot::Succession {
                mob: self.mob.clone(),
                work: work.clone(),
                earlier: earlier.clone(),
                later: later.clone(),
            },
        }
    }

    /// Whether the declaration is a succession that rests on the earlier
    /// seat's end ([`WorkDeclaredSuccessionBasis::SeatEnded`]): the one
    /// declaration for which the owner reads, in the step that declares,
    /// whether that seat has ended ([`WorkDeclaredRows::declare`]).
    pub fn rests_on_seat_end(&self) -> bool {
        matches!(
            self.what,
            Declared::Succession {
                basis: WorkDeclaredSuccessionBasis::SeatEnded,
                ..
            }
        )
    }

    /// The earlier party of a succession; `None` for a grant.
    pub fn earlier(&self) -> Option<&WorkOrderParty> {
        match &self.what {
            Declared::Grant { .. } => None,
            Declared::Succession { earlier, .. } => Some(earlier),
        }
    }

    const fn kind(&self) -> kernel::WorkDeclaredRowKind {
        match self.what {
            Declared::Grant { .. } => kernel::WorkDeclaredRowKind::Grant,
            Declared::Succession { .. } => kernel::WorkDeclaredRowKind::Succession,
        }
    }

    /// What the declaration declares, pinned to `seat`.
    fn pinned(&self, seat: WorkMemberSeat) -> Result<WorkDeclaredContent, WorkGraphError> {
        match &self.what {
            Declared::Grant {
                name,
                member,
                work,
                scope,
                terms,
            } => {
                let mut grant = WorkDeclaredGrant::new(
                    name.clone(),
                    WorkOrderParty::mob_member(member.clone(), seat)?,
                    work.clone(),
                    scope.clone(),
                )?;
                grant.terms = terms.clone();
                Ok(WorkDeclaredContent::Grant(grant))
            }
            Declared::Succession {
                work,
                earlier,
                later,
                basis,
            } => Ok(WorkDeclaredContent::Succession(
                WorkDeclaredSuccession::new(
                    work.clone(),
                    earlier.clone(),
                    WorkOrderParty::mob_member(later.clone(), seat)?,
                    *basis,
                )?,
            )),
        }
    }
}

/// What the owner read, inside the record's serialization, of the mob that
/// stands under an id now. A mob stands where it is loaded or stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredMobStanding {
    /// No mob stands under the id.
    NoMob,
    /// A mob stands under the id, in this incarnation.
    Stands(MobIncarnationId),
    /// It could not be read whether a mob stands under the id.
    NotKnown,
}

/// How a write of the record ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkDeclaredWriteOutcome {
    /// Known to have written.
    Written,
    /// Known not to have written.
    NotWritten,
    /// The write's own call did not say whether it committed.
    OutcomeNotKnown,
}

/// What a host that keeps its record with the declared rows machine
/// answers a take-over that asked the use of a succession
/// ([`crate::WorkRegisterHostFacts::use_succession`]), from the machine's
/// own words: one mapping, so that no host decides it again.
impl WorkSuccessionUseAnswer {
    /// The answer where the machine refused the use
    /// ([`WorkDeclaredRows::use_succession`]) as `refused`.
    ///
    /// The three words of a use are the answer's own refusals. A launch
    /// that speaks for no composition and a host whose records keep
    /// nothing serve no use. A use refused because the latest read did not
    /// state whether the launch speaks, or because the record could not be
    /// read, is not known: a reading that was not made refuses nothing.
    /// The other words are no words of a use, and read as not known too.
    pub fn of_refused_use(refused: WorkDeclaredRowsRefusal) -> Self {
        match refused {
            WorkDeclaredRowsRefusal::NoSuchRow => {
                Self::Refused(WorkSuccessionUseRefusal::NoSuchRow)
            }
            WorkDeclaredRowsRefusal::AlreadyUsed => {
                Self::Refused(WorkSuccessionUseRefusal::AlreadyUsed)
            }
            WorkDeclaredRowsRefusal::ReleaseOwed => {
                Self::Refused(WorkSuccessionUseRefusal::ReleaseOwed)
            }
            WorkDeclaredRowsRefusal::CandidateLaunch
            | WorkDeclaredRowsRefusal::RecordsKeepNothing => Self::NotServed,
            WorkDeclaredRowsRefusal::SpeakingNotRead
            | WorkDeclaredRowsRefusal::RecordNotReadable
            | WorkDeclaredRowsRefusal::MemberNotSeated
            | WorkDeclaredRowsRefusal::SeatNotKnown
            | WorkDeclaredRowsRefusal::EarlierSeatNotEnded
            | WorkDeclaredRowsRefusal::NameInUse
            | WorkDeclaredRowsRefusal::TooManyRows => Self::NotKnown,
        }
    }

    /// The answer where the write the machine asked for a use ended as
    /// `outcome`: written only where the write is known to have written.
    /// A write that is known not to have written left the row as it was,
    /// and one with no known outcome leaves it out of every image until
    /// the record is read again; neither is a refusal, and the same input
    /// is made again.
    pub fn of_write_end(outcome: WorkDeclaredWriteOutcome) -> Self {
        match outcome {
            WorkDeclaredWriteOutcome::Written => Self::Written,
            WorkDeclaredWriteOutcome::NotWritten | WorkDeclaredWriteOutcome::OutcomeNotKnown => {
                Self::NotKnown
            }
        }
    }
}

// ----------------------------------------------------------------------
// The image, and the shell's answers
// ----------------------------------------------------------------------

/// The rows the loads of the host's mobs answer from, as the machine stated
/// them, or that it stated none.
///
/// Only [`WorkDeclaredRows`] makes this value, and only from an answer of
/// the machine. A row is in the image while the record holds it, no
/// take-over used it, no write takes it out or marks it as used, and no
/// release of it is owed: it leaves the image where such a write begins,
/// and a row a write makes enters only where that write is known to have
/// written. No image is stated before the record was read, after a read
/// that failed, and after a read that did not state whether the launch
/// speaks. A launch that speaks for no composition is stated an image of
/// no row.
///
/// The image also names every row of the record it leaves out, with the
/// reason ([`WorkDeclaredLeftOutRow`]), so that a load can tell "the
/// record holds no such row" from "the record holds it and the image
/// leaves it out, for this reason". And it carries its order
/// ([`WorkDeclaredImageOrder`]):
/// a load is never brought back to an image older than the one it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkDeclaredImage {
    rows: Option<Vec<WorkDeclaredRow>>,
    left_out: Vec<WorkDeclaredLeftOutRow>,
    order: WorkDeclaredImageOrder,
}

/// Why an image leaves a row out.
///
/// A row can stand in more than one of the machine's sets. An image names
/// ONE reason for it, the first that applies in this order: open under a
/// write, then used, then release owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkDeclaredLeftOut {
    /// A write of the record is under way, or ended with no known outcome,
    /// and it makes the row, takes it out or marks it as used. Whether the
    /// record holds the row as before is not known until the write's end
    /// is known or the record is read again.
    OpenUnderAWrite,
    /// A take-over used the row. It stays in the record as used. A used
    /// row is not a withdrawn row: it gives its later party the one
    /// take-over its use was written for until that take-over is made. A
    /// host that takes a succession back, used or not, withdraws it.
    Used,
    /// The release of the row is owed: it could not be read whether a mob
    /// stands under its mob's id. Nothing is known of its seat by this:
    /// the incarnation may stand.
    ReleaseOwed,
}

/// A row an image leaves out, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkDeclaredLeftOutRow {
    /// The row. One a write under way makes has the generation that write
    /// would give it.
    pub row: WorkDeclaredRow,
    /// Why the image leaves it out.
    pub reason: WorkDeclaredLeftOut,
}

/// The order of an image among the images one run of
/// [`WorkDeclaredRows`] states: the record's revision it was stated at,
/// and its step among the images stated at that revision. A later image
/// compares greater. An image that states no rows carries the revision of
/// the image before it.
///
/// It orders the images of ONE run: a load is brought to the images of the
/// one shell its host runs. A record's revision does not go back inside a
/// run, so an image of a lower revision is an older image; the shell
/// states none for a read below the highest revision the run read as a
/// record or wrote ([`WorkDeclaredRows::adopt_record`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[non_exhaustive]
pub struct WorkDeclaredImageOrder {
    /// The record's revision the image was stated at.
    pub revision: u64,
    /// Its step among the images stated at that revision, from 1.
    pub step: u64,
}

impl WorkDeclaredImage {
    /// Whether the machine stated an image. Where it stated none, no load
    /// may answer from the rows it held before.
    pub const fn is_stated(&self) -> bool {
        self.rows.is_some()
    }

    /// The rows of the image; `None` where none is stated.
    pub fn rows(&self) -> Option<&[WorkDeclaredRow]> {
        self.rows.as_deref()
    }

    /// The rows of the image that are declared for `mob`; `None` where no
    /// image is stated.
    pub fn rows_of<'a>(
        &'a self,
        mob: &'a str,
    ) -> Option<impl Iterator<Item = &'a WorkDeclaredRow> + 'a> {
        self.rows
            .as_ref()
            .map(move |rows| rows.iter().filter(move |row| row.content.mob() == mob))
    }

    /// The rows the image leaves out, with the reason of each. Empty where
    /// no image is stated.
    pub fn left_out(&self) -> &[WorkDeclaredLeftOutRow] {
        &self.left_out
    }

    /// The rows declared for `mob` that the image leaves out.
    pub fn left_out_of<'a>(
        &'a self,
        mob: &'a str,
    ) -> impl Iterator<Item = &'a WorkDeclaredLeftOutRow> + 'a {
        self.left_out
            .iter()
            .filter(move |left| left.row.content.mob() == mob)
    }

    /// The image's order among the images of its run.
    pub const fn order(&self) -> WorkDeclaredImageOrder {
        self.order
    }
}

/// How a read of the record ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredRecordAnswer {
    /// The rows are the record, at this revision.
    Adopted {
        /// The record's revision.
        revision: u64,
        /// The image.
        image: WorkDeclaredImage,
    },
    /// The rows are the record, at this revision, and the read did not
    /// state whether the launch speaks ([`WorkDeclaredSpeaking::NotRead`]):
    /// no image is stated, and no change is taken until a read states it.
    AdoptedSpeakingNotRead {
        /// The record's revision.
        revision: u64,
        /// The image: none is stated.
        image: WorkDeclaredImage,
    },
    /// No row is known, and no image is stated: the read failed, or it
    /// found a revision below the highest this run read as a record or
    /// wrote.
    HeldNotReadable {
        /// The image: none is stated.
        image: WorkDeclaredImage,
    },
}

impl WorkDeclaredRecordAnswer {
    /// The image the read left.
    pub const fn image(&self) -> &WorkDeclaredImage {
        match self {
            Self::Adopted { image, .. }
            | Self::AdoptedSpeakingNotRead { image, .. }
            | Self::HeldNotReadable { image } => image,
        }
    }
}

/// A write of the record the machine asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkDeclaredWrite {
    /// The record to write: at the next revision, with the row the change
    /// makes, without the rows it takes out, and with the row it marks as
    /// used stated as used.
    pub record: WorkDeclaredRecord,
    /// The row the change makes, if it makes one.
    pub made: Option<WorkDeclaredRow>,
    /// The rows the change takes out.
    pub taken_out: Vec<WorkDeclaredRow>,
    /// The row the change marks as used, if it is a use.
    pub used: Option<WorkDeclaredRow>,
    /// The image while the write is under way: without the rows the change
    /// takes out or marks as used, and without the row it makes.
    pub image: WorkDeclaredImage,
}

/// What a declaration is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredDeclareAnswer {
    /// The slot holds an unused row of the declared authority. Nothing is
    /// written.
    Unchanged {
        /// The row that stands.
        row: WorkDeclaredRow,
    },
    /// Write the record and report how the write ended
    /// ([`WorkDeclaredRows::write_ended`]).
    WriteRequested(WorkDeclaredWrite),
}

/// What a withdrawal is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredWithdrawAnswer {
    /// The slot holds no row. Nothing is written.
    NothingToWithdraw,
    /// Write the record and report how the write ended.
    WriteRequested(WorkDeclaredWrite),
}

/// What a use of a succession is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredUseAnswer {
    /// Write the record and report how the write ended. The row is used
    /// where that write is known to have written, and only then.
    WriteRequested(WorkDeclaredWrite),
}

/// A release that is owed: rows of `mob` pinned to a seat of `incarnation`
/// stayed in the record because it could not be read whether a mob stands
/// under the id.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkDeclaredOwedRelease {
    /// The mob's id.
    pub mob: String,
    /// The incarnation whose rows the release would take out.
    pub incarnation: MobIncarnationId,
}

/// What a release with a mob is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredReleaseAnswer {
    /// No row leaves with the mob. Nothing is written.
    RowsKept {
        /// The image. A row the release names whose earlier release was
        /// owed, and whose own incarnation was now read to stand, is in it
        /// again.
        image: WorkDeclaredImage,
    },
    /// It could not be read whether a mob stands under the id, and the
    /// record holds rows the release names. None leaves the record and
    /// nothing is written: the release is owed
    /// ([`WorkDeclaredRows::owed_releases`]), and the owner asks it again
    /// where the standing reads.
    Owed {
        /// The image: without the rows the release would take out.
        image: WorkDeclaredImage,
    },
    /// Write the record and report how the write ended.
    WriteRequested(WorkDeclaredWrite),
}

/// What the end of a write is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkDeclaredWriteEndAnswer {
    /// The record changed, at this revision.
    Landed {
        /// The record's revision.
        revision: u64,
        /// The image.
        image: WorkDeclaredImage,
    },
    /// The record did not change.
    DidNotLand {
        /// The image: every row of the record, as before the change.
        image: WorkDeclaredImage,
    },
    /// The rows of the write stay open until the record is read again
    /// ([`WorkDeclaredRows::adopt_record`]), and nothing else is taken
    /// before that read.
    LeftOpen {
        /// The image until then: without the rows the write takes out, and
        /// without the row it makes.
        image: WorkDeclaredImage,
    },
}

impl WorkDeclaredWriteEndAnswer {
    /// The image the end of the write left.
    pub const fn image(&self) -> &WorkDeclaredImage {
        match self {
            Self::Landed { image, .. } | Self::DidNotLand { image } | Self::LeftOpen { image } => {
                image
            }
        }
    }
}

// ----------------------------------------------------------------------
// References: one text per typed value
// ----------------------------------------------------------------------

/// One text for a list of texts: each part behind its length.
fn joined(parts: &[&str]) -> String {
    let mut text = String::new();
    for part in parts {
        text.push_str(&part.len().to_string());
        text.push(':');
        text.push_str(part);
    }
    text
}

/// One text for a party.
fn party_text(party: &WorkOrderParty) -> Result<String, WorkDeclaredRowsFault> {
    serde_json::to_string(party)
        .map_err(|error| WorkDeclaredRowsFault::State(format!("a party with no text: {error}")))
}

/// The reference of a slot.
fn slot_ref(slot: &WorkDeclaredSlot) -> Result<String, WorkDeclaredRowsFault> {
    Ok(match slot {
        WorkDeclaredSlot::Grant { mob, name } => joined(&["grant", mob.as_str(), name.as_str()]),
        WorkDeclaredSlot::Succession {
            mob,
            work,
            earlier,
            later,
        } => {
            let earlier = party_text(earlier)?;
            let later = later.canonical();
            joined(&[
                "succession",
                mob.as_str(),
                work.as_str(),
                earlier.as_str(),
                later.as_str(),
            ])
        }
    })
}

/// The reference of a row: one text for a slot at a generation.
fn row_ref(slot: &str, generation: u64) -> String {
    let generation = generation.to_string();
    joined(&[slot, generation.as_str()])
}

/// The authority of a row: one text for what it gives and to which seat.
fn authority_text(content: &WorkDeclaredContent) -> Result<String, WorkDeclaredRowsFault> {
    Ok(match content {
        WorkDeclaredContent::Grant(grant) => {
            let holder = party_text(&grant.holder)?;
            let mut parts = vec![holder.as_str(), grant.work.as_str()];
            parts.extend(grant.scope.topics().map(|topic| topic.as_str()));
            // Legacy text starts with the decimal length of the holder.
            // Keep the restricted domain disjoint even for adversarial topics.
            if let Some(terms) = grant.terms() {
                let encoded = serde_json::to_string(terms)
                    .map_err(|error| WorkDeclaredRowsFault::State(error.to_string()))?;
                parts.push(&encoded);
                format!("terms.v1:{}", joined(&parts))
            } else {
                joined(&parts)
            }
        }
        WorkDeclaredContent::Succession(succession) => {
            let later = party_text(&succession.later)?;
            joined(&[later.as_str(), succession.basis.text()])
        }
    })
}

/// The mob incarnation of a seat, as the machine holds it.
fn incarnation_ref(seat: WorkMemberSeat) -> String {
    seat.mob_incarnation.to_string()
}

/// One declared rows lifecycle machine, for one host realm and one run.
pub struct WorkDeclaredRows {
    authority: kernel::WorkDeclaredRowsLifecycleMachineAuthority,
    /// The typed row of each reference the machine holds. Nothing is
    /// decided from it.
    rows: BTreeMap<String, WorkDeclaredRow>,
    /// The order of the latest image this run stated.
    order: WorkDeclaredImageOrder,
}

// The owner of a host's record keeps this value behind a lock that the
// tasks of the host share, which needs the value to be sent between
// threads. A build in which it is not fails here.
const _: fn() = || {
    fn sent_between_threads<T: Send>() {}
    sent_between_threads::<WorkDeclaredRows>();
};

impl Default for WorkDeclaredRows {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for WorkDeclaredRows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        f.debug_struct("WorkDeclaredRows")
            .field("phase", &state.phase())
            .field("revision", &state.revision)
            .field("rows", &state.declared_set.len())
            .field("image_known", &state.image_known)
            .finish()
    }
}

impl WorkDeclaredRows {
    /// A machine for a run that is not opened.
    pub fn new() -> Self {
        Self {
            authority: kernel::WorkDeclaredRowsLifecycleMachineAuthority::new(),
            rows: BTreeMap::new(),
            order: WorkDeclaredImageOrder::default(),
        }
    }

    fn state(&self) -> &State {
        self.authority.state()
    }

    /// Give the machine ONE input and take its answer: no effect, or one.
    /// An input the machine answers as no input of its lifecycle is the
    /// caller's fault and is answered as one.
    fn give(&mut self, input: Input) -> Result<Option<Effect>, WorkDeclaredRowsFault> {
        let transition =
            kernel::WorkDeclaredRowsLifecycleMachineMutator::apply(&mut self.authority, input)
                .map_err(|error| WorkDeclaredRowsFault::NoArm(format!("{error:?}")))?;
        let mut effects = transition.into_effects().into_iter();
        let effect = effects.next();
        if let Some(second) = effects.next() {
            return Err(WorkDeclaredRowsFault::State(format!(
                "a second answer to one input: {second:?}"
            )));
        }
        match effect {
            Some(Effect::InputInvalid { reason }) => Err(WorkDeclaredRowsFault::Invalid(
                WorkDeclaredRowsInvalid::from_machine(reason),
            )),
            effect => Ok(effect),
        }
    }

    /// The fault of an answer the shell does not read for `input`.
    fn unread(input: &'static str, answer: Option<Effect>) -> WorkDeclaredRowsFault {
        WorkDeclaredRowsFault::Answer {
            input,
            answer: answer.map_or_else(|| "no answer".to_string(), |effect| format!("{effect:?}")),
        }
    }

    /// Drop the typed row of every reference the machine holds no more.
    fn forget_dropped_rows(&mut self) {
        let held = &self.authority.state().row_slot;
        self.rows
            .retain(|reference, _| held.contains_key(reference));
    }

    /// The typed row of a reference the machine holds, with whether the
    /// machine holds it as used.
    fn typed(&self, reference: &str) -> Result<WorkDeclaredRow, WorkDeclaredRowsFault> {
        let mut row = self.rows.get(reference).cloned().ok_or_else(|| {
            WorkDeclaredRowsFault::State(format!("no typed row under {reference:?}"))
        })?;
        row.used = self.state().used_rows.contains(reference);
        Ok(row)
    }

    /// The typed rows of `references`, in the order of the references.
    fn typed_rows(
        &self,
        references: &BTreeSet<String>,
    ) -> Result<Vec<WorkDeclaredRow>, WorkDeclaredRowsFault> {
        references
            .iter()
            .map(|reference| self.typed(reference))
            .collect()
    }

    /// The order of the next image: one step on at `revision`, the first
    /// step at another revision. An image that states no rows (`None`)
    /// stands at the revision of the image before it.
    fn next_order(&mut self, revision: Option<u64>) -> WorkDeclaredImageOrder {
        let revision = revision.unwrap_or(self.order.revision);
        self.order = if revision == self.order.revision {
            WorkDeclaredImageOrder {
                revision,
                step: self.order.step.saturating_add(1),
            }
        } else {
            WorkDeclaredImageOrder { revision, step: 1 }
        };
        self.order
    }

    /// An image that states no rows.
    fn no_image(&mut self) -> WorkDeclaredImage {
        WorkDeclaredImage {
            rows: None,
            left_out: Vec::new(),
            order: self.next_order(None),
        }
    }

    /// The image the machine stated with `references`, with the rows of
    /// the record it leaves out and why: read from the machine's state as
    /// it stands after the answer that stated the image.
    fn image_of(
        &mut self,
        references: &BTreeSet<String>,
    ) -> Result<WorkDeclaredImage, WorkDeclaredRowsFault> {
        let rows = self.typed_rows(references)?;
        let state = self.state();
        let mut left_out = Vec::new();
        for reference in state.declared_set.iter().chain(&state.open_declared) {
            if references.contains(reference) {
                continue;
            }
            let reason = if state.open_withdrawn.contains(reference)
                || state.open_used.contains(reference)
                || state.open_declared.contains(reference)
            {
                WorkDeclaredLeftOut::OpenUnderAWrite
            } else if state.used_rows.contains(reference) {
                WorkDeclaredLeftOut::Used
            } else if state.release_owed.contains(reference) {
                WorkDeclaredLeftOut::ReleaseOwed
            } else {
                // The image of a launch that speaks for no composition
                // holds no row, and no reading of the machine leaves one
                // out.
                continue;
            };
            left_out.push(WorkDeclaredLeftOutRow {
                row: self.typed(reference)?,
                reason,
            });
        }
        let revision = state.revision;
        Ok(WorkDeclaredImage {
            rows: Some(rows),
            left_out,
            order: self.next_order(Some(revision)),
        })
    }

    /// The write the machine asked for at `revision`, with the image it
    /// stated.
    fn write_of(
        &mut self,
        revision: u64,
        image: &BTreeSet<String>,
    ) -> Result<WorkDeclaredWrite, WorkDeclaredRowsFault> {
        let state = self.state();
        let written: BTreeSet<String> = state
            .declared_set
            .difference(&state.open_withdrawn)
            .chain(state.open_declared.iter())
            .cloned()
            .collect();
        // The record to write states the row this write marks as used.
        let rows = written
            .iter()
            .map(|reference| {
                let mut row = self.typed(reference)?;
                row.used = row.used || state.open_used.contains(reference);
                Ok(row)
            })
            .collect::<Result<Vec<_>, WorkDeclaredRowsFault>>()?;
        let used = self
            .typed_rows(&state.open_used)?
            .into_iter()
            .next()
            .map(|mut row| {
                row.used = true;
                row
            });
        let made = self.typed_rows(&state.open_declared)?.into_iter().next();
        let taken_out = self.typed_rows(&state.open_withdrawn)?;
        let image = self.image_of(image)?;
        Ok(WorkDeclaredWrite {
            record: WorkDeclaredRecord { revision, rows },
            made,
            taken_out,
            used,
            image,
        })
    }

    // ------------------------------------------------------------------
    // The run and the record
    // ------------------------------------------------------------------

    /// The run opens. `keeps_document` is whether the host's records keep
    /// the realm's document, `row_limit` the number of rows of one kind,
    /// over the whole realm, at which no further row of that kind is
    /// declared. Whether the launch speaks is no fact of the open: each
    /// read of the record states it ([`Self::adopt_record`]).
    pub fn open(
        &mut self,
        keeps_document: bool,
        row_limit: u64,
    ) -> Result<(), WorkDeclaredRowsFault> {
        match self.give(Input::Open {
            keeps_document,
            row_limit,
        })? {
            None => Ok(()),
            other => Err(Self::unread("open", other)),
        }
    }

    /// Whether the launch speaks for its composition, as the latest read
    /// of the record stated it; [`WorkDeclaredSpeaking::NotRead`] before
    /// the first read, while no read has ended since the last began, after
    /// a read that failed, and after a read that did not state it.
    pub fn speaking(&self) -> WorkDeclaredSpeaking {
        WorkDeclaredSpeaking::from_machine(self.state().speaking)
    }

    /// Whether a write ended with no known outcome and the record was not
    /// read since: nothing but [`Self::adopt_record`] is taken.
    pub fn is_unresolved(&self) -> bool {
        self.state().phase() == Phase::Unresolved
    }

    /// Whether a change is inside its record's write: the machine asked
    /// for a write and [`Self::write_ended`] was not given since. The next
    /// input is that write's end, or a read ([`Self::adopt_record`]), which
    /// takes the write as ended with no known outcome.
    pub fn is_writing(&self) -> bool {
        self.state().phase() == Phase::Writing
    }

    /// The releases that are owed: for each mob and incarnation, rows that
    /// stayed in the record because a release could not read whether a mob
    /// stands under the id ([`WorkDeclaredReleaseAnswer::Owed`]). They are
    /// in no image. The owner asks each again
    /// ([`Self::release_with_mob`], with that incarnation as the one that
    /// ended) at the next point where the standing reads, and before it
    /// brings a load of that mob to an image: after a read of the record,
    /// at a load of the mob, and at a create under the id. An owed release
    /// is kept across reads of the record and ends where a release that
    /// read the standing takes the rows out or keeps them, or a withdrawal
    /// or a replacement removes them. While the record is not readable the
    /// owed releases are kept and none is listed. They are held by this
    /// value and not by the record: an owed release ENDS WITH THE RUN, and
    /// a run that ends does not hand it to the next one. So the owner, at
    /// the start of a run, after its first read that ends as a record and
    /// before it brings any load to an image, asks a release for each mob
    /// and incarnation the record's rows name, with what it reads of the
    /// mob that stands under the id.
    pub fn owed_releases(&self) -> Vec<WorkDeclaredOwedRelease> {
        let mut owed: Vec<WorkDeclaredOwedRelease> = Vec::new();
        for reference in &self.state().release_owed {
            // An owed release whose row the record no longer holds is
            // dropped at the next read that ends as a record.
            let Some(row) = self.rows.get(reference) else {
                continue;
            };
            let release = WorkDeclaredOwedRelease {
                mob: row.content.mob().to_string(),
                incarnation: row.content.seat().mob_incarnation,
            };
            if !owed.contains(&release) {
                owed.push(release);
            }
        }
        owed
    }

    /// Hand in what the owner read of the record, and whether the launch
    /// speaks for its composition, read for this read
    /// ([`WorkDeclaredSpeaking`] says which form a host hands in). Every
    /// row is exchanged for the record, what the last read stated of the
    /// launch is dropped, and what a write left open is cleared. Made
    /// before every change, at every load of a mob and at every read of
    /// the rows: the answer's image is what the loads are brought to.
    ///
    /// A read is taken in every phase of an opened run but inside another
    /// read. Over a write under way it is taken as that write's end with no
    /// known outcome: the record as read decides what the write did, and a
    /// later [`Self::write_ended`] for that write is a fault. That holds
    /// only for a read made after that write's own call ended or can no
    /// longer commit, inside the record's serialization: the owner hands
    /// in no read that a write still under way can overtake. So a write
    /// whose end was never reported does not hold the run. An owner still
    /// reports every end it reaches, and where it cannot reach one (its
    /// task is dropped inside the write) it reports
    /// [`WorkDeclaredWriteOutcome::OutcomeNotKnown`] from a guard it armed
    /// before the write began.
    ///
    /// A record's revision does not go back inside one run. The machine
    /// holds the highest revision this run read as a record or wrote,
    /// whether or not an image was stated at it, and a read that ends
    /// below it (a document of a lower revision, or no document where the
    /// run read or wrote a record above revision 0) is no record of this
    /// run: it is answered as a read that failed
    /// ([`WorkDeclaredRecordAnswer::HeldNotReadable`]), no image is stated,
    /// and the loads answer "not known" until a read at or above that
    /// revision.
    ///
    /// Every row is built before the read begins, so a row the shell
    /// cannot hand in (none that this module makes) is the call's fault
    /// before the machine is given anything, and never between the read's
    /// begin and its end, where no later call could be taken.
    pub fn adopt_record(
        &mut self,
        read: &WorkDeclaredRecordRead,
        speaking: WorkDeclaredSpeaking,
    ) -> Result<WorkDeclaredRecordAnswer, WorkDeclaredRowsFault> {
        let built = match read {
            WorkDeclaredRecordRead::Document(record) => Some((
                record.revision,
                record
                    .rows
                    .iter()
                    .map(Self::row_input)
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            WorkDeclaredRecordRead::NoDocument => Some((0, Vec::new())),
            WorkDeclaredRecordRead::NotReadable => None,
        };
        match self.give(Input::BeginRecordRead)? {
            None => {}
            other => return Err(Self::unread("adopt_record", other)),
        }
        self.rows.clear();
        let (revision, readable) = match built {
            Some((revision, rows)) => {
                for (reference, row, input) in rows {
                    // A reference that stands twice is no row of a record:
                    // the machine says so, and the row first handed in
                    // keeps the reference.
                    self.rows.entry(reference).or_insert(row);
                    match self.give(input)? {
                        None => {}
                        other => return Err(Self::unread("adopt_record", other)),
                    }
                }
                (revision, true)
            }
            None => (0, false),
        };
        let answer = match self.give(Input::EndRecordRead {
            revision,
            readable,
            speaking: speaking.to_machine(),
        })? {
            Some(Effect::RecordAdopted { revision, image }) => WorkDeclaredRecordAnswer::Adopted {
                revision,
                image: self.image_of(&image)?,
            },
            Some(Effect::RecordAdoptedNoImage { revision }) => {
                WorkDeclaredRecordAnswer::AdoptedSpeakingNotRead {
                    revision,
                    image: self.no_image(),
                }
            }
            Some(Effect::RecordHeldNotReadable) => WorkDeclaredRecordAnswer::HeldNotReadable {
                image: self.no_image(),
            },
            other => return Err(Self::unread("adopt_record", other)),
        };
        self.forget_dropped_rows();
        Ok(answer)
    }

    /// The reference of a row, the row, and the input that hands it in.
    fn row_input(
        row: &WorkDeclaredRow,
    ) -> Result<(String, WorkDeclaredRow, Input), WorkDeclaredRowsFault> {
        let slot = row
            .content
            .slot()
            .map_err(|error| WorkDeclaredRowsFault::State(error.to_string()))?;
        let slot = slot_ref(&slot)?;
        let reference = row_ref(&slot, row.generation);
        let input = Input::AdoptRow {
            row: reference.clone(),
            slot,
            kind: row.content.kind(),
            mob: row.content.mob().to_string(),
            incarnation: incarnation_ref(row.content.seat()),
            authority: authority_text(&row.content)?,
            generation: row.generation,
            used: row.used,
        };
        Ok((reference, row.clone(), input))
    }

    /// The record as the machine holds it: `None` unless the record is
    /// read and no write is under way or open.
    pub fn record(&self) -> Result<Option<WorkDeclaredRecord>, WorkDeclaredRowsFault> {
        let state = self.state();
        if state.phase() != Phase::Read {
            return Ok(None);
        }
        Ok(Some(WorkDeclaredRecord {
            revision: state.revision,
            rows: self.typed_rows(&state.declared_set)?,
        }))
    }

    /// The row the record holds in `slot`, where the record is read. The
    /// owner reads it before a declaration, to say whether the seat of the
    /// row that stands in the slot has ended.
    pub fn row_in(
        &self,
        slot: &WorkDeclaredSlot,
    ) -> Result<Option<WorkDeclaredRow>, WorkDeclaredRowsFault> {
        match self.state().slot_row.get(&slot_ref(slot)?) {
            Some(reference) => self.typed(reference).map(Some),
            None => Ok(None),
        }
    }

    // ------------------------------------------------------------------
    // Changes
    // ------------------------------------------------------------------

    /// The host declares a row. Three raw facts, each read by the owner in
    /// the step that declares:
    ///
    /// - `seat_now`: the seat of the member the declaration names
    ///   ([`WorkDeclaration::member`]);
    /// - `slot_seat_ended`: whether the seat of the row that stands in the
    ///   declaration's slot ([`Self::row_in`]) is known to have ended: false
    ///   where it stands, where that cannot be told and where the slot holds
    ///   no row;
    /// - `earlier_seat`: for a succession that rests on the earlier seat's
    ///   end ([`WorkDeclaration::rests_on_seat_end`]), what the host's own
    ///   record says of the earlier party's seat
    ///   ([`WorkDeclaration::earlier`]). Only "ended" admits it: a seat that
    ///   stands, and one the host cannot tell about, is refused
    ///   ([`WorkDeclaredRowsRefusal::EarlierSeatNotEnded`]), and a record
    ///   that could not be read is refused as a seat that could not be read
    ///   ([`WorkDeclaredRowsRefusal::SeatNotKnown`]). For every other
    ///   declaration the fact is not read.
    ///
    /// A declaration into an empty slot, one in the place of a row whose
    /// seat has ended, and one in the place of a row a take-over used ask
    /// for a write. The row it makes has the next revision as its
    /// generation. A used row is never answered as unchanged: the same
    /// declaration again makes a new row. A row whose release is owed is
    /// not answered as unchanged either: the same declaration again is
    /// refused ([`WorkDeclaredRowsRefusal::ReleaseOwed`]) until the owner
    /// has settled that release.
    pub fn declare(
        &mut self,
        declaration: &WorkDeclaration,
        seat_now: WorkRegisterSeatAnswer,
        slot_seat_ended: bool,
        earlier_seat: WorkSeatEndFact,
    ) -> WorkDeclaredRowsOutcome<WorkDeclaredDeclareAnswer> {
        let slot = slot_ref(&declaration.slot())?;
        let generation = self.state().revision.checked_add(1).ok_or_else(|| {
            WorkDeclaredRowsFault::State("a revision with no next revision".to_string())
        })?;
        let reference = row_ref(&slot, generation);
        let (seat_word, pinned) = match seat_now {
            WorkRegisterSeatAnswer::Seated(seat) => (
                kernel::WorkDeclaredSeatNow::Seated,
                Some(
                    declaration
                        .pinned(seat)
                        .map_err(|error| WorkDeclaredRowsFault::State(error.to_string()))?,
                ),
            ),
            WorkRegisterSeatAnswer::NotSeated => (kernel::WorkDeclaredSeatNow::NotSeated, None),
            WorkRegisterSeatAnswer::NotKnown => (kernel::WorkDeclaredSeatNow::NotKnown, None),
        };
        let (incarnation, authority) = match &pinned {
            Some(content) => (incarnation_ref(content.seat()), authority_text(content)?),
            None => (String::new(), String::new()),
        };
        let earlier_seat = match earlier_seat {
            WorkSeatEndFact::Ended => kernel::WorkDeclaredEarlierSeat::Ended,
            WorkSeatEndFact::Stands | WorkSeatEndFact::CannotTell => {
                kernel::WorkDeclaredEarlierSeat::NotEnded
            }
            WorkSeatEndFact::NotKnown => kernel::WorkDeclaredEarlierSeat::NotKnown,
        };
        match self.give(Input::Declare {
            row: reference.clone(),
            slot: slot.clone(),
            kind: declaration.kind(),
            mob: declaration.mob().to_string(),
            incarnation,
            authority,
            seat_now: seat_word,
            slot_seat_ended,
            rests_on_seat_end: declaration.rests_on_seat_end(),
            earlier_seat,
        })? {
            Some(Effect::RowStands { generation }) => {
                let standing = self.state().slot_row.get(&slot).ok_or_else(|| {
                    WorkDeclaredRowsFault::State("a row stands in a slot that holds none".into())
                })?;
                let row = self.typed(standing)?;
                if row.generation != generation {
                    return Err(WorkDeclaredRowsFault::State(format!(
                        "a row of generation {} answered as of generation {generation}",
                        row.generation
                    )));
                }
                Ok(Ok(WorkDeclaredDeclareAnswer::Unchanged { row }))
            }
            Some(Effect::RecordWriteRequested { revision, image }) => {
                let content = pinned.ok_or_else(|| {
                    WorkDeclaredRowsFault::State(
                        "a write asked for a declaration with no seat".to_string(),
                    )
                })?;
                self.rows
                    .insert(reference, WorkDeclaredRow::new(content, revision));
                Ok(Ok(WorkDeclaredDeclareAnswer::WriteRequested(
                    self.write_of(revision, &image)?,
                )))
            }
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("declare", other)),
        }
    }

    /// The host withdraws the row of `slot`.
    pub fn withdraw(
        &mut self,
        slot: &WorkDeclaredSlot,
    ) -> WorkDeclaredRowsOutcome<WorkDeclaredWithdrawAnswer> {
        match self.give(Input::Withdraw {
            slot: slot_ref(slot)?,
        })? {
            Some(Effect::NothingToWithdraw) => {
                Ok(Ok(WorkDeclaredWithdrawAnswer::NothingToWithdraw))
            }
            Some(Effect::RecordWriteRequested { revision, image }) => Ok(Ok(
                WorkDeclaredWithdrawAnswer::WriteRequested(self.write_of(revision, &image)?),
            )),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("withdraw", other)),
        }
    }

    /// A take-over uses the succession of `slot` at `generation`: the row
    /// the host's answer about the succession stood on. A use is one write
    /// of the record that marks the row as used, and it comes BEFORE the
    /// take-over: the take-over is made only where that write is known to
    /// have written. The row leaves the image where the write begins.
    /// Where the write is known not to have written, the row is not used,
    /// is in the image again, and nothing was taken over. Where its
    /// outcome is not known, the row stays out of the image until the
    /// record is read again and the take-over is not made: it is asked
    /// again after that read.
    ///
    /// A row is used once. A second use of it is refused
    /// ([`WorkDeclaredRowsRefusal::AlreadyUsed`]), and so is a use that
    /// names a generation the slot does not hold: one that was withdrawn,
    /// replaced or released, or never stood
    /// ([`WorkDeclaredRowsRefusal::NoSuchRow`]). A row whose release is
    /// owed is in force for nobody, and a use of it is refused
    /// ([`WorkDeclaredRowsRefusal::ReleaseOwed`]). A used row stays in the
    /// record, as used, until it is withdrawn, replaced or released; the
    /// same declaration again makes a new row of a new generation, and the
    /// used generation is refused for good.
    ///
    /// A used row is not a withdrawn row: it gives its later party the one
    /// take-over its use was written for until that take-over is made. A
    /// host that takes a succession back, used or not, withdraws it
    /// ([`Self::withdraw`]).
    pub fn use_succession(
        &mut self,
        slot: &WorkDeclaredSlot,
        generation: u64,
    ) -> WorkDeclaredRowsOutcome<WorkDeclaredUseAnswer> {
        let slot = slot_ref(slot)?;
        match self.give(Input::UseRow {
            row: row_ref(&slot, generation),
            slot,
        })? {
            Some(Effect::RecordWriteRequested { revision, image }) => Ok(Ok(
                WorkDeclaredUseAnswer::WriteRequested(self.write_of(revision, &image)?),
            )),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("use_succession", other)),
        }
    }

    /// The mob `mob` ended. `ended` is the incarnation that ended, where
    /// the owner knows it; `now` what it read, inside the record's
    /// serialization, of the mob that stands under the id now.
    ///
    /// The rows of the mob whose seat is of the ended incarnation leave the
    /// record, and where the ended incarnation is not known every row of
    /// the mob does; except a row whose own incarnation stands now. While
    /// it could not be read whether a mob stands under the id
    /// ([`WorkDeclaredMobStanding::NotKnown`]: a read that cannot be made
    /// is not a yes) no row leaves the record. The release is then owed:
    /// the rows it would take out leave the image at once and stay out of
    /// every image, and [`Self::owed_releases`] names them until a release
    /// that read the standing settles them.
    pub fn release_with_mob(
        &mut self,
        mob: &str,
        ended: Option<MobIncarnationId>,
        now: WorkDeclaredMobStanding,
    ) -> WorkDeclaredRowsOutcome<WorkDeclaredReleaseAnswer> {
        let (ended, ended_incarnation) = match ended {
            Some(incarnation) => (kernel::WorkDeclaredMobEnded::Known, incarnation.to_string()),
            None => (kernel::WorkDeclaredMobEnded::NotKnown, String::new()),
        };
        let (mob_now, standing_incarnation) = match now {
            WorkDeclaredMobStanding::NoMob => (kernel::WorkDeclaredMobNow::NoMob, String::new()),
            WorkDeclaredMobStanding::Stands(incarnation) => {
                (kernel::WorkDeclaredMobNow::Stands, incarnation.to_string())
            }
            WorkDeclaredMobStanding::NotKnown => {
                (kernel::WorkDeclaredMobNow::NotKnown, String::new())
            }
        };
        match self.give(Input::ReleaseWithMob {
            mob: mob.to_string(),
            ended,
            ended_incarnation,
            mob_now,
            standing_incarnation,
        })? {
            Some(Effect::RowsKept { image }) => Ok(Ok(WorkDeclaredReleaseAnswer::RowsKept {
                image: self.image_of(&image)?,
            })),
            Some(Effect::ReleaseOwed { image }) => Ok(Ok(WorkDeclaredReleaseAnswer::Owed {
                image: self.image_of(&image)?,
            })),
            Some(Effect::RecordWriteRequested { revision, image }) => Ok(Ok(
                WorkDeclaredReleaseAnswer::WriteRequested(self.write_of(revision, &image)?),
            )),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("release_with_mob", other)),
        }
    }

    /// The write the machine asked for ended as `outcome`.
    pub fn write_ended(
        &mut self,
        outcome: WorkDeclaredWriteOutcome,
    ) -> Result<WorkDeclaredWriteEndAnswer, WorkDeclaredRowsFault> {
        let input = match outcome {
            WorkDeclaredWriteOutcome::Written => Input::WriteWritten,
            WorkDeclaredWriteOutcome::NotWritten => Input::WriteNotWritten,
            WorkDeclaredWriteOutcome::OutcomeNotKnown => Input::WriteOutcomeNotKnown,
        };
        let answer = match self.give(input)? {
            Some(Effect::WriteLanded { revision, image }) => WorkDeclaredWriteEndAnswer::Landed {
                revision,
                image: self.image_of(&image)?,
            },
            Some(Effect::WriteDidNotLand { image }) => WorkDeclaredWriteEndAnswer::DidNotLand {
                image: self.image_of(&image)?,
            },
            Some(Effect::WriteLeftOpen { image }) => WorkDeclaredWriteEndAnswer::LeftOpen {
                image: self.image_of(&image)?,
            },
            other => return Err(Self::unread("write_ended", other)),
        };
        self.forget_dropped_rows();
        Ok(answer)
    }
}
