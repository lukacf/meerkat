//! The standing of NAMED MEMBERS of one mob, read from those members' own
//! sessions and from nothing else.
//!
//! A mob's standing ([`MobMcpState::mob_standing`]) is the word of the whole
//! mob: it moves with every member, with the mob's own work (flow runs,
//! roster changes, parked admission, foreground owners) and with the mobs
//! its members created. A host that shows a caller only SOME members of a
//! mob cannot give that caller the mob's word: the word would tell of
//! members and mobs the caller is not shown. This read is for that host. It
//! is given the members the caller may see, and its answer is a function of
//! those members' own sessions alone.
//!
//! WHAT IS READ. The mob must be served. Each named identity is found on
//! the roster as the mob's handle projects it (no command to the mob's
//! actor, so the read does not wait behind the actor's loop), and its
//! session is read once: the session's inbox (whether it holds an entry or
//! an outstanding claim) and the runtime's quiescence read of the session.
//! A name that is no member is skipped.
//!
//! A MEMBER THAT WAS NOT WOKEN. A mob that was loaded holds a member with
//! nothing to do seated and not materialized: it has no session in the
//! runtime here until something wakes it. Such a member is read as the
//! mob's own observation reads it, from the same two facts and without
//! waking it: whether a live channel's close replay of its session is
//! still outstanding in this process, and what the store holds for its
//! session's runtime, read cold (recovery work or a pending delivery, the
//! work a start wakes a member for). Nothing durable and no replay is a
//! quiet member, and it is read. So a quiet member reads the same before
//! its mob is unloaded and after it is loaded again: the answer does not
//! tell a caller how long ago its member's mob was loaded. The store reads
//! of one answer share [`MEMBER_STORE_READ_BOUND`]. A session the runtime
//! answers it holds no registration of is read from the store in the same
//! way. A member with no session in this process that the mob does not
//! hold so (another host serves it, or it is broken) is not read.
//!
//! AN OWED KICKOFF. A kickoff the mob holds owed to a member is one it
//! recorded (pending) or marked starting. The mark is made before the
//! kickoff's input is admitted on the member's session and stands until
//! the kickoff's outcome is recorded, so a kickoff at starting may be one
//! whose input is not admitted yet, is running or has ended; the mob holds
//! it owed all the same. It is work of that member that the member's
//! session need not hold: the mob's journal holds it, the mob's machine
//! recovers it at a start and wakes the member for it, and the mob's own
//! observation counts it. A named member with one is `busy`, and the work
//! of its session is not read. A loaded mob says so from the kickoff phase its
//! machine publishes for the member, a mob that is not loaded from the
//! stored row (`StoredRosterMember::kickoff_owed`): one rule, so a member
//! does not read idle between its mob's load and the kickoff's admission,
//! nor for as long as nobody loads the mob. Where the two forms differ:
//!
//! - the loaded form applies the rule to a member this process holds,
//!   live or seated waiting for a wake. A member another host serves is
//!   not read for it in either form (the stored row of such a member has
//!   no session; the loaded entry carries its host's session, which no
//!   runtime here holds);
//! - a member whose retirement has started is not read by the stored form
//!   at all. The loaded form has no retirement check: between the start of
//!   a retirement and the step that disposes of the member, such a member
//!   with a kickoff the machine still holds reads `busy`. It ends with the
//!   retirement;
//! - a kickoff at starting whose input already ended reads `busy` until
//!   the mob records its outcome. A start records it only for a member
//!   that is live in a running mob with no host hold on its runs; a
//!   stopped mob that is loaded keeps it owed;
//! - a member whose session no runtime here holds and that is not seated
//!   waiting (its restore failed, for one): with a kickoff owed the stored
//!   form says `busy`; the loaded form does not apply the rule to it and
//!   reads the member as it reads any other.
//!
//! Not established by a row: what a start holds of a kickoff row in a
//! stopped or a completed mob, and the kickoff of a placed member.
//!
//! WHAT IS LEFT OUT. The mob's own observation is not asked. No member
//! outside the list is read, no mob below, and none of the mob's own work.
//! Of a named session, every operation of the member kind is left out, in
//! each phase and of each mob: a member the session seated, is seating or
//! is retiring is no work of the session itself, and may be one the caller
//! is not shown (`SessionQuiescence::is_quiet_but_for_members_in_transit`).
//! That member's own work is read from its own session when it is named.
//!
//! THE WORD. One of three, for the named members together:
//!
//! - `busy`: a named member has work of its own. That is ONE undivided
//!   fact: an entry waiting in its inbox, an input it accepted, a run in
//!   flight, a live channel or its close replay, an open operation of
//!   another kind, durable work the store holds for a member that was not
//!   woken, a kickoff the mob holds owed to it. Nothing in the answer tells
//!   these apart: no cause, count or flag says whether an entry waits or a
//!   run is open, or who sent the entry.
//! - `unknown`, with causes: no named member was seen with work, and one
//!   could not be read. `sessions_not_readable`: nothing in this process
//!   holds a named member's session and nothing says what it holds (the
//!   store did not say, or the member is not one the mob holds here
//!   waiting for a wake). `member_work_unvalidated`: a fact of
//!   a named member's session could not be read (its inbox, the runtime's
//!   read, or a session whose durability is degraded); that one cause
//!   stands for every such fact. No named member read at all is `unknown`
//!   with no cause.
//! - `idle`: every named member was read, and each was quiet when it was
//!   read. The members are read ONE AFTER ANOTHER, once each: the word says
//!   that each was quiet in turn, not that all were quiet at one instant.
//!   There is no second pass, because what a second pass compares (the
//!   runtime's generation) also moves when a session seats or retires a
//!   member.
//!
//! The runtime's read waits for one lock only, the session's operations
//! registry, and for no longer than its own stated bound: a transition
//! holds that lock while it applies itself and while it commits (not while
//! the store writes its snapshot), and the read waits such a hold out. Past
//! the bound, and for every other lock at once, it answers that a lock was
//! held. Such an answer is asked again, [`MEMBER_READ_ASKS`] times in all.
//! This read adds no timer of its own; it yields to the scheduler between
//! its asks, so that a holder that is a task waiting for its turn runs and
//! lets go before the next ask. A lock found held at every ask (a registry
//! held past the runtime's bound each time, for one) makes the session one
//! that could not be read: `unknown`, until a later read finds the lock
//! free.
//!
//! A MOB THAT IS NOT LOADED answers the same word, from what its store
//! holds: the stored roster's rows of the named members
//! ([`MobMcpState::stored_members`], which loads nothing) and, for each,
//! the kickoff the row holds owed or else
//! the read of a member that was not woken since its mob was loaded: a
//! session this process holds is read live, any other from what the store
//! holds for it. So a named member reads the same whether its mob is
//! loaded or not, with these differences, each on the side of `unknown`:
//!
//! - a row whose retirement started and has not ended, and a row with no
//!   session (a placed member, for one), are members nothing here speaks
//!   for: `sessions_not_readable`, as a loaded mob answers for a member
//!   whose session no process here holds;
//! - a member whose restore would fail is known only by loading its mob.
//!   The stored read counts what its session holds (idle or busy); the
//!   loaded mob answers `sessions_not_readable` for it. Neither reads
//!   stored work as idle;
//! - a mob of the id that exists and whose store may not be read now (its
//!   unload or load is in flight, it is held or quarantined, the set is
//!   not complete, the stored roster cannot be read) answers `unknown`
//!   with `sessions_not_readable` and no member read.
//!
//! An id the set holds no mob of, and a mob this state destroyed, answer
//! the set's word for them, as before. Nothing is loaded and no session is
//! woken.

use std::collections::BTreeSet;

use meerkat_contracts::{WireMobStanding, WireMobUnknownCause};
use meerkat_core::agent::CommsRuntime as _;
use meerkat_core::service::SessionServiceCommsExt as _;
use meerkat_core::time_compat::Instant;
use meerkat_core::types::SessionId;
use meerkat_mob::{AgentIdentity, CommandAuthority, ControlScope, MobError, MobId};
use meerkat_runtime::{SessionQuiescenceRead, SessionQuiescenceUnavailable, SessionWorkState};

#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::{HostedMobIdle, MobMcpState, MobStandingWords, hosted_set};

/// How many times in all one member's session is asked while the runtime
/// answers that a lock was found held.
pub(crate) const MEMBER_READ_ASKS: usize = 3;

/// How long in all the store reads of one answer may take: the reads of
/// the named members whose sessions the runtime does not hold. It is the
/// bound a mob's own observation gives its store reads. Past it the store
/// is not asked, and such a member could not be read.
pub(crate) const MEMBER_STORE_READ_BOUND: std::time::Duration = std::time::Duration::from_secs(2);

/// The standing of the named members of one mob
/// ([`MobMcpState::members_standing`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct MembersStandingView {
    /// `busy`, `idle` or `unknown` for the named members of a mob, loaded
    /// or not; for an id the set holds no mob of, or a mob this state
    /// destroyed, the word the set holds for it.
    pub standing: WireMobStanding,
    /// For `unknown`: why a named member could not be read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub causes: Vec<WireMobUnknownCause>,
    /// How many of the named members were read: a member that is on the
    /// roster and whose session's facts were all read.
    pub members_read: u64,
}

impl MembersStandingView {
    fn unknown(causes: Vec<WireMobUnknownCause>) -> Self {
        Self {
            standing: WireMobStanding::Unknown,
            causes,
            members_read: 0,
        }
    }

    /// The word the set holds for a mob that is not served.
    fn of_unserved(observed: &HostedMobIdle) -> Self {
        Self {
            standing: MobStandingWords::of(observed).standing,
            causes: Vec::new(),
            members_read: 0,
        }
    }

    /// The one word over what was read of each named member.
    fn of_readings(readings: &[MemberReading]) -> Self {
        let read = |reading: &&MemberReading| {
            matches!(reading, MemberReading::Quiet | MemberReading::Busy)
        };
        let members_read = u64::try_from(readings.iter().filter(read).count()).unwrap_or(u64::MAX);
        if readings.contains(&MemberReading::Busy) {
            return Self {
                standing: WireMobStanding::Busy,
                causes: Vec::new(),
                members_read,
            };
        }
        let mut causes = Vec::new();
        if readings.contains(&MemberReading::NoSessionHere) {
            causes.push(WireMobUnknownCause::SessionsNotReadable);
        }
        if readings.contains(&MemberReading::Unread) {
            causes.push(WireMobUnknownCause::MemberWorkUnvalidated);
        }
        let standing = if causes.is_empty() && members_read > 0 {
            WireMobStanding::Idle
        } else {
            WireMobStanding::Unknown
        };
        Self {
            standing,
            causes,
            members_read,
        }
    }
}

/// Whether a loaded mob holds a kickoff of a member as owed, by the kickoff
/// its machine publishes on the member's roster entry: recorded
/// (`Pending`), or marked starting before its input was admitted
/// (`Starting`). It is the rule of the stored row
/// (`StoredRosterMember::kickoff_owed`), for the two phases the mob's
/// machine holds as owed; every later phase records the kickoff's outcome.
fn kickoff_is_owed(kickoff: Option<&meerkat_mob::MobMemberKickoffSnapshot>) -> bool {
    use meerkat_mob::MobMemberKickoffPhase as Phase;
    kickoff.is_some_and(|kickoff| matches!(kickoff.phase, Phase::Pending | Phase::Starting))
}

/// Whether a loaded mob's listed member reads `busy` for a kickoff alone,
/// by three facts: the mob holds a kickoff owed to it (`kickoff_owed`), it
/// is seated and waits for a wake with no session built here yet
/// (`unmaterialized`), a runtime of this process holds its session
/// (`runtime_here`). An owed kickoff speaks only for a member this process
/// holds, in one of those two ways. A member another host serves has
/// neither: its listed entry carries its host's session.
fn owed_kickoff_is_busy_here(kickoff_owed: bool, unmaterialized: bool, runtime_here: bool) -> bool {
    kickoff_owed && (unmaterialized || runtime_here)
}

/// What was read of one named member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberReading {
    /// Its inbox and its session were read, and it has no work of its own.
    Quiet,
    /// It has work of its own: one fact, whatever the work is.
    Busy,
    /// Nothing in this process holds its session, and nothing says what the
    /// session holds.
    NoSessionHere,
    /// A fact of its session could not be read.
    Unread,
}

/// What one answer of the runtime's read says of a session's OWN work: the
/// work that is no member seated, being seated or being retired under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnWork {
    Quiet,
    Work,
    /// The runtime holds no registration of the session, and nothing has
    /// said what the session holds: the store is asked next
    /// ([`cold_own_work`]), and this stays where the store did not say.
    NotRegistered,
    /// The read could not say: a session whose durability is degraded, or
    /// an answer the read refuses for a reason asking again does not cure.
    Unread,
    /// A lock was found held: ask again.
    LockHeld,
}

fn own_work(read: &SessionQuiescenceRead) -> OwnWork {
    match read {
        SessionQuiescenceRead::Registered(session) if session.degraded => OwnWork::Unread,
        SessionQuiescenceRead::Registered(session) => {
            if session.is_quiet_but_for_members_in_transit() {
                OwnWork::Quiet
            } else {
                OwnWork::Work
            }
        }
        SessionQuiescenceRead::NotRegistered => OwnWork::NotRegistered,
        SessionQuiescenceRead::Unavailable(
            SessionQuiescenceUnavailable::SessionMapBusy
            | SessionQuiescenceUnavailable::OperationsRegistryBusy,
        ) => OwnWork::LockHeld,
        _ => OwnWork::Unread,
    }
}

/// A session's own work, asked [`MEMBER_READ_ASKS`] times at most while the
/// answer is that a lock was held. It adds no timer of its own: between two
/// asks it yields to the scheduler once, and after the last ask not at all.
/// (The ask itself is the runtime's waiting read, which waits out a held
/// operations registry within the runtime's bound.) A session that answered
/// so every time could not be read.
async fn asked_own_work<Asked>(mut ask: impl FnMut() -> Asked) -> OwnWork
where
    Asked: Future<Output = SessionQuiescenceRead>,
{
    for asked in 1..=MEMBER_READ_ASKS {
        match own_work(&ask().await) {
            OwnWork::LockHeld => {
                // A holder that is a task waiting for its turn runs here,
                // before the next ask. No timer.
                if asked < MEMBER_READ_ASKS {
                    tokio::task::yield_now().await;
                }
            }
            answered => return answered,
        }
    }
    OwnWork::Unread
}

/// The own work of a session the runtime does not hold, from the two reads
/// a mob's own scan makes of such a member: whether a live channel's close
/// replay of the session is still outstanding in this process
/// (`replay_outstanding`), and what the store holds for the session's
/// runtime, read cold (`stored`; `None` when the store was not asked, the
/// bound for one answer's store reads being spent, or did not answer in
/// time, or failed).
///
/// Nothing durable and no replay is a quiet session: the member was not
/// woken since its mob was loaded and holds nothing a start would wake it
/// for. That is what the mob's own observation counts it as, on the same
/// two facts, so the two reads say the same of a member whether its mob
/// was loaded again since it last ran or not. A replay or durable work is
/// work. A registration that appeared between the runtime's answer and the
/// store's could not be read here: the next ask reads it live. A store
/// that did not say leaves the session not readable, never quiet.
fn cold_own_work(replay_outstanding: bool, stored: Option<SessionWorkState>) -> OwnWork {
    match (replay_outstanding, stored) {
        (true, _) | (_, Some(SessionWorkState::HoldsWork(_))) => OwnWork::Work,
        (false, Some(SessionWorkState::Idle)) => OwnWork::Quiet,
        (false, Some(SessionWorkState::Registered)) => OwnWork::Unread,
        // The store cannot tell, an answer a later runtime adds, or none.
        (false, _) => OwnWork::NotRegistered,
    }
}

/// One named member, from its inbox (`waiting`: whether it holds an entry
/// or an outstanding claim; `None` when it could not be read) and its
/// session's own work. Work shown by either is the one fact `Busy`.
fn member_reading(waiting: Option<bool>, own: OwnWork) -> MemberReading {
    match (waiting, own) {
        (Some(true), _) | (_, OwnWork::Work) => MemberReading::Busy,
        (_, OwnWork::NotRegistered) => MemberReading::NoSessionHere,
        (None, _) | (_, OwnWork::Unread | OwnWork::LockHeld) => MemberReading::Unread,
        (Some(false), OwnWork::Quiet) => MemberReading::Quiet,
    }
}

impl MobMcpState {
    /// The standing of the members `members` of the mob `mob_id`, read from
    /// those members' own sessions and from nothing else (the module's
    /// rule): `busy` when one of them has work of its own, `idle` when
    /// every one of them was read quiet in turn, `unknown` with causes when
    /// one could not be read. The mob's actor is not asked, no other member
    /// and no mob below is read, and nothing a named session holds for a
    /// member it seated enters the answer. Nothing is loaded.
    ///
    /// It is for a host that shows a caller only some members of a mob: it
    /// passes the members that caller may see, and the answer tells
    /// nothing of any other member, of the mobs below or of the mob's own
    /// work. A caller entitled to the whole mob is given
    /// [`Self::mob_standing`].
    ///
    /// Needs the console owner (`List`), as [`Self::mob_standing`] does;
    /// `Err` is the read's own refusal (that check, or a set that stood
    /// down). All of one answer's reads share the bound of a standing's
    /// answer ([`crate::MOB_STANDING_ANSWER_BOUND`]): past it the answer is
    /// `unknown` with `observation_timed_out`.
    pub async fn members_standing(
        &self,
        mob_id: &MobId,
        members: &[AgentIdentity],
    ) -> Result<MembersStandingView, MobError> {
        self.require_console_owner(ControlScope::List)?;
        let _admission = self.admit("members standing")?;
        Ok(tokio::time::timeout(
            crate::MOB_STANDING_ANSWER_BOUND,
            self.read_members_standing(mob_id, members),
        )
        .await
        .unwrap_or_else(|_| {
            MembersStandingView::unknown(vec![WireMobUnknownCause::ObservationTimedOut])
        }))
    }

    async fn read_members_standing(
        &self,
        mob_id: &MobId,
        members: &[AgentIdentity],
    ) -> MembersStandingView {
        // One read of the set: what it holds of a mob that is not served,
        // or a clone of the served mob's handle for its roster. It is no
        // lease and no foreground owner, and is dropped once the roster is
        // read.
        let served =
            {
                let hosted = self.hosted.read().await;
                match Self::unserved_mob_idle(&hosted, mob_id, self.hosted.all_mobs_known()) {
                    Some(unserved) => Err(unserved),
                    None => match hosted.hosted(mob_id) {
                        hosted_set::Hosted::Managed(store) => match store.handle() {
                            Some(handle) => Ok(handle.clone().with_command_authority(
                                CommandAuthority::principal(self.console_principal.clone()),
                            )),
                            None => Err(HostedMobIdle::Unloading),
                        },
                        _ => Err(HostedMobIdle::Changed),
                    },
                }
            };
        let handle = match served {
            Ok(handle) => handle,
            Err(unserved) => {
                return self
                    .unserved_members_standing(mob_id, members, &unserved)
                    .await;
            }
        };
        let roster = handle.list_all_members().await;
        let named: BTreeSet<&AgentIdentity> = members.iter().collect();
        // The named members on the roster: each one's session, and whether
        // the mob machine holds the member seated and not materialized in
        // this process (the state its actor last published, read without a
        // command; reading it wakes nothing).
        let asked: Vec<(Option<SessionId>, bool, bool)> = roster
            .iter()
            .filter(|entry| named.contains(&entry.agent_identity))
            .map(|entry| {
                (
                    entry.bridge_session_id().cloned(),
                    handle.member_unmaterialized(&entry.agent_identity),
                    kickoff_is_owed(entry.kickoff.as_ref()),
                )
            })
            .collect();
        drop(handle);
        let Some(runtime) = self.runtime_adapter.as_ref() else {
            return MembersStandingView::unknown(vec![WireMobUnknownCause::NoRuntimeAdapter]);
        };
        let store_reads_until = Instant::now() + MEMBER_STORE_READ_BOUND;
        let mut readings = Vec::with_capacity(asked.len());
        for (session_id, unmaterialized, kickoff_owed) in &asked {
            let Some(session_id) = session_id else {
                readings.push(MemberReading::NoSessionHere);
                continue;
            };
            // A kickoff the mob holds owed is the member's own work, and
            // the mob holds it whatever the member's session has done with
            // it: the session's work is not read. The rule is for a member
            // this process holds, live or seated waiting for a wake. A
            // member another host serves is not read for it: its listed
            // entry carries its host's session, which no runtime here
            // holds, and it goes on to the read below, which answers that
            // its session is not here. Whether a runtime here holds the
            // session is asked once for every listed member with a
            // session: the answer is passed to the decision as it is (the
            // three facts are combined in the decision alone), and a
            // member the decision does not answer is read from that same
            // answer.
            let comms = self.session_service.comms_runtime(session_id).await;
            if owed_kickoff_is_busy_here(*kickoff_owed, *unmaterialized, comms.is_some()) {
                readings.push(MemberReading::Busy);
                continue;
            }
            readings.push(
                self.member_reading(
                    runtime,
                    session_id,
                    comms,
                    *unmaterialized,
                    store_reads_until,
                )
                .await,
            );
        }
        MembersStandingView::of_readings(&readings)
    }

    /// The named members' word for a mob that is not served (the module's
    /// rule for a mob that is not loaded). `unserved` is what the set holds
    /// of the id.
    ///
    /// Only a mob the set holds NOT LOADED is read: its stored roster, and
    /// for each named row the read of a member that was not woken. Every
    /// other state in which a mob of the id exists is one whose store may
    /// not be read now, and answers that no named member could be read. An
    /// id the set holds no mob of, and a mob this state destroyed, keep the
    /// set's word.
    pub(crate) async fn unserved_members_standing(
        &self,
        mob_id: &MobId,
        members: &[AgentIdentity],
        unserved: &HostedMobIdle,
    ) -> MembersStandingView {
        let not_readable =
            || MembersStandingView::unknown(vec![WireMobUnknownCause::SessionsNotReadable]);
        match unserved {
            HostedMobIdle::Absent | HostedMobIdle::Destroyed => {
                return MembersStandingView::of_unserved(unserved);
            }
            HostedMobIdle::Dormant | HostedMobIdle::DormantStopped => {}
            // Named one by one, so that a value added to the set's answers
            // does not compile here until it is given its arm.
            HostedMobIdle::Observed(_)
            | HostedMobIdle::Unloading
            | HostedMobIdle::Held
            | HostedMobIdle::Quarantined
            | HostedMobIdle::Loading
            | HostedMobIdle::Changed
            | HostedMobIdle::SetIncomplete => return not_readable(),
        }
        // The stored roster, read without loading the mob. `None` (the
        // mob's record changed since the set was read) and an error (the
        // store could not be read, or its journal owes a seat row a start
        // writes) are both a roster nothing here may speak for.
        let Ok(Some(rows)) = self.stored_members(mob_id).await else {
            return not_readable();
        };
        let Some(runtime) = self.runtime_adapter.as_ref() else {
            return MembersStandingView::unknown(vec![WireMobUnknownCause::NoRuntimeAdapter]);
        };
        let named: BTreeSet<&AgentIdentity> = members.iter().collect();
        let store_reads_until = Instant::now() + MEMBER_STORE_READ_BOUND;
        let mut readings = Vec::new();
        for row in rows
            .iter()
            .filter(|row| named.contains(&row.agent_identity))
        {
            readings.push(match (&row.bridge_session_id, row.retirement_started) {
                // A kickoff the journal holds owed is the member's own
                // work, whatever its session has done with it: a start
                // would wake the member for it. The session is not asked.
                (Some(_), false) if row.kickoff_owed => MemberReading::Busy,
                // A member of a mob that is not loaded was not woken since
                // its mob was loaded: read as one, live where this process
                // still holds its session.
                (Some(session_id), false) => {
                    let comms = self.session_service.comms_runtime(session_id).await;
                    self.member_reading(runtime, session_id, comms, true, store_reads_until)
                        .await
                }
                // A retirement that started and has not ended, or a row
                // with no session: nothing here says what the member holds.
                _ => MemberReading::NoSessionHere,
            });
        }
        MembersStandingView::of_readings(&readings)
    }

    /// One named member's session, read once. `comms`: the session
    /// service's answer for the session's comms runtime, asked by the
    /// caller, once for the member. `unmaterialized`: the mob machine holds
    /// the member seated and not materialized in this process.
    async fn member_reading(
        &self,
        runtime: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        comms: Option<std::sync::Arc<dyn meerkat_core::agent::CommsRuntime>>,
        unmaterialized: bool,
        store_reads_until: Instant,
    ) -> MemberReading {
        let Some(comms) = comms else {
            if !unmaterialized {
                // No session of the member lives in this process, and the
                // mob does not hold it here waiting for a wake: another
                // host serves it, or it is broken. Nothing here says what
                // it holds.
                return MemberReading::NoSessionHere;
            }
            // Not woken since its mob was loaded: it has no inbox in this
            // process, and what waits for it is a delivery the store
            // holds, which the store's answer counts.
            let own = stored_own_work(runtime, session_id, store_reads_until).await;
            return member_reading(Some(false), own);
        };
        let waiting = comms
            .peer_ingress_queue_snapshot()
            .await
            .ok()
            .map(|inbox| inbox.total_count != 0 || inbox.outstanding_claim.is_some());
        let own = match asked_own_work(|| runtime.session_quiescence_waiting(session_id, &comms))
            .await
        {
            OwnWork::NotRegistered => stored_own_work(runtime, session_id, store_reads_until).await,
            held => held,
        };
        member_reading(waiting, own)
    }
}

/// [`cold_own_work`] of `session_id`, a session the runtime does not hold:
/// the two reads, the store's under what is left of the bound for one
/// answer's store reads. Neither registers the session or wakes it.
async fn stored_own_work(
    runtime: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
    store_reads_until: Instant,
) -> OwnWork {
    let replay_outstanding = runtime.session_live_close_replay_outstanding(session_id);
    let remaining = store_reads_until.saturating_duration_since(Instant::now());
    let stored = if remaining.is_zero() {
        None
    } else {
        tokio::time::timeout(remaining, runtime.session_work_state(session_id))
            .await
            .ok()
            .and_then(Result::ok)
    };
    cold_own_work(replay_outstanding, stored)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lock_held() -> SessionQuiescenceRead {
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::SessionMapBusy)
    }

    /// THE ASK-AGAIN COUNT IS A CONSTANT. A session whose read answers that
    /// a lock is held is asked [`MEMBER_READ_ASKS`] times in all and then
    /// could not be read: `unknown` with the one cause, never `busy` or
    /// `idle` by guess. An answer that comes within the count is taken.
    #[tokio::test]
    async fn a_session_whose_read_finds_a_lock_held_is_asked_a_fixed_number_of_times() {
        assert_eq!(MEMBER_READ_ASKS, 3);
        let mut asks = 0;
        let never = asked_own_work(|| {
            asks += 1;
            std::future::ready(lock_held())
        })
        .await;
        println!("ROW a lock held at every ask: {never:?} after {asks} asks");
        assert_eq!(asks, MEMBER_READ_ASKS);
        assert_eq!(never, OwnWork::Unread);
        let view = MembersStandingView::of_readings(&[member_reading(Some(false), never)]);
        assert_eq!(
            json!(view),
            json!({
                "standing": "unknown",
                "causes": ["member_work_unvalidated"],
                "members_read": 0,
            })
        );

        let mut asks = 0;
        let at_last = asked_own_work(|| {
            asks += 1;
            std::future::ready(if asks < MEMBER_READ_ASKS {
                lock_held()
            } else {
                SessionQuiescenceRead::NotRegistered
            })
        })
        .await;
        assert_eq!((asks, at_last), (MEMBER_READ_ASKS, OwnWork::NotRegistered));
    }

    /// A LOCK WHOSE HOLDER WAITS FOR THE SCHEDULER IS NOT `unknown`. The
    /// holder of the lock is another task: it holds the lock across the
    /// first ask and lets go the first time the scheduler runs it. The
    /// read yields between its asks, so the holder runs, and the second
    /// ask takes the session's real word. (With no yield every ask would
    /// run before the holder does, and the member could not be read.)
    #[tokio::test]
    async fn a_lock_held_across_the_first_ask_is_let_go_at_the_yield() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let held = std::sync::Arc::new(AtomicBool::new(true));
        let holder = tokio::spawn({
            let held = std::sync::Arc::clone(&held);
            async move { held.store(false, Ordering::SeqCst) }
        });
        let mut asks = 0;
        let answered = asked_own_work(|| {
            asks += 1;
            std::future::ready(if held.load(Ordering::SeqCst) {
                lock_held()
            } else {
                SessionQuiescenceRead::NotRegistered
            })
        })
        .await;
        println!("ROW a lock held across the first ask: {answered:?} after {asks} asks");
        assert_eq!((asks, answered), (2, OwnWork::NotRegistered));
        holder.await.expect("the holder ran");
    }

    /// BUSY IS ONE UNDIVIDED FACT. A named member with only an entry
    /// waiting in its inbox and one with only work in its session give the
    /// same reading, and the answers over them are the same bytes; so is
    /// the answer over a member with both. An inbox that could not be read
    /// and a session that could not be read give the same `unknown`, with
    /// the one cause. Who sent a waiting entry is not an input of the
    /// reading at all.
    #[test]
    fn a_waiting_entry_and_a_run_are_the_same_busy_in_the_answer() {
        let waiting_only = member_reading(Some(true), OwnWork::Quiet);
        let run_only = member_reading(Some(false), OwnWork::Work);
        let both = member_reading(Some(true), OwnWork::Work);
        assert_eq!(waiting_only, MemberReading::Busy);
        assert_eq!(run_only, MemberReading::Busy);
        assert_eq!(both, MemberReading::Busy);
        let answers: Vec<String> = [waiting_only, run_only, both]
            .into_iter()
            .map(|busy| {
                json!(MembersStandingView::of_readings(&[
                    MemberReading::Quiet,
                    busy
                ]))
                .to_string()
            })
            .collect();
        println!("ROW a waiting entry, a run, both: {answers:?}");
        assert_eq!(answers[0], r#"{"members_read":2,"standing":"busy"}"#);
        assert!(answers.iter().all(|answer| *answer == answers[0]));

        let inbox_unread = member_reading(None, OwnWork::Quiet);
        let session_unread = member_reading(Some(false), OwnWork::Unread);
        assert_eq!(inbox_unread, MemberReading::Unread);
        assert_eq!(session_unread, MemberReading::Unread);
        // Work that is seen wins over a fact that could not be read.
        assert_eq!(member_reading(None, OwnWork::Work), MemberReading::Busy);
        assert_eq!(
            member_reading(Some(true), OwnWork::Unread),
            MemberReading::Busy
        );
    }

    /// WHICH KICKOFF A LOADED MOB HOLDS OWED. A kickoff its machine
    /// publishes at pending or starting is owed to the member; no kickoff,
    /// and one whose outcome is recorded, is not. They are the two phases
    /// the stored row marks (`StoredRosterMember::kickoff_owed`).
    #[test]
    fn a_kickoff_is_owed_at_pending_and_at_starting_alone() {
        let at = |phase: &str| -> meerkat_mob::MobMemberKickoffSnapshot {
            serde_json::from_value(json!({
                "phase": phase,
                "updated_at": { "secs_since_epoch": 0, "nanos_since_epoch": 0 },
            }))
            .expect("a kickoff snapshot")
        };
        let owed: Vec<(&str, bool)> = [
            "pending",
            "starting",
            "started",
            "callback_pending",
            "failed",
            "cancelled",
        ]
        .into_iter()
        .map(|phase| (phase, kickoff_is_owed(Some(&at(phase)))))
        .collect();
        println!(
            "ROW the kickoff phases a loaded mob holds owed: {owed:?}; no kickoff: {}",
            kickoff_is_owed(None)
        );
        assert_eq!(
            owed,
            [
                ("pending", true),
                ("starting", true),
                ("started", false),
                ("callback_pending", false),
                ("failed", false),
                ("cancelled", false),
            ]
        );
        assert!(!kickoff_is_owed(None));
    }

    /// WHICH LISTED MEMBER AN OWED KICKOFF MAKES BUSY. The decision over
    /// its three facts, all eight cases: a kickoff owed, the member seated
    /// and waiting with no session built here, a runtime here holding its
    /// session. Busy needs the kickoff owed and one of the other two. The
    /// case that tells this rule from "a kickoff owed is busy": owed, a
    /// session built, no runtime here holding it, which is what the listed
    /// entry of a member another host serves has.
    #[test]
    fn an_owed_kickoff_is_busy_only_for_a_member_held_here() {
        let mut table = Vec::new();
        for kickoff_owed in [false, true] {
            for unmaterialized in [false, true] {
                for runtime_here in [false, true] {
                    table.push((
                        (kickoff_owed, unmaterialized, runtime_here),
                        owed_kickoff_is_busy_here(kickoff_owed, unmaterialized, runtime_here),
                    ));
                }
            }
        }
        println!("ROW (kickoff owed, seated waiting, a runtime here) -> busy: {table:?}");
        assert_eq!(
            table,
            [
                ((false, false, false), false),
                ((false, false, true), false),
                ((false, true, false), false),
                ((false, true, true), false),
                ((true, false, false), false),
                ((true, false, true), true),
                ((true, true, false), true),
                ((true, true, true), true),
            ]
        );
    }

    /// THE WORD OVER THE NAMED MEMBERS. `idle` needs every named member
    /// read quiet and at least one read; one busy member is `busy` whatever
    /// the others are; a member that could not be read is `unknown` with
    /// its cause, and no member read is `unknown` with none.
    #[test]
    fn the_word_over_the_named_members() {
        use MemberReading::{Busy, NoSessionHere, Quiet, Unread};
        let word = |readings: &[MemberReading]| json!(MembersStandingView::of_readings(readings));
        assert_eq!(
            word(&[Quiet, Quiet]),
            json!({ "standing": "idle", "members_read": 2 })
        );
        assert_eq!(
            word(&[Quiet, Busy, Unread, NoSessionHere]),
            json!({ "standing": "busy", "members_read": 2 })
        );
        assert_eq!(
            word(&[Quiet, Unread]),
            json!({
                "standing": "unknown",
                "causes": ["member_work_unvalidated"],
                "members_read": 1,
            })
        );
        assert_eq!(
            word(&[NoSessionHere, Unread]),
            json!({
                "standing": "unknown",
                "causes": ["sessions_not_readable", "member_work_unvalidated"],
                "members_read": 0,
            })
        );
        assert_eq!(
            word(&[]),
            json!({ "standing": "unknown", "members_read": 0 })
        );
    }

    /// A MEMBER THAT WAS NOT WOKEN IS READ FROM THE STORE. For a session
    /// the runtime does not hold: nothing durable and no replay outstanding
    /// is a quiet member, read like any other, and the answer over it is
    /// the answer over a member read quiet from its live session, byte for
    /// byte. A close replay still outstanding is work whatever the store
    /// says. A registration that appeared since is a fact that could not
    /// be read here. A store that cannot tell, or was not asked or did not
    /// answer within the bound, leaves the session not readable: never
    /// quiet by guess.
    #[test]
    fn a_session_the_runtime_does_not_hold_is_read_from_what_the_store_holds() {
        use meerkat_runtime::RuntimeRecoveryWorkUnobserved as Unobserved;
        let quiet = cold_own_work(false, Some(SessionWorkState::Idle));
        assert_eq!(quiet, OwnWork::Quiet);
        // No inbox in this process: nothing waits there.
        let cold = MembersStandingView::of_readings(&[member_reading(Some(false), quiet)]);
        let live = MembersStandingView::of_readings(&[member_reading(Some(false), OwnWork::Quiet)]);
        println!("ROW a member not woken, nothing durable: {}", json!(cold));
        assert_eq!(
            json!(cold).to_string(),
            r#"{"members_read":1,"standing":"idle"}"#
        );
        assert_eq!(json!(cold).to_string(), json!(live).to_string());

        for stored in [
            Some(SessionWorkState::Idle),
            Some(SessionWorkState::Registered),
            Some(SessionWorkState::Unobserved(
                Unobserved::RecoveryScanUnsupported,
            )),
            None,
        ] {
            assert_eq!(cold_own_work(true, stored), OwnWork::Work, "{stored:?}");
        }
        assert_eq!(
            cold_own_work(false, Some(SessionWorkState::Registered)),
            OwnWork::Unread
        );
        for not_said in [
            Some(SessionWorkState::Unobserved(
                Unobserved::RecoveryScanUnsupported,
            )),
            Some(SessionWorkState::Unobserved(
                Unobserved::DeliveryListingUnsupported,
            )),
            None,
        ] {
            let own = cold_own_work(false, not_said);
            assert_eq!(own, OwnWork::NotRegistered, "{not_said:?}");
            let view = MembersStandingView::of_readings(&[member_reading(Some(false), own)]);
            assert_eq!(
                json!(view),
                json!({
                    "standing": "unknown",
                    "causes": ["sessions_not_readable"],
                    "members_read": 0,
                }),
                "{not_said:?}"
            );
        }
    }
}
