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
//! an outstanding claim) and the runtime's non-waiting read of the session.
//! A name that is no member is skipped.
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
//!   another kind. Nothing in the answer tells these apart: no cause, count
//!   or flag says whether an entry waits or a run is open, or who sent the
//!   entry.
//! - `unknown`, with causes: no named member was seen with work, and one
//!   could not be read. `sessions_not_readable`: a named member has no
//!   session registered on this host. `member_work_unvalidated`: a fact of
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
//! The runtime's read answers at once that a lock it does not wait for is
//! held. Such an answer is asked again, [`MEMBER_READ_ASKS`] times in all
//! and without waiting in between; a session that answered so every time
//! is one that could not be read.
//!
//! A mob that is not served answers the word the set holds for it
//! (`dormant`, `unloading`, `held`, ...), with no member read.

use std::collections::BTreeSet;

use meerkat_contracts::{WireMobStanding, WireMobUnknownCause};
use meerkat_core::agent::CommsRuntime as _;
use meerkat_core::service::SessionServiceCommsExt as _;
use meerkat_core::types::SessionId;
use meerkat_mob::{AgentIdentity, CommandAuthority, ControlScope, MobError, MobId};
use meerkat_runtime::{SessionQuiescenceRead, SessionQuiescenceUnavailable};

#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::{HostedMobIdle, MobMcpState, MobStandingWords, hosted_set};

/// How many times in all one member's session is asked while the runtime
/// answers that a lock it does not wait for is held.
pub(crate) const MEMBER_READ_ASKS: usize = 3;

/// The standing of the named members of one mob
/// ([`MobMcpState::members_standing`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct MembersStandingView {
    /// `busy`, `idle` or `unknown` for the named members of a served mob;
    /// for a mob that is not served, the word the set holds for the mob.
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

/// What was read of one named member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberReading {
    /// Its inbox and its session were read, and it has no work of its own.
    Quiet,
    /// It has work of its own: one fact, whatever the work is.
    Busy,
    /// It has no session registered on this host.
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
    /// The runtime holds no registration of the session.
    NotRegistered,
    /// The read could not say: a session whose durability is degraded, or
    /// an answer the read refuses for a reason asking again does not cure.
    Unread,
    /// A lock the read does not wait for was held: ask again.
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
/// answer is that a lock was held, with no wait in between. A session that
/// answered so every time could not be read.
fn asked_own_work(mut ask: impl FnMut() -> SessionQuiescenceRead) -> OwnWork {
    for _ in 0..MEMBER_READ_ASKS {
        match own_work(&ask()) {
            OwnWork::LockHeld => {}
            answered => return answered,
        }
    }
    OwnWork::Unread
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
        // One read of the set: the word of a mob that is not served, or a
        // clone of the served mob's handle for its roster. It is no lease
        // and no foreground owner, and is dropped once the roster is read.
        let handle = {
            let hosted = self.hosted.read().await;
            if let Some(unserved) =
                Self::unserved_mob_idle(&hosted, mob_id, self.hosted.all_mobs_known())
            {
                return MembersStandingView::of_unserved(&unserved);
            }
            match hosted.hosted(mob_id) {
                hosted_set::Hosted::Managed(store) => match store.handle() {
                    Some(handle) => {
                        handle
                            .clone()
                            .with_command_authority(CommandAuthority::principal(
                                self.console_principal.clone(),
                            ))
                    }
                    None => return MembersStandingView::of_unserved(&HostedMobIdle::Unloading),
                },
                _ => return MembersStandingView::of_unserved(&HostedMobIdle::Changed),
            }
        };
        let roster = handle.list_all_members().await;
        drop(handle);
        let Some(runtime) = self.runtime_adapter.as_ref() else {
            return MembersStandingView::unknown(vec![WireMobUnknownCause::NoRuntimeAdapter]);
        };
        let named: BTreeSet<&AgentIdentity> = members.iter().collect();
        let mut readings = Vec::with_capacity(named.len());
        for entry in roster
            .iter()
            .filter(|entry| named.contains(&entry.agent_identity))
        {
            readings.push(match entry.bridge_session_id() {
                Some(session_id) => self.member_reading(runtime, session_id).await,
                None => MemberReading::NoSessionHere,
            });
        }
        MembersStandingView::of_readings(&readings)
    }

    /// One named member's session, read once.
    async fn member_reading(
        &self,
        runtime: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
    ) -> MemberReading {
        let Some(comms) = self.session_service.comms_runtime(session_id).await else {
            return MemberReading::NoSessionHere;
        };
        let waiting = comms
            .peer_ingress_queue_snapshot()
            .await
            .ok()
            .map(|inbox| inbox.total_count != 0 || inbox.outstanding_claim.is_some());
        let own = asked_own_work(|| runtime.session_quiescence(session_id, &comms));
        member_reading(waiting, own)
    }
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
    #[test]
    fn a_session_whose_read_finds_a_lock_held_is_asked_a_fixed_number_of_times() {
        assert_eq!(MEMBER_READ_ASKS, 3);
        let mut asks = 0;
        let never = asked_own_work(|| {
            asks += 1;
            lock_held()
        });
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
            if asks < MEMBER_READ_ASKS {
                lock_held()
            } else {
                SessionQuiescenceRead::NotRegistered
            }
        });
        assert_eq!((asks, at_last), (MEMBER_READ_ASKS, OwnWork::NotRegistered));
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
}
