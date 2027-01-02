//! The work order service: what a host binds and what a caller may ask.
//!
//! An order input is an act of a party, so every one of them needs the
//! actor the HOST bound on the service ([`WorkGraphService::bound_to`]); no
//! request field, tool argument or stored context can name it. A new offer
//! to a mob member also needs two answers only the host has
//! ([`WorkOrderHostFacts`]); they are asked inside the offer, after every
//! check that is about the offerer itself, and handed as they were given
//! to the lifecycle machine, which decides on them.
//!
//! Decided once (the simplest sound choices; see CHANGELOG), by the
//! generated `WorkOrderLifecycleMachine` wherever the rule is about the
//! order's own lifecycle:
//!
//! - **Who may be offered work.** Both answers are handed to the machine
//!   as the host gave them: a mob member the host's declaration
//!   names needs the operator's apply on its current seat in this load; a
//!   mob member no declaration names is admitted for an offerer of this
//!   graph, and for no offer of an exchange; an owner that is no mob member
//!   needs no host answer. The host answers; Core never reads a roster.
//!   The party the record holds is then built from those answers
//!   ([`WorkOrderDesignation::pin_new_offer_acceptor`]).
//! - **An answer does not admit by itself.** A host's answer is taken
//!   before the commit it admits, so that commit is written inside the
//!   host's hold ([`WorkOrderHostFacts::commit_while_current`]): an answer
//!   that changed since writes nothing. One hold carries every answer a
//!   commit stands on. For an offer: the offerer's own standing and the
//!   acceptor's answers together. For an accept: the acceptor's seat and
//!   apply as they stand then (the same fold as at the offer), and for the
//!   receiving half of an exchange its declaration's generation. For a
//!   closure: the holder's seat. A decline and a withdrawal only release
//!   and are held on nothing. A host that holds nothing admits none of the
//!   held inputs, and a store that cannot run a hold refuses them before
//!   the host is asked. A host that could not read what its answer about
//!   an exchange stands on says so ([`WorkExchangeAnswer::NotKnown`]):
//!   that is the absence of a fact, the lifecycle machine is not asked
//!   with a made-up one, and the input is answered `authority_not_known`
//!   with nothing written, after every check the machine made before it
//!   asked for that fact. The hold has the same third answer: a host that
//!   could not hold its answers across the write, and read no change of
//!   one, says so ([`WorkOrderHoldAnswer::CouldNotHold`]), and the input
//!   is answered `authority_not_known` with nothing written and no key
//!   recorded; a hold in which an answer no longer stands is
//!   `authority_not_live`. Which of the two a caller reads is the host's
//!   word: a host that answers "not current" for a hold it could not
//!   keep is told as not live. Since not every step runs a hold, a host that
//!   mirrors the halves of an exchange is told of every committed step of
//!   an order that exchange carries, after the commit
//!   ([`WorkOrderHostFacts::exchange_order_moved`]): a notice that admits
//!   and refuses nothing.
//! - **One refusal about the acceptor.** Whatever is wrong on the
//!   acceptor's side of a new offer (not declared, not seated, not applied
//!   in this load, applied to another seat, an answer of the wrong kind),
//!   the offerer is answered `authority_not_live` and nothing else. The
//!   pin's own `acceptor_not_seated` never leaves an offer, and a service
//!   with no host answers installed answers the same value: no caller sees
//!   a code for a host that is not set up.
//! - **The offerer's own checks come first**, the live slot of the subject
//!   item included, so a refusal about the offerer's own request never
//!   depends on a fact about the acceptor.
//! - **A refused offer writes nothing**: no order, no key, no event. A
//!   repeat of the same key after a refusal is a new attempt.
//! - **No expiry of its own.** An order stands until it is decided,
//!   withdrawn, replaced, closed or its own stated offer time runs out. No
//!   timer ends one: an offer that ran out is recorded by the input of a
//!   party that meets it (an accept, a decline, a withdrawal), as an act
//!   of no party, and an accepted order ends without a closure only when its
//!   holder hands the item on under a later order, is found to hold the
//!   item no longer, or is gone.
//! - **No accepted order of a local holder is stranded.** A holder that
//!   holds the item no longer, or whose seat has ended, cannot close. The
//!   order's read says so where the item shows it, and the offerer, or an
//!   operator of the host, ends such an order with one input of its own
//!   ([`WorkOrderInput::Sever`]): a lapse where the holder holds no longer,
//!   a sever where the host answers, held across the commit, that it
//!   KNOWS the holder's seat to have ended
//!   ([`WorkOrderHostFacts::seat_end`]); then the item's claim is released
//!   through the item's own lifecycle and the item's attention is stopped.
//!   That release is an act of the holder's own graph: where the OTHER
//!   SIDE of an exchange asks for the sever, as the offerer of a receiving
//!   half, the order alone ends with the same cause, and the item, its
//!   claim and its attention stay as they are. No input of the other side
//!   of an exchange releases an item of this graph.
//!   It ends nothing a live holder holds, and nothing on an answer of a
//!   host that cannot tell: a mob that is not loaded seats nobody, and its
//!   seats still stand. An operator is a principal the HOST marked as one
//!   at binding ([`WorkGraphService::as_order_operator`]); Core cannot
//!   tell one from any other principal, so an unmarked principal is a
//!   party of an order or nobody. A marked operator reads ONE order by its
//!   id, for the version its sever must name, and lists none: its own page
//!   holds its own orders. The page of every order of its scope is a
//!   separate read the host asks for by name
//!   ([`WorkGraphService::operator_orders_page`]), made of that read by
//!   id, and refused without the mark.
//! - **A holder on the other side of an exchange is ended by the other
//!   side.** The offerer's and an operator's sever of such an order is
//!   `counterpart_decides`. The other side ends its half by its closure,
//!   or, where its holder's seat ended, by its own sever of the half
//!   ([`WorkOrderInput::Sever`] made by the order's acceptor on the other
//!   side): the order is severed with the cause the lifecycle machine
//!   names, and no item of this graph is touched. Core cannot check a
//!   seat in another graph; it takes the other side's word as it takes
//!   that party's decline or closure, which end the same half. Each
//!   needs the declaration at the generation the order pinned, so after
//!   the exchange is declared again nothing ends that order but the
//!   host's own sever (next). NOT covered in this release: the offerer's
//!   own request to take such work back does not reach the other side.
//! - **The host's own sever is made by no party.** A host that withdraws
//!   an exchange ends each half that exchange carries, offered or
//!   accepted, with [`WorkGraphService::sever_order`], on a service it
//!   built with the origin of its own act and the exchange it withdraws
//!   ([`WorkGraphService::with_sever_origin`]) and bound to NO actor: a
//!   member, a principal and the other side cannot make it, and no
//!   request or name a caller supplies stands for the host. An order is
//!   reached only where its party on the other side was pinned to the
//!   exchange the host names: a half of another exchange answers as an
//!   order that does not exist. It ends the order, recorded with the
//!   cause the lifecycle machine names, once under a key derived from
//!   the request. Ending the exchange ends the order with its reason and
//!   not the item the receiving side claimed: the subject item, its
//!   claim and its attention are untouched, a live claim goes on under
//!   the item's ordinary rules, and an actor with its own authority over
//!   the item may act on it separately. A sever the other host carried
//!   through an exchange is not served by this build.
//!
//! - **A read is made for its reader.** A party reads its own orders and
//!   nobody else's, as a value of its own shape
//!   ([`WorkOrderRead`]): the key and digest of an input are given only to
//!   the party that made it.
//! - **An observer reads what the exchange shows.** A principal the HOST
//!   marked as an observer of one exchange at one generation of its
//!   declaration ([`WorkGraphService::observing_orders`]) reads the orders
//!   THIS graph sent under that exchange at that generation, by id and as
//!   a page that names the exchange (a half this graph received answers
//!   as an order that does not exist; the same order is read as the
//!   sending half in the graph that offered it), and reads NO MORE than the other side of that
//!   exchange is told: the offerer's title, description and terms only
//!   where the mark's disclosure says so; each party as the exchange
//!   names it, a party of this graph by the reference the host names it
//!   by to the other side; a closure's outcome; a standing derived from what is
//!   shown; and never the parent, a replaced or replacing order, an item
//!   of this graph, an evidence id, a successor, an input's key or
//!   digest, a host's fence reference, or a reason of a party of this
//!   graph. It is no grant of Core's: Core cannot tell who may watch an exchange,
//!   so the host says so at binding, from its own current declaration,
//!   and an unmarked principal is a party of an order or nobody. The mark
//!   is of the binding, counts for a bound host principal only, admits no
//!   input, and reaches no order of another exchange or generation.
//! - **A key is its caller's.** An input key is recorded per caller, seat
//!   included: two callers that choose the same key text never meet each
//!   other's input, as a replay, as a conflict or as a refusal.
//!
//! How the service is built: every input is ONE call of the store's
//! `commit_order_step`, which writes the order, the key's receipt, the
//! ledger entry and the item part together or not at all. Which input is
//! legal, by whom, at which version and on which facts, and what a move
//! does to the subject item and to the attention bound to it, is decided
//! by the generated `WorkOrderLifecycleMachine`, asked through
//! `order_lifecycle`, and nowhere else. This service decides nothing of
//! it: it states the request's shape, answers a replayed key, gathers the
//! facts the machine names in the order it names them (the stored order,
//! then the subject item, the host last), runs its own checks of the
//! subject item (the item's own preconditions) where the machine asks for
//! them, and commits the move the machine answers, inside
//! the host's hold of every answer that move stands on. The item part of
//! a commit is made only where it does exactly what the machine names for
//! the move. The subject item changes only through
//! [`WorkGraphMachine`]'s published transitions.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::json;

use crate::WorkGraphError;
use crate::machine::{ChildJoinDisposition, WorkGraphMachine};
use crate::order::{
    OfferWorkOrderRequest, SeverWorkOrderRequest, WorkActor, WorkActorSource, WorkAuthorityBasis,
    WorkCounterpartOrderRef, WorkCounterpartPartyRef, WorkExchangeId, WorkMemberSeat,
    WorkMemberSeatFact, WorkOfferApplyFact, WorkOrder, WorkOrderCarried, WorkOrderCloseOutcome,
    WorkOrderClosure, WorkOrderDecision, WorkOrderDesignation, WorkOrderError, WorkOrderEvent,
    WorkOrderEvidenceRef, WorkOrderFilter, WorkOrderId, WorkOrderInput, WorkOrderInputKind,
    WorkOrderInputRequest, WorkOrderKind, WorkOrderLapseCause, WorkOrderOutcome, WorkOrderParent,
    WorkOrderParty, WorkOrderPinFact, WorkOrderReceipt, WorkOrderRefusal, WorkOrderRole,
    WorkOrderScope, WorkOrderSeverOrigin, WorkOrderSeverSource, WorkOrderState, WorkOrderStep,
    WorkOrderSubject, WorkOrderTransfer, WorkSeatEndFact,
};
use crate::order_hold::{WorkOrderCommitHold, WorkOrderHeldStepOutcome};
use crate::order_lifecycle::{
    self, AcceptorAnswer, ActorRelation, ApplyAnswer, CloseKind, FactsNeeded, ItemPreconditions,
    LifecycleAnswer, LifecycleInput, LifecycleInvalid, LifecycleRefusal, OfferedSubject, PartyKind,
    SeatEndAnswer, StandingAnswer, SubjectAct, SubjectActs, SubjectClaim, SubjectItem,
    WorkOrderTransition, event_kind_of_last_step, whole_ms,
};
use crate::order_read::{WorkOrderRead, read_for, read_for_observer};
use crate::order_store::{
    WorkOrderItemCondition, WorkOrderItemPart, WorkOrderKeyedInput, WorkOrderLiveSlot,
    WorkOrderPagePosition, WorkOrderQuery, WorkOrderSecondWrite, WorkOrderStepCommit,
    WorkOrderStepOutcome,
};
use crate::read_page::{self, PageRead};
use crate::service::{WorkGraphService, bounded_collection_limit};
use crate::store::{
    WorkGraphStore, child_join_disposition_with_graph, unresolved_blocker_count_with_graph,
};
use crate::types::{
    ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest, ReleaseWorkItemRequest,
    WorkAdmission, WorkAdmissionKey, WorkEdge, WorkEdgeKind, WorkEvidenceRef, WorkGraphEvent,
    WorkGraphEventKind, WorkItem, WorkItemId, WorkItemRef, WorkOwner, WorkOwnerKey, WorkStatus,
};

/// The answers about a new offer's acceptor that only the host has.
///
/// The host implements this on its real state (the mob's roster and
/// declaration, the exchange declarations) and installs it with
/// [`WorkGraphService::with_order_host_facts`]. Core asks all of them that
/// concern the acceptor's kind in every case, never one in place of
/// another, and never reads a name the caller supplied as an answer.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkOrderHostFacts: Send + Sync {
    /// Which seat the local mob member named by `key` holds now, in this
    /// load of its mob: [`WorkMemberSeatFact::Seated`] with that seat, and
    /// [`WorkMemberSeatFact::NoSeat`] when the host read its record and
    /// seats no such member. [`WorkMemberSeatFact::NotKnown`] when the
    /// host could not read what the answer stands on: that is never "no
    /// seat", and the input is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`], with nothing written, so
    /// the same input can be made again.
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact;

    /// Whether the host's declaration names the member `key` as one that
    /// may be offered work, and whether the operator's apply has reached a
    /// seat of it in this load. [`WorkOfferApplyFact::NotKnown`] when the
    /// host could not read what the answer stands on: that is never "not
    /// applied", and the offer is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`], with nothing written, so
    /// the same offer can be made again.
    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact;

    /// The generation at which the declaration of `exchange` stands now
    /// FOR THIS USE of it: for the party of this graph that uses the
    /// exchange and the party on the other side that `usage` names
    /// ([`WorkExchangeAnswer::Declared`]).
    /// [`WorkExchangeAnswer::NotDeclared`] when the host read its
    /// declarations and none stands that admits that use: no such
    /// exchange, a counterpart it does not name, or a local party it does
    /// not let use it (a member that is no declared offerer, or one in
    /// another seat than the host would admit).
    /// [`WorkExchangeAnswer::NotKnown`] when the host could not read what
    /// the answer stands on: that is never "not declared", and the input
    /// is answered [`WorkOrderRefusal::AuthorityNotKnown`], with nothing
    /// written, so the same input can be made again.
    ///
    /// The host makes its own check of who may use an exchange HERE: the
    /// question hands it the asker, with its owner key and the seat it is
    /// pinned to, and no request can state either. A host whose declaration
    /// names the members that may offer under an exchange answers
    /// `NotDeclared` for every other member, and that offer is refused
    /// with the one value and writes nothing.
    ///
    /// Where the host's hold of the answer also stands on the seat a
    /// received half was sent from, it answers that seat with the
    /// generation ([`WorkExchangeAnswer::DeclaredFrom`]): the hold of the
    /// same input is handed it back
    /// ([`WorkOrderHostAnswer::Exchange`]), so the host keeps nothing
    /// between its answer and its hold.
    async fn exchange_generation(
        &self,
        exchange: &WorkExchangeId,
        usage: WorkExchangeUse<'_>,
    ) -> WorkExchangeAnswer;

    /// Whether the seat `seat` of the local mob member `key` has ended.
    ///
    /// An accepted order is severed for its holder only on
    /// [`WorkSeatEndFact::Ended`], and that is an answer a host gives from
    /// its own record of the end (the member placed again in a later seat,
    /// retired, its mob created again), never from the absence of a
    /// member: [`Self::member_seat`] answers a seat for no member of a mob
    /// that is not loaded, and those seats stand. A host whose record
    /// does not say that the seat ended answers
    /// [`WorkSeatEndFact::CannotTell`]: nothing is ended, and the sever is
    /// refused `authority_not_live`. A host that could not read its record
    /// at this moment (its mob is not loaded, its roster is being changed)
    /// answers [`WorkSeatEndFact::NotKnown`], never "cannot tell" in its
    /// place: nothing is ended either, and the sever is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`], with nothing written, so
    /// the same input can be made again.
    ///
    /// Required, with no default: each answer is a host's own, and none is
    /// given for a host that did not state it. A host that keeps no record
    /// of ends answers [`WorkSeatEndFact::CannotTell`] by name: it knows,
    /// now and later, that it cannot say, so the input is refused as not
    /// live and no repeat changes that. [`WorkSeatEndFact::NotKnown`] is
    /// only for a read that was not made now and can be made later.
    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact;

    /// Invoke `commit` exactly once while this host would still give EVERY
    /// one of `answers`, and answer [`WorkOrderHoldAnswer::Held`]; or
    /// answer without invoking it: [`WorkOrderHoldAnswer::NotCurrent`]
    /// where one of them is no longer the answer this host gave, and
    /// [`WorkOrderHoldAnswer::CouldNotHold`] where this host could not
    /// hold them across the commit now and read no change of one.
    ///
    /// An order input that stands on what this host answered (an offer to
    /// or by a mob member or an exchange, an accept, a closure, the end of
    /// an order whose holder is gone) is not admitted by that answer alone:
    /// it was taken before the store's write boundary. The store calls this
    /// INSIDE its boundary, and the input is written only by `commit`. The
    /// host holds, across `commit`, the guard that every change of each of
    /// those answers takes (a member placed again, an apply made or
    /// withdrawn, a declaration changed), reads the answers again under
    /// it, and invokes `commit` only where each is still exactly the answer
    /// given. A token read earlier, an unrelated lock or an observation of
    /// another process is not that guard.
    ///
    /// `answers` is never empty, and all of it is held together in this
    /// one call: an offer between two mob members hands the offerer's seat
    /// and the acceptor's answers at once, so a host whose guards are not
    /// reentrant takes them once, in its own order. An accept hands the
    /// acceptor's own seat ([`WorkOrderHostAnswer::Seat`]) and no apply:
    /// the apply is the rule of a new offer, held at that offer's commit.
    ///
    /// The store already holds its write lock or transaction: do not call
    /// back into the WorkGraph store here, and take no lock that a writer
    /// of the store may hold.
    ///
    /// This is called on the thread the store runs its write on, which
    /// need not be the caller's: the SQLite store runs the step, and with
    /// it this call, on a blocking thread of the runtime, and `commit`
    /// then runs there for as long as the write takes. It is called once,
    /// synchronously, and the guard is the host's for exactly that call:
    /// nothing here may lean on the calling task (a task-local value, a
    /// guard the task already holds) or on being on a worker thread of the
    /// runtime. The caller may be gone by then (a tool call past its
    /// deadline): the step is still committed only inside this hold.
    ///
    /// The write is the fact, whatever is answered after it: a step whose
    /// `commit` the host invoked is that step's own outcome, and a hold
    /// that did not invoke `commit` wrote nothing. Of the holds that
    /// invoked nothing, only [`WorkOrderHoldAnswer::CouldNotHold`] is told
    /// to the caller as `authority_not_known` (nothing written, no key
    /// recorded, the same input can be made again); every other one is
    /// told as `authority_not_live`.
    ///
    /// Required, with no default: each answer that invokes nothing is a
    /// statement of this host ("an answer changed", "I could not hold them
    /// now"), and a host that made neither reading must not be answered
    /// for. A host that never holds its answers across a commit admits no
    /// input that stands on one of them, and says in its own
    /// implementation which of the two it answers.
    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer;

    /// A committed step moved an order that `exchange` carries: one of the
    /// order's parties is on the other side of that exchange. It is told as
    /// well for a step that wrote an order between two local parties on an
    /// item on which an order `exchange` carries was closed as handed over:
    /// the later steps of a handed-on half's successors. That second kind
    /// can be told for a later, unrelated order on the same item too.
    ///
    /// A notice, and nothing more: it admits nothing, refuses nothing and
    /// is asked no answer. It is for a host that mirrors a half to the
    /// other side. An input that stands on no host answer (a decline, a
    /// withdrawal, an offer's expiry or a lapse that a commit observed,
    /// the host's own sever) is committed without the host's hold, so the
    /// hold alone does not tell the host that a half moved.
    ///
    /// It is called once per committed step, after the commit and outside
    /// both the store's write and the host's hold, so a host may take its
    /// own guards in it; it is never called for a refused or a replayed
    /// input. It is a prompt and not the record: a notice is lost when
    /// the process ends between the commit and the call, and the stored
    /// orders of the exchange are what a host reads to find every move.
    /// It must not block and must not panic. It runs in the step's unit
    /// (`WorkGraphService::unit`): on the caller's task while the caller
    /// is there, where a panic in it fails a caller whose input was
    /// committed; and on a task of the unit's own where the caller was
    /// dropped while the step waited in the store, where a panic in it
    /// fails nobody. A step that was committed is told either way, so the
    /// notice can come after the call that made the step is gone.
    ///
    /// The default does nothing, and that is the true answer of a host
    /// that mirrors no half to another side: it has nobody to prompt, and
    /// nothing stands on the notice. A host that mirrors, and a host that
    /// wraps another host's answers, answers it or forwards it.
    fn exchange_order_moved(&self, _exchange: &WorkExchangeId) {}

    /// Whether the other side of `exchange` has the offer `order` yet: the
    /// order this graph sent it, whose party on the other side is pinned
    /// under `generation` of the exchange's declaration.
    ///
    /// Asked when the order is READ, and only then: by
    /// [`WorkGraphService::get_order`] and for each order of a
    /// [`WorkGraphService::orders_page`], for an order the reader offered
    /// to the other side of an exchange whose stored state is `offered`
    /// (and for an operator the host marked, on its read of an order by its
    /// id and on each order of its page of every order). The
    /// answer is shown to that reader as it is given
    /// ([`WorkOrderRead::carried`]) and decides nothing: no input stands on
    /// it, no commit holds it and nothing is written. A host that mirrors
    /// a half to the other side answers from what its carrier knows now:
    /// [`WorkOrderCarried::NotYet`] for an offer whose receiving half it
    /// has not written, [`WorkOrderCarried::Carried`] only for one it saw
    /// written, and [`WorkOrderCarried::NotKnown`] for everything else,
    /// never "carried" in its place. It gives no cause, and it answers
    /// from its own state: it must not load, wait for or write anything
    /// of the other side for a read.
    ///
    /// The default answers "not known", which is no fact about any offer
    /// and the true answer of a host that carries nothing: it never says
    /// "carried" or "not yet" for a reading nobody made. A host that wraps
    /// another host's answers must forward this method to it, or answer it
    /// itself: a wrapper that forwards only the required methods gets this
    /// default, and everyone it serves reads `not_known`.
    async fn sending_half_carried(
        &self,
        _exchange: &WorkExchangeId,
        _generation: u64,
        _order: &WorkOrderId,
    ) -> WorkOrderCarried {
        WorkOrderCarried::NotKnown
    }
}

/// Who uses an exchange, as a host is asked about it
/// ([`WorkOrderHostFacts::exchange_generation`]).
///
/// The service builds it from the bound actor and the order; no request
/// has a field for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkExchangeUse<'a> {
    /// The party of THIS graph that uses the exchange, as it is pinned: a
    /// mob member with its seat, or an owner that is no mob member. At an
    /// offer to the other side it is the offerer; at an input on an order
    /// that already stands it is that order's local party (the member that
    /// accepts a receiving half, the offerer when the other side accepts
    /// or closes); at the other side's offer to an owner of this graph
    /// that is NO mob member it is that owner, as the offer names it, so a
    /// declaration can refuse an owner it does not name. `None` only at
    /// the other side's offer to a MOB MEMBER: that member is not pinned
    /// yet, and the host is asked about it next, by its seat and its apply.
    pub local: Option<&'a WorkOrderParty>,
    /// Which side of the order the party of this graph is on: the order's
    /// offerer, or its acceptor. The service states it from the step it
    /// is committing, for every use, and it has no default: an offer to
    /// the other side and the acceptance of work the other side offered
    /// are two uses of an exchange, and a declaration that lets a party
    /// do one need not let it do the other. Also stated where `local` is
    /// `None`.
    pub local_side: WorkExchangeLocalSide,
    /// The party on the other side of the exchange.
    pub counterpart: &'a WorkCounterpartPartyRef,
    /// The order's reference to the other side's order, where the order
    /// carries one: the reference the other side stated when it offered
    /// the half. It is named at that offer, at the acceptance of the half
    /// and at every later input on it, so a host that keeps which of its
    /// halves each reference belongs to can answer for THAT half and not
    /// only for the party. `None` where the order carries none: an offer
    /// to the other side, and every use of a sending half.
    pub counterpart_order: Option<&'a WorkCounterpartOrderRef>,
}

impl<'a> WorkExchangeUse<'a> {
    /// The use of an exchange by `local`, on `local_side` of the order,
    /// with `counterpart`.
    pub const fn new(
        local: Option<&'a WorkOrderParty>,
        local_side: WorkExchangeLocalSide,
        counterpart: &'a WorkCounterpartPartyRef,
    ) -> Self {
        Self {
            local,
            local_side,
            counterpart,
            counterpart_order: None,
        }
    }

    /// The same use, for an order that carries `counterpart_order` as its
    /// reference to the other side's order.
    #[must_use]
    pub const fn with_counterpart_order(
        mut self,
        counterpart_order: Option<&'a WorkCounterpartOrderRef>,
    ) -> Self {
        self.counterpart_order = counterpart_order;
        self
    }
}

/// What a host answers about one use of an exchange
/// ([`WorkOrderHostFacts::exchange_generation`]).
///
/// "Declared" (with or without the seat a half was sent from), "not
/// declared" and "not known", and no default. "Not declared" is a fact
/// the host read; "not known" is the absence of one. A host that cannot
/// read what the answer stands on (a store it has not loaded and cannot
/// read now, a load in flight) says so, and never answers "not declared"
/// in its place: the first refuses the use, the second only says to ask
/// again.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeAnswer {
    /// A declaration stands that admits this use, at this generation.
    Declared(u64),
    /// A declaration stands that admits this use, at this generation, and
    /// the host read the seat the half was sent from
    /// ([`WorkSendingSeat`]): what a host answers for the act of a party
    /// of this graph on a half it RECEIVED
    /// ([`WorkExchangeLocalSide::Acceptor`], with the half's
    /// [`WorkExchangeUse::counterpart_order`]), where its hold stands on
    /// that seat too.
    ///
    /// The lifecycle machine is told the generation and nothing of the
    /// seat. The service keeps the seat beside the answer and hands it
    /// back, by value, to the hold of that input
    /// ([`WorkOrderHostAnswer::Exchange`]): a host needs no record of its
    /// own between its answer and its hold. The service hands back what
    /// the host answered for either side of a use, and reads nothing of
    /// it: answering a seat only where a hold stands on one is the host's
    /// own rule.
    DeclaredFrom(u64, WorkSendingSeat),
    /// The host read its declarations, and none stands that admits this
    /// use.
    NotDeclared,
    /// The host could not read what the answer stands on. Nothing is
    /// decided on it: the input is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`] and writes nothing.
    NotKnown,
}

impl WorkExchangeAnswer {
    /// The generation the host read, `None` where it read that no
    /// declaration admits the use, and beside it the seat the half was
    /// sent from where the host answered one. A host that could not read
    /// gave no fact to hand to the lifecycle machine: the service stops
    /// there, after every check the machine made before it asked for
    /// this fact, and answers the refusal that says to ask again.
    fn read(self) -> Result<(Option<u64>, Option<WorkSendingSeat>), WorkOrderError> {
        match self {
            Self::Declared(generation) => Ok((Some(generation), None)),
            Self::DeclaredFrom(generation, sending) => Ok((Some(generation), Some(sending))),
            Self::NotDeclared => Ok((None, None)),
            Self::NotKnown => Err(WorkOrderRefusal::AuthorityNotKnown.into()),
        }
    }
}

/// The seat a half was sent from, as the host read it when it answered
/// for the half's exchange ([`WorkExchangeAnswer::DeclaredFrom`]).
///
/// It is the host's own reading, kept by the service only between that
/// answer and the hold of the same input: it is stored on no order, told
/// to no party and to no lifecycle machine, and compared by nobody but
/// the host, in its hold. Which mob the member sits in is not here: the
/// host reads it again, in its hold, from the declaration that stands at
/// the answer's generation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct WorkSendingSeat {
    /// The owner key of the member that sent the half, in its own graph.
    pub key: WorkOwnerKey,
    /// The seat of that member the host read.
    pub seat: WorkMemberSeat,
    /// Where the host read the seat.
    pub read: WorkSendingSeatRead,
}

impl WorkSendingSeat {
    /// The seat `seat` of the sending member `key`, read as `read` says.
    pub const fn new(key: WorkOwnerKey, seat: WorkMemberSeat, read: WorkSendingSeatRead) -> Self {
        Self { key, seat, read }
    }
}

/// Where a host read the seat a half was sent from
/// ([`WorkSendingSeat::read`]).
///
/// Two readings that are never equal to each other: a seat read from a
/// mob that runs is held by that mob's own hold of the seat, and a seat
/// read from a stored mob is held only while nothing of that mob has
/// begun since.
///
/// The reading is of one process: the number of a stored reading comes
/// from a sequence that starts again with the host's process. It is kept
/// only between an answer and the hold of the same input and is never
/// written anywhere, and so that it cannot be, neither this type nor the
/// two that carry it can be serialized (asserted beside the order types'
/// other compile-time assertions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkSendingSeatRead {
    /// From the sending member's mob while this host ran it.
    Loaded,
    /// From the stored record of the sending member's mob while this host
    /// did not run it.
    #[non_exhaustive]
    Stored {
        /// The number of that mob's latest begin when the host read, from
        /// one increasing sequence over all the mobs the host keeps: the
        /// record that stands for the mob takes a number where it is made
        /// and a higher one at every load, re-attempt, create, registration
        /// and release of it. The reading stands while the number is the
        /// same.
        loads: u64,
    },
}

impl WorkSendingSeatRead {
    /// The reading of a seat from a stored mob whose latest begin had the
    /// number `loads`.
    pub const fn stored(loads: u64) -> Self {
        Self::Stored { loads }
    }

    /// The number a stored reading was made at; `None` for a seat read
    /// from a mob that ran.
    pub const fn stored_at(self) -> Option<u64> {
        match self {
            Self::Loaded => None,
            Self::Stored { loads } => Some(loads),
        }
    }
}

/// A generation the host read, or its reading that none stands. There is
/// no conversion from a missing answer to "not known": a host says that
/// by name.
impl From<Option<u64>> for WorkExchangeAnswer {
    fn from(generation: Option<u64>) -> Self {
        generation.map_or(Self::NotDeclared, Self::Declared)
    }
}

/// The seat the host read, `None` where it read that it seats no such
/// member. A host that could not read gave no fact to hand to the
/// lifecycle machine: the service stops there, after every check the
/// machine made before it asked for this fact, and answers the refusal
/// that says to ask again.
fn seat_read(answer: WorkMemberSeatFact) -> Result<Option<WorkMemberSeat>, WorkOrderError> {
    match answer {
        WorkMemberSeatFact::Seated(seat) => Ok(Some(seat)),
        WorkMemberSeatFact::NoSeat => Ok(None),
        WorkMemberSeatFact::NotKnown => Err(WorkOrderRefusal::AuthorityNotKnown.into()),
    }
}

/// What a host answers to the hold of an input's answers across its
/// commit ([`WorkOrderHostFacts::commit_while_current`]).
///
/// Three answers, and no default. "Not current" is a fact the host read
/// under its guard: one of the answers is no longer the answer it gave,
/// and the same input would be refused again. "Could not hold" is the
/// absence of one: the host could not hold its answers across the write
/// now (a guard another writer has at this moment, a stored answer it
/// could not read again), it read no change of any of them, and the same
/// input can be made again. A host never answers "not current" in its
/// place: the first tells the caller the authority is not live, the
/// second only says to ask again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkOrderHoldAnswer {
    /// Every answer still stood under the host's guard, and the host
    /// invoked the commit exactly once inside it.
    Held,
    /// One of the answers no longer stands. The commit was not invoked:
    /// the input is answered [`WorkOrderRefusal::AuthorityNotLive`] and
    /// writes nothing.
    NotCurrent,
    /// The host could not hold its answers across the commit, and read no
    /// change of one. The commit was not invoked: the input is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`] and writes nothing, no key
    /// is recorded, and the same input, under the same key, can be made
    /// again.
    CouldNotHold,
}

/// `true` for a commit the host ran inside its hold, `false` for an
/// answer that no longer stands. There is no conversion to "could not
/// hold": a host says that by name.
impl From<bool> for WorkOrderHoldAnswer {
    fn from(held: bool) -> Self {
        if held { Self::Held } else { Self::NotCurrent }
    }
}

/// Which side of an order the party of THIS graph is on, in a use of an
/// exchange ([`WorkExchangeUse::local_side`]).
///
/// The other side of the exchange is on the opposite side of the same
/// order. A host that does not know a value admits nothing for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkExchangeLocalSide {
    /// The party of this graph is the order's offerer: it offers, or
    /// offered, work to the other side (a sending half).
    Offerer,
    /// The party of this graph is the order's acceptor: the other side
    /// offers, or offered, it work (a receiving half).
    Acceptor,
}

/// What a host answered about one party of an order input: a value
/// [`WorkOrderHostFacts::commit_while_current`] is asked to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkOrderHostAnswer {
    /// The two answers about a local mob member that is offered work.
    #[non_exhaustive]
    Member {
        /// The member's owner key.
        key: WorkOwnerKey,
        /// The seat [`WorkOrderHostFacts::member_seat`] answered, `None`
        /// where it answered that the host seats no such member. No hold
        /// is asked for an answer the host did not know: that input wrote
        /// nothing.
        seat: Option<WorkMemberSeat>,
        /// What [`WorkOrderHostFacts::offer_apply`] answered. No hold is
        /// asked for an answer the host did not know: that input wrote
        /// nothing.
        apply: WorkOfferApplyFact,
    },
    /// The answer about an exchange, with the use it was asked for: the
    /// hold asks the same question again, for the same asker.
    #[non_exhaustive]
    Exchange {
        /// The exchange.
        exchange: WorkExchangeId,
        /// What [`WorkOrderHostFacts::exchange_generation`] read: the
        /// generation, or `None` for "not declared". No hold is asked
        /// for an answer the host did not know: that input wrote nothing.
        generation: Option<u64>,
        /// The party of this graph the question named
        /// ([`WorkExchangeUse::local`]).
        local: Option<WorkOrderParty>,
        /// The side of the order the question named for that party
        /// ([`WorkExchangeUse::local_side`]).
        local_side: WorkExchangeLocalSide,
        /// The party on the other side the question named
        /// ([`WorkExchangeUse::counterpart`]).
        counterpart: WorkCounterpartPartyRef,
        /// The order's reference to the other side's order the question
        /// named ([`WorkExchangeUse::counterpart_order`]).
        counterpart_order: Option<WorkCounterpartOrderRef>,
        /// The seat the half was sent from, exactly as the host answered
        /// it with the generation
        /// ([`WorkExchangeAnswer::DeclaredFrom`]); `None` where the host
        /// answered none. The hold is handed the host's own value back:
        /// the service compares nothing of it and changes nothing of it.
        sending: Option<WorkSendingSeat>,
    },
    /// The one answer about a local mob member's seat, where no apply is
    /// read: the offerer of an offer, the acceptor at its accept, the
    /// holder at its closure, and the member that asks for an order to be
    /// severed. Each answered its own seat.
    #[non_exhaustive]
    Seat {
        /// The member's owner key.
        key: WorkOwnerKey,
        /// The seat [`WorkOrderHostFacts::member_seat`] answered, `None`
        /// where it answered that the host seats no such member. No hold
        /// is asked for an answer the host did not know: that input wrote
        /// nothing.
        seat: Option<WorkMemberSeat>,
    },
    /// The host answered that this seat of a local mob member has ended
    /// ([`WorkOrderHostFacts::seat_end`] gave
    /// [`WorkSeatEndFact::Ended`]): what a sever stands on. The hold runs
    /// the commit only where the host still KNOWS that end under its
    /// guard; it is never held on a seat's mere absence.
    #[non_exhaustive]
    SeatEnded {
        /// The member's owner key.
        key: WorkOwnerKey,
        /// The seat that has ended: the seat the severed order pinned.
        seat: WorkMemberSeat,
    },
}

/// The host's answers one order input stands on, held across its commit.
///
/// The service owns it: the store may take it to the thread it runs the
/// commit on ([`WorkGraphStore::commit_order_step_held`]), where the host's
/// hold is then asked.
struct HeldAnswers {
    facts: Option<Arc<dyn WorkOrderHostFacts>>,
    file: Option<(Arc<dyn crate::WorkOrderFileAuthority>, Box<WorkOrder>)>,
    answers: Vec<WorkOrderHostAnswer>,
    /// The host answered that it could not hold the answers
    /// ([`WorkOrderHoldAnswer::CouldNotHold`]). The store tells only
    /// whether the step ran; this is what the service reads beside it,
    /// and only where the step did not run. A store calls the hold once
    /// for a step ([`WorkOrderCommitHold::commit_if_current`]); the word
    /// kept here is the last call's, so a store that asked again would be
    /// read by its last answer and never by an earlier one.
    could_not_hold: AtomicBool,
}

impl WorkOrderCommitHold for HeldAnswers {
    fn commit_if_current(&self, commit: &mut dyn FnMut()) -> bool {
        // The store's one write runs inside both holds. Even a principal
        // assignment with no seat answers still needs its file hold.
        let answer = match (&self.facts, &self.file) {
            (Some(facts), Some((authority, order))) => {
                let mut file_answer = None;
                let seat_answer = facts.commit_while_current(&self.answers, &mut || {
                    file_answer = Some(authority.commit_while_authorized(order, commit));
                });
                file_answer.unwrap_or(seat_answer)
            }
            (Some(facts), None) => facts.commit_while_current(&self.answers, commit),
            (None, Some((authority, order))) => authority.commit_while_authorized(order, commit),
            (None, None) => WorkOrderHoldAnswer::CouldNotHold,
        };
        self.could_not_hold.store(
            matches!(answer, WorkOrderHoldAnswer::CouldNotHold),
            Ordering::SeqCst,
        );
        matches!(answer, WorkOrderHoldAnswer::Held)
    }
}

/// What one input does beside moving its order: the item part of the
/// commit and what the order records of it.
struct OrderStepEffects {
    /// The order's subject after the step, when the step changes it.
    subject: Option<WorkOrderSubject>,
    /// The item part of the commit.
    item: WorkOrderItemPart,
    /// Items the step does not write but depends on.
    conditions: Vec<WorkOrderItemCondition>,
    /// The subject item's revision before the step, when it touched an
    /// existing item.
    item_revision_before: Option<u64>,
    /// The subject item's revision after the step, when it touched or
    /// created the item.
    item_revision_after: Option<u64>,
    /// The owners a whole-item transfer moved the item between.
    transfer: Option<(WorkOwnerKey, WorkOwnerKey)>,
    /// How the order was closed.
    closure: Option<WorkOrderClosure>,
    /// Why the order lapsed, for a lapse.
    lapse_cause: Option<WorkOrderLapseCause>,
    /// A second order the step ends on the same item.
    second: Option<WorkOrderSecondWrite>,
    /// What the item part does to the subject item and its attention, act
    /// by act with the revision each was applied at. The commit is made
    /// only where this is exactly what the lifecycle machine names for the
    /// move.
    realized: SubjectActs,
}

impl OrderStepEffects {
    /// The step moves its order and nothing else.
    const fn order_only() -> Self {
        Self {
            subject: None,
            item: WorkOrderItemPart::None,
            conditions: Vec::new(),
            item_revision_before: None,
            item_revision_after: None,
            transfer: None,
            closure: None,
            lapse_cause: None,
            second: None,
            realized: SubjectActs {
                item: Vec::new(),
                stop_attention: false,
            },
        }
    }
}

/// What the host answered about the acceptor a new offer designates: the
/// two raw facts the lifecycle machine reads, the same answers in the form
/// the pinned party is built from, and the answer the commit holds.
struct AcceptorAnswers {
    answer: AcceptorAnswer,
    apply: ApplyAnswer,
    pin: WorkOrderPinFact,
    applied: WorkOfferApplyFact,
    held: WorkOrderHostAnswer,
}

/// What the offerer's own checks of a new offer found: the item part, the
/// parent's condition and the order the offer replaces.
struct OffererChecks {
    item: WorkOrderItemPart,
    parent_condition: Option<WorkOrderItemCondition>,
    replaced: Option<(WorkOrder, WorkOrderTransition)>,
}

/// What an input of a party stands on beside the stored order, as raw
/// facts: who asks, the version it read, the store's time, whether a host
/// answers and the store can hold an answer, and the facts of the later
/// stages as far as the lifecycle machine has asked for them.
#[derive(Debug, Clone, Copy)]
struct PartyInputFacts {
    actor: ActorRelation,
    actor_kind: PartyKind,
    operator_mark: bool,
    expected_version: u64,
    now_utc_ms: u64,
    host_answers_installed: bool,
    store_holds_steps: bool,
    /// What the order offers, and the item revision it pinned for an
    /// existing subject.
    offered: (OfferedSubject, u64),
    /// The outcome a closure states.
    close: CloseKind,
    /// Whether this service's own checks of what the input does to the
    /// subject item hold: run where the machine asks for them, and stated
    /// only as holding (where one fails, its refusal is the answer and the
    /// machine is asked no further).
    item_preconditions: ItemPreconditions,
    /// The subject item as read: its status, its claim, the claim's lease
    /// and its revision.
    subject: Option<(SubjectItem, SubjectClaim, Option<u64>, u64)>,
    /// The acting party's own standing: the acceptor's at its accept, the
    /// holder's at its closure.
    own_standing: StandingAnswer,
    /// A counterpart offerer's standing, at the accept of its order.
    offerer_standing: StandingAnswer,
    holder_seat_end: SeatEndAnswer,
    asker_standing: StandingAnswer,
}

/// The lifecycle machine's input for `input`, from the facts read so far.
fn lifecycle_input(input: &WorkOrderInput, facts: &PartyInputFacts) -> LifecycleInput {
    let PartyInputFacts {
        actor,
        actor_kind,
        operator_mark,
        expected_version,
        now_utc_ms,
        host_answers_installed,
        store_holds_steps,
        offered: (offered_subject, pinned_revision),
        close,
        item_preconditions,
        subject,
        own_standing,
        offerer_standing,
        holder_seat_end,
        asker_standing,
    } = *facts;
    let (subject_item, subject_claim, claim_lease_expires_at_utc_ms, read_revision) =
        subject.unwrap_or((SubjectItem::NotRead, SubjectClaim::NoClaim, None, 0));
    match input {
        WorkOrderInput::Accept {} => LifecycleInput::Accept {
            actor,
            expected_version,
            now_utc_ms,
            host_answers_installed,
            store_holds_steps,
            acceptor_standing: own_standing,
            offerer_standing,
            offered_subject,
            subject_revision: pinned_revision,
            item_preconditions,
        },
        WorkOrderInput::Decline { .. } => LifecycleInput::Decline {
            actor,
            expected_version,
            now_utc_ms,
        },
        WorkOrderInput::Withdraw { .. } => LifecycleInput::Withdraw {
            actor,
            expected_version,
            now_utc_ms,
        },
        WorkOrderInput::Close { .. } => LifecycleInput::Close {
            actor,
            expected_version,
            now_utc_ms,
            subject_item,
            subject_claim,
            claim_lease_expires_at_utc_ms,
            host_answers_installed,
            store_holds_steps,
            holder_standing: own_standing,
            outcome: close,
            subject_revision: read_revision,
            item_preconditions,
        },
        WorkOrderInput::Sever { .. } => LifecycleInput::Sever {
            actor,
            actor_kind,
            operator_mark,
            expected_version,
            now_utc_ms,
            subject_item,
            subject_claim,
            claim_lease_expires_at_utc_ms,
            host_answers_installed,
            store_holds_steps,
            holder_seat_end,
            asker_standing,
            subject_revision: read_revision,
        },
    }
}

/// The items of the orders `step` writes that no exchange carries (both
/// parties local), each with its order's scope and once: where a chain that
/// was handed on from an order an exchange carries is looked for.
fn local_order_items(step: &WorkOrderStepCommit) -> Vec<(WorkOrderScope, WorkItemId)> {
    let mut items: Vec<(WorkOrderScope, WorkItemId)> = Vec::new();
    let orders =
        std::iter::once(&step.order).chain(step.second.as_ref().map(|second| &second.order));
    for order in orders {
        if !(order.offerer.is_local() && order.acceptor.is_local()) {
            continue;
        }
        if let Some(item_id) = order.subject.item_id() {
            let scope = WorkOrderScope::new(order.realm_id.clone(), order.namespace.clone());
            if !items.iter().any(|(at, id)| {
                at.realm_id == scope.realm_id && at.namespace == scope.namespace && id == item_id
            }) {
                items.push((scope, item_id.clone()));
            }
        }
    }
    items
}

/// The exchanges that carry an order `step` writes (the step's order and
/// a second order written with it): each exchange a party of such an order
/// is on the other side of, once.
fn exchanges_carrying(step: &WorkOrderStepCommit) -> Vec<WorkExchangeId> {
    let mut exchanges: Vec<WorkExchangeId> = Vec::new();
    let orders =
        std::iter::once(&step.order).chain(step.second.as_ref().map(|second| &second.order));
    for order in orders {
        for party in [&order.offerer, &order.acceptor] {
            if let WorkOrderDesignation::Counterpart { exchange, .. } = party.designation()
                && !exchanges.contains(&exchange)
            {
                exchanges.push(exchange);
            }
        }
    }
    exchanges
}

impl WorkGraphService {
    /// One page of the LIVE orders of this scope (offered or accepted) that
    /// the exchange this service withdraws carries: what the host's own
    /// sever ([`Self::sever_order`]) may end, newest first.
    ///
    /// Host code only, on the service the host bound for its own sever
    /// ([`Self::with_sever_origin`]) and to no actor: a host that ends the
    /// halves of an exchange it withdraws, or of a mob that is gone, finds
    /// them here without binding a party for each. It is served to nobody
    /// else: a service with a bound actor, with no sever origin, or with
    /// the origin of a sever carried from the other host answers
    /// [`WorkOrderRefusal::OperationNotServed`]. It is no caller's door:
    /// no tool and no RPC method reaches it.
    ///
    /// An order is listed by the test the sever applies: one of its two
    /// parties is on the other side of THAT exchange, the id compared
    /// whole. Every generation of the exchange is listed, and each entry
    /// names the generation its order was pinned under, so a host that
    /// settles one generation takes those. An entry holds what a sever
    /// names and nothing of the order's content. The page holds at most
    /// `limit` entries (100 when absent, at most 1000); when more remain,
    /// the second value is an opaque cursor that continues after the
    /// page's last order. An order that ended is listed no more, so an
    /// empty first page says that nothing of the exchange is open here.
    pub async fn orders_of_the_withdrawn_exchange(
        &self,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> Result<(Vec<crate::order_read::WorkOrderCarriedHalf>, Option<String>), WorkOrderError>
    {
        let not_served = || {
            WorkOrderError::from(WorkOrderRefusal::OperationNotServed {
                operation: SeverWorkOrderRequest::OPERATION,
            })
        };
        let Some((origin, withdrawn)) = self.order_sever_origin.as_ref() else {
            return Err(not_served());
        };
        if matches!(origin, WorkOrderSeverOrigin::Carried { .. }) || self.bound_actor().is_some() {
            return Err(not_served());
        }
        let (realm_id, namespace) = self.scope(None, None)?;
        let limit = bounded_collection_limit(limit)?;
        let mut query = WorkOrderQuery::new(realm_id, namespace);
        query.exchange = Some(withdrawn.clone());
        query.states = [WorkOrderState::Offered, WorkOrderState::Accepted]
            .into_iter()
            .collect();
        query.after = cursor
            .map(|cursor| {
                read_page::decode_cursor::<WorkOrderPagePosition>(&cursor, PageRead::Orders)
                    .map(|cursor| cursor.key)
            })
            .transpose()?;
        // One more than the page, to learn whether orders remain.
        query.limit = Some(limit.saturating_add(1));
        let mut orders = self.store().list_orders(query).await?;
        let more = orders.len() > limit;
        orders.truncate(limit);
        let next_cursor = match orders.last() {
            Some(last) if more => Some(read_page::encode_cursor(
                PageRead::Orders,
                &WorkOrderPagePosition::of(last),
                None,
            )?),
            _ => None,
        };
        let halves: Vec<_> = orders
            .into_iter()
            .filter_map(|order| carried_half(order, Some(withdrawn)))
            .collect();
        Ok((halves, next_cursor))
    }

    /// A copy of this service that lists the live orders ANY exchange
    /// carries ([`Self::orders_carried_by_exchanges`]).
    ///
    /// Host code only, and never on a service a caller reaches: like the
    /// origin of the host's own sever ([`Self::with_sever_origin`]) it is a
    /// fact the host binds from its own path, and no request, tool argument
    /// or stored context states it. A copy that is also bound to an actor
    /// ([`Self::bound_to`]) lists nothing.
    #[must_use]
    pub fn listing_carried_orders(mut self) -> Self {
        self.order_carried_listing = true;
        self
    }

    /// One page of the LIVE orders of this scope (offered or accepted) that
    /// SOME exchange carries, whichever it is, newest first: what a host
    /// reads where it has no exchange to name, before it decides which of
    /// them its own sever ([`Self::sever_order`], per named exchange) may
    /// end.
    ///
    /// Host code only, on the service the host built for this listing
    /// ([`Self::listing_carried_orders`]) and bound to no actor. It is
    /// served to nobody else: a service with a bound actor or without that
    /// mark answers [`WorkOrderRefusal::OperationNotServed`]. It is no
    /// caller's door: no tool and no RPC method reaches it.
    ///
    /// An order is listed where one of its two parties is the counterpart
    /// of an exchange, read from the stored order alone: it is listed the
    /// same after the exchange's declaration was removed, after the mob on
    /// the other side is gone, and for an exchange this host's record no
    /// longer knows. Each entry names the exchange, the generation its
    /// order was pinned under and the order, and nothing of the order's
    /// content; the listing decides nothing about any of them. The page
    /// and its cursor are those of
    /// [`Self::orders_of_the_withdrawn_exchange`]. An order that ended is
    /// listed no more, and an order between two parties of this graph
    /// never.
    pub async fn orders_carried_by_exchanges(
        &self,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> Result<(Vec<crate::order_read::WorkOrderCarriedHalf>, Option<String>), WorkOrderError>
    {
        if !self.order_carried_listing || self.bound_actor().is_some() {
            return Err(WorkOrderRefusal::OperationNotServed {
                operation: SeverWorkOrderRequest::OPERATION,
            }
            .into());
        }
        let (realm_id, namespace) = self.scope(None, None)?;
        let limit = bounded_collection_limit(limit)?;
        let mut query = WorkOrderQuery::new(realm_id, namespace);
        query.carried_by_any_exchange = true;
        query.states = [WorkOrderState::Offered, WorkOrderState::Accepted]
            .into_iter()
            .collect();
        query.after = cursor
            .map(|cursor| {
                read_page::decode_cursor::<WorkOrderPagePosition>(&cursor, PageRead::Orders)
                    .map(|cursor| cursor.key)
            })
            .transpose()?;
        // One more than the page, to learn whether orders remain.
        query.limit = Some(limit.saturating_add(1));
        let mut orders = self.store().list_orders(query).await?;
        let more = orders.len() > limit;
        orders.truncate(limit);
        let next_cursor = match orders.last() {
            Some(last) if more => Some(read_page::encode_cursor(
                PageRead::Orders,
                &WorkOrderPagePosition::of(last),
                None,
            )?),
            _ => None,
        };
        let halves: Vec<_> = orders
            .into_iter()
            .filter_map(|order| carried_half(order, None))
            .collect();
        Ok((halves, next_cursor))
    }
}

/// What the host's listings say of one live order an exchange carries: the
/// exchange and the generation its party on the other side was pinned
/// under. With `only`, the party must be the counterpart of that exchange,
/// the id compared whole. `None` for an order no such exchange carries.
fn carried_half(
    order: WorkOrder,
    only: Option<&WorkExchangeId>,
) -> Option<crate::order_read::WorkOrderCarriedHalf> {
    let (exchange, generation) =
        [&order.offerer, &order.acceptor]
            .into_iter()
            .find_map(|party| match party.designation() {
                WorkOrderDesignation::Counterpart { exchange, .. }
                    if only.is_none_or(|only| &exchange == only) =>
                {
                    Some((exchange, party.exchange_generation()?))
                }
                _ => None,
            })?;
    Some(crate::order_read::WorkOrderCarriedHalf {
        order_id: order.id,
        exchange,
        generation,
        state: order.state,
    })
}

/// How often the host's sever reads an order again after another write
/// of that order won its commit.
const HOST_SEVER_ATTEMPTS: usize = 3;

/// A fault of this service against the lifecycle machine: never an answer
/// about an order.
fn fault(what: String) -> WorkOrderError {
    WorkGraphError::Store(what).into()
}

/// The verdict on a key its caller has recorded: the first receipt for the
/// same request, a conflict that names the owner of the key for another.
fn replay_outcome(recorded: WorkOrderReceipt, same_request: bool) -> WorkOrderOutcome {
    if same_request {
        WorkOrderOutcome::Replayed { receipt: recorded }
    } else {
        WorkOrderOutcome::Conflict {
            input_key: recorded.identity.key,
            order_id: recorded.order_id,
            step: recorded.step,
        }
    }
}

/// The authority every decision of this build stands on: the namespace
/// grant the service was built with. It is a fact fixed when the service
/// was built, not a check made at the commit.
fn namespace_grant_basis(scope: &WorkOrderScope) -> WorkAuthorityBasis {
    WorkAuthorityBasis::NamespaceGrant {
        realm_id: scope.realm_id.clone(),
        namespace: scope.namespace.clone(),
    }
}

/// A decision record with no item revisions, reason or cause yet.
fn decision_record(
    transition: WorkOrderTransition,
    input: WorkOrderInputKind,
    actor: Option<&WorkActor>,
    identity: Option<WorkAdmission>,
    scope: &WorkOrderScope,
    order_version: u64,
    at: DateTime<Utc>,
) -> WorkOrderDecision {
    WorkOrderDecision {
        step: transition.step,
        input,
        actor: actor.map(WorkActor::record),
        authority: namespace_grant_basis(scope),
        identity,
        order_version,
        item_revision_before: None,
        item_revision_after: None,
        reason: None,
        lapse_cause: None,
        sever_cause: None,
        at,
    }
}

/// `order` after `decision` took `transition`: one version on, in the new
/// state, with the decision appended.
fn advanced(
    order: &WorkOrder,
    transition: WorkOrderTransition,
    decision: WorkOrderDecision,
    at: DateTime<Utc>,
) -> WorkOrder {
    let mut next = order.clone();
    next.version = decision.order_version;
    next.state = transition.to;
    next.updated_at = at;
    if transition.to.is_terminal() {
        next.terminal_at = Some(at);
    }
    next.decisions.push(decision);
    next
}

/// The ledger entry of `order` as a step left it.
fn ledger_entry(order: &WorkOrder, transfer: Option<WorkOrderTransfer>) -> WorkOrderEvent {
    WorkOrderEvent {
        seq: None,
        realm_id: order.realm_id.clone(),
        namespace: order.namespace.clone(),
        kind: event_kind_of_last_step(order),
        at: order.updated_at,
        order: order.clone(),
        transfer,
    }
}

/// Whether `owner` holds `item` now: the item is in progress under a claim
/// of that owner whose lease, if it has one, has not run out.
///
/// The two instants are compared in whole milliseconds, the unit the
/// lifecycle machine reads: a lease finer than that runs out with its
/// millisecond, here and there alike.
pub(crate) fn holds_item(item: &WorkItem, owner: &WorkOwnerKey, now: DateTime<Utc>) -> bool {
    item.status == WorkStatus::InProgress
        && item.claim.as_ref().is_some_and(|claim| {
            &claim.owner.key == owner
                && claim
                    .lease_expires_at
                    .is_none_or(|expires| whole_ms(expires) > whole_ms(now))
        })
}

/// Whether `item` can change hands from `offerer` at the revision an offer
/// pinned, in the order the refusal vocabulary names the causes: the item's
/// status, its owner, that owner's lease, its revision.
fn transferable(
    item: &WorkItem,
    offerer: Option<&WorkOwnerKey>,
    pinned: u64,
    now: DateTime<Utc>,
) -> Result<(), WorkOrderRefusal> {
    if item.status != WorkStatus::InProgress {
        return Err(WorkOrderRefusal::ItemNotTransferable {
            item_id: item.id.clone(),
            status: item.status,
        });
    }
    let claim = item
        .claim
        .as_ref()
        .filter(|claim| Some(&claim.owner.key) == offerer);
    let Some(claim) = claim else {
        return Err(WorkOrderRefusal::OldOwnerMismatch {
            item_id: item.id.clone(),
        });
    };
    // In whole milliseconds, as `holds_item` reads a lease.
    if claim
        .lease_expires_at
        .is_some_and(|expires| whole_ms(expires) <= whole_ms(now))
    {
        return Err(WorkOrderRefusal::OldOwnerLeaseExpired {
            item_id: item.id.clone(),
        });
    }
    if item.revision != pinned {
        return Err(WorkOrderRefusal::ItemRevisionMoved {
            item_id: item.id.clone(),
            pinned,
            current: item.revision,
        });
    }
    Ok(())
}

fn file_assignment_current(
    order: &WorkOrder,
    subject: Option<&WorkItem>,
    now: DateTime<Utc>,
) -> bool {
    order.state == WorkOrderState::Accepted
        && subject.is_some()
        && order
            .terms
            .files
            .as_ref()
            .is_some_and(|files| whole_ms(now) < files.expires_at_ms)
        && crate::order_read::standing_at(order, subject, now) == crate::WorkOrderStanding::Current
}

impl WorkGraphService {
    /// A copy of this service that acts as `actor`.
    ///
    /// Host code only. The actor is a fact the host authenticated: a mob
    /// member with the seat the host gave it, a host principal, or the
    /// other side of an exchange. A rescoped copy carries it along.
    ///
    /// A binding states the actor anew: an operator mark of an earlier
    /// binding ([`Self::as_order_operator`]) does not pass to this one, and
    /// neither does an observer's ([`Self::observing_orders`]).
    #[must_use]
    pub fn bound_to(mut self, actor: WorkActor) -> Self {
        self.order_actor = Some(actor);
        self.order_operator = false;
        self.order_observation = None;
        self
    }

    /// The actor this service is bound to, if any.
    pub fn bound_actor(&self) -> Option<&WorkActor> {
        self.order_actor.as_ref()
    }

    /// A copy of this service that asks `facts` about a new offer's
    /// acceptor.
    #[must_use]
    pub fn with_order_host_facts(mut self, facts: Arc<dyn WorkOrderHostFacts>) -> Self {
        self.order_host_facts = Some(facts);
        self
    }

    /// Bind the host's file authority once, including on existing clones
    /// and same-realm scopes. An installed authority cannot be replaced.
    pub fn install_order_file_authority(
        &self,
        authority: Arc<dyn crate::WorkOrderFileAuthority>,
    ) -> Result<(), Arc<dyn crate::WorkOrderFileAuthority>> {
        self.order_file_authority.set(authority)
    }

    /// Current accepted file assignment for the bound holder. Trusted
    /// host lookup only, never a grant or an agent-facing order read. For
    /// file effects, use [`Self::with_current_file_order`] instead.
    pub async fn current_file_order(&self, id: &WorkOrderId) -> Result<WorkOrder, WorkOrderError> {
        self.with_current_file_order(id, WorkOrder::clone).await
    }

    /// Run an authorized, bounded host operation while this actor's
    /// accepted assignment and holder seat are still current. The files
    /// owner must check its own authority and the requested operation
    /// inside the callback. Do not re-enter this graph or seat guard, or
    /// hold either while running a worker. Check each new access afresh.
    pub async fn with_current_file_order<T, F>(
        &self,
        id: &WorkOrderId,
        run: F,
    ) -> Result<T, WorkOrderError>
    where
        T: Send + 'static,
        F: FnOnce(&WorkOrder) -> T + Send + 'static,
    {
        self.with_current_file_order_lease(id, move |order, _| run(order))
            .await
    }

    /// As [`Self::with_current_file_order`], also providing the actual
    /// holder claim's deadline (UTC milliseconds, exclusive). A store
    /// guard excludes competing writes but cannot stop time. Recheck this
    /// deadline and the independent file expiry when publishing a result.
    pub async fn with_current_file_order_lease<T, F>(
        &self,
        id: &WorkOrderId,
        run: F,
    ) -> Result<T, WorkOrderError>
    where
        T: Send + 'static,
        F: FnOnce(&WorkOrder, Option<u64>) -> T + Send + 'static,
    {
        let party = self.order_actor()?.party().clone();
        let scope = WorkOrderScope::new(self.default_realm_id(), self.default_namespace().clone());
        let missing = || WorkOrderRefusal::OrderNotFound {
            order_id: id.clone(),
        };
        if self.order_file_authority.get().is_none() {
            return Err(WorkOrderRefusal::AuthorityNotInstalled.into());
        }
        // Check party before asking about the subject. An unrelated reader
        // gets the same response whether the order exists or not.
        let Some(first) = self
            .store()
            .get_order(&scope.realm_id, &scope.namespace, id)
            .await?
            .filter(|order| order.acceptor == party)
        else {
            return Err(missing().into());
        };
        let requester = first.offerer;
        let mut seats = Vec::new();
        for pinned in [&party, &requester] {
            if let Some(answer) = self.file_seat(pinned).await? {
                seats.push(answer);
            }
        }
        let held = self
            .order_host_facts()
            .filter(|_| !seats.is_empty())
            .cloned();
        let (send, receive) = std::sync::mpsc::channel();
        let visit = Box::new(
            move |order: &WorkOrder, item: &WorkItem, now: DateTime<Utc>| {
                let lease = item
                    .claim
                    .as_ref()
                    .and_then(|claim| claim.lease_expires_at)
                    .map(whole_ms);
                let result = if order.acceptor != party
                    || order.offerer != requester
                    || !file_assignment_current(order, Some(item), now)
                {
                    Err(WorkOrderRefusal::AuthorityNotLive)
                } else if let Some(facts) = held {
                    let mut run = Some(run);
                    let mut value = None;
                    let answer = facts.commit_while_current(&seats, &mut || {
                        if let Some(run) = run.take() {
                            value = Some(run(order, lease));
                        }
                    });
                    value.ok_or(match answer {
                        WorkOrderHoldAnswer::NotCurrent => WorkOrderRefusal::AuthorityNotLive,
                        _ => WorkOrderRefusal::AuthorityNotKnown,
                    })
                } else {
                    Ok(run(order, lease))
                };
                let _ = send.send(result);
            },
        );
        let visited = self
            .store()
            .visit_order_subject_held(scope, id.clone(), self.audience_grant().clone(), visit)
            .await
            .map_err(|error| error_for_order_input(error.into(), id))?;
        if !visited {
            return Err(missing().into());
        }
        let answer = receive
            .try_recv()
            .map_err(|_| WorkOrderRefusal::AuthorityNotKnown)?;
        Ok(answer?)
    }

    async fn file_seat(
        &self,
        party: &WorkOrderParty,
    ) -> Result<Option<WorkOrderHostAnswer>, WorkOrderError> {
        let Some(seat) = party.seat() else {
            return Ok(None);
        };
        let key = party
            .owner_key()
            .ok_or(WorkOrderRefusal::AuthorityNotLive)?;
        let facts = self
            .order_host_facts()
            .ok_or(WorkOrderRefusal::AuthorityNotInstalled)?;
        if seat_read(facts.member_seat(key).await)? != Some(seat) {
            return Err(WorkOrderRefusal::AuthorityNotLive.into());
        }
        Ok(Some(WorkOrderHostAnswer::Seat {
            key: key.clone(),
            seat: Some(seat),
        }))
    }

    async fn filter_order_files(
        &self,
        party: &WorkOrderParty,
        order: &mut WorkOrder,
        subject: Option<&WorkItem>,
        now: DateTime<Utc>,
    ) -> bool {
        let Some(files) = order.terms.files.as_ref() else {
            return false;
        };
        let requester = party == &order.offerer;
        let requester_current = requester && self.file_seat(party).await.is_ok();
        let port = self.order_file_authority.get().zip(self.bound_actor());
        let allowed = |file| {
            requester_current
                && port.is_some_and(|(authority, actor)| authority.may_disclose(actor, order, file))
        };
        let inputs = if requester {
            files.inputs.iter().all(allowed)
        } else if party == &order.acceptor
            && file_assignment_current(order, subject, now)
            && let Some((authority, actor)) = port
        {
            // A close, seat replacement or lease expiry between the page
            // read and disclosure can end the holder's temporary access.
            let authority = Arc::clone(authority);
            let actor = actor.clone();
            let version = order.version;
            self.with_current_file_order(&order.id, move |fresh| {
                fresh.version == version
                    && fresh.terms.files.as_ref().is_some_and(|files| {
                        files
                            .inputs
                            .iter()
                            .all(|file| authority.may_disclose(&actor, fresh, file))
                    })
            })
            .await
            .unwrap_or(false)
        } else {
            false
        };
        let hide_result = order
            .closure
            .as_ref()
            .and_then(|c| c.file_result.as_ref())
            .is_some_and(|result| !allowed(&result.file));
        if !inputs {
            order.terms.files = None;
        }
        if hide_result && let Some(closure) = order.closure.as_mut() {
            closure.file_result = None;
        }
        (requester || party == &order.acceptor) && (!inputs || hide_result)
    }

    /// A copy of this service whose bound actor is an OPERATOR of work
    /// orders: it may end, with [`WorkOrderInput::Sever`], an accepted
    /// order it is no party of, where that order's holder is gone or holds
    /// the item no longer.
    ///
    /// Host code only. Core cannot tell an operator from any other
    /// principal the host authenticated, so the host says who is one, by
    /// its own access rule, AFTER it binds the actor: the mark is of that
    /// binding, and binding again ([`Self::bound_to`]) clears it. The mark
    /// counts only
    /// for a bound host principal ([`WorkActor::host_principal`]), and for
    /// three things only: that one input; the read of ONE order by its id
    /// ([`Self::get_order`]), which gives the operator the version its
    /// sever must name; and the page of every order of the scope
    /// ([`Self::operator_orders_page`]), which is that read made for each
    /// of them. The actor's own page ([`Self::orders_page`]) lists an
    /// operator no order it is no party of, and an operator makes no other
    /// input on such an order. A service without the mark treats a
    /// principal that is no party of an order as nobody, and is refused the
    /// page of every order.
    #[must_use]
    pub fn as_order_operator(mut self) -> Self {
        self.order_operator = true;
        self
    }

    /// A copy of this service whose bound actor is an OBSERVER of the work
    /// orders this graph sent under one exchange: it reads them, by id
    /// ([`Self::get_order`]) and as the page that names the exchange
    /// ([`Self::orders_page`]), reduced to what the other side of the
    /// exchange is told. It reads nothing of what this graph received
    /// under the exchange: that is read where it was sent.
    ///
    /// Host code only, and no grant of Core's. Core cannot tell who may
    /// watch an exchange, so the host says so AFTER it binds the actor,
    /// from an entitlement it verified for this caller and this exchange
    /// and from its own current declaration: the generation and the
    /// disclosure rule of the mark are that declaration's
    /// ([`WorkOrderObservation`](crate::WorkOrderObservation)). A host that
    /// cannot verify the entitlement binds no mark, and then the caller is
    /// a party of an order or nobody. The mark is of that binding: binding
    /// again ([`Self::bound_to`]) clears it, and it lives as long as this
    /// service value does, so a host binds it anew for each request and
    /// keeps no marked service across requests. It counts only for a bound
    /// host principal ([`WorkActor::host_principal`]), admits no input on
    /// any order, and reaches no order of another exchange or of another
    /// generation of the same one.
    #[must_use]
    pub fn observing_orders(
        mut self,
        observation: crate::order_read::WorkOrderObservation,
    ) -> Self {
        self.order_observation = Some(observation);
        self
    }

    /// The observation the host marked the bound actor with
    /// ([`Self::observing_orders`]), where it counts: for a bound host
    /// principal.
    pub fn order_observation(&self) -> Option<&crate::order_read::WorkOrderObservation> {
        self.order_observation.as_ref().filter(|_| {
            self.order_actor
                .as_ref()
                .is_some_and(|actor| actor.source() == WorkActorSource::HostPrincipal)
        })
    }

    /// A copy of this service that makes the HOST's own sever of the halves
    /// of one exchange ([`Self::sever_order`]): under `origin`, for the
    /// host's withdrawal of `exchange`.
    ///
    /// Host code only, and never on a service a caller reaches. Whose
    /// reference a sever is made under, and which exchange is withdrawn,
    /// are facts the host binds from the path the sever arrives on, as it
    /// binds an actor: no request, tool argument or stored context states
    /// them. The host's sever is made by no party, so a copy that is also
    /// bound to an actor ([`Self::bound_to`]) makes none.
    #[must_use]
    pub fn with_sever_origin(
        mut self,
        origin: WorkOrderSeverOrigin,
        exchange: WorkExchangeId,
    ) -> Self {
        self.order_sever_origin = Some((origin, exchange));
        self
    }

    /// Sever one half of an order for the host's withdrawal of the
    /// exchange that carries it, once under the request's derived key
    /// ([`SeverWorkOrderRequest::sever_key`]).
    ///
    /// **What this step does.** It ends the order, and only the order: an
    /// offered half and an accepted half are recorded as `severed` with
    /// the cause the lifecycle machine names
    /// ([`ExchangeWithdrawn`](crate::WorkOrderSeverCause::ExchangeWithdrawn)),
    /// as an act of no party. The decision carries no actor; its identity
    /// is the request's derived key and digest, which no party's read is
    /// given. It writes the order and its ledger entry and nothing else.
    ///
    /// **The boundary.** Ending the exchange ends the order with its
    /// reason, not the item the receiving side claimed. The subject item,
    /// its claim and its attention are untouched: no release, no stop of
    /// attention, no cancellation, no reassignment, no owner made up and
    /// no permission passed on, merely because a declaration was removed
    /// or the other mob is gone. A claim that is live goes on under the
    /// item's ordinary rules (its lease, its attention), and an actor with
    /// its own authority over the item may act on it separately. Nothing
    /// here promises that the holder keeps the item for good, or that
    /// anything is delivered to the other side.
    ///
    /// **Who may ask** is the lifecycle machine's to say, on what this
    /// service was built with: the host's origin bound
    /// ([`Self::with_sever_origin`]) and NO actor bound. Asked any other
    /// way it is no input of an order (an invalid transition), and nothing
    /// is written. No host answer is asked and none is held: the
    /// withdrawal is the host's own act.
    ///
    /// **Which order.** The order is severed only where its party on the
    /// other side was pinned to the exchange the host named when it built
    /// the service. The exchange id is compared whole; the generation is
    /// not compared, since every generation of a withdrawn exchange is
    /// withdrawn. It is read from the stored order alone, so it reads the
    /// same after the exchange's declaration was removed or the other mob
    /// is gone.
    ///
    /// **Answers.**
    /// - [`WorkOrderOutcome::Committed`], with the sever's receipt.
    /// - The same request again (the same order, reference and origin, for
    ///   the order's own exchange): [`WorkOrderOutcome::Replayed`] with the
    ///   first receipt. Nothing is written and nothing is done a second
    ///   time; it is answered from the key the first commit recorded on
    ///   the order, before the machine is asked.
    /// - An order that has ended, a severed half under another reference
    ///   included: [`WorkOrderRefusal::OrderStateMismatch`].
    /// - No such order, a half of another exchange than the one named, or
    ///   an order no exchange carries (both its parties are of this
    ///   graph): [`WorkOrderRefusal::OrderNotFound`], whatever its state.
    /// - Under the origin of a sever the other host carried through an
    ///   exchange ([`WorkOrderSeverOrigin::Carried`]):
    ///   [`WorkOrderRefusal::OperationNotServed`]. This build serves the
    ///   host's own withdrawal only.
    pub async fn sever_order(
        &self,
        request: SeverWorkOrderRequest,
    ) -> Result<WorkOrderOutcome, WorkOrderError> {
        let (realm_id, namespace) =
            self.scope(request.realm_id.clone(), request.namespace.clone())?;
        let scope = WorkOrderScope::new(realm_id, namespace);
        let origin = self.order_sever_origin.as_ref().map(|(origin, _)| origin);
        let withdrawn = self
            .order_sever_origin
            .as_ref()
            .map(|(_, exchange)| exchange);
        if let Some(WorkOrderSeverOrigin::Carried { .. }) = origin {
            return Err(WorkOrderRefusal::OperationNotServed {
                operation: SeverWorkOrderRequest::OPERATION,
            }
            .into());
        }
        // The key of this sever is the host's: it is derived only for the
        // host's own act, and a recorded one is answered to nobody else.
        let host_identity = match (origin, self.bound_actor()) {
            (Some(origin), None) => Some((origin, request.input_identity(&scope, origin)?)),
            _ => None,
        };
        let store = self.store();
        let cause =
            order_lifecycle::sever_cause_kind(WorkOrderSeverSource::WithdrawalRequest.cause());

        // A commit that loses to another write of the same order reads and
        // asks again: the answer is then the first sever's receipt, the
        // machine's refusal of an order that has ended, or this sever.
        for _ in 0..HOST_SEVER_ATTEMPTS {
            let stored = store
                .get_order(&scope.realm_id, &scope.namespace, &request.order_id)
                .await?;

            // Whether the exchange the host withdraws carries the order:
            // the order's party on the other side was pinned to THAT
            // exchange. The id is compared whole and the generation is
            // not. It is read from the stored order alone.
            let of_the_exchange = match (withdrawn, stored.as_ref()) {
                (Some(withdrawn), Some(order)) => {
                    [&order.offerer, &order.acceptor].into_iter().any(|party| {
                        matches!(
                            party.designation(),
                            WorkOrderDesignation::Counterpart { exchange, .. } if &exchange == withdrawn
                        )
                    })
                }
                _ => false,
            };

            // The same sever again: answered from the key its first commit
            // recorded on the order, for the order's own exchange only.
            if of_the_exchange
                && let (Some((origin, identity)), Some(order)) = (&host_identity, stored.as_ref())
                && let Some(first) = order.decisions.iter().find(|decision| {
                    decision.actor.is_none()
                        && decision
                            .identity
                            .as_ref()
                            .is_some_and(|recorded| recorded.key == identity.key)
                })
            {
                let recorded = receipt_of(order, first.step)?;
                let same = request.matches_stored_digest(
                    &scope,
                    origin,
                    &recorded.identity.request_digest,
                )?;
                return Ok(replay_outcome(recorded, same));
            }

            // The lifecycle machine decides, on raw facts: whether the
            // host's origin is bound, how a bound actor relates to the
            // order (the host's sever binds none), whether the exchange
            // the host withdraws carries the order, and the cause the
            // sever's source gives.
            let state = stored
                .as_ref()
                .map_or_else(order_lifecycle::absent_state, order_lifecycle::state_of);
            let input = LifecycleInput::SeverByHost {
                host_origin_bound: origin.is_some(),
                actor: match (self.bound_actor(), stored.as_ref()) {
                    (None, _) => ActorRelation::Unbound,
                    (Some(actor), Some(order)) => {
                        order_lifecycle::relation_of(order, actor.party())
                    }
                    (Some(_), None) => ActorRelation::Neither,
                },
                of_the_exchange,
                cause,
            };
            let (transition, sever_cause) = match order_lifecycle::apply(&state, input)? {
                LifecycleAnswer::Moved {
                    transition,
                    lapse_cause: None,
                    sever_cause: Some(sever_cause),
                    refused: None,
                    subject,
                } if subject == SubjectActs::default() => (transition, sever_cause),
                LifecycleAnswer::Refused(refused) => {
                    return Err(order_lifecycle::refusal(
                        refused,
                        &request.order_id,
                        stored.as_ref(),
                        None,
                    ));
                }
                LifecycleAnswer::Invalid(reason) => return Err(order_lifecycle::invalid(reason)),
                answer => {
                    return Err(order_lifecycle::unexpected(
                        &answer,
                        "was asked for the host's sever",
                    ));
                }
            };
            let (Some((_, identity)), Some(order)) = (host_identity.clone(), stored) else {
                return Err(fault(format!(
                    "the work order lifecycle severed {} for another than the host, or an order that is not stored",
                    request.order_id
                )));
            };

            // One commit, of the order alone: no item part, no key row of
            // a party, no host answer held.
            let now = store.get_store_time_utc().await?;
            let mut decision = decision_record(
                transition,
                WorkOrderInputKind::Sever,
                None,
                Some(identity),
                &scope,
                order.version.saturating_add(1),
                now,
            );
            decision.sever_cause = Some(sever_cause);
            let next = advanced(&order, transition, decision, now);
            let receipt = receipt_of(&next, transition.step)?;
            let step = WorkOrderStepCommit::new(
                None,
                Some(order.version),
                next.clone(),
                ledger_entry(&next, None),
            );
            match self.commit_step_held(step, Vec::new()).await? {
                WorkOrderStepOutcome::Committed(_) => {
                    return Ok(WorkOrderOutcome::Committed { receipt });
                }
                // Another write moved the order first: read it again.
                WorkOrderStepOutcome::OrderMoved { .. } => {}
                other => return Err(lost_race(other, None)),
            }
        }
        Err(WorkGraphError::Conflict(format!(
            "work order {} changed under every attempt of the host's sever; nothing was written",
            request.order_id
        ))
        .into())
    }

    /// Whether the host marked the bound actor as an operator of work
    /// orders ([`Self::as_order_operator`]).
    pub fn is_order_operator(&self) -> bool {
        self.order_operator
            && self
                .order_actor
                .as_ref()
                .is_some_and(|actor| actor.source() == WorkActorSource::HostPrincipal)
    }

    /// The bound actor, or the typed refusal of an unbound service.
    pub(crate) fn order_actor(&self) -> Result<&WorkActor, WorkOrderError> {
        self.order_actor
            .as_ref()
            .ok_or_else(|| WorkOrderRefusal::ActorRequired.into())
    }

    /// The installed host answers, if any. An offer is never admitted on a
    /// missing answer, and a missing answer is no answer of its own to a
    /// caller: without host answers nothing stands behind a mob member or
    /// an exchange, as offerer or as acceptor, and that is the one value
    /// [`WorkOrderRefusal::AuthorityNotLive`]. An offer between two owners
    /// that are no mob members reads no host answer and needs none.
    pub(crate) fn order_host_facts(&self) -> Option<&Arc<dyn WorkOrderHostFacts>> {
        self.order_host_facts.as_ref()
    }

    /// Offer a work order as the bound actor, exactly once under `key`.
    ///
    /// Admitted: [`WorkOrderOutcome::Committed`] with the receipt of the
    /// offered order. The same key with the same request again:
    /// [`WorkOrderOutcome::Replayed`] with the first receipt, nothing
    /// written. The same key with another request:
    /// [`WorkOrderOutcome::Conflict`], nothing written. Refused: a
    /// [`WorkOrderRefusal`], nothing written.
    ///
    /// The offer runs in exactly this order:
    ///
    /// 1. **The request.** The bound actor
    ///    ([`WorkOrderRefusal::ActorRequired`] without one), the request's
    ///    own shape for that actor, the scope under the namespace grant,
    ///    and the input's identity (the key and the digest of the request).
    /// 2. **Replay.** A recorded key is answered from its first receipt:
    ///    replayed when the stored digest is this request's, a conflict
    ///    otherwise. Nothing is written and nothing is asked about the
    ///    acceptor. A key is its caller's, seat included: the same key text
    ///    recorded by another caller is not looked at, and is a new key
    ///    here. The receipt and the conflict that names its order are given
    ///    only to a current reader of the recorded work. Otherwise the offer
    ///    gets a graph conflict that says only that its key is already used.
    /// 3. **The offerer's own checks**, all of them, before anything about
    ///    the acceptor. The offer's stated time has not run out already
    ///    (invalid input). A mob member's seat is still its seat, and a
    ///    counterpart's declaration still stands at its generation
    ///    ([`WorkOrderRefusal::AuthorityNotLive`]); that answer is held
    ///    across the commit with the acceptor's (step 5). The two parties
    ///    differ.
    ///    For a transfer: the subject item exists in scope, is in progress
    ///    ([`WorkOrderRefusal::ItemNotTransferable`]), is claimed by the
    ///    offerer ([`WorkOrderRefusal::OldOwnerMismatch`]) under a lease
    ///    that has not run out ([`WorkOrderRefusal::OldOwnerLeaseExpired`]),
    ///    stands at the offered revision
    ///    ([`WorkOrderRefusal::ItemRevisionMoved`]), and has no other
    ///    offered order ([`WorkOrderRefusal::OrderPending`]); a transfer to
    ///    a counterpart is [`WorkOrderRefusal::CustodyStaysLocal`] (refused
    ///    with the request's shape). For an assign with a parent: the
    ///    offerer holds the parent item
    ///    ([`WorkOrderRefusal::ParentNotHeld`]). An order the offer
    ///    replaces is a still-offered order of this offerer.
    /// 4. **The acceptor.** The host is asked. For a local owner key BOTH
    ///    answers are asked in every case, the seat and then the apply,
    ///    neither in place of the other, and handed to the lifecycle
    ///    machine as they were given: for a mob member every failure is
    ///    the one refusal
    ///    [`WorkOrderRefusal::AuthorityNotLive`]. A seat or an apply the
    ///    host could not read is no failure of the member: both answers are
    ///    asked, and the offer is [`WorkOrderRefusal::AuthorityNotKnown`].
    ///    For the
    ///    counterpart of an exchange the declaration's generation is
    ///    asked. With no host
    ///    answers installed nothing is asked: an owner that is no mob
    ///    member is pinned as it is named, and a mob member or an exchange
    ///    is the same one refusal. Where a party of the offer needs a held
    ///    answer (the offerer in step 3, the acceptor here) and the store
    ///    cannot run a hold inside its commit, the offer is
    ///    [`WorkOrderRefusal::AuthorityFenceUnsupported`] BEFORE the host
    ///    is asked, whatever its answers would be.
    ///    A refusal here has written nothing: no order, no key, no event.
    ///    An owner that is no mob member is pinned as it is named and
    ///    needs no hold.
    /// 5. **One commit.** The order at version 1, offered, with its offer
    ///    decision (authority: the namespace grant), its ledger entry and
    ///    the receipt under the caller's key; a transfer pins its item's
    ///    revision; a child's parent item is a condition of the commit at
    ///    the revision it was read at; a replaced order moves to superseded
    ///    in the same commit. An assign offer writes no item: the proposed
    ///    item is created by the acceptance. The host's answers were taken
    ///    before this commit, so they do not admit by themselves: where the
    ///    offerer or the acceptor stands on one, the commit runs inside the
    ///    host's hold ([`WorkOrderHostFacts::commit_while_current`]) of all
    ///    of them together, and an answer that changed since writes nothing
    ///    and is [`WorkOrderRefusal::AuthorityNotLive`]; a hold the host says
    ///    it could not keep writes nothing either and is
    ///    [`WorkOrderRefusal::AuthorityNotKnown`]. A race lost inside
    ///    the store (the key recorded meanwhile, a revision moved, the slot
    ///    taken) is answered as the same check is answered above.
    pub async fn offer_order(
        &self,
        request: OfferWorkOrderRequest,
        key: WorkAdmissionKey,
    ) -> Result<WorkOrderOutcome, WorkOrderError> {
        // 1. The request.
        let Some(actor) = self.bound_actor() else {
            // No actor is bound: the lifecycle machine refuses the offer.
            return Err(order_lifecycle::offer_by_nobody());
        };
        request.validate_for(actor)?;
        let (realm_id, namespace) =
            self.scope(request.realm_id.clone(), request.namespace.clone())?;
        let scope = WorkOrderScope::new(realm_id, namespace);
        let identity = request.input_identity(key, &scope, actor)?;
        let store = self.store();

        // 2. Replay.
        if let Some(recorded) = self.recorded_key_of(&scope, actor, &identity.key).await? {
            return self
                .party_replay(&scope, actor.party(), None, recorded, |stored| {
                    request.matches_stored_digest(&scope, actor, stored)
                })
                .await;
        }
        let now = store.get_store_time_utc().await?;

        // 3 and 4. The lifecycle machine decides, on the facts it is given,
        // and it names the fact it needs next, in today's order: the
        // offerer's own standing first; then the offerer's own checks of
        // the subject item, its offered slot, the parent and the replaced
        // order, which stand before the acceptor is looked at (they are
        // this service's, and where one fails its refusal is the answer and
        // the machine is asked no further); the acceptor's answers last.
        let offerer = actor.party();
        let mut held = Vec::new();
        let mut offerer_standing = StandingAnswer::NotAsked;
        let mut acceptor_answers: Option<AcceptorAnswers> = None;
        let mut checks: Option<OffererChecks> = None;
        let offered = loop {
            let input = LifecycleInput::Offer {
                offerer_bound: true,
                offerer_kind: order_lifecycle::kind_of_party(offerer),
                acceptor_is_offerer: offerer.designation() == request.acceptor,
                now_utc_ms: whole_ms(now),
                offer_expires_at_utc_ms: request.terms.offer_expires_at.map(whole_ms),
                host_answers_installed: self.order_host_facts().is_some(),
                store_holds_steps: store.holds_order_steps(),
                offerer_standing,
                acceptor_kind: order_lifecycle::kind_of_designation(&request.acceptor),
                acceptor_answer: acceptor_answers
                    .as_ref()
                    .map_or(AcceptorAnswer::NotAsked, |answers| answers.answer),
                acceptor_apply: acceptor_answers
                    .as_ref()
                    .map_or(ApplyAnswer::NotAsked, |answers| answers.apply),
                item_preconditions: match checks {
                    Some(_) => ItemPreconditions::Hold,
                    None => ItemPreconditions::NotAsked,
                },
            };
            match order_lifecycle::apply(&order_lifecycle::absent_state(), input)? {
                LifecycleAnswer::Moved {
                    transition,
                    refused: None,
                    ..
                } => break transition,
                LifecycleAnswer::FactsRequired(FactsNeeded::OffererStanding)
                    if offerer_standing == StandingAnswer::NotAsked =>
                {
                    // No order stands yet. Where the other side of an
                    // exchange offers to an owner of this graph that is no
                    // mob member, that owner is the party that uses the
                    // exchange here and nothing else is asked about it: the
                    // host is told which owner, so its declaration decides.
                    // (A mob member is asked about next, by its seat and
                    // its apply; a local offerer's own standing reads none
                    // of this.)
                    let named_owner = match &request.acceptor {
                        WorkOrderDesignation::Local { key } if key.as_mob_agent().is_none() => {
                            WorkOrderParty::local(key.clone()).ok()
                        }
                        _ => None,
                    };
                    let (standing, answer) = self
                        .standing_of(
                            offerer,
                            named_owner.as_ref(),
                            WorkExchangeLocalSide::Acceptor,
                            request.counterpart_order.as_ref(),
                        )
                        .await?;
                    offerer_standing = standing;
                    held.push(answer);
                }
                LifecycleAnswer::FactsRequired(FactsNeeded::ItemPreconditions)
                    if checks.is_none() =>
                {
                    checks = Some(self.offerer_checks(&request, actor, &scope, now).await?);
                }
                LifecycleAnswer::FactsRequired(FactsNeeded::AcceptorAnswers)
                    if acceptor_answers.is_none() =>
                {
                    acceptor_answers =
                        Some(self.acceptor_answers(&request.acceptor, offerer).await?);
                }
                LifecycleAnswer::Refused(refused) => {
                    return Err(order_lifecycle::offer_refusal(refused));
                }
                LifecycleAnswer::Invalid(reason) => return Err(order_lifecycle::invalid(reason)),
                answer => return Err(order_lifecycle::unexpected(&answer, "offered an order")),
            }
        };
        let Some(OffererChecks {
            item,
            parent_condition,
            replaced,
        }) = checks
        else {
            return Err(fault(
                "the work order lifecycle admitted an offer before the offerer's own checks"
                    .to_string(),
            ));
        };

        // The acceptor as the record holds it, built from the answers the
        // machine admitted the offer on: pinned to the seat or the
        // generation the host answered, or as it is named where it stands
        // on no answer.
        let (pin, applied) = match acceptor_answers {
            Some(answers) => {
                held.push(answers.held);
                (answers.pin, answers.applied)
            }
            None => (
                match &request.acceptor {
                    WorkOrderDesignation::Local { .. } => WorkOrderPinFact::LocalSeat(None),
                    WorkOrderDesignation::Counterpart { .. } => {
                        WorkOrderPinFact::ExchangeGeneration(None)
                    }
                },
                WorkOfferApplyFact::NotApplied,
            ),
        };
        let acceptor = request
            .acceptor
            .pin_new_offer_acceptor(pin, applied, offerer)
            .map_err(|error| {
                fault(format!(
                    "the work order lifecycle admitted an offer whose acceptor cannot be pinned: {error:?}"
                ))
            })?;

        // 5. One commit.
        let order_id = WorkOrderId::generated();
        let decision = decision_record(
            offered,
            WorkOrderInputKind::Offer,
            Some(actor),
            Some(identity.clone()),
            &scope,
            1,
            now,
        );
        let order = WorkOrder {
            id: order_id.clone(),
            realm_id: scope.realm_id.clone(),
            namespace: scope.namespace.clone(),
            protocol: request.protocol,
            version: 1,
            kind: request.kind,
            offerer: offerer.clone(),
            acceptor,
            subject: request.subject.clone(),
            parent: request.parent.clone(),
            terms: request.terms.clone(),
            state: offered.to,
            closure: None,
            supersedes: request.supersedes.clone(),
            superseded_by: None,
            counterpart_order: request.counterpart_order.clone(),
            decisions: vec![decision],
            created_at: now,
            updated_at: now,
            terminal_at: None,
        };
        let receipt = receipt_of(&order, offered.step)?;
        let entry = ledger_entry(&order, None);
        let mut step = WorkOrderStepCommit::new(
            Some(WorkOrderKeyedInput::new(offerer.clone(), receipt.clone())),
            None,
            order,
            entry,
        )
        .with_item(item);
        if let Some(condition) = parent_condition {
            step = step.with_item_condition(condition);
        }
        let replaced_id = replaced.as_ref().map(|(replaced, _)| replaced.id.clone());
        if let Some((replaced, transition)) = replaced {
            // One keyed input on two orders: the replaced order records the
            // same identity, and the new order owns the key and its receipt.
            let decision = decision_record(
                transition,
                WorkOrderInputKind::Supersede,
                Some(actor),
                Some(identity),
                &scope,
                replaced.version.saturating_add(1),
                now,
            );
            let mut superseded = advanced(&replaced, transition, decision, now);
            superseded.superseded_by = Some(order_id);
            let entry = ledger_entry(&superseded, None);
            step = step.with_second(WorkOrderSecondWrite::new(
                replaced.version,
                superseded,
                entry,
            ));
        }

        // The host's answers about the offerer and the acceptor were taken
        // before this commit, so they do not admit by themselves: the store
        // runs the step inside the host's one hold of all of them, and an
        // answer that no longer stands writes nothing.
        let committed = self.commit_step_held(step, held).await.map_err(|error| {
            match &error {
                WorkOrderError::Graph(WorkGraphError::NotFound { id, .. })
                    if request.subject.item_id() != Some(id)
                        && request.parent.as_ref().map(|parent| &parent.item_id) != Some(id) =>
                {
                    // The offer names its own items, but not any items read
                    // from the order it would replace.
                    if let Some(replaced) = &replaced_id {
                        error_for_order_input(error, replaced)
                    } else {
                        WorkGraphError::Conflict(
                            "an order changed while this offer was committed; nothing was written"
                                .into(),
                        )
                        .into()
                    }
                }
                _ => error,
            }
        })?;
        match committed {
            WorkOrderStepOutcome::Committed(_) => Ok(WorkOrderOutcome::Committed { receipt }),
            WorkOrderStepOutcome::KeyRecorded(recorded) => {
                // This caller recorded the key between the lookup and the
                // commit.
                self.party_replay(&scope, offerer, None, *recorded, |stored| {
                    request.matches_stored_digest(&scope, actor, stored)
                })
                .await
            }
            WorkOrderStepOutcome::OrderMoved {
                order_id, current, ..
            } if Some(&order_id) == replaced_id.as_ref() => {
                // The order this offer replaces was decided meanwhile.
                Err(match current {
                    Some(current) => WorkOrderRefusal::OrderStateMismatch {
                        order_id,
                        state: current.state,
                        version: current.version,
                        holder: current.holder().cloned(),
                    },
                    None => WorkOrderRefusal::OrderNotFound { order_id },
                }
                .into())
            }
            other => Err(lost_race(other, None)),
        }
    }

    /// Decide, withdraw, close or end an order as the bound actor, exactly
    /// once under `key`.
    ///
    /// Committed, replayed and conflict are as for
    /// [`Self::offer_order`]: a key this caller recorded is answered from
    /// its first receipt rather than by reapplying the input to the current
    /// order. If the caller is no longer a reader of the recorded work, the
    /// answer is `OrderNotFound` for the submitted id, never a stored id.
    ///
    /// An input on a stored order whose record is no state of its
    /// lifecycle machine is a store fault for every caller that names the
    /// order, a party of it or not: the record is damaged, the machine
    /// cannot be asked, and nothing is written. A read of such an order
    /// still reads it as its stored state says.
    ///
    /// Who may make which input, in which state, is the lifecycle
    /// machine's to say (`order_lifecycle` is its shell): the intended
    /// acceptor accepts and declines an
    /// offered order and closes an accepted one, the offerer withdraws an
    /// offered one, and the offerer or a principal of the host ends an
    /// accepted one whose holder is gone. An order the bound actor is no
    /// party of is answered as one that does not exist
    /// ([`WorkOrderRefusal::OrderNotFound`]); the other party on the wrong
    /// side is [`WorkOrderRefusal::NotIntendedAcceptor`] or
    /// [`WorkOrderRefusal::NotOfferer`]; then
    /// [`WorkOrderRefusal::StaleOrderVersion`] and
    /// [`WorkOrderRefusal::OrderStateMismatch`].
    ///
    /// **What stands on the host.** An accept and a closure are admitted on
    /// the acting party's own standing, asked after the lifecycle admitted
    /// the input and HELD across the commit
    /// ([`WorkOrderHostFacts::commit_while_current`]), like the offer. For
    /// an accept the acceptor must still sit in the seat the order pinned;
    /// the apply is not asked again (it is the rule of a new offer); for
    /// the receiving half of an exchange the declaration must also stand
    /// at the generation the order pinned. For
    /// a closure the holder must still sit in the seat the order pinned. A
    /// counterpart's input needs its declaration at its generation. An
    /// answer that fails, that changed before the commit, or that no host
    /// is installed to give, is [`WorkOrderRefusal::AuthorityNotLive`]; a
    /// store that cannot run a hold is
    /// [`WorkOrderRefusal::AuthorityFenceUnsupported`], before the host is
    /// asked. An owner that is no mob member stands on no answer. A decline
    /// and a withdrawal only release and are held on nothing.
    ///
    /// What each input does beside moving the order, in the same commit:
    ///
    /// - **Accept of a transfer.** The item moves to the acceptor at the
    ///   revision the offer pinned, under the offer's holder lease: the
    ///   offerer must still hold it there (the same four refusals as at
    ///   the offer). The move is the item machine's release followed by
    ///   its claim, written as one compare-and-swap with one `claimed`
    ///   entry that carries a `transfer` note; the claim's own eligibility
    ///   rules apply, so an item with an unresolved blocker, an unjoined
    ///   failed or cancelled child, or a not-before, snooze or due time
    ///   still ahead cannot change hands yet (an invalid transition,
    ///   nothing written). The item's attention bindings are stopped in
    ///   the same commit, as at a close: the former holder's binding does
    ///   not go on driving its target on an item it no longer holds. An
    ///   accepted order that already stands on the item ends in the same
    ///   commit: handed over when its holder is this offerer, lapsed
    ///   otherwise.
    /// - **Accept of an assign.** The proposed item is created, claimed by
    ///   the acceptor (self-attest completion policy, the offer's holder
    ///   lease), linked under the offer's parent item when it names one,
    ///   and becomes the order's subject. The offerer must still hold that
    ///   parent, and the parent's revision as read is a condition of the
    ///   commit: a parent written in between admits nothing
    ///   ([`WorkOrderRefusal::ItemRevisionMoved`]). An acceptor that is the
    ///   counterpart of an exchange gets no item here.
    /// - **An input after the offer's time ran out.** Refused with
    ///   [`WorkOrderRefusal::OfferExpired`]; the commit records the expiry
    ///   as an act of no party and the refused key is not recorded.
    /// - **Decline, withdraw.** The order only, with the stated reason.
    /// - **Withdraw of an offer the other side decides.** An offer whose
    ///   acceptor is the counterpart of an exchange is not ended by its
    ///   offerer. The offerer's withdraw of it, while it is offered and
    ///   at the version read, is recorded as a request to take the offer
    ///   back: a step of its own ([`WorkOrderStep::TakeBack`], recorded
    ///   as [`WorkOrderInputKind::TakeBack`]) that leaves the order
    ///   offered, one version on, with the stated reason. A second
    ///   request is [`WorkOrderRefusal::CounterpartDecides`]. The
    ///   counterpart's own withdraw of an order that holds a request ends
    ///   it withdrawn; without a request it is
    ///   [`WorkOrderRefusal::NotOfferer`]. Its accept or decline made
    ///   first is admitted as ever. The request is recorded in this
    ///   graph only: the host is told of the step
    ///   ([`WorkOrderHostFacts::exchange_order_moved`]), and the other
    ///   side learns of it where its host carries it across the
    ///   exchange. Only the party that made the request reads its note.
    /// - **Close.** A completed closure needs evidence
    ///   ([`WorkOrderRefusal::EvidenceRequired`]), and every evidence id
    ///   must be current evidence of the subject item
    ///   ([`WorkOrderRefusal::EvidenceUnknown`]). The item is closed with
    ///   the closure's outcome through its own machine, so its completion
    ///   policy still decides, and its attention is stopped. A holder that
    ///   no longer holds the item (its claim is gone or its lease ran out,
    ///   or the item was ended outside the order) cannot close: a commit
    ///   conditional on the item's revision as read records the lapse as
    ///   an act of no party, and the answer is
    ///   [`WorkOrderRefusal::OrderStateMismatch`] naming the lapsed state.
    ///   Where the item was written in between, nothing ended
    ///   ([`WorkOrderRefusal::ItemRevisionMoved`]).
    /// - **Sever** ([`WorkOrderInput::Sever`]). The offerer, or an operator
    ///   of the host ([`Self::as_order_operator`]), ends an accepted order
    ///   whose holder is gone or holds the item no longer; the decision
    ///   names the party that asked. A principal the host did not mark as
    ///   an operator is a party of the order or nobody
    ///   ([`WorkOrderRefusal::OrderNotFound`]). A holder that holds the
    ///   item no longer is recorded as a lapse, conditional on the item's
    ///   revision as read. A holder that still has the item's claim is
    ///   ended only where the host KNOWS that the seat the order pinned has
    ///   ended ([`WorkOrderHostFacts::seat_end`] answers
    ///   [`WorkSeatEndFact::Ended`]): that answer, and the asker's own
    ///   standing where it stands on one, are held across the commit, the
    ///   order is severed (cause
    ///   [`PartySeatEnded`](crate::WorkOrderSeverCause::PartySeatEnded)),
    ///   the item's claim is released through the item's own machine and
    ///   the item's attention is stopped. Against a holder whose seat
    ///   stands, and against a holder that is no mob member, it is refused
    ///   ([`WorkOrderRefusal::OrderStateMismatch`], naming the holder);
    ///   where the host's record does not say that the seat ended it is
    ///   [`WorkOrderRefusal::AuthorityNotLive`]; where the host could not
    ///   read its record at that moment (a mob that is not loaded seats
    ///   nobody, and its seats stand; a roster that is being changed) it is
    ///   [`WorkOrderRefusal::AuthorityNotKnown`], and the same input can be
    ///   made again. None of them writes anything.
    pub async fn order_input(
        &self,
        request: WorkOrderInputRequest,
        key: WorkAdmissionKey,
    ) -> Result<WorkOrderOutcome, WorkOrderError> {
        let submitted_id = request.order_id.clone();
        self.apply_order_input(request, key)
            .await
            .map_err(|error| error_for_order_input(error, &submitted_id))
    }

    async fn apply_order_input(
        &self,
        request: WorkOrderInputRequest,
        key: WorkAdmissionKey,
    ) -> Result<WorkOrderOutcome, WorkOrderError> {
        // What the lifecycle machine is told of this input: raw facts, and
        // of the later stages (the subject item, the host's answers) only
        // what it has asked for.
        let store = self.store();
        let mut facts = PartyInputFacts {
            actor: ActorRelation::Unbound,
            actor_kind: PartyKind::Principal,
            operator_mark: self.order_operator,
            expected_version: request.expected_version,
            now_utc_ms: 0,
            host_answers_installed: self.order_host_facts().is_some(),
            store_holds_steps: store.holds_order_steps(),
            offered: (OfferedSubject::Proposed, 0),
            close: CloseKind::Completed,
            item_preconditions: ItemPreconditions::NotAsked,
            subject: None,
            own_standing: StandingAnswer::NotAsked,
            offerer_standing: StandingAnswer::NotAsked,
            holder_seat_end: SeatEndAnswer::NotAsked,
            asker_standing: StandingAnswer::NotAsked,
        };

        // The request, and replay, exactly as for an offer.
        let Some(actor) = self.bound_actor() else {
            // No actor is bound: the lifecycle machine refuses the input.
            let answer = order_lifecycle::apply(
                &order_lifecycle::absent_state(),
                lifecycle_input(&request.input, &facts),
            )?;
            return Err(match answer {
                LifecycleAnswer::Refused(refused) => {
                    order_lifecycle::refusal(refused, &request.order_id, None, None)
                }
                answer => order_lifecycle::unexpected(&answer, "was bound to no actor"),
            });
        };
        request.validate_for(actor)?;
        let (realm_id, namespace) =
            self.scope(request.realm_id.clone(), request.namespace.clone())?;
        let scope = WorkOrderScope::new(realm_id, namespace);
        let identity = request.input_identity(key, &scope, actor)?;
        if let Some(recorded) = self.recorded_key_of(&scope, actor, &identity.key).await? {
            return self
                .party_replay(
                    &scope,
                    actor.party(),
                    Some(&request.order_id),
                    recorded,
                    |stored| request.matches_stored_digest(&scope, actor, stored),
                )
                .await;
        }
        let now = store.get_store_time_utc().await?;

        // The order as stored, and how the bound actor relates to it. An
        // order that does not exist is the machine's to answer too.
        let asker = actor.party();
        let stored = self
            .order_for_input(&scope, &request.order_id, asker)
            .await?;
        let state = match &stored {
            Some(order) => {
                facts.actor = order_lifecycle::relation_of(order, asker);
                facts.offered = order_lifecycle::offered_subject_of(order);
                order_lifecycle::state_of(order)
            }
            None => {
                facts.actor = ActorRelation::Neither;
                order_lifecycle::absent_state()
            }
        };
        facts.actor_kind = order_lifecycle::kind_of_party(asker);
        facts.now_utc_ms = whole_ms(now);
        if let WorkOrderInput::Close { outcome, .. } = &request.input {
            facts.close = order_lifecycle::close_kind(*outcome)?;
        }

        // The lifecycle machine decides. It is asked with what was read so
        // far, and where it needs a fact of a later stage it names it, in
        // today's order: the subject item first; then this service's own
        // checks of what the input does to that item (the item's own
        // preconditions, through the item's own machine), which stand
        // before the host is looked at; the host LAST, so a caller that is
        // no party causes no question and an answer is as fresh as it can
        // be when the commit holds it.
        let input = request.input.kind();
        let mut item: Option<WorkItem> = None;
        let mut built: Option<OrderStepEffects> = None;
        let mut held: Vec<WorkOrderHostAnswer> = Vec::new();
        let mut seat_ended: Option<WorkOrderHostAnswer> = None;
        let (transition, lapse_cause, sever_cause, refused, subject) = loop {
            let answer = order_lifecycle::apply(&state, lifecycle_input(&request.input, &facts))?;
            let needed = match answer {
                LifecycleAnswer::Moved {
                    transition,
                    lapse_cause,
                    sever_cause,
                    refused,
                    subject,
                } => break (transition, lapse_cause, sever_cause, refused, subject),
                LifecycleAnswer::Refused(refused) => {
                    return Err(order_lifecycle::refusal(
                        refused,
                        &request.order_id,
                        stored.as_ref(),
                        Some(request.expected_version),
                    ));
                }
                LifecycleAnswer::Invalid(reason) => return Err(order_lifecycle::invalid(reason)),
                LifecycleAnswer::FactsRequired(needed) => needed,
                answer @ LifecycleAnswer::Standing(_) => {
                    return Err(order_lifecycle::unexpected(&answer, "made an input"));
                }
            };
            let Some(order) = stored.as_ref() else {
                return Err(fault(format!(
                    "the work order lifecycle asked for {needed:?} of an order that is not stored"
                )));
            };
            match needed {
                FactsNeeded::SubjectHold if facts.subject.is_none() => {
                    let (Some(item_id), Some(holder)) =
                        (order.subject.item_id(), order.acceptor.owner_key())
                    else {
                        return Err(fault(format!(
                            "accepted work order {} has a local holder and no subject item",
                            order.id
                        )));
                    };
                    let read = self.order_item(&scope, item_id).await?;
                    facts.subject = Some(order_lifecycle::subject_facts(
                        &read,
                        holder,
                        &order.subject,
                        WorkGraphMachine::classify_terminality(&read)?,
                    ));
                    item = Some(read);
                }
                FactsNeeded::ItemPreconditions
                    if facts.item_preconditions == ItemPreconditions::NotAsked =>
                {
                    // This service's own checks of what the input does to
                    // the subject item, through the item's own machine: a
                    // refusal of theirs is the answer, and the machine is
                    // asked no further.
                    built = Some(
                        self.step_effects(&request.input, order, asker, item.as_ref(), &scope, now)
                            .await?,
                    );
                    facts.item_preconditions = ItemPreconditions::Hold;
                }
                FactsNeeded::AcceptorStanding if facts.own_standing == StandingAnswer::NotAsked => {
                    let (standing, answer) = self
                        .standing_of(
                            &order.acceptor,
                            Some(&order.offerer),
                            WorkExchangeLocalSide::Offerer,
                            order.counterpart_order.as_ref(),
                        )
                        .await?;
                    facts.own_standing = standing;
                    held.push(answer);
                }
                FactsNeeded::OffererStandingAtAccept
                    if facts.offerer_standing == StandingAnswer::NotAsked =>
                {
                    let (standing, answer) = self
                        .standing_of(
                            &order.offerer,
                            Some(&order.acceptor),
                            WorkExchangeLocalSide::Acceptor,
                            order.counterpart_order.as_ref(),
                        )
                        .await?;
                    facts.offerer_standing = standing;
                    held.push(answer);
                }
                FactsNeeded::HolderSeatEnd if facts.holder_seat_end == SeatEndAnswer::NotAsked => {
                    let (Some(holder), Some(pinned)) =
                        (order.acceptor.owner_key(), order.acceptor.seat())
                    else {
                        return Err(fault(format!(
                            "the work order lifecycle asked for the seat end of the holder of {}, which has no seat",
                            order.id
                        )));
                    };
                    // "Gone" is an answer the host KNOWS, given as it is:
                    // a seat that stands, a seat that has ended, or a host
                    // whose record does not say (it cannot tell). A host
                    // that could not read its record now gave no answer.
                    facts.holder_seat_end = match self.asked_host()?.seat_end(holder, pinned).await
                    {
                        WorkSeatEndFact::Ended => SeatEndAnswer::Ended,
                        WorkSeatEndFact::Stands => SeatEndAnswer::Stands,
                        WorkSeatEndFact::CannotTell => SeatEndAnswer::CannotTell,
                        // Nothing was read: there is no fact to hand the
                        // lifecycle machine. As for an exchange the host
                        // could not read, the service stops here, after
                        // every check the machine made before it asked.
                        WorkSeatEndFact::NotKnown => {
                            return Err(WorkOrderRefusal::AuthorityNotKnown.into());
                        }
                    };
                    seat_ended = Some(WorkOrderHostAnswer::SeatEnded {
                        key: holder.clone(),
                        seat: pinned,
                    });
                }
                FactsNeeded::AskerStanding if facts.asker_standing == StandingAnswer::NotAsked => {
                    // The asker releases another party's claim: where it
                    // stands on a host answer itself, that answer is asked
                    // now and held too.
                    if built.is_none() {
                        built = Some(
                            self.step_effects(
                                &request.input,
                                order,
                                asker,
                                item.as_ref(),
                                &scope,
                                now,
                            )
                            .await?,
                        );
                    }
                    // The other party of the order, as the asker sees it.
                    let other = if asker == &order.offerer {
                        &order.acceptor
                    } else {
                        &order.offerer
                    };
                    // Where the asker is the other side, the order's party
                    // of this graph is on the side the asker is not on.
                    let local_side = if asker == &order.offerer {
                        WorkExchangeLocalSide::Acceptor
                    } else {
                        WorkExchangeLocalSide::Offerer
                    };
                    let (standing, answer) = self
                        .standing_of(
                            asker,
                            Some(other),
                            local_side,
                            order.counterpart_order.as_ref(),
                        )
                        .await?;
                    facts.asker_standing = standing;
                    held.push(answer);
                }
                needed => {
                    return Err(fault(format!(
                        "the work order lifecycle asked for {needed:?} of {}, which this input has read or does not read",
                        order.id
                    )));
                }
            }
        };
        let Some(order) = stored else {
            return Err(fault(format!(
                "the work order lifecycle moved {}, which is not stored",
                request.order_id
            )));
        };

        // An input that is refused and whose order moves all the same: it
        // met an offer whose time ran out, or it is the closure of a
        // holder that holds the subject no longer. The move is recorded as
        // an act of no party; the input's own key is not recorded.
        if let Some(refused) = refused {
            return Err(self
                .refused_move(
                    &order,
                    (transition, lapse_cause),
                    refused,
                    item.as_ref(),
                    &scope,
                    now,
                )
                .await?);
        }

        // What the input does beside moving the order, and what the commit
        // records it as: both follow the move the machine answered. A sever
        // that found the holder holding the subject no longer is a lapse,
        // pinned to the item at the revision that was read.
        let (recorded_as, mut effects) = match (transition.to, built) {
            (WorkOrderState::Lapsed, _) => {
                let Some(item) = item.as_ref() else {
                    return Err(fault(format!(
                        "the work order lifecycle lapsed {} without its subject item",
                        order.id
                    )));
                };
                (
                    WorkOrderInputKind::Lapse,
                    OrderStepEffects {
                        item: WorkOrderItemPart::pin(item.id.clone(), item.revision),
                        ..OrderStepEffects::order_only()
                    },
                )
            }
            (_, Some(built)) => (input, built),
            (_, None) => (
                input,
                self.step_effects(&request.input, &order, asker, item.as_ref(), &scope, now)
                    .await?,
            ),
        };
        // The item part does exactly what the machine names for this move,
        // act by act at the revision it names, or nothing is committed.
        if effects.realized != subject {
            return Err(fault(format!(
                "the item part of work order {} does {:?} and the work order lifecycle names {subject:?}",
                order.id, effects.realized
            )));
        }
        effects.lapse_cause = lapse_cause;
        held.extend(seat_ended);
        // A withdrawal the lifecycle machine admitted as a REQUEST to take
        // an offer back from the other side of an exchange is recorded as
        // that: the order stays offered and the step is its own.
        let recorded_as = match transition.step {
            WorkOrderStep::TakeBack => WorkOrderInputKind::TakeBack,
            _ => recorded_as,
        };

        // One commit.
        let version_after = order.version.saturating_add(1);
        let mut decision = decision_record(
            transition,
            recorded_as,
            Some(actor),
            Some(identity),
            &scope,
            version_after,
            now,
        );
        decision.item_revision_before = effects.item_revision_before;
        decision.item_revision_after = effects.item_revision_after;
        decision.reason = request.stated_reason().cloned();
        decision.lapse_cause = effects.lapse_cause;
        // Why a sever was made is the lifecycle machine's word.
        decision.sever_cause = sever_cause;
        let mut next = advanced(&order, transition, decision, now);
        if let Some(subject) = effects.subject {
            next.subject = subject;
        }
        next.closure = effects.closure;
        let transfer = match (effects.transfer, next.subject.item_id()) {
            (Some((from_owner, to_owner)), Some(item_id)) => Some(WorkOrderTransfer {
                item_id: item_id.clone(),
                from_owner,
                to_owner,
                item_revision_before: effects.item_revision_before.unwrap_or_default(),
                item_revision_after: effects.item_revision_after.unwrap_or_default(),
                order_version_before: order.version,
                order_version_after: version_after,
                authority: namespace_grant_basis(&scope),
            }),
            _ => None,
        };
        let receipt = receipt_of(&next, transition.step)?;
        let mut step = WorkOrderStepCommit::new(
            Some(WorkOrderKeyedInput::new(
                actor.party().clone(),
                receipt.clone(),
            )),
            Some(order.version),
            next.clone(),
            ledger_entry(&next, transfer),
        )
        .with_item(effects.item);
        for condition in effects.conditions {
            step = step.with_item_condition(condition);
        }
        if let Some(second) = effects.second {
            step = step.with_second(second);
        }

        match self.commit_step_held(step, held).await? {
            WorkOrderStepOutcome::Committed(_) => Ok(WorkOrderOutcome::Committed { receipt }),
            WorkOrderStepOutcome::KeyRecorded(recorded) => {
                // This caller recorded the key between the lookup and the
                // commit.
                self.party_replay(
                    &scope,
                    asker,
                    Some(&request.order_id),
                    *recorded,
                    |stored| request.matches_stored_digest(&scope, actor, stored),
                )
                .await
            }
            other => Err(lost_race(
                other,
                Some((&order.id, request.expected_version)),
            )),
        }
    }

    /// Read one order the bound actor is a party of.
    ///
    /// An order the actor is no party of is answered exactly as one that
    /// does not exist ([`WorkOrderRefusal::OrderNotFound`]). The actor is
    /// compared whole, its pinned seat included: a member of the same name
    /// in another seat is no party of an order pinned to this one.
    ///
    /// One exception, by the host's word: an operator the host marked
    /// ([`Self::as_order_operator`]) reads any ONE order of this scope by
    /// its id, as a party reads it. An input that ends an order names the
    /// version that was read ([`WorkOrderInput::Sever`]), so an operator
    /// that is no party needs this read to end one. [`Self::orders_page`]
    /// lists an operator nothing it is no party of;
    /// [`Self::operator_orders_page`] is this read made for every order of
    /// the scope.
    ///
    /// A second exception, by the host's word too: an observer the host
    /// marked ([`Self::observing_orders`]) reads an order that THIS graph
    /// sent under its exchange (the order's acceptor is on the other side)
    /// at the generation of its mark, and reads it reduced to what
    /// the other side of that exchange is told: what the exchange's
    /// disclosure rule shows of the offerer's words, each party as the
    /// exchange names it, and nothing the exchange does not carry (see
    /// [`WorkOrderObservation`](crate::WorkOrderObservation)). Every other
    /// order answers the observer as one that does not exist: a half this
    /// graph received under that exchange, an order of another exchange,
    /// of another generation of the same exchange, or of no exchange.
    ///
    /// The answer is a read of its own ([`WorkOrderRead`]), never the
    /// stored record: the key and digest of an input are given only to the
    /// party that made it. Its `standing` says how the order stood when it
    /// was read, and the read records nothing: an offer whose time ran
    /// out, and an accepted order whose holder no longer holds the subject
    /// item or whose item was ended outside the order, are read so while
    /// their stored state is still `offered` or `accepted`.
    ///
    /// One member of the read is the host's and no field of the record:
    /// the offerer of an order sent to the other side of an exchange (and
    /// an operator the host marked) reads in `carried` whether that side
    /// has the offer yet, while the order is stored as `offered`. The host
    /// is asked at this read ([`WorkOrderHostFacts::sending_half_carried`]).
    /// An unknown delivery answer is returned as such. After the host answers,
    /// the order must still be readable and unchanged; otherwise the read
    /// reports the current refusal or a conflict, not the earlier order.
    pub async fn get_order(&self, id: &WorkOrderId) -> Result<WorkOrderRead, WorkOrderError> {
        let actor = self.order_actor()?;
        let (realm_id, namespace) = self.scope(None, None)?;
        let scope = WorkOrderScope::new(realm_id, namespace);
        let first = self
            .read_order_by_id(&scope, actor.party(), id, true)
            .await?;
        if first.carried.is_none() {
            return Ok(first);
        }
        // The host answered outside the graph. Read even an assignment that
        // named no item before the callback: it may have acquired one since.
        let mut current = self
            .read_order_by_id(&scope, actor.party(), id, false)
            .await?;
        keep_carried_if_unchanged(first, &mut current)?;
        Ok(current)
    }

    async fn read_order_by_id(
        &self,
        scope: &WorkOrderScope,
        party: &WorkOrderParty,
        id: &WorkOrderId,
        ask_host: bool,
    ) -> Result<WorkOrderRead, WorkOrderError> {
        let stored = self
            .store()
            .get_order(&scope.realm_id, &scope.namespace, id)
            .await?;
        // Who reads: a party of the order; an operator the host marked (its
        // one read: the order by its id, party or not); or an observer the
        // host marked, for a half this graph sent under its exchange at the
        // generation of the mark. To anybody else the order does not exist.
        let (order, observed) = match stored {
            Some(order) if self.reads_order_as_party(party, &order) => (order, None),
            Some(order) => match self
                .order_observation()
                .filter(|observation| observation.carries(&order))
            {
                Some(observation) => (order, Some(observation)),
                None => {
                    return Err(WorkOrderRefusal::OrderNotFound {
                        order_id: id.clone(),
                    }
                    .into());
                }
            },
            None => {
                return Err(WorkOrderRefusal::OrderNotFound {
                    order_id: id.clone(),
                }
                .into());
            }
        };
        let now = self.store().get_store_time_utc().await?;
        Ok(match observed {
            // An observer's read stands on the order alone: this graph's
            // subject item is not read for it.
            Some(observation) => read_for_observer(observation, order, now),
            None => {
                let not_found = || WorkOrderRefusal::OrderNotFound {
                    order_id: id.clone(),
                };
                let (order, subject) = self
                    .party_read_parts(scope, order)
                    .await?
                    .ok_or_else(not_found)?;
                let ask_carried = ask_host && (self.is_order_operator() || &order.offerer == party);
                self.finish_party_read(party, order, subject.as_ref(), now, ask_carried)
                    .await
            }
        })
    }

    /// What the host answers now about whether the other side of its
    /// exchange has `order` yet, for the read its offerer is served: asked
    /// only of an order this graph sent to the other side of an exchange
    /// whose stored state is `offered`, and only where host answers are
    /// installed. `None` for every other order: nothing is asked.
    ///
    /// The answer is a value, whatever it is: a host that cannot tell says
    /// so, and the read is served all the same.
    async fn carried_now(&self, order: &WorkOrder) -> Option<WorkOrderCarried> {
        if order.state != WorkOrderState::Offered {
            return None;
        }
        let WorkOrderDesignation::Counterpart { exchange, .. } = order.acceptor.designation()
        else {
            return None;
        };
        let generation = order.acceptor.exchange_generation()?;
        let facts = self.order_host_facts()?;
        Some(
            facts
                .sending_half_carried(&exchange, generation, &order.id)
                .await,
        )
    }

    /// List the orders the bound actor is a party of, newest first.
    ///
    /// Only orders one of whose two parties is the bound actor are ever
    /// listed, whatever the filter names. `mine` narrows that to the part
    /// the actor plays, resolved from the bound actor and never from the
    /// request: `acceptor` (its intended acceptor), `offerer`, or `holder`
    /// (its acceptor, while the order is accepted). The page holds at most
    /// `limit` orders (100 when absent, at most 1000), newest first by
    /// creation time; when more remain, the second value is an opaque
    /// cursor that continues after the page's last order. A cursor grants
    /// nothing: every page is scoped to the bound actor like the first. An
    /// operator's mark widens nothing here: the operator's page is
    /// [`Self::operator_orders_page`].
    /// Each order is a read made for the bound actor ([`WorkOrderRead`]),
    /// with `carried` on each order it offered to the other side of an
    /// exchange that is still stored as `offered` (the host is asked once
    /// for each such order of the page). After the last such answer, the
    /// page and its visible lookahead are read again without asking the host.
    /// Changed rows require a retry; the cursor comes from the final read.
    ///
    /// One page is wider, by the host's word: for an observer the host
    /// marked ([`Self::observing_orders`]), a filter whose `exchange` names
    /// the exchange of the mark, with no `mine`, `parent_item_id`,
    /// `item_id`, `acceptor` and `offerer`, lists the orders this graph
    /// sent under that exchange at the generation of the mark (never a
    /// half it received), each read reduced as
    /// [`Self::get_order`] reads it for an observer (an order the observer
    /// is itself a party of is read as a party reads it). `states`
    /// narrows that list; `counterpart_order` selects nothing on it (only
    /// an order the other side offered states that reference, and the
    /// list holds none). `mine` asks for the actor's
    /// own part, and the other four select by something no observer is
    /// shown (the parent, an item of this graph, a party),
    /// so a filter with any of them is served as without the mark, as is
    /// one that names another exchange or none.
    pub async fn orders_page(
        &self,
        filter: WorkOrderFilter,
    ) -> Result<(Vec<WorkOrderRead>, Option<String>), WorkOrderError> {
        self.order_page(filter, false).await
    }

    /// List every order of this scope, newest first, to an operator the
    /// host marked ([`Self::as_order_operator`]).
    ///
    /// An operator may read any ONE order of its scope by its id
    /// ([`Self::get_order`]). This page is that read made for each order of
    /// the scope, and nothing wider: every row is the read `get_order`
    /// answers the operator for that order's id (the same `standing`, the
    /// same `carried`, the key and digest of an input only where the
    /// operator made it), and an order `get_order` answers as one that
    /// does not exist (an item it names is hidden from the operator by the
    /// item's audience) is no row. The page is cut and continued as
    /// [`Self::orders_page`] cuts and continues the actor's own, and every
    /// filter member selects as it does there, over every order of the
    /// scope in place of the actor's own.
    ///
    /// The mark is the host's word, set by host code alone, and nothing a
    /// request carries stands in for it. A service the host bound and did
    /// not mark, and one whose bound actor is no host principal, asked for
    /// a read its binding does not give: it is refused as invalid input
    /// ([`WorkGraphError::InvalidInput`], in words that name the mark),
    /// whatever the filter says, and nothing is read for it. The page has
    /// no smaller answer. A service bound to no actor is refused as it is
    /// everywhere ([`WorkOrderRefusal::ActorRequired`]). Under the mark, a
    /// filter that says `mine` asks for the actor's own part, and that page
    /// is the actor's own. The observer's mark
    /// ([`Self::observing_orders`]) plays no part in this page. Nothing is
    /// written for it.
    pub async fn operator_orders_page(
        &self,
        filter: WorkOrderFilter,
    ) -> Result<(Vec<WorkOrderRead>, Option<String>), WorkOrderError> {
        // The page is the host's to give. A service bound to no actor is
        // refused as everywhere; one the host bound and did not mark is
        // told which mark is missing.
        self.order_actor()?;
        if !self.is_order_operator() {
            return Err(WorkGraphError::InvalidInput(
                "the page of every work order is served only under the host's operator mark on a \
                 bound host principal, and this service carries none"
                    .to_string(),
            )
            .into());
        }
        self.order_page(filter, true).await
    }

    /// One page of orders: the bound actor's own, or every order of the
    /// scope where `of_the_scope` asks for them and the host marked the
    /// actor as an operator ([`Self::operator_orders_page`] asks only
    /// under the mark).
    async fn order_page(
        &self,
        filter: WorkOrderFilter,
        of_the_scope: bool,
    ) -> Result<(Vec<WorkOrderRead>, Option<String>), WorkOrderError> {
        let actor = self.order_actor()?;
        let (realm_id, namespace) = self.scope(filter.realm_id, filter.namespace)?;
        let limit = bounded_collection_limit(filter.limit)?;
        let party = actor.party();

        // An operator's page of every order of the scope, where the host
        // marked the actor and the call asks for that page. `mine` asks
        // for the actor's own part, so such a page is the actor's own.
        let every = of_the_scope && self.is_order_operator() && filter.mine.is_none();

        // The observer's page, where the host marked one: the halves this
        // graph sent under its exchange at the generation of the mark.
        // Everything else is the bound actor's own orders.
        // A filter that selects by something no observer is shown (the
        // actor's own part, the parent, an item of this graph, a party by
        // its own name) would tell it, so such a page is the actor's own.
        // An operator's page of every order is no observer's page: an
        // exchange's mark reduces nothing on it.
        let observed = self.order_observation().filter(|observation| {
            !every
                && filter.mine.is_none()
                && filter.parent_item_id.is_none()
                && filter.item_id.is_none()
                && filter.acceptor.is_none()
                && filter.offerer.is_none()
                && filter.exchange.as_ref() == Some(&observation.exchange)
        });

        let mut query = WorkOrderQuery::new(realm_id, namespace);
        // An observer's page and an operator's page of every order are not
        // narrowed to a party; every other page is the bound actor's own.
        query.party = (!every && observed.is_none()).then(|| party.clone());
        query.exchange_generation = observed.map(|observation| observation.generation);
        // The halves this graph sent, and no other.
        query.exchange_side = observed.map(|_| WorkExchangeLocalSide::Offerer);
        query.states = filter.states;
        match filter.mine {
            None => {}
            Some(WorkOrderRole::Acceptor) => query.acceptor_party = Some(party.clone()),
            Some(WorkOrderRole::Offerer) => query.offerer_party = Some(party.clone()),
            Some(WorkOrderRole::Holder) => {
                query.acceptor_party = Some(party.clone());
                let held = WorkOrderState::Accepted;
                if !query.states.is_empty() && !query.states.contains(&held) {
                    // Held orders are accepted ones; the filter asks for
                    // other states only.
                    return Ok((Vec::new(), None));
                }
                query.states = std::iter::once(held).collect();
            }
        }
        query.acceptor = filter.acceptor;
        query.offerer = filter.offerer;
        query.item_id = filter.item_id;
        query.parent_item_id = filter.parent_item_id;
        query.exchange = filter.exchange;
        query.counterpart_order = filter.counterpart_order;
        query.after = filter
            .cursor
            .map(|cursor| {
                read_page::decode_cursor::<WorkOrderPagePosition>(&cursor, PageRead::Orders)
                    .map(|cursor| cursor.key)
            })
            .transpose()?;
        let (page, cursor) = self
            .read_order_page(query.clone(), party, observed, every, limit, true)
            .await?;
        if !page.iter().any(|row| row.carried.is_some()) {
            return Ok((page, cursor));
        }
        // A later row's delivery callback may change an earlier row. Recut
        // the page and its visible lookahead without another host callback.
        let (mut current, current_cursor) = self
            .read_order_page(query, party, observed, every, limit, false)
            .await?;
        if page.len() != current.len() {
            return Err(order_read_changed());
        }
        for (prior, row) in page.into_iter().zip(&mut current) {
            keep_carried_if_unchanged(prior, row)?;
        }
        Ok((current, current_cursor))
    }

    async fn read_order_page(
        &self,
        mut query: WorkOrderQuery,
        party: &WorkOrderParty,
        observed: Option<&crate::order_read::WorkOrderObservation>,
        every: bool,
        limit: usize,
        ask_host: bool,
    ) -> Result<(Vec<WorkOrderRead>, Option<String>), WorkOrderError> {
        let now = self.store().get_store_time_utc().await?;
        let scope = WorkOrderScope::new(query.realm_id.clone(), query.namespace.clone());
        // Only a visible order is a row of this page or an indication
        // that another page exists. The internal scan cursor is never
        // returned to the caller.
        let batch = limit.saturating_add(1);
        query.limit = Some(batch);
        let mut page = Vec::new();
        let mut last_given = None;
        loop {
            let orders = self.store().list_orders(query.clone()).await?;
            let full = orders.len() == batch;
            let after = orders.last().map(WorkOrderPagePosition::of);
            for order in orders {
                // A party reads its own order. An operator's page reads
                // every order of the scope as the operator reads it by
                // its id: as a party reads it.
                let as_party = every || &order.offerer == party || &order.acceptor == party;
                let observation = observed.filter(|scope| !as_party && scope.carries(&order));
                let (order, subject) = if observation.is_some() {
                    (order, None)
                } else if as_party {
                    let Some(parts) = self.party_read_parts(&scope, order).await? else {
                        continue;
                    };
                    parts
                } else {
                    continue;
                };
                if page.len() == limit {
                    let cursor = last_given
                        .as_ref()
                        .map(|pos| read_page::encode_cursor(PageRead::Orders, pos, None))
                        .transpose()?;
                    return Ok((page, cursor));
                }
                last_given = Some(WorkOrderPagePosition::of(&order));
                page.push(match observation {
                    Some(observer) => read_for_observer(observer, order, now),
                    None => {
                        let ask_carried = ask_host && (every || &order.offerer == party);
                        self.finish_party_read(party, order, subject.as_ref(), now, ask_carried)
                            .await
                    }
                });
            }
            if !full {
                return Ok((page, None));
            }
            if query.after == after {
                return Err(WorkGraphError::Store(
                    "the order page cursor did not advance".to_string(),
                )
                .into());
            }
            query.after = after;
        }
    }

    /// The host, where the lifecycle machine asked for one of its answers.
    /// The machine asks for none unless host answers are installed and the
    /// store can hold an answer across its commit: without host answers
    /// nothing stands behind a mob member or an exchange
    /// ([`WorkOrderRefusal::AuthorityNotLive`]), and a store that cannot
    /// run a hold is refused BEFORE the host is asked, whatever it would
    /// answer ([`WorkOrderRefusal::AuthorityFenceUnsupported`]). Both are
    /// the machine's refusals, made on the two facts this service states.
    fn asked_host(&self) -> Result<&Arc<dyn WorkOrderHostFacts>, WorkOrderError> {
        self.order_host_facts().ok_or_else(|| {
            fault(
                "the work order lifecycle asked for a host answer and no host answers are installed"
                    .to_string(),
            )
        })
    }

    /// What the host answers now about a party's own seat or declaration,
    /// against what the party is pinned to, with the answer a commit
    /// holds: a mob member's seat, a counterpart's declaration. It is a
    /// fact, not a verdict: whether the party still stands is the
    /// lifecycle machine's to say. It is asked of the offerer at its
    /// offer, of the acceptor at its accept, of the holder at its closure,
    /// of the counterpart offerer of an order at its accept, and of the
    /// party that asks for an order to be severed; never of an owner that
    /// is no mob member, which stands on no answer.
    ///
    /// `other` is the other party of the order `party` acts on, where the
    /// order already stands: for a counterpart the host is asked about the
    /// exchange as that local party uses it. At an offer no order stands
    /// yet: it is the owner the other side offers to where that owner is
    /// no mob member, and `None` otherwise.
    ///
    /// A seat or a declaration the host could not read is no fact: the
    /// input is answered [`WorkOrderRefusal::AuthorityNotKnown`] here,
    /// with nothing written.
    async fn standing_of(
        &self,
        party: &WorkOrderParty,
        other: Option<&WorkOrderParty>,
        local_side: WorkExchangeLocalSide,
        counterpart_order: Option<&WorkCounterpartOrderRef>,
    ) -> Result<(StandingAnswer, WorkOrderHostAnswer), WorkOrderError> {
        match (party.designation(), party.seat()) {
            (WorkOrderDesignation::Local { key }, Some(pinned)) => {
                let seat = seat_read(self.asked_host()?.member_seat(&key).await)?;
                let standing = match seat {
                    None => StandingAnswer::NoAnswer,
                    Some(seat) if seat == pinned => StandingAnswer::Pinned,
                    Some(_) => StandingAnswer::Other,
                };
                Ok((standing, WorkOrderHostAnswer::Seat { key, seat }))
            }
            (
                WorkOrderDesignation::Counterpart {
                    exchange,
                    party_ref,
                },
                _,
            ) => {
                // The exchange as the order's local party uses it.
                let local = other.filter(|other| other.is_local());
                let (generation, sending) = self
                    .asked_host()?
                    .exchange_generation(
                        &exchange,
                        WorkExchangeUse::new(local, local_side, &party_ref)
                            .with_counterpart_order(counterpart_order),
                    )
                    .await
                    .read()?;
                let standing = match generation {
                    None => StandingAnswer::NoAnswer,
                    Some(_) if generation == party.exchange_generation() => StandingAnswer::Pinned,
                    Some(_) => StandingAnswer::Other,
                };
                Ok((
                    standing,
                    WorkOrderHostAnswer::Exchange {
                        exchange,
                        generation,
                        local: local.cloned(),
                        local_side,
                        counterpart: party_ref,
                        counterpart_order: counterpart_order.cloned(),
                        sending,
                    },
                ))
            }
            (WorkOrderDesignation::Local { key }, None) => Err(fault(format!(
                "the work order lifecycle asked for the standing of {key:?}, which is no mob member and stands on no host answer"
            ))),
        }
    }

    /// Commit `step`, inside the host's one hold of every answer in `held`
    /// where there is one. An answer that no longer stands writes nothing
    /// ([`WorkOrderRefusal::AuthorityNotLive`]), and so does a hold the
    /// host says it could not keep
    /// ([`WorkOrderRefusal::AuthorityNotKnown`]: the same input can be
    /// made again).
    ///
    /// Every step of the order service is committed here. After a step
    /// that committed, the host is told of each exchange that carries an
    /// order the step wrote ([`WorkOrderHostFacts::exchange_order_moved`]):
    /// after the commit, outside the store's write and the host's hold.
    /// It is told as well of each exchange that carries an order which was
    /// closed as handed over on the ITEM of an order the step wrote between
    /// two local parties: a half that was handed on lives on in its
    /// successors, which no exchange carries, and their steps are what a
    /// host that mirrors that half has to hear of. That is one read by the
    /// item after the commit; a store that fails it tells nothing more, and
    /// the committed step stands.
    ///
    /// The commit and those notices are one unit
    /// ([`WorkGraphService::unit`]): a caller that is dropped while the
    /// store call waits does not take the notices with it. What the step
    /// reads before it is written (the mark of its item write) is outside
    /// the unit and ends with the caller.
    async fn commit_step_held(
        &self,
        step: WorkOrderStepCommit,
        held: Vec<WorkOrderHostAnswer>,
    ) -> Result<WorkOrderStepOutcome, WorkOrderError> {
        let carried_by = exchanges_carrying(&step);
        let handed_on = local_order_items(&step);
        let mut step = self.with_the_item_write_mark(step).await;
        // A lapse or expiry observed during a caller's input still checks
        // that caller's reach. The host's own withdrawal binds no party.
        step.item_reader = self.bound_actor().map(|_| self.audience_grant().clone());
        self.unit(move |service| async move {
            service
                .committed_step_and_its_notices(step, held, carried_by, handed_on)
                .await
        })
        .await
    }

    /// The unit of [`Self::commit_step_held`]: the commit of the step as it
    /// was prepared, and the notices of a step that committed.
    async fn committed_step_and_its_notices(
        &self,
        step: WorkOrderStepCommit,
        held: Vec<WorkOrderHostAnswer>,
        mut carried_by: Vec<WorkExchangeId>,
        handed_on: Vec<(WorkOrderScope, WorkItemId)>,
    ) -> Result<WorkOrderStepOutcome, WorkOrderError> {
        let outcome = self.commit_step_in_hold(step, held).await?;
        if let WorkOrderStepOutcome::Committed(committed) = &outcome
            && let Some(item) = &committed.item
        {
            self.notify_item(item);
            self.notify_dependencies_ready(committed.ready.clone());
        }
        if let (WorkOrderStepOutcome::Committed(_), Some(facts)) =
            (&outcome, self.order_host_facts())
        {
            for exchange in self.exchanges_that_handed_on(&handed_on).await {
                if !carried_by.contains(&exchange) {
                    carried_by.push(exchange);
                }
            }
            for exchange in &carried_by {
                facts.exchange_order_moved(exchange);
            }
        }
        Ok(outcome)
    }

    /// The exchanges that carry an order closed as handed over on one of
    /// `items`: the halves whose successors a step just wrote. A store
    /// read that fails lists nothing for its item: the notice is a prompt
    /// and never the record.
    async fn exchanges_that_handed_on(
        &self,
        items: &[(WorkOrderScope, WorkItemId)],
    ) -> Vec<WorkExchangeId> {
        let mut exchanges: Vec<WorkExchangeId> = Vec::new();
        for (scope, item_id) in items {
            let mut query = WorkOrderQuery::new(scope.realm_id.clone(), scope.namespace.clone());
            query.item_id = Some(item_id.clone());
            let Ok(orders) = self.store().list_orders(query).await else {
                continue;
            };
            for order in orders {
                let handed_over = order.closure.as_ref().is_some_and(|closure| {
                    matches!(
                        closure.outcome,
                        crate::order::WorkOrderCloseOutcome::HandedOver
                    )
                });
                if !handed_over {
                    continue;
                }
                for party in [&order.offerer, &order.acceptor] {
                    if let WorkOrderDesignation::Counterpart { exchange, .. } = party.designation()
                        && !exchanges.contains(&exchange)
                    {
                        exchanges.push(exchange);
                    }
                }
            }
        }
        exchanges
    }

    /// The store view an order step is written through, so that the events
    /// of the item ledger the step appends say who wrote them, as the
    /// events of this service's other writes do.
    ///
    /// Who a service value writes for is one fact, held by the store it
    /// writes through ([`Self::caller`]). Where the host bound a caller on
    /// this service ([`Self::for_caller`]), the step is written for that
    /// caller. Where it bound none, the step is written for the actor it
    /// bound for orders ([`Self::bound_to`]), by that actor's own owner
    /// key: a member's or a principal's.
    ///
    /// The counterpart of an exchange has no owner key in this graph, and
    /// the host's own sever of an exchange it withdrew has no party. Where
    /// no caller is bound, the events of such a step are nobody's own, as
    /// every event written with no caller known to the host is, and they
    /// stay in every feed. A host binds no caller for them: a caller is
    /// the one whose call wrote the event, and a host that carries the
    /// other side's inputs is not that. A store with no attributed face
    /// records no writer at all.
    fn order_step_store(&self) -> Arc<dyn WorkGraphStore> {
        let store = self.store();
        if self.caller().is_some() {
            return Arc::clone(store);
        }
        match (
            store.attributed(),
            self.order_actor.as_ref().and_then(WorkActor::owner_key),
        ) {
            (Some(attributed), Some(key)) => attributed.for_actor(key.clone()),
            _ => Arc::clone(store),
        }
    }

    /// The commit of [`Self::commit_step_held`], with no notice, of a step
    /// that carries its mark already.
    ///
    /// A step that rewrites an existing item is an item write of this
    /// service like any other, and owes the attention weighing ledger what
    /// every such write owes it. Where the host bound this value to a
    /// caller ([`Self::for_caller`]) the step carries that caller's mark
    /// ([`Self::item_write_mark`], read at the step's own clock, before the
    /// step is handed here), and the
    /// store makes it in the step's one commit, in front of the step's
    /// stops of the item's bindings. A step of a value bound to no caller
    /// carries none, as an item write of such a value carries none: a step
    /// the host makes itself (one it makes for another party through
    /// [`Self::bound_to`] alone, its own sever) names nobody and takes no
    /// mark, on a host that opted in too. A step
    /// that moves the order alone, pins an item or creates one changes no
    /// existing item and owes nothing.
    ///
    /// A mark that cannot be made refuses the step whole: nothing of it is
    /// written, the store answers it as a typed outcome of its own
    /// ([`WorkOrderStepOutcome::AttentionMarkNotMade`]), and it is answered
    /// here as every marked write is ([`Self::answer_of_a_marked_write`]),
    /// naming a binding only to its own caller. An error of the store is
    /// passed on as the store answered it: among them the failed commit
    /// call of a marked step, which is "commit not known" as for every
    /// other marked write (the step's key answers the repeat).
    async fn commit_step_in_hold(
        &self,
        step: WorkOrderStepCommit,
        mut held: Vec<WorkOrderHostAnswer>,
    ) -> Result<WorkOrderStepOutcome, WorkOrderError> {
        let realm_id = step.order.realm_id.clone();
        let namespace = step.order.namespace.clone();
        let store = self.order_step_store();
        let file = if step.order.requires_file_hold()? {
            // The native close checks its holder. A file completion
            // additionally requires a current return audience.
            if step.order.closure.is_some()
                && let Some(answer) = self.file_seat(&step.order.offerer).await?
            {
                held.push(answer);
            }
            let authority = self
                .order_file_authority
                .get()
                .ok_or(WorkOrderRefusal::AuthorityNotInstalled)?;
            Some((Arc::clone(authority), Box::new(step.order.clone())))
        } else {
            None
        };
        if held.is_empty() && file.is_none() {
            let outcome = store.commit_order_step(step).await?;
            return self
                .answer_of_a_marked_step(&realm_id, &namespace, outcome)
                .await;
        }
        let facts = if held.is_empty() {
            None
        } else {
            Some(Arc::clone(
                self.order_host_facts()
                    .ok_or(WorkOrderRefusal::AuthorityNotLive)?,
            ))
        };
        let hold = Arc::new(HeldAnswers {
            facts,
            file,
            answers: held,
            could_not_hold: AtomicBool::new(false),
        });
        match store.commit_order_step_held(step, hold.clone()).await? {
            WorkOrderHeldStepOutcome::Step(outcome) => {
                self.answer_of_a_marked_step(&realm_id, &namespace, outcome)
                    .await
            }
            // The step did not run. A host that said it could not hold
            // its answers read no change of one: ask again. Every other
            // hold that ran nothing is an answer that no longer stands.
            WorkOrderHeldStepOutcome::NotCurrent => {
                if hold.could_not_hold.load(Ordering::SeqCst) {
                    Err(WorkOrderRefusal::AuthorityNotKnown.into())
                } else {
                    Err(WorkOrderRefusal::AuthorityNotLive.into())
                }
            }
            WorkOrderHeldStepOutcome::Unsupported => {
                Err(WorkOrderRefusal::AuthorityFenceUnsupported.into())
            }
        }
    }

    /// `step` with the mark its write of an existing item carries for the
    /// attention weighing ledger, where it rewrites one and the host bound
    /// this value to a caller; `step` as it is otherwise. The mark is the
    /// one every item write of this value carries, read at the step's own
    /// clock.
    async fn with_the_item_write_mark(&self, mut step: WorkOrderStepCommit) -> WorkOrderStepCommit {
        let Some(item_id) = step.item.rewritten_item().map(|item| item.id.clone()) else {
            return step;
        };
        let Some(mark) = self
            .item_write_mark(
                &step.order.realm_id,
                &step.order.namespace,
                &item_id,
                step.event.at,
            )
            .await
        else {
            return step;
        };
        step.item = step.item.written_by(mark);
        step
    }

    /// The answer of an order step the store answered. A step whose
    /// attention mark could not be made was not committed, and the store
    /// says so as a typed outcome with its own binding and text. It is
    /// answered as every item write with such a mark is: the store's text
    /// goes to the host's log, and the answer names a binding only to its
    /// own caller, with the one fixed sentence of a mark that was not made.
    /// Every other outcome passes through. An error of the store never
    /// comes this way, so a refusal a store makes under the same error with
    /// a sentence of its own is not rewritten into that sentence.
    async fn answer_of_a_marked_step(
        &self,
        realm_id: &str,
        namespace: &crate::types::WorkNamespace,
        outcome: WorkOrderStepOutcome,
    ) -> Result<WorkOrderStepOutcome, WorkOrderError> {
        match outcome {
            WorkOrderStepOutcome::AttentionMarkNotMade { binding_id, detail } => {
                let refused: Result<WorkOrderStepOutcome, WorkGraphError> = self
                    .answer_of_a_marked_write(
                        realm_id,
                        namespace,
                        Err(crate::store::AttentionMarkedWriteError::MarkNotMade {
                            binding_id,
                            detail,
                        }),
                    )
                    .await;
                Ok(refused?)
            }
            other => Ok(other),
        }
    }

    /// A party may see the order's own words, but its role is no grant on
    /// an item. Bracket the record read when an audience could hide an
    /// item it names, as for other graph records judged by their items.
    async fn party_order_as_given(
        &self,
        first: WorkOrder,
    ) -> Result<Option<WorkOrder>, WorkOrderError> {
        let of = |id: &WorkItemId| crate::types::WorkItemRef {
            realm_id: first.realm_id.clone(),
            namespace: first.namespace.clone(),
            item_id: id.clone(),
        };
        let named = || {
            first
                .subject
                .item_id()
                .into_iter()
                .chain(first.parent.as_ref().map(|p| &p.item_id))
        };
        let Some(id) = named().next() else {
            return Ok(Some(first));
        };
        if !self.an_audience_could_hide(&of(id)).await? {
            return Ok(Some(first));
        }
        for id in named() {
            if !self.reader_is_given_after_reading(&of(id)).await? {
                return Ok(None);
            }
        }
        let Some(second) = self
            .store()
            .get_order(&first.realm_id, &first.namespace, &first.id)
            .await?
        else {
            return Ok(None);
        };
        // Never answer a new subject under the judgment of the old one,
        // or a changed record under the party/filter of the first read.
        if second.subject != first.subject || second.parent != first.parent {
            return Ok(None);
        }
        for id in named() {
            if !self.reader_is_given_after_reading(&of(id)).await? {
                return Ok(None);
            }
        }
        if second.version != first.version {
            return Err(WorkGraphError::Conflict(
                "the order changed during the read; read it again".to_string(),
            )
            .into());
        }
        Ok(Some(second))
    }

    async fn party_read_parts(
        &self,
        scope: &WorkOrderScope,
        order: WorkOrder,
    ) -> Result<Option<(WorkOrder, Option<WorkItem>)>, WorkOrderError> {
        let Some(order) = self.party_order_as_given(order).await? else {
            return Ok(None);
        };
        let subject = match (
            order.state,
            order.subject.item_id(),
            order.acceptor.owner_key(),
        ) {
            (WorkOrderState::Accepted, Some(id), Some(_)) => match self.order_item(scope, id).await
            {
                Ok(item) => Some(item),
                // Not a fact about the holder. In particular do not pass an
                // unread local subject to the standing classifier.
                Err(WorkOrderError::Graph(WorkGraphError::NotFound { .. })) => return Ok(None),
                Err(error) => return Err(error),
            },
            _ => None,
        };
        Ok(Some((order, subject)))
    }

    async fn finish_party_read(
        &self,
        party: &WorkOrderParty,
        order: WorkOrder,
        subject: Option<&WorkItem>,
        now: DateTime<Utc>,
        ask_carried: bool,
    ) -> WorkOrderRead {
        let carried = if ask_carried {
            self.carried_now(&order).await
        } else {
            None
        };
        let mut order = order;
        let unavailable = self
            .filter_order_files(party, &mut order, subject, now)
            .await;
        let mut read = read_for(party, order, subject, now);
        read.files_unavailable = unavailable;
        read.carried = carried;
        read
    }

    /// The offerer's own checks of a new offer, beside what the lifecycle
    /// machine decides about the offerer: the subject item of a transfer
    /// can change hands from it and has no other offered order, it holds
    /// the parent of a delegated child, and an order it replaces is a
    /// still-offered order of its own (the lifecycle machine's answer for
    /// that order).
    async fn offerer_checks(
        &self,
        request: &OfferWorkOrderRequest,
        actor: &WorkActor,
        scope: &WorkOrderScope,
        now: DateTime<Utc>,
    ) -> Result<OffererChecks, WorkOrderError> {
        let offerer = actor.party();
        let item = match &request.subject {
            WorkOrderSubject::Item {
                item_id,
                item_revision,
            } => {
                let item = self.order_item(scope, item_id).await?;
                transferable(&item, actor.owner_key(), *item_revision, now)?;
                self.offered_slot_is_free(scope, item_id, request.supersedes.as_ref())
                    .await?;
                WorkOrderItemPart::pin(item_id.clone(), *item_revision)
            }
            WorkOrderSubject::Proposed(_) => WorkOrderItemPart::None,
        };
        let parent_condition = match &request.parent {
            Some(parent) => Some(self.parent_is_held(scope, parent, offerer, now).await?),
            None => None,
        };
        let replaced = match &request.supersedes {
            Some(replaced_id) => Some(self.replaced_order(scope, replaced_id, offerer).await?),
            None => None,
        };
        Ok(OffererChecks {
            item,
            parent_condition,
            replaced,
        })
    }

    /// Leave non-party refusal to the lifecycle. A party or operator must
    /// be able to read the referenced items before the lifecycle can answer
    /// with the order's state, even for an input that never reaches a commit.
    async fn order_for_input(
        &self,
        scope: &WorkOrderScope,
        id: &WorkOrderId,
        party: &WorkOrderParty,
    ) -> Result<Option<WorkOrder>, WorkOrderError> {
        match self
            .store()
            .get_order(&scope.realm_id, &scope.namespace, id)
            .await?
        {
            Some(order) if self.reads_order_as_party(party, &order) => {
                self.party_order_as_given(order).await
            }
            other => Ok(other),
        }
    }

    /// The order a new offer replaces, with the move the lifecycle machine
    /// answers for its replacement by `offerer`. An order that does not
    /// exist, and one `offerer` is no party of, are the machine's to
    /// refuse, alike.
    async fn replaced_order(
        &self,
        scope: &WorkOrderScope,
        replaced_id: &WorkOrderId,
        offerer: &WorkOrderParty,
    ) -> Result<(WorkOrder, WorkOrderTransition), WorkOrderError> {
        let stored = self.order_for_input(scope, replaced_id, offerer).await?;
        let (state, actor) = match &stored {
            Some(order) => (
                order_lifecycle::state_of(order),
                order_lifecycle::relation_of(order, offerer),
            ),
            None => (order_lifecycle::absent_state(), ActorRelation::Neither),
        };
        match (
            order_lifecycle::apply(&state, LifecycleInput::Supersede { actor })?,
            stored,
        ) {
            (
                LifecycleAnswer::Moved {
                    transition,
                    refused: None,
                    ..
                },
                Some(replaced),
            ) => Ok((replaced, transition)),
            (LifecycleAnswer::Refused(refused), stored) => Err(order_lifecycle::refusal(
                refused,
                replaced_id,
                stored.as_ref(),
                None,
            )),
            (LifecycleAnswer::Invalid(reason), _) => Err(order_lifecycle::invalid(reason)),
            (answer, _) => Err(order_lifecycle::unexpected(&answer, "replaced an order")),
        }
    }

    /// The host's answers about the acceptor a new offer designates, asked
    /// where the lifecycle machine asks for them: of a mob member and of
    /// the counterpart of an exchange, never of an owner that is no mob
    /// member (the machine asks nothing about one, so no answer of a host
    /// can change what it is pinned as), and never without host answers
    /// and a store that can hold them (the machine refuses first).
    ///
    /// For a mob member both answers are asked, always, the seat and then
    /// the apply: neither is skipped for what the other said, so the host
    /// cannot tell from what it was asked which answer decided. They are
    /// handed to the machine as the host gave them, the apply against the
    /// seat the host answered; every refusal on the acceptor's side is the
    /// machine's one value, the same whether the member is declared,
    /// seated or neither.
    ///
    /// A seat the host could not read ([`WorkMemberSeatFact::NotKnown`])
    /// is no fact for the machine: the apply is asked all the same, and
    /// the offer is then answered [`WorkOrderRefusal::AuthorityNotKnown`],
    /// with nothing written, whatever the apply said. An apply the host
    /// could not read ([`WorkOfferApplyFact::NotKnown`]) is no fact for the
    /// machine either, and is answered the same, whatever the seat was.
    ///
    /// With the facts comes the answer the offer's commit holds, and the
    /// same answers in the form the pinned party is built from.
    async fn acceptor_answers(
        &self,
        acceptor: &WorkOrderDesignation,
        offerer: &WorkOrderParty,
    ) -> Result<AcceptorAnswers, WorkOrderError> {
        let facts = self.asked_host()?;
        match acceptor {
            WorkOrderDesignation::Local { key } if key.as_mob_agent().is_some() => {
                let seat = facts.member_seat(key).await;
                let applied = facts.offer_apply(key).await;
                // Both were asked. A seat the host could not read is no
                // fact to hand to the machine, whatever the apply says:
                // the service stops here, before the apply is judged.
                let seat = seat_read(seat)?;
                Ok(AcceptorAnswers {
                    answer: match seat {
                        Some(_) => AcceptorAnswer::Present,
                        None => AcceptorAnswer::Absent,
                    },
                    apply: match applied {
                        WorkOfferApplyFact::NotDeclared => ApplyAnswer::NotDeclared,
                        WorkOfferApplyFact::NotApplied => ApplyAnswer::NotApplied,
                        WorkOfferApplyFact::AppliedInThisLoad(to) if Some(to) == seat => {
                            ApplyAnswer::AppliedToAnsweredSeat
                        }
                        WorkOfferApplyFact::AppliedInThisLoad(_) => {
                            ApplyAnswer::AppliedToAnotherSeat
                        }
                        // Nothing was read of the apply: there is no fact
                        // to hand to the machine. As for a seat the host
                        // could not read, the service stops here.
                        WorkOfferApplyFact::NotKnown => {
                            return Err(WorkOrderRefusal::AuthorityNotKnown.into());
                        }
                    },
                    pin: WorkOrderPinFact::LocalSeat(seat),
                    applied,
                    held: WorkOrderHostAnswer::Member {
                        key: key.clone(),
                        seat,
                        apply: applied,
                    },
                })
            }
            WorkOrderDesignation::Local { key } => Err(fault(format!(
                "the work order lifecycle asked the host about {key:?}, which is no mob member"
            ))),
            WorkOrderDesignation::Counterpart {
                exchange,
                party_ref,
            } => {
                // The host is told who offers: the offerer as it is pinned,
                // its seat included, so a declaration that names the
                // members that may offer under the exchange is checked for
                // this one.
                let local = Some(offerer).filter(|offerer| offerer.is_local());
                let (generation, sending) = facts
                    .exchange_generation(
                        exchange,
                        WorkExchangeUse::new(local, WorkExchangeLocalSide::Offerer, party_ref),
                    )
                    .await
                    .read()?;
                Ok(AcceptorAnswers {
                    answer: match generation {
                        Some(_) => AcceptorAnswer::Present,
                        None => AcceptorAnswer::Absent,
                    },
                    // No apply is read for an exchange.
                    apply: ApplyAnswer::NotAsked,
                    pin: WorkOrderPinFact::ExchangeGeneration(generation),
                    applied: WorkOfferApplyFact::NotApplied,
                    held: WorkOrderHostAnswer::Exchange {
                        exchange: exchange.clone(),
                        generation,
                        local: local.cloned(),
                        local_side: WorkExchangeLocalSide::Offerer,
                        counterpart: party_ref.clone(),
                        counterpart_order: None,
                        sending,
                    },
                })
            }
        }
    }

    /// The input the bound actor recorded under `key`; `None` for a key
    /// that actor has not recorded.
    ///
    /// A key is recorded per caller, seat included, so nothing another
    /// caller recorded under the same key text is ever read here: no other
    /// party's input is answered as a replay, named in a conflict, or told
    /// to exist by a refusal.
    async fn recorded_key_of(
        &self,
        scope: &WorkOrderScope,
        actor: &WorkActor,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkOrderReceipt>, WorkOrderError> {
        Ok(self
            .store()
            .get_order_input(&scope.realm_id, &scope.namespace, actor.party(), key)
            .await?)
    }

    /// Decide whether to disclose the first receipt, not whether to do its work.
    /// Both the key lookup and a key found at commit come here. Neither re-runs
    /// the lifecycle, asks the acceptor again or substitutes a current receipt.
    async fn party_replay(
        &self,
        scope: &WorkOrderScope,
        party: &WorkOrderParty,
        submitted: Option<&WorkOrderId>,
        recorded: WorkOrderReceipt,
        matches_digest: impl FnOnce(&str) -> Result<bool, WorkOrderError>,
    ) -> Result<WorkOrderOutcome, WorkOrderError> {
        self.require_party_receipt(scope, party, submitted, &recorded)
            .await?;
        let same = matches_digest(&recorded.identity.request_digest)?;
        Ok(replay_outcome(recorded, same))
    }

    /// After an optional full read, a historical receipt still needs its own
    /// reader, whether or not the current order could be read.
    pub(crate) async fn require_replay_reader(
        &self,
        receipt: &WorkOrderReceipt,
    ) -> Result<(), WorkOrderError> {
        let actor = self.order_actor()?;
        let (realm, namespace) = self.scope(None, None)?;
        // Only used for a replay of identical content, never a conflicting
        // key. An offer supplied no id; an order input supplied this one.
        let submitted = (receipt.input != WorkOrderInputKind::Offer).then_some(&receipt.order_id);
        self.require_party_receipt(
            &WorkOrderScope::new(realm, namespace),
            actor.party(),
            submitted,
            receipt,
        )
        .await
    }

    async fn require_party_receipt(
        &self,
        scope: &WorkOrderScope,
        party: &WorkOrderParty,
        submitted: Option<&WorkOrderId>,
        recorded: &WorkOrderReceipt,
    ) -> Result<(), WorkOrderError> {
        match self.receipt_is_given(scope, party, recorded).await {
            Ok(true) => Ok(()),
            Ok(false) | Err(WorkOrderError::Graph(WorkGraphError::NotFound { .. })) => {
                // The caller knows the submitted id, not necessarily the id
                // that owns the key. An offer has no submitted order id.
                Err(match submitted {
                    Some(id) => WorkOrderRefusal::OrderNotFound {
                        order_id: id.clone(),
                    }
                    .into(),
                    None => WorkGraphError::Conflict(format!(
                        "work order admission key `{}` is already used",
                        recorded.identity.key
                    ))
                    .into(),
                })
            }
            Err(error) => Err(error),
        }
    }

    async fn receipt_is_given(
        &self,
        scope: &WorkOrderScope,
        party: &WorkOrderParty,
        receipt: &WorkOrderReceipt,
    ) -> Result<bool, WorkOrderError> {
        // Even a receipt with no item of its own can name an order that now
        // has one. A replacement receipt also names the order it replaced.
        for id in std::iter::once(&receipt.order_id).chain(receipt.supersedes.as_ref()) {
            let Some(order) = self
                .store()
                .get_order(&scope.realm_id, &scope.namespace, id)
                .await?
            else {
                return Ok(false);
            };
            if !self.reads_order_as_party(party, &order)
                || self.party_order_as_given(order).await?.is_none()
            {
                return Ok(false);
            }
        }
        if let Some(item) = &receipt.item {
            let of = crate::types::WorkItemRef {
                realm_id: scope.realm_id.clone(),
                namespace: scope.namespace.clone(),
                item_id: item.item_id.clone(),
            };
            return Ok(self.reader_is_given_after_reading(&of).await?);
        }
        Ok(true)
    }

    fn reads_order_as_party(&self, party: &WorkOrderParty, order: &WorkOrder) -> bool {
        self.is_order_operator() || &order.offerer == party || &order.acceptor == party
    }

    /// The subject item of an order, in the order's scope.
    async fn order_item(
        &self,
        scope: &WorkOrderScope,
        item_id: &WorkItemId,
    ) -> Result<WorkItem, WorkOrderError> {
        Ok(self
            .get(
                Some(scope.realm_id.clone()),
                Some(scope.namespace.clone()),
                item_id.clone(),
            )
            .await?)
    }

    /// The live order of `item_id` in `state`, if one stands.
    async fn live_order_of_item(
        &self,
        scope: &WorkOrderScope,
        item_id: &WorkItemId,
        state: WorkOrderState,
    ) -> Result<Option<WorkOrder>, WorkOrderError> {
        let mut query = WorkOrderQuery::new(scope.realm_id.clone(), scope.namespace.clone());
        query.item_id = Some(item_id.clone());
        query.states = std::iter::once(state).collect();
        Ok(self.store().list_orders(query).await?.into_iter().next())
    }

    /// The offerer's check of the subject item's offered slot: no offered
    /// order stands on the item, other than the one this offer replaces.
    async fn offered_slot_is_free(
        &self,
        scope: &WorkOrderScope,
        item_id: &WorkItemId,
        replaced: Option<&WorkOrderId>,
    ) -> Result<(), WorkOrderError> {
        match self
            .live_order_of_item(scope, item_id, WorkOrderState::Offered)
            .await?
        {
            Some(pending) if Some(&pending.id) != replaced => Err(WorkOrderRefusal::OrderPending {
                item_id: item_id.clone(),
                order_id: pending.id,
            }
            .into()),
            _ => Ok(()),
        }
    }

    /// The offerer of a delegated child holds its parent item now, and
    /// under the accepted order the offer names, when it names one. The
    /// answer is the condition the commit carries: the parent item at the
    /// revision it was read at here, so a parent written between this read
    /// and the commit admits nothing.
    async fn parent_is_held(
        &self,
        scope: &WorkOrderScope,
        parent: &WorkOrderParent,
        offerer: &WorkOrderParty,
        now: DateTime<Utc>,
    ) -> Result<WorkOrderItemCondition, WorkOrderError> {
        let not_held = || WorkOrderRefusal::ParentNotHeld {
            item_id: parent.item_id.clone(),
        };
        let Some(owner) = offerer.owner_key() else {
            return Err(not_held().into());
        };
        let item = self.order_item(scope, &parent.item_id).await?;
        if !holds_item(&item, owner, now) {
            return Err(not_held().into());
        }
        if let Some(order_id) = &parent.order_id {
            let held_under = match self
                .store()
                .get_order(&scope.realm_id, &scope.namespace, order_id)
                .await?
            {
                Some(order) => {
                    order.holder() == Some(offerer)
                        && order.subject.item_id() == Some(&parent.item_id)
                        && crate::order_read::try_standing_at(&order, Some(&item), now)?
                            == crate::WorkOrderStanding::Current
                }
                None => false,
            };
            if !held_under {
                return Err(not_held().into());
            }
        }
        Ok(WorkOrderItemCondition::new(item.id, item.revision))
    }

    /// What an input answers that is refused while its order moves all the
    /// same, after recording that move as an act of no party. An offer
    /// whose time ran out is recorded as expired (whoever records it
    /// first), and the input is answered with the lifecycle machine's
    /// refusal. A holder that holds the subject no longer cannot close:
    /// the lapse is recorded by a commit conditional on the item as it was
    /// read, and that commit's outcome is the answer.
    async fn refused_move(
        &self,
        order: &WorkOrder,
        (moved, lapse_cause): (WorkOrderTransition, Option<WorkOrderLapseCause>),
        refused: LifecycleRefusal,
        item: Option<&WorkItem>,
        scope: &WorkOrderScope,
        now: DateTime<Utc>,
    ) -> Result<WorkOrderError, WorkOrderError> {
        match (moved.to, refused, item, lapse_cause) {
            (WorkOrderState::Expired, LifecycleRefusal::OfferExpired, _, None) => {
                self.record_observation(order, scope, now).await?;
                Ok(order_lifecycle::refusal(
                    refused,
                    &order.id,
                    Some(order),
                    None,
                ))
            }
            (
                WorkOrderState::Lapsed,
                LifecycleRefusal::OrderStateMismatch,
                Some(item),
                Some(lapse_cause),
            ) => Ok(
                match self
                    .record_lapse(order, item, lapse_cause, scope, now)
                    .await?
                {
                    WorkOrderStepOutcome::Committed(_) => WorkOrderRefusal::OrderStateMismatch {
                        order_id: order.id.clone(),
                        state: WorkOrderState::Lapsed,
                        version: order.version.saturating_add(1),
                        holder: None,
                    }
                    .into(),
                    // The item was written in between, or the order moved:
                    // nothing ended.
                    other => lost_race(other, Some((&order.id, order.version))),
                },
            ),
            _ => Err(fault(format!(
                "the work order lifecycle refused an input on {} as {refused:?} and moved the order to {}",
                order.id,
                moved.to.as_str()
            ))),
        }
    }

    /// Record on `order` what a commit observed about the order alone, as
    /// an act of no party: an offer that ran out. The lifecycle machine
    /// decides it on the store's time. It carries no actor and no identity
    /// and records no key. When another commit moved the order first,
    /// nothing is written and the observation is theirs.
    async fn record_observation(
        &self,
        order: &WorkOrder,
        scope: &WorkOrderScope,
        now: DateTime<Utc>,
    ) -> Result<(), WorkOrderError> {
        let expire = LifecycleInput::Expire {
            now_utc_ms: whole_ms(now),
        };
        let observed = observed_by_no_party(order, expire, None, scope, now)?;
        let step = WorkOrderStepCommit::new(
            None,
            Some(order.version),
            observed.clone(),
            ledger_entry(&observed, None),
        );
        self.commit_step_held(step, Vec::new()).await?;
        Ok(())
    }

    /// Record that the holder of `order` holds its subject no longer, as
    /// an act of no party, found at the holder's own closure. The
    /// lifecycle machine decides it, and names its cause, on `item` as it
    /// was read; `lapse_cause` is the cause the caller saw, and a lapse
    /// the machine names another cause for is not recorded. The commit is
    /// conditional on that read: it pins `item` at the revision the lapse
    /// was seen at, and its outcome is the answer. Committed: the order
    /// lapsed. The item written in between, or the order moved: nothing
    /// ended, and the answer says which.
    pub(crate) async fn record_lapse(
        &self,
        order: &WorkOrder,
        item: &WorkItem,
        lapse_cause: WorkOrderLapseCause,
        scope: &WorkOrderScope,
        now: DateTime<Utc>,
    ) -> Result<WorkOrderStepOutcome, WorkOrderError> {
        let lapsed = observed_by_no_party(order, lapse_of(order, item, now)?, None, scope, now)?;
        let named = lapsed
            .decisions
            .last()
            .and_then(|decision| decision.lapse_cause);
        if named != Some(lapse_cause) {
            return Err(fault(format!(
                "the lapse of work order {} was seen as {lapse_cause:?} and the work order lifecycle names {named:?}",
                order.id
            )));
        }
        let step = WorkOrderStepCommit::new(
            None,
            Some(order.version),
            lapsed.clone(),
            ledger_entry(&lapsed, None),
        )
        .with_item(WorkOrderItemPart::pin(item.id.clone(), item.revision));
        self.commit_step_held(step, Vec::new()).await
    }

    /// What `input` does beside moving `order`, where the lifecycle machine
    /// admits it: the item's own preconditions, checked through the item's
    /// own machine, and the item part of the commit. `item` is the subject
    /// item as it was read for the machine, where the machine asked for
    /// it. It is worked out where the machine asks for the item's own
    /// preconditions (an accept, a closure), so every refusal of the item
    /// answers before the host is looked at; for a sever, which has none,
    /// where its asker's standing is asked or the machine admits.
    async fn step_effects(
        &self,
        input: &WorkOrderInput,
        order: &WorkOrder,
        asker: &WorkOrderParty,
        item: Option<&WorkItem>,
        scope: &WorkOrderScope,
        now: DateTime<Utc>,
    ) -> Result<OrderStepEffects, WorkOrderError> {
        match input {
            WorkOrderInput::Accept {} => self.accept_effects(order, scope, now).await,
            // A decline and a withdrawal only release.
            WorkOrderInput::Decline { .. } | WorkOrderInput::Withdraw { .. } => {
                Ok(OrderStepEffects::order_only())
            }
            WorkOrderInput::Close {
                outcome,
                evidence,
                result,
                file_result,
                ..
            } => {
                self.close_effects(
                    item,
                    *outcome,
                    evidence,
                    result.as_deref(),
                    file_result.as_deref(),
                    now,
                )
                .await
            }
            // A sever of an order whose holder is on the other side of an
            // exchange (the other side says that its holder's seat ended)
            // moves the order alone: this graph holds no item of it. The
            // commit is made only where the lifecycle machine names no
            // act on a subject for the move.
            WorkOrderInput::Sever { .. } if !order.acceptor.is_local() => {
                Ok(OrderStepEffects::order_only())
            }
            // A sever of a RECEIVING half that the other side of the
            // exchange asks for, as the order's offerer: the order alone
            // ends. The item, its claim and its attention belong to the
            // mob that holds them and stay under its own lease and
            // retirement rules; an exchange never releases them. The same
            // sever asked in this graph (an operator of the host) releases
            // the gone holder's claim, below. As for every move, the commit
            // is made only where the lifecycle machine names the same acts.
            WorkOrderInput::Sever { .. }
                if !order.offerer.is_local() && asker == &order.offerer =>
            {
                Ok(OrderStepEffects::order_only())
            }
            WorkOrderInput::Sever { .. } => self.sever_effects(order, item, now).await,
        }
    }

    /// What accepting `order` does to its subject item.
    async fn accept_effects(
        &self,
        order: &WorkOrder,
        scope: &WorkOrderScope,
        now: DateTime<Utc>,
    ) -> Result<OrderStepEffects, WorkOrderError> {
        match (order.kind, &order.subject) {
            (
                WorkOrderKind::Transfer,
                WorkOrderSubject::Item {
                    item_id,
                    item_revision,
                },
            ) => {
                self.transfer_effects(order, item_id, *item_revision, scope, now)
                    .await
            }
            (WorkOrderKind::Assign, WorkOrderSubject::Proposed(proposed)) => {
                let Some(acceptor) = order.acceptor.owner_key() else {
                    // The other side of an exchange accepted: its item is
                    // in its own graph, and nothing is created here.
                    return Ok(OrderStepEffects::order_only());
                };
                let parent_condition = match &order.parent {
                    Some(parent) => Some(
                        self.parent_is_held(scope, parent, &order.offerer, now)
                            .await?,
                    ),
                    None => None,
                };
                let (created, created_entry) = WorkGraphMachine::create_item(
                    CreateWorkItemRequest {
                        title: proposed.title.clone(),
                        description: proposed.description.clone(),
                        ..CreateWorkItemRequest::default()
                    },
                    scope.realm_id.clone(),
                    scope.namespace.clone(),
                    now,
                )?;
                let realized = SubjectActs {
                    item: vec![
                        SubjectAct::Create,
                        SubjectAct::Claim {
                            expected_revision: created.revision,
                        },
                    ],
                    stop_attention: false,
                };
                let claim = ClaimWorkItemRequest {
                    id: created.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: created.revision,
                    owner: WorkOwner::new(acceptor.clone()),
                    lease_seconds: order.terms.holder_lease_seconds,
                    lease_expires_at: None,
                };
                let (claimed, claimed_entry) = WorkGraphMachine::claim_item(created, claim, now)?;
                let parent_edge = order.parent.as_ref().map(|parent| {
                    let edge = WorkEdge {
                        realm_id: scope.realm_id.clone(),
                        namespace: scope.namespace.clone(),
                        kind: WorkEdgeKind::Parent,
                        from_id: claimed.id.clone(),
                        to_id: parent.item_id.clone(),
                        created_at: now,
                    };
                    let entry = WorkGraphEvent::graph(
                        scope.realm_id.clone(),
                        scope.namespace.clone(),
                        WorkGraphEventKind::Linked,
                        now,
                        json!({ "edge": edge }),
                    );
                    (edge, entry)
                });
                Ok(OrderStepEffects {
                    subject: Some(WorkOrderSubject::item(claimed.id.clone(), claimed.revision)),
                    item_revision_after: Some(claimed.revision),
                    item: WorkOrderItemPart::insert(
                        claimed,
                        vec![created_entry, claimed_entry],
                        parent_edge,
                    ),
                    // The offerer's hold on the parent was read above; the
                    // commit is conditional on the parent as it was read.
                    conditions: parent_condition.into_iter().collect(),
                    realized,
                    ..OrderStepEffects::order_only()
                })
            }
            (WorkOrderKind::Transfer, WorkOrderSubject::Proposed(_))
            | (WorkOrderKind::Assign, WorkOrderSubject::Item { .. }) => {
                Err(WorkGraphError::Store(format!(
                    "work order {} holds a subject that its kind cannot have",
                    order.id
                ))
                .into())
            }
        }
    }

    /// What accepting a transfer does: the item moves from the offerer to
    /// the acceptor at the pinned revision, and an accepted order that
    /// stands on the item ends.
    async fn transfer_effects(
        &self,
        order: &WorkOrder,
        item_id: &WorkItemId,
        pinned: u64,
        scope: &WorkOrderScope,
        now: DateTime<Utc>,
    ) -> Result<OrderStepEffects, WorkOrderError> {
        let (Some(from_owner), Some(to_owner)) =
            (order.offerer.owner_key(), order.acceptor.owner_key())
        else {
            // A transfer keeps its item in this graph, and the lifecycle
            // machine refuses the accept of one that would not, before
            // anything of the item is read.
            return Err(fault(format!(
                "the work order lifecycle let the transfer {} with a party outside this graph reach its item",
                order.id
            )));
        };
        let item = self.order_item(scope, item_id).await?;
        transferable(&item, Some(from_owner), pinned, now)?;

        // The item machine has no transfer of its own yet: the move is its
        // release followed by its claim, both published transitions, and
        // the claim decides eligibility over the graph as it stands.
        let (released, _) = WorkGraphMachine::release_item(
            item.clone(),
            ReleaseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
            },
            now,
        )?;
        let realized = SubjectActs {
            item: vec![
                SubjectAct::Release {
                    expected_revision: item.revision,
                },
                SubjectAct::Claim {
                    expected_revision: released.revision,
                },
            ],
            stop_attention: true,
        };
        // The claim decides eligibility over what the item is joined to: the
        // edges that end at it and the items they start from, its blockers
        // and its children. They are read by the item's id and by theirs;
        // no other item of the namespace is read.
        let store = self.store();
        let edges = store
            .list_edges_touching(
                &scope.realm_id,
                &scope.namespace,
                std::slice::from_ref(&released.id),
            )
            .await?
            .into_iter()
            .filter(|edge| edge.to_id == released.id)
            .collect::<Vec<_>>();
        let mut items: Vec<WorkItem> = Vec::new();
        for edge in &edges {
            if items.iter().any(|item| item.id == edge.from_id) {
                continue;
            }
            if let Some(joined) = store
                .get_item(&scope.realm_id, &scope.namespace, &edge.from_id)
                .await?
            {
                items.push(joined);
            }
        }
        let child_join_satisfied = matches!(
            child_join_disposition_with_graph(&released, &items, &edges)?,
            ChildJoinDisposition::Satisfied
        );
        let unresolved = unresolved_blocker_count_with_graph(&released, &items, &edges)?;
        let claim = ClaimWorkItemRequest {
            id: released.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: released.revision,
            owner: WorkOwner::new(to_owner.clone()),
            lease_seconds: order.terms.holder_lease_seconds,
            lease_expires_at: None,
        };
        let (claimed, mut claimed_entry) = WorkGraphMachine::claim_item_with_unresolved_blockers(
            released,
            unresolved,
            child_join_satisfied,
            claim,
            now,
        )?;
        if let Some(payload) = claimed_entry.payload.as_object_mut() {
            payload.insert(
                "transfer".to_string(),
                json!({
                    "order_id": order.id,
                    "from_owner": from_owner,
                    "to_owner": to_owner,
                }),
            );
        }

        // An accepted order already on the item cannot stand beside this
        // one: its holder handed the item on, or had lost it before. Which
        // of the two is the lifecycle machine's answer for that order: it
        // is told whether this order's offerer is that order's holder (a
        // hand-over), and where it is not, how that holder stands to the
        // item as this commit leaves it (a lapse, with the cause the
        // machine names).
        let second = match self
            .live_order_of_item(scope, item_id, WorkOrderState::Accepted)
            .await?
        {
            Some(standing) => {
                let handed_over = LifecycleInput::HandOver {
                    successor_offered_by_holder: standing.acceptor == order.offerer
                        && crate::order_read::try_standing_at(&standing, Some(&item), now)?
                            == crate::WorkOrderStanding::Current,
                };
                let ended = match order_lifecycle::apply(
                    &order_lifecycle::state_of(&standing),
                    handed_over,
                )? {
                    LifecycleAnswer::Invalid(LifecycleInvalid::SuccessorNotOfferedByHolder) => {
                        observed_by_no_party(
                            &standing,
                            lapse_of(&standing, &claimed, now)?,
                            None,
                            scope,
                            now,
                        )?
                    }
                    answer => observed_from(
                        &standing,
                        answer,
                        WorkOrderInputKind::HandOver,
                        Some(order.id.clone()),
                        scope,
                        now,
                    )?,
                };
                let entry = ledger_entry(&ended, None);
                Some(WorkOrderSecondWrite::new(standing.version, ended, entry))
            }
            None => None,
        };

        // The item's attention goes with its former holder: every binding
        // of the item that still runs is stopped in this commit, as at a
        // close, so none keeps driving its target on an item the acceptor
        // now holds. (Moving a binding to the acceptor is not done here.)
        let attention_updates = self.attention_stop_updates_for_item(&claimed, now).await?;

        Ok(OrderStepEffects {
            subject: Some(WorkOrderSubject::item(item_id.clone(), claimed.revision)),
            item_revision_before: Some(item.revision),
            item_revision_after: Some(claimed.revision),
            transfer: Some((from_owner.clone(), to_owner.clone())),
            item: WorkOrderItemPart::cas(
                claimed,
                item.revision,
                vec![claimed_entry],
                attention_updates,
            ),
            second,
            realized,
            ..OrderStepEffects::order_only()
        })
    }

    /// The local evidence a holder bound to its closure, in request order.
    /// Read the order as the bound actor. Only its stored closure and item
    /// revision identify what was submitted, even after a later withdrawal
    /// or reinstatement. The item audience still governs the evidence.
    pub async fn order_closure_evidence(
        &self,
        id: &WorkOrderId,
    ) -> Result<Vec<WorkEvidenceRef>, WorkOrderError> {
        let order = self.get_order(id).await?;
        let missing = || {
            fault(format!(
                "cannot establish the evidence at the closure of order {id}"
            ))
        };
        if &order.id != id || order.state != WorkOrderState::Closed {
            return Err(missing());
        }
        let closure = order.closure.as_ref().ok_or_else(missing)?;
        let item_id = order.subject.item_id().ok_or_else(missing)?;
        let revision = order
            .decision(WorkOrderStep::Closure)
            .filter(|decision| decision.input == WorkOrderInputKind::Close)
            .and_then(|decision| decision.item_revision_after)
            .ok_or_else(missing)?;
        if closure.evidence.is_empty() {
            return Ok(Vec::new());
        }
        let item = self
            .get(
                Some(order.realm_id.clone()),
                Some(order.namespace.clone()),
                item_id.clone(),
            )
            .await?;
        let item = if item.revision == revision {
            item
        } else {
            // Terminal items still take evidence. The close wrote this
            // snapshot and the decision's revision in the same transaction.
            let work = WorkItemRef {
                realm_id: item.realm_id.clone(),
                namespace: item.namespace.clone(),
                item_id: item.id.clone(),
            };
            let event = self
                .store()
                .item_close_event(&work, revision)
                .await?
                .filter(|event| crate::store::is_item_close(event, &work, revision))
                .ok_or_else(missing)?;
            let closed: WorkItem =
                serde_json::from_value(event.payload["item"].clone()).map_err(|_| missing())?;
            if closed.id != item.id
                || closed.realm_id != item.realm_id
                || closed.namespace != item.namespace
                || closed.revision != revision
                || revision > item.revision
                || !item.evidence_refs.starts_with(&closed.evidence_refs)
            {
                return Err(missing());
            }
            if !self.reader_is_given_after_reading(&work).await? {
                return Err(
                    WorkGraphError::not_found(work.realm_id, work.namespace, work.item_id).into(),
                );
            }
            closed
        };
        closure
            .evidence
            .iter()
            .map(|reference| {
                let WorkOrderEvidenceRef::Item { evidence_id } = reference else {
                    return Err(missing());
                };
                current_order_evidence(&item, evidence_id)
                    .cloned()
                    .ok_or_else(missing)
            })
            .collect()
    }

    /// What closing an order does to its subject item. `item` is the
    /// subject as it was read for the lifecycle machine, which has found
    /// the holder holding it; `None` for a holder on the other side of an
    /// exchange. `result` is the holder's result text for the other party,
    /// kept on the closure as stated; it touches no item.
    async fn close_effects(
        &self,
        item: Option<&WorkItem>,
        outcome: WorkOrderCloseOutcome,
        evidence: &[WorkOrderEvidenceRef],
        result: Option<&str>,
        file_result: Option<&crate::WorkOrderFileResult>,
        now: DateTime<Utc>,
    ) -> Result<OrderStepEffects, WorkOrderError> {
        let closure = WorkOrderClosure {
            file_result: file_result.cloned().map(Box::new),
            outcome,
            evidence: evidence.to_vec(),
            successor: None,
            result: result.map(str::to_string),
        };
        let Some(item) = item else {
            // The mirrored closure of the other side of an exchange: its
            // item and its evidence are in its own graph.
            return Ok(OrderStepEffects {
                closure: Some(closure),
                ..OrderStepEffects::order_only()
            });
        };

        for reference in evidence {
            let WorkOrderEvidenceRef::Item { evidence_id } = reference else {
                // A digest names evidence of another graph; a local holder's
                // closure carries none (the request's shape refuses it).
                continue;
            };
            if current_order_evidence(item, evidence_id).is_none() {
                return Err(WorkOrderRefusal::EvidenceUnknown {
                    evidence_id: evidence_id.clone(),
                }
                .into());
            }
        }

        let status = match outcome {
            WorkOrderCloseOutcome::Completed => WorkStatus::Completed,
            WorkOrderCloseOutcome::Failed => WorkStatus::Failed,
            WorkOrderCloseOutcome::Cancelled => WorkStatus::Cancelled,
            WorkOrderCloseOutcome::HandedOver => {
                return Err(WorkGraphError::InvalidInput(
                    "a hand-over is recorded by the acceptance of a successor order and cannot be requested"
                        .to_string(),
                )
                .into());
            }
        };
        let (closed, closed_entry) = WorkGraphMachine::close_item(
            item.clone(),
            CloseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status,
            },
            now,
        )?;
        let attention_updates = self.attention_stop_updates_for_item(&closed, now).await?;
        Ok(OrderStepEffects {
            item_revision_before: Some(item.revision),
            item_revision_after: Some(closed.revision),
            closure: Some(closure),
            item: WorkOrderItemPart::cas(
                closed,
                item.revision,
                vec![closed_entry],
                attention_updates,
            ),
            // The item's terminal close stops the attention bound to it.
            realized: SubjectActs {
                item: vec![SubjectAct::Close {
                    status,
                    expected_revision: item.revision,
                }],
                stop_attention: true,
            },
            ..OrderStepEffects::order_only()
        })
    }

    /// What severing an accepted order does to its subject item. The
    /// lifecycle machine has decided everything before this runs: the
    /// subject item decided first (a holder that holds it no longer is a
    /// LAPSE, which pins the item and needs no host answer); a holder that
    /// still has the item's claim is ended only where it is gone, and
    /// "gone" is an answer the host KNOWS, that the seat the order pinned
    /// has ended ([`WorkOrderHostFacts::seat_end`] answered
    /// [`WorkSeatEndFact::Ended`]). A member the host does not seat now is
    /// not that: a mob that is not loaded seats nobody. A holder whose
    /// seat stands, and a holder that is no mob member and so has no seat
    /// to end, is a live holder: refused, naming it. A host that cannot
    /// tell ends nothing ([`WorkOrderRefusal::AuthorityNotLive`]).
    ///
    /// Here the commit's item part is made: the item's claim is released
    /// through the item's own machine, at the revision that was read, and
    /// the item's attention is stopped as a close does. The answer about
    /// the seat is held across the commit, with the standing of the party
    /// that asks where it stands on one (a member offerer still in its
    /// seat, a counterpart offerer's declaration).
    async fn sever_effects(
        &self,
        order: &WorkOrder,
        item: Option<&WorkItem>,
        now: DateTime<Utc>,
    ) -> Result<OrderStepEffects, WorkOrderError> {
        let (Some(item), Some(holder)) = (item, order.acceptor.owner_key()) else {
            return Err(fault(format!(
                "the work order lifecycle severed {} without its subject item or for a holder outside this graph",
                order.id
            )));
        };
        let (released, mut released_entry) = WorkGraphMachine::release_item(
            item.clone(),
            ReleaseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
            },
            now,
        )?;
        if let Some(payload) = released_entry.payload.as_object_mut() {
            payload.insert(
                "order_severed".to_string(),
                json!({ "order_id": order.id, "holder": holder }),
            );
        }
        // The gone holder's bindings must not go on driving a target on an
        // item nobody holds: they are stopped with the release, as at a
        // close and at a transfer.
        let attention_updates = self.attention_stop_updates_for_item(&released, now).await?;
        Ok(OrderStepEffects {
            item_revision_before: Some(item.revision),
            item_revision_after: Some(released.revision),
            item: WorkOrderItemPart::cas(
                released,
                item.revision,
                vec![released_entry],
                attention_updates,
            ),
            realized: SubjectActs {
                item: vec![SubjectAct::Release {
                    expected_revision: item.revision,
                }],
                stop_attention: true,
            },
            ..OrderStepEffects::order_only()
        })
    }
}

/// The lifecycle machine's input for "the holder of `order` holds its
/// subject no longer", from `item` as the caller holds it: its status,
/// whose claim it carries and the claim's lease, as raw facts. Whether
/// that is a lapse, and of which cause, is the machine's to say. For a
/// holder on the other side of an exchange nothing is read: its item is in
/// its own graph, and the machine refuses.
fn lapse_of(
    order: &WorkOrder,
    item: &WorkItem,
    now: DateTime<Utc>,
) -> Result<LifecycleInput, WorkOrderError> {
    let (subject_item, subject_claim, claim_lease_expires_at_utc_ms) =
        match order.acceptor.owner_key() {
            Some(holder) => {
                let (status, claim, lease, _) = order_lifecycle::subject_facts(
                    item,
                    holder,
                    &order.subject,
                    WorkGraphMachine::classify_terminality(item)?,
                );
                (status, claim, lease)
            }
            None => (SubjectItem::NotRead, SubjectClaim::NoClaim, None),
        };
    Ok(LifecycleInput::Lapse {
        now_utc_ms: whole_ms(now),
        subject_item,
        subject_claim,
        claim_lease_expires_at_utc_ms,
    })
}

/// `order` after an act of no party (`Expire`, `Lapse` or `HandOver`): the
/// lifecycle machine is asked as for any input, with the raw facts the act
/// reports, and the decision carries no actor and no identity.
fn observed_by_no_party(
    order: &WorkOrder,
    act: LifecycleInput,
    successor: Option<WorkOrderId>,
    scope: &WorkOrderScope,
    now: DateTime<Utc>,
) -> Result<WorkOrder, WorkOrderError> {
    let recorded_as = match &act {
        LifecycleInput::Expire { .. } => WorkOrderInputKind::Expire,
        LifecycleInput::Lapse { .. } => WorkOrderInputKind::Lapse,
        LifecycleInput::HandOver { .. } => WorkOrderInputKind::HandOver,
        other => {
            return Err(fault(format!(
                "{other:?} is an input of a party and was recorded on work order {} as an act of no party",
                order.id
            )));
        }
    };
    let answer = order_lifecycle::apply(&order_lifecycle::state_of(order), act)?;
    observed_from(order, answer, recorded_as, successor, scope, now)
}

/// `order` after the move the lifecycle machine answered for an act of no
/// party, recorded as `recorded_as`.
fn observed_from(
    order: &WorkOrder,
    answer: LifecycleAnswer,
    recorded_as: WorkOrderInputKind,
    successor: Option<WorkOrderId>,
    scope: &WorkOrderScope,
    now: DateTime<Utc>,
) -> Result<WorkOrder, WorkOrderError> {
    let (transition, lapse_cause) = match answer {
        LifecycleAnswer::Moved {
            transition,
            lapse_cause,
            sever_cause: None,
            refused: None,
            subject,
        } if subject == SubjectActs::default() => (transition, lapse_cause),
        LifecycleAnswer::Refused(refused) => {
            return Err(order_lifecycle::refusal(
                refused,
                &order.id,
                Some(order),
                None,
            ));
        }
        LifecycleAnswer::Invalid(reason) => return Err(order_lifecycle::invalid(reason)),
        answer => {
            return Err(order_lifecycle::unexpected(
                &answer,
                "recorded an act of no party",
            ));
        }
    };
    let mut decision = decision_record(
        transition,
        recorded_as,
        None,
        None,
        scope,
        order.version.saturating_add(1),
        now,
    );
    decision.lapse_cause = lapse_cause;
    let mut next = advanced(order, transition, decision, now);
    if recorded_as == WorkOrderInputKind::HandOver {
        next.closure = Some(WorkOrderClosure {
            file_result: None,
            outcome: WorkOrderCloseOutcome::HandedOver,
            evidence: Vec::new(),
            successor,
            result: None,
        });
    }
    Ok(next)
}

/// The first still-current occurrence of an id at this item revision.
/// A withdrawal covers earlier occurrences only. An id may be used again.
fn current_order_evidence<'a>(item: &'a WorkItem, id: &str) -> Option<&'a WorkEvidenceRef> {
    item.evidence_refs
        .iter()
        .enumerate()
        .find_map(|(index, held)| {
            (held.id == id && !item.is_evidence_withdrawn(index)).then_some(held)
        })
}

/// The receipt of the keyed input that took `step` on `order`.
fn receipt_of(order: &WorkOrder, step: WorkOrderStep) -> Result<WorkOrderReceipt, WorkOrderError> {
    order.receipt(step).ok_or_else(|| {
        WorkGraphError::Store(format!(
            "work order {} holds no receipt for its {} step",
            order.id,
            step.as_str()
        ))
        .into()
    })
}

fn order_read_changed() -> WorkOrderError {
    WorkGraphError::Conflict("the order read changed while awaiting the host; read it again".into())
        .into()
}

/// The host's answer belongs to the order the caller could read when it
/// was asked. The fresh local read supplies the data returned to the caller.
fn keep_carried_if_unchanged(
    mut earlier: WorkOrderRead,
    current: &mut WorkOrderRead,
) -> Result<(), WorkOrderError> {
    let carried = earlier.carried.take();
    if earlier != *current {
        return Err(order_read_changed());
    }
    current.carried = carried;
    Ok(())
}

/// An input names an order, not its stored subject, parent or other order's
/// items. A lost item audience has the same answer as the initial order
/// read. A storage failure is not an audience decision.
fn error_for_order_input(error: WorkOrderError, submitted: &WorkOrderId) -> WorkOrderError {
    match error {
        WorkOrderError::Graph(WorkGraphError::NotFound { .. }) => WorkOrderRefusal::OrderNotFound {
            order_id: submitted.clone(),
        }
        .into(),
        other => other,
    }
}

/// The typed answer for a race lost inside the store's one commit: the
/// same refusal the matching check gives before the commit. `own` names
/// the order the input acted on and the version it expected.
fn lost_race(outcome: WorkOrderStepOutcome, own: Option<(&WorkOrderId, u64)>) -> WorkOrderError {
    match outcome {
        WorkOrderStepOutcome::OrderMoved {
            order_id,
            current: Some(current),
            ..
        } => match own {
            Some((own_id, expected)) if own_id == &order_id => {
                WorkOrderRefusal::StaleOrderVersion {
                    order_id,
                    expected,
                    current: current.version,
                }
                .into()
            }
            _ => WorkGraphError::Conflict(format!(
                "work order {order_id} changed while this input was committed; nothing was written"
            ))
            .into(),
        },
        WorkOrderStepOutcome::OrderMoved {
            order_id,
            current: None,
            ..
        } => WorkOrderRefusal::OrderNotFound { order_id }.into(),
        WorkOrderStepOutcome::ItemMoved {
            item_id,
            expected,
            current: Some(current),
        } => WorkOrderRefusal::ItemRevisionMoved {
            item_id,
            pinned: expected,
            current,
        }
        .into(),
        WorkOrderStepOutcome::ItemMoved {
            item_id,
            expected,
            current: None,
        } => WorkGraphError::Conflict(format!(
            "work item {item_id} was expected at revision {expected} and is gone; nothing was written"
        ))
        .into(),
        WorkOrderStepOutcome::SlotTaken {
            item_id,
            slot: WorkOrderLiveSlot::Offered,
            order_id,
        } => WorkOrderRefusal::OrderPending { item_id, order_id }.into(),
        WorkOrderStepOutcome::SlotTaken {
            item_id,
            slot: WorkOrderLiveSlot::Accepted,
            order_id,
        } => WorkOrderRefusal::OrderHeld { item_id, order_id }.into(),
        WorkOrderStepOutcome::Committed(_) | WorkOrderStepOutcome::KeyRecorded(_) => {
            WorkGraphError::Store(
                "a committed or recorded work order step was read as a lost race".to_string(),
            )
            .into()
        }
        // Answered where the step is committed, as every marked write is;
        // it never reaches a caller that classifies a lost race.
        WorkOrderStepOutcome::AttentionMarkNotMade { .. } => WorkGraphError::Store(
            "a work order step whose attention mark was not made was read as a lost race"
                .to_string(),
        )
        .into(),
    }
}
