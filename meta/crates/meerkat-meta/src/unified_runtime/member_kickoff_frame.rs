//! The Console event of a member's own kickoff record.
//!
//! A mob records each phase of a member's kickoff in its journal
//! ([`MobEventKind::MemberKickoffUpdated`]). The reader of a mob's journal
//! hands each event here, and such a record becomes one event of that mob's
//! Console events under the member's own name. The Console log then holds a
//! member's kickoff whether or not a wired peer was told of it: the notices
//! of a kickoff go to the member's peers and are frames of their sessions,
//! and a spawn may send none.
//!
//! One record is one event. The event's id names the mob, the mob's
//! incarnation and the record's place in the journal: a journal names
//! nothing else by that place, and a mob that was destroyed and created again
//! under its id, whose journal counts from one again, is another incarnation.
//! So the record of a journal event the reader is shown twice (a stop before
//! its cursor was written, a launch that takes over from a candidate) is one
//! frame of the log, not two, and no frame of an earlier mob of the same id
//! stands in for a later one's.

use std::borrow::Cow;
use std::time::{Duration, UNIX_EPOCH};

use meerkat_mob::event::{MobEvent, MobEventKind};
use meerkat_mob::{
    AgentIdentity, MemberLifecycleSettlement, MobHandle, MobMemberKickoffPhase,
    MobMemberKickoffSnapshot,
};
use serde_json::{Map, Value, json};

use super::ConsoleEventStore;
use crate::console_contracts::ConsoleIdentityEventEnvelope;

/// The Console event type, and so the frame kind, of a member's kickoff
/// record: the name its journal event has on the structural event surface.
pub(crate) const MEMBER_KICKOFF_EVENT_TYPE: &str = "member_kickoff_updated";

/// How many events before the journal's end a reader begins that has no
/// place of its own in the journal (none stored, or one past the journal's
/// end). Such a reader used to begin at the end, and a kickoff the mob
/// recorded before the reader's subscription stood had no frame: the mob
/// runs before its reader's task is made, and the task subscribes when it
/// first runs. A mob's whole first journal lies inside this number; of a
/// longer journal the kickoffs further back have no frame.
pub(crate) const KICKOFF_TAIL_EVENTS: u64 = 1_024;

/// How old a pending record may be, by its own time, for the reader still to
/// wait for the mob to seat the member it is of ([`seat_of_the_kickoff`]).
/// A mob seats a member within its spawn; a pending record older than this
/// is of a seating that came long ago or never will.
const SEATED_WITHIN: Duration = Duration::from_secs(30);

/// Where the reader of a mob's journal writes the records of its members'
/// kickoffs, and how far back a reader with no place of its own looks for
/// them.
#[derive(Clone)]
pub(crate) struct KickoffRecords {
    console_events: ConsoleEventStore,
    tail_events: u64,
}

impl KickoffRecords {
    /// The records of the mob whose Console events `console_events` are:
    /// that is where they are written.
    pub(crate) fn of(console_events: ConsoleEventStore) -> Self {
        Self {
            console_events,
            tail_events: KICKOFF_TAIL_EVENTS,
        }
    }

    /// [`Self::of`] for a row that states the tail itself.
    #[cfg(test)]
    pub(crate) fn with_tail(console_events: ConsoleEventStore, tail_events: u64) -> Self {
        Self {
            console_events,
            tail_events,
        }
    }

    /// How many events before the journal's end a reader with no place of
    /// its own begins.
    pub(crate) fn tail_events(&self) -> u64 {
        self.tail_events
    }

    /// Write the record `event` holds, when it holds one
    /// ([`record_member_kickoff`]).
    pub(crate) async fn record(&self, handle: &MobHandle, event: &MobEvent) -> bool {
        record_member_kickoff(handle, &self.console_events, event).await
    }
}

/// What the roster says of the member a kickoff record is of, where its row
/// is still the row of that kickoff.
struct Seat {
    /// The identity the member is, where it is one: Meta's one answer
    /// ([`crate::member_comms_id::resolve_member_identity`]).
    identity: Option<String>,
    /// The member's role in its mob.
    role: String,
    /// The member's session, where it has one in this process.
    session_id: Option<String>,
}

#[cfg(test)]
tokio::task_local! {
    /// The roster reads this module makes inside one call of a row, for the
    /// rows that count what one record costs. A reader's own task sets no
    /// such scope and counts nothing.
    pub(crate) static ROSTER_READS: std::cell::Cell<usize>;
}

/// Append to `console_events`, the Console events of `handle`'s mob, the
/// event of the kickoff record `event` holds. An event that holds no kickoff
/// record appends nothing. Answers whether an event was appended: a record
/// whose event the store already holds is not appended again.
pub(crate) async fn record_member_kickoff(
    handle: &MobHandle,
    console_events: &ConsoleEventStore,
    event: &MobEvent,
) -> bool {
    record_member_kickoff_seated_within(handle, console_events, event, SEATED_WITHIN).await
}

/// [`record_member_kickoff`] with `seated_within` in place of
/// [`SEATED_WITHIN`], for a row that states the bound itself.
pub(crate) async fn record_member_kickoff_seated_within(
    handle: &MobHandle,
    console_events: &ConsoleEventStore,
    event: &MobEvent,
    seated_within: Duration,
) -> bool {
    let MobEventKind::MemberKickoffUpdated { member, kickoff } = &event.kind else {
        return false;
    };
    let seat = seat_of_the_kickoff(handle, member, kickoff, seated_within).await;
    console_events
        .append_envelope(envelope_of(
            handle.incarnation(),
            event,
            member,
            kickoff,
            seat.as_ref(),
        ))
        .await
}

/// The roster's row of `member`, where it is the row of the kickoff that
/// `kickoff` is a record of: the row's own kickoff carries the record's
/// objective. A mob registers each kickoff under an objective (the one the
/// spawn's spec names, a minted one otherwise) and drops a member's kickoff
/// at every new seating of the member, a respawn and a reset among them, so
/// a row of another seating carries another objective or no kickoff at all.
/// Only a caller that names one objective for a member's kickoff and for its
/// successor's makes the two one kickoff: a record of the first, read after
/// the successor is seated, is then read as the successor's.
///
/// The reader of a journal can be shown a record late (after a restart, or
/// as the launch that takes over from a candidate), and by then the member
/// may have been respawned or its name taken by another member. A row of
/// another kickoff says nothing of the member this record is of, so nothing
/// is read from it: the record's event then names no session, and its frame
/// is stored with no member witness. The same holds where the roster has no
/// row of the member, where it cannot be read, and for a record that names
/// no objective: two absent objectives are no match.
///
/// A record that is not a pending one costs one read of the roster, whatever
/// it answers: its kickoff's objective came into the roster with the pending
/// record before it, so a row that does not carry it is the row of another
/// seating, and is not asked for again.
///
/// A pending record can be read before its member is seated. A mob appends
/// it to its journal with the member's own row when it admits the spawn,
/// and adds the member to its roster later in that spawn; the reader is
/// shown the record as it is appended, and the mob goes on with other work
/// in between. So for a pending record whose row does not carry its
/// objective the reader waits for the mob's next publication and reads
/// again, for as long as the mob holds a spawn of the member in flight
/// ([`spawn_in_flight`]). A mob holds it in flight from before it admits the
/// spawn until the spawn has ended, by when the member is on the roster or
/// the spawn has failed: a row that does not carry the objective then never
/// will, and the record's frame has no witness.
///
/// `seated_within` is the wait's ceiling: a pending record that old by its
/// own time is not waited for. One that is already that old when it is
/// shown (one of a journal's tail, or shown again after a restart) is read
/// once.
async fn seat_of_the_kickoff(
    handle: &MobHandle,
    member: &AgentIdentity,
    kickoff: &MobMemberKickoffSnapshot,
    seated_within: Duration,
) -> Option<Seat> {
    let objective = kickoff.objective_id.as_ref()?;
    // Taken before the first read, so that a publication between a read and
    // the wait behind it is not missed.
    let mut published = handle.machine_state_changes();
    let read_again_until = seating_awaited_until(kickoff, seated_within);
    loop {
        // Read before the roster: a spawn that was not in flight before the
        // roster was read has seated its member by then, or never will.
        let in_flight = read_again_until.is_some() && spawn_in_flight(handle, member).await;
        #[cfg(test)]
        let _ = ROSTER_READS.try_with(|reads| reads.set(reads.get() + 1));
        let row = handle.get_member(member).await.ok().flatten();
        let of_this_kickoff = row
            .as_ref()
            .and_then(|row| row.kickoff.as_ref())
            .and_then(|current| current.objective_id.as_ref())
            == Some(objective);
        if of_this_kickoff && let Some(row) = row {
            return Some(Seat {
                identity: crate::member_comms_id::resolve_member_identity(
                    handle,
                    &row.agent_identity,
                    &row.labels,
                )
                .map(Cow::into_owned),
                role: row.role.to_string(),
                session_id: row.bridge_session_id().map(ToString::to_string),
            });
        }
        if !in_flight {
            return None;
        }
        let until = read_again_until?;
        match tokio::time::timeout_at(until, published.changed()).await {
            Ok(Ok(())) => {}
            // The record is old enough, or the mob's actor has ended and
            // publishes nothing further: the roster is as it will stay.
            Ok(Err(_)) | Err(_) => return None,
        }
    }
}

/// Whether `handle`'s mob holds a lifecycle operation of `member` in flight,
/// its spawn among them, in the state it last published: one read of that
/// state, with no command to the mob's actor and no wait. A mob opens a
/// spawn before it appends anything of it to its journal and closes it when
/// the spawn's activation has committed, after the member is on its roster,
/// or when the spawn is given up. A read that is refused, or of a mob whose
/// actor has ended, is of nothing in flight: there is no publication to wait
/// for.
async fn spawn_in_flight(handle: &MobHandle, member: &AgentIdentity) -> bool {
    matches!(
        handle
            .wait_member_lifecycle_settled(member, Duration::ZERO)
            .await,
        Ok(MemberLifecycleSettlement::StillInFlight)
    )
}

/// Until when the reader reads the roster again for `kickoff`, a record
/// whose row does not carry its objective: for a pending record, until it is
/// `seated_within` old by its own time; for any other record, and for a
/// pending record already that old, not at all. A record stamped later than
/// the clock reads now is as young as a record can be.
fn seating_awaited_until(
    kickoff: &MobMemberKickoffSnapshot,
    seated_within: Duration,
) -> Option<tokio::time::Instant> {
    if kickoff.phase != MobMemberKickoffPhase::Pending {
        return None;
    }
    let age = kickoff.updated_at.elapsed().unwrap_or(Duration::ZERO);
    let left = seated_within.checked_sub(age)?;
    (!left.is_zero()).then(|| tokio::time::Instant::now() + left)
}

/// The Console event of one kickoff record.
///
/// Its payload names the record's `phase`, the `error` of a record that has
/// one, the `objective_id` of the kickoff, when the mob wrote the record
/// (`updated_at_ms`, which is also the event's time) and the record's place
/// in the journal (`mob_event_cursor`). With the member's seat it also names
/// the member's `role` and its `session_id`: an event that names a session
/// is a frame with that session's member as its witness, which whoever may
/// view the member reads.
fn envelope_of(
    incarnation: meerkat_core::service::MobIncarnationId,
    event: &MobEvent,
    member: &AgentIdentity,
    kickoff: &MobMemberKickoffSnapshot,
    seat: Option<&Seat>,
) -> ConsoleIdentityEventEnvelope {
    let updated_at_ms = kickoff
        .updated_at
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .unwrap_or_else(|| event.timestamp.timestamp_millis().max(0) as u64);
    let mut data = Map::new();
    data.insert(
        "phase".to_string(),
        serde_json::to_value(kickoff.phase).unwrap_or(Value::Null),
    );
    if let Some(error) = kickoff.error.as_ref() {
        data.insert("error".to_string(), json!(error));
    }
    if let Some(objective) = kickoff.objective_id.as_ref() {
        data.insert("objective_id".to_string(), json!(objective));
    }
    data.insert("updated_at_ms".to_string(), json!(updated_at_ms));
    data.insert("mob_event_cursor".to_string(), json!(event.cursor));
    if let Some(seat) = seat {
        data.insert("role".to_string(), json!(seat.role));
        if let Some(session_id) = seat.session_id.as_ref() {
            data.insert("session_id".to_string(), json!(session_id));
        }
    }
    ConsoleIdentityEventEnvelope {
        event_id: format!(
            "member-kickoff:{}:{incarnation}:{}",
            event.mob_id.as_str(),
            event.cursor
        ),
        interaction_id: None,
        identity: seat
            .and_then(|seat| seat.identity.clone())
            // A member that is no identity, or whose seat is not read, is
            // named by what its roster id names: its own name, or, where the
            // id is a generated runtime alias, the identity that alias is
            // of. No Console event is keyed on an alias of one incarnation.
            .unwrap_or_else(|| {
                crate::member_comms_id::durable_identity_for_roster_member(member.as_str())
            }),
        event_type: MEMBER_KICKOFF_EVENT_TYPE.to_string(),
        timestamp_ms: updated_at_ms,
        data: Value::Object(data),
    }
}
