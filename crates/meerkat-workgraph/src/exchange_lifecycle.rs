//! The shell of the work exchange lifecycle machine.
//!
//! A host declares which mob may offer work orders to which member of
//! another mob: a table of rows, one per pair id. Which rows of that table
//! are in force and at which generation, what a declaration is against the
//! table, the phases of an apply and of a settle, what became of the
//! declaration a launch carried, which seats an apply marked and which use a
//! row admits is decided by the generated `WorkExchangeLifecycleMachine`
//! (`crate::machines::work_exchange_lifecycle`) and nowhere else. This
//! module is the mechanical shell between the owner of a host's exchange
//! and that kernel: [`WorkExchangeLifecycle`] holds one machine for one host
//! realm for the length of a run, hands it typed values as the raw facts it
//! takes, and turns its typed answers into typed values again.
//!
//! It decides nothing and stores nothing. The owner reads and writes the
//! record, reads seats and loads, and reads the graphs; the shell says what
//! was read and reports what the machine answered. A refusal is the
//! machine's ([`WorkExchangeLifecycleRefusal`]); an input the machine
//! answers as no input of its lifecycle is a fault of the caller
//! ([`WorkExchangeFault::Invalid`]).
//!
//! Every type the shell answers with is the shell's own and may grow: the
//! machine's own words (a standing, a verdict, a refusal) are mirrored here
//! variant for variant and are not handed out as the machine's enums.
//!
//! A mob is named here by its id and a member by the name its mob holds it
//! under, both as text: the machine compares them and reads nothing out of
//! them. A row's content (what it discloses and its label) is not held
//! here: the owner keeps it beside the row and states, for a declared row,
//! whether it is the content the row in force holds.
//!
//! The machine takes every input through one exclusive borrow, so a
//! question (`row_standing`, `use_of`, `offer_to`, `sever_may_be_asked`,
//! `table_declared`, `launch_declaration_stands`) borrows the shell
//! exclusively too, though it changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use meerkat_core::service::MobIncarnationId;

use crate::machines::work_exchange_lifecycle as kernel;
use crate::order::{WorkExchangeId, WorkMemberSeat};

use kernel::WorkExchangeLifecycleEffect as Effect;
use kernel::WorkExchangeLifecycleInput as Input;
use kernel::WorkExchangeLifecycleMachineState as State;
use kernel::WorkExchangeLifecyclePhase as Phase;

// ----------------------------------------------------------------------
// The machine's words, as types of the shell's own
//
// Each of these mirrors one enum of the machine, variant for variant. The
// shell answers with its own type and never with the machine's, so that a
// word the machine gains is a variant of a type that says it may grow. The
// conversions match the machine's enum in full: a variant the machine gains
// stops this module's build until its mirror has it.
// ----------------------------------------------------------------------

/// Whether the record was read in this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeRecordReading {
    /// Not read yet, or a read is being handed in.
    NotRead,
    /// Read: the table is the record.
    Read,
    /// Read, and it is no table this release makes: no row is in force.
    Unreadable,
}

impl WorkExchangeRecordReading {
    fn from_machine(word: kernel::WorkExchangeRecordReading) -> Self {
        match word {
            kernel::WorkExchangeRecordReading::NotRead => Self::NotRead,
            kernel::WorkExchangeRecordReading::Read => Self::Read,
            kernel::WorkExchangeRecordReading::Unreadable => Self::Unreadable,
        }
    }
}

/// What became of the declaration the launch carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeLaunchStanding {
    /// The launch carried none.
    Absent,
    /// It was applied at this launch.
    Applied,
    /// It is the applied declaration.
    SameAsApplied,
    /// It is older than the applied declaration, which stands.
    OlderThanApplied,
    /// It has the applied revision and other content.
    ConflictsWithApplied,
    /// It would put a row in force over more withdrawn rows than may stand.
    TooManyWithdrawn,
    /// The launch speaks for no composition and applies nothing.
    NotAppliedByACandidate,
    /// The record could not be read, so nothing was applied over it.
    NotApplied,
}

impl WorkExchangeLaunchStanding {
    fn from_machine(word: kernel::WorkExchangeLaunchStanding) -> Self {
        match word {
            kernel::WorkExchangeLaunchStanding::Absent => Self::Absent,
            kernel::WorkExchangeLaunchStanding::Applied => Self::Applied,
            kernel::WorkExchangeLaunchStanding::SameAsApplied => Self::SameAsApplied,
            kernel::WorkExchangeLaunchStanding::OlderThanApplied => Self::OlderThanApplied,
            kernel::WorkExchangeLaunchStanding::ConflictsWithApplied => Self::ConflictsWithApplied,
            kernel::WorkExchangeLaunchStanding::TooManyWithdrawn => Self::TooManyWithdrawn,
            kernel::WorkExchangeLaunchStanding::NotAppliedByACandidate => {
                Self::NotAppliedByACandidate
            }
            kernel::WorkExchangeLaunchStanding::NotApplied => Self::NotApplied,
        }
    }
}

/// Why a launch was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeLaunchRefusal {
    /// Its declaration holds a row whose other mob is another gateway's.
    RouteNotServed,
    /// Its declaration is newer than the applied one and was not recorded.
    NotRecorded,
    /// The outcome of its record's write is not known.
    OutcomeNotKnown,
}

impl WorkExchangeLaunchRefusal {
    fn from_machine(word: kernel::WorkExchangeLaunchRefusal) -> Self {
        match word {
            kernel::WorkExchangeLaunchRefusal::RouteNotServed => Self::RouteNotServed,
            kernel::WorkExchangeLaunchRefusal::NotRecorded => Self::NotRecorded,
            kernel::WorkExchangeLaunchRefusal::OutcomeNotKnown => Self::OutcomeNotKnown,
        }
    }
}

/// What the owner read of one graph's halves of a withdrawn row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeGraphReading {
    /// The graph was read and holds an open half.
    HoldsOpen,
    /// The graph was read and holds no open half.
    Clear,
    /// The graph's mob is gone, and its realm is not served any more.
    GoneWithItsMob,
}

impl WorkExchangeGraphReading {
    fn into_machine(self) -> kernel::WorkExchangeGraphReading {
        match self {
            Self::HoldsOpen => kernel::WorkExchangeGraphReading::HoldsOpen,
            Self::Clear => kernel::WorkExchangeGraphReading::Clear,
            Self::GoneWithItsMob => kernel::WorkExchangeGraphReading::GoneWithItsMob,
        }
    }
}

/// What a declaration is against the table it was declared over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeDeclarationVerdict {
    /// The applied revision with other rows or other content.
    Conflict,
    /// The applied declaration: nothing is written.
    Unchanged,
    /// A higher revision the table takes: the record is written.
    Step,
    /// A higher revision that puts a row in force over too many withdrawn
    /// rows.
    TooManyWithdrawn,
}

impl WorkExchangeDeclarationVerdict {
    fn from_machine(word: kernel::WorkExchangeDeclarationVerdict) -> Self {
        match word {
            kernel::WorkExchangeDeclarationVerdict::Conflict => Self::Conflict,
            kernel::WorkExchangeDeclarationVerdict::Unchanged => Self::Unchanged,
            kernel::WorkExchangeDeclarationVerdict::Step => Self::Step,
            kernel::WorkExchangeDeclarationVerdict::TooManyWithdrawn => Self::TooManyWithdrawn,
        }
    }
}

/// What an apply that answers did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeApplyOutcome {
    /// The declaration already was the applied one.
    Unchanged,
    /// The declaration is now the applied one.
    Applied,
}

impl WorkExchangeApplyOutcome {
    fn from_machine(word: kernel::WorkExchangeApplyOutcome) -> Self {
        match word {
            kernel::WorkExchangeApplyOutcome::Unchanged => Self::Unchanged,
            kernel::WorkExchangeApplyOutcome::Applied => Self::Applied,
        }
    }
}

/// How a write that did not answer "written" ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeWriteEnd {
    /// The write's own call did not say whether it committed.
    OutcomeNotKnown,
    /// Known not to have written.
    NotWritten,
}

impl WorkExchangeWriteEnd {
    fn from_machine(word: kernel::WorkExchangeWriteEnd) -> Self {
        match word {
            kernel::WorkExchangeWriteEnd::OutcomeNotKnown => Self::OutcomeNotKnown,
            kernel::WorkExchangeWriteEnd::NotWritten => Self::NotWritten,
        }
    }

    fn into_machine(self) -> kernel::WorkExchangeWriteEnd {
        match self {
            Self::OutcomeNotKnown => kernel::WorkExchangeWriteEnd::OutcomeNotKnown,
            Self::NotWritten => kernel::WorkExchangeWriteEnd::NotWritten,
        }
    }
}

/// Why an input was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeLifecycleRefusal {
    /// The run was not opened, or its launch was refused.
    NotOpen,
    /// The launch speaks for no composition: it applies and settles
    /// nothing.
    CandidateLaunch,
    /// The host's records keep no document, so a change at run time would
    /// be gone at the next launch.
    RecordsKeepNothing,
    /// The record is no table this release makes: nothing is applied over
    /// it.
    Unreadable,
    /// The declaration holds a row whose other mob is another gateway's.
    RouteNotServed,
    /// The declaration is older than the applied one.
    Rollback,
    /// The declaration has the applied revision and other content.
    Conflict,
    /// The declaration puts a row in force over too many withdrawn rows.
    TooManyWithdrawn,
    /// The record holds no such withdrawn row.
    NoSuchWithdrawnRow,
    /// A graph this host can read holds an open half of the row.
    HoldsOpenHalf,
}

impl WorkExchangeLifecycleRefusal {
    fn from_machine(word: kernel::WorkExchangeLifecycleRefusal) -> Self {
        match word {
            kernel::WorkExchangeLifecycleRefusal::NotOpen => Self::NotOpen,
            kernel::WorkExchangeLifecycleRefusal::CandidateLaunch => Self::CandidateLaunch,
            kernel::WorkExchangeLifecycleRefusal::RecordsKeepNothing => Self::RecordsKeepNothing,
            kernel::WorkExchangeLifecycleRefusal::Unreadable => Self::Unreadable,
            kernel::WorkExchangeLifecycleRefusal::RouteNotServed => Self::RouteNotServed,
            kernel::WorkExchangeLifecycleRefusal::Rollback => Self::Rollback,
            kernel::WorkExchangeLifecycleRefusal::Conflict => Self::Conflict,
            kernel::WorkExchangeLifecycleRefusal::TooManyWithdrawn => Self::TooManyWithdrawn,
            kernel::WorkExchangeLifecycleRefusal::NoSuchWithdrawnRow => Self::NoSuchWithdrawnRow,
            kernel::WorkExchangeLifecycleRefusal::HoldsOpenHalf => Self::HoldsOpenHalf,
        }
    }
}

/// Why an input is no input of the lifecycle at all: a fault of the caller
/// that gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeLifecycleInvalid {
    /// The input was given outside its place in the order of inputs.
    OutOfOrder,
    /// The run is opened once.
    AlreadyOpened,
    /// A declaration is judged over the record as read.
    RecordNotRead,
    /// A declaration has a revision of one or more.
    NoRevision,
    /// The launch carries one declaration.
    LaunchAlreadyTaken,
    /// A declaration holds one row for a pair id.
    PairDeclaredTwice,
    /// The row reference is not the pair's row in force, or the reference
    /// for a new row already names a row.
    RowReference,
    /// The declaration is not one the table takes as a step.
    NotAStep,
    /// The declaration is not the applied one.
    NotUnchanged,
}

impl WorkExchangeLifecycleInvalid {
    fn from_machine(word: kernel::WorkExchangeLifecycleInvalid) -> Self {
        match word {
            kernel::WorkExchangeLifecycleInvalid::OutOfOrder => Self::OutOfOrder,
            kernel::WorkExchangeLifecycleInvalid::AlreadyOpened => Self::AlreadyOpened,
            kernel::WorkExchangeLifecycleInvalid::RecordNotRead => Self::RecordNotRead,
            kernel::WorkExchangeLifecycleInvalid::NoRevision => Self::NoRevision,
            kernel::WorkExchangeLifecycleInvalid::LaunchAlreadyTaken => Self::LaunchAlreadyTaken,
            kernel::WorkExchangeLifecycleInvalid::PairDeclaredTwice => Self::PairDeclaredTwice,
            kernel::WorkExchangeLifecycleInvalid::RowReference => Self::RowReference,
            kernel::WorkExchangeLifecycleInvalid::NotAStep => Self::NotAStep,
            kernel::WorkExchangeLifecycleInvalid::NotUnchanged => Self::NotUnchanged,
        }
    }
}

/// The machine's refusal of an input, as the shell answers it.
fn refused<T>(reason: kernel::WorkExchangeLifecycleRefusal) -> WorkExchangeOutcome<T> {
    Ok(Err(WorkExchangeLifecycleRefusal::from_machine(reason)))
}

/// What went wrong between the shell's caller and the machine. Never a
/// refusal: a refusal is an answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WorkExchangeFault {
    /// The machine answered that the input is no input of its lifecycle:
    /// it was given out of its order, or it is no value of its kind.
    #[error("no input of the work exchange lifecycle: {0:?}")]
    Invalid(WorkExchangeLifecycleInvalid),
    /// The machine has no arm for the input.
    #[error("the work exchange lifecycle machine has no arm for an input: {0}")]
    NoArm(String),
    /// The machine answered the input with an answer the shell does not
    /// read for it.
    #[error("the work exchange lifecycle machine answered `{input}` with {answer}")]
    Answer {
        /// The input, by the name of the shell's call.
        input: &'static str,
        /// The answer, as the machine prints it.
        answer: String,
    },
    /// The machine holds a value the shell cannot read back as its typed
    /// value.
    #[error("the work exchange lifecycle machine holds {0}")]
    State(String),
}

/// What an input the machine may refuse is answered: the fault of the call,
/// or else the machine's answer or its refusal.
pub type WorkExchangeOutcome<T> =
    Result<Result<T, WorkExchangeLifecycleRefusal>, WorkExchangeFault>;

/// A member of a mob of this host: the mob's id and the name the mob holds
/// the member under.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct WorkExchangeMember {
    /// The mob's id.
    pub mob: String,
    /// The name the mob holds the member under.
    pub name: String,
}

impl WorkExchangeMember {
    /// The member `name` of `mob`.
    pub fn new(mob: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            mob: mob.into(),
            name: name.into(),
        }
    }
}

/// Who may offer under a row.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeRowOfferers {
    /// These members of the offering mob, by name.
    Members(BTreeSet<String>),
    /// Every member of the offering mob.
    EveryMember,
    /// The pair itself: the offering mob is another gateway's.
    ThePair,
}

/// Where the other mob of a row is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeRowRoute {
    /// Both mobs are mobs of this host.
    SameHost,
    /// The accepting mob is another gateway's.
    ToGateway {
        /// The contact this host dials.
        contact: String,
    },
    /// The offering mob is another gateway's.
    FromGateway {
        /// The label of the grant that admits its gateway.
        grant: String,
    },
}

/// A row's authority: its pair id, its two mobs, who may offer, the member
/// that accepts and where the other mob is. Two rows of one pair id with the
/// same authority are the same row at the same generation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkExchangeAuthority {
    /// The pair's id.
    pub pair: WorkExchangeId,
    /// The offering mob's id.
    pub offering_mob: String,
    /// Who of it may offer.
    pub offerers: WorkExchangeRowOfferers,
    /// The accepting mob's id.
    pub accepting_mob: String,
    /// The member of it that accepts, by name.
    pub acceptor: String,
    /// Where the other mob is.
    pub route: WorkExchangeRowRoute,
}

impl WorkExchangeAuthority {
    /// The authority of a row.
    pub fn new(
        pair: WorkExchangeId,
        offering_mob: impl Into<String>,
        offerers: WorkExchangeRowOfferers,
        accepting_mob: impl Into<String>,
        acceptor: impl Into<String>,
        route: WorkExchangeRowRoute,
    ) -> Self {
        Self {
            pair,
            offering_mob: offering_mob.into(),
            offerers,
            accepting_mob: accepting_mob.into(),
            acceptor: acceptor.into(),
            route,
        }
    }
}

/// One row: a pair id at one generation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct WorkExchangeRowKey {
    /// The pair's id.
    pub pair: WorkExchangeId,
    /// The generation: the revision that put the row's authority in force.
    pub generation: u64,
}

impl WorkExchangeRowKey {
    /// The row of `pair` at `generation`.
    pub const fn new(pair: WorkExchangeId, generation: u64) -> Self {
        Self { pair, generation }
    }
}

/// How a row of the table stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeTableStanding {
    /// The row is in force.
    InForce,
    /// The row is withdrawn and not settled.
    Withdrawn {
        /// The revision it was withdrawn at.
        at: u64,
    },
}

/// One row of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkExchangeTableRow {
    /// The row's authority.
    pub authority: WorkExchangeAuthority,
    /// Its generation.
    pub generation: u64,
    /// How it stands.
    pub standing: WorkExchangeTableStanding,
}

impl WorkExchangeTableRow {
    /// A row of the table.
    pub const fn new(
        authority: WorkExchangeAuthority,
        generation: u64,
        standing: WorkExchangeTableStanding,
    ) -> Self {
        Self {
            authority,
            generation,
            standing,
        }
    }

    /// The row's pair id and generation.
    pub fn key(&self) -> WorkExchangeRowKey {
        WorkExchangeRowKey::new(self.authority.pair.clone(), self.generation)
    }
}

/// What a realm's record holds: the applied revision, the rows in force and
/// withdrawn, and the settled entries. Rows are in the order of their pair
/// id and generation where the shell makes the value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct WorkExchangeRecord {
    /// The applied revision; 0 while no declaration is applied.
    pub revision: u64,
    /// The rows in force and the withdrawn rows.
    pub rows: Vec<WorkExchangeTableRow>,
    /// The settled entries: ONE for a pair id, the highest generation of
    /// that pair that was settled. A settle of a higher generation of the
    /// pair raises the entry; a lower one leaves it. A record with two
    /// entries for one pair id, with an entry of no generation, with an
    /// entry above its revision or with
    /// an entry at the generation of a row it holds for that pair is no
    /// table ([`WorkExchangeRecordAnswer::HeldUnreadable`]). The number of
    /// entries is bounded by the pair ids ever settled.
    pub settled: Vec<WorkExchangeRowKey>,
}

impl WorkExchangeRecord {
    /// A record.
    pub const fn new(
        revision: u64,
        rows: Vec<WorkExchangeTableRow>,
        settled: Vec<WorkExchangeRowKey>,
    ) -> Self {
        Self {
            revision,
            rows,
            settled,
        }
    }
}

/// What the owner read of the realm's record.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeRecordRead {
    /// The record holds this document.
    Document(WorkExchangeRecord),
    /// The record holds no document: no declaration was ever applied.
    NoDocument,
    /// The record holds a document this release does not read.
    Unreadable,
}

/// One row of a declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkExchangeDeclaredRow {
    /// The row's authority.
    pub authority: WorkExchangeAuthority,
    /// Whether the row discloses and is labelled as the pair's row in force
    /// is. Read only for a row whose authority the table holds in force.
    pub same_content: bool,
}

impl WorkExchangeDeclaredRow {
    /// A declared row.
    pub const fn new(authority: WorkExchangeAuthority, same_content: bool) -> Self {
        Self {
            authority,
            same_content,
        }
    }
}

/// A declaration: a revision and one row for each pair id it declares.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkExchangeDeclaration {
    revision: u64,
    rows: BTreeMap<WorkExchangeId, WorkExchangeDeclaredRow>,
}

impl WorkExchangeDeclaration {
    /// The declaration of `rows` at `revision`.
    ///
    /// # Errors
    /// [`WorkExchangeFault::Invalid`] where two rows have one pair id: a
    /// declaration holds one row for a pair id.
    pub fn new(
        revision: u64,
        rows: impl IntoIterator<Item = WorkExchangeDeclaredRow>,
    ) -> Result<Self, WorkExchangeFault> {
        let mut by_pair = BTreeMap::new();
        for row in rows {
            if by_pair.insert(row.authority.pair.clone(), row).is_some() {
                return Err(WorkExchangeFault::Invalid(
                    WorkExchangeLifecycleInvalid::PairDeclaredTwice,
                ));
            }
        }
        Ok(Self {
            revision,
            rows: by_pair,
        })
    }

    /// The declaration's revision.
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// The declared rows, in the order of their pair id.
    pub fn rows(&self) -> impl Iterator<Item = &WorkExchangeDeclaredRow> {
        self.rows.values()
    }

    /// Whether the declaration holds a row whose other mob is another
    /// gateway's.
    pub fn another_gateways_row(&self) -> bool {
        self.rows
            .values()
            .any(|row| row.authority.route != WorkExchangeRowRoute::SameHost)
    }
}

/// A seat of a member: what an apply read, and what it marked.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkExchangeSeatMark {
    /// The member.
    pub member: WorkExchangeMember,
    /// Its seat.
    pub seat: WorkMemberSeat,
}

impl WorkExchangeSeatMark {
    /// The seat `seat` of `member`.
    pub const fn new(member: WorkExchangeMember, seat: WorkMemberSeat) -> Self {
        Self { member, seat }
    }
}

/// The seats an apply read before its mark, and the number of each mob's
/// latest load when it read them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct WorkExchangeSeatsRead {
    /// The seats of members the rows name as their acceptor.
    pub accepting: Vec<WorkExchangeSeatMark>,
    /// The seats of members that may offer under a row.
    pub offering: Vec<WorkExchangeSeatMark>,
    /// The number of each mob's latest load at the read, by the mob's id.
    pub loads_at_read: BTreeMap<String, u64>,
}

impl WorkExchangeSeatsRead {
    /// What an apply read.
    pub const fn new(
        accepting: Vec<WorkExchangeSeatMark>,
        offering: Vec<WorkExchangeSeatMark>,
        loads_at_read: BTreeMap<String, u64>,
    ) -> Self {
        Self {
            accepting,
            offering,
            loads_at_read,
        }
    }
}

/// What an apply that answers did, and the seat marks that stand now.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkExchangeApplyAnswer {
    /// What the apply did.
    pub outcome: WorkExchangeApplyOutcome,
    /// The marks of members the rows name as their acceptor.
    pub accepting: Vec<WorkExchangeSeatMark>,
    /// The marks of members that may offer under a row.
    pub offering: Vec<WorkExchangeSeatMark>,
}

/// How a read of the record ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeRecordAnswer {
    /// The table is the record, at this revision.
    Adopted {
        /// The applied revision.
        revision: u64,
    },
    /// The record is no table this release makes: no row is in force.
    HeldUnreadable,
}

/// What the declaration a launch carried is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeLaunchAnswer {
    /// What became of it. Nothing is written.
    Standing(WorkExchangeLaunchStanding),
    /// The launch is refused.
    Refused(WorkExchangeLaunchRefusal),
    /// Write the record ([`WorkExchangeLifecycle::record_to_write`]) and
    /// report how the write ended.
    WriteRequested {
        /// The revision the record is written at.
        revision: u64,
    },
}

/// What a write of an apply's or a launch's record that did not answer
/// "written" is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeWriteEndAnswer {
    /// The write was an apply's, and ended so.
    Apply(WorkExchangeWriteEnd),
    /// The write was the launch's: the launch is refused.
    LaunchRefused(WorkExchangeLaunchRefusal),
}

/// How a row stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeRowAnswer {
    /// The row is in force, in a table of this revision.
    InForce {
        /// The applied revision.
        revision: u64,
    },
    /// An apply or the launch marked the row and has not swapped.
    Pending,
    /// Every other case.
    NotInForce,
}

/// How a mob of this host uses the row in force of a pair. A member is
/// named by the name its mob holds it under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeRowUse<'a> {
    /// A member of the offering mob offers to the row's acceptor, by its
    /// own act. Admitted only from the seat an apply pinned for the member,
    /// and only under a row that stood at that apply's pin: a row put in
    /// force after it (by the launch's declaration, or by a write that was
    /// read back) admits no member's offer until an apply pins at its
    /// revision.
    Offers {
        /// The offering member.
        member: &'a str,
        /// The seat it acts from.
        seat: WorkMemberSeat,
        /// The acceptor the offer names.
        acceptor: &'a str,
    },
    /// The offering mob takes back what its member offered.
    CarriedBack {
        /// The member that offered.
        member: &'a str,
        /// The acceptor the offer names.
        acceptor: &'a str,
    },
    /// The accepting mob takes in an offer.
    CarriedIn {
        /// The offering member.
        offerer: &'a str,
    },
    /// The acceptor holds what it was offered.
    Holds {
        /// The accepting member.
        member: &'a str,
        /// The offering member.
        offerer: &'a str,
    },
}

/// What a use of a pair's row in force is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeRowUseAnswer {
    /// The row admits the use, at this generation.
    Admitted {
        /// The row's generation.
        generation: u64,
    },
    /// The row would admit the use, and an apply or the launch marked it
    /// and has not swapped.
    Undecided {
        /// The row's generation.
        generation: u64,
    },
    /// The use is not declared.
    NotAdmitted,
}

/// How a member stands for a new offer to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeOfferAnswer {
    /// No row in force names the member as its acceptor. A withdrawn row
    /// names nobody for a new offer, whatever mark its member keeps.
    NotDeclared,
    /// An apply made in this load of the member's mob pinned this seat for
    /// it, a row in force that stood at that apply names it, and this run
    /// declared the table that stands.
    AppliedInThisLoad(WorkMemberSeat),
    /// No apply reached a seat of the member in this load, or the row in
    /// force that names it was put in force after the apply that pinned
    /// its seat: a mark an earlier row left applies no later row.
    NotApplied,
    /// An apply or the launch that names a new acceptor in the member's mob
    /// is inside its record's write, an apply's write of no known outcome
    /// may have named the member itself, or the member's seat is pinned and
    /// this run did not declare the table that stands (it was read at
    /// another revision and no apply answered at it): ask again.
    NotKnown,
}

/// Whether this run declared the table: an apply answered in this run at
/// the revision the table stands at, or the launch's declaration stands as
/// the applied one at it. A table read later at another revision is not one
/// this run declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkExchangeTableAnswer {
    /// This run declared the table, which stands at this revision.
    Declared {
        /// The applied revision.
        revision: u64,
    },
    /// This run did not declare the table: no row of it admits a use.
    NotDeclared,
}

/// One work exchange lifecycle machine, for one host realm and one run.
pub struct WorkExchangeLifecycle {
    authority: kernel::WorkExchangeLifecycleMachineAuthority,
}

// The owner of a host's exchange keeps this value behind a lock that the
// tasks of the host share, which needs the value to be sent between
// threads. A build in which it is not fails here.
const _: fn() = || {
    fn sent_between_threads<T: Send>() {}
    sent_between_threads::<WorkExchangeLifecycle>();
};

impl Default for WorkExchangeLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for WorkExchangeLifecycle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        f.debug_struct("WorkExchangeLifecycle")
            .field("phase", &state.phase())
            .field("record", &state.record)
            .field("revision", &state.revision)
            .field("launch", &state.launch)
            .finish()
    }
}

/// The reference of a row: one text for a pair id at a generation.
fn row_ref(pair: &WorkExchangeId, generation: u64) -> String {
    let pair = pair.as_str();
    format!("{}:{pair}@{generation}", pair.len())
}

/// The reference of a member: one text for a name in a mob.
fn member_ref(mob: &str, name: &str) -> String {
    format!("{}:{mob}{}:{name}", mob.len(), name.len())
}

/// The reference of a seat: one text for a seat.
fn seat_ref(seat: WorkMemberSeat) -> String {
    format!("{}/{}", seat.mob_incarnation, seat.member_generation)
}

/// The seat a reference of the shell's own making names.
fn seat_of(reference: &str) -> Result<WorkMemberSeat, WorkExchangeFault> {
    let no_seat = || WorkExchangeFault::State(format!("no seat reference: {reference:?}"));
    let (incarnation, generation) = reference.split_once('/').ok_or_else(no_seat)?;
    let incarnation: MobIncarnationId = incarnation.parse().map_err(|_| no_seat())?;
    let generation: u64 = generation.parse().map_err(|_| no_seat())?;
    Ok(WorkMemberSeat::new(incarnation, generation))
}

/// What a map of the machine's state holds under `key`.
fn held<'a, V>(
    map: &'a BTreeMap<String, V>,
    key: &str,
    what: &str,
) -> Result<&'a V, WorkExchangeFault> {
    map.get(key)
        .ok_or_else(|| WorkExchangeFault::State(format!("no {what} under {key:?}")))
}

/// The pair id the machine holds as text.
fn pair_of(text: &str) -> Result<WorkExchangeId, WorkExchangeFault> {
    WorkExchangeId::new(text)
        .map_err(|error| WorkExchangeFault::State(format!("no pair id: {text:?} ({error})")))
}

/// Who may offer, as the machine takes it: the kind, and the named members.
fn offerers_input(
    offerers: &WorkExchangeRowOfferers,
) -> (kernel::WorkExchangeOfferers, BTreeSet<String>) {
    match offerers {
        WorkExchangeRowOfferers::Members(members) => {
            (kernel::WorkExchangeOfferers::Members, members.clone())
        }
        WorkExchangeRowOfferers::EveryMember => {
            (kernel::WorkExchangeOfferers::EveryMember, BTreeSet::new())
        }
        WorkExchangeRowOfferers::ThePair => {
            (kernel::WorkExchangeOfferers::ThePair, BTreeSet::new())
        }
    }
}

/// Where the other mob is, as the machine takes it: the kind, and the
/// contact or the grant (empty between two mobs of this host).
fn route_input(route: &WorkExchangeRowRoute) -> (kernel::WorkExchangeRoute, String) {
    match route {
        WorkExchangeRowRoute::SameHost => (kernel::WorkExchangeRoute::SameHost, String::new()),
        WorkExchangeRowRoute::ToGateway { contact } => {
            (kernel::WorkExchangeRoute::ToGateway, contact.clone())
        }
        WorkExchangeRowRoute::FromGateway { grant } => {
            (kernel::WorkExchangeRoute::FromGateway, grant.clone())
        }
    }
}

/// The authority the machine holds for `row`.
fn authority_of(state: &State, row: &str) -> Result<WorkExchangeAuthority, WorkExchangeFault> {
    let offerers = match held(&state.row_offerers, row, "offerers")? {
        kernel::WorkExchangeOfferers::Members => WorkExchangeRowOfferers::Members(
            held(&state.row_offerer_members, row, "offering members")?.clone(),
        ),
        kernel::WorkExchangeOfferers::EveryMember => WorkExchangeRowOfferers::EveryMember,
        kernel::WorkExchangeOfferers::ThePair => WorkExchangeRowOfferers::ThePair,
    };
    let route = match held(&state.row_route, row, "route")? {
        kernel::WorkExchangeRoute::SameHost => WorkExchangeRowRoute::SameHost,
        kernel::WorkExchangeRoute::ToGateway => WorkExchangeRowRoute::ToGateway {
            contact: held(&state.row_route_name, row, "contact")?.clone(),
        },
        kernel::WorkExchangeRoute::FromGateway => WorkExchangeRowRoute::FromGateway {
            grant: held(&state.row_route_name, row, "grant")?.clone(),
        },
    };
    Ok(WorkExchangeAuthority {
        pair: pair_of(held(&state.row_pair, row, "pair id")?)?,
        offering_mob: held(&state.row_offering_mob, row, "offering mob")?.clone(),
        offerers,
        accepting_mob: held(&state.row_accepting_mob, row, "accepting mob")?.clone(),
        acceptor: held(&state.row_acceptor, row, "acceptor")?.clone(),
        route,
    })
}

/// The row the machine holds under `row`, standing as `standing`.
fn table_row(
    state: &State,
    row: &str,
    standing: WorkExchangeTableStanding,
) -> Result<WorkExchangeTableRow, WorkExchangeFault> {
    Ok(WorkExchangeTableRow {
        authority: authority_of(state, row)?,
        generation: *held(&state.row_generation, row, "generation")?,
        standing,
    })
}

/// The pair id and generation the machine holds for the row `row`.
fn row_key(state: &State, row: &str) -> Result<WorkExchangeRowKey, WorkExchangeFault> {
    Ok(WorkExchangeRowKey {
        pair: pair_of(held(&state.row_pair, row, "pair id")?)?,
        generation: *held(&state.row_generation, row, "generation")?,
    })
}

/// The settled entries the machine holds: for each pair id the highest
/// generation of it that was settled.
fn settled_rows(state: &State) -> Result<Vec<WorkExchangeRowKey>, WorkExchangeFault> {
    state
        .settled_generation
        .iter()
        .map(|(pair, generation)| {
            Ok(WorkExchangeRowKey {
                pair: pair_of(pair)?,
                generation: *generation,
            })
        })
        .collect()
}

/// A record of `rows` and `settled` at `revision`, each in the order of its
/// pair id and generation.
fn record_of(
    revision: u64,
    mut rows: Vec<WorkExchangeTableRow>,
    mut settled: Vec<WorkExchangeRowKey>,
) -> WorkExchangeRecord {
    rows.sort_by_cached_key(WorkExchangeTableRow::key);
    settled.sort();
    WorkExchangeRecord {
        revision,
        rows,
        settled,
    }
}

/// The marks `seats` holds by member reference, with each member's mob and
/// name from `mobs` and `names`, in the order of mob and name.
fn marks_of(
    seats: &BTreeMap<String, String>,
    mobs: &BTreeMap<String, String>,
    names: &BTreeMap<String, String>,
) -> Result<Vec<WorkExchangeSeatMark>, WorkExchangeFault> {
    let mut marks = seats
        .iter()
        .map(|(member, seat)| {
            Ok(WorkExchangeSeatMark {
                member: WorkExchangeMember {
                    mob: held(mobs, member, "mob of a marked member")?.clone(),
                    name: held(names, member, "name of a marked member")?.clone(),
                },
                seat: seat_of(seat)?,
            })
        })
        .collect::<Result<Vec<_>, WorkExchangeFault>>()?;
    marks.sort_by(|left, right| left.member.cmp(&right.member));
    Ok(marks)
}

/// The seats an apply read, as the machine takes them: each seat by its
/// member's reference, and each such member's mob and name.
#[derive(Default)]
struct SeatInputs {
    accepting: BTreeMap<String, String>,
    offering: BTreeMap<String, String>,
    member_mob: BTreeMap<String, String>,
    member_name: BTreeMap<String, String>,
}

impl SeatInputs {
    fn of(seats: &WorkExchangeSeatsRead) -> Self {
        let mut inputs = Self::default();
        for mark in &seats.accepting {
            let member = inputs.member(&mark.member);
            inputs.accepting.insert(member, seat_ref(mark.seat));
        }
        for mark in &seats.offering {
            let member = inputs.member(&mark.member);
            inputs.offering.insert(member, seat_ref(mark.seat));
        }
        inputs
    }

    /// Notes the member's mob and name, and answers its reference.
    fn member(&mut self, member: &WorkExchangeMember) -> String {
        let reference = member_ref(&member.mob, &member.name);
        self.member_mob
            .insert(reference.clone(), member.mob.clone());
        self.member_name
            .insert(reference.clone(), member.name.clone());
        reference
    }
}

impl WorkExchangeLifecycle {
    /// A machine for a run that is not opened.
    pub fn new() -> Self {
        Self {
            authority: kernel::WorkExchangeLifecycleMachineAuthority::new(),
        }
    }

    fn state(&self) -> &State {
        self.authority.state()
    }

    /// Give the machine ONE input and take its answer: no effect, or one.
    /// An input the machine answers as no input of its lifecycle is the
    /// caller's fault and is answered as one.
    fn give(&mut self, input: Input) -> Result<Option<Effect>, WorkExchangeFault> {
        let transition =
            kernel::WorkExchangeLifecycleMachineMutator::apply(&mut self.authority, input)
                .map_err(|error| WorkExchangeFault::NoArm(format!("{error:?}")))?;
        let mut effects = transition.into_effects().into_iter();
        let effect = effects.next();
        if let Some(second) = effects.next() {
            return Err(WorkExchangeFault::State(format!(
                "a second answer to one input: {second:?}"
            )));
        }
        match effect {
            Some(Effect::InputInvalid { reason }) => Err(WorkExchangeFault::Invalid(
                WorkExchangeLifecycleInvalid::from_machine(reason),
            )),
            effect => Ok(effect),
        }
    }

    /// The fault of an answer the shell does not read for `input`.
    fn unread(input: &'static str, answer: Option<Effect>) -> WorkExchangeFault {
        WorkExchangeFault::Answer {
            input,
            answer: answer.map_or_else(|| "no answer".to_string(), |effect| format!("{effect:?}")),
        }
    }

    /// Give an input that changes the machine and answers nothing, or is
    /// refused.
    fn give_silent(&mut self, name: &'static str, input: Input) -> WorkExchangeOutcome<()> {
        match self.give(input)? {
            None => Ok(Ok(())),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread(name, other)),
        }
    }

    // ------------------------------------------------------------------
    // The run and the record
    // ------------------------------------------------------------------

    /// The run opens. `speaks` is whether the launch speaks for its
    /// composition, `keeps_document` whether the host's records keep the
    /// realm's document, `withdrawn_limit` the number of withdrawn rows
    /// over which no row of a new generation is put in force.
    pub fn open(
        &mut self,
        speaks: bool,
        keeps_document: bool,
        withdrawn_limit: u64,
    ) -> Result<(), WorkExchangeFault> {
        match self.give(Input::Open {
            speaks,
            keeps_document,
            withdrawn_limit,
        })? {
            None => Ok(()),
            other => Err(Self::unread("open", other)),
        }
    }

    /// May an apply that declares rows of these authorities begin? Asked
    /// before the record is read, so that an apply refused here read
    /// nothing. Only the authorities are asked for: whether a declared row
    /// holds the content of the pair's row in force can be said only after
    /// the read, and is stated with the declaration ([`Self::declare`]).
    pub fn apply_may_begin<'a>(
        &mut self,
        authorities: impl IntoIterator<Item = &'a WorkExchangeAuthority>,
    ) -> WorkExchangeOutcome<()> {
        let another_gateways_row = authorities
            .into_iter()
            .any(|authority| authority.route != WorkExchangeRowRoute::SameHost);
        self.change_may_begin("apply_may_begin", another_gateways_row)
    }

    /// May a settle begin? Asked before the record is read.
    pub fn settle_may_begin(&mut self) -> WorkExchangeOutcome<()> {
        self.change_may_begin("settle_may_begin", false)
    }

    fn change_may_begin(
        &mut self,
        name: &'static str,
        another_gateways_row: bool,
    ) -> WorkExchangeOutcome<()> {
        match self.give(Input::ClassifyChange {
            another_gateways_row,
        })? {
            Some(Effect::ChangeMayBegin) => Ok(Ok(())),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread(name, other)),
        }
    }

    /// Hand in what the owner read of the record. The whole table is
    /// exchanged for it, and what an apply marked is cleared.
    pub fn adopt_record(
        &mut self,
        read: &WorkExchangeRecordRead,
    ) -> WorkExchangeOutcome<WorkExchangeRecordAnswer> {
        if let Err(refusal) = self.give_silent("adopt_record", Input::BeginRecordRead)? {
            return Ok(Err(refusal));
        }
        let (revision, readable) = match read {
            WorkExchangeRecordRead::Document(record) => {
                for row in &record.rows {
                    self.adopt_row(row)?;
                }
                for key in &record.settled {
                    match self.give(Input::AdoptSettled {
                        row: row_ref(&key.pair, key.generation),
                        pair: key.pair.as_str().to_string(),
                        generation: key.generation,
                    })? {
                        None => {}
                        other => return Err(Self::unread("adopt_record", other)),
                    }
                }
                (record.revision, true)
            }
            WorkExchangeRecordRead::NoDocument => (0, true),
            WorkExchangeRecordRead::Unreadable => (0, false),
        };
        match self.give(Input::EndRecordRead { revision, readable })? {
            Some(Effect::RecordAdopted { revision }) => {
                Ok(Ok(WorkExchangeRecordAnswer::Adopted { revision }))
            }
            Some(Effect::RecordHeldUnreadable) => Ok(Ok(WorkExchangeRecordAnswer::HeldUnreadable)),
            other => Err(Self::unread("adopt_record", other)),
        }
    }

    fn adopt_row(&mut self, row: &WorkExchangeTableRow) -> Result<(), WorkExchangeFault> {
        let authority = &row.authority;
        let (offerers, offerer_members) = offerers_input(&authority.offerers);
        let (route, route_name) = route_input(&authority.route);
        let (standing, withdrawn_at) = match row.standing {
            WorkExchangeTableStanding::InForce => (kernel::WorkExchangeRowStanding::InForce, 0),
            WorkExchangeTableStanding::Withdrawn { at } => {
                (kernel::WorkExchangeRowStanding::Withdrawn, at)
            }
        };
        match self.give(Input::AdoptRow {
            row: row_ref(&authority.pair, row.generation),
            pair: authority.pair.as_str().to_string(),
            generation: row.generation,
            standing,
            withdrawn_at,
            offering_mob: authority.offering_mob.clone(),
            accepting_mob: authority.accepting_mob.clone(),
            offerers,
            offerer_members,
            acceptor: authority.acceptor.clone(),
            route,
            route_name,
        })? {
            None => Ok(()),
            other => Err(Self::unread("adopt_record", other)),
        }
    }

    // ------------------------------------------------------------------
    // A declaration
    // ------------------------------------------------------------------

    /// Hand in the declaration of an apply at run time, over the record as
    /// read, and ask what it is against the table. The owner then gives it
    /// up ([`Self::abandon_declaration`]), pins it
    /// ([`Self::pin_unchanged`], for the applied declaration) or marks it
    /// ([`Self::mark_apply`], for a step).
    ///
    /// A fault met while the rows are handed in gives the declaration up.
    pub fn declare(
        &mut self,
        declaration: &WorkExchangeDeclaration,
    ) -> WorkExchangeOutcome<WorkExchangeDeclarationVerdict> {
        if let Err(refusal) = self.give_silent(
            "declare",
            Input::BeginDeclaration {
                revision: declaration.revision,
                for_launch: false,
                another_gateways_row: declaration.another_gateways_row(),
            },
        )? {
            return Ok(Err(refusal));
        }
        if let Err(fault) = self.declare_rows("declare", declaration) {
            // The fault answered is the first one, whatever the machine
            // answers the giving up.
            let _gave_up = self.abandon_declaration();
            return Err(fault);
        }
        match self.give(Input::JudgeDeclaration)? {
            Some(Effect::DeclarationJudged { verdict }) => {
                Ok(Ok(WorkExchangeDeclarationVerdict::from_machine(verdict)))
            }
            other => Err(Self::unread("declare", other)),
        }
    }

    /// Hand in the declaration the launch carried, over the record as read.
    /// It is taken once in a run.
    pub fn declare_launch(
        &mut self,
        declaration: &WorkExchangeDeclaration,
    ) -> Result<WorkExchangeLaunchAnswer, WorkExchangeFault> {
        match self.give(Input::BeginDeclaration {
            revision: declaration.revision,
            for_launch: true,
            another_gateways_row: declaration.another_gateways_row(),
        })? {
            None => {}
            Some(Effect::LaunchRefused { reason }) => {
                return Ok(WorkExchangeLaunchAnswer::Refused(
                    WorkExchangeLaunchRefusal::from_machine(reason),
                ));
            }
            Some(Effect::LaunchStandingSet { standing }) => {
                return Ok(WorkExchangeLaunchAnswer::Standing(
                    WorkExchangeLaunchStanding::from_machine(standing),
                ));
            }
            other => return Err(Self::unread("declare_launch", other)),
        }
        self.declare_rows("declare_launch", declaration)?;
        match self.give(Input::ConcludeLaunch)? {
            Some(Effect::LaunchStandingSet { standing }) => Ok(WorkExchangeLaunchAnswer::Standing(
                WorkExchangeLaunchStanding::from_machine(standing),
            )),
            Some(Effect::RecordWriteRequested { revision }) => {
                Ok(WorkExchangeLaunchAnswer::WriteRequested { revision })
            }
            other => Err(Self::unread("declare_launch", other)),
        }
    }

    fn declare_rows(
        &mut self,
        name: &'static str,
        declaration: &WorkExchangeDeclaration,
    ) -> Result<(), WorkExchangeFault> {
        for (pair, declared) in &declaration.rows {
            let authority = &declared.authority;
            let new_row = row_ref(pair, declaration.revision);
            // The pair's row in force as the table holds it; where the pair
            // has none the machine reads no reference.
            let row = self
                .state()
                .in_force_row
                .get(pair.as_str())
                .cloned()
                .unwrap_or_else(|| new_row.clone());
            let (offerers, offerer_members) = offerers_input(&authority.offerers);
            match self.give(Input::DeclareRow {
                pair: pair.as_str().to_string(),
                row,
                new_row,
                offering_mob: authority.offering_mob.clone(),
                accepting_mob: authority.accepting_mob.clone(),
                offerers,
                offerer_members,
                acceptor: authority.acceptor.clone(),
                acceptor_member: member_ref(&authority.accepting_mob, &authority.acceptor),
                same_content: declared.same_content,
            })? {
                None => {}
                other => return Err(Self::unread(name, other)),
            }
        }
        Ok(())
    }

    /// An apply gives its declaration up before its mark: it was refused,
    /// or a seat could not be read.
    pub fn abandon_declaration(&mut self) -> Result<(), WorkExchangeFault> {
        match self.give(Input::AbandonDeclaration)? {
            None => Ok(()),
            other => Err(Self::unread("abandon_declaration", other)),
        }
    }

    // ------------------------------------------------------------------
    // An apply
    // ------------------------------------------------------------------

    /// An apply marks its rows and begins its record's write. Answers the
    /// revision the record ([`Self::record_to_write`]) is written at; the
    /// owner reports how the write ended ([`Self::apply_written`],
    /// [`Self::write_not_written`], [`Self::write_outcome_not_known`]).
    pub fn mark_apply(&mut self) -> Result<u64, WorkExchangeFault> {
        match self.give(Input::MarkApply)? {
            Some(Effect::RecordWriteRequested { revision }) => Ok(revision),
            other => Err(Self::unread("mark_apply", other)),
        }
    }

    /// An apply whose declaration is the applied one writes nothing and
    /// pins the seats it read. `loads_now` is the number of each mob's
    /// latest load at this pin, by the mob's id.
    pub fn pin_unchanged(
        &mut self,
        seats: &WorkExchangeSeatsRead,
        loads_now: &BTreeMap<String, u64>,
    ) -> Result<WorkExchangeApplyAnswer, WorkExchangeFault> {
        let inputs = SeatInputs::of(seats);
        let answer = self.give(Input::PinUnchanged {
            accepting: inputs.accepting,
            offering: inputs.offering,
            member_mob: inputs.member_mob,
            member_name: inputs.member_name,
            read_at: seats.loads_at_read.clone(),
            now: loads_now.clone(),
        })?;
        self.apply_answer("pin_unchanged", answer)
    }

    /// The apply's write is known to have written: the table is swapped
    /// and every mark is replaced by the seats the apply read. `loads_now`
    /// as for [`Self::pin_unchanged`].
    pub fn apply_written(
        &mut self,
        seats: &WorkExchangeSeatsRead,
        loads_now: &BTreeMap<String, u64>,
    ) -> Result<WorkExchangeApplyAnswer, WorkExchangeFault> {
        let inputs = SeatInputs::of(seats);
        let answer = self.give(Input::ApplyWritten {
            accepting: inputs.accepting,
            offering: inputs.offering,
            member_mob: inputs.member_mob,
            member_name: inputs.member_name,
            read_at: seats.loads_at_read.clone(),
            now: loads_now.clone(),
        })?;
        self.apply_answer("apply_written", answer)
    }

    fn apply_answer(
        &self,
        name: &'static str,
        answer: Option<Effect>,
    ) -> Result<WorkExchangeApplyAnswer, WorkExchangeFault> {
        let state = self.state();
        match answer {
            Some(Effect::ApplyAnswered {
                outcome,
                accepting,
                offering,
            }) => Ok(WorkExchangeApplyAnswer {
                outcome: WorkExchangeApplyOutcome::from_machine(outcome),
                accepting: marks_of(&accepting, &state.accepting_mob, &state.accepting_name)?,
                offering: marks_of(&offering, &state.offering_mob, &state.offering_name)?,
            }),
            other => Err(Self::unread(name, other)),
        }
    }

    /// The launch's write is known to have written: the table is swapped
    /// and what the launch marked is cleared. No seat is pinned.
    pub fn launch_written(&mut self) -> Result<WorkExchangeLaunchStanding, WorkExchangeFault> {
        match self.give(Input::LaunchWritten)? {
            Some(Effect::LaunchStandingSet { standing }) => {
                Ok(WorkExchangeLaunchStanding::from_machine(standing))
            }
            other => Err(Self::unread("launch_written", other)),
        }
    }

    /// The write of an apply's or the launch's record is known not to have
    /// written.
    pub fn write_not_written(&mut self) -> Result<WorkExchangeWriteEndAnswer, WorkExchangeFault> {
        let answer = self.give(Input::ApplyNotWritten)?;
        Self::write_end_answer("write_not_written", answer)
    }

    /// The write's own call did not say whether it committed.
    ///
    /// The machine takes no read of the record while a write is under way
    /// (a marked apply, the launch's write, a settle), so the owner
    /// reports the end of EVERY write. An owner whose task can end inside
    /// a write gives this end where the task is dropped (a guard armed
    /// before the write begins); a write whose end is never reported
    /// leaves the run marked.
    pub fn write_outcome_not_known(
        &mut self,
    ) -> Result<WorkExchangeWriteEndAnswer, WorkExchangeFault> {
        let answer = self.give(Input::ApplyOutcomeNotKnown)?;
        Self::write_end_answer("write_outcome_not_known", answer)
    }

    fn write_end_answer(
        name: &'static str,
        answer: Option<Effect>,
    ) -> Result<WorkExchangeWriteEndAnswer, WorkExchangeFault> {
        match answer {
            Some(Effect::ApplyEnded { end }) => Ok(WorkExchangeWriteEndAnswer::Apply(
                WorkExchangeWriteEnd::from_machine(end),
            )),
            Some(Effect::LaunchRefused { reason }) => {
                Ok(WorkExchangeWriteEndAnswer::LaunchRefused(
                    WorkExchangeLaunchRefusal::from_machine(reason),
                ))
            }
            other => Err(Self::unread(name, other)),
        }
    }

    // ------------------------------------------------------------------
    // A settle
    // ------------------------------------------------------------------

    /// Ask to settle a withdrawn row whose every order is ended. Each
    /// graph's reading is a raw fact. Where it is not refused the owner
    /// writes the record ([`Self::record_to_write`]) and reports how the
    /// write ended ([`Self::settle_written`], [`Self::settle_not_settled`]).
    pub fn settle_withdrawn(
        &mut self,
        row: &WorkExchangeRowKey,
        sending_graph: WorkExchangeGraphReading,
        receiving_graph: WorkExchangeGraphReading,
    ) -> WorkExchangeOutcome<()> {
        match self.give(Input::SettleWithdrawn {
            row: row_ref(&row.pair, row.generation),
            sending_graph: sending_graph.into_machine(),
            receiving_graph: receiving_graph.into_machine(),
        })? {
            Some(Effect::SettleWriteRequested { .. }) => Ok(Ok(())),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("settle_withdrawn", other)),
        }
    }

    /// The settle's write is known to have written: the row leaves the
    /// table and stays as a settled row.
    pub fn settle_written(&mut self) -> Result<(), WorkExchangeFault> {
        match self.give(Input::SettleWritten)? {
            Some(Effect::RowSettled) => Ok(()),
            other => Err(Self::unread("settle_written", other)),
        }
    }

    /// The settle's write did not answer "written".
    pub fn settle_not_settled(
        &mut self,
        end: WorkExchangeWriteEnd,
    ) -> Result<WorkExchangeWriteEnd, WorkExchangeFault> {
        match self.give(Input::SettleNotSettled {
            end: end.into_machine(),
        })? {
            Some(Effect::SettleEnded { end }) => Ok(WorkExchangeWriteEnd::from_machine(end)),
            other => Err(Self::unread("settle_not_settled", other)),
        }
    }

    // ------------------------------------------------------------------
    // A mob's load
    // ------------------------------------------------------------------

    /// A load of `mob` began: every mark of a member of it is forgotten.
    pub fn mob_load_began(&mut self, mob: &str) -> WorkExchangeOutcome<()> {
        self.give_silent(
            "mob_load_began",
            Input::MobLoadBegan {
                mob: mob.to_string(),
            },
        )
    }

    /// `mob` was loaded: every mark of a member of it is forgotten.
    pub fn mob_loaded(&mut self, mob: &str) -> WorkExchangeOutcome<()> {
        self.give_silent(
            "mob_loaded",
            Input::MobLoaded {
                mob: mob.to_string(),
            },
        )
    }

    // ------------------------------------------------------------------
    // Questions. They change nothing.
    // ------------------------------------------------------------------

    /// How does the row stand?
    pub fn row_standing(
        &mut self,
        row: &WorkExchangeRowKey,
    ) -> WorkExchangeOutcome<WorkExchangeRowAnswer> {
        match self.give(Input::ClassifyRow {
            row: row_ref(&row.pair, row.generation),
        })? {
            Some(Effect::RowInForce { revision }) => {
                Ok(Ok(WorkExchangeRowAnswer::InForce { revision }))
            }
            Some(Effect::RowPending) => Ok(Ok(WorkExchangeRowAnswer::Pending)),
            Some(Effect::RowNotInForce) => Ok(Ok(WorkExchangeRowAnswer::NotInForce)),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("row_standing", other)),
        }
    }

    /// Does the row in force of `pair` admit this use by `mob`?
    pub fn use_of(
        &mut self,
        mob: &str,
        pair: &WorkExchangeId,
        usage: WorkExchangeRowUse<'_>,
    ) -> WorkExchangeOutcome<WorkExchangeRowUseAnswer> {
        // The pair's row in force as the table holds it; where the pair has
        // none the machine reads no reference and admits nothing.
        let state = self.state();
        let row = state
            .in_force_row
            .get(pair.as_str())
            .cloned()
            .unwrap_or_default();
        let generation = state.row_generation.get(&row).copied().unwrap_or_default();
        let (usage, member, counterpart, asker, seat) = match usage {
            WorkExchangeRowUse::Offers {
                member,
                seat,
                acceptor,
            } => (
                kernel::WorkExchangeUsage::Offers,
                member,
                acceptor,
                member_ref(mob, member),
                seat_ref(seat),
            ),
            WorkExchangeRowUse::CarriedBack { member, acceptor } => (
                kernel::WorkExchangeUsage::CarriedBack,
                member,
                acceptor,
                String::new(),
                String::new(),
            ),
            WorkExchangeRowUse::CarriedIn { offerer } => (
                kernel::WorkExchangeUsage::CarriedIn,
                "",
                offerer,
                String::new(),
                String::new(),
            ),
            WorkExchangeRowUse::Holds { member, offerer } => (
                kernel::WorkExchangeUsage::Holds,
                member,
                offerer,
                String::new(),
                String::new(),
            ),
        };
        match self.give(Input::ClassifyUse {
            pair: pair.as_str().to_string(),
            row,
            generation,
            mob: mob.to_string(),
            usage,
            member: member.to_string(),
            counterpart: counterpart.to_string(),
            member_ref: asker,
            seat,
        })? {
            Some(Effect::UseAdmitted { generation }) => {
                Ok(Ok(WorkExchangeRowUseAnswer::Admitted { generation }))
            }
            Some(Effect::UseUndecided { generation }) => {
                Ok(Ok(WorkExchangeRowUseAnswer::Undecided { generation }))
            }
            Some(Effect::UseNotAdmitted) => Ok(Ok(WorkExchangeRowUseAnswer::NotAdmitted)),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("use_of", other)),
        }
    }

    /// How does the member `name` of `mob` stand for a new offer to it?
    pub fn offer_to(
        &mut self,
        mob: &str,
        name: &str,
    ) -> WorkExchangeOutcome<WorkExchangeOfferAnswer> {
        match self.give(Input::ClassifyOffer {
            mob: mob.to_string(),
            name: name.to_string(),
            member_ref: member_ref(mob, name),
        })? {
            Some(Effect::OfferAppliedInThisLoad { seat }) => Ok(Ok(
                WorkExchangeOfferAnswer::AppliedInThisLoad(seat_of(&seat)?),
            )),
            Some(Effect::OfferNotDeclared) => Ok(Ok(WorkExchangeOfferAnswer::NotDeclared)),
            Some(Effect::OfferNotApplied) => Ok(Ok(WorkExchangeOfferAnswer::NotApplied)),
            Some(Effect::OfferNotKnown) => Ok(Ok(WorkExchangeOfferAnswer::NotKnown)),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("offer_to", other)),
        }
    }

    /// May the host ask to end an open half of the row? Yes where the
    /// record, as read in this run, holds the row as withdrawn, and where
    /// the row's generation is at or below the highest settled generation
    /// of its pair. Never for a row in force, for a row the record neither
    /// holds nor covers, or before the record was read.
    pub fn sever_may_be_asked(&mut self, row: &WorkExchangeRowKey) -> WorkExchangeOutcome<bool> {
        match self.give(Input::ClassifySever {
            row: row_ref(&row.pair, row.generation),
            pair: row.pair.as_str().to_string(),
            generation: row.generation,
        })? {
            Some(Effect::SeverMayBeAsked) => Ok(Ok(true)),
            Some(Effect::SeverMustNotBeAsked) => Ok(Ok(false)),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("sever_may_be_asked", other)),
        }
    }

    /// Did this run declare the table as it stands now? A row in force
    /// admits a use only then.
    pub fn table_declared(&mut self) -> WorkExchangeOutcome<WorkExchangeTableAnswer> {
        match self.give(Input::ClassifyTable)? {
            Some(Effect::TableDeclared { revision }) => {
                Ok(Ok(WorkExchangeTableAnswer::Declared { revision }))
            }
            Some(Effect::TableNotDeclared) => Ok(Ok(WorkExchangeTableAnswer::NotDeclared)),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("table_declared", other)),
        }
    }

    /// Does the declaration the launch carried stand as the applied one?
    /// It does while the record is read, the launch applied its
    /// declaration or carried the applied one, and the table stands at
    /// that declaration's revision: an apply at run time that puts another
    /// revision in its place ends it, and so does a later read that finds
    /// the table at another revision. The machine answers it from the one
    /// rule that "this run declared the table" reads too.
    pub fn launch_declaration_stands(&mut self) -> WorkExchangeOutcome<bool> {
        match self.give(Input::ClassifyLaunch)? {
            Some(Effect::LaunchDeclarationStands) => Ok(Ok(true)),
            Some(Effect::LaunchDeclarationDoesNotStand) => Ok(Ok(false)),
            Some(Effect::InputRefused { reason }) => refused(reason),
            other => Err(Self::unread("launch_declaration_stands", other)),
        }
    }

    // ------------------------------------------------------------------
    // What the machine holds, as typed values
    // ------------------------------------------------------------------

    /// Whether the machine stands unresolved: an apply's write ended with
    /// no known outcome, and the record was not read again since. The
    /// owner reads the record and applies again; until then a row the
    /// apply marked is not decided and an offer to a member it newly names
    /// is not known.
    pub fn stands_unresolved(&self) -> bool {
        matches!(self.state().phase(), Phase::Unresolved)
    }

    /// Whether the record was read in this run.
    pub fn record_reading(&self) -> WorkExchangeRecordReading {
        WorkExchangeRecordReading::from_machine(self.state().record)
    }

    /// The applied revision; 0 while no declaration is applied.
    pub fn revision(&self) -> u64 {
        self.state().revision
    }

    /// What became of the declaration the launch carried.
    pub fn launch_standing(&self) -> WorkExchangeLaunchStanding {
        WorkExchangeLaunchStanding::from_machine(self.state().launch)
    }

    /// The revision of the declaration the launch carried, once it was
    /// handed in.
    pub fn launch_revision(&self) -> Option<u64> {
        self.state().launch_revision
    }

    /// The table: the applied revision, the rows in force and withdrawn,
    /// and the settled rows. A row a declaration under way would put in
    /// force is not among them.
    pub fn record(&self) -> Result<WorkExchangeRecord, WorkExchangeFault> {
        let state = self.state();
        let mut rows = Vec::new();
        for row in &state.in_force_set {
            rows.push(table_row(state, row, WorkExchangeTableStanding::InForce)?);
        }
        for row in &state.withdrawn_set {
            let at = *held(&state.row_withdrawn_at, row, "withdrawal")?;
            rows.push(table_row(
                state,
                row,
                WorkExchangeTableStanding::Withdrawn { at },
            )?);
        }
        Ok(record_of(state.revision, rows, settled_rows(state)?))
    }

    /// The row of the table under `key`, in force or withdrawn. `None`
    /// where the table holds no row under it: a settled row is no row of
    /// the table, and neither is a row a declaration under way would put
    /// in force.
    pub fn row(
        &self,
        key: &WorkExchangeRowKey,
    ) -> Result<Option<WorkExchangeTableRow>, WorkExchangeFault> {
        let state = self.state();
        let reference = row_ref(&key.pair, key.generation);
        if state.in_force_set.contains(&reference) {
            return table_row(state, &reference, WorkExchangeTableStanding::InForce).map(Some);
        }
        if state.withdrawn_set.contains(&reference) {
            let at = *held(&state.row_withdrawn_at, &reference, "withdrawal")?;
            return table_row(
                state,
                &reference,
                WorkExchangeTableStanding::Withdrawn { at },
            )
            .map(Some);
        }
        Ok(None)
    }

    /// The table as the declaration under way would leave it: its new rows
    /// in force at its revision, and the rows in force it does not keep
    /// withdrawn at it.
    fn stepped_record(&self) -> Result<WorkExchangeRecord, WorkExchangeFault> {
        let state = self.state();
        let mut record = self.record()?;
        record.revision = state.staged_revision;
        for row in &mut record.rows {
            let reference = row_ref(&row.authority.pair, row.generation);
            if state.to_withdraw.contains(&reference) {
                row.standing = WorkExchangeTableStanding::Withdrawn {
                    at: state.staged_revision,
                };
            }
        }
        for row in &state.staged_set {
            record
                .rows
                .push(table_row(state, row, WorkExchangeTableStanding::InForce)?);
        }
        Ok(record_of(record.revision, record.rows, record.settled))
    }

    /// The record a declaration of a higher revision would have written,
    /// from the moment its rows are handed in: before its mark, where
    /// nothing is written yet and the declaration may still be given up,
    /// and during its record's write. It is what the owner counts the
    /// withdrawn rows that would stand in, for a declaration judged to put
    /// a row in force over too many of them. `None` where no declaration
    /// of a higher revision is under way.
    pub fn record_after_the_declaration(
        &self,
    ) -> Result<Option<WorkExchangeRecord>, WorkExchangeFault> {
        let state = self.state();
        match state.phase() {
            Phase::Declaring | Phase::Marked if state.staged_revision > state.revision => {
                self.stepped_record().map(Some)
            }
            _ => Ok(None),
        }
    }

    /// The record the machine asked the owner to write, while that write is
    /// under way. For an apply's or the launch's step: the table with the
    /// declared new rows in force at the declaration's revision and the
    /// rows it does not keep withdrawn at it. For a settle: the table
    /// without the row, whose generation is its pair's settled entry where
    /// the pair had none or a lower one (a pair keeps one entry, its
    /// highest). `None` where no write is under way.
    pub fn record_to_write(&self) -> Result<Option<WorkExchangeRecord>, WorkExchangeFault> {
        let state = self.state();
        match state.phase() {
            Phase::Marked => self.stepped_record().map(Some),
            Phase::Settling => {
                let mut record = self.record()?;
                for row in &state.settling {
                    let key = row_key(state, row)?;
                    record.rows.retain(|kept| kept.key() != key);
                    match record
                        .settled
                        .iter_mut()
                        .find(|entry| entry.pair == key.pair)
                    {
                        Some(entry) => entry.generation = entry.generation.max(key.generation),
                        None => record.settled.push(key),
                    }
                }
                Ok(Some(record_of(
                    record.revision,
                    record.rows,
                    record.settled,
                )))
            }
            _ => Ok(None),
        }
    }

    /// The rows an apply or the launch marked and has not swapped.
    pub fn marked_rows(&self) -> Result<Vec<WorkExchangeRowKey>, WorkExchangeFault> {
        let state = self.state();
        let mut rows = state
            .marked_rows
            .iter()
            .map(|row| row_key(state, row))
            .collect::<Result<Vec<_>, WorkExchangeFault>>()?;
        rows.sort();
        Ok(rows)
    }

    /// The members an apply or the launch newly names as an acceptor, from
    /// its mark until the record is read again or the launch's write is
    /// known to have written.
    pub fn newly_named(&self) -> Result<Vec<WorkExchangeMember>, WorkExchangeFault> {
        let state = self.state();
        let mut members = state
            .naming
            .iter()
            .map(|member| {
                Ok(WorkExchangeMember {
                    mob: held(&state.naming_mob, member, "mob of a newly named member")?.clone(),
                    name: held(&state.naming_name, member, "name of a newly named member")?.clone(),
                })
            })
            .collect::<Result<Vec<_>, WorkExchangeFault>>()?;
        members.sort();
        Ok(members)
    }

    /// The seats an apply marked for members the rows name as their
    /// acceptor.
    pub fn accepting_marks(&self) -> Result<Vec<WorkExchangeSeatMark>, WorkExchangeFault> {
        let state = self.state();
        marks_of(
            &state.accepting_seat,
            &state.accepting_mob,
            &state.accepting_name,
        )
    }

    /// The seats an apply marked for members that may offer under a row.
    pub fn offering_marks(&self) -> Result<Vec<WorkExchangeSeatMark>, WorkExchangeFault> {
        let state = self.state();
        marks_of(
            &state.offering_seat,
            &state.offering_mob,
            &state.offering_name,
        )
    }
}
