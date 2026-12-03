//! The continuity witness of one attention weighing ledger.
//!
//! The weighing ledger lives inside a root that can be put back from an
//! older copy. Its host keeps a small witness outside that root: which
//! ledger it is, its epoch, how many starts it committed, how many
//! resolutions, how far resolutions were announced, and at most one start
//! that was announced and is not yet known recorded. This machine owns the
//! witness's whole life: when it is seated, what a reading settles, what an
//! announcement or a commit changes, and when the witness unseats itself for
//! good. The file that persists the witness is a shell: it stores exactly
//! this machine's state and asks it for every decision.
//!
//! Separate from `WorkAttentionLifecycleMachine` on purpose. That machine is
//! one binding's; this one is one store's, and it does not say whether
//! continuity is carried: it answers what the witness holds, and the
//! attention machine compares that with the ledger's own values
//! (`ObserveAttentionContinuity`) in the same transaction.
//!
//! Two things this machine cannot own. A file that is torn, unreadable or of
//! an unknown version holds no state to recover, so nothing can be asked of
//! the machine about it: the shell answers that such a witness names
//! nothing and writes nothing over it. And the mechanics of persistence (the
//! write by rename with its syncs and its read back, the one-holder lock,
//! the check that the witness directory is outside the restored root) are
//! how a state is kept, not what it becomes.
//!
//! One design this machine does not hold. A kill between a resolution's
//! announcement and the ledger's commit closes the whole ledger: the witness
//! keeps one high-water count of announced resolutions and no name of the
//! record a resolution ends, so an announced resolution the ledger does not
//! hold unseats the witness. A protocol in which each announcement names its
//! record, and the witness keeps evidence of its own that the continuity of
//! every other record is unaffected, is a possible later design. It is not
//! here, because in the window where that kill and a root put back cannot be
//! told apart nothing may be relied on for any record, and narrowing the
//! loss to one record needs exactly the evidence this witness does not keep.

use meerkat_machine_dsl::machine;

/// The identity a ledger was created with, as its head holds it.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct AttentionLedgerIdentity(pub String);

/// The binding of one attempt to start a turn, as the ledger keys its row.
/// The shell extracts it from the attempt (realm, namespace, binding); the
/// machine only compares it.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct AttentionAttemptBinding(pub String);

/// What a reading did with the start that was announced and not yet known
/// recorded.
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
pub enum AttentionWitnessStartSettlement {
    /// The witness is not seated, is of another ledger or of another epoch
    /// of this one: nothing of it is settled against this ledger.
    #[default]
    NotRead,
    /// No start is pending.
    NothingPending,
    /// The ledger holds the start's record, one start ahead of the witness:
    /// the witness counts it.
    RolledForward,
    /// The ledger holds no record of the start and counts what the witness
    /// counts: the announcement is removed.
    RolledBack,
    /// Neither: the announcement stays.
    Left,
}

/// What the witness is to a ledger that asks.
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
pub enum AttentionWitnessCondition {
    /// No witness was ever written.
    #[default]
    Absent,
    /// The witness read a ledger that does not hold exactly its counts and
    /// names nothing until a declared restore seats it again.
    Unseated,
    /// The witness is seated on another ledger.
    OtherLedger,
    /// The witness is seated on this ledger. Its epoch and counts are its
    /// state; whether they carry the ledger is not this machine's to say.
    Names,
    /// The witness is seated on this ledger and has announced a resolution
    /// it has not counted. Only a description answers this: nothing is
    /// named until a reading has settled the announcement, because the
    /// counts as they stand may be level with a ledger that the reading
    /// unseats the witness for.
    AnnouncementOutstanding,
}

machine! {
    machine WorkAttentionContinuityWitnessMachine {
        version: 1,
        rust: "self" / "catalog::dsl::work_attention_continuity_witness",

        state {
            lifecycle_phase: WorkAttentionContinuityWitnessPhase,
            // The ledger the witness is seated on.
            store_identity: Option<AttentionLedgerIdentity>,
            epoch: u64,
            // The starts the witness counts as committed.
            starts: u64,
            // The resolutions it counts, and how far resolutions were
            // announced: at least the count.
            resolutions: u64,
            resolutions_intended: u64,
            // The one start that was announced and is not yet known
            // recorded: its binding, and the count it brings that binding
            // to (0 when no start is pending).
            pending_start: Option<AttentionAttemptBinding>,
            pending_start_count: u64,
        }

        init(Absent) {
            store_identity = None,
            epoch = 0,
            starts = 0,
            resolutions = 0,
            resolutions_intended = 0,
            pending_start = None,
            pending_start_count = 0,
        }

        // An unseated witness is seated again by a declared restore.
        terminal []

        phase WorkAttentionContinuityWitnessPhase {
            Absent,
            Seated,
            Unseated,
        }

        input WorkAttentionContinuityWitnessInput {
            // The first half of a ledger's creation. `store_identity` is the
            // identity the creation is about to commit, `None` when it
            // names no store.
            Enroll { store_identity: Option<AttentionLedgerIdentity> },
            // The declared restore, after it raised the ledger's epoch: the
            // ledger's head as it stands.
            Reseat {
                store_identity: Option<AttentionLedgerIdentity>,
                epoch: u64,
                starts: u64,
                resolutions: u64,
            },
            // A reading, first step. All values are raw readings of the
            // ledger in the reading's own transaction: its head, and of the
            // row of the pending start's own binding whether there is one
            // (`row_known`) and the starts it counts.
            SettleStart {
                ledger_identity: Option<AttentionLedgerIdentity>,
                ledger_epoch: u64,
                ledger_starts: u64,
                row_known: bool,
                row_starts: u64,
            },
            // A reading, second step: the ledger's head again.
            Observe {
                ledger_identity: Option<AttentionLedgerIdentity>,
                ledger_epoch: u64,
                ledger_starts: u64,
                ledger_resolutions: u64,
            },
            // What the witness is to this ledger, as it stands. It settles
            // nothing and changes nothing.
            Describe { ledger_identity: Option<AttentionLedgerIdentity> },
            // The brackets of a start. `attempt_count` is the count the
            // start brings its binding to, `ledger_starts_after` the
            // ledger's count of committed starts once it has committed.
            IntendStart {
                binding: AttentionAttemptBinding,
                attempt_count: u64,
                ledger_starts_after: u64,
            },
            StartCommitted {
                binding: AttentionAttemptBinding,
                attempt_count: u64,
                ledger_starts_after: u64,
            },
            StartNotCommitted { binding: AttentionAttemptBinding, attempt_count: u64 },
            // The brackets of a resolution. `ledger_resolutions_after` is
            // the ledger's count of committed resolutions once it has
            // committed this one.
            IntendResolution { ledger_resolutions_after: u64 },
            ResolutionCommitted { ledger_resolutions_after: u64 },
            ResolutionNotCommitted { ledger_resolutions_after: u64 },
        }

        effect WorkAttentionContinuityWitnessEffect {
            Enrolled,
            Reseated,
            StartSettled { settlement: Enum<AttentionWitnessStartSettlement> },
            WitnessObserved { condition: Enum<AttentionWitnessCondition> },
            StartAnnounced,
            // The announced start is one the witness already counts: the
            // ledger is behind it. The witness is unseated and the start is
            // refused.
            StartRefusedAsPutBack,
            StartCounted,
            StartAlreadyCounted,
            StartWithdrawn,
            StartNothingToWithdraw,
            ResolutionAnnounced,
            // The announced resolution is one the witness already holds
            // announced: the ledger is behind it. The witness is unseated
            // and the resolution is refused.
            ResolutionRefusedAsPutBack,
            ResolutionCounted,
            ResolutionAlreadyCounted,
            // The committed resolution is above what the witness ever heard
            // announced: a mismatch. The witness is unseated and the call
            // is refused.
            ResolutionRefusedAsNeverAnnounced,
            ResolutionWithdrawn,
            ResolutionNothingToWithdraw,
            // The witness names nothing, durably: there is no continuity
            // left to protect and nothing is kept of the call.
            ResolutionPassedBy,
        }

        // A witness nothing was ever started, resolved or announced under,
        // in the epoch a ledger is created in: a creation that was cut
        // before it committed, or a ledger nothing ever started on.
        helper witness_at_zero(
            epoch: u64,
            starts: u64,
            resolutions_intended: u64,
            pending_start_count: u64
        ) -> bool {
            if epoch == 1 {
                starts == 0 && resolutions_intended == 0 && pending_start_count == 0
            } else {
                false
            }
        }

        // The ledger holds the record of the pending start: the row of that
        // start's own binding counts exactly it, and the ledger is one
        // start ahead of the witness. Only a kill between the ledger's
        // commit and the witness's leaves this; a root that was put back is
        // older and cannot hold the record.
        helper pending_start_is_recorded(
            row_known: bool,
            row_starts: u64,
            pending_start_count: u64,
            starts: u64,
            ledger_starts: u64
        ) -> bool {
            if row_known == true {
                row_starts == pending_start_count && starts + 1 == ledger_starts
            } else {
                false
            }
        }

        // The ledger holds no record of the pending start and counts what
        // the witness counts: a kill before the ledger's commit, or a kill
        // after it followed by a root put back to before the record. The
        // two cannot be told apart, and need not be: nothing is handed over
        // before the witness's commit, so the turn never ran.
        helper pending_start_is_not_recorded(
            row_known: bool,
            row_starts: u64,
            pending_start_count: u64,
            starts: u64,
            ledger_starts: u64
        ) -> bool {
            if starts == ledger_starts {
                row_known == false || row_starts < pending_start_count
            } else {
                false
            }
        }

        invariant absent_holds_nothing {
            self.lifecycle_phase != Phase::Absent
                || (self.store_identity == None
                    && self.epoch == 0
                    && self.starts == 0
                    && self.resolutions == 0
                    && self.resolutions_intended == 0
                    && self.pending_start == None
                    && self.pending_start_count == 0)
        }

        invariant written_witness_names_a_ledger {
            self.lifecycle_phase == Phase::Absent || self.store_identity != None
        }

        invariant announced_resolutions_cover_the_counted {
            self.resolutions <= self.resolutions_intended
        }

        invariant pending_start_names_a_start {
            (self.pending_start == None && self.pending_start_count == 0)
                || (self.pending_start != None && self.pending_start_count > 0)
        }

        disposition Enrolled => local seam SurfaceResultAlignment,
        disposition Reseated => local seam SurfaceResultAlignment,
        disposition StartSettled => local seam SurfaceResultAlignment,
        disposition WitnessObserved => local seam SurfaceResultAlignment,
        disposition StartAnnounced => local seam SurfaceResultAlignment,
        disposition StartRefusedAsPutBack => local seam SurfaceResultAlignment,
        disposition StartCounted => local seam SurfaceResultAlignment,
        disposition StartAlreadyCounted => local seam SurfaceResultAlignment,
        disposition StartWithdrawn => local seam SurfaceResultAlignment,
        disposition StartNothingToWithdraw => local seam SurfaceResultAlignment,
        disposition ResolutionAnnounced => local seam SurfaceResultAlignment,
        disposition ResolutionRefusedAsPutBack => local seam SurfaceResultAlignment,
        disposition ResolutionCounted => local seam SurfaceResultAlignment,
        disposition ResolutionRefusedAsNeverAnnounced => local seam SurfaceResultAlignment,
        disposition ResolutionAlreadyCounted => local seam SurfaceResultAlignment,
        disposition ResolutionWithdrawn => local seam SurfaceResultAlignment,
        disposition ResolutionNothingToWithdraw => local seam SurfaceResultAlignment,
        disposition ResolutionPassedBy => local seam SurfaceResultAlignment,

        // ---- how a witness comes to be -------------------------------------
        //
        // Two ways and no third: the ledger's own creation enrolls it, and
        // the declared restore seats it. An enrollment is refused (no arm)
        // for an identity that names no store, over a witness that holds a
        // start, a resolution, an announcement or a later epoch, and over an
        // unseated one: that is the witness of a ledger that was in use.

        transition EnrollNew {
            on input Enroll { store_identity }
            guard "no_witness_yet" { self.lifecycle_phase == Phase::Absent }
            guard "names_a_store" { store_identity != None }
            update {
                self.store_identity = store_identity;
                self.epoch = 1;
            }
            to Seated
            emit Enrolled
        }

        transition EnrollOverACutCreation {
            on input Enroll { store_identity }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "names_a_store" { store_identity != None }
            guard "nothing_ever_happened_under_it" {
                witness_at_zero(
                    self.epoch,
                    self.starts,
                    self.resolutions_intended,
                    self.pending_start_count
                )
            }
            update {
                self.store_identity = store_identity;
            }
            to Seated
            emit Enrolled
        }

        // The operator's statement that this ledger is the current one:
        // whatever the witness held, it now holds the ledger's head.
        transition ReseatWhereNoWitnessWas {
            on input Reseat { store_identity, epoch, starts, resolutions }
            guard "no_witness_yet" { self.lifecycle_phase == Phase::Absent }
            guard "names_a_store" { store_identity != None }
            update {
                self.store_identity = store_identity;
                self.epoch = epoch;
                self.starts = starts;
                self.resolutions = resolutions;
                self.resolutions_intended = resolutions;
                self.pending_start = None;
                self.pending_start_count = 0;
            }
            to Seated
            emit Reseated
        }

        transition ReseatASeatedWitness {
            on input Reseat { store_identity, epoch, starts, resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "names_a_store" { store_identity != None }
            update {
                self.store_identity = store_identity;
                self.epoch = epoch;
                self.starts = starts;
                self.resolutions = resolutions;
                self.resolutions_intended = resolutions;
                self.pending_start = None;
                self.pending_start_count = 0;
            }
            to Seated
            emit Reseated
        }

        transition ReseatAnUnseatedWitness {
            on input Reseat { store_identity, epoch, starts, resolutions }
            guard "unseated" { self.lifecycle_phase == Phase::Unseated }
            guard "names_a_store" { store_identity != None }
            update {
                self.store_identity = store_identity;
                self.epoch = epoch;
                self.starts = starts;
                self.resolutions = resolutions;
                self.resolutions_intended = resolutions;
                self.pending_start = None;
                self.pending_start_count = 0;
            }
            to Seated
            emit Reseated
        }

        // ---- a reading, first step: the pending start -----------------------
        //
        // Only a witness seated on this ledger, in its epoch, settles
        // anything. The row that decides is the row of the pending start's
        // own binding, so one binding's record never stands in for
        // another's missing one.

        transition SettleStartRolledForward {
            on input SettleStart { ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "a_start_is_pending" { self.pending_start != None }
            guard "the_ledger_holds_its_record" {
                pending_start_is_recorded(
                    row_known,
                    row_starts,
                    self.pending_start_count,
                    self.starts,
                    ledger_starts
                )
            }
            update {
                self.starts = ledger_starts;
                self.pending_start = None;
                self.pending_start_count = 0;
            }
            to Seated
            emit StartSettled { settlement: AttentionWitnessStartSettlement::RolledForward }
        }

        transition SettleStartRolledBack {
            on input SettleStart { ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "a_start_is_pending" { self.pending_start != None }
            guard "the_ledger_does_not_hold_its_record_one_ahead" {
                pending_start_is_recorded(
                    row_known,
                    row_starts,
                    self.pending_start_count,
                    self.starts,
                    ledger_starts
                ) == false
            }
            guard "the_ledger_holds_no_record_and_counts_level" {
                pending_start_is_not_recorded(
                    row_known,
                    row_starts,
                    self.pending_start_count,
                    self.starts,
                    ledger_starts
                )
            }
            update {
                self.pending_start = None;
                self.pending_start_count = 0;
            }
            to Seated
            emit StartSettled { settlement: AttentionWitnessStartSettlement::RolledBack }
        }

        transition SettleStartLeft {
            on input SettleStart { ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "a_start_is_pending" { self.pending_start != None }
            guard "the_ledger_does_not_hold_its_record_one_ahead" {
                pending_start_is_recorded(
                    row_known,
                    row_starts,
                    self.pending_start_count,
                    self.starts,
                    ledger_starts
                ) == false
            }
            guard "nor_is_it_level_without_the_record" {
                pending_start_is_not_recorded(
                    row_known,
                    row_starts,
                    self.pending_start_count,
                    self.starts,
                    ledger_starts
                ) == false
            }
            update {}
            to Seated
            emit StartSettled { settlement: AttentionWitnessStartSettlement::Left }
        }

        transition SettleStartNothingPending {
            on input SettleStart { ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "no_start_is_pending" { self.pending_start == None }
            update {}
            to Seated
            emit StartSettled { settlement: AttentionWitnessStartSettlement::NothingPending }
        }

        // Nothing is settled across epochs.
        transition SettleStartAnotherEpoch {
            on input SettleStart { ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "another_epoch" { self.epoch != ledger_epoch }
            update {}
            to Seated
            emit StartSettled { settlement: AttentionWitnessStartSettlement::NotRead }
        }

        transition SettleStartAnotherLedger {
            on input SettleStart { ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "another_ledger" { self.store_identity != ledger_identity }
            update {}
            to Seated
            emit StartSettled { settlement: AttentionWitnessStartSettlement::NotRead }
        }

        transition SettleStartNotSeated {
            per_phase [Absent, Unseated]
            on input SettleStart { ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts }
            update {}
            to Absent
            emit StartSettled { settlement: AttentionWitnessStartSettlement::NotRead }
        }

        // ---- a reading, second step: the counts ------------------------------
        //
        // The ledger holds exactly the resolutions that were announced and
        // exactly the starts the witness counts, and no start is left
        // pending: the witness counts the ledger's resolutions (the roll
        // forward of an announced one). Anything else unseats the witness,
        // durably: fewer resolutions than were announced, more than were
        // ever announced, fewer starts than the witness counts, more
        // starts than it counts once the pending start was settled, or
        // level counts with a start the settling left pending. An
        // announced resolution the ledger does not hold is
        // either a kill before the ledger's commit or a kill after it
        // followed by a root put back; the two cannot be told apart and the
        // second leaves a record at "started" for a turn that ended, so
        // both end closed. And without unseating, acts that continuity does
        // not gate could bring the ledger's counts level again on a history
        // that was rolled back.

        transition ObserveCountsTheLedger {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "the_ledger_holds_exactly_what_was_announced" {
                self.resolutions_intended == ledger_resolutions
            }
            guard "the_ledger_holds_exactly_the_counted_starts" { self.starts == ledger_starts }
            guard "no_start_is_left_pending" { self.pending_start == None }
            update {
                self.resolutions = ledger_resolutions;
            }
            to Seated
            emit WitnessObserved { condition: AttentionWitnessCondition::Names }
        }

        // The counts are level and a start is still pending: the settling
        // one step before left it, because the row of its binding holds its
        // count or more while the ledger counts no start more than the
        // witness. No history of this witness and this ledger has that
        // pair either. The witness unseats itself with the start it could
        // not settle; seated, it would refuse every later start and still
        // name the ledger for a resolution.
        transition ObserveUnseatsOnAStartLeftPending {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "the_ledger_holds_exactly_what_was_announced" {
                self.resolutions_intended == ledger_resolutions
            }
            guard "the_ledger_holds_exactly_the_counted_starts" { self.starts == ledger_starts }
            guard "a_start_is_left_pending" { self.pending_start != None }
            update {
                self.resolutions = ledger_resolutions;
            }
            to Unseated
            emit WitnessObserved { condition: AttentionWitnessCondition::Unseated }
        }

        transition ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "the_ledger_lacks_an_announced_resolution" {
                ledger_resolutions < self.resolutions_intended
            }
            update {}
            to Unseated
            emit WitnessObserved { condition: AttentionWitnessCondition::Unseated }
        }

        // The ledger counts MORE resolutions than the witness ever heard
        // announced. Every resolution is announced before the ledger writes
        // it, a re-seat sets the announced count to the ledger's and an
        // enrollment starts both at zero, so no history of this witness and
        // this ledger has the ledger ahead: the witness is older than the
        // ledger, or the ledger is of another lineage. A mismatch never
        // carries: the witness unseats itself, and keeps its counts as the
        // evidence.
        transition ObserveUnseatsOnAResolutionNeverAnnounced {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "the_ledger_counts_a_resolution_never_announced" {
                self.resolutions_intended < ledger_resolutions
            }
            update {}
            to Unseated
            emit WitnessObserved { condition: AttentionWitnessCondition::Unseated }
        }

        transition ObserveUnseatsOnStartsTheLedgerLacks {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "the_ledger_holds_exactly_what_was_announced" {
                self.resolutions_intended == ledger_resolutions
            }
            guard "the_ledger_lacks_counted_starts" { ledger_starts < self.starts }
            update {
                self.resolutions = ledger_resolutions;
            }
            to Unseated
            emit WitnessObserved { condition: AttentionWitnessCondition::Unseated }
        }

        // The ledger counts MORE starts than the witness, after the pending
        // start was settled (a start the ledger committed and the witness
        // had not counted yet was rolled forward one step before). Every
        // start is announced before the ledger writes it, a re-seat takes
        // the ledger's count and an enrollment starts at zero, so no
        // history of this witness and this ledger leaves the ledger ahead
        // here: the witness is older than the ledger, or the ledger is of
        // another lineage. The witness unseats itself and keeps its count
        // of starts (the resolutions the ledger holds were announced, and
        // are counted, as in the arm above).
        // Staying seated would let a root that is later put back to the
        // witness's own counts read level with no declared restore.
        transition ObserveUnseatsOnAStartNeverCounted {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "this_epoch" { self.epoch == ledger_epoch }
            guard "the_ledger_holds_exactly_what_was_announced" {
                self.resolutions_intended == ledger_resolutions
            }
            guard "the_ledger_counts_a_start_never_counted" { self.starts < ledger_starts }
            update {
                self.resolutions = ledger_resolutions;
            }
            to Unseated
            emit WitnessObserved { condition: AttentionWitnessCondition::Unseated }
        }

        // Another epoch of this ledger: the witness is reported as it
        // stands. Nothing is counted or unseated across epochs.
        transition ObserveAnotherEpoch {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "another_epoch" { self.epoch != ledger_epoch }
            update {}
            to Seated
            emit WitnessObserved { condition: AttentionWitnessCondition::Names }
        }

        transition ObserveAnotherLedger {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "another_ledger" { self.store_identity != ledger_identity }
            update {}
            to Seated
            emit WitnessObserved { condition: AttentionWitnessCondition::OtherLedger }
        }

        transition ObserveUnseated {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "unseated" { self.lifecycle_phase == Phase::Unseated }
            update {}
            to Unseated
            emit WitnessObserved { condition: AttentionWitnessCondition::Unseated }
        }

        transition ObserveAbsent {
            on input Observe { ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions }
            guard "no_witness" { self.lifecycle_phase == Phase::Absent }
            update {}
            to Absent
            emit WitnessObserved { condition: AttentionWitnessCondition::Absent }
        }

        // ---- what the witness is, as it stands -------------------------------
        //
        // A description changes nothing and settles nothing. It names the
        // ledger only while no announced resolution is outstanding: after a
        // kill between a resolution's announcement and the ledger's commit
        // the counts as they stand are level with the ledger, and the next
        // reading unseats the witness. A reader that took the description
        // for the reading would call that pair carried.

        transition DescribeNames {
            on input Describe { ledger_identity }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "no_announcement_is_outstanding" {
                self.resolutions_intended == self.resolutions
            }
            update {}
            to Seated
            emit WitnessObserved { condition: AttentionWitnessCondition::Names }
        }

        transition DescribeAnAnnouncementOutstanding {
            on input Describe { ledger_identity }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            guard "an_announcement_is_outstanding" {
                self.resolutions < self.resolutions_intended
            }
            update {}
            to Seated
            emit WitnessObserved { condition: AttentionWitnessCondition::AnnouncementOutstanding }
        }

        transition DescribeAnotherLedger {
            per_phase [Seated, Unseated]
            on input Describe { ledger_identity }
            guard "another_ledger" { self.store_identity != ledger_identity }
            update {}
            to Seated
            emit WitnessObserved { condition: AttentionWitnessCondition::OtherLedger }
        }

        transition DescribeUnseated {
            on input Describe { ledger_identity }
            guard "unseated" { self.lifecycle_phase == Phase::Unseated }
            guard "this_ledger" { self.store_identity == ledger_identity }
            update {}
            to Unseated
            emit WitnessObserved { condition: AttentionWitnessCondition::Unseated }
        }

        transition DescribeAbsent {
            on input Describe { ledger_identity }
            guard "no_witness" { self.lifecycle_phase == Phase::Absent }
            update {}
            to Absent
            emit WitnessObserved { condition: AttentionWitnessCondition::Absent }
        }

        // ---- the brackets of a start ------------------------------------------
        //
        // An announcement is always above what the witness holds: the
        // ledger counts on from where the witness is. One that is not comes
        // from a ledger that is behind the witness and is itself the proof
        // that the root was put back. Every other announcement that is not
        // the next start (one further ahead, one made while another is
        // pending, one that names no start, one to a witness that is not
        // seated) is refused and changes nothing: it has no arm.

        transition IntendStartAnnounced {
            on input IntendStart { binding, attempt_count, ledger_starts_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "above_the_counted_starts" { self.starts < ledger_starts_after }
            guard "no_start_is_pending" { self.pending_start == None }
            guard "names_a_start" { attempt_count > 0 }
            guard "is_the_next_start" { self.starts + 1 == ledger_starts_after }
            update {
                self.pending_start = Some(binding);
                self.pending_start_count = attempt_count;
            }
            to Seated
            emit StartAnnounced
        }

        transition IntendStartPutBack {
            on input IntendStart { binding, attempt_count, ledger_starts_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "at_or_below_the_counted_starts" { ledger_starts_after <= self.starts }
            update {}
            to Unseated
            emit StartRefusedAsPutBack
        }

        // The ledger committed the start. A start that a reading already
        // rolled forward has no announcement left and is counted: the count
        // says so, whatever is pending by then.
        transition StartCommittedCounted {
            on input StartCommitted { binding, attempt_count, ledger_starts_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "is_the_pending_start" { self.pending_start == Some(binding) }
            guard "at_its_count" { self.pending_start_count == attempt_count }
            guard "is_the_next_start" { self.starts + 1 == ledger_starts_after }
            update {
                self.starts = ledger_starts_after;
                self.pending_start = None;
                self.pending_start_count = 0;
            }
            to Seated
            emit StartCounted
        }

        transition StartCommittedAlreadyCounted {
            on input StartCommitted { binding, attempt_count, ledger_starts_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "is_not_the_pending_start" {
                self.pending_start != Some(binding) || self.pending_start_count != attempt_count
            }
            guard "the_witness_counts_it" { ledger_starts_after <= self.starts }
            update {}
            to Seated
            emit StartAlreadyCounted
        }

        // The transaction did not commit: its own announcement is removed.
        transition StartNotCommittedWithdrawn {
            on input StartNotCommitted { binding, attempt_count }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "is_the_pending_start" { self.pending_start == Some(binding) }
            guard "at_its_count" { self.pending_start_count == attempt_count }
            update {
                self.pending_start = None;
                self.pending_start_count = 0;
            }
            to Seated
            emit StartWithdrawn
        }

        transition StartNotCommittedNothingToWithdraw {
            on input StartNotCommitted { binding, attempt_count }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "is_not_the_pending_start" {
                self.pending_start != Some(binding) || self.pending_start_count != attempt_count
            }
            update {}
            to Seated
            emit StartNothingToWithdraw
        }

        // ---- the brackets of a resolution --------------------------------------
        //
        // Several resolutions may be announced before their counts arrive,
        // so the announcement is one high-water number beside the count. A
        // witness that names nothing, durably, is passed by: there is no
        // continuity left to protect there.

        transition IntendResolutionAnnounced {
            on input IntendResolution { ledger_resolutions_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "above_what_is_announced" {
                self.resolutions_intended < ledger_resolutions_after
            }
            update {
                self.resolutions_intended = ledger_resolutions_after;
            }
            to Seated
            emit ResolutionAnnounced
        }

        transition IntendResolutionPutBack {
            on input IntendResolution { ledger_resolutions_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "at_or_below_what_is_announced" {
                ledger_resolutions_after <= self.resolutions_intended
            }
            update {}
            to Unseated
            emit ResolutionRefusedAsPutBack
        }

        transition IntendResolutionPassedBy {
            per_phase [Absent, Unseated]
            on input IntendResolution { ledger_resolutions_after }
            update {}
            to Absent
            emit ResolutionPassedBy
        }

        // The ledger committed the resolution: the witness's count becomes
        // the larger of its own and the ledger's, within what was
        // announced. Calls may arrive out of order; a lower one changes
        // nothing. A count above what was announced was never announced:
        // the same mismatch a reading finds in a ledger that counts more
        // resolutions than were announced. It is refused, and the witness
        // unseats itself and keeps its counts.
        transition ResolutionCommittedCounted {
            on input ResolutionCommitted { ledger_resolutions_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "above_the_counted" { self.resolutions < ledger_resolutions_after }
            guard "within_what_was_announced" {
                ledger_resolutions_after <= self.resolutions_intended
            }
            update {
                self.resolutions = ledger_resolutions_after;
            }
            to Seated
            emit ResolutionCounted
        }

        transition ResolutionCommittedRefusedAsNeverAnnounced {
            on input ResolutionCommitted { ledger_resolutions_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "above_the_counted" { self.resolutions < ledger_resolutions_after }
            guard "beyond_what_was_announced" {
                self.resolutions_intended < ledger_resolutions_after
            }
            update {}
            to Unseated
            emit ResolutionRefusedAsNeverAnnounced
        }

        transition ResolutionCommittedAlreadyCounted {
            on input ResolutionCommitted { ledger_resolutions_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "at_or_below_the_counted" { ledger_resolutions_after <= self.resolutions }
            update {}
            to Seated
            emit ResolutionAlreadyCounted
        }

        transition ResolutionCommittedPassedBy {
            per_phase [Absent, Unseated]
            on input ResolutionCommitted { ledger_resolutions_after }
            update {}
            to Absent
            emit ResolutionPassedBy
        }

        // The resolution's transaction did not commit: only the newest
        // announcement is withdrawn, and never one the witness counts.
        transition ResolutionNotCommittedWithdrawn {
            on input ResolutionNotCommitted { ledger_resolutions_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "is_the_newest_announcement" {
                self.resolutions_intended == ledger_resolutions_after
            }
            guard "is_not_counted" { self.resolutions < ledger_resolutions_after }
            update {
                self.resolutions_intended = ledger_resolutions_after - 1;
            }
            to Seated
            emit ResolutionWithdrawn
        }

        transition ResolutionNotCommittedNothingToWithdraw {
            on input ResolutionNotCommitted { ledger_resolutions_after }
            guard "seated" { self.lifecycle_phase == Phase::Seated }
            guard "is_not_the_newest_announcement_or_is_counted" {
                self.resolutions_intended != ledger_resolutions_after
                    || ledger_resolutions_after <= self.resolutions
            }
            update {}
            to Seated
            emit ResolutionNothingToWithdraw
        }

        transition ResolutionNotCommittedPassedBy {
            per_phase [Absent, Unseated]
            on input ResolutionNotCommitted { ledger_resolutions_after }
            update {}
            to Absent
            emit ResolutionPassedBy
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkAttentionContinuityWitnessMachineStateWire {
    lifecycle_phase: WorkAttentionContinuityWitnessPhase,
    store_identity: Option<AttentionLedgerIdentity>,
    epoch: u64,
    starts: u64,
    resolutions: u64,
    resolutions_intended: u64,
    pending_start: Option<AttentionAttemptBinding>,
    pending_start_count: u64,
}

impl serde::Serialize for WorkAttentionContinuityWitnessMachineState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        WorkAttentionContinuityWitnessMachineStateWire {
            lifecycle_phase: self.lifecycle_phase,
            store_identity: self.store_identity.clone(),
            epoch: self.epoch,
            starts: self.starts,
            resolutions: self.resolutions,
            resolutions_intended: self.resolutions_intended,
            pending_start: self.pending_start.clone(),
            pending_start_count: self.pending_start_count,
        }
        .serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for WorkAttentionContinuityWitnessMachineState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        WorkAttentionContinuityWitnessMachineStateWire::deserialize(deserializer).map(|wire| Self {
            lifecycle_phase: wire.lifecycle_phase,
            store_identity: wire.store_identity,
            epoch: wire.epoch,
            starts: wire.starts,
            resolutions: wire.resolutions,
            resolutions_intended: wire.resolutions_intended,
            pending_start: wire.pending_start,
            pending_start_count: wire.pending_start_count,
        })
    }
}

impl serde::Serialize for WorkAttentionContinuityWitnessPhase {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(match self {
            Self::Absent => "absent",
            Self::Seated => "seated",
            Self::Unseated => "unseated",
        })
    }
}

impl<'de> serde::Deserialize<'de> for WorkAttentionContinuityWitnessPhase {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        match value.as_str() {
            "absent" => Ok(Self::Absent),
            "seated" => Ok(Self::Seated),
            "unseated" => Ok(Self::Unseated),
            other => Err(serde::de::Error::custom(format!(
                "invalid WorkAttentionContinuityWitnessPhase `{other}`"
            ))),
        }
    }
}
