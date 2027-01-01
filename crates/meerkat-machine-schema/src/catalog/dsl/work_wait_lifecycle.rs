//! Canonical lifecycle authority for ONE wait on a work item.
//!
//! A wait is a durable promise to wake somebody: its waiter when the
//! condition it waits for is met, or its waiter and the item's owner when a
//! deadline passes first. This machine owns the wait's own lifecycle: which of
//! the two happened, that exactly one of them happened, which wakes that
//! outcome owes, and how each of those wakes ended: delivered, undeliverable
//! because its recipient can never be woken, or because no host found its
//! owner until the wait's deadline plus a fixed age had passed.
//!
//! # Scope discipline
//!
//! Record-scoped: the WorkGraph store persists one machine state per wait,
//! next to the wait's immutable descriptor (item, waiter, condition). The
//! machine never interprets the descriptor; its owner service does.
//!
//! The machine deliberately does NOT own:
//!
//! - **Time.** It reads no clock and arms no timer. A trusted host observes
//!   the clock and reports it with `ObserveDeadline`; the guards compare the
//!   observation with the wait's fixed `deadline_utc_ms`.
//! - **The item.** Whether the condition is met, and whether an owner holds
//!   the item, are the work item machine's facts. The owner service reads
//!   them in the commit that applies the input and reports them here.
//! - **Counting evidence.** A wait for evidence holds one number, the
//!   evidence count its opening commit read (`evidence_baseline`). The owner
//!   service counts the evidence records in the commit that applies
//!   `ObserveEvidenceCount` and reports the count; the guards compare it with
//!   the baseline. What is counted, and over which items, is the service's
//!   to read.
//! - **Delivery.** A host delivers each owed wake and reports it with
//!   `RecordWakeDelivered`, or finds that its recipient can never be woken
//!   and reports that with `RecordWakeUndeliverable`. The machine only
//!   records that a wake is owed and how it ended; whom the wake reaches,
//!   and whether that one can ever be woken, are the host's to find out.
//! - **Finding the owner.** A host that can find no holder of a wake's
//!   owner at all reports that with `RecordWakeOwnerNotFound` and the time
//!   it observed. That is no fact that the owner ended, so the machine ends
//!   the wake only when the observation is at or after the deadline plus
//!   seven days, a bound it holds and compares itself; an owner a host holds
//!   and cannot wake now is never reported so.
//! - **A recipient a host never delivers to.** A host that holds a wake's
//!   recipient and states, by a typed fact about its own record, that it
//!   will never deliver the wake to it reports that with
//!   `RecordWakeNeverDeliveredHere` and the time it observed. That says
//!   nothing of another host, so the wake ages to the same bound; at or
//!   after it the wake ends as undeliverable, which is its true cause.
//!
//! # Two kinds of wait
//!
//! A wait opened without an evidence baseline waits for a close: it ends as
//! `Satisfied` by `ObserveConditionMet`, with the cause `ConditionMet`. A
//! wait opened with a baseline waits for evidence: it ends as `Satisfied` by
//! an `ObserveEvidenceCount` above the baseline, with the cause
//! `ConditionMet`. Each kind refuses the other's condition input: a wait
//! for a close refuses `ObserveEvidenceCount`, and a wait for evidence
//! refuses `ObserveConditionMet`. The deadline, the wakes and their ends
//! are the same for both.
//!
//! # A wait judged over entries
//!
//! A wait of either kind can be judged over the direct entries of its item
//! instead of the item (`judged_over_entries`, set by `Open`). Its condition
//! is then a fact of the entries.
//!
//! # The item closed first
//!
//! `Satisfied` means that the wait's condition was met, with one exception
//! named below. A wait for evidence, and a wait judged over entries, can
//! also end because the item the wait is on closed while its condition was
//! not met: `ObserveItemClosed`, with the cause `ItemClosedFirst`.
//!
//! - A wait for evidence (it holds a baseline, on the item or over entries)
//!   then ends in a terminal phase of its own, `ItemClosed`: it was not
//!   satisfied.
//! - A wait for a close judged over entries then ends as `Satisfied`: the
//!   close it waited for is the entries', and the close of the item itself
//!   ends it too. Its cause `ItemClosedFirst` tells it from the entries
//!   meeting the condition (`ConditionMet`).
//! - A wait for the close of the item itself refuses `ObserveItemClosed`:
//!   its item's close is its condition.
//!
//! When one observation finds both that the condition is met and that the
//! item is closed, the owner service reports the condition: the close-first
//! cause says the condition was not met, and is never given when it was.
//! `ItemClosed` owes its waiter one wake and no owner a wake, and every
//! report about that wake has the arms phase `Satisfied` has.
//!
//! # Latching
//!
//! `Satisfied`, `TimedOut` and `ItemClosed` are terminal. Whichever is committed first
//! stands: a deadline observed after the condition was met, a condition met
//! after the timeout, and any repeat of either change nothing and owe no
//! wake. A wake has one end. One that was recorded as delivered stays
//! delivered, one that ended as undeliverable stays so, and one that ended
//! because its owner was never found stays so: no report relabels another's
//! wake. So a second observation, a reclaimed timer or a restart can never
//! owe a wake twice, and a host that delivers from the owed wakes that have
//! not ended delivers each once.
//!
//! # Totality discipline
//!
//! `ObserveDeadline`, `RecordWakeDelivered`,
//! `RecordWakeUndeliverable`, `RecordWakeOwnerNotFound` and
//! `RecordWakeNeverDeliveredHere` have an explicit
//! transition in every phase of an opened wait, each with a typed verdict.
//! `ObserveConditionMet` has one in every phase of an opened wait for a
//! close (such a wait is never in phase `ItemClosed`), `ObserveEvidenceCount`
//! has one in every phase of a wait for evidence, and `ObserveItemClosed`
//! has one in every phase of a wait for evidence or judged over entries.
//! Against a wait that was never
//! opened the observation guards fail and the generated kernel answers
//! `GuardRejected`; the owner service creates a row only through `Open`, so
//! it never sends them there. A second `Open` is refused the same way, and
//! so is an input of the other kind of wait.

use super::OptionValueExt;
use meerkat_machine_dsl::machine;

/// What one deadline observation found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitDeadlineVerdict {
    /// The observation is before the deadline; the wait goes on.
    #[default]
    NotDue,
    /// The deadline passed while an owner held the item: the wait timed out
    /// and owes its waiter and that owner one wake each.
    TimedOut,
    /// The deadline passed while no owner held the item: the wait timed out
    /// and owes its waiter one wake.
    TimedOutNoOwner,
    /// The condition was met before this observation.
    AlreadySatisfied,
    /// An earlier observation already timed the wait out.
    AlreadyTimedOut,
    /// The item of a wait for evidence closed before this observation, with
    /// the wait's condition not met.
    AlreadyItemClosed,
}

/// What one report that the condition is met found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitConditionVerdict {
    /// The wait was waiting: it is satisfied and owes its waiter one wake.
    #[default]
    Satisfied,
    /// An earlier report already satisfied the wait.
    AlreadySatisfied,
    /// The wait timed out before the condition was met.
    AlreadyTimedOut,
}

/// What one observation found that a wait for a close on its item does not
/// take: an observed evidence count (a wait for evidence), or the close of
/// the waited item itself (a wait for evidence, or a wait judged over
/// entries of either condition).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitEvidenceVerdict {
    /// The observed count is not above the baseline: the wait goes on.
    #[default]
    NoNewEvidence,
    /// The observed count is above the baseline: the wait is satisfied and
    /// owes its waiter one wake.
    Satisfied,
    /// The waited item itself closed before the wait's condition was met:
    /// the wait ended and owes its waiter one wake that says so.
    ItemClosedFirst,
    /// The wait had already ended as satisfied.
    AlreadySatisfied,
    /// The wait timed out before this observation.
    AlreadyTimedOut,
    /// The wait had already ended because its item closed first.
    AlreadyItemClosed,
}

/// Why a wake is owed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeCause {
    /// The deadline passed before the condition was met.
    #[default]
    DeadlinePassed,
    /// The condition the wait waited for was met.
    ConditionMet,
    /// The waited item itself closed before the wait's condition was met (a
    /// wait for evidence, or a wait judged over entries of either
    /// condition).
    ItemClosedFirst,
}

/// Whom a wake is owed to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeRecipient {
    /// The one who opened the wait.
    #[default]
    Waiter,
    /// The owner who held the item when the deadline passed.
    Owner,
}

/// What one report of a delivered wake found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeDeliveryVerdict {
    /// The wake was owed and not yet delivered: it is delivered now.
    #[default]
    Recorded,
    /// An earlier report already recorded this wake as delivered.
    AlreadyDelivered,
    /// The wait owes this recipient no wake.
    NotOwed,
    /// The wake was owed and not yet delivered, and its recipient can never
    /// be woken: this report ended it as undeliverable.
    EndedUndeliverable,
    /// An earlier report already ended this wake as undeliverable.
    AlreadyUndeliverable,
    /// The wake was owed, its owner cannot be found at all, and the wait's
    /// deadline plus the fixed age has passed: this report ended it.
    EndedOwnerNotFound,
    /// An earlier report already ended this wake because its owner was
    /// never found.
    AlreadyOwnerNotFound,
    /// The wake is owed and its owner cannot be found, and the wait's
    /// deadline plus the fixed age has not passed yet: the wake stays owed.
    OwnerNotFoundTooEarly,
    /// The wake is owed, a host that holds its recipient will never
    /// deliver it, and the wait's deadline plus the fixed age has not
    /// passed yet: the wake stays owed.
    NeverDeliveredHereTooEarly,
}

/// The form named by the recorded recipient, before a host may look it up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeForm {
    #[default]
    Other,
    Session,
    Member,
    Name,
}

/// The reader judgment, including a failed or missing observation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeAccess {
    #[default]
    Unavailable,
    Given,
    Withheld,
}

/// What the host knows about the recipient at this step of delivery.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeStanding {
    #[default]
    Unanswered,
    Lookup,
    Ready,
    Absent,
    Refused,
    Gone,
}

/// The next allowed operation. Reporting an observation never pays a wake itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeAction {
    #[default]
    Retain,
    Retry,
    Blocked,
    Lookup,
    NameCutoff,
    Denied,
    Deliver,
    Reduced,
    ReportAbsent,
    ReportRefused,
    ReportGone,
}

/// What a wake host observed, before deciding whether to report it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeEvidence {
    #[default]
    NotDeliveredByThisHost,
    NoMemberWokenHere,
    HolderNotGivenItem,
    AwaitsCarrier,
    CarrierPaused,
    ScheduleMandateRefused,
    RecipientNotFound,
    RecipientMobUnknown,
    RecipientMobUnanswered,
    RecipientRefused,
    NeverDeliveredHere,
    NotWakeableNow,
    DeliveryNotRecorded,
}

/// Which ageing report the wait may receive from this observation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkWaitWakeReport {
    #[default]
    Leave,
    TellNeverDeliveredHere,
    TellOwnerNotFound,
}

/// How long after its wait's deadline an owed wake whose owner no host can
/// find stays owed: seven days, in milliseconds. The guards of the machine
/// spell it as the literal 604800000; a test pins the two equal.
pub const WORK_WAIT_OWNER_NOT_FOUND_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

machine! {
    machine WorkWaitLifecycleMachine {
        version: 1,
        rust: "self" / "catalog::dsl::work_wait_lifecycle",

        state {
            lifecycle_phase: WorkWaitLifecycleState,
            // Bumped by every transition that changes the wait; the store
            // commits a wait under the revision it was read at.
            revision: u64,
            // Fixed absolute deadline. Set once by Open, never moved.
            deadline_utc_ms: Option<u64>,
            // Host time the wait was observed to end.
            ended_at_utc_ms: Option<u64>,
            // The wake the ending owes the waiter, by its cause. Set by the
            // one transition that ends the wait, never moved.
            waiter_wake: Option<Enum<WorkWaitWakeCause>>,
            waiter_wake_delivered: bool,
            // The wake a timeout owes the owner who held the item. Absent
            // for a wait that was satisfied, and for one that timed out
            // while no owner held the item.
            owner_wake: Option<Enum<WorkWaitWakeCause>>,
            owner_wake_delivered: bool,
            // The waiter's wake ended without a delivery: its recipient can
            // never be woken.
            waiter_wake_undeliverable: bool,
            // The same for the owner's wake.
            owner_wake_undeliverable: bool,
            // The waiter's wake ended without a delivery: its owner was not
            // found by any host until the wait's deadline plus a fixed age
            // had passed.
            waiter_wake_owner_not_found: bool,
            // The same for the owner's wake.
            owner_wake_owner_not_found: bool,
            // The evidence count the commit that opened a wait for evidence
            // read. Set once by Open, never moved. Absent on a wait for a
            // close.
            evidence_baseline: Option<u64>,
            // The wait's condition is judged over the direct entries of its
            // item, not over the item. Set once by Open, never moved. False
            // on a wait on the item itself.
            judged_over_entries: bool,
        }

        init(Waiting) {
            revision = 1,
            deadline_utc_ms = None,
            ended_at_utc_ms = None,
            waiter_wake = None,
            waiter_wake_delivered = false,
            owner_wake = None,
            owner_wake_delivered = false,
            waiter_wake_undeliverable = false,
            owner_wake_undeliverable = false,
            waiter_wake_owner_not_found = false,
            owner_wake_owner_not_found = false,
            evidence_baseline = None,
            judged_over_entries = false,
        }

        terminal [Satisfied, TimedOut, ItemClosed]

        phase WorkWaitLifecycleState {
            // Neither the condition nor the deadline has been observed.
            Waiting,
            // The wait ended, not by its deadline: its condition was met,
            // or, for a wait for a close judged over entries, the item
            // itself closed first (the waiter's wake cause says which).
            // Terminal.
            Satisfied,
            // The deadline passed first. Terminal.
            TimedOut,
            // The item of a wait for evidence closed first, with the wait's
            // condition not met: the wait ended, not by its deadline and not
            // satisfied. Terminal.
            ItemClosed,
        }

        input WorkWaitLifecycleInput {
            // Open the wait with its deadline. `evidence_baseline` is the
            // evidence count the opening commit read, for a wait for
            // evidence; absent, the wait waits for a close. `over_entries`
            // is whether the condition is judged over the item's direct
            // entries.
            Open {
                deadline_utc_ms: u64,
                evidence_baseline: Option<u64>,
                over_entries: bool,
            },
            // A trusted host observed the clock at `observed_at_utc_ms`;
            // `owner_holds_item` is whether an owner holds the item in the
            // commit that applies this input.
            ObserveDeadline { observed_at_utc_ms: u64, owner_holds_item: bool },
            // The condition a wait for a close waits for is met, in the
            // commit that made it so.
            ObserveConditionMet { at_utc_ms: u64 },
            // A host delivered the wake owed to `recipient`.
            RecordWakeDelivered { recipient: Enum<WorkWaitWakeRecipient> },
            // A host found that the wake owed to `recipient` can never be
            // delivered.
            RecordWakeUndeliverable { recipient: Enum<WorkWaitWakeRecipient> },
            // A host found, at `observed_at_utc_ms`, that the owner of the
            // wake owed to `recipient` cannot be found at all.
            RecordWakeOwnerNotFound {
                recipient: Enum<WorkWaitWakeRecipient>,
                observed_at_utc_ms: u64,
            },
            // A host stated, at `observed_at_utc_ms`, that it holds the
            // recipient of the wake owed to `recipient` and will never
            // deliver the wake to it.
            RecordWakeNeverDeliveredHere {
                recipient: Enum<WorkWaitWakeRecipient>,
                observed_at_utc_ms: u64,
            },
            // The evidence count a wait for evidence is judged by, as the
            // commit that applies this input counts it.
            ObserveEvidenceCount { evidence_count: u64, at_utc_ms: u64 },
            // The item of a wait for evidence, or of a wait judged over
            // entries, closed, in the commit that applies this input.
            ObserveItemClosed { at_utc_ms: u64 },
            // Pure host projections. A cached observation can schedule
            // another look but cannot supply evidence of permanent loss.
            ClassifyWakeObservation { evidence: Enum<WorkWaitWakeEvidence>, fresh: bool },
            ClassifyWakeAge { deadline_ms: u64, observed_at_utc_ms: u64 },
            DecideWake {
                recipient: Enum<WorkWaitWakeRecipient>,
                form: Enum<WorkWaitWakeForm>,
                standing: Enum<WorkWaitWakeStanding>,
                access: Enum<WorkWaitWakeAccess>,
                fresh: bool, mandate: bool, aged: bool,
            },
            // This one reads the recovered wait itself.
            PermitWaitTimerRetirement,
        }

        effect WorkWaitLifecycleEffect {
            WaitOpened { deadline_utc_ms: u64 },
            WaitDeadlineObserved { verdict: Enum<WorkWaitDeadlineVerdict> },
            WaitConditionObserved { verdict: Enum<WorkWaitConditionVerdict> },
            WaiterWakeOwed { reason: Enum<WorkWaitWakeCause> },
            OwnerWakeOwed { reason: Enum<WorkWaitWakeCause> },
            WakeDeliveryObserved { verdict: Enum<WorkWaitWakeDeliveryVerdict> },
            WaitEvidenceObserved { verdict: Enum<WorkWaitEvidenceVerdict> },
            WakeObservationClassified {
                report: Enum<WorkWaitWakeReport>,
                retry: bool,
                carrier_at_age: bool,
            },
            WakeAgeClassified { reached: bool },
            WakeDecided { action: Enum<WorkWaitWakeAction> },
        }

        // A wait that goes on has not ended and owes nobody a wake.
        invariant waiting_has_no_end {
            self.lifecycle_phase != Phase::Waiting
                || (
                    self.ended_at_utc_ms == None
                    && self.waiter_wake == None
                    && self.owner_wake == None
                )
        }

        // An ended wait was opened, records when it ended, and owes its
        // waiter a wake.
        invariant ended_wait_records_its_end {
            self.lifecycle_phase == Phase::Waiting
                || (
                    self.deadline_utc_ms != None
                    && self.ended_at_utc_ms != None
                    && self.waiter_wake != None
                )
        }

        // A timeout is observed at or after the deadline, never before.
        invariant timeout_never_precedes_its_deadline {
            self.lifecycle_phase != Phase::TimedOut
                || (
                    self.deadline_utc_ms != None
                    && self.ended_at_utc_ms != None
                    && self.ended_at_utc_ms.get("value") >= self.deadline_utc_ms.get("value")
                )
        }

        // Only a timeout owes the owner a wake.
        invariant owner_wake_only_at_timeout {
            self.owner_wake == None || self.lifecycle_phase == Phase::TimedOut
        }

        // Only an owed wake is ever delivered.
        invariant delivered_wake_was_owed {
            (self.waiter_wake_delivered == false || self.waiter_wake != None)
                && (self.owner_wake_delivered == false || self.owner_wake != None)
        }

        // Only an owed wake ever ends as undeliverable.
        invariant undeliverable_wake_was_owed {
            (self.waiter_wake_undeliverable == false || self.waiter_wake != None)
                && (self.owner_wake_undeliverable == false || self.owner_wake != None)
        }

        // A wake ends one way: delivered, or undeliverable, never both.
        invariant no_wake_is_both_delivered_and_undeliverable {
            (self.waiter_wake_delivered == false || self.waiter_wake_undeliverable == false)
                && (self.owner_wake_delivered == false || self.owner_wake_undeliverable == false)
        }

        // Only an owed wake ever ends because its owner was never found.
        invariant owner_not_found_wake_was_owed {
            (self.waiter_wake_owner_not_found == false || self.waiter_wake != None)
                && (self.owner_wake_owner_not_found == false || self.owner_wake != None)
        }

        // A wake that ended because its owner was never found has no other
        // end: with the invariant above, a wake has at most one of the three
        // ends.
        invariant owner_not_found_wake_has_no_other_end {
            (
                self.waiter_wake_owner_not_found == false
                    || (
                        self.waiter_wake_delivered == false
                        && self.waiter_wake_undeliverable == false
                    )
            )
                && (
                    self.owner_wake_owner_not_found == false
                        || (
                            self.owner_wake_delivered == false
                            && self.owner_wake_undeliverable == false
                        )
                )
        }

        // Only an opened wait holds an evidence baseline.
        invariant evidence_baseline_only_on_an_opened_wait {
            self.evidence_baseline == None || self.deadline_utc_ms != None
        }

        // Only a wait that was opened is judged over entries.
        invariant judged_over_entries_only_on_an_opened_wait {
            self.judged_over_entries == false || self.deadline_utc_ms != None
        }

        // The close-first cause belongs to a wait that its item's close
        // ended, not by its deadline: a wait in phase ItemClosed, or a
        // satisfied wait for a close judged over entries.
        invariant close_first_wake_only_ends_a_wait_for_evidence_or_over_entries {
            self.waiter_wake != Some(WorkWaitWakeCause::ItemClosedFirst)
                || self.lifecycle_phase == Phase::ItemClosed
                || (
                    self.lifecycle_phase == Phase::Satisfied
                    && self.judged_over_entries == true
                    && self.evidence_baseline == None
                )
        }

        // Phase ItemClosed is a wait for evidence that its item's close
        // ended: it holds a baseline and its waiter's wake says the item
        // closed first.
        invariant item_closed_is_a_wait_for_evidence_its_items_close_ended {
            self.lifecycle_phase != Phase::ItemClosed
                || (
                    self.evidence_baseline != None
                    && self.waiter_wake == Some(WorkWaitWakeCause::ItemClosedFirst)
                )
        }

        // Lifecycle facts and the wakes they owe: the owner service persists
        // them with the wait row in one commit.
        disposition WaitOpened => local seam OwnerRealizationOnly,
        disposition WaiterWakeOwed => local seam OwnerRealizationOnly,
        disposition OwnerWakeOwed => local seam OwnerRealizationOnly,
        // Verdicts: the calling surface mirrors them as its typed result.
        disposition WaitDeadlineObserved => local seam SurfaceResultAlignment,
        disposition WaitConditionObserved => local seam SurfaceResultAlignment,
        disposition WakeDeliveryObserved => local seam SurfaceResultAlignment,
        disposition WaitEvidenceObserved => local seam SurfaceResultAlignment,

        disposition WakeObservationClassified => local seam SurfaceResultAlignment,
        disposition WakeAgeClassified => local seam SurfaceResultAlignment,
        disposition WakeDecided => local seam SurfaceResultAlignment,

        // The timer protects the deadline while waiting, and the mandate
        // for every unpaid wake after that. A read or recovery failure
        // cannot produce this permission.
        transition PermitWaitTimerRetirement {
            per_phase [Satisfied, TimedOut, ItemClosed]
            on input PermitWaitTimerRetirement
            guard "waiter_settled" {
                self.waiter_wake_delivered || self.waiter_wake_undeliverable
                || self.waiter_wake_owner_not_found
            }
            guard "owner_settled" {
                self.owner_wake == None || self.owner_wake_delivered
                || self.owner_wake_undeliverable || self.owner_wake_owner_not_found
            }
            update {}
            to Satisfied
        }

        // Classifications use a transient authority, never the durable
        // row. Only the existing RecordWake* transitions settle a wake.
        transition WakeObservationOwnerMissing {
            on input ClassifyWakeObservation { evidence, fresh }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                fresh && (evidence == WorkWaitWakeEvidence::RecipientNotFound
                || evidence == WorkWaitWakeEvidence::RecipientMobUnknown)
            }
            update {}
            to Waiting
            emit WakeObservationClassified {
                report: WorkWaitWakeReport::TellOwnerNotFound, retry: false, carrier_at_age: true
            }
        }

        transition WakeObservationHolderRefused {
            on input ClassifyWakeObservation { evidence, fresh }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                fresh && (evidence == WorkWaitWakeEvidence::NoMemberWokenHere
                || evidence == WorkWaitWakeEvidence::HolderNotGivenItem)
            }
            update {}
            to Waiting
            emit WakeObservationClassified {
                report: WorkWaitWakeReport::TellNeverDeliveredHere, retry: false, carrier_at_age: true
            }
        }

        transition WakeObservationCachedForAge {
            on input ClassifyWakeObservation { evidence, fresh }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                !fresh && (evidence == WorkWaitWakeEvidence::RecipientNotFound
                || evidence == WorkWaitWakeEvidence::RecipientMobUnknown
                || evidence == WorkWaitWakeEvidence::NoMemberWokenHere
                || evidence == WorkWaitWakeEvidence::HolderNotGivenItem)
            }
            update {}
            to Waiting
            emit WakeObservationClassified {
                report: WorkWaitWakeReport::Leave, retry: false, carrier_at_age: true
            }
        }

        transition WakeObservationSessionRefused {
            on input ClassifyWakeObservation { evidence, fresh }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                fresh && evidence == WorkWaitWakeEvidence::NeverDeliveredHere
            }
            update {}
            to Waiting
            emit WakeObservationClassified {
                report: WorkWaitWakeReport::TellNeverDeliveredHere, retry: false, carrier_at_age: false
            }
        }

        transition WakeObservationRetry {
            on input ClassifyWakeObservation { evidence, fresh }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                evidence == WorkWaitWakeEvidence::NotWakeableNow
                || evidence == WorkWaitWakeEvidence::DeliveryNotRecorded
            }
            update {}
            to Waiting
            emit WakeObservationClassified {
                report: WorkWaitWakeReport::Leave, retry: true, carrier_at_age: false
            }
        }

        transition WakeObservationKeep {
            on input ClassifyWakeObservation { evidence, fresh }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                (!fresh && evidence == WorkWaitWakeEvidence::NeverDeliveredHere)
                || evidence == WorkWaitWakeEvidence::NotDeliveredByThisHost
                || evidence == WorkWaitWakeEvidence::AwaitsCarrier
                || evidence == WorkWaitWakeEvidence::CarrierPaused
                || evidence == WorkWaitWakeEvidence::ScheduleMandateRefused
                || evidence == WorkWaitWakeEvidence::RecipientMobUnanswered
                || evidence == WorkWaitWakeEvidence::RecipientRefused
            }
            update {}
            to Waiting
            emit WakeObservationClassified {
                report: WorkWaitWakeReport::Leave, retry: false, carrier_at_age: false
            }
        }

        transition WakeAgeReached {
            on input ClassifyWakeAge { deadline_ms, observed_at_utc_ms }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard { deadline_ms + 604800000 <= observed_at_utc_ms }
            update {}
            to Waiting
            emit WakeAgeClassified { reached: true }
        }

        transition WakeAgeBefore {
            on input ClassifyWakeAge { deadline_ms, observed_at_utc_ms }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard { deadline_ms + 604800000 > observed_at_utc_ms }
            update {}
            to Waiting
            emit WakeAgeClassified { reached: false }
        }

        // One decision for the observed recipient. A waiter may receive
        // a reduced wake. An unavailable holder judgment precedes even
        // the name cutoff and never becomes a permanent refusal. Lookup
        // does not confer access on a member resolved from another key.
        transition DecideWakeBlocked {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                !mandate
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::Blocked }
        }

        transition DecideWakeRetain {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && (!fresh || form == WorkWaitWakeForm::Other)
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::Retain }
        }

        transition DecideWakeRetry {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && recipient == WorkWaitWakeRecipient::Owner && access == WorkWaitWakeAccess::Unavailable
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::Retry }
        }

        transition DecideWakeUnanswered {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Unanswered
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::Retain }
        }

        transition DecideWakeLookup {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Lookup
                && (form != WorkWaitWakeForm::Name || !aged)
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::Lookup }
        }

        transition DecideWakeNameCutoff {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Lookup
                && form == WorkWaitWakeForm::Name && aged
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::NameCutoff }
        }

        transition DecideWakeDenied {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Ready
                && recipient == WorkWaitWakeRecipient::Owner && access == WorkWaitWakeAccess::Withheld
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::Denied }
        }

        transition DecideWakeDeliver {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Ready
                && access == WorkWaitWakeAccess::Given
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::Deliver }
        }

        transition DecideWakeReduced {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Ready
                && recipient == WorkWaitWakeRecipient::Waiter && access != WorkWaitWakeAccess::Given
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::Reduced }
        }

        transition DecideWakeReportAbsent {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Absent
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::ReportAbsent }
        }

        transition DecideWakeReportRefused {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Refused
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::ReportRefused }
        }

        transition DecideWakeReportGone {
            on input DecideWake { recipient, form, standing, access, fresh, mandate, aged }
            guard { self.lifecycle_phase == Phase::Waiting }
            guard {
                mandate && fresh && form != WorkWaitWakeForm::Other
                && (recipient == WorkWaitWakeRecipient::Waiter || access != WorkWaitWakeAccess::Unavailable)
                && standing == WorkWaitWakeStanding::Gone
            }
            update {}
            to Waiting
            emit WakeDecided { action: WorkWaitWakeAction::ReportGone }
        }

        // --- Open ---

        transition Open {
            on input Open { deadline_utc_ms, evidence_baseline, over_entries }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "not_opened" { self.deadline_utc_ms == None }
            update {
                self.deadline_utc_ms = Some(deadline_utc_ms);
                self.evidence_baseline = evidence_baseline;
                self.judged_over_entries = over_entries;
            }
            to Waiting
            emit WaitOpened { deadline_utc_ms: deadline_utc_ms }
        }

        // --- Deadline observation ---

        // An early timer fire: nothing changes and no wake is owed.
        transition ObserveDeadlineNotDue {
            on input ObserveDeadline { observed_at_utc_ms, owner_holds_item }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "deadline_not_reached" {
                self.deadline_utc_ms != None
                    && observed_at_utc_ms < self.deadline_utc_ms.get("value")
            }
            update {}
            to Waiting
            emit WaitDeadlineObserved { verdict: WorkWaitDeadlineVerdict::NotDue }
        }

        transition ObserveDeadlineTimedOut {
            on input ObserveDeadline { observed_at_utc_ms, owner_holds_item }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "deadline_reached" {
                self.deadline_utc_ms != None
                    && self.deadline_utc_ms.get("value") <= observed_at_utc_ms
            }
            guard "owner_holds_item" { owner_holds_item == true }
            update {
                self.ended_at_utc_ms = Some(observed_at_utc_ms);
                self.waiter_wake = Some(WorkWaitWakeCause::DeadlinePassed);
                self.owner_wake = Some(WorkWaitWakeCause::DeadlinePassed);
                self.revision += 1;
            }
            to TimedOut
            emit WaitDeadlineObserved { verdict: WorkWaitDeadlineVerdict::TimedOut }
            emit WaiterWakeOwed { reason: WorkWaitWakeCause::DeadlinePassed }
            emit OwnerWakeOwed { reason: WorkWaitWakeCause::DeadlinePassed }
        }

        // Nobody holds the item at the deadline: the waiter alone is owed a
        // wake, and the absent owner wake is the record that there was no
        // owner to wake.
        transition ObserveDeadlineTimedOutNoOwner {
            on input ObserveDeadline { observed_at_utc_ms, owner_holds_item }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "deadline_reached" {
                self.deadline_utc_ms != None
                    && self.deadline_utc_ms.get("value") <= observed_at_utc_ms
            }
            guard "no_owner_holds_item" { owner_holds_item == false }
            update {
                self.ended_at_utc_ms = Some(observed_at_utc_ms);
                self.waiter_wake = Some(WorkWaitWakeCause::DeadlinePassed);
                self.revision += 1;
            }
            to TimedOut
            emit WaitDeadlineObserved { verdict: WorkWaitDeadlineVerdict::TimedOutNoOwner }
            emit WaiterWakeOwed { reason: WorkWaitWakeCause::DeadlinePassed }
        }

        transition ObserveDeadlineSatisfied {
            on input ObserveDeadline { observed_at_utc_ms, owner_holds_item }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            update {}
            to Satisfied
            emit WaitDeadlineObserved { verdict: WorkWaitDeadlineVerdict::AlreadySatisfied }
        }

        transition ObserveDeadlineAlreadyTimedOut {
            on input ObserveDeadline { observed_at_utc_ms, owner_holds_item }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            update {}
            to TimedOut
            emit WaitDeadlineObserved { verdict: WorkWaitDeadlineVerdict::AlreadyTimedOut }
        }

        // --- Condition met ---
        //
        // The end of a wait for a close. A wait for evidence holds a
        // baseline and refuses this input in every phase: its condition is
        // judged by `ObserveEvidenceCount`, and the close of its item is
        // reported with `ObserveItemClosed`.

        transition ObserveConditionMetWaiting {
            on input ObserveConditionMet { at_utc_ms }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "opened" { self.deadline_utc_ms != None }
            guard "waits_for_a_close" { self.evidence_baseline == None }
            update {
                self.ended_at_utc_ms = Some(at_utc_ms);
                self.waiter_wake = Some(WorkWaitWakeCause::ConditionMet);
                self.revision += 1;
            }
            to Satisfied
            emit WaitConditionObserved { verdict: WorkWaitConditionVerdict::Satisfied }
            emit WaiterWakeOwed { reason: WorkWaitWakeCause::ConditionMet }
        }

        transition ObserveConditionMetSatisfied {
            on input ObserveConditionMet { at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "waits_for_a_close" { self.evidence_baseline == None }
            update {}
            to Satisfied
            emit WaitConditionObserved { verdict: WorkWaitConditionVerdict::AlreadySatisfied }
        }

        transition ObserveConditionMetTimedOut {
            on input ObserveConditionMet { at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "waits_for_a_close" { self.evidence_baseline == None }
            update {}
            to TimedOut
            emit WaitConditionObserved { verdict: WorkWaitConditionVerdict::AlreadyTimedOut }
        }

        // --- Wake delivery ---

        // A wait that goes on owes no wake.
        transition RecordWakeDeliveredWaiting {
            on input RecordWakeDelivered { recipient }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            update {}
            to Waiting
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition RecordWaiterWakeDeliveredSatisfied {
            on input RecordWakeDelivered { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            update {
                self.waiter_wake_delivered = true;
                self.revision += 1;
            }
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::Recorded }
        }

        transition RecordWaiterWakeAlreadyDeliveredSatisfied {
            on input RecordWakeDelivered { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        // A satisfied wait owes the owner nothing.
        transition RecordOwnerWakeNotOwedSatisfied {
            on input RecordWakeDelivered { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition RecordWaiterWakeDeliveredTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            update {
                self.waiter_wake_delivered = true;
                self.revision += 1;
            }
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::Recorded }
        }

        transition RecordWaiterWakeAlreadyDeliveredTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition RecordOwnerWakeDeliveredTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "not_owner_not_found" { self.owner_wake_owner_not_found == false }
            update {
                self.owner_wake_delivered = true;
                self.revision += 1;
            }
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::Recorded }
        }

        transition RecordOwnerWakeAlreadyDeliveredTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "delivered" { self.owner_wake_delivered == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        // The wait timed out while no owner held the item.
        transition RecordOwnerWakeNotOwedTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "not_owed" { self.owner_wake == None }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        // A wake that ended as undeliverable is never delivered afterwards:
        // the report changes nothing and says how the wake ended.
        transition RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied {
            on input RecordWakeDelivered { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "undeliverable" { self.owner_wake_undeliverable == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        // --- Undeliverable wakes ---
        //
        // A host found that the recipient of an owed wake can never be woken.
        // The wake ends: it is recorded as undeliverable, once, and is no
        // longer one the host has yet to deliver. A wake that was delivered
        // stays delivered.

        // A wait that goes on owes no wake.
        transition RecordWakeUndeliverableWaiting {
            on input RecordWakeUndeliverable { recipient }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            update {}
            to Waiting
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition EndWaiterWakeUndeliverableSatisfied {
            on input RecordWakeUndeliverable { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            update {
                self.waiter_wake_undeliverable = true;
                self.revision += 1;
            }
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedUndeliverable }
        }

        transition EndWaiterWakeAlreadyUndeliverableSatisfied {
            on input RecordWakeUndeliverable { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition EndWaiterWakeAlreadyDeliveredSatisfied {
            on input RecordWakeUndeliverable { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        // A satisfied wait owes the owner nothing.
        transition EndOwnerWakeNotOwedSatisfied {
            on input RecordWakeUndeliverable { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition EndWaiterWakeUndeliverableTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            update {
                self.waiter_wake_undeliverable = true;
                self.revision += 1;
            }
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedUndeliverable }
        }

        transition EndWaiterWakeAlreadyUndeliverableTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition EndWaiterWakeAlreadyDeliveredTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition EndOwnerWakeUndeliverableTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "not_owner_not_found" { self.owner_wake_owner_not_found == false }
            update {
                self.owner_wake_undeliverable = true;
                self.revision += 1;
            }
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedUndeliverable }
        }

        transition EndOwnerWakeAlreadyUndeliverableTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "undeliverable" { self.owner_wake_undeliverable == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition EndOwnerWakeAlreadyDeliveredTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "delivered" { self.owner_wake_delivered == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        // The wait timed out while no owner held the item.
        transition EndOwnerWakeNotOwedTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "not_owed" { self.owner_wake == None }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        // --- Wakes whose owner is never found ---
        //
        // A host reports that the owner of an owed wake cannot be found at
        // all: no host it can ask holds that owner. That is not a fact that
        // the owner ended, so the wake does not end as undeliverable. It
        // ends, with a reason of its own, only once the report's observation
        // is at or after the wait's deadline plus a fixed age, seven days in
        // milliseconds (the literal below; WORK_WAIT_OWNER_NOT_FOUND_AGE_MS
        // names it and a test pins the two equal). The machine compares the
        // time itself. An earlier report changes nothing. A wake that was
        // delivered or ended as undeliverable is never relabelled.

        // A wait that goes on owes no wake.
        transition OwnerNotFoundWakeNotOwedWaiting {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            update {}
            to Waiting
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        // A satisfied wait owes the owner nothing.
        transition OwnerNotFoundOwnerWakeNotOwedSatisfied {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        // The wait timed out while no owner held the item.
        transition OwnerNotFoundOwnerWakeNotOwedTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "not_owed" { self.owner_wake == None }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition OwnerNotFoundWaiterWakeEndedSatisfied {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_reached" {
                self.deadline_utc_ms.get("value") + 604800000 <= observed_at_utc_ms
            }
            update {
                self.waiter_wake_owner_not_found = true;
                self.revision += 1;
            }
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound }
        }

        transition OwnerNotFoundWaiterWakeTooEarlySatisfied {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_not_reached" {
                observed_at_utc_ms < self.deadline_utc_ms.get("value") + 604800000
            }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly }
        }

        transition OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition OwnerNotFoundWaiterWakeEndedTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_reached" {
                self.deadline_utc_ms.get("value") + 604800000 <= observed_at_utc_ms
            }
            update {
                self.waiter_wake_owner_not_found = true;
                self.revision += 1;
            }
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound }
        }

        transition OwnerNotFoundWaiterWakeTooEarlyTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_not_reached" {
                observed_at_utc_ms < self.deadline_utc_ms.get("value") + 604800000
            }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly }
        }

        transition OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition OwnerNotFoundOwnerWakeEndedTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "not_owner_not_found" { self.owner_wake_owner_not_found == false }
            guard "age_reached" {
                self.deadline_utc_ms.get("value") + 604800000 <= observed_at_utc_ms
            }
            update {
                self.owner_wake_owner_not_found = true;
                self.revision += 1;
            }
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound }
        }

        transition OwnerNotFoundOwnerWakeTooEarlyTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "not_owner_not_found" { self.owner_wake_owner_not_found == false }
            guard "age_not_reached" {
                observed_at_utc_ms < self.deadline_utc_ms.get("value") + 604800000
            }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly }
        }

        transition OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "owner_not_found" { self.owner_wake_owner_not_found == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "undeliverable" { self.owner_wake_undeliverable == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "delivered" { self.owner_wake_delivered == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        // A host states that it holds the recipient of an owed wake and
        // will never deliver the wake to it: a typed fact of that host
        // about its own record, which says nothing of another host. The
        // wake ages as a wake whose owner no host finds does, to the same
        // bound, and its end says the cause: at or after the wait's
        // deadline plus the fixed age it ends as undeliverable. An earlier
        // report changes nothing. A wake that was delivered, ended as
        // undeliverable or ended because its owner was never found is
        // never relabelled.

        transition NeverDeliveredHereWakeNotOwedWaiting {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            update {}
            to Waiting
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        // A satisfied wait owes the owner nothing.
        transition NeverDeliveredHereOwnerWakeNotOwedSatisfied {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        // The wait timed out while no owner held the item.
        transition NeverDeliveredHereOwnerWakeNotOwedTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "not_owed" { self.owner_wake == None }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition NeverDeliveredHereWaiterWakeEndedSatisfied {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_reached" {
                self.deadline_utc_ms.get("value") + 604800000 <= observed_at_utc_ms
            }
            update {
                self.waiter_wake_undeliverable = true;
                self.revision += 1;
            }
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedUndeliverable }
        }

        transition NeverDeliveredHereWaiterWakeTooEarlySatisfied {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_not_reached" {
                observed_at_utc_ms < self.deadline_utc_ms.get("value") + 604800000
            }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition NeverDeliveredHereWaiterWakeEndedTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_reached" {
                self.deadline_utc_ms.get("value") + 604800000 <= observed_at_utc_ms
            }
            update {
                self.waiter_wake_undeliverable = true;
                self.revision += 1;
            }
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedUndeliverable }
        }

        transition NeverDeliveredHereWaiterWakeTooEarlyTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_not_reached" {
                observed_at_utc_ms < self.deadline_utc_ms.get("value") + 604800000
            }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition NeverDeliveredHereOwnerWakeEndedTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "not_owner_not_found" { self.owner_wake_owner_not_found == false }
            guard "age_reached" {
                self.deadline_utc_ms.get("value") + 604800000 <= observed_at_utc_ms
            }
            update {
                self.owner_wake_undeliverable = true;
                self.revision += 1;
            }
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedUndeliverable }
        }

        transition NeverDeliveredHereOwnerWakeTooEarlyTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "not_owner_not_found" { self.owner_wake_owner_not_found == false }
            guard "age_not_reached" {
                observed_at_utc_ms < self.deadline_utc_ms.get("value") + 604800000
            }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly }
        }

        transition NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "owner_not_found" { self.owner_wake_owner_not_found == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "undeliverable" { self.owner_wake_undeliverable == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "delivered" { self.owner_wake_delivered == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        // A wake that ended because its owner was never found is not
        // delivered and not labelled undeliverable afterwards: either report
        // changes nothing and says how the wake ended.

        transition RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied {
            on input RecordWakeDelivered { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition EndWaiterWakeAlreadyOwnerNotFoundSatisfied {
            on input RecordWakeUndeliverable { recipient }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to Satisfied
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition EndWaiterWakeAlreadyOwnerNotFoundTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut {
            on input RecordWakeDelivered { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "owner_not_found" { self.owner_wake_owner_not_found == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition EndOwnerWakeAlreadyOwnerNotFoundTimedOut {
            on input RecordWakeUndeliverable { recipient }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            guard "owed" { self.owner_wake != None }
            guard "not_delivered" { self.owner_wake_delivered == false }
            guard "not_undeliverable" { self.owner_wake_undeliverable == false }
            guard "owner_not_found" { self.owner_wake_owner_not_found == true }
            update {}
            to TimedOut
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        // --- Evidence count ---
        //
        // The judging of a wait for evidence. The owner service counts the
        // evidence in the commit that applies the input; the wait is
        // satisfied by the first count above the baseline its opening commit
        // read. A wait for a close holds no baseline and refuses the input
        // in every phase.

        transition ObserveEvidenceCountAboveBaseline {
            on input ObserveEvidenceCount { evidence_count, at_utc_ms }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "above_baseline" {
                self.evidence_baseline != None
                    && self.evidence_baseline.get("value") < evidence_count
            }
            update {
                self.ended_at_utc_ms = Some(at_utc_ms);
                self.waiter_wake = Some(WorkWaitWakeCause::ConditionMet);
                self.revision += 1;
            }
            to Satisfied
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::Satisfied }
            emit WaiterWakeOwed { reason: WorkWaitWakeCause::ConditionMet }
        }

        // Nothing was added since the wait was opened: the wait goes on and
        // no wake is owed.
        transition ObserveEvidenceCountNotAboveBaseline {
            on input ObserveEvidenceCount { evidence_count, at_utc_ms }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "not_above_baseline" {
                self.evidence_baseline != None
                    && evidence_count <= self.evidence_baseline.get("value")
            }
            update {}
            to Waiting
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::NoNewEvidence }
        }

        transition ObserveEvidenceCountSatisfied {
            on input ObserveEvidenceCount { evidence_count, at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "waits_for_evidence" { self.evidence_baseline != None }
            update {}
            to Satisfied
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::AlreadySatisfied }
        }

        transition ObserveEvidenceCountTimedOut {
            on input ObserveEvidenceCount { evidence_count, at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "waits_for_evidence" { self.evidence_baseline != None }
            update {}
            to TimedOut
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::AlreadyTimedOut }
        }

        // --- Item closed ---
        //
        // The item of a wait for evidence, or of a wait judged over the
        // item's entries, closed while the wait went on and its condition
        // was not met: there is nothing left to wait for. The wait ends, not
        // by its deadline, and owes its waiter one wake whose cause says
        // that the item closed first. A wait for evidence ends in phase
        // ItemClosed; a wait for a close judged over entries ends as
        // Satisfied. A wait for the close of the item itself refuses the
        // input in every phase: its item's close is its condition
        // (`ObserveConditionMet`).

        transition ObserveItemClosedWaiting {
            on input ObserveItemClosed { at_utc_ms }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "waits_for_evidence" { self.evidence_baseline != None }
            update {
                self.ended_at_utc_ms = Some(at_utc_ms);
                self.waiter_wake = Some(WorkWaitWakeCause::ItemClosedFirst);
                self.revision += 1;
            }
            to ItemClosed
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::ItemClosedFirst }
            emit WaiterWakeOwed { reason: WorkWaitWakeCause::ItemClosedFirst }
        }

        transition ObserveItemClosedSatisfied {
            on input ObserveItemClosed { at_utc_ms }
            guard "satisfied" { self.lifecycle_phase == Phase::Satisfied }
            guard "ends_with_its_item" {
                self.evidence_baseline != None || self.judged_over_entries == true
            }
            update {}
            to Satisfied
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::AlreadySatisfied }
        }

        transition ObserveItemClosedTimedOut {
            on input ObserveItemClosed { at_utc_ms }
            guard "timed_out" { self.lifecycle_phase == Phase::TimedOut }
            guard "ends_with_its_item" {
                self.evidence_baseline != None || self.judged_over_entries == true
            }
            update {}
            to TimedOut
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::AlreadyTimedOut }
        }

        // A wait for a close judged over entries, whose item itself closed
        // while an entry kept the checklist incomplete.
        transition ObserveItemClosedWaitingForACloseOverEntries {
            on input ObserveItemClosed { at_utc_ms }
            guard "waiting" { self.lifecycle_phase == Phase::Waiting }
            guard "for_a_close_over_entries" {
                self.evidence_baseline == None && self.judged_over_entries == true
            }
            update {
                self.ended_at_utc_ms = Some(at_utc_ms);
                self.waiter_wake = Some(WorkWaitWakeCause::ItemClosedFirst);
                self.revision += 1;
            }
            to Satisfied
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::ItemClosedFirst }
            emit WaiterWakeOwed { reason: WorkWaitWakeCause::ItemClosedFirst }
        }

        // --- Phase ItemClosed ---
        //
        // A wait for evidence that its item's close ended. Every observation
        // finds it ended and changes nothing, and every report about its
        // waiter's wake has the arm phase Satisfied has: the wait owes its
        // waiter one wake and no owner a wake.

        transition ObserveDeadlineItemClosed {
            on input ObserveDeadline { observed_at_utc_ms, owner_holds_item }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            update {}
            to ItemClosed
            emit WaitDeadlineObserved { verdict: WorkWaitDeadlineVerdict::AlreadyItemClosed }
        }

        transition ObserveEvidenceCountItemClosed {
            on input ObserveEvidenceCount { evidence_count, at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            update {}
            to ItemClosed
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::AlreadyItemClosed }
        }

        transition ObserveItemClosedItemClosed {
            on input ObserveItemClosed { at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            update {}
            to ItemClosed
            emit WaitEvidenceObserved { verdict: WorkWaitEvidenceVerdict::AlreadyItemClosed }
        }

        transition RecordWaiterWakeDeliveredItemClosed {
            on input RecordWakeDelivered { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            update {
                self.waiter_wake_delivered = true;
                self.revision += 1;
            }
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::Recorded }
        }

        transition RecordWaiterWakeAlreadyDeliveredItemClosed {
            on input RecordWakeDelivered { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition RecordOwnerWakeNotOwedItemClosed {
            on input RecordWakeDelivered { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed {
            on input RecordWakeDelivered { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition EndWaiterWakeUndeliverableItemClosed {
            on input RecordWakeUndeliverable { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            update {
                self.waiter_wake_undeliverable = true;
                self.revision += 1;
            }
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedUndeliverable }
        }

        transition EndWaiterWakeAlreadyUndeliverableItemClosed {
            on input RecordWakeUndeliverable { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition EndWaiterWakeAlreadyDeliveredItemClosed {
            on input RecordWakeUndeliverable { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition EndOwnerWakeNotOwedItemClosed {
            on input RecordWakeUndeliverable { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition OwnerNotFoundOwnerWakeNotOwedItemClosed {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition OwnerNotFoundWaiterWakeEndedItemClosed {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_reached" {
                self.deadline_utc_ms.get("value") + 604800000 <= observed_at_utc_ms
            }
            update {
                self.waiter_wake_owner_not_found = true;
                self.revision += 1;
            }
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound }
        }

        transition OwnerNotFoundWaiterWakeTooEarlyItemClosed {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_not_reached" {
                observed_at_utc_ms < self.deadline_utc_ms.get("value") + 604800000
            }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly }
        }

        transition OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed {
            on input RecordWakeOwnerNotFound { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition NeverDeliveredHereOwnerWakeNotOwedItemClosed {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_owner" { recipient == WorkWaitWakeRecipient::Owner }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NotOwed }
        }

        transition NeverDeliveredHereWaiterWakeEndedItemClosed {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_reached" {
                self.deadline_utc_ms.get("value") + 604800000 <= observed_at_utc_ms
            }
            update {
                self.waiter_wake_undeliverable = true;
                self.revision += 1;
            }
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::EndedUndeliverable }
        }

        transition NeverDeliveredHereWaiterWakeTooEarlyItemClosed {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "not_owner_not_found" { self.waiter_wake_owner_not_found == false }
            guard "age_not_reached" {
                observed_at_utc_ms < self.deadline_utc_ms.get("value") + 604800000
            }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "undeliverable" { self.waiter_wake_undeliverable == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable }
        }

        transition NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed {
            on input RecordWakeNeverDeliveredHere { recipient, observed_at_utc_ms }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "delivered" { self.waiter_wake_delivered == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyDelivered }
        }

        transition RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed {
            on input RecordWakeDelivered { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }

        transition EndWaiterWakeAlreadyOwnerNotFoundItemClosed {
            on input RecordWakeUndeliverable { recipient }
            guard "item_closed" { self.lifecycle_phase == Phase::ItemClosed }
            guard "to_waiter" { recipient == WorkWaitWakeRecipient::Waiter }
            guard "not_delivered" { self.waiter_wake_delivered == false }
            guard "not_undeliverable" { self.waiter_wake_undeliverable == false }
            guard "owner_not_found" { self.waiter_wake_owner_not_found == true }
            update {}
            to ItemClosed
            emit WakeDeliveryObserved { verdict: WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound }
        }
    }
}

impl serde::Serialize for WorkWaitLifecycleState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(match self {
            Self::Waiting => "waiting",
            Self::Satisfied => "satisfied",
            Self::TimedOut => "timed_out",
            Self::ItemClosed => "item_closed",
        })
    }
}

impl<'de> serde::Deserialize<'de> for WorkWaitLifecycleState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        match value.as_str() {
            "waiting" => Ok(Self::Waiting),
            "satisfied" => Ok(Self::Satisfied),
            "timed_out" => Ok(Self::TimedOut),
            "item_closed" => Ok(Self::ItemClosed),
            other => Err(serde::de::Error::custom(format!(
                "invalid WorkWaitLifecycleState `{other}`"
            ))),
        }
    }
}

impl serde::Serialize for WorkWaitWakeCause {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(match self {
            Self::DeadlinePassed => "deadline_passed",
            Self::ConditionMet => "condition_met",
            Self::ItemClosedFirst => "item_closed_first",
        })
    }
}

impl<'de> serde::Deserialize<'de> for WorkWaitWakeCause {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        match value.as_str() {
            "deadline_passed" => Ok(Self::DeadlinePassed),
            "condition_met" => Ok(Self::ConditionMet),
            "item_closed_first" => Ok(Self::ItemClosedFirst),
            other => Err(serde::de::Error::custom(format!(
                "invalid WorkWaitWakeCause `{other}`"
            ))),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct WorkWaitLifecycleMachineStateWire {
    lifecycle_phase: WorkWaitLifecycleState,
    revision: u64,
    #[serde(default)]
    deadline_utc_ms: Option<u64>,
    #[serde(default)]
    ended_at_utc_ms: Option<u64>,
    #[serde(default)]
    waiter_wake: Option<WorkWaitWakeCause>,
    #[serde(default)]
    waiter_wake_delivered: bool,
    #[serde(default)]
    owner_wake: Option<WorkWaitWakeCause>,
    #[serde(default)]
    owner_wake_delivered: bool,
    // Absent in a state stored before a wake could end as undeliverable:
    // none of its wakes ended so.
    #[serde(default)]
    waiter_wake_undeliverable: bool,
    #[serde(default)]
    owner_wake_undeliverable: bool,
    // Absent in a state stored before a wake could end because its owner
    // was never found: none of its wakes ended so.
    #[serde(default)]
    waiter_wake_owner_not_found: bool,
    #[serde(default)]
    owner_wake_owner_not_found: bool,
    // Held only by a wait for evidence. A wait for a close does not write
    // the member, so its stored state is the one a build without the member
    // wrote, and such a state reads as a wait for a close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evidence_baseline: Option<u64>,
    // Held only by a wait judged over its item's entries. A wait on the
    // item itself does not write the member.
    #[serde(default, skip_serializing_if = "is_false")]
    judged_over_entries: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(value: &bool) -> bool {
    !*value
}

impl From<&WorkWaitLifecycleMachineState> for WorkWaitLifecycleMachineStateWire {
    fn from(state: &WorkWaitLifecycleMachineState) -> Self {
        Self {
            lifecycle_phase: state.lifecycle_phase,
            revision: state.revision,
            deadline_utc_ms: state.deadline_utc_ms,
            ended_at_utc_ms: state.ended_at_utc_ms,
            waiter_wake: state.waiter_wake,
            waiter_wake_delivered: state.waiter_wake_delivered,
            owner_wake: state.owner_wake,
            owner_wake_delivered: state.owner_wake_delivered,
            waiter_wake_undeliverable: state.waiter_wake_undeliverable,
            owner_wake_undeliverable: state.owner_wake_undeliverable,
            waiter_wake_owner_not_found: state.waiter_wake_owner_not_found,
            owner_wake_owner_not_found: state.owner_wake_owner_not_found,
            evidence_baseline: state.evidence_baseline,
            judged_over_entries: state.judged_over_entries,
        }
    }
}

impl From<WorkWaitLifecycleMachineStateWire> for WorkWaitLifecycleMachineState {
    fn from(wire: WorkWaitLifecycleMachineStateWire) -> Self {
        Self {
            lifecycle_phase: wire.lifecycle_phase,
            revision: wire.revision,
            deadline_utc_ms: wire.deadline_utc_ms,
            ended_at_utc_ms: wire.ended_at_utc_ms,
            waiter_wake: wire.waiter_wake,
            waiter_wake_delivered: wire.waiter_wake_delivered,
            owner_wake: wire.owner_wake,
            owner_wake_delivered: wire.owner_wake_delivered,
            waiter_wake_undeliverable: wire.waiter_wake_undeliverable,
            owner_wake_undeliverable: wire.owner_wake_undeliverable,
            waiter_wake_owner_not_found: wire.waiter_wake_owner_not_found,
            owner_wake_owner_not_found: wire.owner_wake_owner_not_found,
            evidence_baseline: wire.evidence_baseline,
            judged_over_entries: wire.judged_over_entries,
        }
    }
}

impl serde::Serialize for WorkWaitLifecycleMachineState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        WorkWaitLifecycleMachineStateWire::from(self).serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for WorkWaitLifecycleMachineState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        WorkWaitLifecycleMachineStateWire::deserialize(deserializer).map(Self::from)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const DEADLINE: u64 = 1_000;

    fn apply(
        auth: &mut WorkWaitLifecycleMachineAuthority,
        input: WorkWaitLifecycleInput,
    ) -> WorkWaitLifecycleMachineTransition {
        WorkWaitLifecycleMachineMutator::apply(auth, input)
            .expect("an opened wait accepts every observation and report of its kind")
    }

    /// A wait for a close that goes on.
    fn opened() -> WorkWaitLifecycleMachineAuthority {
        let mut auth = WorkWaitLifecycleMachineAuthority::new();
        apply(
            &mut auth,
            WorkWaitLifecycleInput::Open {
                deadline_utc_ms: DEADLINE,
                evidence_baseline: None,
                over_entries: false,
            },
        );
        auth
    }

    /// A wait that timed out. It owes its waiter a wake, and the owner one
    /// too when `owner_holds_item`.
    fn timed_out(owner_holds_item: bool) -> WorkWaitLifecycleMachineAuthority {
        let mut auth = opened();
        let ended = apply(
            &mut auth,
            WorkWaitLifecycleInput::ObserveDeadline {
                observed_at_utc_ms: DEADLINE,
                owner_holds_item,
            },
        );
        assert_eq!(ended.to_phase, WorkWaitLifecycleState::TimedOut);
        assert_eq!(auth.state().owner_wake.is_some(), owner_holds_item);
        auth
    }

    /// A wait whose condition was met in time: it owes its waiter a wake and
    /// the owner none.
    fn satisfied() -> WorkWaitLifecycleMachineAuthority {
        let mut auth = opened();
        let ended = apply(
            &mut auth,
            WorkWaitLifecycleInput::ObserveConditionMet {
                at_utc_ms: DEADLINE - 1,
            },
        );
        assert_eq!(ended.to_phase, WorkWaitLifecycleState::Satisfied);
        auth
    }

    fn verdict(transition: &WorkWaitLifecycleMachineTransition) -> WorkWaitWakeDeliveryVerdict {
        match transition.effects.as_slice() {
            [WorkWaitLifecycleEffect::WakeDeliveryObserved { verdict }] => *verdict,
            other => panic!("one delivery verdict and nothing else, got {other:?}"),
        }
    }

    fn undeliverable(
        auth: &mut WorkWaitLifecycleMachineAuthority,
        recipient: WorkWaitWakeRecipient,
    ) -> WorkWaitWakeDeliveryVerdict {
        verdict(&apply(
            auth,
            WorkWaitLifecycleInput::RecordWakeUndeliverable { recipient },
        ))
    }

    fn delivered(
        auth: &mut WorkWaitLifecycleMachineAuthority,
        recipient: WorkWaitWakeRecipient,
    ) -> WorkWaitWakeDeliveryVerdict {
        verdict(&apply(
            auth,
            WorkWaitLifecycleInput::RecordWakeDelivered { recipient },
        ))
    }

    /// The four answers to a report that the waiter's wake can never be
    /// delivered: no wake is owed while the wait goes on; an owed wake ends,
    /// once; a second report finds it ended; a delivered wake stays
    /// delivered. The owner's wake is never touched.
    #[test]
    fn the_waiters_wake_ends_as_undeliverable_once() {
        // Not owed: the wait goes on.
        let mut waiting = opened();
        let before = waiting.state().clone();
        assert_eq!(
            undeliverable(&mut waiting, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::NotOwed
        );
        assert_eq!(waiting.state(), &before);

        // Owed: this report ends it.
        let mut auth = timed_out(true);
        let before = auth.state().clone();
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        assert!(ended.waiter_wake_undeliverable);
        assert!(
            !ended.waiter_wake_delivered,
            "a wake that ended undeliverable was not delivered"
        );
        assert_eq!(
            ended.waiter_wake, before.waiter_wake,
            "the wake that ended stays on record with its cause"
        );
        assert_eq!(
            ended.revision,
            before.revision + 1,
            "ending a wake changes the wait"
        );
        assert_eq!(ended.lifecycle_phase, WorkWaitLifecycleState::TimedOut);
        assert_eq!(
            (
                ended.owner_wake,
                ended.owner_wake_delivered,
                ended.owner_wake_undeliverable
            ),
            (before.owner_wake, false, false),
            "the owner's wake is still owed"
        );

        // Already undeliverable: nothing changes.
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(auth.state(), &ended);

        // Already delivered: a delivered wake is never labelled again.
        let mut auth = timed_out(true);
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::Recorded
        );
        let before = auth.state().clone();
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyDelivered
        );
        assert_eq!(auth.state(), &before);
    }

    /// The same four answers for the owner's wake, which only a timeout
    /// while an owner held the item owes. The waiter's wake is never
    /// touched.
    #[test]
    fn the_owners_wake_ends_as_undeliverable_once() {
        // Not owed: nobody held the item at the deadline, or the wait was
        // satisfied.
        for mut auth in [timed_out(false), satisfied(), opened()] {
            let before = auth.state().clone();
            assert_eq!(
                undeliverable(&mut auth, WorkWaitWakeRecipient::Owner),
                WorkWaitWakeDeliveryVerdict::NotOwed
            );
            assert_eq!(auth.state(), &before);
        }

        // Owed: this report ends it.
        let mut auth = timed_out(true);
        let before = auth.state().clone();
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Owner),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        assert!(ended.owner_wake_undeliverable);
        assert!(!ended.owner_wake_delivered);
        assert_eq!(ended.owner_wake, before.owner_wake);
        assert_eq!(ended.revision, before.revision + 1);
        assert_eq!(
            (
                ended.waiter_wake,
                ended.waiter_wake_delivered,
                ended.waiter_wake_undeliverable
            ),
            (before.waiter_wake, false, false),
            "the waiter's wake is still owed"
        );

        // Already undeliverable: nothing changes.
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Owner),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(auth.state(), &ended);

        // Already delivered: a delivered wake is never labelled again.
        let mut auth = timed_out(true);
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Owner),
            WorkWaitWakeDeliveryVerdict::Recorded
        );
        let before = auth.state().clone();
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Owner),
            WorkWaitWakeDeliveryVerdict::AlreadyDelivered
        );
        assert_eq!(auth.state(), &before);
    }

    /// A wake that ended undeliverable is never delivered afterwards: a
    /// delivery report for it changes nothing and says how the wake ended.
    /// The other recipient's wake is delivered as before.
    #[test]
    fn a_delivery_report_after_an_undeliverable_end_changes_nothing() {
        let mut auth = timed_out(true);
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(auth.state(), &ended);
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Owner),
            WorkWaitWakeDeliveryVerdict::Recorded,
            "the owner's wake is delivered as before"
        );
        assert!(auth.state().owner_wake_delivered);
        assert!(auth.state().waiter_wake_undeliverable);
        assert!(!auth.state().waiter_wake_delivered);

        let mut auth = timed_out(true);
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Owner),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Owner),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(auth.state(), &ended);
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::Recorded,
            "the waiter's wake is delivered as before"
        );
    }

    /// The wake a satisfied wait owes its waiter ends the same way; such a
    /// wait owes the owner nothing to end.
    #[test]
    fn a_satisfied_waits_waiter_wake_ends_as_undeliverable_once() {
        let mut auth = satisfied();
        let before = auth.state().clone();
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        assert!(ended.waiter_wake_undeliverable);
        assert_eq!(ended.revision, before.revision + 1);
        assert_eq!(ended.lifecycle_phase, WorkWaitLifecycleState::Satisfied);
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(auth.state(), &ended);

        let mut auth = satisfied();
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::Recorded
        );
        let before = auth.state().clone();
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyDelivered
        );
        assert_eq!(auth.state(), &before);
    }

    /// A stored state recovers only when each undeliverable wake was owed
    /// and no wake is both delivered and undeliverable.
    #[test]
    fn a_stored_undeliverable_wake_recovers_only_when_it_was_owed_and_not_delivered() {
        let mut never_owed = timed_out(false).state().clone();
        never_owed.owner_wake_undeliverable = true;
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(never_owed).is_err(),
            "an owner wake that was never owed cannot have ended undeliverable"
        );

        let mut still_waiting = opened().state().clone();
        still_waiting.waiter_wake_undeliverable = true;
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(still_waiting).is_err(),
            "a wait that goes on owes no wake that could have ended"
        );

        for recipient in [WorkWaitWakeRecipient::Waiter, WorkWaitWakeRecipient::Owner] {
            let mut auth = timed_out(true);
            assert_eq!(
                delivered(&mut auth, recipient),
                WorkWaitWakeDeliveryVerdict::Recorded
            );
            let mut both = auth.state().clone();
            match recipient {
                WorkWaitWakeRecipient::Waiter => both.waiter_wake_undeliverable = true,
                WorkWaitWakeRecipient::Owner => both.owner_wake_undeliverable = true,
            }
            assert!(
                WorkWaitLifecycleMachineAuthority::recover_from_state(both).is_err(),
                "no wake is both delivered and undeliverable ({recipient:?})"
            );
        }

        let mut auth = timed_out(true);
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        let recovered = WorkWaitLifecycleMachineAuthority::recover_from_state(ended.clone())
            .expect("a wake that ended undeliverable recovers");
        assert_eq!(recovered.state(), &ended);
    }

    /// The stored form of the state carries each undeliverable end, and a
    /// state stored before the members existed reads with both absent.
    #[test]
    fn the_stored_state_carries_an_undeliverable_end_and_reads_without_it() {
        let before = timed_out(true).state().clone();
        let mut stored = serde_json::to_value(&before).expect("state as JSON");
        let members = stored.as_object_mut().expect("a state is an object");
        members.remove("waiter_wake_undeliverable");
        members.remove("owner_wake_undeliverable");
        let read: WorkWaitLifecycleMachineState =
            serde_json::from_value(stored).expect("a state stored without the members reads");
        assert_eq!(read, before);
        assert!(!read.waiter_wake_undeliverable && !read.owner_wake_undeliverable);

        let mut auth = timed_out(true);
        undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter);
        let stored = serde_json::to_value(auth.state()).expect("state as JSON");
        assert_eq!(
            (
                &stored["waiter_wake_undeliverable"],
                &stored["owner_wake_undeliverable"]
            ),
            (&serde_json::json!(true), &serde_json::json!(false)),
            "{stored}"
        );
        let read: WorkWaitLifecycleMachineState =
            serde_json::from_value(stored).expect("the stored state reads");
        assert_eq!(&read, auth.state());
    }

    const AGE: u64 = WORK_WAIT_OWNER_NOT_FOUND_AGE_MS;

    fn owner_not_found(
        auth: &mut WorkWaitLifecycleMachineAuthority,
        recipient: WorkWaitWakeRecipient,
        observed_at_utc_ms: u64,
    ) -> WorkWaitWakeDeliveryVerdict {
        verdict(&apply(
            auth,
            WorkWaitLifecycleInput::RecordWakeOwnerNotFound {
                recipient,
                observed_at_utc_ms,
            },
        ))
    }

    /// The age is seven days, and the literal in the machine's guards is the
    /// named constant: a report one millisecond before the deadline plus the
    /// constant is too early, and one at it ends the wake.
    #[test]
    fn the_owner_not_found_age_is_seven_days_and_the_guards_hold_the_constant() {
        assert_eq!(AGE, 7 * 24 * 60 * 60 * 1000);
        let mut auth = timed_out(true);
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE - 1),
            WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly
        );
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
        );
    }

    /// The answers to a report that the waiter's owner cannot be found: no
    /// wake is owed while the wait goes on; before the deadline plus the age
    /// the wake stays owed and nothing changes, however often it is
    /// reported; at the age it ends, once, with its own mark; a second
    /// report finds it ended. The owner's wake is never touched. The age is
    /// counted from the deadline, not from when the wait ended.
    #[test]
    fn the_waiters_wake_ends_as_owner_not_found_only_at_the_age_and_once() {
        // Not owed: the wait goes on, however late the report.
        let mut waiting = opened();
        let before = waiting.state().clone();
        assert_eq!(
            owner_not_found(
                &mut waiting,
                WorkWaitWakeRecipient::Waiter,
                DEADLINE + 10 * AGE
            ),
            WorkWaitWakeDeliveryVerdict::NotOwed
        );
        assert_eq!(waiting.state(), &before);

        // Too early: nothing changes, the revision included.
        let mut auth = timed_out(true);
        let before = auth.state().clone();
        for observed_at in [0, DEADLINE, DEADLINE + 1, DEADLINE + AGE - 1] {
            assert_eq!(
                owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, observed_at),
                WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly,
                "observed at {observed_at}"
            );
            assert_eq!(auth.state(), &before, "observed at {observed_at}");
        }

        // At the age: this report ends it.
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
        );
        let ended = auth.state().clone();
        assert!(ended.waiter_wake_owner_not_found);
        assert!(
            !ended.waiter_wake_delivered && !ended.waiter_wake_undeliverable,
            "a wake that ended so was neither delivered nor undeliverable"
        );
        assert_eq!(
            ended.waiter_wake, before.waiter_wake,
            "the wake that ended stays on record with its cause"
        );
        assert_eq!(ended.revision, before.revision + 1);
        assert_eq!(ended.lifecycle_phase, WorkWaitLifecycleState::TimedOut);
        assert_eq!(
            (
                ended.owner_wake,
                ended.owner_wake_delivered,
                ended.owner_wake_undeliverable,
                ended.owner_wake_owner_not_found
            ),
            (before.owner_wake, false, false, false),
            "the owner's wake is still owed"
        );

        // Already ended: nothing changes, early or late.
        for observed_at in [DEADLINE, DEADLINE + AGE, DEADLINE + 2 * AGE] {
            assert_eq!(
                owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, observed_at),
                WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound
            );
            assert_eq!(auth.state(), &ended);
        }

        // A satisfied wait's waiter wake ends the same way: the age runs
        // from the deadline, though the wait ended before it.
        let mut auth = satisfied();
        let before = auth.state().clone();
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE - 1),
            WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly
        );
        assert_eq!(auth.state(), &before);
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
        );
        assert!(auth.state().waiter_wake_owner_not_found);
        assert_eq!(auth.state().revision, before.revision + 1);
        assert_eq!(
            auth.state().lifecycle_phase,
            WorkWaitLifecycleState::Satisfied
        );
    }

    /// The same for the owner's wake, which only a timeout while an owner
    /// held the item owes. The waiter's wake is never touched.
    #[test]
    fn the_owners_wake_ends_as_owner_not_found_only_at_the_age_and_once() {
        for mut auth in [timed_out(false), satisfied(), opened()] {
            let before = auth.state().clone();
            assert_eq!(
                owner_not_found(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + 2 * AGE),
                WorkWaitWakeDeliveryVerdict::NotOwed
            );
            assert_eq!(auth.state(), &before);
        }

        let mut auth = timed_out(true);
        let before = auth.state().clone();
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + AGE - 1),
            WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly
        );
        assert_eq!(auth.state(), &before);
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + AGE + 5),
            WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
        );
        let ended = auth.state().clone();
        assert!(ended.owner_wake_owner_not_found);
        assert!(!ended.owner_wake_delivered && !ended.owner_wake_undeliverable);
        assert_eq!(ended.revision, before.revision + 1);
        assert_eq!(
            (
                ended.waiter_wake,
                ended.waiter_wake_delivered,
                ended.waiter_wake_undeliverable,
                ended.waiter_wake_owner_not_found
            ),
            (before.waiter_wake, false, false, false),
            "the waiter's wake is still owed"
        );
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + 3 * AGE),
            WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound
        );
        assert_eq!(auth.state(), &ended);

        // The waiter's wake of the same wait is delivered as before.
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::Recorded
        );
        assert!(auth.state().waiter_wake_delivered);
        assert!(auth.state().owner_wake_owner_not_found);
    }

    /// A wake has one end. One that was delivered, or ended as
    /// undeliverable, is never relabelled by a report that its owner is not
    /// found, however late; and one that ended because its owner was never
    /// found is neither delivered nor labelled undeliverable afterwards.
    #[test]
    fn a_wake_that_ended_one_way_is_never_relabelled() {
        for recipient in [WorkWaitWakeRecipient::Waiter, WorkWaitWakeRecipient::Owner] {
            // Delivered first.
            let mut auth = timed_out(true);
            assert_eq!(
                delivered(&mut auth, recipient),
                WorkWaitWakeDeliveryVerdict::Recorded
            );
            let before = auth.state().clone();
            assert_eq!(
                owner_not_found(&mut auth, recipient, DEADLINE + 2 * AGE),
                WorkWaitWakeDeliveryVerdict::AlreadyDelivered,
                "{recipient:?}"
            );
            assert_eq!(auth.state(), &before, "{recipient:?}");

            // Undeliverable first.
            let mut auth = timed_out(true);
            assert_eq!(
                undeliverable(&mut auth, recipient),
                WorkWaitWakeDeliveryVerdict::EndedUndeliverable
            );
            let before = auth.state().clone();
            assert_eq!(
                owner_not_found(&mut auth, recipient, DEADLINE + 2 * AGE),
                WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable,
                "{recipient:?}"
            );
            assert_eq!(auth.state(), &before, "{recipient:?}");

            // Owner not found first.
            let mut auth = timed_out(true);
            assert_eq!(
                owner_not_found(&mut auth, recipient, DEADLINE + AGE),
                WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
            );
            let before = auth.state().clone();
            assert_eq!(
                delivered(&mut auth, recipient),
                WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound,
                "{recipient:?}"
            );
            assert_eq!(
                undeliverable(&mut auth, recipient),
                WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound,
                "{recipient:?}"
            );
            assert_eq!(auth.state(), &before, "{recipient:?}");
        }

        // The same for the waiter's wake of a satisfied wait.
        let mut auth = satisfied();
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
        );
        let before = auth.state().clone();
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound
        );
        assert_eq!(
            undeliverable(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound
        );
        assert_eq!(auth.state(), &before);
    }

    /// A stored state recovers only when each wake that ended because its
    /// owner was never found was owed and has no second end.
    #[test]
    fn a_stored_owner_not_found_wake_recovers_only_when_it_was_owed_and_has_no_other_end() {
        let mut never_owed = timed_out(false).state().clone();
        never_owed.owner_wake_owner_not_found = true;
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(never_owed).is_err(),
            "an owner wake that was never owed cannot have ended"
        );

        let mut still_waiting = opened().state().clone();
        still_waiting.waiter_wake_owner_not_found = true;
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(still_waiting).is_err(),
            "a wait that goes on owes no wake that could have ended"
        );

        for recipient in [WorkWaitWakeRecipient::Waiter, WorkWaitWakeRecipient::Owner] {
            let mut auth = timed_out(true);
            assert_eq!(
                delivered(&mut auth, recipient),
                WorkWaitWakeDeliveryVerdict::Recorded
            );
            let mut both = auth.state().clone();
            match recipient {
                WorkWaitWakeRecipient::Waiter => both.waiter_wake_owner_not_found = true,
                WorkWaitWakeRecipient::Owner => both.owner_wake_owner_not_found = true,
            }
            assert!(
                WorkWaitLifecycleMachineAuthority::recover_from_state(both).is_err(),
                "no wake is both delivered and ended as owner not found ({recipient:?})"
            );

            let mut auth = timed_out(true);
            assert_eq!(
                undeliverable(&mut auth, recipient),
                WorkWaitWakeDeliveryVerdict::EndedUndeliverable
            );
            let mut both = auth.state().clone();
            match recipient {
                WorkWaitWakeRecipient::Waiter => both.waiter_wake_owner_not_found = true,
                WorkWaitWakeRecipient::Owner => both.owner_wake_owner_not_found = true,
            }
            assert!(
                WorkWaitLifecycleMachineAuthority::recover_from_state(both).is_err(),
                "no wake is both undeliverable and ended as owner not found ({recipient:?})"
            );
        }

        let mut auth = timed_out(true);
        assert_eq!(
            owner_not_found(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
        );
        let ended = auth.state().clone();
        let recovered = WorkWaitLifecycleMachineAuthority::recover_from_state(ended.clone())
            .expect("a wake that ended as owner not found recovers");
        assert_eq!(recovered.state(), &ended);
    }

    /// The stored form of the state carries each owner-not-found end, and a
    /// state stored before the members existed reads with both absent.
    #[test]
    fn the_stored_state_carries_an_owner_not_found_end_and_reads_without_it() {
        let before = timed_out(true).state().clone();
        let mut stored = serde_json::to_value(&before).expect("state as JSON");
        let members = stored.as_object_mut().expect("a state is an object");
        assert!(members.remove("waiter_wake_owner_not_found").is_some());
        assert!(members.remove("owner_wake_owner_not_found").is_some());
        let read: WorkWaitLifecycleMachineState =
            serde_json::from_value(stored).expect("a state stored without the members reads");
        assert_eq!(read, before);
        assert!(!read.waiter_wake_owner_not_found && !read.owner_wake_owner_not_found);

        let mut auth = timed_out(true);
        owner_not_found(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + AGE);
        let stored = serde_json::to_value(auth.state()).expect("state as JSON");
        assert_eq!(
            (
                &stored["waiter_wake_owner_not_found"],
                &stored["owner_wake_owner_not_found"]
            ),
            (&serde_json::json!(false), &serde_json::json!(true)),
            "{stored}"
        );
        let read: WorkWaitLifecycleMachineState =
            serde_json::from_value(stored).expect("the stored state reads");
        assert_eq!(&read, auth.state());
    }

    fn never_delivered_here(
        auth: &mut WorkWaitLifecycleMachineAuthority,
        recipient: WorkWaitWakeRecipient,
        observed_at_utc_ms: u64,
    ) -> WorkWaitWakeDeliveryVerdict {
        verdict(&apply(
            auth,
            WorkWaitLifecycleInput::RecordWakeNeverDeliveredHere {
                recipient,
                observed_at_utc_ms,
            },
        ))
    }

    /// The answers to a report that a host holds the recipient of a wake and
    /// will never deliver it: no wake is owed while the wait goes on; before
    /// the deadline plus the age the wake stays owed and nothing changes,
    /// however often it is reported; at the age it ends, once, as
    /// undeliverable and not as a wake whose owner was never found; a second
    /// report finds it ended so. The age is the one of a wake whose owner no
    /// host finds, counted from the deadline.
    #[test]
    fn a_wake_its_host_never_delivers_ends_as_undeliverable_only_at_the_age_and_once() {
        // Not owed: the wait goes on, however late the report.
        let mut waiting = opened();
        let before = waiting.state().clone();
        assert_eq!(
            never_delivered_here(
                &mut waiting,
                WorkWaitWakeRecipient::Waiter,
                DEADLINE + 10 * AGE
            ),
            WorkWaitWakeDeliveryVerdict::NotOwed
        );
        assert_eq!(waiting.state(), &before);

        // Too early: nothing changes, the revision included.
        let mut auth = timed_out(true);
        let before = auth.state().clone();
        for observed_at in [0, DEADLINE, DEADLINE + 1, DEADLINE + AGE - 1] {
            assert_eq!(
                never_delivered_here(&mut auth, WorkWaitWakeRecipient::Waiter, observed_at),
                WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly,
                "observed at {observed_at}"
            );
            assert_eq!(auth.state(), &before, "observed at {observed_at}");
        }

        // At the age: this report ends it, as undeliverable.
        assert_eq!(
            never_delivered_here(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        assert!(ended.waiter_wake_undeliverable);
        assert!(
            !ended.waiter_wake_delivered && !ended.waiter_wake_owner_not_found,
            "the end is the undeliverable one: the owner was found"
        );
        assert_eq!(
            ended.waiter_wake, before.waiter_wake,
            "the wake that ended stays on record with its cause"
        );
        assert_eq!(ended.revision, before.revision + 1);
        assert_eq!(ended.lifecycle_phase, WorkWaitLifecycleState::TimedOut);
        assert_eq!(
            (
                ended.owner_wake,
                ended.owner_wake_delivered,
                ended.owner_wake_undeliverable,
                ended.owner_wake_owner_not_found
            ),
            (before.owner_wake, false, false, false),
            "the owner's wake is still owed"
        );

        // Already ended: nothing changes, early or late.
        for observed_at in [DEADLINE, DEADLINE + AGE, DEADLINE + 2 * AGE] {
            assert_eq!(
                never_delivered_here(&mut auth, WorkWaitWakeRecipient::Waiter, observed_at),
                WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
            );
            assert_eq!(auth.state(), &ended);
        }

        // A satisfied wait's waiter wake ends the same way.
        let mut auth = satisfied();
        let before = auth.state().clone();
        assert_eq!(
            never_delivered_here(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE - 1),
            WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly
        );
        assert_eq!(auth.state(), &before);
        assert_eq!(
            never_delivered_here(&mut auth, WorkWaitWakeRecipient::Waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        assert!(auth.state().waiter_wake_undeliverable);
        assert!(!auth.state().waiter_wake_owner_not_found);
        assert_eq!(auth.state().revision, before.revision + 1);
        assert_eq!(
            auth.state().lifecycle_phase,
            WorkWaitLifecycleState::Satisfied
        );

        // The owner's wake, which only a timeout while an owner held the
        // item owes: not owed otherwise, and ended the same way.
        for mut auth in [timed_out(false), satisfied(), opened()] {
            let before = auth.state().clone();
            assert_eq!(
                never_delivered_here(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + AGE),
                WorkWaitWakeDeliveryVerdict::NotOwed
            );
            assert_eq!(auth.state(), &before);
        }
        let mut auth = timed_out(true);
        let before = auth.state().clone();
        assert_eq!(
            never_delivered_here(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + AGE - 1),
            WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly
        );
        assert_eq!(auth.state(), &before);
        assert_eq!(
            never_delivered_here(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        assert!(auth.state().owner_wake_undeliverable);
        assert!(!auth.state().owner_wake_owner_not_found);
        assert!(
            !auth.state().waiter_wake_undeliverable,
            "the waiter's wake is still owed"
        );
        assert_eq!(
            never_delivered_here(&mut auth, WorkWaitWakeRecipient::Owner, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
    }

    /// A report that a host never delivers a wake relabels no wake that
    /// ended another way, at the age or before it: one that was delivered
    /// stays delivered, one that ended as undeliverable stays so, and one
    /// that ended because its owner was never found stays so. And a wake
    /// this report ended is undeliverable for every later report.
    #[test]
    fn a_report_that_a_host_never_delivers_a_wake_relabels_no_ended_wake() {
        let waiter = WorkWaitWakeRecipient::Waiter;

        let mut auth = timed_out(true);
        assert_eq!(
            delivered(&mut auth, waiter),
            WorkWaitWakeDeliveryVerdict::Recorded
        );
        let ended = auth.state().clone();
        for observed_at in [DEADLINE, DEADLINE + AGE] {
            assert_eq!(
                never_delivered_here(&mut auth, waiter, observed_at),
                WorkWaitWakeDeliveryVerdict::AlreadyDelivered
            );
            assert_eq!(auth.state(), &ended);
        }

        let mut auth = timed_out(true);
        assert_eq!(
            undeliverable(&mut auth, waiter),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        for observed_at in [DEADLINE, DEADLINE + AGE] {
            assert_eq!(
                never_delivered_here(&mut auth, waiter, observed_at),
                WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
            );
            assert_eq!(auth.state(), &ended);
        }

        let mut auth = timed_out(true);
        assert_eq!(
            owner_not_found(&mut auth, waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
        );
        let ended = auth.state().clone();
        for observed_at in [DEADLINE, DEADLINE + AGE] {
            assert_eq!(
                never_delivered_here(&mut auth, waiter, observed_at),
                WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound
            );
            assert_eq!(auth.state(), &ended);
        }

        let mut auth = timed_out(true);
        assert_eq!(
            never_delivered_here(&mut auth, waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let ended = auth.state().clone();
        assert_eq!(
            owner_not_found(&mut auth, waiter, DEADLINE + 2 * AGE),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(
            delivered(&mut auth, waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(
            undeliverable(&mut auth, waiter),
            WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable
        );
        assert_eq!(auth.state(), &ended);
    }

    /// The evidence count the opening commit of a wait for evidence read.
    const BASELINE: u64 = 3;

    /// A wait for evidence that goes on.
    fn opened_for_evidence() -> WorkWaitLifecycleMachineAuthority {
        let mut auth = WorkWaitLifecycleMachineAuthority::new();
        apply(
            &mut auth,
            WorkWaitLifecycleInput::Open {
                deadline_utc_ms: DEADLINE,
                evidence_baseline: Some(BASELINE),
                over_entries: false,
            },
        );
        assert_eq!(auth.state().evidence_baseline, Some(BASELINE));
        auth
    }

    fn evidence_count(
        auth: &mut WorkWaitLifecycleMachineAuthority,
        evidence_count: u64,
    ) -> WorkWaitLifecycleMachineTransition {
        apply(
            auth,
            WorkWaitLifecycleInput::ObserveEvidenceCount {
                evidence_count,
                at_utc_ms: DEADLINE - 1,
            },
        )
    }

    fn item_closed(
        auth: &mut WorkWaitLifecycleMachineAuthority,
    ) -> WorkWaitLifecycleMachineTransition {
        apply(
            auth,
            WorkWaitLifecycleInput::ObserveItemClosed {
                at_utc_ms: DEADLINE - 1,
            },
        )
    }

    /// The one evidence verdict of a transition, and the wake causes it says
    /// are owed, the waiter's and the owner's.
    fn evidence_verdict(
        transition: &WorkWaitLifecycleMachineTransition,
    ) -> (
        WorkWaitEvidenceVerdict,
        Vec<WorkWaitWakeCause>,
        Vec<WorkWaitWakeCause>,
    ) {
        let mut verdicts = Vec::new();
        let mut to_waiter = Vec::new();
        let mut to_owner = Vec::new();
        for effect in &transition.effects {
            match effect {
                WorkWaitLifecycleEffect::WaitEvidenceObserved { verdict } => {
                    verdicts.push(*verdict);
                }
                WorkWaitLifecycleEffect::WaiterWakeOwed { reason } => to_waiter.push(*reason),
                WorkWaitLifecycleEffect::OwnerWakeOwed { reason } => to_owner.push(*reason),
                other => panic!("an evidence observation emitted {other:?}"),
            }
        }
        match verdicts.as_slice() {
            [verdict] => (*verdict, to_waiter, to_owner),
            other => panic!("one evidence verdict, got {other:?}"),
        }
    }

    /// A wait for evidence is satisfied by the first observed count above
    /// the count its opening commit read, once, and owes its waiter one wake
    /// and the owner none. A count at or below the baseline changes nothing.
    #[test]
    fn an_evidence_count_above_the_baseline_satisfies_the_wait_once() {
        let mut auth = opened_for_evidence();
        let waiting = auth.state().clone();
        for not_above in [0, BASELINE - 1, BASELINE] {
            let observed = evidence_count(&mut auth, not_above);
            assert_eq!(
                evidence_verdict(&observed),
                (WorkWaitEvidenceVerdict::NoNewEvidence, vec![], vec![]),
                "a count of {not_above} against a baseline of {BASELINE}"
            );
            assert_eq!(observed.to_phase, WorkWaitLifecycleState::Waiting);
            assert_eq!(auth.state(), &waiting);
        }

        let observed = evidence_count(&mut auth, BASELINE + 1);
        assert_eq!(
            evidence_verdict(&observed),
            (
                WorkWaitEvidenceVerdict::Satisfied,
                vec![WorkWaitWakeCause::ConditionMet],
                vec![]
            )
        );
        assert_eq!(observed.to_phase, WorkWaitLifecycleState::Satisfied);
        let ended = auth.state().clone();
        assert_eq!(ended.waiter_wake, Some(WorkWaitWakeCause::ConditionMet));
        assert_eq!(ended.owner_wake, None);
        assert_eq!(ended.ended_at_utc_ms, Some(DEADLINE - 1));
        assert_eq!(ended.evidence_baseline, Some(BASELINE));
        assert_eq!(ended.revision, waiting.revision + 1);

        // Once: more evidence, the close of the item and the deadline find
        // the wait ended and owe nothing.
        assert_eq!(
            evidence_verdict(&evidence_count(&mut auth, BASELINE + 2)),
            (WorkWaitEvidenceVerdict::AlreadySatisfied, vec![], vec![])
        );
        assert_eq!(
            evidence_verdict(&item_closed(&mut auth)),
            (WorkWaitEvidenceVerdict::AlreadySatisfied, vec![], vec![])
        );
        let late = apply(
            &mut auth,
            WorkWaitLifecycleInput::ObserveDeadline {
                observed_at_utc_ms: DEADLINE,
                owner_holds_item: true,
            },
        );
        assert!(
            matches!(
                late.effects.as_slice(),
                [WorkWaitLifecycleEffect::WaitDeadlineObserved {
                    verdict: WorkWaitDeadlineVerdict::AlreadySatisfied
                }]
            ),
            "{:?}",
            late.effects
        );
        assert_eq!(auth.state(), &ended);
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Owner),
            WorkWaitWakeDeliveryVerdict::NotOwed
        );
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::Recorded
        );
    }

    /// The close of the item ends a wait for evidence, not by its deadline
    /// and not as satisfied: the wait is in phase ItemClosed, the waiter is
    /// owed one wake whose cause says the item closed first, and the owner
    /// none. Evidence, a close and the deadline observed afterwards change
    /// nothing.
    #[test]
    fn the_close_of_the_item_ends_a_wait_for_evidence_with_the_close_first_cause() {
        let mut auth = opened_for_evidence();
        let waiting = auth.state().clone();
        let closed = item_closed(&mut auth);
        assert_eq!(
            evidence_verdict(&closed),
            (
                WorkWaitEvidenceVerdict::ItemClosedFirst,
                vec![WorkWaitWakeCause::ItemClosedFirst],
                vec![]
            )
        );
        assert_eq!(closed.to_phase, WorkWaitLifecycleState::ItemClosed);
        let ended = auth.state().clone();
        assert_eq!(ended.lifecycle_phase, WorkWaitLifecycleState::ItemClosed);
        assert_eq!(ended.waiter_wake, Some(WorkWaitWakeCause::ItemClosedFirst));
        assert_eq!(ended.owner_wake, None);
        assert_eq!(ended.ended_at_utc_ms, Some(DEADLINE - 1));
        assert_eq!(ended.revision, waiting.revision + 1);

        assert_eq!(
            evidence_verdict(&evidence_count(&mut auth, BASELINE + 1)),
            (WorkWaitEvidenceVerdict::AlreadyItemClosed, vec![], vec![])
        );
        assert_eq!(
            evidence_verdict(&item_closed(&mut auth)),
            (WorkWaitEvidenceVerdict::AlreadyItemClosed, vec![], vec![])
        );
        let late = apply(
            &mut auth,
            WorkWaitLifecycleInput::ObserveDeadline {
                observed_at_utc_ms: DEADLINE,
                owner_holds_item: true,
            },
        );
        assert!(
            matches!(
                late.effects.as_slice(),
                [WorkWaitLifecycleEffect::WaitDeadlineObserved {
                    verdict: WorkWaitDeadlineVerdict::AlreadyItemClosed
                }]
            ),
            "{:?}",
            late.effects
        );
        assert_eq!(auth.state(), &ended);
        assert_eq!(
            serde_json::to_value(&ended).expect("state as JSON")["lifecycle_phase"],
            serde_json::json!("item_closed")
        );

        let recovered = WorkWaitLifecycleMachineAuthority::recover_from_state(ended.clone())
            .expect("a wait for evidence that its item's close ended recovers");
        assert_eq!(recovered.state(), &ended);
        assert_eq!(
            delivered(&mut auth, WorkWaitWakeRecipient::Waiter),
            WorkWaitWakeDeliveryVerdict::Recorded
        );
    }

    /// The deadline of a wait for evidence passes as any wait's does: the
    /// waiter and the owner who holds the item are owed one wake each, and
    /// evidence or a close observed afterwards find the wait timed out.
    #[test]
    fn a_wait_for_evidence_times_out_as_a_wait_for_a_close_does() {
        let mut auth = opened_for_evidence();
        let ended_by_deadline = apply(
            &mut auth,
            WorkWaitLifecycleInput::ObserveDeadline {
                observed_at_utc_ms: DEADLINE,
                owner_holds_item: true,
            },
        );
        assert_eq!(ended_by_deadline.to_phase, WorkWaitLifecycleState::TimedOut);
        let ended = auth.state().clone();
        assert_eq!(ended.waiter_wake, Some(WorkWaitWakeCause::DeadlinePassed));
        assert_eq!(ended.owner_wake, Some(WorkWaitWakeCause::DeadlinePassed));

        assert_eq!(
            evidence_verdict(&evidence_count(&mut auth, BASELINE + 1)),
            (WorkWaitEvidenceVerdict::AlreadyTimedOut, vec![], vec![])
        );
        assert_eq!(
            evidence_verdict(&item_closed(&mut auth)),
            (WorkWaitEvidenceVerdict::AlreadyTimedOut, vec![], vec![])
        );
        assert_eq!(auth.state(), &ended);
    }

    /// Each kind of wait refuses the inputs of the other kind in every
    /// phase, and a refused input changes nothing: a wait for a close holds
    /// no baseline to judge a count by and its item's close is its
    /// condition; a wait for evidence is never ended as "condition met" by a
    /// report of a close.
    #[test]
    fn each_kind_of_wait_refuses_the_inputs_of_the_other_kind() {
        for mut for_a_close in [opened(), satisfied(), timed_out(true)] {
            let before = for_a_close.state().clone();
            for (name, input) in [
                (
                    "ObserveEvidenceCount",
                    WorkWaitLifecycleInput::ObserveEvidenceCount {
                        evidence_count: BASELINE + 1,
                        at_utc_ms: DEADLINE - 1,
                    },
                ),
                (
                    "ObserveItemClosed",
                    WorkWaitLifecycleInput::ObserveItemClosed {
                        at_utc_ms: DEADLINE - 1,
                    },
                ),
            ] {
                assert!(
                    WorkWaitLifecycleMachineMutator::apply(&mut for_a_close, input).is_err(),
                    "a wait for a close in {:?} took {name}",
                    before.lifecycle_phase
                );
                assert_eq!(for_a_close.state(), &before);
            }
        }

        let mut ended_by_evidence = opened_for_evidence();
        evidence_count(&mut ended_by_evidence, BASELINE + 1);
        let mut timed_out_for_evidence = opened_for_evidence();
        apply(
            &mut timed_out_for_evidence,
            WorkWaitLifecycleInput::ObserveDeadline {
                observed_at_utc_ms: DEADLINE,
                owner_holds_item: false,
            },
        );
        for mut for_evidence in [
            opened_for_evidence(),
            ended_by_evidence,
            timed_out_for_evidence,
        ] {
            let before = for_evidence.state().clone();
            assert!(
                WorkWaitLifecycleMachineMutator::apply(
                    &mut for_evidence,
                    WorkWaitLifecycleInput::ObserveConditionMet {
                        at_utc_ms: DEADLINE - 1,
                    },
                )
                .is_err(),
                "a wait for evidence in {:?} took a report that its condition is met",
                before.lifecycle_phase
            );
            assert_eq!(for_evidence.state(), &before);
        }
    }

    /// The stored state of a wait for a close does not carry the baseline,
    /// so it is the state a build without the member wrote, and a state
    /// stored without the member reads as a wait for a close. The stored
    /// state of a wait for evidence carries its baseline.
    #[test]
    fn the_stored_state_carries_the_baseline_only_for_a_wait_for_evidence() {
        for for_a_close in [opened(), satisfied(), timed_out(true)] {
            let stored = serde_json::to_value(for_a_close.state()).expect("state as JSON");
            assert!(
                stored.get("evidence_baseline").is_none(),
                "a wait for a close stores no baseline: {stored}"
            );
            let read: WorkWaitLifecycleMachineState =
                serde_json::from_value(stored).expect("a state stored without the member reads");
            assert_eq!(&read, for_a_close.state());
            assert_eq!(read.evidence_baseline, None);
        }

        let mut for_evidence = opened_for_evidence();
        for step in 0..2 {
            let stored = serde_json::to_value(for_evidence.state()).expect("state as JSON");
            assert_eq!(
                stored["evidence_baseline"],
                serde_json::json!(BASELINE),
                "{stored}"
            );
            let read: WorkWaitLifecycleMachineState =
                serde_json::from_value(stored).expect("the stored state reads");
            assert_eq!(&read, for_evidence.state());
            if step == 0 {
                item_closed(&mut for_evidence);
            }
        }
    }

    /// A stored state recovers only when its baseline belongs to an opened
    /// wait, its close-first cause to a wait that its item's close ended
    /// (phase ItemClosed, or a satisfied wait for a close over entries), and
    /// phase ItemClosed to a wait for evidence with that cause.
    #[test]
    fn a_stored_state_recovers_only_with_a_baseline_and_a_close_first_cause_that_fit() {
        let mut never_opened = WorkWaitLifecycleMachineAuthority::new().state().clone();
        never_opened.evidence_baseline = Some(BASELINE);
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(never_opened).is_err(),
            "a wait that was never opened holds no baseline"
        );

        let mut for_a_close = satisfied().state().clone();
        for_a_close.waiter_wake = Some(WorkWaitWakeCause::ItemClosedFirst);
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(for_a_close).is_err(),
            "a wait for a close never ends because its item closed first"
        );

        let mut timed_out_for_evidence = opened_for_evidence();
        apply(
            &mut timed_out_for_evidence,
            WorkWaitLifecycleInput::ObserveDeadline {
                observed_at_utc_ms: DEADLINE,
                owner_holds_item: false,
            },
        );
        let mut relabelled = timed_out_for_evidence.state().clone();
        relabelled.waiter_wake = Some(WorkWaitWakeCause::ItemClosedFirst);
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(relabelled).is_err(),
            "a timeout's wake never says the close came first"
        );

        // A wait for evidence that a count satisfied never carries the
        // close-first cause: satisfied means its condition was met.
        let mut met = opened_for_evidence();
        evidence_count(&mut met, BASELINE + 1);
        let mut relabelled = met.state().clone();
        relabelled.waiter_wake = Some(WorkWaitWakeCause::ItemClosedFirst);
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(relabelled).is_err(),
            "a satisfied wait for evidence was not ended by its item's close"
        );

        // Phase ItemClosed belongs to a wait for evidence with that cause.
        let mut closed = opened_for_evidence();
        item_closed(&mut closed);
        let mut without_a_baseline = closed.state().clone();
        without_a_baseline.evidence_baseline = None;
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(without_a_baseline).is_err(),
            "only a wait for evidence ends in phase ItemClosed"
        );
        let mut another_cause = closed.state().clone();
        another_cause.waiter_wake = Some(WorkWaitWakeCause::ConditionMet);
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(another_cause).is_err(),
            "phase ItemClosed says the item closed first"
        );

        let waiting = opened_for_evidence().state().clone();
        let recovered = WorkWaitLifecycleMachineAuthority::recover_from_state(waiting.clone())
            .expect("a wait for evidence that goes on recovers");
        assert_eq!(recovered.state(), &waiting);
    }

    /// A wait for evidence that its item's close ended (phase ItemClosed)
    /// owes its waiter one wake and the owner none, and every report about
    /// that wake is answered as in phase Satisfied: it is delivered once,
    /// or ends as undeliverable once, or ends because its owner was never
    /// found once the age has passed, and a wake that ended one way is
    /// never relabelled.
    #[test]
    fn the_waiters_wake_of_a_wait_its_items_close_ended_ends_as_a_satisfied_waits_does() {
        let waiter = WorkWaitWakeRecipient::Waiter;
        let owner = WorkWaitWakeRecipient::Owner;
        let closed = || {
            let mut auth = opened_for_evidence();
            item_closed(&mut auth);
            assert_eq!(
                auth.state().lifecycle_phase,
                WorkWaitLifecycleState::ItemClosed
            );
            auth
        };

        // The owner is owed nothing, whatever is reported.
        let mut auth = closed();
        let before = auth.state().clone();
        assert_eq!(
            delivered(&mut auth, owner),
            WorkWaitWakeDeliveryVerdict::NotOwed
        );
        assert_eq!(
            undeliverable(&mut auth, owner),
            WorkWaitWakeDeliveryVerdict::NotOwed
        );
        assert_eq!(
            owner_not_found(&mut auth, owner, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::NotOwed
        );
        assert_eq!(
            never_delivered_here(&mut auth, owner, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::NotOwed
        );
        assert_eq!(auth.state(), &before);

        // Delivered, once.
        assert_eq!(
            delivered(&mut auth, waiter),
            WorkWaitWakeDeliveryVerdict::Recorded
        );
        let after = auth.state().clone();
        assert_eq!(after.lifecycle_phase, WorkWaitLifecycleState::ItemClosed);
        assert!(after.waiter_wake_delivered);
        for verdict in [
            delivered(&mut auth, waiter),
            undeliverable(&mut auth, waiter),
            owner_not_found(&mut auth, waiter, DEADLINE + AGE),
            never_delivered_here(&mut auth, waiter, DEADLINE + AGE),
        ] {
            assert_eq!(verdict, WorkWaitWakeDeliveryVerdict::AlreadyDelivered);
        }
        assert_eq!(auth.state(), &after);

        // Undeliverable, once.
        let mut auth = closed();
        assert_eq!(
            undeliverable(&mut auth, waiter),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        let after = auth.state().clone();
        for verdict in [
            delivered(&mut auth, waiter),
            undeliverable(&mut auth, waiter),
            owner_not_found(&mut auth, waiter, DEADLINE + AGE),
            never_delivered_here(&mut auth, waiter, DEADLINE + AGE),
        ] {
            assert_eq!(verdict, WorkWaitWakeDeliveryVerdict::AlreadyUndeliverable);
        }
        assert_eq!(auth.state(), &after);

        // Owner not found: too early before the age, ended at it, once.
        let mut auth = closed();
        let before = auth.state().clone();
        assert_eq!(
            owner_not_found(&mut auth, waiter, DEADLINE + AGE - 1),
            WorkWaitWakeDeliveryVerdict::OwnerNotFoundTooEarly
        );
        assert_eq!(auth.state(), &before);
        assert_eq!(
            owner_not_found(&mut auth, waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedOwnerNotFound
        );
        let after = auth.state().clone();
        for verdict in [
            delivered(&mut auth, waiter),
            undeliverable(&mut auth, waiter),
            owner_not_found(&mut auth, waiter, DEADLINE + 2 * AGE),
            never_delivered_here(&mut auth, waiter, DEADLINE + 2 * AGE),
        ] {
            assert_eq!(verdict, WorkWaitWakeDeliveryVerdict::AlreadyOwnerNotFound);
        }
        assert_eq!(auth.state(), &after);

        // Never delivered here: too early before the age, then it ends as
        // undeliverable.
        let mut auth = closed();
        let before = auth.state().clone();
        assert_eq!(
            never_delivered_here(&mut auth, waiter, DEADLINE + AGE - 1),
            WorkWaitWakeDeliveryVerdict::NeverDeliveredHereTooEarly
        );
        assert_eq!(auth.state(), &before);
        assert_eq!(
            never_delivered_here(&mut auth, waiter, DEADLINE + AGE),
            WorkWaitWakeDeliveryVerdict::EndedUndeliverable
        );
        assert!(auth.state().waiter_wake_undeliverable);
        assert_eq!(
            auth.state().lifecycle_phase,
            WorkWaitLifecycleState::ItemClosed
        );
    }

    /// A wait judged over its item's entries that goes on: for a close when
    /// `evidence_baseline` is `None`, for evidence otherwise.
    fn opened_over_entries(evidence_baseline: Option<u64>) -> WorkWaitLifecycleMachineAuthority {
        let mut auth = WorkWaitLifecycleMachineAuthority::new();
        apply(
            &mut auth,
            WorkWaitLifecycleInput::Open {
                deadline_utc_ms: DEADLINE,
                evidence_baseline,
                over_entries: true,
            },
        );
        assert!(auth.state().judged_over_entries);
        assert_eq!(auth.state().evidence_baseline, evidence_baseline);
        auth
    }

    /// A wait for a close judged over entries has two endings before its
    /// deadline, and the waiter's wake says which: the entries met the
    /// condition (`ConditionMet`), or the item itself closed
    /// (`ItemClosedFirst`). Whichever comes first stands, and it takes no
    /// evidence count.
    #[test]
    fn a_wait_for_a_close_over_entries_tells_the_entries_end_from_the_items_close() {
        // The entries met the condition.
        let mut met = opened_over_entries(None);
        let ended = apply(
            &mut met,
            WorkWaitLifecycleInput::ObserveConditionMet {
                at_utc_ms: DEADLINE - 1,
            },
        );
        assert_eq!(ended.to_phase, WorkWaitLifecycleState::Satisfied);
        assert_eq!(
            met.state().waiter_wake,
            Some(WorkWaitWakeCause::ConditionMet)
        );
        let after = met.state().clone();
        assert_eq!(
            evidence_verdict(&item_closed(&mut met)),
            (WorkWaitEvidenceVerdict::AlreadySatisfied, vec![], vec![]),
            "the item's close after the entries' end changes nothing"
        );
        assert_eq!(met.state(), &after);

        // The item itself closed first: the wait stays in phase Satisfied,
        // and its cause tells it from the entries meeting the condition.
        let mut closed = opened_over_entries(None);
        let waiting = closed.state().clone();
        assert_eq!(
            evidence_verdict(&item_closed(&mut closed)),
            (
                WorkWaitEvidenceVerdict::ItemClosedFirst,
                vec![WorkWaitWakeCause::ItemClosedFirst],
                vec![]
            )
        );
        let after = closed.state().clone();
        assert_eq!(after.lifecycle_phase, WorkWaitLifecycleState::Satisfied);
        assert_eq!(after.waiter_wake, Some(WorkWaitWakeCause::ItemClosedFirst));
        assert_eq!(after.owner_wake, None);
        assert_eq!(after.revision, waiting.revision + 1);
        let late = apply(
            &mut closed,
            WorkWaitLifecycleInput::ObserveConditionMet {
                at_utc_ms: DEADLINE - 1,
            },
        );
        assert!(
            matches!(
                late.effects.as_slice(),
                [WorkWaitLifecycleEffect::WaitConditionObserved {
                    verdict: WorkWaitConditionVerdict::AlreadySatisfied
                }]
            ),
            "{:?}",
            late.effects
        );
        assert_eq!(closed.state(), &after);
        let recovered = WorkWaitLifecycleMachineAuthority::recover_from_state(after.clone())
            .expect("a wait over entries that its item's close ended recovers");
        assert_eq!(recovered.state(), &after);

        // It holds no baseline to judge a count by.
        let mut waiting = opened_over_entries(None);
        let before = waiting.state().clone();
        assert!(
            WorkWaitLifecycleMachineMutator::apply(
                &mut waiting,
                WorkWaitLifecycleInput::ObserveEvidenceCount {
                    evidence_count: 1,
                    at_utc_ms: DEADLINE - 1,
                },
            )
            .is_err(),
            "a wait for a close over entries took an evidence count"
        );
        assert_eq!(waiting.state(), &before);
    }

    /// A wait for evidence judged over entries ends by a count above its
    /// baseline (Satisfied, `ConditionMet`) or by the close of the item
    /// itself (phase ItemClosed, `ItemClosedFirst`), as a wait for evidence
    /// on the item does.
    #[test]
    fn a_wait_for_evidence_over_entries_ends_by_a_count_or_by_the_items_close() {
        let mut met = opened_over_entries(Some(BASELINE));
        assert_eq!(
            evidence_verdict(&evidence_count(&mut met, BASELINE)),
            (WorkWaitEvidenceVerdict::NoNewEvidence, vec![], vec![])
        );
        assert_eq!(
            evidence_verdict(&evidence_count(&mut met, BASELINE + 1)),
            (
                WorkWaitEvidenceVerdict::Satisfied,
                vec![WorkWaitWakeCause::ConditionMet],
                vec![]
            )
        );

        let mut closed = opened_over_entries(Some(BASELINE));
        assert_eq!(
            evidence_verdict(&item_closed(&mut closed)),
            (
                WorkWaitEvidenceVerdict::ItemClosedFirst,
                vec![WorkWaitWakeCause::ItemClosedFirst],
                vec![]
            )
        );
        assert!(closed.state().judged_over_entries);
        assert_eq!(
            closed.state().lifecycle_phase,
            WorkWaitLifecycleState::ItemClosed
        );
        assert_eq!(
            met.state().lifecycle_phase,
            WorkWaitLifecycleState::Satisfied
        );
    }

    /// The stored state carries `judged_over_entries` only for a wait judged
    /// over entries: a wait on the item itself does not write the member,
    /// and a state stored without it reads as a wait on the item. A stored
    /// state that is judged over entries and was never opened does not
    /// recover.
    #[test]
    fn the_stored_state_says_a_wait_is_judged_over_entries_only_when_it_is() {
        for on_the_item in [opened(), opened_for_evidence()] {
            let stored = serde_json::to_value(on_the_item.state()).expect("state as JSON");
            assert!(
                stored.get("judged_over_entries").is_none(),
                "a wait on the item stores no such member: {stored}"
            );
            let read: WorkWaitLifecycleMachineState =
                serde_json::from_value(stored).expect("a state stored without the member reads");
            assert_eq!(&read, on_the_item.state());
            assert!(!read.judged_over_entries);
        }
        for over_entries in [
            opened_over_entries(None),
            opened_over_entries(Some(BASELINE)),
        ] {
            let stored = serde_json::to_value(over_entries.state()).expect("state as JSON");
            assert_eq!(
                stored["judged_over_entries"],
                serde_json::json!(true),
                "{stored}"
            );
            let read: WorkWaitLifecycleMachineState =
                serde_json::from_value(stored).expect("the stored state reads");
            assert_eq!(&read, over_entries.state());
        }

        let mut never_opened = WorkWaitLifecycleMachineAuthority::new().state().clone();
        never_opened.judged_over_entries = true;
        assert!(
            WorkWaitLifecycleMachineAuthority::recover_from_state(never_opened).is_err(),
            "a wait that was never opened is not judged over entries"
        );
    }
}
