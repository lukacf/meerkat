//! The idle scan: the reads of one idle observation that may let it say that
//! a running mob is idle.
//!
//! The observation runs the scan only on a running mob with admission open
//! and no foreground lease, whose released busy counts are idle and whose
//! machine holds nothing. Those counts and the machine's held work are read
//! before the passes, and that equals a read after them: only the actor's
//! own step changes them, and the actor is inside the observation for the
//! whole scan. The released path (the busy counts, the native work read,
//! the idle close's decision) reads none of this evidence but one fact:
//! the idle close and the last-owner close count the work guard's open
//! guards with their runs, from the counter itself.
//!
//! ONE ATTEMPT, in this order:
//!
//! 1. the session service's read of removed session actors, the work guard's
//!    reading and the work set's length;
//! 2. PASS ONE over every roster member: its inbox snapshot, then the
//!    runtime's quiescence read of its session with the same comms runtime
//!    object;
//! 3. PASS TWO, the same reads of the same objects;
//! 4. the work guard's reading and the work set's length again, the removed
//!    session actors again, and the members' operations as the mob's
//!    operations adapter binds them (a try of its lock, never a wait);
//! 5. for a member whose session is not registered with the runtime, the
//!    store's answer for that session, under the observation's one bound;
//! 6. the facts the actor, its tasks and its loops recorded for the scan
//!    (`idle_marks`): first the inbox hand-over marks, each marked object's
//!    inbox read itself, and after them the work guard's reading and the
//!    work set's length a third time; then the other marks; and the actor's
//!    own tables;
//! 7. LAST, the commands queued behind the observation.
//!
//! WHAT THE MOB HANDED TO A MEMBER'S INBOX. The member read of the two
//! passes reads the comms runtime object the provisioner hands out now. An
//! item the mob handed over earlier may sit in another object (the session
//! handle was replaced since). Every such object is marked where the mob
//! learned it (`idle_marks`), by a weak reference, and step 6 reads each
//! marked object ITSELF through that reference, once per attempt, whichever
//! object it is (no object is skipped for being the member's current one,
//! and no address is compared): its inbox not empty or claimed is that
//! member's work; empty, the mark has ended, on two conditions. One: the
//! mob's own accounting shows no work task and no guarded work in flight
//! (which may still put an item into an object it resolved earlier):
//! otherwise the mark stands and counts nothing, the mob's own work
//! answering busy. That accounting is read at steps 1 and 4, before the
//! marked objects, and once more after them: a hand-over that is neither
//! the actor's own step nor a task its busy counts hold (no such task runs
//! beside the scan) is raised under a work guard taken before the raise
//! (`idle_marks`), so a guard taken since step 4, or one still open, may
//! stand between its raise and its send. Then the attempt ends no
//! hand-over mark, and where the guard's total moved it is unstable and is
//! repeated like any other unstable attempt: an observation whose attempts
//! run out that way answers `unstable`, never idle. Two: the session was
//! read beside the object. A member
//! read of the attempt that covered the session counts its work. Where
//! none covered it, only the runtime's answer NOT REGISTERED ends the
//! mark: that one read comes after the two passes and is no part of their
//! comparison. Registered and not quiet is that session's work (the item
//! the object no longer holds may be the one its drain took); registered
//! and quiet, and no answer, the mark stands as
//! `peer_delivery_unconfirmed`. Unreadable,
//! `member_inbox_unread`. A marked object that is gone can no longer be
//! read: `peer_delivery_unconfirmed` for that member until its incarnation
//! has ended, which the scan tells by what it learned of the session in the
//! same attempt: its session reads not registered (in both passes of a
//! member read, or by the runtime asked without waiting where no member
//! read covered it), or, by a member read, registered under another
//! registration than the mark's. A member being off the roster ends no
//! mark by itself: its session may still be registered and take what was
//! handed to it, so its marked object is read like any other until the
//! runtime holds no registration of the session. ONE FACT OF THE MOB'S OWN
//! ends such marks without asking anybody: the terminal of a retirement
//! that archived the member's session (MobMachine's
//! `ObserveMemberRetirementArchived` with the disposal `Archived`). The
//! actor's step that commits it ends that session's hand-over marks and its
//! session marks (`idle_marks`), so a mob whose last member was retired,
//! which hosts no member to ask the runtime through, keeps none of them. And no mark ends that
//! the mob raised again after the attempt read the marks: that hand-over
//! came after what the attempt read of the object. And for a session no
//! member read covers no mark of any kind ends at the runtime's FIRST
//! ending answer: that answer is one sample taken after the two passes,
//! so the attempt that reads it keeps the mark and repeats, and the next
//! attempt, whose passes read every member again, ends the mark when it
//! reads the same. A mark raised where the
//! registration could not be read without waiting takes the one the first
//! scan finds, and ends at the next change. A marked object that is the
//! member's current one has its inbox counters in that member's generation
//! through the two passes; any other marked object is read at step 6 only.
//!
//! THE MEMBERS' OPERATIONS, BY IDENTITY. A seated member is an operation
//! that stands in the registry of the session that owns it: the session
//! that seated it, or the member's own session (a mob's start binds every
//! member under its own session; an owner that is another session is a fact
//! of the seating, which no recovery and no later start restores). It is no
//! work of that session, and the runtime's read leaves
//! it out of the open operations and returns it by its source. For every
//! session the scan reads as registered, in both passes, those sources are
//! matched against the sources of the members this mob's adapter binds to
//! that session ([`match_member_operations`]): a standing operation that is
//! no member's of this mob is a member of another mob whose work this
//! observation does not read (`owned_mob_members_unread`); a member of this
//! mob with no standing operation, where the session shows no operation in
//! flight either, is `member_operation_missing`. The adapter's bindings are
//! taken by a try of their lock: a holder of that lock can read an
//! operations registry under it, and the scan does not wait for another
//! caller's read. A miss leaves the match unmade for the attempt, the
//! attempt is repeated like an unstable one, and a miss the repeats do not
//! cure answers `member_work_unvalidated`.
//!
//! A member's GENERATION is what only moves forward: the four counters of
//! its inbox (entries ever enqueued, entries handed off, claims acquired,
//! runtime handovers), its registration witness and the runtime's quiescence
//! generation. The answer may be idle only if every read found nothing, each
//! member's generation is the same in both passes, the guard's total is
//! unchanged with nothing open at either end, and the retained exits' total
//! is unchanged: then each member's state held from the end of pass one to
//! the start of pass two, one interval common to all members. Anything that
//! moved answers `unstable`. An attempt whose only obstacle is one a repeat
//! can cure (`unstable`, a missed try of the adapter's bindings, or a mark's
//! first ending read) is repeated, [`IDLE_SCAN_ATTEMPTS`] attempts at most
//! in one observation. A first ending read counts only inside the
//! observation that made it: before its first attempt every observation
//! forgets the ones the last observation remembered.
//!
//! WHAT THE SCAN WAITS ON. One step reads a store, under a bound: the store
//! read of step 5 runs under what is left of
//! [`UNREGISTERED_MEMBER_WORK_READ_BOUND`], one deadline for the whole
//! observation, repeats included. A member's quiescence read waits for one
//! lock only, the session's operations registry, by an async sleep and for
//! no longer than the runtime's stated bound for it (a writer holds that
//! lock while it applies or commits a transition, not while the store
//! writes; past the bound the read says so);
//! the reads made for the marks do not wait at all, and the
//! operations adapter's bindings are tried, never waited for. Three awaits
//! have NO bound in this file: the roster read (the roster's lock), the
//! lookup of each member's comms runtime (once per observation) and the
//! inbox snapshot of a member and of a marked object (the comms runtime's
//! own read, which can wait on a lock of that object). Each waits for as
//! long as its holder holds it, and the actor waits with it, being inside
//! the observation. They are left so on purpose: a bound here would put a
//! timer beside every member read of every pass and make the answer depend
//! on it, and a caller that needs its answer within a time bounds the
//! whole observation instead (the hosted surface does, by
//! `MOB_STANDING_ANSWER_BOUND` in `meerkat-mob-mcp`, and then answers that
//! the observation timed out, never idle).
//!
//! CAUSES THAT DO NOT PASS BY THEMSELVES. Most causes end when what they
//! name ends. These stand longer, by the code as it is:
//!
//! - `detached_work_lost` is read from the work guard's `lost`, which
//!   never falls (`work_guard`): one lost guard keeps the cause on every
//!   later observation for the rest of this actor's life. That is
//!   intended: the work ended with nobody seeing how, and no later read
//!   can show that what it had started is done. A mob built anew counts
//!   from zero.
//! - `owned_mob_members_unread` stands while the registry of a session of
//!   this mob holds the standing operation of a member of another mob (THE
//!   MEMBERS' OPERATIONS, above): from that member's seating by a member of
//!   this mob until the member ends, or until that session is registered
//!   anew, whichever comes first. The runtime keeps only terminal operation
//!   records across a recovery, and a start of the other mob binds its
//!   member under the member's own session, so nothing puts the operation
//!   back. After this mob was unloaded and loaded again, or the process
//!   restarted, the cause is therefore gone and this observation can read
//!   idle while that member is still seated in its own mob. This
//!   observation never read that mob's work; only the cause's presence
//!   changes.
//! - `aborted_task_left_work` stands until the runtime holds no
//!   registration of the marked session: for a member that stays, as long
//!   as it stays registered. An aborted flow run of which the marks hold
//!   no record (`idle_marks`) marks EVERY roster member that has a
//!   session, and each of those marks stands until that member's
//!   registration has ended.
//! - A session mark (`aborted_task_left_work`, `previous_attachment_
//!   cleanup`, `inputs_owed_to_no_registration`) of a session no member
//!   read covers ends only on the runtime's own answer, and the runtime is
//!   asked through the comms runtime of a member hosted here: with no
//!   runtime adapter, or with no member hosted here, it cannot be asked
//!   and the mark never ends. A hand-over mark of such a session is asked
//!   through its own marked object first, so it is held the same way only
//!   once that object is gone.
//!
//! REMOVED SESSION ACTORS. A session actor that was removed may still be
//! exiting; that is work until it has exited. The service-wide read is asked
//! at both ends of every attempt of every observation, so it covers an exit
//! that was pending when this actor was born and a removal made later by a
//! task that is not this actor's: no separate read at the actor's birth and
//! no remembered total are needed. A pending exit under a session this actor
//! bound, or tried to bind, to an identity is accounted work; any other
//! pending exit cannot be told from another mob's and answers
//! `session_exit_unread`, with one log line per such session for this
//! actor's life.

use super::*;
use crate::runtime::admission_close::{MobAccountedWork, MobUnread};
use crate::runtime::idle_marks::{IdleScanMarks, IdleScanMarksSnapshot, SessionMarkKind};
use meerkat_core::ops_lifecycle::OperationSource;

/// How many times one observation runs the scan while the only thing that
/// keeps its answer from idle is evidence that moved under it, a missed try
/// of the operations adapter's bindings, or a mark's first ending read.
pub(in crate::runtime) const IDLE_SCAN_ATTEMPTS: usize = 3;

/// The bound of the store reads of ONE observation: every read of a member
/// whose session is not registered with the runtime runs under what is left
/// of it, and a repeat of the scan gets no fresh bound.
pub(in crate::runtime) const UNREGISTERED_MEMBER_WORK_READ_BOUND: Duration = Duration::from_secs(2);

/// What a scan that ran found: the work it accounted for and what it could
/// not read. The fields are private and only this module builds one, so the
/// one place that builds an observation (`MobOwnership::observe`) can tell
/// an observation whose scan ran from one whose scan did not: the second
/// has no such value to give.
pub(in crate::runtime) struct IdleScanResult {
    accounted: MobAccountedWork,
    unread: MobUnread,
}

impl IdleScanResult {
    /// The scan's accounted work and unread evidence, for the observation
    /// that carries them.
    pub(in crate::runtime) fn into_parts(self) -> (MobAccountedWork, MobUnread) {
        (self.accounted, self.unread)
    }
}

/// What the scan keeps on the actor between observations.
#[derive(Default)]
pub(in crate::runtime) struct IdleScanState {
    /// Every session this actor has bound, or tried to bind, to an identity
    /// and whose removed actor may still be exiting. An id enters: at each
    /// observation, for every session on the roster; where a spawn names
    /// the session it is admitted for, before it completes; and where the
    /// machine's published state records a session bound to a member (the
    /// last two through [`IdleScanMarks::note_bound_session`]). It is
    /// dropped only by a scan that finds the session off the roster, no
    /// exit pending under it, and no work task or guarded work open (so no
    /// owner of this actor is still removing it).
    bound_sessions: BTreeSet<SessionId>,
    /// Sessions of pending exits this actor never bound that were logged
    /// already: one line per session for this actor's life.
    logged_unbound_exits: BTreeSet<SessionId>,
}

/// The one store-read deadline of an observation.
#[derive(Debug, Default)]
pub(in crate::runtime) struct StoreReadBudget {
    deadline: Option<Instant>,
}

impl StoreReadBudget {
    /// What is left of the bound at `now`, taking the deadline at the first
    /// ask. `None` once it is spent: the store is not asked again.
    pub(in crate::runtime) fn remaining(&mut self, now: Instant) -> Option<Duration> {
        let deadline = *self
            .deadline
            .get_or_insert_with(|| now + UNREGISTERED_MEMBER_WORK_READ_BOUND);
        let remaining = deadline.saturating_duration_since(now);
        (!remaining.is_zero()).then_some(remaining)
    }
}

/// One roster member as the scan asks it.
struct ScanMember {
    /// The session the roster names for the member, hosted here or not.
    session_id: Option<SessionId>,
    ask: ScanAsk,
}

enum ScanAsk {
    /// The machine records a placement: the member runs on a host.
    Placed,
    /// The machine holds the member Dormant (its materialization phase).
    /// The scan runs only when the machine owes no boot work, and a wake in
    /// flight holds the member Waking, not Dormant: so no wake is owed or
    /// under way, and the member is not asked. Its session's durable work
    /// is read from the store, as for any session the runtime does not
    /// hold (step 5).
    Dormant,
    /// The mob has no runtime adapter: no member is read.
    NoRuntime,
    /// A member hosted here with no session, or whose comms runtime the
    /// provisioner does not hand out: its inbox cannot be read.
    NoInbox,
    /// A member hosted here: the ONE comms runtime object both passes read.
    Local { comms: Arc<dyn CoreCommsRuntime> },
}

/// What only moves forward for one member.
#[derive(Clone, PartialEq, Default)]
struct MemberGeneration {
    /// Entries ever enqueued (`total_count + handed_off_count`), entries
    /// handed off, claims acquired, runtime handovers.
    inbox: Option<[u64; 4]>,
    /// The runtime's registration witness of the session, when registered.
    registration: Option<meerkat_runtime::RuntimeSessionRegistrationWitness>,
    /// The runtime's quiescence generation, when registered.
    runtime: Option<u64>,
}

/// Whether a registered session's live channel work is something this
/// observation does not vouch for, from the session machine's fact of the
/// replay a live channel's close detaches.
///
/// Not a cause: no live open was ever admitted for the registration; the
/// channel went away on a path that detaches no replay; or the replay of
/// the last close ended cleanly (every row it held was applied). Nothing a
/// close detached is then in flight or missing.
///
/// A cause: a channel is open or a close's replay is still running (the
/// runtime's read is not quiet then either, so the member's work is
/// accounted beside it), the last replay did not end cleanly (a row of the
/// closed channel is not in the transcript, or whether every row landed is
/// not known), or a value this build does not know.
fn live_channel_unread(replay: meerkat_runtime::SessionLiveCloseReplay) -> bool {
    use meerkat_runtime::SessionLiveCloseReplay as Replay;
    !matches!(
        replay,
        Replay::NeverOpened | Replay::NoneBegun | Replay::EndedCleanly
    )
}

/// One pass's read of one local member.
#[derive(Default)]
struct MemberSample {
    generation: MemberGeneration,
    /// The inbox is not empty, or the runtime shows unfinished work.
    work: bool,
    /// `work` for another reason than a member the session is seating or
    /// retiring: the inbox is not empty, or the runtime shows unfinished
    /// work with those member operations left out.
    own_work: bool,
    /// The inbox did not answer, or no drain task serves this runtime.
    inbox_unread: bool,
    /// The runtime's read was unavailable or incomplete.
    work_unvalidated: bool,
    /// The runtime holds no registration of the session.
    not_registered: bool,
    /// The session's live channel work is not vouched for by the read
    /// ([`live_channel_unread`]).
    live_unread: bool,
    /// The member operations standing in the session's registry, when the
    /// session read registered.
    standing: Option<StandingRead>,
}

/// What a registered session's read says of the member operations its
/// registry holds.
struct StandingRead {
    /// The source of every member operation standing (running) there; `None`
    /// for one the registry holds without a source.
    sources: Vec<Option<OperationSource>>,
    /// The session shows an operation in flight (provisioning, running or
    /// retiring; a standing member operation is none of them).
    operations_open: bool,
}

/// What the match of one session's standing member operations against this
/// mob's members found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MemberMatch {
    /// Standing operations that are no member's of this mob, or have no
    /// source: members of another mob seated under the session.
    owned_mob_members: usize,
    /// Members of this mob bound to the session whose operation is not
    /// standing there, while the session shows no operation in flight.
    operations_missing: usize,
}

impl MemberMatch {
    fn max(self, other: Self) -> Self {
        Self {
            owned_mob_members: self.owned_mob_members.max(other.owned_mob_members),
            operations_missing: self.operations_missing.max(other.operations_missing),
        }
    }
}

/// Match, by identity, the member operations standing in one session's
/// registry against `expected`, the sources of the members this mob's
/// adapter binds to that session.
///
/// A member of this mob whose operation is not standing is not counted
/// missing while the session shows an operation in flight: a member being
/// provisioned or retired is such an operation, and the session then reads
/// as work.
fn match_member_operations(expected: &[&OperationSource], standing: &StandingRead) -> MemberMatch {
    let owned_mob_members = standing
        .sources
        .iter()
        .filter(|source| match source {
            Some(source) => !expected.contains(&source),
            None => true,
        })
        .count();
    let operations_missing = if standing.operations_open {
        0
    } else {
        expected
            .iter()
            .filter(|member| {
                !standing
                    .sources
                    .iter()
                    .any(|source| source.as_ref() == Some(**member))
            })
            .count()
    };
    MemberMatch {
        owned_mob_members,
        operations_missing,
    }
}

/// What the store answered for a session the runtime does not hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum UnregisteredWork {
    HoldsWork,
    Nothing,
    /// The session is registered after all: it changed under the scan.
    Changed,
    NotReadable,
}

/// What the two reads of a dormant member's session add to the
/// observation: the store's answer for its durable work, and whether a
/// live channel's close replay of the session is still outstanding in the
/// process. An outstanding replay is the live channel cause whatever the
/// store says: rows of a closed channel may still be written.
fn dormant_member_evidence(
    replay_outstanding: bool,
    work: UnregisteredWork,
    accounted: &mut MobAccountedWork,
    unread: &mut MobUnread,
) {
    if replay_outstanding {
        unread.live_channel_unread = unread.live_channel_unread.saturating_add(1);
    }
    match work {
        UnregisteredWork::HoldsWork => {
            accounted.durable_unregistered_work =
                accounted.durable_unregistered_work.saturating_add(1);
        }
        UnregisteredWork::Nothing => {}
        UnregisteredWork::Changed => unread.unstable = true,
        UnregisteredWork::NotReadable => {
            unread.sessions_not_readable = unread.sessions_not_readable.saturating_add(1);
        }
    }
}

/// What a marked object's inbox read as at step 6.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkedInbox {
    /// Nothing queued and no claim outstanding.
    Empty,
    /// An item is queued, or a claim is outstanding.
    Holds,
    /// The inbox did not answer a snapshot.
    Unreadable,
    /// The object is gone: its inbox can no longer be read.
    Gone,
}

/// What one inbox hand-over mark says in one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandoverVerdict {
    /// The mark has ended and is cleared.
    Ended,
    /// The member has work in the marked object's inbox.
    Work,
    /// The marked object's inbox could not be read.
    InboxUnread,
    /// Nothing ends the mark and nothing counts it: the marked object is
    /// gone and the incarnation has not ended, or it reads empty beside a
    /// session no member read covered, which the runtime still holds,
    /// quiet, or could not answer for.
    Unconfirmed,
    /// The marked object's inbox reads empty while the mob still holds
    /// work of its own, which may yet put an item there: the mark stands
    /// and counts nothing (the mob's own work already answers busy).
    Stands,
    /// The runtime answered "not registered" for a session no member read
    /// covered, and no earlier attempt of this observation had read that
    /// for this mark: the mark would have ended. It stands for this attempt, which repeats,
    /// and ends when the next attempt reads the same.
    EndsOnTheNextRead,
}

/// What one attempt knows of an inbox hand-over mark's session.
enum MarkSession<'a, W> {
    /// A member read of this attempt covered the session, and that read
    /// counts the session's own work: whether both passes found no
    /// registration, and the registration read otherwise.
    Covered {
        not_registered: bool,
        registration: Option<&'a W>,
    },
    /// No member read covered it, and the runtime, asked without waiting,
    /// holds no registration of the session. `read_before`: an earlier
    /// attempt read the same for this mark at its present count of raises.
    NotRegistered { read_before: bool },
    /// No member read covered it, and the runtime's read, asked with the
    /// marked object, answered registered: that object is the registered
    /// session's inbox, whatever the registration. Quiet, or with
    /// unfinished work.
    Registered { quiet: bool },
    /// No member read covered it, and the runtime could not be asked or
    /// gave neither answer.
    Unanswered,
}

// A value of references and flags: copied, whatever `W` is.
impl<W> Clone for MarkSession<'_, W> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<W> Copy for MarkSession<'_, W> {}

/// Decide one inbox hand-over mark. `marked` is the registration the mark
/// carries; `session` is what this attempt learned of the mark's session.
/// `mob_holds_work` says that the mob's own accounting shows a work task or
/// guarded work in flight.
///
/// A member being off the roster ends nothing by itself: its session may
/// still be registered and take what was handed to it.
///
/// A member read that covered the session counts the session's own work
/// in both passes: beside it an empty object ends the mark, and so does
/// no registration, or another one than the mark's.
///
/// Where no member read covered the session, the runtime's one answer is
/// taken after the two passes and is no part of their comparison, so it
/// ends a mark only by saying NOT REGISTERED (the one answer the second
/// probe, a member's object, can give too), and only the second time:
/// the first such answer for a mark ends nothing, the attempt repeats,
/// and the next attempt, whose passes read every member again, ends the
/// mark when it reads the same. While it answers registered
/// (it does so only when asked with the object the session's drain
/// serves, so the marked object is that session's inbox under whatever
/// registration), the mark never ends. An item and an unreadable inbox
/// count as they do everywhere. For an empty inbox, in this order: while
/// the mob holds work the mark stands and counts nothing, as in every
/// arm; else it is that session's work when the read is not quiet (the
/// item may be the one its drain took); else it stands as unconfirmed.
/// With no answer the mark stands as unconfirmed.
///
/// A mark this verdict ends is still kept when the mob raised it again
/// after the attempt read the marks (`settle_inbox_handovers`).
fn handover_verdict<W: PartialEq>(
    on_roster: bool,
    inbox: MarkedInbox,
    marked: Option<&W>,
    session: MarkSession<'_, W>,
    mob_holds_work: bool,
) -> HandoverVerdict {
    let incarnation_ended = match session {
        MarkSession::Covered {
            not_registered,
            registration,
        } => {
            not_registered
                || matches!((marked, registration), (Some(marked), Some(current)) if marked != current)
        }
        MarkSession::NotRegistered { .. } => true,
        MarkSession::Registered { .. } | MarkSession::Unanswered => false,
    };
    let verdict = if !on_roster && incarnation_ended {
        HandoverVerdict::Ended
    } else {
        match inbox {
            MarkedInbox::Empty if mob_holds_work => HandoverVerdict::Stands,
            MarkedInbox::Empty if incarnation_ended => HandoverVerdict::Ended,
            MarkedInbox::Empty => match session {
                MarkSession::Covered { .. } | MarkSession::NotRegistered { .. } => {
                    HandoverVerdict::Ended
                }
                MarkSession::Registered { quiet: false } => HandoverVerdict::Work,
                MarkSession::Registered { quiet: true } | MarkSession::Unanswered => {
                    HandoverVerdict::Unconfirmed
                }
            },
            MarkedInbox::Holds => HandoverVerdict::Work,
            MarkedInbox::Unreadable => HandoverVerdict::InboxUnread,
            MarkedInbox::Gone if incarnation_ended => HandoverVerdict::Ended,
            MarkedInbox::Gone => HandoverVerdict::Unconfirmed,
        }
    };
    // The runtime's first "not registered" ends nothing in its own attempt.
    if verdict == HandoverVerdict::Ended
        && matches!(session, MarkSession::NotRegistered { read_before: false })
    {
        return HandoverVerdict::EndsOnTheNextRead;
    }
    verdict
}

/// What one attempt learned of one local member's registration, for the
/// marks that stand or clear on it.
struct MemberRegistration {
    /// The witness of pass two, when the session read registered.
    registration: Option<meerkat_runtime::RuntimeSessionRegistrationWitness>,
    /// Both passes found no registration.
    not_registered: bool,
    /// The store's answer, when it was asked.
    store: Option<UnregisteredWork>,
}

/// One attempt's answer.
struct ScanAttempt {
    accounted: MobAccountedWork,
    unread: MobUnread,
    /// The try of the operations adapter's bindings missed, so the members'
    /// operations of a session that read registered were not matched.
    bindings_missed: bool,
    /// The marks that stand in this attempt only because the runtime's
    /// answer that would end them was read for the first time, for a
    /// session no member read covered: each under its own cause. The
    /// next attempt that reads the same ends them.
    first_reads: MobUnread,
}

impl ScanAttempt {
    /// Whether the only thing between this answer and idle is one a repeat
    /// can cure: evidence that moved under the scan (`unstable`), a missed
    /// try of the adapter's bindings, or a mark's first ending read.
    fn only_passing(&self) -> bool {
        let mut rest = self.unread;
        rest.unstable = false;
        (self.unread.unstable || self.bindings_missed || !self.first_reads.is_none())
            && rest.is_none()
            && self.accounted.is_none()
    }
}

impl MobActor {
    /// Run the idle scan (see the module documentation) and answer what it
    /// accounted for and what it could not read. `command_rx` is the actor's
    /// own queue: its length is read last.
    ///
    /// Without a runtime adapter no member is read (`no_runtime_adapter`);
    /// the actor's own accounting is read all the same, so work it shows
    /// still answers busy.
    pub(super) async fn idle_scan(
        &mut self,
        command_rx: &mpsc::Receiver<RoutedMobCommand>,
    ) -> IdleScanResult {
        let runtime = self.runtime_adapter.clone();
        let members = self.idle_scan_members(runtime.is_some()).await;
        // Every session on the roster is one this actor bound, and so is
        // every session recorded bound since the last observation.
        let marks = Arc::clone(&self.idle_marks);
        // A first ending read counts only inside the observation that made
        // it: what the last observation remembered is forgotten here, so
        // this one's first attempt ends no mark on the runtime's answer
        // alone.
        marks.forget_first_ending_reads();
        let noted = marks.snapshot();
        self.idle_scan_state.bound_sessions.extend(
            members
                .iter()
                .filter_map(|member| member.session_id.clone()),
        );
        self.idle_scan_state
            .bound_sessions
            .extend(noted.bound_sessions.iter().cloned());
        let taken: Vec<SessionId> = noted.bound_sessions.iter().cloned().collect();
        marks.clear_bound_sessions(&taken);
        if noted.aborted_task_concerns_every_member {
            // An aborted task whose members nothing names: every roster
            // member that has a session is concerned, however it is asked
            // at this scan (hosted here and read, placed, dormant, or
            // without a readable inbox).
            marks.resolve_aborted_task_members(
                members
                    .iter()
                    .filter_map(|member| member.session_id.clone()),
            );
        }
        let mut budget = StoreReadBudget::default();
        let mut refused_inputs = BTreeSet::new();
        let mut attempt = 1;
        let answer = loop {
            let answer = self
                .idle_scan_attempt(
                    &runtime,
                    &members,
                    attempt,
                    &mut budget,
                    &mut refused_inputs,
                    command_rx,
                )
                .await;
            if attempt >= IDLE_SCAN_ATTEMPTS || !answer.only_passing() {
                break answer;
            }
            attempt += 1;
        };
        let mut unread = answer.unread;
        if answer.bindings_missed {
            // The members' operations were not matched: not validated.
            unread.member_work_unvalidated = unread.member_work_unvalidated.saturating_add(1);
        }
        // The marks a first ending read kept standing in the last attempt
        // (the attempts ran out, or another obstacle stands beside them):
        // each under its own cause.
        let first = answer.first_reads;
        unread.aborted_task_left_work = unread
            .aborted_task_left_work
            .saturating_add(first.aborted_task_left_work);
        unread.previous_attachment_cleanup = unread
            .previous_attachment_cleanup
            .saturating_add(first.previous_attachment_cleanup);
        unread.inputs_owed_to_no_registration = unread
            .inputs_owed_to_no_registration
            .saturating_add(first.inputs_owed_to_no_registration);
        unread.peer_delivery_unconfirmed = unread
            .peer_delivery_unconfirmed
            .saturating_add(first.peer_delivery_unconfirmed);
        for (session_id, input_id) in refused_inputs {
            tracing::warn!(
                mob_id = %self.definition.id,
                session_id = %session_id,
                input_id = %input_id,
                "the idle scan could not validate a member's work: the session authority \
                 refused the terminality of an input it holds"
            );
        }
        IdleScanResult {
            accounted: answer.accounted,
            unread,
        }
    }

    /// The roster's members as the scan asks them, each local member with
    /// the one comms runtime object the whole observation reads.
    async fn idle_scan_members(&self, has_runtime: bool) -> Vec<ScanMember> {
        let entries: Vec<(MemberRef, Option<SessionId>, bool, bool)> = {
            let roster = self.roster.read().await;
            let state = self.dsl_authority.state();
            roster
                .list()
                .map(|entry| {
                    let identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
                    (
                        entry.member_ref.clone(),
                        entry.bridge_session_id().cloned(),
                        state.member_placement.contains_key(&identity),
                        super::super::boot_plan::member_is_dormant(state, &identity),
                    )
                })
                .collect()
        };
        let mut members = Vec::with_capacity(entries.len());
        for (member_ref, session_id, placed, dormant) in entries {
            let ask = if placed {
                ScanAsk::Placed
            } else if dormant {
                ScanAsk::Dormant
            } else if !has_runtime {
                ScanAsk::NoRuntime
            } else if session_id.is_none() {
                ScanAsk::NoInbox
            } else {
                match self.provisioner.comms_runtime(&member_ref).await {
                    Some(comms) => ScanAsk::Local { comms },
                    None => ScanAsk::NoInbox,
                }
            };
            members.push(ScanMember { session_id, ask });
        }
        members
    }

    /// One attempt of the scan.
    async fn idle_scan_attempt(
        &mut self,
        runtime: &Option<Arc<meerkat_runtime::MeerkatMachine>>,
        members: &[ScanMember],
        attempt: usize,
        budget: &mut StoreReadBudget,
        refused_inputs: &mut BTreeSet<(SessionId, String)>,
        command_rx: &mpsc::Receiver<RoutedMobCommand>,
    ) -> ScanAttempt {
        let mut accounted = MobAccountedWork::default();
        let mut unread = MobUnread {
            no_runtime_adapter: runtime.is_none(),
            ..MobUnread::default()
        };

        // (1) The accounting's first end.
        let exits_before = self.session_service.removed_actor_exits_read();
        let guard_before = self.work_guards.reading();
        let work_before = self.actor_tasks.work_len();

        // (2) and (3): pass one, then pass two, over the same objects.
        let pass_one = idle_scan_pass(runtime, members, refused_inputs).await;
        #[cfg(test)]
        test_seam::run_between_passes(&self.definition.id, attempt).await;
        #[cfg(not(test))]
        let _ = attempt;
        let pass_two = idle_scan_pass(runtime, members, refused_inputs).await;

        // (4) The accounting's second end.
        let guard_after = self.work_guards.reading();
        let work_after = self.actor_tasks.work_len();
        let exits_after = self.session_service.removed_actor_exits_read();
        // The members' operations as the adapter binds them: for each
        // session that owns a member's operation, the sources of those
        // members. A try: `None` when the bindings' lock is held.
        #[cfg(test)]
        test_seam::offer_ops_adapter(&self.definition.id, &self.session_ops_adapter);
        let member_owners = self.session_ops_adapter.try_member_operation_owners();
        // Only a binding whose member is on the roster names a seated
        // member of this mob: a binding whose source is a session off the
        // roster is left out, so that its operation, if it still stands, is
        // matched by nothing and answers `owned_mob_members_unread`. A
        // binding whose source is not a session (a member seated by its
        // peer identity) names no session of the roster and is kept.
        let roster_sessions: BTreeSet<&SessionId> = members
            .iter()
            .filter_map(|member| member.session_id.as_ref())
            .collect();
        let mut bound_members: BTreeMap<&SessionId, Vec<&OperationSource>> = BTreeMap::new();
        for (owner, source) in member_owners.iter().flatten() {
            if let OperationSource::SessionChild { session_id } = source
                && !roster_sessions.contains(session_id)
            {
                continue;
            }
            bound_members.entry(owner).or_default().push(source);
        }
        let mut bindings_missed = false;

        if guard_before.total != guard_after.total {
            unread.unstable = true;
        }
        accounted.guarded_work =
            usize::try_from(guard_before.open.max(guard_after.open)).unwrap_or(usize::MAX);
        unread.detached_work_lost = guard_before.lost != 0 || guard_after.lost != 0;
        accounted.work_tasks = work_before.max(work_after);

        // What each local member's session read as, for the marks below.
        let mut registrations: BTreeMap<SessionId, MemberRegistration> = BTreeMap::new();
        // The sessions already counted as work, and as an unread inbox, so
        // that a hand-over mark of the same member does not count twice.
        let mut work_sessions: BTreeSet<SessionId> = BTreeSet::new();
        let mut inbox_unread_sessions: BTreeSet<SessionId> = BTreeSet::new();
        // The marks a first ending read keeps standing (see `ScanAttempt`).
        let mut first_reads = MobUnread::default();
        for (member, (one, two)) in members.iter().zip(pass_one.iter().zip(pass_two.iter())) {
            let (session_id, one, two) = match (&member.ask, &member.session_id, one, two) {
                (ScanAsk::Placed, _, _, _) => {
                    unread.members_placed = unread.members_placed.saturating_add(1);
                    continue;
                }
                (ScanAsk::NoRuntime, _, _, _) => continue,
                // A dormant member is not asked and nothing wakes it. Its
                // session is not held by the runtime here, so, as for any
                // such session, the store says whether it holds durable
                // work, under the observation's one bound: work found is
                // accounted, a store that does not answer in time is a
                // session not readable, and a session that reads registered
                // while the machine holds it Dormant is evidence that moved.
                // The replay a live channel's close detached before the
                // member went dormant may still be writing rows: the
                // runtime says, without waiting, whether one is outstanding.
                (ScanAsk::Dormant, session_id, _, _) => {
                    if let (Some(session_id), Some(runtime)) = (session_id, runtime.as_ref()) {
                        let replay_outstanding =
                            runtime.session_live_close_replay_outstanding(session_id);
                        let work = idle_scan_unregistered_work(runtime, session_id, budget).await;
                        dormant_member_evidence(
                            replay_outstanding,
                            work,
                            &mut accounted,
                            &mut unread,
                        );
                    }
                    continue;
                }
                (ScanAsk::Local { .. }, Some(session_id), Some(one), Some(two)) => {
                    (session_id, one, two)
                }
                (ScanAsk::NoInbox | ScanAsk::Local { .. }, session_id, _, _) => {
                    unread.member_inbox_unread = unread.member_inbox_unread.saturating_add(1);
                    inbox_unread_sessions.extend(session_id.iter().cloned());
                    continue;
                }
            };
            let moved =
                one.generation != two.generation || one.not_registered != two.not_registered;
            if moved {
                unread.unstable = true;
            }
            if one.work || two.work {
                accounted.member_work = accounted.member_work.saturating_add(1);
                if !(one.own_work || two.own_work) {
                    // In neither pass did the session show work of its own:
                    // only a member it is seating or retiring.
                    accounted.member_work_seating_only =
                        accounted.member_work_seating_only.saturating_add(1);
                }
                work_sessions.insert(session_id.clone());
            }
            if one.inbox_unread || two.inbox_unread {
                unread.member_inbox_unread = unread.member_inbox_unread.saturating_add(1);
                inbox_unread_sessions.insert(session_id.clone());
            }
            if one.work_unvalidated || two.work_unvalidated {
                unread.member_work_unvalidated = unread.member_work_unvalidated.saturating_add(1);
            }
            if one.live_unread || two.live_unread {
                unread.live_channel_unread = unread.live_channel_unread.saturating_add(1);
            }
            // The member operations standing under this session, in each
            // pass that read it registered, against this mob's members.
            if one.standing.is_some() || two.standing.is_some() {
                if member_owners.is_some() {
                    let expected = bound_members
                        .get(session_id)
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    let found = [one, two]
                        .into_iter()
                        .filter_map(|sample| sample.standing.as_ref())
                        .map(|standing| match_member_operations(expected, standing))
                        .fold(MemberMatch::default(), MemberMatch::max);
                    unread.owned_mob_members_unread = unread
                        .owned_mob_members_unread
                        .saturating_add(found.owned_mob_members);
                    unread.member_operation_missing = unread
                        .member_operation_missing
                        .saturating_add(found.operations_missing);
                } else {
                    bindings_missed = true;
                }
            }
            let mut registration = MemberRegistration {
                registration: two.generation.registration.clone(),
                not_registered: one.not_registered && two.not_registered,
                store: None,
            };
            // (5) A session the runtime does not hold, in both passes: the
            // store says whether it holds durable work. The one step that
            // reads a store, under the observation's one bound.
            if registration.not_registered
                && let Some(runtime) = runtime.as_ref()
            {
                let answer = idle_scan_unregistered_work(runtime, session_id, budget).await;
                registration.store = Some(answer);
                match answer {
                    UnregisteredWork::HoldsWork => {
                        accounted.durable_unregistered_work =
                            accounted.durable_unregistered_work.saturating_add(1);
                    }
                    UnregisteredWork::Nothing => {}
                    UnregisteredWork::Changed => unread.unstable = true,
                    UnregisteredWork::NotReadable => {
                        unread.sessions_not_readable =
                            unread.sessions_not_readable.saturating_add(1);
                    }
                }
            }
            registrations.insert(session_id.clone(), registration);
        }

        // The removed session actors, read at both ends.
        match (exits_before, exits_after) {
            (Some(before), Some(after)) => {
                if before.retained_total != after.retained_total {
                    unread.unstable = true;
                }
                for session_id in &after.pending {
                    if self.idle_scan_state.bound_sessions.contains(session_id) {
                        accounted.session_exits_pending =
                            accounted.session_exits_pending.saturating_add(1);
                    } else {
                        unread.exits_pending_unbound =
                            unread.exits_pending_unbound.saturating_add(1);
                        unread.session_exit_unread = true;
                        if self
                            .idle_scan_state
                            .logged_unbound_exits
                            .insert(session_id.clone())
                        {
                            tracing::info!(
                                mob_id = %self.definition.id,
                                session_id = %session_id,
                                bound_by_this_actor = false,
                                "a removed session actor is still exiting under a session this \
                                 mob's actor never bound: the mob cannot be observed idle until \
                                 it has exited"
                            );
                        }
                    }
                }
                // A bound session leaves the set once it is off the roster
                // with no exit pending, and no owner of this actor can still
                // be removing it (no work task and no guarded work open).
                if accounted.work_tasks == 0 && accounted.guarded_work == 0 {
                    let on_roster: BTreeSet<&SessionId> = members
                        .iter()
                        .filter_map(|member| member.session_id.as_ref())
                        .collect();
                    self.idle_scan_state.bound_sessions.retain(|session_id| {
                        on_roster.contains(session_id) || after.pending_for(session_id) > 0
                    });
                }
            }
            // The service cannot say: never read as "nothing pending".
            _ => unread.session_exit_unread = true,
        }

        // (6) The facts recorded for the scan, then the actor's own tables.
        // First what the mob handed to a member's inbox: each marked object
        // is read itself, through the held reference.
        let on_roster: BTreeSet<&SessionId> = members
            .iter()
            .filter_map(|member| member.session_id.as_ref())
            .collect();
        let mut ended_handovers = Vec::new();
        let mut witnessed_handovers = Vec::new();
        let mut unregistered_reads = Vec::new();
        let mut unconfirmed_sessions: BTreeSet<SessionId> = BTreeSet::new();
        // The mob's own accounting, both ends read above: a work task or
        // guarded work in flight may still put an item into an object it
        // resolved earlier, so an empty read of that object ends no mark.
        let mob_holds_work = accounted.work_tasks != 0 || accounted.guarded_work != 0;
        // Any comms runtime of a member hosted here, to ask the runtime
        // about a session no member read of this attempt covered.
        let member_probe = members.iter().find_map(|member| match &member.ask {
            ScanAsk::Local { comms } => Some(comms),
            _ => None,
        });
        #[cfg(test)]
        test_seam::run_before_marks(&self.definition.id, attempt).await;
        for mark in self.idle_marks.inbox_handovers() {
            let object = mark.comms.as_ref().and_then(std::sync::Weak::upgrade);
            let inbox = match object.as_ref() {
                Some(object) => match object.peer_ingress_queue_snapshot().await {
                    Ok(inbox) if inbox.total_count == 0 && inbox.outstanding_claim.is_none() => {
                        MarkedInbox::Empty
                    }
                    Ok(_) => MarkedInbox::Holds,
                    Err(_) => MarkedInbox::Unreadable,
                },
                None => MarkedInbox::Gone,
            };
            // What this attempt knows of the mark's session: a member read
            // that covered it (which counts the session's own work), or
            // else the runtime asked without waiting, through the marked
            // object itself and then through a member hosted here. That
            // read answers `NotRegistered` from its map of sessions before
            // it looks at the object it was given, and `Registered` only
            // with the object the session's drain serves: then its answer
            // says whether the session is quiet. Any other answer, and no
            // runtime, is no answer.
            enum Learned {
                Covered(
                    bool,
                    Option<meerkat_runtime::RuntimeSessionRegistrationWitness>,
                ),
                NotRegistered,
                Registered(meerkat_runtime::RuntimeSessionRegistrationWitness, bool),
                Unanswered,
            }
            let learned = match registrations.get(&mark.session_id) {
                Some(read) => Learned::Covered(read.not_registered, read.registration.clone()),
                None => runtime
                    .as_ref()
                    .and_then(|runtime| {
                        use meerkat_runtime::SessionQuiescenceRead;
                        object
                            .as_ref()
                            .into_iter()
                            .chain(member_probe)
                            .find_map(|probe| {
                                match runtime.session_quiescence(&mark.session_id, probe) {
                                    SessionQuiescenceRead::NotRegistered => {
                                        Some(Learned::NotRegistered)
                                    }
                                    SessionQuiescenceRead::Registered(read) => {
                                        let quiet = read.is_quiet();
                                        Some(Learned::Registered(read.registration, quiet))
                                    }
                                    _ => None,
                                }
                            })
                    })
                    .unwrap_or(Learned::Unanswered),
            };
            let session = match &learned {
                Learned::Covered(not_registered, registration) => MarkSession::Covered {
                    not_registered: *not_registered,
                    registration: registration.as_ref(),
                },
                Learned::NotRegistered => MarkSession::NotRegistered {
                    read_before: mark.unregistered_read_before(),
                },
                Learned::Registered(_, quiet) => MarkSession::Registered { quiet: *quiet },
                Learned::Unanswered => MarkSession::Unanswered,
            };
            let verdict = handover_verdict(
                on_roster.contains(&mark.session_id),
                inbox,
                mark.registration.as_ref(),
                session,
                mob_holds_work,
            );
            match verdict {
                HandoverVerdict::Ended => {
                    ended_handovers.push((mark.id, mark.raises));
                    continue;
                }
                HandoverVerdict::Stands => {}
                HandoverVerdict::Work => {
                    if work_sessions.insert(mark.session_id.clone()) {
                        accounted.member_work = accounted.member_work.saturating_add(1);
                    }
                }
                HandoverVerdict::InboxUnread => {
                    if inbox_unread_sessions.insert(mark.session_id.clone()) {
                        unread.member_inbox_unread = unread.member_inbox_unread.saturating_add(1);
                    }
                }
                HandoverVerdict::Unconfirmed => {
                    if unconfirmed_sessions.insert(mark.session_id.clone()) {
                        unread.peer_delivery_unconfirmed =
                            unread.peer_delivery_unconfirmed.saturating_add(1);
                    }
                }
                HandoverVerdict::EndsOnTheNextRead => {
                    if unconfirmed_sessions.insert(mark.session_id.clone()) {
                        first_reads.peer_delivery_unconfirmed =
                            first_reads.peer_delivery_unconfirmed.saturating_add(1);
                    }
                }
            }
            // A mark that stands on the runtime's answer "not registered"
            // remembers that read, at its present count of raises.
            if matches!(learned, Learned::NotRegistered) {
                unregistered_reads.push((mark.id, mark.raises));
            }
            // A mark that stands and carries no registration takes the one
            // this attempt read for its session.
            if mark.registration.is_none()
                && let Learned::Covered(_, Some(current)) | Learned::Registered(current, _) =
                    learned
            {
                witnessed_handovers.push((mark.id, current));
            }
        }
        // The accounting's THIRD reading, after every marked object was
        // read. A hand-over is raised by the actor's own step, by a task
        // the busy counts hold (none runs beside the scan) or under a work
        // guard taken before the raise (`idle_marks`), and the actor is
        // inside this observation: so a guard taken since the second
        // reading, or one that is open, may stand between its raise and its
        // send, and an object this attempt read empty may still be handed
        // its item. Then the attempt ends no hand-over mark; where the
        // guard's total moved it is unstable too, and is repeated.
        let guard_at_marks = self.work_guards.reading();
        let work_at_marks = self.actor_tasks.work_len();
        let guard_moved = guard_at_marks.total != guard_after.total;
        if guard_moved {
            unread.unstable = true;
        }
        if guard_moved || guard_at_marks.open != 0 || work_at_marks != 0 {
            ended_handovers.clear();
        }
        self.idle_marks.settle_inbox_handovers(
            &ended_handovers,
            witnessed_handovers,
            &unregistered_reads,
        );
        let marks = self.idle_marks.snapshot();
        idle_scan_marks(
            &self.idle_marks,
            &marks,
            runtime,
            members,
            &registrations,
            &mut unread,
            &mut first_reads,
        );
        accounted.actor_tables = self.idle_scan_actor_tables();

        // (7) LAST: the commands queued behind the observation. This actor
        // is the queue's only consumer and is inside this step, so the queue
        // can only grow meanwhile: empty here means empty at this instant.
        accounted.queued_commands = command_rx.len();

        ScanAttempt {
            accounted,
            unread,
            bindings_missed,
            first_reads,
        }
    }

    /// The entries of the actor's tables of work it owes or retries, as
    /// they stand. Not read: the autonomous initial turns (an entry outlives
    /// its handled outcome), the spawn cleanup waiters (observers) and the
    /// startup member recoveries (emptied once into counted tasks).
    fn idle_scan_actor_tables(&self) -> usize {
        self.identity_reconcile_backoff
            .len()
            .saturating_add(self.deferred_member_custody.entries.len())
            .saturating_add(self.retained_spawn_activation_cleanups.len())
            .saturating_add(self.pending_spawn_cleanup_anchors.len())
            .saturating_add(self.host_preparation_holds.len())
            .saturating_add(self.stuck_retirements.len())
            .saturating_add(self.pending_stuck_redrives.len())
            .saturating_add(self.orphan_release_reservations.len())
            .saturating_add(self.resume_post_commit_member_tasks.len())
            .saturating_add(self.autonomous_stop_interrupts.len())
            .saturating_add(self.retained_resume_cleanup.len())
            .saturating_add(self.retained_resume_topology_effects.len())
    }
}

/// What the scan decides for one session mark in one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionMarkEnd {
    /// The mark stands and is counted under its cause.
    Stands,
    /// The mark has ended and is cleared.
    Ends,
    /// The runtime's own answer would end the mark and no earlier attempt
    /// of this observation had read such an answer for it: it stands for this attempt, which
    /// repeats, and ends when the next attempt reads the same.
    EndsOnTheNextRead,
}

/// Decide one session mark. `ending`: this attempt's evidence says the
/// mark has ended. A member read's evidence is part of the two passes and
/// ends it at once. The runtime's own answer for a session no member read
/// covered (`by_the_runtime_alone`) is one sample taken after the passes:
/// it ends the mark only when an earlier attempt read an ending answer for
/// it too (`read_before`).
fn session_mark_end(ending: bool, by_the_runtime_alone: bool, read_before: bool) -> SessionMarkEnd {
    match (ending, by_the_runtime_alone, read_before) {
        (false, _, _) => SessionMarkEnd::Stands,
        (true, true, false) => SessionMarkEnd::EndsOnTheNextRead,
        (true, _, _) => SessionMarkEnd::Ends,
    }
}

/// Read the recorded marks against what this attempt learned, count the
/// ones that stand into `unread`, and clear the ones that ended. A mark of
/// a session no member read covered, which only the runtime's own answer
/// would end, does not end at the first such answer: it is counted into
/// `first_reads` and ends when the next attempt reads the same.
fn idle_scan_marks(
    marks: &IdleScanMarks,
    noted: &IdleScanMarksSnapshot,
    runtime: &Option<Arc<meerkat_runtime::MeerkatMachine>>,
    members: &[ScanMember],
    registrations: &BTreeMap<SessionId, MemberRegistration>,
    unread: &mut MobUnread,
    first_reads: &mut MobUnread,
) {
    use meerkat_runtime::SessionQuiescenceRead;

    unread.remote_turn_intents_unread = noted.remote_turn_scan_failed;

    // Any comms runtime of a member hosted here, to ask the runtime whether
    // it holds a registration of a session that is off the roster: the
    // quiescence read answers `NotRegistered` from its map of sessions
    // before it looks at the comms runtime it was given.
    let probe = members.iter().find_map(|member| match &member.ask {
        ScanAsk::Local { comms } => Some(comms),
        _ => None,
    });

    // The runtime's answer for a session no member read of this attempt
    // covered, by the non-waiting read; `None` where it cannot be asked (no
    // runtime adapter, or no member hosted here to ask through).
    let probed = |session_id: &SessionId| match (runtime.as_ref(), probe) {
        (Some(runtime), Some(probe)) => Some(runtime.session_quiescence(session_id, probe)),
        _ => None,
    };

    // `aborted_task_left_work`: a mark stands until the runtime holds no
    // registration of its session any more. Where the runtime cannot be
    // asked without waiting, the mark stands.
    // The ending answers this attempt read from the runtime alone, kept
    // for the next attempt (`session_mark_end`).
    let mut read_once = BTreeSet::new();
    let mut ended_aborted = Vec::new();
    for session_id in &noted.aborted_task_sessions {
        let (ending, by_the_runtime_alone) = match registrations.get(session_id) {
            Some(registration) => (registration.not_registered, false),
            None => (
                matches!(
                    probed(session_id),
                    Some(SessionQuiescenceRead::NotRegistered)
                ),
                true,
            ),
        };
        let key = (SessionMarkKind::AbortedTask, session_id.clone());
        let read_before = noted.ending_read_once.contains(&key);
        match session_mark_end(ending, by_the_runtime_alone, read_before) {
            SessionMarkEnd::Ends => ended_aborted.push(session_id.clone()),
            SessionMarkEnd::EndsOnTheNextRead => {
                first_reads.aborted_task_left_work =
                    first_reads.aborted_task_left_work.saturating_add(1);
            }
            SessionMarkEnd::Stands => {
                unread.aborted_task_left_work = unread.aborted_task_left_work.saturating_add(1);
            }
        }
        if ending && by_the_runtime_alone {
            read_once.insert(key);
        }
    }

    // `previous_attachment_cleanup`: a mark stands until the member's
    // session has another registration, or none. A session no member read
    // of this attempt covered (it is off the roster, or its member was not
    // read) is asked of the runtime by the same probe: where the runtime
    // cannot be asked without waiting, the mark stands.
    let mut ended_cleanup = Vec::new();
    for (session_id, marked) in &noted.previous_attachment_cleanup {
        let (ending, by_the_runtime_alone) = match registrations.get(session_id) {
            Some(registration) => (
                registration.not_registered
                    || registration
                        .registration
                        .as_ref()
                        .is_some_and(|current| current != marked),
                false,
            ),
            None => (
                match probed(session_id) {
                    Some(SessionQuiescenceRead::NotRegistered) => true,
                    Some(SessionQuiescenceRead::Registered(read)) => &read.registration != marked,
                    _ => false,
                },
                true,
            ),
        };
        let key = (
            SessionMarkKind::PreviousAttachmentCleanup,
            session_id.clone(),
        );
        let read_before = noted.ending_read_once.contains(&key);
        match session_mark_end(ending, by_the_runtime_alone, read_before) {
            SessionMarkEnd::Ends => ended_cleanup.push(session_id.clone()),
            SessionMarkEnd::EndsOnTheNextRead => {
                first_reads.previous_attachment_cleanup =
                    first_reads.previous_attachment_cleanup.saturating_add(1);
            }
            SessionMarkEnd::Stands => {
                unread.previous_attachment_cleanup =
                    unread.previous_attachment_cleanup.saturating_add(1);
            }
        }
        if ending && by_the_runtime_alone {
            read_once.insert(key);
        }
    }

    // `inputs_owed_to_no_registration`: by the rule written at the marks'
    // `inputs_requeued` field (`idle_marks`). The first arm is its covered
    // case, the second, by the same probe, its uncovered case.
    let mut ended_requeue = Vec::new();
    for session_id in &noted.inputs_requeued {
        let (ending, by_the_runtime_alone) = match registrations.get(session_id) {
            Some(registration) => (
                registration.registration.is_some()
                    || registration.store == Some(UnregisteredWork::HoldsWork),
                false,
            ),
            None => (
                matches!(
                    probed(session_id),
                    Some(SessionQuiescenceRead::NotRegistered)
                ),
                true,
            ),
        };
        let key = (SessionMarkKind::InputsRequeued, session_id.clone());
        let read_before = noted.ending_read_once.contains(&key);
        match session_mark_end(ending, by_the_runtime_alone, read_before) {
            SessionMarkEnd::Ends => ended_requeue.push(session_id.clone()),
            SessionMarkEnd::EndsOnTheNextRead => {
                first_reads.inputs_owed_to_no_registration =
                    first_reads.inputs_owed_to_no_registration.saturating_add(1);
            }
            SessionMarkEnd::Stands => {
                unread.inputs_owed_to_no_registration =
                    unread.inputs_owed_to_no_registration.saturating_add(1);
            }
        }
        if ending && by_the_runtime_alone {
            read_once.insert(key);
        }
    }

    marks.settle_session_marks(
        noted.session_marks_raised,
        &ended_aborted,
        &ended_cleanup,
        &ended_requeue,
        read_once,
    );
}

/// One pass over the members: `None` for a member that is not read.
async fn idle_scan_pass(
    runtime: &Option<Arc<meerkat_runtime::MeerkatMachine>>,
    members: &[ScanMember],
    refused_inputs: &mut BTreeSet<(SessionId, String)>,
) -> Vec<Option<MemberSample>> {
    let mut samples = Vec::with_capacity(members.len());
    for member in members {
        let sample = match (&member.ask, &member.session_id, runtime.as_ref()) {
            (ScanAsk::Local { comms }, Some(session_id), Some(runtime)) => {
                Some(idle_scan_member(runtime, session_id, comms, refused_inputs).await)
            }
            _ => None,
        };
        samples.push(sample);
    }
    samples
}

/// One member's read in one pass: its inbox first, then the runtime's
/// quiescence read with the same comms runtime object.
async fn idle_scan_member(
    runtime: &Arc<meerkat_runtime::MeerkatMachine>,
    session_id: &SessionId,
    comms: &Arc<dyn CoreCommsRuntime>,
    refused_inputs: &mut BTreeSet<(SessionId, String)>,
) -> MemberSample {
    use meerkat_runtime::{SessionQuiescenceRead, SessionQuiescenceUnavailable};
    let mut sample = MemberSample::default();
    match comms.peer_ingress_queue_snapshot().await {
        Ok(inbox) => {
            let handed_off = inbox.handed_off_count;
            let enqueued = u64::try_from(inbox.total_count)
                .unwrap_or(u64::MAX)
                .saturating_add(handed_off);
            sample.generation.inbox = Some([
                enqueued,
                handed_off,
                inbox.claim_acquired_count,
                inbox.runtime_handover_count,
            ]);
            if inbox.total_count != 0 || inbox.outstanding_claim.is_some() {
                sample.work = true;
                sample.own_work = true;
            }
        }
        Err(_) => sample.inbox_unread = true,
    }
    // The waiting form: a session's operations registry that a writer
    // holds while it applies or commits a transition is waited out within
    // the runtime's bound, by an async sleep; every other answer is at once.
    match runtime.session_quiescence_waiting(session_id, comms).await {
        SessionQuiescenceRead::Registered(quiescence) => {
            // `is_quiet` is the runtime's own conjunction of every fact it
            // reads: a fact added to it there is read here with no change.
            if !quiescence.is_quiet() {
                sample.work = true;
            }
            // The same conjunction with the member operations the session
            // is seating or retiring left out: what the second word of the
            // observation counts.
            if !quiescence.is_quiet_but_for_members_in_transit() {
                sample.own_work = true;
            }
            // What a live channel's close leaves behind is the session
            // machine's fact, read here beside `is_quiet`.
            sample.live_unread = live_channel_unread(quiescence.live_close_replay);
            // The members seated under this session, by the child each
            // names: not work of this session, and not counted among its
            // open operations.
            sample.standing = Some(StandingRead {
                sources: quiescence
                    .standing_member_operations
                    .iter()
                    .map(|operation| operation.source.clone())
                    .collect(),
                operations_open: quiescence.operations_open != 0,
            });
            sample.generation.registration = Some(quiescence.registration);
            sample.generation.runtime = Some(quiescence.generation);
        }
        SessionQuiescenceRead::NotRegistered => sample.not_registered = true,
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::DrainRuntimeMismatch) => {
            sample.inbox_unread = true;
        }
        SessionQuiescenceRead::Unavailable(
            SessionQuiescenceUnavailable::InputTerminalityRefused { input_id },
        ) => {
            sample.work_unvalidated = true;
            refused_inputs.insert((session_id.clone(), input_id));
        }
        // Every other reason, and any the runtime adds: not validated.
        _ => sample.work_unvalidated = true,
    }
    sample
}

/// The store's answer for a session the runtime does not hold, under what
/// is left of the observation's one bound. Once the bound is spent the
/// store is not asked.
async fn idle_scan_unregistered_work(
    runtime: &Arc<meerkat_runtime::MeerkatMachine>,
    session_id: &SessionId,
    budget: &mut StoreReadBudget,
) -> UnregisteredWork {
    use meerkat_runtime::SessionWorkState;
    let Some(remaining) = budget.remaining(Instant::now()) else {
        return UnregisteredWork::NotReadable;
    };
    match tokio::time::timeout(remaining, runtime.session_work_state(session_id)).await {
        Ok(Ok(SessionWorkState::HoldsWork(_))) => UnregisteredWork::HoldsWork,
        Ok(Ok(SessionWorkState::Idle)) => UnregisteredWork::Nothing,
        Ok(Ok(SessionWorkState::Registered)) => UnregisteredWork::Changed,
        // Unobserved, a state the runtime adds, a store error, or the bound.
        Ok(Ok(_) | Err(_)) | Err(_) => UnregisteredWork::NotReadable,
    }
}

/// Test-only: a hook a row installs that runs between the scan's two
/// passes, once per attempt, with the attempt's number (from 1).
#[cfg(test)]
pub(in crate::runtime) mod test_seam {
    use crate::ids::MobId;
    use std::sync::{Arc, Mutex};

    type BetweenPasses =
        Arc<dyn Fn(usize) -> futures::future::BoxFuture<'static, ()> + Send + Sync>;

    static BETWEEN_PASSES: Mutex<Vec<(MobId, BetweenPasses)>> = Mutex::new(Vec::new());

    fn hooks() -> std::sync::MutexGuard<'static, Vec<(MobId, BetweenPasses)>> {
        BETWEEN_PASSES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A row's hook between the passes of `mob_id`'s scans, until dropped.
    pub(in crate::runtime) struct BetweenPassesHook {
        mob_id: MobId,
    }

    /// Run `hook` between the two passes of every attempt of `mob_id`'s
    /// scans, while the returned value lives.
    pub(in crate::runtime) fn between_passes<F>(mob_id: &MobId, hook: F) -> BetweenPassesHook
    where
        F: Fn(usize) -> futures::future::BoxFuture<'static, ()> + Send + Sync + 'static,
    {
        hooks().push((mob_id.clone(), Arc::new(hook)));
        BetweenPassesHook {
            mob_id: mob_id.clone(),
        }
    }

    impl Drop for BetweenPassesHook {
        fn drop(&mut self) {
            hooks().retain(|(mob_id, _)| mob_id != &self.mob_id);
        }
    }

    type BeforeAnswer = Arc<dyn Fn() + Send + Sync>;

    static BEFORE_ANSWER: Mutex<Vec<(MobId, BeforeAnswer)>> = Mutex::new(Vec::new());

    fn before_answer_hooks() -> std::sync::MutexGuard<'static, Vec<(MobId, BeforeAnswer)>> {
        BEFORE_ANSWER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A row's hook between the gate of `mob_id`'s observations and the
    /// read that builds their answer, until dropped.
    pub(in crate::runtime) struct BeforeAnswerHook {
        mob_id: MobId,
    }

    /// Run `hook` in every observation of `mob_id`, after the gate has
    /// decided whether the scan runs (and after the scan, when it ran) and
    /// before the ownership is read for the answer, while the returned
    /// value lives.
    pub(in crate::runtime) fn before_answer<F>(mob_id: &MobId, hook: F) -> BeforeAnswerHook
    where
        F: Fn() + Send + Sync + 'static,
    {
        before_answer_hooks().push((mob_id.clone(), Arc::new(hook)));
        BeforeAnswerHook {
            mob_id: mob_id.clone(),
        }
    }

    impl Drop for BeforeAnswerHook {
        fn drop(&mut self) {
            before_answer_hooks().retain(|(mob_id, _)| mob_id != &self.mob_id);
        }
    }

    pub(in crate::runtime) fn run_before_answer(mob_id: &MobId) {
        let hook = before_answer_hooks()
            .iter()
            .find(|(hooked, _)| hooked == mob_id)
            .map(|(_, hook)| Arc::clone(hook));
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Test-only: a scan's result with the given parts, for a row over the
    /// one place that builds an observation.
    pub(in crate::runtime) fn scan_result(
        accounted: crate::MobAccountedWork,
        unread: crate::MobUnread,
    ) -> super::IdleScanResult {
        super::IdleScanResult { accounted, unread }
    }

    pub(super) async fn run_between_passes(mob_id: &MobId, attempt: usize) {
        let hook = hooks()
            .iter()
            .find(|(hooked, _)| hooked == mob_id)
            .map(|(_, hook)| Arc::clone(hook));
        if let Some(hook) = hook {
            hook(attempt).await;
        }
    }

    static BEFORE_MARKS: Mutex<Vec<(MobId, BetweenPasses)>> = Mutex::new(Vec::new());

    fn before_marks_hooks() -> std::sync::MutexGuard<'static, Vec<(MobId, BetweenPasses)>> {
        BEFORE_MARKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A row's hook before `mob_id`'s scans read the marks, until dropped.
    pub(in crate::runtime) struct BeforeMarksHook {
        mob_id: MobId,
    }

    /// Run `hook` in every attempt of `mob_id`'s scans after the
    /// accounting's second reading and the store reads (steps 4 and 5) and
    /// before the marks are read (step 6), while the returned value lives.
    pub(in crate::runtime) fn before_marks<F>(mob_id: &MobId, hook: F) -> BeforeMarksHook
    where
        F: Fn(usize) -> futures::future::BoxFuture<'static, ()> + Send + Sync + 'static,
    {
        before_marks_hooks().push((mob_id.clone(), Arc::new(hook)));
        BeforeMarksHook {
            mob_id: mob_id.clone(),
        }
    }

    impl Drop for BeforeMarksHook {
        fn drop(&mut self) {
            before_marks_hooks().retain(|(mob_id, _)| mob_id != &self.mob_id);
        }
    }

    pub(super) async fn run_before_marks(mob_id: &MobId, attempt: usize) {
        let hook = before_marks_hooks()
            .iter()
            .find(|(hooked, _)| hooked == mob_id)
            .map(|(_, hook)| Arc::clone(hook));
        if let Some(hook) = hook {
            hook(attempt).await;
        }
    }

    pub(in crate::runtime) type OpsAdapter = Arc<crate::runtime::ops_adapter::MobOpsAdapter>;

    static OPS_ADAPTER_ASKS: Mutex<Vec<(MobId, Option<OpsAdapter>)>> = Mutex::new(Vec::new());

    fn ops_adapter_asks() -> std::sync::MutexGuard<'static, Vec<(MobId, Option<OpsAdapter>)>> {
        OPS_ADAPTER_ASKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Ask the scans of `mob_id` to hand out their actor's operations
    /// adapter, for a row that holds its bindings' lock.
    pub(in crate::runtime) fn ask_ops_adapter(mob_id: &MobId) {
        ops_adapter_asks().push((mob_id.clone(), None));
    }

    /// The adapter a scan of `mob_id` handed out since the ask; the ask
    /// ends.
    pub(in crate::runtime) fn take_ops_adapter(mob_id: &MobId) -> Option<OpsAdapter> {
        let mut asks = ops_adapter_asks();
        let index = asks.iter().position(|(asked, _)| asked == mob_id)?;
        asks.swap_remove(index).1
    }

    pub(super) fn offer_ops_adapter(mob_id: &MobId, adapter: &OpsAdapter) {
        if let Some((_, slot)) = ops_adapter_asks()
            .iter_mut()
            .find(|(asked, _)| asked == mob_id)
        {
            *slot = Some(Arc::clone(adapter));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The live channel cause, value by value of the session machine's fact
    /// of the replay a close detaches: only the three settled values drop
    /// it.
    #[test]
    fn the_live_channel_cause_stands_unless_the_closes_replay_is_settled() {
        use meerkat_runtime::{SessionLiveCloseReplay as Replay, SessionLiveCloseReplayEnd as End};
        for settled in [Replay::NeverOpened, Replay::NoneBegun, Replay::EndedCleanly] {
            assert!(!live_channel_unread(settled), "{settled:?} is not a cause");
        }
        for unread in [
            Replay::ChannelOpen,
            Replay::Running,
            Replay::EndedOtherwise(End::RowsUnrecorded),
            Replay::EndedOtherwise(End::Interrupted),
        ] {
            assert!(live_channel_unread(unread), "{unread:?} keeps the cause");
        }
    }

    /// A dormant member's evidence, value by value: an outstanding close
    /// replay is the live channel cause whatever the store answers, and
    /// with none outstanding only the store's answer counts.
    #[test]
    fn a_dormant_members_outstanding_close_replay_is_never_read_as_idle() {
        use crate::runtime::admission_close::MobUnknownCause;
        let read = |outstanding: bool, work: UnregisteredWork| {
            let mut accounted = MobAccountedWork::default();
            let mut unread = MobUnread::default();
            dormant_member_evidence(outstanding, work, &mut accounted, &mut unread);
            (accounted, unread)
        };
        let (accounted, unread) = read(false, UnregisteredWork::Nothing);
        assert!(
            accounted.is_none() && unread.is_none(),
            "nothing: idle may follow"
        );
        for work in [
            UnregisteredWork::Nothing,
            UnregisteredWork::HoldsWork,
            UnregisteredWork::Changed,
            UnregisteredWork::NotReadable,
        ] {
            let (_, unread) = read(true, work);
            assert_eq!(unread.live_channel_unread, 1, "{unread:?}");
            assert!(
                unread
                    .causes()
                    .any(|cause| cause == MobUnknownCause::LiveChannelUnread),
                "{unread:?}"
            );
        }
        let (accounted, unread) = read(false, UnregisteredWork::HoldsWork);
        assert_eq!(accounted.durable_unregistered_work, 1, "{accounted:?}");
        assert!(unread.is_none(), "{unread:?}");
        let (_, unread) = read(false, UnregisteredWork::Changed);
        assert!(
            unread.unstable && unread.live_channel_unread == 0,
            "{unread:?}"
        );
        let (_, unread) = read(false, UnregisteredWork::NotReadable);
        assert_eq!(unread.sessions_not_readable, 1, "{unread:?}");
    }

    /// The store bound is one deadline for the observation: taken at the
    /// first ask, shared by every later ask, and spent for good.
    #[test]
    fn the_store_read_budget_is_one_deadline_for_the_whole_observation() {
        let start = Instant::now();
        let mut budget = StoreReadBudget::default();
        assert_eq!(
            budget.remaining(start),
            Some(UNREGISTERED_MEMBER_WORK_READ_BOUND),
            "the first ask takes the whole bound"
        );
        let later = start + Duration::from_millis(1500);
        assert_eq!(
            budget.remaining(later),
            Some(Duration::from_millis(500)),
            "a second member's read gets what is left, not a bound of its own"
        );
        let spent = start + UNREGISTERED_MEMBER_WORK_READ_BOUND;
        assert_eq!(budget.remaining(spent), None, "the bound is spent");
        assert_eq!(
            budget.remaining(spent + Duration::from_mins(1)),
            None,
            "a repeat of the scan gets no fresh bound"
        );
    }

    fn member_source() -> OperationSource {
        OperationSource::session_child(SessionId::new())
    }

    fn standing(sources: &[Option<&OperationSource>], operations_open: bool) -> StandingRead {
        StandingRead {
            sources: sources.iter().map(|source| source.cloned()).collect(),
            operations_open,
        }
    }

    /// The match of a session's standing member operations is by identity:
    /// equal sets find nothing; a standing operation that is no member's of
    /// this mob, or has no source, is another mob's member; a member with no
    /// standing operation is missing unless the session shows an operation
    /// in flight. Equal counts with another composition do not match.
    #[test]
    fn the_member_operations_of_a_session_are_matched_by_identity() {
        let first = member_source();
        let second = member_source();
        let foreign = member_source();
        let nothing = MemberMatch::default();

        assert_eq!(
            match_member_operations(&[], &standing(&[], false)),
            nothing,
            "a session that owns no member and holds no standing operation"
        );
        assert_eq!(
            match_member_operations(
                &[&first, &second],
                &standing(&[Some(&second), Some(&first)], false)
            ),
            nothing,
            "the same members on both sides, in any order"
        );
        assert_eq!(
            match_member_operations(&[&first], &standing(&[Some(&first), Some(&first)], false)),
            nothing,
            "two standing operations that name one member (a repoint)"
        );
        assert_eq!(
            match_member_operations(&[&first], &standing(&[Some(&first), Some(&foreign)], false)),
            MemberMatch {
                owned_mob_members: 1,
                operations_missing: 0
            },
            "a standing operation that is no member's of this mob"
        );
        assert_eq!(
            match_member_operations(&[&first], &standing(&[Some(&first), None], false)),
            MemberMatch {
                owned_mob_members: 1,
                operations_missing: 0
            },
            "a standing operation with no source matches nothing"
        );
        assert_eq!(
            match_member_operations(&[&first, &second], &standing(&[Some(&first)], false)),
            MemberMatch {
                owned_mob_members: 0,
                operations_missing: 1
            },
            "a member whose operation is not standing, with nothing in flight"
        );
        assert_eq!(
            match_member_operations(&[&first, &second], &standing(&[Some(&first)], true)),
            nothing,
            "a member whose operation is not standing while one is in flight: the session \
             reads as work"
        );
        assert_eq!(
            match_member_operations(&[&first], &standing(&[Some(&foreign)], false)),
            MemberMatch {
                owned_mob_members: 1,
                operations_missing: 1
            },
            "one member on each side, and not the same one: equal counts do not match"
        );
        assert_eq!(
            match_member_operations(&[&first], &standing(&[Some(&foreign)], true)),
            MemberMatch {
                owned_mob_members: 1,
                operations_missing: 0
            },
            "another mob's member stays unread whatever is in flight"
        );
    }

    fn roster_member(session_id: &SessionId) -> ScanMember {
        ScanMember {
            session_id: Some(session_id.clone()),
            ask: ScanAsk::NoInbox,
        }
    }

    fn read_as(not_registered: bool, store: Option<UnregisteredWork>) -> MemberRegistration {
        MemberRegistration {
            registration: None,
            not_registered,
            store,
        }
    }

    /// An attempt whose only obstacle is one a repeat can cure is repeated:
    /// evidence that moved, a missed try of the adapter's bindings, or a
    /// mark's first ending read. Any other obstacle, or accounted work,
    /// ends the observation's scan.
    #[test]
    fn only_a_passing_obstacle_repeats_the_scan() {
        let attempt = |unstable: bool, bindings_missed: bool| ScanAttempt {
            accounted: MobAccountedWork::default(),
            unread: MobUnread {
                unstable,
                ..MobUnread::default()
            },
            bindings_missed,
            first_reads: MobUnread::default(),
        };
        let mut first_read = attempt(false, false);
        first_read.first_reads.peer_delivery_unconfirmed = 1;
        assert!(
            first_read.only_passing(),
            "a mark's first ending read is cured by a repeat"
        );
        first_read.unread.member_inbox_unread = 1;
        assert!(!first_read.only_passing(), "another cause stands beside it");
        assert!(!attempt(false, false).only_passing(), "nothing to cure");
        assert!(attempt(true, false).only_passing());
        assert!(attempt(false, true).only_passing());
        assert!(attempt(true, true).only_passing());

        let mut other_cause = attempt(true, true);
        other_cause.unread.member_inbox_unread = 1;
        assert!(!other_cause.only_passing(), "another cause stands");
        let mut unvalidated = attempt(true, false);
        unvalidated.unread.member_work_unvalidated = 1;
        assert!(
            !unvalidated.only_passing(),
            "evidence that moved beside a member whose work was not validated is not repeated"
        );
        let mut work = attempt(true, true);
        work.accounted.guarded_work = 1;
        assert!(!work.only_passing(), "work is accounted");
    }

    /// The recorded marks against one attempt's reads: `aborted_task_left_
    /// work` stands while its session has a registration and clears once it
    /// has none; `inputs_owed_to_no_registration` goes by the rule written
    /// at the marks' `inputs_requeued` field: here a covered session stands
    /// while it reads unregistered with no durable work shown and clears
    /// once the store shows the work, and a session off the roster stands,
    /// the runtime not being there to ask; `remote_turn_intents_unread`
    /// follows the loop's last scan. A mark that cleared does not stand at
    /// the next reading.
    #[test]
    fn the_recorded_marks_stand_and_clear_by_what_the_scan_reads() {
        let aborted = SessionId::new();
        let requeued = SessionId::new();
        let left = SessionId::new();
        let members = [roster_member(&aborted), roster_member(&requeued)];
        let marks = IdleScanMarks::default();
        marks.note_aborted_task(&AgentIdentity::from("marks-aborted"), &aborted);
        marks.note_inputs_requeued(&requeued);
        marks.note_inputs_requeued(&left);
        marks.set_remote_turn_scan_failed(true);

        // Both sessions are still as the marks found them.
        let mut registrations = BTreeMap::new();
        registrations.insert(aborted.clone(), read_as(false, None));
        registrations.insert(
            requeued.clone(),
            read_as(true, Some(UnregisteredWork::Nothing)),
        );
        let mut unread = MobUnread::default();
        let mut first_reads = MobUnread::default();
        idle_scan_marks(
            &marks,
            &marks.snapshot(),
            &None,
            &members,
            &registrations,
            &mut unread,
            &mut first_reads,
        );
        assert_eq!(unread.aborted_task_left_work, 1, "{unread:?}");
        assert_eq!(
            unread.inputs_owed_to_no_registration, 2,
            "a session off the roster is not cleared where the runtime cannot be asked: \
             {unread:?}"
        );
        assert!(unread.remote_turn_intents_unread, "{unread:?}");

        // The aborted task's session has no registration any more; the
        // store shows the requeued session's work; the loop's scan read.
        registrations.insert(
            aborted.clone(),
            read_as(true, Some(UnregisteredWork::Nothing)),
        );
        registrations.insert(
            requeued.clone(),
            read_as(true, Some(UnregisteredWork::HoldsWork)),
        );
        marks.set_remote_turn_scan_failed(false);
        let mut unread = MobUnread::default();
        idle_scan_marks(
            &marks,
            &marks.snapshot(),
            &None,
            &members,
            &registrations,
            &mut unread,
            &mut first_reads,
        );
        assert!(
            first_reads.is_none(),
            "a member read's evidence ends a mark at once: {first_reads:?}"
        );
        assert_eq!(unread.aborted_task_left_work, 0, "{unread:?}");
        assert!(!unread.remote_turn_intents_unread, "{unread:?}");
        assert_eq!(
            unread.inputs_owed_to_no_registration, 1,
            "the session off the roster still stands: {unread:?}"
        );
        let after = marks.snapshot();
        assert!(after.aborted_task_sessions.is_empty());
        assert_eq!(after.inputs_requeued.iter().collect::<Vec<_>>(), [&left]);

        // One session mark, decided: evidence that it has not ended keeps
        // it; a member read's ending evidence ends it at once; the
        // runtime's own ending answer ends it only the second time.
        for read_before in [false, true] {
            for by_the_runtime_alone in [false, true] {
                assert_eq!(
                    session_mark_end(false, by_the_runtime_alone, read_before),
                    SessionMarkEnd::Stands
                );
            }
            assert_eq!(
                session_mark_end(true, false, read_before),
                SessionMarkEnd::Ends
            );
        }
        assert_eq!(
            session_mark_end(true, true, false),
            SessionMarkEnd::EndsOnTheNextRead
        );
        assert_eq!(session_mark_end(true, true, true), SessionMarkEnd::Ends);

        // The settle of the session marks: an attempt's first ending reads
        // are remembered for the next attempt, a raise of that mark drops
        // its memory, and an attempt whose marks were raised again since it
        // took them clears nothing and remembers nothing.
        let key = (SessionMarkKind::InputsRequeued, left.clone());
        let taken = marks.snapshot();
        // What one observation remembered is no read before for the next:
        // the start of an observation forgets it.
        marks.settle_session_marks(
            taken.session_marks_raised,
            &[],
            &[],
            &[],
            BTreeSet::from([key.clone()]),
        );
        assert!(marks.snapshot().ending_read_once.contains(&key));
        marks.forget_first_ending_reads();
        assert!(
            marks.snapshot().ending_read_once.is_empty(),
            "the next observation starts over"
        );
        marks.settle_session_marks(
            taken.session_marks_raised,
            &[],
            &[],
            &[],
            BTreeSet::from([key.clone()]),
        );
        assert!(marks.snapshot().ending_read_once.contains(&key));
        marks.note_inputs_requeued(&left);
        assert!(
            marks.snapshot().ending_read_once.is_empty(),
            "a raise of the mark starts over"
        );
        let stale = taken.session_marks_raised;
        marks.settle_session_marks(
            stale,
            &[],
            &[],
            std::slice::from_ref(&left),
            BTreeSet::from([key]),
        );
        let kept = marks.snapshot();
        assert!(
            kept.inputs_requeued.contains(&left) && kept.ending_read_once.is_empty(),
            "an attempt older than a raise settles nothing"
        );
        marks.settle_session_marks(
            kept.session_marks_raised,
            &[],
            &[],
            std::slice::from_ref(&left),
            BTreeSet::new(),
        );
        assert!(marks.snapshot().inputs_requeued.is_empty());
    }

    /// One inbox hand-over mark, decided, over every kind of evidence of its
    /// session. A member off the roster ends the mark only with evidence
    /// that its incarnation ended. An item or a claim is the member's work;
    /// an inbox that does not answer is unread; a gone object is
    /// unconfirmed until the incarnation ended. An EMPTY object ends the
    /// mark only when the mob holds no work of its own (else the mark
    /// stands) AND the session was read beside it: by a member read that
    /// covered it, or by the runtime's answer NOT REGISTERED. The runtime's
    /// answer registered ends no mark, whatever the mark's registration and
    /// on or off the roster: not quiet is the session's work, quiet is
    /// unconfirmed; no answer is unconfirmed. And the runtime's FIRST "not
    /// registered" for a mark ends nothing: wherever the second ends the
    /// mark, the first keeps it for the next read.
    #[test]
    fn a_hand_over_mark_is_decided_by_its_objects_inbox_and_the_members_incarnation() {
        use HandoverVerdict::{Ended, EndsOnTheNextRead, InboxUnread, Stands, Unconfirmed, Work};
        use MarkSession::{Covered, NotRegistered, Registered, Unanswered};
        let all = [
            MarkedInbox::Empty,
            MarkedInbox::Holds,
            MarkedInbox::Unreadable,
            MarkedInbox::Gone,
        ];
        let marked = Some(&1_u8);
        let covered = |not_registered: bool, registration: Option<&'static u8>| Covered {
            not_registered,
            registration,
        };

        // The incarnation ended: a member read found no registration or
        // another one than the mark's, or the runtime holds none.
        let ended: [MarkSession<'_, u8>; 3] = [
            covered(true, None),
            covered(false, Some(&2)),
            NotRegistered { read_before: true },
        ];
        for session in ended {
            for inbox in all {
                for mob_holds_work in [false, true] {
                    // Off the roster: the mark ends whatever its object
                    // reads and whatever the mob holds.
                    assert_eq!(
                        handover_verdict(false, inbox, marked, session, mob_holds_work),
                        Ended,
                        "off the roster, incarnation ended: {inbox:?}"
                    );
                }
            }
            // On the roster the object still decides an item, a claim and an
            // unreadable inbox; a gone or an empty object ends the mark,
            // the empty one unless the mob holds work.
            assert_eq!(
                handover_verdict(true, MarkedInbox::Holds, marked, session, false),
                Work
            );
            assert_eq!(
                handover_verdict(true, MarkedInbox::Unreadable, marked, session, false),
                InboxUnread
            );
            assert_eq!(
                handover_verdict(true, MarkedInbox::Gone, marked, session, true),
                Ended
            );
            assert_eq!(
                handover_verdict(true, MarkedInbox::Empty, marked, session, false),
                Ended
            );
            assert_eq!(
                handover_verdict(true, MarkedInbox::Empty, marked, session, true),
                Stands
            );
        }

        // The incarnation has not ended, or nothing says so.
        let standing: [(MarkSession<'_, u8>, HandoverVerdict); 4] = [
            // A member read covered the session: an empty object ends the mark.
            (covered(false, Some(&1)), Ended),
            // The runtime answered registered through the marked object:
            // its one read ends nothing.
            (Registered { quiet: true }, Unconfirmed),
            (Registered { quiet: false }, Work),
            // Nothing answered.
            (Unanswered, Unconfirmed),
        ];
        for (session, empty) in standing {
            for on_roster in [false, true] {
                let verdict = |inbox, mob_holds_work| {
                    handover_verdict(on_roster, inbox, marked, session, mob_holds_work)
                };
                assert_eq!(verdict(MarkedInbox::Empty, false), empty, "{on_roster}");
                assert_eq!(
                    verdict(MarkedInbox::Empty, true),
                    Stands,
                    "an empty read ends no mark while the mob holds work: {on_roster}"
                );
                for mob_holds_work in [false, true] {
                    assert_eq!(verdict(MarkedInbox::Holds, mob_holds_work), Work);
                    assert_eq!(
                        verdict(MarkedInbox::Unreadable, mob_holds_work),
                        InboxUnread
                    );
                    assert_eq!(
                        verdict(MarkedInbox::Gone, mob_holds_work),
                        Unconfirmed,
                        "gone, and the incarnation has not ended: {on_roster}"
                    );
                }
            }
        }

        // A mark that carries no registration yet: no registration a member
        // read found can differ from it, so only "not registered" ends it.
        // The runtime's answer registered reads the same for it as for a
        // mark with a registration, on and off the roster.
        let unmarked = None::<&u8>;
        for mark in [marked, unmarked] {
            for on_roster in [false, true] {
                assert_eq!(
                    handover_verdict(
                        on_roster,
                        MarkedInbox::Empty,
                        mark,
                        Registered { quiet: true },
                        false
                    ),
                    Unconfirmed,
                    "registered and quiet ends no mark: {on_roster}"
                );
                assert_eq!(
                    handover_verdict(
                        on_roster,
                        MarkedInbox::Empty,
                        mark,
                        Registered { quiet: false },
                        false
                    ),
                    Work
                );
                assert_eq!(
                    handover_verdict(
                        on_roster,
                        MarkedInbox::Holds,
                        mark,
                        Registered { quiet: true },
                        false
                    ),
                    Work,
                    "an item in the registered session's inbox is its work: {on_roster}"
                );
            }
        }
        assert_eq!(
            handover_verdict(
                true,
                MarkedInbox::Gone,
                unmarked,
                covered(false, Some(&2)),
                false
            ),
            Unconfirmed
        );
        assert_eq!(
            handover_verdict(
                true,
                MarkedInbox::Gone,
                unmarked,
                Registered { quiet: true },
                false
            ),
            Unconfirmed
        );
        assert_eq!(
            handover_verdict(false, MarkedInbox::Empty, unmarked, Unanswered, false),
            Unconfirmed
        );
        assert_eq!(
            handover_verdict(
                true,
                MarkedInbox::Gone,
                unmarked,
                NotRegistered { read_before: true },
                false
            ),
            Ended
        );

        // The runtime's FIRST "not registered" for a mark: wherever the
        // second read ends the mark, the first keeps it for the next read;
        // every other cell is the same.
        for mark in [marked, unmarked] {
            for on_roster in [false, true] {
                for inbox in all {
                    for mob_holds_work in [false, true] {
                        let verdict = |read_before| {
                            handover_verdict(
                                on_roster,
                                inbox,
                                mark,
                                NotRegistered { read_before },
                                mob_holds_work,
                            )
                        };
                        let again = verdict(true);
                        let expected = if again == Ended {
                            EndsOnTheNextRead
                        } else {
                            again
                        };
                        assert_eq!(
                            verdict(false),
                            expected,
                            "{on_roster} {inbox:?} {mob_holds_work}"
                        );
                    }
                }
            }
        }
        assert_eq!(
            handover_verdict(
                false,
                MarkedInbox::Empty,
                marked,
                NotRegistered { read_before: false },
                false
            ),
            EndsOnTheNextRead,
            "the shape itself: off the roster, an empty object, not registered"
        );
        assert_eq!(
            handover_verdict(true, MarkedInbox::Holds, unmarked, Unanswered, false),
            Work,
            "an item counts whatever is known of the session"
        );
    }

    /// The record of a flow run's dispatches: an aborted run marks exactly
    /// the sessions it dispatched to; a run that dispatched to none marks
    /// none; a run aborted twice marks nothing more; a run with no record
    /// marks every member hosted here; a run the actor dropped has no
    /// record left.
    #[test]
    fn an_aborted_flow_run_marks_the_sessions_it_dispatched_to() {
        let marks = IdleScanMarks::default();
        let run = crate::ids::RunId::new();
        let idle_run = crate::ids::RunId::new();
        let ended_run = crate::ids::RunId::new();
        let driven = SessionId::new();
        let ended_runs_member = SessionId::new();
        for started in [&run, &idle_run, &ended_run] {
            marks.note_flow_run_started(started);
        }
        marks.note_flow_dispatch(&run, &driven);
        marks.note_flow_dispatch(&run, &driven);
        marks.note_flow_dispatch(&ended_run, &ended_runs_member);

        marks.note_aborted_flow_task(&idle_run);
        let none = marks.snapshot();
        assert!(none.aborted_task_sessions.is_empty());
        assert!(!none.aborted_task_concerns_every_member);

        marks.note_aborted_flow_task(&run);
        marks.note_aborted_flow_task(&run);
        let named = marks.snapshot();
        assert_eq!(
            named.aborted_task_sessions.iter().collect::<Vec<_>>(),
            [&driven],
            "the session the run dispatched to, and no other"
        );
        assert!(!named.aborted_task_concerns_every_member);

        // A run that ended properly: its record is dropped, and a late
        // abort of it has no record to name anyone by.
        marks.forget_flow_run(&ended_run);
        marks.note_aborted_flow_task(&ended_run);
        let fallback = marks.snapshot();
        assert!(fallback.aborted_task_concerns_every_member);
        assert!(!fallback.aborted_task_sessions.contains(&ended_runs_member));
    }

    /// The hand-over marks stay bounded: one mark per session and object,
    /// and one mark of a gone object per session.
    #[test]
    fn the_hand_over_marks_are_one_per_session_and_object() {
        fn object(name: &str) -> Arc<dyn CoreCommsRuntime> {
            Arc::new(
                meerkat_comms::CommsRuntime::inproc_only(name).expect("create a comms runtime"),
            )
        }
        let marks = IdleScanMarks::default();
        const ROW: crate::runtime::idle_marks::HandoverSite =
            crate::runtime::idle_marks::HandoverSite::Row;
        let session = SessionId::new();
        let other_session = SessionId::new();
        let first = object("marks-bounded-first");
        marks.note_inbox_handover(&session, &first, None, ROW);
        marks.note_inbox_handover(&session, &first, None, ROW);
        marks.note_inbox_handover(&other_session, &first, None, ROW);
        assert_eq!(
            marks.inbox_handovers().len(),
            2,
            "one per session and object"
        );

        // Two objects of the session go, one after the other: one mark of a
        // gone object stands for the session, beside the live one's.
        let second = object("marks-bounded-second");
        let third = object("marks-bounded-third");
        marks.note_inbox_handover(&session, &second, None, ROW);
        drop(second);
        marks.note_inbox_handover(&session, &third, None, ROW);
        drop(third);
        let fourth = object("marks-bounded-fourth");
        marks.note_inbox_handover(&session, &fourth, None, ROW);
        let standing = marks.inbox_handovers();
        let of_session: Vec<_> = standing
            .iter()
            .filter(|mark| mark.session_id == session)
            .collect();
        assert_eq!(
            of_session
                .iter()
                .filter(|mark| mark.comms.is_none())
                .count(),
            1,
            "one mark of a gone object"
        );
        assert_eq!(
            of_session
                .iter()
                .filter(|mark| mark.comms.is_some())
                .count(),
            2,
            "the two live objects"
        );

        // Settling: an ended mark is cleared by its id and the count of
        // raises the attempt read. A mark the mob raised again since (a
        // hand-over to the same object) is kept.
        let ended: Vec<(u64, u64)> = of_session
            .iter()
            .map(|mark| (mark.id, mark.raises))
            .collect();
        let raised_again = of_session
            .iter()
            .filter(|mark| mark.comms.is_some())
            .map(|mark| mark.id)
            .max()
            .expect("the mark of the object marked last");
        marks.note_inbox_handover(&session, &fourth, None, ROW);
        marks.settle_inbox_handovers(&ended, Vec::new(), &[]);
        let kept: Vec<(u64, u64)> = marks
            .inbox_handovers()
            .iter()
            .filter(|mark| mark.session_id == session)
            .map(|mark| (mark.id, mark.raises))
            .collect();
        assert_eq!(
            kept,
            [(raised_again, 2)],
            "only the mark raised again since the attempt read it stands"
        );
        // A first "not registered" read is remembered at the mark's count of
        // raises: a raise starts over, and so does an attempt that read
        // another answer.
        let read_before = |marks: &IdleScanMarks| {
            marks
                .inbox_handovers()
                .iter()
                .filter(|mark| mark.session_id == session)
                .map(|mark| mark.unregistered_read_before())
                .collect::<Vec<_>>()
        };
        assert_eq!(read_before(&marks), [false]);
        marks.settle_inbox_handovers(&[], Vec::new(), &kept);
        assert_eq!(read_before(&marks), [true]);
        marks.forget_first_ending_reads();
        assert_eq!(
            read_before(&marks),
            [false],
            "the next observation starts over"
        );
        marks.settle_inbox_handovers(&[], Vec::new(), &kept);
        assert_eq!(read_before(&marks), [true]);
        marks.note_inbox_handover(&session, &fourth, None, ROW);
        assert_eq!(read_before(&marks), [false], "a raise starts over");
        marks.settle_inbox_handovers(&[], Vec::new(), &[(raised_again, 3)]);
        assert_eq!(read_before(&marks), [true]);
        marks.settle_inbox_handovers(&[], Vec::new(), &[]);
        assert_eq!(
            read_before(&marks),
            [false],
            "an attempt that read another answer forgets the first read"
        );
        // The next attempt reads the new count and clears it.
        let kept = [(raised_again, 3)];
        marks.settle_inbox_handovers(&kept, Vec::new(), &[]);
        assert!(
            marks
                .inbox_handovers()
                .iter()
                .all(|mark| mark.session_id == other_session)
        );
    }
}
