//! Canonical lifecycle authority for a host's record of declared register
//! rows, for ONE host realm.
//!
//! A host declares which member of a mob may decide about which work (a
//! decision grant) and which member succeeds which party on a responsibility
//! (a succession). Each declaration is a row of the host's own record, kept
//! under no mob's id, and is pinned to the seat its member sat in when the
//! host declared it. This machine owns that record as it is read and
//! written: which rows it holds and at which generation, which succession
//! rows were used by a take-over, the three ends of a write of it, which
//! rows a write of no known outcome left open, which releases of an ended
//! mob's rows are owed, and the image of the record that the loads of the
//! host's mobs answer from.
//!
//! # Scope discipline
//!
//! One machine state per host realm. Its rows, which of them are used and
//! its revision are what the realm's record holds; everything else is state
//! of the run, is never stored and begins empty. Host-free and store-free:
//! every input carries what the shell read as raw facts, and the guards
//! decide. The machine does NOT own:
//!
//! - **Storage.** The read and the write of the record. The shell reads the
//!   record and hands its rows in one by one; it writes the record where an
//!   effect asks for it and reports which of the three ends the write had.
//! - **A row's content.** What a grant is about and what a succession rests
//!   on. The shell keeps the typed row beside its reference and states one
//!   text for what the row gives and to which seat: its authority.
//! - **Seats and mobs.** It reads no mob. A declaration states whether the
//!   mob seats the member now, whether the seat of the row that stands
//!   under the same name has ended, and for a succession that rests on the
//!   earlier seat's end whether that seat has ended; a release states which
//!   incarnation of the mob ended and which stands now.
//! - **Whether the launch speaks.** It keeps no answer of its own. Each
//!   read of the record states whether the launch speaks for its
//!   composition, and that statement stands until the next read begins.
//! - **The observations of a load.** The mob supplies seat, image, clock
//!   and grant observations under its own guards. Read-only helpers of
//!   this machine rank them for every read and hold of the same image.
//!
//! # References
//!
//! A row is one slot at one generation. A slot is what a second declaration
//! would stand in the place of: for a grant its mob and the host's name for
//! it, for a succession its mob, its work, its earlier party and its later
//! member. The machine keys rows and slots by a reference: a text the typed
//! shell makes from the typed value, one text per value. The machine
//! compares references and reads nothing out of them. A row's mob, the mob
//! incarnation of the seat it records and its authority are held beside the
//! reference as state.
//!
//! # What it decides
//!
//! - **The read.** Every read exchanges every row for the record and states
//!   whether the launch speaks: it speaks, it does not, or that reading was
//!   not made. A read is taken in every phase but a read: over a write under
//!   way it is taken as that write's end with no known outcome, so a write
//!   whose end is never reported leaves a way on. A record does not go back
//!   inside one run: the machine holds the highest revision the run read as
//!   a record or wrote (a write counts only where it is known to have
//!   written), keeps it across the begin of a read, and ends a read below
//!   it as a read that failed.
//! - **A change** (a declaration, a withdrawal, a use, a release). Refused
//!   over a record that could not be read; then in a launch that does not
//!   speak and where that reading was not made (nothing is recorded of
//!   either: the next read states it again); then where the host's records
//!   keep nothing.
//! - **A declaration.** Refused where the mob seats no such member now and
//!   where the seat could not be read; and, for a succession that rests on
//!   the earlier seat's end, where that seat is not known to have ended.
//!   Where the slot holds an unused row of the same authority nothing is
//!   written and that row's generation is answered, unless that row's
//!   release is owed: then the declaration is refused, since the row is in
//!   force for nobody. Where it holds an
//!   unused row of another authority the declaration is refused while that
//!   row's seat stands, and replaces the row where that seat has ended. A
//!   row that was used is replaced by any declaration, the same authority
//!   included: it is never answered as unchanged. A declaration into an
//!   empty slot is refused over the limit of rows of its kind. A row a
//!   declaration makes has the next revision as its generation.
//! - **A withdrawal.** Takes the slot's row out of the record; a slot that
//!   holds none is answered as nothing to withdraw.
//! - **A use.** A take-over uses a succession row once. The use is one
//!   write of the record that marks the row as used, and it comes before
//!   the take-over: the take-over is made only where that write is known
//!   to have written. Where it is known not to have written the row is not
//!   used and nothing was taken over; where its outcome is not known the
//!   row stays out of the image until the record is read again, and the
//!   take-over is not made. A row that is used is
//!   refused a second use for good, and a use that names a generation the
//!   slot does not hold is refused, as is a use of a row whose release is
//!   owed. A used row stays in the record until it
//!   is withdrawn, replaced or released, and is in no image.
//! - **A release with a mob.** When a mob ends, the rows of that mob whose
//!   seat is of the ended incarnation leave the record, and where the ended
//!   incarnation is not known every row of that mob does; except a row
//!   whose own incarnation stands now. While it could not be read whether a
//!   mob stands under the id no row leaves the record: the release is owed,
//!   its rows leave the image at once, and they stay out of every image
//!   until a release that could read the standing takes them out or keeps
//!   them, or a withdrawal or a replacement removes them.
//! - **The write.** Every change is one write of the record at the next
//!   revision. From its begin to its end the rows it makes, takes out and
//!   marks as used are open. A write known to have written changes the
//!   record; one known not to have written changes nothing; one whose
//!   outcome is not known leaves its rows open until the record is read
//!   again, and no further change is taken before that read.
//! - **The image.** The rows the loads of the host's mobs answer from: the
//!   record's rows without the rows a write takes out or marks as used,
//!   from the begin of that write, without the used rows and without the
//!   rows of an owed release. A row a write makes enters the image only
//!   when the write is known to have written. An image is stated only while
//!   the record is read and the launch's speaking was read: before the
//!   first read, during a read, after a read that failed and after a read
//!   that did not state whether the launch speaks no image is stated, and
//!   none is empty by rule. A launch that does not speak is stated an image
//!   of no row.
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
//! reference (see the machine's explicit TLC model in the catalog), so it
//! explores one row in one slot. What needs two references is checked by a
//! hand-written audit beside the generated model. Its two files are typed
//! against the generated model once that model exists; no file of it
//! exists yet and nothing of it has been run. This is its content.
//!
//! **Domain.** Two slots, the kind of a row drawn freely for either (the
//! machine takes a row's kind from the input beside its slot and reads
//! nothing of the kind out of the slot), three row
//! references (one for each slot and a third for a replacement), two
//! authorities, one mob with two incarnations (one that ended, one that
//! stands), a limit of one row of a kind, and the record's revisions up to
//! the bound. With the kind free, one record holds a grant in each slot or
//! a succession in each, which the witness of the limit needs (a row of a
//! kind in one slot, a declaration of that kind into the other, empty one);
//! a third slot would reach the same and is the larger sweep, since the
//! kind is two values the generated arms range over already. The audit
//! drives the generated arms with those values and
//! keeps history variables beside the model: what each ended read stated
//! of the launch, which row each use that is known to have written
//! marked, the revision of each read that ended as a record and of each
//! write known to have written, in their order, and which arms fired.
//!
//! **Properties** (invariants over every reachable state):
//!
//! - `AuditSpeakingIsTheLatestReads`: what the machine holds of the launch
//!   is what the latest ended read stated, and nothing from the begin of a
//!   read to its end.
//! - `AuditARowIsUsedOnce`: no row reference is marked by two uses that
//!   are known to have written, and every used row of the record was
//!   adopted as used or marked by exactly one such use.
//! - `AuditNoImageHoldsAnOwedOrUsedRow`: no image an arm states holds a
//!   row whose release is owed, a used row, or a row a write under way
//!   takes out or marks.
//! - `AuditARowStandsInTheSlotItNames`: with two slots, the row the record
//!   holds for a slot is of that slot, and a replacement leaves one row in
//!   the slot.
//! - `AuditTheRecordNeverGoesBack`: of the reads that ended as a record
//!   and the writes known to have written, in their order, none stands at
//!   a revision below an earlier one, whatever each read stated of the
//!   launch; a write that is staged, known not to have written or of no
//!   known outcome counts for nothing.
//!
//! **Witnesses** (each is a scenario the runner requires TLC to reach, as
//! a violation of its negation, so that no property holds vacuously):
//!
//! - `AuditWitnessNameInUse`: `DeclareNameInUse` fired: a declaration of
//!   another authority over an unused row whose seat is not known to have
//!   ended. The CI profile cannot reach this arm.
//! - `AuditWitnessReplaced`: `DeclareReplacing` fired over a row of
//!   another authority whose seat has ended, its write is known to have
//!   written, and the slot holds the new row and no other. The CI profile
//!   cannot reach this arm.
//! - `AuditWitnessUsedRowDeclaredAgain`: a used row was replaced by a
//!   declaration of its own authority, under a new reference and a later
//!   generation.
//! - `AuditWitnessMixedRelease`: one release took a row out and settled as
//!   kept an owed row of the same mob whose own incarnation stands.
//! - `AuditWitnessLimitMet`: a declaration into an empty slot was refused
//!   as over the limit while the record held one row of that kind in the
//!   other slot.
//! - `AuditWitnessAReadBelowIsNoRecord`: after a read that ended as a
//!   record with the speaking not read, a read of a readable, well formed
//!   document of a lower revision ended as not readable; and, apart, after
//!   a write of no known outcome a read at the revision before that write
//!   ended as a record.
//!
//! **Mutants** (with `--mutants` the runner seeds one defect at a time
//! into a copy of the generated model and requires TLC to refuse it with
//! the named property, listed first):
//!
//! - *The open keeps a copy of speaking.* Seeded in `OpenRun`: it writes
//!   that the launch speaks. Refused by the generated invariant
//!   `no_speaking_is_held_over_a_read`, and by
//!   `AuditSpeakingIsTheLatestReads`.
//! - *A second use is admitted.* Seeded in `UseRow`: its guard that the
//!   row is not used is dropped. Refused by the generated invariant
//!   `a_use_is_recorded_once`, and by `AuditARowIsUsedOnce` once the
//!   second write is known to have written.
//! - *An owed row is left in an image.* Seeded in `ReleaseOwed`: the rows
//!   the release names stay in the image. Refused by the generated
//!   invariant `no_image_states_a_row_whose_release_is_owed`, and by
//!   `AuditNoImageHoldsAnOwedOrUsedRow`.
//! - *The mark is not raised where the speaking was not read.* Seeded in
//!   `EndRecordReadSpeakingNotRead`: it leaves the highest revision as it
//!   was. Refused by the generated invariant `a_record_does_not_go_back`,
//!   and by `AuditTheRecordNeverGoesBack` once a later read ends below
//!   that record and is taken as one.
//! - *A replacement leaves the slot's row in.* Seeded in
//!   `DeclareReplacing`: its write does not take the slot's row out.
//!   Refused by `AuditARowStandsInTheSlotItNames` once that write is known
//!   to have written (two rows stand in one slot), and by the generated
//!   invariant `one_row_for_a_slot`; the CI profile's one row reference
//!   never reaches the arm.
//!
//! Every property above has a mutant of its own.
//!
//! The runner derives its configuration from the generated `ci.cfg` and
//! is registered in the canonical TLC lane's audit shards with that lane's
//! lists. It pins the count of the arms the CI run reached (108, as the
//! first generation run measures it) and is red on a lower one: the
//! model's coverage flag is off, and no reached arm may fall silent behind
//! it.

use super::OptionValueExt;
use meerkat_machine_dsl::machine;

/// What a row declares.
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
pub enum WorkDeclaredRowKind {
    /// A decision grant.
    #[default]
    Grant,
    /// A succession.
    Succession,
}

/// What a read of the record states of the launch: whether it speaks for
/// its composition.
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
pub enum WorkDeclaredSpeaking {
    /// The reading was not made. Nothing is held of the launch: no image is
    /// stated and no change is taken, until a read states it.
    #[default]
    NotRead,
    /// The launch speaks for its composition.
    Speaks,
    /// The launch does not speak for its composition.
    DoesNotSpeak,
}

/// What the shell read of the declared member's seat.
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
pub enum WorkDeclaredSeatNow {
    /// The roster could not be read.
    #[default]
    NotKnown,
    /// The mob seats the member now, in the seat the declaration states.
    Seated,
    /// The mob seats no such member now.
    NotSeated,
}

/// What the shell read, in the step that declares, of the seat of the
/// earlier party of a succession that rests on that seat's end.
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
pub enum WorkDeclaredEarlierSeat {
    /// The roster could not be read.
    #[default]
    NotKnown,
    /// The mob's own record says the seat has ended.
    Ended,
    /// The seat stands, or it is a seat the mob cannot tell about.
    NotEnded,
}

/// What the shell knows of the incarnation a mob's end ended.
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
pub enum WorkDeclaredMobEnded {
    /// The ended incarnation is not known.
    #[default]
    NotKnown,
    /// The incarnation the release states ended.
    Known,
}

/// What the shell read, inside the record's serialization, of the mob that
/// stands under the id now (loaded or stored).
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
pub enum WorkDeclaredMobNow {
    /// It could not be read whether a mob stands under the id.
    #[default]
    NotKnown,
    /// No mob stands under the id.
    NoMob,
    /// A mob stands under the id, in the incarnation the release states.
    Stands,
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
pub enum WorkDeclaredRowsLifecycleRefusal {
    /// The launch speaks for no composition: it changes no row.
    #[default]
    CandidateLaunch,
    /// The latest read of the record did not state whether the launch
    /// speaks: no row is changed until a read states it.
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
    /// The succession rests on the earlier seat's end, and that seat is
    /// not known to have ended.
    EarlierSeatNotEnded,
    /// The slot holds a row of another authority whose seat stands.
    NameInUse,
    /// The record holds as many rows of the kind as it may.
    TooManyRows,
    /// The slot holds no row of the generation the use names.
    NoSuchRow,
    /// The row was used by a take-over already.
    AlreadyUsed,
    /// The release of the row is owed: it is in force for nobody until a
    /// release that reads the standing settles it.
    ReleaseOwed,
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
pub enum WorkDeclaredRowsLifecycleInvalid {
    /// The input was given outside its place in the order of inputs.
    #[default]
    OutOfOrder,
    /// The run is opened once.
    AlreadyOpened,
    /// The reference for a new row already names a row.
    RowReference,
    /// A use names a row that is no succession.
    NotASuccession,
}

/// A load's observation of a row in the published image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkImagePlace {
    NoImage,
    Present,
    Used,
    Omitted,
    Absent,
}

/// The answer for one row, before choosing between rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkRowRead {
    Unknown,
    CandidateLaunch,
    SeatEnded,
    Used,
    InForce,
    MemberNotSeated,
    Expired,
}

/// What the ordered scan should do with this row. Only succession
/// scans may defer an answer while looking for a row still in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkRowChoice {
    Skip,
    Select,
    StopUnknown,
    RememberUnknown,
    RememberUsed,
}

/// Observations about the recorded seat in this load. No negative
/// inference from a missing seat or an unavailable roster read.
pub struct WorkRowObservation {
    pub speaks: bool,
    pub seated: bool,
    pub same_seat: bool,
    pub other_incarnation: bool,
    pub ended: bool,
    pub end_unknown: bool,
    pub place: WorkImagePlace,
}

machine! {
    machine WorkDeclaredRowsLifecycleMachine {
        version: 1,
        rust: "self" / "catalog::dsl::work_declared_rows_lifecycle",

        state {
            lifecycle_phase: WorkDeclaredRowsLifecyclePhase,

            // ---- Fixed at the open -------------------------------------
            // The host's records keep the realm's document.
            keeps_document: bool,
            // As many rows of one kind as this, over the whole realm, and
            // no row of that kind is declared into an empty slot.
            row_limit: u64,

            // ---- Stated by the latest read ------------------------------
            // Whether the launch speaks for its composition, as the latest
            // read of the record stated it. Dropped where the next read
            // begins: no answer outlives the read that gave it.
            speaking: Enum<WorkDeclaredSpeaking>,

            // ---- The record, as read or written in this run -------------
            // A row handed in during the read under way was no row of a
            // record: the read ends as not readable.
            read_malformed: bool,
            // Moved by every write that changes a row; 0 while none did.
            revision: u64,
            // The highest revision this run read as a record or wrote,
            // whether or not an image was stated at it. Kept across the
            // begin of a read: a read that ends below it is no record of
            // this run.
            highest_revision: u64,
            // Every row, by its reference: its slot, its kind, its mob, the
            // mob incarnation of the seat it records, its authority and its
            // generation.
            row_slot: Map<String, String>,
            row_kind: Map<String, Enum<WorkDeclaredRowKind>>,
            row_mob: Map<String, String>,
            row_incarnation: Map<String, String>,
            row_authority: Map<String, String>,
            row_generation: Map<String, u64>,
            // The rows the record holds, and each by its kind.
            declared_set: Set<String>,
            grant_rows: Set<String>,
            succession_rows: Set<String>,
            // The row the record holds for each slot.
            slot_row: Map<String, String>,
            // The succession rows of the record a take-over used.
            used_rows: Set<String>,

            // ---- A write under way, or of no known outcome ---------------
            // The revision the write is made at; 0 while none is open.
            staged_revision: u64,
            // The row the write makes: in no record until the write is
            // known to have written.
            open_declared: Set<String>,
            // The rows the write takes out of the record.
            open_withdrawn: Set<String>,
            // The row the write marks as used.
            open_used: Set<String>,

            // ---- Releases owed ------------------------------------------
            // The rows a release would have taken out, had it been read
            // whether a mob stands under their mob's id. They are in no
            // image until a release that could read it settles them.
            release_owed: Set<String>,

            // ---- The image ----------------------------------------------
            // Whether an image is stated at all.
            image_known: bool,
            // The rows the loads of the host's mobs answer from.
            image: Set<String>,
        }

        init(Closed) {
            keeps_document = false,
            row_limit = 0,
            speaking = WorkDeclaredSpeaking::NotRead,
            read_malformed = false,
            revision = 0,
            highest_revision = 0,
            row_slot = EmptyMap,
            row_kind = EmptyMap,
            row_mob = EmptyMap,
            row_incarnation = EmptyMap,
            row_authority = EmptyMap,
            row_generation = EmptyMap,
            declared_set = EmptySet,
            grant_rows = EmptySet,
            succession_rows = EmptySet,
            slot_row = EmptyMap,
            used_rows = EmptySet,
            staged_revision = 0,
            open_declared = EmptySet,
            open_withdrawn = EmptySet,
            open_used = EmptySet,
            release_owed = EmptySet,
            image_known = false,
            image = EmptySet,
        }

        terminal []

        phase WorkDeclaredRowsLifecyclePhase {
            // The run is not opened.
            Closed,
            // The run is opened and the record was not read in it.
            NotRead,
            // A read of the record is being handed in, row by row.
            Reading,
            // The record is read: the rows are the record.
            Read,
            // The latest read failed, or the record is no record this
            // release reads: no row is known and no image is stated.
            NotReadable,
            // A change is inside its record's write.
            Writing,
            // A write ended with no known outcome: its rows stay open
            // until the record is read again.
            Unresolved,
        }

        input WorkDeclaredRowsLifecycleInput {
            // The run opens. `keeps_document` is whether the host's records
            // keep the realm's document; `row_limit` the number of rows of
            // one kind, over the whole realm, at which no further row of
            // that kind is declared.
            Open { keeps_document: bool, row_limit: u64 },

            // A read of the record begins: the shell read the document and
            // hands in what it holds.
            BeginRecordRead,
            // One row of the record. `used` is whether a take-over used it.
            AdoptRow {
                row: String,
                slot: String,
                kind: Enum<WorkDeclaredRowKind>,
                mob: String,
                incarnation: String,
                authority: String,
                generation: u64,
                used: bool
            },
            // The read ends. `readable` is whether the document was read
            // and is one this release reads (a record with no document is,
            // at revision 0); false for a read that failed. `speaking` is
            // whether the launch speaks for its composition, read for this
            // read and for no other.
            EndRecordRead { revision: u64, readable: bool, speaking: Enum<WorkDeclaredSpeaking> },

            // The host declares a row. `row` is the reference of the slot
            // at the next revision; `incarnation` the mob incarnation of
            // the seat the row is pinned to; `authority` one text for what
            // the row gives and to which seat; `seat_now` what the shell
            // read of the declared member's seat; `slot_seat_ended` whether
            // the seat of the row that stands in the slot is known to have
            // ended (false where it stands, where that cannot be told and
            // where the slot holds no row); `rests_on_seat_end` whether the
            // row is a succession that rests on the earlier seat's end, and
            // `earlier_seat` what the shell read of that seat in this step.
            Declare {
                row: String,
                slot: String,
                kind: Enum<WorkDeclaredRowKind>,
                mob: String,
                incarnation: String,
                authority: String,
                seat_now: Enum<WorkDeclaredSeatNow>,
                slot_seat_ended: bool,
                rests_on_seat_end: bool,
                earlier_seat: Enum<WorkDeclaredEarlierSeat>
            },
            // The host withdraws the row of a slot.
            Withdraw { slot: String },
            // A take-over uses the succession row `row` of `slot`.
            UseRow { row: String, slot: String },
            // A mob ended. `ended` and `ended_incarnation` are what the
            // shell knows of the incarnation that ended; `mob_now` and
            // `standing_incarnation` what it read, inside the record's
            // serialization, of the mob that stands under the id now.
            ReleaseWithMob {
                mob: String,
                ended: Enum<WorkDeclaredMobEnded>,
                ended_incarnation: String,
                mob_now: Enum<WorkDeclaredMobNow>,
                standing_incarnation: String
            },

            // The write is known to have written.
            WriteWritten,
            // The write is known not to have written.
            WriteNotWritten,
            // The write's own call did not say whether it committed.
            WriteOutcomeNotKnown,
        }

        effect WorkDeclaredRowsLifecycleEffect {
            // The rows are the record, at this revision, and this is the
            // image.
            RecordAdopted { revision: u64, image: Set<String> },
            // The rows are the record, at this revision. Whether the launch
            // speaks was not read: no image is stated.
            RecordAdoptedNoImage { revision: u64 },
            // No row is known and no image is stated.
            RecordHeldNotReadable,
            // The slot holds a row of the declared authority, of this
            // generation: nothing is written.
            RowStands { generation: u64 },
            // The slot holds no row: nothing is written.
            NothingToWithdraw,
            // The release takes no row out, nothing is written, and this is
            // the image.
            RowsKept { image: Set<String> },
            // It could not be read whether a mob stands under the id: no
            // row leaves the record, the release is owed, and this is the
            // image, without the rows it would take out.
            ReleaseOwed { image: Set<String> },
            // Write the record at this revision: with the row the change
            // makes, without the rows it takes out, and with the row it
            // marks as used. This is the image while the write is under
            // way.
            RecordWriteRequested { revision: u64, image: Set<String> },
            // The record changed, at this revision, and this is the image.
            WriteLanded { revision: u64, image: Set<String> },
            // The record did not change, and this is the image.
            WriteDidNotLand { image: Set<String> },
            // The write's rows stay open, and this is the image until the
            // record is read again.
            WriteLeftOpen { image: Set<String> },
            // The input is refused with this code.
            InputRefused { reason: Enum<WorkDeclaredRowsLifecycleRefusal> },
            // The input is no input of the lifecycle.
            InputInvalid { reason: Enum<WorkDeclaredRowsLifecycleInvalid> },
        }

        // Read-only handoff to the load. A known end outranks even a
        // spent row. Lack of a seat, by itself, never means an end.
        helper work_row_read(
            speaks: bool, seated: bool, same_seat: bool,
            other_incarnation: bool, ended: bool, end_unknown: bool,
            place: Enum<WorkImagePlace>
        ) -> Enum<WorkRowRead> {
            if speaks == false {
                WorkRowRead::CandidateLaunch
            } else {
            if ended || other_incarnation {
                WorkRowRead::SeatEnded
            } else {
            if place == WorkImagePlace::NoImage {
                WorkRowRead::Unknown
            } else {
            if place == WorkImagePlace::Used {
                WorkRowRead::Used
            } else {
            if same_seat && place == WorkImagePlace::Present {
                WorkRowRead::InForce
            } else {
            if seated || end_unknown || place == WorkImagePlace::Omitted {
                WorkRowRead::Unknown
            } else {
                WorkRowRead::MemberNotSeated
            }}}}}}
        }

        helper work_grants_conflict(
            restricted: bool, other_restricted: bool, same_name: bool,
            same_holder: bool, same_work: bool, overlap: bool
        ) -> bool {
            (restricted || other_restricted) && same_name == false
                && same_holder && same_work && overlap
        }

        helper work_grant_read(
            seat: Enum<WorkRowRead>, conflict: bool, deadline_reached: bool
        ) -> Enum<WorkRowRead> {
            if seat != WorkRowRead::InForce {
                seat
            } else {
            if conflict {
                WorkRowRead::Unknown
            } else {
            if deadline_reached {
                WorkRowRead::Expired
            } else {
                WorkRowRead::InForce
            }}}
        }

        // Grants are visited in name order. Successions are visited in
        // generation order. A live succession wins over an earlier open
        // write, but a used row can never settle an unknown read.
        helper work_row_choice(
            kind: Enum<WorkDeclaredRowKind>, prior_unknown: bool, reading: Enum<WorkRowRead>
        ) -> Enum<WorkRowChoice> {
            if reading == WorkRowRead::InForce {
                WorkRowChoice::Select
            } else {
            if reading == WorkRowRead::Unknown {
                if kind == WorkDeclaredRowKind::Grant {
                    WorkRowChoice::StopUnknown
                } else {
                    WorkRowChoice::RememberUnknown
                }
            } else {
            if kind == WorkDeclaredRowKind::Succession && reading == WorkRowRead::Used
                && prior_unknown == false {
                WorkRowChoice::RememberUsed
            } else {
                WorkRowChoice::Skip
            }}}
        }

        helper work_used_generation(
            reading: Enum<WorkRowRead>, observed: u64, requested: u64
        ) -> bool {
            reading == WorkRowRead::Used && observed == requested
        }

        // The slot holds a row of this authority.
        helper slot_holds_authority(
            slot_rows: Map<String, String>,
            authorities: Map<String, String>,
            slot: String,
            authority: String
        ) -> bool {
            slot_rows.contains_key(slot)
                && authorities.get_cloned(slot_rows.get_cloned(slot).get("value"))
                    == Some(authority)
        }

        // The slot holds a row a take-over used.
        helper slot_row_is_used(
            slot_rows: Map<String, String>,
            used: Set<String>,
            slot: String
        ) -> bool {
            slot_rows.contains_key(slot)
                && used.contains(slot_rows.get_cloned(slot).get("value"))
        }

        // The slot holds a row whose release is owed.
        helper slot_row_is_owed(
            slot_rows: Map<String, String>,
            owed: Set<String>,
            slot: String
        ) -> bool {
            slot_rows.contains_key(slot)
                && owed.contains(slot_rows.get_cloned(slot).get("value"))
        }

        // The declaration is taken in the place of the slot's row: that row
        // was used, or it is of another authority and its seat has ended.
        helper replaces_the_slots_row(
            slot_rows: Map<String, String>,
            authorities: Map<String, String>,
            used: Set<String>,
            slot: String,
            authority: String,
            slot_seat_ended: bool
        ) -> bool {
            slot_rows.contains_key(slot)
                && (slot_row_is_used(slot_rows, used, slot)
                    || (!slot_holds_authority(slot_rows, authorities, slot, authority)
                        && slot_seat_ended))
        }

        // What the declaration rests on holds: it is no succession on the
        // earlier seat's end, or that seat is known to have ended.
        helper basis_holds(rests_on_seat_end: bool, earlier_seat: WorkDeclaredEarlierSeat) -> bool {
            rests_on_seat_end == false || earlier_seat == WorkDeclaredEarlierSeat::Ended
        }

        // The record holds as many rows of the kind as it may.
        helper kind_is_full(
            grants: Set<String>,
            successions: Set<String>,
            limit: u64,
            kind: WorkDeclaredRowKind
        ) -> bool {
            (kind == WorkDeclaredRowKind::Grant && grants.len() >= limit)
                || (kind == WorkDeclaredRowKind::Succession && successions.len() >= limit)
        }

        // No generation is later than the revision.
        helper rows_within(generations: Map<String, u64>, revision: u64) -> bool {
            for_all(known in generations.keys(),
                generations.get_copied(known).get("value") <= revision)
        }

        // The set holds the row.
        helper holds(rows: Set<String>, row: String) -> bool {
            rows.contains(row)
        }

        // The release names the row: it is a row of `mob`, and its seat is
        // of the incarnation that ended (or the ended incarnation is not
        // known).
        helper named_by_release(
            mobs: Map<String, String>,
            incarnations: Map<String, String>,
            row: String,
            mob: String,
            ended: WorkDeclaredMobEnded,
            ended_incarnation: String
        ) -> bool {
            mobs.get_cloned(row) == Some(mob)
                && (ended == WorkDeclaredMobEnded::NotKnown
                    || incarnations.get_cloned(row) == Some(ended_incarnation))
        }

        // The record holds a row the release names.
        helper a_row_is_named(
            declared: Set<String>,
            mobs: Map<String, String>,
            incarnations: Map<String, String>,
            mob: String,
            ended: WorkDeclaredMobEnded,
            ended_incarnation: String
        ) -> bool {
            exists(known in declared,
                named_by_release(mobs, incarnations, known, mob, ended, ended_incarnation))
        }

        // The row leaves the record with the end of `mob`: the release
        // names it, and its own incarnation does not stand now. While it
        // could not be read whether a mob stands under the id, no row
        // leaves.
        helper released_with_mob(
            mobs: Map<String, String>,
            incarnations: Map<String, String>,
            row: String,
            mob: String,
            ended: WorkDeclaredMobEnded,
            ended_incarnation: String,
            mob_now: WorkDeclaredMobNow,
            standing_incarnation: String
        ) -> bool {
            named_by_release(mobs, incarnations, row, mob, ended, ended_incarnation)
                && (mob_now == WorkDeclaredMobNow::NoMob
                    || (mob_now == WorkDeclaredMobNow::Stands
                        && incarnations.get_cloned(row) != Some(standing_incarnation)))
        }

        // A row of the record leaves it with the end of `mob`.
        helper a_row_is_released(
            declared: Set<String>,
            mobs: Map<String, String>,
            incarnations: Map<String, String>,
            mob: String,
            ended: WorkDeclaredMobEnded,
            ended_incarnation: String,
            mob_now: WorkDeclaredMobNow,
            standing_incarnation: String
        ) -> bool {
            exists(known in declared,
                released_with_mob(
                    mobs,
                    incarnations,
                    known,
                    mob,
                    ended,
                    ended_incarnation,
                    mob_now,
                    standing_incarnation))
        }

        // The release names the row and an earlier release of it is owed.
        helper owed_and_named(
            owed: Set<String>,
            mobs: Map<String, String>,
            incarnations: Map<String, String>,
            row: String,
            mob: String,
            ended: WorkDeclaredMobEnded,
            ended_incarnation: String
        ) -> bool {
            owed.contains(row)
                && named_by_release(mobs, incarnations, row, mob, ended, ended_incarnation)
        }

        // The same, for a row the release keeps: its own incarnation stands
        // now. A row the release takes out stays owed until the write that
        // takes it out is known to have written.
        helper owed_named_and_kept(
            owed: Set<String>,
            mobs: Map<String, String>,
            incarnations: Map<String, String>,
            row: String,
            mob: String,
            ended: WorkDeclaredMobEnded,
            ended_incarnation: String,
            mob_now: WorkDeclaredMobNow,
            standing_incarnation: String
        ) -> bool {
            owed_and_named(owed, mobs, incarnations, row, mob, ended, ended_incarnation)
                && !released_with_mob(
                    mobs,
                    incarnations,
                    row,
                    mob,
                    ended,
                    ended_incarnation,
                    mob_now,
                    standing_incarnation)
        }

        // ------------------------------------------------------------------
        // Invariants
        // ------------------------------------------------------------------

        // A row has every part.
        invariant a_row_is_whole {
            self.row_slot.keys() == self.row_kind.keys()
                && self.row_slot.keys() == self.row_mob.keys()
                && self.row_slot.keys() == self.row_incarnation.keys()
                && self.row_slot.keys() == self.row_authority.keys()
                && self.row_slot.keys() == self.row_generation.keys()
        }

        // A row stands in exactly one place: in the record, or made by the
        // open write.
        invariant a_row_stands_in_one_place {
            for_all(row in self.row_slot.keys(),
                self.declared_set.contains(row) || self.open_declared.contains(row))
            && for_all(row in self.declared_set,
                self.row_slot.contains_key(row) && !self.open_declared.contains(row))
            && for_all(row in self.open_declared, self.row_slot.contains_key(row))
        }

        // The record holds one row for a slot, and the index names it.
        invariant one_row_for_a_slot {
            for_all(slot in self.slot_row.keys(),
                self.declared_set.contains(self.slot_row.get_cloned(slot).get("value"))
                && self.row_slot.get_cloned(self.slot_row.get_cloned(slot).get("value"))
                    == Some(slot))
            && for_all(row in self.declared_set,
                self.slot_row.get_cloned(self.row_slot.get_cloned(row).get("value"))
                    == Some(row))
        }

        // A row of the record is counted under its kind and under no other.
        invariant a_row_is_counted_under_its_kind {
            for_all(row in self.declared_set,
                (self.row_kind.get_copied(row) == Some(WorkDeclaredRowKind::Grant)
                    && self.grant_rows.contains(row)
                    && !self.succession_rows.contains(row))
                || (self.row_kind.get_copied(row) == Some(WorkDeclaredRowKind::Succession)
                    && self.succession_rows.contains(row)
                    && !self.grant_rows.contains(row)))
            && for_all(row in self.grant_rows, self.declared_set.contains(row))
            && for_all(row in self.succession_rows, self.declared_set.contains(row))
        }

        // Outside a read: a generation is from 1 to the revision, and the
        // row an open write makes has the write's revision.
        invariant generations_stand_within_the_revision {
            self.lifecycle_phase == Phase::Reading
            || (
                for_all(row in self.declared_set,
                    self.row_generation.get_copied(row).get("value") >= 1
                    && self.row_generation.get_copied(row).get("value") <= self.revision)
                && for_all(row in self.open_declared,
                    self.row_generation.get_copied(row).get("value") == self.staged_revision)
            )
        }

        // A record does not go back inside one run: the revision the run
        // holds is never above the highest it read as a record or wrote,
        // and a record that is held stands at exactly that revision.
        invariant a_record_does_not_go_back {
            self.revision <= self.highest_revision
            && (
                (
                    self.lifecycle_phase != Phase::Read
                    && self.lifecycle_phase != Phase::Writing
                    && self.lifecycle_phase != Phase::Unresolved
                )
                || self.revision == self.highest_revision
            )
        }

        // Rows are open exactly while a write is under way or ended with no
        // known outcome, and that write is made at the next revision.
        invariant rows_are_open_only_under_a_write {
            (
                (self.lifecycle_phase == Phase::Writing
                    || self.lifecycle_phase == Phase::Unresolved)
                && self.staged_revision == self.revision + 1
                && (self.open_declared.len() > 0
                    || self.open_withdrawn.len() > 0
                    || self.open_used.len() > 0)
            )
            || (
                self.lifecycle_phase != Phase::Writing
                && self.lifecycle_phase != Phase::Unresolved
                && self.staged_revision == 0
                && self.open_declared.len() == 0
                && self.open_withdrawn.len() == 0
                && self.open_used.len() == 0
            )
        }

        // A write makes at most one row, takes out only rows the record
        // holds, and is a use or a change of rows, never both.
        invariant a_write_changes_rows_of_the_record {
            self.open_declared.len() <= 1
            && self.open_used.len() <= 1
            && for_all(row in self.open_withdrawn, self.declared_set.contains(row))
            && (
                self.open_used.len() == 0
                || (self.open_declared.len() == 0 && self.open_withdrawn.len() == 0)
            )
        }

        // The image holds only rows of the record, and none a write takes
        // out or marks as used, none that was used and none whose release
        // is owed; in a launch that speaks, while an image is stated, it
        // holds every other row of the record.
        invariant the_image_is_the_record_without_its_open_rows {
            for_all(row in self.image,
                self.declared_set.contains(row)
                && !self.open_withdrawn.contains(row)
                && !self.open_used.contains(row)
                && !self.used_rows.contains(row)
                && !self.release_owed.contains(row))
            && (
                self.image_known == false
                || self.speaking != WorkDeclaredSpeaking::Speaks
                || for_all(row in self.declared_set,
                    self.open_withdrawn.contains(row)
                    || self.open_used.contains(row)
                    || self.used_rows.contains(row)
                    || self.release_owed.contains(row)
                    || self.image.contains(row))
            )
        }

        // An image is stated exactly while the record is read and the
        // latest read stated whether the launch speaks; while none is
        // stated none is held.
        invariant no_image_while_the_record_is_not_read {
            (
                self.image_known
                && self.speaking != WorkDeclaredSpeaking::NotRead
                && (self.lifecycle_phase == Phase::Read
                    || self.lifecycle_phase == Phase::Writing
                    || self.lifecycle_phase == Phase::Unresolved)
            )
            || (
                self.image_known == false
                && self.image.len() == 0
                && (
                    self.speaking == WorkDeclaredSpeaking::NotRead
                    || (self.lifecycle_phase != Phase::Read
                        && self.lifecycle_phase != Phase::Writing
                        && self.lifecycle_phase != Phase::Unresolved)
                )
            )
        }

        // Only a launch that speaks writes and puts a row in an image.
        invariant a_candidate_changes_nothing {
            self.speaking == WorkDeclaredSpeaking::Speaks
            || (
                self.image.len() == 0
                && self.lifecycle_phase != Phase::Writing
                && self.lifecycle_phase != Phase::Unresolved
            )
        }

        // Whether the launch speaks is held only from the end of a read to
        // the begin of the next: no answer outlives the read that gave it.
        invariant no_speaking_is_held_over_a_read {
            (
                self.lifecycle_phase != Phase::Closed
                && self.lifecycle_phase != Phase::NotRead
                && self.lifecycle_phase != Phase::Reading
                && self.lifecycle_phase != Phase::NotReadable
            )
            || self.speaking == WorkDeclaredSpeaking::NotRead
        }

        // No row is known where the record was not read or could not be.
        invariant no_row_without_a_read_record {
            (
                self.lifecycle_phase != Phase::Closed
                && self.lifecycle_phase != Phase::NotRead
                && self.lifecycle_phase != Phase::NotReadable
            )
            || (
                self.row_slot.keys().len() == 0
                && self.slot_row.keys().len() == 0
                && self.declared_set.len() == 0
                && self.grant_rows.len() == 0
                && self.succession_rows.len() == 0
                && self.used_rows.len() == 0
                && self.revision == 0
            )
        }

        // A use is recorded once: only a succession row of the record is
        // used, and no write marks a row that is used already or whose
        // release is owed. So no take-over is admitted on a used
        // generation, or on a row that is in force for nobody.
        invariant a_use_is_recorded_once {
            for_all(row in self.used_rows, self.succession_rows.contains(row))
            && for_all(row in self.open_used,
                self.succession_rows.contains(row)
                && !self.used_rows.contains(row)
                && !self.release_owed.contains(row))
        }

        // No image states a row whose release is owed, and while the record
        // is read an owed release names rows of the record.
        invariant no_image_states_a_row_whose_release_is_owed {
            for_all(row in self.release_owed, !self.image.contains(row))
            && (
                (self.lifecycle_phase != Phase::Read
                    && self.lifecycle_phase != Phase::Writing
                    && self.lifecycle_phase != Phase::Unresolved)
                || for_all(row in self.release_owed, self.declared_set.contains(row))
            )
        }

        // Requests and realizations: the shell writes the record, takes the
        // rows as read, and brings the loads to the image.
        disposition RecordAdopted => local seam OwnerRealizationOnly,
        disposition RecordAdoptedNoImage => local seam OwnerRealizationOnly,
        disposition RecordHeldNotReadable => local seam OwnerRealizationOnly,
        disposition RecordWriteRequested => local seam OwnerRealizationOnly,
        disposition ReleaseOwed => local seam OwnerRealizationOnly,
        disposition WriteLanded => local seam OwnerRealizationOnly,
        disposition WriteDidNotLand => local seam OwnerRealizationOnly,
        disposition WriteLeftOpen => local seam OwnerRealizationOnly,
        // Verdicts: the shell mirrors them as its typed answers.
        disposition RowStands => local seam SurfaceResultAlignment,
        disposition NothingToWithdraw => local seam SurfaceResultAlignment,
        disposition RowsKept => local seam SurfaceResultAlignment,
        disposition InputRefused => local seam SurfaceResultAlignment,
        disposition InputInvalid => local seam SurfaceResultAlignment,

        // ------------------------------------------------------------------
        // Open
        // ------------------------------------------------------------------

        transition OpenRun {
            on input Open { keeps_document, row_limit }
            guard "closed" { self.lifecycle_phase == Phase::Closed }
            update {
                self.keeps_document = keeps_document;
                self.row_limit = row_limit;
            }
            to NotRead
        }

        transition OpenAgain {
            per_phase [NotRead, Reading, Read, NotReadable, Writing, Unresolved]
            on input Open { keeps_document, row_limit }
            update {}
            to NotRead
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::AlreadyOpened }
        }

        // ------------------------------------------------------------------
        // The read of the record
        // Every read exchanges every row for the record: the rows are
        // emptied at the begin and handed in row by row, what a write left
        // open is cleared, what the last read stated of the launch is
        // dropped, and no image is stated until the read ends. The owed
        // releases are kept across it.
        // ------------------------------------------------------------------

        transition BeginRecordReadNotRead {
            on input BeginRecordRead
            guard "not_read" { self.lifecycle_phase == Phase::NotRead }
            update {
                self.read_malformed = false;
            }
            to Reading
        }

        transition BeginRecordReadNotReadable {
            on input BeginRecordRead
            guard "not_readable" { self.lifecycle_phase == Phase::NotReadable }
            update {
                self.read_malformed = false;
            }
            to Reading
        }

        transition BeginRecordReadRead {
            on input BeginRecordRead
            guard "read" { self.lifecycle_phase == Phase::Read }
            update {
                self.read_malformed = false;
                self.speaking = WorkDeclaredSpeaking::NotRead;
                self.revision = 0;
                self.row_slot = EmptyMap;
                self.row_kind = EmptyMap;
                self.row_mob = EmptyMap;
                self.row_incarnation = EmptyMap;
                self.row_authority = EmptyMap;
                self.row_generation = EmptyMap;
                self.declared_set = EmptySet;
                self.grant_rows = EmptySet;
                self.succession_rows = EmptySet;
                self.slot_row = EmptyMap;
                self.used_rows = EmptySet;
                self.image_known = false;
                self.image = EmptySet;
            }
            to Reading
        }

        transition BeginRecordReadUnresolved {
            on input BeginRecordRead
            guard "unresolved" { self.lifecycle_phase == Phase::Unresolved }
            update {
                self.read_malformed = false;
                self.speaking = WorkDeclaredSpeaking::NotRead;
                self.revision = 0;
                self.row_slot = EmptyMap;
                self.row_kind = EmptyMap;
                self.row_mob = EmptyMap;
                self.row_incarnation = EmptyMap;
                self.row_authority = EmptyMap;
                self.row_generation = EmptyMap;
                self.declared_set = EmptySet;
                self.grant_rows = EmptySet;
                self.succession_rows = EmptySet;
                self.slot_row = EmptyMap;
                self.used_rows = EmptySet;
                self.staged_revision = 0;
                self.open_declared = EmptySet;
                self.open_withdrawn = EmptySet;
                self.open_used = EmptySet;
                self.image_known = false;
                self.image = EmptySet;
            }
            to Reading
        }

        // A read over a write under way: the write's end is taken as not
        // known, and the record is read. A write whose end is never
        // reported does not hold the run.
        transition BeginRecordReadWriting {
            on input BeginRecordRead
            guard "writing" { self.lifecycle_phase == Phase::Writing }
            update {
                self.read_malformed = false;
                self.speaking = WorkDeclaredSpeaking::NotRead;
                self.revision = 0;
                self.row_slot = EmptyMap;
                self.row_kind = EmptyMap;
                self.row_mob = EmptyMap;
                self.row_incarnation = EmptyMap;
                self.row_authority = EmptyMap;
                self.row_generation = EmptyMap;
                self.declared_set = EmptySet;
                self.grant_rows = EmptySet;
                self.succession_rows = EmptySet;
                self.slot_row = EmptyMap;
                self.used_rows = EmptySet;
                self.staged_revision = 0;
                self.open_declared = EmptySet;
                self.open_withdrawn = EmptySet;
                self.open_used = EmptySet;
                self.image_known = false;
                self.image = EmptySet;
            }
            to Reading
        }

        transition BeginRecordReadOutOfOrder {
            per_phase [Closed, Reading]
            on input BeginRecordRead
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        transition AdoptRow {
            on input AdoptRow { row, slot, kind, mob, incarnation, authority, generation, used }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "a_row_of_a_record" {
                !self.row_slot.contains_key(row)
                && !self.slot_row.contains_key(slot)
                && generation >= 1
                && (used == false || kind == WorkDeclaredRowKind::Succession)
            }
            update {
                self.row_slot.insert(row, slot);
                self.row_kind.insert(row, kind);
                self.row_mob.insert(row, mob);
                self.row_incarnation.insert(row, incarnation);
                self.row_authority.insert(row, authority);
                self.row_generation.insert(row, generation);
                self.declared_set.insert(row);
                if kind == WorkDeclaredRowKind::Grant {
                    self.grant_rows.insert(row);
                }
                if kind == WorkDeclaredRowKind::Succession {
                    self.succession_rows.insert(row);
                }
                if used == true {
                    self.used_rows.insert(row);
                }
                self.slot_row.insert(slot, row);
            }
            to Reading
        }

        // A row that is no row of a record: the read ends as not readable.
        transition AdoptRowMalformed {
            on input AdoptRow { row, slot, kind, mob, incarnation, authority, generation, used }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "no_row_of_a_record" {
                self.row_slot.contains_key(row)
                || self.slot_row.contains_key(slot)
                || generation < 1
                || (used && kind != WorkDeclaredRowKind::Succession)
            }
            update {
                self.read_malformed = true;
            }
            to Reading
        }

        transition AdoptRowOutOfOrder {
            per_phase [Closed, NotRead, Read, NotReadable, Writing, Unresolved]
            on input AdoptRow { row, slot, kind, mob, incarnation, authority, generation, used }
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        // The rows are the record and the launch speaks: the image is every
        // row that was not used and whose release is not owed. An owed
        // release whose row the record no longer holds is dropped.
        transition EndRecordRead {
            on input EndRecordRead { revision, readable, speaking }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "speaks" { speaking == WorkDeclaredSpeaking::Speaks }
            guard "a_record" {
                readable
                && self.read_malformed == false
                && rows_within(self.row_generation, revision)
                && revision >= self.highest_revision
            }
            update {
                self.revision = revision;
                self.highest_revision = revision;
                self.speaking = speaking;
                self.image_known = true;
                self.image = EmptySet;
                for known in self.declared_set {
                    if holds(self.release_owed, known) {
                        self.image.insert(known);
                    }
                }
                self.release_owed = self.image;
                self.image = self.declared_set;
                for owed in self.release_owed {
                    self.image.remove(owed);
                }
                for used in self.used_rows {
                    self.image.remove(used);
                }
            }
            to Read
            emit RecordAdopted { revision: self.revision, image: self.image }
        }

        // A launch that speaks for no composition reads the record and is
        // stated an image of no row.
        transition EndRecordReadByACandidate {
            on input EndRecordRead { revision, readable, speaking }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "speaks_for_no_composition" { speaking == WorkDeclaredSpeaking::DoesNotSpeak }
            guard "a_record" {
                readable
                && self.read_malformed == false
                && rows_within(self.row_generation, revision)
                && revision >= self.highest_revision
            }
            update {
                self.revision = revision;
                self.highest_revision = revision;
                self.speaking = speaking;
                self.image_known = true;
                self.image = EmptySet;
                for known in self.declared_set {
                    if holds(self.release_owed, known) {
                        self.image.insert(known);
                    }
                }
                self.release_owed = self.image;
                self.image = EmptySet;
            }
            to Read
            emit RecordAdopted { revision: self.revision, image: self.image }
        }

        // The read did not state whether the launch speaks: the rows are
        // the record, nothing is held of the launch, and no image is
        // stated.
        transition EndRecordReadSpeakingNotRead {
            on input EndRecordRead { revision, readable, speaking }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "speaking_not_read" { speaking == WorkDeclaredSpeaking::NotRead }
            guard "a_record" {
                readable
                && self.read_malformed == false
                && rows_within(self.row_generation, revision)
                && revision >= self.highest_revision
            }
            update {
                self.revision = revision;
                self.highest_revision = revision;
                self.image = EmptySet;
                for known in self.declared_set {
                    if holds(self.release_owed, known) {
                        self.image.insert(known);
                    }
                }
                self.release_owed = self.image;
                self.image = EmptySet;
            }
            to Read
            emit RecordAdoptedNoImage { revision: self.revision }
        }

        // The read failed, the record is no record this release reads, or
        // it stands below the highest revision this run read as a record or
        // wrote (a record does not go back inside one run): no row is known
        // and no image is stated. The mark stays where it is.
        transition EndRecordReadNotReadable {
            on input EndRecordRead { revision, readable, speaking }
            guard "reading" { self.lifecycle_phase == Phase::Reading }
            guard "no_record" {
                readable == false
                || self.read_malformed
                || !rows_within(self.row_generation, revision)
                || revision < self.highest_revision
            }
            update {
                self.read_malformed = false;
                self.revision = 0;
                self.row_slot = EmptyMap;
                self.row_kind = EmptyMap;
                self.row_mob = EmptyMap;
                self.row_incarnation = EmptyMap;
                self.row_authority = EmptyMap;
                self.row_generation = EmptyMap;
                self.declared_set = EmptySet;
                self.grant_rows = EmptySet;
                self.succession_rows = EmptySet;
                self.slot_row = EmptyMap;
                self.used_rows = EmptySet;
            }
            to NotReadable
            emit RecordHeldNotReadable
        }

        transition EndRecordReadOutOfOrder {
            per_phase [Closed, NotRead, Read, NotReadable, Writing, Unresolved]
            on input EndRecordRead { revision, readable, speaking }
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // A declaration
        // ------------------------------------------------------------------

        transition DeclareByACandidate {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks_for_no_composition" { self.speaking == WorkDeclaredSpeaking::DoesNotSpeak }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::CandidateLaunch }
        }

        transition DeclareSpeakingNotRead {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaking_not_read" { self.speaking == WorkDeclaredSpeaking::NotRead }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::SpeakingNotRead }
        }

        transition DeclareRecordsKeepNothing {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "records_keep_nothing" { self.keeps_document == false }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::RecordsKeepNothing }
        }

        transition DeclareMemberNotSeated {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "not_seated" { seat_now == WorkDeclaredSeatNow::NotSeated }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::MemberNotSeated }
        }

        transition DeclareSeatNotKnown {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seat_not_known" { seat_now == WorkDeclaredSeatNow::NotKnown }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::SeatNotKnown }
        }

        // A succession that rests on the earlier seat's end, where the mob
        // does not say that seat ended: it stands, or the mob cannot tell.
        transition DeclareEarlierSeatNotEnded {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_earlier_seat_is_not_ended" {
                rests_on_seat_end && earlier_seat == WorkDeclaredEarlierSeat::NotEnded
            }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::EarlierSeatNotEnded }
        }

        // The same, where the roster could not be read for that seat.
        transition DeclareEarlierSeatNotKnown {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_earlier_seat_is_not_known" {
                rests_on_seat_end && earlier_seat == WorkDeclaredEarlierSeat::NotKnown
            }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::SeatNotKnown }
        }

        // The slot holds an unused row of the declared authority: nothing
        // is written, and that row's generation is answered.
        transition DeclareUnchanged {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_basis_holds" { basis_holds(rests_on_seat_end, earlier_seat) }
            guard "the_same_authority_unused" {
                slot_holds_authority(self.slot_row, self.row_authority, slot, authority)
                && !slot_row_is_used(self.slot_row, self.used_rows, slot)
            }
            guard "no_release_is_owed" {
                !slot_row_is_owed(self.slot_row, self.release_owed, slot)
            }
            update {}
            to Read
            emit RowStands {
                generation: self.row_generation.get_copied(self.slot_row.get_cloned(slot).get("value")).get("value")
            }
        }

        // The slot holds an unused row of the declared authority whose
        // release is owed: it is in no image and in force for nobody, so
        // it is not answered as the row that stands. The owner settles
        // the owed release first.
        transition DeclareReleaseOwed {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_basis_holds" { basis_holds(rests_on_seat_end, earlier_seat) }
            guard "the_same_authority_unused" {
                slot_holds_authority(self.slot_row, self.row_authority, slot, authority)
                && !slot_row_is_used(self.slot_row, self.used_rows, slot)
            }
            guard "its_release_is_owed" {
                slot_row_is_owed(self.slot_row, self.release_owed, slot)
            }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::ReleaseOwed }
        }

        // The slot holds an unused row of another authority whose seat
        // stands, or of which that cannot be told.
        transition DeclareNameInUse {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_basis_holds" { basis_holds(rests_on_seat_end, earlier_seat) }
            guard "another_authority_stands" {
                self.slot_row.contains_key(slot)
                && !slot_row_is_used(self.slot_row, self.used_rows, slot)
                && !slot_holds_authority(self.slot_row, self.row_authority, slot, authority)
                && slot_seat_ended == false
            }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::NameInUse }
        }

        // The slot holds a row that was used, or a row of another authority
        // whose seat has ended: the write makes the declared row and takes
        // that row out, which leaves the image at once.
        transition DeclareReplacing {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_basis_holds" { basis_holds(rests_on_seat_end, earlier_seat) }
            guard "in_the_place_of_the_slots_row" {
                replaces_the_slots_row(
                    self.slot_row,
                    self.row_authority,
                    self.used_rows,
                    slot,
                    authority,
                    slot_seat_ended)
            }
            guard "a_new_reference" { !self.row_slot.contains_key(row) }
            update {
                self.staged_revision = self.revision + 1;
                self.row_slot.insert(row, slot);
                self.row_kind.insert(row, kind);
                self.row_mob.insert(row, mob);
                self.row_incarnation.insert(row, incarnation);
                self.row_authority.insert(row, authority);
                self.row_generation.insert(row, self.staged_revision);
                self.open_declared.insert(row);
                self.open_withdrawn.insert(self.slot_row.get_cloned(slot).get("value"));
                self.image.remove(self.slot_row.get_cloned(slot).get("value"));
            }
            to Writing
            emit RecordWriteRequested { revision: self.staged_revision, image: self.image }
        }

        transition DeclareTooManyRows {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_basis_holds" { basis_holds(rests_on_seat_end, earlier_seat) }
            guard "an_empty_slot" { !self.slot_row.contains_key(slot) }
            guard "the_kind_is_full" {
                kind_is_full(self.grant_rows, self.succession_rows, self.row_limit, kind)
            }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::TooManyRows }
        }

        // The slot is empty: the write makes the declared row, which is in
        // no image until the write is known to have written.
        transition DeclareNew {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_basis_holds" { basis_holds(rests_on_seat_end, earlier_seat) }
            guard "an_empty_slot" { !self.slot_row.contains_key(slot) }
            guard "within_the_limit" {
                !kind_is_full(self.grant_rows, self.succession_rows, self.row_limit, kind)
            }
            guard "a_new_reference" { !self.row_slot.contains_key(row) }
            update {
                self.staged_revision = self.revision + 1;
                self.row_slot.insert(row, slot);
                self.row_kind.insert(row, kind);
                self.row_mob.insert(row, mob);
                self.row_incarnation.insert(row, incarnation);
                self.row_authority.insert(row, authority);
                self.row_generation.insert(row, self.staged_revision);
                self.open_declared.insert(row);
            }
            to Writing
            emit RecordWriteRequested { revision: self.staged_revision, image: self.image }
        }

        // A declaration that would be written, under a reference that
        // names a row already.
        transition DeclareRowReference {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "seated" { seat_now == WorkDeclaredSeatNow::Seated }
            guard "the_basis_holds" { basis_holds(rests_on_seat_end, earlier_seat) }
            guard "would_be_written" {
                replaces_the_slots_row(
                    self.slot_row,
                    self.row_authority,
                    self.used_rows,
                    slot,
                    authority,
                    slot_seat_ended)
                || (
                    !self.slot_row.contains_key(slot)
                    && !kind_is_full(self.grant_rows, self.succession_rows, self.row_limit, kind)
                )
            }
            guard "a_known_reference" { self.row_slot.contains_key(row) }
            update {}
            to Read
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::RowReference }
        }

        transition DeclareOverNoRecord {
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            guard "not_readable" { self.lifecycle_phase == Phase::NotReadable }
            update {}
            to NotReadable
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::RecordNotReadable }
        }

        transition DeclareOutOfOrder {
            per_phase [Closed, NotRead, Reading, Writing, Unresolved]
            on input Declare { row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat }
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // A withdrawal
        // ------------------------------------------------------------------

        transition WithdrawByACandidate {
            on input Withdraw { slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks_for_no_composition" { self.speaking == WorkDeclaredSpeaking::DoesNotSpeak }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::CandidateLaunch }
        }

        transition WithdrawSpeakingNotRead {
            on input Withdraw { slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaking_not_read" { self.speaking == WorkDeclaredSpeaking::NotRead }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::SpeakingNotRead }
        }

        transition WithdrawRecordsKeepNothing {
            on input Withdraw { slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "records_keep_nothing" { self.keeps_document == false }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::RecordsKeepNothing }
        }

        transition WithdrawNothing {
            on input Withdraw { slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "an_empty_slot" { !self.slot_row.contains_key(slot) }
            update {}
            to Read
            emit NothingToWithdraw
        }

        // The write takes the slot's row out, which leaves the image at
        // once.
        transition WithdrawRow {
            on input Withdraw { slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "the_slot_holds_a_row" { self.slot_row.contains_key(slot) }
            update {
                self.staged_revision = self.revision + 1;
                self.open_withdrawn.insert(self.slot_row.get_cloned(slot).get("value"));
                self.image.remove(self.slot_row.get_cloned(slot).get("value"));
            }
            to Writing
            emit RecordWriteRequested { revision: self.staged_revision, image: self.image }
        }

        transition WithdrawOverNoRecord {
            on input Withdraw { slot }
            guard "not_readable" { self.lifecycle_phase == Phase::NotReadable }
            update {}
            to NotReadable
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::RecordNotReadable }
        }

        transition WithdrawOutOfOrder {
            per_phase [Closed, NotRead, Reading, Writing, Unresolved]
            on input Withdraw { slot }
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // A use
        // A take-over uses a succession row once. The use is a write of the
        // record: the row leaves the image where the write begins and is
        // used where the write is known to have written.
        // ------------------------------------------------------------------

        transition UseByACandidate {
            on input UseRow { row, slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks_for_no_composition" { self.speaking == WorkDeclaredSpeaking::DoesNotSpeak }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::CandidateLaunch }
        }

        transition UseSpeakingNotRead {
            on input UseRow { row, slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaking_not_read" { self.speaking == WorkDeclaredSpeaking::NotRead }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::SpeakingNotRead }
        }

        transition UseRecordsKeepNothing {
            on input UseRow { row, slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "records_keep_nothing" { self.keeps_document == false }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::RecordsKeepNothing }
        }

        // The slot holds no row, or a row of another generation: the
        // generation the use names is gone, or never stood.
        transition UseNoSuchRow {
            on input UseRow { row, slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "not_the_slots_row" { self.slot_row.get_cloned(slot) != Some(row) }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::NoSuchRow }
        }

        transition UseNotASuccession {
            on input UseRow { row, slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "the_slots_row" { self.slot_row.get_cloned(slot) == Some(row) }
            guard "no_succession" { !self.succession_rows.contains(row) }
            update {}
            to Read
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::NotASuccession }
        }

        // The row was used: no second take-over is admitted on it.
        transition UseAlreadyUsed {
            on input UseRow { row, slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "the_slots_row" { self.slot_row.get_cloned(slot) == Some(row) }
            guard "a_succession" { self.succession_rows.contains(row) }
            guard "used" { self.used_rows.contains(row) }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::AlreadyUsed }
        }

        // The release of the row is owed: it is in force for nobody, and no
        // take-over is admitted on it until the release is settled.
        transition UseReleaseOwed {
            on input UseRow { row, slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "the_slots_row" { self.slot_row.get_cloned(slot) == Some(row) }
            guard "a_succession" { self.succession_rows.contains(row) }
            guard "not_used" { !self.used_rows.contains(row) }
            guard "its_release_is_owed" { self.release_owed.contains(row) }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::ReleaseOwed }
        }

        // The write marks the row as used, and the row leaves the image at
        // once.
        transition UseRow {
            on input UseRow { row, slot }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "the_slots_row" { self.slot_row.get_cloned(slot) == Some(row) }
            guard "a_succession" { self.succession_rows.contains(row) }
            guard "not_used" { !self.used_rows.contains(row) }
            guard "no_release_is_owed" { !self.release_owed.contains(row) }
            update {
                self.staged_revision = self.revision + 1;
                self.open_used.insert(row);
                self.image.remove(row);
            }
            to Writing
            emit RecordWriteRequested { revision: self.staged_revision, image: self.image }
        }

        transition UseOverNoRecord {
            on input UseRow { row, slot }
            guard "not_readable" { self.lifecycle_phase == Phase::NotReadable }
            update {}
            to NotReadable
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::RecordNotReadable }
        }

        transition UseOutOfOrder {
            per_phase [Closed, NotRead, Reading, Writing, Unresolved]
            on input UseRow { row, slot }
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // A release with a mob
        // ------------------------------------------------------------------

        transition ReleaseByACandidate {
            on input ReleaseWithMob { mob, ended, ended_incarnation, mob_now, standing_incarnation }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks_for_no_composition" { self.speaking == WorkDeclaredSpeaking::DoesNotSpeak }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::CandidateLaunch }
        }

        transition ReleaseSpeakingNotRead {
            on input ReleaseWithMob { mob, ended, ended_incarnation, mob_now, standing_incarnation }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaking_not_read" { self.speaking == WorkDeclaredSpeaking::NotRead }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::SpeakingNotRead }
        }

        transition ReleaseRecordsKeepNothing {
            on input ReleaseWithMob { mob, ended, ended_incarnation, mob_now, standing_incarnation }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "records_keep_nothing" { self.keeps_document == false }
            update {}
            to Read
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::RecordsKeepNothing }
        }

        // No row leaves with the mob, and none is owed: the record holds no
        // row the release names, or it was read that every such row's own
        // incarnation stands now. A row the release names whose earlier
        // release was owed is settled as kept, and is in the image again.
        transition ReleaseNothing {
            on input ReleaseWithMob { mob, ended, ended_incarnation, mob_now, standing_incarnation }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "no_row_is_released" {
                !a_row_is_released(
                    self.declared_set,
                    self.row_mob,
                    self.row_incarnation,
                    mob,
                    ended,
                    ended_incarnation,
                    mob_now,
                    standing_incarnation)
            }
            guard "no_release_is_owed" {
                mob_now != WorkDeclaredMobNow::NotKnown
                || !a_row_is_named(
                    self.declared_set,
                    self.row_mob,
                    self.row_incarnation,
                    mob,
                    ended,
                    ended_incarnation)
            }
            update {
                for known in self.declared_set {
                    if owed_and_named(
                        self.release_owed,
                        self.row_mob,
                        self.row_incarnation,
                        known,
                        mob,
                        ended,
                        ended_incarnation)
                    {
                        self.release_owed.remove(known);
                    }
                }
                self.image = self.declared_set;
                for owed in self.release_owed {
                    self.image.remove(owed);
                }
                for used in self.used_rows {
                    self.image.remove(used);
                }
            }
            to Read
            emit RowsKept { image: self.image }
        }

        // It could not be read whether a mob stands under the id, and the
        // record holds rows the release names: none leaves the record, the
        // release of each is owed, and each leaves the image at once.
        transition ReleaseOwed {
            on input ReleaseWithMob { mob, ended, ended_incarnation, mob_now, standing_incarnation }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "the_standing_was_not_read" { mob_now == WorkDeclaredMobNow::NotKnown }
            guard "a_row_is_named" {
                a_row_is_named(
                    self.declared_set,
                    self.row_mob,
                    self.row_incarnation,
                    mob,
                    ended,
                    ended_incarnation)
            }
            update {
                for known in self.declared_set {
                    if named_by_release(
                        self.row_mob,
                        self.row_incarnation,
                        known,
                        mob,
                        ended,
                        ended_incarnation)
                    {
                        self.release_owed.insert(known);
                        self.image.remove(known);
                    }
                }
            }
            to Read
            emit ReleaseOwed { image: self.image }
        }

        // The write takes out every row that leaves with the mob, and each
        // leaves the image at once. A row the release names and keeps (its
        // own incarnation stands) whose earlier release was owed is settled
        // as kept.
        transition ReleaseRows {
            on input ReleaseWithMob { mob, ended, ended_incarnation, mob_now, standing_incarnation }
            guard "read" { self.lifecycle_phase == Phase::Read }
            guard "speaks" { self.speaking == WorkDeclaredSpeaking::Speaks }
            guard "keeps_the_document" { self.keeps_document }
            guard "a_row_is_released" {
                a_row_is_released(
                    self.declared_set,
                    self.row_mob,
                    self.row_incarnation,
                    mob,
                    ended,
                    ended_incarnation,
                    mob_now,
                    standing_incarnation)
            }
            update {
                self.staged_revision = self.revision + 1;
                for known in self.declared_set {
                    if released_with_mob(
                        self.row_mob,
                        self.row_incarnation,
                        known,
                        mob,
                        ended,
                        ended_incarnation,
                        mob_now,
                        standing_incarnation)
                    {
                        self.open_withdrawn.insert(known);
                    }
                }
                for known in self.declared_set {
                    if owed_named_and_kept(
                        self.release_owed,
                        self.row_mob,
                        self.row_incarnation,
                        known,
                        mob,
                        ended,
                        ended_incarnation,
                        mob_now,
                        standing_incarnation)
                    {
                        self.release_owed.remove(known);
                    }
                }
                self.image = self.declared_set;
                for gone in self.open_withdrawn {
                    self.image.remove(gone);
                }
                for owed in self.release_owed {
                    self.image.remove(owed);
                }
                for used in self.used_rows {
                    self.image.remove(used);
                }
            }
            to Writing
            emit RecordWriteRequested { revision: self.staged_revision, image: self.image }
        }

        transition ReleaseOverNoRecord {
            on input ReleaseWithMob { mob, ended, ended_incarnation, mob_now, standing_incarnation }
            guard "not_readable" { self.lifecycle_phase == Phase::NotReadable }
            update {}
            to NotReadable
            emit InputRefused { reason: WorkDeclaredRowsLifecycleRefusal::RecordNotReadable }
        }

        transition ReleaseOutOfOrder {
            per_phase [Closed, NotRead, Reading, Writing, Unresolved]
            on input ReleaseWithMob { mob, ended, ended_incarnation, mob_now, standing_incarnation }
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        // ------------------------------------------------------------------
        // The three ends of a write
        // ------------------------------------------------------------------

        // Known to have written: the rows the write takes out leave the
        // record, the row it makes enters it, the row it marks is used, the
        // revision moves, and the image is every row of the record that was
        // not used and whose release is not owed.
        transition WriteWritten {
            on input WriteWritten
            guard "writing" { self.lifecycle_phase == Phase::Writing }
            update {
                for gone in self.open_withdrawn {
                    self.slot_row.remove(self.row_slot.get_cloned(gone).get("value"));
                    self.declared_set.remove(gone);
                    self.grant_rows.remove(gone);
                    self.succession_rows.remove(gone);
                    self.used_rows.remove(gone);
                    self.release_owed.remove(gone);
                    self.row_slot.remove(gone);
                    self.row_kind.remove(gone);
                    self.row_mob.remove(gone);
                    self.row_incarnation.remove(gone);
                    self.row_authority.remove(gone);
                    self.row_generation.remove(gone);
                }
                for made in self.open_declared {
                    self.declared_set.insert(made);
                    if self.row_kind.get_copied(made) == Some(WorkDeclaredRowKind::Grant) {
                        self.grant_rows.insert(made);
                    }
                    if self.row_kind.get_copied(made) == Some(WorkDeclaredRowKind::Succession) {
                        self.succession_rows.insert(made);
                    }
                    self.slot_row.insert(self.row_slot.get_cloned(made).get("value"), made);
                }
                for spent in self.open_used {
                    self.used_rows.insert(spent);
                }
                self.revision = self.staged_revision;
                self.highest_revision = self.staged_revision;
                self.staged_revision = 0;
                self.open_declared = EmptySet;
                self.open_withdrawn = EmptySet;
                self.open_used = EmptySet;
                self.image = self.declared_set;
                for owed in self.release_owed {
                    self.image.remove(owed);
                }
                for used in self.used_rows {
                    self.image.remove(used);
                }
            }
            to Read
            emit WriteLanded { revision: self.revision, image: self.image }
        }

        transition WriteWrittenOutOfOrder {
            per_phase [Closed, NotRead, Reading, Read, NotReadable, Unresolved]
            on input WriteWritten
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        // Known not to have written: the row the write would have made is
        // dropped, the rows it would have taken out stand, the row it would
        // have marked is not used, and the image is as before the change.
        transition WriteNotWritten {
            on input WriteNotWritten
            guard "writing" { self.lifecycle_phase == Phase::Writing }
            update {
                for made in self.open_declared {
                    self.row_slot.remove(made);
                    self.row_kind.remove(made);
                    self.row_mob.remove(made);
                    self.row_incarnation.remove(made);
                    self.row_authority.remove(made);
                    self.row_generation.remove(made);
                }
                self.staged_revision = 0;
                self.open_declared = EmptySet;
                self.open_withdrawn = EmptySet;
                self.open_used = EmptySet;
                self.image = self.declared_set;
                for owed in self.release_owed {
                    self.image.remove(owed);
                }
                for used in self.used_rows {
                    self.image.remove(used);
                }
            }
            to Read
            emit WriteDidNotLand { image: self.image }
        }

        transition WriteNotWrittenOutOfOrder {
            per_phase [Closed, NotRead, Reading, Read, NotReadable, Unresolved]
            on input WriteNotWritten
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }

        // The write's own call did not say whether it committed: its rows
        // stay open, the image stays without the rows it takes out or marks
        // and without the row it makes, and nothing but a read is taken
        // next.
        transition WriteOutcomeNotKnown {
            on input WriteOutcomeNotKnown
            guard "writing" { self.lifecycle_phase == Phase::Writing }
            update {}
            to Unresolved
            emit WriteLeftOpen { image: self.image }
        }

        transition WriteOutcomeNotKnownOutOfOrder {
            per_phase [Closed, NotRead, Reading, Read, NotReadable, Unresolved]
            on input WriteOutcomeNotKnown
            update {}
            to Closed
            emit InputInvalid { reason: WorkDeclaredRowsLifecycleInvalid::OutOfOrder }
        }
    }
}

// Pure reads use the same generated operators as the joint check. They
// borrow caller observations, never a copy of the host's record.
impl WorkRowObservation {
    pub fn read(&self) -> WorkRowRead {
        WorkDeclaredRowsLifecycleMachineAuthority::work_row_read(
            &self.speaks,
            &self.seated,
            &self.same_seat,
            &self.other_incarnation,
            &self.ended,
            &self.end_unknown,
            &self.place,
        )
    }
}

pub fn grants_conflict(
    restricted: bool,
    other_restricted: bool,
    same_name: bool,
    same_holder: bool,
    same_work: bool,
    overlap: bool,
) -> bool {
    WorkDeclaredRowsLifecycleMachineAuthority::work_grants_conflict(
        &restricted,
        &other_restricted,
        &same_name,
        &same_holder,
        &same_work,
        &overlap,
    )
}

impl WorkRowRead {
    pub fn grant(self, conflict: bool, deadline_reached: bool) -> Self {
        WorkDeclaredRowsLifecycleMachineAuthority::work_grant_read(
            &self,
            &conflict,
            &deadline_reached,
        )
    }

    pub fn choice(self, kind: WorkDeclaredRowKind, prior_unknown: bool) -> WorkRowChoice {
        WorkDeclaredRowsLifecycleMachineAuthority::work_row_choice(&kind, &prior_unknown, &self)
    }

    pub fn confirms_use(self, observed: u64, requested: u64) -> bool {
        WorkDeclaredRowsLifecycleMachineAuthority::work_used_generation(
            &self, &observed, &requested,
        )
    }
}
