//! The standing of a mob whose members own other mobs, composed by the
//! surface that hosts them all.
//!
//! A mob's own observation reads its own members and nothing outside them.
//! A member of the mob may own a mob of its own (it created one and seated
//! members in it): those members stand as operations under the owning
//! member's session, the mob's actor cannot read another mob's work, and it
//! answers `unknown` with the cause `owned_mob_members_unread`. That answer
//! is the actor's and stays as it is. The surface hosts every one of those
//! mobs and can ask each of them: this module is that composition. Two
//! callers use it, through the one path
//! [`MobMcpState::standing_words_over_owned_mobs`]: `mob/standing`
//! ([`MobMcpState::mob_standing`]) and the agent tool that carries a mob's
//! standing ([`MobMcpState::mob_standing_for_agent`]).
//!
//! WHOSE VIEW. Every read that contributes to an answer is made under the
//! caller's own view ([`StandingCaller`]). `mob/standing` is the console
//! owner's, who may read every mob this state serves: the owner check is
//! each read's first statement. An agent's tool may have a mob read only
//! when its caller could read that mob with its own tools: it manages the
//! mob, and the mob's host hides none of its members from the caller. That
//! is asked of every mob of a read before each observation of it, in the
//! first round and again in the second.
//!
//! AN AGENT'S ANSWER NEVER MOVES WITH A MOB ITS CALLER MAY NOT VIEW, not
//! even with whether one exists. A mob below that the caller may not view
//! (or that this state does not serve now, so that its view cannot be
//! asked) is LEFT OUT of the read as if it were absent: it is not observed,
//! nothing is looked for below it, and it is no part of the tree. A mob
//! with such a mob below it is read by its own admission with the members
//! seated in the left-out mobs left out
//! ([`meerkat_mob::MobIdleObservation::without_seated_members`]): a member
//! it is seating or retiring is not counted as its work, and its unmatched
//! member operations are only those that name a member of a mob below that
//! was read. So a caller that may view none of the mobs below reads the
//! mob's own word, the same bytes with no mob below, with one and with
//! several, and while a member below is being seated, is seated or is
//! being retired; a caller that may view all of them reads the answer of
//! `mob/standing`; and a caller that may view some reads the composition
//! over those, the same bytes with and without the others. For that the
//! tool also looks below a mob whose own word shows a seated member in any
//! way (busy by a seating in flight, or the cause beside another one),
//! which the console owner's read has no need to; where every mob found
//! there is the caller's to view, that mob is read as the console owner's
//! read reads it. A caller that may not view the mob it asked about is
//! given that mob's own admission with every seated member left out, and
//! nothing is looked for below; so is a caller on a surface that refuses
//! the reads below a mob (its console principal is not the owner, or the
//! set stood down). That admission is given as it reads, but never as
//! `idle`: an `idle` of the tool is said of the mobs below that its caller
//! may view, and none of them was read. In place of `idle` the answer is
//! `unknown` with the one cause and no mark.
//!
//! Three things of a left-out mob can still show. `unstable`: an
//! observation answers it when what it read moved in every one of its
//! attempts; it names nothing and any member's activity can cause it. A
//! seating in flight: the runtime counts the members a session is seating
//! or retiring and does not say for which mob, so under a mob that has a
//! left-out mob below, a seating into a mob the caller may view is left
//! out too until that member is seated. And an operation that nothing
//! accounts for is left out beside a left-out mob, where without that mob
//! it would keep the answer `unknown`.
//!
//! THE RULE. A mob is read together with the mobs below it when its own
//! answer is `unknown` and its ONLY cause is `owned_mob_members_unread`,
//! or when its own answer is `idle` (the operation that makes its actor
//! name the cause lasts only as long as the registration of the session
//! that seated the member: once that session was registered anew, by an
//! unload and load of the mob or a restart, the actor reads `idle`
//! whatever the mob its member created is doing). An answer is composed
//! only over a tree the read COVERS: every mob below it (a mob one of its
//! members owns or created, or a mob a member of such a mob owns or
//! created, and so on) was read, its observation and its roster; each of
//! them stands idle, busy, or `unknown` with that one cause, by its own
//! observation; and for every mob of the tree that stands `unknown` with
//! that cause, the members of the mobs found below it account for EXACTLY
//! the operations its observation did not match. Over a covered tree:
//!
//! - the composed answer is `busy` when a mob below is busy;
//! - it is `idle` when no mob is busy and nothing moved while the mobs were
//!   read.
//!
//! A composed answer carries the mark with the mob's own words in it:
//! `unknown` with the cause, or `idle`.
//!
//! In every other case nothing is composed, `busy` included: a mob below
//! that stands stopped, closed or `unknown` by another cause, a mob that
//! was not read (it is not loaded), or one operation that nothing accounts
//! for. The answer is then
//! `unknown` with the cause and no mark, whatever the other mobs below are
//! doing: the mob's own answer unchanged where its actor named the cause,
//! and the same words given here where its actor read `idle` and a mob
//! was found below it. The two cannot be told apart, and need not be: the
//! same mobs in the same state answer the same before and after the
//! seating session was registered anew. A mob that reads `idle` with no
//! mob found below it answers for itself: a bare `idle`.
//!
//! The inputs are typed reads, and nothing is kept here: each mob's own
//! observation, each mob's roster, the owner session a mob records, a
//! mob's creation record, and the runtime's read of a member session (the
//! read the mob's own scan makes). Nothing here decides what a mob's
//! observation means: a mob stands idle, busy or unknown as its actor
//! said.
//!
//! WHICH MOBS ARE BELOW A MOB ([`MobMcpState::mobs_below`]). Three facts
//! say it. A served mob records its owner: it is below when that session is
//! the session of a member on the roster, and that fact alone speaks for
//! it. Every mob records, once, at its creation, who created it: a mob
//! this state knows that has no owner fact to read (it is not loaded, is
//! being loaded or is held) is below when the session its creation record
//! names is the session of a member on the roster. And a mob a member
//! created records that member too (the mob it sat in, that mob's
//! incarnation, its identity): where the record names this mob as it is
//! now, the created mob is below it through the member, found by the
//! session a member of that identity has NOW, at any generation. A
//! member's session is replaced when it is respawned and neither fact is
//! written again, so only the member says whose the mob is after that. The
//! first fact
//! is the mob's own, read from its handle; the creation record is durable
//! and is
//! read without loading the mob (from what the set's record keeps, or by
//! one open of a dormant store, which builds no actor and restores no
//! member).
//!
//! A MOB WHOSE CREATOR IS SEATED NO LONGER (its record names this mob as
//! it is now, and no member of that identity is on the roster) hangs under
//! the mob and under no member of it. The walk reads a mob under the
//! session that owns it and has no shape for such a mob, so it is not
//! read: for as long as it exists unfinished nothing is composed, `busy`
//! included, and the mob that was asked about answers `unknown`, never
//! `idle`, with the surface's own cause `created_mob_creator_not_seated`
//! beside the causes that stand, and with that mob's id. Below a mob that
//! was not asked about, such a mob leaves the tree uncovered. An agent's
//! tool is told of it only when its caller may view it; otherwise it is
//! left out, the same bytes with and without it. A mob that reads busy by
//! itself stays `busy`: nothing is looked for below it.
//!
//! A mob that is below and not loaded is not read: nothing is
//! loaded to answer, a mob that is not loaded is not called quiet, and
//! the answer stays `unknown`. A mob below that was read and has finished
//! (completed or destroyed) takes no more work and holds none: it is left
//! out of the tree, so a mob whose only mobs below have finished answers
//! for itself. Nothing is looked for below a finished mob either: its
//! members have ended, and a mob one of them created has no creator on a
//! roster any more. A mob that reads `unknown` with the cause while a
//! finished mob's members still stand under one of its sessions keeps that
//! answer: nothing accounts for those operations. Four limits: a mob this
//! state holds no
//! record of (another host serves it, or this host has not read its
//! stores yet) is not found; a mob whose creation record names no session
//! (a host's own create, a creator that was ambiguous, a store from
//! before the record existed) or cannot be read is below no mob and
//! changes no other mob's answer; a mob a host built for a member's
//! session with no creation record that names the member has only its
//! owner to say whose it is, so after that member was respawned it is
//! below no mob; and a member that a session seated in a
//! mob it neither owns nor created is tied to that session only by its
//! operation, so after the session was registered anew that mob is not
//! found from it.
//!
//! EXACT ACCOUNTING, BY IDENTITY. The observation carries the number of
//! member operations it did not match. The surface reads the member
//! operations standing under each roster session and counts the ones that
//! name, as their child, a session that is no member of the mob itself and
//! is a member of a mob that one of the mob's members owns. Each of those
//! is an operation the observation did not match, so the two numbers are
//! equal exactly when every unmatched operation is a member of an owned
//! mob. An operation that names no session, a session of no read mob, or a
//! member of a mob that no member of this mob owns, makes them differ.
//!
//! TWO ROUNDS OVER THE WHOLE TREE. One mob read idle and then another read
//! idle do not say that both were quiet at one instant: work can leave the
//! first after its read and reach the second before its own. So the
//! composition reads as a mob's own scan reads its members, in two rounds.
//! In the first round every mob of the tree is observed, and what only
//! moves forward in each of its member sessions is taken down (the
//! counters of the session's inbox, its registration in the runtime, the
//! runtime's quiescence generation and the member operations standing
//! under it), with a mark on the mob machine's published state and the
//! mark of the mob's guarded work (the number of work guards its actor ever
//! handed out, which only grows, taken only while none of them is open). In
//! the second round every mob is observed again and the same facts are
//! taken again. The answer is `idle` only if, for every mob, the same actor
//! answered both rounds and still serves the mob, both observations are
//! equal, every forward-only fact is equal, the mob machine published no
//! state in between, and no work guard was open at either reading or taken
//! between them (the comparison the mob's own scan makes between its two
//! passes). Each mob then held still from its first set of
//! facts to its second, and all those intervals contain the instant
//! between the two rounds. `busy` needs one witness over a covered tree: a
//! mob below that reads busy in either round. The tree is covered by the
//! first round's reads; a second round that ran has to observe every mob
//! again, and one it could not observe again composes nothing, `busy`
//! included. A busy mob is a leaf of the
//! read: its roster is read, for the accounting of the mob above it, and
//! nothing below it is. The mob that was asked about answers for itself by
//! its FIRST observation only: its second observation is compared with the
//! first and is no answer of its own. A mob that turned busy, idle or
//! anything else between the rounds therefore composes no `idle` in that
//! read and no `busy` from its own change: it answers its first
//! observation, and the next read says what it turned into. One answer is
//! composed all the same: a mob below that was seen busy in a round that
//! was read is a witness whatever the asked mob's second observation says,
//! and the read answers `busy`.
//!
//! A mob met twice in one read (sessions on two rosters of the tree own or
//! created it, or the ownership runs in a circle) ends the read with
//! nothing composed.

use std::collections::{BTreeSet, VecDeque};

use futures::FutureExt as _;
use meerkat_core::agent::CommsRuntime as _;
use meerkat_core::ops_lifecycle::OperationSource;
use meerkat_core::service::{MobIncarnationId, SessionServiceCommsExt as _};
use meerkat_core::types::SessionId;
use meerkat_mob::{
    AgentIdentity, CommandAuthority, ControlScope, MobActorTaskWatch, MobError, MobHandle, MobId,
    MobIdleObservation, MobMachineStateChanges, MobProvenance, MobStanding, MobUnknownCause,
};

#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::{HostedMobIdle, HostedMobIdleAsked, MobMcpState, MobStandingWords, hosted_set};

/// Who asks for one standing: under whose view every read of it is made.
#[derive(Clone, Copy)]
pub(crate) enum StandingCaller<'a> {
    /// `mob/standing`: the console owner, who may read every mob this state
    /// serves. The owner check is the first statement of each read.
    ConsoleOwner,
    /// An agent's mob tool, after its own admission over the mob it asked
    /// about. A mob contributes to the answer only when the tool's caller
    /// may view it ([`crate::AgentMobToolSurface::may_view_for_standing`]),
    /// which is asked of every mob of the read before each observation of
    /// it.
    Agent(&'a crate::AgentMobToolSurface),
}

/// What the composition answers in place of a mob's own `unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposedStanding {
    /// Every mob below was read and stands idle, their members account for
    /// exactly the operations the mob did not match, and nothing moved.
    Idle,
    /// Every mob below was read, their members account for exactly the
    /// operations the mob did not match, and a mob below is busy.
    Busy,
}

/// What a mob's own observation says, as far as the composition tells the
/// answers apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnReading {
    Idle,
    Busy,
    /// `unknown`, and the only cause is `owned_mob_members_unread`: this
    /// many member operations standing under the mob's sessions are no
    /// members of the mob.
    OwnedMembersUnread(usize),
    /// Any other answer. Nothing composes it.
    Other,
}

fn own_reading(observation: &MobIdleObservation) -> OwnReading {
    match observation.standing() {
        MobStanding::Idle => OwnReading::Idle,
        MobStanding::Busy => OwnReading::Busy,
        MobStanding::Unknown(unread)
            if unread.causes().eq([MobUnknownCause::OwnedMobMembersUnread]) =>
        {
            OwnReading::OwnedMembersUnread(unread.owned_mob_members_unread)
        }
        _ => OwnReading::Other,
    }
}

/// One mob of the tree, as the two rounds read it. The first entry of a
/// tree is the mob that was asked about; every other entry is a mob found
/// below an earlier entry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct TreeMob {
    /// The session of an earlier entry's roster that the mob was found by:
    /// the owner it records, or the creator its creation record names.
    /// `None` for the mob that was asked about: whose it is plays no part.
    owner: Option<SessionId>,
    /// The mob's own observation in the first round. `None` when its actor
    /// gave none (the mob is not served, or its actor refused the read).
    first: Option<MobIdleObservation>,
    /// The sessions of the mob's members. `None` when the roster was not
    /// read, or a member has no session here.
    roster: Option<BTreeSet<SessionId>>,
    /// For every member operation standing under a session of the roster:
    /// the session of the child it names, `None` when it names none.
    standing: Vec<Option<SessionId>>,
    /// The mob's own observation in the second round.
    second: Option<MobIdleObservation>,
    /// Between its two rounds the mob held still: the same actor answered
    /// both and still serves the mob, every forward-only fact of every
    /// member session was read both times and is equal, and the mob machine
    /// published no state.
    held_still: bool,
    /// An agent's read found a mob below this one that its caller may not
    /// view, and left it out. The mob is then read with the members seated
    /// in the left-out mobs left out ([`leave_out_hidden`]).
    hidden_below: bool,
    /// A mob below this one was found by no session of the roster: the
    /// member that created it is seated and has no session here. The walk
    /// has no session to read it under, so the tree is not covered.
    unread_below: bool,
    /// The mobs below this one whose creator is seated no longer
    /// ([`MobsBelow::creator_not_seated`]), as the caller is given them:
    /// each still exists and has not finished. They hang under the mob and
    /// under no member of it, the walk does not read them, and the tree is
    /// not covered.
    creator_not_seated: Vec<MobId>,
}

/// What [`MobMcpState::mobs_below`] found below one mob.
#[derive(Debug, Default)]
struct MobsBelow {
    /// The mobs the walk reads: each with the session of the roster it was
    /// found by.
    found: Vec<(MobId, SessionId)>,
    /// The mobs whose creation record names a member that is seated on the
    /// roster now and has no session here.
    without_session: Vec<MobId>,
    /// The mobs whose creation record names the mob, at the incarnation it
    /// has now, and a member that is on its roster no longer.
    creator_not_seated: Vec<MobId>,
}

/// The operations standing under the sessions of `mob` that name a member
/// of a mob of `tree` found below it: a session that is no member of `mob`
/// itself and is on the roster of a mob that a session of `roster` (the
/// roster of `mob`) owns or created.
fn accounted_below(tree: &[TreeMob], mob: &TreeMob, roster: &BTreeSet<SessionId>) -> usize {
    let owned_members: BTreeSet<&SessionId> = tree
        .iter()
        .filter(|other| {
            other
                .owner
                .as_ref()
                .is_some_and(|owner| roster.contains(owner))
        })
        .filter_map(|other| other.roster.as_ref())
        .flatten()
        .collect();
    mob.standing
        .iter()
        .flatten()
        .filter(|child| !roster.contains(*child) && owned_members.contains(*child))
        .count()
}

/// The tree as the caller of an agent's tool is given it. Every mob that a
/// mob was left out below ([`TreeMob::hidden_below`]) reads, in both
/// rounds, as its own admission with the members seated in the left-out
/// mobs left out: its unmatched member operations are the ones that name a
/// member of a mob below that was read (none, when its roster or its member
/// sessions were not read), and a member it is seating or retiring is not
/// counted as its work. A tree no mob was left out of is unchanged.
fn leave_out_hidden(tree: &mut [TreeMob]) {
    let kept: Vec<Option<usize>> = tree
        .iter()
        .map(|mob| {
            mob.hidden_below.then(|| {
                mob.roster
                    .as_ref()
                    .map_or(0, |roster| accounted_below(tree, mob, roster))
            })
        })
        .collect();
    for (mob, kept) in tree.iter_mut().zip(kept) {
        if let Some(kept) = kept {
            mob.first = mob.first.map(|read| read.without_seated_members(kept));
            mob.second = mob.second.map(|read| read.without_seated_members(kept));
        }
    }
}

/// Whether the first round covers the tree: every mob of it was observed
/// and its roster read, the mob that was asked about reads idle or
/// `unknown` with only the owned members unread, every mob below it reads
/// idle, busy or `unknown` with only that cause, and for each mob that
/// reads `unknown` the members of the mobs found below it account for
/// exactly the operations it did not match. Nothing is composed over a
/// tree that is not covered.
fn first_round_covers(tree: &[TreeMob]) -> bool {
    tree.iter().enumerate().all(|(at, mob)| {
        // A mob below that the walk did not read leaves the tree
        // uncovered.
        if mob.unread_below || !mob.creator_not_seated.is_empty() {
            return false;
        }
        let (Some(first), Some(roster)) = (mob.first.as_ref(), mob.roster.as_ref()) else {
            return false;
        };
        match own_reading(first) {
            // An idle mob matched every operation under its sessions:
            // nothing of it is left to account for.
            OwnReading::Idle => true,
            // The mob that was asked about answers for itself when it
            // reads busy.
            OwnReading::Busy => at > 0,
            OwnReading::OwnedMembersUnread(unmatched) => {
                accounted_below(tree, mob, roster) == unmatched
            }
            OwnReading::Other => false,
        }
    })
}

/// The observations of the mobs below the one that was asked about, of
/// both rounds.
fn observed_below(tree: &[TreeMob]) -> impl Iterator<Item = OwnReading> + '_ {
    tree.iter()
        .skip(1)
        .flat_map(|mob| [mob.first.as_ref(), mob.second.as_ref()])
        .flatten()
        .map(own_reading)
}

/// The composition's one decision, over what the two rounds read. `None`:
/// nothing is composed. The mob that was asked about reads `unknown` with
/// only the owned members unread, or idle with a mob found below it; a mob
/// with no mob below it answers for itself.
fn compose(tree: &[TreeMob]) -> Option<ComposedStanding> {
    let asked = tree.first()?;
    match own_reading(asked.first.as_ref()?) {
        OwnReading::OwnedMembersUnread(_) => {}
        OwnReading::Idle if tree.len() > 1 => {}
        _ => return None,
    }
    // Nothing is composed over a tree the read does not cover, and a mob
    // below that reads anything but idle, busy or the one cause, in either
    // round, leaves the tree uncovered.
    if !first_round_covers(tree) || observed_below(tree).any(|read| read == OwnReading::Other) {
        return None;
    }
    // The second round, once it ran, has to observe every mob of the tree
    // again: a mob it could not observe (it is no longer served, or its
    // actor refused the read) leaves the tree uncovered in that round, also
    // beside a busy mob.
    let second_round_ran = tree.iter().any(|mob| mob.second.is_some());
    if second_round_ran && tree.iter().any(|mob| mob.second.is_none()) {
        return None;
    }
    // Over a covered tree busy needs one witness: a mob below that reads
    // busy in either round.
    if observed_below(tree).any(|read| read == OwnReading::Busy) {
        return Some(ComposedStanding::Busy);
    }
    let held_still = tree
        .iter()
        .all(|mob| mob.held_still && mob.first.is_some() && mob.first == mob.second);
    held_still.then_some(ComposedStanding::Idle)
}

/// The words of a mob for an agent's tool where NOTHING BELOW COULD BE
/// LOOKED AT: this state refused a read below, or the tool's caller may
/// not view the mob it asked about. They are the mob's own admission with
/// the members its members seat left out, so they do not move with a mob
/// below: whether one exists, has a member, or is gaining or losing one.
/// And they are never `idle`: an `idle` of the tool is said of the mobs
/// below that its caller may view
/// ([`crate::agent_tools::MOB_STANDING_COVERS`]), and none of them was
/// read. In place of `idle` they say what this surface says wherever what
/// is below a mob was not read: `unknown` with the one cause
/// `owned_mob_members_unread`, the mob's own counts and no mark.
fn words_with_nothing_read_below(observation: &MobIdleObservation) -> MobStandingWords {
    let own = observation.without_seated_members(0);
    if own_reading(&own) == OwnReading::Idle {
        MobStandingWords::created_mobs_unread(&own)
    } else {
        MobStandingWords::of_observation(&own)
    }
}

/// What only moves forward in one member session, as the mob's own scan
/// reads it: two reads that are equal describe one unchanged session.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SessionWitness {
    /// The session has no comms runtime in this process: a member the mob
    /// machine holds dormant. Its wake is a state the machine publishes.
    NoCommsRuntime,
    /// The runtime holds no registration of the session.
    NotRegistered { inbox: [u64; 4] },
    Registered {
        /// Entries ever enqueued, entries handed off, claims acquired and
        /// runtime handovers of the session's inbox.
        inbox: [u64; 4],
        registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
        /// The runtime's quiescence generation.
        generation: u64,
        /// The member operations standing under the session.
        standing: Vec<meerkat_runtime::StandingMemberOperation>,
    },
}

/// The order in which one read meets the mobs of the tree: the mob that
/// was asked about, then, breadth first, the mobs found under each mob that
/// was read. A mob enters once.
#[derive(Debug)]
struct TreeWalk {
    met: Vec<MobId>,
    next: VecDeque<(MobId, Option<SessionId>)>,
}

/// A mob the walk was about to read a second time: sessions on two rosters
/// of the read own or created it, or the ownership runs in a circle. What
/// was read is no tree.
#[derive(Debug, PartialEq, Eq)]
struct MetTwice(MobId);

impl TreeWalk {
    fn from_asked(mob_id: &MobId) -> Self {
        Self {
            met: Vec::new(),
            next: VecDeque::from([(mob_id.clone(), None)]),
        }
    }

    /// The next mob to read, with the session it was found by (`None` for
    /// the mob that was asked about). `Ok(None)` once every mob that was
    /// found has been read.
    fn next_mob(&mut self) -> Result<Option<(MobId, Option<SessionId>)>, MetTwice> {
        let Some((mob_id, owner)) = self.next.pop_front() else {
            return Ok(None);
        };
        if self.met.contains(&mob_id) {
            return Err(MetTwice(mob_id));
        }
        self.met.push(mob_id.clone());
        Ok(Some((mob_id, owner)))
    }

    /// The mobs found under the mob that was read last: each with the
    /// session of that mob's roster which owns it.
    fn found(&mut self, owned: Vec<(MobId, SessionId)>) {
        self.next
            .extend(owned.into_iter().map(|(owned, owner)| (owned, Some(owner))));
    }
}

/// One mob of the tree while it is read: what the decision reads, and what
/// the second round needs to read the same mob again.
struct TreeRead {
    mob_id: MobId,
    mob: TreeMob,
    /// What the second round compares: the actor that answered the first
    /// round, the mark on the machine's published state, the mark of the
    /// mob's guarded work, and the member sessions with their forward-only
    /// facts. `None` when the first round could not take them.
    held: Option<FirstRound>,
}

/// How much of one mob's members the first round reads, by what the mob's
/// own observation said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MembersRead {
    /// Idle, or `unknown` with only the owned members unread: the roster,
    /// the facts of each member session, and the mobs below it.
    WithMobsBelow,
    /// Busy: the roster alone.
    RosterOnly,
}

/// Whether a mob's own word shows a member that one of its members seats,
/// is seating or is retiring in another mob: the word of its own admission
/// with those members left out is another one.
fn seated_members_show(observation: &MobIdleObservation) -> bool {
    observation.without_seated_members(0).standing() != observation.standing()
}

/// What one read found below the mob that was asked about.
enum OwnedTree {
    /// The caller may not view the mob that was asked about: nothing was
    /// looked for below it.
    NotLooked,
    /// Mobs were found below and what was read is no tree to compose over:
    /// a mob was met twice, or the caller's view of a mob that was read was
    /// withdrawn before the second round. With it, the first observation of
    /// the mob that was asked about, as the caller is given it
    /// ([`leave_out_hidden`]), and the mobs below it whose creator is
    /// seated no longer ([`TreeMob::creator_not_seated`]).
    NothingComposed {
        own: MobIdleObservation,
        creator_not_seated: Vec<MobId>,
    },
    /// The mobs that were read, the mob that was asked about first, as the
    /// caller is given them ([`leave_out_hidden`]).
    Read(Vec<TreeMob>),
}

/// The session a mob's creation record names as its creator: the member's
/// session of a create a member made or a host made for it, or the bare
/// session of a create no roster named. `None` for a record that names no
/// session (a host's own create, a creator that was ambiguous, a store
/// from before the record existed) and for a kind this crate does not
/// know: such a mob is below no mob.
fn creator_session(creation: &MobProvenance) -> Option<&SessionId> {
    match creation {
        MobProvenance::Member { owner_session, .. }
        | MobProvenance::OperatorMember { owner_session, .. } => Some(owner_session),
        MobProvenance::Session { session_id } | MobProvenance::OperatorSession { session_id } => {
            Some(session_id)
        }
        _ => None,
    }
}

struct FirstRound {
    actor: MobActorTaskWatch,
    changes: MobMachineStateChanges,
    /// [`MobHandle::guarded_work_quiet_mark`] at the first round: `None`
    /// while a work guard of the mob was open.
    guards: Option<u64>,
    sessions: Vec<SessionId>,
    witness: Vec<SessionWitness>,
}

impl MobMcpState {
    /// The words of `mob/standing` for `mob_id`: the mob's own observation
    /// ([`Self::mob_idle_observation`]), and, where that observation reads
    /// idle or names only the members of the mobs its members own, the
    /// answer over the mobs below it (the module's rule). Every mob is
    /// read as [`Self::mob_idle_observation`] reads it: nothing is loaded
    /// or closed, the one thing opened is a dormant store whose creation
    /// record the set has not read yet (once; the set keeps it), and the
    /// console owner's check is each read's first statement. `Err` is a
    /// read's own refusal: the owner check, or a set that stood down.
    pub(crate) async fn mob_standing_over_owned_mobs(
        &self,
        mob_id: &MobId,
    ) -> Result<MobStandingWords, MobError> {
        match self.mob_idle_observation_served(mob_id).await? {
            (HostedMobIdleAsked::Answered(HostedMobIdle::Observed(observation)), Some(actor)) => {
                self.standing_words_over_owned_mobs(
                    mob_id,
                    &observation,
                    actor,
                    StandingCaller::ConsoleOwner,
                )
                .await
            }
            (HostedMobIdleAsked::Answered(observed), _) => Ok(MobStandingWords::of(&observed)),
            (HostedMobIdleAsked::ActorRefused(_), _) => Ok(MobStandingWords::unanswered(
                meerkat_contracts::WireMobUnknownCause::ObservationFailed,
            )),
        }
    }

    /// The standing an agent's mob tool carries for the mob `handle`
    /// serves, which the tool's own admission resolved: the answer of
    /// `mob/standing`, composed by the same rule through the same path
    /// ([`Self::standing_words_over_owned_mobs`]), under the view of the
    /// tool's caller ([`StandingCaller::Agent`]) and within the one bound
    /// ([`crate::MOB_STANDING_ANSWER_BOUND`]) over all its reads.
    ///
    /// The mob that was asked about is observed through `handle`, as the
    /// caller's admission allows, never through the id again. An actor that
    /// refuses the read answers `unknown` with `observation_failed`; a read
    /// that is not answered within the bound, the reads of the mobs below
    /// included, answers `unknown` with `observation_timed_out`; neither
    /// has counts. A read below that this state refuses (its console
    /// principal is not the owner, or the set stood down) composes nothing,
    /// and nothing below was looked at: the answer is then the mob's own
    /// admission with every seated member left out, never `idle`
    /// ([`words_with_nothing_read_below`]).
    ///
    /// The view's sentence says what an agent's answer covers: the mobs
    /// below that its caller may read, in the same words whether a mob was
    /// left out or not.
    pub(crate) async fn mob_standing_for_agent(
        &self,
        mob_id: &MobId,
        handle: &MobHandle,
        tools: &crate::AgentMobToolSurface,
    ) -> crate::MobStandingView {
        use meerkat_contracts::WireMobUnknownCause as Cause;
        let asked = async {
            let actor = handle.actor_task_watch();
            let Ok(observation) = handle.observe_idle().await else {
                return MobStandingWords::unanswered(Cause::ObservationFailed);
            };
            self.standing_words_over_owned_mobs(
                mob_id,
                &observation,
                actor,
                StandingCaller::Agent(tools),
            )
            .await
            // A read below that this state refuses is one whose view could
            // not be asked: the caller's answer does not move with the
            // mobs below, and it is not `idle`.
            .unwrap_or_else(|_| words_with_nothing_read_below(&observation))
        };
        tokio::time::timeout(crate::MOB_STANDING_ANSWER_BOUND, asked)
            .await
            .unwrap_or_else(|_| MobStandingWords::unanswered(Cause::ObservationTimedOut))
            .into_view_for_agent()
    }

    /// The one path of a standing that may be composed: the words of
    /// `observation`, the own observation of `mob_id` that `actor` answered,
    /// and, where it reads idle or names only the members of the mobs its
    /// members own, the answer over the mobs below it under `caller`'s view
    /// (the module's rule). `Err` is a refusal of a read below.
    async fn standing_words_over_owned_mobs(
        &self,
        mob_id: &MobId,
        observation: &MobIdleObservation,
        actor: MobActorTaskWatch,
        caller: StandingCaller<'_>,
    ) -> Result<MobStandingWords, MobError> {
        let own = own_reading(observation);
        // An agent's tool also looks below a mob whose own word shows a
        // member that one of its members seats (the cause, or a seating or
        // retirement in flight), whatever else that word says: a mob below
        // that is not the caller's to view is left out, and with it those
        // members.
        let shows_seated_members =
            matches!(caller, StandingCaller::Agent(_)) && seated_members_show(observation);
        if !matches!(own, OwnReading::Idle | OwnReading::OwnedMembersUnread(_))
            && !shows_seated_members
        {
            return Ok(MobStandingWords::of_observation(observation));
        }
        // What stands where nothing is composed, over the mob's observation
        // as the caller is given it: its `unknown` as it is; and in place
        // of its `idle`, once a mob was found below it, `unknown` with the
        // one cause.
        let uncomposed = |own: &MobIdleObservation, found_below: bool| {
            if found_below && own_reading(own) == OwnReading::Idle {
                MobStandingWords::created_mobs_unread(own)
            } else {
                MobStandingWords::of_observation(own)
            }
        };
        Ok(
            match self
                .read_owned_tree(mob_id, observation, actor, caller)
                .await?
            {
                // The caller may not view the mob it asked about: its own
                // admission with every seated member left out, never
                // `idle`.
                OwnedTree::NotLooked => words_with_nothing_read_below(observation),
                OwnedTree::NothingComposed {
                    own,
                    creator_not_seated,
                } => uncomposed(&own, true).beside_mobs_without_seated_creator(creator_not_seated),
                OwnedTree::Read(mut tree) => {
                    let (own, unread_below, creator_not_seated) = match tree.first_mut() {
                        Some(asked) => (
                            asked.first.unwrap_or(*observation),
                            asked.unread_below,
                            std::mem::take(&mut asked.creator_not_seated),
                        ),
                        None => (*observation, false, Vec::new()),
                    };
                    // A mob below whose creator is seated no longer is read
                    // by nothing here: nothing is composed beside one.
                    match compose(&tree).filter(|_| creator_not_seated.is_empty()) {
                        Some(composed) => MobStandingWords::composed(&own, composed),
                        None => uncomposed(&own, tree.len() > 1 || unread_below)
                            .beside_mobs_without_seated_creator(creator_not_seated),
                    }
                }
            },
        )
    }

    /// Whether `caller` may have `mob_id` read now for the standing it
    /// asked for. The console owner may: the owner check is the first
    /// statement of each read. An agent's tool may when its caller may view
    /// the mob, and never a mob this state does not serve now.
    async fn viewed_by(&self, caller: StandingCaller<'_>, mob_id: &MobId) -> bool {
        match caller {
            StandingCaller::ConsoleOwner => true,
            StandingCaller::Agent(tools) => match self.served_handle(mob_id).await {
                Some(handle) => tools.may_view_for_standing(mob_id, &handle).await,
                None => false,
            },
        }
    }

    /// A clone of the set's own handle of `mob_id`, while the set serves
    /// the mob. No lease and no foreground owner: the caller drops it.
    async fn served_handle(&self, mob_id: &MobId) -> Option<MobHandle> {
        let hosted = self.hosted.read().await;
        match hosted.hosted(mob_id) {
            hosted_set::Hosted::Managed(store) => store.handle().cloned(),
            _ => None,
        }
    }

    /// The two rounds over `mob_id` and every mob below it. `observation`
    /// is the first round's observation of `mob_id` itself, answered by
    /// `actor`. Every mob is read under `caller`'s view: a mob below that
    /// an agent's tool may not view is left out before it is observed, and
    /// the mob it was found below is marked ([`TreeMob::hidden_below`]).
    /// What is returned is the tree as the caller is given it
    /// ([`leave_out_hidden`]).
    async fn read_owned_tree(
        &self,
        mob_id: &MobId,
        observation: &MobIdleObservation,
        actor: MobActorTaskWatch,
        caller: StandingCaller<'_>,
    ) -> Result<OwnedTree, MobError> {
        let mut tree: Vec<TreeRead> = Vec::new();
        let mut walk = TreeWalk::from_asked(mob_id);
        let mut asked = Some((*observation, actor));
        // What the caller is given of the mobs read so far.
        let given = |tree: &[TreeRead]| {
            let mut given: Vec<TreeMob> = tree.iter().map(|read| read.mob.clone()).collect();
            leave_out_hidden(&mut given);
            given
        };
        // Where what was read is no tree: the mob that was asked about, as
        // the caller is given it.
        let nothing_composed = |given: &[TreeMob]| {
            let asked = given.first();
            OwnedTree::NothingComposed {
                own: asked.and_then(|asked| asked.first).unwrap_or(*observation),
                creator_not_seated: asked
                    .map(|asked| asked.creator_not_seated.clone())
                    .unwrap_or_default(),
            }
        };

        // THE FIRST ROUND: each mob's observation, then its roster and the
        // forward-only facts of its member sessions, then the mobs below
        // it.
        loop {
            let (mob_id, owner) = match walk.next_mob() {
                Ok(Some(next)) => next,
                Ok(None) => break,
                // Met twice: the tree is not one. Nothing is composed.
                Err(MetTwice(_)) => return Ok(nothing_composed(&given(&tree))),
            };
            // The caller's view of the mob that was asked about, before its
            // members are read. A mob below was asked for when it was
            // found, before it entered the walk.
            if tree.is_empty() && !self.viewed_by(caller, &mob_id).await {
                return Ok(OwnedTree::NotLooked);
            }
            let observed = match asked.take() {
                Some(observed) => Some(observed),
                None => match self.mob_idle_observation_served(&mob_id).await? {
                    (
                        HostedMobIdleAsked::Answered(HostedMobIdle::Observed(observation)),
                        Some(actor),
                    ) => Some((observation, actor)),
                    _ => None,
                },
            };
            // A mob below that has finished takes no more work and holds
            // none: it is no part of the read, neither a witness nor in
            // the way of the mobs beside it.
            if !tree.is_empty()
                && observed.as_ref().is_some_and(|(observation, _)| {
                    matches!(observation.standing(), MobStanding::Finished(_))
                })
            {
                continue;
            }
            let mut read = TreeRead {
                mob_id,
                mob: TreeMob {
                    owner,
                    first: observed.as_ref().map(|(observation, _)| *observation),
                    ..TreeMob::default()
                },
                held: None,
            };
            if let Some((observation, actor)) = observed {
                let reading = own_reading(&observation);
                let composes = matches!(
                    reading,
                    OwnReading::OwnedMembersUnread(_) | OwnReading::Idle
                );
                // For an agent's tool, a mob whose own word shows a member
                // one of its members seats is looked below too, whatever
                // that word is: a mob below it may be one the caller may
                // not view.
                let looks_below = composes
                    || (matches!(caller, StandingCaller::Agent(_))
                        && seated_members_show(&observation));
                if looks_below {
                    let MobsBelow {
                        found,
                        without_session,
                        creator_not_seated,
                    } = self
                        .read_members(&mut read, actor.clone(), MembersRead::WithMobsBelow)
                        .await?;
                    // The caller's view of each mob found below, before
                    // that mob is observed: one it may not view, or one
                    // this state does not serve now, is left out. What
                    // that mob is doing is never looked at.
                    let mut viewed = Vec::with_capacity(found.len());
                    for (below, finder) in found {
                        if self.viewed_by(caller, &below).await {
                            viewed.push((below, finder));
                        } else {
                            read.mob.hidden_below = true;
                        }
                    }
                    // What the mob reads once the left-out mobs' members
                    // are left out decides what is read below it; a mob no
                    // mob was left out below is read by its own word, as
                    // the console owner's read reads it.
                    let as_given = if read.mob.hidden_below {
                        own_reading(&observation.without_seated_members(0))
                    } else {
                        reading
                    };
                    match as_given {
                        OwnReading::OwnedMembersUnread(_) | OwnReading::Idle => {
                            walk.found(viewed);
                            // The mobs below that the walk reads under no
                            // session, each under the caller's view before
                            // it is asked anything: one the caller may not
                            // view, or one this state does not serve now
                            // for an agent's tool, is left out; so is one
                            // that has finished.
                            for below in without_session {
                                if self.viewed_by(caller, &below).await
                                    && self.stands_unfinished(&below).await?
                                {
                                    read.mob.unread_below = true;
                                }
                            }
                            for below in creator_not_seated {
                                if self.viewed_by(caller, &below).await
                                    && self.stands_unfinished(&below).await?
                                {
                                    read.mob.creator_not_seated.push(below);
                                }
                            }
                            read.mob.creator_not_seated.sort();
                        }
                        // A busy mob is a leaf: its roster alone.
                        OwnReading::Busy => {
                            read.held = None;
                            read.mob.standing.clear();
                            if read.mob.roster.is_none() {
                                self.read_members(&mut read, actor, MembersRead::RosterOnly)
                                    .await?;
                            }
                        }
                        OwnReading::Other => {
                            read.held = None;
                            read.mob.standing.clear();
                            read.mob.roster = None;
                        }
                    }
                } else if reading == OwnReading::Busy {
                    self.read_members(&mut read, actor, MembersRead::RosterOnly)
                        .await?;
                }
            }
            tree.push(read);
        }
        let first_round = given(&tree);
        if first_round.len() < 2
            || compose(&first_round).is_some()
            || !first_round_covers(&first_round)
        {
            // No mob was found below (an idle mob then answers for itself,
            // and the operations of one that reads `unknown` are accounted
            // for by nothing); or decided already (the tree is covered and
            // a mob below is busy); or the tree is not covered. A second
            // round changes none of them.
            return Ok(OwnedTree::Read(first_round));
        }

        #[cfg(test)]
        test_seam::between_rounds(mob_id).await;

        // THE SECOND ROUND: each mob's observation again, then the same
        // facts again.
        for (at, read) in tree.iter_mut().enumerate() {
            let Some(held) = read.held.as_mut() else {
                continue;
            };
            // The caller's view again, before the mob is observed a second
            // time: every read that contributes is made under it. A view
            // that was withdrawn since the first round ends the read.
            if !self.viewed_by(caller, &read.mob_id).await {
                return Ok(if at == 0 {
                    OwnedTree::NotLooked
                } else {
                    nothing_composed(&first_round)
                });
            }
            let (HostedMobIdleAsked::Answered(HostedMobIdle::Observed(observation)), Some(actor)) =
                self.mob_idle_observation_served(&read.mob_id).await?
            else {
                continue;
            };
            read.mob.second = Some(observation);
            let mut witness = Vec::with_capacity(held.sessions.len());
            for session_id in &held.sessions {
                witness.push(self.session_witness(session_id).await);
            }
            let unchanged = witness
                .iter()
                .zip(&held.witness)
                .all(|(again, before)| again.as_ref() == Some(before));
            // `None`: the mob machine published no state since the mark.
            let silent = held.changes.changed().now_or_never().is_none();
            // One read of the set: the actor that answered each round still
            // serves the mob, and the mark of the mob's guarded work as its
            // handle reads it now.
            let (same_actor, guards_again) = {
                let hosted = self.hosted.read().await;
                let same_actor = hosted.serves_actor(&read.mob_id, &held.actor)
                    && hosted.serves_actor(&read.mob_id, &actor);
                let guards_again = match hosted.hosted(&read.mob_id) {
                    hosted_set::Hosted::Managed(store) => {
                        store.handle().and_then(MobHandle::guarded_work_quiet_mark)
                    }
                    _ => None,
                };
                (same_actor, guards_again)
            };
            // No work guard was open at either reading and none was taken
            // between them: both marks are there and equal.
            let guards_still = held.guards.is_some() && guards_again == held.guards;
            read.mob.held_still = unchanged && silent && same_actor && guards_still;
        }
        Ok(OwnedTree::Read(given(&tree)))
    }

    /// The first round's read of one mob's members, after `actor` answered
    /// its observation: a mark on the machine's published state, the
    /// roster, and the forward-only facts of each member session. For a
    /// mob that reads idle or left member operations unmatched
    /// ([`MembersRead::WithMobsBelow`]) it returns the mobs below it
    /// ([`Self::mobs_below`]), each with the session of the roster it was
    /// found by; they are found from the roster alone, also when a fact of
    /// a member session could not be read. Of a busy mob
    /// ([`MembersRead::RosterOnly`]) the roster alone is read: the mob
    /// above it accounts its operations against it, and a busy mob is not
    /// read a second time. `Err` is a refusal of the read of the mobs
    /// below.
    ///
    /// A clone of the set's own handle of the mob is taken for the mark and
    /// the roster and dropped at once: it is no lease and no foreground
    /// owner.
    async fn read_members(
        &self,
        read: &mut TreeRead,
        actor: MobActorTaskWatch,
        members_read: MembersRead,
    ) -> Result<MobsBelow, MobError> {
        let expands = members_read == MembersRead::WithMobsBelow;
        // One read of the set: the handle of the mob while `actor` still
        // serves it, and, for a mob that expands, the owner each other
        // served mob records.
        let (handle, owners): (Option<MobHandle>, Vec<(MobId, SessionId)>) = {
            let hosted = self.hosted.read().await;
            let handle = match hosted.hosted(&read.mob_id) {
                hosted_set::Hosted::Managed(store) => store
                    .handle()
                    .filter(|handle| actor.observes(handle))
                    .map(|handle| {
                        handle
                            .clone()
                            .with_command_authority(CommandAuthority::principal(
                                self.console_principal.clone(),
                            ))
                    }),
                _ => None,
            };
            let owners = hosted
                .managed_handles()
                .filter(|(mob_id, _)| expands && **mob_id != read.mob_id)
                .filter_map(|(mob_id, handle)| {
                    handle
                        .owner_bridge_session_lifecycle_authority()
                        .map(|owner| (mob_id.clone(), owner.bridge_session_id))
                })
                .collect();
            (handle, owners)
        };
        let Some(handle) = handle else {
            return Ok(MobsBelow::default());
        };
        // The mark comes before the roster: a state the machine publishes
        // from here on is seen in the second round.
        let mut changes = handle.machine_state_changes();
        if matches!(changes.changed().now_or_never(), Some(Err(_))) {
            // The actor is gone.
            return Ok(MobsBelow::default());
        }
        // The mob's guarded work, before the roster too: a guard taken
        // from here on moves the mark the second round takes.
        let guards = handle.guarded_work_quiet_mark();
        let members = handle.list_all_members().await;
        let incarnation = handle.incarnation();
        drop(handle);
        // The mobs below, by the members of the roster.
        let below = if expands {
            let seats: Vec<(AgentIdentity, Option<SessionId>)> = members
                .iter()
                .map(|member| {
                    (
                        member.agent_identity.clone(),
                        member.bridge_session_id().cloned(),
                    )
                })
                .collect();
            self.mobs_below(&read.mob_id, &incarnation, owners, &seats)
                .await?
        } else {
            MobsBelow::default()
        };
        let Some(sessions) = members
            .iter()
            .map(|member| member.bridge_session_id().cloned())
            .collect::<Option<Vec<SessionId>>>()
        else {
            return Ok(below);
        };
        let roster: BTreeSet<SessionId> = sessions.iter().cloned().collect();
        if members_read == MembersRead::RosterOnly {
            read.mob.roster = Some(roster);
            return Ok(MobsBelow::default());
        }
        let mut witness = Vec::with_capacity(sessions.len());
        for session_id in &sessions {
            let Some(read_once) = self.session_witness(session_id).await else {
                return Ok(below);
            };
            witness.push(read_once);
        }
        read.mob.standing = witness
            .iter()
            .filter_map(|session| match session {
                SessionWitness::Registered { standing, .. } => Some(standing),
                SessionWitness::NoCommsRuntime | SessionWitness::NotRegistered { .. } => None,
            })
            .flatten()
            .map(|operation| match &operation.source {
                Some(OperationSource::SessionChild { session_id }) => Some(session_id.clone()),
                _ => None,
            })
            .collect();
        read.mob.roster = Some(roster);
        read.held = Some(FirstRound {
            actor,
            changes,
            guards,
            sessions,
            witness,
        });
        Ok(below)
    }

    /// The mobs below the mob `mob_id` at `incarnation`, whose roster is
    /// `members`. Three facts find them, in this order, and one mob is
    /// found once.
    ///
    /// - The owner a served mob records now (`owners`, read with the mob's
    ///   handle): the session of a member on the roster. A served mob whose
    ///   owner is on the roster is found by that owner ALONE: its creation
    ///   record is not asked.
    /// - The session a creation record names ([`creator_session`]), of a
    ///   mob with no owner fact to read (it is not loaded, is being loaded
    ///   or is held, or is served and records none): the session of a
    ///   member on the roster.
    /// - THE MEMBER a creation record names. A record of a create that a
    ///   member made, or a host made for it, names the mob the member sat
    ///   in, that mob's incarnation, and the member's identity. Where it
    ///   names this mob at the incarnation it has now, the mob it records
    ///   is this mob's, whatever session the member has since: a member's
    ///   session is replaced when it is respawned, and neither a mob's
    ///   owner fact nor its creation record is written again. The member is
    ///   looked for on the roster by identity, at any generation. Seated,
    ///   with a session here: the mob is found by the session the member
    ///   has NOW, and is read as any mob below. Seated, with no session
    ///   here: found by no session
    ///   ([`MobsBelow::without_session`]). Seated no longer:
    ///   [`MobsBelow::creator_not_seated`]; the mob hangs under this mob
    ///   and under no member of it, the walk has no shape for it, and this
    ///   mob answers `unknown` with `created_mob_creator_not_seated` for as
    ///   long as it exists unfinished. A record that names another
    ///   incarnation of this mob is not this mob's. For a served mob that
    ///   records an owner outside the roster the record speaks only when
    ///   that owner is the session the record itself names (the owner is
    ///   the creator): a mob whose owner is another session than its
    ///   creator's is its owner's alone, and is not met from two rosters.
    ///
    /// A creation record was written once, when the mob was created. It is
    /// taken from what a record of the set keeps under the mob's id,
    /// whatever that record's phase, or from the loaded mob's handle; for a
    /// dormant store the set has not read, by the one open of that store
    /// that [`Self::unloaded_mob_creation`] makes, which builds no actor,
    /// restores no member and keeps the answer. A mob whose record cannot
    /// be read is below no mob.
    ///
    /// THE LIMIT. A mob a host built for a member's session, with no
    /// creation record that names the member (a host's own create, or a
    /// store from before the record existed), has only its owner to say
    /// whose it is: after that member was respawned, nothing recorded says
    /// it, and the mob is below no mob.
    ///
    /// Nothing is loaded. What one answer can open: the set's own sweep
    /// over the dormant stores, which runs once the set is ready, reads
    /// each store's creation record and keeps it, and so do a create and a
    /// load. A read here opens a store only when it comes before that sweep
    /// reached the store, once (the record keeps what it read); a store
    /// that cannot be read is opened again by each read until its load
    /// quarantines it. All of it is inside the one bound of a standing's
    /// answer: a read that runs past it answers `observation_timed_out`,
    /// and the next one goes on from what was kept.
    ///
    /// The console owner's check is the read's first statement, as it is
    /// each observation's. An agent's tool reaches this read too; a
    /// refusal here ends its read below as a refused observation does, and
    /// the tool answers the mob's own admission, never `idle`
    /// ([`Self::mob_standing_for_agent`]), and never an error.
    async fn mobs_below(
        &self,
        mob_id: &MobId,
        incarnation: &MobIncarnationId,
        owners: Vec<(MobId, SessionId)>,
        members: &[(AgentIdentity, Option<SessionId>)],
    ) -> Result<MobsBelow, MobError> {
        self.require_console_owner(ControlScope::List)?;
        let roster: BTreeSet<&SessionId> = members
            .iter()
            .filter_map(|(_, session)| session.as_ref())
            .collect();
        let mut below = MobsBelow::default();
        // The served mobs that record an owner. One whose owner is on the
        // roster is found by it alone; of the others the owner is kept, for
        // what their creation record may say.
        let mut owner_elsewhere: Vec<(MobId, SessionId)> = Vec::new();
        for (owned, owner) in owners {
            if roster.contains(&owner) {
                below.found.push((owned, owner));
            } else {
                owner_elsewhere.push((owned, owner));
            }
        }
        let found_by_owner: BTreeSet<MobId> =
            below.found.iter().map(|(owned, _)| owned.clone()).collect();
        // One read of the set: what a record under each other known id
        // keeps of the mob's creation, whatever the record's phase; the
        // handle of a loaded mob whose record keeps nothing; and the ids
        // that are not loaded and whose record keeps nothing.
        let mut created: Vec<(MobId, MobProvenance)> = Vec::new();
        let mut asked: Vec<(MobId, MobHandle)> = Vec::new();
        let mut unserved: Vec<MobId> = Vec::new();
        {
            let hosted = self.hosted.read().await;
            for other in hosted
                .known_ids()
                .filter(|other| *other != mob_id && !found_by_owner.contains(*other))
            {
                match hosted.kept_creation(other) {
                    Some(creation) => created.push((other.clone(), creation.clone())),
                    None if !hosted.is_loaded(other) => unserved.push(other.clone()),
                    None => {}
                }
            }
            for (other, store) in hosted.loaded_stores() {
                if other != mob_id
                    && !found_by_owner.contains(other)
                    && store.creation().is_none()
                    && let Some(handle) = store.loaded_handle()
                {
                    asked.push((other.clone(), handle.clone()));
                }
            }
        }
        for (other, handle) in asked {
            if let Ok(creation) = handle.provenance().await {
                created.push((other, creation));
            }
        }
        for other in unserved {
            if let Some(creation) = self.creation_of_unserved_mob(&other).await? {
                created.push((other, creation));
            }
        }
        for (other, creation) in created {
            // The owner a served mob records, where it is no session of the
            // roster.
            let owner_elsewhere = owner_elsewhere
                .iter()
                .find(|(owned, _)| *owned == other)
                .map(|(_, owner)| owner);
            // The session the record names, of a mob with no owner fact.
            if owner_elsewhere.is_none()
                && let Some(creator) = creator_session(&creation)
                && roster.contains(creator)
            {
                below.found.push((other, creator.clone()));
                continue;
            }
            // The member the record names, of this mob as it is now.
            let (MobProvenance::Member {
                parent_mob_id,
                parent_incarnation,
                creator_identity,
                owner_session,
                ..
            }
            | MobProvenance::OperatorMember {
                parent_mob_id,
                parent_incarnation,
                creator_identity,
                owner_session,
                ..
            }) = &creation
            else {
                continue;
            };
            if parent_mob_id != mob_id
                || parent_incarnation != incarnation
                || owner_elsewhere.is_some_and(|owner| owner != owner_session)
            {
                continue;
            }
            match members
                .iter()
                .find(|(identity, _)| identity == creator_identity)
            {
                Some((_, Some(session))) => below.found.push((other, session.clone())),
                Some((_, None)) => below.without_session.push(other),
                None => below.creator_not_seated.push(other),
            }
        }
        Ok(below)
    }

    /// Whether the mob `mob_id` exists and has not finished, as far as this
    /// state can say without loading it: `false` only for a served mob
    /// whose observation reads finished, a mob this process destroyed, and
    /// an id this state has no mob of. A mob that is not loaded, or whose
    /// actor did not answer, is not called finished.
    async fn stands_unfinished(&self, mob_id: &MobId) -> Result<bool, MobError> {
        Ok(match self.mob_idle_observation_served(mob_id).await?.0 {
            HostedMobIdleAsked::Answered(HostedMobIdle::Observed(observation)) => {
                !matches!(observation.standing(), MobStanding::Finished(_))
            }
            HostedMobIdleAsked::Answered(HostedMobIdle::Destroyed | HostedMobIdle::Absent) => false,
            _ => true,
        })
    }

    /// The forward-only facts of one member session, read without waiting
    /// for the runtime: `None` when one of them could not be read.
    async fn session_witness(&self, session_id: &SessionId) -> Option<SessionWitness> {
        use meerkat_runtime::SessionQuiescenceRead;
        let runtime = self.runtime_adapter.as_ref()?;
        let Some(comms) = self.session_service.comms_runtime(session_id).await else {
            return Some(SessionWitness::NoCommsRuntime);
        };
        let inbox = comms.peer_ingress_queue_snapshot().await.ok()?;
        let inbox = [
            u64::try_from(inbox.total_count)
                .unwrap_or(u64::MAX)
                .saturating_add(inbox.handed_off_count),
            inbox.handed_off_count,
            inbox.claim_acquired_count,
            inbox.runtime_handover_count,
        ];
        match runtime.session_quiescence(session_id, &comms) {
            SessionQuiescenceRead::Registered(quiescence) => Some(SessionWitness::Registered {
                inbox,
                registration: quiescence.registration,
                generation: quiescence.generation,
                standing: quiescence.standing_member_operations,
            }),
            SessionQuiescenceRead::NotRegistered => Some(SessionWitness::NotRegistered { inbox }),
            _ => None,
        }
    }
}

/// Test seam: a composed read parked between its two rounds.
#[cfg(test)]
mod test_seam {
    use std::sync::{Arc, Mutex, PoisonError};

    use meerkat_mob::MobId;
    use tokio::sync::Notify;

    static HOLDS: Mutex<Vec<(MobId, Arc<crate::InsertHold>, Arc<Notify>)>> = Mutex::new(Vec::new());

    /// Park the next composed read of `mob_id` after its first round, until
    /// `hold` is released. The signal that is returned is given once, when
    /// that read is parked in the gap between its rounds: a row waits on
    /// it instead of asking `hold.reached` again and again.
    pub(super) fn hold_between_rounds(mob_id: &MobId, hold: Arc<crate::InsertHold>) -> Arc<Notify> {
        let arrived = Arc::new(Notify::new());
        HOLDS.lock().unwrap_or_else(PoisonError::into_inner).push((
            mob_id.clone(),
            hold,
            Arc::clone(&arrived),
        ));
        arrived
    }

    pub(super) async fn between_rounds(mob_id: &MobId) {
        let held = {
            let mut holds = HOLDS.lock().unwrap_or_else(PoisonError::into_inner);
            holds
                .iter()
                .position(|(held, _, _)| held == mob_id)
                .map(|at| holds.swap_remove(at))
        };
        if let Some((_, hold, arrived)) = held {
            hold.reached
                .store(true, std::sync::atomic::Ordering::SeqCst);
            arrived.notify_one();
            hold.release.notified().await;
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use meerkat_core::agent::AgentToolDispatcher;
    use meerkat_core::types::ToolCallView;
    use meerkat_mob::{AgentIdentity, MobState, ProfileName};
    use serde_json::json;

    mod created_mob_rows;
    mod left_out_rows;

    /// A mob definition with the one profile `worker`.
    fn definition(mob_id: &str) -> meerkat_mob::MobDefinition {
        let definition: meerkat_contracts::MobDefinitionInput = serde_json::from_value(json!({
            "id": mob_id,
            "profiles": { "worker": {
                    "model": "claude-sonnet-4-5",
                    "tools": { "comms": true },
                } },
        }))
        .expect("a public mob definition");
        crate::decode_public_mob_definition(definition).expect("the mob's definition")
    }

    async fn call(
        tools: &Arc<dyn AgentToolDispatcher>,
        name: &'static str,
        args: serde_json::Value,
    ) {
        let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        tools
            .dispatch(ToolCallView {
                id: "composed-standing-row",
                name,
                args: &raw,
            })
            .await
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
    }

    /// The production composition: the persistent session service with a
    /// runtime adapter, under `root`, over a client that answers every turn
    /// at once. Members seated on it have an inbox and a runtime
    /// registration a read can witness.
    fn runtime_backed_state(root: &std::path::Path) -> Arc<MobMcpState> {
        runtime_backed(root).into_shared()
    }

    /// [`runtime_backed_state`] on a host that unloads idle mobs: the mobs'
    /// stores under `root` and the on-demand restore policy.
    fn on_demand_state(root: &std::path::Path) -> Arc<MobMcpState> {
        runtime_backed(root)
            .with_persistent_storage_root(Some(root.join("mob-stores")))
            .with_mob_restore_policy(crate::MobRestorePolicy::OnDemand)
            .into_shared()
    }

    /// The state of [`runtime_backed_state`], before it is shared.
    fn runtime_backed(root: &std::path::Path) -> MobMcpState {
        let project_root = root.join("project-root");
        let context_root = root.join("context-root");
        for dir in [&project_root, &context_root] {
            std::fs::create_dir_all(dir).expect("create project/context root");
            std::fs::write(dir.join("AGENTS.md"), "# Composed standing rows\n")
                .expect("write AGENTS.md");
        }
        let factory = meerkat::AgentFactory::new(root.join("factory-store"))
            .user_config_root(root.join("user-config"))
            .runtime_root(root.join("runtime-root"))
            .project_root(project_root)
            .context_root(context_root)
            .builtins(false)
            .comms(true);
        let mut builder = meerkat::FactoryAgentBuilder::new(factory, meerkat::Config::default());
        builder.default_llm_client = Some(Arc::new(meerkat_client::TestClient::default()));
        let store = Arc::new(meerkat_store::JsonlStore::new(root.join("sessions-jsonl")));
        builder.default_session_store =
            Some(Arc::new(meerkat_store::StoreAdapter::new(store.clone())));
        let store: Arc<dyn meerkat::SessionStore> = store;
        let (service, runtime) = meerkat::surface::build_runtime_backed_service(
            builder,
            32,
            meerkat::PersistenceBundle::new(
                store,
                Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                Arc::new(meerkat_store::MemoryBlobStore::default()),
            )
            .expect("persistence bundle"),
        )
        .expect("compose the runtime-backed service");
        MobMcpState::new_with_runtime_adapter(
            Arc::new(service),
            Some(runtime),
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .expect("mob state")
    }

    /// The composed words of `mob_id`, with no bound on the read.
    async fn composed_words(state: &Arc<MobMcpState>, mob_id: &MobId) -> serde_json::Value {
        json!(
            state
                .mob_standing_over_owned_mobs(mob_id)
                .await
                .expect("the composed read answers")
                .into_wire(mob_id)
        )
    }

    /// [`composed_words`], asked until the mob stands `idle`.
    async fn composed_idle(state: &Arc<MobMcpState>, mob_id: &MobId, when: &str) {
        let mut last = serde_json::Value::Null;
        let settled = tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                let words = composed_words(state, mob_id).await;
                if words["standing"] == json!("idle") {
                    break;
                }
                last = words;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(settled.is_ok(), "{when}: never idle; last answer: {last}");
    }

    /// WORK THAT PASSES THROUGH AN OWNED MOB BETWEEN THE TWO ROUNDS. A
    /// member of the launch's mob owns a helper mob; both are quiet and the
    /// launch's mob reads idle. One read is then parked after its first
    /// round, a member of the helper mob runs a whole turn, and the read
    /// goes on once the helper mob stands idle again by its own
    /// observation. Both rounds observed every mob quiet, with equal
    /// observations: only the forward-only facts of the helper's session
    /// say that it did not hold still. The read answers `unknown` with the
    /// cause, never `idle`; the next read, with nothing moving, answers
    /// `idle`.
    #[tokio::test(flavor = "multi_thread")]
    async fn work_that_passes_through_an_owned_mob_between_the_rounds_keeps_the_mob_unknown() {
        let root = tempfile::tempdir().expect("tempdir");
        let state = runtime_backed_state(root.path());
        let launch = state
            .mob_create_definition(definition("composed-race"))
            .await
            .expect("create the launch's mob");
        state
            .mob_spawn(
                &launch,
                ProfileName::from("worker"),
                AgentIdentity::from("planner"),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                Some(meerkat_mob::MobBackendKind::Session),
                None,
            )
            .await
            .expect("seat the planner");
        let planner = state
            .handle_for(&launch)
            .await
            .expect("the launch's handle")
            .resolve_bridge_session_id(&AgentIdentity::from("planner"))
            .await
            .expect("the planner's session");
        let tools: Arc<dyn AgentToolDispatcher> = Arc::new(crate::AgentMobToolSurface::new(
            Arc::clone(&state),
            None,
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("generated authority"),
            "claude-sonnet-4-5".to_string(),
            planner.clone(),
            None,
            None,
            None,
        ));
        let tools = tools
            .bind_ops_lifecycle(
                Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
                planner,
            )
            .expect("bind ops lifecycle")
            .into_dispatcher();
        let helper = MobId::from("composed-race-helper");
        call(
            &tools,
            "mob_create",
            json!({ "definition": {
                "id": helper.as_str(),
                "profiles": { "worker": {
                    "model": "claude-sonnet-4-5",
                    "tools": { "comms": true },
                } },
            } }),
        )
        .await;
        call(
            &tools,
            "mob_spawn_member",
            json!({
                "mob_id": helper.as_str(),
                "profile": "worker",
                "member_id": "helper-one",
                "runtime_mode": "turn_driven",
            }),
        )
        .await;
        composed_idle(&state, &launch, "the planner owns a quiet helper mob").await;
        let own = state
            .handle_for(&launch)
            .await
            .expect("the launch's handle")
            .observe_idle()
            .await
            .expect("the launch's own observation");
        assert_eq!(
            own_reading(&own),
            OwnReading::OwnedMembersUnread(1),
            "the launch's mob by its own observation: {own:?}"
        );

        // One read, parked between its rounds.
        let hold = Arc::new(crate::InsertHold::default());
        let arrived = test_seam::hold_between_rounds(&launch, Arc::clone(&hold));
        let parked = tokio::spawn({
            let state = Arc::clone(&state);
            let launch = launch.clone();
            async move { composed_words(&state, &launch).await }
        });
        tokio::time::timeout(Duration::from_mins(1), arrived.notified())
            .await
            .expect("the read reaches the gap between its rounds");

        // A whole turn of the helper mob's member, and the helper mob idle
        // again by its own observation.
        let helper_handle = state
            .handle_for(&helper)
            .await
            .expect("the helper's handle");
        helper_handle
            .member(&AgentIdentity::from("helper-one"))
            .await
            .expect("the helper mob's member")
            .internal_turn("a turn between the rounds")
            .await
            .expect("the turn is delivered");
        tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                let observed = helper_handle
                    .observe_idle()
                    .await
                    .expect("the helper observes");
                if observed.standing() == MobStanding::Idle {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the helper mob stands idle again after its turn");

        hold.release.notify_one();
        let moved = parked.await.expect("the parked read ends");
        println!("ROW a turn passed through the helper mob between the rounds: {moved}");
        assert_eq!(moved["standing"], json!("unknown"), "{moved}");
        assert_eq!(
            moved["causes"],
            json!(["owned_mob_members_unread"]),
            "{moved}"
        );
        // Nothing was composed: the answer is the mob's own and has no mark.
        assert!(moved.get("composed").is_none(), "{moved}");

        composed_idle(&state, &launch, "the read after it, nothing moving").await;
        let again = composed_words(&state, &launch).await;
        println!("ROW the read after it, nothing moving: {again}");
        assert_eq!(again["standing"], json!("idle"), "{again}");
        // The composed idle says that it is composed, and keeps the mob's
        // own answer beside its own counts.
        assert_eq!(
            again["composed"],
            json!({
                "own_standing": "unknown",
                "own_causes": ["owned_mob_members_unread"],
            }),
            "{again}"
        );
        assert!(again["counts"].is_object(), "{again}");

        for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
            if state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// GUARDED WORK THAT BEGINS AND ENDS BETWEEN THE TWO ROUNDS. A mob's
    /// actor hands out a work guard for work that has left its caller and
    /// that no member session carries. One read is parked after its first
    /// round; a guard of one mob of the tree is taken and settled; the read
    /// goes on. Both rounds observed every mob quiet with equal
    /// observations, no member session moved and no machine published a
    /// state: only the mark of that mob's guarded work says that it did
    /// not hold still. The read answers the mob's own `unknown` with the
    /// cause and no mark, never `idle`, for a guard of the helper mob and
    /// for a guard of the mob that was asked about; the next read, with
    /// nothing moving, composes `idle`.
    #[tokio::test(flavor = "multi_thread")]
    async fn guarded_work_that_passes_through_a_mob_between_the_rounds_keeps_the_mob_unknown() {
        let root = tempfile::tempdir().expect("tempdir");
        let state = runtime_backed_state(root.path());
        let (launch, helper) =
            planner_owning_a_quiet_helper(&state, "composed-guard", "composed-guard-helper").await;

        for (moved, which) in [(&helper, "the helper mob"), (&launch, "the asked mob")] {
            let hold = Arc::new(crate::InsertHold::default());
            let arrived = test_seam::hold_between_rounds(&launch, Arc::clone(&hold));
            let parked = tokio::spawn({
                let state = Arc::clone(&state);
                let launch = launch.clone();
                async move { composed_words(&state, &launch).await }
            });
            tokio::time::timeout(Duration::from_mins(1), arrived.notified())
                .await
                .expect("the read reaches the gap between its rounds");

            // Guarded work of one mob, begun and ended in the gap.
            state
                .handle_for(moved)
                .await
                .expect("the mob's handle")
                .take_and_settle_work_guard_for_test("row_guard_between_the_rounds");

            hold.release.notify_one();
            let moved_words = parked.await.expect("the parked read ends");
            println!(
                "ROW a work guard of {which} taken and settled between the rounds: {moved_words}"
            );
            assert_eq!(
                moved_words["standing"],
                json!("unknown"),
                "{which}: {moved_words}"
            );
            assert_eq!(
                moved_words["causes"],
                json!(["owned_mob_members_unread"]),
                "{which}: {moved_words}"
            );
            assert!(
                moved_words.get("composed").is_none(),
                "{which}: {moved_words}"
            );

            composed_idle(&state, &launch, "the read after it, nothing moving").await;
        }

        for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
            if state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// A WIRING IN A MOB BELOW BETWEEN THE TWO ROUNDS. Two members of the
    /// helper mob are wired to each other while a read is parked after its
    /// first round, and the helper mob stands idle again by its own
    /// observation before the read goes on. Both rounds observed every mob
    /// quiet, with equal observations. The wiring is a state the helper
    /// mob's machine published, and it moved forward-only facts of member
    /// sessions in both mobs: either says that the tree did not hold still.
    /// The read answers the mob's own `unknown` with the cause and no mark,
    /// never `idle`; the next read, with nothing moving, composes `idle`.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_wiring_in_a_mob_below_between_the_rounds_keeps_the_mob_unknown() {
        let root = tempfile::tempdir().expect("tempdir");
        let state = runtime_backed_state(root.path());
        let (launch, helper) =
            planner_owning_a_quiet_helper(&state, "composed-wire", "composed-wire-helper").await;
        // A second member of the helper mob, seated by the host: the
        // helper mob has two members to wire.
        state
            .mob_spawn(
                &helper,
                ProfileName::from("worker"),
                AgentIdentity::from("helper-two"),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                Some(meerkat_mob::MobBackendKind::Session),
                None,
            )
            .await
            .expect("the host seats a second member in the helper mob");
        composed_idle(&state, &launch, "two members in the helper mob").await;

        let hold = Arc::new(crate::InsertHold::default());
        let arrived = test_seam::hold_between_rounds(&launch, Arc::clone(&hold));
        let parked = tokio::spawn({
            let state = Arc::clone(&state);
            let launch = launch.clone();
            async move { composed_words(&state, &launch).await }
        });
        tokio::time::timeout(Duration::from_mins(1), arrived.notified())
            .await
            .expect("the read reaches the gap between its rounds");

        state
            .mob_wire(
                &helper,
                AgentIdentity::from("helper-one"),
                meerkat_mob::PeerTarget::Local(AgentIdentity::from("helper-two")),
            )
            .await
            .expect("wire the helper mob's two members");
        let helper_handle = state
            .handle_for(&helper)
            .await
            .expect("the helper's handle");
        tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                let observed = helper_handle
                    .observe_idle()
                    .await
                    .expect("the helper observes");
                if observed.standing() == MobStanding::Idle {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the helper mob stands idle again after the wiring");
        drop(helper_handle);

        hold.release.notify_one();
        let wired = parked.await.expect("the parked read ends");
        println!("ROW two members of the helper mob wired between the rounds: {wired}");
        assert_eq!(wired["standing"], json!("unknown"), "{wired}");
        assert_eq!(
            wired["causes"],
            json!(["owned_mob_members_unread"]),
            "{wired}"
        );
        assert!(wired.get("composed").is_none(), "{wired}");

        composed_idle(&state, &launch, "the read after it, nothing moving").await;

        for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
            if state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// A MOB BELOW THAT IS NOT LOADED, ON A HOST THAT UNLOADS IDLE MOBS. The
    /// idle unload takes the helper mob alone: an owner lease keeps the
    /// launch's mob loaded through the pass. The planner's session still
    /// holds the helper mob's member, so the mob's own observation still
    /// answers `unknown` with the cause. The host finds the helper mob
    /// below (by the record of its creation) and does not read it: a mob
    /// that is not loaded is not a quiet one, and nothing is loaded to
    /// answer. So the answer is the mob's own `unknown`, without a mark,
    /// and the read does not load the helper mob. Once the helper mob is
    /// loaded again the answer is composed again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_mob_below_that_is_not_loaded_keeps_the_mob_unknown_and_is_not_loaded() {
        let root = tempfile::tempdir().expect("tempdir");
        let state = on_demand_state(root.path());
        let launch = state
            .mob_create_definition(definition("composed-kept"))
            .await
            .expect("create the launch's mob");
        let helper =
            seat_a_planner_owning_a_quiet_helper(&state, &launch, "composed-kept-helper").await;

        let lease = state
            .handle_for(&launch)
            .await
            .expect("the launch's handle")
            .acquire_owner()
            .expect("an owner lease on the launch's mob");
        let unloaded =
            tokio::time::timeout(Duration::from_mins(1), state.unload_idle_mobs_for_tests())
                .await
                .expect("the unload pass finishes");
        drop(lease);
        println!("ROW the idle unload pass under the launch's lease unloaded: {unloaded:?}");
        assert_eq!(
            unloaded,
            std::slice::from_ref(&helper),
            "the pass takes the helper mob alone"
        );

        // The lease is gone: the mob's own observation names the helper
        // mob's member again.
        let launch_handle = state
            .handle_for(&launch)
            .await
            .expect("the launch's handle");
        tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                let observed = launch_handle
                    .observe_idle()
                    .await
                    .expect("the launch observes");
                if own_reading(&observed) == OwnReading::OwnedMembersUnread(1) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the launch's own observation names the helper mob's member");
        drop(launch_handle);

        for round in 0..3 {
            let answered = composed_words(&state, &launch).await;
            println!("ROW the helper mob not loaded ({round}): {answered}");
            assert_eq!(
                answered,
                json!({
                    "mob_id": launch.as_str(),
                    "standing": "unknown",
                    "causes": ["owned_mob_members_unread"],
                    "counts": {
                        "foreground_owners": 0,
                        "parked_admission": 0,
                        "roster_transitions": 0,
                        "runs": 0,
                    },
                }),
                "the answer is the mob's own word, whole and without a mark"
            );
        }
        let inventory = state.mob_inventory().await.expect("the inventory");
        assert!(
            inventory.dormant.contains(&helper)
                && !inventory
                    .managed
                    .iter()
                    .any(|(mob_id, _)| *mob_id == helper),
            "the reads loaded nothing: the helper mob is still known and not loaded"
        );

        let helper_handle = state
            .handle_for(&helper)
            .await
            .expect("the helper mob loads again");
        drop(helper_handle);
        composed_idle(&state, &launch, "the helper mob loaded again").await;
        let again = composed_words(&state, &launch).await;
        println!("ROW the helper mob loaded again: {again}");
        assert_eq!(again["standing"], json!("idle"), "{again}");
        assert!(again["composed"].is_object(), "{again}");

        for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
            if state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// HOW LONG THE CAUSE LASTS, ON A HOST THAT UNLOADS IDLE MOBS. A mob's
    /// own observation answers `unknown` with `owned_mob_members_unread`
    /// while a member operation that is no member of the mob stands under
    /// one of its sessions: here the helper mob's member, which the planner
    /// seated. That operation is a fact of the seating. It lasts until the
    /// member ends or until the planner's session is registered anew, and
    /// nothing restores it after that.
    ///
    /// - Before: the mob's own observation names the one member, and the
    ///   host composes `idle` with the mark.
    /// - The idle unload takes both mobs (the idle close is decided on the
    ///   released read, which does not know what was not read); while they
    ///   are not loaded the read answers `dormant` and loads nothing.
    /// - Both loaded again: the helper mob's member is still seated in its
    ///   own mob, and the mob's own observation is `idle` with nothing
    ///   unread. The host still knows whose the helper mob is, from the
    ///   record of its creation, and reads it with the mob: the answer is
    ///   `idle` WITH the mark, the mob's own `idle` in it, and `busy` with
    ///   that mark while the helper mob is busy. It is never the mob's own
    ///   bare `idle` while a mob its member created is there to be read.
    #[tokio::test(flavor = "multi_thread")]
    async fn after_an_unload_and_load_the_mob_a_member_created_is_still_read() {
        let root = tempfile::tempdir().expect("tempdir");
        let state = on_demand_state(root.path());
        let launch = state
            .mob_create_definition(definition("composed-reload"))
            .await
            .expect("create the launch's mob");
        let helper =
            seat_a_planner_owning_a_quiet_helper(&state, &launch, "composed-reload-helper").await;

        let before = state
            .handle_for(&launch)
            .await
            .expect("the launch's handle")
            .observe_idle()
            .await
            .expect("the launch's own observation");
        assert_eq!(
            own_reading(&before),
            OwnReading::OwnedMembersUnread(1),
            "before the unload: {before:?}"
        );
        let composed = composed_words(&state, &launch).await;
        println!("ROW before the unload: {composed}");
        assert_eq!(composed["standing"], json!("idle"), "{composed}");
        assert!(composed["composed"].is_object(), "{composed}");

        let unloaded =
            tokio::time::timeout(Duration::from_mins(1), state.unload_idle_mobs_for_tests())
                .await
                .expect("the unload pass finishes");
        println!("ROW the idle unload pass unloaded: {unloaded:?}");
        assert!(
            unloaded.contains(&launch) && unloaded.contains(&helper),
            "the pass takes both mobs: {unloaded:?}"
        );
        let not_loaded = composed_words(&state, &launch).await;
        println!("ROW while the mob is not loaded: {not_loaded}");
        assert_eq!(
            not_loaded,
            json!({ "mob_id": launch.as_str(), "standing": "dormant" })
        );

        let launch_handle = state
            .handle_for(&launch)
            .await
            .expect("the launch's mob loads again");
        let helper_handle = state
            .handle_for(&helper)
            .await
            .expect("the helper mob loads again");
        let seated: Vec<String> = helper_handle
            .list_all_members()
            .await
            .iter()
            .map(|member| member.agent_identity.to_string())
            .collect();
        assert_eq!(
            seated,
            ["helper-one"],
            "the helper mob's member is still seated"
        );
        // Each mob settles after its load.
        for (handle, which) in [(&launch_handle, "launch"), (&helper_handle, "helper")] {
            tokio::time::timeout(Duration::from_mins(1), async {
                loop {
                    let observed = handle.observe_idle().await.expect("the mob observes");
                    if observed.standing() == MobStanding::Idle {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("the {which}'s mob stands idle by itself after its load"));
        }
        let after = launch_handle
            .observe_idle()
            .await
            .expect("the launch's own observation after the load");
        println!(
            "ROW after the load, the mob's own observation: standing {} \
             owned_mob_members_unread {}",
            after.standing().as_str(),
            after.unread.owned_mob_members_unread
        );
        assert_eq!(own_reading(&after), OwnReading::Idle, "{after:?}");
        assert!(after.unread.is_none(), "{after:?}");

        // After the load the host reads the helper mob with the mob, found
        // by the record of its creation: `idle` with the mark, the mob's
        // own `idle` and no cause in it, and the mob's own counts.
        let composed_over_own_idle = |words: &serde_json::Value, standing: &str| {
            words["standing"] == json!(standing)
                && words["composed"]["own_standing"] == json!("idle")
                && words["composed"].get("own_causes").is_none()
                && words.get("causes").is_none()
        };
        let asked_until = |wanted: &'static str| {
            let (state, launch) = (&state, &launch);
            async move {
                let mut last = serde_json::Value::Null;
                let settled = tokio::time::timeout(Duration::from_secs(30), async {
                    loop {
                        let words = composed_words(state, launch).await;
                        assert!(
                            !(words["standing"] == json!("idle")
                                && words.get("composed").is_none()),
                            "a bare idle beside a mob a member created: {words}"
                        );
                        if composed_over_own_idle(&words, wanted) {
                            break words;
                        }
                        last = words;
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await;
                let Ok(words) = settled else {
                    panic!("never composed {wanted} over the helper mob; last answer: {last}");
                };
                words
            }
        };
        let answered = asked_until("idle").await;
        println!("ROW after the load, mob/standing: {answered}");
        assert!(answered["counts"].is_object(), "{answered}");

        // The helper mob busy (an owner lease): the answer for the launch
        // is `busy` with the same mark.
        let lease = helper_handle.acquire_owner().expect("an owner lease");
        let helper_words = composed_words(&state, &helper).await;
        let beside_busy = asked_until("busy").await;
        println!("ROW after the load, the helper mob leased: helper {helper_words}");
        println!("ROW after the load, the helper mob leased: launch {beside_busy}");
        assert_eq!(helper_words["standing"], json!("busy"), "{helper_words}");
        drop(lease);
        drop(launch_handle);
        drop(helper_handle);

        for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
            if state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// [`call`], with the tool's result.
    async fn call_json(
        tools: &Arc<dyn AgentToolDispatcher>,
        name: &'static str,
        args: serde_json::Value,
    ) -> serde_json::Value {
        let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        let outcome = tools
            .dispatch(ToolCallView {
                id: "composed-standing-row",
                name,
                args: &raw,
            })
            .await
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        serde_json::from_str(&outcome.result.text_content()).expect("a json tool result")
    }

    /// The mob `launch` with its planner, and the quiet mob `helper` the
    /// planner created with its own tool and seated one member in. Answers
    /// once the launch's mob stands `idle` through the composed read.
    async fn planner_owning_a_quiet_helper(
        state: &Arc<MobMcpState>,
        launch: &str,
        helper: &str,
    ) -> (MobId, MobId) {
        let launch = state
            .mob_create_definition(definition(launch))
            .await
            .expect("create the launch's mob");
        let helper = seat_a_planner_owning_a_quiet_helper(state, &launch, helper).await;
        (launch, helper)
    }

    /// Seat the member `planner` in the mob `launch` this state serves, and
    /// have it create the mob `helper` with its own tool and seat one
    /// member in it. Answers once `launch` stands `idle` through the
    /// composed read.
    async fn seat_a_planner_owning_a_quiet_helper(
        state: &Arc<MobMcpState>,
        launch: &MobId,
        helper: &str,
    ) -> MobId {
        let tools = seat_a_planner(state, launch).await;
        let helper = a_quiet_mob_created_with(&tools, helper).await;
        composed_idle(state, launch, "the planner owns a quiet helper mob").await;
        helper
    }

    /// Seat the member `planner` in the mob `launch` this state serves:
    /// its own mob tools.
    async fn seat_a_planner(
        state: &Arc<MobMcpState>,
        launch: &MobId,
    ) -> Arc<dyn AgentToolDispatcher> {
        let launch = launch.clone();
        state
            .mob_spawn(
                &launch,
                ProfileName::from("worker"),
                AgentIdentity::from("planner"),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                Some(meerkat_mob::MobBackendKind::Session),
                None,
            )
            .await
            .expect("seat the planner");
        let planner = state
            .handle_for(&launch)
            .await
            .expect("the launch's handle")
            .resolve_bridge_session_id(&AgentIdentity::from("planner"))
            .await
            .expect("the planner's session");
        let tools: Arc<dyn AgentToolDispatcher> = Arc::new(crate::AgentMobToolSurface::new(
            Arc::clone(state),
            None,
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("generated authority"),
            "claude-sonnet-4-5".to_string(),
            planner.clone(),
            None,
            None,
            None,
        ));
        tools
            .bind_ops_lifecycle(
                Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
                planner,
            )
            .expect("bind ops lifecycle")
            .into_dispatcher()
    }

    /// With a member's own mob tools: create the mob `helper` and seat one
    /// member in it.
    async fn a_quiet_mob_created_with(tools: &Arc<dyn AgentToolDispatcher>, helper: &str) -> MobId {
        let helper = MobId::from(helper);
        call(
            tools,
            "mob_create",
            json!({ "definition": {
                "id": helper.as_str(),
                "profiles": { "worker": {
                    "model": "claude-sonnet-4-5",
                    "tools": { "comms": true },
                } },
            } }),
        )
        .await;
        call(
            tools,
            "mob_spawn_member",
            json!({
                "mob_id": helper.as_str(),
                "profile": "worker",
                "member_id": "helper-one",
                "runtime_mode": "turn_driven",
            }),
        )
        .await;
        helper
    }

    /// A host's member tool audience that a row switches: while the flag is
    /// set it hides every member from every caller, and none otherwise.
    struct SwitchedAudience(Arc<std::sync::atomic::AtomicBool>);

    impl meerkat_mob::MemberToolAudience for SwitchedAudience {
        fn hides(
            &self,
            _mob_id: &MobId,
            _caller: Option<&AgentIdentity>,
            _caller_labels: Option<&std::collections::BTreeMap<String, String>>,
            _target: &AgentIdentity,
            _target_labels: Option<&std::collections::BTreeMap<String, String>>,
        ) -> bool {
            self.0.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// THE CALLER'S VIEW IS ASKED BEFORE EVERY READ, THE SECOND ROUND'S
    /// TOO. A host builds a mob with a member tool audience; its planner
    /// owns a quiet helper mob, and the tool's caller manages both. The
    /// tool's composed read is parked between its two rounds, the host's
    /// audience starts to hide the mob's members from the caller, and the
    /// read goes on. Nothing else moved: every mob is as quiet as before.
    /// The read composes nothing: the second round's reads are no longer
    /// the caller's to have. It answers what a caller that may not view
    /// the mob it asked about is always given: the mob's own admission
    /// with the members its members seat left out, never `idle`. That
    /// admission reads idle here, and nothing below was looked at for this
    /// caller, so the answer is `unknown` with the one cause and no mark,
    /// the same bytes as an answer asked while the view is withheld
    /// throughout. An `idle` there would be said of the helper mob too,
    /// which the caller manages and which was not read for it.
    /// Once the audience hides nothing again, the tool composes `idle`
    /// again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_view_withdrawn_between_the_rounds_composes_nothing_for_the_tool() {
        let root = tempfile::tempdir().expect("tempdir");
        let state = runtime_backed_state(root.path());
        let hides = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut builder = meerkat_mob::MobBuilder::new(
            definition("composed-view"),
            meerkat_mob::MobStorage::in_memory(),
        )
        .with_session_service(state.session_service())
        .allow_ephemeral_sessions(true)
        .with_member_tool_audience(Arc::new(SwitchedAudience(Arc::clone(&hides))));
        if let Some(adapter) = &state.runtime_adapter {
            builder = builder.with_runtime_adapter(adapter.clone());
        }
        let handle = builder.create().await.expect("the host builds its mob");
        let launch = handle.mob_id().clone();
        state.mob_insert_handle(launch.clone(), handle).await;
        state.declare_mob_set_restored();
        let helper =
            seat_a_planner_owning_a_quiet_helper(&state, &launch, "composed-view-helper").await;

        let tools = tools_managing(&state, &[&launch, &helper]).await;
        let asks = json!({ "mob_id": launch.as_str(), "include_standing": true });
        let composed_for_the_tool = |when: &'static str| {
            let tools = Arc::clone(&tools);
            let asks = asks.clone();
            async move {
                tokio::time::timeout(Duration::from_mins(1), async {
                    loop {
                        let listed = call_json(&tools, "mob_list_members", asks.clone()).await;
                        if listed["standing"]["standing"] == json!("idle") {
                            break listed["standing"].clone();
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap_or_else(|_| panic!("{when}: the tool never composed idle"))
            }
        };
        let shown = composed_for_the_tool("the audience hides nothing").await;
        println!("ROW the tool, the audience hides nothing: {shown}");
        assert!(shown["composed"].is_object(), "{shown}");

        // One read of the tool, parked between its rounds; the view is
        // withdrawn while it is parked.
        let hold = Arc::new(crate::InsertHold::default());
        let arrived = test_seam::hold_between_rounds(&launch, Arc::clone(&hold));
        let parked = tokio::spawn({
            let tools = Arc::clone(&tools);
            let asks = asks.clone();
            async move { call_json(&tools, "mob_list_members", asks).await }
        });
        tokio::time::timeout(Duration::from_secs(4), arrived.notified())
            .await
            .expect("the tool's read reaches the gap between its rounds");
        hides.store(true, std::sync::atomic::Ordering::SeqCst);
        hold.release.notify_one();
        let listed = parked.await.expect("the parked read ends");
        let withdrawn = &listed["standing"];
        println!("ROW the tool, its view withdrawn between the rounds: {withdrawn}");
        assert!(withdrawn.get("composed").is_none(), "{withdrawn}");
        assert_eq!(
            withdrawn["causes"],
            json!(["owned_mob_members_unread"]),
            "{withdrawn}"
        );
        assert_eq!(withdrawn["standing"], json!("unknown"), "{withdrawn}");
        assert!(withdrawn["counts"].is_object(), "{withdrawn}");
        // The answer of a view withheld throughout: the same bytes.
        let withheld = call_json(&tools, "mob_list_members", asks.clone()).await;
        println!(
            "ROW the tool, its view withheld throughout: {}",
            withheld["standing"]
        );
        assert_eq!(withdrawn, &withheld["standing"]);

        // The view given back: composed again.
        hides.store(false, std::sync::atomic::Ordering::SeqCst);
        let again = composed_for_the_tool("the audience hides nothing again").await;
        assert!(again["composed"].is_object(), "{again}");

        for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
            if state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// The mob tools of a session that is no member of any mob and manages
    /// each of `mobs` as it runs now.
    async fn tools_managing(
        state: &Arc<MobMcpState>,
        mobs: &[&MobId],
    ) -> Arc<dyn AgentToolDispatcher> {
        Arc::new(surface_managing(state, mobs).await)
    }

    /// [`tools_managing`], as the surface itself.
    async fn surface_managing(
        state: &Arc<MobMcpState>,
        mobs: &[&MobId],
    ) -> crate::AgentMobToolSurface {
        let mut authority =
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("generated authority");
        for mob in mobs {
            let incarnation = state
                .handle_for(mob)
                .await
                .expect("the mob's handle")
                .live_incarnation();
            authority = meerkat_runtime::mob_operator_authority::grant_manage_mob(
                &authority,
                mob.as_str(),
                incarnation,
            )
            .expect("grant manage scope");
        }
        crate::AgentMobToolSurface::new(
            Arc::clone(state),
            None,
            authority,
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        )
    }

    /// THE CALLER'S ADMISSION ASKS THE MOB'S ACTOR NOTHING. Whether the
    /// tool's caller may view a mob is decided from the caller's own
    /// authority, by MobMachine's stateless classification, before the mob
    /// is observed. A caller that manages a mob is admitted to it and a
    /// caller that does not is refused; both answers are the same, and are
    /// given at once, after the mob's actor has ended, when there is no
    /// actor left to ask. The tool's answer for the mob above then carries
    /// no mark: the mob below cannot be observed.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_callers_admission_is_decided_without_asking_the_mobs_actor() {
        let root = tempfile::tempdir().expect("tempdir");
        let state = runtime_backed_state(root.path());
        let (launch, helper) =
            planner_owning_a_quiet_helper(&state, "composed-admit", "composed-admit-helper").await;
        let manages_both = surface_managing(&state, &[&launch, &helper]).await;
        let manages_the_launch = surface_managing(&state, &[&launch]).await;
        let helper_handle = state
            .handle_for(&helper)
            .await
            .expect("the helper's handle");

        assert!(
            manages_both
                .may_view_for_standing(&helper, &helper_handle)
                .await,
            "a caller that manages the helper mob may view it"
        );
        assert!(
            !manages_the_launch
                .may_view_for_standing(&helper, &helper_handle)
                .await,
            "a caller that does not manage the helper mob may not"
        );

        // The helper mob's actor ends. The set still holds the mob's handle.
        helper_handle
            .shutdown()
            .await
            .expect("the helper mob's actor shuts down");
        let asked_at = std::time::Instant::now();
        let admitted = tokio::time::timeout(
            Duration::from_secs(5),
            manages_both.may_view_for_standing(&helper, &helper_handle),
        )
        .await
        .expect("the admission does not wait for an actor");
        let refused = tokio::time::timeout(
            Duration::from_secs(5),
            manages_the_launch.may_view_for_standing(&helper, &helper_handle),
        )
        .await
        .expect("the refusal does not wait for an actor");
        println!(
            "ROW the helper mob's actor has ended: the caller that manages it admitted {admitted}, \
             the caller that does not admitted {refused}, both after {:?}",
            asked_at.elapsed()
        );
        assert!(admitted, "the verdict asked the ended actor");
        assert!(!refused);

        // The tool, for the caller that manages both: the mob below has no
        // actor to observe, so nothing is composed over it; the answer is
        // the mob's own and carries no mark.
        let tools: Arc<dyn AgentToolDispatcher> =
            Arc::new(surface_managing(&state, &[&launch, &helper]).await);
        let listed = call_json(
            &tools,
            "mob_list_members",
            json!({ "mob_id": launch.as_str(), "include_standing": true }),
        )
        .await;
        let standing = &listed["standing"];
        println!("ROW the tool, the helper mob's actor ended: {standing}");
        assert!(standing["standing"].is_string(), "{standing}");
        assert!(standing.get("composed").is_none(), "{standing}");

        for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
            if state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// A LATE COMPOSED ANSWER IS UNKNOWN WITH THE TIMED-OUT CAUSE AND NO
    /// COUNTS. The bound of a standing read covers every read of one
    /// answer, the reads of the mobs below included. A composed read of a
    /// quiet planner's mob is parked between its two rounds and never
    /// released in time: `mob/standing` answers at its bound, `unknown`
    /// with exactly `observation_timed_out`, no counts and no mark, and
    /// nothing of the mob's own observation, which the read already held.
    /// The tool that carries a standing answers the same words, with the
    /// sentence of a read that was not answered in time.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_composed_read_that_is_late_answers_unknown_with_the_timed_out_cause() {
        // How long the row waits for an answer that is due after five
        // seconds. A fixed time, not derived from the bound it checks.
        let patience = Duration::from_secs(20);
        let root = tempfile::tempdir().expect("tempdir");
        let state = runtime_backed_state(root.path());
        let (launch, helper) =
            planner_owning_a_quiet_helper(&state, "composed-late", "composed-late-helper").await;

        // `mob/standing`, parked between its rounds.
        let hold = Arc::new(crate::InsertHold::default());
        test_seam::hold_between_rounds(&launch, Arc::clone(&hold));
        let asked = std::time::Instant::now();
        let late = tokio::time::timeout(patience, state.mob_standing(&launch))
            .await
            .expect("mob/standing answers at its bound while its read is parked")
            .expect("the surface answers");
        let waited = asked.elapsed();
        assert!(
            hold.reached.load(std::sync::atomic::Ordering::SeqCst),
            "the read was parked between its rounds"
        );
        let late = json!(late);
        println!("ROW mob/standing, the composed read late (answered after {waited:?}): {late}");
        assert_eq!(
            late,
            json!({
                "mob_id": launch.as_str(),
                "standing": "unknown",
                "causes": ["observation_timed_out"],
            })
        );
        assert!(
            waited >= Duration::from_secs(5),
            "answered at the bound of five seconds, not before: {waited:?}"
        );

        // The tool, for a caller that manages both mobs: composed when the
        // read is in time, the same late answer when it is not.
        let tools = tools_managing(&state, &[&launch, &helper]).await;
        let asks = json!({ "mob_id": launch.as_str(), "include_standing": true });
        let in_time = tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                let listed = call_json(&tools, "mob_list_members", asks.clone()).await;
                if listed["standing"]["standing"] == json!("idle") {
                    break listed;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the tool's composed read answers idle when nothing parks it");
        assert!(
            in_time["standing"]["composed"].is_object(),
            "the tool's read is the composed one: {in_time}"
        );

        let hold = Arc::new(crate::InsertHold::default());
        test_seam::hold_between_rounds(&launch, Arc::clone(&hold));
        let asked = std::time::Instant::now();
        let listed = tokio::time::timeout(
            patience,
            call_json(&tools, "mob_list_members", asks.clone()),
        )
        .await
        .expect("the tool answers at the bound while its read is parked");
        let waited = asked.elapsed();
        assert!(
            hold.reached.load(std::sync::atomic::Ordering::SeqCst),
            "the tool's read was parked between its rounds"
        );
        let late = &listed["standing"];
        println!("ROW the tool, the composed read late (answered after {waited:?}): {late}");
        assert_eq!(late["standing"], json!("unknown"), "{late}");
        assert_eq!(late["causes"], json!(["observation_timed_out"]), "{late}");
        assert!(late.get("counts").is_none(), "{late}");
        assert!(late.get("composed").is_none(), "{late}");
        assert!(late.get("reason").is_none(), "{late}");
        assert!(
            late["sentence"]
                .as_str()
                .is_some_and(|sentence| sentence.contains("did not answer this read in time")),
            "{late}"
        );
        assert!(
            waited >= Duration::from_secs(5),
            "answered at the bound of five seconds, not before: {waited:?}"
        );

        for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
            if state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// The observation of a quiet running mob that read everything: a real
    /// actor's answer, with every part set to the value that reads idle.
    async fn quiet() -> MobIdleObservation {
        let state = MobMcpState::new_in_memory();
        let mob_id = state
            .mob_create_definition(definition("composed-rows"))
            .await
            .expect("create the mob");
        let mut observation = state
            .handle_for(&mob_id)
            .await
            .expect("its handle")
            .observe_idle()
            .await
            .expect("the actor answers");
        observation.busy = meerkat_mob::MobBusy::default();
        observation.admission_closed = None;
        observation.phase = MobState::Running;
        observation.machine_held = Default::default();
        observation.accounted = Default::default();
        observation.unread = Default::default();
        assert_eq!(observation.standing(), MobStanding::Idle);
        observation
    }

    /// `quiet`, with `count` member operations it did not match.
    fn owned_unread(quiet: &MobIdleObservation, count: usize) -> MobIdleObservation {
        let mut observation = *quiet;
        observation.unread.owned_mob_members_unread = count;
        observation
    }

    fn busy(quiet: &MobIdleObservation) -> MobIdleObservation {
        let mut observation = *quiet;
        observation.busy.runs = 1;
        observation
    }

    /// `quiet`, with a cause nothing composes.
    fn unknown_otherwise(quiet: &MobIdleObservation) -> MobIdleObservation {
        let mut observation = *quiet;
        observation.unread.unstable = true;
        observation
    }

    /// A mob read the same in both rounds, held still between them.
    fn held_still(
        owner: Option<&SessionId>,
        observation: &MobIdleObservation,
        roster: &[&SessionId],
        standing: &[Option<&SessionId>],
    ) -> TreeMob {
        TreeMob {
            owner: owner.cloned(),
            first: Some(*observation),
            roster: Some(roster.iter().map(|session| (*session).clone()).collect()),
            standing: standing.iter().map(|child| child.cloned()).collect(),
            second: Some(*observation),
            held_still: true,
            ..TreeMob::default()
        }
    }

    /// The sessions of the rows: the planner and the worker of the mob that
    /// is asked about, the member of the mob the planner owns, the member
    /// of the mob that member owns, and a session of no mob.
    struct Sessions {
        planner: SessionId,
        worker: SessionId,
        helper: SessionId,
        inner: SessionId,
        stray: SessionId,
    }

    impl Sessions {
        fn new() -> Self {
            Self {
                planner: SessionId::new(),
                worker: SessionId::new(),
                helper: SessionId::new(),
                inner: SessionId::new(),
                stray: SessionId::new(),
            }
        }
    }

    /// The planner's mob with one unmatched operation, the helper's, and
    /// the quiet helper mob the planner owns: the tree every row varies.
    fn planner_and_quiet_helper(quiet: &MobIdleObservation, s: &Sessions) -> Vec<TreeMob> {
        vec![
            held_still(
                None,
                &owned_unread(quiet, 1),
                &[&s.planner, &s.worker],
                &[Some(&s.planner), Some(&s.worker), Some(&s.helper)],
            ),
            held_still(Some(&s.planner), quiet, &[&s.helper], &[Some(&s.helper)]),
        ]
    }

    /// The planner's mob with two unmatched operations and the two quiet
    /// mobs the planner owns, one member each.
    fn planner_and_two_helpers(quiet: &MobIdleObservation, s: &Sessions) -> Vec<TreeMob> {
        vec![
            held_still(
                None,
                &owned_unread(quiet, 2),
                &[&s.planner, &s.worker],
                &[
                    Some(&s.planner),
                    Some(&s.worker),
                    Some(&s.helper),
                    Some(&s.inner),
                ],
            ),
            held_still(Some(&s.planner), quiet, &[&s.helper], &[Some(&s.helper)]),
            held_still(Some(&s.planner), quiet, &[&s.inner], &[Some(&s.inner)]),
        ]
    }

    /// A busy mob as the first round reads it: observed once, its roster
    /// read, nothing else.
    fn busy_leaf(owner: &SessionId, quiet: &MobIdleObservation, roster: &[&SessionId]) -> TreeMob {
        TreeMob {
            owner: Some(owner.clone()),
            first: Some(busy(quiet)),
            roster: Some(roster.iter().map(|session| (*session).clone()).collect()),
            ..TreeMob::default()
        }
    }

    #[tokio::test]
    async fn a_quiet_owned_mob_whose_members_account_for_the_operations_composes_idle() {
        let quiet = &quiet().await;
        let s = Sessions::new();
        let tree = planner_and_quiet_helper(quiet, &s);
        println!("ROW baseline: {:?}", compose(&tree));
        assert_eq!(compose(&tree), Some(ComposedStanding::Idle));

        // The mob that is asked about answers for itself when it reads
        // busy, or unknown by another cause. (One that reads idle is
        // composed over the mobs found below it: the rows of
        // `created_mob_rows`.)
        for own in [busy(quiet), unknown_otherwise(quiet)] {
            let mut tree = planner_and_quiet_helper(quiet, &s);
            tree[0].first = Some(own);
            tree[0].second = Some(own);
            assert_eq!(compose(&tree), None, "{own:?}");
        }
        assert_eq!(compose(&[]), None);
    }

    #[tokio::test]
    async fn a_busy_owned_mob_composes_busy_in_either_round() {
        let quiet = &quiet().await;
        let s = Sessions::new();
        let mut first_round = planner_and_quiet_helper(quiet, &s);
        first_round[1].first = Some(busy(quiet));
        println!("ROW busy in the first round: {:?}", compose(&first_round));
        assert_eq!(compose(&first_round), Some(ComposedStanding::Busy));

        let mut second_round = planner_and_quiet_helper(quiet, &s);
        second_round[1].second = Some(busy(quiet));
        println!("ROW busy in the second round: {:?}", compose(&second_round));
        assert_eq!(compose(&second_round), Some(ComposedStanding::Busy));

        // A busy mob as the first round reads it: its roster and nothing
        // else, and no second round.
        let mut asked = planner_and_quiet_helper(quiet, &s).remove(0);
        asked.second = None;
        asked.held_still = false;
        let as_read = vec![asked, busy_leaf(&s.planner, quiet, &[&s.helper])];
        println!("ROW busy, read as a leaf: {:?}", compose(&as_read));
        assert_eq!(compose(&as_read), Some(ComposedStanding::Busy));
    }

    /// BUSY IS COMPOSED ONLY OVER A COVERED TREE. One busy mob below is a
    /// witness of work, but the answer is composed only when every mob
    /// below was read and the operations are accounted for exactly: beside
    /// an operation nothing accounts for, a mob that was not read, or a mob
    /// that stands unknown by another cause, the mob's own answer stands.
    #[tokio::test]
    async fn a_busy_owned_mob_composes_nothing_over_a_tree_that_is_not_covered() {
        let quiet = &quiet().await;
        let s = Sessions::new();

        let mut beside_a_stray = planner_and_quiet_helper(quiet, &s);
        beside_a_stray[0].first = Some(owned_unread(quiet, 2));
        beside_a_stray[0].second = beside_a_stray[0].first;
        beside_a_stray[0].standing.push(Some(s.stray.clone()));
        beside_a_stray[1].first = Some(busy(quiet));
        println!(
            "ROW busy beside an operation nothing accounts for: {:?}",
            compose(&beside_a_stray)
        );
        assert_eq!(compose(&beside_a_stray), None);

        // The busy mob's roster was not read: nothing says that the
        // unmatched operation is its member.
        let mut no_roster = planner_and_quiet_helper(quiet, &s);
        no_roster[1] = busy_leaf(&s.planner, quiet, &[&s.helper]);
        no_roster[1].roster = None;
        println!("ROW busy, its roster not read: {:?}", compose(&no_roster));
        assert_eq!(compose(&no_roster), None);

        // The unmatched operation is no member of the busy mob.
        let mut another_member = planner_and_quiet_helper(quiet, &s);
        another_member[1] = busy_leaf(&s.planner, quiet, &[&s.inner]);
        assert_eq!(compose(&another_member), None);

        // Two mobs the planner owns, one busy: the other one not read, or
        // unknown by another cause.
        for other in [None, Some(unknown_otherwise(quiet))] {
            let mut tree = planner_and_two_helpers(quiet, &s);
            tree[1].first = Some(busy(quiet));
            tree[2].first = other;
            tree[2].second = other;
            println!(
                "ROW one owned mob busy, the other {}: {:?}",
                other.map_or("not read", |_| "unknown by another cause"),
                compose(&tree)
            );
            assert_eq!(compose(&tree), None);
        }

        // The same tree, the second mob quiet: busy.
        let mut covered = planner_and_two_helpers(quiet, &s);
        covered[1].first = Some(busy(quiet));
        println!(
            "ROW one owned mob busy, the other quiet: {:?}",
            compose(&covered)
        );
        assert_eq!(compose(&covered), Some(ComposedStanding::Busy));
    }

    /// AN OWNED MOB THAT IS STOPPED, CLOSED OR FINISHED KEEPS THE ANSWER
    /// UNKNOWN: alone, beside a busy mob, and when it reads so only in the
    /// second round.
    #[tokio::test]
    async fn an_owned_mob_that_is_stopped_closed_or_finished_composes_nothing() {
        let quiet = &quiet().await;
        let s = Sessions::new();
        let mut stopped = *quiet;
        stopped.phase = MobState::Stopped;
        assert_eq!(stopped.standing(), MobStanding::Stopped);
        let mut closed = *quiet;
        closed.admission_closed = Some(meerkat_mob::MobAdmissionCloseReason::IdleClose);
        assert!(matches!(closed.standing(), MobStanding::Closed(_)));
        let mut completed = *quiet;
        completed.phase = MobState::Completed;
        assert!(matches!(completed.standing(), MobStanding::Finished(_)));
        let mut destroyed = *quiet;
        destroyed.phase = MobState::Destroyed;
        assert!(matches!(destroyed.standing(), MobStanding::Finished(_)));

        for (word, owned) in [
            ("stopped", stopped),
            ("closed", closed),
            ("finished (completed)", completed),
            ("finished (destroyed)", destroyed),
        ] {
            let mut alone = planner_and_quiet_helper(quiet, &s);
            alone[1].first = Some(owned);
            alone[1].second = Some(owned);
            println!("ROW the owned mob {word}: {:?}", compose(&alone));
            assert_eq!(compose(&alone), None, "{word}");

            let mut beside_busy = planner_and_two_helpers(quiet, &s);
            beside_busy[1].first = Some(busy(quiet));
            beside_busy[2].first = Some(owned);
            beside_busy[2].second = Some(owned);
            println!(
                "ROW the owned mob {word}, another owned mob busy: {:?}",
                compose(&beside_busy)
            );
            assert_eq!(compose(&beside_busy), None, "{word} beside busy");

            let mut second_round = planner_and_quiet_helper(quiet, &s);
            second_round[1].second = Some(owned);
            assert_eq!(compose(&second_round), None, "{word} in the second round");

            let mut second_round_beside_busy = planner_and_two_helpers(quiet, &s);
            second_round_beside_busy[1].second = Some(busy(quiet));
            second_round_beside_busy[2].second = Some(owned);
            assert_eq!(
                compose(&second_round_beside_busy),
                None,
                "{word} in the second round beside busy"
            );
        }
    }

    #[tokio::test]
    async fn a_second_cause_beside_the_owned_members_composes_nothing() {
        let quiet = &quiet().await;
        let s = Sessions::new();
        let mut two_causes = owned_unread(quiet, 1);
        two_causes.unread.live_channel_unread = 1;
        for owned in [*quiet, busy(quiet)] {
            let mut tree = planner_and_quiet_helper(quiet, &s);
            tree[0].first = Some(two_causes);
            tree[0].second = Some(two_causes);
            tree[1].first = Some(owned);
            tree[1].second = Some(owned);
            println!(
                "ROW a second cause, the owned mob {owned:?}: {:?}",
                compose(&tree)
            );
            assert_eq!(compose(&tree), None);
        }
    }

    #[tokio::test]
    async fn an_owned_mob_that_is_not_idle_or_was_not_read_composes_nothing() {
        let quiet = &quiet().await;
        let s = Sessions::new();

        let mut unknown = planner_and_quiet_helper(quiet, &s);
        unknown[1].first = Some(unknown_otherwise(quiet));
        unknown[1].second = unknown[1].first;
        println!("ROW the owned mob unknown: {:?}", compose(&unknown));
        assert_eq!(compose(&unknown), None);

        // Not served, or its actor refused: no observation.
        let mut unread = planner_and_quiet_helper(quiet, &s);
        unread[1].first = None;
        unread[1].second = None;
        println!("ROW the owned mob not observed: {:?}", compose(&unread));
        assert_eq!(compose(&unread), None);

        let mut no_roster = planner_and_quiet_helper(quiet, &s);
        no_roster[1].roster = None;
        assert_eq!(compose(&no_roster), None);

        // The mob that owns the operation is not in the tree at all (it is
        // not loaded, or another host serves it).
        let mut absent = planner_and_quiet_helper(quiet, &s);
        absent.truncate(1);
        println!("ROW the owned mob not in the tree: {:?}", compose(&absent));
        assert_eq!(compose(&absent), None);
    }

    #[tokio::test]
    async fn operations_the_owned_mobs_do_not_account_for_exactly_compose_nothing() {
        let quiet = &quiet().await;
        let s = Sessions::new();

        // One more operation than the owned mob's members: a session of no
        // read mob.
        let mut stray = planner_and_quiet_helper(quiet, &s);
        stray[0].first = Some(owned_unread(quiet, 2));
        stray[0].second = stray[0].first;
        stray[0].standing.push(Some(s.stray.clone()));
        println!("ROW a stray operation: {:?}", compose(&stray));
        assert_eq!(compose(&stray), None);

        // The same number, other identities: the owned mob has two members,
        // one of them seated under its own session, and the second
        // unmatched operation is a session of no read mob. A count alone
        // would match.
        let mut by_number = planner_and_quiet_helper(quiet, &s);
        by_number[0].first = Some(owned_unread(quiet, 2));
        by_number[0].second = by_number[0].first;
        by_number[0].standing.push(Some(s.stray.clone()));
        by_number[1].roster = Some([s.helper.clone(), s.inner.clone()].into());
        println!(
            "ROW two unmatched, two members, one identity: {:?}",
            compose(&by_number)
        );
        assert_eq!(compose(&by_number), None);

        // An operation that names no session.
        let mut unnamed = planner_and_quiet_helper(quiet, &s);
        unnamed[0].first = Some(owned_unread(quiet, 2));
        unnamed[0].second = unnamed[0].first;
        unnamed[0].standing.push(None);
        assert_eq!(compose(&unnamed), None);

        // The observation did not match more than the surface found
        // standing.
        let mut fewer = planner_and_quiet_helper(quiet, &s);
        fewer[0].first = Some(owned_unread(quiet, 2));
        fewer[0].second = fewer[0].first;
        assert_eq!(compose(&fewer), None);

        // A read mob that no member of the mob owns does not account for
        // an operation, though it holds the session.
        let mut not_owned = planner_and_quiet_helper(quiet, &s);
        not_owned[1].owner = Some(s.stray.clone());
        println!("ROW a mob no member owns: {:?}", compose(&not_owned));
        assert_eq!(compose(&not_owned), None);

        // A session that is a member of both mobs is the mob's own.
        let mut both = planner_and_quiet_helper(quiet, &s);
        both[0]
            .roster
            .as_mut()
            .expect("the roster")
            .insert(s.helper.clone());
        assert_eq!(compose(&both), None);
    }

    /// A mob that did not hold still between the rounds never composes
    /// `idle`. Beside quiet mobs nothing is composed at all; the one answer
    /// such a read can still compose is `busy`, on a mob below that was seen
    /// busy in a round that was read.
    #[tokio::test]
    async fn a_mob_that_did_not_hold_still_between_the_rounds_composes_no_idle() {
        let quiet = &quiet().await;
        let s = Sessions::new();
        for mob in 0..2 {
            let mut moved = planner_and_quiet_helper(quiet, &s);
            moved[mob].held_still = false;
            println!(
                "ROW mob {mob} moved between the rounds: {:?}",
                compose(&moved)
            );
            assert_eq!(compose(&moved), None);

            let mut unanswered = planner_and_quiet_helper(quiet, &s);
            unanswered[mob].second = None;
            assert_eq!(compose(&unanswered), None);
        }
        // The second observation differs from the first: one more
        // operation unmatched.
        let mut differs = planner_and_quiet_helper(quiet, &s);
        differs[0].second = Some(owned_unread(quiet, 2));
        println!(
            "ROW the second observation differs: {:?}",
            compose(&differs)
        );
        assert_eq!(compose(&differs), None);

        // The mob that was asked about turned busy, or idle, between the
        // rounds. Its second observation is compared with the first and is
        // no answer of its own: beside a quiet helper mob nothing is
        // composed, not busy either.
        for turned_into in [busy(quiet), *quiet] {
            let mut asked_moved = planner_and_quiet_helper(quiet, &s);
            asked_moved[0].second = Some(turned_into);
            println!(
                "ROW the asked mob's second observation {}: {:?}",
                turned_into.standing().as_str(),
                compose(&asked_moved)
            );
            assert_eq!(compose(&asked_moved), None);
        }

        // The same change of the asked mob beside a helper mob that reads
        // busy in the second round. The busy mob below is a witness of
        // work in a round that was read, whatever the asked mob's second
        // observation says: the read answers busy, and never idle.
        for turned_into in [busy(quiet), *quiet, owned_unread(quiet, 2)] {
            let mut beside_busy = planner_and_quiet_helper(quiet, &s);
            beside_busy[0].second = Some(turned_into);
            beside_busy[0].held_still = false;
            beside_busy[1].second = Some(busy(quiet));
            beside_busy[1].held_still = false;
            println!(
                "ROW the asked mob's second observation {} beside a busy helper mob: {:?}",
                turned_into.standing().as_str(),
                compose(&beside_busy)
            );
            assert_eq!(compose(&beside_busy), Some(ComposedStanding::Busy));
        }
    }

    /// THE SECOND ROUND OBSERVES EVERY MOB AGAIN, OR NOTHING IS COMPOSED.
    /// The first round covers the tree. When the second round ran, a mob it
    /// could not observe again (it is no longer served, or its actor refused
    /// the read) leaves the tree uncovered: nothing is composed, also when
    /// another mob below reads busy in that round. With every mob observed
    /// again, one busy mob composes busy; and a first round that already
    /// read a busy mob decides before any second observation exists.
    #[tokio::test]
    async fn a_mob_not_observed_again_in_the_second_round_composes_nothing() {
        let quiet = &quiet().await;
        let s = Sessions::new();

        // Two mobs the planner owns, both quiet in the first round. In the
        // second round one reads busy and the other was not observed.
        let mut one_missing = planner_and_two_helpers(quiet, &s);
        one_missing[1].second = Some(busy(quiet));
        one_missing[2].second = None;
        one_missing[2].held_still = false;
        println!(
            "ROW second round: one owned mob busy, the other not observed again: {:?}",
            compose(&one_missing)
        );
        assert_eq!(compose(&one_missing), None);

        // The mob that was asked about was not observed again.
        let mut asked_missing = planner_and_two_helpers(quiet, &s);
        asked_missing[1].second = Some(busy(quiet));
        asked_missing[0].second = None;
        asked_missing[0].held_still = false;
        println!(
            "ROW second round: one owned mob busy, the asked mob not observed again: {:?}",
            compose(&asked_missing)
        );
        assert_eq!(compose(&asked_missing), None);

        // Every mob observed again, one of them busy.
        let mut all_observed = planner_and_two_helpers(quiet, &s);
        all_observed[1].second = Some(busy(quiet));
        println!(
            "ROW second round: every mob observed again, one busy: {:?}",
            compose(&all_observed)
        );
        assert_eq!(compose(&all_observed), Some(ComposedStanding::Busy));

        // The first round alone: a busy mob decides before a second round.
        let mut first_round = planner_and_two_helpers(quiet, &s);
        for mob in &mut first_round {
            mob.second = None;
            mob.held_still = false;
        }
        first_round[1].first = Some(busy(quiet));
        println!(
            "ROW first round only, one owned mob busy: {:?}",
            compose(&first_round)
        );
        assert_eq!(compose(&first_round), Some(ComposedStanding::Busy));
    }

    /// THE COUNTS OF A COMPOSED ANSWER ARE ZERO. A composed answer carries
    /// the asked mob's own counts. Each of the four counts above zero makes
    /// the mob's own observation read busy, and a mob that answers for
    /// itself is never composed: so an answer that was composed, `busy`
    /// included, has all four at zero.
    #[tokio::test]
    async fn a_mob_with_a_count_above_zero_reads_busy_by_itself_and_is_not_composed() {
        let quiet = &quiet().await;
        let s = Sessions::new();
        let counted: [(&str, fn(&mut MobIdleObservation)); 4] = [
            ("roster_transitions", |observation| {
                observation.busy.roster_transitions = 1;
            }),
            ("runs", |observation| observation.busy.runs = 1),
            ("parked_admission", |observation| {
                observation.busy.parked_admission = 1;
            }),
            ("foreground_owners", |observation| {
                observation.busy.foreground_owners = 1;
            }),
        ];
        for (count, raise) in counted {
            // The asked mob's observation: the owned members unread, and
            // one count above zero.
            let mut own = owned_unread(quiet, 1);
            raise(&mut own);
            assert_eq!(own.standing(), MobStanding::Busy, "{count}: {own:?}");
            assert_eq!(own_reading(&own), OwnReading::Busy, "{count}");
            // Beside a busy helper mob, which would compose busy for a mob
            // that reads unknown with the one cause.
            let mut tree = planner_and_quiet_helper(quiet, &s);
            tree[0].first = Some(own);
            tree[0].second = Some(own);
            tree[1].first = Some(busy(quiet));
            println!(
                "ROW the asked mob's {count} above zero: {:?}",
                compose(&tree)
            );
            assert_eq!(compose(&tree), None, "{count}");
        }
        // The counts a composed answer carries, busy and idle.
        let own = owned_unread(quiet, 1);
        for composed in [ComposedStanding::Busy, ComposedStanding::Idle] {
            let wire =
                json!(MobStandingWords::composed(&own, composed).into_wire(&MobId::from("m")));
            assert_eq!(
                wire["counts"],
                json!({
                    "roster_transitions": 0,
                    "runs": 0,
                    "parked_admission": 0,
                    "foreground_owners": 0,
                }),
                "{wire}"
            );
        }
    }

    /// THE WORDS OF A COMPOSED ANSWER, on the wire and in the view a tool
    /// result carries: the composed word, no cause and no reason, the mob's
    /// own counts, and the mark with the mob's own answer in it. The view's
    /// sentence says that the answer covers the mobs the members own. The
    /// mob's own answers carry no mark and keep their own sentences.
    #[tokio::test]
    async fn the_words_of_a_composed_answer_carry_the_mark_and_the_mobs_own_counts() {
        let quiet = &quiet().await;
        let mob_id = MobId::from("planner");
        let own = owned_unread(quiet, 1);
        let own_wire = json!(MobStandingWords::of_observation(&own).into_wire(&mob_id));
        println!("ROW the mob's own answer: {own_wire}");
        assert_eq!(own_wire["standing"], json!("unknown"), "{own_wire}");
        assert_eq!(
            own_wire["causes"],
            json!(["owned_mob_members_unread"]),
            "{own_wire}"
        );
        assert!(own_wire.get("composed").is_none(), "{own_wire}");

        for (composed, word, says) in [
            (
                ComposedStanding::Idle,
                "idle",
                "in this mob or in the mobs its members own on this host",
            ),
            (
                ComposedStanding::Busy,
                "busy",
                "in a mob that a member of this mob owns on this host",
            ),
        ] {
            let wire = json!(MobStandingWords::composed(&own, composed).into_wire(&mob_id));
            println!("ROW composed {word}, on the wire: {wire}");
            assert_eq!(
                wire,
                json!({
                    "mob_id": "planner",
                    "standing": word,
                    "counts": own_wire["counts"],
                    "composed": {
                        "own_standing": "unknown",
                        "own_causes": ["owned_mob_members_unread"],
                    },
                })
            );
            let view = json!(MobStandingWords::composed(&own, composed).into_view());
            println!("ROW composed {word}, in the view: {view}");
            assert_eq!(view["standing"], json!(word), "{view}");
            assert_eq!(view["composed"], wire["composed"], "{view}");
            assert_eq!(view["counts"], wire["counts"], "{view}");
            assert!(view.get("causes").is_none(), "{view}");
            assert!(view.get("reason").is_none(), "{view}");
            assert!(
                view["sentence"].as_str().is_some_and(
                    |sentence| sentence.contains(says) && sentence.contains("own observation")
                ),
                "{view}"
            );
        }

        // The mob's own idle and busy: no mark, and the sentence of the
        // mob's own answer.
        for own in [*quiet, busy(quiet)] {
            let view = json!(MobStandingWords::of_observation(&own).into_view());
            assert!(view.get("composed").is_none(), "{view}");
            assert!(
                view["sentence"]
                    .as_str()
                    .is_some_and(|sentence| !sentence.contains("members own")),
                "{view}"
            );
        }
    }

    /// A MOB ENTERS A READ ONCE. The walk gives each mob that was found
    /// once, in the order it was found. A mob found a second time (the
    /// ownership runs in a circle, or the session that owns it is on two
    /// rosters of the read) ends the walk there: the read then composes
    /// nothing, and the mob's own answer stands.
    #[test]
    fn a_mob_met_twice_ends_the_walk() {
        let [asked, first, second, third] = ["asked", "first", "second", "third"].map(MobId::from);
        let s = Sessions::new();

        // Two mobs under the mob that was asked about, a third under the
        // first: each is read once, breadth first.
        let mut walk = TreeWalk::from_asked(&asked);
        assert_eq!(walk.next_mob(), Ok(Some((asked.clone(), None))));
        walk.found(vec![
            (first.clone(), s.planner.clone()),
            (second.clone(), s.planner.clone()),
        ]);
        assert_eq!(
            walk.next_mob(),
            Ok(Some((first.clone(), Some(s.planner.clone()))))
        );
        walk.found(vec![(third.clone(), s.helper.clone())]);
        assert_eq!(
            walk.next_mob(),
            Ok(Some((second.clone(), Some(s.planner.clone()))))
        );
        assert_eq!(
            walk.next_mob(),
            Ok(Some((third.clone(), Some(s.helper.clone()))))
        );
        assert_eq!(walk.next_mob(), Ok(None));
        println!("ROW a tree of four mobs: each read once, then the walk ends");

        // A circle: a member of the first mob owns the mob that was asked
        // about.
        let mut circle = TreeWalk::from_asked(&asked);
        assert_eq!(circle.next_mob(), Ok(Some((asked.clone(), None))));
        circle.found(vec![(first.clone(), s.planner.clone())]);
        assert_eq!(
            circle.next_mob(),
            Ok(Some((first.clone(), Some(s.planner.clone()))))
        );
        circle.found(vec![(asked.clone(), s.helper.clone())]);
        let met = circle.next_mob();
        println!("ROW the ownership runs in a circle: {met:?}");
        assert_eq!(met, Err(MetTwice(asked.clone())));

        // The session that owns the second mob is on two rosters: the mob
        // that was asked about finds it, and so does the first mob.
        let mut two_rosters = TreeWalk::from_asked(&asked);
        assert_eq!(two_rosters.next_mob(), Ok(Some((asked.clone(), None))));
        two_rosters.found(vec![
            (first.clone(), s.planner.clone()),
            (second.clone(), s.planner.clone()),
        ]);
        assert_eq!(
            two_rosters.next_mob(),
            Ok(Some((first.clone(), Some(s.planner.clone()))))
        );
        two_rosters.found(vec![(second.clone(), s.planner.clone())]);
        assert_eq!(
            two_rosters.next_mob(),
            Ok(Some((second.clone(), Some(s.planner.clone()))))
        );
        let met = two_rosters.next_mob();
        println!("ROW the owner of a mob is on two rosters: {met:?}");
        assert_eq!(met, Err(MetTwice(second)));

        // A read that ended so composes nothing.
        assert_eq!(compose(&[]), None);
    }

    #[tokio::test]
    async fn a_mob_owned_by_a_member_of_an_owned_mob_is_composed_by_the_same_rule() {
        let quiet = &quiet().await;
        let s = Sessions::new();
        let nested = |innermost: &MobIdleObservation| {
            vec![
                held_still(
                    None,
                    &owned_unread(quiet, 1),
                    &[&s.planner, &s.worker],
                    &[Some(&s.planner), Some(&s.worker), Some(&s.helper)],
                ),
                held_still(
                    Some(&s.planner),
                    &owned_unread(quiet, 1),
                    &[&s.helper],
                    &[Some(&s.helper), Some(&s.inner)],
                ),
                held_still(Some(&s.helper), innermost, &[&s.inner], &[Some(&s.inner)]),
            ]
        };
        println!("ROW two mobs deep, quiet: {:?}", compose(&nested(quiet)));
        assert_eq!(compose(&nested(quiet)), Some(ComposedStanding::Idle));
        println!(
            "ROW two mobs deep, the innermost busy: {:?}",
            compose(&nested(&busy(quiet)))
        );
        assert_eq!(compose(&nested(&busy(quiet))), Some(ComposedStanding::Busy));
        println!(
            "ROW two mobs deep, the innermost unknown: {:?}",
            compose(&nested(&unknown_otherwise(quiet)))
        );
        assert_eq!(compose(&nested(&unknown_otherwise(quiet))), None);

        // The innermost mob is not in the tree: the mob in the middle is
        // left with an operation nothing accounts for.
        let mut cut = nested(quiet);
        cut.truncate(2);
        assert_eq!(compose(&cut), None);

        // The innermost mob's member does not account for an operation of
        // the mob that is asked about: only the mobs its own members own
        // do.
        let mut skipped = nested(quiet);
        skipped[0].standing = vec![Some(s.planner.clone()), Some(s.inner.clone())];
        assert_eq!(compose(&skipped), None);
    }
}
