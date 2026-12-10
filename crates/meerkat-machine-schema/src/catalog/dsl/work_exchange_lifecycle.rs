//! Canonical lifecycle authority for the applied work order exchange
//! declaration of ONE host realm.
//!
//! A host declares which mob may offer work orders to which member of
//! another mob: a table of rows, one per pair id. This machine owns that
//! table as it is applied: which rows are in force and at which generation,
//! which are withdrawn and since when, which were settled; the phase of an
//! apply from its mark to the end of its record's write; what became of the
//! declaration the launch carried; and the seats an apply marked for the
//! members the rows name.
//!
//! # Scope discipline
//!
//! One machine state per host realm. Its rows, its revision and its settled
//! rows are what the realm's record holds; everything else is state of the
//! run, is never stored and begins empty. Host-free and store-free: every
//! input carries what the shell read as raw facts, and the guards decide.
//! The machine does NOT own:
//!
//! - **Storage.** The read and the write of the record. The shell reads the
//!   record and hands its rows in one by one; it writes the record where an
//!   effect asks for it and reports which of the three ends the write had.
//! - **A row's content.** What a row discloses and its label change no
//!   party. The shell keeps them beside the row and states, for a declared
//!   row, whether they are the same as the row in force holds.
//! - **Seats and loads.** It reads no mob. An apply states the seats it read
//!   and, for each mob, the number of that mob's latest load at the read
//!   and at the pin; a seat is kept only where both are stated and equal.
//! - **Open halves.** Whether a graph still holds an open half of a
//!   withdrawn row is read by the shell and stated at the settle.
//!
//! # References
//!
//! A row is one pair id at one generation; a member is one name in one mob;
//! a seat is one seat of a member. The machine keys rows, marked members and
//! seats by a reference: a text the typed shell makes from the typed value,
//! one text per value. The machine compares references and reads nothing
//! out of them. A row's pair id and generation, and a marked member's mob
//! and name, are held beside the reference as state.
//!
//! # What it decides
//!
//! - **The table's step.** A declaration at a lower revision than the
//!   applied one is refused. At the applied revision it is either the same
//!   declaration (the same rows in force, each with the same authority and
//!   the same content) or a conflict. At a higher revision each declared
//!   row whose authority the table holds in force keeps its generation; a
//!   row in force that is not declared, or is declared with another
//!   authority, becomes withdrawn at the new revision; and a declared row
//!   the table does not hold in force with that authority starts a new
//!   generation, which is the new revision. A row's authority is its pair
//!   id, its two mobs, who may offer, the member that accepts and where the
//!   other mob is. A withdrawn row never returns to force: the same
//!   authority declared again is a new generation beside it.
//! - **The limit.** An apply that puts a row of a new generation in force
//!   is refused while more withdrawn rows would stand than the limit the
//!   run was opened with. A removal is never refused.
//! - **The apply's phases.** The rows an apply changes or removes are
//!   marked before its record is written and are answered "not decided"
//!   until the write ends. The launch marks the same way for the write of
//!   its own declaration: one rule for both writers. A write that is known
//!   to have written swaps the
//!   table and replaces every seat mark in the same transition; one that is
//!   known not to have written clears the marks; one whose outcome is not
//!   known keeps the marked rows and the newly named members until the
//!   record is read again, and until then an offer to a member it newly
//!   names is answered "not known": the owner applies again by itself, so
//!   that state passes. No path leaves the marked phase without an
//!   input.
//! - **The launch.** What became of the declaration the launch carried:
//!   one of eight standings. A launch that speaks for no composition
//!   applies nothing and changes nothing; that phase has no way out but one
//!   refusal: a launch whose declaration holds a row of another gateway is
//!   refused, whether it speaks or not. A launch whose declaration could
//!   not be recorded is refused too, and the refused phase is terminal.
//! - **Seat marks.** A mark comes only from an apply that answers. Every
//!   such apply replaces all marks. A mark is kept only for a member that a
//!   row of the table, in force or withdrawn, names (as its acceptor, as a
//!   member that may offer, or through a row that lets every member of its
//!   mob offer), and it is forgotten at every load of the member's mob. A
//!   mark kept for a member that only a withdrawn row names serves the uses
//!   already under that row: for a new offer a withdrawn row names nobody,
//!   and a row put in force after the pin is not applied by a mark an
//!   earlier row left.
//! - **Uses.** A row admits a use only in a run that declared the table (the
//!   launch's declaration stands as the applied one, or an apply answered in
//!   this run at the revision the table stands at), only while the record
//!   is read, and only between two
//!   different mobs of this host. A member's own offer also needs the mark
//!   of an apply at exactly the seat it acts from, under a row that stood at
//!   that apply's pin: a row put in force after it admits no member's offer
//!   until an apply pins at its revision. An offer to a member is answered
//!   as applied by the same rule, and only in a run that declared the table
//!   that stands; a pinned seat under a table this run did not declare is
//!   answered not known.
//! - **The settle.** A withdrawn row is settled only where no graph this
//!   host can read holds an open half of it. A settled row leaves the
//!   table, and the record keeps for its pair id the highest generation of
//!   it that was settled, and nothing else: one settled entry for a pair
//!   id, which a later settle of that pair raises and never lowers.
//! - **The sever.** The host may ask to end an open half only for a row the
//!   record, as read in this run, holds as withdrawn, or whose generation
//!   is at or below the highest settled generation of its pair. It may not
//!   ask for a row in force, for a row the record neither holds nor covers,
//!   or before the record was read.
//!
//! # What stays as it is stored
//!
//! Nothing is ended by absence. An open half is left as stored, and
//! unusable, where its realm is never served again, where the record holds
//! no document or cannot be read, and where the record holds no row for its
//! pair id and generation and no settled generation of its pair at or
//! above its own.
//!
//! Before the host's pass at a mob's load has run, a member of that mob
//! whose turn runs can end a half of a withdrawn or settled row from its
//! own side by an act the order's own lifecycle admits without the host:
//! decline an offer it received, close an accepted one with its own item,
//! hand it on inside its own graph, or ask to take back one it sent. It
//! cannot accept such a half and cannot offer across it. Whichever comes
//! first stands: where the member declined first, the half reads declined,
//! the host's sever is answered as a refused repeat, and nobody is woken.
//!
//! # Totality discipline
//!
//! Every (phase, input) pair has an explicit arm, an arm that refuses stays
//! in the phase it matched and changes nothing, and there is no catch-all
//! arm. An input given out of its order is answered as no input of the
//! lifecycle (`InputInvalid`), which the shell treats as a fault of its
//! own.
//!
//! # The audit with a populated domain
//!
//! The CI profile of the generated model draws one value for every
//! reference and stops at seven inputs (see the machine's explicit TLC
//! model in the catalog, which names the 69 arms it cannot reach, in three
//! classes). What needs two references, or more inputs, is checked by a
//! hand-written audit beside the generated model. Its two files are typed
//! against the generated model once that model exists; no file of it
//! exists yet and nothing of it has been run. This is its content.
//!
//! **Domain.** One pair id with two row references (a row of generation 1
//! and the row that replaces it at generation 2), two mobs with one member
//! each, a limit of no withdrawn row or of one, the record's revisions from
//! 0 to 3, and a settled entry at 1 or at 2. Every named fact an arm under
//! audit does not read is fixed to one value (a row between two mobs of
//! this host, every member of the offering mob may offer, no graph holds an
//! open half), so that the fourteen inputs of the deepest named arm stay
//! within reach. The audit drives the generated arms with those values and
//! keeps one history variable beside the model: the set of the arms that
//! fired.
//!
//! **Properties** (invariants over every reachable state):
//!
//! - `AuditASeverFollowsTheSettledEntry`: wherever the record is read, for
//!   a row that is not in force, the answer "may be asked" is the one the
//!   machine can give exactly where the record holds the row as withdrawn
//!   or its stated generation is from 1 to its pair's settled entry, and
//!   "must not be asked" exactly elsewhere. It is stated on which of the
//!   two arms can fire, for every row, pair id and generation of the
//!   domain.
//! - `AuditNoStepOverTheLimit`: a write under way that puts a row in force
//!   leaves no more rows withdrawn, with the rows it withdraws, than the
//!   limit the run was opened with.
//! - `AuditNoUnreachableArmFired`: none of the 18 arms the model names as
//!   reached by no run is among the arms that fired.
//!
//! The facts those 18 arms rest on are generated invariants of the
//! machine, which the CI run checks from the first generation and this
//! audit checks again over its own domain:
//! `a_change_stands_on_a_read_record`,
//! `an_apply_is_of_records_that_keep_it` and
//! `rows_are_marked_only_by_an_apply`.
//!
//! **Witnesses** (each is a scenario the runner requires TLC to reach, as
//! a violation of its negation, so that no property holds vacuously; the
//! first twelve each require that every arm the model's doc lists under
//! their name is among the arms that fired):
//!
//! - `AuditWitnessDeclaredAgainstAnotherRow`,
//!   `AuditWitnessOverTheLimit`, `AuditWitnessUseAdmitted`,
//!   `AuditWitnessUseUndecided`,
//!   `AuditWitnessOfferMayBeNamedInAnotherMob` and
//!   `AuditWitnessSettlingBesideAnotherRow`: the 18 arms that compare two
//!   different references.
//! - `AuditWitnessDeclaredTableUnderAChange`,
//!   `AuditWitnessRowInForceOfADeclaredTable`, `AuditWitnessRowPending`,
//!   `AuditWitnessOfferApplied`, `AuditWitnessPinnedUnderAnotherTable` and
//!   `AuditWitnessAnswersAfterAnUnknownEnd`: the 33 arms deeper than the
//!   CI profile's seven inputs.
//! - `AuditWitnessSeverBelowTheEntry`: with no withdrawn row and a settled
//!   entry at 2, a sever stated at generation 1 was answered "may be
//!   asked".
//!
//! **Mutants** (with `--mutants` the runner seeds one defect at a time
//! into a copy of the generated model and requires TLC to refuse it with
//! the named property):
//!
//! - *The sever's rule is read as "equal to the entry".* Seeded in the
//!   helper `settled_at_or_above`, which `ClassifySeverMayBeAsked` and
//!   `ClassifySeverMustNotBeAsked` read: a generation is covered only where
//!   it equals the pair's settled entry. Refused by
//!   `AuditASeverFollowsTheSettledEntry`; the rule "at or below" shows
//!   only with two generations of one pair.
//! - *A step over the limit is marked.* Seeded in `MarkApply`: its guard
//!   that the step stays within the limit is dropped. Refused by
//!   `AuditNoStepOverTheLimit`.
//! - *A second row is put in force for a pair.* Seeded in
//!   `AdoptRowInForce`: its guard that the pair has no row in force is
//!   dropped. Refused by the generated invariant
//!   `one_row_in_force_for_a_pair`; with the CI profile's one row
//!   reference the second row is refused as a known one before that guard
//!   is read.
//! - *An apply begins over a record that was not read.* Seeded in
//!   `BeginApply`: its guard that the record is read is dropped. Refused
//!   by the generated invariant `a_change_stands_on_a_read_record`.
//! - *An apply begins where the records keep nothing.* Seeded in
//!   `BeginApply`: its guard that the records keep the change is dropped.
//!   Refused by the generated invariant
//!   `an_apply_is_of_records_that_keep_it`, once that apply's write ends
//!   with no known outcome.
//! - *A mark outlives its write.* Seeded in `ApplyWritten`: it leaves the
//!   marked rows as they were. Refused by `AuditNoUnreachableArmFired`
//!   (`ClassifyRowPendingIdle` fires); the runner checks that property
//!   alone for this mutant, since the generated invariant
//!   `rows_are_marked_only_by_an_apply` refuses the same defect one state
//!   earlier.
//!
//! Every property above and each of the two generated invariants the
//! unreachable arms rest on has a mutant of its own.
//!
//! The runner derives its configuration from the generated `ci.cfg` and
//! is registered in the canonical TLC lane's audit shards with that lane's
//! lists. It pins the count of the arms the CI run reached (323, as the
//! first generation run measures it) and is red on a lower one: the
//! model's coverage flag is off, and no reached arm may fall silent behind
//! it.

use super::OptionValueExt;
use meerkat_machine_dsl::machine;

/// Whether the record was read in this run.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeRecordReading {
    /// Not read yet, or a read is being handed in.
    #[default]
    NotRead,
    /// Read: the table is the record.
    Read,
    /// Read, and it is no table this release makes: no row is in force.
    Unreadable,
}

/// What became of the declaration the launch carried.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeLaunchStanding {
    /// The launch carried none.
    #[default]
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

/// Why a launch was refused.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeLaunchRefusal {
    /// Its declaration holds a row whose other mob is another gateway's.
    #[default]
    RouteNotServed,
    /// Its declaration is newer than the applied one and was not recorded.
    NotRecorded,
    /// The outcome of its record's write is not known.
    OutcomeNotKnown,
}

/// Who may offer under a row.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeOfferers {
    /// The members the row names.
    #[default]
    Members,
    /// Every member of the offering mob.
    EveryMember,
    /// The pair itself: the offering mob is another gateway's.
    ThePair,
}

/// Where the other mob of a row is.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeRoute {
    /// Both mobs are mobs of this host.
    #[default]
    SameHost,
    /// The accepting mob is another gateway's.
    ToGateway,
    /// The offering mob is another gateway's.
    FromGateway,
}

/// How a row of the record stands, as the shell hands it in.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeRowStanding {
    /// The row admits orders.
    #[default]
    InForce,
    /// The row is withdrawn and not settled.
    Withdrawn,
}

/// What the shell read of one graph's halves of a withdrawn row.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeGraphReading {
    /// The graph was read and holds an open half.
    #[default]
    HoldsOpen,
    /// The graph was read and holds no open half.
    Clear,
    /// The graph's mob is gone, and its realm is not served any more.
    GoneWithItsMob,
}

/// How a mob of this host uses a row.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeUsage {
    /// A member of the offering mob offers to the acceptor.
    #[default]
    Offers,
    /// The offering mob takes back what its member offered.
    CarriedBack,
    /// The accepting mob takes in an offer.
    CarriedIn,
    /// The acceptor holds what it was offered.
    Holds,
}

/// What a declaration is against the table it was declared over.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeDeclarationVerdict {
    /// The applied revision with other rows or other content.
    #[default]
    Conflict,
    /// The applied declaration: nothing is written.
    Unchanged,
    /// A higher revision the table takes: the record is written.
    Step,
    /// A higher revision that puts a row in force over too many withdrawn
    /// rows.
    TooManyWithdrawn,
}

/// What an apply that answers did.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeApplyOutcome {
    /// The declaration already was the applied one.
    #[default]
    Unchanged,
    /// The declaration is now the applied one.
    Applied,
}

/// How a write that did not answer "written" ended.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeWriteEnd {
    /// The write's own call did not say whether it committed.
    #[default]
    OutcomeNotKnown,
    /// Known not to have written.
    NotWritten,
}

/// Why an input was refused.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeLifecycleRefusal {
    /// The run was not opened, or its launch was refused.
    #[default]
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

/// Why an input is no input of the lifecycle at all: a fault of the shell
/// that gave it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkExchangeLifecycleInvalid {
    /// The input was given outside its place in the order of inputs.
    #[default]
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

machine! {
    machine WorkExchangeLifecycleMachine {
        version: 1,
        rust: "self" / "catalog::dsl::work_exchange_lifecycle",

        state {
            lifecycle_phase: WorkExchangeLifecyclePhase,

            // ---- Fixed at the open -------------------------------------
            // The launch speaks for its composition.
            speaks: bool,
            // The host's records keep the realm's document.
            keeps_document: bool,
            // More withdrawn rows than this refuse an apply that puts a
            // row of a new generation in force.
            withdrawn_limit: u64,

            // ---- The record, as read in this run ------------------------
            record: Enum<WorkExchangeRecordReading>,
            // A row handed in during the read under way was no row of a
            // table: the read ends as unreadable.
            read_malformed: bool,

            // ---- The table (what the record holds) ----------------------
            // The applied revision; 0 while no declaration is applied.
            revision: u64,
            // Every row, by its reference: its pair id and generation, and
            // its authority.
            row_pair: Map<String, String>,
            row_generation: Map<String, u64>,
            row_offering_mob: Map<String, String>,
            row_accepting_mob: Map<String, String>,
            row_offerers: Map<String, Enum<WorkExchangeOfferers>>,
            row_offerer_members: Map<String, Set<String>>,
            row_acceptor: Map<String, String>,
            row_route: Map<String, Enum<WorkExchangeRoute>>,
            // The contact or the grant of a row whose other mob is another
            // gateway's; no key for a row between two mobs of this host.
            row_route_name: Map<String, String>,
            // The revision each withdrawn row was withdrawn at.
            row_withdrawn_at: Map<String, u64>,
            // Where each row stands: in exactly one of the three.
            in_force_set: Set<String>,
            withdrawn_set: Set<String>,
            // Rows a declaration under way would put in force: in no force
            // until its write is known to have written.
            staged_set: Set<String>,
            // The row in force for each pair id.
            in_force_row: Map<String, String>,
            // Settled rows: for each pair id the highest generation of it
            // that was settled, and nothing else.
            settled_generation: Map<String, u64>,

            // ---- The launch ---------------------------------------------
            launch: Enum<WorkExchangeLaunchStanding>,
            launch_revision: Option<u64>,
            // The revision an apply answered at in this run: the table's
            // revision when the latest apply pinned or swapped it; 0 while
            // no apply answered (an apply answers at a revision of one or
            // more). One member for two readings. The run declared the
            // table by an apply only while the table stands at exactly
            // that revision. And a seat mark answers a new offer as
            // applied, and admits a member's own offer, only by a row in
            // force that stood at that pin: a row whose generation is not
            // above it.
            pinned_revision: u64,

            // ---- A declaration under way --------------------------------
            staged_revision: u64,
            for_launch: bool,
            declared_pairs: Set<String>,
            // A declared row at the applied revision that the table does
            // not hold in force with that authority.
            declaration_differs: bool,
            // The rows in force the declaration does not keep.
            to_withdraw: Set<String>,
            // The rows it keeps with other content.
            content_changed: Set<String>,
            // The members its new rows name as acceptor that no row names
            // now, and their mobs.
            staged_naming: Set<String>,
            staged_naming_mobs: Set<String>,
            // Each of those members' mob and name.
            staged_naming_mob: Map<String, String>,
            staged_naming_name: Map<String, String>,

            // ---- The marks of an apply's or the launch's write ------------
            // The rows the write changes or removes.
            marked_rows: Set<String>,
            // The members the write newly names, from its mark until the
            // record is read again.
            naming: Set<String>,
            // Their mobs, while the write is under way.
            naming_mobs: Set<String>,
            // Each newly named member's mob and name.
            naming_mob: Map<String, String>,
            naming_name: Map<String, String>,

            // ---- A settle under way -------------------------------------
            settling: Set<String>,

            // ---- Seat marks, by member reference ------------------------
            accepting_seat: Map<String, String>,
            accepting_mob: Map<String, String>,
            accepting_name: Map<String, String>,
            offering_seat: Map<String, String>,
            offering_mob: Map<String, String>,
            offering_name: Map<String, String>,
        }

        init(Closed) {
            speaks = false,
            keeps_document = false,
            withdrawn_limit = 0,
            record = WorkExchangeRecordReading::NotRead,
            read_malformed = false,
            revision = 0,
            row_pair = EmptyMap,
            row_generation = EmptyMap,
            row_offering_mob = EmptyMap,
            row_accepting_mob = EmptyMap,
            row_offerers = EmptyMap,
            row_offerer_members = EmptyMap,
            row_acceptor = EmptyMap,
            row_route = EmptyMap,
            row_route_name = EmptyMap,
            row_withdrawn_at = EmptyMap,
            in_force_set = EmptySet,
            withdrawn_set = EmptySet,
            staged_set = EmptySet,
            in_force_row = EmptyMap,
            settled_generation = EmptyMap,
            launch = WorkExchangeLaunchStanding::Absent,
            launch_revision = None,
            pinned_revision = 0,
            staged_revision = 0,
            for_launch = false,
            declared_pairs = EmptySet,
            declaration_differs = false,
            to_withdraw = EmptySet,
            content_changed = EmptySet,
            staged_naming = EmptySet,
            staged_naming_mobs = EmptySet,
            staged_naming_mob = EmptyMap,
            staged_naming_name = EmptyMap,
            marked_rows = EmptySet,
            naming = EmptySet,
            naming_mobs = EmptySet,
            naming_mob = EmptyMap,
            naming_name = EmptyMap,
            settling = EmptySet,
            accepting_seat = EmptyMap,
            accepting_mob = EmptyMap,
            accepting_name = EmptyMap,
            offering_seat = EmptyMap,
            offering_mob = EmptyMap,
            offering_name = EmptyMap,
        }

        terminal [Refused]

        phase WorkExchangeLifecyclePhase {
            // The run is not opened.
            Closed,
            // The launch speaks for no composition: the record is read
            // once, nothing is applied, settled or marked, and no use is
            // admitted. No way out but one refusal: a launch whose
            // declaration holds a row of another gateway is refused.
            Candidate,
            // The launch was refused. Terminal.
            Refused,
            // The run speaks; no change is under way.
            Idle,
            // A read of the record is being handed in, row by row.
            Reading,
            // A declaration is being handed in, row by row, over the
            // record as read.
            Declaring,
            // An apply or the launch marked its rows and is inside its
            // record's write.
            Marked,
            // An apply's write ended with no known outcome: its marked
            // rows and newly named members stand until the record is read
            // again, and an offer to a member it newly names is not known.
            Unresolved,
            // A settle is inside its record's write.
            Settling,
        }

        input WorkExchangeLifecycleInput {
            // The run opens. `speaks` is whether the launch speaks for its
            // composition; `keeps_document` whether the host's records
            // keep the realm's document; `withdrawn_limit` the number of
            // withdrawn rows over which no new row is put in force.
            Open { speaks: bool, keeps_document: bool, withdrawn_limit: u64 },

            // A read of the record begins: the shell read the document and
            // hands in what it holds.
            BeginRecordRead,
            // One row of the record.
            AdoptRow {
                row: String,
                pair: String,
                generation: u64,
                standing: Enum<WorkExchangeRowStanding>,
                withdrawn_at: u64,
                offering_mob: String,
                accepting_mob: String,
                offerers: Enum<WorkExchangeOfferers>,
                offerer_members: Set<String>,
                acceptor: String,
                route: Enum<WorkExchangeRoute>,
                route_name: String
            },
            // One settled row of the record.
            AdoptSettled { row: String, pair: String, generation: u64 },
            // The read ends. `readable` is whether the document is one this
            // release reads (a record with no document is, at revision 0).
            EndRecordRead { revision: u64, readable: bool },

            // A declaration begins: the launch's (`for_launch`) or an
            // apply's at run time. `another_gateways_row` is whether it
            // holds a row whose other mob is another gateway's.
            BeginDeclaration { revision: u64, for_launch: bool, another_gateways_row: bool },
            // One declared row. `row` is the pair's row in force as the
            // shell read it from the table (any reference where the pair
            // has none); `new_row` the reference of the pair at the
            // declaration's revision; `acceptor_member` the reference of
            // the accepting member; `same_content` whether the row
            // discloses and is labelled as the row in force is.
            DeclareRow {
                pair: String,
                row: String,
                new_row: String,
                offering_mob: String,
                accepting_mob: String,
                offerers: Enum<WorkExchangeOfferers>,
                offerer_members: Set<String>,
                acceptor: String,
                acceptor_member: String,
                same_content: bool
            },
            // Every row was handed in: what is the declaration against the
            // table? Changes nothing.
            JudgeDeclaration,
            // An apply gives its declaration up before its mark (it was
            // refused, or a seat could not be read).
            AbandonDeclaration,
            // An apply marks its rows and begins its record's write.
            MarkApply,
            // An apply whose declaration is the applied one writes nothing
            // and pins the seats it read. `accepting` and `offering` are
            // the seats by member reference; `member_mob` and
            // `member_name` each such member's mob and name; `read_at` and
            // `now` the number of each mob's latest load when the seats
            // were read and at this pin. A seat whose mob has no number at
            // the pin is not kept.
            PinUnchanged {
                accepting: Map<String, String>,
                offering: Map<String, String>,
                member_mob: Map<String, String>,
                member_name: Map<String, String>,
                read_at: Map<String, u64>,
                now: Map<String, u64>
            },
            // The launch's declaration was handed in: its standing, or its
            // record's write.
            ConcludeLaunch,
            // The apply's write is known to have written. The members as
            // for `PinUnchanged`.
            ApplyWritten {
                accepting: Map<String, String>,
                offering: Map<String, String>,
                member_mob: Map<String, String>,
                member_name: Map<String, String>,
                read_at: Map<String, u64>,
                now: Map<String, u64>
            },
            // The launch's write is known to have written.
            LaunchWritten,
            // The write is known not to have written.
            ApplyNotWritten,
            // The write's own call did not say whether it committed.
            ApplyOutcomeNotKnown,

            // The carrier ended every order of a withdrawn row and asks to
            // settle it. Each graph's reading is a raw fact.
            SettleWithdrawn {
                row: String,
                sending_graph: Enum<WorkExchangeGraphReading>,
                receiving_graph: Enum<WorkExchangeGraphReading>
            },
            // The settle's write is known to have written.
            SettleWritten,
            // The settle's write did not answer "written".
            SettleNotSettled { end: Enum<WorkExchangeWriteEnd> },

            // A load of the mob began; the mob was loaded.
            MobLoadBegan { mob: String },
            MobLoaded { mob: String },

            // How does the row stand? Changes nothing.
            ClassifyRow { row: String },
            // Does the pair's row in force admit this use by `mob`?
            // `row` and `generation` are the pair's row in force as the
            // shell read it; `member` the mob's own member and
            // `counterpart` the other side's (the acceptor for an offer
            // and a taking back, the offerer for a taking in and a
            // holding); `member_ref` and `seat` the asker and the seat it
            // acts from, for an offer. Changes nothing.
            ClassifyUse {
                pair: String,
                row: String,
                generation: u64,
                mob: String,
                usage: Enum<WorkExchangeUsage>,
                member: String,
                counterpart: String,
                member_ref: String,
                seat: String
            },
            // How does a member stand for a new offer to it? Changes
            // nothing.
            ClassifyOffer { mob: String, name: String, member_ref: String },
            // May the host ask to end an open half of the row? `pair` and
            // `generation` are the row's own, stated beside its reference.
            // Changes nothing.
            ClassifySever { row: String, pair: String, generation: u64 },
            // May a change at run time (an apply, a settle) begin? Asked
            // before the record is read. Changes nothing.
            ClassifyChange { another_gateways_row: bool },
            // Did this run declare the table? Changes nothing.
            ClassifyTable,
            // Does the launch's declaration stand as the applied one?
            // Changes nothing.
            ClassifyLaunch,
        }

        effect WorkExchangeLifecycleEffect {
            // The table is the record, at this revision.
            RecordAdopted { revision: u64 },
            // The record is no table: no row is in force.
            RecordHeldUnreadable,
            // What became of the launch's declaration.
            LaunchStandingSet { standing: Enum<WorkExchangeLaunchStanding> },
            // The launch is refused.
            LaunchRefused { reason: Enum<WorkExchangeLaunchRefusal> },
            // What the declaration is against the table.
            DeclarationJudged { verdict: Enum<WorkExchangeDeclarationVerdict> },
            // Write the record: the table with the staged rows in force at
            // this revision and the rows not kept withdrawn at it.
            RecordWriteRequested { revision: u64 },
            // The apply answers, with the seat marks that stand now.
            ApplyAnswered {
                outcome: Enum<WorkExchangeApplyOutcome>,
                accepting: Map<String, String>,
                offering: Map<String, String>
            },
            // The apply's write did not answer "written".
            ApplyEnded { end: Enum<WorkExchangeWriteEnd> },
            // Write the record without the row.
            SettleWriteRequested { row: String },
            // The row is settled.
            RowSettled,
            // The settle's write did not answer "written".
            SettleEnded { end: Enum<WorkExchangeWriteEnd> },
            // The row is in force, in a table of this revision.
            RowInForce { revision: u64 },
            // An apply or the launch marked the row and has not swapped.
            RowPending,
            // Every other case.
            RowNotInForce,
            // The row admits the use, at this generation.
            UseAdmitted { generation: u64 },
            // The row would admit the use, and an apply or the launch
            // marked it.
            UseUndecided { generation: u64 },
            // The use is not declared.
            UseNotAdmitted,
            // An apply made in this load pinned this seat for the member,
            // a row in force that stood at that apply names it, and this
            // run declared the table that stands.
            OfferAppliedInThisLoad { seat: String },
            // No row in force names the member as its acceptor.
            OfferNotDeclared,
            // No apply reached a seat of the member in this load, or the
            // row in force that names it was put in force after the apply
            // that pinned its seat.
            OfferNotApplied,
            // A write that names a new acceptor in the member's mob is
            // under way, a write of no known outcome may have named the
            // member itself, or the member's seat is pinned and this run
            // did not declare the table that stands: ask again.
            OfferNotKnown,
            // The host may ask to end an open half of the row.
            SeverMayBeAsked,
            // It may not.
            SeverMustNotBeAsked,
            // A change at run time may begin: read the record.
            ChangeMayBegin,
            // This run declared the table, which stands at this revision.
            TableDeclared { revision: u64 },
            // This run did not declare the table: no row of it admits a use.
            TableNotDeclared,
            // The launch's declaration stands as the applied one.
            LaunchDeclarationStands,
            // It does not: the launch carried none, it got another standing,
            // or the table stands at another revision.
            LaunchDeclarationDoesNotStand,
            // The input is refused with this code.
            InputRefused { reason: Enum<WorkExchangeLifecycleRefusal> },
            // The input is no input of the lifecycle.
            InputInvalid { reason: Enum<WorkExchangeLifecycleInvalid> },
        }

        // The launch's declaration stands as the applied one: the record is
        // read, the launch applied its declaration or carried the applied
        // one, and the table stands at exactly that declaration's revision.
        helper launch_declaration_stands(
            record: WorkExchangeRecordReading,
            launch: WorkExchangeLaunchStanding,
            launch_revision: Option<u64>,
            revision: u64
        ) -> bool {
            record == WorkExchangeRecordReading::Read
                && (launch == WorkExchangeLaunchStanding::Applied
                    || launch == WorkExchangeLaunchStanding::SameAsApplied)
                && launch_revision == Some(revision)
        }

        // The run declared the table: the record is read, and the table
        // stands at exactly the revision an apply answered at in this run
        // (which is one or more: 0 says that no apply answered), or the
        // launch's declaration stands as the applied one. A table read
        // later at another revision was declared by somebody else.
        helper declared_in_this_run(
            record: WorkExchangeRecordReading,
            pinned_revision: u64,
            launch: WorkExchangeLaunchStanding,
            launch_revision: Option<u64>,
            revision: u64
        ) -> bool {
            (record == WorkExchangeRecordReading::Read
                && pinned_revision >= 1
                && pinned_revision == revision)
                || launch_declaration_stands(record, launch, launch_revision, revision)
        }

        // A row in force names `name` of `mob` as its acceptor. A row whose
        // accepting mob is another gateway's names no member of this host.
        // A withdrawn row and a staged one name nobody for a new offer.
        helper in_force_names_acceptor(
            accepting_mobs: Map<String, String>,
            acceptors: Map<String, String>,
            routes: Map<String, Enum<WorkExchangeRoute>>,
            in_force: Set<String>,
            mob: String,
            name: String
        ) -> bool {
            exists(known in in_force,
                routes.get_copied(known) != Some(WorkExchangeRoute::ToGateway)
                && accepting_mobs.get_cloned(known).get("value") == mob
                && acceptors.get_cloned(known).get("value") == name)
        }

        // A row in force that stood at the latest pin names `name` of `mob`
        // as its acceptor: a row in force whose generation is not above the
        // revision that apply answered at. A row put in force after the pin
        // was pinned by nobody, whatever mark its acceptor keeps from an
        // earlier row.
        helper pinned_row_names_acceptor(
            accepting_mobs: Map<String, String>,
            acceptors: Map<String, String>,
            routes: Map<String, Enum<WorkExchangeRoute>>,
            generations: Map<String, u64>,
            in_force: Set<String>,
            pinned_revision: u64,
            mob: String,
            name: String
        ) -> bool {
            exists(known in in_force,
                routes.get_copied(known) != Some(WorkExchangeRoute::ToGateway)
                && accepting_mobs.get_cloned(known).get("value") == mob
                && acceptors.get_cloned(known).get("value") == name
                && generations.get_copied(known).get("value") <= pinned_revision)
        }

        // The generation is not the pair's settled one.
        helper off_settled(settled: Map<String, u64>, pair: String, generation: u64) -> bool {
            !settled.contains_key(pair)
                || settled.get_copied(pair).get("value") != generation
        }

        // No row stands under the reference, no row stands for the pair id
        // at the generation, and the generation is not the pair's settled
        // one.
        helper row_is_new(
            pairs: Map<String, String>,
            generations: Map<String, u64>,
            settled: Map<String, u64>,
            row: String,
            pair: String,
            generation: u64
        ) -> bool {
            !pairs.contains_key(row)
                && off_settled(settled, pair, generation)
                && generation >= 1
                && !exists(known in pairs.keys(),
                    pairs.get_cloned(known).get("value") == pair
                    && generations.get_copied(known).get("value") == generation)
        }

        // The generation stands above the pair's settled one.
        helper above_settled(settled: Map<String, u64>, pair: String, generation: u64) -> bool {
            !settled.contains_key(pair)
                || settled.get_copied(pair).get("value") < generation
        }

        // The generation is one the pair's settled entry covers: it is at
        // or below the highest settled generation of that pair.
        helper settled_at_or_above(settled: Map<String, u64>, pair: String, generation: u64) -> bool {
            generation >= 1
                && settled.contains_key(pair)
                && generation <= settled.get_copied(pair).get("value")
        }

        // A settled entry of a table: the pair has no entry yet, and no
        // row of the table stands at its generation.
        helper entry_is_new(
            pairs: Map<String, String>,
            generations: Map<String, u64>,
            settled: Map<String, u64>,
            row: String,
            pair: String,
            generation: u64
        ) -> bool {
            !settled.contains_key(pair)
                && generation >= 1
                && !pairs.contains_key(row)
                && !exists(known in pairs.keys(),
                    pairs.get_cloned(known).get("value") == pair
                    && generations.get_copied(known).get("value") == generation)
        }

        // The settle of the row raises its pair's settled entry: the pair
        // has none, or a lower one.
        helper raises_the_entry(
            settled: Map<String, u64>,
            pairs: Map<String, String>,
            generations: Map<String, u64>,
            row: String
        ) -> bool {
            above_settled(
                settled,
                pairs.get_cloned(row).get("value"),
                generations.get_copied(row).get("value"))
        }

        // No generation, no withdrawal and no settled entry is later than
        // the revision.
        helper table_within(
            generations: Map<String, u64>,
            withdrawn_at: Map<String, u64>,
            settled: Map<String, u64>,
            revision: u64
        ) -> bool {
            for_all(known in generations.keys(),
                generations.get_copied(known).get("value") <= revision)
            && for_all(known in withdrawn_at.keys(),
                withdrawn_at.get_copied(known).get("value") <= revision)
            && for_all(known in settled.keys(),
                settled.get_copied(known).get("value") <= revision)
        }

        // The row holds this authority between two mobs of this host.
        helper same_authority(
            offering_mobs: Map<String, String>,
            accepting_mobs: Map<String, String>,
            kinds: Map<String, Enum<WorkExchangeOfferers>>,
            members: Map<String, Set<String>>,
            acceptors: Map<String, String>,
            routes: Map<String, Enum<WorkExchangeRoute>>,
            row: String,
            offering_mob: String,
            accepting_mob: String,
            offerers: WorkExchangeOfferers,
            offerer_members: Set<String>,
            acceptor: String
        ) -> bool {
            offering_mobs.get_cloned(row) == Some(offering_mob)
                && accepting_mobs.get_cloned(row) == Some(accepting_mob)
                && kinds.get_copied(row) == Some(offerers)
                && members.get_cloned(row) == Some(offerer_members)
                && acceptors.get_cloned(row) == Some(acceptor)
                && routes.get_copied(row) == Some(WorkExchangeRoute::SameHost)
        }

        // A row outside `skip` names `name` of `mob` as its acceptor. A row
        // whose accepting mob is another gateway's names no member of this
        // host.
        helper names_acceptor(
            accepting_mobs: Map<String, String>,
            acceptors: Map<String, String>,
            routes: Map<String, Enum<WorkExchangeRoute>>,
            skip: Set<String>,
            mob: String,
            name: String
        ) -> bool {
            exists(known in acceptors.keys(),
                !skip.contains(known)
                && routes.get_copied(known) != Some(WorkExchangeRoute::ToGateway)
                && accepting_mobs.get_cloned(known).get("value") == mob
                && acceptors.get_cloned(known).get("value") == name)
        }

        // A row outside `skip` lets `name` of `mob` offer: it names the
        // member, or it is a row between two mobs of this host that lets
        // every member of its offering mob offer.
        helper lets_offer(
            offering_mobs: Map<String, String>,
            kinds: Map<String, Enum<WorkExchangeOfferers>>,
            members: Map<String, Set<String>>,
            routes: Map<String, Enum<WorkExchangeRoute>>,
            skip: Set<String>,
            mob: String,
            name: String
        ) -> bool {
            exists(known in offering_mobs.keys(),
                !skip.contains(known)
                && offering_mobs.get_cloned(known).get("value") == mob
                && (
                    (kinds.get_copied(known) == Some(WorkExchangeOfferers::Members)
                        && routes.get_copied(known) != Some(WorkExchangeRoute::FromGateway)
                        && members.get_cloned(known).get("value").contains(name))
                    || (kinds.get_copied(known) == Some(WorkExchangeOfferers::EveryMember)
                        && routes.get_copied(known) == Some(WorkExchangeRoute::SameHost))
                ))
        }

        // The row lets `name` offer under it.
        helper row_lets_offer(
            kinds: Map<String, Enum<WorkExchangeOfferers>>,
            members: Map<String, Set<String>>,
            row: String,
            name: String
        ) -> bool {
            kinds.get_copied(row) == Some(WorkExchangeOfferers::EveryMember)
                || (kinds.get_copied(row) == Some(WorkExchangeOfferers::Members)
                    && members.get_cloned(row).get("value").contains(name))
        }

        // The row, between two different mobs of this host, admits the use
        // by `mob` as far as the parties go.
        helper row_admits(
            offering_mobs: Map<String, String>,
            accepting_mobs: Map<String, String>,
            kinds: Map<String, Enum<WorkExchangeOfferers>>,
            members: Map<String, Set<String>>,
            acceptors: Map<String, String>,
            routes: Map<String, Enum<WorkExchangeRoute>>,
            row: String,
            mob: String,
            usage: WorkExchangeUsage,
            member: String,
            counterpart: String
        ) -> bool {
            routes.get_copied(row) == Some(WorkExchangeRoute::SameHost)
                && offering_mobs.get_cloned(row) != accepting_mobs.get_cloned(row)
                && (
                    ((usage == WorkExchangeUsage::Offers || usage == WorkExchangeUsage::CarriedBack)
                        && offering_mobs.get_cloned(row) == Some(mob)
                        && row_lets_offer(kinds, members, row, member)
                        && acceptors.get_cloned(row) == Some(counterpart))
                    || (usage == WorkExchangeUsage::CarriedIn
                        && accepting_mobs.get_cloned(row) == Some(mob)
                        && row_lets_offer(kinds, members, row, counterpart))
                    || (usage == WorkExchangeUsage::Holds
                        && accepting_mobs.get_cloned(row) == Some(mob)
                        && acceptors.get_cloned(row) == Some(member)
                        && row_lets_offer(kinds, members, row, counterpart))
                )
        }

        // ------------------------------------------------------------------
        // Invariants
        // ------------------------------------------------------------------

        // A row stands in exactly one place: in force, withdrawn or staged.
        invariant a_row_stands_in_one_place {
            for_all(row in self.row_pair.keys(),
                self.in_force_set.contains(row)
                || self.withdrawn_set.contains(row)
                || self.staged_set.contains(row))
            && for_all(row in self.in_force_set,
                self.row_pair.contains_key(row)
                && !self.withdrawn_set.contains(row)
                && !self.staged_set.contains(row))
            && for_all(row in self.withdrawn_set,
                self.row_pair.contains_key(row) && !self.staged_set.contains(row))
            && for_all(row in self.staged_set, self.row_pair.contains_key(row))
        }

        // A row has every part of its authority.
        invariant a_row_is_whole {
            self.row_pair.keys() == self.row_generation.keys()
                && self.row_pair.keys() == self.row_offering_mob.keys()
                && self.row_pair.keys() == self.row_accepting_mob.keys()
                && self.row_pair.keys() == self.row_offerers.keys()
                && self.row_pair.keys() == self.row_offerer_members.keys()
                && self.row_pair.keys() == self.row_acceptor.keys()
                && self.row_pair.keys() == self.row_route.keys()
                && for_all(row in self.row_route_name.keys(), self.row_pair.contains_key(row))
        }

        // Exactly the withdrawn rows say when they were withdrawn.
        invariant withdrawn_rows_say_when {
            for_all(row in self.withdrawn_set, self.row_withdrawn_at.contains_key(row))
            && for_all(row in self.row_withdrawn_at.keys(), self.withdrawn_set.contains(row))
        }

        // One row is in force for a pair id, and the index names it.
        invariant one_row_in_force_for_a_pair {
            for_all(pair in self.in_force_row.keys(),
                self.in_force_set.contains(self.in_force_row.get_cloned(pair).get("value"))
                && self.row_pair.get_cloned(self.in_force_row.get_cloned(pair).get("value"))
                    == Some(pair))
            && for_all(row in self.in_force_set,
                self.in_force_row.get_cloned(self.row_pair.get_cloned(row).get("value"))
                    == Some(row))
        }

        // Outside a read: a generation is from 1 to the applied revision, a
        // row was withdrawn after its generation and no later than the
        // applied revision, and a staged row has the generation of the
        // declaration under way.
        invariant generations_stand_within_the_revision {
            self.lifecycle_phase == Phase::Reading
            || (
                for_all(row in self.in_force_set,
                    self.row_generation.get_copied(row).get("value") >= 1
                    && self.row_generation.get_copied(row).get("value") <= self.revision)
                && for_all(row in self.withdrawn_set,
                    self.row_generation.get_copied(row).get("value") >= 1
                    && self.row_generation.get_copied(row).get("value")
                        < self.row_withdrawn_at.get_copied(row).get("value")
                    && self.row_withdrawn_at.get_copied(row).get("value") <= self.revision)
                && for_all(row in self.staged_set,
                    self.row_generation.get_copied(row).get("value") == self.staged_revision)
            )
        }

        // Outside a read: no revision, no row.
        invariant no_table_holds_no_row {
            self.lifecycle_phase == Phase::Reading
            || self.revision > 0
            || (self.in_force_set.len() == 0 && self.withdrawn_set.len() == 0)
        }

        // A settled row is no row of the table any more: no row stands at
        // its pair's settled generation.
        invariant a_settled_row_is_gone {
            for_all(row in self.row_pair.keys(),
                off_settled(
                    self.settled_generation,
                    self.row_pair.get_cloned(row).get("value"),
                    self.row_generation.get_copied(row).get("value")))
        }

        // A declaration is staged only from its begin to the end of its
        // write.
        invariant a_declaration_is_staged_only_inside_an_apply {
            self.lifecycle_phase == Phase::Declaring
            || self.lifecycle_phase == Phase::Marked
            || self.lifecycle_phase == Phase::Unresolved
            || self.lifecycle_phase == Phase::Refused
            || (
                self.staged_set.len() == 0
                && self.to_withdraw.len() == 0
                && self.content_changed.len() == 0
                && self.declared_pairs.len() == 0
                && self.staged_naming.len() == 0
                && self.staged_naming_mobs.len() == 0
                && self.declaration_differs == false
                && self.staged_revision == 0
                && self.for_launch == false
            )
        }

        // Rows are marked, and members newly named, only from the mark of
        // an apply or of the launch until the record is read again; a
        // whole mob is "not known" only while that write is under way.
        invariant rows_are_marked_only_by_an_apply {
            (
                self.lifecycle_phase == Phase::Marked
                || self.lifecycle_phase == Phase::Unresolved
                || self.lifecycle_phase == Phase::Refused
                || (self.marked_rows.len() == 0 && self.naming.len() == 0)
            )
            && (
                self.lifecycle_phase == Phase::Marked
                || self.lifecycle_phase == Phase::Refused
                || self.naming_mobs.len() == 0
            )
        }

        // A newly named member is one no row in force names: it is named as
        // an acceptor by staged rows, and at most by withdrawn ones beside
        // them, from the mark until the record is read again. So a member
        // a row in force names is never among them.
        invariant a_newly_named_member_is_named_by_no_standing_row {
            for_all(member in self.naming,
                self.naming_mob.contains_key(member)
                && self.naming_name.contains_key(member)
                && !in_force_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.in_force_set,
                    self.naming_mob.get_cloned(member).get("value"),
                    self.naming_name.get_cloned(member).get("value")))
            && for_all(member in self.naming_mob.keys(), self.naming.contains(member))
            && for_all(member in self.naming_name.keys(), self.naming.contains(member))
        }

        // The record is written only for a step to a higher revision.
        invariant a_write_is_of_a_higher_revision {
            self.lifecycle_phase != Phase::Marked || self.staged_revision > self.revision
        }

        // A settle under way names one withdrawn row, and only then.
        invariant a_settle_names_one_withdrawn_row {
            (
                self.lifecycle_phase != Phase::Settling
                || (self.settling.len() == 1
                    && for_all(row in self.settling, self.withdrawn_set.contains(row)))
            )
            && (self.lifecycle_phase == Phase::Settling || self.settling.len() == 0)
        }

        // A launch that speaks for no composition changes nothing: no
        // apply answered and no seat is marked.
        invariant a_candidate_changes_nothing {
            self.lifecycle_phase != Phase::Candidate
            || (
                self.speaks == false
                && self.pinned_revision == 0
                && self.accepting_seat.keys().len() == 0
                && self.offering_seat.keys().len() == 0
                && self.marked_rows.len() == 0
            )
        }

        // A change stands on a record that was read: while a declaration is
        // handed in, while its write or a settle's is under way, and after
        // a write with no known outcome, the record is read.
        invariant a_change_stands_on_a_read_record {
            (
                self.lifecycle_phase != Phase::Declaring
                && self.lifecycle_phase != Phase::Marked
                && self.lifecycle_phase != Phase::Unresolved
                && self.lifecycle_phase != Phase::Settling
            )
            || self.record == WorkExchangeRecordReading::Read
        }

        // An apply and a settle are of records that keep the change: after
        // an apply's write with no known outcome, and while a settle is
        // under way, the host's records keep the document.
        invariant an_apply_is_of_records_that_keep_it {
            (
                self.lifecycle_phase != Phase::Unresolved
                && self.lifecycle_phase != Phase::Settling
            )
            || self.keeps_document
        }

        // A change is made only by a launch that speaks.
        invariant a_change_is_made_by_a_launch_that_speaks {
            (
                self.lifecycle_phase != Phase::Idle
                && self.lifecycle_phase != Phase::Declaring
                && self.lifecycle_phase != Phase::Marked
                && self.lifecycle_phase != Phase::Unresolved
                && self.lifecycle_phase != Phase::Settling
            )
            || self.speaks
        }

        // A standing of the launch's declaration names its revision.
        invariant a_standing_names_its_launch {
            self.launch == WorkExchangeLaunchStanding::Absent || self.launch_revision != None
        }

        // A mark has its member's mob and name.
        invariant a_mark_is_whole {
            self.accepting_seat.keys() == self.accepting_mob.keys()
                && self.accepting_seat.keys() == self.accepting_name.keys()
                && self.offering_seat.keys() == self.offering_mob.keys()
                && self.offering_seat.keys() == self.offering_name.keys()
        }

        // Outside a read: a mark names a member that a row of the table, in
        // force or withdrawn, names.
        invariant a_mark_names_a_declared_member {
            self.lifecycle_phase == Phase::Reading
            || (
                for_all(member in self.accepting_seat.keys(),
                    names_acceptor(
                        self.row_accepting_mob,
                        self.row_acceptor,
                        self.row_route,
                        self.staged_set,
                        self.accepting_mob.get_cloned(member).get("value"),
                        self.accepting_name.get_cloned(member).get("value")))
                && for_all(member in self.offering_seat.keys(),
                    lets_offer(
                        self.row_offering_mob,
                        self.row_offerers,
                        self.row_offerer_members,
                        self.row_route,
                        self.staged_set,
                        self.offering_mob.get_cloned(member).get("value"),
                        self.offering_name.get_cloned(member).get("value")))
            )
        }

        // Requests and realizations: the shell writes the record, or takes
        // the table as read.
        disposition RecordAdopted => local seam OwnerRealizationOnly,
        disposition RecordHeldUnreadable => local seam OwnerRealizationOnly,
        disposition RecordWriteRequested => local seam OwnerRealizationOnly,
        disposition SettleWriteRequested => local seam OwnerRealizationOnly,
        // Verdicts: the shell mirrors them as its typed answers.
        disposition LaunchStandingSet => local seam SurfaceResultAlignment,
        disposition LaunchRefused => local seam SurfaceResultAlignment,
        disposition DeclarationJudged => local seam SurfaceResultAlignment,
        disposition ApplyAnswered => local seam SurfaceResultAlignment,
        disposition ApplyEnded => local seam SurfaceResultAlignment,
        disposition RowSettled => local seam SurfaceResultAlignment,
        disposition SettleEnded => local seam SurfaceResultAlignment,
        disposition RowInForce => local seam SurfaceResultAlignment,
        disposition RowPending => local seam SurfaceResultAlignment,
        disposition RowNotInForce => local seam SurfaceResultAlignment,
        disposition UseAdmitted => local seam SurfaceResultAlignment,
        disposition UseUndecided => local seam SurfaceResultAlignment,
        disposition UseNotAdmitted => local seam SurfaceResultAlignment,
        disposition OfferAppliedInThisLoad => local seam SurfaceResultAlignment,
        disposition OfferNotDeclared => local seam SurfaceResultAlignment,
        disposition OfferNotApplied => local seam SurfaceResultAlignment,
        disposition OfferNotKnown => local seam SurfaceResultAlignment,
        disposition SeverMayBeAsked => local seam SurfaceResultAlignment,
        disposition SeverMustNotBeAsked => local seam SurfaceResultAlignment,
        disposition ChangeMayBegin => local seam SurfaceResultAlignment,
        disposition TableDeclared => local seam SurfaceResultAlignment,
        disposition TableNotDeclared => local seam SurfaceResultAlignment,
        disposition LaunchDeclarationStands => local seam SurfaceResultAlignment,
        disposition LaunchDeclarationDoesNotStand => local seam SurfaceResultAlignment,
        disposition InputRefused => local seam SurfaceResultAlignment,
        disposition InputInvalid => local seam SurfaceResultAlignment,

        // ------------------------------------------------------------------
        // Open
        // ------------------------------------------------------------------

        transition OpenSpeaking {
            on input Open { speaks, keeps_document, withdrawn_limit }
            guard "closed" { self.lifecycle_phase == Phase::Closed }
            guard "speaks_for_its_composition" { speaks }
            update {
                self.speaks = true;
                self.keeps_document = keeps_document;
                self.withdrawn_limit = withdrawn_limit;
            }
            to Idle
        }

        transition OpenCandidate {
            on input Open { speaks, keeps_document, withdrawn_limit }
            guard "closed" { self.lifecycle_phase == Phase::Closed }
            guard "speaks_for_no_composition" { speaks == false }
            update {
                self.keeps_document = keeps_document;
                self.withdrawn_limit = withdrawn_limit;
            }
            to Candidate
        }

        transition OpenAgain {
            per_phase [Candidate, Refused, Idle, Reading, Declaring, Marked, Unresolved, Settling]
            on input Open { speaks, keeps_document, withdrawn_limit }
            update {}
            to Idle
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::AlreadyOpened }
        }

        // ------------------------------------------------------------------
        // The read of the record
        // Every read exchanges the whole table for the record: the table
        // and the settled rows are emptied at the begin and handed in row
        // by row, and what an apply marked is cleared. A candidate reads
        // once, at its open.
        // ------------------------------------------------------------------

        transition BeginRecordReadIdle {
            on input BeginRecordRead
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            update {
                self.record = WorkExchangeRecordReading::NotRead;
                self.read_malformed = false;
                self.revision = 0;
                self.row_pair = EmptyMap;
                self.row_generation = EmptyMap;
                self.row_offering_mob = EmptyMap;
                self.row_accepting_mob = EmptyMap;
                self.row_offerers = EmptyMap;
                self.row_offerer_members = EmptyMap;
                self.row_acceptor = EmptyMap;
                self.row_route = EmptyMap;
                self.row_route_name = EmptyMap;
                self.row_withdrawn_at = EmptyMap;
                self.in_force_set = EmptySet;
                self.withdrawn_set = EmptySet;
                self.staged_set = EmptySet;
                self.in_force_row = EmptyMap;
                self.settled_generation = EmptyMap;
            }
            to Reading
        }

        transition BeginRecordReadUnresolved {
            on input BeginRecordRead
            guard "unresolved" { self.lifecycle_phase == Phase::Unresolved }
            update {
                self.record = WorkExchangeRecordReading::NotRead;
                self.read_malformed = false;
                self.revision = 0;
                self.row_pair = EmptyMap;
                self.row_generation = EmptyMap;
                self.row_offering_mob = EmptyMap;
                self.row_accepting_mob = EmptyMap;
                self.row_offerers = EmptyMap;
                self.row_offerer_members = EmptyMap;
                self.row_acceptor = EmptyMap;
                self.row_route = EmptyMap;
                self.row_route_name = EmptyMap;
                self.row_withdrawn_at = EmptyMap;
                self.in_force_set = EmptySet;
                self.withdrawn_set = EmptySet;
                self.staged_set = EmptySet;
                self.in_force_row = EmptyMap;
                self.settled_generation = EmptyMap;
                self.staged_revision = 0;
                self.for_launch = false;
                self.declared_pairs = EmptySet;
                self.declaration_differs = false;
                self.to_withdraw = EmptySet;
                self.content_changed = EmptySet;
                self.staged_naming = EmptySet;
                self.staged_naming_mobs = EmptySet;
                self.staged_naming_mob = EmptyMap;
                self.staged_naming_name = EmptyMap;
                self.marked_rows = EmptySet;
                self.naming = EmptySet;
                self.naming_mob = EmptyMap;
                self.naming_name = EmptyMap;
                self.naming_mobs = EmptySet;
            }
            to Reading
        }

        transition BeginRecordReadCandidate {
            on input BeginRecordRead
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            guard "not_read_yet" { self.record == WorkExchangeRecordReading::NotRead }
            update {
                self.read_malformed = false;
            }
            to Reading
        }

        transition BeginRecordReadCandidateAgain {
            on input BeginRecordRead
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            guard "read_already" { self.record != WorkExchangeRecordReading::NotRead }
            update {}
            to Candidate
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::CandidateLaunch }
        }

        transition BeginRecordReadOutOfOrder {
            per_phase [Closed, Refused, Reading, Declaring, Marked, Settling]
            on input BeginRecordRead
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition AdoptRowInForce {
            on input AdoptRow { row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "in_force" { standing == WorkExchangeRowStanding::InForce }
            guard "a_new_row" { row_is_new(self.row_pair, self.row_generation, self.settled_generation, row, pair, generation) }
            guard "the_pair_has_no_row_in_force" { !self.in_force_row.contains_key(pair) }
            update {
                self.row_pair.insert(row, pair);
                self.row_generation.insert(row, generation);
                self.row_offering_mob.insert(row, offering_mob);
                self.row_accepting_mob.insert(row, accepting_mob);
                self.row_offerers.insert(row, offerers);
                self.row_offerer_members.insert(row, offerer_members);
                self.row_acceptor.insert(row, acceptor);
                self.row_route.insert(row, route);
                if route != WorkExchangeRoute::SameHost {
                    self.row_route_name.insert(row, route_name);
                }
                self.in_force_set.insert(row);
                self.in_force_row.insert(pair, row);
            }
            to Reading
        }

        transition AdoptRowWithdrawn {
            on input AdoptRow { row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "withdrawn" { standing == WorkExchangeRowStanding::Withdrawn }
            guard "a_new_row" { row_is_new(self.row_pair, self.row_generation, self.settled_generation, row, pair, generation) }
            guard "withdrawn_after_its_generation" { withdrawn_at > generation }
            update {
                self.row_pair.insert(row, pair);
                self.row_generation.insert(row, generation);
                self.row_offering_mob.insert(row, offering_mob);
                self.row_accepting_mob.insert(row, accepting_mob);
                self.row_offerers.insert(row, offerers);
                self.row_offerer_members.insert(row, offerer_members);
                self.row_acceptor.insert(row, acceptor);
                self.row_route.insert(row, route);
                if route != WorkExchangeRoute::SameHost {
                    self.row_route_name.insert(row, route_name);
                }
                self.withdrawn_set.insert(row);
                self.row_withdrawn_at.insert(row, withdrawn_at);
            }
            to Reading
        }

        // A row that is no row of a table: the read ends as unreadable.
        transition AdoptRowInForceMalformed {
            on input AdoptRow { row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "in_force" { standing == WorkExchangeRowStanding::InForce }
            guard "no_row_of_a_table" {
                !row_is_new(self.row_pair, self.row_generation, self.settled_generation, row, pair, generation)
                || self.in_force_row.contains_key(pair)
            }
            update {
                self.read_malformed = true;
            }
            to Reading
        }

        transition AdoptRowWithdrawnMalformed {
            on input AdoptRow { row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "withdrawn" { standing == WorkExchangeRowStanding::Withdrawn }
            guard "no_row_of_a_table" {
                !row_is_new(self.row_pair, self.row_generation, self.settled_generation, row, pair, generation)
                || withdrawn_at <= generation
            }
            update {
                self.read_malformed = true;
            }
            to Reading
        }

        transition AdoptRowOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Declaring, Marked, Unresolved, Settling]
            on input AdoptRow { row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition AdoptSettled {
            on input AdoptSettled { row, pair, generation }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "a_new_entry" {
                entry_is_new(
                    self.row_pair,
                    self.row_generation,
                    self.settled_generation,
                    row,
                    pair,
                    generation)
            }
            update {
                self.settled_generation.insert(pair, generation);
            }
            to Reading
        }

        transition AdoptSettledMalformed {
            on input AdoptSettled { row, pair, generation }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "no_entry_of_a_table" {
                !entry_is_new(
                    self.row_pair,
                    self.row_generation,
                    self.settled_generation,
                    row,
                    pair,
                    generation)
            }
            update {
                self.read_malformed = true;
            }
            to Reading
        }

        transition AdoptSettledOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Declaring, Marked, Unresolved, Settling]
            on input AdoptSettled { row, pair, generation }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // The record is the table. A mark is kept only for a member the
        // table still names.
        transition EndRecordRead {
            on input EndRecordRead { revision, readable }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "speaks" { self.speaks }
            guard "a_table" {
                readable
                && self.read_malformed == false
                && table_within(self.row_generation, self.row_withdrawn_at, self.settled_generation, revision)
            }
            update {
                self.record = WorkExchangeRecordReading::Read;
                self.revision = revision;
                for member in self.accepting_seat.keys() {
                    if !names_acceptor(
                        self.row_accepting_mob,
                        self.row_acceptor,
                        self.row_route,
                        self.staged_set,
                        self.accepting_mob.get_cloned(member).get("value"),
                        self.accepting_name.get_cloned(member).get("value"))
                    {
                        self.accepting_seat.remove(member);
                        self.accepting_mob.remove(member);
                        self.accepting_name.remove(member);
                    }
                }
                for member in self.offering_seat.keys() {
                    if !lets_offer(
                        self.row_offering_mob,
                        self.row_offerers,
                        self.row_offerer_members,
                        self.row_route,
                        self.staged_set,
                        self.offering_mob.get_cloned(member).get("value"),
                        self.offering_name.get_cloned(member).get("value"))
                    {
                        self.offering_seat.remove(member);
                        self.offering_mob.remove(member);
                        self.offering_name.remove(member);
                    }
                }
            }
            to Idle
            emit RecordAdopted { revision: self.revision }
        }

        transition EndRecordReadCandidate {
            on input EndRecordRead { revision, readable }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "speaks_for_no_composition" { self.speaks == false }
            guard "a_table" {
                readable
                && self.read_malformed == false
                && table_within(self.row_generation, self.row_withdrawn_at, self.settled_generation, revision)
            }
            update {
                self.record = WorkExchangeRecordReading::Read;
                self.revision = revision;
            }
            to Candidate
            emit RecordAdopted { revision: self.revision }
        }

        // The record is no table this release makes: no row is in force,
        // nothing is known of a settled row, and no mark stands.
        transition EndRecordReadUnreadable {
            on input EndRecordRead { revision, readable }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "speaks" { self.speaks }
            guard "no_table" {
                readable == false
                || self.read_malformed
                || !table_within(self.row_generation, self.row_withdrawn_at, self.settled_generation, revision)
            }
            update {
                self.record = WorkExchangeRecordReading::Unreadable;
                self.revision = 0;
                self.row_pair = EmptyMap;
                self.row_generation = EmptyMap;
                self.row_offering_mob = EmptyMap;
                self.row_accepting_mob = EmptyMap;
                self.row_offerers = EmptyMap;
                self.row_offerer_members = EmptyMap;
                self.row_acceptor = EmptyMap;
                self.row_route = EmptyMap;
                self.row_route_name = EmptyMap;
                self.row_withdrawn_at = EmptyMap;
                self.in_force_set = EmptySet;
                self.withdrawn_set = EmptySet;
                self.in_force_row = EmptyMap;
                self.settled_generation = EmptyMap;
                self.accepting_seat = EmptyMap;
                self.accepting_mob = EmptyMap;
                self.accepting_name = EmptyMap;
                self.offering_seat = EmptyMap;
                self.offering_mob = EmptyMap;
                self.offering_name = EmptyMap;
            }
            to Idle
            emit RecordHeldUnreadable
        }

        transition EndRecordReadUnreadableCandidate {
            on input EndRecordRead { revision, readable }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "speaks_for_no_composition" { self.speaks == false }
            guard "no_table" {
                readable == false
                || self.read_malformed
                || !table_within(self.row_generation, self.row_withdrawn_at, self.settled_generation, revision)
            }
            update {
                self.record = WorkExchangeRecordReading::Unreadable;
                self.revision = 0;
                self.row_pair = EmptyMap;
                self.row_generation = EmptyMap;
                self.row_offering_mob = EmptyMap;
                self.row_accepting_mob = EmptyMap;
                self.row_offerers = EmptyMap;
                self.row_offerer_members = EmptyMap;
                self.row_acceptor = EmptyMap;
                self.row_route = EmptyMap;
                self.row_route_name = EmptyMap;
                self.row_withdrawn_at = EmptyMap;
                self.in_force_set = EmptySet;
                self.withdrawn_set = EmptySet;
                self.in_force_row = EmptyMap;
                self.settled_generation = EmptyMap;
            }
            to Candidate
            emit RecordHeldUnreadable
        }

        transition EndRecordReadOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Declaring, Marked, Unresolved, Settling]
            on input EndRecordRead { revision, readable }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // BeginDeclaration: an apply at run time
        // A declaration that holds a row of another gateway is refused
        // first. Then the launch must speak and the records must keep the
        // change; then the record must be a table; then the revision is
        // compared.
        // ------------------------------------------------------------------

        transition ApplyRouteNotServed {
            per_phase [Candidate, Idle]
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "an_apply" { for_launch == false }
            guard "a_row_of_another_gateway" { another_gateways_row }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::RouteNotServed }
        }

        transition ApplyByACandidate {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            guard "an_apply" { for_launch == false }
            guard "rows_of_this_host" { another_gateways_row == false }
            update {}
            to Candidate
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::CandidateLaunch }
        }

        transition ApplyRecordsKeepNothing {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "an_apply" { for_launch == false }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "records_keep_nothing" { self.keeps_document == false }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::RecordsKeepNothing }
        }

        transition ApplyOverUnreadable {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "an_apply" { for_launch == false }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "records_keep_the_change" { self.keeps_document }
            guard "unreadable" { self.record == WorkExchangeRecordReading::Unreadable }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::Unreadable }
        }

        transition ApplyBeforeARead {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "an_apply" { for_launch == false }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "records_keep_the_change" { self.keeps_document }
            guard "not_read" { self.record == WorkExchangeRecordReading::NotRead }
            update {}
            to Idle
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::RecordNotRead }
        }

        transition ApplyWithoutRevision {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "an_apply" { for_launch == false }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "records_keep_the_change" { self.keeps_document }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "no_revision" { revision == 0 }
            update {}
            to Idle
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::NoRevision }
        }

        transition ApplyRollback {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "an_apply" { for_launch == false }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "records_keep_the_change" { self.keeps_document }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "a_revision" { revision >= 1 }
            guard "older_than_applied" { revision < self.revision }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::Rollback }
        }

        transition BeginApply {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "an_apply" { for_launch == false }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "records_keep_the_change" { self.keeps_document }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "a_revision" { revision >= 1 }
            guard "not_older_than_applied" { revision >= self.revision }
            update {
                self.staged_revision = revision;
                self.for_launch = false;
                self.to_withdraw = self.in_force_set;
            }
            to Declaring
        }

        // ------------------------------------------------------------------
        // BeginDeclaration: the launch's declaration
        // Taken once. A row of another gateway refuses the launch whole.
        // An unreadable record applies nothing; then a candidate applies
        // nothing; then the revision is compared.
        // ------------------------------------------------------------------

        transition LaunchTakenTwice {
            per_phase [Candidate, Idle]
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "the_launchs" { for_launch }
            guard "taken_already" { self.launch_revision != None }
            update {}
            to Idle
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::LaunchAlreadyTaken }
        }

        transition LaunchRouteNotServedCandidate {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            guard "the_launchs" { for_launch }
            guard "not_taken" { self.launch_revision == None }
            guard "a_row_of_another_gateway" { another_gateways_row }
            update {}
            to Refused
            emit LaunchRefused { reason: WorkExchangeLaunchRefusal::RouteNotServed }
        }

        transition LaunchRouteNotServed {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "the_launchs" { for_launch }
            guard "not_taken" { self.launch_revision == None }
            guard "a_row_of_another_gateway" { another_gateways_row }
            update {}
            to Refused
            emit LaunchRefused { reason: WorkExchangeLaunchRefusal::RouteNotServed }
        }

        transition LaunchBeforeARead {
            per_phase [Candidate, Idle]
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "the_launchs" { for_launch }
            guard "not_taken" { self.launch_revision == None }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "not_read" { self.record == WorkExchangeRecordReading::NotRead }
            update {}
            to Idle
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::RecordNotRead }
        }

        transition LaunchOverUnreadable {
            per_phase [Candidate, Idle]
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "the_launchs" { for_launch }
            guard "not_taken" { self.launch_revision == None }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "unreadable" { self.record == WorkExchangeRecordReading::Unreadable }
            update {
                self.launch = WorkExchangeLaunchStanding::NotApplied;
                self.launch_revision = Some(revision);
            }
            to Idle
            emit LaunchStandingSet { standing: self.launch }
        }

        transition LaunchByACandidate {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            guard "the_launchs" { for_launch }
            guard "not_taken" { self.launch_revision == None }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            update {
                self.launch = WorkExchangeLaunchStanding::NotAppliedByACandidate;
                self.launch_revision = Some(revision);
            }
            to Candidate
            emit LaunchStandingSet { standing: self.launch }
        }

        transition LaunchWithoutRevision {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "the_launchs" { for_launch }
            guard "not_taken" { self.launch_revision == None }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "no_revision" { revision == 0 }
            update {}
            to Idle
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::NoRevision }
        }

        transition LaunchOlderThanApplied {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "the_launchs" { for_launch }
            guard "not_taken" { self.launch_revision == None }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "a_revision" { revision >= 1 }
            guard "older_than_applied" { revision < self.revision }
            update {
                self.launch = WorkExchangeLaunchStanding::OlderThanApplied;
                self.launch_revision = Some(revision);
            }
            to Idle
            emit LaunchStandingSet { standing: self.launch }
        }

        transition BeginLaunch {
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "the_launchs" { for_launch }
            guard "not_taken" { self.launch_revision == None }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "a_revision" { revision >= 1 }
            guard "not_older_than_applied" { revision >= self.revision }
            update {
                self.launch_revision = Some(revision);
                self.staged_revision = revision;
                self.for_launch = true;
                self.to_withdraw = self.in_force_set;
            }
            to Declaring
        }

        transition BeginDeclarationOutOfOrder {
            per_phase [Closed, Refused, Reading, Declaring, Marked, Unresolved, Settling]
            on input BeginDeclaration { revision, for_launch, another_gateways_row }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // DeclareRow
        // The step is decided on the row's authority. A declared row whose
        // authority the table holds in force keeps its row; every other
        // declared row is staged at the declaration's revision (a higher
        // one) or makes the declaration differ (the applied one).
        // ------------------------------------------------------------------

        transition DeclareRowTwice {
            on input DeclareRow { pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "declared_already" { self.declared_pairs.contains(pair) }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::PairDeclaredTwice }
        }

        transition DeclareRowAgainstAnotherRow {
            on input DeclareRow { pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "not_declared_yet" { !self.declared_pairs.contains(pair) }
            guard "another_row_is_in_force" {
                self.in_force_row.contains_key(pair)
                && self.in_force_row.get_cloned(pair) != Some(row)
            }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::RowReference }
        }

        transition DeclareRowKept {
            on input DeclareRow { pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "not_declared_yet" { !self.declared_pairs.contains(pair) }
            guard "in_force_under_the_row" { self.in_force_row.get_cloned(pair) == Some(row) }
            guard "the_same_authority" {
                same_authority(
                    self.row_offering_mob,
                    self.row_accepting_mob,
                    self.row_offerers,
                    self.row_offerer_members,
                    self.row_acceptor,
                    self.row_route,
                    row,
                    offering_mob,
                    accepting_mob,
                    offerers,
                    offerer_members,
                    acceptor)
            }
            update {
                self.declared_pairs.insert(pair);
                self.to_withdraw.remove(row);
                if same_content == false {
                    self.content_changed.insert(row);
                }
            }
            to Declaring
        }

        transition DeclareRowStaged {
            on input DeclareRow { pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "not_declared_yet" { !self.declared_pairs.contains(pair) }
            guard "a_higher_revision" { self.staged_revision > self.revision }
            guard "not_held_in_force_with_this_authority" {
                !self.in_force_row.contains_key(pair)
                || (
                    self.in_force_row.get_cloned(pair) == Some(row)
                    && !same_authority(
                        self.row_offering_mob,
                        self.row_accepting_mob,
                        self.row_offerers,
                        self.row_offerer_members,
                        self.row_acceptor,
                        self.row_route,
                        row,
                        offering_mob,
                        accepting_mob,
                        offerers,
                        offerer_members,
                        acceptor)
                )
            }
            guard "a_new_row" {
                row_is_new(self.row_pair, self.row_generation, self.settled_generation, new_row, pair, self.staged_revision)
            }
            update {
                // Newly named: no row in force names the acceptor. A
                // withdrawn row names nobody for a new offer.
                if !in_force_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.in_force_set,
                    accepting_mob,
                    acceptor)
                {
                    self.staged_naming.insert(acceptor_member);
                    self.staged_naming_mobs.insert(accepting_mob);
                    self.staged_naming_mob.insert(acceptor_member, accepting_mob);
                    self.staged_naming_name.insert(acceptor_member, acceptor);
                }
                self.declared_pairs.insert(pair);
                self.row_pair.insert(new_row, pair);
                self.row_generation.insert(new_row, self.staged_revision);
                self.row_offering_mob.insert(new_row, offering_mob);
                self.row_accepting_mob.insert(new_row, accepting_mob);
                self.row_offerers.insert(new_row, offerers);
                self.row_offerer_members.insert(new_row, offerer_members);
                self.row_acceptor.insert(new_row, acceptor);
                self.row_route.insert(new_row, WorkExchangeRoute::SameHost);
                self.staged_set.insert(new_row);
            }
            to Declaring
        }

        transition DeclareRowStaleReference {
            on input DeclareRow { pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "not_declared_yet" { !self.declared_pairs.contains(pair) }
            guard "a_higher_revision" { self.staged_revision > self.revision }
            guard "not_held_in_force_with_this_authority" {
                !self.in_force_row.contains_key(pair)
                || (
                    self.in_force_row.get_cloned(pair) == Some(row)
                    && !same_authority(
                        self.row_offering_mob,
                        self.row_accepting_mob,
                        self.row_offerers,
                        self.row_offerer_members,
                        self.row_acceptor,
                        self.row_route,
                        row,
                        offering_mob,
                        accepting_mob,
                        offerers,
                        offerer_members,
                        acceptor)
                )
            }
            guard "a_known_row" {
                !row_is_new(self.row_pair, self.row_generation, self.settled_generation, new_row, pair, self.staged_revision)
            }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::RowReference }
        }

        // At the applied revision nothing is staged: a row the table does
        // not hold in force with this authority makes the declaration
        // another one.
        transition DeclareRowDiffers {
            on input DeclareRow { pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "not_declared_yet" { !self.declared_pairs.contains(pair) }
            guard "the_applied_revision" { self.staged_revision == self.revision }
            guard "not_held_in_force_with_this_authority" {
                !self.in_force_row.contains_key(pair)
                || (
                    self.in_force_row.get_cloned(pair) == Some(row)
                    && !same_authority(
                        self.row_offering_mob,
                        self.row_accepting_mob,
                        self.row_offerers,
                        self.row_offerer_members,
                        self.row_acceptor,
                        self.row_route,
                        row,
                        offering_mob,
                        accepting_mob,
                        offerers,
                        offerer_members,
                        acceptor)
                )
            }
            update {
                self.declared_pairs.insert(pair);
                self.declaration_differs = true;
            }
            to Declaring
        }

        transition DeclareRowOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Marked, Unresolved, Settling]
            on input DeclareRow { pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // JudgeDeclaration
        // At the applied revision: the same declaration, or a conflict. At
        // a higher one: a step, unless it puts a row in force over more
        // withdrawn rows than may stand. Changes nothing.
        // ------------------------------------------------------------------

        transition JudgeUnchanged {
            on input JudgeDeclaration
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_applied_revision" { self.staged_revision == self.revision }
            guard "the_rows_in_force" {
                self.declaration_differs == false
                && self.to_withdraw.len() == 0
                && self.content_changed.len() == 0
            }
            update {}
            to Declaring
            emit DeclarationJudged { verdict: WorkExchangeDeclarationVerdict::Unchanged }
        }

        transition JudgeConflict {
            on input JudgeDeclaration
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_applied_revision" { self.staged_revision == self.revision }
            guard "other_rows_or_content" {
                self.declaration_differs
                || self.to_withdraw.len() > 0
                || self.content_changed.len() > 0
            }
            update {}
            to Declaring
            emit DeclarationJudged { verdict: WorkExchangeDeclarationVerdict::Conflict }
        }

        transition JudgeTooManyWithdrawn {
            on input JudgeDeclaration
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "a_higher_revision" { self.staged_revision > self.revision }
            guard "puts_a_row_in_force" { self.staged_set.len() > 0 }
            guard "over_the_limit" {
                self.withdrawn_limit < self.withdrawn_set.len() + self.to_withdraw.len()
            }
            update {}
            to Declaring
            emit DeclarationJudged { verdict: WorkExchangeDeclarationVerdict::TooManyWithdrawn }
        }

        transition JudgeStep {
            on input JudgeDeclaration
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "a_higher_revision" { self.staged_revision > self.revision }
            guard "within_the_limit" {
                self.staged_set.len() == 0
                || self.withdrawn_limit >= self.withdrawn_set.len() + self.to_withdraw.len()
            }
            update {}
            to Declaring
            emit DeclarationJudged { verdict: WorkExchangeDeclarationVerdict::Step }
        }

        transition JudgeDeclarationOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Marked, Unresolved, Settling]
            on input JudgeDeclaration
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // AbandonDeclaration
        // An apply gives up before its mark: nothing was marked, written or
        // pinned, and the staged rows are dropped.
        // ------------------------------------------------------------------

        transition AbandonDeclaration {
            on input AbandonDeclaration
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "an_apply" { self.for_launch == false }
            update {
                for staged in self.staged_set {
                    self.row_pair.remove(staged);
                    self.row_generation.remove(staged);
                    self.row_offering_mob.remove(staged);
                    self.row_accepting_mob.remove(staged);
                    self.row_offerers.remove(staged);
                    self.row_offerer_members.remove(staged);
                    self.row_acceptor.remove(staged);
                    self.row_route.remove(staged);
                }
                self.staged_set = EmptySet;
                self.staged_revision = 0;
                self.declared_pairs = EmptySet;
                self.declaration_differs = false;
                self.to_withdraw = EmptySet;
                self.content_changed = EmptySet;
                self.staged_naming = EmptySet;
                self.staged_naming_mobs = EmptySet;
                self.staged_naming_mob = EmptyMap;
                self.staged_naming_name = EmptyMap;
            }
            to Idle
        }

        transition AbandonLaunchDeclaration {
            on input AbandonDeclaration
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_launchs" { self.for_launch }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition AbandonDeclarationOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Marked, Unresolved, Settling]
            on input AbandonDeclaration
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // MarkApply
        // The rows the apply changes or removes are marked, and the members
        // it newly names, before its record is written.
        // ------------------------------------------------------------------

        transition MarkApply {
            on input MarkApply
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "an_apply" { self.for_launch == false }
            guard "a_higher_revision" { self.staged_revision > self.revision }
            guard "within_the_limit" {
                self.staged_set.len() == 0
                || self.withdrawn_limit >= self.withdrawn_set.len() + self.to_withdraw.len()
            }
            update {
                for unkept in self.to_withdraw {
                    self.marked_rows.insert(unkept);
                }
                for changed in self.content_changed {
                    self.marked_rows.insert(changed);
                }
                self.naming = self.staged_naming;
                self.naming_mobs = self.staged_naming_mobs;
                self.naming_mob = self.staged_naming_mob;
                self.naming_name = self.staged_naming_name;
            }
            to Marked
            emit RecordWriteRequested { revision: self.staged_revision }
        }

        transition MarkApplyAtTheAppliedRevision {
            on input MarkApply
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "an_apply" { self.for_launch == false }
            guard "the_applied_revision" { self.staged_revision == self.revision }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::NotAStep }
        }

        transition MarkApplyOverTheLimit {
            on input MarkApply
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "an_apply" { self.for_launch == false }
            guard "a_higher_revision" { self.staged_revision > self.revision }
            guard "puts_a_row_in_force" { self.staged_set.len() > 0 }
            guard "over_the_limit" {
                self.withdrawn_limit < self.withdrawn_set.len() + self.to_withdraw.len()
            }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::NotAStep }
        }

        transition MarkApplyForTheLaunch {
            on input MarkApply
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_launchs" { self.for_launch }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition MarkApplyOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Marked, Unresolved, Settling]
            on input MarkApply
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // PinUnchanged
        // The declaration already is the applied one: nothing is written,
        // every mark is replaced by the seats this apply read, and the run
        // was given the table. A seat is kept only where its mob was not
        // loaded again between the read and the pin and a row names its
        // member.
        // ------------------------------------------------------------------

        transition PinUnchanged {
            on input PinUnchanged { accepting, offering, member_mob, member_name, read_at, now }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "an_apply" { self.for_launch == false }
            guard "the_applied_revision" { self.staged_revision == self.revision }
            guard "the_rows_in_force" {
                self.declaration_differs == false
                && self.to_withdraw.len() == 0
                && self.content_changed.len() == 0
            }
            update {
                self.accepting_seat = EmptyMap;
                self.accepting_mob = EmptyMap;
                self.accepting_name = EmptyMap;
                for member in accepting.keys() {
                    if member_mob.contains_key(member)
                        && member_name.contains_key(member)
                        && now.contains_key(member_mob.get_cloned(member).get("value"))
                        && now.get_copied(member_mob.get_cloned(member).get("value"))
                            == read_at.get_copied(member_mob.get_cloned(member).get("value"))
                        && names_acceptor(
                            self.row_accepting_mob,
                            self.row_acceptor,
                            self.row_route,
                            self.settling,
                            member_mob.get_cloned(member).get("value"),
                            member_name.get_cloned(member).get("value"))
                    {
                        self.accepting_seat.insert(member, accepting.get_cloned(member).get("value"));
                        self.accepting_mob.insert(member, member_mob.get_cloned(member).get("value"));
                        self.accepting_name.insert(member, member_name.get_cloned(member).get("value"));
                    }
                }
                self.offering_seat = EmptyMap;
                self.offering_mob = EmptyMap;
                self.offering_name = EmptyMap;
                for member in offering.keys() {
                    if member_mob.contains_key(member)
                        && member_name.contains_key(member)
                        && now.contains_key(member_mob.get_cloned(member).get("value"))
                        && now.get_copied(member_mob.get_cloned(member).get("value"))
                            == read_at.get_copied(member_mob.get_cloned(member).get("value"))
                        && lets_offer(
                            self.row_offering_mob,
                            self.row_offerers,
                            self.row_offerer_members,
                            self.row_route,
                            self.settling,
                            member_mob.get_cloned(member).get("value"),
                            member_name.get_cloned(member).get("value"))
                    {
                        self.offering_seat.insert(member, offering.get_cloned(member).get("value"));
                        self.offering_mob.insert(member, member_mob.get_cloned(member).get("value"));
                        self.offering_name.insert(member, member_name.get_cloned(member).get("value"));
                    }
                }
                self.pinned_revision = self.revision;
                self.staged_revision = 0;
                self.declared_pairs = EmptySet;
            }
            to Idle
            emit ApplyAnswered {
                outcome: WorkExchangeApplyOutcome::Unchanged,
                accepting: self.accepting_seat,
                offering: self.offering_seat
            }
        }

        transition PinUnchangedOverAnotherDeclaration {
            on input PinUnchanged { accepting, offering, member_mob, member_name, read_at, now }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "an_apply" { self.for_launch == false }
            guard "not_the_applied_declaration" {
                self.staged_revision > self.revision
                || self.declaration_differs
                || self.to_withdraw.len() > 0
                || self.content_changed.len() > 0
            }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::NotUnchanged }
        }

        transition PinUnchangedForTheLaunch {
            on input PinUnchanged { accepting, offering, member_mob, member_name, read_at, now }
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_launchs" { self.for_launch }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition PinUnchangedOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Marked, Unresolved, Settling]
            on input PinUnchanged { accepting, offering, member_mob, member_name, read_at, now }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // ConcludeLaunch
        // A standing other than "applied" leaves the table as it is. A
        // newer declaration is applied by its record's write, and marks its
        // rows and its newly named members before that write as an apply
        // does.
        // ------------------------------------------------------------------

        transition LaunchSameAsApplied {
            on input ConcludeLaunch
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_launchs" { self.for_launch }
            guard "the_applied_revision" { self.staged_revision == self.revision }
            guard "the_rows_in_force" {
                self.declaration_differs == false
                && self.to_withdraw.len() == 0
                && self.content_changed.len() == 0
            }
            update {
                self.launch = WorkExchangeLaunchStanding::SameAsApplied;
                self.staged_revision = 0;
                self.for_launch = false;
                self.declared_pairs = EmptySet;
            }
            to Idle
            emit LaunchStandingSet { standing: self.launch }
        }

        transition LaunchConflictsWithApplied {
            on input ConcludeLaunch
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_launchs" { self.for_launch }
            guard "the_applied_revision" { self.staged_revision == self.revision }
            guard "other_rows_or_content" {
                self.declaration_differs
                || self.to_withdraw.len() > 0
                || self.content_changed.len() > 0
            }
            update {
                self.launch = WorkExchangeLaunchStanding::ConflictsWithApplied;
                self.staged_revision = 0;
                self.for_launch = false;
                self.declared_pairs = EmptySet;
                self.declaration_differs = false;
                self.to_withdraw = EmptySet;
                self.content_changed = EmptySet;
            }
            to Idle
            emit LaunchStandingSet { standing: self.launch }
        }

        transition LaunchTooManyWithdrawn {
            on input ConcludeLaunch
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_launchs" { self.for_launch }
            guard "a_higher_revision" { self.staged_revision > self.revision }
            guard "puts_a_row_in_force" { self.staged_set.len() > 0 }
            guard "over_the_limit" {
                self.withdrawn_limit < self.withdrawn_set.len() + self.to_withdraw.len()
            }
            update {
                self.launch = WorkExchangeLaunchStanding::TooManyWithdrawn;
                for staged in self.staged_set {
                    self.row_pair.remove(staged);
                    self.row_generation.remove(staged);
                    self.row_offering_mob.remove(staged);
                    self.row_accepting_mob.remove(staged);
                    self.row_offerers.remove(staged);
                    self.row_offerer_members.remove(staged);
                    self.row_acceptor.remove(staged);
                    self.row_route.remove(staged);
                }
                self.staged_set = EmptySet;
                self.staged_revision = 0;
                self.for_launch = false;
                self.declared_pairs = EmptySet;
                self.to_withdraw = EmptySet;
                self.content_changed = EmptySet;
                self.staged_naming = EmptySet;
                self.staged_naming_mobs = EmptySet;
                self.staged_naming_mob = EmptyMap;
                self.staged_naming_name = EmptyMap;
            }
            to Idle
            emit LaunchStandingSet { standing: self.launch }
        }

        transition LaunchMarked {
            on input ConcludeLaunch
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "the_launchs" { self.for_launch }
            guard "a_higher_revision" { self.staged_revision > self.revision }
            guard "within_the_limit" {
                self.staged_set.len() == 0
                || self.withdrawn_limit >= self.withdrawn_set.len() + self.to_withdraw.len()
            }
            update {
                // One rule for both writers: the launch marks the rows it
                // changes or removes and the members it newly names, as an
                // apply does, before its record is written.
                for unkept in self.to_withdraw {
                    self.marked_rows.insert(unkept);
                }
                for changed in self.content_changed {
                    self.marked_rows.insert(changed);
                }
                self.naming = self.staged_naming;
                self.naming_mobs = self.staged_naming_mobs;
                self.naming_mob = self.staged_naming_mob;
                self.naming_name = self.staged_naming_name;
            }
            to Marked
            emit RecordWriteRequested { revision: self.staged_revision }
        }

        transition ConcludeLaunchForAnApply {
            on input ConcludeLaunch
            guard "declaring" { self.lifecycle_phase == Phase::Declaring }
            guard "an_apply" { self.for_launch == false }
            update {}
            to Declaring
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition ConcludeLaunchOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Marked, Unresolved, Settling]
            on input ConcludeLaunch
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // The end of an apply's write
        // Written: the swap and the pin are this one transition's change,
        // and its answer carries the marks it left. It reads nothing that
        // can refuse it.
        // ------------------------------------------------------------------

        transition ApplyWritten {
            on input ApplyWritten { accepting, offering, member_mob, member_name, read_at, now }
            guard "marked" { self.lifecycle_phase == Phase::Marked }
            guard "an_apply" { self.for_launch == false }
            update {
                for unkept in self.to_withdraw {
                    self.in_force_set.remove(unkept);
                    self.withdrawn_set.insert(unkept);
                    self.row_withdrawn_at.insert(unkept, self.staged_revision);
                    self.in_force_row.remove(self.row_pair.get_cloned(unkept).get("value"));
                }
                for staged in self.staged_set {
                    self.in_force_set.insert(staged);
                    self.in_force_row.insert(self.row_pair.get_cloned(staged).get("value"), staged);
                }
                self.revision = self.staged_revision;
                self.accepting_seat = EmptyMap;
                self.accepting_mob = EmptyMap;
                self.accepting_name = EmptyMap;
                for member in accepting.keys() {
                    if member_mob.contains_key(member)
                        && member_name.contains_key(member)
                        && now.contains_key(member_mob.get_cloned(member).get("value"))
                        && now.get_copied(member_mob.get_cloned(member).get("value"))
                            == read_at.get_copied(member_mob.get_cloned(member).get("value"))
                        && names_acceptor(
                            self.row_accepting_mob,
                            self.row_acceptor,
                            self.row_route,
                            self.settling,
                            member_mob.get_cloned(member).get("value"),
                            member_name.get_cloned(member).get("value"))
                    {
                        self.accepting_seat.insert(member, accepting.get_cloned(member).get("value"));
                        self.accepting_mob.insert(member, member_mob.get_cloned(member).get("value"));
                        self.accepting_name.insert(member, member_name.get_cloned(member).get("value"));
                    }
                }
                self.offering_seat = EmptyMap;
                self.offering_mob = EmptyMap;
                self.offering_name = EmptyMap;
                for member in offering.keys() {
                    if member_mob.contains_key(member)
                        && member_name.contains_key(member)
                        && now.contains_key(member_mob.get_cloned(member).get("value"))
                        && now.get_copied(member_mob.get_cloned(member).get("value"))
                            == read_at.get_copied(member_mob.get_cloned(member).get("value"))
                        && lets_offer(
                            self.row_offering_mob,
                            self.row_offerers,
                            self.row_offerer_members,
                            self.row_route,
                            self.settling,
                            member_mob.get_cloned(member).get("value"),
                            member_name.get_cloned(member).get("value"))
                    {
                        self.offering_seat.insert(member, offering.get_cloned(member).get("value"));
                        self.offering_mob.insert(member, member_mob.get_cloned(member).get("value"));
                        self.offering_name.insert(member, member_name.get_cloned(member).get("value"));
                    }
                }
                self.pinned_revision = self.staged_revision;
                self.staged_set = EmptySet;
                self.staged_revision = 0;
                self.declared_pairs = EmptySet;
                self.to_withdraw = EmptySet;
                self.content_changed = EmptySet;
                self.staged_naming = EmptySet;
                self.staged_naming_mobs = EmptySet;
                self.staged_naming_mob = EmptyMap;
                self.staged_naming_name = EmptyMap;
                self.marked_rows = EmptySet;
                self.naming = EmptySet;
                self.naming_mob = EmptyMap;
                self.naming_name = EmptyMap;
                self.naming_mobs = EmptySet;
            }
            to Idle
            emit ApplyAnswered {
                outcome: WorkExchangeApplyOutcome::Applied,
                accepting: self.accepting_seat,
                offering: self.offering_seat
            }
        }

        transition ApplyWrittenForTheLaunch {
            on input ApplyWritten { accepting, offering, member_mob, member_name, read_at, now }
            guard "marked" { self.lifecycle_phase == Phase::Marked }
            guard "the_launchs" { self.for_launch }
            update {}
            to Marked
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition ApplyWrittenOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Declaring, Unresolved, Settling]
            on input ApplyWritten { accepting, offering, member_mob, member_name, read_at, now }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // The launch's declaration is applied: the table is swapped and
        // what the launch marked is cleared. No seat is pinned, and the
        // run was not given the table by an apply.
        transition LaunchWritten {
            on input LaunchWritten
            guard "marked" { self.lifecycle_phase == Phase::Marked }
            guard "the_launchs" { self.for_launch }
            update {
                for unkept in self.to_withdraw {
                    self.in_force_set.remove(unkept);
                    self.withdrawn_set.insert(unkept);
                    self.row_withdrawn_at.insert(unkept, self.staged_revision);
                    self.in_force_row.remove(self.row_pair.get_cloned(unkept).get("value"));
                }
                for staged in self.staged_set {
                    self.in_force_set.insert(staged);
                    self.in_force_row.insert(self.row_pair.get_cloned(staged).get("value"), staged);
                }
                self.revision = self.staged_revision;
                self.launch = WorkExchangeLaunchStanding::Applied;
                self.marked_rows = EmptySet;
                self.naming = EmptySet;
                self.naming_mob = EmptyMap;
                self.naming_name = EmptyMap;
                self.naming_mobs = EmptySet;
                self.staged_set = EmptySet;
                self.staged_revision = 0;
                self.for_launch = false;
                self.declared_pairs = EmptySet;
                self.to_withdraw = EmptySet;
                self.content_changed = EmptySet;
                self.staged_naming = EmptySet;
                self.staged_naming_mobs = EmptySet;
                self.staged_naming_mob = EmptyMap;
                self.staged_naming_name = EmptyMap;
            }
            to Idle
            emit LaunchStandingSet { standing: self.launch }
        }

        transition LaunchWrittenForAnApply {
            on input LaunchWritten
            guard "marked" { self.lifecycle_phase == Phase::Marked }
            guard "an_apply" { self.for_launch == false }
            update {}
            to Marked
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition LaunchWrittenOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Declaring, Unresolved, Settling]
            on input LaunchWritten
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // Known not to have written: the apply's own marks are cleared and
        // nothing changed.
        transition ApplyNotWritten {
            on input ApplyNotWritten
            guard "marked" { self.lifecycle_phase == Phase::Marked }
            guard "an_apply" { self.for_launch == false }
            update {
                for staged in self.staged_set {
                    self.row_pair.remove(staged);
                    self.row_generation.remove(staged);
                    self.row_offering_mob.remove(staged);
                    self.row_accepting_mob.remove(staged);
                    self.row_offerers.remove(staged);
                    self.row_offerer_members.remove(staged);
                    self.row_acceptor.remove(staged);
                    self.row_route.remove(staged);
                }
                self.staged_set = EmptySet;
                self.staged_revision = 0;
                self.declared_pairs = EmptySet;
                self.to_withdraw = EmptySet;
                self.content_changed = EmptySet;
                self.staged_naming = EmptySet;
                self.staged_naming_mobs = EmptySet;
                self.staged_naming_mob = EmptyMap;
                self.staged_naming_name = EmptyMap;
                self.marked_rows = EmptySet;
                self.naming = EmptySet;
                self.naming_mob = EmptyMap;
                self.naming_name = EmptyMap;
                self.naming_mobs = EmptySet;
            }
            to Idle
            emit ApplyEnded { end: WorkExchangeWriteEnd::NotWritten }
        }

        // A launch whose declaration was not recorded must not go on as if
        // it were in force.
        transition LaunchNotWritten {
            on input ApplyNotWritten
            guard "marked" { self.lifecycle_phase == Phase::Marked }
            guard "the_launchs" { self.for_launch }
            update {}
            to Refused
            emit LaunchRefused { reason: WorkExchangeLaunchRefusal::NotRecorded }
        }

        transition ApplyNotWrittenOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Declaring, Unresolved, Settling]
            on input ApplyNotWritten
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // The write's own call did not say whether it committed: the
        // marked rows and the newly named members stand until the record
        // is read again. "Not known" for a whole mob does not outlast the
        // write; for a member the write newly names it stands as long as
        // the outcome is not known.
        transition ApplyOutcomeNotKnown {
            on input ApplyOutcomeNotKnown
            guard "marked" { self.lifecycle_phase == Phase::Marked }
            guard "an_apply" { self.for_launch == false }
            update {
                self.naming_mobs = EmptySet;
            }
            to Unresolved
            emit ApplyEnded { end: WorkExchangeWriteEnd::OutcomeNotKnown }
        }

        transition LaunchOutcomeNotKnown {
            on input ApplyOutcomeNotKnown
            guard "marked" { self.lifecycle_phase == Phase::Marked }
            guard "the_launchs" { self.for_launch }
            update {}
            to Refused
            emit LaunchRefused { reason: WorkExchangeLaunchRefusal::OutcomeNotKnown }
        }

        transition ApplyOutcomeNotKnownOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Declaring, Unresolved, Settling]
            on input ApplyOutcomeNotKnown
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // The settle
        // The launch must speak and the records must keep the change; the
        // record must be a table; the row must be withdrawn in it; and no
        // graph this host can read may hold an open half of it.
        // ------------------------------------------------------------------

        transition SettleByACandidate {
            on input SettleWithdrawn { row, sending_graph, receiving_graph }
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            update {}
            to Candidate
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::CandidateLaunch }
        }

        transition SettleRecordsKeepNothing {
            on input SettleWithdrawn { row, sending_graph, receiving_graph }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "records_keep_nothing" { self.keeps_document == false }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::RecordsKeepNothing }
        }

        transition SettleOverUnreadable {
            on input SettleWithdrawn { row, sending_graph, receiving_graph }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "records_keep_the_change" { self.keeps_document }
            guard "unreadable" { self.record == WorkExchangeRecordReading::Unreadable }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::Unreadable }
        }

        transition SettleBeforeARead {
            on input SettleWithdrawn { row, sending_graph, receiving_graph }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "records_keep_the_change" { self.keeps_document }
            guard "not_read" { self.record == WorkExchangeRecordReading::NotRead }
            update {}
            to Idle
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::RecordNotRead }
        }

        transition SettleNoSuchRow {
            on input SettleWithdrawn { row, sending_graph, receiving_graph }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "records_keep_the_change" { self.keeps_document }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "not_withdrawn" { !self.withdrawn_set.contains(row) }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NoSuchWithdrawnRow }
        }

        transition SettleHoldsOpenHalf {
            on input SettleWithdrawn { row, sending_graph, receiving_graph }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "records_keep_the_change" { self.keeps_document }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "withdrawn" { self.withdrawn_set.contains(row) }
            guard "a_graph_holds_an_open_half" {
                sending_graph == WorkExchangeGraphReading::HoldsOpen
                || receiving_graph == WorkExchangeGraphReading::HoldsOpen
            }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::HoldsOpenHalf }
        }

        transition SettleWithdrawn {
            on input SettleWithdrawn { row, sending_graph, receiving_graph }
            guard "idle" { self.lifecycle_phase == Phase::Idle }
            guard "records_keep_the_change" { self.keeps_document }
            guard "read" { self.record == WorkExchangeRecordReading::Read }
            guard "withdrawn" { self.withdrawn_set.contains(row) }
            guard "no_graph_holds_an_open_half" {
                sending_graph != WorkExchangeGraphReading::HoldsOpen
                && receiving_graph != WorkExchangeGraphReading::HoldsOpen
            }
            update {
                self.settling.insert(row);
            }
            to Settling
            emit SettleWriteRequested { row: row }
        }

        transition SettleWithdrawnOutOfOrder {
            per_phase [Closed, Refused, Reading, Declaring, Marked, Unresolved, Settling]
            on input SettleWithdrawn { row, sending_graph, receiving_graph }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // The row leaves the table and stays as a settled row. A mark is
        // kept only for a member another row still names.
        transition SettleWritten {
            on input SettleWritten
            guard "settling" { self.lifecycle_phase == Phase::Settling }
            update {
                for settled in self.settling {
                    if raises_the_entry(self.settled_generation, self.row_pair, self.row_generation, settled) {
                        self.settled_generation.insert(
                            self.row_pair.get_cloned(settled).get("value"),
                            self.row_generation.get_copied(settled).get("value"));
                    }
                }
                for member in self.accepting_seat.keys() {
                    if !names_acceptor(
                        self.row_accepting_mob,
                        self.row_acceptor,
                        self.row_route,
                        self.settling,
                        self.accepting_mob.get_cloned(member).get("value"),
                        self.accepting_name.get_cloned(member).get("value"))
                    {
                        self.accepting_seat.remove(member);
                        self.accepting_mob.remove(member);
                        self.accepting_name.remove(member);
                    }
                }
                for member in self.offering_seat.keys() {
                    if !lets_offer(
                        self.row_offering_mob,
                        self.row_offerers,
                        self.row_offerer_members,
                        self.row_route,
                        self.settling,
                        self.offering_mob.get_cloned(member).get("value"),
                        self.offering_name.get_cloned(member).get("value"))
                    {
                        self.offering_seat.remove(member);
                        self.offering_mob.remove(member);
                        self.offering_name.remove(member);
                    }
                }
                for settled in self.settling {
                    self.withdrawn_set.remove(settled);
                    self.row_withdrawn_at.remove(settled);
                    self.row_pair.remove(settled);
                    self.row_generation.remove(settled);
                    self.row_offering_mob.remove(settled);
                    self.row_accepting_mob.remove(settled);
                    self.row_offerers.remove(settled);
                    self.row_offerer_members.remove(settled);
                    self.row_acceptor.remove(settled);
                    self.row_route.remove(settled);
                    self.row_route_name.remove(settled);
                }
                self.settling = EmptySet;
            }
            to Idle
            emit RowSettled
        }

        transition SettleWrittenOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Declaring, Marked, Unresolved]
            on input SettleWritten
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // The settle never answers "settled" here. The row is not in force
        // either way, and the next settle of it reads the record.
        transition SettleNotSettled {
            on input SettleNotSettled { end }
            guard "settling" { self.lifecycle_phase == Phase::Settling }
            update {
                self.settling = EmptySet;
            }
            to Idle
            emit SettleEnded { end: end }
        }

        transition SettleNotSettledOutOfOrder {
            per_phase [Closed, Candidate, Refused, Idle, Reading, Declaring, Marked, Unresolved]
            on input SettleNotSettled { end }
            update {}
            to Closed
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // A mob's load
        // Every mark of a member of the mob is forgotten when a load of it
        // begins and again when it is loaded: a load marks nobody.
        // ------------------------------------------------------------------

        transition MobLoadBegan {
            per_phase [Idle, Reading, Declaring, Marked, Unresolved, Settling]
            on input MobLoadBegan { mob }
            update {
                for member in self.accepting_seat.keys() {
                    if self.accepting_mob.get_cloned(member) == Some(mob) {
                        self.accepting_seat.remove(member);
                        self.accepting_mob.remove(member);
                        self.accepting_name.remove(member);
                    }
                }
                for member in self.offering_seat.keys() {
                    if self.offering_mob.get_cloned(member) == Some(mob) {
                        self.offering_seat.remove(member);
                        self.offering_mob.remove(member);
                        self.offering_name.remove(member);
                    }
                }
            }
            to Idle
        }

        transition MobLoadBeganUnderACandidate {
            on input MobLoadBegan { mob }
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            update {}
            to Candidate
        }

        transition MobLoadBeganOutOfOrder {
            per_phase [Closed, Refused]
            on input MobLoadBegan { mob }
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        transition MobLoaded {
            per_phase [Idle, Reading, Declaring, Marked, Unresolved, Settling]
            on input MobLoaded { mob }
            update {
                for member in self.accepting_seat.keys() {
                    if self.accepting_mob.get_cloned(member) == Some(mob) {
                        self.accepting_seat.remove(member);
                        self.accepting_mob.remove(member);
                        self.accepting_name.remove(member);
                    }
                }
                for member in self.offering_seat.keys() {
                    if self.offering_mob.get_cloned(member) == Some(mob) {
                        self.offering_seat.remove(member);
                        self.offering_mob.remove(member);
                        self.offering_name.remove(member);
                    }
                }
            }
            to Idle
        }

        transition MobLoadedUnderACandidate {
            on input MobLoaded { mob }
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            update {}
            to Candidate
        }

        transition MobLoadedOutOfOrder {
            per_phase [Closed, Refused]
            on input MobLoaded { mob }
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        // ------------------------------------------------------------------
        // ClassifyRow
        // A candidate, a record that is no table and a table this run did
        // not declare put no row in force; a row an apply or the launch
        // marked and has
        // not swapped is pending.
        // ------------------------------------------------------------------

        transition ClassifyRowNotOpen {
            per_phase [Closed, Refused]
            on input ClassifyRow { row }
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        // A read is handed in under the shell's own exclusive hold: a
        // question that meets it is a fault of the shell, and is answered
        // as one, never as "nothing in force".
        transition ClassifyRowWhileReading {
            on input ClassifyRow { row }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            update {}
            to Reading
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition ClassifyRowUnderNoTable {
            per_phase [Candidate]
            on input ClassifyRow { row }
            update {}
            to Candidate
            emit RowNotInForce
        }

        transition ClassifyRowNotDeclared {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyRow { row }
            guard "not_declared_in_this_run" {
                !declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            update {}
            to Idle
            emit RowNotInForce
        }

        transition ClassifyRowPending {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyRow { row }
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            guard "marked" { self.marked_rows.contains(row) }
            update {}
            to Idle
            emit RowPending
        }

        transition ClassifyRowInForce {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyRow { row }
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            guard "not_marked" { !self.marked_rows.contains(row) }
            guard "in_force" { self.in_force_set.contains(row) }
            update {}
            to Idle
            emit RowInForce { revision: self.revision }
        }

        transition ClassifyRowNotInForce {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyRow { row }
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            guard "not_marked" { !self.marked_rows.contains(row) }
            guard "not_in_force" { !self.in_force_set.contains(row) }
            update {}
            to Idle
            emit RowNotInForce
        }

        // ------------------------------------------------------------------
        // ClassifyUse
        // The pair's row in force, in a run that declared the table,
        // between two different mobs of this host, for parties the row
        // admits; a member's own offer also needs the mark of an apply at
        // exactly its seat, and a row that stood at that apply's pin (its
        // generation is not above the pin's revision): a row put in force
        // after the pin, by the launch or by a write that was read back,
        // admits no member's offer until an apply pins at its revision. A
        // row an apply or the launch marked is not decided.
        // ------------------------------------------------------------------

        transition ClassifyUseNotOpen {
            per_phase [Closed, Refused]
            on input ClassifyUse { pair, row, generation, mob, usage, member, counterpart, member_ref, seat }
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        transition ClassifyUseWhileReading {
            on input ClassifyUse { pair, row, generation, mob, usage, member, counterpart, member_ref, seat }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            update {}
            to Reading
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition ClassifyUseUnderNoTable {
            per_phase [Candidate]
            on input ClassifyUse { pair, row, generation, mob, usage, member, counterpart, member_ref, seat }
            update {}
            to Candidate
            emit UseNotAdmitted
        }

        transition ClassifyUseNotDeclared {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyUse { pair, row, generation, mob, usage, member, counterpart, member_ref, seat }
            guard "not_declared_in_this_run" {
                !declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            update {}
            to Idle
            emit UseNotAdmitted
        }

        transition ClassifyUseOfNoRowInForce {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyUse { pair, row, generation, mob, usage, member, counterpart, member_ref, seat }
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            guard "not_the_pairs_row_in_force" {
                self.in_force_row.get_cloned(pair) != Some(row)
                || self.row_generation.get_copied(row) != Some(generation)
            }
            update {}
            to Idle
            emit UseNotAdmitted
        }

        transition ClassifyUseNotAdmitted {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyUse { pair, row, generation, mob, usage, member, counterpart, member_ref, seat }
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            guard "the_pairs_row_in_force" {
                self.in_force_row.get_cloned(pair) == Some(row)
                && self.row_generation.get_copied(row) == Some(generation)
            }
            guard "not_admitted" {
                !row_admits(
                    self.row_offering_mob,
                    self.row_accepting_mob,
                    self.row_offerers,
                    self.row_offerer_members,
                    self.row_acceptor,
                    self.row_route,
                    row,
                    mob,
                    usage,
                    member,
                    counterpart)
                || (
                    usage == WorkExchangeUsage::Offers
                    && (
                        self.offering_seat.get_cloned(member_ref) != Some(seat)
                        || self.offering_mob.get_cloned(member_ref) != Some(mob)
                        || self.offering_name.get_cloned(member_ref) != Some(member)
                        || generation > self.pinned_revision
                    )
                )
            }
            update {}
            to Idle
            emit UseNotAdmitted
        }

        transition ClassifyUseUndecided {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyUse { pair, row, generation, mob, usage, member, counterpart, member_ref, seat }
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            guard "the_pairs_row_in_force" {
                self.in_force_row.get_cloned(pair) == Some(row)
                && self.row_generation.get_copied(row) == Some(generation)
            }
            guard "admitted" {
                row_admits(
                    self.row_offering_mob,
                    self.row_accepting_mob,
                    self.row_offerers,
                    self.row_offerer_members,
                    self.row_acceptor,
                    self.row_route,
                    row,
                    mob,
                    usage,
                    member,
                    counterpart)
                && (
                    usage != WorkExchangeUsage::Offers
                    || (
                        self.offering_seat.get_cloned(member_ref) == Some(seat)
                        && self.offering_mob.get_cloned(member_ref) == Some(mob)
                        && self.offering_name.get_cloned(member_ref) == Some(member)
                        && generation <= self.pinned_revision
                    )
                )
            }
            guard "marked" { self.marked_rows.contains(row) }
            update {}
            to Idle
            emit UseUndecided { generation: generation }
        }

        transition ClassifyUseAdmitted {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyUse { pair, row, generation, mob, usage, member, counterpart, member_ref, seat }
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            guard "the_pairs_row_in_force" {
                self.in_force_row.get_cloned(pair) == Some(row)
                && self.row_generation.get_copied(row) == Some(generation)
            }
            guard "admitted" {
                row_admits(
                    self.row_offering_mob,
                    self.row_accepting_mob,
                    self.row_offerers,
                    self.row_offerer_members,
                    self.row_acceptor,
                    self.row_route,
                    row,
                    mob,
                    usage,
                    member,
                    counterpart)
                && (
                    usage != WorkExchangeUsage::Offers
                    || (
                        self.offering_seat.get_cloned(member_ref) == Some(seat)
                        && self.offering_mob.get_cloned(member_ref) == Some(mob)
                        && self.offering_name.get_cloned(member_ref) == Some(member)
                        && generation <= self.pinned_revision
                    )
                )
            }
            guard "not_marked" { !self.marked_rows.contains(row) }
            update {}
            to Idle
            emit UseAdmitted { generation: generation }
        }

        // ------------------------------------------------------------------
        // ClassifyOffer
        // While a write that names a new acceptor in the mob is under way,
        // nothing is decided for any name of that mob. A member a write of
        // no known outcome may have named is not known either, until the
        // record is read again: the owner applies again by itself, so the
        // state passes, and a passing state says to ask again. Then: not
        // declared (no row IN FORCE names the member: a withdrawn row
        // names nobody for a new offer, whatever mark its member keeps),
        // applied at the seat an apply pinned in this load, or not applied.
        // "Applied" needs a row in force that stood at that pin: a mark an
        // earlier row left does not apply a row put in force after it. And
        // "applied" waits for the table: while this run did not declare the
        // table that stands (it was read at another revision and no apply
        // answered at it), a pinned seat is answered not known.
        // A member a row in force names is never answered "not declared".
        // ------------------------------------------------------------------

        transition ClassifyOfferNotOpen {
            per_phase [Closed, Refused]
            on input ClassifyOffer { mob, name, member_ref }
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        transition ClassifyOfferWhileReading {
            on input ClassifyOffer { mob, name, member_ref }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            update {}
            to Reading
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition ClassifyOfferUnderNoTable {
            per_phase [Candidate]
            on input ClassifyOffer { mob, name, member_ref }
            update {}
            to Candidate
            emit OfferNotApplied
        }

        transition ClassifyOfferOverNoTable {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyOffer { mob, name, member_ref }
            guard "no_table" { self.record != WorkExchangeRecordReading::Read }
            update {}
            to Idle
            emit OfferNotApplied
        }

        transition ClassifyOfferNotKnown {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyOffer { mob, name, member_ref }
            guard "a_table" { self.record == WorkExchangeRecordReading::Read }
            guard "a_new_acceptor_in_the_mob_is_being_written" { self.naming_mobs.contains(mob) }
            update {}
            to Idle
            emit OfferNotKnown
        }

        transition ClassifyOfferMayBeNamed {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyOffer { mob, name, member_ref }
            guard "a_table" { self.record == WorkExchangeRecordReading::Read }
            guard "no_write_in_the_mob" { !self.naming_mobs.contains(mob) }
            guard "newly_named" { self.naming.contains(member_ref) }
            update {}
            to Idle
            emit OfferNotKnown
        }

        transition ClassifyOfferNotDeclared {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyOffer { mob, name, member_ref }
            guard "a_table" { self.record == WorkExchangeRecordReading::Read }
            guard "no_write_in_the_mob" { !self.naming_mobs.contains(mob) }
            guard "not_newly_named" { !self.naming.contains(member_ref) }
            guard "no_row_names_it" {
                !in_force_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.in_force_set,
                    mob,
                    name)
            }
            update {}
            to Idle
            emit OfferNotDeclared
        }

        transition ClassifyOfferApplied {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyOffer { mob, name, member_ref }
            guard "a_table" { self.record == WorkExchangeRecordReading::Read }
            guard "no_write_in_the_mob" { !self.naming_mobs.contains(mob) }
            guard "not_newly_named" { !self.naming.contains(member_ref) }
            guard "a_row_names_it" {
                in_force_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.in_force_set,
                    mob,
                    name)
            }
            guard "pinned_in_this_load" {
                self.accepting_seat.contains_key(member_ref)
                && self.accepting_mob.get_cloned(member_ref) == Some(mob)
                && self.accepting_name.get_cloned(member_ref) == Some(name)
                && pinned_row_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.row_generation,
                    self.in_force_set,
                    self.pinned_revision,
                    mob,
                    name)
            }
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            update {}
            to Idle
            emit OfferAppliedInThisLoad { seat: self.accepting_seat.get_cloned(member_ref).get("value") }
        }

        // The seat is pinned and a row that stood at that pin names the
        // member, and this run did not declare the table that stands: it
        // was read at another revision and no apply answered at it, so no
        // row of it admits a use. "Applied" waits for that apply; until
        // then the answer is not known, and the question is asked again.
        transition ClassifyOfferPinnedUnderAnotherTable {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyOffer { mob, name, member_ref }
            guard "a_table" { self.record == WorkExchangeRecordReading::Read }
            guard "no_write_in_the_mob" { !self.naming_mobs.contains(mob) }
            guard "not_newly_named" { !self.naming.contains(member_ref) }
            guard "a_row_names_it" {
                in_force_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.in_force_set,
                    mob,
                    name)
            }
            guard "pinned_in_this_load" {
                self.accepting_seat.contains_key(member_ref)
                && self.accepting_mob.get_cloned(member_ref) == Some(mob)
                && self.accepting_name.get_cloned(member_ref) == Some(name)
                && pinned_row_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.row_generation,
                    self.in_force_set,
                    self.pinned_revision,
                    mob,
                    name)
            }
            guard "not_declared_in_this_run" {
                !declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            update {}
            to Idle
            emit OfferNotKnown
        }

        transition ClassifyOfferNotApplied {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyOffer { mob, name, member_ref }
            guard "a_table" { self.record == WorkExchangeRecordReading::Read }
            guard "no_write_in_the_mob" { !self.naming_mobs.contains(mob) }
            guard "not_newly_named" { !self.naming.contains(member_ref) }
            guard "a_row_names_it" {
                in_force_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.in_force_set,
                    mob,
                    name)
            }
            guard "not_pinned_in_this_load" {
                !self.accepting_seat.contains_key(member_ref)
                || self.accepting_mob.get_cloned(member_ref) != Some(mob)
                || self.accepting_name.get_cloned(member_ref) != Some(name)
                || !pinned_row_names_acceptor(
                    self.row_accepting_mob,
                    self.row_acceptor,
                    self.row_route,
                    self.row_generation,
                    self.in_force_set,
                    self.pinned_revision,
                    mob,
                    name)
            }
            update {}
            to Idle
            emit OfferNotApplied
        }

        // ------------------------------------------------------------------
        // ClassifySever
        // Only for a row the record, as read in this run, holds as
        // withdrawn, or whose generation is at or below the highest settled
        // generation of its pair. Never for a row in force, for a row the
        // record neither holds nor covers, or before the record was read.
        // ------------------------------------------------------------------

        transition ClassifySeverNotOpen {
            per_phase [Closed, Refused]
            on input ClassifySever { row, pair, generation }
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        transition ClassifySeverWhileReading {
            on input ClassifySever { row, pair, generation }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            update {}
            to Reading
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // ClassifyChange
        // May a change at run time begin? Asked before the record is read,
        // so that a change refused here read nothing and cleared nothing: a
        // declaration that holds a row of another gateway first, then a
        // launch that speaks for no composition, then records that keep
        // nothing. A settle asks with no row of another gateway. Changes
        // nothing.
        // ------------------------------------------------------------------

        transition ClassifyChangeNotOpen {
            per_phase [Closed, Refused]
            on input ClassifyChange { another_gateways_row }
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        transition ClassifyChangeOutOfOrder {
            per_phase [Reading, Declaring, Marked, Settling]
            on input ClassifyChange { another_gateways_row }
            update {}
            to Reading
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition ClassifyChangeRouteNotServed {
            per_phase [Candidate, Idle, Unresolved]
            on input ClassifyChange { another_gateways_row }
            guard "a_row_of_another_gateway" { another_gateways_row }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::RouteNotServed }
        }

        transition ClassifyChangeByACandidate {
            on input ClassifyChange { another_gateways_row }
            guard "candidate" { self.lifecycle_phase == Phase::Candidate }
            guard "rows_of_this_host" { another_gateways_row == false }
            update {}
            to Candidate
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::CandidateLaunch }
        }

        transition ClassifyChangeRecordsKeepNothing {
            per_phase [Idle, Unresolved]
            on input ClassifyChange { another_gateways_row }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "records_keep_nothing" { self.keeps_document == false }
            update {}
            to Idle
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::RecordsKeepNothing }
        }

        transition ClassifyChangeMayBegin {
            per_phase [Idle, Unresolved]
            on input ClassifyChange { another_gateways_row }
            guard "rows_of_this_host" { another_gateways_row == false }
            guard "records_keep_the_change" { self.keeps_document }
            update {}
            to Idle
            emit ChangeMayBegin
        }

        transition ClassifySeverUnderNoTable {
            per_phase [Candidate]
            on input ClassifySever { row, pair, generation }
            update {}
            to Candidate
            emit SeverMustNotBeAsked
        }

        transition ClassifySeverMayBeAsked {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifySever { row, pair, generation }
            guard "a_table" { self.record == WorkExchangeRecordReading::Read }
            guard "not_in_force" { !self.in_force_set.contains(row) }
            guard "withdrawn_or_settled" {
                self.withdrawn_set.contains(row)
                || settled_at_or_above(self.settled_generation, pair, generation)
            }
            update {}
            to Idle
            emit SeverMayBeAsked
        }

        transition ClassifySeverMustNotBeAsked {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifySever { row, pair, generation }
            guard "no_table_or_no_such_row" {
                self.record != WorkExchangeRecordReading::Read
                || self.in_force_set.contains(row)
                || (!self.withdrawn_set.contains(row)
                    && !settled_at_or_above(self.settled_generation, pair, generation))
            }
            update {}
            to Idle
            emit SeverMustNotBeAsked
        }

        // ------------------------------------------------------------------
        // ClassifyTable
        // Did this run declare the table? The one fact that tells a row
        // listed in force that admits uses from one that does not. A
        // candidate and a record that is no table declare nothing.
        // ------------------------------------------------------------------

        transition ClassifyTableNotOpen {
            per_phase [Closed, Refused]
            on input ClassifyTable
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        transition ClassifyTableWhileReading {
            on input ClassifyTable
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            update {}
            to Reading
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition ClassifyTableUnderNoTable {
            per_phase [Candidate]
            on input ClassifyTable
            update {}
            to Candidate
            emit TableNotDeclared
        }

        transition ClassifyTableNotDeclared {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyTable
            guard "not_declared_in_this_run" {
                !declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            update {}
            to Idle
            emit TableNotDeclared
        }

        transition ClassifyTableDeclared {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyTable
            guard "declared_in_this_run" {
                declared_in_this_run(self.record, self.pinned_revision, self.launch, self.launch_revision, self.revision)
            }
            update {}
            to Idle
            emit TableDeclared { revision: self.revision }
        }

        // ------------------------------------------------------------------
        // ClassifyLaunch
        // Does the launch's declaration stand as the applied one? It does
        // while the record is read, the launch applied its declaration or
        // carried the applied one, and the table stands at that
        // declaration's revision: an apply at run time that puts another
        // revision in its place ends it. A candidate's declaration never
        // stands.
        // ------------------------------------------------------------------

        transition ClassifyLaunchNotOpen {
            per_phase [Closed, Refused]
            on input ClassifyLaunch
            update {}
            to Closed
            emit InputRefused { reason: WorkExchangeLifecycleRefusal::NotOpen }
        }

        transition ClassifyLaunchWhileReading {
            on input ClassifyLaunch
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            update {}
            to Reading
            emit InputInvalid { reason: WorkExchangeLifecycleInvalid::OutOfOrder }
        }

        transition ClassifyLaunchUnderNoTable {
            per_phase [Candidate]
            on input ClassifyLaunch
            update {}
            to Candidate
            emit LaunchDeclarationDoesNotStand
        }

        transition ClassifyLaunchDoesNotStand {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyLaunch
            guard "does_not_stand" {
                !launch_declaration_stands(self.record, self.launch, self.launch_revision, self.revision)
            }
            update {}
            to Idle
            emit LaunchDeclarationDoesNotStand
        }

        transition ClassifyLaunchStands {
            per_phase [Idle, Declaring, Marked, Unresolved, Settling]
            on input ClassifyLaunch
            guard "stands" {
                launch_declaration_stands(self.record, self.launch, self.launch_revision, self.revision)
            }
            update {}
            to Idle
            emit LaunchDeclarationStands
        }
    }
}
