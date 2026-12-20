//! The schedule host's side of WorkGraph waits.
//!
//! WorkGraph owns each wait and decides how it ends; it owns no timer and
//! delivers nothing. The schedule host is the one timer and the one
//! deliverer: it arms each wait's deadline as a labelled one-off schedule of
//! its own on the host runnable [`WORKGRAPH_WAIT_RUNNABLE`],
//! observes the due waits of the whole store at a time it supplies, and
//! delivers each owed wake once, under the wake's own key.
//!
//! Three things run the same delivery pass: a run of the reserved runnable
//! (after it observed the due waits), the notice a store gives after a
//! commit that ended a wait, and the pass a host runs once when it starts.
//! A wake whose recipient cannot be woken right now stays owed and is
//! delivered again after a pause, under the same key. A wake whose
//! recipient ended ends as undeliverable, once, and only on a host's
//! positive statement: a session whose archive is committed, a member whose
//! identity delivery fails for a missing target. A recipient a host merely
//! cannot find (a member whose mob the mob host states it does not hold, a
//! session it has no record of) keeps its wake owed, and each pass that
//! finds it so tells the wait, with the time the pass observes: the wait
//! ends such a wake, with a reason of its own, once its deadline plus a
//! fixed age has passed ([`WORK_WAIT_OWNER_NOT_FOUND_AGE`]). A session that
//! its session host states it will never deliver a wake to, by a typed fact
//! about its own record
//! ([`WakeSessionStanding::NeverDeliveredHere`]), is asked for no delivery:
//! its wake ages to the same time and ends there as undeliverable, because
//! its owner was found and another host may still have delivered it until
//! then. A wake whose delivery, when asked, answers the same of this host
//! ([`WakePromptDelivery::NeverDeliveredHere`]) takes the same path from
//! there, and while it stays owed the pass asks for a redrive: the host's
//! own task asks its delivery again after its pause, until the delivery
//! admits the wake or the wake ends. An owner a host
//! holds and cannot wake now is never told so and stays owed, and so does a
//! member whose mob no host answered for (a mob host that cannot say which
//! mobs it holds, and whose delivery takes nothing for the member): such a
//! wake never ages out. A wake left owed is reported when its reason
//! changes, not at every pass.
//!
//! An owner key of a kind this host delivers no wake to (a principal, a
//! label, a mob) is left as it is: its wake stays owed, and listed as owed,
//! and its wait is told nothing.
//!
//! An agent key that holds a name alone in a realm that is no mob's names
//! no member this host can wake, by its key and the wait's realm: every pass
//! tells the wait, as it tells it of a session its host never delivers to,
//! and the wake ends as undeliverable once the wait's deadline plus the
//! fixed age has passed.
//!
//! The holder of an item that is named by a member owner key is woken only
//! where the wait's realm is the realm of that member's own mob. In the
//! realm of another mob, and in a realm that is no mob's, this host
//! delivers the holder's wake to nobody: the key and the realm decide, no
//! mob host is asked, and the wake ends as undeliverable at its age. A
//! waiter named by such a key is not judged by the realm. In the realm of
//! its own mob the mob's host is asked, inside the fired occurrence and
//! before the delivery, which member the key's id names among the members
//! it wakes as holders ([`SurfaceScheduleMobHost::member_keyed`]). A host
//! that states nothing, as the trait's own answer does, leaves the delivery
//! by the key to decide. One that answers that it wakes no member as a
//! holder under the id is asked for no delivery: the wait is told, the wake
//! ends as undeliverable at its age, and the id is asked for again only by
//! an occurrence of the wait's own schedules, as a name that names no
//! member is. One that cannot read the mob's membership now is asked
//! again.
//!
//! The holder of an item that is named by a session owner key is a mob
//! member where the session host's own record of that session says the
//! session is a member's
//! ([`SurfaceScheduleSessionHost::recover_session_target_identity`]): the
//! record decides, not the key. Its wake is then that member's, as if the
//! claim had named the member by its member owner key: it is woken only in
//! the realm of the member's own mob, its mob's host is asked which member
//! it wakes as a holder under the member's id, and a wake that is delivered
//! reaches the member's current session through the mob host's identity
//! delivery. The session the key names is asked for no delivery. While the
//! record cannot be read the session is not woken in a member's place: what
//! the session host states of the session itself stands, so a session that
//! has ended ends its wake, and a wake that would be delivered to the
//! session stays owed and is asked for again. A session whose record names
//! no member is woken as a session, in every realm, and so is every waiter
//! that is a session.
//!
//! An agent key that holds a name alone in the realm of a mob names a
//! possible member of that mob: the members of a mob write to the WorkGraph
//! realm of their mob and to no other, so the realm names the mob. That is
//! how a member that claims an item as itself is recorded as its holder.
//! Its wake is a member's wake: it waits for a fired occurrence, inside
//! which the mob's host is asked which member the name names
//! ([`SurfaceScheduleMobHost::member_named`]). One member: its wake is
//! delivered by its id, exactly as the wake of a member named by its
//! canonical owner key is. No member, or two: the wait is told, and the wake
//! ends as undeliverable at its age. A mob host that cannot read the mob's
//! membership now is asked again, as a member that cannot be woken now is.
//! The name is asked for again, after a mob host answered that it names no
//! member, only by an occurrence of the wait's own schedules (its timer, and
//! its carrier, which is armed when a host starts and for the time the wake
//! may end at): an occurrence of another wait's schedule leaves the wake as
//! it was found, so a mob is not loaded again and again for a name it does
//! not hold. A name is resolved only while the wait's deadline plus the
//! fixed age has not passed: from then on no host is asked whom it names,
//! in any pass, and the wake ends as undeliverable, whatever a mob host
//! answered before. So a wake that is already old when a host starts, or
//! when a mob that could not be read runs again, wakes nobody. A member
//! named by its member owner key has no such limit.
//!
//! A session's wake is admitted by the session host, in any pass. A mob
//! member's wake is delivered as a scheduled prompt for the member's
//! identity is: by the mob host's identity delivery
//! ([`SurfaceScheduleMobHost::deliver_identity_target`]), which needs a
//! fired occurrence. So a member's wake is delivered only inside a fired
//! occurrence of a reserved runnable: the occurrence of a wait's own timer,
//! or of a carrier.
//!
//! A carrier is the host's own object: one schedule per wait, on
//! [`WORKGRAPH_WAIT_CARRIER_RUNNABLE`], that a pass with no occurrence in
//! hand arms when the wait owes a member a wake. Its payload names the wait
//! and the wait's record holds its id. Arming looks for the wait's live
//! carrier first, by that id and then among the schedules on the carrier's
//! runnable, and creates one only when there is none; a wake that could not
//! be delivered is carried again by the same schedule, armed again in place.
//! A wake that ages out (its owner is not found) has the wait's carrier
//! armed, in place, for the time it may end at, so that its end waits for no
//! unrelated pass. When every wake of its wait has ended the host deletes
//! the carrier, in a later pass and never inside the carrier's own run: the
//! run that settles the last wake completes, and the host gives itself the
//! pass that deletes. A host that stops between the two keeps that carrier's
//! row: no host lists the schedules when it starts, and the row is judged,
//! and deleted, by the first pass of a later host that looks among the
//! schedules for the carrier of a wait whose record names none. No wake
//! depends on such a row. A caller's door does not show it: the schedule
//! tools and a surface's typed schedule reads leave out the host's own
//! schedules, a wait's timer and its carrier alike. No session is ever
//! resolved in a member's place.
//!
//! The host deletes a wait's timer too, when the wait has ended and owes no
//! wake any more: in the pass that ends the wait's last wake, or, for the
//! timer whose own run that pass is, in the pass after the run, because a
//! schedule deleted while its occurrence runs ends that occurrence as
//! superseded. So the timer of a wait that was met before its deadline is
//! deleted without a run. A wait that still waits keeps its timer, which
//! fires its deadline, and so does a wait that owes a wake: a host that
//! binds an agent judges that wake by the timer. A pass that deletes both
//! deletes the timer before the carrier, and a carrier whose wait's timer
//! stays through a pass (the pass is the timer's own run, or it could not
//! delete the timer) stays for the next pass, which judges the timer
//! again. The wait's record holds no id of its timer: a pass knows the timer
//! of a wait this process armed, a timer it saw fire, and the timers a look
//! among the schedules for a carrier showed it. So a timer's row stays,
//! with its wait owing nothing, where a host stopped between the timer's run
//! and the pass that deletes it, and where the timer ran under an earlier
//! process and a later one ended the wait's last wake. The first pass that
//! looks among the schedules for a carrier deletes such a row. It fires
//! nothing, no wake depends on it, and no caller's door shows it.
//!
//! A wait's timer is armed for the instant the wait counts as due: its
//! deadline in whole milliseconds, rounded up, as the wait's machine counts
//! it. The schedule engine keeps a due time in whole milliseconds, rounded
//! down, so a timer armed at the deadline itself is due before its wait is,
//! where the deadline has a part below the millisecond: a run that read its
//! clock inside that millisecond found no wait due, and a timer has one run.
//! Timers that an earlier release armed that way are stored and still fire,
//! so the run of a timer also observes the timer's own wait, as of the
//! instant that wait counts as due: less than a millisecond ahead of the
//! host's clock for a run inside the deadline's own millisecond. A run that
//! comes before that millisecond is no run of this deadline and leaves the
//! wait as it is.
//!
//! A timer is armed before its wait's row is written, so that a timer that
//! does not arm opens no wait. A timer that becomes due before the row is
//! written runs and finds no wait. The open observes the wait itself once it
//! has recorded it, and tells this host that a wake may be owed. The pass
//! after such a run deletes the timer, as it deletes any timer that has run
//! while the store holds no wait under its name: the wait recorded after
//! that has no timer, and a host that binds an agent, which judges a wake
//! by its wait's timer schedule, refuses its wakes.
//!
//! A wait is never a way around the schedule mandate gate of the adapter
//! this host serves. The host asks that gate, and holds no copy of its
//! rule. When it starts it lends its timer only if the gate would let it
//! fire a schedule its own service creates: a deadline nothing would fire
//! is not armed, so no wait is opened through such a host, and it arms no
//! carrier either. Before a session's wake is delivered the gate judges it
//! as the wait's own timer schedule, the mandate the wait was opened under,
//! as it judges an occurrence of that schedule. A refused wake readies and
//! admits nothing; it stays owed with a reason of its own, which is not
//! transient and does not age. The gate judges the wake alike before the
//! host acts on what its session host states about this host alone: that it
//! never delivers a wake to the session, that it has no record of the
//! session, or that it cannot read or probe the session right now. Where
//! the gate refuses, the wait is told nothing, no carrier is armed for an
//! age, and the wake is not asked for again after a pause. The session host
//! is read first, and the gate decides what is done with what it stated.
//! Only a session it states has ended is not judged: that is a fact about
//! the session, and its wake ends as undeliverable on any host.
//!
//! A host that binds an agent judges a member's wake by its wait's timers
//! too, outside an occurrence and inside one, as it judges the session's
//! wake of the same wait: no carrier is armed for a wake the gate refuses
//! and its member is not asked for. So a wake is delivered only where a
//! prompt scheduled under the wait's mandate would be. A host that binds no
//! agent gives one answer for every schedule and reads no timer for it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_core::{ContentInput, SessionId};
use meerkat_schedule::{
    CreateScheduleRequest, DeliveryDispatch, DeliveryFailureReason, DeliveryTerminal,
    HostRunnableName, HostRunnableParams, HostRunnableTargetBinding, IdentityTargetBinding,
    MisfirePolicy, MissingTargetPolicy, Occurrence, OccurrenceFilter, OccurrencePhase,
    OverlapPolicy, Schedule, ScheduleDeliveryIdentity, ScheduleDomainError, ScheduleId,
    SchedulePhase, ScheduleService, ScheduleStoreError, ScheduledSessionAction,
    SessionTargetBinding, TargetBinding, TargetProbeOutcome, TriggerSpec, UpdateScheduleRequest,
};
use meerkat_workgraph::{
    GoalAttentionTarget, WORK_WAIT_OWNER_NOT_FOUND_AGE, WorkGraphStore, WorkNamespace,
    WorkOwnerKey, WorkOwnerKind, WorkWaitCondition, WorkWaitHost, WorkWaitId, WorkWaitOn,
    WorkWaitOwedWake, WorkWaitTimer, WorkWaitTimerArmed, WorkWaitTimerError, WorkWaitTimerRequest,
    WorkWaitTimerSlot, WorkWaitWakeDelivery, WorkWaitWakeDeliveryOutcome, WorkWaitWakeReason,
    WorkWaitWakeRecipient, WorkWaitWakeRecipientKind, WorkWaitWakeTargetKind,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use super::{
    MobIdentityHolding, MobMemberNamed, MobMemberScheduleIdentity, ScheduleMandateGate,
    ScheduledPromptDispatch, ScheduledSessionAgentBinding, SurfaceScheduleMobHost,
    SurfaceScheduleSessionHost, WakeParty, WakePromptDelivery, WakeSessionStanding,
    async_completion_dispatch, holder_is_not_given_the_item, holder_is_withheld_the_details,
    mob_member_schedule_identity, optional_schedule_host_sleep, parse_mob_member_schedule_identity,
    tells_nothing_of_the_item, wait_for_worker_shutdown, work_wait_wake_turn_context,
    work_wait_wake_turn_context_for,
};

/// The host runnable every wait deadline is armed on. The schedule target
/// adapter handles it itself, before the host's own runnable registry, so no
/// registry can shadow it. A schedule on this name grants nothing: a run
/// observes the waits of the store at the host's own time and delivers what
/// the store says is owed. A wait's timer is the host's own object. The name
/// is the schedule crate's: every schedule service keeps it as the host's
/// own from its construction
/// ([`ScheduleService::reserve_host_owned_runnable`]), so a caller's door
/// neither lists a timer nor reads or writes one, over any service and in
/// any process that opens the store.
pub const WORKGRAPH_WAIT_RUNNABLE: &str = meerkat_schedule::WORKGRAPH_WAIT_RUNNABLE;

/// The host runnable every carrier is armed on: the schedule a host arms to
/// carry the wakes one ended wait owes mob members, when no fired occurrence
/// is in hand to deliver them inside. The schedule target adapter handles it
/// itself, before the host's own runnable registry, exactly as it handles
/// [`WORKGRAPH_WAIT_RUNNABLE`]. A carrier is the host's own object: it grants
/// nothing, and deleting or pausing one ends no wait and loses no wake. The
/// name is the schedule crate's: every schedule service keeps it as the
/// host's own from its construction
/// ([`ScheduleService::reserve_host_owned_runnable`]), so a caller's door
/// neither lists a carrier nor reads or writes one, over any service and in
/// any process that opens the store, as it does for a wait's timer.
pub const WORKGRAPH_WAIT_CARRIER_RUNNABLE: &str = meerkat_schedule::WORKGRAPH_WAIT_CARRIER_RUNNABLE;

/// How many waits one page of a store-wide list holds.
const WAIT_PAGE_LIMIT: usize = 64;

/// How late a timer may still fire. A wait's timer is never skipped for
/// being late: a host that was down at the deadline fires it when it is
/// back. Ten years, in seconds.
const TIMER_CATCH_UP_WINDOW_SECONDS: u64 = 10 * 365 * 24 * 60 * 60;

/// The schedule label that names the wait a timer or a carrier was armed
/// for.
const WAIT_ID_LABEL: &str = "meerkat.workgraph.wait_id";

/// What a carrier's name begins with, as a reader with host authority sees
/// it in a schedule list; the id of its wait follows.
const CARRIER_NAME_PREFIX: &str = "workgraph wait wake";

/// The schedule label of a carrier.
const CARRIER_LABEL: &str = "meerkat.workgraph.wait_wake_carrier";

/// The kinds of recipient this host delivers a wake to by the form of their
/// key alone: what a wait's receipt says of its waiter. Among the owner
/// keys of any other form it wakes one more: an agent key that holds the
/// name of a member of the mob whose realm the wait is in, which only the
/// mob's host can say at delivery. The holder of an item is judged by the
/// wait's realm besides: one named by a member owner key is woken only in
/// the realm of its own mob.
fn delivered_recipient_kinds() -> Vec<WorkWaitWakeTargetKind> {
    vec![
        WorkWaitWakeTargetKind::Session,
        WorkWaitWakeTargetKind::MobAgentOwner,
    ]
}

/// What the payload of a timer or of a carrier names: the wait its deadline
/// was armed for, or the wait whose wakes it carries. It grants nothing and
/// is never needed to find a due wait or an owed wake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkWaitScheduleParams {
    realm_id: String,
    namespace: String,
    wait_id: String,
}

/// The wait a carrier carries the wakes of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CarriedWait {
    realm_id: String,
    namespace: WorkNamespace,
    wait_id: WorkWaitId,
}

impl CarriedWait {
    fn of(owed: &WorkWaitOwedWake) -> Self {
        Self {
            realm_id: owed.realm_id.clone(),
            namespace: owed.namespace.clone(),
            wait_id: owed.wake.wait_id.clone(),
        }
    }

    fn params(&self) -> WorkWaitScheduleParams {
        WorkWaitScheduleParams {
            realm_id: self.realm_id.clone(),
            namespace: self.namespace.as_str().to_string(),
            wait_id: self.wait_id.as_str().to_string(),
        }
    }

    /// The wait a carrier's payload names; `None` for a payload that names
    /// no wait this host could hold.
    fn named_by(binding: &HostRunnableTargetBinding) -> Option<Self> {
        let params = binding.params.as_ref()?;
        let named: WorkWaitScheduleParams = serde_json::from_str(params.get()).ok()?;
        Some(Self {
            realm_id: named.realm_id,
            namespace: WorkNamespace::new(named.namespace).ok()?,
            wait_id: WorkWaitId::new(named.wait_id).ok()?,
        })
    }

    /// Whether `schedule` is a carrier of this wait: a schedule on the
    /// carrier's runnable whose payload names it.
    fn is_carried_by(&self, schedule: &Schedule) -> bool {
        match &schedule.target {
            TargetBinding::HostRunnable(binding) => {
                binding.runnable.as_str() == WORKGRAPH_WAIT_CARRIER_RUNNABLE
                    && Self::named_by(binding).as_ref() == Some(self)
            }
            _ => false,
        }
    }
}

/// Whether `schedule` is on the carrier's runnable: a carrier, of whichever
/// wait its payload names.
fn is_on_the_carrier_runnable(schedule: &Schedule) -> bool {
    matches!(
        &schedule.target,
        TargetBinding::HostRunnable(binding)
            if binding.runnable.as_str() == WORKGRAPH_WAIT_CARRIER_RUNNABLE
    )
}

/// The wait whose timer `occurrence` is a run of: `None` for an occurrence
/// of any other schedule, and for a timer whose payload names no wait.
fn wait_of_a_timers_run(occurrence: &Occurrence) -> Option<CarriedWait> {
    match &occurrence.target_snapshot {
        TargetBinding::HostRunnable(binding)
            if binding.runnable.as_str() == WORKGRAPH_WAIT_RUNNABLE =>
        {
            CarriedWait::named_by(binding)
        }
        _ => None,
    }
}

/// The start of the millisecond `at` lies in. The schedule engine keeps the
/// due time of a one-off in whole milliseconds, rounded down, so a timer
/// armed at a deadline itself is due there, and no timer of a wait is due
/// before it.
fn start_of_its_millisecond(at: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(at.timestamp_millis()).unwrap_or(at)
}

/// The wait `occurrence` is a run of a schedule of: of its timer, or of its
/// carrier. `None` for an occurrence of any other schedule, and for one
/// whose payload names no wait.
fn wait_of_its_own_run(occurrence: &Occurrence) -> Option<CarriedWait> {
    match &occurrence.target_snapshot {
        TargetBinding::HostRunnable(binding)
            if binding.runnable.as_str() == WORKGRAPH_WAIT_RUNNABLE
                || binding.runnable.as_str() == WORKGRAPH_WAIT_CARRIER_RUNNABLE =>
        {
            CarriedWait::named_by(binding)
        }
        _ => None,
    }
}

/// When a pass wants the carrier of a wait to fire.
#[derive(Clone, Copy)]
enum CarrierDue {
    /// At once: a member's wake waits to be asked for.
    Now,
    /// After a pause: the last occurrence could not deliver the wake.
    After(Duration),
    /// When this host's clock, which reads `observed_at` in this pass,
    /// reaches `ends_at`: the time a wake whose owner is not found may end
    /// at.
    AtTheAge {
        ends_at: DateTime<Utc>,
        observed_at: DateTime<Utc>,
    },
}

/// What arming the carrier of one wait came to.
enum CarrierArming {
    /// The carrier was created, or its trigger was revised: it fires.
    Armed { schedule_id: String },
    /// The wait's carrier holds an occurrence that has not started yet:
    /// nothing was changed.
    AlreadyArmed,
    /// An occurrence of the wait's carrier is running: nothing was changed,
    /// and a later pass arms it.
    Running,
    /// The wait's carrier is paused: nothing was changed. The pause is the
    /// host's own act and stands until the carrier is resumed.
    Paused,
}

/// Where the one-off a live carrier is armed with stands.
enum CarrierFiring {
    /// It has not fired: an occurrence of it has yet to start, or none is
    /// planned yet because its time lies past the planning horizon.
    YetToFire,
    /// An occurrence of the carrier has started and has not ended.
    Running,
    /// It has fired, and nothing of the carrier is left to fire.
    Fired,
}

/// What a pass found of a carrier an earlier pass left to it.
enum CarrierLeft {
    /// Nothing more is to be done by a later pass: the carrier stays with
    /// the wake it still carries, or it was deleted, or it is not there.
    Judged,
    /// The carrier is to be deleted and an occurrence of it is running: a
    /// later pass deletes it.
    Running,
    /// The carrier is to be deleted and a timer of its wait stays through
    /// this pass: a later pass deletes it, after the timer.
    AfterItsTimer,
}

/// What a pass found of a timer an earlier pass left to it.
enum TimerLeft {
    /// Nothing more is to be done by a later pass: the timer stays with the
    /// wait that still needs it, or it was deleted, or it is not there.
    Judged,
    /// The timer is to be deleted and an occurrence of it is running: a
    /// later pass deletes it.
    Running,
    /// The timer is to be deleted and could not be: a later pass tries
    /// again.
    NotEnded,
}

/// What one delivery pass over the owed wakes of a store did.
#[derive(Debug, Default)]
pub(crate) struct WorkWaitDeliveryPass {
    /// Keys of the wakes this pass recorded as delivered.
    pub(crate) delivered: Vec<String>,
    /// Keys of the wakes that ended as undeliverable: their recipient no
    /// longer exists, or this host delivers no wake to it and the wait's
    /// deadline plus the fixed age has passed.
    pub(crate) ended_undeliverable: Vec<String>,
    /// Keys of the wakes that ended because no host found their owner until
    /// the wait's deadline plus the fixed age had passed.
    pub(crate) ended_owner_not_found: Vec<String>,
    /// Keys of the wakes this pass reported as owed: a wake left owed for a
    /// reason that is not the one it was last reported with.
    pub(crate) reported: Vec<String>,
    /// The wakes that stay owed after this pass, each with why.
    pub(crate) still_owed: Vec<WorkWaitWakeStillOwed>,
    /// What the pass could not read: a wait row, the list of owed wakes, or
    /// the list of due waits; or a carrier it could not arm or end.
    pub(crate) failures: Vec<WorkWaitPassFailure>,
    /// How many members' wakes this pass left for the carrier of their
    /// wait: it ran outside a fired occurrence.
    pub(crate) awaiting_carrier: usize,
    /// The schedules this pass armed, or armed again, to carry them, and
    /// the carriers it armed for the time a wake ages out.
    pub(crate) carriers_armed: Vec<String>,
    /// The carriers this pass deleted: every wake of their wait has ended.
    pub(crate) carriers_ended: Vec<String>,
    /// How many carriers this pass left as they were because an occurrence
    /// of theirs was running: one it would have deleted, or armed for the
    /// time a wake ages out. A later pass does it.
    pub(crate) carriers_running: usize,
    /// The timers this pass deleted: their wait has ended and owes no wake
    /// any more, or the store holds no wait under their name and their
    /// one-off has run.
    pub(crate) timers_ended: Vec<String>,
    /// How many timers this pass left as they were because an occurrence of
    /// theirs was running: the timer whose own run the pass is, or one whose
    /// run had not completed yet. A later pass deletes them.
    pub(crate) timers_running: usize,
    /// How many of the carriers this pass armed are due after a pause: the
    /// last occurrence could not deliver their wait's wake.
    carriers_redriven: usize,
    /// The waits whose members' wakes wait for a carrier, each with the
    /// carrier id its record holds.
    awaiting: BTreeMap<CarriedWait, Option<String>>,
    /// The waits a wake of which ages out (its owner is not found, or this
    /// host delivers no wake to it) and may not end yet, each with the
    /// carrier id its record holds and the time the wake may end at.
    awaiting_the_age: BTreeMap<CarriedWait, (Option<String>, DateTime<Utc>)>,
    /// The waits a member's wake of which this pass, inside a fired
    /// occurrence, could not deliver right now.
    not_delivered_now: BTreeSet<CarriedWait>,
    /// The carriers the records of the waits held a wake of which this pass
    /// ended.
    settled_carriers: BTreeSet<ScheduleId>,
    /// The waits a wake of which this pass ended: the timer of each is
    /// judged when the pass has delivered, before its carrier is.
    settled_waits: BTreeSet<CarriedWait>,
    /// The waits whose timer stays through this pass: the wait of the timer
    /// whose own run this pass is, and each wait a timer of which this pass
    /// could not delete although the wait owes nothing (its occurrence was
    /// running, or its delete failed). The carrier of such a wait is left
    /// to a later pass: a wait's timer goes before its carrier does.
    timers_kept: BTreeSet<CarriedWait>,
    /// The observation of a due wait failed in this pass: its row was read,
    /// and the observation's own commit, or a read inside it, failed. A
    /// later pass may observe that wait; a row the store cannot read is not
    /// counted here.
    observation_failed: bool,
    /// A delivery this pass asked answered that this host does not deliver
    /// the wake to its session, and the wake is still owed after the wait
    /// was told. The delivery is asked again by a later pass: a host that
    /// delivers after all delivers the wake before it ends. A wake the
    /// session host states so about before a delivery is asked is not
    /// counted here: no delivery is asked for it, and no pass mends it.
    delivery_answered_not_here: bool,
}

impl WorkWaitDeliveryPass {
    /// Whether this pass left something that a later pass, with nothing
    /// else changed, may still do: a wake whose recipient cannot be woken
    /// right now, a wake whose delivery answered that this host does not
    /// deliver it and that is still owed, a list that could not be read, a
    /// due wait whose observation failed, a carrier that could not be
    /// armed, or a carrier or a timer left as it was while an occurrence of
    /// it ran. A single wait row the store cannot read is not such a thing,
    /// and neither is a carrier or a timer that could not be deleted, nor a
    /// wake the session host states it never delivers: each is reported and
    /// left.
    pub(crate) fn owes_a_redrive(&self) -> bool {
        self.carriers_running > 0
            || self.timers_running > 0
            || self.observation_failed
            || self.delivery_answered_not_here
            || self.failures.iter().any(|failure| {
                !matches!(
                    failure,
                    WorkWaitPassFailure::WaitUnreadable { .. }
                        | WorkWaitPassFailure::WaitNotObserved { .. }
                        | WorkWaitPassFailure::CarrierNotEnded { .. }
                        | WorkWaitPassFailure::TimerNotEnded { .. }
                )
            })
            || self
                .still_owed
                .iter()
                .any(|owed| owed.reason.is_transient())
    }

    fn due_waits_unread(&self) -> bool {
        self.failures
            .iter()
            .any(|failure| matches!(failure, WorkWaitPassFailure::DueWaitsUnread { .. }))
    }

    /// Whether this pass left a due wait that a later pass may observe: the
    /// list of due waits could not be read, or the observation of a wait
    /// failed. The host's own task then observes the due waits again.
    fn due_waits_to_observe_again(&self) -> bool {
        self.observation_failed || self.due_waits_unread()
    }

    /// A wake of the wait `owed` belongs to ended in this pass: the wait's
    /// timer, and the carrier the wait's record holds, are judged when the
    /// pass has delivered.
    fn note_settled(&mut self, owed: &WorkWaitOwedWake) {
        self.settled_waits.insert(CarriedWait::of(owed));
        if let Some(carrier) = owed
            .carrier_schedule_id
            .as_deref()
            .and_then(|carrier| ScheduleId::parse(carrier).ok())
        {
            self.settled_carriers.insert(carrier);
        }
    }

    /// A wake of the wait `owed` belongs to ages out and may not end yet:
    /// the wait's carrier is armed for the time it may end at.
    fn note_awaiting_the_age(&mut self, owed: &WorkWaitOwedWake) {
        if let Some(ends_at) = owner_not_found_end(owed) {
            self.awaiting_the_age.insert(
                CarriedWait::of(owed),
                (owed.carrier_schedule_id.clone(), ends_at),
            );
        }
    }
}

/// One wake a pass left owed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkWaitWakeStillOwed {
    pub(crate) wake_key: String,
    pub(crate) recipient: WorkWaitWakeTargetKind,
    pub(crate) reason: WorkWaitWakeOwedReason,
    pub(crate) detail: String,
}

/// Why a pass left a wake owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkWaitWakeOwedReason {
    /// The recipient is of a kind this host delivers no wake to: an owner
    /// key of kind principal, label or mob, or a form this build does not
    /// know. No host is asked for it, the wait is told nothing and the wake
    /// does not age: it stays owed, and listed as owed.
    NotDeliveredByThisHost,
    /// This host wakes no member for the recipient. It is an agent key that
    /// holds a name alone, in a realm that is no mob's, or in the realm of
    /// a mob whose host answers that the name names no member, or two, or
    /// past the wait's deadline plus the fixed age, when no host is asked
    /// whom the name names; or it is the holder of the item, named by a
    /// member owner key, and the wait's realm is not the realm of that
    /// member's mob, or the mob's host answers that it wakes no member as a
    /// holder under the key's id. The wait is told in every pass in which
    /// that is stated, and ends the wake as undeliverable once its deadline
    /// plus the fixed age has passed. A host whose schedule mandate gate
    /// refuses the wake leaves it owed for that refusal instead, and tells
    /// the wait nothing.
    NoMemberWokenHere,
    /// The recipient is the holder of the wait's item, a party this host
    /// would wake, and that party is not given the item, as the item's
    /// audience and the host's word for it stand at this pass: a session,
    /// or a member named by its member owner key, that the wake's own
    /// judgment says so of; or the member a holder's name names, judged
    /// alone. This host hands nothing of the wake to a session host or a
    /// mob host, so nothing of the item reaches the host a member is placed
    /// on. The wait is told in every pass in which that is judged, and ends
    /// the wake as undeliverable once its deadline plus the fixed age has
    /// passed; a holder the host gives the item before then is woken by the
    /// pass that judges it so. A holder this host wakes in no case keeps
    /// the reason it had. A host whose schedule mandate gate refuses the
    /// wake leaves it owed for that refusal instead, and tells the wait
    /// nothing.
    HolderNotGivenItem,
    /// The recipient is a mob member and the pass ran outside a fired
    /// occurrence: a member's wake is delivered only inside one, so the wake
    /// waits for the carrier the host arms.
    AwaitsCarrier,
    /// The recipient is a mob member and the carrier of its wait is paused.
    /// No caller can pause a carrier, so the pause is the host's own act and
    /// stands: this host arms nothing and revises nothing while it lasts,
    /// and the wake is delivered once the carrier is resumed.
    CarrierPaused,
    /// The schedule mandate gate of this host refuses the wake, as it
    /// refuses a scheduled prompt: the host fires no schedule under the
    /// mandate the wait was opened under (its own timer schedule), or none
    /// of its own at all. No delivery is asked and nothing is readied or
    /// armed for the wake, and no later pass of this host changes that by
    /// itself.
    ScheduleMandateRefused,
    /// The recipient names a session this host cannot find. A host whose
    /// schedule mandate gate refuses the wake leaves it owed for that
    /// refusal instead.
    RecipientNotFound,
    /// The recipient is a mob member, and every mob host asked states that
    /// it does not hold the member's mob
    /// ([`MobIdentityHolding::NotHeldHere`]). Nothing says the member
    /// ended. It is the one reason of a member's wake that ages out.
    RecipientMobUnknown,
    /// The recipient is a mob member, no mob host stated that it does not
    /// hold the member's mob, and the identity delivery took nothing for
    /// the member. Nothing says where the member is, so the wake does not
    /// age out and is not delivered again by itself: it stays owed until a
    /// host that can answer serves the store.
    RecipientMobUnanswered,
    /// The session host refused the wake for good.
    RecipientRefused,
    /// The recipient is a session this host does not deliver a wake to. The
    /// session host states so before a delivery is asked
    /// ([`WakeSessionStanding::NeverDeliveredHere`]), and then no delivery
    /// is asked; or the delivery answers so when it is asked
    /// ([`WakePromptDelivery::NeverDeliveredHere`]), and then it is asked
    /// again after the host's pause while the wake is owed, so a host that
    /// delivers after all delivers the wake before it ends. Either way the
    /// wait is told at every pass, and
    /// ends the wake as undeliverable once its deadline plus the fixed age
    /// has passed. A host whose schedule mandate gate refuses the wake
    /// leaves it owed for that refusal instead, and tells the wait nothing.
    NeverDeliveredHere,
    /// The recipient exists and cannot be woken right now: a session or a
    /// member that takes no delivery now, or a holder named by its name or
    /// by a member owner key whose mob's membership cannot be read now.
    NotWakeableNow,
    /// The wake was delivered and the delivery could not be recorded; the
    /// next pass delivers under the same key and records then.
    DeliveryNotRecorded,
}

/// What a pass says of a wake it leaves owed for
/// [`WorkWaitWakeOwedReason::HolderNotGivenItem`]. The words name neither
/// the item nor the holder.
const HOLDER_NOT_GIVEN_ITEM_DETAIL: &str =
    "the holder of the wait's item is not given the item and is told nothing of it";

/// What a pass does with a wake it leaves owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwedWakeRoute {
    /// The wait is told that this host never delivers the wake: the wake
    /// ends as undeliverable once the wait's deadline plus the fixed age
    /// has passed.
    TellNeverDeliveredHere,
    /// The wait is told that no host finds the wake's owner: the wake ends,
    /// with that reason, once the wait's deadline plus the fixed age has
    /// passed.
    TellOwnerNotFound,
    /// The wait is told nothing: the wake stays owed.
    Leave,
}

impl WorkWaitWakeOwedReason {
    pub(crate) fn is_transient(self) -> bool {
        matches!(self, Self::NotWakeableNow | Self::DeliveryNotRecorded)
    }

    /// Whether the wake is owed only because its owner cannot be found at
    /// all: a member whose mob every mob host asked states it does not
    /// hold, or a session this host has no record of. Such a wake ends once
    /// its wait's deadline plus the fixed age has passed, with a reason of
    /// its own. A wake this host wakes no member for, and one it never
    /// delivers to its session, end at the same age as undeliverable, each
    /// by its own report ([`Self::route`]). No other reason ends a wake: an
    /// owner a host holds and cannot wake now, an owner that refused, a
    /// member no host answered for and an owner of a kind this host
    /// delivers no wake to all stay owed.
    pub(crate) fn owner_is_not_found(self) -> bool {
        matches!(self, Self::RecipientNotFound | Self::RecipientMobUnknown)
    }

    /// Whether a member's wake that a fired occurrence left owed for this
    /// reason ends once its wait's deadline plus the fixed age has passed:
    /// its owner is not found at all, or the mob host answered that the
    /// holder's name, or the id of its member owner key, names no member,
    /// or the member the holder's name names is not given the item.
    /// A pass outside an occurrence arms the wait's carrier for that time,
    /// and for nothing sooner.
    fn ends_at_the_age(self) -> bool {
        self.owner_is_not_found()
            || matches!(self, Self::NoMemberWokenHere | Self::HolderNotGivenItem)
    }

    /// What a pass does with a wake it leaves owed for this reason.
    /// `answered_now` says whether a host answered for the recipient in
    /// this pass: a wake left as an earlier occurrence found it is told to
    /// nobody. Every reason is classed here, so a new one cannot age a wake
    /// without a decision.
    fn route(self, answered_now: bool) -> OwedWakeRoute {
        match self {
            // The session host's statement, or the answer of the delivery
            // this pass asked.
            Self::NeverDeliveredHere => OwedWakeRoute::TellNeverDeliveredHere,
            Self::NoMemberWokenHere | Self::HolderNotGivenItem if answered_now => {
                OwedWakeRoute::TellNeverDeliveredHere
            }
            Self::RecipientNotFound | Self::RecipientMobUnknown if answered_now => {
                OwedWakeRoute::TellOwnerNotFound
            }
            Self::NotDeliveredByThisHost
            | Self::NoMemberWokenHere
            | Self::HolderNotGivenItem
            | Self::RecipientNotFound
            | Self::RecipientMobUnknown
            | Self::AwaitsCarrier
            | Self::CarrierPaused
            | Self::ScheduleMandateRefused
            | Self::RecipientMobUnanswered
            | Self::RecipientRefused
            | Self::NotWakeableNow
            | Self::DeliveryNotRecorded => OwedWakeRoute::Leave,
        }
    }
}

/// The time a wake whose owner is not found may end at, as the wait's
/// machine counts it: the wait's deadline in whole milliseconds, rounded up,
/// plus the fixed age. An observation counts in whole milliseconds, rounded
/// down, so one at or after this time is at or after it for the machine
/// too. `None` for a time no clock holds.
fn owner_not_found_end(owed: &WorkWaitOwedWake) -> Option<DateTime<Utc>> {
    let whole = DateTime::<Utc>::from_timestamp_millis(owed.deadline_at.timestamp_millis())?;
    let deadline = if whole == owed.deadline_at {
        whole
    } else {
        whole.checked_add_signed(chrono::Duration::milliseconds(1))?
    };
    chrono::Duration::from_std(WORK_WAIT_OWNER_NOT_FOUND_AGE)
        .ok()
        .and_then(|age| deadline.checked_add_signed(age))
}

/// Whether `observed_at` is at or after the time a wake whose owner is not
/// found may end at: its wait's deadline plus the fixed age. The wait's
/// machine decides the end; this only says whether a host is asked again.
fn past_the_owner_not_found_age(owed: &WorkWaitOwedWake, observed_at: DateTime<Utc>) -> bool {
    owner_not_found_end(owed).is_some_and(|ends_at| observed_at >= ends_at)
}

/// What a pass says of a wait whose stored row the store cannot read,
/// beside the wait's key: the row's column cannot be read, its JSON does
/// not decode, the wait it decodes to is not valid for its lifecycle state,
/// or the wait does not carry the key of its row. Nothing of the store's
/// error, which can hold the decoder's message, stands in its place.
const ROW_CANNOT_BE_READ: &str = "its stored row cannot be read";

/// What a pass could not read.
///
/// A wait whose stored row the store cannot read is named by its key and
/// [`ROW_CANNOT_BE_READ`] alone: the store's error for such a row can carry
/// the decoder's message, which can quote a value the row holds, and a pass
/// puts nothing a row holds into its summary or its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WorkWaitPassFailure {
    /// The list of due waits could not be read.
    DueWaitsUnread { detail: String },
    /// The list of owed wakes could not be read.
    OwedWakesUnread { detail: String },
    /// One wait row of the list of owed wakes could not be read. The rows
    /// after it were read.
    WaitUnreadable {
        realm_id: String,
        namespace: String,
        wait_id: String,
        detail: String,
    },
    /// One due wait could not be read (the store cannot read its row) or
    /// observed (the store's error says why); it stays as it was and the
    /// waits after it were observed.
    WaitNotObserved {
        realm_id: String,
        namespace: String,
        wait_id: String,
        detail: String,
    },
    /// A wake of a wait waits for the wait's carrier (a member's wake to be
    /// asked for, or a wake that ages out) and none could be armed.
    CarrierNotArmed { wait_id: String, detail: String },
    /// Every wake of a wait has ended and its carrier could not be deleted.
    CarrierNotEnded { wait_id: String, detail: String },
    /// A wait owes no wake any more and its timer could not be deleted. A
    /// later pass tries again.
    TimerNotEnded { wait_id: String, detail: String },
}

impl std::fmt::Display for WorkWaitPassFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TimerNotEnded { wait_id, detail } => write!(
                f,
                "the timer of workgraph wait {wait_id}, which owes no wake any more, could not be deleted: {detail}"
            ),
            Self::CarrierNotArmed { wait_id, detail } => write!(
                f,
                "no carrier could be armed for the wakes workgraph wait {wait_id} owes: {detail}"
            ),
            Self::CarrierNotEnded { wait_id, detail } => write!(
                f,
                "the carrier of workgraph wait {wait_id}, whose wakes have all ended, could not be deleted: {detail}"
            ),
            Self::DueWaitsUnread { detail } => {
                write!(f, "the due workgraph waits could not be read: {detail}")
            }
            Self::OwedWakesUnread { detail } => {
                write!(
                    f,
                    "the owed workgraph wait wakes could not be read: {detail}"
                )
            }
            Self::WaitUnreadable {
                realm_id,
                namespace,
                wait_id,
                detail,
            } => write!(
                f,
                "workgraph wait {wait_id} of {realm_id}/{namespace} could not be read: {detail}"
            ),
            Self::WaitNotObserved {
                realm_id,
                namespace,
                wait_id,
                detail,
            } => write!(
                f,
                "due workgraph wait {wait_id} of {realm_id}/{namespace} could not be observed: {detail}"
            ),
        }
    }
}

/// What a delivery pass holds for the wakes owed to mob members.
#[derive(Clone, Copy)]
enum PassCarrier<'a> {
    /// A fired occurrence of a reserved runnable: a member's wake is
    /// delivered inside it.
    Fired(&'a Occurrence),
    /// No occurrence: a member's wake waits, and the pass arms the carrier
    /// of its wait. The carrier of a wake that the last occurrence could not
    /// deliver is due after `redrive_pause`; any other is due at once.
    Arm { redrive_pause: Duration },
}

/// Where a wake goes, as the hosts answer at delivery.
enum RecipientResolution {
    /// The session to wake.
    Session(SessionId),
    /// The mob member to wake: its mob host's identity delivery reaches its
    /// current session.
    Member { mob_id: String, member: MemberRef },
    /// The recipient no longer exists: the wake can never be delivered.
    Gone { detail: String },
    /// The wake stays owed.
    Owed {
        reason: WorkWaitWakeOwedReason,
        detail: String,
    },
}

/// How a wake's owner key names the mob member to wake.
enum MemberRef {
    /// By its id as its mob's roster holds it: the key is the member's
    /// canonical owner key, which names the mob too.
    Id(String),
    /// By a name alone, in the mob whose realm the wait is in: the mob's
    /// host says, inside a fired occurrence, which member the name names.
    Name(String),
    /// By a session owner key: the key names a session, and the session
    /// host's record of that session says it is a member's. The id is the
    /// one the member's mob holds it under, as that record names it.
    OfItsSession(String),
}

impl MemberRef {
    /// Who the wake is for, for a detail written before any host was
    /// asked: what a canonical key says, and of a name only that it is one.
    /// What a host answers about a name, or about the session a key names,
    /// is written beside neither the name nor the mob.
    fn described(&self, mob_id: &str) -> String {
        match self {
            Self::Id(agent_identity) => format!("member {mob_id}/{agent_identity}"),
            Self::Name(_) => {
                "a holder named by its name in the mob of the wait's realm".to_string()
            }
            Self::OfItsSession(_) => {
                "a holder that is a member's session in the mob of the wait's realm".to_string()
            }
        }
    }
}

impl RecipientResolution {
    fn owed(reason: WorkWaitWakeOwedReason, detail: impl Into<String>) -> Self {
        Self::Owed {
            reason,
            detail: detail.into(),
        }
    }
}

/// What delivering one wake came to.
enum WakeOutcome {
    /// Admitted, or found admitted, under the wake's key; `to` names who.
    Delivered { to: String },
    /// A host stated that the recipient ended: the wake can never be
    /// delivered.
    Gone { detail: String },
    /// The wake stays owed.
    Owed {
        reason: WorkWaitWakeOwedReason,
        detail: String,
    },
}

impl WakeOutcome {
    fn owed(reason: WorkWaitWakeOwedReason, detail: impl Into<String>) -> Self {
        Self::Owed {
            reason,
            detail: detail.into(),
        }
    }
}

/// The timers this process knows by their wait: the ones it armed and the
/// ones it saw fire. The timer a host lends and the host itself share it.
type TimersKnown = Arc<std::sync::Mutex<BTreeMap<CarriedWait, ScheduleId>>>;

/// The timer a schedule host lends to the waits of one store: a deadline is
/// one labelled one-off schedule of the host's own on the wait runnable.
struct ScheduleWorkWaitTimer {
    schedule_service: ScheduleService,
    notice: Arc<Notify>,
    /// The timers armed, by their wait: the host deletes a wait's timer
    /// when the wait owes no wake any more.
    armed: TimersKnown,
}

#[async_trait]
impl WorkWaitTimer for ScheduleWorkWaitTimer {
    async fn arm(
        &self,
        request: &WorkWaitTimerRequest,
    ) -> Result<WorkWaitTimerArmed, WorkWaitTimerError> {
        let failed = |error: &dyn std::fmt::Display| WorkWaitTimerError::failed(error.to_string());
        let params = serde_json::to_value(WorkWaitScheduleParams {
            realm_id: request.realm_id.clone(),
            namespace: request.namespace.as_str().to_string(),
            wait_id: request.wait_id.as_str().to_string(),
        })
        .map_err(|error| failed(&error))?;
        let params = HostRunnableParams::try_from(params).map_err(|error| failed(&error))?;
        let runnable =
            HostRunnableName::parse(WORKGRAPH_WAIT_RUNNABLE).map_err(|error| failed(&error))?;
        let schedule = self
            .schedule_service
            .create(CreateScheduleRequest {
                name: Some(format!("workgraph wait {}", request.wait_id)),
                description: Some(format!(
                    "Fires the deadline of the workgraph wait {}. The host armed it as a \
                     schedule of its own; deleting or pausing it ends no wait: the host \
                     times the wait out when it next observes the store.",
                    request.wait_id
                )),
                // The instant the wait counts as due: its deadline in whole
                // milliseconds, rounded up. The schedule engine keeps a due
                // time in whole milliseconds, rounded down, so a timer armed
                // at a deadline with a part below the millisecond would be
                // due before its wait is.
                trigger: TriggerSpec::Once {
                    due_at_utc: request.due_at(),
                },
                target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                    runnable,
                    params: Some(params),
                }),
                misfire_policy: MisfirePolicy::CatchUpWithin {
                    window_seconds: TIMER_CATCH_UP_WINDOW_SECONDS,
                },
                overlap_policy: OverlapPolicy::AllowConcurrent,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::from([(
                    WAIT_ID_LABEL.to_string(),
                    request.wait_id.as_str().to_string(),
                )]),
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            })
            .await
            .map_err(|error| failed(&error))?;
        if let Ok(mut armed) = self.armed.lock() {
            armed.insert(
                CarriedWait {
                    realm_id: request.realm_id.clone(),
                    namespace: request.namespace.clone(),
                    wait_id: request.wait_id.clone(),
                },
                schedule.schedule_id.clone(),
            );
        }
        let waiter_kind = WorkWaitWakeTargetKind::of_target(&request.waiter);
        let waiter_wake = if delivered_recipient_kinds().contains(&waiter_kind) {
            WorkWaitWakeDelivery::Delivered
        } else {
            WorkWaitWakeDelivery::OwedOnly
        };
        Ok(WorkWaitTimerArmed::new(
            schedule.schedule_id.to_string(),
            waiter_wake,
            delivered_recipient_kinds(),
        ))
    }

    fn wakes_may_be_owed(&self) {
        // A stored permit: a notice given while a pass is in flight, or
        // while nobody waits, causes the next pass.
        self.notice.notify_one();
    }
}

/// What a fired occurrence found of a member's wake that stays owed for a
/// reason no later pass of this host changes by itself.
#[derive(Clone)]
struct SetAsideWake {
    reason: WorkWaitWakeOwedReason,
    detail: String,
    /// The time the occurrence's pass observed at.
    asked_at: DateTime<Utc>,
}

/// What a wait host remembers of the sessions of holders: for a wake whose
/// holder a session owner key names, the member the session host's stored
/// record named for that session.
#[derive(Default)]
struct HoldersMembers {
    /// The passes begun so far.
    pass: u64,
    /// By wake key: the pass that last resolved the wake, and the member.
    by_wake: BTreeMap<String, (u64, MobMemberScheduleIdentity)>,
}

/// The wait host of one schedule target adapter.
pub(crate) struct WorkGraphWaitHost {
    waits: WorkWaitHost,
    slot: WorkWaitTimerSlot,
    timer: Arc<dyn WorkWaitTimer>,
    notice: Arc<Notify>,
    /// The service the timers are armed in; the carriers are armed in it
    /// too.
    schedule_service: ScheduleService,
    /// The agent the session host of this host's adapter binds onto its
    /// scheduled sessions, if it binds one: what the adapter's schedule
    /// mandate gate judges by. The adapter's builders keep it.
    session_agent_binding: std::sync::Mutex<Option<Arc<dyn ScheduledSessionAgentBinding>>>,
    session_host: Arc<dyn SurfaceScheduleSessionHost>,
    mob_host: Arc<dyn SurfaceScheduleMobHost>,
    /// One pass at a time: a wake a pass has delivered is recorded before
    /// the next pass reads what is owed.
    pass: tokio::sync::Mutex<()>,
    /// The waits a member's wake of which a fired occurrence could not
    /// deliver right now: the next pass outside an occurrence arms their
    /// carrier again, due after a pause. It is not stored and nothing
    /// depends on it but the pause: a host that starts arms the carrier of
    /// every wait that owes a member a wake, due at once.
    not_delivered_now: std::sync::Mutex<BTreeSet<CarriedWait>>,
    /// The carriers a pass left for a later one to judge: the carrier
    /// whose own run the pass was, which is never deleted inside that run,
    /// and a carrier to be deleted while an occurrence of it ran. The next
    /// pass that is not that carrier's own run deletes each whose wait owes
    /// no wake any more. It is not stored: a host that starts holds none,
    /// and the lookup of a wait whose record names no live carrier leaves
    /// the other live carriers it lists to that pass.
    carriers_left: std::sync::Mutex<BTreeSet<ScheduleId>>,
    /// The timers a pass left for a later one to judge: the timer whose own
    /// run the pass was, which is never deleted inside that run, the timer
    /// of a wait a wake of which a pass ended, a timer to be deleted while
    /// an occurrence of it ran or whose delete failed, and the timers
    /// already due that a list of the schedules showed. The next pass that
    /// is not that timer's own run deletes each whose wait has ended and
    /// owes no wake any more. It is not stored: a host that starts holds
    /// none.
    timers_left: std::sync::Mutex<BTreeSet<ScheduleId>>,
    /// The timer of each wait this process armed, or saw fire, by its wait:
    /// how a pass that ends the last wake of a wait finds the wait's timer
    /// without listing the schedules. It is not stored, and the wait's
    /// record holds no id of its timer: the timer of a wait an earlier
    /// process armed is known here from the moment it fires in this
    /// process.
    timers_known: TimersKnown,
    /// The members' wakes a fired occurrence left owed for a reason no
    /// later pass of this host changes by itself, by wake key. A pass
    /// outside an occurrence reports them as they were left and arms no
    /// carrier for them; every fired occurrence asks for them again, but
    /// for one: a holder's name the mob host answered names no member is
    /// asked for again only by an occurrence of its wait's own schedules.
    set_aside: std::sync::Mutex<BTreeMap<String, SetAsideWake>>,
    /// The reason each owed wake was last reported with, by wake key: a
    /// pass reports a wake it leaves owed when the reason is another one,
    /// not at every pass. It is not stored: a host that starts reports each
    /// owed wake once.
    reported: std::sync::Mutex<BTreeMap<String, WorkWaitWakeOwedReason>>,
    /// The member the session host's stored record named for the session of
    /// a holder, by the key of the holder's wake. The answer is a read of a
    /// whole committed session, so a wake is asked for once while it is
    /// owed and not at every pass. Only that a record names a member is
    /// kept: that it names none is asked again at every pass, because the
    /// record of a session the store does not hold yet can come to name
    /// one. The bound: an entry goes when its wake ends in a pass of this
    /// host, and at the end of any pass that did not resolve its wake, so
    /// after a pass the map holds entries only for wakes that pass found
    /// owed. It is not stored: a host that starts asks again.
    holders_members: std::sync::Mutex<HoldersMembers>,
    /// Set by a run of a reserved runnable that left a due wait a later
    /// pass may observe: the list of due waits could not be read, or the
    /// observation of a wait failed. The host's own task takes it and
    /// observes the due waits in its next pass. It is not stored: a host
    /// that starts observes the due waits anyway.
    observe_due_again: std::sync::atomic::AtomicBool,
    /// The time a pass observes the waits at.
    clock: WorkGraphWaitClock,
}

/// Where a wait host reads the time its passes observe the waits at. A host
/// reads the system clock; a test supplies its own.
pub type WorkGraphWaitClock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

impl WorkGraphWaitHost {
    /// Compose the wait host of `store` over the adapter's schedule service
    /// and hosts. Nothing is lent to the store yet: the timer enters its
    /// slot when the schedule host starts. A store that keeps no timer slot
    /// can hold no armed wait, and no wait host is composed for it.
    /// `recipients` is the host's WorkGraph service value by which the
    /// recipient of a wake is judged ([`WorkWaitHost::judging_recipients_as`]);
    /// without one every recipient belongs to no audience.
    pub(super) fn compose(
        store: Arc<dyn WorkGraphStore>,
        recipients: Option<&meerkat_workgraph::WorkGraphService>,
        schedule_service: ScheduleService,
        session_host: Arc<dyn SurfaceScheduleSessionHost>,
        mob_host: Arc<dyn SurfaceScheduleMobHost>,
        clock: WorkGraphWaitClock,
    ) -> Option<Arc<Self>> {
        let Some(slot) = store.wait_timer_slot().cloned() else {
            tracing::warn!(
                "the WorkGraph store keeps no wait timer slot; this schedule host serves no waits"
            );
            return None;
        };
        let notice = Arc::new(Notify::new());
        let timers_known = TimersKnown::default();
        let timer: Arc<dyn WorkWaitTimer> = Arc::new(ScheduleWorkWaitTimer {
            schedule_service: schedule_service.clone(),
            notice: Arc::clone(&notice),
            armed: timers_known.clone(),
        });
        Some(Arc::new(Self {
            waits: match recipients {
                Some(host) => WorkWaitHost::new(store).judging_recipients_as(host),
                None => WorkWaitHost::new(store),
            },
            slot,
            timer,
            notice,
            schedule_service,
            session_agent_binding: std::sync::Mutex::new(None),
            session_host,
            mob_host,
            pass: tokio::sync::Mutex::new(()),
            not_delivered_now: std::sync::Mutex::new(BTreeSet::new()),
            carriers_left: std::sync::Mutex::new(BTreeSet::new()),
            timers_left: std::sync::Mutex::new(BTreeSet::new()),
            timers_known,
            set_aside: std::sync::Mutex::new(BTreeMap::new()),
            reported: std::sync::Mutex::new(BTreeMap::new()),
            holders_members: std::sync::Mutex::new(HoldersMembers::default()),
            observe_due_again: std::sync::atomic::AtomicBool::new(false),
            clock,
        }))
    }

    /// The time a pass observes the waits at.
    fn now(&self) -> DateTime<Utc> {
        (self.clock)()
    }

    /// Whether `runnable` is one of this host's reserved runnables: the one
    /// of wait deadlines or the one of carriers.
    pub(super) fn is_wait_runnable(runnable: &HostRunnableName) -> bool {
        matches!(
            runnable.as_str(),
            WORKGRAPH_WAIT_RUNNABLE | WORKGRAPH_WAIT_CARRIER_RUNNABLE
        )
    }

    /// Start serving: lend the timer to the store and run the start-up pass
    /// and the notices until `shutdown` says the schedule host stops. A host
    /// whose mandate gate would refuse the fire of a schedule its own
    /// service creates lends nothing: no deadline it armed could fire, so
    /// the store offers no wait through it. It still makes its passes.
    pub(super) fn start(
        self: &Arc<Self>,
        shutdown: watch::Receiver<bool>,
    ) -> RunningWorkGraphWaits {
        match self.mandate_refuses_own_schedules() {
            None => self.slot.install(Arc::clone(&self.timer)),
            Some(detail) => tracing::warn!(
                %detail,
                "this schedule host lends no workgraph wait timer: its schedule mandate gate refuses the schedules of its own service"
            ),
        }
        let join = tokio::spawn(run_wait_host(Arc::clone(self), shutdown));
        RunningWorkGraphWaits {
            slot: self.slot.clone(),
            timer: Arc::clone(&self.timer),
            join: Some(join),
        }
    }

    /// One run of a schedule on a reserved runnable, a wait's timer or a
    /// carrier: observe the due waits of the whole store, at the later of
    /// now and the occurrence's due time, then deliver what is owed, the
    /// members' wakes inside this occurrence. The wait the payload names
    /// needs nothing more: a timer whose wait does not exist or has ended,
    /// and a carrier that finds nothing owed, complete as a successful
    /// occurrence. A carrier is never deleted, nor armed again, inside its
    /// own run, and a timer is never deleted inside its own run: the run
    /// completes, and a pass after it, which this run gives the host with a
    /// stored notice, deletes the timer, and then the carrier, of a wait
    /// that has ended and owes no wake any more. A host that stops between
    /// the run and that pass keeps the row. No host lists the schedules when
    /// it starts: the row is judged, and deleted, by the first pass of a
    /// later host that looks among the schedules for the carrier of a wait
    /// whose record names none.
    /// A run fails only when the list of due waits cannot be read; the
    /// occurrence then ends as a failed host runnable does. A timer has one
    /// run, so a run that could not read the list, or whose observation of
    /// a wait failed, hands the due waits to the host's own task, which
    /// observes them again.
    pub(super) fn deliver_reserved_occurrence(
        self: &Arc<Self>,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &HostRunnableTargetBinding,
    ) -> DeliveryDispatch {
        let is_carrier = binding.runnable.as_str() == WORKGRAPH_WAIT_CARRIER_RUNNABLE;
        let named = CarriedWait::named_by(binding);
        match &named {
            Some(wait) => tracing::debug!(
                schedule_id = %occurrence.schedule_id,
                realm_id = %wait.realm_id,
                namespace = %wait.namespace.as_str(),
                wait_id = %wait.wait_id,
                is_carrier,
                "a schedule on a workgraph wait runnable fired"
            ),
            None => tracing::warn!(
                schedule_id = %occurrence.schedule_id,
                is_carrier,
                "a schedule on a workgraph wait runnable names no wait; it observes the store as any does"
            ),
        }
        let host = Arc::clone(self);
        let fired = occurrence.clone();
        if !is_carrier && let Some(wait) = named {
            // The fired timer names its wait: a pass that ends the wait's
            // last wake finds the timer without listing the schedules.
            self.know_timer(wait, fired.schedule_id.clone());
        }
        async_completion_dispatch(
            occurrence,
            Some(identity.correlation_id.clone()),
            Box::pin(async move {
                let observed_at = host.now().max(fired.due_at_utc);
                let pass = host
                    .observe_and_deliver_with(observed_at, PassCarrier::Fired(&fired))
                    .await;
                if is_carrier {
                    // Whether this carrier stays or goes is for a pass
                    // after this run.
                    host.leave_carrier(fired.schedule_id.clone());
                } else {
                    // So is whether this timer goes: a wait that has ended
                    // and owes nothing needs it no more.
                    host.leave_timer(fired.schedule_id.clone());
                }
                if pass.due_waits_to_observe_again() {
                    // This run was the one look its schedule gives the due
                    // waits: the host's own task observes them again, at
                    // once and then after its pause.
                    host.observe_due_again
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                if pass.owes_a_redrive()
                    || !pass.awaiting_the_age.is_empty()
                    || host.schedules_are_left()
                {
                    // The host's own task makes the pass this run cannot:
                    // it observes again the due waits this run could not,
                    // delivers again after a pause (a member's wake
                    // needs its carrier for that, armed again due after the
                    // pause), arms a carrier for the time a wake ages out,
                    // and deletes the timer and the carrier of a wait that
                    // owes nothing.
                    host.notice.notify_one();
                }
                Ok(
                    match pass.failures.iter().find_map(|failure| match failure {
                        WorkWaitPassFailure::DueWaitsUnread { detail } => Some(detail.clone()),
                        _ => None,
                    }) {
                        Some(detail) => DeliveryTerminal::delivery_failed(
                            format!("the due workgraph waits could not be read: {detail}"),
                            DeliveryFailureReason::RuntimeRejected,
                        ),
                        None => DeliveryTerminal::completed(None),
                    },
                )
            }),
        )
    }

    /// Observe every wait of the store that is due at `observed_at`, then
    /// deliver what the store owes, outside any fired occurrence: a member's
    /// wake waits for the carrier of its wait, which this pass arms.
    #[cfg(test)]
    pub(crate) async fn observe_and_deliver(
        &self,
        observed_at: DateTime<Utc>,
    ) -> WorkWaitDeliveryPass {
        self.observe_and_deliver_with(
            observed_at,
            PassCarrier::Arm {
                redrive_pause: Duration::ZERO,
            },
        )
        .await
    }

    /// Deliver every wake the store owes, outside any fired occurrence: a
    /// member's wake waits for the carrier of its wait, which this pass
    /// arms.
    #[cfg(test)]
    pub(crate) async fn deliver_owed(&self) -> WorkWaitDeliveryPass {
        let _one_pass = self.pass.lock().await;
        self.deliver_owed_with(
            PassCarrier::Arm {
                redrive_pause: Duration::ZERO,
            },
            self.now(),
        )
        .await
    }

    /// Deliver every wake the store owes inside the fired occurrence
    /// `occurrence` of a reserved runnable, as its run does.
    #[cfg(test)]
    pub(crate) async fn deliver_owed_within(
        &self,
        occurrence: &Occurrence,
    ) -> WorkWaitDeliveryPass {
        let _one_pass = self.pass.lock().await;
        self.deliver_owed_with(PassCarrier::Fired(occurrence), self.now())
            .await
    }

    /// For how many owed wakes this host remembers the member of the
    /// holder's session.
    #[cfg(test)]
    pub(crate) fn holders_members_remembered(&self) -> usize {
        self.holders_members
            .lock()
            .map(|known| known.by_wake.len())
            .unwrap_or(0)
    }

    /// One pass that first observes the waits due at `observed_at`. The
    /// pass is held from before the observation: a wait this run ends is
    /// delivered by this run, before the pass its notice causes.
    async fn observe_and_deliver_with(
        &self,
        observed_at: DateTime<Utc>,
        carrier: PassCarrier<'_>,
    ) -> WorkWaitDeliveryPass {
        let _one_pass = self.pass.lock().await;
        // A wait whose row was read and whose observation failed may be
        // observed by a later pass; one whose row cannot be read may not.
        let mut observation_failed = false;
        let mut not_observed: Vec<WorkWaitPassFailure> =
            match self.waits.observe_due(observed_at, WAIT_PAGE_LIMIT).await {
                // A due wait that could not be read or observed stays as it
                // was; the summary names it.
                Ok(sweep) => sweep
                    .failures
                    .into_iter()
                    .map(|failure| {
                        use meerkat_workgraph::WorkWaitSweepFailureCause as Cause;
                        observation_failed |= failure.cause == Cause::ObservationFailed;
                        // A row the store cannot read is named by its key
                        // alone: the decoder's message can quote what the
                        // row holds. Any other cause keeps the store's
                        // words.
                        let detail = match failure.cause {
                            Cause::RowUnreadable => ROW_CANNOT_BE_READ.to_string(),
                            _ => failure.error.to_string(),
                        };
                        WorkWaitPassFailure::WaitNotObserved {
                            realm_id: failure.realm_id,
                            namespace: failure.namespace,
                            wait_id: failure.wait_id,
                            detail,
                        }
                    })
                    .collect(),
                Err(error) => vec![WorkWaitPassFailure::DueWaitsUnread {
                    detail: error.to_string(),
                }],
            };
        // A timer's run observes its own wait besides, from the instant that
        // wait counts as due: the list above names the waits due at
        // `observed_at`, and a timer can run before its wait is. A wait the
        // list already named as not observed is not named twice.
        if let PassCarrier::Fired(occurrence) = carrier
            && let Some(wait) = wait_of_a_timers_run(occurrence)
            && !not_observed.iter().any(|failure| {
                matches!(
                    failure,
                    WorkWaitPassFailure::WaitNotObserved { realm_id, namespace, wait_id, .. }
                        if *realm_id == wait.realm_id
                            && namespace == wait.namespace.as_str()
                            && wait_id == wait.wait_id.as_str()
                )
            })
            && let Err(detail) = self.observe_a_timers_own_wait(&wait, observed_at).await
        {
            // The host's own task observes the due waits again: by then the
            // wait is due at the host's clock.
            observation_failed = true;
            not_observed.push(WorkWaitPassFailure::WaitNotObserved {
                realm_id: wait.realm_id,
                namespace: wait.namespace.as_str().to_string(),
                wait_id: wait.wait_id.as_str().to_string(),
                detail,
            });
        }
        let mut pass = self.deliver_owed_with(carrier, observed_at).await;
        pass.observation_failed = observation_failed;
        for failure in not_observed {
            tracing::warn!(%failure, "a workgraph wait pass could not read what it needed");
            pass.failures.push(failure);
        }
        pass
    }

    /// A timer's run observes the timer's own wait from the instant that
    /// wait counts as due ([`meerkat_workgraph::WorkWait::due_at`]), under
    /// the pass lock its caller holds. A timer is armed for that instant. One
    /// armed by a release that armed it at the deadline itself is due before
    /// it where the deadline has a part below the millisecond, and a run
    /// that reads the clock inside that millisecond does not find its wait
    /// among the due ones. A timer has one run, so a run inside the
    /// deadline's own millisecond observes its wait at the instant the wait
    /// counts as due, less than a millisecond ahead of the clock. A run
    /// before that millisecond is no run of this deadline, whatever
    /// schedule fired it, and leaves the wait as it is. A wait the store
    /// does not hold, and one that has ended, need nothing.
    async fn observe_a_timers_own_wait(
        &self,
        wait: &CarriedWait,
        observed_at: DateTime<Utc>,
    ) -> Result<(), String> {
        let stored = self
            .waits
            .wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
            .await
            // The store's words for a row it cannot read can quote the row.
            .map_err(|_| ROW_CANNOT_BE_READ.to_string())?;
        let Some(stored) = stored else {
            return Ok(());
        };
        if stored.ended_at().is_some() {
            return Ok(());
        }
        if observed_at < start_of_its_millisecond(stored.deadline_at) {
            return Ok(());
        }
        self.waits
            .observe_wait(
                &wait.realm_id,
                &wait.namespace,
                &wait.wait_id,
                observed_at.max(stored.due_at()),
            )
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// The pass itself, under the pass lock its caller holds: read the list
    /// of owed wakes page by page to its end and deliver each; then, outside
    /// a fired occurrence, arm the carrier of each wait whose member's wake
    /// waits for one and of each wait a wake of which ages out; then delete
    /// the timers, and after them the carriers, left to this pass whose wait
    /// owes no wake any more, never the one whose own run this pass is.
    async fn deliver_owed_with(
        &self,
        carrier: PassCarrier<'_>,
        observed_at: DateTime<Utc>,
    ) -> WorkWaitDeliveryPass {
        let mut pass = WorkWaitDeliveryPass::default();
        let mut after = None;
        self.begin_pass_of_holders_members();
        loop {
            let page = match self.waits.owed_wakes(after.as_ref(), WAIT_PAGE_LIMIT).await {
                Ok(page) => page,
                Err(error) => {
                    pass.failures.push(WorkWaitPassFailure::OwedWakesUnread {
                        detail: error.to_string(),
                    });
                    break;
                }
            };
            // The list names here only rows it found and could not read
            // (a list that cannot be read at all fails the call above):
            // each is named by its key alone, as a due row the store cannot
            // read is.
            for unreadable in page.unreadable {
                pass.failures.push(WorkWaitPassFailure::WaitUnreadable {
                    realm_id: unreadable.realm_id,
                    namespace: unreadable.namespace,
                    wait_id: unreadable.wait_id,
                    detail: ROW_CANNOT_BE_READ.to_string(),
                });
            }
            for owed in &page.wakes {
                self.deliver_one(owed, carrier, observed_at, &mut pass)
                    .await;
            }
            match page.next {
                // A list that answers the cursor it was given would never
                // end; stop there.
                Some(next) if after.as_ref() != Some(&next) => after = Some(next),
                _ => break,
            }
        }
        self.end_pass_of_holders_members();
        let firing = match carrier {
            PassCarrier::Fired(occurrence) => {
                // The wakes this occurrence could not deliver are carried
                // again: the host's task arms their carrier, after a pause.
                let not_delivered_now = std::mem::take(&mut pass.not_delivered_now);
                if !not_delivered_now.is_empty()
                    && let Ok(mut waits) = self.not_delivered_now.lock()
                {
                    waits.extend(not_delivered_now);
                }
                // The timer whose own run this pass is stays, and the
                // carrier of its wait stays with it, whether or not an
                // earlier pass left that timer: a wait's timer goes before
                // its carrier.
                if let Some(wait) = wait_of_a_timers_run(occurrence) {
                    pass.timers_kept.insert(wait);
                }
                Some(&occurrence.schedule_id)
            }
            PassCarrier::Arm { redrive_pause } => {
                // A host that fires no schedule of its own arms no carrier:
                // its occurrence would be refused before this host ran.
                if self.mandate_refuses_own_schedules().is_none() {
                    self.arm_carriers(&mut pass, redrive_pause, observed_at)
                        .await;
                }
                None
            }
        };
        // The timer of a wait goes before its carrier does.
        self.leave_timers_of_settled_waits(&pass);
        self.end_timers_left(firing, &mut pass).await;
        self.end_carriers_left(firing, &mut pass).await;
        for failure in &pass.failures {
            tracing::warn!(%failure, "a workgraph wait pass could not read what it needed");
        }
        tracing::debug!(
            delivered = pass.delivered.len(),
            ended_undeliverable = pass.ended_undeliverable.len(),
            ended_owner_not_found = pass.ended_owner_not_found.len(),
            still_owed = pass.still_owed.len(),
            reported = pass.reported.len(),
            awaiting_carrier = pass.awaiting_carrier,
            carriers_armed = ?pass.carriers_armed,
            carriers_ended = ?pass.carriers_ended,
            carriers_running = pass.carriers_running,
            timers_ended = ?pass.timers_ended,
            timers_running = pass.timers_running,
            failures = pass.failures.len(),
            "a workgraph wait delivery pass ended"
        );
        pass
    }

    /// Arm the carrier of each wait whose member's wake waits for one. A
    /// wait whose wake the last occurrence could not deliver gets its
    /// carrier armed again in place, due after `redrive_pause`; any other
    /// gets its carrier due at once, unless it holds an occurrence that has
    /// not started yet and is due within the longest pause. Then arm the
    /// carrier of each other wait a wake of which ages out, for the time
    /// that wake may end at.
    async fn arm_carriers(
        &self,
        pass: &mut WorkWaitDeliveryPass,
        redrive_pause: Duration,
        observed_at: DateTime<Utc>,
    ) {
        let awaiting = std::mem::take(&mut pass.awaiting);
        let awaiting_the_age = std::mem::take(&mut pass.awaiting_the_age);
        // What is left of the set after this pass names wakes that no longer
        // wait for a carrier: it is dropped.
        let mut not_delivered_now = self
            .not_delivered_now
            .lock()
            .map(|mut waits| std::mem::take(&mut *waits))
            .unwrap_or_default();
        let carried_now: BTreeSet<CarriedWait> = awaiting.keys().cloned().collect();
        for (wait, recorded) in awaiting {
            let redriven = not_delivered_now.remove(&wait);
            let due = if redriven {
                CarrierDue::After(redrive_pause)
            } else {
                CarrierDue::Now
            };
            match self.arm_carrier(&wait, recorded.as_deref(), due).await {
                Ok(CarrierArming::Armed { schedule_id }) => {
                    tracing::debug!(
                        %schedule_id,
                        wait_id = %wait.wait_id,
                        redriven,
                        "armed the carrier of the wakes a workgraph wait owes mob members"
                    );
                    if redriven {
                        pass.carriers_redriven += 1;
                    }
                    pass.carriers_armed.push(schedule_id);
                }
                Ok(CarrierArming::AlreadyArmed) => {}
                Ok(CarrierArming::Running) => pass.carriers_running += 1,
                Ok(CarrierArming::Paused) => {
                    // The wake keeps its place among those an occurrence
                    // could not deliver.
                    if redriven && let Ok(mut waits) = self.not_delivered_now.lock() {
                        waits.insert(wait.clone());
                    }
                }
                Err(detail) => {
                    if redriven && let Ok(mut waits) = self.not_delivered_now.lock() {
                        waits.insert(wait.clone());
                    }
                    pass.failures.push(WorkWaitPassFailure::CarrierNotArmed {
                        wait_id: wait.wait_id.to_string(),
                        detail,
                    });
                }
            }
        }
        for (wait, (recorded, ends_at)) in awaiting_the_age {
            // A wait whose member's wake is asked for now has its carrier
            // armed for that; the pass after that occurrence arms it for
            // the age.
            if carried_now.contains(&wait) {
                continue;
            }
            let due = CarrierDue::AtTheAge {
                ends_at,
                observed_at,
            };
            match self.arm_carrier(&wait, recorded.as_deref(), due).await {
                Ok(CarrierArming::Armed { schedule_id }) => {
                    tracing::debug!(
                        %schedule_id,
                        wait_id = %wait.wait_id,
                        %ends_at,
                        "armed the carrier of a workgraph wait for the time a wake of it ages out"
                    );
                    pass.carriers_armed.push(schedule_id);
                }
                Ok(CarrierArming::AlreadyArmed | CarrierArming::Paused) => {}
                Ok(CarrierArming::Running) => pass.carriers_running += 1,
                Err(detail) => pass.failures.push(WorkWaitPassFailure::CarrierNotArmed {
                    wait_id: wait.wait_id.to_string(),
                    detail,
                }),
            }
        }
    }

    /// Arm the one carrier of `wait`. The wait's live carrier is looked for
    /// first: by the id the wait's record holds (`recorded`), then among
    /// the schedules on the carrier's runnable, which finds a carrier armed
    /// before a stop that came before its id was recorded. That look among
    /// the schedules leaves every other live carrier it sees to this pass.
    /// Only when there is no live carrier of the wait is one created, and
    /// its id recorded. A live carrier is armed
    /// again in place, its trigger revised to once at the new due time:
    /// always for a redrive; for a wake asked for now, unless it holds an
    /// occurrence that has yet to start and is due within the longest pause
    /// (one armed for a later time, for the age, is armed for now); for the
    /// age, only when its one-off has fired, and never while an occurrence
    /// of it runs. It is never skipped for being late, as a wait's timer is
    /// not. A live carrier that is paused is left exactly as it is, for
    /// every due time: the pause is the host's own act, and only its id is
    /// recorded on the wait.
    async fn arm_carrier(
        &self,
        wait: &CarriedWait,
        recorded: Option<&str>,
        due: CarrierDue,
    ) -> Result<CarrierArming, String> {
        let now = Utc::now();
        let due_in = match due {
            CarrierDue::Now => chrono::Duration::zero(),
            CarrierDue::After(pause) => {
                chrono::Duration::from_std(pause).unwrap_or_else(|_| chrono::Duration::zero())
            }
            // The schedules run on the system's clock; the time a wake may
            // end at is read on this host's. The carrier is due when this
            // host's clock reaches that time.
            CarrierDue::AtTheAge {
                ends_at,
                observed_at,
            } => (ends_at - observed_at).max(chrono::Duration::zero()),
        };
        let due_at_utc = now.checked_add_signed(due_in).unwrap_or(now);
        let Some(live) = self.live_carrier(wait, recorded).await? else {
            let schedule_id = self.create_carrier(wait, due_at_utc).await?;
            self.record_carrier(wait, &schedule_id).await?;
            return Ok(CarrierArming::Armed { schedule_id });
        };
        let schedule_id = live.schedule_id.to_string();
        if recorded != Some(schedule_id.as_str()) {
            self.record_carrier(wait, &schedule_id).await?;
        }
        if live.phase == SchedulePhase::Paused {
            return Ok(CarrierArming::Paused);
        }
        match due {
            CarrierDue::After(_) => {}
            CarrierDue::Now => {
                if self
                    .starts_within_the_longest_pause(&live.schedule_id, now)
                    .await?
                {
                    return Ok(CarrierArming::AlreadyArmed);
                }
            }
            CarrierDue::AtTheAge { .. } => match self.carrier_firing(&live).await? {
                CarrierFiring::YetToFire => return Ok(CarrierArming::AlreadyArmed),
                CarrierFiring::Running => return Ok(CarrierArming::Running),
                CarrierFiring::Fired => {}
            },
        }
        self.schedule_service
            .update(
                &live.schedule_id,
                UpdateScheduleRequest {
                    trigger: Some(TriggerSpec::Once { due_at_utc }),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .map_err(|error| {
                format!("the carrier {schedule_id} could not be armed again: {error}")
            })?;
        Ok(CarrierArming::Armed { schedule_id })
    }

    /// The live carrier of `wait`: a schedule on the carrier's runnable
    /// whose payload names the wait and that is not deleted. The record's id
    /// is read first. Only when it names no live carrier are the schedules
    /// listed, and that one listing is also the only look this host takes at
    /// the carriers it does not hold in mind: every other live schedule on
    /// the carrier's runnable it shows is left to this pass, which judges
    /// each when it has armed.
    async fn live_carrier(
        &self,
        wait: &CarriedWait,
        recorded: Option<&str>,
    ) -> Result<Option<Schedule>, String> {
        if let Some(schedule_id) = recorded.and_then(|id| ScheduleId::parse(id).ok()) {
            match self.schedule_service.get(&schedule_id).await {
                Ok(schedule)
                    if schedule.phase != SchedulePhase::Deleted
                        && wait.is_carried_by(&schedule) =>
                {
                    return Ok(Some(schedule));
                }
                Ok(_)
                | Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound {
                    ..
                })) => {}
                Err(error) => {
                    return Err(format!(
                        "the carrier {schedule_id} the wait's record names could not be read: {error}"
                    ));
                }
            }
        }
        let schedules = self
            .schedule_service
            .list()
            .await
            .map_err(|error| format!("the schedules could not be listed: {error}"))?;
        let mut found = None;
        for schedule in &schedules {
            if schedule.phase == SchedulePhase::Deleted {
                continue;
            }
            if found.is_none() && wait.is_carried_by(schedule) {
                found = Some(schedule.clone());
            } else if is_on_the_carrier_runnable(schedule) {
                self.leave_carrier(schedule.schedule_id.clone());
            }
        }
        // The one list also shows the timers that are already due: one whose
        // wait owes nothing any more is deleted by this pass.
        self.leave_timers_listed(&schedules);
        Ok(found)
    }

    /// The carrier the record of `owed`'s wait names, when it is that wait's
    /// carrier and is paused. A carrier that cannot be read is not judged
    /// here: the pass goes on to arm, which reports what it cannot read.
    async fn paused_carrier_of(&self, owed: &WorkWaitOwedWake) -> Option<ScheduleId> {
        let schedule_id = owed
            .carrier_schedule_id
            .as_deref()
            .and_then(|carrier| ScheduleId::parse(carrier).ok())?;
        let schedule = self.schedule_service.get(&schedule_id).await.ok()?;
        (schedule.phase == SchedulePhase::Paused && CarriedWait::of(owed).is_carried_by(&schedule))
            .then_some(schedule_id)
    }

    /// The occurrences of a carrier that have not ended: what of it is left
    /// to fire or is firing.
    async fn occurrences_not_ended(
        &self,
        schedule_id: &ScheduleId,
    ) -> Result<Vec<Occurrence>, String> {
        self.schedule_service
            .list_occurrences_filtered(schedule_id, false)
            .await
            .map_err(|error| {
                format!("the occurrences of the carrier {schedule_id} could not be read: {error}")
            })
    }

    /// Whether the carrier holds an occurrence that will still start (one
    /// that is planned or claimed) and that is due within the longest pause
    /// a redrive takes from `now`. Such a carrier is armed for the wake a
    /// pass wants asked for now. One whose occurrence is due later was
    /// armed for the time a wake ages out. An occurrence whose delivery has
    /// started has had, or is having, its run.
    async fn starts_within_the_longest_pause(
        &self,
        schedule_id: &ScheduleId,
        now: DateTime<Utc>,
    ) -> Result<bool, String> {
        let soon = chrono::Duration::from_std(RedrivePause::longest())
            .ok()
            .and_then(|longest| now.checked_add_signed(longest))
            .unwrap_or(now);
        Ok(self
            .occurrences_not_ended(schedule_id)
            .await?
            .iter()
            .any(|occurrence| {
                matches!(
                    occurrence.phase,
                    OccurrencePhase::Pending | OccurrencePhase::Claimed
                ) && occurrence.due_at_utc <= soon
            }))
    }

    /// Whether an occurrence of the carrier has started and has not ended.
    /// A carrier is neither deleted nor armed for the age meanwhile: either
    /// would end that occurrence as superseded.
    async fn has_an_occurrence_running(&self, schedule_id: &ScheduleId) -> Result<bool, String> {
        Ok(self
            .occurrences_not_ended(schedule_id)
            .await?
            .iter()
            .any(|occurrence| {
                !matches!(
                    occurrence.phase,
                    OccurrencePhase::Pending | OccurrencePhase::Claimed
                )
            }))
    }

    /// Where the one-off the live carrier `live` is armed with stands. With
    /// no occurrence left to fire or firing, it has fired when the schedule
    /// holds an ended occurrence of its current revision at the one-off's
    /// time; otherwise its time lies past the planning horizon and its
    /// occurrence is not planned yet.
    async fn carrier_firing(&self, live: &Schedule) -> Result<CarrierFiring, String> {
        let not_ended = self.occurrences_not_ended(&live.schedule_id).await?;
        if not_ended.iter().any(|occurrence| {
            !matches!(
                occurrence.phase,
                OccurrencePhase::Pending | OccurrencePhase::Claimed
            )
        }) {
            return Ok(CarrierFiring::Running);
        }
        if !not_ended.is_empty() {
            return Ok(CarrierFiring::YetToFire);
        }
        // Not a one-off: not as this host arms a carrier. It is armed again.
        let TriggerSpec::Once { due_at_utc } = &live.trigger else {
            return Ok(CarrierFiring::Fired);
        };
        // A store may keep an occurrence's time less finely than a trigger's.
        let around = chrono::Duration::seconds(1);
        let at_its_time = self
            .schedule_service
            .list_occurrences_matching(
                &live.schedule_id,
                OccurrenceFilter {
                    schedule_id: None,
                    phase: None,
                    include_terminal: true,
                    due_after_utc: due_at_utc.checked_sub_signed(around),
                    due_before_utc: due_at_utc.checked_add_signed(around),
                    limit: None,
                },
            )
            .await
            .map_err(|error| {
                format!(
                    "the occurrences of the carrier {} could not be read: {error}",
                    live.schedule_id
                )
            })?;
        Ok(
            if at_its_time
                .iter()
                .any(|occurrence| occurrence.schedule_revision == live.revision)
            {
                CarrierFiring::Fired
            } else {
                CarrierFiring::YetToFire
            },
        )
    }

    async fn record_carrier(&self, wait: &CarriedWait, schedule_id: &str) -> Result<(), String> {
        match self
            .waits
            .record_wake_carrier(
                &wait.realm_id,
                &wait.namespace,
                &wait.wait_id,
                Some(schedule_id),
            )
            .await
        {
            // A wait the store no longer holds owes nothing: the pass after
            // the carrier's run deletes the carrier.
            Ok(_) => Ok(()),
            Err(error) => Err(format!(
                "the carrier {schedule_id} is armed and its id could not be recorded on the wait: {error}"
            )),
        }
    }

    async fn create_carrier(
        &self,
        wait: &CarriedWait,
        due_at_utc: DateTime<Utc>,
    ) -> Result<String, String> {
        let runnable = HostRunnableName::parse(WORKGRAPH_WAIT_CARRIER_RUNNABLE)
            .map_err(|error| error.to_string())?;
        let params = serde_json::to_value(wait.params()).map_err(|error| error.to_string())?;
        let params = HostRunnableParams::try_from(params).map_err(|error| error.to_string())?;
        self.schedule_service
            .create(CreateScheduleRequest {
                name: Some(format!("{CARRIER_NAME_PREFIX} {}", wait.wait_id)),
                description: Some(format!(
                    "Carries the wakes the ended workgraph wait {} still owes: a mob member's \
                     wake is delivered inside its run, and a wake whose owner is not found \
                     ends at it. The host armed it and deletes it when those wakes have \
                     ended; deleting or pausing it ends no wait and loses no wake.",
                    wait.wait_id
                )),
                trigger: TriggerSpec::Once { due_at_utc },
                target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                    runnable,
                    params: Some(params),
                }),
                misfire_policy: MisfirePolicy::CatchUpWithin {
                    window_seconds: TIMER_CATCH_UP_WINDOW_SECONDS,
                },
                overlap_policy: OverlapPolicy::AllowConcurrent,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::from([
                    (CARRIER_LABEL.to_string(), "true".to_string()),
                    (WAIT_ID_LABEL.to_string(), wait.wait_id.to_string()),
                ]),
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            })
            .await
            .map(|schedule| schedule.schedule_id.to_string())
            .map_err(|error| error.to_string())
    }

    /// Leave the carrier `schedule_id` to a later pass: whether it stays or
    /// goes is decided there.
    fn leave_carrier(&self, schedule_id: ScheduleId) {
        if let Ok(mut left) = self.carriers_left.lock() {
            left.insert(schedule_id);
        }
    }

    /// Whether a carrier is left for a later pass to judge.
    fn carriers_are_left(&self) -> bool {
        self.carriers_left
            .lock()
            .map(|left| !left.is_empty())
            .unwrap_or(false)
    }

    /// Whether a carrier or a timer is left for a later pass to judge.
    fn schedules_are_left(&self) -> bool {
        self.carriers_are_left()
            || self
                .timers_left
                .lock()
                .map(|left| !left.is_empty())
                .unwrap_or(false)
    }

    /// Leave the timer `schedule_id` to a later pass: whether it stays or
    /// goes is decided there.
    fn leave_timer(&self, schedule_id: ScheduleId) {
        if let Ok(mut left) = self.timers_left.lock() {
            left.insert(schedule_id);
        }
    }

    /// Keep in mind that `schedule_id` is the timer of `wait`.
    fn know_timer(&self, wait: CarriedWait, schedule_id: ScheduleId) {
        if let Ok(mut known) = self.timers_known.lock() {
            known.insert(wait, schedule_id);
        }
    }

    /// Forget the timer `schedule_id`: it is deleted, or not there.
    fn forget_timer(&self, schedule_id: &ScheduleId) {
        if let Ok(mut known) = self.timers_known.lock() {
            known.retain(|_, timer| *timer != *schedule_id);
        }
    }

    /// Leave to this pass the timer of each wait a wake of which it ended.
    /// Only a timer this process armed, or saw fire, is known by its wait:
    /// the wait's record holds no id of its timer, and no pass lists the
    /// schedules to find one. The timer of a wait an earlier process armed
    /// is left by its own run, when it fires in this process.
    fn leave_timers_of_settled_waits(&self, pass: &WorkWaitDeliveryPass) {
        let timers: Vec<ScheduleId> = self
            .timers_known
            .lock()
            .map(|known| {
                pass.settled_waits
                    .iter()
                    .filter_map(|wait| known.get(wait).cloned())
                    .collect()
            })
            .unwrap_or_default();
        for timer in timers {
            self.leave_timer(timer);
        }
    }

    /// What a list of the schedules, made to look for a carrier, shows of
    /// the timers. Every timer that names its wait is kept in mind, so that
    /// the pass that ends the wait's last wake finds it. A timer that is
    /// already due is left to this pass: one whose wait has ended and owes
    /// nothing, left behind by a host that stopped, is deleted here. A
    /// timer that is not due yet is not judged: its own run leaves it, so
    /// the list costs no read for a wait that still waits. What is due is
    /// read on the host's clock.
    fn leave_timers_listed(&self, schedules: &[Schedule]) {
        let now = self.now();
        for schedule in schedules {
            let TargetBinding::HostRunnable(binding) = &schedule.target else {
                continue;
            };
            if binding.runnable.as_str() != WORKGRAPH_WAIT_RUNNABLE {
                continue;
            }
            if let Some(wait) = CarriedWait::named_by(binding) {
                self.know_timer(wait, schedule.schedule_id.clone());
            }
            if matches!(&schedule.trigger, TriggerSpec::Once { due_at_utc } if *due_at_utc <= now) {
                self.leave_timer(schedule.schedule_id.clone());
            }
        }
    }

    /// Judge the timers left to this pass, before the carriers are judged:
    /// a wait's timer goes before its carrier does. The timer whose own run
    /// this pass is (`firing`) is left again: a timer is never deleted
    /// inside its own run, which would end superseded and not completed.
    async fn end_timers_left(&self, firing: Option<&ScheduleId>, pass: &mut WorkWaitDeliveryPass) {
        let timers = self
            .timers_left
            .lock()
            .map(|mut left| std::mem::take(&mut *left))
            .unwrap_or_default();
        for schedule_id in timers {
            if firing == Some(&schedule_id) {
                self.leave_timer(schedule_id);
                continue;
            }
            match self.end_timer_left(&schedule_id, pass).await {
                TimerLeft::Judged => {}
                TimerLeft::Running => {
                    pass.timers_running += 1;
                    self.leave_timer(schedule_id);
                }
                TimerLeft::NotEnded => self.leave_timer(schedule_id),
            }
        }
    }

    /// Judge one timer a pass was left. A timer whose wait still waits is
    /// what fires the wait's deadline, and one whose wait owes a wake is
    /// what a host that binds an agent judges that wake by: both stay. A
    /// timer whose wait has ended and owes no wake any more is deleted,
    /// unless an occurrence of it is running. A timer whose wait the store
    /// does not hold is deleted only once its one-off has run: a wait's
    /// timer is armed before the wait's row is written.
    async fn end_timer_left(
        &self,
        schedule_id: &ScheduleId,
        pass: &mut WorkWaitDeliveryPass,
    ) -> TimerLeft {
        let timer = schedule_id.to_string();
        let schedule = match self.schedule_service.get(schedule_id).await {
            Ok(schedule) if schedule.phase != SchedulePhase::Deleted => schedule,
            // Deleted, or not there: nothing is left of it to delete.
            Ok(_)
            | Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. })) => {
                self.forget_timer(schedule_id);
                return TimerLeft::Judged;
            }
            // The timer stays: its own run, or a later list, leaves it.
            Err(error) => {
                tracing::warn!(
                    schedule_id = %timer,
                    %error,
                    "a workgraph wait timer could not be read; it stays"
                );
                return TimerLeft::Judged;
            }
        };
        let named = match &schedule.target {
            TargetBinding::HostRunnable(binding)
                if binding.runnable.as_str() == WORKGRAPH_WAIT_RUNNABLE =>
            {
                CarriedWait::named_by(binding)
            }
            // Not a timer: not this host's to judge.
            _ => return TimerLeft::Judged,
        };
        let stored = match &named {
            None => None,
            Some(wait) => match self
                .waits
                .wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
                .await
            {
                Ok(stored) => stored,
                // The timer stays: its own run, or a later list, leaves it.
                Err(error) => {
                    tracing::warn!(
                        schedule_id = %timer,
                        wait_id = %wait.wait_id,
                        %error,
                        "the wait a workgraph wait timer names could not be read; the timer stays"
                    );
                    return TimerLeft::Judged;
                }
            },
        };
        match stored {
            // The wait still waits, or owes a wake: it needs its timer.
            Some(stored)
                if stored.ended_at().is_none() || !stored.undelivered_wakes().is_empty() =>
            {
                return TimerLeft::Judged;
            }
            Some(_) => {}
            // No wait under its name: it goes once its one-off has run.
            None => match self.occurrences_not_ended(schedule_id).await {
                Ok(left) if left.is_empty() => {}
                // Its one-off runs: the pass after the run judges it.
                Ok(left)
                    if left.iter().any(|occurrence| {
                        !matches!(
                            occurrence.phase,
                            OccurrencePhase::Pending | OccurrencePhase::Claimed
                        )
                    }) =>
                {
                    return TimerLeft::Running;
                }
                // Its one-off has not run yet: the wait's row may still be
                // written.
                Ok(_) => return TimerLeft::Judged,
                Err(detail) => {
                    tracing::warn!(
                        schedule_id = %timer,
                        %detail,
                        "a workgraph wait timer that names no stored wait stays"
                    );
                    return TimerLeft::Judged;
                }
            },
        }
        // To be deleted. Never while an occurrence of it runs: that
        // occurrence would end superseded and not completed.
        let not_ended = |detail: String, pass: &mut WorkWaitDeliveryPass| match &named {
            Some(wait) => {
                pass.timers_kept.insert(wait.clone());
                pass.failures.push(WorkWaitPassFailure::TimerNotEnded {
                    wait_id: wait.wait_id.to_string(),
                    detail,
                });
            }
            None => tracing::warn!(
                schedule_id = %timer,
                %detail,
                "a timer that names no workgraph wait could not be deleted"
            ),
        };
        match self.has_an_occurrence_running(schedule_id).await {
            Ok(false) => {}
            Ok(true) => {
                if let Some(wait) = &named {
                    pass.timers_kept.insert(wait.clone());
                }
                return TimerLeft::Running;
            }
            Err(detail) => {
                not_ended(detail, pass);
                return TimerLeft::NotEnded;
            }
        }
        match self.delete_schedule(schedule_id).await {
            Ok(()) => {
                tracing::debug!(
                    schedule_id = %timer,
                    "deleted the timer of a workgraph wait that owes no wake any more"
                );
                self.forget_timer(schedule_id);
                pass.timers_ended.push(timer.clone());
                TimerLeft::Judged
            }
            Err(detail) => {
                not_ended(detail, pass);
                TimerLeft::NotEnded
            }
        }
    }

    /// Judge the carriers left to this pass: the ones an earlier pass left,
    /// and the ones the records of the waits held a wake of which this
    /// pass ended. The pass has delivered by now. The carrier whose own run
    /// this pass is (`firing`) is left again: a carrier is never deleted
    /// inside its own run.
    async fn end_carriers_left(
        &self,
        firing: Option<&ScheduleId>,
        pass: &mut WorkWaitDeliveryPass,
    ) {
        let mut carriers = self
            .carriers_left
            .lock()
            .map(|mut left| std::mem::take(&mut *left))
            .unwrap_or_default();
        carriers.append(&mut pass.settled_carriers);
        for schedule_id in carriers {
            if firing == Some(&schedule_id) {
                self.leave_carrier(schedule_id);
                continue;
            }
            match self.end_carrier_left(&schedule_id, pass).await {
                CarrierLeft::Judged => {}
                CarrierLeft::Running => {
                    pass.carriers_running += 1;
                    self.leave_carrier(schedule_id);
                }
                CarrierLeft::AfterItsTimer => self.leave_carrier(schedule_id),
            }
        }
    }

    /// Judge one carrier a pass was left: a carrier whose wait owes no wake
    /// any more, or names no wait the store holds, is deleted, unless an
    /// occurrence of it is running. One whose wait still owes a wake stays,
    /// and the wait's record names it; a carrier beside the one the record
    /// names is a second carrier of one wait and is deleted.
    async fn end_carrier_left(
        &self,
        schedule_id: &ScheduleId,
        pass: &mut WorkWaitDeliveryPass,
    ) -> CarrierLeft {
        let carrier = schedule_id.to_string();
        let schedule = match self.schedule_service.get(schedule_id).await {
            Ok(schedule) if schedule.phase != SchedulePhase::Deleted => schedule,
            // Deleted, or not there: nothing is left of it to judge.
            Ok(_)
            | Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. })) => {
                return CarrierLeft::Judged;
            }
            // The carrier stays: its next run, or a later lookup, decides.
            Err(error) => {
                tracing::warn!(
                    schedule_id = %carrier,
                    %error,
                    "a workgraph wait carrier could not be read; it stays"
                );
                return CarrierLeft::Judged;
            }
        };
        let named = match &schedule.target {
            TargetBinding::HostRunnable(binding)
                if binding.runnable.as_str() == WORKGRAPH_WAIT_CARRIER_RUNNABLE =>
            {
                CarriedWait::named_by(binding)
            }
            // Not a carrier: not this host's to judge.
            _ => return CarrierLeft::Judged,
        };
        let recorded_here = match &named {
            // It names no wait: it carries nothing.
            None => false,
            Some(wait) => match self
                .waits
                .wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
                .await
            {
                Ok(Some(stored)) if !stored.undelivered_wakes().is_empty() => {
                    match stored.wake_carrier_schedule_id.as_deref() {
                        Some(recorded) if recorded == carrier => return CarrierLeft::Judged,
                        Some(_) => false,
                        None => {
                            if let Err(detail) = self.record_carrier(wait, &carrier).await {
                                tracing::warn!(
                                    schedule_id = %carrier,
                                    %detail,
                                    "a workgraph wait carrier stays unrecorded"
                                );
                            }
                            return CarrierLeft::Judged;
                        }
                    }
                }
                Ok(stored) => stored.is_some_and(|stored| {
                    stored.wake_carrier_schedule_id.as_deref() == Some(carrier.as_str())
                }),
                // The carrier stays: its next run, or a later lookup,
                // decides.
                Err(error) => {
                    tracing::warn!(
                        schedule_id = %carrier,
                        wait_id = %wait.wait_id,
                        %error,
                        "the wait a workgraph wait carrier names could not be read; the carrier stays"
                    );
                    return CarrierLeft::Judged;
                }
            },
        };
        // To be deleted. Never before a timer of its wait that stays through
        // this pass: a wait's timer goes before its carrier, so a stop
        // between the two leaves the carrier.
        if named
            .as_ref()
            .is_some_and(|wait| pass.timers_kept.contains(wait))
        {
            return CarrierLeft::AfterItsTimer;
        }
        // Never while an occurrence of it runs: that
        // occurrence would end superseded and not completed.
        match self.has_an_occurrence_running(schedule_id).await {
            Ok(false) => {}
            Ok(true) => return CarrierLeft::Running,
            Err(detail) => {
                match &named {
                    Some(wait) => pass.failures.push(WorkWaitPassFailure::CarrierNotEnded {
                        wait_id: wait.wait_id.to_string(),
                        detail,
                    }),
                    None => tracing::warn!(
                        schedule_id = %carrier,
                        %detail,
                        "a carrier that names no workgraph wait could not be deleted"
                    ),
                }
                return CarrierLeft::Judged;
            }
        }
        match &named {
            Some(wait) => self.end_carrier(wait, &carrier, recorded_here, pass).await,
            None => match self.delete_schedule(schedule_id).await {
                Ok(()) => pass.carriers_ended.push(carrier),
                Err(detail) => tracing::warn!(
                    schedule_id = %carrier,
                    %detail,
                    "a carrier that names no workgraph wait could not be deleted"
                ),
            },
        }
        CarrierLeft::Judged
    }

    /// Delete the carrier `carrier` of `wait` and, when the wait's record
    /// names it (`recorded`), remove its id from the record.
    async fn end_carrier(
        &self,
        wait: &CarriedWait,
        carrier: &str,
        recorded: bool,
        pass: &mut WorkWaitDeliveryPass,
    ) {
        let deleted = match ScheduleId::parse(carrier) {
            Ok(schedule_id) => self.delete_schedule(&schedule_id).await,
            // Not an id of this schedule service: there is nothing to delete.
            Err(_) => Ok(()),
        };
        if let Err(detail) = deleted {
            pass.failures.push(WorkWaitPassFailure::CarrierNotEnded {
                wait_id: wait.wait_id.to_string(),
                detail,
            });
            return;
        }
        tracing::debug!(
            schedule_id = %carrier,
            wait_id = %wait.wait_id,
            "deleted the carrier of a workgraph wait whose wakes have all ended"
        );
        pass.carriers_ended.push(carrier.to_string());
        if recorded
            && let Err(error) = self
                .waits
                .record_wake_carrier(&wait.realm_id, &wait.namespace, &wait.wait_id, None)
                .await
        {
            tracing::warn!(
                schedule_id = %carrier,
                wait_id = %wait.wait_id,
                %error,
                "the id of a deleted workgraph wait carrier could not be removed from its wait"
            );
        }
    }

    /// Delete one schedule of this host's; one that is not there any more
    /// is deleted.
    async fn delete_schedule(&self, schedule_id: &ScheduleId) -> Result<(), String> {
        match self.schedule_service.delete(schedule_id).await {
            Ok(_)
            | Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. })) => {
                Ok(())
            }
            Err(error) => Err(format!(
                "the schedule {schedule_id} could not be deleted: {error}"
            )),
        }
    }

    /// The agent the session host of this host's adapter binds onto its
    /// scheduled sessions, as the adapter's builders tell it; `None` for a
    /// session host that binds none.
    pub(super) fn session_host_binds(
        &self,
        binding: Option<Arc<dyn ScheduledSessionAgentBinding>>,
    ) {
        *self
            .session_agent_binding
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = binding;
    }

    /// The schedule mandate gate of the adapter this host serves: the same
    /// binding and the same schedule service, so the same answers.
    fn mandate_gate(&self) -> ScheduleMandateGate<'_> {
        ScheduleMandateGate {
            session_agent_binding: self
                .session_agent_binding
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
            schedule_service: &self.schedule_service,
        }
    }

    /// Why this host's schedule mandate gate would refuse the fire of a
    /// schedule this host's own service creates now, a wait's timer or a
    /// carrier; `None` when it would fire it. It is the same answer for the
    /// whole life of a started host.
    fn mandate_refuses_own_schedules(&self) -> Option<String> {
        self.mandate_gate().refuses_own_schedules()
    }

    /// Why this host's schedule mandate gate refuses the session wake
    /// `owed`; `None` when it passes it. No occurrence carries a session's
    /// wake, so it is judged as the wait's own timer schedule, the mandate
    /// the wait was opened under, exactly as an occurrence of that schedule
    /// is judged. Nothing in the wake decides.
    async fn mandate_refuses_session_wake(&self, owed: &WorkWaitOwedWake) -> Option<String> {
        let gate = self.mandate_gate();
        if !gate.judges_by_the_schedules_record() {
            return gate.refuses_own_schedules();
        }
        self.mandate_refuses_by_the_waits_timers(owed).await
    }

    /// Why a gate that reads what a schedule records refuses the wake
    /// `owed` by the timers of its wait; `None` when it passes it, and for
    /// a gate that gives one answer for every schedule (a host that binds
    /// no agent), which lists nothing. A wait whose timer is gone, or cannot
    /// be read, has no mandate to show and its wake is refused. It is the
    /// one judgement for a session's wake and a member's: a wake is
    /// delivered only where a prompt scheduled under the wait's mandate
    /// would be.
    async fn mandate_refuses_by_the_waits_timers(&self, owed: &WorkWaitOwedWake) -> Option<String> {
        let gate = self.mandate_gate();
        if !gate.judges_by_the_schedules_record() {
            return None;
        }
        let wait_id = &owed.wake.wait_id;
        match self.timers_of(owed).await {
            Ok(timers) if timers.is_empty() => Some(format!(
                "the timer schedule of wait {wait_id} is gone: no schedule is left whose mandate carries its wake"
            )),
            Ok(timers) => timers.iter().find_map(|timer| gate.refuses_stored(timer)),
            Err(detail) => Some(format!(
                "the timer schedule of wait {wait_id} could not be read: {detail}"
            )),
        }
    }

    /// The timers of the wait `owed` belongs to: the schedules on the wait
    /// runnable whose payload names the wait and that are not deleted. A
    /// wait's record holds no id of its timer, so it is looked for as a
    /// carrier armed before a stop is. A host arms one; every schedule found
    /// is judged.
    async fn timers_of(&self, owed: &WorkWaitOwedWake) -> Result<Vec<Schedule>, String> {
        let wait = CarriedWait::of(owed);
        let schedules = self
            .schedule_service
            .list()
            .await
            .map_err(|error| format!("the schedules could not be listed: {error}"))?;
        Ok(schedules
            .into_iter()
            .filter(|schedule| {
                schedule.phase != SchedulePhase::Deleted
                    && matches!(
                        &schedule.target,
                        TargetBinding::HostRunnable(binding)
                            if binding.runnable.as_str() == WORKGRAPH_WAIT_RUNNABLE
                                && CarriedWait::named_by(binding).as_ref() == Some(&wait)
                    )
            })
            .collect())
    }

    /// What this host's schedule mandate gate says of delivering one wake in
    /// this pass: why it is refused, or `None`.
    ///
    /// A session's wake is judged in every pass, whether this host would
    /// deliver it or its session host states something about this host
    /// alone: that this host never delivers a wake to the session, that it
    /// has no record of the session, or that it cannot read or probe the
    /// session right now. Where the gate refuses, none of these is acted
    /// on: the wake is neither aged nor asked for again after a pause. A
    /// session the session host states has ended is not judged: that is a
    /// fact about the session, and its wake ends on any host.
    ///
    /// A wake this host wakes no member for, by its recipient's key, the
    /// wait's realm and the time, is judged the same way, before the wait
    /// is told: a refused wake is not aged by a host that would not have
    /// delivered it to anybody.
    ///
    /// A member's wake outside a fired occurrence waits for a carrier this
    /// host would arm, so it is judged as a schedule of this host's own
    /// service; inside a fired occurrence the adapter judged that
    /// occurrence before this host ran. A host that binds an agent judges
    /// the member's wake by its wait's timers besides, in both kinds of
    /// pass, exactly as it judges the session's wake of the same wait: a
    /// carrier of this host's own, or the occurrence of another wait, must
    /// not deliver what the wait's mandate would not. A holder named by its
    /// name in the realm of a mob is judged as a member is, before its
    /// mob's host is asked anything.
    async fn schedule_mandate_refuses(
        &self,
        resolution: &RecipientResolution,
        carrier: PassCarrier<'_>,
        owed: &WorkWaitOwedWake,
    ) -> Option<String> {
        match (resolution, carrier) {
            (
                RecipientResolution::Session(_)
                | RecipientResolution::Owed {
                    reason:
                        WorkWaitWakeOwedReason::NeverDeliveredHere
                        | WorkWaitWakeOwedReason::NoMemberWokenHere
                        | WorkWaitWakeOwedReason::HolderNotGivenItem
                        | WorkWaitWakeOwedReason::RecipientNotFound
                        | WorkWaitWakeOwedReason::NotWakeableNow,
                    ..
                },
                _,
            ) => self.mandate_refuses_session_wake(owed).await,
            (RecipientResolution::Member { .. }, PassCarrier::Arm { .. }) => {
                match self.mandate_refuses_own_schedules() {
                    Some(detail) => Some(detail),
                    None => self.mandate_refuses_by_the_waits_timers(owed).await,
                }
            }
            (RecipientResolution::Member { .. }, PassCarrier::Fired(_)) => {
                self.mandate_refuses_by_the_waits_timers(owed).await
            }
            _ => None,
        }
    }

    async fn deliver_one(
        &self,
        owed: &WorkWaitOwedWake,
        carrier: PassCarrier<'_>,
        observed_at: DateTime<Utc>,
        pass: &mut WorkWaitDeliveryPass,
    ) {
        let wake = &owed.wake;
        // Whether a host answered for the recipient in this pass. A member's
        // wake that a pass outside an occurrence leaves as an earlier
        // occurrence found it was not asked for now.
        let mut answered_now = true;
        // Whether this pass asked the session host's delivery for the wake.
        // A wake the standing states this host never delivers is resolved
        // as owed and asks no delivery.
        let mut delivery_asked = false;
        let identity = ScheduleDeliveryIdentity {
            idempotency_key: wake.wake_key.clone(),
            correlation_id: wake_correlation_id(&wake.wake_key),
        };
        let resolution = self.resolve_recipient(owed, observed_at).await;
        // The schedule mandate gate is asked before anything is delivered,
        // readied or armed for the wake, and before the wait is told what
        // the session host states about this host. The session host was
        // read for the resolution; nothing is done on what it stated where
        // the gate refuses.
        if let Some(detail) = self
            .schedule_mandate_refuses(&resolution, carrier, owed)
            .await
        {
            self.leave_owed(
                owed,
                WorkWaitWakeOwedReason::ScheduleMandateRefused,
                detail,
                pass,
            );
            return;
        }
        let outcome = match resolution {
            RecipientResolution::Session(session_id) => {
                delivery_asked = true;
                self.deliver_to_session(&session_id, owed, &identity).await
            }
            RecipientResolution::Member { mob_id, member } => match carrier {
                PassCarrier::Fired(occurrence) => {
                    match self.holder_left_as_found(owed, occurrence) {
                        // The mob host answered an earlier occurrence that
                        // the holder's name or key names no member, and
                        // this occurrence is of another wait's schedule:
                        // the mob is not asked again.
                        Some(aside) => {
                            answered_now = false;
                            WakeOutcome::Owed {
                                reason: aside.reason,
                                detail: aside.detail,
                            }
                        }
                        None => {
                            let outcome = match &member {
                                MemberRef::Id(agent_identity) => {
                                    self.deliver_to_keyed_member(
                                        occurrence,
                                        &mob_id,
                                        agent_identity,
                                        owed,
                                        &identity,
                                    )
                                    .await
                                }
                                MemberRef::Name(name) => {
                                    self.deliver_to_named_member(
                                        occurrence, &mob_id, name, owed, &identity,
                                    )
                                    .await
                                }
                                MemberRef::OfItsSession(member_id) => {
                                    self.deliver_to_the_member_of_the_holders_session(
                                        occurrence, &mob_id, member_id, owed, &identity,
                                    )
                                    .await
                                }
                            };
                            self.note_member_outcome(&wake.wake_key, &outcome, observed_at);
                            if let WakeOutcome::Owed { reason, .. } = &outcome
                                && reason.is_transient()
                            {
                                pass.not_delivered_now.insert(CarriedWait::of(owed));
                            }
                            outcome
                        }
                    }
                }
                PassCarrier::Arm { .. } => match self.set_aside(&wake.wake_key) {
                    // A wake set aside because it ages (no mob host owns its
                    // member, or the mob host answered that the holder's
                    // name or key names no member) is asked for again once
                    // the time it may end at has been reached since an
                    // occurrence last asked: only a host's answer in the
                    // pass that ends it ends it, never what an earlier
                    // occurrence found. One an occurrence asked for at or
                    // after that time, and that is still owed, is left as
                    // that occurrence found it: this pass would only ask
                    // the same again.
                    Some(aside)
                        if !(aside.reason.ends_at_the_age()
                            && past_the_owner_not_found_age(owed, observed_at)
                            && !past_the_owner_not_found_age(owed, aside.asked_at)) =>
                    {
                        answered_now = false;
                        if aside.reason.ends_at_the_age()
                            && !past_the_owner_not_found_age(owed, observed_at)
                        {
                            // It ages out, and nobody is asked before then:
                            // the wait's carrier is armed for that time.
                            pass.note_awaiting_the_age(owed);
                        }
                        WakeOutcome::Owed {
                            reason: aside.reason,
                            detail: aside.detail,
                        }
                    }
                    // A carrier that is paused was paused with the host's
                    // own authority, and the pause stands: the wake is left
                    // owed with that reason, and nothing is armed for it.
                    _ => match self.paused_carrier_of(owed).await {
                        Some(paused) => WakeOutcome::owed(
                            WorkWaitWakeOwedReason::CarrierPaused,
                            format!(
                                "the carrier {paused} of the wait is paused: the wake of {} is delivered once it is resumed",
                                member.described(&mob_id)
                            ),
                        ),
                        None => {
                            pass.awaiting_carrier += 1;
                            pass.awaiting
                                .insert(CarriedWait::of(owed), owed.carrier_schedule_id.clone());
                            WakeOutcome::owed(
                                WorkWaitWakeOwedReason::AwaitsCarrier,
                                format!(
                                    "the wake of {} is delivered inside a fired occurrence",
                                    member.described(&mob_id)
                                ),
                            )
                        }
                    },
                },
            },
            RecipientResolution::Gone { detail } => WakeOutcome::Gone { detail },
            RecipientResolution::Owed { reason, detail } => WakeOutcome::Owed { reason, detail },
        };
        match outcome {
            WakeOutcome::Delivered { to } => match self
                .waits
                .record_wake_delivered(
                    &owed.realm_id,
                    &owed.namespace,
                    &wake.wait_id,
                    wake.recipient.kind(),
                )
                .await
            {
                Ok(verdict) => {
                    // Another host can settle a wake while this delivery is in
                    // flight. Count only what this pass recorded in the wait.
                    self.forget_owed(&wake.wake_key);
                    pass.note_settled(owed);
                    if verdict == WorkWaitWakeDeliveryOutcome::Recorded {
                        pass.delivered.push(wake.wake_key.clone());
                    } else if verdict != WorkWaitWakeDeliveryOutcome::AlreadyDelivered {
                        tracing::warn!(
                            wake_key = %wake.wake_key,
                            ?verdict,
                            "a delivery reported admission but the workgraph wait had a different outcome"
                        );
                    }
                }
                Err(error) => self.leave_owed(
                    owed,
                    WorkWaitWakeOwedReason::DeliveryNotRecorded,
                    format!("delivered to {to}; recording it failed: {error}"),
                    pass,
                ),
            },
            WakeOutcome::Gone { detail } => {
                match self
                    .waits
                    .record_wake_undeliverable(
                        &owed.realm_id,
                        &owed.namespace,
                        &wake.wait_id,
                        wake.recipient.kind(),
                    )
                    .await
                {
                    Ok(verdict) => {
                        self.forget_owed(&wake.wake_key);
                        pass.note_settled(owed);
                        if verdict == WorkWaitWakeDeliveryOutcome::EndedUndeliverable {
                            tracing::warn!(
                                wake_key = %wake.wake_key,
                                %detail,
                                "a workgraph wait wake ended as undeliverable: its recipient no longer exists"
                            );
                            pass.ended_undeliverable.push(wake.wake_key.clone());
                        }
                    }
                    Err(error) => self.leave_owed(
                        owed,
                        WorkWaitWakeOwedReason::DeliveryNotRecorded,
                        format!("its end as undeliverable could not be recorded: {error}"),
                        pass,
                    ),
                }
            }
            WakeOutcome::Owed { reason, detail } => match reason.route(answered_now) {
                // This host never delivers the wake. The session host
                // states so, or the delivery this pass asked answered so;
                // or this host wakes no member for the recipient: its key,
                // the wait's realm and the time say so, or the mob host
                // this pass asked answered that the holder's name names no
                // member. The wait is told, with the time of this
                // pass, and decides whether the wake has been owed long
                // enough to end. Where a delivery answered it and the wake
                // is still owed, the pass asks for a redrive: the delivery
                // is asked again after the host's pause. Nothing else is
                // asked again after a pause.
                OwedWakeRoute::TellNeverDeliveredHere => {
                    let still_owed = self
                        .report_never_delivered_here(owed, reason, detail, observed_at, pass)
                        .await;
                    if delivery_asked && still_owed {
                        pass.delivery_answered_not_here = true;
                    }
                }
                // No host this pass asked can find the owner at all: the
                // wait is told, with the time of this pass, and decides
                // whether the wake has been owed long enough to end.
                OwedWakeRoute::TellOwnerNotFound => {
                    self.report_owner_not_found(owed, reason, detail, observed_at, pass)
                        .await;
                }
                OwedWakeRoute::Leave => self.leave_owed(owed, reason, detail, pass),
            },
        }
    }

    /// Leave a wake owed: the pass's summary lists it, and it is reported
    /// when the reason is not the one it was last reported with.
    fn leave_owed(
        &self,
        owed: &WorkWaitOwedWake,
        reason: WorkWaitWakeOwedReason,
        detail: String,
        pass: &mut WorkWaitDeliveryPass,
    ) {
        let wake_key = owed.wake.wake_key.clone();
        let recipient = WorkWaitWakeTargetKind::of_recipient(&owed.wake.recipient);
        let reason_changed = self
            .reported
            .lock()
            .map(|mut reported| reported.insert(wake_key.clone(), reason) != Some(reason))
            .unwrap_or(true);
        if reason_changed {
            if reason.is_transient() {
                tracing::debug!(
                    %wake_key,
                    ?recipient,
                    ?reason,
                    %detail,
                    "a workgraph wait wake stays owed"
                );
            } else {
                tracing::warn!(
                    %wake_key,
                    ?recipient,
                    ?reason,
                    %detail,
                    "a workgraph wait wake stays owed"
                );
            }
            pass.reported.push(wake_key.clone());
        }
        pass.still_owed.push(WorkWaitWakeStillOwed {
            wake_key,
            recipient,
            reason,
            detail,
        });
    }

    /// Forget what this host remembers of a wake that is not owed any more.
    fn forget_owed(&self, wake_key: &str) {
        if let Ok(mut reported) = self.reported.lock() {
            reported.remove(wake_key);
        }
        if let Ok(mut set_aside) = self.set_aside.lock() {
            set_aside.remove(wake_key);
        }
        if let Ok(mut known) = self.holders_members.lock() {
            known.by_wake.remove(wake_key);
        }
    }

    /// A pass begins: what it resolves of the sessions of holders is
    /// marked with its number.
    fn begin_pass_of_holders_members(&self) {
        if let Ok(mut known) = self.holders_members.lock() {
            known.pass = known.pass.wrapping_add(1);
        }
    }

    /// A pass has read the wakes that are owed: what is remembered of a
    /// wake it did not resolve goes. Such a wake is owed no more, or the
    /// pass could not read it; one that is owed still is asked for again.
    fn end_pass_of_holders_members(&self) {
        if let Ok(mut known) = self.holders_members.lock() {
            let pass = known.pass;
            known
                .by_wake
                .retain(|_, (resolved_in, _)| *resolved_in == pass);
        }
    }

    /// The member remembered for the holder's session of the wake
    /// `wake_key`, marked as resolved in the pass now running.
    fn remembered_holders_member(&self, wake_key: &str) -> Option<MobMemberScheduleIdentity> {
        let mut known = self.holders_members.lock().ok()?;
        let pass = known.pass;
        let (resolved_in, member) = known.by_wake.get_mut(wake_key)?;
        *resolved_in = pass;
        Some(member.clone())
    }

    /// Remember, for the pass now running, the member the stored record
    /// named for the holder's session of the wake `wake_key`.
    fn remember_holders_member(&self, wake_key: &str, member: &MobMemberScheduleIdentity) {
        if let Ok(mut known) = self.holders_members.lock() {
            let pass = known.pass;
            known
                .by_wake
                .insert(wake_key.to_string(), (pass, member.clone()));
        }
    }

    /// Tell the wait that no host this pass asked can find the owner of an
    /// owed wake, at the time the pass observes. The wait's machine decides:
    /// before the wait's deadline plus the fixed age the wake stays owed,
    /// for `reason`; from then on it ends, with a reason of its own, and is
    /// not undeliverable, because nothing says its owner ended.
    async fn report_owner_not_found(
        &self,
        owed: &WorkWaitOwedWake,
        reason: WorkWaitWakeOwedReason,
        detail: String,
        observed_at: DateTime<Utc>,
        pass: &mut WorkWaitDeliveryPass,
    ) {
        let wake = &owed.wake;
        match self
            .waits
            .record_wake_owner_not_found(
                &owed.realm_id,
                &owed.namespace,
                &wake.wait_id,
                wake.recipient.kind(),
                observed_at,
            )
            .await
        {
            Ok(WorkWaitWakeDeliveryOutcome::EndedOwnerNotFound) => {
                tracing::warn!(
                    wake_key = %wake.wake_key,
                    ?reason,
                    %detail,
                    "a workgraph wait wake ended: no host found its owner until the wait's deadline plus the fixed age had passed"
                );
                self.forget_owed(&wake.wake_key);
                pass.note_settled(owed);
                pass.ended_owner_not_found.push(wake.wake_key.clone());
            }
            Ok(WorkWaitWakeDeliveryOutcome::OwnerNotFoundTooEarly) => {
                // The wake ends at the first pass that asks at or after the
                // time it may end at: the wait's carrier is armed for it.
                pass.note_awaiting_the_age(owed);
                self.leave_owed(owed, reason, detail, pass);
            }
            // Another report ended the wake meanwhile: it is not owed.
            Ok(_) => {
                self.forget_owed(&wake.wake_key);
                pass.note_settled(owed);
            }
            Err(error) => {
                tracing::warn!(
                    wake_key = %wake.wake_key,
                    %error,
                    "the wait could not be told that no host finds the owner of its wake"
                );
                self.leave_owed(owed, reason, detail, pass);
            }
        }
    }

    /// Tell the wait that this host does not deliver an owed wake, at the
    /// time the pass observes. It is the one path of every way the host
    /// learns so: the session host stated it of the wake's session before a
    /// delivery was asked, or the delivery answered it; or this host wakes
    /// no member for the recipient, by its key, the wait's realm and the
    /// time, or by the mob host's answer that a holder's name names no
    /// member. `reason` is which of them, and stays the wake's reason
    /// while it is owed. The wait's machine decides: before the wait's
    /// deadline plus the fixed age the wake stays owed, and the wait's
    /// carrier is armed for that time; from then on it ends as
    /// undeliverable, which is its cause: nothing says that no host finds
    /// its owner. The ways differ in one thing, and not here: a wake whose
    /// delivery answered so is asked for again after the host's pause,
    /// while every other is asked of nobody before that time. Answers
    /// whether the wake is still owed after the report.
    async fn report_never_delivered_here(
        &self,
        owed: &WorkWaitOwedWake,
        reason: WorkWaitWakeOwedReason,
        detail: String,
        observed_at: DateTime<Utc>,
        pass: &mut WorkWaitDeliveryPass,
    ) -> bool {
        let wake = &owed.wake;
        match self
            .waits
            .record_wake_never_delivered_here(
                &owed.realm_id,
                &owed.namespace,
                &wake.wait_id,
                wake.recipient.kind(),
                observed_at,
            )
            .await
        {
            Ok(WorkWaitWakeDeliveryOutcome::EndedUndeliverable) => {
                tracing::warn!(
                    wake_key = %wake.wake_key,
                    ?reason,
                    %detail,
                    "a workgraph wait wake ended as undeliverable: this host never delivers it, and the wait's deadline plus the fixed age had passed"
                );
                self.forget_owed(&wake.wake_key);
                pass.note_settled(owed);
                pass.ended_undeliverable.push(wake.wake_key.clone());
                false
            }
            Ok(WorkWaitWakeDeliveryOutcome::NeverDeliveredHereTooEarly) => {
                // The wake ends at the first pass that asks at or after the
                // time it may end at: the wait's carrier is armed for it.
                pass.note_awaiting_the_age(owed);
                self.leave_owed(owed, reason, detail, pass);
                true
            }
            // Another report ended the wake meanwhile: it is not owed.
            Ok(_) => {
                self.forget_owed(&wake.wake_key);
                pass.note_settled(owed);
                false
            }
            Err(error) => {
                tracing::warn!(
                    wake_key = %wake.wake_key,
                    %error,
                    "the wait could not be told that this host never delivers its wake"
                );
                self.leave_owed(owed, reason, detail, pass);
                true
            }
        }
    }

    /// Deliver a wake to a session through the session host, under the
    /// wake's key. A delivery that answers that this host does not deliver
    /// the wake to the session leaves the wake owed for the reason a
    /// session the standing states so is owed for
    /// ([`WorkWaitWakeOwedReason::NeverDeliveredHere`]), so both take the
    /// one path from there: the wait is told and decides the wake's end.
    async fn deliver_to_session(
        &self,
        session_id: &SessionId,
        owed: &WorkWaitOwedWake,
        identity: &ScheduleDeliveryIdentity,
    ) -> WakeOutcome {
        let dispatch = match wake_dispatch(owed) {
            Ok(dispatch) => dispatch,
            Err(error) => return wake_not_written(&error),
        };
        match self
            .session_host
            .deliver_wake_prompt(session_id, identity, dispatch)
            .await
        {
            Ok(WakePromptDelivery::Admitted(_)) => WakeOutcome::Delivered {
                to: format!("session {session_id}"),
            },
            // Asked, the delivery answers that this host does not deliver
            // the wake to the session. Nothing was admitted; the delivery is
            // asked again after the host's pause while the wake is owed.
            Ok(WakePromptDelivery::NeverDeliveredHere { detail }) => {
                WakeOutcome::owed(WorkWaitWakeOwedReason::NeverDeliveredHere, detail)
            }
            // The session host says the target is not one it delivers to.
            Err(ScheduleDomainError::InvalidSchedule(detail)) => {
                WakeOutcome::owed(WorkWaitWakeOwedReason::RecipientRefused, detail)
            }
            // Anything else admitted nothing that this pass can prove: the
            // wake stays owed and the same key is delivered again.
            Err(error) => {
                WakeOutcome::owed(WorkWaitWakeOwedReason::NotWakeableNow, error.to_string())
            }
        }
    }

    /// Deliver a wake to a mob member as a scheduled prompt for the member's
    /// identity is delivered: through the mob host's identity delivery,
    /// inside the fired occurrence `carrier`, under the wake's key. The lane
    /// reaches the member's current session, loads or wakes what it must,
    /// and keeps one admission per key. The answer is read as the schedule
    /// driver reads a delivery, from the terminal of the dispatch
    /// ([`member_wake_outcome`]).
    ///
    /// Before the delivery the mob host is asked, for this delivery and for
    /// nothing else, whether it holds the member's mob
    /// ([`SurfaceScheduleMobHost::identity_holding`]). A host that states it
    /// does not hold the mob is not asked to deliver: the wake stays owed
    /// for the one reason of a member's wake that ages out. Any other
    /// answer, a host that cannot say included, asks the delivery exactly
    /// as if the question had not been put.
    ///
    /// On the stock mob host a delivery for a mob no record names is
    /// deferred: the wake is carried again, and the next occurrence asks the
    /// question first, by which time the delivery's own reads have completed
    /// what the host knows of its mobs (the mob host's test
    /// `a_wake_for_a_mob_no_record_names_ages_from_the_occurrence_after_the_delivery_read_the_stores`
    /// holds that). Only a mob host whose delivery answers that the identity
    /// is not its own, taking nothing for the member, is asked once more in
    /// the same occurrence: that is the shape of a wrapper, and of the
    /// trait's own default. One that then states it does not hold the mob
    /// leaves the wake owed for the reason that ages out, from this
    /// occurrence on, and one that still cannot say leaves it owed for a
    /// reason that never ages out. No session is resolved in the member's
    /// place, and neither reason's detail names the mob or the member: what
    /// a host states about a mob reaches no log line beside a name.
    async fn deliver_to_member(
        &self,
        carrier: &Occurrence,
        mob_id: &str,
        agent_identity: &str,
        owed: &WorkWaitOwedWake,
        identity: &ScheduleDeliveryIdentity,
    ) -> WakeOutcome {
        let binding = match member_wake_binding(mob_id, agent_identity, owed, WakeParty::AsRecorded)
        {
            Ok(binding) => binding,
            Err(error) => return wake_not_written(&error),
        };
        self.deliver_to_member_called(
            MemberWords::OfItsKey {
                mob_id,
                agent_identity,
            },
            carrier,
            binding,
            identity,
        )
        .await
    }

    /// The delivery of [`Self::deliver_to_member`] for the wake bound as
    /// `binding` ([`member_wake_binding`]), with the words the details of
    /// its answer name the member by ([`MemberWords`]): what the owner key
    /// itself says of a member named by its member owner key, with the mob
    /// host's words beside it, and for a member a name names fixed words
    /// alone, with nothing a host answered.
    async fn deliver_to_member_called(
        &self,
        words: MemberWords<'_>,
        carrier: &Occurrence,
        binding: IdentityTargetBinding,
        identity: &ScheduleDeliveryIdentity,
    ) -> WakeOutcome {
        let not_held = || {
            WakeOutcome::owed(
                WorkWaitWakeOwedReason::RecipientMobUnknown,
                "no mob host of this surface holds the member's mob",
            )
        };
        if self.mob_is_not_held(&binding).await {
            return not_held();
        }
        let not_now = |error: &ScheduleDomainError| {
            WakeOutcome::owed(
                WorkWaitWakeOwedReason::NotWakeableNow,
                words.with_the_mob_hosts(format!("{} could not be woken", words.member()), error),
            )
        };
        let dispatch = match self
            .mob_host
            .deliver_identity_target(carrier, identity, &binding)
            .await
        {
            Ok(Some(dispatch)) => dispatch,
            Ok(None) => {
                // A delivery's own reads can complete what a host knows of
                // its mobs: one that could not say before it is asked once
                // more, and its statement then stands for this occurrence.
                if self.mob_is_not_held(&binding).await {
                    return not_held();
                }
                return WakeOutcome::owed(
                    WorkWaitWakeOwedReason::RecipientMobUnanswered,
                    "the mob host took no delivery for the member's identity",
                );
            }
            // Deferred, or any other error: nothing this pass can prove was
            // admitted. The same key is delivered again.
            Err(error) => return not_now(&error),
        };
        // The lane's effect and its answer are the dispatch's completion: an
        // accepted receipt alone says neither.
        match dispatch.completion.await {
            Ok(terminal) => member_wake_outcome(words, terminal),
            Err(error) => not_now(&error),
        }
    }

    /// Deliver a wake to the mob member a member owner key names
    /// ([`Self::deliver_to_member`]). Where the wake is the one a wait owes
    /// the holder of its item, the mob's host is asked first, here, inside
    /// the fired occurrence `carrier` and for this delivery alone, which
    /// member the key's id names among the members it wakes as holders
    /// ([`SurfaceScheduleMobHost::member_keyed`]). A waiter named by such a
    /// key is not asked for.
    ///
    /// A member, and an answer that states nothing, which is the trait's
    /// own and also what an answer this build does not know is taken as:
    /// the wake is delivered by the key's own id, whatever id the answer
    /// names, and the delivery decides as before. No member: this host
    /// delivers the wake to nobody; the wait is told, and ends the wake at
    /// its age, as for a holder's name that names no member
    /// ([`Self::deliver_to_named_member`]). A mob host that cannot read the
    /// mob's membership now leaves the wake to be asked for again, as a
    /// member that cannot be woken now is.
    ///
    /// The id is what the claim wrote. It reaches the mob host of the key's
    /// own mob, which is the mob of the wait's realm
    /// ([`Self::resolve_recipient`]), and decides nothing but whether this
    /// wake is delivered. The details of the two answers that deliver
    /// nothing are fixed words that name neither the mob nor the id: what
    /// a host answers about an id reaches no log line beside it, and a
    /// member the host wakes nobody for reads as an id the mob never held.
    async fn deliver_to_keyed_member(
        &self,
        carrier: &Occurrence,
        mob_id: &str,
        agent_identity: &str,
        owed: &WorkWaitOwedWake,
        identity: &ScheduleDeliveryIdentity,
    ) -> WakeOutcome {
        if matches!(owed.wake.recipient, WorkWaitWakeRecipient::Owner { .. }) {
            match self.mob_host.member_keyed(mob_id, agent_identity).await {
                MobMemberNamed::NoMember => {
                    return WakeOutcome::owed(
                        WorkWaitWakeOwedReason::NoMemberWokenHere,
                        NO_HOLDER_UNDER_THE_KEY,
                    );
                }
                MobMemberNamed::NotNow => {
                    return WakeOutcome::owed(
                        WorkWaitWakeOwedReason::NotWakeableNow,
                        "the membership of the mob of the wait's realm cannot be read now",
                    );
                }
                // A member, or no statement: the delivery by the key
                // decides.
                _ => {}
            }
        }
        self.deliver_to_member(carrier, mob_id, agent_identity, owed, identity)
            .await
    }

    /// Deliver a wake to the mob member a holder's name names. The owner
    /// key holds a name and no mob: the mob is the one whose realm the wait
    /// is in, and that mob's host says which member the name names
    /// ([`SurfaceScheduleMobHost::member_named`]), here, inside the fired
    /// occurrence `carrier`, and for this delivery alone.
    ///
    /// One member: its wake is delivered by its id, exactly as the wake of
    /// a member named by its canonical owner key is
    /// ([`Self::deliver_to_member`]): the same binding, the same lane, the
    /// same key. What the wake says was judged for the key the claim wrote,
    /// as every wake's words are, and is judged here once more for the
    /// member's own member owner key: the member is told what both are
    /// given, and whether anything is said at all is the member's own
    /// standing, because it is the party that is told
    /// ([`Self::as_the_member_is_told`]). No member, or two: this host
    /// delivers the wake to nobody;
    /// the wait is told, and ends the wake at its age. A mob host that
    /// cannot read the mob's membership now leaves the wake to be asked for
    /// again, as a member that cannot be woken now is. One that states no
    /// fact about the name is asked whether it holds the mob, as for a
    /// member's delivery: where it states that it does not, the wake ages
    /// as a member's wake of such a mob does; where it cannot say, the wake
    /// stays owed and does not age.
    ///
    /// The name is what an agent wrote. It reaches the mob host of one mob,
    /// the mob of the wait's realm, and decides nothing but which member of
    /// that mob is asked to take this wake. No detail names the mob, the
    /// name or the member it names: what a host answers about a name
    /// reaches no log line beside it.
    async fn deliver_to_named_member(
        &self,
        carrier: &Occurrence,
        mob_id: &str,
        name: &str,
        owed: &WorkWaitOwedWake,
        identity: &ScheduleDeliveryIdentity,
    ) -> WakeOutcome {
        match self.mob_host.member_named(mob_id, name).await {
            MobMemberNamed::Member { member_id } => {
                // The wake was judged for the key the claim wrote. It is
                // judged once more as the member that key names, by its
                // member owner key, as that member's own tool calls are
                // bound: the wake tells the member what both are given, so
                // nothing its own reads would not show it.
                let Ok(member_key) = WorkOwnerKey::mob_agent(mob_id, &member_id) else {
                    return WakeOutcome::owed(
                        WorkWaitWakeOwedReason::RecipientMobUnanswered,
                        "the mob host named a member that no member owner key names",
                    );
                };
                // The member the name names is the party that is told, so
                // what the host gives the member decides whether anything
                // is said; the name routes and nothing more
                // ([`Self::as_the_member_is_told`]).
                let Some((told, party)) = self.as_the_member_is_told(owed, &member_key).await
                else {
                    return WakeOutcome::owed(
                        WorkWaitWakeOwedReason::HolderNotGivenItem,
                        HOLDER_NOT_GIVEN_ITEM_DETAIL,
                    );
                };
                let binding = match member_wake_binding(mob_id, &member_id, &told, party) {
                    Ok(binding) => binding,
                    Err(error) => return wake_not_written(&error),
                };
                self.deliver_to_member_called(
                    MemberWords::OfTheHoldersName,
                    carrier,
                    binding,
                    identity,
                )
                .await
            }
            MobMemberNamed::NoMember => WakeOutcome::owed(
                WorkWaitWakeOwedReason::NoMemberWokenHere,
                "the mob of the wait's realm holds no one member under the holder's name",
            ),
            MobMemberNamed::NotNow => WakeOutcome::owed(
                WorkWaitWakeOwedReason::NotWakeableNow,
                "the membership of the mob of the wait's realm cannot be read now",
            ),
            // No fact about the name, which an answer this build does not
            // know states none of either: the mob host is asked whether it
            // holds the mob, as for a member's delivery. No member is known
            // whom the name would name, so nobody has been judged, and the
            // question carries nothing of the wake
            // ([`member_question_binding`]).
            _ => {
                let not_held = self
                    .mob_is_not_held(&member_question_binding(mob_id, name))
                    .await;
                if not_held {
                    WakeOutcome::owed(
                        WorkWaitWakeOwedReason::RecipientMobUnknown,
                        "no mob host of this surface holds the mob of the wait's realm",
                    )
                } else {
                    WakeOutcome::owed(
                        WorkWaitWakeOwedReason::RecipientMobUnanswered,
                        "the mob host states no member for the holder's name",
                    )
                }
            }
        }
    }

    /// Deliver a wake to the mob member whose session a holder's session
    /// owner key names. The session host's record of that session names the
    /// member and its mob ([`Self::resolve_recipient`]), which is the mob of
    /// the wait's realm, and the wake goes the way of a holder named by its
    /// member owner key ([`Self::deliver_to_keyed_member`]): the mob's host
    /// is asked first, here, inside the fired occurrence `carrier` and for
    /// this delivery alone, which member it wakes as a holder under the
    /// member's id ([`SurfaceScheduleMobHost::member_keyed`]).
    ///
    /// A member, and an answer that states nothing: the wake is delivered
    /// to the member by that id, through the mob host's identity delivery,
    /// which reaches the member's current session, whichever session the
    /// claim named. As for a holder named by its name, the wake is judged
    /// once more for the member's own member owner key
    /// ([`WorkWaitHost::owed_wake_as_also_given_to`]): the member is told
    /// what the key the claim wrote and the member are both given. No
    /// member: this host delivers the wake to nobody; the wait is told, and
    /// ends the wake at its age. A mob host that cannot read the mob's
    /// membership now leaves the wake to be asked for again.
    ///
    /// The member is the party that is told, so whether anything is said is
    /// the member's own standing, as for the member a holder's name names
    /// ([`Self::as_the_member_is_told`]): a member that is not given the
    /// item, or whose standing cannot be decided, is told nothing, whatever
    /// the key of its session is given. It is judged before its mob's host
    /// is asked anything: the session host's record named the member, so a
    /// mob host is asked nothing for a member that is told nothing, as for
    /// a holder named by its member owner key.
    ///
    /// The session host is asked to deliver nothing to the session the
    /// claim names. The claim wrote a session id and nothing of a member:
    /// which member that session is comes from a host's record, so no
    /// detail names the mob or the member, as for the member a holder's
    /// name names, and the words of the answer that wakes nobody are the
    /// ones a member owner key is answered with.
    async fn deliver_to_the_member_of_the_holders_session(
        &self,
        carrier: &Occurrence,
        mob_id: &str,
        member_id: &str,
        owed: &WorkWaitOwedWake,
        identity: &ScheduleDeliveryIdentity,
    ) -> WakeOutcome {
        let Ok(member_key) = WorkOwnerKey::mob_agent(mob_id, member_id) else {
            return WakeOutcome::owed(
                WorkWaitWakeOwedReason::RecipientMobUnanswered,
                "the record of the holder's session names a member that no member owner key names",
            );
        };
        let Some((told, party)) = self.as_the_member_is_told(owed, &member_key).await else {
            return WakeOutcome::owed(
                WorkWaitWakeOwedReason::HolderNotGivenItem,
                HOLDER_NOT_GIVEN_ITEM_DETAIL,
            );
        };
        match self.mob_host.member_keyed(mob_id, member_id).await {
            MobMemberNamed::NoMember => {
                return WakeOutcome::owed(
                    WorkWaitWakeOwedReason::NoMemberWokenHere,
                    NO_HOLDER_UNDER_THE_KEY,
                );
            }
            MobMemberNamed::NotNow => {
                return WakeOutcome::owed(
                    WorkWaitWakeOwedReason::NotWakeableNow,
                    "the membership of the mob of the wait's realm cannot be read now",
                );
            }
            // A member, or no statement: the delivery to the member
            // decides.
            _ => {}
        }
        let binding = match member_wake_binding(mob_id, member_id, &told, party) {
            Ok(binding) => binding,
            Err(error) => return wake_not_written(&error),
        };
        self.deliver_to_member_called(MemberWords::ByTheHoldersSession, carrier, binding, identity)
            .await
    }

    /// What a mob member is told of a holder's wake where the member is
    /// another party than the key the wait's record names: the member a
    /// holder's name names, and the member a holder's session is. Answers
    /// the wake as the member is told it and the party it is written for
    /// ([`WakeParty`]); `None` where the member is told nothing, and its
    /// mob host is then handed nothing.
    ///
    /// The wake was judged for the key the claim wrote, as every wake's
    /// words are, and is judged here once more for the member's own member
    /// owner key ([`WorkWaitHost::owed_wake_as_also_given_to`]), as the
    /// member's own tool calls are bound: the member is told what both are
    /// given. Whether anything is said is the member's own standing,
    /// because the member is the party that is told and the recorded key
    /// routes and nothing more. A key the host gives the item does not open
    /// it to a member that is not given it, and a key the host does not
    /// give the item does not silence a member that is: such a member is
    /// told the reduced form, as before
    /// ([`WorkWaitHost::owed_wake_item_is_given_to`] judges the member
    /// alone where the key's judgment withheld the item). The member is
    /// judged alone as well where a judgment withheld the wait's details
    /// and not the item, because a judgment that could not be decided reads
    /// the same: a member whose standing cannot be decided is told nothing.
    async fn as_the_member_is_told(
        &self,
        owed: &WorkWaitOwedWake,
        member_key: &WorkOwnerKey,
    ) -> Option<(WorkWaitOwedWake, WakeParty)> {
        let told = self
            .waits
            .owed_wake_as_also_given_to(owed, member_key)
            .await;
        let party = if holder_is_not_given_the_item(&told.wake) {
            if holder_is_not_given_the_item(&owed.wake)
                && self
                    .waits
                    .owed_wake_item_is_given_to(owed, member_key)
                    .await
            {
                // The recorded key is not given the item and the member is:
                // the member is told the reduced form, as before.
                WakeParty::GivenTheItem
            } else {
                // The member is not given the item, whatever the recorded
                // key is given, or the key is not and the member's own
                // standing cannot be decided, which is decided against it.
                return None;
            }
        } else if holder_is_withheld_the_details(&told.wake)
            && !self
                .waits
                .owed_wake_item_is_given_to(owed, member_key)
                .await
        {
            // A judgment withheld the wait's details and not the item. That
            // is the answer where the member is given the item and not
            // every audience of a checklist, and also where a judgment
            // could not be decided. The member is judged alone, and it is
            // not given the item or its standing cannot be decided here
            // either.
            return None;
        } else {
            // No judgment withheld the item, and where one withheld the
            // wait's details the member is given the item: the wake says
            // what both are given, as it always did.
            WakeParty::AsRecorded
        };
        Some((told, party))
    }

    /// What an earlier occurrence found for the wake of a holder its mob's
    /// host names no member for, where this occurrence leaves it at that:
    /// the mob host answered that the holder's name, or the id of its
    /// member owner key, names no member, and `occurrence` is no run of the
    /// wait's own timer or carrier. A name is a member's only while the
    /// wake may not end yet ([`Self::resolve_recipient`]), so for a name
    /// this is asked only before that time.
    ///
    /// Answering which member a name or a key names can load a mob that is
    /// stored and not loaded. One the mob does not hold a member for is
    /// therefore asked for again only by the wait's own schedules: its
    /// carrier, which a host that starts arms once and which is then armed
    /// for the time the wake may end at. Every fired occurrence of every
    /// other wait of the store would otherwise load the mob for the same
    /// answer. No other member's wake is set aside for that reason: it is
    /// the mob host's answer to one of those two questions alone.
    fn holder_left_as_found(
        &self,
        owed: &WorkWaitOwedWake,
        occurrence: &Occurrence,
    ) -> Option<SetAsideWake> {
        let aside = self.set_aside(&owed.wake.wake_key)?;
        (matches!(
            aside.reason,
            WorkWaitWakeOwedReason::NoMemberWokenHere | WorkWaitWakeOwedReason::HolderNotGivenItem
        ) && wait_of_its_own_run(occurrence).as_ref() != Some(&CarriedWait::of(owed)))
        .then_some(aside)
    }

    /// Whether the mob host states that it does not hold the mob of the
    /// member `binding` names. The one place the question is put: the
    /// answer goes to the member's delivery that asks and to nothing else.
    async fn mob_is_not_held(&self, binding: &IdentityTargetBinding) -> bool {
        matches!(
            self.mob_host.identity_holding(binding).await,
            MobIdentityHolding::NotHeldHere
        )
    }

    /// Keep, or drop, what a fired occurrence found for a member's wake that
    /// stays owed for a reason no later pass of this host changes by itself,
    /// with the time (`asked_at`) the occurrence's pass observed at.
    fn note_member_outcome(&self, wake_key: &str, outcome: &WakeOutcome, asked_at: DateTime<Utc>) {
        let Ok(mut set_aside) = self.set_aside.lock() else {
            return;
        };
        match outcome {
            WakeOutcome::Owed { reason, detail } if !reason.is_transient() => {
                set_aside.insert(
                    wake_key.to_string(),
                    SetAsideWake {
                        reason: *reason,
                        detail: detail.clone(),
                        asked_at,
                    },
                );
            }
            _ => {
                set_aside.remove(wake_key);
            }
        }
    }

    fn set_aside(&self, wake_key: &str) -> Option<SetAsideWake> {
        self.set_aside
            .lock()
            .ok()
            .and_then(|set_aside| set_aside.get(wake_key).cloned())
    }

    /// Where a wake goes, from the wake's typed recipient, the realm the
    /// wait is in and the time the pass observes at. No host is asked here
    /// which member a name names: that is asked at delivery, inside a fired
    /// occurrence.
    ///
    /// Two rules are decided here from the key's form, the realm and the
    /// time alone, with no roster read, so what can be read of the wake is
    /// the same for a member a mob holds and for a name nobody holds:
    ///
    /// - The holder's wake of a member named by its member owner key is
    ///   delivered only where the wait's realm is the realm of that member's
    ///   own mob. In the realm of another mob, and in a realm that is no
    ///   mob's, this host delivers it to nobody. A waiter named by such a
    ///   key is not judged by the realm.
    /// - A recipient named by an agent key that holds a name alone is a
    ///   possible member of the mob whose realm the wait is in, and of no
    ///   other, and only while the wait's deadline plus the fixed age has
    ///   not passed. From then on no host is asked whom the name names:
    ///   this host delivers the wake to nobody, as it does in a realm that
    ///   is no mob's.
    ///
    /// A third rule reads one record. A holder named by a session owner key
    /// is a mob member where the session host's own record of that session
    /// says the session is a member's
    /// ([`Self::member_of_the_holders_session`]): its wake is then that
    /// member's, under the first rule, and is delivered by the member's
    /// mob host and not to the session the key names. A session whose
    /// record names no member, and every waiter that is a session, is woken
    /// as a session.
    ///
    /// A fourth is decided from the wake's own judgment: a holder this host
    /// would tell as a session, or as a member named by its member owner
    /// key, and that is not given the item, is resolved to nobody
    /// ([`WorkWaitWakeOwedReason::HolderNotGivenItem`]): no session host is
    /// asked how the session stands and no mob host is asked about it. So
    /// is such a holder where it cannot be decided whether it is given the
    /// item ([`Self::holder_is_told_nothing`]). A holder that is told as
    /// another party than its key, the member a name alone names and the
    /// member a holder's session is, is not judged here: that member is,
    /// where its wake is delivered ([`Self::as_the_member_is_told`]).
    async fn resolve_recipient(
        &self,
        owed: &WorkWaitOwedWake,
        observed_at: DateTime<Utc>,
    ) -> RecipientResolution {
        let (owner_key, holds_the_item): (&WorkOwnerKey, bool) = match &owed.wake.recipient {
            WorkWaitWakeRecipient::Waiter {
                target: GoalAttentionTarget::Session { session_id },
            } => return self.resolve_session(session_id.clone(), owed).await,
            WorkWaitWakeRecipient::Waiter {
                target: GoalAttentionTarget::Owner { owner_key },
            } => (owner_key, false),
            WorkWaitWakeRecipient::Owner { owner_key } => (owner_key, true),
            // A form this build does not know is one this host delivers no
            // wake to, as before: the wait is told nothing of it.
            _ => {
                return RecipientResolution::owed(
                    WorkWaitWakeOwedReason::NotDeliveredByThisHost,
                    "this host does not know this form of recipient",
                );
            }
        };
        // A holder this host would tell by the key the record names, a
        // session or a member owner key, and that is not given the item, is
        // resolved to nobody: no session host is asked how the session
        // stands, no mob host is asked to deliver, and nothing is bound for
        // it. It is decided where the wake would go on to such a host, and
        // nowhere else: a holder this host wakes in no case keeps the answer
        // it had. A holder whose standing cannot be decided is resolved to
        // nobody as well ([`Self::holder_is_told_nothing`]).
        let not_given = || {
            RecipientResolution::owed(
                WorkWaitWakeOwedReason::HolderNotGivenItem,
                HOLDER_NOT_GIVEN_ITEM_DETAIL,
            )
        };
        if owner_key.kind == WorkOwnerKind::Session {
            let Ok(session_id) = SessionId::parse(&owner_key.id) else {
                return RecipientResolution::owed(
                    WorkWaitWakeOwedReason::RecipientNotFound,
                    "the session owner key does not hold a session id",
                );
            };
            // Which party a holder's session owner key names is read first,
            // from the session host's record of the session: a mob member,
            // or the session itself. Only the session is judged here.
            if holds_the_item {
                match self.member_of_the_holders_session(&session_id, owed).await {
                    // The holder is that member: the rule of a member owner
                    // key decides where it is woken, and its mob's host
                    // whether. The session the key names is asked for
                    // nothing more. The member is the party that is told,
                    // and is judged where its wake is delivered
                    // ([`Self::deliver_to_the_member_of_the_holders_session`]).
                    Ok(Some(member)) => {
                        if meerkat_core::mob_id_of_realm(&owed.realm_id)
                            != Some(member.mob_id.as_str())
                        {
                            return RecipientResolution::owed(
                                WorkWaitWakeOwedReason::NoMemberWokenHere,
                                "this host delivers the wake of a holder that is a member's session only in the realm of that member's mob",
                            );
                        }
                        return RecipientResolution::Member {
                            mob_id: member.mob_id,
                            member: MemberRef::OfItsSession(member.member),
                        };
                    }
                    // No member's session, as far as the record says: a
                    // session, woken as one.
                    Ok(None) => {}
                    // While the record cannot be read no member is woken,
                    // and the session is not woken in a member's place.
                    // What the session host states of the session itself
                    // stands as before: one that has ended, one this host
                    // never delivers to and one it cannot find are answered
                    // as they were. Where the session would be woken, fixed
                    // words are kept of it and nothing of the error. Which
                    // party would be told is not known here, so nobody is
                    // judged, nobody is told anything, and the probe that
                    // asks how the session stands carries nothing of the
                    // wake ([`question_action`]).
                    Err(_) => {
                        return match self
                            .session_as_it_stands(session_id, question_action())
                            .await
                        {
                            RecipientResolution::Session(_) => RecipientResolution::owed(
                                WorkWaitWakeOwedReason::NotWakeableNow,
                                HOLDERS_SESSION_RECORD_CANNOT_BE_READ,
                            ),
                            stated => stated,
                        };
                    }
                }
            }
            // A session, told as one: the key the record names is the party
            // that is told.
            if self.holder_is_told_nothing(owed, owner_key).await {
                return not_given();
            }
            return self.resolve_session(session_id, owed).await;
        }
        if let Some(member) = owner_key.as_mob_agent() {
            // The rule attention targets follow: a member's realm is the
            // realm of its mob. The key and the realm decide; no host is
            // asked whether the mob holds the member.
            if holds_the_item
                && meerkat_core::mob_id_of_realm(&owed.realm_id) != Some(member.mob_id)
            {
                return RecipientResolution::owed(
                    WorkWaitWakeOwedReason::NoMemberWokenHere,
                    "this host delivers the wake of a holder named by a member owner key only in the realm of that member's mob",
                );
            }
            if self.holder_is_told_nothing(owed, owner_key).await {
                return not_given();
            }
            return RecipientResolution::Member {
                mob_id: member.mob_id.to_string(),
                member: MemberRef::Id(member.agent_identity.to_string()),
            };
        }
        if owner_key.kind == WorkOwnerKind::Agent {
            // An agent key that holds a name alone names no mob. The
            // members of a mob write to the WorkGraph realm of their mob
            // and to no other, so in such a realm the key names a possible
            // member of that mob, and in any other realm it names nobody
            // this host can wake. What the name is given does not decide
            // whether its holder is woken: the member it names is the party
            // that is told, and is judged alone where the name is delivered
            // ([`Self::deliver_to_named_member`]).
            return match meerkat_core::mob_id_of_realm(&owed.realm_id) {
                Some(_) if past_the_owner_not_found_age(owed, observed_at) => {
                    RecipientResolution::owed(
                        WorkWaitWakeOwedReason::NoMemberWokenHere,
                        "this host names nobody by a name alone once the wait's deadline plus the fixed age has passed",
                    )
                }
                Some(mob_id) => RecipientResolution::Member {
                    mob_id: mob_id.to_string(),
                    member: MemberRef::Name(owner_key.id.clone()),
                },
                None => RecipientResolution::owed(
                    WorkWaitWakeOwedReason::NoMemberWokenHere,
                    "this host delivers no wake to an agent named by a name alone in a realm that is no mob's",
                ),
            };
        }
        // An owner of kind principal, label or mob: this host delivers no
        // wake to it, as before. Its wake stays owed, and listed as owed.
        RecipientResolution::owed(
            WorkWaitWakeOwedReason::NotDeliveredByThisHost,
            format!(
                "this host delivers no wake to an owner of kind {}",
                owner_key.kind.as_str()
            ),
        )
    }

    /// Which mob member the session `session_id`, named by a holder's
    /// session owner key, is the session of, as the session host's own
    /// record of the session says: the recovery a schedule's session target
    /// has ([`SurfaceScheduleSessionHost::recover_session_target_identity`]),
    /// asked as it is asked for a schedule's resumable session. `None`
    /// where the record names no member, where it names an identity that is
    /// no mob member's, and for a session host that states nothing, which
    /// is the trait's own answer. The key holds what a claim wrote; what
    /// decides is the stored record, never the key.
    ///
    /// The record is read once for a wake while the wake is owed: a member
    /// it named is remembered for the wake's key until the wake ends
    /// ([`HoldersMembers`]). That it names no member, and that it could not
    /// be read, is remembered by nobody and asked again at the next pass.
    ///
    /// The question carries nothing of the wake. It is asked before anybody
    /// is judged, because its answer says which party would be told, and a
    /// session target has an action: the action of this question is fixed
    /// words that name nothing ([`question_action`]). The answer's identity
    /// is all that is read back.
    async fn member_of_the_holders_session(
        &self,
        session_id: &SessionId,
        owed: &WorkWaitOwedWake,
    ) -> Result<Option<MobMemberScheduleIdentity>, ScheduleDomainError> {
        let wake_key = &owed.wake.wake_key;
        if let Some(member) = self.remembered_holders_member(wake_key) {
            return Ok(Some(member));
        }
        let named = SessionTargetBinding::ResumableSession {
            session_id: session_id.clone(),
            action: question_action(),
        };
        let member = self
            .session_host
            .recover_session_target_identity(&named)
            .await?
            .and_then(|identity| parse_mob_member_schedule_identity(identity.identity()));
        if let Some(member) = &member {
            self.remember_holders_member(wake_key, member);
        }
        Ok(member)
    }

    /// Whether the holder `owed` names is told nothing of the wake, where
    /// `told` is the key of the party this host would tell.
    ///
    /// The wake's own judgment decides where it withheld the item
    /// ([`holder_is_not_given_the_item`]). Where it withheld the wait's
    /// details and not the item ([`holder_is_withheld_the_details`]), the
    /// holder may be given the item, or its standing may not have been
    /// decidable when the wake was judged. `told` is then judged alone
    /// ([`WorkWaitHost::owed_wake_item_is_given_to`]), and what cannot be
    /// decided there either is decided against it: the wake stays owed and
    /// a later pass that can decide delivers it or leaves it. A waiter's
    /// wake is never asked about: the waiter named the item itself.
    async fn holder_is_told_nothing(&self, owed: &WorkWaitOwedWake, told: &WorkOwnerKey) -> bool {
        holder_is_not_given_the_item(&owed.wake)
            || (holder_is_withheld_the_details(&owed.wake)
                && !self.waits.owed_wake_item_is_given_to(owed, told).await)
    }

    /// Whether a session can be woken. A session the session host states is
    /// durably gone can never be: its wake ends. A session it states is
    /// present is woken as a scheduled prompt's target is, live or not. A
    /// session it states this host never delivers a wake to is asked for no
    /// delivery, and its wake is left owed for the wait to age. For
    /// any other session the host's probe is asked: one it cannot find, with
    /// no fact that it ended, stays owed. What is read here about this host
    /// alone (it never delivers, it cannot find) is acted on only after the
    /// schedule mandate gate passed the wake.
    ///
    /// The probe carries the wake's own action: this is asked for a session
    /// that would be told the wake, a waiter or a holder that was judged.
    async fn resolve_session(
        &self,
        session_id: SessionId,
        owed: &WorkWaitOwedWake,
    ) -> RecipientResolution {
        self.session_as_it_stands(session_id, wake_action(owed))
            .await
    }

    /// [`Self::resolve_session`] with the action its probe carries. A
    /// session target has an action, and a probe is asked with one: the
    /// wake's own for a session that would be told the wake, and fixed
    /// words that name nothing ([`question_action`]) where nobody has been
    /// judged yet.
    async fn session_as_it_stands(
        &self,
        session_id: SessionId,
        probe_action: ScheduledSessionAction,
    ) -> RecipientResolution {
        match self.session_host.wake_session_standing(&session_id).await {
            Ok(WakeSessionStanding::Ended { detail }) => {
                return RecipientResolution::Gone { detail };
            }
            Ok(WakeSessionStanding::Present) => return RecipientResolution::Session(session_id),
            // A typed fact of the session host about its own record: no
            // delivery is asked of it, and where the gate passes the wake
            // the wait is told.
            Ok(WakeSessionStanding::NeverDeliveredHere { detail }) => {
                return RecipientResolution::owed(
                    WorkWaitWakeOwedReason::NeverDeliveredHere,
                    detail,
                );
            }
            Ok(WakeSessionStanding::Unclassified) => {}
            Err(error) => {
                return RecipientResolution::owed(
                    WorkWaitWakeOwedReason::NotWakeableNow,
                    format!("session {session_id} could not be read: {error}"),
                );
            }
        }
        let probe = SessionTargetBinding::ExactSession {
            session_id: session_id.clone(),
            action: probe_action,
        };
        match self.session_host.probe_session_target(&probe).await {
            Ok(TargetProbeOutcome::Missing { detail }) => RecipientResolution::owed(
                WorkWaitWakeOwedReason::RecipientNotFound,
                detail.unwrap_or_else(|| format!("session not found: {session_id}")),
            ),
            Ok(_) => RecipientResolution::Session(session_id),
            Err(error) => RecipientResolution::owed(
                WorkWaitWakeOwedReason::NotWakeableNow,
                format!("session {session_id} could not be read: {error}"),
            ),
        }
    }
}

/// A wake whose turn could not be written stays owed and is not delivered
/// again by itself.
fn wake_not_written(error: &ScheduleDomainError) -> WakeOutcome {
    WakeOutcome::owed(
        WorkWaitWakeOwedReason::RecipientRefused,
        format!("the wake could not be written: {error}"),
    )
}

/// The words of a wake's prompt: which item, or the checklist of which
/// item, the wait was on, that the wait ended and why. Why is read from the
/// wake's typed reason together with what the wait waited for and over
/// what: the condition was met, the item itself closed first, or the
/// deadline passed. "The item closed" is said only of a wait for the close
/// of the item itself; a wait whose item closed first is told what did not
/// come before that close.
///
/// The words state no evidence count, no number of entries and no entry:
/// they name the wait's item, and a wait for evidence or on a checklist is
/// told to read it.
///
/// A deadline's words are in the past tense. A wake is delivered after
/// the deadline, sometimes long after, and nothing reads the item again
/// when it is: the words say how the item stood when the deadline passed
/// (still open then, held then under the name of the owner that is told),
/// not how it stands when they are read. The owner's words say under whose
/// name the item was held, not who held it: the claim names its holder,
/// and a member seated under that name after the deadline is told what is
/// true of it too.
fn wake_prompt(owed: &WorkWaitOwedWake) -> String {
    wake_prompt_for(owed, WakeParty::AsRecorded)
}

/// [`wake_prompt`] for the party the wake is written for ([`WakeParty`]).
fn wake_prompt_for(owed: &WorkWaitOwedWake, party: WakeParty) -> String {
    let wake = &owed.wake;
    // A holder that is not given the item is told nothing of it: no id, and
    // no word that an item is held under its name. This host delivers such
    // a wake to nobody ([`WorkWaitWakeOwedReason::HolderNotGivenItem`]);
    // these are the words a host that delivers it all the same would hand
    // on, and they name nothing. A member the host found given the item,
    // where the key the wait's record names is not, is told the reduced
    // form below.
    if tells_nothing_of_the_item(wake, party) {
        return WORDS_THAT_NAME_NOTHING.to_string();
    }
    // Both reduced forms omit the cause. The item itself can be readable
    // even when checklist facts are not, so make no claim about item access.
    if wake.reason.withholds_cause() {
        let whose = match wake.recipient.kind() {
            WorkWaitWakeRecipientKind::Owner => "A",
            _ => "Your",
        };
        return format!("{whose} wait on work item {} ended.", wake.item_id);
    }
    let ended = match (wake.reason, owed.until, owed.on) {
        (WorkWaitWakeReason::ConditionMet, WorkWaitCondition::Closed, WorkWaitOn::Item) => {
            "the item closed"
        }
        (WorkWaitWakeReason::ConditionMet, WorkWaitCondition::Closed, WorkWaitOn::Checklist) => {
            "the checklist is complete"
        }
        (WorkWaitWakeReason::ConditionMet, WorkWaitCondition::Evidence, WorkWaitOn::Item) => {
            "new evidence was added to the item"
        }
        (WorkWaitWakeReason::ConditionMet, WorkWaitCondition::Evidence, WorkWaitOn::Checklist) => {
            "an entry gained evidence"
        }
        (WorkWaitWakeReason::ItemClosedFirst, WorkWaitCondition::Evidence, WorkWaitOn::Item) => {
            "no new evidence was added before the item was closed"
        }
        (WorkWaitWakeReason::ItemClosedFirst, WorkWaitCondition::Closed, WorkWaitOn::Checklist) => {
            "the item itself was closed before the checklist was complete"
        }
        (
            WorkWaitWakeReason::ItemClosedFirst,
            WorkWaitCondition::Evidence,
            WorkWaitOn::Checklist,
        ) => "no entry gained evidence before the item itself was closed",
        (WorkWaitWakeReason::DeadlinePassed, WorkWaitCondition::Closed, WorkWaitOn::Item) => {
            "its deadline passed and the item was still open then"
        }
        (WorkWaitWakeReason::DeadlinePassed, WorkWaitCondition::Closed, WorkWaitOn::Checklist) => {
            "its deadline passed and the checklist was not complete then"
        }
        (WorkWaitWakeReason::DeadlinePassed, WorkWaitCondition::Evidence, WorkWaitOn::Item) => {
            "its deadline passed and the item had no new evidence then"
        }
        (
            WorkWaitWakeReason::DeadlinePassed,
            WorkWaitCondition::Evidence,
            WorkWaitOn::Checklist,
        ) => "its deadline passed and no entry had gained evidence then",
        // A reason, condition or subject this build does not know, and a
        // close-first wake of a wait for the close of the item itself,
        // which no wait owes.
        _ => "the wait ended",
    };
    let subject = match owed.on {
        WorkWaitOn::Checklist => format!("the checklist of work item {}", wake.item_id),
        _ => format!("work item {}", wake.item_id),
    };
    let read_the_item = match (owed.until, owed.on) {
        (WorkWaitCondition::Closed, WorkWaitOn::Item) => "",
        _ => READ_THE_ITEM,
    };
    match wake.recipient.kind() {
        WorkWaitWakeRecipientKind::Owner => {
            format!(
                "A wait on {subject}, which was held under your name then, ended: {ended}.{read_the_item}"
            )
        }
        _ => format!("Your wait on {subject} ended: {ended}.{read_the_item}"),
    }
}

/// What the prompt of a wait for evidence, and of a wait on a checklist,
/// ends with: the words say what ended the wait and not what the item now
/// holds.
const READ_THE_ITEM: &str = " Read the item before you act on it.";

/// Words of a wake that name nothing: neither the wait nor its item, and
/// not that an item is held under anybody's name. They are what is written
/// of the wake of a holder that is not given the item
/// ([`wake_prompt_for`]), and the action of a question this host asks
/// before anybody is judged ([`question_action`]).
const WORDS_THAT_NAME_NOTHING: &str = "A wait on a work item ended.";

fn wake_action(owed: &WorkWaitOwedWake) -> ScheduledSessionAction {
    ScheduledSessionAction::Prompt {
        prompt: ContentInput::Text(wake_prompt(owed)),
        system_prompt: None,
        render_metadata: None,
        skill_refs: Vec::new(),
        additional_instructions: Vec::new(),
    }
}

/// The action of a question this host asks before the party that would be
/// told has been judged. There are three: a session host is asked whose
/// member's session a holder's session is and, while that cannot be read,
/// how the session stands; a mob host that states no fact about a holder's
/// name is asked whether it holds the mob. The request of each is a
/// session target or an identity target, which has an action. No such
/// question delivers anything and no answer reads the action back, so it
/// is fixed words that name nothing, whatever the wake says.
fn question_action() -> ScheduledSessionAction {
    ScheduledSessionAction::Prompt {
        prompt: ContentInput::Text(WORDS_THAT_NAME_NOTHING.to_string()),
        system_prompt: None,
        render_metadata: None,
        skill_refs: Vec::new(),
        additional_instructions: Vec::new(),
    }
}

/// The identity target of the question whether a mob host holds the mob of
/// a member, asked before anybody has been judged: the member's stable
/// identity key, as a member's wake is bound ([`member_wake_binding`]),
/// with the action of a question ([`question_action`]) in the place of the
/// wake's words and facts.
fn member_question_binding(mob_id: &str, agent_identity: &str) -> IdentityTargetBinding {
    IdentityTargetBinding::resumable(
        mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: mob_id.to_string(),
            role: String::new(),
            member: agent_identity.to_string(),
        }),
        question_action(),
    )
}

/// The identity target a member's wake is delivered to, as a scheduled
/// prompt for the member is bound: the member's stable identity key, and a
/// prompt of content only (the identity lanes take no system prompt, no
/// skill and no additional instruction). The wake's typed facts therefore
/// ride in the prompt, as its last line: the wake's words, then the same
/// line a session's wake carries as its request-only context. Two deliveries
/// of the same wake get the same binding while the judgment of its
/// recipient is the same; where the item's audience or the recipient's
/// membership changed between them, the later one is bound from the wake as
/// it is judged then. The delivery's identity is the wake key either way.
///
/// `party` is whom the wake is written for ([`WakeParty`]): the recipient
/// the wait's record names, or the member a holder's name names, or a
/// holder's session is, where the host found that member given the item.
fn member_wake_binding(
    mob_id: &str,
    agent_identity: &str,
    owed: &WorkWaitOwedWake,
    party: WakeParty,
) -> Result<IdentityTargetBinding, ScheduleDomainError> {
    let facts = work_wait_wake_turn_context_for(owed, party)?;
    Ok(IdentityTargetBinding::resumable(
        mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: mob_id.to_string(),
            role: String::new(),
            member: agent_identity.to_string(),
        }),
        ScheduledSessionAction::Prompt {
            prompt: ContentInput::Text(format!(
                "{}\n{}",
                wake_prompt_for(owed, party),
                facts.as_str()
            )),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    ))
}

/// What the terminal of a member's identity delivery says of its wake, read
/// as the schedule driver resolves an occurrence from a delivery's terminal:
/// a runtime completion outcome or a completed phase is an admitted
/// delivery; a failed phase carries the lane's reason. Only the reason a
/// lane gives for a target that is not there any more
/// ([`DeliveryFailureReason::TargetMissing`]) ends the wake. Every other
/// failure, and a terminal this host cannot classify, leaves it owed to be
/// delivered again under the same key. The lane's own words are written
/// only for a member named by its member owner key ([`MemberWords`]).
fn member_wake_outcome(words: MemberWords<'_>, terminal: DeliveryTerminal) -> WakeOutcome {
    let member = words.member();
    if terminal.runtime_completion_outcome.is_some() {
        return WakeOutcome::Delivered { to: member };
    }
    let detail = terminal.detail.unwrap_or_default();
    match (terminal.phase, terminal.delivery_failure_reason) {
        (OccurrencePhase::Completed, _) => WakeOutcome::Delivered { to: member },
        (OccurrencePhase::DeliveryFailed, Some(DeliveryFailureReason::TargetMissing)) => {
            WakeOutcome::Gone {
                detail: words.with_the_mob_hosts(
                    format!("the identity delivery of {member} found no target"),
                    detail,
                ),
            }
        }
        (OccurrencePhase::DeliveryFailed, reason) => WakeOutcome::owed(
            WorkWaitWakeOwedReason::NotWakeableNow,
            words.with_the_mob_hosts(
                format!("the identity delivery of {member} failed ({reason:?})"),
                detail,
            ),
        ),
        (phase, _) => WakeOutcome::owed(
            WorkWaitWakeOwedReason::NotWakeableNow,
            words.with_the_mob_hosts(
                format!("the identity delivery of {member} ended as {phase:?}"),
                detail,
            ),
        ),
    }
}

/// How the details of a member's delivery name the member, and whether they
/// carry what the mob host answered.
#[derive(Clone, Copy)]
enum MemberWords<'a> {
    /// A member named by its member owner key: the key's own mob and
    /// member, with the mob host's words beside them.
    OfItsKey {
        mob_id: &'a str,
        agent_identity: &'a str,
    },
    /// The member a holder's name names: fixed words alone. What a mob host
    /// answers about that member stands beside neither the mob nor a name
    /// in any detail or log line, so nothing a host answered is written.
    OfTheHoldersName,
    /// The member whose session a holder's session owner key names: fixed
    /// words alone, as for the member a holder's name names. Which member
    /// that session is comes from a host's record, and neither it nor what
    /// a mob host answers about it stands in any detail or log line.
    ByTheHoldersSession,
}

impl MemberWords<'_> {
    /// Whom the delivery is for.
    fn member(self) -> String {
        match self {
            Self::OfItsKey {
                mob_id,
                agent_identity,
            } => format!("member {mob_id}/{agent_identity}"),
            Self::OfTheHoldersName => "the member the holder's name names".to_string(),
            Self::ByTheHoldersSession => "the member the holder's session is".to_string(),
        }
    }

    /// `said`, followed by what the mob host answered where the member is
    /// named by its member owner key.
    fn with_the_mob_hosts(self, said: String, answered: impl std::fmt::Display) -> String {
        match self {
            Self::OfItsKey { .. } => format!("{said}: {answered}"),
            Self::OfTheHoldersName | Self::ByTheHoldersSession => said,
        }
    }
}

/// What is written of a holder's wake where the mob's host wakes no member
/// as a holder under the id its question was put for: the id a member owner
/// key holds, or the id of the member a session owner key's session is. One
/// text for both, which names neither the mob nor the id.
const NO_HOLDER_UNDER_THE_KEY: &str = "the mob of the wait's realm holds no member under the holder's key that its host wakes as a holder";

/// What is written of a holder's wake while the record of the holder's
/// session cannot be read and the session would be woken as a session
/// otherwise. Fixed words: what the session host answered is the error of a
/// read of a stored session, and nothing of it is kept or quoted.
const HOLDERS_SESSION_RECORD_CANNOT_BE_READ: &str =
    "the record of the holder's session cannot be read now";

/// The turn a wake is delivered as: the prompt, and the wake's typed facts
/// as the turn's request-only context.
fn wake_dispatch(owed: &WorkWaitOwedWake) -> Result<ScheduledPromptDispatch, ScheduleDomainError> {
    Ok(ScheduledPromptDispatch {
        prompt: ContentInput::Text(wake_prompt(owed)),
        transient_turn_context: Some(work_wait_wake_turn_context(owed)?),
        system_prompt: None,
        render_metadata: None,
        skill_refs: Vec::new(),
        additional_instructions: Vec::new(),
        materialized_session_id: None,
    })
}

/// The correlation id of a wake's delivery: the same for every delivery of
/// the same wake.
fn wake_correlation_id(wake_key: &str) -> String {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, wake_key.as_bytes()).to_string()
}

/// The longest pause before the host delivers again a wake that could not be
/// delivered yet: the growing pause stops here. Every redrive of a member's
/// wake revises the wait's carrier and fires one occurrence of it, which is
/// a stored row, so a recipient that stays unreachable for days costs one
/// row a quarter of an hour and not one a minute. It is this host's own
/// pace and not a contract: no caller may rely on its length.
const REDRIVE_PAUSE_CAP: Duration = Duration::from_mins(15);

/// The pause before the host delivers again a wake that could not be
/// delivered yet. It starts near the pace a schedule delivery is retried at
/// and doubles up to [`REDRIVE_PAUSE_CAP`].
pub(super) struct RedrivePause {
    first: Duration,
    cap: Duration,
    next: Duration,
}

impl RedrivePause {
    fn new() -> Self {
        if cfg!(test) {
            Self::between(Duration::from_millis(50), Duration::from_millis(400))
        } else {
            Self::of_a_host()
        }
    }

    /// The pause as a host takes it: one second, doubling up to the cap.
    pub(super) fn of_a_host() -> Self {
        Self::between(Duration::from_secs(1), REDRIVE_PAUSE_CAP)
    }

    fn between(first: Duration, cap: Duration) -> Self {
        Self {
            first,
            cap,
            next: first,
        }
    }

    /// The longest pause this host takes.
    fn longest() -> Duration {
        Self::new().cap
    }

    pub(super) fn take(&mut self) -> Duration {
        let pause = self.next;
        self.next = (self.next * 2).min(self.cap);
        pause
    }

    /// The pause the next [`Self::take`] answers.
    fn next(&self) -> Duration {
        self.next
    }

    pub(super) fn reset(&mut self) {
        self.next = self.first;
    }
}

/// The host's own task: the start-up pass, then a delivery pass for every
/// notice, and again after a pause while the last pass left something a
/// later pass may do. It sleeps while nothing is owed that it can deliver;
/// it never polls an idle store.
///
/// A wake whose delivery answered that this host does not deliver it is
/// such a thing while it is owed: the delivery is asked again after the
/// pause, which grows to its cap and stays there, until the delivery admits
/// the wake or the wake ends at its age. A wake the session host states it
/// never delivers, before any delivery is asked, causes no further pass.
///
/// The start-up pass observes the due waits, and so does every pass after
/// one that could not: a pass of this task or a run of a reserved runnable
/// that could not read the list of due waits, or whose observation of a
/// wait failed. A timer has one run, so without this a wait whose timer's
/// run failed would wait for another wait's schedule or the next start. A
/// wait whose row the store cannot read is no such failure: no pass mends
/// it, and it is reported and left. An observation that fails every time is
/// asked again at every pause, which grows to its cap and stays there.
///
/// Its passes hold no fired occurrence, so a member's wake waits for the
/// carrier of its wait, which they arm. After a fired occurrence could not
/// deliver a member's wake, the wait's carrier is armed again in place, due
/// after a pause of the same growing length a session's wake is delivered
/// again after. They are also the passes that delete a carrier whose wait
/// owes no wake any more: a carrier's own run never does, and tells this
/// task when it has ended.
async fn run_wait_host(host: Arc<WorkGraphWaitHost>, mut shutdown: watch::Receiver<bool>) {
    let mut pause = RedrivePause::new();
    // Until the due waits were read once, each pass observes them first:
    // a wait whose timer was lost is reached here. So does each pass after
    // one that left a due wait to observe again, this task's own or a
    // reserved run's, until a pass reads the list and observes without
    // such a failure. A pass that leaves one asks for a redrive, so the
    // next comes after the growing pause: a store that cannot be read is
    // asked at that pace and no faster.
    let mut observe_due = true;
    loop {
        let carrier = PassCarrier::Arm {
            redrive_pause: pause.next(),
        };
        let observe = host
            .observe_due_again
            .swap(false, std::sync::atomic::Ordering::SeqCst)
            || observe_due;
        let pass = tokio::select! {
            biased;
            () = wait_for_worker_shutdown(&mut shutdown) => return,
            pass = async {
                if observe {
                    host.observe_and_deliver_with(host.now(), carrier).await
                } else {
                    let _one_pass = host.pass.lock().await;
                    host.deliver_owed_with(carrier, host.now()).await
                }
            } => pass,
        };
        observe_due = observe && pass.due_waits_to_observe_again();
        let redrive_after = if pass.owes_a_redrive() {
            Some(pause.take())
        } else {
            if pass.carriers_redriven > 0 {
                // The carriers armed again are due after this pause; the
                // next one is longer.
                pause.take();
            } else if pass.awaiting_carrier == 0 {
                pause.reset();
            }
            // A carrier is armed: its occurrence delivers, and the pause
            // keeps its length until the members' wakes are delivered.
            None
        };
        tokio::select! {
            biased;
            () = wait_for_worker_shutdown(&mut shutdown) => return,
            () = host.notice.notified() => {}
            () = optional_schedule_host_sleep(redrive_after) => {}
        }
    }
}

/// A wait host that serves: its timer sits in the store's slot and its task
/// runs. Held by the schedule host's handle.
pub(super) struct RunningWorkGraphWaits {
    slot: WorkWaitTimerSlot,
    timer: Arc<dyn WorkWaitTimer>,
    join: Option<JoinHandle<()>>,
}

impl RunningWorkGraphWaits {
    /// Take the timer back from the store, unless a host that started later
    /// has installed its own. From now on no wait is opened through a tool
    /// over this store until a host lends a timer again.
    pub(super) fn take_timer_back(&self) {
        self.slot.clear_if(&self.timer);
    }

    /// Wait until the task has ended; the schedule host's shutdown signal
    /// ends it.
    pub(super) async fn ended(&mut self) {
        if let Some(join) = self.join.take()
            && let Err(error) = join.await
        {
            tracing::error!(%error, "workgraph wait host task terminated");
        }
    }
}

/// What a pass does with a wake it leaves owed, for every reason one is
/// left owed for.
#[cfg(test)]
mod owed_wake_routing_rows {
    use super::OwedWakeRoute::{Leave, TellNeverDeliveredHere, TellOwnerNotFound};
    use super::{OwedWakeRoute, WorkWaitWakeOwedReason as Reason};

    /// Every reason a wake is left owed for, with what a pass does with the
    /// wake where a host answered for its recipient in that pass, what it
    /// does where the wake is left as an earlier occurrence found it, and
    /// whether a member's wake set aside for the reason ends at the age.
    const ROUTES: [(Reason, OwedWakeRoute, OwedWakeRoute, bool); 13] = [
        (Reason::NotDeliveredByThisHost, Leave, Leave, false),
        (
            Reason::NoMemberWokenHere,
            TellNeverDeliveredHere,
            Leave,
            true,
        ),
        (
            Reason::HolderNotGivenItem,
            TellNeverDeliveredHere,
            Leave,
            true,
        ),
        (
            Reason::NeverDeliveredHere,
            TellNeverDeliveredHere,
            TellNeverDeliveredHere,
            false,
        ),
        (Reason::RecipientNotFound, TellOwnerNotFound, Leave, true),
        (Reason::RecipientMobUnknown, TellOwnerNotFound, Leave, true),
        (Reason::RecipientMobUnanswered, Leave, Leave, false),
        (Reason::RecipientRefused, Leave, Leave, false),
        (Reason::AwaitsCarrier, Leave, Leave, false),
        (Reason::CarrierPaused, Leave, Leave, false),
        (Reason::ScheduleMandateRefused, Leave, Leave, false),
        (Reason::NotWakeableNow, Leave, Leave, false),
        (Reason::DeliveryNotRecorded, Leave, Leave, false),
    ];

    /// A wait is told of a wake only for a reason that ages, and only by a
    /// pass in which a host answered for the recipient. Every other wake is
    /// left owed and its wait is told nothing.
    #[test]
    fn a_wait_is_told_of_an_owed_wake_only_for_the_reasons_that_age() {
        for (reason, answered, left_as_found, ends_at_the_age) in ROUTES {
            assert_eq!(reason.route(true), answered, "{reason:?}, answered now");
            assert_eq!(
                reason.route(false),
                left_as_found,
                "{reason:?}, left as it was found"
            );
            assert_eq!(reason.ends_at_the_age(), ends_at_the_age, "{reason:?}");
        }
    }

    /// A recipient of a kind this host delivers no wake to (an owner of
    /// kind principal, label or mob, and a form this build does not know)
    /// is left as it is: its wake is told to no wait, in no pass, so it
    /// never ends and stays listed as owed; it is not asked for again after
    /// a pause, and no carrier is armed for an age.
    #[test]
    fn a_recipient_of_a_kind_this_host_delivers_no_wake_to_is_neither_told_nor_ended() {
        let no_wake = Reason::NotDeliveredByThisHost;
        assert_eq!(no_wake.route(true), Leave);
        assert_eq!(no_wake.route(false), Leave);
        assert!(!no_wake.ends_at_the_age() && !no_wake.owner_is_not_found());
        assert!(!no_wake.is_transient());
    }

    /// A stopped mob, and a mob whose membership cannot be read, is no
    /// statement that a holder's name names nobody: such a wake is asked for
    /// again after a pause and its wait is told nothing.
    #[test]
    fn a_holder_whose_mob_cannot_be_read_now_is_asked_for_again_and_never_told() {
        let not_now = Reason::NotWakeableNow;
        assert!(not_now.is_transient());
        assert_eq!(not_now.route(true), Leave);
        assert!(!not_now.ends_at_the_age());
    }
}

/// The words of a wake's prompt for each wait and each way it ends, read
/// from the wakes a store owes.
#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod wake_prompt_rows {
    use std::sync::Arc;

    use chrono::{Duration, Utc};
    use meerkat_workgraph::{
        AddEvidenceRequest, ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest,
        LinkWorkItemsRequest, MemoryWorkGraphStore, ObserveWaitDeadlineRequest,
        OpenWorkWaitRequest, WorkGraphService, WorkGraphStore, WorkItem, WorkNamespace, WorkStatus,
        WorkWait, WorkWaitHost, WorkWaitWakeRecipientKind,
    };
    use serde_json::json;

    use super::{READ_THE_ITEM, wake_prompt, work_wait_wake_turn_context};

    struct Rows {
        store: Arc<dyn WorkGraphStore>,
        service: WorkGraphService,
    }

    impl Rows {
        fn new() -> Self {
            let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
            let service = WorkGraphService::with_scope(
                Arc::clone(&store),
                "prompt-realm",
                WorkNamespace::default(),
            );
            Self { store, service }
        }

        async fn current(&self, item: &WorkItem) -> WorkItem {
            self.service
                .get(None, None, item.id.clone())
                .await
                .expect("read the item")
        }

        /// A new item that `owning-worker` holds.
        async fn held_item(&self, title: &str) -> WorkItem {
            let request: CreateWorkItemRequest =
                serde_json::from_value(json!({ "title": title })).expect("create request");
            let item = self.service.create(request).await.expect("create the item");
            let claim: ClaimWorkItemRequest = serde_json::from_value(json!({
                "id": item.id,
                "expected_revision": item.revision,
                "owner": { "key": { "kind": "label", "id": "owning-worker" } },
            }))
            .expect("claim request");
            self.service.claim(claim).await.expect("claim the item")
        }

        /// A held item with one open entry linked to it.
        async fn held_checklist(&self, title: &str) -> (WorkItem, WorkItem) {
            let parent = self.held_item(title).await;
            let request: CreateWorkItemRequest =
                serde_json::from_value(json!({ "title": format!("entry of {title}") }))
                    .expect("create request");
            let entry = self
                .service
                .create(request)
                .await
                .expect("create the entry");
            let link: LinkWorkItemsRequest = serde_json::from_value(json!({
                "kind": "parent",
                "from_id": entry.id,
                "to_id": parent.id,
            }))
            .expect("link request");
            self.service.link(link).await.expect("link the entry");
            (parent, entry)
        }

        async fn wait(&self, item: &WorkItem, until: &str, on: Option<&str>) -> WorkWait {
            let mut request = json!({
                "id": item.id,
                "until": until,
                "deadline_at": Utc::now() + Duration::hours(1),
                "waiter": { "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } },
            });
            if let Some(on) = on {
                request["on"] = json!(on);
            }
            let request: OpenWorkWaitRequest =
                serde_json::from_value(request).expect("wait request");
            self.service
                .open_wait(request)
                .await
                .expect("open the wait")
        }

        async fn add_evidence(&self, item: &WorkItem) {
            self.add_evidence_named(item, "source").await;
        }

        /// Append one evidence record with `id` to the item.
        async fn add_evidence_named(&self, item: &WorkItem, id: &str) {
            let current = self.current(item).await;
            let request: AddEvidenceRequest = serde_json::from_value(json!({
                "id": current.id,
                "expected_revision": current.revision,
                "evidence": { "kind": "note", "id": id },
            }))
            .expect("evidence request");
            self.service
                .add_evidence(request)
                .await
                .expect("add the evidence");
        }

        async fn close(&self, item: &WorkItem) {
            let current = self.current(item).await;
            self.service
                .close(CloseWorkItemRequest {
                    id: current.id,
                    realm_id: None,
                    namespace: None,
                    expected_revision: current.revision,
                    status: WorkStatus::Completed,
                })
                .await
                .expect("close the item");
        }

        async fn time_out(&self, wait: &WorkWait) {
            let request: ObserveWaitDeadlineRequest = serde_json::from_value(json!({
                "wait_id": wait.wait_id,
                "observed_at": wait.deadline_at + Duration::seconds(1),
            }))
            .expect("observation request");
            self.service
                .observe_wait_deadline(request)
                .await
                .expect("observe the deadline");
        }

        /// The prompts of the wakes the wait owes: the waiter's, and the
        /// owner's when the wait owes one.
        async fn prompts(&self, wait: &WorkWait) -> (String, Option<String>) {
            let page = WorkWaitHost::new(Arc::clone(&self.store))
                .owed_wakes(None, 64)
                .await
                .expect("the wakes the store owes");
            let prompt_for = |recipient: WorkWaitWakeRecipientKind| {
                page.wakes
                    .iter()
                    .find(|owed| {
                        owed.wake.wait_id == wait.wait_id && owed.wake.recipient.kind() == recipient
                    })
                    .map(wake_prompt)
            };
            (
                prompt_for(WorkWaitWakeRecipientKind::Waiter)
                    .expect("a wait that ended owes its waiter a wake"),
                prompt_for(WorkWaitWakeRecipientKind::Owner),
            )
        }
    }

    /// The words of a wait for the close of an item: the close, and the
    /// deadline with the item still open then.
    #[tokio::test]
    async fn the_words_of_a_wait_for_a_close() {
        let rows = Rows::new();

        let closed = rows.held_item("report closed in time").await;
        let wait = rows.wait(&closed, "closed", None).await;
        rows.close(&closed).await;
        assert_eq!(
            rows.prompts(&wait).await,
            (
                format!(
                    "Your wait on work item {} ended: the item closed.",
                    closed.id
                ),
                None
            )
        );

        let late = rows.held_item("report that ran late").await;
        let wait = rows.wait(&late, "closed", None).await;
        rows.time_out(&wait).await;
        let ended = "its deadline passed and the item was still open then";
        assert_eq!(
            rows.prompts(&wait).await,
            (
                format!("Your wait on work item {} ended: {ended}.", late.id),
                Some(format!(
                    "A wait on work item {}, which was held under your name then, ended: {ended}.",
                    late.id
                )),
            )
        );
    }

    /// A recipient that is not given the wake's item is told that the wait
    /// ended and nothing of the item, whatever the wait was for and however
    /// it ended: no word of a close, of evidence, of a checklist or of a
    /// deadline, and no advice to read an item it cannot read. Its facts
    /// line carries the reason `item_not_readable` and no time of the
    /// wait's end. The three waits here end in three ways (the item's
    /// close, the close before any evidence, the deadline of a wait on a
    /// checklist) and every one of their waiters' wakes reads the same: it
    /// names the item the waiter itself named when it opened the wait.
    ///
    /// The holder of the checklist's item named no item. Its words name
    /// none, and its facts hold the realm, the namespace and the reason and
    /// nothing else: no wait, no item, no recipient kind and no deadline.
    #[tokio::test]
    async fn the_wake_of_a_recipient_not_given_its_item_says_only_that_the_wait_ended() {
        use meerkat_workgraph::{WorkAudience, WorkGraphAudienceGrant};

        let store = MemoryWorkGraphStore::new();
        store
            .opt_into_named_audiences()
            .await
            .expect("the host's opt-in");
        let store: Arc<dyn WorkGraphStore> = Arc::new(store);
        let finance = WorkAudience::new("finance").expect("an audience name");
        let rows = Rows {
            service: WorkGraphService::with_scope(
                Arc::clone(&store),
                "prompt-realm",
                WorkNamespace::default(),
            )
            .with_audience_grant(WorkGraphAudienceGrant::host().assigning([finance.clone()])),
            store,
        };

        let closed = rows.held_item("report that closed, then hidden").await;
        let for_the_close = rows.wait(&closed, "closed", None).await;
        let unsourced = rows.held_item("report closed with no source").await;
        let for_evidence = rows.wait(&unsourced, "evidence", None).await;
        let (list, _entry) = rows.held_checklist("list that ran late").await;
        let on_the_checklist = rows.wait(&list, "closed", Some("checklist")).await;
        for item in [&closed, &unsourced, &list] {
            let current = rows.current(item).await;
            rows.service
                .set_audience(
                    None,
                    None,
                    current.id,
                    current.revision,
                    Some(finance.clone()),
                )
                .await
                .expect("the item, moved into the audience");
        }
        rows.close(&closed).await;
        rows.close(&unsourced).await;
        rows.time_out(&on_the_checklist).await;

        // No membership source: every recipient belongs to no audience, and
        // each of the three items is now confidential to one.
        let reduced =
            |item: &WorkItem, whose: &str| format!("{whose} wait on work item {} ended.", item.id);
        assert_eq!(
            rows.prompts(&for_the_close).await,
            (reduced(&closed, "Your"), None)
        );
        assert_eq!(
            rows.prompts(&for_evidence).await,
            (reduced(&unsourced, "Your"), None)
        );
        assert_eq!(
            rows.prompts(&on_the_checklist).await,
            (
                reduced(&list, "Your"),
                Some("A wait on a work item ended.".to_string())
            )
        );

        let page = WorkWaitHost::new(Arc::clone(&rows.store))
            .owed_wakes(None, 64)
            .await
            .expect("the wakes the store owes");
        assert_eq!(page.wakes.len(), 4, "{:?}", page.wakes);
        let mut holders = 0;
        for owed in &page.wakes {
            let line = work_wait_wake_turn_context(owed).expect("the facts line");
            let facts: serde_json::Value = serde_json::from_str(
                line.as_str()
                    .strip_prefix("Work wait wake: ")
                    .expect("the facts line's label"),
            )
            .expect("the facts");
            assert_eq!(facts["reason"], json!("item_not_readable"), "{facts}");
            let mut members: Vec<&str> = facts
                .as_object()
                .expect("an object")
                .keys()
                .map(String::as_str)
                .collect();
            members.sort_unstable();
            if owed.wake.recipient.kind() == WorkWaitWakeRecipientKind::Owner {
                holders += 1;
                assert_eq!(
                    members,
                    ["namespace", "realm_id", "reason"],
                    "the facts of a holder that is not given the item: {facts}"
                );
                continue;
            }
            assert_eq!(
                members,
                [
                    "deadline_at",
                    "item_id",
                    "namespace",
                    "realm_id",
                    "reason",
                    "recipient",
                    "wait_id"
                ],
                "the facts of a waiter that is not given the item: {facts}"
            );
        }
        assert_eq!(holders, 1, "one of the four wakes is a holder's");
    }

    /// A membership source that puts the callers it names into one audience
    /// and every other caller into none.
    struct MembersOf {
        members: Vec<meerkat_workgraph::WorkOwnerKey>,
        audience: meerkat_workgraph::WorkAudience,
    }

    #[async_trait::async_trait]
    impl meerkat_workgraph::WorkGraphAudienceMembership for MembersOf {
        async fn grant_for(
            &self,
            caller: &meerkat_workgraph::WorkOwnerKey,
        ) -> Result<meerkat_workgraph::WorkGraphAudienceGrant, meerkat_workgraph::WorkGraphError>
        {
            Ok(if self.members.contains(caller) {
                meerkat_workgraph::WorkGraphAudienceGrant::member_of([self.audience.clone()])
            } else {
                meerkat_workgraph::WorkGraphAudienceGrant::outside_every_audience()
            })
        }
    }

    fn worker(name: &str) -> meerkat_workgraph::WorkOwnerKey {
        meerkat_workgraph::WorkOwnerKey::agent(name).expect("an agent key")
    }

    /// The wakes of a wait that timed out on an item held under a name which
    /// another caller wrote into its claim: `claiming-worker` claims `item`
    /// for `named-worker`, `waiting-worker` waits for the item's close, and
    /// the deadline passes. The two callers are bound on `callers`, which is
    /// also the value the recipients of the wakes are judged on; `host`
    /// observes the deadline. Answers the waiter's wake and the wakes owed
    /// to the named owner.
    async fn wakes_of_a_wait_on_an_item_held_under_anothers_name(
        store: &Arc<dyn WorkGraphStore>,
        host: &WorkGraphService,
        callers: &WorkGraphService,
        item: &WorkItem,
    ) -> (
        Option<meerkat_workgraph::WorkWaitOwedWake>,
        Vec<meerkat_workgraph::WorkWaitOwedWake>,
    ) {
        let current = host
            .get(None, None, item.id.clone())
            .await
            .expect("read the item");
        let claim: ClaimWorkItemRequest = serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "owner": { "key": { "kind": "agent", "id": "named-worker" } },
        }))
        .expect("claim request");
        callers
            .for_caller(worker("claiming-worker"))
            .await
            .expect("the claimant, bound as a caller")
            .claim(claim)
            .await
            .expect("the claim under another's name");

        let request: OpenWorkWaitRequest = serde_json::from_value(json!({
            "id": item.id,
            "until": "closed",
            "deadline_at": Utc::now() + Duration::hours(1),
            "waiter": { "kind": "owner", "owner_key": { "kind": "agent", "id": "waiting-worker" } },
        }))
        .expect("wait request");
        let wait = callers
            .for_caller(worker("waiting-worker"))
            .await
            .expect("the waiter, bound as a caller")
            .open_wait(request)
            .await
            .expect("open the wait");

        let observation: ObserveWaitDeadlineRequest = serde_json::from_value(json!({
            "wait_id": wait.wait_id,
            "observed_at": wait.deadline_at + Duration::seconds(1),
        }))
        .expect("observation request");
        host.observe_wait_deadline(observation)
            .await
            .expect("observe the deadline");

        let page = WorkWaitHost::new(Arc::clone(store))
            .judging_recipients_as(callers)
            .owed_wakes(None, 64)
            .await
            .expect("the wakes the store owes");
        let mut waiter = None;
        let mut owner = Vec::new();
        for owed in page.wakes {
            if owed.wake.wait_id != wait.wait_id {
                continue;
            }
            match owed.wake.recipient.kind() {
                WorkWaitWakeRecipientKind::Owner => owner.push(owed),
                _ => waiter = Some(owed),
            }
        }
        (waiter, owner)
    }

    fn facts_of(owed: &meerkat_workgraph::WorkWaitOwedWake) -> serde_json::Value {
        let line = work_wait_wake_turn_context(owed).expect("the facts line");
        serde_json::from_str(
            line.as_str()
                .strip_prefix("Work wait wake: ")
                .expect("the facts line's label"),
        )
        .expect("the facts")
    }

    /// A wake tells a recipient that is not given its item nothing of the
    /// item. The recipient here is the owner of a timed-out wait whose name
    /// another caller wrote into its claim, and which the host's membership
    /// source puts in no audience.
    ///
    /// In the reduced form such an owner's prompt named the item's id, and
    /// its facts line kept the id, the recipient kind and the deadline: the
    /// owner learned that an item of that id exists, that it is held under
    /// its name, and that the wait's condition was unmet at the deadline.
    /// The row lists each of those and expects none. An owner that is owed
    /// no wake at all is told nothing, which the row accepts too.
    #[tokio::test]
    async fn an_owner_named_in_anothers_claim_and_not_given_the_item_is_told_nothing_of_it() {
        use meerkat_workgraph::{WorkAudience, WorkGraphAudienceGrant};

        let store = MemoryWorkGraphStore::new();
        store
            .opt_into_named_audiences()
            .await
            .expect("the host's opt-in");
        let store: Arc<dyn WorkGraphStore> = Arc::new(store);
        let finance = WorkAudience::new("finance").expect("an audience name");
        let host = WorkGraphService::with_scope(
            Arc::clone(&store),
            "prompt-realm",
            WorkNamespace::default(),
        )
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([finance.clone()]));
        // The claimant and the waiter are in the audience. The owner the
        // claim names is in none.
        let callers = WorkGraphService::with_scope(
            Arc::clone(&store),
            "prompt-realm",
            WorkNamespace::default(),
        )
        .with_audience_membership(Arc::new(MembersOf {
            members: vec![worker("claiming-worker"), worker("waiting-worker")],
            audience: finance.clone(),
        }));

        let request: CreateWorkItemRequest =
            serde_json::from_value(json!({ "title": "figures held under another's name" }))
                .expect("create request");
        let item = host
            .create_with_audience(request, finance)
            .await
            .expect("an item confidential to the audience");

        let (waiter, owner) =
            wakes_of_a_wait_on_an_item_held_under_anothers_name(&store, &host, &callers, &item)
                .await;

        // The waiter is given the item: it is told as before.
        let waiter = waiter.expect("the waiter's wake");
        assert_eq!(
            wake_prompt(&waiter),
            format!(
                "Your wait on work item {} ended: its deadline passed and the item was still \
                 open then.",
                item.id
            )
        );

        let id = item.id.to_string();
        let mut told = Vec::new();
        for owed in &owner {
            let prompt = wake_prompt(owed);
            if prompt.contains(&id) {
                told.push(format!("its prompt names the item: {prompt:?}"));
            }
            let facts = facts_of(owed);
            for member in ["item_id", "recipient", "deadline_at"] {
                if let Some(value) = facts.get(member) {
                    told.push(format!("its facts keep `{member}`: {value}"));
                }
            }
        }
        assert!(
            told.is_empty(),
            "an owner that is not given the item, named in another caller's claim, was told of \
             the item:\n{}",
            told.join("\n")
        );
    }

    /// The control of the row above: where the item has no audience, the
    /// owner another caller named in its claim is woken with the whole wake,
    /// as in every release: the item's id, how the wait ended, and all the
    /// facts. That holds on a store that keeps no audiences, where no
    /// recipient is judged, and on a store the host opted in, where the
    /// owner is judged and belongs to no audience. Telling a recipient that
    /// is not given its item nothing of the item changes neither answer.
    #[tokio::test]
    async fn without_an_audience_an_owner_named_in_anothers_claim_is_told_as_before() {
        use meerkat_workgraph::{WorkAudience, WorkGraphAudienceGrant};

        let plain = Rows::new();
        let opted = MemoryWorkGraphStore::new();
        opted
            .opt_into_named_audiences()
            .await
            .expect("the host's opt-in");
        let opted: Arc<dyn WorkGraphStore> = Arc::new(opted);
        let judged_host = WorkGraphService::with_scope(
            Arc::clone(&opted),
            "prompt-realm",
            WorkNamespace::default(),
        )
        .with_audience_grant(WorkGraphAudienceGrant::host());
        // A membership source that puts nobody in an audience.
        let judged_callers = WorkGraphService::with_scope(
            Arc::clone(&opted),
            "prompt-realm",
            WorkNamespace::default(),
        )
        .with_audience_membership(Arc::new(MembersOf {
            members: Vec::new(),
            audience: WorkAudience::new("finance").expect("an audience name"),
        }));
        let deployments = [
            (
                "a store that keeps no audiences",
                &plain.store,
                &plain.service,
                &plain.service,
            ),
            (
                "a store that keeps audiences, none set on the item",
                &opted,
                &judged_host,
                &judged_callers,
            ),
        ];
        for (what, store, host, callers) in deployments {
            let request: CreateWorkItemRequest =
                serde_json::from_value(json!({ "title": "report held under another's name" }))
                    .expect("create request");
            let item = host.create(request).await.expect("create the item");

            let (waiter, owner) =
                wakes_of_a_wait_on_an_item_held_under_anothers_name(store, host, callers, &item)
                    .await;

            let ended = "its deadline passed and the item was still open then";
            let waiter = waiter.unwrap_or_else(|| panic!("{what}: the waiter's wake"));
            assert_eq!(
                wake_prompt(&waiter),
                format!("Your wait on work item {} ended: {ended}.", item.id),
                "{what}"
            );
            let [owner] = owner.as_slice() else {
                panic!(
                    "{what}: the named owner is owed one wake, got {}",
                    owner.len()
                );
            };
            assert_eq!(
                wake_prompt(owner),
                format!(
                    "A wait on work item {}, which was held under your name then, ended: {ended}.",
                    item.id
                ),
                "{what}"
            );
            let facts = facts_of(owner);
            assert_eq!(facts["item_id"], json!(item.id), "{what}: {facts}");
            assert_eq!(facts["reason"], json!("deadline_passed"), "{what}: {facts}");
            assert_eq!(facts["recipient"], json!("owner"), "{what}: {facts}");
            let mut members: Vec<&str> = facts
                .as_object()
                .expect("an object")
                .keys()
                .map(String::as_str)
                .collect();
            members.sort_unstable();
            assert_eq!(
                members,
                [
                    "deadline_at",
                    "ended_at",
                    "item_id",
                    "namespace",
                    "realm_id",
                    "reason",
                    "recipient",
                    "wait_id"
                ],
                "{what}: the facts of an owner that is given the item: {facts}"
            );
        }
    }

    /// A reader may see the parent without being given checklist-wide facts.
    /// Swapping the two grants changes the projection, not the owed wakes.
    #[tokio::test]
    async fn checklist_wake_details_require_the_recipients_full_view() {
        use meerkat_workgraph::{
            WorkAudience, WorkGraphAudienceGrant, WorkGraphAudienceMembership, WorkGraphError,
            WorkOwnerKey, WorkWaitWakeReason,
        };

        struct FullViewFor(&'static str);
        #[async_trait::async_trait]
        impl WorkGraphAudienceMembership for FullViewFor {
            async fn grant_for(
                &self,
                who: &WorkOwnerKey,
            ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
                Ok(if *who == WorkOwnerKey::label(self.0)? {
                    WorkGraphAudienceGrant::host()
                } else {
                    WorkGraphAudienceGrant::outside_every_audience()
                })
            }
        }

        let mut rows = Rows::new();
        rows.store
            .opt_into_named_audiences()
            .await
            .expect("enable audiences");
        let public = rows.service.clone();
        let audience = WorkAudience::new("finance").expect("valid audience");
        rows.service = rows
            .service
            .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
        let (parent, child) = rows.held_checklist("weekly review").await;
        let child = rows.current(&child).await;
        rows.service
            .set_audience(None, None, child.id.clone(), child.revision, Some(audience))
            .await
            .expect("restrict only the child");
        public
            .get(None, None, parent.id.clone())
            .await
            .expect("parent is visible");
        assert!(matches!(
            public.get(None, None, child.id).await,
            Err(WorkGraphError::NotFound { .. })
        ));
        let wait = rows.wait(&parent, "closed", Some("checklist")).await;
        rows.time_out(&wait).await;

        let stored_wakes = || async {
            rows.store
                .get_wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
                .await
                .expect("read wait")
                .expect("stored wait")
                .undelivered_wakes()
        };
        let original = stored_wakes().await;
        assert_eq!(original.len(), 2);
        assert!(
            original
                .iter()
                .all(|w| w.reason == WorkWaitWakeReason::DeadlinePassed)
        );
        for (full_reader, full_kind) in [
            ("owning-worker", WorkWaitWakeRecipientKind::Owner),
            ("waiting-worker", WorkWaitWakeRecipientKind::Waiter),
        ] {
            let recipients = public
                .clone()
                .with_audience_membership(Arc::new(FullViewFor(full_reader)));
            let page = WorkWaitHost::new(Arc::clone(&rows.store))
                .judging_recipients_as(&recipients)
                .owed_wakes(None, 64)
                .await
                .expect("project wakes");
            assert_eq!(page.wakes.len(), original.len());
            for before in &original {
                let owed = page
                    .wakes
                    .iter()
                    .find(|owed| owed.wake.recipient == before.recipient)
                    .expect("the same recipient is still owed a wake");
                assert_eq!(owed.wake.wake_key, before.wake_key);
                assert_eq!(owed.wake.wait_id, wait.wait_id);
                let line = work_wait_wake_turn_context(owed).expect("turn context");
                let facts: serde_json::Value = serde_json::from_str(
                    line.as_str()
                        .strip_prefix("Work wait wake: ")
                        .expect("facts label"),
                )
                .expect("facts JSON");
                let prompt = wake_prompt(owed);
                if before.recipient.kind() == full_kind {
                    assert_eq!(facts["reason"], json!("deadline_passed"));
                    assert_eq!(facts["ended_at"], json!(owed.ended_at));
                    assert!(
                        prompt.contains(
                            "its deadline passed and the checklist was not complete then"
                        )
                    );
                } else {
                    assert_eq!(facts["reason"], json!("details_not_readable"));
                    assert!(facts.get("ended_at").is_none());
                    let whose = if before.recipient.kind() == WorkWaitWakeRecipientKind::Owner {
                        "A"
                    } else {
                        "Your"
                    };
                    assert_eq!(
                        prompt,
                        format!("{whose} wait on work item {} ended.", parent.id)
                    );
                }
            }
        }
        assert_eq!(stored_wakes().await, original);
    }

    /// A wait for evidence on an item says which of its three endings came:
    /// new evidence, the close before any was added, or the deadline. It is
    /// never told "the item closed", the words of a wait for that close.
    #[tokio::test]
    async fn the_prompt_of_a_wait_for_evidence_says_how_it_ended() {
        let rows = Rows::new();

        let met = rows.held_item("report that got its source").await;
        let wait = rows.wait(&met, "evidence", None).await;
        rows.add_evidence(&met).await;
        assert_eq!(
            rows.prompts(&wait).await,
            (
                format!(
                    "Your wait on work item {} ended: new evidence was added to the item.{READ_THE_ITEM}",
                    met.id
                ),
                None
            )
        );

        let closed = rows.held_item("report closed without a source").await;
        let wait = rows.wait(&closed, "evidence", None).await;
        rows.close(&closed).await;
        assert_eq!(
            rows.prompts(&wait).await,
            (
                format!(
                    "Your wait on work item {} ended: no new evidence was added before the item was closed.{READ_THE_ITEM}",
                    closed.id
                ),
                None
            )
        );

        let late = rows.held_item("report whose source never came").await;
        let wait = rows.wait(&late, "evidence", None).await;
        rows.time_out(&wait).await;
        let ended = "its deadline passed and the item had no new evidence then";
        assert_eq!(
            rows.prompts(&wait).await,
            (
                format!(
                    "Your wait on work item {} ended: {ended}.{READ_THE_ITEM}",
                    late.id
                ),
                Some(format!(
                    "A wait on work item {}, which was held under your name then, ended: {ended}.{READ_THE_ITEM}",
                    late.id
                )),
            )
        );
    }

    /// A wait on a checklist names the checklist, and says how it ended in
    /// the words of what it waited for. It says either that the checklist
    /// met the condition or what did not come before the item itself was
    /// closed, never both.
    #[tokio::test]
    async fn the_prompt_of_a_wait_on_a_checklist_says_how_it_ended() {
        let rows = Rows::new();
        let checklist = Some("checklist");
        let waiters = |item: &WorkItem, ended: &str| {
            format!(
                "Your wait on the checklist of work item {} ended: {ended}.{READ_THE_ITEM}",
                item.id
            )
        };
        let owners = |item: &WorkItem, ended: &str| {
            format!(
                "A wait on the checklist of work item {}, which was held under your name then, ended: {ended}.{READ_THE_ITEM}",
                item.id
            )
        };

        let (parent, entry) = rows.held_checklist("checklist that is completed").await;
        let wait = rows.wait(&parent, "closed", checklist).await;
        rows.close(&entry).await;
        assert_eq!(
            rows.prompts(&wait).await,
            (waiters(&parent, "the checklist is complete"), None)
        );

        let (parent, _entry) = rows
            .held_checklist("checklist that is closed as a whole")
            .await;
        let wait = rows.wait(&parent, "closed", checklist).await;
        rows.close(&parent).await;
        assert_eq!(
            rows.prompts(&wait).await,
            (
                waiters(
                    &parent,
                    "the item itself was closed before the checklist was complete"
                ),
                None
            )
        );

        let (parent, _entry) = rows.held_checklist("checklist that runs late").await;
        let wait = rows.wait(&parent, "closed", checklist).await;
        rows.time_out(&wait).await;
        let ended = "its deadline passed and the checklist was not complete then";
        assert_eq!(
            rows.prompts(&wait).await,
            (waiters(&parent, ended), Some(owners(&parent, ended)))
        );

        let (parent, entry) = rows.held_checklist("checklist that gets a source").await;
        let wait = rows.wait(&parent, "evidence", checklist).await;
        rows.add_evidence(&entry).await;
        assert_eq!(
            rows.prompts(&wait).await,
            (waiters(&parent, "an entry gained evidence"), None)
        );

        let (parent, _entry) = rows
            .held_checklist("checklist closed without a source")
            .await;
        let wait = rows.wait(&parent, "evidence", checklist).await;
        rows.close(&parent).await;
        assert_eq!(
            rows.prompts(&wait).await,
            (
                waiters(
                    &parent,
                    "no entry gained evidence before the item itself was closed"
                ),
                None
            )
        );

        let (parent, _entry) = rows
            .held_checklist("checklist whose source never came")
            .await;
        let wait = rows.wait(&parent, "evidence", checklist).await;
        rows.time_out(&wait).await;
        let ended = "its deadline passed and no entry had gained evidence then";
        assert_eq!(
            rows.prompts(&wait).await,
            (waiters(&parent, ended), Some(owners(&parent, ended)))
        );
    }

    /// The prompt of a wait on a checklist names the item whose checklist it
    /// is and nothing of the checklist: no entry's id or title and no
    /// evidence record, whether an entry met the wait or the deadline came.
    #[tokio::test]
    async fn the_prompt_of_a_wait_on_a_checklist_names_no_entry() {
        let rows = Rows::new();

        let (parent, entry) = rows
            .held_checklist("checklist whose entry is sourced")
            .await;
        let met = rows.wait(&parent, "evidence", Some("checklist")).await;
        rows.add_evidence(&entry).await;
        let (late_parent, late_entry) = rows.held_checklist("checklist that runs late").await;
        let timed_out = rows.wait(&late_parent, "closed", Some("checklist")).await;
        rows.time_out(&timed_out).await;

        for (wait, parent, entry) in [
            (&met, &parent, &entry),
            (&timed_out, &late_parent, &late_entry),
        ] {
            let (waiter, owner) = rows.prompts(wait).await;
            for prompt in std::iter::once(waiter).chain(owner) {
                assert!(prompt.contains(parent.id.as_str()), "{prompt}");
                for named in [entry.id.as_str(), entry.title.as_str(), "source"] {
                    assert!(
                        !prompt.contains(named),
                        "the prompt of a wait on a checklist names `{named}`: {prompt}"
                    );
                }
            }
        }
    }

    /// A wait that its condition ended says the condition, and the close of
    /// its item afterwards changes nothing of what it is told: a wait for
    /// evidence whose item is closed after its evidence came, and a wait on
    /// a checklist whose item is closed after its last entry.
    #[tokio::test]
    async fn the_prompt_of_a_wait_its_condition_ended_keeps_its_words_when_the_item_is_closed() {
        let rows = Rows::new();

        let item = rows
            .held_item("report that gets its source and is closed")
            .await;
        let wait = rows.wait(&item, "evidence", None).await;
        rows.add_evidence(&item).await;
        rows.close(&item).await;
        let (waiter, owner) = rows.prompts(&wait).await;
        assert_eq!(
            waiter,
            format!(
                "Your wait on work item {} ended: new evidence was added to the item.{READ_THE_ITEM}",
                item.id
            )
        );
        assert_eq!(owner, None);

        let (parent, entry) = rows.held_checklist("checklist completed and closed").await;
        let wait = rows.wait(&parent, "closed", Some("checklist")).await;
        rows.close(&entry).await;
        rows.close(&parent).await;
        let (waiter, owner) = rows.prompts(&wait).await;
        assert_eq!(
            waiter,
            format!(
                "Your wait on the checklist of work item {} ended: the checklist is complete.{READ_THE_ITEM}",
                parent.id
            )
        );
        assert_eq!(owner, None);
    }

    /// No prompt states a count. An item that holds two evidence records
    /// and a checklist of three entries that hold four are waited on in
    /// each kind and ended in each way; with the item's id taken out, no
    /// prompt holds a digit: not the count the wait was opened at, not the
    /// count that met it, not the number of entries. A wait that is not for
    /// the close of the item itself is told to read the item.
    #[tokio::test]
    async fn no_prompt_states_an_evidence_count_or_a_number_of_entries() {
        let rows = Rows::new();
        let checklist = Some("checklist");

        async fn sourced_item(rows: &Rows, title: &str) -> WorkItem {
            let item = rows.held_item(title).await;
            for id in ["held-a", "held-b"] {
                rows.add_evidence_named(&item, id).await;
            }
            item
        }
        async fn sourced_checklist(rows: &Rows, title: &str) -> (WorkItem, Vec<WorkItem>) {
            let parent = rows.held_item(title).await;
            let mut entries = Vec::new();
            for (n, records) in [2, 2, 0].into_iter().enumerate() {
                let request: CreateWorkItemRequest =
                    serde_json::from_value(json!({ "title": format!("entry {n} of {title}") }))
                        .expect("create request");
                let entry = rows
                    .service
                    .create(request)
                    .await
                    .expect("create the entry");
                let link: LinkWorkItemsRequest = serde_json::from_value(json!({
                    "kind": "parent",
                    "from_id": entry.id,
                    "to_id": parent.id,
                }))
                .expect("link request");
                rows.service.link(link).await.expect("link the entry");
                for record in 0..records {
                    rows.add_evidence_named(&entry, &format!("held-{n}-{record}"))
                        .await;
                }
                entries.push(entry);
            }
            (parent, entries)
        }

        // (the item the wait is on, the wait, whether it is told to read the item)
        let mut ended: Vec<(WorkItem, WorkWait, bool)> = Vec::new();

        // A wait for the close of the item itself: closed, and timed out.
        let item = sourced_item(&rows, "report closed in time").await;
        let wait = rows.wait(&item, "closed", None).await;
        rows.close(&item).await;
        ended.push((item, wait, false));
        let item = sourced_item(&rows, "report that ran late").await;
        let wait = rows.wait(&item, "closed", None).await;
        rows.time_out(&wait).await;
        ended.push((item, wait, false));

        // A wait for evidence on the item: met, closed first, timed out.
        let item = sourced_item(&rows, "report that got another source").await;
        let wait = rows.wait(&item, "evidence", None).await;
        rows.add_evidence_named(&item, "new").await;
        ended.push((item, wait, true));
        let item = sourced_item(&rows, "report closed without another source").await;
        let wait = rows.wait(&item, "evidence", None).await;
        rows.close(&item).await;
        ended.push((item, wait, true));
        let item = sourced_item(&rows, "report whose next source never came").await;
        let wait = rows.wait(&item, "evidence", None).await;
        rows.time_out(&wait).await;
        ended.push((item, wait, true));

        // A wait on a checklist, for its close and for evidence: met,
        // closed first, timed out.
        for until in ["closed", "evidence"] {
            let (parent, entries) = sourced_checklist(&rows, "checklist that is met").await;
            let wait = rows.wait(&parent, until, checklist).await;
            if until == "closed" {
                for entry in &entries {
                    rows.close(entry).await;
                }
            } else {
                rows.add_evidence_named(&entries[2], "new").await;
            }
            ended.push((parent, wait, true));
            let (parent, _entries) = sourced_checklist(&rows, "checklist closed as a whole").await;
            let wait = rows.wait(&parent, until, checklist).await;
            rows.close(&parent).await;
            ended.push((parent, wait, true));
            let (parent, _entries) = sourced_checklist(&rows, "checklist that runs late").await;
            let wait = rows.wait(&parent, until, checklist).await;
            rows.time_out(&wait).await;
            ended.push((parent, wait, true));
        }

        assert_eq!(ended.len(), 11);
        for (item, wait, told_to_read) in &ended {
            let (waiter, owner) = rows.prompts(wait).await;
            for prompt in std::iter::once(waiter).chain(owner) {
                let words = prompt.replace(item.id.as_str(), "");
                assert!(
                    !words.chars().any(|c| c.is_ascii_digit()),
                    "a prompt states a number: {prompt}"
                );
                assert_eq!(
                    prompt.ends_with(READ_THE_ITEM),
                    *told_to_read,
                    "whether the prompt tells its reader to read the item: {prompt}"
                );
            }
        }
    }
}
