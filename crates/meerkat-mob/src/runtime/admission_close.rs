//! Public ownership of a running mob and the Closing admission state (D67).
//!
//! Every exported [`MobHandle`](super::MobHandle) clone carries one shared
//! public-owner token. The actor's own clones (flow executor, event pumps,
//! recovery drivers, member tools) and read-only views do not, so they never
//! keep a mob open for its owners. A foreground operation started on behalf
//! of an owner can take a lease of its own with `acquire_owner`, from any
//! handle, while admission is open.
//!
//! When the last owner (token or lease) drops, the actor observes the release
//! on its serialized loop and closes admission as soon as the mob is idle. An
//! explicit `close_if_idle` and an unconditional `close_admission` enter the
//! same Closing state. Owner presence and the close are decided together under
//! one lock ([`MobOwnership`]), so an owner acquired before an idle close
//! keeps that close from closing (an unconditional `close_admission` closes
//! with owners and admitted work present, by design) and an acquisition after
//! any close is refused. Guarded work (`work_guard`) is read under that
//! same lock in the decision: an idle close and a last-owner close count
//! the open guards with the runs and close nothing while one is open, and
//! a holder that takes its guard and then reads the close sees it. Closing
//! never stops
//! admitted work: the ordinary Stop, Shutdown and Destroy remain the teardown
//! path. An admitted Shutdown closes admission itself, before its teardown;
//! so do an admitted Destroy, a durability fail-stop and a dispatch failure
//! that stops the actor, and a lost actor task closes it from its spawn
//! wrapper, so no actor exit leaves admission open. A Stop leaves it open.

use std::sync::{Arc, Mutex};

use crate::tokio::sync::Notify;

/// What a scan that ran found: its accounted work and what it could not
/// read. Only the scan's own module builds one (`actor::idle_scan`), so an
/// observation that holds one is an observation whose scan ran.
#[cfg(feature = "runtime-adapter")]
pub(super) use super::actor::idle_scan::IdleScanResult;

/// A build without the runtime adapter has no scan: the scan's result has
/// no value there, and every observation is built from its absence.
#[cfg(not(feature = "runtime-adapter"))]
pub(super) enum IdleScanResult {}

#[cfg(not(feature = "runtime-adapter"))]
impl IdleScanResult {
    fn into_parts(self) -> (MobAccountedWork, MobUnread) {
        match self {}
    }
}

/// What an observation knows without asking a member: how many members the
/// machine records a placement for, and whether the mob has no runtime
/// adapter. Carried into the answer of an observation whose scan did not
/// run.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct MobObservationCheapFacts {
    pub(super) members_placed: usize,
    pub(super) no_runtime_adapter: bool,
}

/// Why a mob's admission closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MobAdmissionCloseReason {
    /// An explicit `close_if_idle` found the mob idle.
    IdleClose,
    /// The last public owner handle dropped and the mob was then idle.
    LastOwnerReleased,
    /// The embedder closed admission unconditionally to stand the mob down.
    StandDown,
    /// The mob admitted a Shutdown: [`MobHandle::shutdown`](super::MobHandle::shutdown)
    /// closes admission before its teardown, and the actor accepts no more
    /// commands once the Shutdown completes.
    Shutdown,
    /// The mob's destroy was admitted (its durable destroy marker is
    /// written): the actor exits once the destroy completes.
    Destroyed,
    /// The actor fail-stopped for a cold recovery and takes no further
    /// command: a durable mutation's outcome stayed uncertain, or its durable
    /// recovery failed before it admitted a command.
    DurabilityFailStop,
    /// The actor task ended without its loop returning (a panic or an
    /// abort), so the mob takes no further command.
    ActorLost,
    /// A structural composition dispatch failure at a loop boundary stopped
    /// the actor, so the mob takes no further command.
    DispatchFailed,
}

impl std::fmt::Display for MobAdmissionCloseReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IdleClose => f.write_str("idle close"),
            Self::LastOwnerReleased => f.write_str("last public owner released"),
            Self::StandDown => f.write_str("stand down"),
            Self::Shutdown => f.write_str("shutdown"),
            Self::Destroyed => f.write_str("destroyed"),
            Self::DurabilityFailStop => f.write_str("durability fail-stop"),
            Self::ActorLost => f.write_str("actor lost"),
            Self::DispatchFailed => f.write_str("dispatch failure"),
        }
    }
}

/// What kept a mob open when it was asked to close. Counts are diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MobBusy {
    /// Members being spawned, retired, revived or respawned, unresolved
    /// kickoffs and identity convergence, and mob lifecycle operations (stop,
    /// resume, shutdown) still in progress.
    pub roster_transitions: usize,
    /// Flow runs, member sessions holding accepted work (queued, held or
    /// running) or an open live channel, peer deliveries and member effects
    /// in flight. In the answer of a close, also the mob's open work
    /// guards: work that left its caller and that no table of the actor
    /// holds (a claimed peer wake ask whose wake is not queued yet, for
    /// one). An observation carries those as accounted work, not here.
    pub runs: usize,
    /// Work parked or deferred ahead of its admission.
    pub parked_admission: usize,
    /// Foreground operations holding an owner lease from `acquire_owner`.
    pub foreground_owners: usize,
}

impl MobBusy {
    /// Whether nothing kept the mob open.
    pub fn is_idle(&self) -> bool {
        self.roster_transitions == 0
            && self.runs == 0
            && self.parked_admission == 0
            && self.foreground_owners == 0
    }
}

/// Answer of [`MobHandle::close_if_idle`](super::MobHandle::close_if_idle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CloseIfIdleOutcome {
    /// The mob was idle; admission is now closed.
    Closed,
    /// Admission was already closed, for this reason.
    AlreadyClosed(MobAdmissionCloseReason),
    /// Work, a roster transition or a foreground owner was in flight;
    /// admission stays open and nothing was touched.
    Busy(MobBusy),
}

/// Work the mob machine records as held or owed, which the idle close's
/// counts ([`MobBusy`]) do not read. Each field is one fact of the machine's
/// own state, read by the actor in the step of the observation; none is
/// worked out from another. The idle close is not decided on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct MobMachineHeld {
    /// Member incarnations the machine marks as retiring.
    pub members_retiring: usize,
    /// Sessions whose runtime retirement the machine holds pending.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub retire_sessions_pending: usize,
    /// Flow runs the machine holds pending or running.
    pub flow_runs_open: usize,
    /// Members that are not materialized and are owed a wake.
    pub boot_work_owed: usize,
    /// Members the machine holds for a host preparation, each with its
    /// cause. A member can stand here for long with no work behind it: until
    /// its host declares the role, or prepares it.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub host_preparations_held: usize,
    /// Members owed the delivery of their operator instruction snapshot.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub instructions_owed: usize,
    /// Completions and turn outcomes still owed for members placed on a
    /// host.
    pub placed_obligations: usize,
    /// Placed completions with a cancel requested, or resolved and not yet
    /// closed.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub placed_completions_settling: usize,
    /// Placed kickoffs pending, or resolved and not yet closed.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub placed_kickoffs_open: usize,
    /// Remote turn outcomes committed, or resolved and not yet closed.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub remote_turns_settling: usize,
    /// Route installs, recipient trust and edge repairs still owed.
    pub wiring_obligations: usize,
    /// Repairs still owed for an external peer edge of a local member.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub external_edge_repairs_owed: usize,
    /// A declared apply is between its first and its last step.
    pub declared_apply_open: bool,
    /// Constructions of identity members that are held or activating.
    pub constructions_held: usize,
    /// An adaptive run is open.
    pub adaptive_run_open: bool,
    /// Host binds requested and not yet bound.
    pub host_binds_requested: usize,
    /// Members whose kickoff was started and whose callback the machine
    /// still waits for.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub kickoff_callbacks_pending: usize,
    /// Member runtimes whose session ingress the machine still owes a
    /// detach.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub session_ingress_detaches_pending: usize,
}

impl MobMachineHeld {
    /// Whether the machine records none of these.
    pub fn is_none(&self) -> bool {
        self.members_retiring == 0
            && self.retire_sessions_pending == 0
            && self.flow_runs_open == 0
            && self.boot_work_owed == 0
            && self.host_preparations_held == 0
            && self.instructions_owed == 0
            && self.placed_obligations == 0
            && self.placed_completions_settling == 0
            && self.placed_kickoffs_open == 0
            && self.remote_turns_settling == 0
            && self.wiring_obligations == 0
            && self.external_edge_repairs_owed == 0
            && !self.declared_apply_open
            && self.constructions_held == 0
            && !self.adaptive_run_open
            && self.host_binds_requested == 0
            && self.kickoff_callbacks_pending == 0
            && self.session_ingress_detaches_pending == 0
    }
}

/// One reason an observation that counted nothing in flight still cannot
/// say that nothing is: a piece of evidence it could not read, could not
/// validate, or that was lost. Each cause is a fact of its own, never
/// worked out from another.
///
/// A mark of a session no member read of the observation covered, which
/// only the runtime's own answer would end, stands under its cause through
/// the first such answer and ends at the second: one sample taken after
/// the reads of the members ends nothing.
///
/// Provisional: observation-only; not a stable contract; may change or be
/// removed in any release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MobUnknownCause {
    /// The mob has no runtime adapter (or the build has none), so no
    /// member's work was read.
    NoRuntimeAdapter,
    /// The mob machine records a placement for a member: it runs on a host,
    /// and its own work is not read from here.
    MembersPlaced,
    /// A member's session is not registered with the runtime of this
    /// process, and the store could not say within the observation's bound
    /// whether it holds durable work.
    SessionsNotReadable,
    /// A member's inbox could not be read: the member has no session or no
    /// comms runtime here, its inbox does not answer a snapshot, or no drain
    /// task of its session serves the runtime that was read.
    MemberInboxUnread,
    /// The mob addressed an item to a member's inbox (a peer message, a
    /// lifecycle notice, an injected event) and what became of it can no
    /// longer be read. Either the comms runtime object it went to is gone,
    /// so that inbox cannot be read, and the member's incarnation has not
    /// ended since: its session has not read unregistered, nor, by a member
    /// read, under another registration (a member that left the roster ends
    /// the mark only once its session reads unregistered). Or the object
    /// reads empty, but no member read of this observation covered the
    /// session, and the runtime could not be asked about it without
    /// waiting or still holds it, quiet: an empty inbox and one read taken
    /// after the others do not say that the session took nothing and sent
    /// nothing on. While the object lives the observation reads its inbox
    /// itself: an item still in it is that member's work.
    PeerDeliveryUnconfirmed,
    /// The evidence moved while it was read: a member's generation, the
    /// work guard's total or the retained exits' total differed between the
    /// two passes of the scan, on every attempt.
    Unstable,
    /// A member's runtime work could not be read without waiting, or was
    /// not complete.
    MemberWorkUnvalidated,
    /// A task the mob owned ended without settling its work guard (it
    /// panicked or was aborted): what it carried is lost from view until
    /// the actor is replaced.
    DetachedWorkLost,
    /// The actor aborted a task it had spawned while the mob kept running,
    /// and what that task had started in a member's runtime is not held by
    /// anything the observation reads, until the incarnations it concerned
    /// have ended: the member a pending spawn was building, or the members
    /// an aborted flow run dispatched a turn to.
    AbortedTaskLeftWork,
    /// The session service could not say which removed session actors are
    /// still exiting, or one is still exiting under a session this actor
    /// never bound ([`MobUnread::exits_pending_unbound`]).
    SessionExitUnread,
    /// A member's live channel work is not vouched for by this read. The
    /// replay of the rows a closed channel left did not end cleanly, so a
    /// row of the closed channel is not in the transcript or whether every
    /// row landed is not known; or that replay is still outstanding for a
    /// member the machine holds dormant; or the replay is still running
    /// under a registered member (the member's work is accounted beside
    /// the cause, so the mob stands busy). An open channel is a run in the
    /// released counts: the scan is not asked and the mob stands busy. A
    /// channel whose close's replay ended cleanly, or that went away on a
    /// path that detaches none, leaves no cause. A replay that did not end
    /// cleanly stands until another live channel is admitted on the session
    /// or the session is registered anew: the fact follows the channel
    /// admitted last, so from that admission on what that channel's own
    /// close leaves decides (a channel that goes away without a replay
    /// leaves no cause).
    LiveChannelUnread,
    /// The last scan of the remote turn intents could not read its store.
    RemoteTurnIntentsUnread,
    /// A member's previous attachment was still stopping when this actor
    /// took the member over.
    PreviousAttachmentCleanup,
    /// A member's resume failed after its inputs were requeued, and its run
    /// state has not been read again since.
    InputsOwedToNoRegistration,
    /// The observation did not run its scan: no member was asked and
    /// nothing was validated. The scan runs only on a running mob with
    /// admission open, no foreground lease, the released counts idle and
    /// the machine holding nothing; an observation that found one of those
    /// otherwise carries this fact, whatever it reads later in the same
    /// step.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    ScanNotRun,
    /// A session of this mob holds a seated member that is not a member of
    /// this mob (a member of a mob that a member of this one created or
    /// owns): that member's work is not read by this observation.
    OwnedMobMembersUnread,
    /// The mob holds a member as seated, and the registry of the session
    /// that owns the member's operation does not hold that operation as
    /// running or in flight.
    MemberOperationMissing,
}

impl MobUnknownCause {
    /// The cause's closed word, as surfaces render it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoRuntimeAdapter => "no_runtime_adapter",
            Self::MembersPlaced => "members_placed",
            Self::SessionsNotReadable => "sessions_not_readable",
            Self::MemberInboxUnread => "member_inbox_unread",
            Self::PeerDeliveryUnconfirmed => "peer_delivery_unconfirmed",
            Self::Unstable => "unstable",
            Self::MemberWorkUnvalidated => "member_work_unvalidated",
            Self::DetachedWorkLost => "detached_work_lost",
            Self::AbortedTaskLeftWork => "aborted_task_left_work",
            Self::SessionExitUnread => "session_exit_unread",
            Self::LiveChannelUnread => "live_channel_unread",
            Self::RemoteTurnIntentsUnread => "remote_turn_intents_unread",
            Self::PreviousAttachmentCleanup => "previous_attachment_cleanup",
            Self::InputsOwedToNoRegistration => "inputs_owed_to_no_registration",
            Self::ScanNotRun => "scan_not_run",
            Self::OwnedMobMembersUnread => "owned_mob_members_unread",
            Self::MemberOperationMissing => "member_operation_missing",
        }
    }
}

/// What one observation could not read, could not validate, or found lost.
/// Each field is recorded by the actor as the fact it is: a count where the
/// cause is per member, a flag where it is one fact. [`Self::causes`] names
/// the ones that stand. The default reads everything.
///
/// Provisional: observation-only; not a stable contract; may change or be
/// removed in any release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct MobUnread {
    /// [`MobUnknownCause::NoRuntimeAdapter`].
    pub no_runtime_adapter: bool,
    /// Members the machine records a placement for
    /// ([`MobUnknownCause::MembersPlaced`]).
    pub members_placed: usize,
    /// Members whose session is not registered here and whose durable work
    /// the store did not answer for ([`MobUnknownCause::SessionsNotReadable`]).
    pub sessions_not_readable: usize,
    /// Members whose inbox could not be read
    /// ([`MobUnknownCause::MemberInboxUnread`]).
    pub member_inbox_unread: usize,
    /// Members handed an item whose acceptance can no longer be read
    /// ([`MobUnknownCause::PeerDeliveryUnconfirmed`]).
    pub peer_delivery_unconfirmed: usize,
    /// [`MobUnknownCause::Unstable`].
    pub unstable: bool,
    /// Members whose runtime work could not be read or was not complete
    /// ([`MobUnknownCause::MemberWorkUnvalidated`]).
    pub member_work_unvalidated: usize,
    /// [`MobUnknownCause::DetachedWorkLost`].
    pub detached_work_lost: bool,
    /// Members an aborted task of the actor concerned
    /// ([`MobUnknownCause::AbortedTaskLeftWork`]).
    pub aborted_task_left_work: usize,
    /// [`MobUnknownCause::SessionExitUnread`].
    pub session_exit_unread: bool,
    /// Removed session actors still exiting under a session this actor
    /// never bound: the evidence behind
    /// [`MobUnknownCause::SessionExitUnread`] when the read itself answered.
    pub exits_pending_unbound: usize,
    /// Members whose live channel work is not vouched for
    /// ([`MobUnknownCause::LiveChannelUnread`]).
    pub live_channel_unread: usize,
    /// [`MobUnknownCause::RemoteTurnIntentsUnread`].
    pub remote_turn_intents_unread: bool,
    /// Members whose previous attachment was still stopping at the take
    /// over ([`MobUnknownCause::PreviousAttachmentCleanup`]).
    pub previous_attachment_cleanup: usize,
    /// Members whose resume failed after a requeue
    /// ([`MobUnknownCause::InputsOwedToNoRegistration`]).
    pub inputs_owed_to_no_registration: usize,
    /// Seated members of another mob found under a session of this one
    /// ([`MobUnknownCause::OwnedMobMembersUnread`]).
    pub owned_mob_members_unread: usize,
    /// Seated members of this mob whose operation its owner's registry
    /// does not hold as running or in flight
    /// ([`MobUnknownCause::MemberOperationMissing`]).
    pub member_operation_missing: usize,
    /// The observation's scan did not run
    /// ([`MobUnknownCause::ScanNotRun`]). Written by the one place that
    /// builds an observation, from the absence of a scan's result.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub scan_not_run: bool,
}

impl MobUnread {
    /// The causes that stand, in a fixed order.
    pub fn causes(&self) -> impl Iterator<Item = MobUnknownCause> + '_ {
        [
            (self.no_runtime_adapter, MobUnknownCause::NoRuntimeAdapter),
            (self.members_placed > 0, MobUnknownCause::MembersPlaced),
            (
                self.sessions_not_readable > 0,
                MobUnknownCause::SessionsNotReadable,
            ),
            (
                self.member_inbox_unread > 0,
                MobUnknownCause::MemberInboxUnread,
            ),
            (
                self.peer_delivery_unconfirmed > 0,
                MobUnknownCause::PeerDeliveryUnconfirmed,
            ),
            (self.unstable, MobUnknownCause::Unstable),
            (
                self.member_work_unvalidated > 0,
                MobUnknownCause::MemberWorkUnvalidated,
            ),
            (self.detached_work_lost, MobUnknownCause::DetachedWorkLost),
            (
                self.aborted_task_left_work > 0,
                MobUnknownCause::AbortedTaskLeftWork,
            ),
            (
                self.session_exit_unread || self.exits_pending_unbound > 0,
                MobUnknownCause::SessionExitUnread,
            ),
            (
                self.live_channel_unread > 0,
                MobUnknownCause::LiveChannelUnread,
            ),
            (
                self.remote_turn_intents_unread,
                MobUnknownCause::RemoteTurnIntentsUnread,
            ),
            (
                self.previous_attachment_cleanup > 0,
                MobUnknownCause::PreviousAttachmentCleanup,
            ),
            (
                self.inputs_owed_to_no_registration > 0,
                MobUnknownCause::InputsOwedToNoRegistration,
            ),
            (
                self.owned_mob_members_unread > 0,
                MobUnknownCause::OwnedMobMembersUnread,
            ),
            (
                self.member_operation_missing > 0,
                MobUnknownCause::MemberOperationMissing,
            ),
            (self.scan_not_run, MobUnknownCause::ScanNotRun),
        ]
        .into_iter()
        .filter_map(|(stands, cause)| stands.then_some(cause))
    }

    /// Whether every piece of evidence was read: no cause stands.
    pub fn is_none(&self) -> bool {
        self.causes().next().is_none()
    }
}

/// Work one observation accounted for beyond the idle close's counts
/// ([`MobBusy`]) and the machine's held work ([`MobMachineHeld`]): what the
/// actor handed off and has not taken back, and what its members hold. The
/// actor reads it only on a running mob with admission open and no
/// foreground lease held, whose released counts are idle and whose machine
/// holds nothing; otherwise it is the
/// default, which accounts for nothing. The idle close is not decided on
/// this value: of what it counts, the close reads the open work guards
/// alone, from the counter itself.
///
/// Provisional: observation-only; not a stable contract; may change or be
/// removed in any release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct MobAccountedWork {
    /// Tasks carrying work of the mob that the actor has spawned and not
    /// yet joined.
    pub work_tasks: usize,
    /// Work that left its caller under a work guard and has not ended. An
    /// idle close and a last-owner close count the open guards too, with
    /// their runs.
    pub guarded_work: usize,
    /// Entries of the actor's own tables of work it owes or retries. Two of
    /// them (releases reserved for a host's orphaned member, and members
    /// held for a host preparation) can stand for long with no work behind
    /// them.
    pub actor_tables: usize,
    /// Members whose runtime shows unfinished work, or whose inbox is not
    /// empty.
    pub member_work: usize,
    /// Of `member_work`: the members whose only unfinished work is a member
    /// their session is seating or retiring (an operation of the member
    /// kind in flight under the session, and nothing else in either pass).
    pub member_work_seating_only: usize,
    /// Removed session actors still exiting under a session this actor
    /// bound.
    pub session_exits_pending: usize,
    /// Members whose session is not registered here and whose store holds
    /// durable work.
    pub durable_unregistered_work: usize,
    /// Commands queued behind the observation in the actor's queue. A
    /// caller's command counts like any other.
    pub queued_commands: usize,
}

impl MobAccountedWork {
    /// Whether nothing was accounted for.
    pub fn is_none(&self) -> bool {
        self.work_tasks == 0
            && self.guarded_work == 0
            && self.actor_tables == 0
            && self.member_work == 0
            && self.session_exits_pending == 0
            && self.durable_unregistered_work == 0
            && self.queued_commands == 0
    }
}

/// How a mob that takes no more work ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MobFinished {
    /// The mob's lifecycle is Completed.
    Completed,
    /// The mob's lifecycle is Destroyed (a destroy is admitted).
    Destroyed,
}

/// What one observation says about the mob as a whole
/// ([`MobIdleObservation::standing`]). A match on it keeps a wildcard arm.
///
/// [`Self::Idle`] is said only when every piece of evidence was read
/// complete, found nothing, and was validated over one interval: the actor
/// reads its own accounting, then every member twice, then its accounting
/// again, and answers idle only if nothing moved between the two passes. A
/// scan that only finds the evidence moving is repeated, up to
/// `IDLE_SCAN_ATTEMPTS` (3) times in one observation. A member whose
/// session is not registered with the runtime here is asked of the store,
/// and all such reads of one observation share one bound,
/// `UNREGISTERED_MEMBER_WORK_READ_BOUND` (two seconds); no bound turns
/// anything into idle. Evidence that could not be read, could not be
/// validated or was lost answers [`Self::Unknown`] with each cause as its
/// own value. The released [`MobIdleObservation::is_idle`] keeps its
/// meaning (nothing in the four counts and admission open: the mob an idle
/// close would have closed at that instant, but for a work guard open
/// then, which the close counts and this read does not) and is true
/// wherever the standing is idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobStanding {
    /// Work is in flight: a count of [`MobBusy`] is not zero, the mob
    /// machine records work it holds or owes ([`MobMachineHeld`]), the
    /// observation accounted for work of its own ([`MobAccountedWork`]), or
    /// the mob is still being created.
    Busy,
    /// A running mob with admission open in which nothing is in flight:
    /// every piece of evidence was read, was empty, and held still over the
    /// scan.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    Idle,
    /// Nothing was counted in flight and the mob's lifecycle has ended: it
    /// takes no more work.
    Finished(MobFinished),
    /// Nothing was counted in flight and admission is closed, for this
    /// reason, on a mob whose lifecycle has not ended: this actor takes no
    /// more work. A mob closed because it was idle is closed, not finished.
    Closed(MobAdmissionCloseReason),
    /// Nothing was counted in flight and the mob is Stopped: paused, with
    /// admission open, until it is resumed.
    Stopped,
    /// Nothing was counted in flight on a running mob with admission open,
    /// and the observation did not read all the evidence that nothing is.
    /// [`MobUnread::causes`] names what it did not read.
    Unknown(MobUnread),
}

impl MobStanding {
    /// The standing's closed word, as surfaces render it.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Idle => "idle",
            Self::Finished(_) => "finished",
            Self::Closed(_) => "closed",
            Self::Stopped => "stopped",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// Answer of [`MobHandle::observe_idle`](super::MobHandle::observe_idle):
/// what one observation on the actor's serialized admission path found, the
/// counts an idle close is decided on. (The close also counts the mob's
/// open work guards with its runs; an observation carries those as
/// accounted work.) Nothing is decided by it and
/// nothing is closed, held or reserved: the mob may be busy again, or
/// closed, when the caller next acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct MobIdleObservation {
    /// What was in flight. The counts are diagnostic: their categories
    /// overlap, and the native work of the members' sessions is read only
    /// when the actor's own counts are idle.
    pub busy: MobBusy,
    /// Why the mob's admission is closed, when it is. A mob whose admission
    /// is closed takes no new work, whatever `busy` says.
    pub admission_closed: Option<MobAdmissionCloseReason>,
    /// The mob's lifecycle phase, read by the actor in the same step.
    pub phase: crate::MobState,
    /// Work the mob machine records as held or owed, which `busy` does not
    /// read.
    pub machine_held: MobMachineHeld,
    /// Work the observation accounted for beyond `busy` and `machine_held`.
    ///
    /// Provisional: observation-only; not a stable contract; may change or
    /// be removed in any release.
    pub accounted: MobAccountedWork,
    /// What the observation did not read.
    pub unread: MobUnread,
}

impl MobIdleObservation {
    /// Whether the observation found nothing in flight and admission open:
    /// the mob an idle close would have closed at that instant, but for a
    /// work guard open then (the close counts the open guards with its
    /// runs; this read does not). It reads
    /// `busy` and `admission_closed` only, as it always has: it is true of
    /// a Stopped mob and of a Completed one whose admission is open, and it
    /// does not know what the observation did not read. Ask
    /// [`Self::standing`] to tell those apart.
    pub fn is_idle(&self) -> bool {
        self.busy.is_idle() && self.admission_closed.is_none()
    }

    /// What the observation says about the mob as a whole, as one typed
    /// answer: busy, idle, finished, closed, stopped, or unknown with the
    /// evidence it did not read.
    ///
    /// It covers the mob's own admission and nothing outside it: a schedule
    /// that is due, a delivery another owner holds for one of its members,
    /// and the mobs its members created are outside the answer's scope, not
    /// unread evidence of it. The events of a turn that has ended and that
    /// are not yet projected to the event store are not work of this
    /// answer either: the turn is over and nothing more acts on the mob; a
    /// caller that needs those events waits for the projection itself.
    ///
    /// Busy wherever a fact shows work, unknown otherwise: a running mob
    /// with admission open and nothing in flight answers
    /// [`MobStanding::Idle`] when the observation read everything
    /// ([`MobUnread::is_none`]) and [`MobStanding::Unknown`] with the
    /// causes that stand when it did not.
    pub fn standing(&self) -> MobStanding {
        use crate::MobState;
        if !self.busy.is_idle()
            || !self.machine_held.is_none()
            || self.phase == MobState::Creating
            || !self.accounted.is_none()
        {
            return MobStanding::Busy;
        }
        match (self.phase, self.admission_closed) {
            (MobState::Completed, _) => MobStanding::Finished(MobFinished::Completed),
            (MobState::Destroyed, _) => MobStanding::Finished(MobFinished::Destroyed),
            (_, Some(reason)) => MobStanding::Closed(reason),
            (MobState::Stopped, None) => MobStanding::Stopped,
            (MobState::Running | MobState::Creating, None) => {
                if self.unread.is_none() {
                    MobStanding::Idle
                } else {
                    MobStanding::Unknown(self.unread)
                }
            }
        }
    }

    /// This observation with the members its members seat LEFT OUT, but
    /// for `kept` of the member operations it did not match: what the mob
    /// says of itself when a member that a session of this mob seats, is
    /// seating or is retiring in another mob does not enter the answer. A
    /// member whose only unfinished work is such a seating or retirement
    /// is not counted as work, and of the member operations the
    /// observation did not match (the cause `owned_mob_members_unread`) at
    /// most `kept` stay. Everything else is as it was read, so for a mob
    /// none of whose members seats a member the observation is unchanged.
    ///
    /// With `kept` zero it is the mob's own admission for a caller that may
    /// not be told of any mob below this one: it does not move with whether
    /// such a mob exists, has a member, or is gaining or losing one. A
    /// surface that reads some of the mobs below passes the number of
    /// unmatched operations that name a member of a mob it read. One thing
    /// of the left-out members can still show: `unstable`, which an
    /// observation answers when what it read moved in every one of its
    /// attempts; it names nothing, and any member's activity can cause it.
    #[must_use]
    pub fn without_seated_members(mut self, kept: usize) -> Self {
        self.accounted.member_work = self
            .accounted
            .member_work
            .saturating_sub(self.accounted.member_work_seating_only);
        self.accounted.member_work_seating_only = 0;
        self.unread.owned_mob_members_unread = self.unread.owned_mob_members_unread.min(kept);
        self
    }
}

/// Owner presence and the Closing state of one mob, shared by its handles and
/// its actor. The actor writes `closed`, and so does the actor task's end
/// guard, only once the actor future has stopped (a lost task); every write
/// decides under the same lock that owner acquisition takes.
pub(super) struct MobOwnership {
    state: Mutex<OwnershipState>,
    /// Signalled when the last owner drops. A stored permit survives until
    /// the actor waits, so the release is never lost.
    released: Notify,
}

#[derive(Default)]
struct OwnershipState {
    root_owner: bool,
    leases: usize,
    closed: Option<MobAdmissionCloseReason>,
}

impl OwnershipState {
    fn owned(&self) -> bool {
        self.root_owner || self.leases > 0
    }
}

/// The close the actor is deciding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseRequest {
    /// `close_if_idle`: closes only an idle mob with no foreground owner.
    IfIdle,
    /// The latched last-owner release: closes only when no owner is present
    /// any more and the mob is idle.
    LastOwnerReleased,
    /// `close_admission`: closes unconditionally, keeping the first reason.
    Unconditional(MobAdmissionCloseReason),
}

/// The actor's decision for one [`CloseRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseDecision {
    /// Admission closed now, for this reason; `busy` is what was in flight.
    Closed {
        reason: MobAdmissionCloseReason,
        busy: MobBusy,
    },
    /// Admission was already closed.
    AlreadyClosed {
        reason: MobAdmissionCloseReason,
        busy: MobBusy,
    },
    /// Admission stays open.
    Busy(MobBusy),
    /// A last-owner release found an owner present again: nothing to close.
    OwnerPresent,
}

impl MobOwnership {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(OwnershipState::default()),
            released: Notify::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, OwnershipState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mint the root token the launched handle carries. Called once.
    pub(super) fn mint_root(self: &Arc<Self>) -> Arc<MobPublicOwner> {
        self.lock().root_owner = true;
        Arc::new(MobPublicOwner {
            ownership: Arc::clone(self),
            kind: OwnerKind::Root,
        })
    }

    /// Take an owner lease while admission is open.
    pub(super) fn acquire_lease(
        self: &Arc<Self>,
    ) -> Result<Arc<MobPublicOwner>, MobAdmissionCloseReason> {
        let mut state = self.lock();
        if let Some(reason) = state.closed {
            return Err(reason);
        }
        state.leases = state.leases.saturating_add(1);
        drop(state);
        Ok(Arc::new(MobPublicOwner {
            ownership: Arc::clone(self),
            kind: OwnerKind::Lease,
        }))
    }

    /// Resolves after the last owner dropped (or immediately, for a release
    /// signalled before the wait).
    pub(super) fn released(&self) -> &Notify {
        &self.released
    }

    /// Decide one close. `busy` is evaluated under the ownership lock, on the
    /// actor's serialized path, so no owner can be acquired between the
    /// decision and the close.
    pub(super) fn decide(
        &self,
        request: CloseRequest,
        busy: impl FnOnce() -> MobBusy,
    ) -> CloseDecision {
        let mut state = self.lock();
        if request == CloseRequest::LastOwnerReleased && state.owned() {
            return CloseDecision::OwnerPresent;
        }
        let mut busy = busy();
        busy.foreground_owners = state.leases;
        if let Some(reason) = state.closed {
            return CloseDecision::AlreadyClosed { reason, busy };
        }
        let reason = match request {
            CloseRequest::IfIdle => MobAdmissionCloseReason::IdleClose,
            CloseRequest::LastOwnerReleased => MobAdmissionCloseReason::LastOwnerReleased,
            CloseRequest::Unconditional(reason) => reason,
        };
        if !matches!(request, CloseRequest::Unconditional(_)) && !busy.is_idle() {
            return CloseDecision::Busy(busy);
        }
        state.closed = Some(reason);
        CloseDecision::Closed { reason, busy }
    }

    /// Read what a close is decided on, and decide nothing: `busy` with the
    /// foreground leases, and why admission is closed when it is, both under
    /// the ownership lock. The root owner is not a busy term, as it is none
    /// for an idle close. Nothing is written. The phase and the machine's
    /// held work are the actor's own reads of the same step, carried as
    /// given.
    ///
    /// THE ONE PLACE THAT BUILDS AN OBSERVATION. `scan` is the scan's
    /// result, a value only the scan can build: with it the observation
    /// carries what the scan accounted for and could not read. Without it
    /// the scan did not run, and the observation says so itself
    /// (`scan_not_run`), beside the default accounted work and the cheap
    /// facts: no caller hands in what was not read. So no observation whose
    /// scan did not run can stand idle, whatever the leases read here are
    /// (a lease that kept the scan from running may be released before
    /// this read).
    pub(super) fn observe(
        &self,
        mut busy: MobBusy,
        phase: crate::MobState,
        machine_held: MobMachineHeld,
        scan: Option<IdleScanResult>,
        cheap: MobObservationCheapFacts,
    ) -> MobIdleObservation {
        let (accounted, unread) = match scan {
            Some(scan) => scan.into_parts(),
            None => (
                MobAccountedWork::default(),
                MobUnread {
                    no_runtime_adapter: cheap.no_runtime_adapter,
                    members_placed: cheap.members_placed,
                    scan_not_run: true,
                    ..MobUnread::default()
                },
            ),
        };
        let state = self.lock();
        busy.foreground_owners = state.leases;
        MobIdleObservation {
            busy,
            admission_closed: state.closed,
            phase,
            machine_held,
            accounted,
            unread,
        }
    }

    /// Why admission is closed, when it is, and how many foreground leases
    /// are held: the two facts of this lock the idle scan's gate reads.
    pub(super) fn closed_and_leases(&self) -> (Option<MobAdmissionCloseReason>, usize) {
        let state = self.lock();
        (state.closed, state.leases)
    }

    fn release(&self, kind: OwnerKind) {
        let mut state = self.lock();
        match kind {
            OwnerKind::Root => state.root_owner = false,
            OwnerKind::Lease => state.leases = state.leases.saturating_sub(1),
        }
        let last = !state.owned() && state.closed.is_none();
        drop(state);
        if last {
            self.released.notify_one();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnerKind {
    Root,
    Lease,
}

/// One owner of a mob: the root token shared by the launched handle's clones,
/// or a lease taken by `acquire_owner` and shared by that handle's clones.
pub(super) struct MobPublicOwner {
    ownership: Arc<MobOwnership>,
    kind: OwnerKind,
}

impl Drop for MobPublicOwner {
    fn drop(&mut self) {
        self.ownership.release(self.kind);
    }
}
