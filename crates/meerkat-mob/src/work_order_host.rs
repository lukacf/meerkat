//! The mob runtime's answers about its own members, for work orders.
//!
//! An order input that names a mob member stands on answers only the
//! member's host has ([`meerkat::WorkOrderHostFacts`]): the seat the member
//! holds now, whether a declaration of the host names the member for
//! offers, and whether a seat has ended. [`MobWorkOrderHostFacts`] gives
//! them for the members of ONE mob, from that mob's own machine state.
//!
//! What it reads, and nothing else:
//!
//! - the incarnation the mob runs at (fixed when the mob was created, kept
//!   by its resumes, see [`crate::MobHandle::incarnation`]);
//! - the MobMachine state the mob's actor publishes: which identities are
//!   bound to a runtime (`identity_to_runtime`), the generation of each
//!   (`identity_runtime_generations`), and a member's lifecycle
//!   (`member_lifecycle_for_identity`).
//!
//! It keeps no answer between two calls and writes nothing: every call reads
//! the state as the actor last published it. A name in a request is only the
//! key of that read. It is never an answer, and a key that names another
//! mob, or no mob member at all, reads nothing.
//!
//! A mob holds no declaration that names a member for offers and no record
//! of an operator's apply: it places members, and that is all it knows of
//! them. So a member the mob places is answered "not declared", whether
//! this process runs it or not, which admits an offer made inside the graph
//! and no offer of an exchange; and a key the mob cannot tell about is
//! answered "not applied", never "not declared". A host that holds exchange
//! declarations answers the apply from its OWN operator record and never
//! hands that question to these answers.
//!
//! An answer does not admit an order input by itself: it was read before
//! the input's commit. The commit runs inside this mob's hold
//! ([`WorkOrderHostFacts::commit_while_current`]), which reads every answer
//! the input stands on again under the guards every change of them takes
//! (the publication of the machine state, and the roster's lock, through
//! [`crate::MobHandle::while_member_generation`] for a seat that stands and
//! [`crate::MobHandle::while_member_generation_known_ended`] for one that
//! ended) and runs the commit only where each is still exactly the answer
//! given.
//!
//! "This seat has ended" is its own answer
//! ([`WorkOrderHostFacts::seat_end`]), given only from the mob's record of
//! the end and never from a member's absence: "no seat" is also what a mob
//! answers for a member it cannot tell about.

use meerkat::{
    WorkExchangeId, WorkMemberSeat, WorkMemberSeatFact, WorkOfferApplyFact, WorkOrderHoldAnswer,
    WorkOrderHostAnswer, WorkOrderHostFacts, WorkOwnerKey, WorkSeatEndFact,
};
use meerkat_core::service::MobIncarnationId;

use crate::ids::{AgentIdentity, AgentRuntimeId, Generation, MobId};
use crate::machines::mob_machine as mob_dsl;
use crate::runtime::{MemberGenerationEnd, RosterGuard};
// The crate's tokio: the native crate, or its wasm32 stand-in.
use crate::tokio;

/// The answers of one mob about its members, for work orders.
///
/// A host takes it from the mob's handle
/// ([`crate::MobHandle::work_order_host_facts`]) and installs it on the
/// WorkGraph service a party of that mob uses
/// (`WorkGraphService::with_order_host_facts`). The mob runtime installs it
/// itself on every member's service it binds.
///
/// It answers for its own mob only, and as a host that holds no
/// declaration: a member it places is "not declared". A host with several
/// mobs behind one service, or with exchange declarations (see
/// [`WorkOrderHostFacts::exchange_generation`]), wraps or replaces it (for
/// the services the mob binds for its members, through
/// [`crate::MobBuilder::with_work_order_host_facts`]). Such a host may hand
/// a member's seat, a seat's end and the member hold to these answers. It
/// answers [`WorkOrderHostFacts::offer_apply`] itself, from its own record
/// of the operator's applies: "not declared" here means only that the MOB
/// holds no declaration, and handing that answer on would say the same of a
/// member the host's own declaration names.
#[derive(Clone)]
pub struct MobWorkOrderHostFacts {
    /// The mob, through a handle that does not keep it open for its owners.
    /// Read for the mob's id and incarnation and for the roster's guard.
    mob: crate::MobHandle,
    machine_state: tokio::sync::watch::Receiver<mob_dsl::MobMachineState>,
}

impl std::fmt::Debug for MobWorkOrderHostFacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobWorkOrderHostFacts")
            .field("mob_id", self.mob.mob_id())
            .field("incarnation", &self.mob.incarnation())
            .finish_non_exhaustive()
    }
}

/// How one owner key stands in this mob, read once from one published
/// machine state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemberStanding {
    /// The mob places no member that can act or be offered work under this
    /// key, or cannot tell: another mob's key, a key that is no mob
    /// member's, an identity the mob holds bound to no runtime (a retired
    /// member's included), any key once the mob is destroyed, a member
    /// whose retirement is under way, one whose runtime is not live, a
    /// state that does not name one incarnation of the identity, and a
    /// member THIS HOST CANNOT BIND: one that has no session here, and one
    /// placed on a member host unless its placed spawn was admitted with
    /// member work orders (such a member acts through the member upcall
    /// lane and stands here).
    NoStanding,
    /// The mob places the member in `seat`: it is bound to a live runtime
    /// at that generation and is not being retired. Whether this process
    /// runs it now (it may be dormant, or recovered and not yet built) is
    /// not part of the answer.
    Placed { seat: WorkMemberSeat },
}

impl MemberStanding {
    /// The seat answer of this standing.
    pub(crate) fn seat(self) -> Option<WorkMemberSeat> {
        match self {
            Self::NoStanding => None,
            Self::Placed { seat } => Some(seat),
        }
    }

    /// The apply answer of this standing. A mob holds no declaration, so a
    /// member it places is not declared; where it places none under the
    /// key, or cannot tell, nothing is applied. "Not declared" is never
    /// said of a key the mob does not know.
    pub(crate) fn apply(self) -> WorkOfferApplyFact {
        match self {
            Self::NoStanding => WorkOfferApplyFact::NotApplied,
            Self::Placed { .. } => WorkOfferApplyFact::NotDeclared,
        }
    }
}

impl MobWorkOrderHostFacts {
    /// The answers of `mob`'s mob, read from the machine state its actor
    /// publishes on `machine_state`. `mob` is a handle that does not keep
    /// the mob open ([`crate::MobHandle::work_order_host_facts`] makes it).
    pub(crate) fn new(
        mob: crate::MobHandle,
        machine_state: tokio::sync::watch::Receiver<mob_dsl::MobMachineState>,
    ) -> Self {
        Self { mob, machine_state }
    }

    /// The mob these answers are about.
    pub fn mob_id(&self) -> &MobId {
        self.mob.mob_id()
    }

    /// The incarnation of that mob these answers are given for.
    pub fn incarnation(&self) -> MobIncarnationId {
        self.mob.incarnation()
    }

    /// The identity `key` names in this mob: `None` for a key that is no
    /// mob member's and for a key of another mob.
    pub(crate) fn member_identity(&self, key: &WorkOwnerKey) -> Option<AgentIdentity> {
        let member = key.as_mob_agent()?;
        (member.mob_id == self.mob.mob_id().as_str())
            .then(|| AgentIdentity::from(member.agent_identity))
    }

    /// Read how `key` stands, from the state the actor last published.
    ///
    /// The watch borrow stays inside this synchronous function: it never
    /// crosses an await, so it cannot hold up the actor's next publish.
    pub(crate) fn standing(&self, key: &WorkOwnerKey) -> MemberStanding {
        let Some(identity) = self.member_identity(key) else {
            return MemberStanding::NoStanding;
        };
        let state = self.machine_state.borrow();
        member_standing(&state, self.mob.incarnation(), &identity)
    }

    /// Whether this composition of the mob speaks for it: the composition
    /// authority the mob's machine holds
    /// ([`crate::MobHandle::composition_authority`]), read from the state
    /// the actor last published. The builder seeds it before any handle of
    /// the mob exists and no input changes it afterwards, so it is one
    /// answer for the whole load. A composition that does not speak (a
    /// candidate launch) answers no declared row of the register as in
    /// force.
    pub(crate) fn speaks_for_its_composition(&self) -> bool {
        let state = self.machine_state.borrow();
        matches!(
            crate::MobCompositionAuthority::from_machine_kind(state.composition_authority),
            crate::MobCompositionAuthority::Authoritative
        )
    }

    /// Whether this mob knows that the seat `seat` of the member `key` has
    /// ended, on the mob's own record and never from a member's absence
    /// ([`crate::MobHandle::member_generation_ended`]): the machine binds
    /// the identity at a later generation, or to nothing after having
    /// placed it at that generation. It cannot tell of a key that is no
    /// member's of this mob, of a seat of another incarnation of the mob (a
    /// mob created again under its id is another mob, whose record this is
    /// not), and of an identity or a generation the mob never placed: that
    /// is what its record decides. While its roster is being changed it
    /// read nothing, and says so ([`WorkSeatEndFact::NotKnown`]): the
    /// caller is told to ask again, and the next read answers from the
    /// record. A mob host is the host of a loaded mob, so "the mob is not
    /// loaded" is not an answer it gives; a host that composes mobs gives
    /// that one.
    pub(crate) fn seat_end_of(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        let Some(identity) = self.member_identity(key) else {
            return WorkSeatEndFact::CannotTell;
        };
        if seat.mob_incarnation != self.mob.incarnation() {
            return WorkSeatEndFact::CannotTell;
        }
        match self
            .mob
            .member_generation_ended(&identity, Generation::new(seat.member_generation))
        {
            MemberGenerationEnd::Ended => WorkSeatEndFact::Ended,
            MemberGenerationEnd::Stands => WorkSeatEndFact::Stands,
            MemberGenerationEnd::CannotTell => WorkSeatEndFact::CannotTell,
            MemberGenerationEnd::RosterChanging => WorkSeatEndFact::NotKnown,
        }
    }

    /// Run `commit` exactly once while this mob still gives every one of
    /// `answers`, and answer [`WorkOrderHoldAnswer::Held`]; or answer
    /// without running it: [`WorkOrderHoldAnswer::NotCurrent`] where one of
    /// them is no longer what this mob gives, and
    /// [`WorkOrderHoldAnswer::CouldNotHold`] where the roster was being
    /// changed at that moment, so that nothing was read against any of
    /// them.
    /// This is the hold of [`WorkOrderHostFacts::commit_while_current`] for
    /// the answers about mob members, all of them checked and held together
    /// in one hold: a party's own seat (the offerer of an offer, the
    /// acceptor at its accept, the holder at a close, a member that asks a
    /// sever), the acceptor's seat and apply at an offer, and a seat this
    /// mob answered has ended (a sever).
    ///
    /// What guards which answer:
    ///
    /// - A seat that has ENDED is held through the roster's guard for it
    ///   ([`crate::MobHandle::while_member_generation_known_ended`]), which
    ///   reads the mob's record of the end again under the roster's read
    ///   side. An end is for good, so nothing else has to be held for it.
    /// - A seat that STANDS, and an apply, are read from the published
    ///   machine state, so the guard every change of them takes is that
    ///   state's publication: the borrow taken here keeps the actor's next
    ///   publish out until `commit` returns, and every such answer is read
    ///   again from that one state. A change of a member's seat is also a
    ///   roster change, so the commit runs inside the roster's guard for
    ///   each standing seat as well
    ///   ([`crate::MobHandle::while_member_generation`]): a seat change
    ///   that is written to the roster and not yet published refuses the
    ///   commit too.
    ///
    /// Lock order, always and only this one: the roster's read side for
    /// each ended seat; then the machine-state borrow; then the roster's
    /// read side for each standing seat; then `commit`. The roster's read
    /// sides nest (they are read sides of one lock, only ever tried). The
    /// machine-state borrow is taken at most once: the ended seats are
    /// checked BEFORE it, because their guard reads the published state
    /// itself, and a second borrow under the first could wait behind a
    /// publish that waits for the first.
    ///
    /// Everything here is one synchronous section: nothing awaits, and no
    /// guard is ever held across an await. `commit` must not make this mob
    /// publish its machine state, and must not wait for this mob: a publish
    /// under the borrow would wait for the borrow, which waits for
    /// `commit`. A publish attempted meanwhile by the mob's actor waits for
    /// this section and proceeds after it. The roster's read side is only
    /// tried, never waited for: a roster change in progress, of any member,
    /// runs no commit and is answered [`WorkOrderHoldAnswer::CouldNotHold`]
    /// (the caller of the order input reads `authority_not_known`, nothing
    /// is written, and the same input is admitted once the roster is free).
    /// That is the only case answered so. A standing answer that differs in
    /// the published machine state is read before the roster is tried, and
    /// is not current whatever the roster does meanwhile: where the hold
    /// also carries an ended seat, whose guard is the first one tried, the
    /// standing answers are compared with the published state once before
    /// it, under a borrow that is dropped again and is no part of the lock
    /// order above.
    ///
    /// Nothing is held, `commit` is not run and the answer is
    /// [`WorkOrderHoldAnswer::NotCurrent`], where `answers` is empty, or
    /// one of them is about a key this mob seats no member under (a
    /// standing seat is what a mob holds such a commit on), or names a seat
    /// of another incarnation of the mob as ended.
    pub fn commit_while_member_answers(
        &self,
        answers: &[MobWorkOrderMemberAnswer<'_>],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        if answers.is_empty() {
            return WorkOrderHoldAnswer::NotCurrent;
        }
        let mut ended: Vec<(AgentIdentity, Generation)> = Vec::new();
        let mut standing: Vec<StandingAnswer> = Vec::new();
        for answer in answers {
            let Some(identity) = self.member_identity(answer.key()) else {
                return WorkOrderHoldAnswer::NotCurrent;
            };
            match *answer {
                MobWorkOrderMemberAnswer::SeatEnded { seat, .. } => {
                    if seat.mob_incarnation != self.mob.incarnation() {
                        return WorkOrderHoldAnswer::NotCurrent;
                    }
                    let seat = (identity, Generation::new(seat.member_generation));
                    if !ended.contains(&seat) {
                        ended.push(seat);
                    }
                }
                MobWorkOrderMemberAnswer::Seat { seat, .. } => standing.push(StandingAnswer {
                    identity,
                    seat,
                    apply: None,
                }),
                MobWorkOrderMemberAnswer::Member { seat, apply, .. } => {
                    standing.push(StandingAnswer {
                        identity,
                        seat,
                        apply: Some(apply),
                    });
                }
            }
        }
        // 0. Beside an ended seat: a standing answer that already differs
        //    is not current, whatever the roster does. Read once, under a
        //    borrow that is dropped before the first guard is tried.
        if !ended.is_empty() && self.a_standing_answer_differs(&standing) {
            return WorkOrderHoldAnswer::NotCurrent;
        }
        // 1. The roster's read side for each ended seat.
        self.commit_while_ended(&ended, &mut || {
            // 2. The machine-state borrow, 3. the roster's read side for
            //    each standing seat, 4. the commit.
            self.commit_while_standing(&standing, &mut *commit)
        })
    }

    /// Whether one of `standing` already differs from what the published
    /// machine state gives. The borrow is this function's own and is
    /// dropped when it returns: it holds nothing across a roster guard and
    /// is no part of the hold. The hold reads every standing answer again
    /// under its own borrow ([`Self::commit_while_standing`]).
    fn a_standing_answer_differs(&self, standing: &[StandingAnswer]) -> bool {
        let state = self.machine_state.borrow();
        standing.iter().any(|answer| {
            let now = member_standing(&state, self.mob.incarnation(), &answer.identity);
            now.seat() != answer.seat
                || now.seat().is_none()
                || answer.apply.is_some_and(|apply| now.apply() != apply)
        })
    }

    /// Run `then` once inside the roster's guard of every one of `ended`,
    /// each read again as ended under it, and answer what `then` answers;
    /// with `then` not run, not current where the mob no longer knows one
    /// of them ended (it cannot tell now), and could not hold where the
    /// roster is being changed.
    fn commit_while_ended(
        &self,
        ended: &[(AgentIdentity, Generation)],
        then: &mut dyn FnMut() -> WorkOrderHoldAnswer,
    ) -> WorkOrderHoldAnswer {
        match ended.split_first() {
            None => then(),
            Some(((identity, generation), rest)) => hold_answer_of(
                self.mob
                    .while_member_generation_known_ended(identity, *generation, || {
                        self.commit_while_ended(rest, then)
                    }),
            ),
        }
    }

    /// Run `commit` once while every one of `standing` is still what the
    /// published machine state gives, under that state's borrow and the
    /// roster's guard of each seat; with `commit` not run, not current
    /// where one of them differs, and could not hold where the roster is
    /// being changed. With no standing answer the commit runs as it is: the
    /// caller holds the guards of the ended seats it stands on.
    fn commit_while_standing(
        &self,
        standing: &[StandingAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        if standing.is_empty() {
            commit();
            return WorkOrderHoldAnswer::Held;
        }
        // The machine-state borrow: no publish until it is dropped.
        let state = self.machine_state.borrow();
        let mut seats: Vec<(&AgentIdentity, Generation)> = Vec::with_capacity(standing.len());
        for answer in standing {
            let now = member_standing(&state, self.mob.incarnation(), &answer.identity);
            if now.seat() != answer.seat {
                return WorkOrderHoldAnswer::NotCurrent;
            }
            if answer.apply.is_some_and(|apply| now.apply() != apply) {
                return WorkOrderHoldAnswer::NotCurrent;
            }
            let Some(held) = now.seat() else {
                return WorkOrderHoldAnswer::NotCurrent;
            };
            let seat = (&answer.identity, Generation::new(held.member_generation));
            if !seats.contains(&seat) {
                seats.push(seat);
            }
        }
        // The roster's read side for each standing seat, then the commit.
        let committed = self.commit_while_roster_holds(&seats, commit);
        drop(state);
        committed
    }

    /// Run `commit` once inside the roster's guard of every one of `seats`,
    /// taken one inside the other; with `commit` not run, not current where
    /// the roster holds one of them no longer, and could not hold where it
    /// is being changed.
    fn commit_while_roster_holds(
        &self,
        seats: &[(&AgentIdentity, Generation)],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        match seats.split_first() {
            None => {
                commit();
                WorkOrderHoldAnswer::Held
            }
            Some(((identity, generation), rest)) => {
                hold_answer_of(self.mob.while_member_generation(identity, *generation, || {
                    self.commit_while_roster_holds(rest, commit)
                }))
            }
        }
    }
}

/// What a hold answers for a roster guard that wrapped the rest of it: the
/// rest's own answer where the guard ran it, not current where the roster
/// read that the seat is not as asked, and could not hold where the roster
/// was being changed and read nothing.
fn hold_answer_of(guarded: RosterGuard<WorkOrderHoldAnswer>) -> WorkOrderHoldAnswer {
    match guarded {
        RosterGuard::Ran(answer) => answer,
        RosterGuard::NotSo => WorkOrderHoldAnswer::NotCurrent,
        RosterGuard::RosterChanging => WorkOrderHoldAnswer::CouldNotHold,
    }
}

/// An answer about a seat that stands, with the identity its key names in
/// this mob.
struct StandingAnswer {
    identity: AgentIdentity,
    seat: Option<WorkMemberSeat>,
    apply: Option<WorkOfferApplyFact>,
}

/// One answer a mob gave about one of its members, as an order input's
/// commit holds it ([`MobWorkOrderHostFacts::commit_while_member_answers`]).
/// It mirrors the member kinds of `meerkat::WorkOrderHostAnswer`, which
/// cannot be built outside its crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobWorkOrderMemberAnswer<'a> {
    /// A party's own seat, where no apply is read: the offerer of an offer,
    /// the acceptor at its accept, the holder at a close, a member that
    /// asks a sever.
    Seat {
        /// The member's owner key.
        key: &'a WorkOwnerKey,
        /// What [`WorkOrderHostFacts::member_seat`] answered.
        seat: Option<WorkMemberSeat>,
    },
    /// The two answers about the acceptor of an offer.
    Member {
        /// The member's owner key.
        key: &'a WorkOwnerKey,
        /// What [`WorkOrderHostFacts::member_seat`] answered.
        seat: Option<WorkMemberSeat>,
        /// What [`WorkOrderHostFacts::offer_apply`] answered.
        apply: WorkOfferApplyFact,
    },
    /// A seat the mob answered has ended
    /// ([`WorkOrderHostFacts::seat_end`] gave `Ended`): what a sever stands
    /// on.
    SeatEnded {
        /// The member's owner key.
        key: &'a WorkOwnerKey,
        /// The seat that has ended.
        seat: WorkMemberSeat,
    },
}

impl<'a> MobWorkOrderMemberAnswer<'a> {
    /// A party's own seat.
    pub const fn seat(key: &'a WorkOwnerKey, seat: Option<WorkMemberSeat>) -> Self {
        Self::Seat { key, seat }
    }

    /// The two answers about the acceptor of an offer: its seat and its
    /// apply.
    pub const fn member(
        key: &'a WorkOwnerKey,
        seat: Option<WorkMemberSeat>,
        apply: WorkOfferApplyFact,
    ) -> Self {
        Self::Member { key, seat, apply }
    }

    /// A seat that has ended.
    pub const fn seat_ended(key: &'a WorkOwnerKey, seat: WorkMemberSeat) -> Self {
        Self::SeatEnded { key, seat }
    }

    /// The owner key this answer is about.
    pub const fn key(&self) -> &'a WorkOwnerKey {
        match *self {
            Self::Seat { key, .. } | Self::Member { key, .. } | Self::SeatEnded { key, .. } => key,
        }
    }
}

/// How `identity` stands in the mob whose machine state is `state`, running
/// at `incarnation`.
pub(crate) fn member_standing(
    state: &mob_dsl::MobMachineState,
    incarnation: MobIncarnationId,
    identity: &AgentIdentity,
) -> MemberStanding {
    // A destroyed mob places nobody, whatever its maps still hold.
    if state.destroy_admitted || state.lifecycle_phase == mob_dsl::MobPhase::Destroyed {
        return MemberStanding::NoStanding;
    }
    let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
    // A member this host cannot bind has no standing here. The mob binds a
    // member's WorkGraph service where it builds the member's session
    // (`member_bound_workgraph_service`), and that is on this host only:
    // a member placed on a member host is built there, by that host, and a
    // member with no session here (a backend peer in its own process) is
    // built by nobody here. Nothing can act from such a member's seat on
    // this host's work graph, so work offered to it could never be
    // accepted: it is given no seat, an offer to it is refused, and it
    // holds nothing an order could wait on.
    //
    // One kind of placed member does stand here: a member whose placed
    // spawn MobMachine admitted with member work orders
    // (`placed_members_with_work_orders`, written by the remote opener of
    // that spawn, restored from its committed carrier at a start, and
    // removed with the member's placement). Its order inputs reach this
    // host on the member upcall lane, where the mob binds its WorkGraph
    // service to the member the machine admitted, so it can receive an
    // offer and answer it from its seat. Every other placed member has no
    // standing, as before.
    //
    // Two limits of this read, as they stand. A backend peer that is
    // bridged to a session on this host has a session binding and keeps
    // its seat; whether its build is one this mob binds was not
    // established. And a holder whose session binding is gone while its
    // generation stands (a rebind or a rotation under way) has no seat
    // until the binding is back: its own inputs are refused meanwhile and
    // its order is not severed, since its seat has not ended (`seat_end`
    // answers from the generation alone); nothing is written in between,
    // and both resume when the machine's state moves on.
    if state.member_placement.contains_key(&dsl_identity) {
        if !state
            .placed_members_with_work_orders
            .contains(&dsl_identity)
        {
            return MemberStanding::NoStanding;
        }
    } else if !state.member_session_bindings.contains_key(&dsl_identity) {
        return MemberStanding::NoStanding;
    }
    // The roster as applied: the identities MobMachine holds bound to a
    // runtime. The binding is removed when a retirement is finished.
    let Some(runtime_id) = state.identity_to_runtime.get(&dsl_identity) else {
        return MemberStanding::NoStanding;
    };
    // The generation history outlives a retirement; the runtime binding
    // does not. A seat is read only where the binding names the incarnation
    // at exactly the recorded generation.
    let Some(generation) = state.identity_runtime_generations.get(&dsl_identity) else {
        return MemberStanding::NoStanding;
    };
    let generation = Generation::new(generation.0);
    let current = AgentRuntimeId::new(identity.clone(), generation);
    if mob_dsl::AgentRuntimeId::from_domain(&current) != *runtime_id {
        return MemberStanding::NoStanding;
    }
    match state.member_lifecycle_for_identity(&dsl_identity).status {
        // A member whose restore failed keeps its place: the mob holds it
        // seated and repairs it there.
        mob_dsl::MobMemberLifecycleStatus::Active | mob_dsl::MobMemberLifecycleStatus::Broken => {
            MemberStanding::Placed {
                seat: WorkMemberSeat::new(incarnation, generation.get()),
            }
        }
        // A member being retired acts no more and takes no new work: it has
        // no standing from the start of its retirement, though its seat has
        // not ended yet (`seat_end` says so until the retirement is on
        // record).
        mob_dsl::MobMemberLifecycleStatus::Retiring
        | mob_dsl::MobMemberLifecycleStatus::Completed
        | mob_dsl::MobMemberLifecycleStatus::Unknown => MemberStanding::NoStanding,
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl WorkOrderHostFacts for MobWorkOrderHostFacts {
    /// The member's current seat: this mob's incarnation and the member's
    /// current generation, for a key that lowers to a member this mob
    /// places now (bound to a live runtime in the mob's machine state and
    /// not being retired), whether this process runs it or it is dormant.
    /// No seat for a key of another mob, a key that is no mob member's, an
    /// identity this mob does not hold, a retired member, a member whose
    /// retirement is under way, a member whose runtime is not live, every
    /// member of a destroyed mob, and a member this host cannot bind: one
    /// with no session here, and one placed on a member host that was not
    /// given the work order tools at its placement. Such a member's
    /// WorkGraph service is not bound by this mob, so it can act on no
    /// order, and with no seat nothing is offered to it either.
    ///
    /// A member placed on a member host WITH the work order tools
    /// ([`crate::MobBuilder::with_placed_member_work_order_tools`], or the
    /// `placed_work_orders` key of its role's profile) has its seat:
    /// MobMachine admitted its placed spawn with member work orders, its
    /// order inputs reach this host on the member upcall lane, and the mob
    /// binds its WorkGraph service to the member the machine admitted for
    /// each of them.
    ///
    /// A member being retired has no seat to act from: its accept of an
    /// offer made before the retirement started, and every other input of
    /// its own, is refused with the one value (`authority_not_live`). A
    /// member whose restore failed keeps its seat: the mob holds it seated
    /// and repairs it there. So a colleague can offer to it as to a dormant
    /// member, and the offer waits for the member's repair or runs out at
    /// its stated time; that is meant.
    ///
    /// The answer is read from the state the mob's machine publishes, with
    /// no read that can fail: it is a seat or no seat, and never "not
    /// known".
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        self.standing(key).seat().into()
    }

    /// The rule decided for this release: a member is a declared named
    /// member when the host's declaration names it, and a new offer to a
    /// declared member needs the operator's explicit apply to the member's
    /// current seat in THIS load of its mob. Seating by name does not make
    /// a member declared, and nothing a process does by itself (spawning,
    /// restoring or waking a member) is an operator's apply.
    ///
    /// A mob holds neither: no declaration that names a member for offers,
    /// and no record of an apply. So these answers are only two:
    ///
    /// - [`WorkOfferApplyFact::NotDeclared`] for a member this mob places
    ///   ([`Self::member_seat`] answers its seat), live, dormant or
    ///   recovered alike. An offer made inside the graph is then admitted
    ///   (a colleague's offer does not depend on whether this process has
    ///   built the acceptor yet), and an offer of an exchange is not.
    /// - [`WorkOfferApplyFact::NotApplied`] where the mob places no member
    ///   under the key or cannot tell: another mob's key, a key that is no
    ///   mob member's, an identity the mob does not hold, a member being
    ///   retired, a destroyed mob. "Not declared" is an answer a host gives
    ///   knowing its table, so it is never given for a key the mob does not
    ///   know.
    ///
    /// These answers never give [`WorkOfferApplyFact::AppliedInThisLoad`].
    /// A host that holds exchange declarations answers this question from
    /// its own operator record and does not delegate it here: delegated,
    /// "not declared" would be said of a member the host's declaration
    /// names.
    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.standing(key).apply()
    }

    /// Always `None`: a mob declares no exchange. Exchange declarations
    /// between mobs belong to the host above the mob runtime, so a host
    /// that has them wraps these answers (handing a member's seat, a seat's
    /// end and the member hold here, and answering the apply and the
    /// exchanges itself) or replaces them.
    async fn exchange_generation(
        &self,
        _exchange: &WorkExchangeId,
        _usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        meerkat::WorkExchangeAnswer::NotDeclared
    }

    /// Whether a seat of a member of this mob has ended, on the mob's own
    /// record of the end and never from the member's absence: `Ended` where
    /// MobMachine binds the identity at a later generation, or to nothing
    /// after having placed it at that generation (a retirement on record);
    /// `Stands` where the roster or the machine holds the member at exactly
    /// that generation (a member being retired included, until its
    /// retirement is on record); `CannotTell` for a key that is no member's
    /// of this mob, a seat of another incarnation of the mob, and an
    /// identity or a generation the mob never placed; `NotKnown` while the
    /// roster is being changed, when nothing was read
    /// ([`crate::MobHandle::member_generation_ended`]).
    ///
    /// A seat of ANOTHER incarnation of the mob is "cannot tell" here, on
    /// purpose: these answers are one mob's record, and a value of them
    /// does not know whether its mob is still the one running under its
    /// id. A host that holds the handle of the mob running under an id may
    /// know more (every earlier incarnation under that id has ended) and
    /// answer `Ended` there; that knowledge is the host's, and such a host
    /// answers it in its own wrap of these answers.
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        self.seat_end_of(key, seat)
    }

    /// The hold of an order input's commit: `commit` runs once, inside this
    /// mob's guards, only while the mob still gives exactly every answer in
    /// `answers`: a party's own seat, an acceptor's seat and apply, a seat
    /// known to have ended, all together
    /// ([`MobWorkOrderHostFacts::commit_while_member_answers`], which
    /// states the lock order and what `commit` must not do). An answer
    /// about an exchange is never held here: a mob declares none, so none
    /// stands, and an input that stands on one is not committed.
    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        let mut members = Vec::with_capacity(answers.len());
        for answer in answers {
            match answer {
                WorkOrderHostAnswer::Seat { key, seat, .. } => {
                    members.push(MobWorkOrderMemberAnswer::seat(key, *seat));
                }
                WorkOrderHostAnswer::Member {
                    key, seat, apply, ..
                } => members.push(MobWorkOrderMemberAnswer::member(key, *seat, *apply)),
                WorkOrderHostAnswer::SeatEnded { key, seat, .. } => {
                    members.push(MobWorkOrderMemberAnswer::seat_ended(key, *seat));
                }
                // An exchange, and any kind of answer this mob never gave.
                _ => return WorkOrderHoldAnswer::NotCurrent,
            }
        }
        self.commit_while_member_answers(&members, commit)
    }
}

/// The WorkGraph service one member build receives: `service` bound to the
/// member the build is for, in the seat the mob runtime builds it in, and
/// given the mob's answers about the acceptor of an offer; or `service` as
/// it is.
///
/// Everything it binds is a fact the mob runtime set, none of it read from a
/// request or a session:
///
/// - who: the member binding the mob runtime put on the build
///   (`SessionBuildOptions::mob_member_binding`), lowered to the one owner
///   key shape a mob member has ([`crate::lower_agent_identity_owner_key`]);
/// - the seat: the mob incarnation the building runtime witnesses on the
///   build (`SessionBuildOptions::mob_incarnation`) and the generation of the
///   incarnation the provision builds (`member_generation`).
///
/// A build with no member binding stays unbound, as before. A member build
/// whose seat the caller does not hold, or whose actor cannot be formed,
/// also stays unbound, with a warning that says why: an unbound service
/// refuses every work order input (`actor_required`), so the member can act
/// as nobody. `facts` are installed only on a bound service; without them a
/// bound member's offer to a mob member is refused with the one value any
/// such refusal has (`authority_not_live`) and its other inputs are
/// unaffected.
pub(crate) fn member_bound_workgraph_service(
    service: &meerkat::WorkGraphService,
    build: &meerkat_core::service::SessionBuildOptions,
    member_generation: Option<Generation>,
    facts: Option<&std::sync::Arc<dyn WorkOrderHostFacts>>,
) -> meerkat::WorkGraphService {
    bind_member_workgraph_service(service, build, member_generation, facts)
}

/// The WorkGraph tool surface a member build receives: the item tools on
/// the member's own service ([`member_bound_workgraph_service`]), and the
/// work order tools beside them only where the host asked for them
/// (`order_tools`, [`crate::MobBuilder::with_member_work_order_tools`]).
///
/// The two are separate choices of the host. Without `order_tools` the
/// surface neither lists nor dispatches an order tool, whatever answers the
/// service carries. With it, each order tool acts as the member the service
/// is bound to and is admitted on the service's answers; on a build left
/// unbound every order tool is refused (`actor_required`).
///
/// The responsibility register's tools are a third choice of the host
/// (`register`, [`crate::MobBuilder::with_member_work_register_tools`]):
/// with it the surface also offers the register tools, over the member's
/// own register service
/// ([`crate::work_register_host::MemberWorkRegisterTools::member_service`]);
/// without it no register service is built and no register tool is listed
/// or dispatched.
///
/// The surface states its caller: the member the build is for, by the
/// binding the mob runtime put on the build, lowered to the one owner key
/// shape a mob member has ([`crate::lower_agent_identity_owner_key`]). That
/// is the key the host's resolver answers for the member's session, which
/// carries the same binding as its `mob_id` and `agent_identity` labels, so
/// a call's caller is who it was; the surface does not ask the resolver, and
/// a member's call does not wait on a read of its own session. It hangs on
/// the binding alone, not on the seat: a build left unbound for want of a
/// seat still writes as its member. A build with no member binding, or one
/// whose binding lowers to no key, states no caller, and the resolver is
/// asked for each call as before.
///
/// The caller is stated here and nowhere else: where the mob's provisioner
/// builds the surface of a member it seats. A member binding on a build is
/// no proof by itself that the session runs in its mob (the factory restores
/// a stored binding at any resume), so a build the mob did not provision,
/// over a host's own tools, states nothing and its calls are bound as that
/// host binds any session's.
pub(crate) fn member_workgraph_tool_surface(
    service: &meerkat::WorkGraphService,
    build: &meerkat_core::service::SessionBuildOptions,
    member_generation: Option<Generation>,
    facts: Option<&std::sync::Arc<dyn WorkOrderHostFacts>>,
    order_tools: bool,
    register: Option<&crate::work_register_host::MemberWorkRegisterTools>,
) -> std::sync::Arc<meerkat::WorkGraphToolSurface> {
    let bound = member_bound_workgraph_service(service, build, member_generation, facts);
    let member_register = register.map(|register| register.member_service(&bound));
    let surface = meerkat::WorkGraphToolSurface::new(bound);
    let members_key = build.mob_member_binding.as_ref().and_then(|binding| {
        crate::lower_agent_identity_owner_key(
            &MobId::from(binding.mob_id.as_str()),
            &AgentIdentity::from(binding.member.as_str()),
        )
        .ok()
    });
    let surface = match members_key {
        Some(members_key) => surface.with_caller(members_key),
        None => surface,
    };
    let surface = if order_tools {
        surface.with_order_tools()
    } else {
        surface
    };
    #[cfg(test)]
    if let (Some(binding), Some(member_register)) =
        (build.mob_member_binding.as_ref(), member_register.as_ref())
    {
        crate::work_register_host::test_observation::record(
            &binding.mob_id,
            &binding.member,
            member_register,
        );
    }
    let surface = std::sync::Arc::new(match member_register {
        Some(member_register) => surface.with_register_tools(member_register),
        None => surface,
    });
    // A build's tool surface is type-erased, so the rows read what each
    // member build received here.
    #[cfg(test)]
    if let Some(binding) = build.mob_member_binding.as_ref() {
        test_observation::record(&binding.mob_id, &binding.member, &surface);
    }
    surface
}

/// How a host supplies the work order answers that each member's bound
/// WorkGraph service asks ([`crate::MobBuilder::with_work_order_host_facts`]):
/// it is handed the mob's own answers and returns the answers the mob
/// installs on every member service it binds.
pub type WorkOrderHostFactsSupply = std::sync::Arc<
    dyn Fn(MobWorkOrderHostFacts) -> std::sync::Arc<dyn WorkOrderHostFacts> + Send + Sync,
>;

/// The answers a mob installs on the member services it binds: what the
/// host's `supply` makes of the mob's `own` answers, or `own` as they are
/// where the host supplies none.
pub(crate) fn supplied_host_facts(
    supply: Option<&WorkOrderHostFactsSupply>,
    own: MobWorkOrderHostFacts,
) -> std::sync::Arc<dyn WorkOrderHostFacts> {
    match supply {
        Some(supply) => supply(own),
        None => std::sync::Arc::new(own),
    }
}

/// The refusal of a placed spawn that would give its member the work order
/// tools on a mob that holds no WorkGraph service.
///
/// It is the refusal a LOCAL member's build ends with in the same case: a
/// member whose build enables the WorkGraph tools while its mob holds no
/// service is refused by the agent factory ("WorkGraph tools enabled
/// without a host-issued namespace grant", a build error of its session).
/// A placed member has no build on this host, so the mob says the same
/// words in the same error at its spawn, before anything is compiled or
/// sent. A row holds the two texts equal.
pub(crate) fn placed_work_orders_without_a_workgraph() -> crate::error::MobError {
    crate::error::MobError::SessionError(meerkat_core::service::SessionError::Agent(
        meerkat_core::error::AgentError::BuildError(
            "Config error: WorkGraph tools enabled without a host-issued namespace grant"
                .to_string(),
        ),
    ))
}

/// `service` bound to the member `identity` of the mob `mob_id`, in the seat
/// of `incarnation` and `generation`, with `facts` installed; or why no
/// work order actor can be formed for the member.
///
/// This is the binding of [`member_bound_workgraph_service`] for a caller
/// that holds no member build: the controlling host serving a work order
/// request of a member placed on another host. Every argument is a fact of
/// the caller's own record (the mob it runs, the identity and generation
/// the mob's machine admitted the request for, the mob's incarnation):
/// none is read from the request.
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub(crate) fn workgraph_service_bound_to_member(
    service: &meerkat::WorkGraphService,
    mob_id: &MobId,
    identity: &AgentIdentity,
    incarnation: MobIncarnationId,
    generation: Generation,
    facts: &std::sync::Arc<dyn WorkOrderHostFacts>,
) -> Result<meerkat::WorkGraphService, String> {
    let owner_key = crate::lower_agent_identity_owner_key(mob_id, identity)
        .map_err(|error| format!("the member lowers to no owner key: {error}"))?;
    let seat = WorkMemberSeat::new(incarnation, generation.get());
    let actor = meerkat::WorkActor::mob_member(owner_key, seat)
        .map_err(|error| format!("no work order actor can be formed for the member: {error}"))?;
    Ok(service
        .clone()
        .bound_to(actor)
        .with_order_host_facts(std::sync::Arc::clone(facts)))
}

fn bind_member_workgraph_service(
    service: &meerkat::WorkGraphService,
    build: &meerkat_core::service::SessionBuildOptions,
    member_generation: Option<Generation>,
    facts: Option<&std::sync::Arc<dyn WorkOrderHostFacts>>,
) -> meerkat::WorkGraphService {
    let Some(binding) = build.mob_member_binding.as_ref() else {
        return service.clone();
    };
    let Some(mob_incarnation) = build.mob_incarnation else {
        tracing::warn!(
            mob_id = %binding.mob_id,
            member = %binding.member,
            "member WorkGraph service left unbound: the build carries no mob incarnation \
             witness, so the member's seat is unknown"
        );
        return service.clone();
    };
    let Some(member_generation) = member_generation else {
        tracing::warn!(
            mob_id = %binding.mob_id,
            member = %binding.member,
            "member WorkGraph service left unbound: the provision names no member \
             generation, so the member's seat is unknown"
        );
        return service.clone();
    };
    let owner_key = match crate::lower_agent_identity_owner_key(
        &MobId::from(binding.mob_id.as_str()),
        &AgentIdentity::from(binding.member.as_str()),
    ) {
        Ok(owner_key) => owner_key,
        Err(error) => {
            tracing::warn!(
                mob_id = %binding.mob_id,
                member = %binding.member,
                %error,
                "member WorkGraph service left unbound: the member binding lowers to no \
                 owner key"
            );
            return service.clone();
        }
    };
    let seat = WorkMemberSeat::new(mob_incarnation.incarnation(), member_generation.get());
    let actor = match meerkat::WorkActor::mob_member(owner_key, seat) {
        Ok(actor) => actor,
        Err(error) => {
            tracing::warn!(
                mob_id = %binding.mob_id,
                member = %binding.member,
                %error,
                "member WorkGraph service left unbound: no work order actor can be formed \
                 for the member"
            );
            return service.clone();
        }
    };
    let bound = service.clone().bound_to(actor);
    match facts {
        Some(facts) => bound.with_order_host_facts(std::sync::Arc::clone(facts)),
        None => bound,
    }
}

/// The WorkGraph service each member build received, in build order, for
/// the rows: a build's tool surface is type-erased, so a row cannot read
/// the service back from the build. Test builds only.
#[cfg(test)]
pub(crate) mod test_observation {
    use std::sync::{Mutex, PoisonError};

    type MemberSurface = std::sync::Arc<meerkat::WorkGraphToolSurface>;
    type MemberBuild = (String, String, MemberSurface);

    static MEMBER_BUILDS: Mutex<Vec<MemberBuild>> = Mutex::new(Vec::new());

    pub(super) fn record(mob_id: &str, member: &str, surface: &MemberSurface) {
        MEMBER_BUILDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((mob_id.to_string(), member.to_string(), surface.clone()));
    }

    /// The tool surface each build of `member` in mob `mob_id` received,
    /// in build order: the very object the build carries.
    pub(crate) fn surfaces_of(mob_id: &str, member: &str) -> Vec<MemberSurface> {
        MEMBER_BUILDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(mob, name, _)| mob == mob_id && name == member)
            .map(|(_, _, surface)| surface.clone())
            .collect()
    }

    /// The service each build of `member` in mob `mob_id` received, in
    /// build order.
    pub(crate) fn services_of(mob_id: &str, member: &str) -> Vec<meerkat::WorkGraphService> {
        surfaces_of(mob_id, member)
            .iter()
            .map(|surface| surface.service().clone())
            .collect()
    }

    /// The actor each build of `member` in mob `mob_id` was bound to, in
    /// build order; `None` for a build left unbound.
    pub(crate) fn builds_of(mob_id: &str, member: &str) -> Vec<Option<meerkat::WorkActor>> {
        services_of(mob_id, member)
            .iter()
            .map(|service| service.bound_actor().cloned())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Named here because `super::*` brings the crate's own `tokio` beside
    // the external crate's, and an attribute's path may not be ambiguous.
    use crate::tokio;
    use std::sync::Arc;

    fn scoped_service() -> meerkat::WorkGraphService {
        meerkat::WorkGraphService::with_scope(
            Arc::new(meerkat::MemoryWorkGraphStore::new()),
            "mob.orders-mob",
            meerkat::WorkNamespace::new("orders").expect("namespace"),
        )
    }

    fn member_build(mob_id: &str, member: &str) -> meerkat_core::service::SessionBuildOptions {
        meerkat_core::service::SessionBuildOptions {
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: mob_id.to_string(),
                role: "worker".to_string(),
                member: member.to_string(),
            }),
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            ..Default::default()
        }
    }

    /// Answers nothing: only its presence on a bound service is read.
    struct NoAnswers;

    #[async_trait::async_trait]
    impl WorkOrderHostFacts for NoAnswers {
        async fn member_seat(&self, _key: &WorkOwnerKey) -> WorkMemberSeatFact {
            WorkMemberSeatFact::NoSeat
        }
        async fn offer_apply(&self, _key: &WorkOwnerKey) -> WorkOfferApplyFact {
            WorkOfferApplyFact::NotApplied
        }
        async fn exchange_generation(
            &self,
            _exchange: &WorkExchangeId,
            _usage: meerkat::WorkExchangeUse<'_>,
        ) -> meerkat::WorkExchangeAnswer {
            meerkat::WorkExchangeAnswer::NotDeclared
        }
        // By name, as every answer of this host: it knows of no seat's
        // end and holds nothing across a commit.
        async fn seat_end(&self, _key: &WorkOwnerKey, _seat: WorkMemberSeat) -> WorkSeatEndFact {
            WorkSeatEndFact::CannotTell
        }
        fn commit_while_current(
            &self,
            _answers: &[WorkOrderHostAnswer],
            _commit: &mut dyn FnMut(),
        ) -> WorkOrderHoldAnswer {
            WorkOrderHoldAnswer::NotCurrent
        }
    }

    #[test]
    fn work_order_member_build_binds_the_service_to_that_member_in_its_seat() {
        let build = member_build("orders-mob", "reviewer");
        let incarnation = build
            .mob_incarnation
            .expect("the build carries its mob incarnation")
            .incarnation();
        let facts: Arc<dyn WorkOrderHostFacts> = Arc::new(NoAnswers);

        let bound = member_bound_workgraph_service(
            &scoped_service(),
            &build,
            Some(Generation::new(3)),
            Some(&facts),
        );

        let expected = meerkat::WorkActor::mob_member(
            WorkOwnerKey::mob_agent("orders-mob", "reviewer").expect("owner key"),
            WorkMemberSeat::new(incarnation, 3),
        )
        .expect("the member's actor");
        assert_eq!(bound.bound_actor(), Some(&expected));
    }

    #[test]
    fn work_order_two_members_of_one_mob_are_bound_as_two_actors() {
        let service = scoped_service();
        let reviewer = member_build("orders-mob", "reviewer");
        let mut liaison = member_build("orders-mob", "liaison");
        liaison.mob_incarnation = reviewer.mob_incarnation;

        let reviewer_bound =
            member_bound_workgraph_service(&service, &reviewer, Some(Generation::INITIAL), None);
        let liaison_bound =
            member_bound_workgraph_service(&service, &liaison, Some(Generation::INITIAL), None);
        // The same member in a later generation is another actor too.
        let reviewer_respawned =
            member_bound_workgraph_service(&service, &reviewer, Some(Generation::new(1)), None);

        let reviewer_actor = reviewer_bound.bound_actor().expect("reviewer is bound");
        assert_ne!(Some(reviewer_actor), liaison_bound.bound_actor());
        assert_ne!(Some(reviewer_actor), reviewer_respawned.bound_actor());
        assert_eq!(
            reviewer_actor.owner_key(),
            Some(&WorkOwnerKey::mob_agent("orders-mob", "reviewer").expect("owner key"))
        );
        // The shared service the members were bound from stays unbound.
        assert!(service.bound_actor().is_none());
    }

    #[test]
    fn work_order_host_build_without_a_member_binding_stays_unbound() {
        let build = meerkat_core::service::SessionBuildOptions {
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            ..Default::default()
        };
        let facts: Arc<dyn WorkOrderHostFacts> = Arc::new(NoAnswers);

        let service = member_bound_workgraph_service(
            &scoped_service(),
            &build,
            Some(Generation::INITIAL),
            Some(&facts),
        );

        assert!(service.bound_actor().is_none());
    }

    #[test]
    fn work_order_member_build_without_a_seat_stays_unbound() {
        let service = scoped_service();
        let build = member_build("orders-mob", "reviewer");

        // No generation: the caller holds no fact of the incarnation built.
        let no_generation = member_bound_workgraph_service(&service, &build, None, None);
        assert!(no_generation.bound_actor().is_none());

        // No mob incarnation witness: the build was not made by a runtime
        // that runs the member's mob.
        let mut unwitnessed = member_build("orders-mob", "reviewer");
        unwitnessed.mob_incarnation = None;
        let no_incarnation =
            member_bound_workgraph_service(&service, &unwitnessed, Some(Generation::INITIAL), None);
        assert!(no_incarnation.bound_actor().is_none());
    }

    #[test]
    fn work_order_member_binding_that_lowers_to_no_owner_key_stays_unbound() {
        // A segment with the key's own separator names no member.
        let build = member_build("orders-mob", "review/er");

        let service = member_bound_workgraph_service(
            &scoped_service(),
            &build,
            Some(Generation::INITIAL),
            None,
        );

        assert!(service.bound_actor().is_none());
    }

    /// The host's answer for a session: every session is `answer`'s, and
    /// how often it was asked.
    struct CountedAnswer {
        asked: std::sync::atomic::AtomicUsize,
        answer: Option<WorkOwnerKey>,
    }

    impl CountedAnswer {
        fn naming(answer: Option<WorkOwnerKey>) -> Arc<Self> {
            Arc::new(Self {
                asked: std::sync::atomic::AtomicUsize::new(0),
                answer,
            })
        }

        fn asked(&self) -> usize {
            self.asked.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl meerkat::AttentionTargetRealmResolver for CountedAnswer {
        async fn member_owner_key_for_session(
            &self,
            _session_id: &meerkat_core::SessionId,
        ) -> Result<Option<WorkOwnerKey>, meerkat::WorkGraphError> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.answer.clone())
        }
    }

    /// One `workgraph_create` through `surface`, dispatched in `session`,
    /// and the actor its event names.
    async fn actor_of_a_create(
        surface: &meerkat::WorkGraphToolSurface,
        session: &meerkat_core::SessionId,
    ) -> serde_json::Value {
        async fn answer_of(
            surface: &meerkat::WorkGraphToolSurface,
            session: &meerkat_core::SessionId,
            name: &str,
            args: serde_json::Value,
        ) -> serde_json::Value {
            use meerkat_core::AgentToolDispatcher as _;

            let raw =
                serde_json::value::RawValue::from_string(args.to_string()).expect("raw arguments");
            let context = meerkat_core::ToolDispatchContext::default()
                .with_runtime_identity(session.clone(), None);
            let outcome = surface
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: "member-surface-call",
                        name,
                        args: &raw,
                    },
                    &context,
                )
                .await
                .expect("the call is answered");
            serde_json::from_str(&outcome.result.text_content()).expect("tool result json")
        }

        let made = answer_of(
            surface,
            session,
            "workgraph_create",
            serde_json::json!({ "title": "made through the member's surface" }),
        )
        .await;
        let id = made["receipt"]["id"].clone();
        let feed = answer_of(surface, session, "workgraph_events", serde_json::json!({})).await;
        feed["events"]
            .as_array()
            .expect("events")
            .iter()
            .find(|event| event["item_id"] == id)
            .expect("the event of the create")["actor"]
            .clone()
    }

    fn key_json(key: &WorkOwnerKey) -> serde_json::Value {
        serde_json::to_value(key).expect("owner key json")
    }

    /// A member build's surface states the member as the caller of its
    /// calls: the host's resolver is asked nothing, and a write's event
    /// names the member. The resolver of this row names no member for any
    /// session, so a call bound by its answer would be the session's. It
    /// hangs on the binding alone: a build left unbound for want of a seat
    /// states the member all the same.
    #[tokio::test]
    async fn a_member_builds_tool_surface_states_the_member_as_its_caller() {
        let host = CountedAnswer::naming(None);
        let service = scoped_service().with_attention_realm_resolver(host.clone());
        let build = member_build("orders-mob", "reviewer");
        let member = key_json(&WorkOwnerKey::mob_agent("orders-mob", "reviewer").expect("key"));
        let session = meerkat_core::SessionId::new();

        let seated = member_workgraph_tool_surface(
            &service,
            &build,
            Some(Generation::INITIAL),
            None,
            false,
            None,
        );
        assert!(seated.service().bound_actor().is_some());
        assert_eq!(actor_of_a_create(&seated, &session).await, member);

        let unseated = member_workgraph_tool_surface(&service, &build, None, None, false, None);
        assert!(
            unseated.service().bound_actor().is_none(),
            "no seat: the service is bound to no order actor"
        );
        assert_eq!(actor_of_a_create(&unseated, &session).await, member);

        assert_eq!(
            host.asked(),
            0,
            "the host is asked nothing about the session of a member's call"
        );
    }

    /// A build with no member binding, and a member build whose binding
    /// lowers to no owner key, state no caller: the host's resolver is asked
    /// for each call that depends on its caller, and its answer is the
    /// caller, as before.
    #[tokio::test]
    async fn a_build_that_names_no_member_key_leaves_the_caller_to_the_hosts_resolver() {
        let named = WorkOwnerKey::mob_agent("orders-mob", "named-by-the-host").expect("key");
        let session = meerkat_core::SessionId::new();
        let no_binding = meerkat_core::service::SessionBuildOptions {
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            ..Default::default()
        };
        // A segment with the key's own separator names no member.
        let no_key = member_build("orders-mob", "review/er");

        for (build, why) in [
            (&no_binding, "no member binding"),
            (&no_key, "a binding that lowers to no key"),
        ] {
            let host = CountedAnswer::naming(Some(named.clone()));
            let service = scoped_service().with_attention_realm_resolver(host.clone());
            let surface = member_workgraph_tool_surface(
                &service,
                build,
                Some(Generation::INITIAL),
                None,
                false,
                None,
            );
            assert_eq!(
                actor_of_a_create(&surface, &session).await,
                key_json(&named),
                "{why}: the caller is the host's answer for the session"
            );
            assert_eq!(
                host.asked(),
                1,
                "{why}: the host is asked once, for the write"
            );
        }
    }
}
